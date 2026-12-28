//! Reading lines in other scripts (ADR-132): Arabic script (Urdu, Shahmukhi Punjabi, Persian, Arabic, Pashto,
//! Sindhi), Devanagari, Cyrillic, Greek, Korean, Thai, Tamil, Telugu, and Chinese/Japanese. ocrs still finds the
//! lines (its detector marks text of any script); each line is then also read by the PP-OCRv5 mobile recogniser of
//! every script asked for (PaddleOCR, Apache-2.0, one ONNX file and its character list per script, 8 to 17 MB),
//! run on rten like ocrs. The reading that is surest and mostly in its own script's letters wins; a line none of
//! them reads well keeps ocrs's Latin reading.
//!
//! The files download on first use into `<home>/models/ocr-scripts/`, each pinned by revision, size and SHA-256.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

use crate::models::{self, Pinned};
use crate::{Result, VisionError};

/// One script a recogniser reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Script {
    /// Its name in settings and node parameters.
    pub id: &'static str,
    /// Its name for people.
    pub name: &'static str,
    /// The languages (BCP-47 primary subtags, or a whole tag such as `pa-Arab`) written in it.
    pub languages: &'static [&'static str],
    repo: &'static str,
    revision: &'static str,
    onnx: Pinned,
    dict: Pinned,
    /// Written right to left: the recogniser reads the line's pixels left to right, so its letters come out
    /// reversed (runs of Latin letters and digits keep their order).
    rtl: bool,
}

const fn pin(name: &'static str, size: u64, sha256: &'static str) -> Pinned {
    Pinned { name, size, sha256 }
}

/// Every script Fusion can read besides Latin.
pub const SCRIPTS: [Script; 9] = [
    Script {
        id: "arabic",
        name: "Arabic script (Urdu, Shahmukhi Punjabi, Persian, Arabic)",
        languages: &[
            "ur", "ar", "fa", "ps", "sd", "ug", "ku", "ckb", "pa-Arab", "ks",
        ],
        repo: "PaddlePaddle/arabic_PP-OCRv5_mobile_rec_onnx",
        revision: "14aaedcd75825982689ecf5cd64ab33ee083215a",
        onnx: pin(
            "arabic.onnx",
            7_998_947,
            "799113ebf267fbe742deb99eb36e8d42c9ddc5291ceacf92add41b4d52a59110",
        ),
        dict: pin(
            "arabic.yml",
            6165,
            "21368419e6c016c31db55d316d59e11c128e1913e6e6fe10287084710043d3a6",
        ),
        rtl: true,
    },
    Script {
        id: "devanagari",
        name: "Devanagari (Hindi, Marathi, Nepali)",
        languages: &["hi", "mr", "ne", "sa", "bh", "mai", "kok"],
        repo: "PaddlePaddle/devanagari_PP-OCRv5_mobile_rec_onnx",
        revision: "251aec19e36739540d35e2cc943f6aa7503b98e5",
        onnx: pin(
            "devanagari.onnx",
            7_912_311,
            "cb789212ce96c69d3e74728ae4309d179281d68cb3945d0616b67cafab41c986",
        ),
        dict: pin(
            "devanagari.yml",
            5027,
            "9bd172dd26440c8ce94d1cde5d5baea6aefdc7cf3c5c8492e0beedef656d4e54",
        ),
        rtl: false,
    },
    Script {
        id: "cyrillic",
        name: "Cyrillic (Russian, Ukrainian, Serbian, Kazakh)",
        languages: &[
            "ru", "uk", "be", "bg", "sr", "mk", "kk", "ky", "mn", "tg", "tt",
        ],
        repo: "PaddlePaddle/cyrillic_PP-OCRv5_mobile_rec_onnx",
        revision: "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
        onnx: pin(
            "cyrillic.onnx",
            8_048_799,
            "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5",
        ),
        dict: pin(
            "cyrillic.yml",
            6991,
            "5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501",
        ),
        rtl: false,
    },
    Script {
        id: "greek",
        name: "Greek",
        languages: &["el"],
        repo: "PaddlePaddle/el_PP-OCRv5_mobile_rec_onnx",
        revision: "8152b89d2ee0e1d4c92decab75fe75e5e3d836b6",
        onnx: pin(
            "greek.onnx",
            7_808_735,
            "2acf17fcaea2bc81b878e311e6263b8885f48bb03796f75f9f30ed3242bbaa6d",
        ),
        dict: pin(
            "greek.yml",
            3317,
            "17d85b2fe2d2f24cd4ab07bcbc33e0c126859b956ced36e281dc65e2d0c1f0bf",
        ),
        rtl: false,
    },
    Script {
        id: "korean",
        name: "Korean",
        languages: &["ko"],
        repo: "PaddlePaddle/korean_PP-OCRv5_mobile_rec_onnx",
        revision: "5c6f574b8e2230adf4287b33e736d71b9fabd28e",
        onnx: pin(
            "korean.onnx",
            13_418_787,
            "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08",
        ),
        dict: pin(
            "korean.yml",
            96_039,
            "f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998",
        ),
        rtl: false,
    },
    Script {
        id: "thai",
        name: "Thai",
        languages: &["th"],
        repo: "PaddlePaddle/th_PP-OCRv5_mobile_rec_onnx",
        revision: "1d4adbbafb1034a2fd6618498575b81ea7b69f69",
        onnx: pin(
            "thai.onnx",
            7_891_015,
            "27618be66018f8598ac0a526a593f9f1cebf794e7eded93428e8fb016e537f5f",
        ),
        dict: pin(
            "thai.yml",
            4667,
            "f6ba7fefc38ca1ff398ddafa75d67d16e0b3757c4e6c833adffee98a981766c9",
        ),
        rtl: false,
    },
    Script {
        id: "tamil",
        name: "Tamil",
        languages: &["ta"],
        repo: "PaddlePaddle/ta_PP-OCRv5_mobile_rec_onnx",
        revision: "0db89798af0d5218fad9ea7ace0557526e9077f1",
        onnx: pin(
            "tamil.onnx",
            7_885_691,
            "c6d2b682d2a0ea4cb1fccdba295976f93fd439964d16cdc666cadef531accbee",
        ),
        dict: pin(
            "tamil.yml",
            4579,
            "88a28f5a1bb30cabe38a0985cb5e6619fa4f0c7c78e57a08274674228c5219a6",
        ),
        rtl: false,
    },
    Script {
        id: "telugu",
        name: "Telugu",
        languages: &["te"],
        repo: "PaddlePaddle/te_PP-OCRv5_mobile_rec_onnx",
        revision: "f1197c83430241c58c64b0952b3a80366d04eeba",
        onnx: pin(
            "telugu.onnx",
            7_898_759,
            "8238bfc46d4cffe720ed6706e3842802467343497428693ff2bfb4e6b3caa36b",
        ),
        dict: pin(
            "telugu.yml",
            4795,
            "acebbe53f1831bf28ddfed75aedf58225d7aa5d09100c1d5a9140a2a53b137ce",
        ),
        rtl: false,
    },
    Script {
        id: "chinese",
        name: "Chinese and Japanese",
        languages: &["zh", "ja", "yue"],
        repo: "PaddlePaddle/PP-OCRv5_mobile_rec_onnx",
        revision: "ed152b8b495f84de93cda5709d768548a9127622",
        onnx: pin(
            "chinese.onnx",
            16_534_782,
            "da72dc72ca4dc220df0dfde68c1dedc31c58d3e76a25871122e5056227d50092",
        ),
        dict: pin(
            "chinese.yml",
            148_345,
            "5dfeb2777f6d0db8177d8128a8acfcf6e6276dc4ac73ea3bf0dc06d6a5e85d8e",
        ),
        rtl: false,
    },
];

/// How sure a reading must be (the mean of its letters' probabilities) to replace ocrs's.
pub const SURE: f32 = 0.75;
/// The share of a reading's letters that must be its script's own.
pub const OWN_LETTERS: f64 = 0.6;
/// The height a line is scaled to for the recognisers.
const LINE_HEIGHT: u32 = 48;
/// The widest scaled line (longer lines are squeezed).
const MAX_WIDTH: u32 = 3200;

/// A script by its id.
pub fn by_id(id: &str) -> Option<&'static Script> {
    SCRIPTS.iter().find(|s| s.id == id.trim())
}

/// The script a language (a BCP-47 tag) is written in, when it's one of [`SCRIPTS`]. A script subtag decides
/// (`pa-Arab` is Arabic script, `ur-Latn` is Latin); else the language's usual script.
pub fn for_language(tag: &str) -> Option<&'static Script> {
    let tag = tag.trim();
    let mut parts = tag.split(['-', '_']);
    let lang = parts.next()?.to_ascii_lowercase();
    let sub = parts
        .find(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_alphabetic()))
        .map(str::to_ascii_lowercase);
    match sub.as_deref() {
        Some("latn") => return None,
        Some("arab") => return by_id("arabic"),
        Some("deva") => return by_id("devanagari"),
        Some("cyrl") => return by_id("cyrillic"),
        Some("grek") => return by_id("greek"),
        Some("hang" | "kore") => return by_id("korean"),
        Some("thai") => return by_id("thai"),
        Some("taml") => return by_id("tamil"),
        Some("telu") => return by_id("telugu"),
        Some("hans" | "hant" | "jpan" | "hani") => return by_id("chinese"),
        _ => {}
    }
    SCRIPTS
        .iter()
        .find(|s| s.languages.iter().any(|l| l.eq_ignore_ascii_case(&lang)))
}

/// The scripts a node's `scripts` parameter names: `auto` (Arabic script, plus the script of the file's
/// language), `latin` or `none` (ocrs only), or ids separated by commas.
pub fn wanted(param: &str, language: Option<&str>) -> Vec<&'static Script> {
    let mut out: Vec<&'static Script> = Vec::new();
    let mut add = |s: Option<&'static Script>| {
        if let Some(s) = s
            && !out.iter().any(|x| x.id == s.id)
        {
            out.push(s);
        }
    };
    let p = param.trim().to_ascii_lowercase();
    match p.as_str() {
        "" | "auto" => {
            add(language.and_then(for_language));
            add(by_id("arabic"));
        }
        "latin" | "none" => {}
        "all" => SCRIPTS.iter().for_each(|s| add(Some(s))),
        _ => p.split(',').for_each(|id| add(by_id(id))),
    }
    out
}

/// Whether a letter belongs to a script.
pub fn letter_of(script: &Script, c: char) -> bool {
    let u = c as u32;
    match script.id {
        "arabic" => {
            matches!(u, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
        }
        "devanagari" => matches!(u, 0x0900..=0x097F | 0xA8E0..=0xA8FF),
        "cyrillic" => {
            matches!(u, 0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F)
        }
        "greek" => matches!(u, 0x0370..=0x03FF | 0x1F00..=0x1FFF),
        "korean" => matches!(u, 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F),
        "thai" => matches!(u, 0x0E00..=0x0E7F),
        "tamil" => matches!(u, 0x0B80..=0x0BFF),
        "telugu" => matches!(u, 0x0C00..=0x0C7F),
        "chinese" => {
            matches!(u, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xF900..=0xFAFF)
        }
        _ => false,
    }
}

/// The share of a text's letters (and marks) that are the script's own: 0 to 1.
pub fn own_share(script: &Script, text: &str) -> f64 {
    let letters: Vec<char> = text
        .chars()
        .filter(|c| c.is_alphabetic() || letter_of(script, *c))
        .collect();
    if letters.is_empty() {
        return 0.0;
    }
    letters.iter().filter(|c| letter_of(script, **c)).count() as f64 / letters.len() as f64
}

/// The characters a recogniser knows, from its `inference.yml` (PaddleOCR's `PostProcess.character_dict`, one
/// entry a line, plain, in single quotes with `''` for a quote, or in double quotes).
pub fn parse_dict(yml: &str) -> Result<Vec<String>> {
    let mut lines = yml
        .lines()
        .skip_while(|l| l.trim_end() != "  character_dict:");
    if lines.next().is_none() {
        return Err(VisionError(
            "the text-reading model's character list is missing".into(),
        ));
    }
    let mut out = Vec::new();
    for l in lines {
        let Some(v) = l.strip_prefix("  - ") else {
            break;
        };
        let v = if let Some(inner) = v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
            inner.replace("''", "'")
        } else if let Some(inner) = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
            unescape_double(inner)
        } else {
            v.to_string()
        };
        out.push(v);
    }
    if out.is_empty() {
        return Err(VisionError(
            "the text-reading model's character list is empty".into(),
        ));
    }
    Ok(out)
}

fn unescape_double(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = it.by_ref().take(4).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Greedy CTC decoding of `[steps, classes]` probabilities: class 0 is the blank, class `k` is `dict[k - 1]`, the
/// class after the list is a space. Returns the text and how sure it is (the mean probability of its characters).
pub fn decode(probs: &[f32], classes: usize, dict: &[String]) -> (String, f32) {
    let mut text = String::new();
    let (mut sum, mut n) = (0f32, 0usize);
    let mut last = 0usize;
    for step in probs.chunks(classes) {
        let (best, p) = step
            .iter()
            .copied()
            .enumerate()
            .fold(
                (0usize, f32::MIN),
                |a, (k, v)| if v > a.1 { (k, v) } else { a },
            );
        if best != 0 && best != last {
            match dict.get(best - 1) {
                Some(ch) => text.push_str(ch),
                None => text.push(' '),
            }
            sum += p;
            n += 1;
        }
        last = best;
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (text, if n == 0 { 0.0 } else { sum / n as f32 })
}

/// A right-to-left line read left to right, put back in reading order: the order of its runs is reversed, and each
/// run of right-to-left letters too, while runs of Latin letters and digits keep their own order (PaddleOCR's
/// `pred_reverse`).
pub fn reverse_rtl(text: &str) -> String {
    let keep = |c: char| c.is_ascii_alphanumeric() || " :*./%+-".contains(c);
    let mut runs: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if keep(c) {
            cur.push(c);
        } else {
            if !cur.is_empty() {
                runs.push(std::mem::take(&mut cur));
            }
            runs.push(c.to_string());
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    runs.reverse();
    runs.concat()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Arabic-script text with letters only Persian and Urdu use (پ چ ژ گ, and Urdu's ٹ ڈ ڑ ں ے ۓ) is written with their
/// kaf and yeh (ک ی), not Arabic's (ك ي ى), which the recogniser, trained mostly on Arabic, tends to give; Urdu's
/// final heh is ہ, not ه.
pub fn persian_urdu_letters(text: &str) -> String {
    let persian = text.chars().any(|c| "پچژگٹڈڑںےۓ".contains(c));
    if !persian {
        return text.to_string();
    }
    let urdu = text.chars().any(|c| "ٹڈڑںےۓ".contains(c));
    text.chars()
        .map(|c| match c {
            'ك' => 'ک',
            'ي' | 'ى' => 'ی',
            'ه' if urdu => 'ہ',
            o => o,
        })
        .collect()
}

/// One script's recogniser, loaded.
pub struct Recognizer {
    pub script: &'static Script,
    model: rten::Model,
    dict: Vec<String>,
}

impl Recognizer {
    /// The recogniser over its two files.
    pub fn load(script: &'static Script, onnx: &Path, yml: &Path) -> Result<Recognizer> {
        let model = rten::Model::load_file(onnx).map_err(|e| {
            VisionError(format!(
                "the {} text-reading model couldn't be loaded: {e}",
                script.name
            ))
        })?;
        let yml = std::fs::read_to_string(yml)
            .map_err(|e| VisionError(format!("{}: {e}", yml.display())))?;
        Ok(Recognizer {
            script,
            model,
            dict: parse_dict(&yml)?,
        })
    }

    /// The text of a box `[x, y, w, h]` (pixels) of an RGB picture, and how sure it is.
    pub fn read_box(
        &self,
        rgb: &[u8],
        (w, h): (u32, u32),
        [bx, by, bw, bh]: [u32; 4],
    ) -> Result<(String, f32)> {
        if bw == 0 || bh == 0 || bx >= w || by >= h {
            return Ok((String::new(), 0.0));
        }
        let (bw, bh) = (bw.min(w - bx), bh.min(h - by));
        let width =
            ((LINE_HEIGHT as f32 * bw as f32 / bh as f32).ceil() as u32).clamp(8, MAX_WIDTH);
        let (lh, lw) = (LINE_HEIGHT as usize, width as usize);
        let Some(page) = image::RgbImage::from_raw(w, h, rgb.to_vec()) else {
            return Err(VisionError(
                "the picture's pixels don't match its size".into(),
            ));
        };
        let crop = image::imageops::crop_imm(&page, bx, by, bw, bh).to_image();
        let line = image::imageops::resize(
            &crop,
            width,
            LINE_HEIGHT,
            image::imageops::FilterType::Triangle,
        );
        // BGR planes, scaled to -1..1 (PaddleOCR's recogniser input)
        let mut data = vec![0f32; 3 * lh * lw];
        for (x, y, px) in line.enumerate_pixels() {
            let at = y as usize * lw + x as usize;
            for (ch, v) in [px[2], px[1], px[0]].into_iter().enumerate() {
                data[ch * lh * lw + at] = (f32::from(v) / 255.0 - 0.5) / 0.5;
            }
        }
        let input = NdTensor::from_data([1, 3, lh, lw], data);
        let out = self.model.run_one(input.view().into(), None).map_err(|e| {
            VisionError(format!("reading the {} text failed: {e}", self.script.name))
        })?;
        let out: NdTensor<f32, 3> = out.try_into().map_err(|e| {
            VisionError(format!(
                "the {} text-reading model gave an unexpected answer: {e}",
                self.script.name
            ))
        })?;
        let [_, _, classes] = out.shape();
        let probs: Vec<f32> = out.iter().copied().collect();
        let (text, sure) = decode(&probs, classes, &self.dict);
        let text = if self.script.rtl {
            persian_urdu_letters(&reverse_rtl(&text))
        } else {
            text
        };
        Ok((text, sure))
    }
}

/// Where a script's files live under a models folder (`<home>/models`), and their URLs.
pub fn dir_in(models_dir: &Path) -> PathBuf {
    models_dir.join("ocr-scripts")
}

fn url(s: &Script, file: &str) -> String {
    format!(
        "https://huggingface.co/{}/resolve/{}/{file}",
        s.repo, s.revision
    )
}

/// Whether a script's files are in `dir` (at their pinned sizes).
pub fn present(dir: &Path, s: &Script) -> bool {
    [s.onnx, s.dict].iter().all(|p| {
        dir.join(p.name)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == p.size)
    })
}

/// A script's two files in `dir`, downloaded (and checked) first when missing and `download` is true.
pub fn ensure(dir: &Path, s: &Script, download: bool) -> Result<(PathBuf, PathBuf)> {
    for (pin, file) in [(s.onnx, "inference.onnx"), (s.dict, "inference.yml")] {
        let dest = dir.join(pin.name);
        if dest.metadata().is_ok_and(|m| m.len() == pin.size) {
            continue;
        }
        if !download {
            return Err(VisionError(format!(
                "the {} text-reading model isn't downloaded yet, and downloads are turned off",
                s.name
            )));
        }
        models::fetch(&url(s, file), &dest, &pin)?;
    }
    Ok((dir.join(s.onnx.name), dir.join(s.dict.name)))
}

static LOADED: Mutex<Vec<(PathBuf, Arc<Recognizer>)>> = Mutex::new(Vec::new());

/// The recognisers nobody is reading with let go; true when there were any.
pub(crate) fn let_go() -> bool {
    LOADED.try_lock().is_ok_and(|mut held| {
        let n = held.len();
        held.retain(|(_, r)| Arc::strong_count(r) > 1);
        held.len() < n
    })
}

/// The recognisers of `scripts`, loaded once a process and shared. A script that can't be had (no download, a
/// failed one) is left out and said in the log; reading goes on with the others.
pub fn shared(dir: &Path, scripts: &[&'static Script], download: bool) -> Vec<Arc<Recognizer>> {
    crate::ocr::used();
    let mut out = Vec::new();
    for s in scripts {
        let key = dir.join(s.id);
        let Ok(mut held) = LOADED.lock() else {
            return out;
        };
        if let Some((_, r)) = held.iter().find(|(k, _)| *k == key) {
            out.push(r.clone());
            continue;
        }
        match ensure(dir, s, download).and_then(|(o, y)| Recognizer::load(s, &o, &y)) {
            Ok(r) => {
                let r = Arc::new(r);
                held.push((key, r.clone()));
                out.push(r);
            }
            Err(e) => log::warn!("text reading in {}: {e}", s.name),
        }
    }
    out
}

/// The best reading of a line: a script recogniser's when it is sure ([`SURE`]) and mostly its own letters
/// ([`OWN_LETTERS`]), the surest such; else `None` (keep ocrs's).
pub fn best(readings: &[(&Script, String, f32)]) -> Option<(String, &'static str)> {
    readings
        .iter()
        .filter(|(s, t, p)| {
            *p >= SURE
                && t.chars().filter(|c| letter_of(s, *c)).count() >= 2
                && own_share(s, t) >= OWN_LETTERS
        })
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(s, t, _)| (t.clone(), s.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_find_their_script() {
        assert_eq!(for_language("ur").map(|s| s.id), Some("arabic"));
        assert_eq!(for_language("pa-Arab").map(|s| s.id), Some("arabic"));
        assert_eq!(for_language("ur-Latn"), None);
        assert_eq!(for_language("hi").map(|s| s.id), Some("devanagari"));
        assert_eq!(for_language("ja").map(|s| s.id), Some("chinese"));
        assert_eq!(for_language("sr-Cyrl").map(|s| s.id), Some("cyrillic"));
        assert_eq!(for_language("en"), None);
        // Gurmukhi Punjabi has no recogniser yet
        assert_eq!(for_language("pa"), None);
    }

    #[test]
    fn auto_reads_arabic_script_and_the_files_language() {
        let ids = |v: Vec<&Script>| v.iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(wanted("auto", None)), ["arabic"]);
        assert_eq!(ids(wanted("auto", Some("hi"))), ["devanagari", "arabic"]);
        assert_eq!(ids(wanted("", Some("ur"))), ["arabic"]);
        assert!(wanted("latin", Some("ur")).is_empty());
        assert_eq!(ids(wanted("thai, korean, nope", None)), ["thai", "korean"]);
        assert_eq!(wanted("all", None).len(), SCRIPTS.len());
    }

    #[test]
    fn the_character_list_is_read_from_the_yaml() {
        let yml = "PostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - '!'\n  - ''''\n  - a\n  - ے\n  - \"\\u00e9\"\nOther: 1\n";
        assert_eq!(parse_dict(yml).unwrap(), ["!", "'", "a", "ے", "é"]);
        assert!(parse_dict("nothing: here\n").is_err());
    }

    #[test]
    fn ctc_drops_blanks_and_repeats() {
        let dict: Vec<String> = ["a", "b"].iter().map(|s| (*s).to_string()).collect();
        // classes: blank, a, b, space
        let p = |k: usize| {
            let mut v = vec![0.0f32; 4];
            v[k] = 0.9;
            v
        };
        let probs: Vec<f32> = [1, 1, 0, 1, 2, 3, 2].iter().flat_map(|k| p(*k)).collect();
        let (t, s) = decode(&probs, 4, &dict);
        assert_eq!(t, "aab b");
        assert!((s - 0.9).abs() < 1e-6);
    }

    #[test]
    fn right_to_left_comes_back_in_reading_order() {
        // the recogniser's left-to-right letters of "کل رقم 400 روپے"
        assert_eq!(reverse_rtl("ےپور 400 مقر لک"), "کل رقم 400 روپے");
    }

    #[test]
    fn urdu_gets_its_own_kaf_and_yeh() {
        assert_eq!(persian_urdu_letters("على نے بينك كو"), "علی نے بینک کو");
        // Arabic stays Arabic
        assert_eq!(persian_urdu_letters("على البنك"), "على البنك");
    }

    #[test]
    fn a_sure_reading_in_its_own_letters_wins() {
        let ar = by_id("arabic").unwrap();
        let hi = by_id("devanagari").unwrap();
        let r = [
            (ar, "لاہور میں بارش".to_string(), 0.93),
            (hi, "लाहौर".to_string(), 0.6),
        ];
        assert_eq!(best(&r).map(|x| x.1), Some("arabic"));
        // Latin read by the Arabic model: not its own letters
        assert_eq!(best(&[(ar, "Invoice 2026".to_string(), 0.99)]), None);
        // unsure
        assert_eq!(best(&[(ar, "لاہور".to_string(), 0.5)]), None);
    }
}
