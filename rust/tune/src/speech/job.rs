//! A training job: a folder, `<home>/tune/speech/runs/<name>`, with everything the trainer needs (`job.json`, the
//! dataset, `train.py`, `requirements.txt`, `run.sh`), run in a microsandbox VM, or copied by the owner to any
//! computer with a GPU (`python train.py --job .`), its `out/` copied back and imported.
//!
//! The VM (ADR-031's runtime, as Label Studio's): Python 3.12's official image pinned by digest; the run's folder at
//! `/job`, the owner's model as `safetensors` at `/base` (read only), `/venv` and `/cache` kept between runs. Its
//! network reaches only PyPI, PyTorch's wheels and Hugging Face (the packages, and the tokenizer of the owner's
//! model family): the clips and the words never leave the computer. CPU only (a VM has no GPU): the encoder is
//! frozen and run once per clip, the decoder learns, so a few hundred lines take minutes to an hour.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::data::{self, Split};
use crate::store::value_error;

pub const TRAIN_PY: &str = include_str!("../../speech/train.py");
pub const REQUIREMENTS: &str = include_str!("../../speech/requirements.txt");
pub const RUN_SH: &str = include_str!("../../speech/run.sh");
pub const FORMAT: &str = "fusion-speech-job/1";

/// Python 3.12 (Debian bookworm, slim), pinned by its index digest (2026-11-24's build).
pub const IMAGE: &str = "python:3.12-slim-bookworm@sha256:44cf1793efa7c7a476bb0f2cff81443f4a072c90c1cb127e2924933daa3e8c64";

/// Where the VM may connect (HTTPS only): the packages and the tokenizer.
pub const HOSTS: [&str; 6] = [
    "pypi.org",
    "files.pythonhosted.org",
    "download.pytorch.org",
    "huggingface.co",
    "hf.co",
    "xethub.hf.co",
];

/// What the owner can choose (all optional).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// The model's name (`speech-1`, `speech-2`… when not given).
    pub name: String,
    pub epochs: u32,
    pub lr: f64,
    pub batch: u32,
    pub rank: u32,
    pub alpha: u32,
    /// `decoder` (the encoder frozen: what a CPU can do) or `all`.
    pub targets: String,
    /// Lines left as heard, per corrected line, from the same recordings.
    pub keep: f64,
    pub max_steps: u32,
    /// `sandbox` (Fusion's VM), `bundle` (the folder only, for a computer with a GPU), or `plugin:<id>` (a
    /// compute plugin's GPU: RunPod, AWS SageMaker; ADR-041).
    #[serde(rename = "where")]
    pub place: String,
    /// The VM's memory, in GiB.
    pub memory_gb: u32,
    /// With `sandbox`: where the VM runs, "" (Settings › Sandboxes), `here` or `node:<id>` (ADR-100: a node's own
    /// VM, the job folder sent there and the trained adapter sent back). `where: node:<id>` says the same.
    pub run_on: String,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            name: String::new(),
            epochs: 3,
            lr: 1e-3,
            batch: 8,
            rank: 16,
            alpha: 32,
            targets: "decoder".into(),
            keep: 0.5,
            max_steps: 0,
            place: "sandbox".into(),
            memory_gb: 8,
            run_on: String::new(),
        }
    }
}

impl Options {
    pub fn check(&mut self) -> Result<()> {
        if self.targets != "decoder" && self.targets != "all" {
            return Err(value_error("targets: decoder or all"));
        }
        if self.place.starts_with("node:") {
            self.run_on = std::mem::replace(&mut self.place, "sandbox".into());
        }
        self.run_on = fusion_sandbox::Place::parse(&self.run_on).text();
        if self.place != "sandbox" && self.place != "bundle" && !self.place.starts_with("plugin:") {
            return Err(value_error(
                "where: sandbox (Fusion's VM), node:<id> (a node's VM), bundle (a folder for a computer with a GPU) or \
                 plugin:<id> (a compute plugin, such as plugin:runpod or plugin:aws)",
            ));
        }
        self.epochs = self.epochs.clamp(1, 50);
        self.batch = self.batch.clamp(1, 64);
        self.rank = self.rank.clamp(1, 256);
        self.alpha = self.alpha.clamp(1, 1024);
        self.memory_gb = self.memory_gb.clamp(2, 256);
        if !(self.lr > 0.0 && self.lr < 1.0) {
            return Err(value_error("lr: between 0 and 1"));
        }
        self.keep = self.keep.clamp(0.0, 5.0);
        Ok(())
    }
}

pub fn runs_dir(home: &Path) -> PathBuf {
    super::dir(home).join("runs")
}

pub fn run_dir(home: &Path, name: &str) -> PathBuf {
    runs_dir(home).join(name)
}

/// A run, as `state.json` keeps it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct State {
    /// prepared | running | trained | imported | failed | stopped
    pub state: String,
    pub message: String,
    #[serde(default)]
    pub options: Value,
    /// The whisper.cpp model it's trained on.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub counts: Value,
    #[serde(default)]
    pub updated: f64,
}

/// The runs in this process that have a VM (so a stop can reach them).
static STOPS: Mutex<Option<HashMap<String, std::sync::mpsc::Sender<()>>>> = Mutex::new(None);

pub fn state(home: &Path, name: &str) -> Option<State> {
    let b = fusion_crypt::door::read(run_dir(home, name).join("state.json")).ok()?;
    serde_json::from_slice(&b).ok()
}

pub fn set_state(home: &Path, name: &str, f: impl FnOnce(&mut State)) -> Result<State> {
    let mut s = state(home, name).unwrap_or_default();
    f(&mut s);
    s.updated = crate::store::now();
    let p = run_dir(home, name).join("state.json");
    crate::adapter::write_atomic(&p, &serde_json::to_vec_pretty(&s).unwrap_or_default())?;
    Ok(s)
}

/// The trainer's last few lines of progress.
pub fn progress(home: &Path, name: &str) -> Vec<Value> {
    let p = run_dir(home, name).join("out").join("progress.jsonl");
    let body = fusion_crypt::door::read_to_string(p).unwrap_or_default();
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..]
        .iter()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The runs, newest first.
pub fn list(home: &Path) -> Vec<(String, State)> {
    let mut out: Vec<(String, State)> = std::fs::read_dir(runs_dir(home))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    state(home, &n).map(|s| (n, s))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.1.updated.total_cmp(&a.1.updated));
    out
}

/// The next free name, `speech-<n>`.
pub fn next_name(home: &Path) -> String {
    (1..)
        .map(|n| format!("speech-{n}"))
        .find(|n| !run_dir(home, n).exists() && !super::models::folder(home, n).exists())
        .unwrap_or_else(|| "speech".into())
}

/// What [`prepare`] made.
#[derive(Debug, Clone, Serialize)]
pub struct Prepared {
    pub name: String,
    pub dir: PathBuf,
    pub base: PathBuf,
    pub export: data::Export,
}

/// The job's folder: the dataset exported, the owner's model handed over as `safetensors` (once per model file),
/// `job.json`, the trainer and its pinned packages. Too few corrected lines (to train on, or to judge by) is an
/// error that says how many there are.
pub fn prepare(st: &Store, cfg: &Settings, home: &Path, opts: &Options) -> Result<Prepared> {
    let name = if opts.name.trim().is_empty() {
        next_name(home)
    } else {
        opts.name.trim().to_string()
    };
    crate::store::check_name(&name)?;
    let dir = run_dir(home, &name);
    if dir.exists() || super::models::folder(home, &name).exists() {
        return Err(fusion_config::PyError::new(
            "FileExistsError",
            format!("there's already a speech model or run called {name}"),
        ));
    }
    let model = super::base_model(cfg, home)?;
    // the model is read before anything is written, so a file whisper.cpp can't load stops here
    let m = super::ggml::open(&model)?;
    let lines = data::all_lines(st, home, opts.keep)?;
    let corrected = lines.iter().filter(|l| l.kind.checked()).count();
    if corrected < data::MIN_TRAIN + data::MIN_TEST {
        return Err(value_error(format!(
            "{corrected} corrected or picked lines so far: correct at least {} (on the recording pages, or ask the \
             chat to fix them), or pick them in Search, so there are {} to learn from and {} to judge by",
            data::MIN_TRAIN + data::MIN_TEST,
            data::MIN_TRAIN,
            data::MIN_TEST
        )));
    }
    let io = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    std::fs::create_dir_all(dir.join("out")).map_err(|e| io(e, &dir))?;
    // (readable while it waits for a trainer and while one works on it, here or on the computer it's copied to)
    fusion_crypt::door::leave_open(&dir).map_err(|e| io(e, &dir))?;
    let cut = super::cut();
    let decode = |p: &str, a: f64, b: f64| cut(cfg, p, a, b);
    let export = match data::export(&lines, &dir.join("data"), &decode) {
        Ok(x) => x,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    let (train, test) = (export.checked(Split::Train), export.checked(Split::Test));
    if train < data::MIN_TRAIN || test < data::MIN_TEST {
        let _ = std::fs::remove_dir_all(&dir);
        let skipped: Vec<String> = export
            .skipped
            .iter()
            .map(|(k, v)| format!("{v} {k}"))
            .collect();
        return Err(value_error(format!(
            "after cutting the clips, {train} corrected or picked lines to learn from and {test} to judge by (at least {} and \
             {}){}: correct lines in more recordings",
            data::MIN_TRAIN,
            data::MIN_TEST,
            if skipped.is_empty() {
                String::new()
            } else {
                format!("; left out: {}", skipped.join(", "))
            }
        )));
    }
    let base = match super::base_for_trainer(home, &model) {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    let language = cfg
        .get("language")
        .str_value()
        .unwrap_or("auto")
        .to_string();
    let job = json!({
        "format": FORMAT,
        "name": name,
        "base": base.to_string_lossy(),
        "ggml": model.to_string_lossy(),
        "processor_repo": m.hparams.processor_repo(),
        "data": "data",
        "out": "out",
        "language": language,
        "epochs": opts.epochs,
        "lr": opts.lr,
        "batch": opts.batch,
        "max_steps": opts.max_steps,
        "lora": {"r": opts.rank, "alpha": opts.alpha, "dropout": 0.05, "targets": opts.targets},
        "seed": 1,
    });
    for (f, body) in [
        (
            "job.json",
            serde_json::to_string_pretty(&job).unwrap_or_default(),
        ),
        ("train.py", TRAIN_PY.to_string()),
        ("requirements.txt", REQUIREMENTS.to_string()),
        ("run.sh", RUN_SH.to_string()),
        ("README.txt", readme(&name, &base)),
    ] {
        crate::adapter::write_atomic(&dir.join(f), body.as_bytes())?;
    }
    set_state(home, &name, |s| {
        s.state = "prepared".into();
        s.message = String::new();
        s.options = serde_json::to_value(opts).unwrap_or(Value::Null);
        s.base = model.to_string_lossy().into_owned();
        s.counts = export.counts.clone();
    })?;
    Ok(Prepared {
        name,
        dir,
        base,
        export,
    })
}

fn readme(name: &str, base: &Path) -> String {
    format!(
        "Fusion speech job {name}: train whisper on the lines you corrected, on any computer with a GPU.\n\n\
         1. Copy this folder, and {base} (the model as safetensors), to that computer.\n\
         2. There, with Python 3.12:  pip install -r requirements.txt\n\
         3. python train.py --job . --base <where you put the base folder>\n\
         4. Copy out/ back into this folder, then in Fusion: Datasets › Fine-tune › Speech › Import.\n\n\
         The clips and your corrected words are in data/: keep this folder private.\n",
        base = base.display()
    )
}

/// A run's files readable again, for its trainer.
pub(super) fn open_up(home: &Path, name: &str) -> Result<()> {
    let dir = run_dir(home, name);
    fusion_crypt::door::leave_open(&dir)
        .map_err(|e| fusion_config::path::os_error(&e, &dir.to_string_lossy()))
}

/// The trainer is done with a run: its clips and words are locked again, in a locked archive.
pub(super) fn close_up(home: &Path, name: &str) {
    if let Err(e) = fusion_crypt::door::lock_up(&run_dir(home, name)) {
        log::warn!("speech run {name}: its files couldn't be locked: {e}");
    }
}

/// Whether this build can train in its own VM.
pub fn can_run() -> bool {
    fusion_sandbox::any()
}

/// The job run in a VM in the background; when the trainer finishes, the adapter is merged and the model measured
/// ([`super::models::import`]). `cfg` is the settings to measure with.
pub fn start(
    home: &Path,
    name: &str,
    cfg: std::sync::Arc<Settings>,
    memory_gb: u32,
    run_on: &str,
) -> Result<State> {
    let place = fusion_sandbox::resolve(&fusion_sandbox::Place::parse(run_on));
    let exec = fusion_sandbox::exec_for(&place).map_err(|e| {
        value_error(format!(
            "the speech model can't train in a VM ({e}): train with the bundle on a computer with a GPU instead"
        ))
    })?;
    let s = state(home, name)
        .ok_or_else(|| crate::store::lookup_error(format!("there's no run {name}")))?;
    if s.state == "running" {
        return Ok(s);
    }
    let base = serde_json::from_slice::<Value>(
        &fusion_crypt::door::read(run_dir(home, name).join("job.json")).unwrap_or_default(),
    )
    .ok()
    .and_then(|j| j.get("base").and_then(Value::as_str).map(PathBuf::from))
    .ok_or_else(|| value_error(format!("{name}'s job.json is missing its base")))?;
    // the VM's memory from Fusion's memory limit (ADR-053), held while it trains; when it can't have it the
    // owner hears what to do (a smaller VM, a higher limit, or RunPod or AWS)
    let room = if place.is_remote() {
        // the node's own limit holds it there
        None
    } else {
        Some(
            fusion_memory::try_admit(
                "Training the speech model (a VM)",
                u64::from(memory_gb) * fusion_memory::GIB,
            )
            .map_err(|e| value_error(e.to_string()))?,
        )
    };
    open_up(home, name)?;
    let s = set_state(home, name, |s| {
        s.state = "running".into();
        s.message =
            "starting the VM (the first run downloads about 1 GB of Python packages)".into();
    })?;
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    STOPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(name.to_string(), tx);
    let (h, n) = (home.to_path_buf(), name.to_string());
    let spawned = std::thread::Builder::new()
        .name(format!("speech-{name}"))
        .spawn(move || {
            let outcome = vm::run(&h, &n, &base, memory_gb, exec, rx);
            drop(room);
            STOPS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .remove(&n);
            let done = match outcome {
                Ok(true) => match super::models::import(&h, &n, &cfg) {
                    Ok(_) => Ok(()),
                    Err(e) => Err(format!(
                        "trained, but the model couldn't be made: {}",
                        e.message
                    )),
                },
                Ok(false) => {
                    let _ = set_state(&h, &n, |s| {
                        s.state = "stopped".into();
                        s.message = String::new();
                    });
                    Ok(())
                }
                Err(e) => Err(e),
            };
            if let Err(e) = done {
                log::warn!("speech run {n}: {e}");
                let _ = set_state(&h, &n, |s| {
                    s.state = "failed".into();
                    s.message = e;
                });
            }
            close_up(&h, &n);
        });
    if let Err(e) = spawned {
        return set_state(home, name, |s| {
            s.state = "failed".into();
            s.message = format!("couldn't start: {e}");
        });
    }
    Ok(s)
}

/// Stops a run's VM, or its job on a compute plugin (its folder stays).
pub fn stop(home: &Path, name: &str) -> Result<State> {
    if let Some(r) = super::remote::stop(home, name) {
        return r;
    }
    let tx = STOPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .remove(name);
    match tx {
        Some(tx) => {
            let _ = tx.send(());
            set_state(home, name, |s| s.message = "stopping".into())
        }
        None => state(home, name)
            .ok_or_else(|| crate::store::lookup_error(format!("there's no run {name}"))),
    }
}

mod vm {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use fusion_sandbox::{Exec, Mount, Net, Plan};

    use super::{HOSTS, IMAGE, run_dir, set_state};

    /// The training VM: the job folder (written: its `out/` comes back from a node), the base read-only, the venv
    /// and the package cache kept where it runs; HTTPS to the package hosts only.
    pub fn plan(home: &Path, name: &str, base: &Path, memory_gb: u32) -> Plan {
        let root = super::super::dir(home);
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8)) as u8;
        Plan {
            name: format!("fusion-speech-{name}"),
            image: Some(IMAGE.into()),
            cpus,
            memory_mb: memory_gb * 1024,
            user: Some("root".into()),
            labels: vec![
                ("fusion.by".into(), "tool".into()),
                ("fusion.what".into(), "Speech model fine-tuning".into()),
            ],
            net: Net::Https(HOSTS.iter().map(|h| (*h).to_string()).collect()),
            mounts: vec![
                Mount::write(run_dir(home, name), "/job"),
                Mount::read(base, "/base"),
                Mount::staying(root.join("venv"), "/venv"),
                Mount::staying(root.join("cache"), "/cache"),
            ],
            workdir: Some("/job".into()),
            replace: true,
            ..Plan::default()
        }
    }

    /// Ok(true): trained; Ok(false): stopped.
    pub fn run(
        home: &Path,
        name: &str,
        base: &Path,
        memory_gb: u32,
        exec: Arc<dyn Exec>,
        stop: std::sync::mpsc::Receiver<()>,
    ) -> Result<bool, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("couldn't start: {e}"))?;
        let plan = plan(home, name, base, memory_gb);
        for m in plan.mounts.iter().filter(|m| m.stays) {
            std::fs::create_dir_all(&m.host).map_err(|e| format!("{}: {e}", m.host.display()))?;
        }
        rt.block_on(async move {
            let _ = set_state(home, name, |s| s.message = "training".into());
            let mut shell = exec.run(
                &plan,
                "sh /job/run.sh > /job/out/trainer.log 2>&1",
                Duration::from_secs(48 * 3600),
            );
            let out = loop {
                tokio::select! {
                    o = &mut shell => break Some(o),
                    () = tokio::time::sleep(Duration::from_millis(500)) => {
                        if stop.try_recv().is_ok() {
                            break None;
                        }
                    }
                }
            };
            let Some(out) = out else {
                drop(shell);
                let _ = exec.stop(&plan.name).await;
                return Ok(false);
            };
            let out = out.map_err(|e| format!("the trainer didn't run: {e}"))?;
            if out.code != 0 {
                let log = fusion_crypt::door::read_to_string(
                    run_dir(home, name).join("out").join("trainer.log"),
                )
                .unwrap_or_default();
                let tail: Vec<&str> = log.lines().rev().take(6).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                return Err(format!(
                    "the trainer stopped with an error (out/trainer.log): {}",
                    tail.join(" | ")
                ));
            }
            Ok(true)
        })
    }
}
