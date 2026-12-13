//! Faces in a picture (P10 pass 2, ADR-048): found by YuNet (OpenCV's model zoo, MIT, run through [`infer`]), each
//! with its five landmarks, an aligned 112 × 112 crop for recognition, the head's pose and the shot's quality
//! (sharpness, frontal, size). Nothing else is read off a face: no age, gender, emotion or other trait.
//!
//! YuNet's decoding, the letterbox, NMS and the alignment are ported from anytopdf-rs (`anytopdf-plugin-faces`,
//! `anytopdf-onnx`).

use image::{DynamicImage, GrayImage, Rgb, RgbImage};
use serde_json::{Value as Json, json};

use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The model's id for [`infer::run`].
pub const MODEL: &str = "yunet";
/// The recognition model's id (SFace, OpenCV's model zoo, Apache-2.0): 128 numbers per aligned crop.
pub const EMBED_MODEL: &str = "sface";
/// The name a face print's model is stored under (a print from another model is never compared with it).
pub const EMBED_MODEL_NAME: &str = "sface-2021dec";
/// Cosine similarity at which a face is taken for a person the user named (anytopdf's value).
pub const NAME_AT: f32 = 0.40;
/// Cosine similarity at which a matched face also becomes one of the person's examples.
pub const LEARN_AT: f32 = 0.60;
/// Cosine similarity at which an unnamed face joins a group of unnamed faces.
pub const GROUP_AT: f32 = 0.45;
/// The side of an aligned crop.
pub const CROP_SIZE: u32 = 112;
/// Below this Laplacian variance (on the aligned crop) a face is too blurred to name.
pub const SHARP: f32 = 40.0;
/// Turned or tilted by more than this (degrees, estimated) a face isn't frontal.
pub const FRONTAL_DEG: f32 = 25.0;
/// The smallest face (its shorter side, in the picture's pixels) that is named, grouped or learnt from. A smaller
/// face blown up to 112 × 112 gives a rough print that sits close to many people's (the cause of faces matched to
/// strangers, Dec 2026): it is kept and can be named by hand, but Fusion doesn't guess who it is.
pub const MATCH_MIN_SIZE: f32 = 40.0;
/// How many of a person's closest examples a face is compared with: their mean is its score, so one wrong or rough
/// example can't pull strangers in on its own.
pub const TOP_K: usize = 3;
/// How far ahead of the next person the best one must be for a face to be taken for them.
pub const MARGIN: f32 = 0.05;

const STRIDES: [usize; 3] = [8, 16, 32];
const NMS_IOU: f32 = 0.3;

/// How faces are looked for.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Least detection score kept (0..1).
    pub min_score: f32,
    /// Smallest face kept, in the picture's pixels (its shorter side).
    pub min_size: f32,
    /// The longest side the picture is scaled down to for the model (never up).
    pub input_size: u32,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            min_score: 0.8,
            min_size: 20.0,
            input_size: 640,
        }
    }
}

/// The head's pose, estimated from the landmarks (degrees).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Turned left or right: positive toward the picture's right.
    pub yaw: f32,
    /// Tilted up or down: positive looking down.
    pub pitch: f32,
    /// Leaning: positive clockwise in the picture.
    pub roll: f32,
}

/// How good a shot of the face this is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    /// The variance of the aligned crop's Laplacian: higher is sharper.
    pub sharpness: f32,
    pub sharp: bool,
    pub frontal: bool,
    /// The face's shorter side in the picture's pixels.
    pub size: f32,
}

/// A face, in the picture's pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    /// The subject's right eye, left eye, nose tip, right and left mouth corner. "Right" is the subject's right,
    /// which is on the picture's left.
    pub landmarks: [(f32, f32); 5],
    pub pose: Pose,
    pub quality: Quality,
}

impl Face {
    /// The face as a result item (ADR-044): label `face`, its box normalised to the picture, and what was measured.
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let r = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        let r1 = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        json!({
            "label": "face",
            "confidence": r(self.score),
            "box": [r(self.x / w), r(self.y / h), r(self.width / w), r(self.height / h)],
            "landmarks": self.landmarks.iter().map(|(x, y)| json!([r(x / w), r(y / h)])).collect::<Vec<_>>(),
            "pose": {"yaw": r1(self.pose.yaw), "pitch": r1(self.pose.pitch), "roll": r1(self.pose.roll)},
            "quality": {
                "sharpness": r1(self.quality.sharpness),
                "sharp": self.quality.sharp,
                "frontal": self.quality.frontal,
                "size": r1(self.quality.size),
            },
        })
    }
}

/// Finds the faces in a picture, the most certain first.
pub fn detect(img: &DynamicImage, opts: &Options) -> Result<Vec<Face>> {
    let rgb = img.to_rgb8();
    let (w, h) = input_dimensions(rgb.width(), rgb.height(), opts.input_size);
    let (tensor, scale) = letterbox(&rgb, w, h);
    let out = infer::run(
        MODEL,
        vec![Tensor::new(vec![1, 3, h as usize, w as usize], tensor)],
    )?;
    let data: Vec<&[f32]> = out.iter().map(|t| t.data.as_slice()).collect();
    let found = decode(&data, w as usize, h as usize, opts.min_score)?;
    let gray = img.to_luma8();
    Ok(nms(found, NMS_IOU)
        .into_iter()
        .map(|d| d.scaled(1.0 / scale))
        .filter(|d| d.width.min(d.height) >= opts.min_size)
        .map(|d| d.face(&gray))
        .collect())
}

/// The model's input size for a picture: never scaled up, the longest side at most `limit`, both sides rounded up to
/// a multiple of the largest stride.
pub fn input_dimensions(width: u32, height: u32, limit: u32) -> (u32, u32) {
    let longest = width.max(height).max(1) as f32;
    let scale = (limit.max(32) as f32 / longest).min(1.0);
    let round = |side: u32| {
        let scaled = (side as f32 * scale).round().max(1.0) as u32;
        scaled.div_ceil(32) * 32
    };
    (round(width), round(height))
}

/// The picture scaled to fit `width` × `height` (padded right and bottom), as YuNet's BGR NCHW input of raw 0..255
/// values, and the model pixels per picture pixel.
fn letterbox(image: &RgbImage, width: u32, height: u32) -> (Vec<f32>, f32) {
    let (sw, sh) = image.dimensions();
    let scale = (width as f32 / sw.max(1) as f32).min(height as f32 / sh.max(1) as f32);
    let fw = ((sw as f32 * scale).round() as u32).clamp(1, width);
    let fh = ((sh as f32 * scale).round() as u32).clamp(1, height);
    let resized = image::imageops::resize(image, fw, fh, image::imageops::FilterType::Triangle);
    let plane = (width * height) as usize;
    let mut tensor = vec![0.0f32; 3 * plane];
    for (x, y, p) in resized.enumerate_pixels() {
        let at = (y * width + x) as usize;
        for c in 0..3 {
            tensor[c * plane + at] = f32::from(p[2 - c]);
        }
    }
    (tensor, scale)
}

/// A face as the model found it, before it's measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    pub landmarks: [(f32, f32); 5],
}

impl Found {
    fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    fn iou(&self, o: &Found) -> f32 {
        let l = self.x.max(o.x);
        let t = self.y.max(o.y);
        let r = (self.x + self.width).min(o.x + o.width);
        let b = (self.y + self.height).min(o.y + o.height);
        let inter = (r - l).max(0.0) * (b - t).max(0.0);
        let union = self.area() + o.area() - inter;
        if union <= 0.0 { 0.0 } else { inter / union }
    }

    fn scaled(mut self, k: f32) -> Found {
        self.x *= k;
        self.y *= k;
        self.width *= k;
        self.height *= k;
        for p in &mut self.landmarks {
            *p = (p.0 * k, p.1 * k);
        }
        self
    }

    fn face(self, gray: &GrayImage) -> Face {
        let pose = pose(&self.landmarks);
        let sharpness = aligned_gray(gray, &self.landmarks).map_or(0.0, |c| laplacian_variance(&c));
        let size = self.width.min(self.height);
        Face {
            quality: Quality {
                sharpness,
                sharp: sharpness >= SHARP,
                frontal: pose.yaw.abs() <= FRONTAL_DEG && pose.pitch.abs() <= FRONTAL_DEG,
                size,
            },
            pose,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            score: self.score,
            landmarks: self.landmarks,
        }
    }
}

/// YuNet's twelve outputs (`cls`, `obj`, `bbox`, `kps` for strides 8, 16 and 32, in that order) as faces in the
/// model's input pixels.
pub fn decode(
    outputs: &[&[f32]],
    width: usize,
    height: usize,
    min_score: f32,
) -> Result<Vec<Found>> {
    if outputs.len() != 12 {
        return Err(Error::unreadable(format!(
            "the face model gave {} outputs, not YuNet's 12",
            outputs.len()
        )));
    }
    let mut found = Vec::new();
    for (level, stride) in STRIDES.into_iter().enumerate() {
        let (cols, rows) = (width / stride, height / stride);
        let cells = cols * rows;
        let (cls, obj, bbox, kps) = (
            outputs[level],
            outputs[3 + level],
            outputs[6 + level],
            outputs[9 + level],
        );
        if cls.len() != cells
            || obj.len() != cells
            || bbox.len() != cells * 4
            || kps.len() != cells * 10
        {
            return Err(Error::unreadable(format!(
                "the face model's stride {stride} output has an unexpected size"
            )));
        }
        let s = stride as f32;
        for i in 0..cells {
            let score = (cls[i].clamp(0.0, 1.0) * obj[i].clamp(0.0, 1.0)).sqrt();
            if score.is_nan() || score < min_score {
                continue;
            }
            let col = (i % cols) as f32;
            let row = (i / cols) as f32;
            let b = &bbox[i * 4..i * 4 + 4];
            let (cx, cy) = ((col + b[0]) * s, (row + b[1]) * s);
            let (bw, bh) = (b[2].exp() * s, b[3].exp() * s);
            let k = &kps[i * 10..i * 10 + 10];
            let mut landmarks = [(0.0, 0.0); 5];
            for (n, p) in landmarks.iter_mut().enumerate() {
                *p = ((k[2 * n] + col) * s, (k[2 * n + 1] + row) * s);
            }
            found.push(Found {
                x: cx - bw / 2.0,
                y: cy - bh / 2.0,
                width: bw,
                height: bh,
                score,
                landmarks,
            });
        }
    }
    Ok(found)
}

/// The most certain of overlapping faces.
fn nms(mut found: Vec<Found>, iou: f32) -> Vec<Found> {
    found.retain(|d| d.score.is_finite());
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Found> = Vec::new();
    for c in found {
        if kept.iter().all(|k| k.iou(&c) <= iou) {
            kept.push(c);
        }
    }
    kept
}

/// The pose from the five landmarks: roll from the eyes' line, yaw from where the nose sits between the eyes, pitch
/// from where it sits between the eyes and the mouth (estimates, good to tell a frontal face from a turned one).
pub fn pose(l: &[(f32, f32); 5]) -> Pose {
    let [re, le, nose, rm, lm] = *l;
    let roll = (le.1 - re.1).atan2(le.0 - re.0);
    // undo the roll about the eyes' midpoint
    let mid = ((re.0 + le.0) / 2.0, (re.1 + le.1) / 2.0);
    let (c, s) = (roll.cos(), roll.sin());
    let level = |p: (f32, f32)| {
        let (dx, dy) = (p.0 - mid.0, p.1 - mid.1);
        (dx * c + dy * s, -dx * s + dy * c)
    };
    let eyes = ((le.0 - re.0).powi(2) + (le.1 - re.1).powi(2))
        .sqrt()
        .max(1e-3);
    let n = level(nose);
    let mouth = {
        let (a, b) = (level(rm), level(lm));
        ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
    };
    let yaw = (2.0 * n.0 / eyes).clamp(-1.0, 1.0).asin().to_degrees();
    // on a frontal face the nose tip sits about half way from the eyes to the mouth (0.49 on the template)
    let pitch = if mouth.1 > 1e-3 {
        ((n.1 / mouth.1 - 0.49) * 120.0).clamp(-90.0, 90.0)
    } else {
        0.0
    };
    Pose {
        yaw,
        pitch,
        roll: roll.to_degrees(),
    }
}

/// Where the five landmarks sit in a 112 × 112 crop (ArcFace's template), in YuNet's order.
const TEMPLATE: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

/// A similarity transform `(x, y) -> (a*x - b*y + tx, b*x + a*y + ty)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Similarity {
    a: f32,
    b: f32,
    tx: f32,
    ty: f32,
}

impl Similarity {
    /// The least-squares rotation, uniform scale and shift from `from` to `to`.
    pub(crate) fn estimate(from: &[(f32, f32)], to: &[(f32, f32)]) -> Option<Similarity> {
        let n = from.len().min(to.len());
        if n < 2 {
            return None;
        }
        let mean = |pts: &[(f32, f32)]| {
            let (sx, sy) = pts[..n]
                .iter()
                .fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
            (sx / n as f32, sy / n as f32)
        };
        let (fx, fy) = mean(from);
        let (tx, ty) = mean(to);
        let (mut dot, mut cross, mut norm) = (0.0f32, 0.0f32, 0.0f32);
        for i in 0..n {
            let (xs, ys) = (from[i].0 - fx, from[i].1 - fy);
            let (xd, yd) = (to[i].0 - tx, to[i].1 - ty);
            dot += xs * xd + ys * yd;
            cross += xs * yd - ys * xd;
            norm += xs * xs + ys * ys;
        }
        if norm.is_nan() || norm <= f32::EPSILON {
            return None;
        }
        let (a, b) = (dot / norm, cross / norm);
        Some(Similarity {
            a,
            b,
            tx: tx - (a * fx - b * fy),
            ty: ty - (b * fx + a * fy),
        })
    }

    pub(crate) fn apply(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (
            self.a * x - self.b * y + self.tx,
            self.b * x + self.a * y + self.ty,
        )
    }

    pub(crate) fn inverse(&self) -> Option<Similarity> {
        let det = self.a * self.a + self.b * self.b;
        if det.is_nan() || det <= f32::EPSILON {
            return None;
        }
        let (a, b) = (self.a / det, -self.b / det);
        Some(Similarity {
            a,
            b,
            tx: -(a * self.tx - b * self.ty),
            ty: -(b * self.tx + a * self.ty),
        })
    }
}

/// The face warped onto the 112 × 112 template, for a recognition model.
pub fn aligned_crop(image: &RgbImage, landmarks: &[(f32, f32); 5]) -> Option<RgbImage> {
    let inv = Similarity::estimate(landmarks, &TEMPLATE)?.inverse()?;
    Some(RgbImage::from_fn(CROP_SIZE, CROP_SIZE, |u, v| {
        let (x, y) = inv.apply((u as f32 + 0.5, v as f32 + 0.5));
        let p = bilinear(image.width(), image.height(), x - 0.5, y - 0.5, |sx, sy| {
            let p = image.get_pixel(sx, sy);
            [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
        });
        Rgb(p.map(|c| c.round().clamp(0.0, 255.0) as u8))
    }))
}

fn aligned_gray(image: &GrayImage, landmarks: &[(f32, f32); 5]) -> Option<GrayImage> {
    let inv = Similarity::estimate(landmarks, &TEMPLATE)?.inverse()?;
    Some(GrayImage::from_fn(CROP_SIZE, CROP_SIZE, |u, v| {
        let (x, y) = inv.apply((u as f32 + 0.5, v as f32 + 0.5));
        let p = bilinear(image.width(), image.height(), x - 0.5, y - 0.5, |sx, sy| {
            [f32::from(image.get_pixel(sx, sy)[0])]
        });
        image::Luma([p[0].round().clamp(0.0, 255.0) as u8])
    }))
}

pub(crate) fn bilinear<const N: usize>(
    w: u32,
    h: u32,
    x: f32,
    y: f32,
    at: impl Fn(u32, u32) -> [f32; N],
) -> [f32; N] {
    let (wf, hf) = (w as f32, h as f32);
    if !(x > -1.0 && y > -1.0 && x < wf && y < hf) {
        return [0.0; N];
    }
    let (x0, y0) = (x.floor(), y.floor());
    let (dx, dy) = (x - x0, y - y0);
    let sample = |sx: f32, sy: f32| {
        if sx < 0.0 || sy < 0.0 || sx >= wf || sy >= hf {
            [0.0; N]
        } else {
            at(sx as u32, sy as u32)
        }
    };
    let (p00, p10) = (sample(x0, y0), sample(x0 + 1.0, y0));
    let (p01, p11) = (sample(x0, y0 + 1.0), sample(x0 + 1.0, y0 + 1.0));
    let mut out = [0.0; N];
    for c in 0..N {
        let top = p00[c] * (1.0 - dx) + p10[c] * dx;
        let bottom = p01[c] * (1.0 - dx) + p11[c] * dx;
        out[c] = top * (1.0 - dy) + bottom * dy;
    }
    out
}

/// A face print: SFace's 128 numbers for an aligned crop, made unit length (only when the user has turned
/// recognition on; the caller checks).
pub fn embed(crop: &RgbImage) -> Result<Vec<f32>> {
    let crop = if crop.dimensions() == (CROP_SIZE, CROP_SIZE) {
        crop.clone()
    } else {
        image::imageops::resize(
            crop,
            CROP_SIZE,
            CROP_SIZE,
            image::imageops::FilterType::Triangle,
        )
    };
    let plane = (CROP_SIZE * CROP_SIZE) as usize;
    let mut tensor = vec![0.0f32; 3 * plane];
    // RGB, 0..255: SFace scales its own input (OpenCV feeds it with swapRB)
    for (x, y, p) in crop.enumerate_pixels() {
        let at = (y * CROP_SIZE + x) as usize;
        for c in 0..3 {
            tensor[c * plane + at] = f32::from(p[c]);
        }
    }
    let side = CROP_SIZE as usize;
    let out = infer::run(
        EMBED_MODEL,
        vec![Tensor::new(vec![1, 3, side, side], tensor)],
    )?;
    let v = out
        .into_iter()
        .next()
        .map(|t| t.data)
        .filter(|d| !d.is_empty())
        .ok_or_else(|| Error::unreadable("the face recognition model gave nothing back"))?;
    Ok(normalize(v))
}

/// The vector made unit length (all zeros stays as it is).
pub fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > f32::EPSILON {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// The cosine similarity of two vectors (0 when either is all zeros or their lengths differ).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= f32::EPSILON || nb <= f32::EPSILON {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// The best of the candidates (an id and an example print each; an id may have many) at or above `at`, leaving out
/// the ids in `taken` (two faces in one picture are never the same person): (id, similarity).
pub fn best_match<'a>(
    candidates: impl IntoIterator<Item = (i64, &'a [f32])>,
    v: &[f32],
    taken: &[i64],
    at: f32,
) -> Option<(i64, f32)> {
    let mut best: std::collections::BTreeMap<i64, f32> = std::collections::BTreeMap::new();
    for (id, print) in candidates {
        let s = cosine(print, v);
        let e = best.entry(id).or_insert(f32::MIN);
        *e = e.max(s);
    }
    best.into_iter()
        .filter(|(id, s)| !taken.contains(id) && *s >= at)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Whether a face is good enough to be named, grouped or learnt from by Fusion: sharp, frontal and at least
/// [`MATCH_MIN_SIZE`]. `quality` is what [`Face::item`] measured (`{sharp, frontal, size, ...}`), or a print's stored
/// `{"quality": {...}, "pose": {...}}`; a face nothing was measured for counts as good (it can't be told apart).
pub fn good_enough(quality: &Json) -> bool {
    let q = match quality.get("quality") {
        Some(q) if q.is_object() => q,
        _ => quality,
    };
    if !q.is_object() {
        return true;
    }
    q.get("sharp").and_then(Json::as_bool) != Some(false)
        && q.get("frontal").and_then(Json::as_bool) != Some(false)
        && q.get("size")
            .and_then(Json::as_f64)
            .is_none_or(|s| s >= f64::from(MATCH_MIN_SIZE))
}

/// A face's score for each candidate (an id and an example print each; an id may have many): the mean similarity
/// of its [`TOP_K`] closest examples, best first.
pub fn scores<'a>(
    candidates: impl IntoIterator<Item = (i64, &'a [f32])>,
    v: &[f32],
) -> Vec<(i64, f32)> {
    let mut all: std::collections::BTreeMap<i64, Vec<f32>> = std::collections::BTreeMap::new();
    for (id, print) in candidates {
        all.entry(id).or_default().push(cosine(print, v));
    }
    let mut out: Vec<(i64, f32)> = all
        .into_iter()
        .map(|(id, mut sims)| {
            sims.sort_by(|a, b| b.total_cmp(a));
            sims.truncate(TOP_K);
            (id, sims.iter().sum::<f32>() / sims.len().max(1) as f32)
        })
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// The person a face is (id, score): the best [`scores`] at or above `at`, leaving out the ids in `taken` (two faces
/// in one picture are never the same person), and at least [`MARGIN`] ahead of the next person. None when it's
/// unsure.
pub fn best_person<'a>(
    candidates: impl IntoIterator<Item = (i64, &'a [f32])>,
    v: &[f32],
    taken: &[i64],
    at: f32,
) -> Option<(i64, f32)> {
    let ranked: Vec<(i64, f32)> = scores(candidates, v)
        .into_iter()
        .filter(|(id, _)| !taken.contains(id))
        .collect();
    let (id, best) = *ranked.first()?;
    let next = ranked.get(1).map_or(f32::MIN, |r| r.1);
    (best >= at && best - next >= MARGIN).then_some((id, best))
}

/// Groups prints: each joins the group whose mean print is most like it, at or above `at`, else starts its own;
/// prints from one picture (same `picture`) never share a group. Comparing with a group's mean, not its closest
/// member, keeps a chain of lookalikes (A like B like C) from becoming one group. The group of each, numbered from 1
/// in order.
pub fn group(prints: &[(i64, Vec<f32>)], at: f32) -> Vec<i64> {
    let mut groups: Vec<i64> = Vec::with_capacity(prints.len());
    let mut sums: Vec<Vec<f32>> = Vec::new();
    for (i, (picture, v)) in prints.iter().enumerate() {
        let taken: Vec<i64> = prints[..i]
            .iter()
            .zip(&groups)
            .filter(|((p, _), _)| p == picture)
            .map(|(_, g)| *g)
            .collect();
        let found = nearest_group(&sums, v, &taken, at);
        match found {
            Some(g) => {
                add_to(&mut sums[(g - 1) as usize], v);
                groups.push(g);
            }
            None => {
                sums.push(v.clone());
                groups.push(sums.len() as i64);
            }
        }
    }
    groups
}

/// The group (numbered from 1, its prints summed in `sums`) whose mean is most like `v`, at or above `at`, not one
/// of `taken`.
fn nearest_group(sums: &[Vec<f32>], v: &[f32], taken: &[i64], at: f32) -> Option<i64> {
    sums.iter()
        .enumerate()
        .map(|(n, sum)| (n as i64 + 1, cosine(sum, v)))
        .filter(|(g, s)| !taken.contains(g) && *s >= at)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(g, _)| g)
}

fn add_to(sum: &mut Vec<f32>, v: &[f32]) {
    if sum.len() != v.len() {
        *sum = v.to_vec();
        return;
    }
    sum.iter_mut().zip(v).for_each(|(s, x)| *s += x);
}

/// The mean of the prints, made unit length; None when there are none (prints of another length are left out).
pub fn mean(prints: &[Vec<f32>]) -> Option<Vec<f32>> {
    let dim = prints.first()?.len();
    let mut sum = vec![0.0f32; dim];
    for p in prints.iter().filter(|p| p.len() == dim) {
        sum.iter_mut().zip(p).for_each(|(s, x)| *s += x);
    }
    Some(normalize(sum))
}

/// The variance of the 4-neighbour Laplacian: how much fine detail (focus) a picture has.
pub fn laplacian_variance(g: &GrayImage) -> f32 {
    let (w, h) = g.dimensions();
    if w < 3 || h < 3 {
        return 0.0;
    }
    let px = |x: u32, y: u32| f32::from(g.get_pixel(x, y)[0]);
    let (mut sum, mut sq, mut n) = (0.0f64, 0.0f64, 0.0f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let l = f64::from(
                px(x - 1, y) + px(x + 1, y) + px(x, y - 1) + px(x, y + 1) - 4.0 * px(x, y),
            );
            sum += l;
            sq += l * l;
            n += 1.0;
        }
    }
    let mean = sum / n;
    (sq / n - mean * mean) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_dimensions_cap_the_longest_side_and_round_to_strides() {
        assert_eq!(input_dimensions(1920, 1080, 640), (640, 384));
        assert_eq!(input_dimensions(100, 50, 640), (128, 64));
        assert_eq!(input_dimensions(0, 0, 640), (32, 32));
    }

    /// YuNet's outputs for a 64 × 32 input with one confident cell (stride 16, row 1, col 2).
    pub(crate) fn one_face_outputs() -> Vec<Vec<f32>> {
        let cells = [32, 8, 2];
        let mut data: Vec<Vec<f32>> = Vec::new();
        for per in [1, 1, 4, 10] {
            for c in cells {
                data.push(vec![0.0; c * per]);
            }
        }
        data[1][6] = 0.9;
        data[4][6] = 1.0;
        data[7][6 * 4..6 * 4 + 4].copy_from_slice(&[0.5, 0.5, 0.0, 0.0]);
        data[10][60..70].copy_from_slice(&[0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.0, 1.0, 1.0, 1.0]);
        data
    }

    #[test]
    fn decode_places_one_confident_cell_with_its_landmarks() {
        let data = one_face_outputs();
        let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        let found = decode(&refs, 64, 32, 0.5).unwrap();
        assert_eq!(found.len(), 1);
        let d = &found[0];
        assert!((d.score - 0.9f32.sqrt()).abs() < 1e-6);
        assert_eq!((d.x, d.y, d.width, d.height), (32.0, 16.0, 16.0, 16.0));
        assert_eq!(d.landmarks[0], (32.0, 16.0));
        assert_eq!(d.landmarks[2], (40.0, 24.0));
        assert!(decode(&refs, 64, 32, 0.99).unwrap().is_empty());
        assert!(decode(&[&[0.0]], 32, 32, 0.5).is_err());
    }

    #[test]
    fn overlapping_faces_keep_the_most_certain() {
        let f = |x: f32, score: f32| Found {
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            score,
            landmarks: [(0.0, 0.0); 5],
        };
        let kept = nms(vec![f(0.0, 0.7), f(1.0, 0.9), f(50.0, 0.8)], 0.3);
        assert_eq!(
            kept.iter().map(|k| k.score).collect::<Vec<_>>(),
            vec![0.9, 0.8]
        );
    }

    #[test]
    fn the_template_is_frontal_and_a_turned_or_tilted_face_is_not() {
        let p = pose(&TEMPLATE);
        assert!(
            p.yaw.abs() < 3.0 && p.roll.abs() < 1.0 && p.pitch.abs() < 5.0,
            "{p:?}"
        );
        // the nose pushed toward the picture's right: turned right
        let mut turned = TEMPLATE;
        turned[2].0 += 14.0;
        assert!(pose(&turned).yaw > FRONTAL_DEG, "{:?}", pose(&turned));
        // the whole face rotated 30 degrees clockwise: rolled, still frontal
        let (c, s) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
        let rolled = TEMPLATE.map(|(x, y)| (x * c - y * s, x * s + y * c));
        let p = pose(&rolled);
        assert!((p.roll - 30.0).abs() < 0.5 && p.yaw.abs() < 3.0, "{p:?}");
    }

    #[test]
    fn a_crop_of_the_template_is_the_picture_itself() {
        let image = RgbImage::from_fn(112, 112, |x, y| Rgb([x as u8, y as u8, 7]));
        let crop = aligned_crop(&image, &TEMPLATE).unwrap();
        assert_eq!(crop.get_pixel(40, 90), &Rgb([40, 90, 7]));
        assert!(Similarity::estimate(&[(1.0, 1.0); 5], &TEMPLATE).is_none());
    }

    #[test]
    fn prints_match_the_closest_person_not_taken_and_group_by_picture() {
        let a = normalize(vec![1.0, 0.0, 0.0]);
        let b = normalize(vec![0.0, 1.0, 0.0]);
        let a2 = normalize(vec![0.9, 0.1, 0.0]);
        assert!((cosine(&a, &a) - 1.0).abs() < 1e-6 && cosine(&a, &b).abs() < 1e-6);
        let people = [(7, a.as_slice()), (8, b.as_slice())];
        assert_eq!(best_match(people, &a2, &[], NAME_AT).map(|m| m.0), Some(7));
        assert_eq!(best_match(people, &a2, &[7], NAME_AT), None);
        // two near-identical faces in one picture stay apart; the same face in another picture joins its twin
        let groups = group(
            &[(1, a.clone()), (1, a2.clone()), (2, a2.clone()), (3, b)],
            GROUP_AT,
        );
        assert_eq!(groups, vec![1, 2, 2, 3]);
    }

    #[test]
    fn one_wrong_example_does_not_pull_a_stranger_in() {
        // Ali's three good examples, and one wrong one that is really a stranger's face (as a learnt match could be)
        let ali = [
            normalize(vec![1.0, 0.0, 0.0, 0.0]),
            normalize(vec![0.95, 0.1, 0.0, 0.0]),
            normalize(vec![0.9, 0.0, 0.1, 0.0]),
            normalize(vec![0.0, 0.0, 0.0, 1.0]),
        ];
        let stranger = normalize(vec![0.05, 0.0, 0.0, 1.0]);
        let people: Vec<(i64, &[f32])> = ali.iter().map(|p| (7, p.as_slice())).collect();
        // the nearest example alone would take her for Ali, at 0.99
        assert!(best_match(people.clone(), &stranger, &[], NAME_AT).is_some());
        // the mean of Ali's three closest doesn't
        assert_eq!(best_person(people.clone(), &stranger, &[], NAME_AT), None);
        let ali_again = normalize(vec![0.97, 0.05, 0.05, 0.0]);
        assert_eq!(
            best_person(people, &ali_again, &[], NAME_AT).map(|m| m.0),
            Some(7)
        );
    }

    #[test]
    fn a_face_as_close_to_two_people_is_left_unsure() {
        let a = normalize(vec![1.0, 0.2, 0.0]);
        let b = normalize(vec![1.0, -0.2, 0.0]);
        let between = normalize(vec![1.0, 0.0, 0.0]);
        let people = [(1, a.as_slice()), (2, b.as_slice())];
        assert_eq!(best_person(people, &between, &[], NAME_AT), None);
        // one of them already taken in the picture: the other is clear
        assert_eq!(
            best_person(people, &between, &[1], NAME_AT).map(|m| m.0),
            Some(2)
        );
    }

    #[test]
    fn small_blurred_or_turned_faces_are_not_good_enough() {
        let q = |sharp: bool, frontal: bool, size: f64| json!({"quality": {"sharp": sharp, "frontal": frontal, "size": size}});
        assert!(good_enough(&q(true, true, 80.0)));
        assert!(!good_enough(&q(true, true, 24.0)));
        assert!(!good_enough(&q(false, true, 80.0)));
        assert!(!good_enough(&q(true, false, 80.0)));
        // measured straight from image.faces, and nothing measured
        assert!(good_enough(
            &json!({"sharp": true, "frontal": true, "size": 64.0})
        ));
        assert!(good_enough(&Json::Null) && good_enough(&json!({"quality": null})));
    }

    #[test]
    fn a_chain_of_lookalikes_is_not_one_group() {
        // each print is close to the one before, but the last is far from the first
        let chain: Vec<(i64, Vec<f32>)> = (0..6)
            .map(|i| {
                let a = (i as f32) * 0.35;
                (i64::from(i), normalize(vec![a.cos(), a.sin(), 0.0]))
            })
            .collect();
        let groups = group(&chain, 0.9);
        assert!(groups.iter().max().copied().unwrap_or(0) >= 3, "{groups:?}");
        assert_ne!(groups[0], groups[5]);
    }

    #[test]
    fn detail_is_sharper_than_flat() {
        let flat = GrayImage::from_pixel(32, 32, image::Luma([128]));
        let checks = GrayImage::from_fn(32, 32, |x, y| {
            image::Luma([if (x + y) % 2 == 0 { 0 } else { 255 }])
        });
        assert_eq!(laplacian_variance(&flat), 0.0);
        assert!(laplacian_variance(&checks) > SHARP);
    }

    #[test]
    fn detect_runs_the_model_and_maps_faces_back_to_the_picture() {
        crate::infer::set_runner(Box::new(|id, inputs| {
            assert_eq!(id, MODEL);
            assert_eq!(inputs[0].shape, vec![1, 3, 32, 64]);
            Ok(one_face_outputs()
                .into_iter()
                .map(|d| Tensor::new(vec![d.len()], d))
                .collect())
        }));
        // a 128 × 64 picture is halved to the 64 × 32 input: the face comes back twice as large
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(128, 64, Rgb([90, 90, 90])));
        let opts = Options {
            input_size: 64,
            ..Options::default()
        };
        let faces = detect(&img, &opts).unwrap();
        assert_eq!(faces.len(), 1);
        assert_eq!((faces[0].x, faces[0].width), (64.0, 32.0));
        let item = faces[0].item(128, 64);
        assert_eq!(item["label"], "face");
        assert_eq!(item["box"], json!([0.5, 0.5, 0.25, 0.5]));
        assert!(item["pose"]["yaw"].is_number() && item["quality"]["frontal"].is_boolean());
    }
}
