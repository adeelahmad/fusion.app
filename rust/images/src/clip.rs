//! What a picture shows, as CLIP reads it (P10 pass 2, ADR-051): one vector per picture that words can be compared
//! with (search by words: "a beach at sunset"), and zero-shot tags from a fixed list of everyday subjects. OpenAI's CLIP
//! ViT-B/32 (MIT), quantized, run through [`infer`]. The tags name what a picture is of, never a trait of a person in it.

use image::DynamicImage;
use image::imageops::FilterType;

use crate::faces::normalize;
use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The picture model's id for [`infer::run`].
pub const VISION: &str = "clip-vision";
/// The text model's id for [`infer::embed_texts`].
pub const TEXT: &str = "clip-text";
/// The name vectors are stored under (another model's vectors are never compared with them).
pub const MODEL_NAME: &str = "clip-vit-b32-q";
/// CLIP's input side.
pub const SIDE: u32 = 224;
/// A tag is kept at this share of the picture's tag scores or more.
pub const TAG_AT: f32 = 0.10;

const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_6, 0.275_777_1];

/// The tags: (label, what CLIP is asked). Subjects and kinds of picture only: no person's age, gender, mood or look.
pub const TAGS: &[(&str, &str)] = &[
    ("people", "a photo of people"),
    ("group photo", "a group photo of several people"),
    ("selfie", "a selfie"),
    ("baby", "a photo of a baby"),
    ("crowd", "a photo of a crowd"),
    ("wedding", "a photo of a wedding"),
    ("party", "a photo of a party"),
    ("meeting", "a photo of a meeting in an office"),
    ("classroom", "a photo of a classroom"),
    ("sport", "a photo of people playing sport"),
    ("dog", "a photo of a dog"),
    ("cat", "a photo of a cat"),
    ("bird", "a photo of a bird"),
    ("horse", "a photo of a horse"),
    ("animal", "a photo of an animal"),
    ("food", "a photo of food"),
    ("drink", "a photo of a drink"),
    ("cake", "a photo of a cake"),
    ("restaurant", "a photo of a restaurant"),
    ("kitchen", "a photo of a kitchen"),
    ("beach", "a photo of a beach"),
    ("sea", "a photo of the sea"),
    ("mountains", "a photo of mountains"),
    ("forest", "a photo of a forest"),
    ("garden", "a photo of a garden"),
    ("flowers", "a photo of flowers"),
    ("snow", "a photo of snow"),
    ("desert", "a photo of a desert"),
    ("sunset", "a photo of a sunset"),
    ("night", "a photo taken at night"),
    ("sky", "a photo of the sky"),
    ("city", "a photo of a city street"),
    ("building", "a photo of a building"),
    ("house", "a photo of a house"),
    ("room", "a photo of a room indoors"),
    ("mosque", "a photo of a mosque"),
    ("church", "a photo of a church"),
    ("monument", "a photo of a monument"),
    ("car", "a photo of a car"),
    ("bus", "a photo of a bus"),
    ("train", "a photo of a train"),
    ("plane", "a photo of an aeroplane"),
    ("boat", "a photo of a boat"),
    ("bicycle", "a photo of a bicycle"),
    ("road", "a photo of a road"),
    ("document", "a photo of a printed document"),
    ("handwriting", "a photo of handwritten notes"),
    ("receipt", "a photo of a receipt"),
    ("whiteboard", "a photo of a whiteboard"),
    ("book", "a photo of a book"),
    ("screenshot", "a screenshot of a computer screen"),
    ("phone screenshot", "a screenshot of a phone screen"),
    ("chart", "a chart or a graph"),
    ("map", "a map"),
    ("diagram", "a diagram"),
    ("drawing", "a drawing"),
    ("painting", "a painting"),
    ("cartoon", "a cartoon"),
    ("logo", "a logo"),
    ("text", "a picture of text"),
    ("computer", "a photo of a computer"),
    ("phone", "a photo of a mobile phone"),
    ("clothes", "a photo of clothes"),
    ("shoes", "a photo of shoes"),
    ("furniture", "a photo of furniture"),
    ("toy", "a photo of a toy"),
    ("money", "a photo of money"),
    ("id card", "a photo of an identity card"),
];

/// The picture as CLIP takes it: its shortest side scaled to 224 (bicubic), the middle 224 × 224, RGB normalised by
/// CLIP's mean and deviation, NCHW.
pub fn pixels(img: &DynamicImage) -> Vec<f32> {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let k = SIDE as f32 / w.min(h) as f32;
    let (nw, nh) = (
        ((w as f32 * k).round() as u32).max(SIDE),
        ((h as f32 * k).round() as u32).max(SIDE),
    );
    let rgb = img.resize_exact(nw, nh, FilterType::CatmullRom).to_rgb8();
    let (x0, y0) = ((nw - SIDE) / 2, (nh - SIDE) / 2);
    let plane = (SIDE * SIDE) as usize;
    let mut out = vec![0.0f32; 3 * plane];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let p = rgb.get_pixel(x0 + x, y0 + y);
            let at = (y * SIDE + x) as usize;
            for c in 0..3 {
                out[c * plane + at] = (f32::from(p[c]) / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    out
}

/// The picture's CLIP vector, unit length.
pub fn embed_image(img: &DynamicImage) -> Result<Vec<f32>> {
    let side = SIDE as usize;
    let out = infer::run(
        VISION,
        vec![Tensor::new(vec![1, 3, side, side], pixels(img))],
    )?;
    let v = out
        .iter()
        .find(|t| t.name == "image_embeds")
        .or_else(|| out.first())
        .map(|t| t.data.clone())
        .filter(|d| !d.is_empty())
        .ok_or_else(|| Error::unreadable("the picture model gave nothing back"))?;
    Ok(normalize(v))
}

/// Texts' CLIP vectors, unit length.
pub fn embed_texts(texts: &[String]) -> Result<Vec<Vec<f32>>> {
    Ok(infer::embed_texts(TEXT, texts)?
        .into_iter()
        .map(normalize)
        .collect())
}

/// The tags a picture's vector scores best for: a softmax over every tag at CLIP's scale (100), those at
/// [`TAG_AT`] or more, best first, five at most.
pub fn tags(image: &[f32], tag_vectors: &[Vec<f32>]) -> Vec<(&'static str, f32)> {
    let logits: Vec<f32> = tag_vectors
        .iter()
        .map(|t| 100.0 * crate::faces::cosine(image, t))
        .collect();
    let top = logits.iter().copied().fold(f32::MIN, f32::max);
    let exp: Vec<f32> = logits.iter().map(|l| (l - top).exp()).collect();
    let sum: f32 = exp.iter().sum::<f32>().max(f32::EPSILON);
    let mut out: Vec<(&'static str, f32)> = TAGS
        .iter()
        .zip(exp)
        .map(|((label, _), e)| (*label, e / sum))
        .filter(|(_, p)| *p >= TAG_AT)
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.truncate(5);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn a_picture_is_scaled_cropped_and_normalised_for_clip() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(448, 300, Rgb([255, 0, 0])));
        let px = pixels(&img);
        assert_eq!(px.len(), 3 * 224 * 224);
        assert!((px[0] - (1.0 - MEAN[0]) / STD[0]).abs() < 1e-3);
        assert!((px[224 * 224] - (0.0 - MEAN[1]) / STD[1]).abs() < 1e-3);
    }

    #[test]
    fn tags_are_the_closest_subjects() {
        let n = TAGS.len();
        let one = |i: usize| {
            (0..n)
                .map(|k| if k == i { 1.0 } else { 0.0 })
                .collect::<Vec<f32>>()
        };
        let vectors: Vec<Vec<f32>> = (0..n).map(one).collect();
        let picture = normalize(one(TAGS.iter().position(|t| t.0 == "beach").unwrap_or(0)));
        assert_eq!(tags(&picture, &vectors).first().map(|t| t.0), Some("beach"));
        let labels: std::collections::BTreeSet<&str> = TAGS.iter().map(|t| t.0).collect();
        assert_eq!(labels.len(), n, "a tag twice");
    }
}
