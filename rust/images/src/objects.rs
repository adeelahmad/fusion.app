//! Things in a picture (P10 pass 2, ADR-057), with boxes, through [`infer`](crate::infer):
//!
//! - [`detect`]: everyday objects of COCO's 80 kinds (person, car, cup, laptop...) with YOLOX-S (`yolox`, Apache-2.0).
//! - [`find`]: whatever a person names ("a red umbrella", "the whiteboard") with OWLv2 (`owlv2`, open vocabulary,
//!   Apache-2.0).
//!
//! Both give result items (ADR-044): `{label, confidence, box: [x, y, w, h]}`, the box as fractions of the picture.
//! Neither says anything about a person but that one is there.

use image::DynamicImage;
use image::imageops::FilterType;
use serde_json::{Value as Json, json};

use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The object model's id ([`infer::run`]).
pub const DETECT_MODEL: &str = "yolox";
/// How its results are named.
pub const DETECT_MODEL_NAME: &str = "yolox-s-2022nov";
/// The find model's id ([`infer::run_prompted`]).
pub const FIND_MODEL: &str = "owlv2";
pub const FIND_MODEL_NAME: &str = "owlv2-base16-ensemble-q";
/// YOLOX's input side.
pub const DETECT_SIDE: u32 = 640;
/// OWLv2's input side.
pub const FIND_SIDE: u32 = 960;
/// Default certainty to keep an object.
pub const DETECT_AT: f32 = 0.35;
/// Default certainty to keep a find (OWLv2's scores run low).
pub const FIND_AT: f32 = 0.15;
/// Boxes of one label that overlap more than this are one thing.
pub const OVERLAP: f32 = 0.5;

/// COCO's labels, in YOLOX's order (from anytopdf's `yolo.rs`).
pub const COCO: [&str; 80] = [
    "person",
    "bicycle",
    "car",
    "motorcycle",
    "airplane",
    "bus",
    "train",
    "truck",
    "boat",
    "traffic light",
    "fire hydrant",
    "stop sign",
    "parking meter",
    "bench",
    "bird",
    "cat",
    "dog",
    "horse",
    "sheep",
    "cow",
    "elephant",
    "bear",
    "zebra",
    "giraffe",
    "backpack",
    "umbrella",
    "handbag",
    "tie",
    "suitcase",
    "frisbee",
    "skis",
    "snowboard",
    "sports ball",
    "kite",
    "baseball bat",
    "baseball glove",
    "skateboard",
    "surfboard",
    "tennis racket",
    "bottle",
    "wine glass",
    "cup",
    "fork",
    "knife",
    "spoon",
    "bowl",
    "banana",
    "apple",
    "sandwich",
    "orange",
    "broccoli",
    "carrot",
    "hot dog",
    "pizza",
    "donut",
    "cake",
    "chair",
    "couch",
    "potted plant",
    "bed",
    "dining table",
    "toilet",
    "tv",
    "laptop",
    "mouse",
    "remote",
    "keyboard",
    "cell phone",
    "microwave",
    "oven",
    "toaster",
    "sink",
    "refrigerator",
    "book",
    "clock",
    "vase",
    "scissors",
    "teddy bear",
    "hair drier",
    "toothbrush",
];

/// One thing found: its label, how sure, and its box in the picture's pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub label: String,
    pub score: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Object {
    fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    fn iou(&self, o: &Object) -> f32 {
        let l = self.x.max(o.x);
        let t = self.y.max(o.y);
        let r = (self.x + self.width).min(o.x + o.width);
        let b = (self.y + self.height).min(o.y + o.height);
        let inter = (r - l).max(0.0) * (b - t).max(0.0);
        let union = self.area() + o.area() - inter;
        if union <= 0.0 { 0.0 } else { inter / union }
    }

    /// Clipped to a picture `w` × `h`; None when nothing of it is left.
    pub(crate) fn inside(mut self, w: f32, h: f32) -> Option<Object> {
        let (x0, y0) = (self.x.clamp(0.0, w), self.y.clamp(0.0, h));
        let (x1, y1) = (
            (self.x + self.width).clamp(0.0, w),
            (self.y + self.height).clamp(0.0, h),
        );
        (x1 > x0 && y1 > y0).then(|| {
            self.x = x0;
            self.y = y0;
            self.width = x1 - x0;
            self.height = y1 - y0;
            self
        })
    }

    /// The thing as a result item (ADR-044), its box normalised to a picture `width` × `height`.
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let r = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        json!({
            "label": self.label,
            "confidence": r(self.score),
            "box": [r(self.x / w), r(self.y / h), r(self.width / w), r(self.height / h)],
        })
    }
}

/// The most certain of overlapping boxes with the same label.
pub fn nms(mut found: Vec<Object>, iou: f32) -> Vec<Object> {
    found.retain(|d| d.score.is_finite());
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Object> = Vec::new();
    for c in found {
        if kept.iter().all(|k| k.label != c.label || k.iou(&c) <= iou) {
            kept.push(c);
        }
    }
    kept
}

/// How many of each label, most first (ties by name): the `objects` fact.
pub fn counts(found: &[Object]) -> Vec<(String, usize)> {
    let mut by: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for o in found {
        *by.entry(o.label.as_str()).or_default() += 1;
    }
    let mut out: Vec<(String, usize)> = by.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

// ------------------------------------------------------------------------------------------------ YOLOX

/// The picture as YOLOX takes it: scaled to fit 640 × 640 at the top left, the rest grey (114), 0-255 planes in
/// the order it was trained on (blue, green, red, as OpenCV reads pictures); and the scale used.
pub fn letterbox(img: &DynamicImage) -> (Vec<f32>, f32) {
    let side = DETECT_SIDE as f32;
    let (w, h) = (img.width().max(1) as f32, img.height().max(1) as f32);
    let k = (side / w).min(side / h);
    let (nw, nh) = (
        ((w * k) as u32).clamp(1, DETECT_SIDE),
        ((h * k) as u32).clamp(1, DETECT_SIDE),
    );
    let rgb = img.resize_exact(nw, nh, FilterType::Triangle).to_rgb8();
    let n = (DETECT_SIDE * DETECT_SIDE) as usize;
    let mut px = vec![114.0f32; 3 * n];
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * DETECT_SIDE + x) as usize;
        for c in 0..3 {
            px[c * n + at] = f32::from(p.0[2 - c]);
        }
    }
    (px, k)
}

/// YOLOX's raw output (`[1, 8400, 85]`: per cell of strides 8, 16 and 32, the box offsets, objectness and 80 class
/// scores) as objects in the input's pixels, certain at least `min_score`.
pub fn decode_yolox(out: &[f32], min_score: f32) -> Result<Vec<Object>> {
    const STRIDES: [usize; 3] = [8, 16, 32];
    let side = DETECT_SIDE as usize;
    let rows: usize = STRIDES.iter().map(|s| (side / s) * (side / s)).sum();
    let width = 5 + COCO.len();
    if out.len() != rows * width {
        return Err(Error::unreadable(format!(
            "the object model gave {} numbers, not YOLOX's {rows} × {width}",
            out.len()
        )));
    }
    let mut found = Vec::new();
    let mut row = 0;
    for s in STRIDES {
        let cells = side / s;
        for gy in 0..cells {
            for gx in 0..cells {
                let d = &out[row * width..(row + 1) * width];
                row += 1;
                let (best, cls) =
                    d[5..]
                        .iter()
                        .enumerate()
                        .fold(
                            (0usize, f32::MIN),
                            |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc },
                        );
                let score = d[4] * cls;
                if !score.is_finite() || score < min_score {
                    continue;
                }
                let sf = s as f32;
                let (cx, cy) = ((d[0] + gx as f32) * sf, (d[1] + gy as f32) * sf);
                let (bw, bh) = (d[2].exp() * sf, d[3].exp() * sf);
                found.push(Object {
                    label: COCO[best].to_string(),
                    score,
                    x: cx - bw / 2.0,
                    y: cy - bh / 2.0,
                    width: bw,
                    height: bh,
                });
            }
        }
    }
    Ok(found)
}

/// Everyday objects in a picture, the most certain first, certain at least `min_score`.
pub fn detect(img: &DynamicImage, min_score: f32) -> Result<Vec<Object>> {
    let (px, k) = letterbox(img);
    let side = DETECT_SIDE as usize;
    let out = infer::run(DETECT_MODEL, vec![Tensor::new(vec![1, 3, side, side], px)])?;
    let first = out
        .first()
        .ok_or_else(|| Error::unreadable("the object model gave nothing back"))?;
    let (w, h) = (img.width() as f32, img.height() as f32);
    let found = decode_yolox(&first.data, min_score)?
        .into_iter()
        .filter_map(|mut o| {
            o.x /= k;
            o.y /= k;
            o.width /= k;
            o.height /= k;
            o.inside(w, h)
        })
        .collect();
    Ok(nms(found, OVERLAP))
}

/// Which model looks for everyday objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detector {
    /// YOLOX-S, the one used unless another is picked.
    Yolox,
    /// RF-DETR Nano: better on small, crowded and half-hidden things.
    RfDetr,
    /// EfficientDet-Lite0: small and quick.
    EfficientDet,
}

impl Detector {
    pub fn named(s: &str) -> Detector {
        match s {
            "rf-detr" => Detector::RfDetr,
            "efficientdet" => Detector::EfficientDet,
            _ => Detector::Yolox,
        }
    }

    /// The name its results are stored under.
    pub fn model_name(self) -> &'static str {
        match self {
            Detector::Yolox => DETECT_MODEL_NAME,
            Detector::RfDetr => "rf-detr-nano-384",
            Detector::EfficientDet => "efficientdet-lite0",
        }
    }

    /// Everyday objects in a picture, the most certain first, certain at least `min_score`.
    pub fn detect(self, img: &DynamicImage, min_score: f32) -> Result<Vec<Object>> {
        match self {
            Detector::Yolox => detect(img, min_score),
            Detector::RfDetr => crate::mediapipe::things::rf_detr(img, min_score),
            Detector::EfficientDet => crate::mediapipe::things::efficient_det(img, min_score),
        }
    }
}

// ------------------------------------------------------------------------------------------------ OWLv2

const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_6, 0.275_777_1];

/// The picture as OWLv2 takes it: padded to a square at the bottom and right with grey, scaled to 960, normalised as
/// CLIP; and the square's side in the picture's pixels.
pub fn owl_pixels(img: &DynamicImage) -> (Vec<f32>, f32) {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let side = w.max(h);
    let k = FIND_SIDE as f32 / side as f32;
    let (nw, nh) = (
        ((w as f32 * k).round() as u32).clamp(1, FIND_SIDE),
        ((h as f32 * k).round() as u32).clamp(1, FIND_SIDE),
    );
    let rgb = img.resize_exact(nw, nh, FilterType::Triangle).to_rgb8();
    let n = (FIND_SIDE * FIND_SIDE) as usize;
    let mut px = Vec::with_capacity(3 * n);
    for c in 0..3 {
        let grey = (0.5 - MEAN[c]) / STD[c];
        px.extend(std::iter::repeat_n(grey, n));
    }
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * FIND_SIDE + x) as usize;
        for c in 0..3 {
            px[c * n + at] = (f32::from(p.0[c]) / 255.0 - MEAN[c]) / STD[c];
        }
    }
    (px, side as f32)
}

/// OWLv2's `logits` (`[1, boxes, queries]`) and `pred_boxes` (`[1, boxes, 4]`, centre and size as fractions of the
/// square) as finds in a square of `side` pixels: each box its best query, kept at `min_score`.
pub fn decode_owl(
    logits: &[f32],
    boxes: &[f32],
    queries: &[String],
    side: f32,
    min_score: f32,
) -> Result<Vec<Object>> {
    let q = queries.len().max(1);
    let n = boxes.len() / 4;
    if !boxes.len().is_multiple_of(4) || logits.len() != n * q {
        return Err(Error::unreadable(format!(
            "the find model gave {} scores for {n} boxes and {q} things",
            logits.len()
        )));
    }
    let sigmoid = |v: f32| 1.0 / (1.0 + (-v).exp());
    let mut found = Vec::new();
    for i in 0..n {
        let row = &logits[i * q..(i + 1) * q];
        let (best, v) =
            row.iter().enumerate().fold(
                (0usize, f32::MIN),
                |acc, (j, &v)| if v > acc.1 { (j, v) } else { acc },
            );
        let score = sigmoid(v);
        if !score.is_finite() || score < min_score {
            continue;
        }
        let b = &boxes[i * 4..i * 4 + 4];
        let (cx, cy, bw, bh) = (b[0] * side, b[1] * side, b[2] * side, b[3] * side);
        found.push(Object {
            label: queries.get(best).cloned().unwrap_or_default(),
            score,
            x: cx - bw / 2.0,
            y: cy - bh / 2.0,
            width: bw,
            height: bh,
        });
    }
    Ok(found)
}

/// What the words name, found in a picture, the most certain first, certain at least `min_score`. Each query is
/// one thing ("a red umbrella"); at most 16 words of it are read.
pub fn find(img: &DynamicImage, queries: &[String], min_score: f32) -> Result<Vec<Object>> {
    let queries: Vec<String> = queries
        .iter()
        .map(|q| q.trim().to_string())
        .filter(|q| !q.is_empty())
        .collect();
    if queries.is_empty() {
        return Ok(Vec::new());
    }
    let (px, side) = owl_pixels(img);
    let s = FIND_SIDE as usize;
    let mut t = Tensor::new(vec![1, 3, s, s], px);
    t.name = "pixel_values".into();
    let out = infer::run_prompted(FIND_MODEL, &queries, vec![t])?;
    let by = |name: &str| {
        out.iter()
            .find(|o| o.name == name)
            .ok_or_else(|| Error::unreadable(format!("the find model gave no {name}")))
    };
    let (logits, boxes) = (by("logits")?, by("pred_boxes")?);
    let (w, h) = (img.width() as f32, img.height() as f32);
    let found = decode_owl(&logits.data, &boxes.data, &queries, side, min_score)?
        .into_iter()
        .filter_map(|o| o.inside(w, h))
        .collect();
    Ok(nms(found, 0.3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(label: &str, score: f32, x: f32) -> Object {
        Object {
            label: label.into(),
            score,
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        }
    }

    #[test]
    fn overlapping_boxes_of_one_label_are_one_thing() {
        let kept = nms(
            vec![
                obj("cup", 0.5, 1.0),
                obj("cup", 0.9, 0.0),
                obj("dog", 0.4, 0.0),
                obj("cup", 0.7, 50.0),
            ],
            0.5,
        );
        let got: Vec<(&str, f32)> = kept.iter().map(|o| (o.label.as_str(), o.score)).collect();
        assert_eq!(got, [("cup", 0.9), ("cup", 0.7), ("dog", 0.4)]);
        assert_eq!(
            counts(&kept),
            [("cup".to_string(), 2), ("dog".to_string(), 1)]
        );
        assert_eq!(
            kept[0].item(20, 40),
            json!({"label": "cup", "confidence": 0.9, "box": [0.0, 0.0, 0.5, 0.25]})
        );
    }

    #[test]
    fn yolox_cells_are_decoded_on_their_grid() {
        let rows = 80 * 80 + 40 * 40 + 20 * 20;
        let mut out = vec![0.0f32; rows * 85];
        // stride 16, cell (x 2, y 1): a dog of 32 × 16 px centred on (40, 24)
        let row = 80 * 80 + 40 + 2;
        let d = &mut out[row * 85..(row + 1) * 85];
        d[..5].copy_from_slice(&[0.5, 0.5, 2f32.ln(), 0.0, 0.9]);
        d[5 + 16] = 0.8;
        let found = decode_yolox(&out, 0.35).unwrap();
        assert_eq!(found.len(), 1);
        let o = &found[0];
        assert_eq!(o.label, "dog");
        assert!((o.score - 0.72).abs() < 1e-6);
        assert!(
            (o.x - 24.0).abs() < 1e-4 && (o.y - 16.0).abs() < 1e-4,
            "{o:?}"
        );
        assert!((o.width - 32.0).abs() < 1e-4 && (o.height - 16.0).abs() < 1e-4);
        assert!(decode_yolox(&out[1..], 0.35).is_err());
    }

    #[test]
    fn a_wide_picture_is_letterboxed_at_the_top() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            320,
            160,
            image::Rgb([200, 10, 10]),
        ));
        let (px, k) = letterbox(&img);
        assert_eq!(k, 2.0);
        let n = 640 * 640;
        assert_eq!((px[0], px[n], px[2 * n]), (10.0, 10.0, 200.0));
        // below the picture: grey
        assert_eq!(px[400 * 640], 114.0);
    }

    #[test]
    fn owl_boxes_take_their_best_query() {
        let queries = vec!["a cat".to_string(), "a hat".to_string()];
        let logits = [-5.0, 3.0, -5.0, -5.0];
        let boxes = [0.5, 0.25, 0.2, 0.1, 0.1, 0.1, 0.1, 0.1];
        let found = decode_owl(&logits, &boxes, &queries, 200.0, 0.15).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "a hat");
        assert!((found[0].x - 80.0).abs() < 1e-4 && (found[0].y - 40.0).abs() < 1e-4);
        assert!(decode_owl(&logits[..3], &boxes, &queries, 200.0, 0.1).is_err());
        let (px, side) = owl_pixels(&DynamicImage::ImageRgb8(image::RgbImage::new(10, 20)));
        assert_eq!((px.len(), side), (3 * 960 * 960, 20.0));
    }
}
