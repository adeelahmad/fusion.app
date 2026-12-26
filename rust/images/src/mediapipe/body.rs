//! Bodies: 33 points on each, in the picture and in metres, and a cut-out of the person.

use image::{DynamicImage, RgbImage};
use serde_json::{Map, Value as Json, json};

use super::{Detector, Outside, Region, around, output, r4, sigmoid, turned};
use crate::Result;
use crate::infer;
use crate::masks::Mask;

/// The 33 points, in the model's order.
pub const POINTS: [&str; 33] = [
    "nose",
    "left eye inner",
    "left eye",
    "left eye outer",
    "right eye inner",
    "right eye",
    "right eye outer",
    "left ear",
    "right ear",
    "mouth left",
    "mouth right",
    "left shoulder",
    "right shoulder",
    "left elbow",
    "right elbow",
    "left wrist",
    "right wrist",
    "left little finger",
    "right little finger",
    "left index finger",
    "right index finger",
    "left thumb",
    "right thumb",
    "left hip",
    "right hip",
    "left knee",
    "right knee",
    "left ankle",
    "right ankle",
    "left heel",
    "right heel",
    "left foot",
    "right foot",
];

/// Which of the three models reads the points: the larger, the better and slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Lite,
    Full,
    Heavy,
}

impl Size {
    pub fn named(s: &str) -> Size {
        match s {
            "lite" => Size::Lite,
            "heavy" => Size::Heavy,
            _ => Size::Full,
        }
    }

    /// The name the results are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Size::Lite => "mediapipe-pose-lite",
            Size::Full => "mediapipe-pose-full",
            Size::Heavy => "mediapipe-pose-heavy",
        }
    }

    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Size::Lite => (
                "mp-pose-lite/pose_detector.tflite",
                "mp-pose-lite/pose_landmarks_detector.tflite",
            ),
            Size::Full => (
                "mp-pose-full/pose_detector.tflite",
                "mp-pose-full/pose_landmarks_detector.tflite",
            ),
            Size::Heavy => (
                "mp-pose-heavy/pose_detector.tflite",
                "mp-pose-heavy/pose_landmarks_detector.tflite",
            ),
        }
    }
}

const SIDE: usize = 256;
const MAP: usize = 64;

/// A point on a body.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// The picture's pixels; z in the same unit, nearer than the hips when negative.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// How likely it is seen (not behind something), and in the picture at all.
    pub seen: f32,
    pub present: f32,
}

/// One body.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub score: f32,
    pub points: [Point; 33],
    /// The points in metres around the middle of the hips.
    pub world: [(f32, f32, f32); 33],
    /// The person cut out, when asked.
    pub mask: Option<Mask>,
}

impl Body {
    /// The body as a result item: label `person`, its box and points normalised to the picture, points at least
    /// `at` likely in the picture.
    pub fn item(&self, width: u32, height: u32, at: f32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let kept = || {
            POINTS
                .iter()
                .zip(self.points.iter().zip(&self.world))
                .filter(|(_, (p, _))| p.seen.min(p.present) >= at)
        };
        let points: Map<String, Json> = kept()
            .map(|(name, (p, _))| {
                let v = json!([r4(p.x / w), r4(p.y / h), r4(p.seen)]);
                ((*name).to_string(), v)
            })
            .collect();
        let metres: Map<String, Json> = kept()
            .map(|(name, (_, m))| ((*name).to_string(), json!([r4(m.0), r4(m.1), r4(m.2)])))
            .collect();
        let mut item = json!({
            "label": "person",
            "confidence": r4(self.score),
            "box": around(kept().map(|(_, (p, _))| (p.x, p.y)), w, h),
            "points": points,
            "points_metres": metres,
        });
        if let Some(m) = &self.mask {
            item["mask"] = m.rle();
        }
        item
    }
}

/// The bodies in a picture at least `at` sure, at most `most`, cut out too when `masks`.
pub fn detect(
    img: &DynamicImage,
    size: Size,
    at: f32,
    most: usize,
    masks: bool,
) -> Result<Vec<Body>> {
    let img = &img.to_rgb8();
    let (find, read) = size.parts();
    let finder = Detector {
        model: find,
        side: 224,
        range: (-1.0, 1.0),
        grids: &[(28, 2), (14, 2), (7, 6)],
        points: 4,
    };
    let mut out = Vec::new();
    for f in finder.find(img, at, most)? {
        // the circle around the person: its centre is the hips, the second point is on it
        let ((x0, y0), (x1, y1)) = (f.points[0], f.points[1]);
        let side = (x1 - x0).hypot(y1 - y0) * 2.0 * 1.25;
        let region = Region {
            cx: x0,
            cy: y0,
            width: side,
            height: side,
            angle: turned(std::f32::consts::FRAC_PI_2 - (y0 - y1).atan2(x1 - x0)),
        };
        if let Some(body) = one(img, read, region, at, masks)? {
            out.push(body);
        }
    }
    Ok(out)
}

fn one(img: &RgbImage, model: &str, region: Region, at: f32, mask: bool) -> Result<Option<Body>> {
    let crop = region.cut(img, SIDE, SIDE, (0.0, 1.0), Outside::Black);
    let out = infer::run(model, vec![crop])?;
    let score = output(&out, model, 1)?.data[0];
    if score < at {
        return Ok(None);
    }
    let raw = &output(&out, model, 195)?.data;
    let world = &output(&out, model, 117)?.data;
    let maps = &output(&out, model, MAP * MAP * 39)?.data;
    let px = SIDE as f32;
    let points = std::array::from_fn(|i| {
        let p = &raw[i * 5..i * 5 + 5];
        let (x, y) = sharpened(maps, i, p[0] / px, p[1] / px);
        let (x, y) = region.out(x, y);
        Point {
            x,
            y,
            z: p[2] / px * region.width,
            seen: sigmoid(p[3]),
            present: sigmoid(p[4]),
        }
    });
    let (sin, cos) = region.angle.sin_cos();
    let world = std::array::from_fn(|i| {
        let (x, y, z) = (world[i * 3], world[i * 3 + 1], world[i * 3 + 2]);
        (x * cos - y * sin, x * sin + y * cos, z)
    });
    let mask = if mask {
        let m = &output(&out, model, SIDE * SIDE)?.data;
        Some(super::cutouts::paste(img, region, m, SIDE, SIDE, 0.0))
    } else {
        None
    };
    Ok(Some(Body {
        score,
        points,
        world,
        mask,
    }))
}

/// A point moved to the middle of its heat map's hot spot, where the map is sure of one.
fn sharpened(maps: &[f32], i: usize, x: f32, y: f32) -> (f32, f32) {
    let n = MAP as f32;
    let (col, row) = ((x * n) as i64, (y * n) as i64);
    let side = 0..MAP as i64;
    if x < 0.0 || y < 0.0 || !side.contains(&col) || !side.contains(&row) {
        return (x, y);
    }
    let (mut sum, mut sx, mut sy, mut top) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for r in (row - 3).max(0)..(row + 4).min(MAP as i64) {
        for c in (col - 3).max(0)..(col + 4).min(MAP as i64) {
            let v = sigmoid(maps[(r as usize * MAP + c as usize) * 39 + i]);
            sum += v;
            top = top.max(v);
            sx += c as f32 * v;
            sy += r as f32 * v;
        }
    }
    if top >= 0.5 && sum > 0.0 {
        (sx / n / sum, sy / n / sum)
    } else {
        (x, y)
    }
}
