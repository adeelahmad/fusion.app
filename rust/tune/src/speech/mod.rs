//! Fine-tuning the speech model (ADR-038): whisper, the model Fusion transcribes with, learns from the lines the
//! owner corrected (by hand or with the chat's fixing tools), as a LoRA adapter merged back into the owner's own
//! whisper.cpp model file, judged by the word error rate on recordings it never saw, and switched to (and back)
//! only when the owner picks it.
//!
//! - [`data`]: the corrected lines as clips and words, split by recording.
//! - [`picked`]: passages the owner picked (from Search) for the dataset, their words checked or changed.
//! - [`ggml`]: whisper.cpp's model file read, handed to the trainer as `safetensors`, and the adapter merged back
//!   in the type each weight had.
//! - [`wer`]: word (and character) error rate.
//! - [`job`]: the training job: a folder (the data, the base, `train.py`, pinned packages) run in a microsandbox VM,
//!   or by the owner on any computer with a GPU.
//! - [`models`]: the trained models: merged, measured before and after, switched to and back, deleted, published.
//! - [`api`], the routes: `/api/tune/speech…`.
//!
//! Everything lives under `<home>/tune/speech`: `base/` (the owner's model as `safetensors`, made once per model
//! file), `runs/<name>/` (each job), `models/<name>/` (`model.bin`, `adapter/`, `report.json`), `active.json` (the
//! model in use and the setting it replaced), `picked.json` (the passages picked), `venv/` and `cache/` (the VM's Python packages and downloads, kept
//! so the second run needs no network).

pub mod api;
pub mod data;
pub mod ggml;
pub mod job;
pub mod models;
pub mod picked;
pub mod remote;
pub mod trial;
pub mod wer;

use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use fusion_config::{Result, Settings};
use sha2::{Digest, Sha256};

use crate::store::value_error;

pub fn dir(home: &Path) -> PathBuf {
    crate::adapter::dir(home).join("speech")
}

/// How Fusion's own whisper.cpp hears a clip with a model: `(model file, 16 kHz mono samples, settings)` to the
/// words. The app sets it (the pipeline's built-in whisper.cpp); tests set a stand-in.
pub type Transcribe = fn(&Path, &[f32], &Settings) -> std::result::Result<String, String>;

/// How a clip is cut: `(settings, recording, from, to)` to 16 kHz mono samples. ffmpeg by default.
pub type Cut = fn(&Settings, &str, f64, f64) -> std::result::Result<Vec<f32>, String>;

static TRANSCRIBE: RwLock<Option<Transcribe>> = RwLock::new(None);
static CUT: RwLock<Option<Cut>> = RwLock::new(None);

pub fn set_transcriber(f: Transcribe) {
    *TRANSCRIBE.write().unwrap_or_else(PoisonError::into_inner) = Some(f);
}

pub fn set_cut(f: Cut) {
    *CUT.write().unwrap_or_else(PoisonError::into_inner) = Some(f);
}

pub fn transcriber() -> Result<Transcribe> {
    TRANSCRIBE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .ok_or_else(|| value_error("this program can't transcribe (no whisper.cpp in it)"))
}

fn ffmpeg_cut(
    cfg: &Settings,
    path: &str,
    from: f64,
    to: f64,
) -> std::result::Result<Vec<f32>, String> {
    let setting = cfg
        .get("ffmpeg_path")
        .str_value()
        .unwrap_or_default()
        .to_string();
    data::ffmpeg_clip(&setting, path, from, to)
}

pub fn cut() -> Cut {
    CUT.read()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or(ffmpeg_cut)
}

/// The whisper.cpp model a new adapter is trained on: the one transcription uses (the `model` setting), or, while
/// a fine-tuned one is in use, the model it was made from.
pub fn base_model(cfg: &Settings, home: &Path) -> Result<PathBuf> {
    if let Some(a) = models::active(home)
        && !a.previous.is_empty()
        && Path::new(&a.previous).is_file()
    {
        return Ok(PathBuf::from(a.previous));
    }
    let set = cfg.get("model").str_value().unwrap_or_default().to_string();
    if set.starts_with("hf:") {
        return Err(value_error(
            "the speech model is set to one on Hugging Face (hf:…): set Settings › Speech to text › Model to the \
             file itself to fine-tune it",
        ));
    }
    let cache = fusion_config::speech_model::cache_dir();
    if fusion_config::speech_model::own(&set)
        .is_some_and(|o| o.file == fusion_config::speech_model::LIGHT_FILE)
    {
        // of `light`'s models, the Whisper that writes words down is the one to teach
        let file =
            fusion_config::speech_model::place(&cache, fusion_config::speech_model::LIGHT_OTHERS);
        return if file.is_file() {
            Ok(file)
        } else {
            Err(value_error(
                "the light speech model hasn't needed its Whisper part yet: set Settings › Speech to text › Model to \
                 turbo and transcribe one recording, then fine-tune",
            ))
        };
    }
    fusion_config::speech_model::here(&set, &cache).ok_or_else(|| {
        value_error(if fusion_config::speech_model::own(&set).is_some() {
            "the speech model isn't on this computer yet: it downloads with the first recording you transcribe".into()
        } else {
            format!(
                "the speech model isn't there ({set}): set Settings › Speech to text › Model to a whisper.cpp .bin file"
            )
        })
    })
}

/// A model file's name in `base/`: its path, size and time changed (cheap; a changed file gets a new one).
pub fn base_key(model: &Path) -> String {
    let meta = std::fs::metadata(model).ok();
    // (a locked one's contents: it's the same model, locked or not)
    let size = fusion_crypt::door::open(model)
        .and_then(|f| f.len())
        .unwrap_or(0);
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let h = Sha256::digest(format!("{}\n{size}\n{mtime}", model.display()).as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The base handed to the trainer (`model.safetensors` and `fusion-base.json`), made the first time: its folder.
pub fn base_for_trainer(home: &Path, model: &Path) -> Result<PathBuf> {
    // (the trainer is another program, and this is the model from before it learnt anything of the owner's)
    let all = dir(home).join("base");
    fusion_crypt::door::leave_open(&all)
        .map_err(|e| fusion_config::path::os_error(&e, &all.to_string_lossy()))?;
    let d = dir(home).join("base").join(base_key(model));
    if d.join("model.safetensors").is_file() && d.join("fusion-base.json").is_file() {
        return Ok(d);
    }
    let m = ggml::open(model)?;
    ggml::export_safetensors(&m, &d.join("model.safetensors"))?;
    Ok(d)
}
