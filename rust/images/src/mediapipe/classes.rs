//! What a picture shows (EfficientNet-Lite, 1,000 ImageNet classes) and a vector for finding look-alikes
//! (MobileNetV3).

use image::DynamicImage;

use super::{Outside, Region, odd};
use crate::Result;
use crate::infer;

/// ImageNet's 1,000 classes, one a line, in the models' order.
const LABELS: &str = include_str!("../../data/imagenet-labels.txt");

/// The classifier: Lite2 is better and slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classifier {
    Lite0,
    Lite2,
}

impl Classifier {
    pub fn named(s: &str) -> Classifier {
        if s == "lite2" {
            Classifier::Lite2
        } else {
            Classifier::Lite0
        }
    }

    /// The name the results are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Classifier::Lite0 => "efficientnet-lite0",
            Classifier::Lite2 => "efficientnet-lite2",
        }
    }
}

/// The classes a picture shows at least `at` likely, the likeliest first, at most `most`.
pub fn classify(
    img: &DynamicImage,
    model: Classifier,
    at: f32,
    most: usize,
) -> Result<Vec<(&'static str, f32)>> {
    let img = &img.to_rgb8();
    let (id, side) = match model {
        Classifier::Lite0 => ("mp-classes-lite0", 224),
        Classifier::Lite2 => ("mp-classes-lite2", 260),
    };
    // (the models take (value - 127) / 128)
    let range = (-127.0 / 128.0, 1.0);
    let out = infer::run(
        id,
        vec![Region::whole(img).cut(img, side, side, range, Outside::Edge)],
    )?;
    let scores = &out.first().ok_or_else(|| odd(id))?.data;
    let mut all: Vec<_> = LABELS
        .lines()
        .zip(scores.iter().copied())
        .filter(|(_, s)| *s >= at)
        .collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.truncate(most);
    Ok(all)
}

/// The embedder: Large is better and slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Embedder {
    Small,
    Large,
}

impl Embedder {
    pub fn named(s: &str) -> Embedder {
        if s == "large" {
            Embedder::Large
        } else {
            Embedder::Small
        }
    }

    /// The name the vectors are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Embedder::Small => "mobilenet-v3-small",
            Embedder::Large => "mobilenet-v3-large",
        }
    }
}

/// The picture as a vector of length 1 (1,024 numbers from Small, 1,280 from Large): near ones look alike.
pub fn embed(img: &DynamicImage, model: Embedder) -> Result<Vec<f32>> {
    let img = &img.to_rgb8();
    let id = match model {
        Embedder::Small => "mp-embed-small",
        Embedder::Large => "mp-embed-large",
    };
    let input = Region::whole(img).cut(img, 224, 224, (0.0, 1.0), Outside::Edge);
    let mut v = infer::run(id, vec![input])?
        .into_iter()
        .next()
        .ok_or_else(|| odd(id))?
        .data;
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter_mut().for_each(|x| *x /= n);
    Ok(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn there_is_a_label_for_each_class() {
        assert_eq!(super::LABELS.lines().count(), 1000);
    }
}
