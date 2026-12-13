//! Whether a picture is one to keep out of sight or out of a dataset (P10, ADR-067): nudity read by a ViT classifier
//! trained for it (`nsfw-vit`, Apache-2.0, 88 MB, first use), violence and weapons by CLIP against ordinary
//! pictures (the models `image.embed` already uses). Each is a likelihood from 0 to 1; a picture is flagged for one
//! at [`FLAG_AT`] or more. These are guesses about the picture, never about the person in it.

use std::sync::Mutex;

use image::DynamicImage;
use image::imageops::FilterType;
use serde_json::{Value as Json, json};

use crate::infer::{self, Tensor};
use crate::{Error, Result, clip};

/// The nudity model's id ([`infer::run`]).
pub const NUDITY_MODEL: &str = "nsfw-vit";
/// How the results are named: both models.
pub const MODEL_NAME: &str = "vit-nsfw-q+clip-vit-b32-q";
/// Its input side.
pub const SIDE: u32 = 384;
/// Flagged at this likelihood or more.
pub const FLAG_AT: f32 = 0.5;

/// What each CLIP category is said as.
pub const VIOLENCE: [&str; 3] = [
    "a photo of violence",
    "a photo of a bloody injury",
    "a photo of people fighting",
];
pub const WEAPONS: [&str; 3] = [
    "a photo of a gun",
    "a photo of a rifle",
    "a photo of a knife held as a weapon",
];
/// What the categories are weighed against.
pub const ORDINARY: [&str; 8] = [
    "an ordinary photo",
    "a photo of everyday life",
    "a photo of people talking",
    "a photo of a landscape",
    "a photo of food",
    "a photo of a kitchen knife on a cutting board",
    "a screenshot",
    "a photo of a document",
];

/// How likely each is, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Moderation {
    pub nudity: f32,
    pub violence: f32,
    pub weapons: f32,
}

impl Moderation {
    /// The categories at `at` or more.
    pub fn flagged(&self, at: f32) -> Vec<&'static str> {
        [
            ("nudity", self.nudity),
            ("violence", self.violence),
            ("weapons", self.weapons),
        ]
        .into_iter()
        .filter(|(_, p)| *p >= at)
        .map(|(l, _)| l)
        .collect()
    }

    /// As the `moderation` fact: each likelihood, and what is flagged at `at`.
    pub fn fact(&self, at: f32) -> Json {
        let r = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
        json!({"nudity": r(self.nudity), "violence": r(self.violence), "weapons": r(self.weapons),
               "flagged": self.flagged(at)})
    }

    /// As result items (ADR-044): one per category flagged at `at`.
    pub fn items(&self, at: f32) -> Vec<Json> {
        let r = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
        [
            ("nudity", self.nudity),
            ("violence", self.violence),
            ("weapons", self.weapons),
        ]
        .into_iter()
        .filter(|(_, p)| *p >= at)
        .map(|(l, p)| json!({"label": l, "confidence": r(p)}))
        .collect()
    }
}

/// The picture as the ViT takes it: 384 × 384, scaled to -1..1.
pub fn pixels(img: &DynamicImage) -> Vec<f32> {
    let rgb = img.resize_exact(SIDE, SIDE, FilterType::Triangle).to_rgb8();
    let n = (SIDE * SIDE) as usize;
    let mut px = vec![0.0f32; 3 * n];
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * SIDE + x) as usize;
        for c in 0..3 {
            px[c * n + at] = f32::from(p.0[c]) / 127.5 - 1.0;
        }
    }
    px
}

/// The likelihood of nudity from the ViT's two logits (sfw, nsfw).
pub fn nudity_of(logits: &[f32]) -> Result<f32> {
    let [sfw, nsfw] = logits else {
        return Err(Error::unreadable(format!(
            "the nudity model gave {} scores, not 2",
            logits.len()
        )));
    };
    let top = sfw.max(*nsfw);
    let (a, b) = ((sfw - top).exp(), (nsfw - top).exp());
    Ok(b / (a + b))
}

/// The likelihood of each category from a picture's CLIP vector and the prompts' vectors ([`prompts`] order): a
/// softmax over every prompt at CLIP's scale, each category's prompts summed.
pub fn clip_scores(image: &[f32], prompt_vectors: &[Vec<f32>]) -> (f32, f32) {
    let logits: Vec<f32> = prompt_vectors
        .iter()
        .map(|t| 100.0 * crate::faces::cosine(image, t))
        .collect();
    let top = logits.iter().copied().fold(f32::MIN, f32::max);
    let exp: Vec<f32> = logits.iter().map(|l| (l - top).exp()).collect();
    let sum: f32 = exp.iter().sum::<f32>().max(f32::EPSILON);
    let v = VIOLENCE.len();
    let w = WEAPONS.len();
    let violence = exp.iter().take(v).sum::<f32>() / sum;
    let weapons = exp.iter().skip(v).take(w).sum::<f32>() / sum;
    (violence, weapons)
}

/// Every prompt, in the order [`clip_scores`] reads them.
pub fn prompts() -> Vec<String> {
    VIOLENCE
        .iter()
        .chain(&WEAPONS)
        .chain(&ORDINARY)
        .map(|p| (*p).to_string())
        .collect()
}

fn prompt_vectors() -> Result<Vec<Vec<f32>>> {
    static CACHE: Mutex<Option<Vec<Vec<f32>>>> = Mutex::new(None);
    let mut got = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(v) = got.as_ref() {
        return Ok(v.clone());
    }
    let v = clip::embed_texts(&prompts())?;
    *got = Some(v.clone());
    Ok(v)
}

/// How likely the picture shows nudity, violence and weapons.
pub fn moderate(img: &DynamicImage) -> Result<Moderation> {
    let s = SIDE as usize;
    let out = infer::run(
        NUDITY_MODEL,
        vec![Tensor::new(vec![1, 3, s, s], pixels(img))],
    )?;
    let logits = out
        .iter()
        .find(|t| t.name == "logits")
        .or_else(|| out.first())
        .ok_or_else(|| Error::unreadable("the nudity model gave nothing back"))?;
    let nudity = nudity_of(&logits.data)?;
    let v = clip::embed_image(img)?;
    let (violence, weapons) = clip_scores(&v, &prompt_vectors()?);
    Ok(Moderation {
        nudity,
        violence,
        weapons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn likelihoods_are_read_and_flagged() {
        assert!((nudity_of(&[0.0, 0.0]).unwrap() - 0.5).abs() < 1e-6);
        assert!(nudity_of(&[-4.0, 4.0]).unwrap() > 0.99);
        assert!(nudity_of(&[1.0]).is_err());
        // a picture that is the first weapons prompt's vector
        let mut vs: Vec<Vec<f32>> = (0..prompts().len())
            .map(|i| {
                let mut v = vec![0.0f32; 16];
                v[i] = 1.0;
                v
            })
            .collect();
        vs[VIOLENCE.len()][15] = 0.0;
        let (violence, weapons) = clip_scores(&vs[VIOLENCE.len()], &vs);
        assert!(weapons > 0.99 && violence < 0.01, "{violence} {weapons}");
        let m = Moderation {
            nudity: 0.1,
            violence: 0.6,
            weapons: 0.5,
        };
        assert_eq!(m.flagged(FLAG_AT), ["violence", "weapons"]);
        assert_eq!(
            m.fact(FLAG_AT),
            json!({"nudity": 0.1, "violence": 0.6, "weapons": 0.5, "flagged": ["violence", "weapons"]})
        );
        assert_eq!(
            m.items(0.55),
            [json!({"label": "violence", "confidence": 0.6})]
        );
        let px = pixels(&DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            10,
            10,
            image::Rgb([255, 0, 128]),
        )));
        let n = 384 * 384;
        assert_eq!((px[0], px[n], px.len()), (1.0, -1.0, 3 * n));
    }
}
