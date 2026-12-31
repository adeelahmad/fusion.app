//! Finding and reading text in Latin letters (and Chinese and Japanese) on photos, screens and scans: PaddleOCR's
//! PP-OCRv6 small models (Apache-2.0, two ONNX files, 31 MB together) on rten, in place of ocrs's own, which read under
//! half of the words on street signs (ADR-229).
//!
//! The finder marks every pixel that is text; each patch of them is a line, at any angle, cut out straight and read a
//! letter at a time with how sure the reader is of each.

use std::path::Path;

use image::RgbImage;
use rten_imageproc::{
    BoundingRect, PointF, RetrievalMode, RotatedRect, find_contours, min_area_rect,
};
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

use crate::{Result, VisionError};

/// The longest side a picture is looked at with; a smaller picture is looked at as it is.
const SIDE: u32 = 1536;
/// How sure the finder must be of a pixel, and of a patch of them.
const PIXEL: f32 = 0.2;
const PATCH: f32 = 0.45;
/// How much bigger than its patch a line is (the finder marks the middle of the letters).
const GROW: f32 = 1.4;
/// The height a line is read at, and the narrowest and widest it is shown.
const HIGH: u32 = 48;
const NARROW: usize = 320;
const WIDE: u32 = 3200;
/// The most lines read on one picture.
const MOST: usize = 3000;

/// A letter (or a space) as read, and how sure the reader is of it.
pub(crate) type Letter = (String, f32);

/// The two models and the reader's letters.
pub(crate) struct Signs {
    finder: rten::Model,
    reader: rten::Model,
    dict: Vec<String>,
}

fn failed(what: &str, e: &dyn std::fmt::Display) -> VisionError {
    VisionError(format!("{what} failed: {e}"))
}

impl Signs {
    pub(crate) fn load(finder: &Path, reader: &Path, letters: &Path) -> Result<Signs> {
        let model = |p: &Path| {
            rten::Model::load_file(p).map_err(|e| {
                VisionError(format!(
                    "the text-reading model {} couldn't be loaded: {e}",
                    p.display()
                ))
            })
        };
        let list = std::fs::read_to_string(letters)
            .map_err(|e| VisionError(format!("{}: {e}", letters.display())))?;
        Ok(Signs {
            finder: model(finder)?,
            reader: model(reader)?,
            dict: crate::scripts::parse_dict(&list)?,
        })
    }

    /// Where the lines of text are, in the picture's pixels, in no order.
    pub(crate) fn find(&self, img: &RgbImage) -> Result<Vec<RotatedRect>> {
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        let scale = (SIDE as f32 / w.max(h) as f32).min(1.0);
        let side = |v: u32| ((v as f32 * scale / 32.0).round() as u32).max(1) * 32;
        let (sw, sh) = (side(w), side(h));
        let small = image::imageops::resize(img, sw, sh, image::imageops::FilterType::Triangle);
        let (cols, rows) = (sw as usize, sh as usize);
        let mut data = vec![0f32; 3 * rows * cols];
        // (blue first, scaled as the models were taught)
        for (x, y, px) in small.enumerate_pixels() {
            let at = y as usize * cols + x as usize;
            for (k, (v, (mean, spread))) in [px[2], px[1], px[0]]
                .into_iter()
                .zip([(0.485, 0.229), (0.456, 0.224), (0.406, 0.225)])
                .enumerate()
            {
                data[k * rows * cols + at] = (f32::from(v) / 255.0 - mean) / spread;
            }
        }
        let input = NdTensor::from_data([1, 3, rows, cols], data);
        let out = self
            .finder
            .run_one(input.view().into(), None)
            .map_err(|e| failed("finding the text", &e))?;
        let out: NdTensor<f32, 4> = out.try_into().map_err(|e| failed("finding the text", &e))?;
        let [_, _, rows, cols] = out.shape();
        let sure: Vec<f32> = out.iter().copied().collect();
        let mask = NdTensor::from_data(
            [rows, cols],
            sure.iter().map(|v| *v > PIXEL).collect::<Vec<bool>>(),
        );
        let (kx, ky) = (w as f32 / cols as f32, h as f32 / rows as f32);
        let patches = find_contours(mask.view(), RetrievalMode::External);
        Ok(patches
            .iter()
            .take(MOST)
            .filter_map(|p| {
                let edge: Vec<PointF> = p.iter().map(|q| q.to_f32()).collect();
                let r = min_area_rect(&edge)?;
                if r.width().min(r.height()) < 3.0 || within(&r, &sure, (rows, cols)) < PATCH {
                    return None;
                }
                let more = r.area() * GROW / (r.width() + r.height());
                let r = r.expanded(more, more);
                let c = r.corners().map(|q| PointF::from_yx(q.y * ky, q.x * kx));
                min_area_rect(&c)
            })
            .collect())
    }

    /// The letters of a line found by [`Signs::find`].
    pub(crate) fn read(&self, img: &RgbImage, at: &RotatedRect) -> Result<Vec<Letter>> {
        let Some(line) = straight(img, at) else {
            return Ok(Vec::new());
        };
        // a line that stands is read turned each way: signs go up as well as down
        if line.height() * 2 >= line.width() * 3 {
            let up = self.read_line(&image::imageops::rotate270(&line))?;
            let down = self.read_line(&image::imageops::rotate90(&line))?;
            return Ok(if sure(&down) > sure(&up) { down } else { up });
        }
        self.read_line(&line)
    }

    fn read_line(&self, line: &RgbImage) -> Result<Vec<Letter>> {
        let (w, h) = line.dimensions();
        let width = ((HIGH as f32 * w as f32 / h.max(1) as f32).ceil() as u32).clamp(8, WIDE);
        let small =
            image::imageops::resize(line, width, HIGH, image::imageops::FilterType::Triangle);
        let (rows, cols) = (HIGH as usize, (width as usize).max(NARROW));
        // (a short line has nothing, in the middle of black and white, after it)
        let mut data = vec![0f32; 3 * rows * cols];
        for (x, y, px) in small.enumerate_pixels() {
            let at = y as usize * cols + x as usize;
            for (k, v) in [px[2], px[1], px[0]].into_iter().enumerate() {
                data[k * rows * cols + at] = f32::from(v) / 127.5 - 1.0;
            }
        }
        let input = NdTensor::from_data([1, 3, rows, cols], data);
        let out = self
            .reader
            .run_one(input.view().into(), None)
            .map_err(|e| failed("reading the text", &e))?;
        let out: NdTensor<f32, 3> = out.try_into().map_err(|e| failed("reading the text", &e))?;
        let [_, _, classes] = out.shape();
        let probs: Vec<f32> = out.iter().copied().collect();
        Ok(crate::scripts::letters(&probs, classes, &self.dict))
    }
}

/// How sure the reader is of a whole line.
pub(crate) fn sure(letters: &[Letter]) -> f32 {
    if letters.is_empty() {
        return 0.0;
    }
    letters.iter().map(|l| l.1).sum::<f32>() / letters.len() as f32
}

/// The words of a line whose every letter the reader is at least this sure of.
pub(crate) fn words(letters: &[Letter], least: f32) -> String {
    letters
        .split(|(c, _)| c == " ")
        .filter(|w| !w.is_empty() && w.iter().all(|l| l.1 >= least))
        .map(|w| w.iter().map(|l| l.0.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// How sure the finder is, on average, of the pixels it marked inside a box.
fn within(r: &RotatedRect, sure: &[f32], (rows, cols): (usize, usize)) -> f32 {
    let b = r.bounding_rect();
    let clamp = |v: f32, most: usize| (v.max(0.0) as usize).min(most);
    let (mut sum, mut n) = (0f32, 0usize);
    for y in clamp(b.top(), rows)..clamp(b.bottom() + 1.0, rows) {
        for x in clamp(b.left(), cols)..clamp(b.right() + 1.0, cols) {
            let v = sure[y * cols + x];
            if v > PIXEL && r.contains(PointF::from_yx(y as f32, x as f32)) {
                sum += v;
                n += 1;
            }
        }
    }
    if n == 0 { 0.0 } else { sum / n as f32 }
}

/// A box at any angle cut out of the picture and turned straight, or None when it is too small.
fn straight(img: &RgbImage, at: &RotatedRect) -> Option<RgbImage> {
    let up = at.up_axis();
    let side = (-up.y, up.x);
    // across is the way that goes more to the right than down
    let (mut across, mut wide, mut down, mut tall) = if side.0.abs() >= up.x.abs() {
        (side, at.width(), (up.x, up.y), at.height())
    } else {
        ((up.x, up.y), at.height(), side, at.width())
    };
    if across.0 < 0.0 {
        across = (-across.0, -across.1);
    }
    if down.1 < 0.0 {
        down = (-down.0, -down.1);
    }
    wide = wide.min(8192.0);
    tall = tall.min(8192.0);
    let (w, h) = (wide.round() as u32, tall.round() as u32);
    if w < 2 || h < 2 {
        return None;
    }
    let (iw, ih) = img.dimensions();
    let c = at.center();
    let get = |x: i64, y: i64| {
        img.get_pixel(
            x.clamp(0, i64::from(iw) - 1) as u32,
            y.clamp(0, i64::from(ih) - 1) as u32,
        )
    };
    Some(RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 + 0.5 - wide / 2.0, y as f32 + 0.5 - tall / 2.0);
        let px = c.x + u * across.0 + v * down.0 - 0.5;
        let py = c.y + u * across.1 + v * down.1 - 0.5;
        let (fx, fy) = (px - px.floor(), py - py.floor());
        let (x0, y0) = (px.floor() as i64, py.floor() as i64);
        let four = [
            (get(x0, y0), (1.0 - fx) * (1.0 - fy)),
            (get(x0 + 1, y0), fx * (1.0 - fy)),
            (get(x0, y0 + 1), (1.0 - fx) * fy),
            (get(x0 + 1, y0 + 1), fx * fy),
        ];
        image::Rgb([0, 1, 2].map(|k| {
            four.iter()
                .map(|(p, part)| f32::from(p[k]) * part)
                .sum::<f32>()
                .round() as u8
        }))
    }))
}
