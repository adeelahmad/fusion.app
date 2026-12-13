//! Florence-2 (Microsoft, MIT; ADR-071): one built-in model, run through [`infer::caption`] with a task prompt, that
//! writes a caption at three lengths, reads the text on a picture with where each line is, and finds what words name.
//! Places come back as `<loc_N>` tokens, each a thousandth of the picture's width or height; this module turns them
//! into boxes.

use image::DynamicImage;
use image::imageops::FilterType;

use crate::infer::{self, Tensor};
use crate::objects::Object;
use crate::{Error, Result};

/// The model's id for [`infer::caption`].
pub const MODEL: &str = "florence-2";
/// The name its results are kept under.
pub const MODEL_NAME: &str = "florence-2-base-ft-q8";
/// Florence-2's input side.
pub const SIDE: u32 = 768;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// How much a caption says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// One line.
    Short,
    /// A few sentences.
    Detailed,
    /// A paragraph.
    Paragraph,
}

impl Detail {
    /// From its name (`short`, `detailed`, `paragraph`); anything else is `Detailed`.
    pub fn named(s: &str) -> Detail {
        match s {
            "short" => Detail::Short,
            "paragraph" => Detail::Paragraph,
            _ => Detail::Detailed,
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Detail::Short => "What does the image describe?",
            Detail::Detailed => "Describe in detail what is shown in the image.",
            Detail::Paragraph => "Describe with a paragraph what is shown in the image.",
        }
    }
}

/// The picture as Florence-2 takes it: squeezed to 768 × 768 (bicubic), RGB normalised by ImageNet's mean and
/// deviation, CHW.
pub fn pixels(img: &DynamicImage) -> Vec<f32> {
    let rgb = img
        .resize_exact(SIDE, SIDE, FilterType::CatmullRom)
        .to_rgb8();
    let plane = (SIDE * SIDE) as usize;
    let mut out = vec![0.0f32; 3 * plane];
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * SIDE + x) as usize;
        for c in 0..3 {
            out[c * plane + at] = (f32::from(p[c]) / 255.0 - MEAN[c]) / STD[c];
        }
    }
    out
}

fn ask(img: &DynamicImage, prompt: &str) -> Result<String> {
    let side = SIDE as usize;
    infer::caption(
        MODEL,
        prompt,
        Tensor::new(vec![1, 3, side, side], pixels(img)),
    )
}

/// Each run of words and the places after it: `a red square<loc_1><loc_2>...` → `[("a red square", [1, 2, ...])]`.
/// Places with no words before them belong to the words before those.
pub fn spans(answer: &str) -> Vec<(String, Vec<u32>)> {
    let mut out: Vec<(String, Vec<u32>)> = Vec::new();
    let mut rest = answer;
    let mut words = String::new();
    while let Some(at) = rest.find("<loc_") {
        words.push_str(&rest[..at]);
        let after = &rest[at + 5..];
        let Some(end) = after.find('>') else {
            break;
        };
        let n = after[..end].parse::<u32>().ok();
        rest = &after[end + 1..];
        let Some(n) = n else { continue };
        let label = words.trim().to_string();
        words.clear();
        match out.last_mut() {
            Some(last) if label.is_empty() => last.1.push(n),
            _ => out.push((label, vec![n])),
        }
    }
    out
}

/// A thousandth-of-the-picture place as a fraction (the middle of its step).
fn frac(n: u32) -> f32 {
    (n.min(999) as f32 + 0.5) / 1000.0
}

/// The boxes in place tokens: every four (`x0 y0 x1 y1`), or every eight for a quadrilateral (`ocr`: the box around
/// its corners), as `[x, y, w, h]` fractions.
fn boxes(locs: &[u32], quad: bool) -> Vec<[f32; 4]> {
    let k = if quad { 8 } else { 4 };
    locs.chunks_exact(k)
        .map(|c| {
            let xs: Vec<f32> = c.iter().step_by(2).map(|&v| frac(v)).collect();
            let ys: Vec<f32> = c.iter().skip(1).step_by(2).map(|&v| frac(v)).collect();
            let (x0, x1) = (
                xs.iter().copied().fold(1.0, f32::min),
                xs.iter().copied().fold(0.0, f32::max),
            );
            let (y0, y1) = (
                ys.iter().copied().fold(1.0, f32::min),
                ys.iter().copied().fold(0.0, f32::max),
            );
            [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
        })
        .collect()
}

/// What the picture shows, at the length asked.
pub fn caption(img: &DynamicImage, detail: Detail) -> Result<String> {
    let words = ask(img, detail.prompt())?;
    let words = words
        .split("<loc_")
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    if words.is_empty() {
        return Err(Error::unreadable("Florence-2 wrote nothing"));
    }
    Ok(words)
}

/// The text on the picture, line by line, each with its box (`[x, y, w, h]` fractions).
pub fn read_text(img: &DynamicImage) -> Result<Vec<(String, [f32; 4])>> {
    let answer = ask(img, "What is the text in the image, with regions?")?;
    Ok(spans(&answer)
        .into_iter()
        .flat_map(|(text, locs)| {
            let text = text
                .replace("</s>", "")
                .replace("<s>", "")
                .trim()
                .to_string();
            boxes(&locs, true)
                .into_iter()
                .map(move |b| (text.clone(), b))
        })
        .filter(|(t, _)| !t.is_empty())
        .collect())
}

/// Where each of the things named is, in the picture's pixels (Florence-2 gives no certainty: each is 1.0).
pub fn find(img: &DynamicImage, queries: &[String]) -> Result<Vec<Object>> {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let mut found = Vec::new();
    for q in queries.iter().map(|q| q.trim()).filter(|q| !q.is_empty()) {
        let answer = ask(img, &format!("Locate the phrases in the caption: {q}"))?;
        for (_, locs) in spans(&answer) {
            for b in boxes(&locs, false) {
                found.push(Object {
                    label: q.to_string(),
                    score: 1.0,
                    x: b[0] * w,
                    y: b[1] * h,
                    width: b[2] * w,
                    height: b[3] * h,
                });
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_become_boxes() {
        let s = spans(
            "a red square<loc_259><loc_387><loc_653><loc_784>a cup<loc_0><loc_0><loc_99><loc_99>",
        );
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], ("a red square".to_string(), vec![259, 387, 653, 784]));
        let b = boxes(&s[0].1, false)[0];
        assert!(
            (b[0] - 0.2595).abs() < 1e-4 && (b[2] - 0.394).abs() < 1e-4,
            "{b:?}"
        );
        let q = boxes(&[10, 20, 110, 20, 110, 60, 10, 60], true)[0];
        assert!(
            (q[0] - 0.0105).abs() < 1e-4 && (q[3] - 0.04).abs() < 1e-4,
            "{q:?}"
        );
        // two boxes for one phrase stay with it
        assert_eq!(
            spans("dog<loc_1><loc_2><loc_3><loc_4><loc_5><loc_6><loc_7><loc_8>")[0]
                .1
                .len(),
            8
        );
        assert!(spans("no places").is_empty());
    }

    #[test]
    fn details_have_their_prompts() {
        assert_eq!(Detail::named("short"), Detail::Short);
        assert_eq!(Detail::named("?"), Detail::Detailed);
        assert!(Detail::Paragraph.prompt().contains("paragraph"));
    }
}
