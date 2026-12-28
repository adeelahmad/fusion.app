//! Reading text on a picture: ocrs finds the words, groups them into lines in reading order and reads each line.
//! The engine is loaded once a process (per models folder) and shared; reading is plain CPU work, so callers run
//! it off their async threads.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ocrs::{ImageSource, OcrEngine, OcrEngineParams, TextItem as _};

use crate::scripts::{self, Recognizer};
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
/// When the readers here or for other scripts were last asked for.
static USED: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn used() {
    if let Ok(mut u) = USED.lock() {
        *u = Some(Instant::now());
    }
}

/// The text readers let go when nobody has used them for this long (not one reading now); true when there were any.
pub fn let_go(unused: Duration) -> bool {
    if USED
        .lock()
        .is_ok_and(|u| u.is_some_and(|at| at.elapsed() < unused))
    {
        return false;
    }
    let latin = LOADED.try_lock().is_ok_and(|mut held| {
        held.as_ref()
            .is_some_and(|(_, o)| Arc::strong_count(o) == 1)
            && held.take().is_some()
    });
    crate::scripts::let_go() || latin
}

impl Ocr {
    /// The engine over the models in `dir` (downloaded first when `download` and missing), shared in the process.
    pub fn shared(dir: &Path, download: bool) -> Result<Arc<Ocr>> {
        used();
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

    /// The lines of text on an RGB picture (`width * height * 3` bytes), in Latin letters.
    pub fn read_rgb(&self, rgb: &[u8], (w, h): (u32, u32)) -> Result<Vec<Line>> {
        self.read_rgb_in(rgb, (w, h), &[])
    }

    /// The lines of text on an image file, each also read by the recognisers of other scripts (ADR-132).
    pub fn read_file_in(&self, path: &Path, scripts: &[Arc<Recognizer>]) -> Result<Vec<Line>> {
        let img = image::open(path)
            .map_err(|e| {
                VisionError(format!(
                    "{} couldn't be read as a picture: {e}",
                    path.display()
                ))
            })?
            .into_rgb8();
        self.read_rgb_in(img.as_raw(), img.dimensions(), scripts)
    }

    /// The lines of text on an RGB picture: ocrs finds them and reads them in Latin letters; each line is also read
    /// by every recogniser in `scripts`, and the surest reading in its own script replaces ocrs's
    /// ([`scripts::best`]).
    pub fn read_rgb_in(
        &self,
        rgb: &[u8],
        (w, h): (u32, u32),
        scripts: &[Arc<Recognizer>],
    ) -> Result<Vec<Line>> {
        let src = ImageSource::from_bytes(rgb, (w, h))
            .map_err(|e| VisionError(format!("the picture couldn't be used: {e}")))?;
        let failed = |e: ocrs::OcrError| VisionError(format!("reading the text failed: {e}"));
        let input = self.engine.prepare_input(src).map_err(failed)?;
        let words = self.engine.detect_words(&input).map_err(failed)?;
        let lines = self.engine.find_text_lines(&input, &words);
        let read = self.engine.recognize_text(&input, &lines).map_err(failed)?;
        let mut out = Vec::new();
        for (k, words) in lines.iter().enumerate() {
            let latin = read.get(k).and_then(Option::as_ref);
            let found = if scripts.is_empty() {
                None
            } else {
                line_box(words, (w, h)).and_then(|b| {
                    let readings: Vec<(&scripts::Script, String, f32)> = scripts
                        .iter()
                        .filter_map(|r| match r.read_box(rgb, (w, h), b) {
                            Ok((t, p)) => Some((r.script, t, p)),
                            Err(e) => {
                                log::warn!("{e}");
                                None
                            }
                        })
                        .collect();
                    scripts::best(&readings).map(|(t, _)| (t, b))
                })
            };
            if let Some((text, [bx, by, bw, bh])) = found {
                out.push(Line {
                    text,
                    bbox: fraction(bx as i32, by as i32, bw as i32, bh as i32, w, h),
                });
                continue;
            }
            let Some(l) = latin else {
                continue;
            };
            let text = l.to_string().trim().to_string();
            if text.is_empty() {
                continue;
            }
            let r = l.bounding_rect();
            out.push(Line {
                text,
                bbox: fraction(r.left(), r.top(), r.width(), r.height(), w, h),
            });
        }
        Ok(out)
    }
}

/// The box around a line's words in pixels `[x, y, w, h]`, a little bigger than the words (the recognisers were
/// trained on lines with a margin), inside the picture.
fn line_box(words: &[rten_imageproc::RotatedRect], (w, h): (u32, u32)) -> Option<[u32; 4]> {
    let r = rten_imageproc::bounding_rect(words.iter())?.integral_bounding_rect();
    let pad = (r.height() / 6).max(2);
    let x0 = (r.left() - pad).max(0) as u32;
    let y0 = (r.top() - pad).max(0) as u32;
    let x1 = ((r.left() + r.width() + pad).max(0) as u32).min(w);
    let y1 = ((r.top() + r.height() + pad).max(0) as u32).min(h);
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0])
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

    /// Real models on rendered lines: `FUSION_TEST_OCR_MODELS` is a models folder with `ocrs/` and
    /// `ocr-scripts/`, `FUSION_TEST_OCR_PICTURES` a folder with naskh.png, nastaliq.png, hindi.png and mixed.png.
    #[test]
    #[ignore = "needs the real models and pictures"]
    fn other_scripts_are_read() {
        let (Ok(m), Ok(p)) = (
            std::env::var("FUSION_TEST_OCR_MODELS"),
            std::env::var("FUSION_TEST_OCR_PICTURES"),
        ) else {
            return;
        };
        let m = Path::new(&m);
        let ocr = Ocr::shared(&models::dir_in(m.parent().unwrap_or(m)), false).unwrap();
        let all: Vec<&'static scripts::Script> = scripts::SCRIPTS.iter().collect();
        let recs = scripts::shared(&scripts::dir_in(m), &all, false);
        assert_eq!(recs.len(), scripts::SCRIPTS.len());
        let read = |name: &str, recs: &[Arc<Recognizer>]| {
            ocr.read_file_in(&Path::new(&p).join(format!("{name}.png")), recs)
                .unwrap()
                .into_iter()
                .map(|l| l.text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        // Urdu in Naskh, Hindi, and Latin above Urdu; ocrs alone can't read the Urdu
        let naskh = read("naskh", &recs);
        assert!(naskh.contains("بارش") && naskh.contains("نے"), "{naskh}");
        assert!(!read("naskh", &[]).contains("بارش"));
        let hindi = read("hindi", &recs);
        assert!(hindi.contains("बारिश"), "{hindi}");
        let mixed = read("mixed", &recs);
        assert!(
            mixed.contains("Invoice 2026") && mixed.contains("رقم"),
            "{mixed}"
        );
    }

    #[test]
    fn boxes_are_fractions_inside_the_picture() {
        assert_eq!(fraction(10, 20, 30, 40, 100, 200), [0.1, 0.1, 0.3, 0.2]);
        assert_eq!(fraction(-5, 0, 200, 10, 100, 100), [0.0, 0.0, 1.0, 0.1]);
    }
}
