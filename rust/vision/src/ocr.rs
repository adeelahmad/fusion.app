//! Reading text on a picture: ocrs finds the words, groups them into lines in reading order and reads each line.
//! The engine is loaded once a process (per models folder) and shared; reading is plain CPU work, so callers run
//! it off their async threads.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ocrs::{ImageSource, OcrEngine, OcrEngineParams, TextItem as _};

use crate::{Result, VisionError, models};

/// One line of text on a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    /// Where it is: `[x, y, w, h]` as fractions of the picture's width and height (ADR-044's results box).
    pub bbox: [f64; 4],
}

/// The OCR engine with its models loaded.
pub struct Ocr {
    engine: OcrEngine,
}

static LOADED: Mutex<Option<(PathBuf, Arc<Ocr>)>> = Mutex::new(None);

impl Ocr {
    /// The engine over the models in `dir` (downloaded first when `download` and missing), shared in the process.
    pub fn shared(dir: &Path, download: bool) -> Result<Arc<Ocr>> {
        let mut slot = LOADED
            .lock()
            .map_err(|_| VisionError("the text reader broke earlier; restart Fusion".into()))?;
        if let Some((d, o)) = slot.as_ref()
            && d == dir
        {
            return Ok(o.clone());
        }
        let (det, rec) = models::ensure(dir, download)?;
        let o = Arc::new(Ocr::load(&det, &rec)?);
        *slot = Some((dir.to_path_buf(), o.clone()));
        Ok(o)
    }

    /// The engine over two model files.
    pub fn load(detection: &Path, recognition: &Path) -> Result<Ocr> {
        let model = |p: &Path| {
            rten::Model::load_file(p).map_err(|e| {
                VisionError(format!(
                    "the text-reading model {} couldn't be loaded: {e}",
                    p.display()
                ))
            })
        };
        let engine = OcrEngine::new(OcrEngineParams {
            detection_model: Some(model(detection)?),
            recognition_model: Some(model(recognition)?),
            ..Default::default()
        })
        .map_err(|e| VisionError(format!("the text reader couldn't start: {e}")))?;
        Ok(Ocr { engine })
    }

    /// The lines of text on an image file (JPEG or PNG), in reading order; blank lines are left out.
    pub fn read_file(&self, path: &Path) -> Result<Vec<Line>> {
        let img = image::open(path)
            .map_err(|e| {
                VisionError(format!(
                    "{} couldn't be read as a picture: {e}",
                    path.display()
                ))
            })?
            .into_rgb8();
        self.read_rgb(img.as_raw(), img.dimensions())
    }

    /// The lines of text on an RGB picture (`width * height * 3` bytes).
    pub fn read_rgb(&self, rgb: &[u8], (w, h): (u32, u32)) -> Result<Vec<Line>> {
        let src = ImageSource::from_bytes(rgb, (w, h))
            .map_err(|e| VisionError(format!("the picture couldn't be used: {e}")))?;
        let failed = |e: ocrs::OcrError| VisionError(format!("reading the text failed: {e}"));
        let input = self.engine.prepare_input(src).map_err(failed)?;
        let words = self.engine.detect_words(&input).map_err(failed)?;
        let lines = self.engine.find_text_lines(&input, &words);
        let read = self.engine.recognize_text(&input, &lines).map_err(failed)?;
        Ok(read
            .into_iter()
            .flatten()
            .filter_map(|l| {
                let text = l.to_string().trim().to_string();
                if text.is_empty() {
                    return None;
                }
                let r = l.bounding_rect();
                Some(Line {
                    text,
                    bbox: fraction(r.left(), r.top(), r.width(), r.height(), w, h),
                })
            })
            .collect())
    }
}

/// A box in pixels as fractions of the picture, clamped to it and rounded to 4 places.
pub fn fraction(x: i32, y: i32, bw: i32, bh: i32, w: u32, h: u32) -> [f64; 4] {
    let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let r = |v: f64| (v.clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0;
    let (x0, y0) = (f64::from(x.max(0)), f64::from(y.max(0)));
    let (x1, y1) = (f64::from(x + bw.max(0)), f64::from(y + bh.max(0)));
    [
        r(x0 / w),
        r(y0 / h),
        r((x1.min(w) - x0) / w),
        r((y1.min(h) - y0) / h),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_are_fractions_inside_the_picture() {
        assert_eq!(fraction(10, 20, 30, 40, 100, 200), [0.1, 0.1, 0.3, 0.2]);
        assert_eq!(fraction(-5, 0, 200, 10, 100, 100), [0.0, 0.0, 1.0, 0.1]);
    }
}
