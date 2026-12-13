//! What a picture shows, in a few words, with no model server (ADR-070): Salesforce's BLIP-large captioner
//! (BSD-3-Clause), quantized, run through [`infer::caption`] (the app runs it on candle). A short plain sentence, "a
//! man cooking in a kitchen"; `image.caption` with a vision language model says more when one is set up.

use image::DynamicImage;
use image::imageops::FilterType;

use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The model's id for [`infer::caption`].
pub const MODEL: &str = "blip";
/// The name its captions are kept under.
pub const MODEL_NAME: &str = "blip-large-q4k";
/// BLIP's input side.
pub const SIDE: u32 = 384;

const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_6, 0.275_777_1];

/// The picture as BLIP takes it: squeezed to 384 × 384 (bicubic, nothing cut off), RGB normalised by CLIP's mean and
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

/// The model's words tidied: the made-up words BLIP-large is known to start with ("arafed", "araffe") dropped,
/// spaces collapsed, the first letter a capital.
pub fn tidy(words: &str) -> String {
    let kept: Vec<&str> = words
        .split_whitespace()
        .filter(|w| {
            let w = w
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            !(w.starts_with("araf") || w.starts_with("arafe"))
        })
        .collect();
    // "there is a ..." reads as a caption without its opening
    let mut s = kept.join(" ");
    for lead in ["there is ", "there are "] {
        if s.len() > lead.len() && s.to_lowercase().starts_with(lead) {
            s = s[lead.len()..].to_string();
        }
    }
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// What the picture shows, in a few words.
pub fn describe(img: &DynamicImage) -> Result<String> {
    let side = SIDE as usize;
    let words = infer::caption(MODEL, "", Tensor::new(vec![1, 3, side, side], pixels(img)))?;
    let words = tidy(&words);
    if words.is_empty() {
        return Err(Error::unreadable("the captioning model wrote nothing"));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_drops_blips_made_up_words() {
        assert_eq!(
            tidy("arafed man cooking in a kitchen"),
            "Man cooking in a kitchen"
        );
        assert_eq!(tidy("there is a dog on a  beach"), "A dog on a beach");
        assert_eq!(tidy("  "), "");
    }

    #[test]
    fn pixels_are_chw_at_384() {
        let img =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(10, 20, image::Rgb([255, 0, 0])));
        let px = pixels(&img);
        assert_eq!(px.len(), 3 * 384 * 384);
        assert!((px[0] - (1.0 - MEAN[0]) / STD[0]).abs() < 1e-3);
        assert!((px[384 * 384] - (0.0 - MEAN[1]) / STD[1]).abs() < 1e-3);
    }
}
