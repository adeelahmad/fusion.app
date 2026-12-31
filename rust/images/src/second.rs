//! A second look at a picture (ADR-229): Google's SigLIP 2 (base, 224 px, Apache-2.0), quantized, run through
//! [`infer`]. Where CLIP alone takes someone holding a phone for someone talking on it, two models that learnt apart
//! seldom make the same mistake, so [`shares`] of the two are averaged. Only its picture half is ever fetched: the
//! prompts' vectors come with Fusion, worked out once by its text half.

use image::DynamicImage;
use image::imageops::FilterType;

use crate::faces::{cosine, normalize};
use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The model's id for [`infer::run`].
pub const VISION: &str = "siglip2-vision";
/// The name what it helped find is kept under.
pub const MODEL_NAME: &str = "siglip2-b16-q";
/// How long its vectors are.
pub const LONG: usize = 768;
/// The model's own scale for its similarities.
pub const SCALE: f32 = 117.0;
const SIDE: u32 = 224;

/// The picture's vector, unit length. The whole picture is squeezed into the model's square, as it was taught.
pub fn embed_image(img: &DynamicImage) -> Result<Vec<f32>> {
    let rgb = img.resize_exact(SIDE, SIDE, FilterType::Triangle).to_rgb8();
    let side = SIDE as usize;
    let plane = side * side;
    let mut data = vec![0.0f32; 3 * plane];
    for (at, p) in rgb.pixels().enumerate() {
        for (c, x) in p.0.iter().enumerate() {
            if let Some(d) = data.get_mut(c * plane + at) {
                *d = f32::from(*x) / 127.5 - 1.0;
            }
        }
    }
    infer::run(VISION, vec![Tensor::new(vec![1, 3, side, side], data)])?
        .into_iter()
        .find(|t| t.name == "pooler_output")
        .map(|t| t.data)
        .filter(|d| !d.is_empty())
        .map(normalize)
        .ok_or_else(|| Error::unreadable("the second look at the picture gave nothing back"))
}

/// Prompts' vectors as Fusion carries them: [`LONG`] signed bytes each, made unit length again.
pub fn prompts(bytes: &[u8]) -> Vec<Vec<f32>> {
    bytes
        .as_chunks::<LONG>()
        .0
        .iter()
        .map(|c| normalize(c.iter().map(|b| f32::from(b.cast_signed())).collect()))
        .collect()
}

/// Each prompt's share of the picture: a softmax over their similarities at `scale`.
pub fn shares(v: &[f32], prompts: &[Vec<f32>], scale: f32) -> Vec<f32> {
    let logits: Vec<f32> = prompts.iter().map(|p| scale * cosine(v, p)).collect();
    let top = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = logits.iter().map(|l| (l - top).exp()).collect();
    let sum: f32 = e.iter().sum();
    e.into_iter().map(|x| x / sum.max(f32::EPSILON)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_unit_length_and_shares_add_up() {
        let mut b = vec![0u8; 2 * LONG];
        b[0] = 127;
        b[LONG + 1] = (-90i8).cast_unsigned();
        let p = prompts(&b);
        assert_eq!(p.len(), 2);
        assert!((p[0][0] - 1.0).abs() < 1e-6 && (p[1][1] + 1.0).abs() < 1e-6);
        let s = shares(&p[0], &p, SCALE);
        assert!(s[0] > 0.99 && (s.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
}
