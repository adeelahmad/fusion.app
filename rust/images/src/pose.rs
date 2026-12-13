//! Body pose (ADR-088): 17 points on each person in a picture (nose, eyes, ears, shoulders, elbows, wrists, hips,
//! knees, ankles), with ViTPose base (Apache-2.0, trained on COCO), quantized, through [`infer`]. Top-down: the
//! people are found first (YOLOX's `person`, [`crate::objects::detect`]), each box is cut out at ViTPose's 192 × 256
//! and its 17 heatmaps read back into the picture. Where a body's parts are, never who the person is or anything
//! about them.

use image::{DynamicImage, RgbImage};
use serde_json::{Value as Json, json};

use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The model's id for [`infer::run`].
pub const MODEL: &str = "vitpose";
/// The name its results are stored under.
pub const MODEL_NAME: &str = "vitpose-base-simple-q";
/// A person box at least this sure is posed.
pub const PERSON_AT: f32 = 0.5;
/// A point at least this sure is kept as seen.
pub const POINT_AT: f32 = 0.3;

/// The 17 points, COCO's order.
pub const POINTS: [&str; 17] = [
    "nose",
    "left eye",
    "right eye",
    "left ear",
    "right ear",
    "left shoulder",
    "right shoulder",
    "left elbow",
    "right elbow",
    "left wrist",
    "right wrist",
    "left hip",
    "right hip",
    "left knee",
    "right knee",
    "left ankle",
    "right ankle",
];

/// The lines between points that draw a skeleton (pairs of [`POINTS`] indexes).
pub const SKELETON: [(usize, usize); 16] = [
    (15, 13),
    (13, 11),
    (16, 14),
    (14, 12),
    (11, 12),
    (5, 11),
    (6, 12),
    (5, 6),
    (5, 7),
    (6, 8),
    (7, 9),
    (8, 10),
    (0, 1),
    (0, 2),
    (1, 3),
    (2, 4),
];

const IN_W: usize = 192;
const IN_H: usize = 256;
const MAP_W: usize = 48;
const MAP_H: usize = 64;
/// The person box is grown by this much before it is cut out (ViTPose's padding).
const PAD: f32 = 1.25;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// A person's body: the box they were found in (the picture's pixels), how sure, and the 17 points (x, y in the
/// picture's pixels, how sure).
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    pub points: [(f32, f32, f32); 17],
}

impl Body {
    /// How many points are seen (at least [`POINT_AT`]).
    pub fn seen(&self) -> usize {
        self.points.iter().filter(|p| p.2 >= POINT_AT).count()
    }

    /// The body as a result item (ADR-044): label `person`, its box normalised to the picture, and each point seen
    /// (normalised, with how sure).
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let r = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        let points: serde_json::Map<String, Json> = POINTS
            .iter()
            .zip(&self.points)
            .filter(|(_, p)| p.2 >= POINT_AT)
            .map(|(name, p)| ((*name).to_string(), json!([r(p.0 / w), r(p.1 / h), r(p.2)])))
            .collect();
        json!({
            "label": "person",
            "confidence": r(self.score),
            "box": [r(self.x / w), r(self.y / h), r(self.width / w), r(self.height / h)],
            "points": points,
        })
    }
}

/// Where a box is cut out from: its centre and the size of the region (ViTPose's aspect, 3:4, grown by [`PAD`]).
fn region(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let aspect = IN_W as f32 / IN_H as f32;
    let (mut rw, mut rh) = (w.max(1.0), h.max(1.0));
    if rw > aspect * rh {
        rh = rw / aspect;
    } else {
        rw = rh * aspect;
    }
    (cx, cy, rw * PAD, rh * PAD)
}

fn sample(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    // bilinear; outside the picture is black (OpenCV's warpAffine with a constant border)
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (x0, y0) = (x.floor() as i64, y.floor() as i64);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let mut out = [0.0f32; 3];
    for (dx, dy, k) in [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ] {
        let (px, py) = (x0 + dx, y0 + dy);
        if px < 0 || py < 0 || px >= w || py >= h || k == 0.0 {
            continue;
        }
        let p = img.get_pixel(px as u32, py as u32).0;
        for c in 0..3 {
            out[c] += k * f32::from(p[c]);
        }
    }
    out
}

/// The box cut out as ViTPose takes it (NCHW, 192 × 256, normalised), and where it came from.
pub fn crop(img: &RgbImage, x: f32, y: f32, w: f32, h: f32) -> (Vec<f32>, (f32, f32, f32, f32)) {
    let reg = region(x, y, w, h);
    let (cx, cy, rw, rh) = reg;
    let plane = IN_W * IN_H;
    let mut out = vec![0.0f32; 3 * plane];
    for v in 0..IN_H {
        for u in 0..IN_W {
            let sx = (u as f32 - IN_W as f32 / 2.0) * rw / IN_W as f32 + cx;
            let sy = (v as f32 - IN_H as f32 / 2.0) * rh / IN_H as f32 + cy;
            let p = sample(img, sx, sy);
            for c in 0..3 {
                out[c * plane + v * IN_W + u] = (p[c] / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    (out, reg)
}

/// The 17 heatmaps (`17 × 64 × 48`) read back into the picture: each point at its map's peak, nudged a quarter cell
/// toward the higher neighbour, how sure being the peak's height.
pub fn points(maps: &[f32], reg: (f32, f32, f32, f32)) -> Result<[(f32, f32, f32); 17]> {
    let cell = MAP_W * MAP_H;
    if maps.len() < 17 * cell {
        return Err(Error::unreadable(format!(
            "the pose model gave {} numbers, not 17 heatmaps of {MAP_H} × {MAP_W}",
            maps.len()
        )));
    }
    let (cx, cy, rw, rh) = reg;
    let mut out = [(0.0f32, 0.0f32, 0.0f32); 17];
    for (j, slot) in out.iter_mut().enumerate() {
        let m = &maps[j * cell..(j + 1) * cell];
        let (best, score) =
            m.iter().enumerate().fold(
                (0usize, f32::MIN),
                |a, (i, &v)| if v > a.1 { (i, v) } else { a },
            );
        let (ix, iy) = (best % MAP_W, best / MAP_W);
        let at = |x: usize, y: usize| m[y * MAP_W + x];
        // (f32::signum gives 1 for 0: an even slope moves nothing)
        let nudge = |d: f32| {
            if d > 0.0 {
                0.25
            } else if d < 0.0 {
                -0.25
            } else {
                0.0
            }
        };
        let mut px = ix as f32;
        let mut py = iy as f32;
        if ix > 0 && ix + 1 < MAP_W {
            px += nudge(at(ix + 1, iy) - at(ix - 1, iy));
        }
        if iy > 0 && iy + 1 < MAP_H {
            py += nudge(at(ix, iy + 1) - at(ix, iy - 1));
        }
        *slot = (
            px * rw / MAP_W as f32 + cx - rw / 2.0,
            py * rh / MAP_H as f32 + cy - rh / 2.0,
            if score.is_finite() {
                score.clamp(0.0, 1.0)
            } else {
                0.0
            },
        );
    }
    Ok(out)
}

/// The pose of each person box given (x, y, width, height, how sure, in the picture's pixels).
pub fn estimate(img: &DynamicImage, people: &[(f32, f32, f32, f32, f32)]) -> Result<Vec<Body>> {
    let rgb = img.to_rgb8();
    let mut out = Vec::with_capacity(people.len());
    for &(x, y, w, h, score) in people {
        let (px, reg) = crop(&rgb, x, y, w, h);
        let got = infer::run(MODEL, vec![Tensor::new(vec![1, 3, IN_H, IN_W], px)])?;
        let maps = got
            .iter()
            .find(|t| t.name == "heatmaps")
            .or_else(|| got.first())
            .ok_or_else(|| Error::unreadable("the pose model gave nothing back"))?;
        out.push(Body {
            x,
            y,
            width: w,
            height: h,
            score,
            points: points(&maps.data, reg)?,
        });
    }
    Ok(out)
}

/// The people in a picture (YOLOX's `person`, at least `at` sure, the `most` biggest) and their poses.
pub fn detect(img: &DynamicImage, at: f32, most: usize) -> Result<Vec<Body>> {
    let mut people: Vec<(f32, f32, f32, f32, f32)> = crate::objects::detect(img, at)?
        .into_iter()
        .filter(|o| o.label == "person")
        .map(|o| (o.x, o.y, o.width, o.height, o.score))
        .collect();
    people.sort_by(|a, b| (b.2 * b.3).total_cmp(&(a.2 * a.3)));
    people.truncate(most.max(1));
    estimate(img, &people)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_grown_to_three_by_four() {
        let (cx, cy, rw, rh) = region(100.0, 50.0, 60.0, 200.0);
        assert_eq!((cx, cy), (130.0, 150.0));
        assert!((rw / rh - 0.75).abs() < 1e-4);
        assert!((rh - 250.0).abs() < 1e-3);
    }

    #[test]
    fn a_heatmap_peak_comes_back_where_it_was() {
        // one peak per map at (24, 32), the middle: that's the region's centre
        let mut maps = vec![0.0f32; 17 * MAP_W * MAP_H];
        for j in 0..17 {
            maps[j * MAP_W * MAP_H + 32 * MAP_W + 24] = 0.9;
        }
        let reg = region(0.0, 0.0, 120.0, 160.0);
        let p = points(&maps, reg).unwrap();
        for (x, y, s) in p {
            assert!(
                (x - 60.0).abs() < 0.01 && (y - 80.0).abs() < 0.01,
                "{x} {y}"
            );
            assert!((s - 0.9).abs() < 1e-6);
        }
        assert!(points(&maps[..10], reg).is_err());
    }

    #[test]
    fn the_cut_out_is_normalised_and_black_outside() {
        let img = RgbImage::from_pixel(40, 40, image::Rgb([255, 255, 255]));
        let (px, _) = crop(&img, 0.0, 0.0, 40.0, 40.0);
        assert_eq!(px.len(), 3 * IN_W * IN_H);
        // the middle is white, a corner beyond the picture is black
        let mid = (IN_H / 2) * IN_W + IN_W / 2;
        assert!((px[mid] - (1.0 - MEAN[0]) / STD[0]).abs() < 1e-3);
        assert!((px[0] - (0.0 - MEAN[0]) / STD[0]).abs() < 1e-3);
    }

    #[test]
    fn an_item_keeps_only_the_points_seen() {
        let mut pts = [(10.0, 20.0, 0.9); 17];
        pts[0].2 = 0.1;
        let b = Body {
            x: 0.0,
            y: 0.0,
            width: 50.0,
            height: 100.0,
            score: 0.8,
            points: pts,
        };
        let it = b.item(100, 200);
        assert_eq!(it["label"], "person");
        assert!(it["points"].get("nose").is_none());
        assert_eq!(it["points"]["left eye"], json!([0.1, 0.1, 0.9]));
        assert_eq!(b.seen(), 16);
    }
}
