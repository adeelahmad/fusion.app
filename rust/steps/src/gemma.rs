//! Pictures and video frames for EmbeddingGemma 2 (`fusion_ml::gemma`, ADR-136): resized as it takes them.

use std::path::Path;

use fusion_images::image::DynamicImage;
use fusion_images::image::imageops::FilterType;
use fusion_ml::Result;
use fusion_ml::gemma::{self, FRAME, FRAMES, PICTURE, Seen};

pub(crate) fn seen(img: &DynamicImage, tokens: usize) -> Seen {
    let (width, height) = gemma::fits(img.width(), img.height(), tokens);
    let rgb = img
        .resize_exact(width, height, FilterType::CatmullRom)
        .to_rgb8()
        .into_raw();
    Seen { width, height, rgb }
}

/// A picture's vector, unit length, beside the texts' of the same model.
pub fn picture(model: &str, cache: &Path, img: &DynamicImage) -> Result<Vec<f32>> {
    gemma::picture(model, cache, &seen(img, PICTURE))
}

/// One vector for words, a picture and a sound (16 kHz mono) looked for together.
pub fn together(
    model: &str,
    cache: &Path,
    words: &str,
    img: Option<&DynamicImage>,
    sound: Option<&[f32]>,
) -> Result<Vec<f32>> {
    let seen = img.map(|i| seen(i, PICTURE));
    gemma::together(model, cache, words, seen.as_ref(), sound)
}

/// The vector of a stretch of video, unit length: its frames in order, about one a second (evenly picked when there
/// are more than the model takes).
pub fn video(model: &str, cache: &Path, frames: &[DynamicImage]) -> Result<Vec<f32>> {
    let n = frames.len();
    let picked: Vec<Seen> = (0..n.min(FRAMES))
        .map(|i| {
            if n > FRAMES {
                i * (n - 1) / (FRAMES - 1)
            } else {
                i
            }
        })
        .map(|i| seen(&frames[i], FRAME))
        .collect();
    gemma::video(model, cache, &picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words said beside a picture turn it towards what they say, and either alone is as it was.
    /// (`EMBEDDINGGEMMA_CACHE` and `EMBEDDINGGEMMA_MEDIA`, as below.)
    #[test]
    fn words_and_a_picture_are_read_together() {
        let (Some(cache), Some(media)) = (
            std::env::var_os("EMBEDDINGGEMMA_CACHE"),
            std::env::var_os("EMBEDDINGGEMMA_MEDIA"),
        ) else {
            return;
        };
        let (cache, media) = (Path::new(&cache), Path::new(&media));
        let model = fusion_ml::textembed::GEMMA;
        let img = fusion_images::image::open(media.join("cats.jpg")).unwrap();
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
        let both = together(model, cache, "a dog in the snow", Some(&img), None).unwrap();
        let alone = together(model, cache, " ", Some(&img), None).unwrap();
        assert!(dot(&alone, &picture(model, cache, &img).unwrap()) > 0.999);
        let words = together(model, cache, "a dog in the snow", None, None).unwrap();
        let snow = fusion_ml::textembed::fastembed(
            model,
            cache,
            &["title: none | text: A dog playing in the snow".to_string()],
        )
        .unwrap()
        .unwrap()
        .remove(0);
        let (b, a, w) = (dot(&both, &snow), dot(&alone, &snow), dot(&words, &snow));
        println!("together {b}, the picture {a}, the words {w}");
        assert!(b > a + 0.03, "{b} {a}");
        assert!(dot(&both, &alone) > dot(&words, &alone));
        assert!(together(model, cache, "", None, None).is_err());
        // a sound joins them too
        let sound = together(model, cache, "applause", Some(&img), Some(&[0.01; 16_000])).unwrap();
        assert_eq!(sound.len(), both.len());
    }

    /// The model card's own check: three searches against a picture, a speech and a video, whose scores it gives.
    /// `EMBEDDINGGEMMA_CACHE` holds the models, `EMBEDDINGGEMMA_MEDIA` the card's files (the video's frames, one a
    /// second, under `turtle/`, and the speech as raw 16 kHz floats).
    #[test]
    fn words_find_a_picture_a_speech_and_a_video() {
        let (Some(cache), Some(media)) = (
            std::env::var_os("EMBEDDINGGEMMA_CACHE"),
            std::env::var_os("EMBEDDINGGEMMA_MEDIA"),
        ) else {
            return;
        };
        let (cache, media) = (Path::new(&cache), Path::new(&media));
        let model = fusion_ml::textembed::GEMMA;
        let texts = [
            "cats sleeping on a couch",
            "a president's speech about serving your country",
            "a turtle swimming in the ocean",
        ]
        .map(|q| format!("task: search result | query: {q}"));
        let queries = fusion_ml::textembed::fastembed(model, cache, &texts)
            .unwrap()
            .unwrap();
        let t = std::time::Instant::now();
        let cats = picture(
            model,
            cache,
            &fusion_images::image::open(media.join("cats.jpg")).unwrap(),
        )
        .unwrap();
        println!("picture {:?}", t.elapsed());
        let raw = std::fs::read(media.join("jfk.f32")).unwrap();
        let x: Vec<f32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let t = std::time::Instant::now();
        let speech = gemma::sound(model, cache, &x).unwrap();
        println!("sound {:?}", t.elapsed());
        let mut names: Vec<_> = std::fs::read_dir(media.join("turtle"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        let frames: Vec<_> = names
            .iter()
            .map(|p| fusion_images::image::open(p).unwrap())
            .collect();
        let t = std::time::Instant::now();
        let turtle = video(model, cache, &frames).unwrap();
        println!("video of {} frames {:?}", frames.len(), t.elapsed());
        // the card's scores (all weights 4 bits; the text model here is 8 bits, so they differ a little)
        let card = [
            [0.740, 0.462, 0.508],
            [0.504, 0.763, 0.487],
            [0.505, 0.500, 0.731],
        ];
        for (v, want) in [cats, speech, turtle].iter().zip(card) {
            let got: Vec<f32> = queries
                .iter()
                .map(|q| fusion_images::faces::cosine(v, q))
                .collect();
            println!("{got:.3?} card {want:?}");
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 0.03, "{got:?}, the card says {want:?}");
            }
        }
    }
}
