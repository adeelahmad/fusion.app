//! NVIDIA's Parakeet TDT 0.6b v3 (CC BY 4.0) through sherpa-onnx: speech to text for 25 European languages, with
//! punctuation, capitals and the time of every word (ADR-137). 672 MB, downloaded once.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use sherpa_onnx::{
    OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
};

use crate::textembed::{self, Pinned};
use crate::{MlError, Result};

pub const MODEL_NAME: &str = "parakeet-tdt-0.6b-v3";
/// The samples of a second it hears.
pub const RATE: u32 = 16_000;
/// The longest piece heard at once, in seconds (its memory grows with it).
pub const LONGEST: f64 = 30.0;

/// The languages it knows (it tells which by itself).
pub const LANGUAGES: [&str; 25] = [
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

const REPO: &str = "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
const FILES: Pinned = Pinned {
    commit: "1b9656b62082e659d631466eedad15e7fa75b2e0",
    files: &[
        (
            "encoder.int8.onnx",
            653_312_901,
            "75746d7d8c3c386eb12e4a853f97bc821c577f2635aba078777ed3466c5dfd2f",
        ),
        (
            "decoder.int8.onnx",
            11_845_274,
            "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
        ),
        (
            "joiner.int8.onnx",
            6_355_277,
            "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
        ),
        (
            "tokens.txt",
            93_939,
            "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        ),
    ],
};

/// What was said in one piece of sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heard {
    pub text: String,
    /// Each word, with when it starts, in seconds from the piece's start.
    pub words: Vec<(f64, String)>,
}

type Kept = Option<(OfflineRecognizer, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn folder(cache: &Path) -> PathBuf {
    cache.join(format!("models--{}", REPO.replace('/', "--")))
}

/// Whether the model is on this computer.
pub fn here(cache: &Path) -> bool {
    let dir = folder(cache).join("snapshots").join(FILES.commit);
    FILES.files.iter().all(|(name, size, _)| {
        dir.join(name)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == *size)
    })
}

/// The model's folder, downloaded once.
pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    textembed::pinned_files(REPO, &FILES, &folder(cache), log)
}

fn load(cache: &Path) -> Result<OfflineRecognizer> {
    let dir = fetch(cache, &|l| eprintln!("{l}"))?;
    let at = |f: &str| Some(dir.join(f).to_string_lossy().into_owned());
    let config = OfflineRecognizerConfig {
        model_config: OfflineModelConfig {
            transducer: OfflineTransducerModelConfig {
                encoder: at("encoder.int8.onnx"),
                decoder: at("decoder.int8.onnx"),
                joiner: at("joiner.int8.onnx"),
            },
            tokens: at("tokens.txt"),
            num_threads: i32::try_from(crate::vision::threads()).unwrap_or(4),
            model_type: Some("nemo_transducer".into()),
            ..Default::default()
        },
        decoding_method: Some("greedy_search".into()),
        ..Default::default()
    };
    OfflineRecognizer::create(&config)
        .ok_or_else(|| MlError("the speech model Parakeet couldn't be loaded".into()))
}

/// What was said in each piece (16 kHz mono, at most [`LONGEST`] seconds each). `cache` is where the model is kept.
pub fn hear(cache: &Path, pieces: &[&[f32]]) -> Result<Vec<Heard>> {
    let here = kept()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some();
    let lease = if here {
        None
    } else {
        Some(
            fusion_memory::admit(
                "the speech model Parakeet",
                1400 * fusion_memory::MIB,
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| k.is_none()) {
        let r = load(cache)?;
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((r, room));
    }
    let (r, room) = k
        .as_mut()
        .ok_or_else(|| MlError("the speech model was let go of: try again".into()))?;
    room.touch();
    let mut out = Vec::with_capacity(pieces.len());
    for x in pieces {
        let s = r.create_stream();
        s.accept_waveform(RATE as i32, x);
        r.decode(&s);
        let got = s
            .get_result()
            .ok_or_else(|| MlError("the speech model gave no answer".into()))?;
        out.push(Heard {
            text: got.text.trim().to_string(),
            words: words(&got.tokens, got.timestamps.as_deref().unwrap_or_default()),
        });
    }
    Ok(out)
}

/// The model's word pieces put together: a piece that starts a word has a space (or `▁`) before it.
fn words(tokens: &[String], times: &[f32]) -> Vec<(f64, String)> {
    let mut out: Vec<(f64, String)> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let starts = t.starts_with([' ', '▁']);
        let t = t.trim_start_matches([' ', '▁']);
        match out.last_mut() {
            Some((_, w)) if !starts => w.push_str(t),
            _ => out.push((times.get(i).copied().map_or(0.0, f64::from), t.to_string())),
        }
    }
    out.retain(|(_, w)| !w.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_make_words() {
        let t = [" Good", " mor", "ning", ",", " all"].map(String::from);
        assert_eq!(
            words(&t, &[0.1, 0.5, 0.7, 0.9, 1.0])
                .into_iter()
                .map(|(_, w)| w)
                .collect::<Vec<_>>(),
            ["Good", "morning,", "all"]
        );
    }
}
