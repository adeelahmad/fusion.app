//! Reading text on a picture: [`crate::signs`] finds the pieces of text and reads each; ocrs's layout analysis puts them
//! into lines in reading order.
//! The engine is loaded once a process (per models folder) and shared; reading is plain CPU work, so callers run
//! it off their async threads.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use image::RgbImage;
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten_imageproc::RotatedRect;

use crate::scripts::{self, Reader};
use crate::signs::{self, Letter, Signs};
use crate::{Result, VisionError, models};

/// How sure the reader must be of every letter of a word on a photo. What it is less sure of is mostly wrong: on open
/// street photos this keeps 95 in 100 of the words it reads right (`docs/nodes/pictures.md`).
const SURE_ON_PHOTOS: f32 = 0.6;
/// How sure it must be of a whole line on a page, where a missing word would leave a hole in a sentence.
const SURE_ON_PAGES: f32 = 0.5;

/// One line of text on a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    /// Where it is: `[x, y, w, h]` as fractions of the picture's width and height (ADR-044's results box).
    pub bbox: [f64; 4],
}

/// The OCR engine with its models loaded.
pub struct Ocr {
    signs: Signs,
    /// ocrs with no models: only its layout analysis is used.
    order: OcrEngine,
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
        let [finder, reader, letters] = models::ensure(dir, download)?;
        let o = Arc::new(Ocr::load(&finder, &reader, &letters)?);
        *slot = Some((dir.to_path_buf(), o.clone()));
        Ok(o)
    }

    /// The engine over its model files.
    pub fn load(finder: &Path, reader: &Path, letters: &Path) -> Result<Ocr> {
        let order = OcrEngine::new(OcrEngineParams::default())
            .map_err(|e| VisionError(format!("the text reader couldn't start: {e}")))?;
        Ok(Ocr {
            signs: Signs::load(finder, reader, letters)?,
            order,
        })
    }

    /// The pieces of text found, in lines in reading order.
    fn lines(&self, pieces: &[RotatedRect]) -> Result<Vec<Vec<RotatedRect>>> {
        let failed = |e: String| VisionError(format!("putting the text in order failed: {e}"));
        // (the layout analysis takes a picture and doesn't look at it)
        let blank =
            ImageSource::from_bytes(&[0u8; 3], (1, 1)).map_err(|e| failed(e.to_string()))?;
        let blank = self
            .order
            .prepare_input(blank)
            .map_err(|e| failed(e.to_string()))?;
        Ok(self.order.find_text_lines(&blank, pieces))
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
    pub fn read_file_in(&self, path: &Path, scripts: &[Reader]) -> Result<Vec<Line>> {
        let img = image::open(path)
            .map_err(|e| {
                VisionError(format!(
                    "{} couldn't be read as a picture: {e}",
                    path.display()
                ))
            })?
            .into_rgb8();
        self.read_with(&img, scripts, |l| signs::words(l, SURE_ON_PHOTOS))
    }

    /// The lines of text on a page (an RGB picture), each also read by every recogniser in `scripts`: the surest
    /// reading in its own script replaces the Latin one ([`scripts::best`]).
    pub fn read_rgb_in(
        &self,
        rgb: &[u8],
        (w, h): (u32, u32),
        scripts: &[Reader],
    ) -> Result<Vec<Line>> {
        let img = RgbImage::from_raw(w, h, rgb.to_vec())
            .ok_or_else(|| VisionError("the picture's pixels don't match its size".into()))?;
        self.read_with(&img, scripts, |l| {
            if signs::sure(l) < SURE_ON_PAGES {
                return String::new();
            }
            signs::words(l, 0.0)
        })
    }

    /// The lines of text on a picture. `kept`: what of a line's letters is said, by how sure the reader is.
    fn read_with(
        &self,
        img: &RgbImage,
        scripts: &[Reader],
        kept: impl Fn(&[Letter]) -> String,
    ) -> Result<Vec<Line>> {
        let (rgb, (w, h)) = (img.as_raw().as_slice(), img.dimensions());
        let lines = self.lines(&self.signs.find(img)?)?;
        let boxes: Vec<Option<[u32; 4]>> = lines.iter().map(|l| line_box(l, (w, h))).collect();
        let scripts = worth_reading(scripts, &boxes, |r, b| {
            r.recognizer
                .read_box(rgb, (w, h), b)
                .is_ok_and(|(t, p)| scripts::best(&[(r.recognizer.script, t, p)]).is_some())
        });
        let read_in = |b: [u32; 4]| {
            let readings: Vec<(&scripts::Script, String, f32)> = scripts
                .iter()
                .filter_map(|r| match r.recognizer.read_box(rgb, (w, h), b) {
                    Ok((t, p)) => Some((r.recognizer.script, t, p)),
                    Err(e) => {
                        log::warn!("{e}");
                        None
                    }
                })
                .collect();
            scripts::best(&readings)
        };
        let mut found = Vec::new();
        for (k, at) in boxes.iter().enumerate() {
            let in_script = if scripts.is_empty() {
                None
            } else {
                at.and_then(|b| read_in(b).map(|(t, s)| (t, s, b)))
            };
            if let Some((text, script, at)) = in_script {
                found.push(Found {
                    text,
                    at: at.map(|v| v as i32),
                    script: Some(script),
                });
                continue;
            }
            let mut text = Vec::new();
            let mut said = Vec::new();
            for piece in &lines[k] {
                let t = kept(&self.signs.read(img, piece)?);
                if !t.is_empty() {
                    text.push(t);
                    said.push(*piece);
                }
            }
            let Some(r) = rten_imageproc::bounding_rect(said.iter()) else {
                continue;
            };
            let r = r.integral_bounding_rect();
            found.push(Found {
                text: text.join(" "),
                at: [r.left(), r.top(), r.width(), r.height()],
                script: None,
            });
        }
        // (a picture with Latin text only keeps its lines as they are)
        if found.iter().any(|f| f.script.is_some()) {
            found = whole_lines(found, |at| read_in(at.map(|v| v.max(0) as u32)));
        }
        Ok(found
            .into_iter()
            .map(|f| Line {
                bbox: fraction(f.at[0], f.at[1], f.at[2], f.at[3], w, h),
                text: f.text,
            })
            .collect())
    }
}

/// How many of a picture's lines, the widest, are tried in a script it may not have.
const TRIED: usize = 8;

/// The readers a picture is read with: the ones asked for, and of the guesses those that read one of its widest
/// lines (`reads`), so a picture without that script costs a few lines more and not every line twice.
fn worth_reading<'a>(
    readers: &'a [Reader],
    boxes: &[Option<[u32; 4]>],
    reads: impl Fn(&Reader, [u32; 4]) -> bool,
) -> Vec<&'a Reader> {
    let mut widest: Vec<[u32; 4]> = boxes.iter().flatten().copied().collect();
    widest.sort_by_key(|b| std::cmp::Reverse(b[2]));
    widest.truncate(TRIED);
    readers
        .iter()
        .filter(|r| !r.guess || widest.iter().any(|b| reads(r, *b)))
        .collect()
}

/// A line found on a picture: its text, its box in pixels, and the script it was read in (`None`: Latin).
#[derive(Debug, Clone, PartialEq)]
struct Found {
    text: String,
    at: [i32; 4],
    script: Option<&'static str>,
}

/// How much two spans share, as a part of the shorter one.
fn shared_span(a: i32, a_len: i32, b: i32, b_len: i32) -> f64 {
    let both = (a + a_len).min(b + b_len) - a.max(b);
    f64::from(both.max(0)) / f64::from(a_len.min(b_len).max(1))
}

/// In other scripts the finder can find the vowel signs above or below a line
/// as a line of their own, or one line twice; and a line can come after the one under it. So, on a picture with
/// another script: two boxes over the same line are read again as one, small boxes inside such a line go, and a
/// line goes before the ones it stands over. Columns stay as they are (their lines don't share any width).
fn whole_lines(
    mut lines: Vec<Found>,
    read: impl Fn([i32; 4]) -> Option<(String, &'static str)>,
) -> Vec<Found> {
    let area = |r: [i32; 4]| f64::from(r[2]) * f64::from(r[3]);
    let mut i = 0;
    while i < lines.len() {
        let mut j = 0;
        while j < lines.len() {
            let (a, b) = (lines[i].at, lines[j].at);
            let wide = shared_span(a[0], a[2], b[0], b[2]);
            let tall = shared_span(a[1], a[3], b[1], b[3]);
            if i == j || lines[i].script.is_none() || wide * tall < 0.3 || area(a) < area(b) {
                j += 1;
                continue;
            }
            // the same line once more, or a piece of it
            let inside = wide * tall >= 0.7;
            let x0 = a[0].min(b[0]);
            let y0 = a[1].min(b[1]);
            let all = [
                x0,
                y0,
                (a[0] + a[2]).max(b[0] + b[2]) - x0,
                (a[1] + a[3]).max(b[1] + b[3]) - y0,
            ];
            // (two lines that only touch would make a box much taller than either)
            let one_line = tall >= 0.6 && f64::from(all[3]) <= 1.4 * f64::from(a[3].max(b[3]));
            if !inside && !one_line {
                j += 1;
                continue;
            }
            if one_line
                && all != a
                && let Some((text, script)) = read(all)
                && text.chars().count() >= lines[i].text.chars().count()
            {
                lines[i] = Found {
                    text,
                    at: all,
                    script: Some(script),
                };
            } else if !inside {
                j += 1;
                continue;
            }
            lines.remove(j);
            if j < i {
                i -= 1;
            }
            // (its box may be bigger now: look at the others again)
            j = 0;
        }
        i += 1;
    }
    let mut out: Vec<Found> = Vec::with_capacity(lines.len());
    for l in lines {
        let over = |o: &Found| {
            l.at[1] + l.at[3] / 2 < o.at[1] && shared_span(l.at[0], l.at[2], o.at[0], o.at[2]) > 0.5
        };
        match out.iter().position(over) {
            Some(k) => out.insert(k, l),
            None => out.push(l),
        }
    }
    out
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

    /// Real models on rendered lines: `FUSION_TEST_OCR_MODELS` is a models folder with `ocr/` and
    /// `ocr-scripts/`, `FUSION_TEST_OCR_PICTURES` a folder with naskh.png, nastaliq.png, hindi.png, punjabi.png and mixed.png.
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
        let all = scripts::wanted("all", None);
        let recs = scripts::shared(&scripts::dir_in(m), &all, false);
        assert_eq!(recs.len(), scripts::SCRIPTS.len());
        let read = |name: &str, recs: &[Reader]| {
            ocr.read_file_in(&Path::new(&p).join(format!("{name}.png")), recs)
                .unwrap()
                .into_iter()
                .map(|l| l.text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        // Urdu in Naskh, Hindi, and Latin above Urdu; the first reader has no Urdu
        let naskh = read("naskh", &recs);
        assert!(naskh.contains("بارش") && naskh.contains("نے"), "{naskh}");
        assert!(!read("naskh", &[]).contains("بارش"));
        let hindi = read("hindi", &recs);
        assert!(hindi.contains("बारिश"), "{hindi}");
        // Punjabi, found by itself in a file nobody said is Punjabi
        let auto = scripts::shared(&scripts::dir_in(m), &scripts::wanted("auto", None), false);
        let punjabi = read("punjabi", &auto);
        assert!(punjabi.contains("ਲਾਹੌਰ ਵਿੱਚ ਮੀਂਹ"), "{punjabi}");
        assert!(!read("punjabi", &[]).contains("ਮੀਂਹ"));
        let mixed = read("mixed", &recs);
        assert!(
            mixed.contains("Invoice 2026") && mixed.contains("رقم"),
            "{mixed}"
        );
    }

    fn found(text: &str, at: [i32; 4], script: Option<&'static str>) -> Found {
        Found {
            text: text.into(),
            at,
            script,
        }
    }

    fn texts(v: &[Found]) -> Vec<&str> {
        v.iter().map(|f| f.text.as_str()).collect()
    }

    #[test]
    fn vowel_signs_found_as_a_line_go_and_a_line_found_twice_is_read_once() {
        let pa = Some("gurmukhi");
        let lines = vec![
            found("~555", [39, 20, 1385, 18], None),
            found("ਵਿਸ਼ਾ ਸੁਣਾਏ", [26, 12, 1594, 97], pa),
            found("ਵਿਸ਼ਾ ਸੁਣਾਏਗਾ", [33, 33, 1669, 66], pa),
            found("Total 40", [30, 200, 300, 60], None),
        ];
        let out = whole_lines(lines, |at| {
            assert_eq!(at, [26, 12, 1676, 97]);
            Some(("ਵਿਸ਼ਾ ਸੁਣਾਏਗਾ।".into(), "gurmukhi"))
        });
        assert_eq!(texts(&out), ["ਵਿਸ਼ਾ ਸੁਣਾਏਗਾ।", "Total 40"]);
        assert_eq!(out[0].at, [26, 12, 1676, 97]);
    }

    #[test]
    fn a_line_goes_before_those_under_it_and_columns_stay() {
        let pa = Some("gurmukhi");
        let none = |_: [i32; 4]| None;
        // two columns, the left one's first line found last
        let lines = vec![
            found("L2", [10, 135, 400, 70], pa),
            found("L3", [10, 260, 400, 70], pa),
            found("R1", [600, 10, 400, 70], pa),
            found("L1", [10, 10, 300, 70], pa),
        ];
        assert_eq!(texts(&whole_lines(lines, none)), ["L1", "L2", "L3", "R1"]);
        // lines set close, whose boxes touch, are two lines
        let close = vec![
            found("one", [10, 10, 400, 70], pa),
            found("two", [10, 62, 400, 70], pa),
        ];
        assert_eq!(texts(&whole_lines(close, none)), ["one", "two"]);
    }

    #[test]
    fn boxes_are_fractions_inside_the_picture() {
        assert_eq!(fraction(10, 20, 30, 40, 100, 200), [0.1, 0.1, 0.3, 0.2]);
        assert_eq!(fraction(-5, 0, 200, 10, 100, 100), [0.0, 0.0, 1.0, 0.1]);
    }
}
