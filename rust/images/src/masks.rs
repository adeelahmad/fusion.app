//! Cut-outs (ADR-088): the exact outline of each thing in a picture, with Segment Anything as SlimSAM-77 (Apache-2.0;
//! pruned from Meta's SAM), quantized, through [`infer`]. The picture is read once (its longest side scaled to
//! 1024, padded to a square) and each prompt, a point on the thing (a box's centre: the objects YOLOX or OWLv2 found,
//! or points a person gave), is turned into a mask. A mask is kept as COCO's run-length encoding (column by column,
//! starting with background) at the size the model read the picture, with its box and its share of the picture.

use image::DynamicImage;
use image::imageops::FilterType;
use serde_json::{Value as Json, json};

use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The picture side's id for [`infer::run`].
pub const ENCODER: &str = "slimsam-encoder";
/// The mask decoder's id.
pub const DECODER: &str = "slimsam-decoder";
/// The name masks are stored under.
pub const MODEL_NAME: &str = "slimsam-77-q";
/// The side the picture is read at.
pub const SIDE: u32 = 1024;
const LOW: usize = 256;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// What to cut out: a name for it and a point on it (the picture's pixels); a box, when there is one, holds the mask
/// in (grown by 10%).
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub label: String,
    pub x: f32,
    pub y: f32,
    /// x, y, width, height in the picture's pixels.
    pub within: Option<(f32, f32, f32, f32)>,
}

impl Prompt {
    /// A box's centre, held to the box.
    pub fn of_box(label: &str, x: f32, y: f32, w: f32, h: f32) -> Prompt {
        Prompt {
            label: label.to_string(),
            x: x + w / 2.0,
            y: y + h / 2.0,
            within: Some((x, y, w, h)),
        }
    }
}

/// One cut-out.
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    pub label: String,
    /// The model's own estimate of the mask's quality (its IoU score).
    pub score: f32,
    /// The mask's box, normalised to the picture (x, y, width, height).
    pub bbox: [f32; 4],
    /// Its share of the picture.
    pub area: f32,
    /// The mask's size (width, height): the picture as the model read it.
    pub size: (usize, usize),
    /// COCO's uncompressed run lengths, column-major, background first.
    pub counts: Vec<u32>,
}

impl Mask {
    /// The mask as a result item (ADR-044).
    pub fn item(&self) -> Json {
        let r = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        json!({
            "label": self.label,
            "confidence": r(self.score),
            "box": self.bbox.iter().map(|v| r(*v)).collect::<Vec<_>>(),
            "area": r(self.area),
            "mask": self.rle(),
        })
    }

    /// The outline itself, as COCO writes it.
    pub fn rle(&self) -> Json {
        json!({"size": [self.size.1, self.size.0], "counts": self.counts})
    }

    /// A mask from its rows of booleans (None when nothing is in it).
    pub fn of(label: &str, score: f32, rows: &[bool], size: (usize, usize)) -> Option<Mask> {
        let (counts, [x, y, w, h], n) = encode(rows, size)?;
        let (fw, fh) = (size.0.max(1) as f32, size.1.max(1) as f32);
        Some(Mask {
            label: label.to_string(),
            score,
            bbox: [x as f32 / fw, y as f32 / fh, w as f32 / fw, h as f32 / fh],
            area: n as f32 / (fw * fh),
            size,
            counts,
        })
    }

    /// A mask read back from its result item (None: the item has none, or one that doesn't add up).
    pub fn read(item: &Json) -> Option<Mask> {
        const MOST: u64 = 1 << 28;
        let rle = item.get("mask")?;
        let size = rle.get("size")?.as_array()?;
        let (h, w) = (size.first()?.as_u64()?, size.get(1)?.as_u64()?);
        let all = w.checked_mul(h).filter(|n| (1..=MOST).contains(n))?;
        let counts: Vec<u32> = rle
            .get("counts")?
            .as_array()?
            .iter()
            .map(|c| c.as_u64().and_then(|c| u32::try_from(c).ok()))
            .collect::<Option<_>>()?;
        if counts.iter().map(|c| u64::from(*c)).sum::<u64>() != all {
            return None;
        }
        let number = |v: Option<&Json>| v.and_then(Json::as_f64).unwrap_or_default() as f32;
        let on: u64 = counts
            .iter()
            .skip(1)
            .step_by(2)
            .map(|c| u64::from(*c))
            .sum();
        Some(Mask {
            label: item
                .get("label")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string(),
            score: number(item.get("confidence")),
            bbox: std::array::from_fn(|i| number(item.get("box").and_then(|b| b.get(i)))),
            area: on as f32 / all as f32,
            size: (w as usize, h as usize),
            counts,
        })
    }

    /// The mask stretched to a square of `side`: 1 on the thing, 0 elsewhere.
    pub fn square(&self, side: usize) -> Vec<f32> {
        let rows = self.decode();
        let (w, h) = self.size;
        (0..side * side)
            .map(|i| {
                let at = |v: usize, n: usize| ((2 * v + 1) * n / (2 * side)).min(n.max(1) - 1);
                f32::from(u8::from(rows[at(i / side, h) * w + at(i % side, w)]))
            })
            .collect()
    }

    /// The mask back as rows of booleans (`size.1` rows of `size.0`).
    pub fn decode(&self) -> Vec<bool> {
        let (w, h) = self.size;
        let mut col = Vec::with_capacity(w * h);
        let mut on = false;
        for &n in &self.counts {
            col.extend(std::iter::repeat_n(on, n as usize));
            on = !on;
        }
        col.resize(w * h, false);
        let mut out = vec![false; w * h];
        for x in 0..w {
            for y in 0..h {
                out[y * w + x] = col[x * h + y];
            }
        }
        out
    }
}

/// The picture as the encoder takes it: its longest side scaled to 1024 (bilinear), normalised (ImageNet's), padded
/// with zeros at the right and bottom to 1024 × 1024, NCHW; and its scaled size.
pub fn pixels(img: &DynamicImage) -> (Vec<f32>, (usize, usize), f32) {
    let (w, h) = (img.width().max(1) as f32, img.height().max(1) as f32);
    let k = SIDE as f32 / w.max(h);
    let (nw, nh) = (
        ((w * k).round() as u32).clamp(1, SIDE),
        ((h * k).round() as u32).clamp(1, SIDE),
    );
    let rgb = img.resize_exact(nw, nh, FilterType::Triangle).to_rgb8();
    let n = (SIDE * SIDE) as usize;
    let mut px = vec![0.0f32; 3 * n];
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * SIDE + x) as usize;
        for c in 0..3 {
            px[c * n + at] = (f32::from(p.0[c]) / 255.0 - MEAN[c]) / STD[c];
        }
    }
    (px, (nw as usize, nh as usize), k)
}

/// The decoder's low-resolution logits (256 × 256 over the padded square) as a mask over the scaled picture
/// (`size`), bilinear, kept where above 0, and only inside `within` (scaled) when given.
pub fn upscale(
    low: &[f32],
    size: (usize, usize),
    within: Option<(f32, f32, f32, f32)>,
) -> Vec<bool> {
    let (w, h) = size;
    let cell = SIDE as f32 / LOW as f32;
    let at = |x: isize, y: isize| {
        let x = x.clamp(0, LOW as isize - 1) as usize;
        let y = y.clamp(0, LOW as isize - 1) as usize;
        low[y * LOW + x]
    };
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if let Some((bx, by, bw, bh)) = within {
                let (xf, yf) = (x as f32, y as f32);
                if xf < bx || yf < by || xf > bx + bw || yf > by + bh {
                    continue;
                }
            }
            let sx = (x as f32 + 0.5) / cell - 0.5;
            let sy = (y as f32 + 0.5) / cell - 0.5;
            let (x0, y0) = (sx.floor() as isize, sy.floor() as isize);
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
                + at(x0 + 1, y0) * fx * (1.0 - fy)
                + at(x0, y0 + 1) * (1.0 - fx) * fy
                + at(x0 + 1, y0 + 1) * fx * fy;
            out[y * w + x] = v > 0.0;
        }
    }
    out
}

/// A mask (rows of booleans, `size`) as COCO run lengths, column-major, background first; its box (in its own
/// pixels: x, y, width, height) and how many pixels are on. None when none is.
pub fn encode(m: &[bool], size: (usize, usize)) -> Option<(Vec<u32>, [usize; 4], usize)> {
    let (w, h) = size;
    let mut counts = Vec::new();
    let (mut run, mut on) = (0u32, false);
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (usize::MAX, usize::MAX, 0, 0, 0usize);
    for x in 0..w {
        for y in 0..h {
            let v = m[y * w + x];
            if v {
                n += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            if v != on {
                counts.push(run);
                run = 0;
                on = v;
            }
            run += 1;
        }
    }
    counts.push(run);
    (n > 0).then_some((counts, [x0, y0, x1 - x0 + 1, y1 - y0 + 1], n))
}

/// The cut-out of each prompt, best of the decoder's three guesses each. The picture is read once.
pub fn segment(img: &DynamicImage, prompts: &[Prompt]) -> Result<Vec<Mask>> {
    if prompts.is_empty() {
        return Ok(Vec::new());
    }
    let (px, size, k) = pixels(img);
    let side = SIDE as usize;
    let enc = infer::run(ENCODER, vec![Tensor::new(vec![1, 3, side, side], px)])?;
    let pick = |name: &str, n: usize| {
        enc.iter()
            .find(|t| t.name == name)
            .or_else(|| enc.get(n))
            .cloned()
            .ok_or_else(|| Error::unreadable("the Segment Anything model gave nothing back"))
    };
    let mut emb = pick("image_embeddings", 0)?;
    emb.name = "image_embeddings".into();
    let mut pos = pick("image_positional_embeddings", 1)?;
    pos.name = "image_positional_embeddings".into();
    let mut out = Vec::new();
    for p in prompts {
        let points = Tensor {
            name: "input_points".into(),
            shape: vec![1, 1, 1, 2],
            data: vec![p.x * k, p.y * k],
        };
        let labels = Tensor {
            name: "input_labels".into(),
            shape: vec![1, 1, 1],
            data: vec![1.0],
        };
        let got = infer::run(DECODER, vec![points, labels, emb.clone(), pos.clone()])?;
        let iou = got
            .iter()
            .find(|t| t.name == "iou_scores")
            .or_else(|| got.first())
            .ok_or_else(|| Error::unreadable("the mask decoder gave no scores"))?;
        let masks = got
            .iter()
            .find(|t| t.name == "pred_masks")
            .or_else(|| got.get(1))
            .ok_or_else(|| Error::unreadable("the mask decoder gave no masks"))?;
        let guesses = iou.data.len();
        if guesses == 0 || masks.data.len() != guesses * LOW * LOW {
            return Err(Error::unreadable(format!(
                "the mask decoder gave {} numbers for {guesses} masks of {LOW} × {LOW}",
                masks.data.len()
            )));
        }
        let (best, score) =
            iou.data.iter().enumerate().fold(
                (0usize, f32::MIN),
                |a, (i, &v)| if v > a.1 { (i, v) } else { a },
            );
        let low = &masks.data[best * LOW * LOW..(best + 1) * LOW * LOW];
        let within = p.within.map(|(bx, by, bw, bh)| {
            let g = 0.1 * bw.max(bh);
            (
                (bx - g) * k,
                (by - g) * k,
                (bw + 2.0 * g) * k,
                (bh + 2.0 * g) * k,
            )
        });
        let m = upscale(low, size, within);
        out.extend(Mask::of(&p.label, score.clamp(0.0, 1.0), &m, size));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_lengths_go_column_by_column_and_come_back() {
        // 3 wide, 2 high: the middle column on
        let m = vec![false, true, false, false, true, false];
        let (counts, b, n) = encode(&m, (3, 2)).unwrap();
        assert_eq!(counts, vec![2, 2, 2]);
        assert_eq!(b, [1, 0, 1, 2]);
        assert_eq!(n, 2);
        let mask = Mask {
            label: "x".into(),
            score: 1.0,
            bbox: [0.0; 4],
            area: 0.0,
            size: (3, 2),
            counts,
        };
        assert_eq!(mask.decode(), m);
        // a mask starting on begins with an empty run of background
        let (counts, _, _) = encode(&[true, false], (1, 2)).unwrap();
        assert_eq!(counts, vec![0, 1, 1]);
        assert!(encode(&[false; 4], (2, 2)).is_none());
    }

    #[test]
    fn the_logits_are_scaled_up_and_held_in_their_box() {
        // the low mask on in its left half
        let mut low = vec![-1.0f32; LOW * LOW];
        for y in 0..LOW {
            for x in 0..LOW / 2 {
                low[y * LOW + x] = 1.0;
            }
        }
        let m = upscale(&low, (1024, 512), None);
        assert!(m[10 * 1024 + 100] && !m[10 * 1024 + 900]);
        let held = upscale(&low, (1024, 512), Some((0.0, 0.0, 50.0, 50.0)));
        assert!(held[10 * 1024 + 10] && !held[10 * 1024 + 100]);
    }

    #[test]
    fn a_picture_is_scaled_to_1024_and_padded() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            200,
            100,
            image::Rgb([255, 255, 255]),
        ));
        let (px, size, k) = pixels(&img);
        assert_eq!(size, (1024, 512));
        assert!((k - 5.12).abs() < 1e-4);
        assert!((px[0] - (1.0 - MEAN[0]) / STD[0]).abs() < 1e-3);
        // below the picture: padding
        assert_eq!(px[600 * 1024], 0.0);
        let p = Prompt::of_box("cup", 10.0, 20.0, 30.0, 40.0);
        assert_eq!((p.x, p.y), (25.0, 40.0));
    }
}
