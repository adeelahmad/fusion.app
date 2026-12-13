//! Where each face is looking (ADR-088): its gaze as two angles, with MobileGaze's MobileOne-S0 (MIT, trained on
//! Gaze360), through [`infer`]. The faces come from YuNet ([`crate::faces::detect`]); each face's box is cut out,
//! read at 448 × 448, and its yaw and pitch decoded from 90 bins of 4°. From those, in the picture's own terms: at
//! the camera, to the picture's left or right, up or down, or away; and which other face in the picture, if any,
//! the gaze points at (who looks at whom). Only the direction of a look: never who the person is, nor how they feel.

use image::DynamicImage;
use image::imageops::FilterType;
use serde_json::{Value as Json, json};

use crate::faces::{self, Face};
use crate::infer::{self, Tensor};
use crate::{Error, Result};

/// The model's id for [`infer::run`].
pub const MODEL: &str = "gaze";
/// The name its results are stored under.
pub const MODEL_NAME: &str = "mobilegaze-mobileone-s0";
/// Within this many degrees of straight ahead, both ways, a face looks at the camera.
pub const AT_CAMERA_DEG: f32 = 12.0;

const SIDE: u32 = 448;
const BINS: usize = 90;
const BIN_DEG: f32 = 4.0;
const OFFSET_DEG: f32 = 180.0;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// One face's gaze.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub face: Face,
    /// Degrees: positive toward the picture's left (the subject's right).
    pub yaw: f32,
    /// Degrees: positive up.
    pub pitch: f32,
    /// The other face (its index in the list) the gaze points at, if any.
    pub at: Option<usize>,
}

impl Look {
    /// The gaze's direction in the picture: a unit step (x right, y down).
    pub fn direction(&self) -> (f32, f32) {
        direction(self.yaw, self.pitch)
    }

    /// Where it looks, in words: `at the camera`, `left`, `right`, `up`, `down`, `up left`..., or `away` (from the
    /// camera, beyond 90° either side). Left and right are the picture's.
    pub fn label(&self) -> &'static str {
        label(self.yaw, self.pitch)
    }

    /// The look as a result item (ADR-044): its words as the label, the face's box normalised, the angles, the
    /// direction in the picture and which face it looks at.
    pub fn item(&self, width: u32, height: u32) -> Json {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let r = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
        let r1 = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        let (dx, dy) = self.direction();
        let f = &self.face;
        json!({
            "label": self.label(),
            "confidence": r(f.score),
            "box": [r(f.x / w), r(f.y / h), r(f.width / w), r(f.height / h)],
            "yaw": r1(self.yaw),
            "pitch": r1(self.pitch),
            "direction": [r(dx), r(dy)],
            "at_camera": self.label() == "at the camera",
            "looks_at": self.at,
        })
    }
}

/// The gaze's direction in the picture from its angles (degrees): a unit step, x right, y down (MobileGaze's own
/// drawing: −sin(yaw)·cos(pitch), −sin(pitch)).
pub fn direction(yaw: f32, pitch: f32) -> (f32, f32) {
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    let (dx, dy) = (-y.sin() * p.cos(), -p.sin());
    let n = (dx * dx + dy * dy).sqrt();
    if n < 1e-6 {
        (0.0, 0.0)
    } else {
        (dx / n, dy / n)
    }
}

/// Where a gaze of these angles looks, in words (see [`Look::label`]).
pub fn label(yaw: f32, pitch: f32) -> &'static str {
    if yaw.abs() > 90.0 {
        return "away";
    }
    let side = if yaw > AT_CAMERA_DEG {
        "left"
    } else if yaw < -AT_CAMERA_DEG {
        "right"
    } else {
        ""
    };
    let tilt = if pitch > AT_CAMERA_DEG {
        "up"
    } else if pitch < -AT_CAMERA_DEG {
        "down"
    } else {
        ""
    };
    match (tilt, side) {
        ("", "") => "at the camera",
        ("", "left") => "left",
        ("", "right") => "right",
        ("up", "") => "up",
        ("down", "") => "down",
        ("up", "left") => "up left",
        ("up", "right") => "up right",
        ("down", "left") => "down left",
        _ => "down right",
    }
}

/// A face's box cut out as the model takes it: 448 × 448, normalised (ImageNet's), NCHW.
pub fn pixels(img: &DynamicImage, f: &Face) -> Vec<f32> {
    let (iw, ih) = (img.width(), img.height());
    let x0 = (f.x.max(0.0) as u32).min(iw.saturating_sub(1));
    let y0 = (f.y.max(0.0) as u32).min(ih.saturating_sub(1));
    let x1 = ((f.x + f.width).ceil().max(0.0) as u32).clamp(x0 + 1, iw.max(x0 + 1));
    let y1 = ((f.y + f.height).ceil().max(0.0) as u32).clamp(y0 + 1, ih.max(y0 + 1));
    let rgb = img
        .crop_imm(x0, y0, x1 - x0, y1 - y0)
        .resize_exact(SIDE, SIDE, FilterType::Triangle)
        .to_rgb8();
    let plane = (SIDE * SIDE) as usize;
    let mut out = vec![0.0f32; 3 * plane];
    for (x, y, p) in rgb.enumerate_pixels() {
        let at = (y * SIDE + x) as usize;
        for c in 0..3 {
            out[c * plane + at] = (f32::from(p.0[c]) / 255.0 - MEAN[c]) / STD[c];
        }
    }
    out
}

/// An angle (degrees) from its 90 bins' scores: the softmax's expected bin, × 4°, − 180°.
pub fn decode(logits: &[f32]) -> Result<f32> {
    if logits.len() != BINS {
        return Err(Error::unreadable(format!(
            "the gaze model gave {} bins, not {BINS}",
            logits.len()
        )));
    }
    let top = logits.iter().copied().fold(f32::MIN, f32::max);
    let e: Vec<f32> = logits.iter().map(|v| (v - top).exp()).collect();
    let sum: f32 = e.iter().sum::<f32>().max(f32::EPSILON);
    let bin: f32 = e.iter().enumerate().map(|(i, v)| i as f32 * v).sum::<f32>() / sum;
    Ok(bin * BIN_DEG - OFFSET_DEG)
}

/// Which other face (index) a face's gaze points at: the one whose box the ray from this face's centre, along the
/// gaze in the picture, meets first, within 10% of its own size; None when it meets none (or looks at the camera).
pub fn looks_at(faces: &[Face], i: usize, dir: (f32, f32)) -> Option<usize> {
    let me = faces.get(i)?;
    if dir == (0.0, 0.0) {
        return None;
    }
    let (ox, oy) = (me.x + me.width / 2.0, me.y + me.height / 2.0);
    let mut best: Option<(usize, f32)> = None;
    for (j, f) in faces.iter().enumerate() {
        if j == i {
            continue;
        }
        let grow = 0.1 * f.width.max(f.height);
        let (x0, y0, x1, y1) = (
            f.x - grow,
            f.y - grow,
            f.x + f.width + grow,
            f.y + f.height + grow,
        );
        // the ray against the box (slabs)
        let mut lo = 0.0f32;
        let mut hi = f32::MAX;
        let mut hit = true;
        for (o, d, a, b) in [(ox, dir.0, x0, x1), (oy, dir.1, y0, y1)] {
            if d.abs() < 1e-6 {
                if o < a || o > b {
                    hit = false;
                }
                continue;
            }
            let (t1, t2) = ((a - o) / d, (b - o) / d);
            lo = lo.max(t1.min(t2));
            hi = hi.min(t1.max(t2));
        }
        if hit && hi >= lo && hi > 0.0 && best.is_none_or(|(_, t)| lo < t) {
            best = Some((j, lo));
        }
    }
    best.map(|(j, _)| j)
}

/// The gaze of each face found in a picture (YuNet, its default options), and who looks at whom.
pub fn detect(img: &DynamicImage, most: usize) -> Result<Vec<Look>> {
    let mut found = faces::detect(img, &faces::Options::default())?;
    found.truncate(most.max(1));
    let mut looks = Vec::with_capacity(found.len());
    for f in &found {
        let side = SIDE as usize;
        let out = infer::run(
            MODEL,
            vec![Tensor::new(vec![1, 3, side, side], pixels(img, f))],
        )?;
        let get = |name: &str, n: usize| {
            out.iter()
                .find(|t| t.name == name)
                .or_else(|| out.get(n))
                .map(|t| t.data.as_slice())
                .ok_or_else(|| Error::unreadable("the gaze model gave nothing back"))
        };
        let yaw = decode(get("yaw", 0)?)?;
        let pitch = decode(get("pitch", 1)?)?;
        looks.push(Look {
            face: f.clone(),
            yaw,
            pitch,
            at: None,
        });
    }
    let dirs: Vec<(f32, f32)> = looks
        .iter()
        .map(|l| {
            if l.label() == "at the camera" || l.label() == "away" {
                (0.0, 0.0)
            } else {
                l.direction()
            }
        })
        .collect();
    for (i, (l, dir)) in looks.iter_mut().zip(dirs).enumerate() {
        l.at = looks_at(&found, i, dir);
    }
    Ok(looks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faces::{Pose, Quality};

    fn face(x: f32, y: f32) -> Face {
        Face {
            x,
            y,
            width: 40.0,
            height: 40.0,
            score: 0.9,
            landmarks: [(0.0, 0.0); 5],
            pose: Pose {
                yaw: 0.0,
                pitch: 0.0,
                roll: 0.0,
            },
            quality: Quality {
                sharpness: 100.0,
                sharp: true,
                frontal: true,
                size: 40.0,
            },
        }
    }

    #[test]
    fn bins_decode_to_degrees() {
        let mut l = vec![-50.0f32; 90];
        l[45] = 50.0;
        assert!(decode(&l).unwrap().abs() < 0.01);
        l[45] = -50.0;
        l[50] = 50.0;
        assert!((decode(&l).unwrap() - 20.0).abs() < 0.01);
        assert!(decode(&l[..10]).is_err());
    }

    #[test]
    fn angles_read_as_words_in_the_pictures_terms() {
        assert_eq!(label(0.0, 0.0), "at the camera");
        assert_eq!(label(30.0, 0.0), "left");
        assert_eq!(label(-30.0, -20.0), "down right");
        assert_eq!(label(0.0, 25.0), "up");
        assert_eq!(label(150.0, 0.0), "away");
        let (dx, dy) = direction(30.0, 0.0);
        assert!(
            dx < -0.9 && dy.abs() < 1e-6,
            "positive yaw looks to the picture's left"
        );
        let (_, dy) = direction(0.0, 30.0);
        assert!(dy < -0.9, "positive pitch looks up");
    }

    #[test]
    fn a_gaze_toward_another_face_names_it() {
        let faces = vec![face(0.0, 100.0), face(300.0, 100.0), face(0.0, 400.0)];
        // the first looks right (picture's right: negative yaw) at the second
        assert_eq!(looks_at(&faces, 0, direction(-60.0, 0.0)), Some(1));
        // and down at the third
        assert_eq!(looks_at(&faces, 0, direction(0.0, -60.0)), Some(2));
        // left at nothing
        assert_eq!(looks_at(&faces, 0, direction(60.0, 0.0)), None);
        assert_eq!(looks_at(&faces, 0, (0.0, 0.0)), None);
    }
}
