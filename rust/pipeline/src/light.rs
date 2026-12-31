//! The speech model `light` (ADR-145), for computers without a graphics chip: three small models that share the work,
//! each downloaded the first time it's needed.
//! - A 60 MB Whisper says which language each half minute is in. It's the file the `model` setting stands for.
//! - Parakeet (fusion-ml) writes down the 25 languages it knows, many times faster than the sound lasts on four cores.
//! - A Whisper with its weights rounded to five bits hears every other language, more slowly.
//!
//! A language set in Settings goes straight to the model that knows it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fusion_config::speech_model as own;
use fusion_ml::parakeet;
use fusion_reads::text::Seg;

use crate::whisper::{self, Opts};

const RATE: f64 = parakeet::RATE as f64;
/// Shorter than this (seconds), a piece doesn't say what language it's in: it goes with the one before it.
const TELLING: f64 = 3.0;
/// Quieter than this all the way (of a full scale of 1), sound holds no speech.
const SILENCE: f32 = 1e-4;

/// The models beside the one that tells the languages apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Parakeet,
    Whisper,
}

/// Where a part comes from: its file (Parakeet: its folder's cache), downloaded or not as the caller likes.
pub type Get<'a> = &'a dyn Fn(Part) -> Result<PathBuf, String>;

/// Whether this model file is `light`'s.
pub fn is(model: &Path) -> bool {
    model.file_name().is_some_and(|n| n == own::LIGHT_FILE)
}

fn whisper_file() -> PathBuf {
    own::place(&crate::work::cache_dir(), own::LIGHT_OTHERS)
}

/// Whether a part is on this computer.
pub fn here(part: Part) -> bool {
    match part {
        Part::Parakeet => parakeet::here(&crate::work::cache_dir()),
        Part::Whisper => whisper_file().is_file(),
    }
}

/// A part, downloaded now (once) when it isn't here.
pub fn get(part: Part, log: &dyn Fn(&str)) -> Result<PathBuf, String> {
    match part {
        Part::Parakeet => {
            let cache = crate::work::cache_dir();
            parakeet::fetch(&cache, log).map_err(|e| e.0)?;
            Ok(cache)
        }
        Part::Whisper => {
            let o = own::LIGHT_OTHERS;
            let file = whisper_file();
            if !file.is_file() {
                log(&format!(
                    "downloading the speech model for more languages ({}), once",
                    o.size
                ));
            }
            fusion_ml::models::get(o.id, &file, 1, log).map_err(|e| e.0)
        }
    }
}

/// What a language's speech is heard with; None when the language isn't known (`auto`).
pub fn part_for(language: &str) -> Option<Part> {
    match language.trim() {
        "" | "auto" => None,
        l if parakeet::LANGUAGES.contains(&l) => Some(Part::Parakeet),
        _ => Some(Part::Whisper),
    }
}

/// Loads what's here of the models a language needs, so the first thing said isn't kept waiting.
pub fn warm(o: &Opts) -> Result<(), String> {
    let quiet = vec![0.0f32; parakeet::RATE as usize];
    let part = part_for(&o.language);
    if part.is_none() {
        whisper::languages(&o.model, &quiet, o.threads)?;
    }
    if part != Some(Part::Whisper) && here(Part::Parakeet) {
        parakeet::hear(&crate::work::cache_dir(), &[&quiet]).map_err(|e| e.0)?;
    }
    Ok(())
}

/// `whisper::transcribe` for `light`: 16 kHz mono samples in, segments (seconds) out.
pub fn transcribe(
    o: &Opts,
    samples: &[f32],
    progress: impl FnMut(i32) + 'static,
    mut stop: impl FnMut() -> bool,
    get: Get<'_>,
) -> Result<Vec<Seg>, String> {
    if samples.iter().all(|x| x.abs() < SILENCE) {
        return Ok(Vec::new());
    }
    let pieces = at_quiet(samples, RATE, &[], parakeet::LONGEST);
    let slice = |a: f64, b: f64| {
        let end = ((b * RATE).round() as usize).min(samples.len());
        &samples[((a * RATE).round() as usize).min(end)..end]
    };
    let parts = match part_for(&o.language) {
        Some(p) => vec![p; pieces.len()],
        None => {
            let clips: Vec<&[f32]> = pieces.iter().map(|&(a, b)| slice(a, b)).collect();
            let odds = languages(o, &clips)?;
            choose(
                &odds
                    .iter()
                    .map(|p| p.as_deref().map(european))
                    .collect::<Vec<_>>(),
            )
        }
    };
    let progress = Rc::new(RefCell::new(progress));
    let total = (samples.len() as f64 / RATE).max(0.001);
    let mut out: Vec<Seg> = Vec::new();
    for (part, a, b) in runs(&pieces, &parts) {
        if stop() {
            return Err("stopped".into());
        }
        let from = get(part)?;
        match part {
            Part::Parakeet => {
                for &(a, b) in pieces.iter().filter(|p| p.0 >= a && p.1 <= b) {
                    if stop() {
                        return Err("stopped".into());
                    }
                    let clip = slice(a, b);
                    // (too short to hold a word)
                    if clip.len() >= parakeet::RATE as usize / 10 {
                        for h in parakeet::hear(&from, &[clip]).map_err(|e| e.0)? {
                            let words = h.words.iter().map(|w| w.1.clone());
                            let said: Vec<_> = words.zip(h.sure.iter().copied()).collect();
                            whisper::doubt(&said, parakeet::DOUBT);
                            out.extend(later(sentence_lines(&h.words, b - a), a));
                        }
                    }
                    (progress.borrow_mut())((100.0 * b / total) as i32);
                }
            }
            Part::Whisper => {
                // (it finds out which language it is by itself: the small model takes spoken Urdu for Hindi)
                let told = progress.clone();
                let o = Opts {
                    model: from,
                    ..o.clone()
                };
                let segs = whisper::one_model(
                    &o,
                    slice(a, b),
                    move |pct| {
                        let at = a + (b - a) * f64::from(pct.clamp(0, 100)) / 100.0;
                        (told.borrow_mut())((100.0 * at / total) as i32);
                    },
                    None,
                )?
                .0;
                out.extend(later(segs, a));
            }
        }
    }
    Ok(out)
}

/// Segments of a piece, on the clock of the sound it was cut from.
fn later(segs: Vec<Seg>, by: f64) -> impl Iterator<Item = Seg> {
    segs.into_iter()
        .map(move |(a, b, t)| (a.map(|a| a + by), b.map(|b| b + by), t))
}

/// How likely a clip is in each language Whisper knows (0 to 1).
pub type Odds = Vec<(&'static str, f32)>;

/// What language each clip is in, by the small Whisper; None where it's too short to tell.
pub fn languages(o: &Opts, clips: &[&[f32]]) -> Result<Vec<Option<Odds>>, String> {
    clips
        .iter()
        .map(|c| {
            if (c.len() as f64) < TELLING * RATE && clips.len() > 1 {
                return Ok(None);
            }
            whisper::languages(&o.model, c, o.threads).map(Some)
        })
        .collect()
}

/// How likely a clip is in a language Parakeet knows.
pub fn european(odds: &[(&'static str, f32)]) -> f64 {
    odds.iter()
        .filter(|(l, _)| parakeet::LANGUAGES.contains(l))
        .map(|(_, p)| f64::from(*p))
        .sum()
}

/// Each piece's model. A piece is judged with the recording around it, since one half minute can mislead: its own
/// odds count as much as everything's average.
fn choose(odds: &[Option<f64>]) -> Vec<Part> {
    let known: Vec<f64> = odds.iter().flatten().copied().collect();
    let all = known.iter().sum::<f64>() / known.len().max(1) as f64;
    let of = |p: f64| {
        if p >= 0.5 {
            Part::Parakeet
        } else {
            Part::Whisper
        }
    };
    let mut last = of(all);
    odds.iter()
        .map(|p| {
            if let Some(p) = p {
                last = of(f64::midpoint(*p, all));
            }
            last
        })
        .collect()
}

/// Pieces next to each other with the same model, as one: (model, start, end).
fn runs(pieces: &[(f64, f64)], parts: &[Part]) -> Vec<(Part, f64, f64)> {
    let mut out: Vec<(Part, f64, f64)> = Vec::new();
    for (&(a, b), &p) in pieces.iter().zip(parts) {
        match out.last_mut() {
            Some(last) if last.0 == p => last.2 = b,
            _ => out.push((p, a, b)),
        }
    }
    out
}

/// Spans (seconds) of at most `most` seconds covering `spans` (none: all of the audio), long ones cut where it is
/// quietest in their last third.
pub fn at_quiet(x: &[f32], sr: f64, spans: &[(f64, f64)], most: f64) -> Vec<(f64, f64)> {
    let total = x.len() as f64 / sr;
    let all = [(0.0, total)];
    let mut out = Vec::new();
    for &(a, b) in if spans.is_empty() { &all[..] } else { spans } {
        let (mut a, b) = (a.max(0.0), b.min(total));
        while b - a > most {
            // tenths of a second, the quietest of them
            let tenth = (sr / 10.0).max(1.0) as usize;
            let from = ((a + most * 2.0 / 3.0) * sr) as usize;
            let to = (((a + most) * sr) as usize).min(x.len());
            let cut = x[from.min(to)..to]
                .chunks_exact(tenth)
                .map(|c| c.iter().map(|v| v * v).sum::<f32>())
                .enumerate()
                .min_by(|p, q| p.1.total_cmp(&q.1))
                .map_or(a + most, |(n, _)| {
                    (from + n * tenth + tenth / 2) as f64 / sr
                });
            out.push((a, cut));
            a = cut;
        }
        if b > a {
            out.push((a, b));
        }
    }
    out
}

/// Words and when each starts, as lines: a sentence each, or up to a second's pause; `end` is where the audio ends.
pub fn sentence_lines(words: &[(f64, String)], end: f64) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    let mut line: Vec<&str> = Vec::new();
    let mut start = 0.0;
    for (n, (at, w)) in words.iter().enumerate() {
        if line.is_empty() {
            start = *at;
        }
        line.push(w);
        let next = words.get(n + 1).map_or(end, |w| w.0);
        // a word is over within half a second or so of its start, a long one a little later
        let over = next.min(at + 0.3 + 0.05 * w.chars().count() as f64);
        let ends = w.ends_with(['.', '?', '!', '…']);
        if ends || next - at > 1.5 || n + 1 == words.len() {
            out.push((Some(start), Some(over.max(start)), line.join(" ")));
            line.clear();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_language_goes_to_the_model_that_knows_it() {
        assert_eq!(part_for("en"), Some(Part::Parakeet));
        assert_eq!(part_for("ur"), Some(Part::Whisper));
        assert_eq!(part_for("auto"), None);
        assert_eq!(part_for(""), None);
    }

    #[test]
    fn pieces_are_judged_with_the_recording_around_them() {
        use Part::{Parakeet as P, Whisper as W};
        // one doubtful half minute in an English recording stays with the rest
        assert_eq!(choose(&[Some(0.99), Some(0.3), Some(0.98)]), [P, P, P]);
        // someone who changes language is followed, and a short end goes with what came before it
        assert_eq!(
            choose(&[Some(0.99), Some(0.99), Some(0.01), None]),
            [P, P, W, W]
        );
        assert_eq!(choose(&[None]), [W]);
        assert_eq!(choose(&[]), []);
    }

    #[test]
    fn neighbours_with_one_model_are_heard_together() {
        use Part::{Parakeet as P, Whisper as W};
        let pieces = [(0.0, 20.0), (20.0, 45.0), (45.0, 60.0)];
        assert_eq!(runs(&pieces, &[W, W, P]), [(W, 0.0, 45.0), (P, 45.0, 60.0)]);
    }

    #[test]
    fn only_the_light_file_is_light() {
        assert!(is(Path::new("/cache/models/whisper/light.bin")));
        assert!(!is(Path::new("/models/ggml-large-v3.bin")));
    }
}
