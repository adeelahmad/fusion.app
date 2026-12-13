//! Before a run (preflight.py): make sure the tools and models are there (fetching the models that are
//! missing), and decide which optional stages can run. A stage that can't is switched off with a
//! one-line reason rather than failing every file. Everything the original installed with pip is part
//! of this program, so what's left to check is ffmpeg, the models and their downloads.

use std::path::{Path, PathBuf};

use fusion_audio as A;
use fusion_config::Settings;
use pycompat::Py;

use crate::batch::Features;
use crate::work::{cache_dir, text};

/// Why the run can't start (the original's `SystemExit` text).
pub type Exit = String;

/// The voice model: the setting's path, else CAM++ downloaded once into the cache.
pub fn ensure_voice_model(path: &str, cache: &Path, log: &dyn Fn(&str)) -> Result<PathBuf, String> {
    if !path.is_empty() {
        let p = PathBuf::from(fusion_reads::select::expanduser(path));
        if !p.is_file() {
            return Err(format!(
                "FileNotFoundError: voice_model not found: {}",
                p.display()
            ));
        }
        return Ok(p);
    }
    let name = "wespeaker_en_voxceleb_CAM++.onnx";
    // pinned: a fixed revision, its size and SHA-256 (fusion-ml `models`)
    fusion_ml::models::get(
        "campplus-voxceleb",
        &cache.join("models").join(name),
        100_000,
        log,
    )
    .map_err(|e| format!("RuntimeError: {e}"))
}

/// `hf:<user>/<repo>/<path/in/repo>[@revision]`: a local file in the cache, downloaded once.
pub fn hf_model(spec: &str, log: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let rest = spec[3..].trim().trim_matches('/');
    let (r, rev) = rest.split_once('@').unwrap_or((rest, ""));
    let parts: Vec<&str> = r.split('/').collect();
    if parts.len() < 3 {
        return Err(format!(
            "model {}: expected hf:<user>/<repo>/<file>",
            pycompat::str_repr(spec)
        ));
    }
    let (repo, path) = (parts[..2].join("/"), parts[2..].join("/"));
    let rev = if rev.is_empty() { "main" } else { rev };
    let dest = cache_dir()
        .join("models")
        .join("hf")
        .join(&repo)
        .join(rev)
        .join(&path);
    if dest.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Ok(dest);
    }
    let quoted: String = path
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let url = format!("https://huggingface.co/{repo}/resolve/{rev}/{quoted}");
    log(&format!("downloading {repo}/{path}"));
    fusion_ml::fetch::fetch(&url, &dest, log).map_err(|e| e.to_string())
}

/// The translator's files (the model and its tokenizer, exported by roman-urdu-translator).
pub fn translator_ready(cfg: &Settings) -> String {
    let d = PathBuf::from(text(cfg.get("translator_dir")));
    let export = d.join("export");
    if !export.join("model.pt").is_file() || !export.join("tokenizer_joint.json").is_file() {
        return format!(
            "translator not found at {} (set translator_dir)",
            d.display()
        );
    }
    String::new()
}

/// `check(cfg, log)`: the settings with what was resolved (an `hf:` model's local file), the
/// features (each stage "" or why it's off), and the voice model's path.
pub fn check(cfg: &mut Settings, log: &dyn Fn(&str)) -> Result<(Features, String), Exit> {
    // Within the local storage limit (room made when it can be), else nothing starts and the reason is said.
    if let Err(e) = fusion_reads::budget::check_here(cfg, 0) {
        return Err(e.message);
    }
    let setting = text(cfg.get("ffmpeg_path"));
    // Found, or downloaded now (once, pinned by checksum) when the computer has none.
    if let Err(e) = A::need_ffmpeg(&setting) {
        return Err(e.message);
    }
    let program = crate::batch::stages::program_engine();
    let bin = text(cfg.get("whisper_bin"));
    if program && !Path::new(&bin).is_file() {
        return Err(format!(
            "whisper.cpp not found at {bin}. Build it with: fusion setup whisper (or set whisper_bin, or leave PYTTS_WHISPER_ENGINE unset to use the whisper.cpp in this program)"
        ));
    }
    let mut model = text(cfg.get("model"));
    if model.starts_with("hf:") {
        model = hf_model(&model, log)?.to_string_lossy().into_owned();
        cfg.set("model", Py::Str(model.clone()));
    }
    // a fine-tuned model moved to the default store to keep local storage within its limit comes back first
    if let Err(e) = fusion_reads::budget::ensure_here(cfg, Path::new(&model)) {
        return Err(e.message);
    }
    if !Path::new(&model).is_file() {
        let config = fusion_config::settings::PATHS.config_file().to_string();
        return Err(format!(
            "model not found: {model}\n  set it once in {config} (model: /path/to/ggml.bin or hf:<user>/<repo>/<file>), or pass -m; large-v3/turbo resolve under the folder holding runs/ (PYTTS_ROOT)"
        ));
    }
    let args = text(cfg.get("whisper_args"));
    if shlex::split(&args).is_none() {
        return Err(format!(
            "can't parse whisper_args {}: No closing quotation",
            pycompat::str_repr(&args)
        ));
    }
    if !program
        && let Err(e) = crate::whisper::parse_extra(&shlex::split(&args).unwrap_or_default())
    {
        return Err(e);
    }
    let on = |k: &str| cfg.get(k).truthy();
    let diarize = text(cfg.get("diarize"));
    let mut f = Features {
        vad: if on("vad") {
            String::new()
        } else {
            "off".into()
        },
        classify: if on("classify") {
            String::new()
        } else {
            "off".into()
        },
        voice: if diarize != "off" {
            String::new()
        } else {
            "off".into()
        },
        translate: if on("translate") {
            String::new()
        } else {
            "off".into()
        },
        restore: Vec::new(),
    };
    let cache = cache_dir();
    if f.classify.is_empty()
        && let Err(e) = fusion_candle::inavamos::fetch(&cache.join("inavamos"), log)
    {
        f.classify = format!("inaVAMOS's models aren't here ({})", e.0);
    }
    let mut voice_model = String::new();
    if f.voice.is_empty() {
        match ensure_voice_model(&text(cfg.get("voice_model")), &cache, log) {
            Ok(p) => voice_model = p.to_string_lossy().into_owned(),
            Err(e) => f.voice = format!("no voice model ({e})"), // offline, or a bad path
        }
    }
    if diarize == "pyannote" {
        log("pyannote: not in this build; speaker turns will come from CAM++ clustering");
    }
    if f.translate.is_empty() {
        f.translate = translator_ready(cfg);
    }
    let restore = A::restore::preflight(&text(cfg.get("enhance"))).map_err(|e| e.message)?;
    f.restore = restore
        .iter()
        .map(|(k, v)| {
            (
                k.to_str(),
                if v.truthy() {
                    v.to_str()
                } else {
                    String::new()
                },
            )
        })
        .collect();
    Ok((f, voice_model))
}
