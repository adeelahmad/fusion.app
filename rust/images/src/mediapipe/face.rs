//! Faces as a mesh: 478 points on each (irises included), how the head is turned and where it is, and, only when
//! asked, 52 movements: how far each part of the face is from rest (a brow raised, the jaw open). A movement is a
//! shape measured from the points. It says nothing about what a person feels, and Fusion draws no such conclusion.

use image::{DynamicImage, RgbImage};
use serde_json::{Value as Json, json};

use super::{Detector, Outside, Region, around, odd, output, r4, sigmoid};
use crate::Result;
use crate::infer::{self, Tensor};

/// The name the results are stored under.
pub const MODEL_NAME: &str = "mediapipe-face-mesh";
const LANDMARKS: &str = "mp-face/face_landmarks_detector.tflite";
const MOVES: &str = "mp-face/face_blendshapes.tflite";
/// The resting face the head's turn is measured against: 468 places in centimetres, and the points used with weights.
const REST: &str = "mp-face/geometry_pipeline_metadata_landmarks.binarypb";
const SIDE: usize = 256;
/// How many points a mesh has.
pub const MESH: usize = 478;

/// Which detector finds the faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// Faces within about two metres of the camera.
    Short,
    /// Faces up to about five metres away.
    Full,
    /// As `Full`, a smaller and quicker model.
    FullSparse,
}

impl Range {
    pub fn named(s: &str) -> Range {
        match s {
            "full" => Range::Full,
            "full-sparse" => Range::FullSparse,
            _ => Range::Short,
        }
    }

    /// The name the results are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Range::Short => "blazeface-short",
            Range::Full => "blazeface-full",
            Range::FullSparse => "blazeface-full-sparse",
        }
    }

    fn detector(self) -> Detector {
        let far = |model| Detector {
            model,
            side: 192,
            range: (-1.0, 1.0),
            grids: &[(48, 1)],
            points: 6,
        };
        match self {
            Range::Short => Detector {
                model: "mp-face/face_detector.tflite",
                side: 128,
                range: (-1.0, 1.0),
                grids: &[(16, 2), (8, 6)],
                points: 6,
            },
            Range::Full => far("mp-face-full"),
            Range::FullSparse => far("mp-face-full-sparse"),
        }
    }
}

/// The six points a detected face has, in the model's order (the person's own right and left).
pub const POINTS: [&str; 6] = [
    "right eye",
    "left eye",
    "nose",
    "mouth",
    "right ear",
    "left ear",
];

/// A face's box.
#[derive(Debug, Clone, PartialEq)]
pub struct Box6 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    /// [`POINTS`], in the picture's pixels.
    pub points: Vec<(f32, f32)>,
}

impl Box6 {
    /// The face as a result item: label `face`, its box and points normalised to the picture.
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let corners = [
            (self.x, self.y),
            (self.x + self.width, self.y + self.height),
        ];
        let points: serde_json::Map<String, Json> = POINTS
            .iter()
            .zip(&self.points)
            .map(|(name, p)| ((*name).into(), json!([r4(p.0 / w), r4(p.1 / h)])))
            .collect();
        json!({
            "label": "face",
            "confidence": r4(self.score),
            "box": around(corners.into_iter(), w, h),
            "points": points,
        })
    }
}

/// The faces in a picture at least `at` sure, at most `most` (BlazeFace).
pub fn find(img: &DynamicImage, range: Range, at: f32, most: usize) -> Result<Vec<Box6>> {
    let found = range.detector().find(&img.to_rgb8(), at, most)?;
    Ok(found
        .into_iter()
        .map(|f| Box6 {
            x: f.x,
            y: f.y,
            width: f.width,
            height: f.height,
            score: f.score,
            points: f.points,
        })
        .collect())
}

/// The 52 movements, in the model's order (the first: the face at rest).
pub const MOVEMENTS: [&str; 52] = [
    "_neutral",
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
];

/// The mesh points the movements are read from.
const MOVED_BY: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65,
    66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136,
    144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172,
    173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282, 283,
    284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318, 321, 323, 324,
    332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385,
    386, 387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472,
    473, 474, 475, 476, 477,
];

/// A face's mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    pub score: f32,
    /// x and y in the picture's pixels; z in the same unit, nearer than the head's middle when negative.
    pub points: Vec<(f32, f32, f32)>,
    /// How the head is placed: a 4 × 4 matrix, row by row, that puts a resting face (centimetres) where this one is
    /// before the camera.
    pub place: [[f32; 4]; 4],
    /// [`MOVEMENTS`], 0 to 1, when asked.
    pub movements: Option<Vec<f32>>,
}

impl Mesh {
    /// How the head is turned, in degrees: up (pitch), to the person's left (yaw), and tilted (roll).
    pub fn turn(&self) -> (f32, f32, f32) {
        let m = &self.place;
        let pitch = (-m[1][2]).atan2(m[2][2]);
        let yaw = m[0][2].atan2(m[1][2].hypot(m[2][2]));
        let roll = m[1][0].atan2(m[0][0]);
        (-pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees())
    }

    /// The face as a result item: label `face`, its box and mesh normalised to the picture (the mesh left out when
    /// not `mesh`).
    pub fn item(&self, width: u32, height: u32, mesh: bool) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let (pitch, yaw, roll) = self.turn();
        let one = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        let mut item = json!({
            "label": "face",
            "confidence": r4(self.score),
            "box": around(self.points.iter().map(|p| (p.0, p.1)), w, h),
            "head": {"pitch": one(pitch), "yaw": one(yaw), "roll": one(roll)},
            "head_matrix": self.place.map(|row| row.map(r4)),
        });
        if mesh {
            item["mesh"] = self
                .points
                .iter()
                .map(|p| json!([r4(p.0 / w), r4(p.1 / h), r4(p.2 / w)]))
                .collect();
        }
        if let Some(v) = &self.movements {
            item["movements"] = MOVEMENTS
                .iter()
                .zip(v)
                .skip(1)
                .map(|(n, v)| ((*n).to_string(), json!(r4(*v))))
                .collect::<serde_json::Map<String, Json>>()
                .into();
        }
        item
    }
}

/// The mesh of each face at least `at` sure, at most `most`; faces found by the `range` detector.
pub fn meshes(
    img: &DynamicImage,
    range: Range,
    at: f32,
    most: usize,
    movements: bool,
) -> Result<Vec<Mesh>> {
    let img = &img.to_rgb8();
    let mut out = Vec::new();
    for f in range.detector().find(img, at, most)? {
        let region = f.region(0, 1, 0.0, 1.5, 0.0);
        if let Some(m) = one(img, region, at, movements)? {
            out.push(m);
        }
    }
    Ok(out)
}

fn one(img: &RgbImage, region: Region, at: f32, movements: bool) -> Result<Option<Mesh>> {
    let crop = region.cut(img, SIDE, SIDE, (0.0, 1.0), Outside::Edge);
    let out = infer::run(LANDMARKS, vec![crop])?;
    let score = out
        .iter()
        .filter(|t| t.data.len() == 1)
        .map(|t| t.data[0])
        .collect::<Vec<_>>();
    let score = presence(&score).ok_or_else(|| odd(LANDMARKS))?;
    if score < at {
        return Ok(None);
    }
    let px = SIDE as f32;
    let points: Vec<_> = output(&out, LANDMARKS, MESH * 3)?
        .data
        .chunks(3)
        .map(|p| {
            let (x, y) = region.out(p[0] / px, p[1] / px);
            (x, y, p[2] / px * region.width)
        })
        .collect();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let rest = infer::run(REST, Vec::new())?;
    let place = placed(&points, w, h, &rest)?;
    let movements = if movements {
        let data = MOVED_BY
            .iter()
            .flat_map(|&i| [points[i].0, points[i].1])
            .collect();
        let out = infer::run(MOVES, vec![Tensor::new(vec![1, 146, 2], data)])?;
        Some(output(&out, MOVES, 52)?.data.clone())
    } else {
        None
    };
    Ok(Some(Mesh {
        score,
        points,
        place,
        movements,
    }))
}

/// How sure the model is that this is a face, 0 to 1: the first of its two single numbers, given before the sigmoid.
/// (The second is something else: it's near 1 for a plain grey square too.)
fn presence(v: &[f32]) -> Option<f32> {
    v.first().map(|&a| sigmoid(a))
}

type V3 = [f64; 3];

/// Where the resting face must be put to be this one, before a camera that sees 63 degrees from top to bottom.
fn placed(points: &[(f32, f32, f32)], w: f32, h: f32, rest: &[Tensor]) -> Result<[[f32; 4]; 4]> {
    let [mesh, ids, weights] = rest else {
        return Err(odd(REST));
    };
    let (w, h) = (f64::from(w), f64::from(h));
    let top = (63f64.to_radians() / 2.0).tan();
    let wide = top * w / h;
    let mut source: Vec<V3> = Vec::new();
    let mut seen: Vec<V3> = Vec::new();
    for id in &ids.data {
        let i = *id as usize;
        let (Some(m), Some(p)) = (mesh.data.get(i * 3..i * 3 + 3), points.get(i)) else {
            return Err(odd(REST));
        };
        source.push([f64::from(m[0]), f64::from(m[1]), f64::from(m[2])]);
        // on the plane one unit before the camera
        seen.push([
            (f64::from(p.0) / w * 2.0 - 1.0) * wide,
            (1.0 - f64::from(p.1) / h * 2.0) * top,
            f64::from(p.2) / w * 2.0 * wide,
        ]);
    }
    let k: Vec<f64> = weights.data.iter().map(|v| f64::from(*v)).collect();
    // (the depth the points are measured from is the middle of the whole mesh's)
    let middle = points
        .iter()
        .take(468)
        .map(|p| f64::from(p.2) / w * 2.0 * wide)
        .sum::<f64>()
        / 468.0;
    let flat: Vec<V3> = seen.iter().map(|p| [p[0], p[1], -p[2]]).collect();
    let first = fit(&source, &flat, &k).0;
    let deep = |scale: f64| -> Vec<V3> {
        seen.iter()
            .map(|p| {
                let z = (p[2] - middle + 1.0) / scale;
                [p[0] * z, p[1] * z, -z]
            })
            .collect()
    };
    let second = fit(&source, &deep(first), &k).0;
    let (scale, turn, shift) = fit(&source, &deep(first * second), &k);
    Ok(std::array::from_fn(|r| {
        std::array::from_fn(|c| match (r, c) {
            (3, 3) => 1.0,
            (3, _) => 0.0,
            (_, 3) => shift[r] as f32,
            _ => (turn[r][c] * scale) as f32,
        })
    }))
}

/// The scale, turn and shift that bring `from` closest to `to`, each point weighed (Horn's method).
fn fit(from: &[V3], to: &[V3], k: &[f64]) -> (f64, [V3; 3], V3) {
    let total: f64 = k.iter().sum();
    let middle = |v: &[V3]| -> V3 {
        std::array::from_fn(|i| v.iter().zip(k).map(|(p, k)| p[i] * k).sum::<f64>() / total)
    };
    let (a, b) = (middle(from), middle(to));
    let mut s = [[0.0f64; 3]; 3];
    let mut spread = 0.0;
    for ((p, q), k) in from.iter().zip(to).zip(k) {
        for i in 0..3 {
            spread += k * (p[i] - a[i]).powi(2);
            for j in 0..3 {
                s[i][j] += k * (p[i] - a[i]) * (q[j] - b[j]);
            }
        }
    }
    let n = [
        [
            s[0][0] + s[1][1] + s[2][2],
            s[1][2] - s[2][1],
            s[2][0] - s[0][2],
            s[0][1] - s[1][0],
        ],
        [
            s[1][2] - s[2][1],
            s[0][0] - s[1][1] - s[2][2],
            s[0][1] + s[1][0],
            s[2][0] + s[0][2],
        ],
        [
            s[2][0] - s[0][2],
            s[0][1] + s[1][0],
            s[1][1] - s[0][0] - s[2][2],
            s[1][2] + s[2][1],
        ],
        [
            s[0][1] - s[1][0],
            s[2][0] + s[0][2],
            s[1][2] + s[2][1],
            s[2][2] - s[0][0] - s[1][1],
        ],
    ];
    let [w, x, y, z] = strongest(n);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let mut along = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            along += r[j][i] * s[i][j];
        }
    }
    let scale = if spread > 0.0 { along / spread } else { 1.0 };
    let shift =
        std::array::from_fn(|i| b[i] - scale * (r[i][0] * a[0] + r[i][1] * a[1] + r[i][2] * a[2]));
    (scale, r, shift)
}

/// The direction a symmetric 4 × 4 matrix stretches most (Jacobi's method).
fn strongest(mut m: [[f64; 4]; 4]) -> [f64; 4] {
    let mut v = [[0.0f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..50 {
        let mut off = 0.0;
        for p in 0..3 {
            for q in p + 1..4 {
                off += m[p][q].abs();
                if m[p][q].abs() < 1e-300 {
                    continue;
                }
                let t = (m[q][q] - m[p][p]) / (2.0 * m[p][q]);
                let t = t.signum() / (t.abs() + (t * t + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in &mut m {
                    (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
                }
                for i in 0..4 {
                    (m[p][i], m[q][i]) = (c * m[p][i] - s * m[q][i], s * m[p][i] + c * m[q][i]);
                }
                for row in &mut v {
                    (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
                }
            }
        }
        if off < 1e-12 {
            break;
        }
    }
    let best = (0..4)
        .max_by(|&a, &b| m[a][a].total_cmp(&m[b][b]))
        .unwrap_or(0);
    v.map(|row| row[best])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_is_between_not_at_all_and_quite_sure() {
        // what the model gave for a face, and for a plain grey square
        assert!(presence(&[22.2383]).is_some_and(|p| p > 0.999 && p <= 1.0));
        assert!(presence(&[-14.2037, 0.9999]).is_some_and(|p| p < 0.001));
        assert_eq!(presence(&[]), None);
    }

    #[test]
    fn a_turned_scaled_and_moved_shape_is_found_again() {
        let from = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.2],
            [0.0, 2.0, 0.0],
            [0.3, 0.1, 3.0],
        ];
        // a quarter turn about z, twice as large, moved by (1, 2, 3)
        let to = from.map(|p| [1.0 - 2.0 * p[1], 2.0 + 2.0 * p[0], 3.0 + 2.0 * p[2]]);
        let (scale, turn, shift) = fit(&from, &to, &[1.0, 2.0, 1.0, 0.5]);
        assert!((scale - 2.0).abs() < 1e-9);
        assert!((turn[1][0] - 1.0).abs() < 1e-9 && (turn[0][1] + 1.0).abs() < 1e-9);
        for (s, want) in shift.iter().zip([1.0, 2.0, 3.0]) {
            assert!((s - want).abs() < 1e-9);
        }
    }
}
