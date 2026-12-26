//! Google's MediaPipe models (ADR-135, Apache-2.0) and the steps around them, each checked against the results
//! MediaPipe's own tests expect: finding hands, faces and bodies ([`detect`]), the turned square cut out around each
//! ([`Region`]), and the points read back into the picture.
//!
//! - [`hands`]: 21 points on each hand, left or right, and eight gestures.
//! - [`face`]: 478 points on each face, how the head is turned, and (only when asked) how far each part of the face
//!   is moved. Movements are shapes, not moods.
//! - [`body`]: 33 points on each body in the picture and in metres, with a cut-out of each person.
//! - [`cutouts`]: people, hair, clothes and twenty everyday things cut out; a thing cut out from strokes over it.
//! - [`track`]: a cut-out followed from frame to frame (EdgeTAM).
//! - [`things`]: everyday objects with their boxes, two more ways.
//! - [`whole`]: each person's body, hands and face together.
//! - [`behind`]: what is behind a cut-out cleared, blurred or painted over (no model).
//! - [`classes`]: what a picture shows (1,000 ImageNet classes) and a vector for look-alikes.

use image::RgbImage;

use crate::infer::Tensor;
use crate::{Error, Result};

pub mod behind;
pub mod body;
pub mod classes;
pub mod cutouts;
pub mod face;
pub mod hands;
pub mod things;
pub mod track;
pub mod whole;

pub(crate) fn odd(id: &str) -> Error {
    Error::needs(format!("the {id} model gave an answer Fusion can't read"))
}

pub(crate) fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v.clamp(-100.0, 100.0)).exp())
}

/// Four decimals: as fine as a point's place needs.
pub(crate) fn r4(v: f32) -> f64 {
    (f64::from(v) * 10_000.0).round() / 10_000.0
}

/// The output called `name`, or the one of `size` numbers.
pub(crate) fn output<'a>(out: &'a [Tensor], id: &str, size: usize) -> Result<&'a Tensor> {
    out.iter()
        .find(|t| t.data.len() == size)
        .ok_or_else(|| odd(id))
}

/// A turned rectangle in a picture: its centre, size (pixels) and angle (radians, clockwise on the screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub cx: f32,
    pub cy: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
}

/// What is taken for the pixels outside the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outside {
    Black,
    /// The nearest pixel inside.
    Edge,
}

impl Region {
    /// The whole picture, stretched to whatever it is cut out to.
    pub(crate) fn whole(img: &RgbImage) -> Region {
        let (w, h) = (img.width() as f32, img.height() as f32);
        Region {
            cx: w / 2.0,
            cy: h / 2.0,
            width: w,
            height: h,
            angle: 0.0,
        }
    }

    /// The whole picture in the middle of a square, bars beside or above it.
    pub(crate) fn square(img: &RgbImage) -> Region {
        let side = img.width().max(img.height()) as f32;
        Region {
            width: side,
            height: side,
            ..Region::whole(img)
        }
    }

    /// Where a place in the region (0 to 1 both ways) is in the picture.
    pub(crate) fn out(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = ((x - 0.5) * self.width, (y - 0.5) * self.height);
        let (sin, cos) = self.angle.sin_cos();
        (self.cx + dx * cos - dy * sin, self.cy + dx * sin + dy * cos)
    }

    /// Where a place in the picture is in the region (0 to 1 both ways inside it).
    pub(crate) fn into(self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (sin, cos) = self.angle.sin_cos();
        (
            (dx * cos + dy * sin) / self.width + 0.5,
            (dy * cos - dx * sin) / self.height + 0.5,
        )
    }

    /// The region as a model takes it: `width` × `height`, height first, channels last, 0-255 brought to `lo`-`hi`.
    pub(crate) fn cut(
        &self,
        img: &RgbImage,
        width: usize,
        height: usize,
        (lo, hi): (f32, f32),
        outside: Outside,
    ) -> Tensor {
        let (w, h) = (i64::from(img.width()), i64::from(img.height()));
        let raw = img.as_raw();
        let mut data = Vec::with_capacity(width * height * 3);
        let k = (hi - lo) / 255.0;
        // (one place of the picture a pixel, between its neighbours, as MediaPipe cuts: what the models learned from)
        for j in 0..height {
            for i in 0..width {
                let (x, y) = self.out(i as f32 / width as f32, j as f32 / height as f32);
                let (x0, y0) = (x.floor(), y.floor());
                let (fx, fy) = (x - x0, y - y0);
                let (x0, y0) = (x0 as i64, y0 as i64);
                let mut v = [0.0f32; 3];
                for (dx, dy, part) in [
                    (0, 0, (1.0 - fx) * (1.0 - fy)),
                    (1, 0, fx * (1.0 - fy)),
                    (0, 1, (1.0 - fx) * fy),
                    (1, 1, fx * fy),
                ] {
                    let (mut px, mut py) = (x0 + dx, y0 + dy);
                    if outside == Outside::Edge {
                        (px, py) = (px.clamp(0, w - 1), py.clamp(0, h - 1));
                    } else if px < 0 || py < 0 || px >= w || py >= h {
                        continue;
                    }
                    let at = ((py * w + px) * 3) as usize;
                    for (v, c) in v.iter_mut().zip(&raw[at..at + 3]) {
                        *v += f32::from(*c) * part;
                    }
                }
                data.extend(v.map(|c| c * k + lo));
            }
        }
        Tensor::new(vec![1, height, width, 3], data)
    }
}

/// A thing a detector found: its box and key points in the picture's pixels, and how sure.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub score: f32,
    pub points: Vec<(f32, f32)>,
}

impl Found {
    /// The turned square cut out around it: `turn` is the angle its first `from` to `to` points should point at,
    /// `scale` how much larger than the box, `up` how far it is moved along its own upright (parts of its height).
    pub(crate) fn region(&self, from: usize, to: usize, turn: f32, scale: f32, up: f32) -> Region {
        let at = |i: usize| self.points.get(i).copied().unwrap_or_default();
        let ((x0, y0), (x1, y1)) = (at(from), at(to));
        let angle = turned(turn - (y0 - y1).atan2(x1 - x0));
        let (sin, cos) = angle.sin_cos();
        let side = self.width.max(self.height) * scale;
        Region {
            cx: self.x + self.width / 2.0 + self.height * up * sin,
            cy: self.y + self.height / 2.0 - self.height * up * cos,
            width: side,
            height: side,
            angle,
        }
    }
}

/// An angle brought to -π..π.
pub(crate) fn turned(a: f32) -> f32 {
    use std::f32::consts::PI;
    a - 2.0 * PI * ((a + PI) / (2.0 * PI)).floor()
}

/// One of MediaPipe's small detectors.
pub(crate) struct Detector {
    pub model: &'static str,
    /// The side of the square it looks at.
    pub side: usize,
    /// The pixel range it takes.
    pub range: (f32, f32),
    /// Its grids: how many cells a side, and how many guesses a cell.
    pub grids: &'static [(usize, usize)],
    /// How many key points it gives.
    pub points: usize,
}

impl Detector {
    /// What it finds in the picture at least `at` sure, the surest first, at most `most`.
    pub(crate) fn find(&self, img: &RgbImage, at: f32, most: usize) -> Result<Vec<Found>> {
        let square = Region::square(img);
        let input = square.cut(img, self.side, self.side, self.range, Outside::Black);
        let out = crate::infer::run(self.model, vec![input])?;
        let cells: usize = self.grids.iter().map(|(n, k)| n * n * k).sum();
        let wide = 4 + self.points * 2;
        let boxes = &output(&out, self.model, cells * wide)?.data;
        let scores = &output(&out, self.model, cells)?.data;
        let side = self.side as f32;
        let mut found = Vec::new();
        let centres = self.grids.iter().flat_map(|&(n, k)| {
            (0..n * n * k).map(move |i| {
                let cell = i / k;
                let at = |c: usize| (c as f32 + 0.5) / n as f32;
                (at(cell % n), at(cell / n))
            })
        });
        for ((b, logit), (ax, ay)) in boxes.chunks(wide).zip(scores).zip(centres) {
            let score = sigmoid(*logit);
            if score < at {
                continue;
            }
            let place = |x: f32, y: f32| square.out(x / side + ax, y / side + ay);
            let (cx, cy) = place(b[0], b[1]);
            let (w, h) = (b[2] / side * square.width, b[3] / side * square.height);
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            found.push(Found {
                x: cx - w / 2.0,
                y: cy - h / 2.0,
                width: w,
                height: h,
                score,
                points: b[4..].chunks(2).map(|p| place(p[0], p[1])).collect(),
            });
        }
        Ok(blend(found, 0.3, most))
    }
}

fn overlap(a: &Found, b: &Found) -> f32 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    w * h / (a.width * a.height + b.width * b.height - w * h)
}

/// Guesses that overlap by more than `same` made one: the mean of their places, each weighed by how sure it is.
fn blend(mut all: Vec<Found>, same: f32, most: usize) -> Vec<Found> {
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut out = Vec::new();
    while !all.is_empty() && out.len() < most {
        let first = all[0].clone();
        let (group, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|f| *f == first || overlap(&first, f) > same);
        all = rest;
        let total: f32 = group.iter().map(|f| f.score).sum();
        let mean =
            |of: &dyn Fn(&Found) -> f32| group.iter().map(|f| of(f) * f.score).sum::<f32>() / total;
        let (x, y) = (mean(&|f| f.x), mean(&|f| f.y));
        out.push(Found {
            x,
            y,
            width: mean(&|f| f.x + f.width) - x,
            height: mean(&|f| f.y + f.height) - y,
            score: first.score,
            points: (0..first.points.len())
                .map(|i| (mean(&|f| f.points[i].0), mean(&|f| f.points[i].1)))
                .collect(),
        });
    }
    out
}

/// The box around points, held inside the picture and normalised to it.
pub(crate) fn around(points: impl Iterator<Item = (f32, f32)>, w: f32, h: f32) -> [f64; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0.0f32, 0.0f32);
    for (x, y) in points {
        (x0, y0) = (x0.min(x), y0.min(y));
        (x1, y1) = (x1.max(x), y1.max(y));
    }
    let (x0, y0) = (x0.clamp(0.0, w), y0.clamp(0.0, h));
    let (x1, y1) = (x1.clamp(x0, w), y1.clamp(y0, h));
    [r4(x0 / w), r4(y0 / h), r4((x1 - x0) / w), r4((y1 - y0) / h)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_maps_out_and_back() {
        let r = Region {
            cx: 50.0,
            cy: 20.0,
            width: 40.0,
            height: 30.0,
            angle: 0.7,
        };
        let (x, y) = r.out(0.2, 0.9);
        let (u, v) = r.into(x, y);
        assert!((u - 0.2).abs() < 1e-4 && (v - 0.9).abs() < 1e-4);
    }

    #[test]
    fn a_hand_pointing_up_is_cut_out_upright_and_one_lying_right_is_turned() {
        let f = |tip: (f32, f32)| Found {
            x: 40.0,
            y: 40.0,
            width: 20.0,
            height: 20.0,
            score: 1.0,
            points: vec![(50.0, 50.0), tip],
        };
        let up = f((50.0, 40.0)).region(0, 1, std::f32::consts::FRAC_PI_2, 2.0, 0.5);
        assert!(up.angle.abs() < 1e-5 && (up.cy - 40.0).abs() < 1e-3);
        let right = f((60.0, 50.0)).region(0, 1, std::f32::consts::FRAC_PI_2, 2.0, 0.5);
        assert!((right.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert!((right.cx - 60.0).abs() < 1e-3, "{right:?}");
    }

    #[test]
    fn overlapping_guesses_become_one_and_others_stay() {
        let f = |x: f32, score: f32| Found {
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            score,
            points: vec![(x, 0.0)],
        };
        let out = blend(vec![f(0.0, 0.9), f(1.0, 0.9), f(50.0, 0.8)], 0.3, 10);
        assert_eq!(out.len(), 2);
        assert!((out[0].x - 0.5).abs() < 1e-5 && (out[0].points[0].0 - 0.5).abs() < 1e-5);
    }
}
