//! The trained speech models: the adapter merged into a copy of the owner's whisper.cpp model, measured on the test
//! recordings with Fusion's own whisper.cpp before and after, switched to (the `model` setting, the one it replaced
//! kept to go back to), deleted, and published.

use std::path::{Path, PathBuf};

use fusion_config::{Result, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::data::{self, Split};
use super::ggml;
use super::job;
use super::wer::{self, Count};
use crate::store::{lookup_error, value_error};

pub const FORMAT: &str = "fusion-speech-model/1";

pub fn models_dir(home: &Path) -> PathBuf {
    super::dir(home).join("models")
}

pub fn folder(home: &Path, name: &str) -> PathBuf {
    models_dir(home).join(name)
}

pub fn model_file(home: &Path, name: &str) -> PathBuf {
    folder(home, name).join("model.bin")
}

/// A model judged on lines: the corrected ones (what it should now get right) and the ones left as heard (what it
/// mustn't lose).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Score {
    pub corrected: Count,
    pub corrected_chars: Count,
    pub as_heard: Count,
    pub lines: usize,
    pub failed: usize,
}

impl Score {
    pub fn summary(&self) -> Value {
        json!({
            "wer": round(self.corrected.rate()),
            "cer": round(self.corrected_chars.rate()),
            "drift": round(self.as_heard.rate()),
            "lines": self.lines,
            "failed": self.failed,
        })
    }
}

fn round(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

/// What each line came out as, for the examples.
pub struct Heard {
    pub text: String,
    pub kind: String,
    pub got: String,
}

/// `model` on a split's clips (Fusion's whisper.cpp, the owner's settings).
pub fn score(
    model: &Path,
    rows: &[(PathBuf, String, String, String)],
    cfg: &Settings,
    transcribe: super::Transcribe,
) -> Result<(Score, Vec<Heard>)> {
    let mut s = Score::default();
    let mut heard = Vec::new();
    for (clip, text, _, kind) in rows {
        let Some(samples) = fusion_crypt::door::read(clip)
            .ok()
            .and_then(|b| data::unwav(&b))
        else {
            s.failed += 1;
            continue;
        };
        let got = match transcribe(model, &samples, cfg) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("speech: {} on {}: {e}", model.display(), clip.display());
                s.failed += 1;
                continue;
            }
        };
        if kind == "corrected" || kind == "picked" {
            s.corrected.add(wer::words(text, &got));
            s.corrected_chars.add(wer::chars(text, &got));
        } else {
            s.as_heard.add(wer::words(text, &got));
        }
        s.lines += 1;
        heard.push(Heard {
            text: text.clone(),
            kind: kind.clone(),
            got,
        });
    }
    if s.lines == 0 && !rows.is_empty() {
        return Err(value_error(format!(
            "whisper.cpp couldn't transcribe any of the {} test clips with {}",
            rows.len(),
            model.display()
        )));
    }
    Ok((s, heard))
}

/// A run's adapter merged into a copy of its base, measured before and after on the test recordings, kept as a
/// model (`report.json`). Nothing switches.
pub fn import(home: &Path, name: &str, cfg: &Settings) -> Result<Value> {
    let run = job::run_dir(home, name);
    let jb: Value = fusion_crypt::door::read(run.join("job.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| lookup_error(format!("there's no run {name}")))?;
    let adapter = run.join("out").join("adapter");
    if !adapter.join("adapter_model.safetensors").is_file() {
        return Err(value_error(format!(
            "{name} has no adapter yet ({}): train it first, or copy the trainer's out/ folder back",
            adapter.display()
        )));
    }
    let base = PathBuf::from(jb.get("ggml").and_then(Value::as_str).unwrap_or_default());
    let m = ggml::open(&base)?;
    let lora = ggml::read_lora(&adapter)?;
    let dest = folder(home, name);
    let merged = ggml::merge(&m, &lora.deltas, &dest.join("model.bin"))?;
    let io = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    std::fs::create_dir_all(dest.join("adapter")).map_err(|e| io(e, &dest))?;
    for f in ["adapter_model.safetensors", "adapter_config.json"] {
        fusion_crypt::door::copy(&adapter.join(f), &dest.join("adapter").join(f))
            .map_err(|e| io(e, &adapter))?;
    }
    let result: Value = fusion_crypt::door::read(run.join("out").join("result.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let _ = job::set_state(home, name, |s| {
        s.message = "measuring: before and after".into()
    });
    let rows = data::read_split(&run.join("data"), Split::Test)?;
    let transcribe = super::transcriber()?;
    let (before, b_heard) = score(&base, &rows, cfg, transcribe)?;
    let (after, a_heard) = score(&dest.join("model.bin"), &rows, cfg, transcribe)?;
    // a few corrected lines whose transcript changed, for the owner to see
    let examples: Vec<Value> = b_heard
        .iter()
        .zip(a_heard.iter())
        .filter(|(b, a)| (b.kind == "corrected" || b.kind == "picked") && b.got != a.got)
        .take(8)
        .map(|(b, a)| json!({"text": b.text, "before": b.got, "after": a.got}))
        .collect();
    let manifest: Value = fusion_crypt::door::read(run.join("data").join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let report = json!({
        "format": FORMAT,
        "name": name,
        "base": base.to_string_lossy(),
        "processor_repo": jb.get("processor_repo"),
        "language": jb.get("language"),
        "lora": {"rank": lora.rank, "scale": lora.scale, "weights": merged.changed, "targets": jb.pointer("/lora/targets")},
        "training": result,
        "data": manifest.get("counts"),
        "recordings": manifest.get("recordings"),
        "before": before.summary(),
        "after": after.summary(),
        "better": after.corrected.rate() < before.corrected.rate(),
        "examples": examples,
        "bytes": merged.bytes,
        "created": crate::store::now(),
    });
    crate::adapter::write_atomic(
        &dest.join("report.json"),
        &serde_json::to_vec_pretty(&report).unwrap_or_default(),
    )?;
    job::set_state(home, name, |s| {
        s.state = "imported".into();
        s.message = String::new();
    })?;
    Ok(report)
}

pub fn report(home: &Path, name: &str) -> Option<Value> {
    let b = fusion_crypt::door::read(folder(home, name).join("report.json")).ok()?;
    serde_json::from_slice(&b).ok()
}

/// The models, newest first.
pub fn list(home: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(models_dir(home))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| report(home, &e.file_name().to_string_lossy()))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| {
        let t = |v: &Value| v.get("created").and_then(Value::as_f64).unwrap_or(0.0);
        t(b).total_cmp(&t(a))
    });
    out
}

/// `active.json`: the model in use and the setting it replaced.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Active {
    pub name: String,
    /// The `model` setting before (a path or an alias), put back by "none".
    pub previous: String,
}

fn active_path(home: &Path) -> PathBuf {
    super::dir(home).join("active.json")
}

pub fn active(home: &Path) -> Option<Active> {
    let b = fusion_crypt::door::read(active_path(home)).ok()?;
    serde_json::from_slice(&b).ok()
}

/// The model in use, when the setting still points at it (the owner may have changed it since).
pub fn in_use(cfg: &Settings, home: &Path) -> Option<String> {
    let a = active(home)?;
    let set = cfg.get("model").str_value().unwrap_or_default().to_string();
    (Path::new(&set) == model_file(home, &a.name)).then_some(a.name)
}

/// Transcription switched to a model (`None`: back to the one it replaced). Takes effect for the next recording
/// transcribed; nothing already transcribed changes.
pub fn switch(api: &fusion_reads::api::Api, home: &Path, name: Option<&str>) -> Result<Value> {
    let cfg = api.cfg()?;
    let now = cfg.get("model").str_value().unwrap_or_default().to_string();
    let set = |value: &str| -> Result<()> {
        let mut d = pycompat::Dict::new();
        d.insert(
            pycompat::Py::Str("model".into()),
            pycompat::Py::Str(value.to_string()),
        );
        let d = pycompat::Py::Dict(d);
        fusion_config::settings::check(&d, api.config_path(), &api.paths, &api.env)?;
        fusion_config::settings::set_config_values(&d, &api.paths)?;
        api.cfg().map(|_| ())
    };
    match name {
        Some(n) => {
            let file = model_file(home, n);
            if !file.is_file() {
                return Err(lookup_error(format!("there's no speech model {n}")));
            }
            // going from one fine-tuned model to another keeps the first setting to go back to
            let previous = match (active(home), in_use(&cfg, home)) {
                (Some(a), Some(_)) => a.previous,
                _ => now.clone(),
            };
            set(&file.to_string_lossy())?;
            let a = Active {
                name: n.to_string(),
                previous,
            };
            crate::adapter::write_atomic(
                &active_path(home),
                &serde_json::to_vec_pretty(&a).unwrap_or_default(),
            )?;
            Ok(json!({"model": n, "file": file.to_string_lossy(), "previous": a.previous}))
        }
        None => {
            let Some(a) = active(home) else {
                return Ok(json!({"model": Value::Null, "file": now}));
            };
            if in_use(&cfg, home).is_some() && !a.previous.is_empty() {
                set(&a.previous)?;
            }
            let p = active_path(home);
            if p.exists() {
                std::fs::remove_file(&p)
                    .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
            }
            let back = api
                .cfg()?
                .get("model")
                .str_value()
                .unwrap_or_default()
                .to_string();
            Ok(json!({"model": Value::Null, "file": back}))
        }
    }
}

/// A model deleted (transcription goes back first when it's in use), with its run.
pub fn delete(api: &fusion_reads::api::Api, home: &Path, name: &str) -> Result<()> {
    let f = folder(home, name);
    let r = job::run_dir(home, name);
    if !f.exists() && !r.exists() {
        return Err(lookup_error(format!("there's no speech model {name}")));
    }
    if active(home).is_some_and(|a| a.name == name) {
        switch(api, home, None)?;
    }
    if job::state(home, name).is_some_and(|s| s.state == "running") {
        job::stop(home, name)?;
    }
    for d in [f, r] {
        if d.exists() {
            std::fs::remove_dir_all(&d)
                .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
        }
    }
    Ok(())
}

/// The model card: what it is, how it was trained, and its numbers. Never a word of the owner's recordings.
pub fn card(report: &Value, repo: &str, with_model: bool) -> String {
    let g = |p: &str| report.pointer(p).cloned().unwrap_or(Value::Null);
    let n = |p: &str| report.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let pct = |v: Value| {
        v.as_f64()
            .map_or("?".to_string(), |x| format!("{:.1}%", x * 100.0))
    };
    format!(
        "---\nlibrary_name: peft\nbase_model: {base}\ntags:\n- whisper\n- lora\n- fusion\n---\n\n# {repo}\n\n\
         A LoRA adapter for whisper made with [Fusion](https://github.com/adeelahmad/fusion.app) from the owner's own \
         corrected transcripts.\n\n- Base: a whisper.cpp model of the {base} family (the owner's own copy).\n\
         - LoRA rank {rank}, on the {targets}.\n- Trained on {train} corrected or checked lines; judged on {test} lines from \
         recordings it never saw.\n\n| | Word error rate | Character error rate |\n|---|---|---|\n\
         | Before | {wb} | {cb} |\n| After | {wa} | {ca} |\n\n{files}\n\nThe recordings and their words are not \
         published: only the adapter{and_model} and these numbers.\n",
        base = g("/processor_repo").as_str().unwrap_or("openai/whisper"),
        rank = g("/lora/rank"),
        targets = g("/lora/targets").as_str().unwrap_or("decoder"),
        train = n("/data/train/corrected") + n("/data/train/picked"),
        test = n("/data/test/corrected") + n("/data/test/picked"),
        wb = pct(g("/before/wer")),
        wa = pct(g("/after/wer")),
        cb = pct(g("/before/cer")),
        ca = pct(g("/after/cer")),
        files = if with_model {
            "Files: `adapter_model.safetensors`, `adapter_config.json` (PEFT), and `ggml-model.bin` (whisper.cpp, \
             merged)."
        } else {
            "Files: `adapter_model.safetensors`, `adapter_config.json` (PEFT)."
        },
        and_model = if with_model {
            " and the merged model"
        } else {
            ""
        },
    )
}

/// The adapter (and, when asked, the merged whisper.cpp model) published to the Hugging Face Hub.
pub fn publish(
    home: &Path,
    name: &str,
    repo: &str,
    private: bool,
    with_model: bool,
) -> Result<(String, String)> {
    let report = report(home, name)
        .ok_or_else(|| lookup_error(format!("there's no speech model {name}")))?;
    crate::hub::check_repo(repo)?;
    let hub = crate::hub::Hub::new(&crate::hub::setup(home))?;
    let dir = folder(home, name);
    let read = |p: PathBuf| {
        fusion_crypt::door::read(&p)
            .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))
    };
    let mut files = vec![
        (
            "adapter_model.safetensors".to_string(),
            read(dir.join("adapter").join("adapter_model.safetensors"))?,
        ),
        (
            "adapter_config.json".to_string(),
            read(dir.join("adapter").join("adapter_config.json"))?,
        ),
        (
            "README.md".to_string(),
            card(&report, repo, with_model).into_bytes(),
        ),
    ];
    if with_model {
        files.push(("ggml-model.bin".to_string(), read(dir.join("model.bin"))?));
    }
    hub.create(crate::hub::Repo::Model, repo, private)?;
    let commit = hub.commit(
        crate::hub::Repo::Model,
        repo,
        &files,
        &format!("Fusion speech model {name}"),
    )?;
    Ok((hub.url(crate::hub::Repo::Model, repo), commit))
}
