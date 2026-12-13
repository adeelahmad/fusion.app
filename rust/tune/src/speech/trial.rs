//! A trial of a compute plugin (ADR-041, 2026-12-07): the whole remote loop on invented data, before the owner's
//! own clips ever go there. A job folder of invented clips (tones, with invented words) and a small whisper model
//! (whisper tiny, fetched once and checked against its SHA-256) is packed as a real run is, trained on the
//! plugin's GPU for a few steps, its result brought back and read; then the plugin removes what it made. Nothing
//! of the owner's is uploaded, and nothing is imported: the trial only says whether each part worked.
//!
//! The run is capped twice: the plugin stops it after `minutes` (`params.max_hours`, never more than the plugin's
//! own "Stop after this many hours"), and the most it may cost (the plugin's price for those minutes) has to fit
//! the owner's AI budgets. What it cost is written to the AI spend ledger (source `training`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::data::{Split, wav};
use super::remote::{in_work, pack_folder, unpack, usd};

/// whisper tiny (multilingual) as whisper.cpp keeps it: where it comes from, its size and SHA-256.
pub const TINY_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin";
pub const TINY_BYTES: u64 = 77_691_713;
pub const TINY_SHA256: &str = "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21";
/// A trial's run, at most (minutes): long enough to install the trainer and take a few steps.
pub const MINUTES: u32 = 20;

/// Invented lines: nothing anyone said.
const WORDS: [&str; 8] = [
    "one two three four",
    "the blue kettle sings",
    "seven small boats",
    "a quiet morning walk",
    "five green apples",
    "the clock strikes nine",
    "paper lanterns glow",
    "twelve tall windows",
];

/// Where trials keep their files: `<home>/tune/speech/trial`.
pub fn dir(home: &Path) -> PathBuf {
    super::dir(home).join("trial")
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// whisper tiny in the trial folder, fetched when it isn't there yet and checked against its SHA-256.
pub fn tiny_model(home: &Path) -> Result<PathBuf, String> {
    let d = dir(home);
    let p = d.join("ggml-tiny.bin");
    if p.is_file() && sha256_file(&p).is_ok_and(|s| s == TINY_SHA256) {
        return Ok(p);
    }
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let part = d.join("ggml-tiny.bin.part");
    let fetched = (|| -> Result<(), String> {
        let mut r = ureq::get(TINY_URL)
            .call()
            .map_err(|e| format!("fetching whisper tiny ({TINY_URL}): {e}"))?;
        let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        std::io::copy(&mut r.body_mut().as_reader(), &mut f)
            .map_err(|e| format!("fetching whisper tiny: {e}"))?;
        f.sync_all().map_err(|e| e.to_string())?;
        let got = sha256_file(&part).map_err(|e| e.to_string())?;
        if got != TINY_SHA256 {
            return Err(format!(
                "whisper tiny's file isn't the one expected (SHA-256 {got}, not {TINY_SHA256})"
            ));
        }
        std::fs::rename(&part, &p).map_err(|e| e.to_string())
    })();
    if fetched.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    fetched.map(|()| p)
}

/// A clip of `secs` seconds: two tones that change with `n`, and a little noise (16 kHz mono).
fn clip(n: usize, secs: f32) -> Vec<f32> {
    let len = (secs * 16000.0) as usize;
    let (f1, f2) = (180.0 + 37.0 * n as f32, 420.0 + 53.0 * n as f32);
    let mut rng = fastrand::Rng::with_seed(n as u64 + 1);
    (0..len)
        .map(|i| {
            let t = i as f32 / 16000.0;
            let env = (t * std::f32::consts::PI / secs).sin();
            0.3 * env
                * ((2.0 * std::f32::consts::PI * f1 * t).sin()
                    + 0.5 * (2.0 * std::f32::consts::PI * f2 * t).sin())
                + 0.01 * (rng.f32() - 0.5)
        })
        .collect()
}

/// A trial's job folder, `<trial dir>/<name>/job`: invented clips per split, `job.json` (a few steps), the
/// trainer and its pinned packages; the base model handed over as safetensors (`base`, once per model file).
/// Returns (job folder, base folder).
pub fn prepare(home: &Path, name: &str, model: &Path) -> Result<(PathBuf, PathBuf), String> {
    let m = super::ggml::open(model).map_err(|e| e.message)?;
    let base = super::base_for_trainer(home, model).map_err(|e| e.message)?;
    let job = dir(home).join(name).join("job");
    let _ = std::fs::remove_dir_all(&job);
    let io = |e: std::io::Error| format!("{}: {e}", job.display());
    for (split, n) in [(Split::Train, 8), (Split::Validation, 2), (Split::Test, 2)] {
        let d = job.join("data").join(split.name());
        std::fs::create_dir_all(&d).map_err(io)?;
        let mut meta = String::new();
        for i in 0..n {
            let k = i + split as usize * 10;
            let file = format!("trial-{k}.wav");
            std::fs::write(d.join(&file), wav(&clip(k, 1.5 + (k % 3) as f32 * 0.5))).map_err(io)?;
            meta.push_str(
                &json!({"file_name": file, "text": WORDS[k % WORDS.len()], "heard": "", "kind": "corrected",
                        "media_id": 0, "idx": k})
                .to_string(),
            );
            meta.push('\n');
        }
        std::fs::write(d.join("metadata.jsonl"), meta).map_err(io)?;
    }
    let manifest = json!({
        "format": "fusion-speech-dataset/1",
        "made": crate::store::now(),
        "counts": {"train": {"corrected": 8}, "validation": {"corrected": 2}, "test": {"corrected": 2}},
        "invented": "a trial's clips: tones with invented words, nothing anyone said",
        "layout": "audiofolder: <split>/metadata.jsonl (file_name, text) and 16 kHz mono WAV clips",
    });
    std::fs::write(
        job.join("data/manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    )
    .map_err(io)?;
    let spec = json!({
        "format": super::job::FORMAT,
        "name": name,
        "base": "../base",
        "processor_repo": m.hparams.processor_repo(),
        "data": "data",
        "out": "out",
        "language": "en",
        "epochs": 1,
        "lr": 1e-3,
        "batch": 4,
        "max_steps": 4,
        "lora": {"r": 8, "alpha": 16, "dropout": 0.05, "targets": "decoder"},
        "seed": 1,
        "trial": true,
    });
    for (f, body) in [
        (
            "job.json",
            serde_json::to_string_pretty(&spec).unwrap_or_default(),
        ),
        ("train.py", super::job::TRAIN_PY.to_string()),
        ("requirements.txt", super::job::REQUIREMENTS.to_string()),
    ] {
        std::fs::write(job.join(f), body).map_err(io)?;
    }
    Ok((job, base))
}

/// How a trial went: each part, what the trainer said and what it cost.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Outcome {
    /// Every part worked: uploaded, started, trained, brought back, cleaned up.
    pub ok: bool,
    /// Stopped before it ended (by the owner).
    pub stopped: bool,
    pub plugin: String,
    /// What it ran on, as the plugin's price says.
    pub what: String,
    /// What went wrong, in words.
    pub error: String,
    /// The trainer's exit code (`""`: no result came back).
    pub exit_code: String,
    /// The end of the trainer's log.
    pub log_tail: Vec<String>,
    /// What the plugin left there (it couldn't remove), if anything.
    pub left: String,
    pub minutes: f64,
    /// What it cost: the provider's billed figure when there is one, else its rate for the time it ran.
    pub usd: f64,
}

/// What a trial reports as it goes (shown to the owner).
pub type Say<'a> = &'a mut dyn FnMut(&str);

/// The trial on `plugin`: quote (and the budget check), pack, start, follow until done, failed or `stop`, read
/// the result. Blocks until the run ends; `stop` set ends it early (the plugin stops it there too).
pub fn run(
    home: &Path,
    plugin: &str,
    model: &Path,
    params: Value,
    stop: &AtomicBool,
    say: Say<'_>,
) -> Result<Outcome, String> {
    let (call, _) = super::remote::hooks().ok_or("this program can't call plugins")?;
    let (pid, node) = super::remote::place(&format!("plugin:{plugin}")).map_err(|e| e.message)?;
    let name = format!("trial-{}", crate::store::now() as u64);
    let work = dir(home).join(&name).join("remote");
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let with = |action: &str| {
        let mut p = params.clone();
        p["action"] = json!(action);
        p["name"] = json!(name);
        p["bundle"] = json!("job.tar");
        p["command"] = json!("sh remote.sh");
        p
    };
    let q = call(&pid, &node, with("quote"), None, &work)?;
    if let Some(e) = q["error"].as_str() {
        return Err(format!("{pid}'s price: {e}"));
    }
    let q = q["outputs"].clone();
    let rate = q["usd_per_hour"].as_f64().unwrap_or(0.0);
    let hours = q["max_hours"].as_f64().unwrap_or(0.0);
    let what = q["what"].as_str().unwrap_or(&pid).to_string();
    if let Some((check, _)) = super::remote::spend() {
        check(&name, &pid, rate * hours).map_err(|why| {
            format!(
                "the trial may cost up to {} and {why}: raise the budget in Settings › AI spend",
                usd(rate * hours)
            )
        })?;
    }
    say(&format!(
        "{what}: {} an hour, stops by itself after {:.0} minutes, so at most {}",
        usd(rate),
        hours * 60.0,
        usd(rate * hours)
    ));
    say("making the invented clips and handing whisper tiny over");
    let (job, base) = prepare(home, &name, model)?;
    pack_folder(&job, &work, &base)?;
    let started = Instant::now();
    let mut out = Outcome {
        plugin: pid.clone(),
        what: what.clone(),
        ..Outcome::default()
    };
    let mut checkpoint: Option<Value> = None;
    let mut last = String::new();
    let record = |ck: Option<&Value>, facts: Option<&Value>, out: &mut Outcome| {
        let billed = facts.and_then(|f| f["usd"].as_f64());
        let ran = started.elapsed().as_secs_f64() / 3600.0;
        let rate = ck.and_then(|c| c["usd_per_hour"].as_f64()).unwrap_or(rate);
        out.usd = billed.unwrap_or(ran * rate).max(0.0);
        out.minutes = started.elapsed().as_secs_f64() / 60.0;
        if out.usd > 0.0
            && let Some((_, record)) = super::remote::spend()
        {
            record(&name, &pid, &format!("{what} (trial)"), out.usd);
        }
    };
    say(&format!("uploading the trial job to {pid}"));
    loop {
        let action = if checkpoint.is_none() {
            "start"
        } else {
            "poll"
        };
        let r = match call(&pid, &node, with(action), checkpoint.clone(), &work) {
            Ok(r) => r,
            Err(e) if checkpoint.is_some() => {
                // the host couldn't run the node this time: try again, as a run does
                say(&format!("{pid} didn't answer ({e}); trying again"));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(e) = r["error"].as_str().filter(|e| !e.is_empty()) {
            out.error = e.to_string();
            record(checkpoint.as_ref(), r.get("facts"), &mut out);
            return Ok(out);
        }
        if r["pending"] == true {
            let ck = r["checkpoint"].clone();
            let msg = ck["message"].as_str().unwrap_or("working").to_string();
            if msg != last {
                say(&format!(
                    "{msg} ({:.0} min)",
                    started.elapsed().as_secs_f64() / 60.0
                ));
                last = msg;
            }
            checkpoint = Some(ck);
            let wait = r["retry_after_s"].as_u64().unwrap_or(60).clamp(5, 120);
            let until = Instant::now() + Duration::from_secs(wait);
            while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
            }
            if stop.load(Ordering::Relaxed) {
                say(&format!("stopping it on {pid}"));
                let s = call(&pid, &node, with("stop"), checkpoint.clone(), &work)?;
                out.stopped = true;
                if let Some(e) = s["error"].as_str() {
                    out.left = e.to_string();
                }
                record(checkpoint.as_ref(), None, &mut out);
                return Ok(out);
            }
            continue;
        }
        record(checkpoint.as_ref(), r.get("facts"), &mut out);
        out.left = r["facts"]["warning"].as_str().unwrap_or("").to_string();
        let result = r["outputs"]["result"]
            .as_str()
            .and_then(|f| in_work(&work, f))
            .ok_or_else(|| format!("{pid} answered without a result"))?;
        let back = dir(home).join(&name);
        unpack(&result, &back)?;
        let _ = std::fs::remove_file(&result);
        out.exit_code = std::fs::read_to_string(back.join("out/exit_code"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let log = std::fs::read_to_string(back.join("out/train.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
        out.log_tail = lines[lines.len().saturating_sub(15)..]
            .iter()
            .map(|l| l.to_string())
            .collect();
        let adapter = back.join("out/adapter/adapter_model.safetensors").is_file();
        out.ok = out.exit_code == "0" && adapter && out.left.is_empty();
        if out.exit_code == "0" && !adapter {
            out.error = "the trainer ended without writing an adapter".into();
        } else if out.exit_code != "0" {
            out.error = format!("the trainer stopped (exit {})", out.exit_code);
        }
        return Ok(out);
    }
}

/// The compute plugins a trial can use (as [`super::remote::places`] lists them), by id.
pub fn plugins() -> Vec<String> {
    super::remote::places()
        .iter()
        .filter_map(|p| {
            p["where"]
                .as_str()?
                .strip_prefix("plugin:")
                .map(str::to_string)
        })
        .collect()
}
