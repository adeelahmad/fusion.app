//! Hands: 21 points on each, whether it is the left or the right, and the gesture it makes.

use image::DynamicImage;
use serde_json::{Map, Value as Json, json};

use super::{Detector, Outside, around, odd, output, r4};
use crate::Result;
use crate::infer::{self, Tensor};

/// The name the results are stored under.
pub const MODEL_NAME: &str = "mediapipe-hands";
const LANDMARKS: &str = "mp-hands/hand_landmarker.task/hand_landmarks_detector.tflite";
const EMBED: &str = "mp-hands/hand_gesture_recognizer.task/gesture_embedder.tflite";
const GESTURE: &str = "mp-hands/hand_gesture_recognizer.task/canned_gesture_classifier.tflite";
const PALMS: Detector = Detector {
    model: "mp-hands/hand_landmarker.task/hand_detector.tflite",
    side: 192,
    range: (0.0, 1.0),
    grids: &[(24, 2), (12, 6)],
    points: 7,
};
const SIDE: usize = 224;

/// The 21 points, in the model's order.
pub const POINTS: [&str; 21] = [
    "wrist",
    "thumb base",
    "thumb knuckle",
    "thumb joint",
    "thumb tip",
    "index knuckle",
    "index middle joint",
    "index end joint",
    "index tip",
    "middle knuckle",
    "middle middle joint",
    "middle end joint",
    "middle tip",
    "ring knuckle",
    "ring middle joint",
    "ring end joint",
    "ring tip",
    "little knuckle",
    "little middle joint",
    "little end joint",
    "little tip",
];

/// The gestures, in the model's order (the first: none of them).
pub const GESTURES: [&str; 8] = [
    "none",
    "closed fist",
    "open palm",
    "pointing up",
    "thumb down",
    "thumb up",
    "victory",
    "i love you",
];

/// One hand.
#[derive(Debug, Clone, PartialEq)]
pub struct Hand {
    /// How sure the model is that this is a hand.
    pub score: f32,
    /// Whether it is the person's right hand, and how sure.
    pub right: bool,
    pub side_score: f32,
    /// x and y in the picture's pixels; z in the same unit, nearer than the wrist when negative.
    pub points: [(f32, f32, f32); 21],
    /// The points in metres around the hand's middle.
    pub world: [(f32, f32, f32); 21],
    /// Its gesture ([`GESTURES`]) and how sure.
    pub gesture: Option<(usize, f32)>,
}

impl Hand {
    /// The hand as a result item: label `hand`, its box and points normalised to the picture.
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let points: Map<String, Json> = POINTS
            .iter()
            .zip(&self.points)
            .map(|(name, p)| {
                (
                    (*name).into(),
                    json!([r4(p.0 / w), r4(p.1 / h), r4(p.2 / w)]),
                )
            })
            .collect();
        let world: Vec<Json> = self
            .world
            .iter()
            .map(|p| json!([r4(p.0), r4(p.1), r4(p.2)]))
            .collect();
        let mut item = json!({
            "label": "hand",
            "confidence": r4(self.score),
            "box": around(self.points.iter().map(|p| (p.0, p.1)), w, h),
            "side": if self.right { "right" } else { "left" },
            "side_confidence": r4(self.side_score),
            "points": points,
            "points_metres": world,
        });
        if let Some((g, score)) = self.gesture {
            item["gesture"] = json!(GESTURES[g]);
            item["gesture_confidence"] = json!(r4(score));
        }
        item
    }
}

fn three(v: &[f32]) -> [(f32, f32, f32); 21] {
    std::array::from_fn(|i| (v[3 * i], v[3 * i + 1], v[3 * i + 2]))
}

/// The hands in a picture at least `at` sure, at most `most`, with their gestures when asked.
pub fn detect(img: &DynamicImage, at: f32, most: usize, gestures: bool) -> Result<Vec<Hand>> {
    let img = &img.to_rgb8();
    let mut hands: Vec<Hand> = Vec::new();
    for palm in PALMS.find(img, at, most)? {
        let region = palm.region(0, 2, std::f32::consts::FRAC_PI_2, 2.6, 0.5);
        let crop = region.cut(img, SIDE, SIDE, (0.0, 1.0), Outside::Edge);
        let out = infer::run(LANDMARKS, vec![crop])?;
        let [points, score, side, world] = &out[..] else {
            return Err(odd(LANDMARKS));
        };
        if points.data.len() != 63 || world.data.len() != 63 {
            return Err(odd(LANDMARKS));
        }
        let first = |t: &Tensor| t.data.first().copied().unwrap_or(0.0);
        let (score, side) = (first(score), first(side));
        if score < at {
            continue;
        }
        let px = SIDE as f32;
        let points = three(&points.data).map(|(x, y, z)| {
            let (x, y) = region.out(x / px, y / px);
            // (the model gives depth 0.4 times too small)
            (x, y, z / px / 0.4 * region.width)
        });
        // the same hand found from two palms
        let wrist = |h: &Hand| {
            let d = |i: usize| (h.points[i].0 - points[i].0).hypot(h.points[i].1 - points[i].1);
            d(0) < region.width * 0.1 && d(12) < region.width * 0.1
        };
        if hands.iter().any(wrist) {
            continue;
        }
        let (sin, cos) = region.angle.sin_cos();
        let world = three(&world.data).map(|(x, y, z)| (x * cos - y * sin, x * sin + y * cos, z));
        let mut hand = Hand {
            score,
            right: side >= 0.5,
            side_score: side.max(1.0 - side),
            points,
            world,
            gesture: None,
        };
        if gestures {
            hand.gesture = Some(gesture(&hand, side, img.width(), img.height())?);
        }
        hands.push(hand);
    }
    Ok(hands)
}

/// Points moved so the wrist is at 0 and scaled so the hand is 1 wide or high.
fn normal(points: impl Iterator<Item = (f32, f32, f32)>) -> Tensor {
    let p: Vec<_> = points.collect();
    let o = p[0];
    let p: Vec<_> = p
        .iter()
        .map(|q| (q.0 - o.0, q.1 - o.1, q.2 - o.2))
        .collect();
    let span = |of: &dyn Fn(&(f32, f32, f32)) -> f32| {
        let (lo, hi) = p
            .iter()
            .map(of)
            .fold((f32::MAX, f32::MIN), |a, v| (a.0.min(v), a.1.max(v)));
        hi - lo
    };
    let k = 1.0 / (span(&|q| q.0).max(span(&|q| q.1)) + 1e-5);
    let data = p.iter().flat_map(|q| [q.0 * k, q.1 * k, q.2 * k]).collect();
    Tensor::new(vec![1, 21, 3], data)
}

/// The gesture a hand makes and how sure.
fn gesture(hand: &Hand, side: f32, width: u32, height: u32) -> Result<(usize, f32)> {
    let (w, h) = (width as f32, height as f32);
    let long = w.max(h);
    let named = |mut t: Tensor, name: &str| {
        t.name = name.into();
        t
    };
    let flat = hand.points.iter().map(|p| {
        (
            (p.0 / w - 0.5) * w / long + 0.5,
            (p.1 / h - 0.5) * h / long + 0.5,
            p.2 / w,
        )
    });
    let out = infer::run(
        EMBED,
        vec![
            named(normal(flat), "hand"),
            named(Tensor::new(vec![1, 1], vec![side]), "handedness"),
            named(normal(hand.world.iter().copied()), "world_hand"),
        ],
    )?;
    let v = output(&out, EMBED, 128)?.clone();
    let out = infer::run(GESTURE, vec![Tensor::new(vec![1, 128], v.data)])?;
    let scores = &output(&out, GESTURE, 8)?.data;
    scores
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| odd(GESTURE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_is_measured_from_its_wrist() {
        let t = normal((0..21).map(|i| (10.0 + i as f32, 5.0, 1.0)));
        assert_eq!(&t.data[..3], &[0.0, 0.0, 0.0]);
        assert!((t.data[60] - 1.0).abs() < 1e-4);
    }
}
