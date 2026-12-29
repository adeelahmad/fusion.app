//! Training on another computer through a compute plugin (ADR-041): RunPod, AWS SageMaker, or any plugin with a
//! node in the group `compute/train`.
//!
//! The run's folder is made as for the VM ([`super::job::prepare`]); here it's packed into `remote/job.tar`
//! (`job/`: the run's folder, `base/`: the owner's model as safetensors, `remote.sh`: the trainer's start), the
//! plugin's node is called with `start`, then with `poll` and its checkpoint (kept in `remote/checkpoint.json`,
//! so a stop or a restart of Fusion still reaches the remote job) until it answers with the result in
//! `remote/`: a tar of `out/`, or a tar.gz holding one. That's unpacked into the run's folder and imported as
//! after the VM ([`super::models::import`]). The plugin removes what it made there (the pod, the volume, the
//! uploaded files).
//!
//! Costs (2026-12-05): before a run the plugin is asked its price (`quote`: USD an hour, and the hours it stops
//! after), and the run starts only if that most it may cost fits the owner's AI budgets ([`set_spend`]). What it
//! cost (the provider's billed amount when the plugin gives one, else its hourly rate for the time it ran) is
//! written to the AI spend ledger when it ends, however it ends; [`cost`] says how much so far.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use fusion_config::{Result, Settings};
use serde_json::{Value, json};

use super::job::{run_dir, set_state, state};
use crate::store::value_error;

pub const REMOTE_SH: &str = include_str!("../../speech/remote.sh");
/// The group a compute plugin's training node is in.
pub const GROUP: &str = "compute/train";

/// One call of a plugin's node: (plugin, node, params, checkpoint, work folder) to its reply as JSON.
pub type Call = fn(&str, &str, Value, Option<Value>, &Path) -> std::result::Result<Value, String>;
/// The compute plugins there are: `{"id", "node", "name"}` each.
pub type List = fn() -> Vec<Value>;

/// Whether a run that may cost this much (USD) fits the AI budgets: (run, plugin, usd) to Ok, or what to do.
pub type Check = fn(&str, &str, f64) -> std::result::Result<(), String>;
/// Writes what a run cost (USD) to the AI spend ledger: (run, plugin, what it ran on, usd).
pub type Record = fn(&str, &str, &str, f64);

static CALL: RwLock<Option<(Call, List)>> = RwLock::new(None);
static SPEND: RwLock<Option<(Check, Record)>> = RwLock::new(None);
/// The remote runs this process is following (so a stop can reach them).
static FOLLOWING: Mutex<Option<HashMap<String, Sender<()>>>> = Mutex::new(None);

/// How Fusion calls its plugins (the app sets it).
pub fn set_plugins(call: Call, list: List) {
    *CALL.write().unwrap_or_else(PoisonError::into_inner) = Some((call, list));
}

pub(crate) fn hooks() -> Option<(Call, List)> {
    *CALL.read().unwrap_or_else(PoisonError::into_inner)
}

/// How Fusion calls its plugins, for the other kinds of remote run (chat fine-tuning, [`crate::chat`]).
pub fn plugin_hooks() -> Option<(Call, List)> {
    hooks()
}

/// How Fusion checks and writes training costs (the app sets it, from its AI spend ledger).
pub fn set_spend(check: Check, record: Record) {
    *SPEND.write().unwrap_or_else(PoisonError::into_inner) = Some((check, record));
}

pub(crate) fn spend() -> Option<(Check, Record)> {
    *SPEND.read().unwrap_or_else(PoisonError::into_inner)
}

/// How Fusion checks and writes training costs, for the other kinds of remote run ([`crate::chat`]).
pub fn spend_hooks() -> Option<(Check, Record)> {
    spend()
}

/// `$0.12` (two places; four under ten cents).
pub fn usd(v: f64) -> String {
    if v.abs() < 0.1 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}

/// The plugin's price before a run: `{usd_per_hour, max_hours, estimated, what}`, or why there's none.
pub fn quote(plugin: &str, node: &str, work: &Path) -> std::result::Result<Value, String> {
    let (call, _) = hooks().ok_or("this program can't call plugins")?;
    let r = call(
        plugin,
        node,
        json!({"action": "quote", "name": "quote"}),
        None,
        work,
    )?;
    if let Some(e) = reply_error(&r) {
        return Err(e);
    }
    let q = r["outputs"].clone();
    if q["usd_per_hour"].as_f64().is_none_or(|p| p < 0.0) {
        return Err(format!("{plugin} gave no price"));
    }
    Ok(q)
}

/// Whether the plugin's settings work, spending (almost) nothing: `{ok, checks: [{what, ok, detail}], ...}`.
pub fn check(plugin: &str, node: &str, work: &Path) -> std::result::Result<Value, String> {
    let (call, _) = hooks().ok_or("this program can't call plugins")?;
    let r = call(
        plugin,
        node,
        json!({"action": "check", "name": "check"}),
        None,
        work,
    )?;
    if let Some(e) = reply_error(&r) {
        return Err(e);
    }
    Ok(r["outputs"].clone())
}

/// What the run has cost by `checkpoint` (seconds since `started` at `usd_per_hour`), or the provider's own
/// figure (`facts.usd`) when it gave one.
fn cost_by(checkpoint: &Value, facts: Option<&Value>, now: f64) -> f64 {
    if let Some(u) = facts.and_then(|f| f["usd"].as_f64()) {
        return u.max(0.0);
    }
    let rate = checkpoint["usd_per_hour"].as_f64().unwrap_or(0.0);
    match checkpoint["started"].as_f64() {
        Some(t) if t > 0.0 => ((now - t).max(0.0) / 3600.0 * rate).max(0.0),
        _ => 0.0,
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Writes what the run cost and hasn't been written yet (once: the amount written is kept with the run).
fn settle(home: &Path, name: &str, checkpoint: &Value, facts: Option<&Value>) -> f64 {
    let mut k = kept(home, name).unwrap_or_else(|| json!({}));
    let total = cost_by(checkpoint, facts, now());
    let written = k["spent"].as_f64().unwrap_or(0.0);
    let more = total - written;
    if more > 0.0 {
        if let Some((_, record)) = spend() {
            let plugin = k["plugin"].as_str().unwrap_or("");
            let what = k["quote"]["what"].as_str().unwrap_or(plugin);
            record(name, plugin, what, more);
        }
        k["spent"] = json!(total);
        keep(home, name, &k);
    }
    total.max(written)
}

/// The run's cost, as far as it's known: `{usd_per_hour, max_hours, max_usd, estimated, what, spent}` (spent:
/// written to the ledger, or so far while it runs); Null for a run that isn't a plugin's.
pub fn cost(home: &Path, name: &str) -> Value {
    let Some(k) = kept(home, name) else {
        return Value::Null;
    };
    let q = &k["quote"];
    let rate = k["checkpoint"]["usd_per_hour"]
        .as_f64()
        .or(q["usd_per_hour"].as_f64());
    let so_far = if k["checkpoint"].is_null() {
        k["spent"].as_f64().unwrap_or(0.0)
    } else {
        cost_by(&k["checkpoint"], None, now()).max(k["spent"].as_f64().unwrap_or(0.0))
    };
    let max_hours = q["max_hours"].as_f64();
    json!({
        "usd_per_hour": rate,
        "max_hours": max_hours,
        "max_usd": q["usd_per_hour"].as_f64().zip(max_hours).map(|(r, h)| r * h),
        "estimated": q["estimated"].as_bool().unwrap_or(true),
        "what": q["what"],
        "spent": so_far,
    })
}

/// The compute plugins (`[{"where": "plugin:runpod", "id", "node", "name"}]`).
pub fn places() -> Vec<Value> {
    hooks()
        .map(|(_, list)| list())
        .unwrap_or_default()
        .into_iter()
        .map(|mut p| {
            let id = p["id"].as_str().unwrap_or("").to_string();
            p["where"] = json!(format!("plugin:{id}"));
            p
        })
        .collect()
}

/// The plugin and node for `where: plugin:<id>`, or what to do.
pub fn place(place: &str) -> Result<(String, String)> {
    let id = place.strip_prefix("plugin:").unwrap_or(place);
    places()
        .iter()
        .find(|p| p["id"] == id)
        .map(|p| (id.to_string(), p["node"].as_str().unwrap_or("train").to_string()))
        .ok_or_else(|| {
            value_error(format!(
                "there's no compute plugin `{id}`: install one (RunPod, AWS SageMaker, Lambda, Azure ML) in Settings › Plugins"
            ))
        })
}

fn remote_dir(home: &Path, name: &str) -> PathBuf {
    run_dir(home, name).join("remote")
}

/// The remote job's plugin and checkpoint, as kept.
fn kept(home: &Path, name: &str) -> Option<Value> {
    serde_json::from_slice(
        &fusion_crypt::door::read(remote_dir(home, name).join("checkpoint.json")).ok()?,
    )
    .ok()
}

/// The checkpoint replaced, the rest kept (the plugin, its quote, what was written to the ledger).
fn keep_checkpoint(home: &Path, name: &str, checkpoint: Value) {
    let mut k = kept(home, name).unwrap_or_else(|| json!({}));
    k["checkpoint"] = checkpoint;
    keep(home, name, &k);
}

fn keep(home: &Path, name: &str, v: &Value) {
    let _ = crate::adapter::write_atomic(
        &remote_dir(home, name).join("checkpoint.json"),
        v.to_string().as_bytes(),
    );
}

/// The run's folder and the base model packed as one tar, `remote/job.tar` (the run's own files, not its
/// `out/`, `remote/` or state).
pub fn pack(home: &Path, name: &str, base: &Path) -> std::result::Result<PathBuf, String> {
    pack_folder(&run_dir(home, name), &remote_dir(home, name), base)
}

/// A job folder (`dir`: job.json, train.py, data/...) and the base model packed as `<remote>/job.tar`, as a
/// compute plugin takes it: `job/`, `base/` and `remote.sh`.
pub fn pack_folder(dir: &Path, remote: &Path, base: &Path) -> std::result::Result<PathBuf, String> {
    std::fs::create_dir_all(remote).map_err(|e| format!("{}: {e}", remote.display()))?;
    let to = remote.join("job.tar");
    let part = remote.join("job.tar.part");
    let made = (|| -> std::io::Result<()> {
        let mut t = tar::Builder::new(std::fs::File::create(&part)?);
        t.follow_symlinks(true);
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let n = e.file_name().to_string_lossy().into_owned();
            if matches!(
                n.as_str(),
                "out" | "remote" | "state.json" | "README.txt" | ".left-open"
            ) {
                continue;
            }
            let path = e.path();
            if path.is_dir() {
                t.append_dir_all(format!("job/{n}"), &path)?;
            } else {
                t.append_path_with_name(&path, format!("job/{n}"))?;
            }
        }
        t.append_dir_all("base", base)?;
        let mut h = tar::Header::new_gnu();
        h.set_size(REMOTE_SH.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        t.append_data(&mut h, "remote.sh", REMOTE_SH.as_bytes())?;
        t.into_inner()?.sync_all()
    })();
    match made.and_then(|()| std::fs::rename(&part, &to)) {
        Ok(()) => Ok(to),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(format!("packing the job: {e}"))
        }
    }
}

/// The result unpacked into the run's folder: a tar of `out/`, or a tar(.gz) holding `out.tar`.
pub fn unpack(result: &Path, run: &Path) -> std::result::Result<(), String> {
    let mut f = std::fs::File::open(result).map_err(|e| format!("the result: {e}"))?;
    let mut magic = [0u8; 2];
    let gz = f.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b];
    let f = std::fs::File::open(result).map_err(|e| format!("the result: {e}"))?;
    let reader: Box<dyn Read> = if gz {
        Box::new(flate2::read::GzDecoder::new(f))
    } else {
        Box::new(f)
    };
    let mut found = false;
    let mut a = tar::Archive::new(reader);
    let inner = result.with_file_name("inner.tar");
    for e in a
        .entries()
        .map_err(|e| format!("the result isn't a tar: {e}"))?
    {
        let mut e = e.map_err(|e| format!("the result: {e}"))?;
        let path = e
            .path()
            .map_err(|e| format!("the result: {e}"))?
            .into_owned();
        let p = path.strip_prefix("./").unwrap_or(&path);
        if p == Path::new("out.tar") {
            e.unpack(&inner).map_err(|e| format!("the result: {e}"))?;
            let r = unpack(&inner, run);
            let _ = std::fs::remove_file(&inner);
            return r;
        }
        if p.starts_with("out") {
            found = true;
            e.unpack_in(run)
                .map_err(|e| format!("unpacking the result: {e}"))?;
        }
    }
    if found {
        Ok(())
    } else {
        Err("the result holds no out/ folder".into())
    }
}

/// What the trainer said when it failed (its exit code and the end of its log), if it did.
fn trainer_failed(run: &Path) -> Option<String> {
    let code = fusion_crypt::door::read_to_string(run.join("out/exit_code")).ok()?;
    let code = code.trim();
    if code == "0" {
        return None;
    }
    let log = fusion_crypt::door::read_to_string(run.join("out/train.log")).unwrap_or_default();
    let last: Vec<&str> = log
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(3)
        .collect();
    Some(format!(
        "the trainer stopped (exit {code}): {}",
        last.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}

/// Packs the run, then follows it on the plugin in the background (start, polls, result, import).
pub fn start(
    home: &Path,
    name: &str,
    cfg: Arc<Settings>,
    plugin: &str,
    node: &str,
) -> Result<super::job::State> {
    let Some((call, _)) = hooks() else {
        return Err(value_error("this program can't call plugins"));
    };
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
    let work = remote_dir(home, name);
    std::fs::create_dir_all(&work).map_err(|e| value_error(format!("{}: {e}", work.display())))?;
    let q = check_budget(name, plugin, quote(plugin, node, &work))?;
    super::job::open_up(home, name)?;
    keep(
        home,
        name,
        &json!({"plugin": plugin, "node": node, "checkpoint": null, "quote": q}),
    );
    let s = set_state(home, name, |s| {
        s.state = "running".into();
        s.message = format!("packing the job for {plugin}");
    })?;
    follow(home, name, cfg, call, Some(base));
    Ok(s)
}

/// The run goes ahead when the most it may cost (its hourly price for the hours it stops after) fits the AI
/// budgets; with no price, only when no budget is set.
fn check_budget(
    name: &str,
    plugin: &str,
    quote: std::result::Result<Value, String>,
) -> Result<Value> {
    let Some((check, _)) = spend() else {
        return Ok(quote.unwrap_or(Value::Null));
    };
    match quote {
        Ok(q) => {
            let rate = q["usd_per_hour"].as_f64().unwrap_or(0.0);
            let hours = q["max_hours"].as_f64().unwrap_or(4.0);
            check(name, plugin, rate * hours).map_err(|why| {
                value_error(format!(
                    "Training on {plugin} may cost up to {} ({hours} h at {} an hour{}), and {why}. Lower \
                     \"Stop after this many hours\" in the plugin's settings (Settings › Plugins), or raise the \
                     budget in Settings › AI spend.",
                    usd(rate * hours),
                    usd(rate),
                    if q["estimated"] == true { ", estimated" } else { "" },
                ))
            })?;
            Ok(q)
        }
        Err(e) => match check(name, plugin, f64::MAX) {
            Ok(()) => {
                log::warn!(
                    "speech run {name}: no price from {plugin} ({e}); its cost won't be counted"
                );
                Ok(Value::Null)
            }
            Err(_) => Err(value_error(format!(
                "Fusion couldn't get {plugin}'s price ({e}), and an AI budget is set, so it won't start a run it \
                 can't price. Fix the plugin's settings (Settings › Plugins), or remove the budget in Settings › \
                 AI spend."
            ))),
        },
    }
}

/// Following again, after a restart of Fusion, the remote runs that were running.
pub fn resume(home: &Path, cfg: &Arc<Settings>) {
    let Some((call, _)) = hooks() else { return };
    for (name, s) in super::job::list(home) {
        let following = FOLLOWING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|m| m.contains_key(&name));
        if s.state == "running"
            && !following
            && kept(home, &name).is_some_and(|k| !k["checkpoint"].is_null())
        {
            follow(home, &name, cfg.clone(), call, None);
        }
    }
}

fn follow(home: &Path, name: &str, cfg: Arc<Settings>, call: Call, base: Option<PathBuf>) {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    FOLLOWING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(name.to_string(), tx);
    let (h, n) = (home.to_path_buf(), name.to_string());
    let spawned = std::thread::Builder::new()
        .name(format!("speech-remote-{name}"))
        .spawn(move || {
            let outcome = run(&h, &n, call, base, &rx);
            FOLLOWING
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
            super::job::close_up(&h, &n);
        });
    if let Err(e) = spawned {
        let _ = set_state(home, name, |s| {
            s.state = "failed".into();
            s.message = format!("couldn't start: {e}");
        });
    }
}

fn reply_error(r: &Value) -> Option<String> {
    r["error"]
        .as_str()
        .filter(|e| !e.is_empty())
        .map(str::to_string)
}

/// Ok(true): trained and unpacked; Ok(false): stopped.
fn run(
    home: &Path,
    name: &str,
    call: Call,
    base: Option<PathBuf>,
    stop: &Receiver<()>,
) -> std::result::Result<bool, String> {
    let k = kept(home, name).ok_or("the run's remote checkpoint is missing")?;
    let plugin = k["plugin"].as_str().unwrap_or("").to_string();
    let node = k["node"].as_str().unwrap_or("train").to_string();
    let work = remote_dir(home, name);
    let mut checkpoint = (!k["checkpoint"].is_null()).then(|| k["checkpoint"].clone());
    if let Some(base) = base {
        pack(home, name, &base)?;
        let _ = set_state(home, name, |s| {
            s.message = format!("uploading the job to {plugin}")
        });
    }
    let params = |action: &str| json!({"action": action, "name": name, "bundle": "job.tar", "command": "sh remote.sh"});
    loop {
        let action = if checkpoint.is_none() {
            "start"
        } else {
            "poll"
        };
        let r = call(&plugin, &node, params(action), checkpoint.clone(), &work)?;
        if let Some(e) = reply_error(&r) {
            if let Some(ck) = &checkpoint {
                let spent = settle(home, name, ck, r.get("facts"));
                keep_checkpoint(home, name, Value::Null);
                if spent > 0.0 {
                    return Err(format!("{plugin}: {e} (it cost about {})", usd(spent)));
                }
            }
            return Err(format!("{plugin}: {e}"));
        }
        if r["pending"] == true {
            let ck = r["checkpoint"].clone();
            keep_checkpoint(home, name, ck.clone());
            if action == "start" {
                let _ = std::fs::remove_file(work.join("job.tar"));
            }
            let msg = ck["message"].as_str().unwrap_or("training").to_string();
            let so_far = cost_by(&ck, None, now());
            let money = if ck["usd_per_hour"].as_f64().is_some_and(|r| r > 0.0) {
                format!(" (about {} so far)", usd(so_far))
            } else {
                String::new()
            };
            keep_progress(home, name, &ck);
            let _ = set_state(home, name, |s| {
                s.message = format!("{plugin}: {msg}{money}")
            });
            checkpoint = Some(ck);
            let wait = r["retry_after_s"].as_u64().unwrap_or(60).clamp(1, 3600);
            match stop.recv_timeout(Duration::from_secs(wait)) {
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                    let r = call(&plugin, &node, params("stop"), checkpoint.clone(), &work);
                    if let Some(ck) = &checkpoint {
                        settle(home, name, ck, None);
                    }
                    keep_checkpoint(home, name, Value::Null);
                    return match r {
                        Ok(r) => match reply_error(&r) {
                            Some(e) => Err(format!("stopped, but {plugin} says: {e}")),
                            None => Ok(false),
                        },
                        Err(e) => Err(format!("stopped, but {plugin} couldn't be told: {e}")),
                    };
                }
            }
        }
        if let Some(ck) = &checkpoint {
            settle(home, name, ck, r.get("facts"));
        }
        let result = r["outputs"]["result"]
            .as_str()
            .ok_or_else(|| format!("{plugin} answered without a result"))?;
        let file = in_work(&work, result).ok_or("the result isn't in the run's folder")?;
        let run = run_dir(home, name);
        let _ = std::fs::remove_dir_all(run.join("out"));
        unpack(&file, &run)?;
        let _ = std::fs::remove_file(&file);
        let mut k = kept(home, name).unwrap_or_else(|| json!({"plugin": plugin, "node": node}));
        k["checkpoint"] = Value::Null;
        k["facts"] = r["facts"].clone();
        keep(home, name, &k);
        if let Some(why) = trainer_failed(&run) {
            return Err(why);
        }
        if let Some(w) = r["facts"]["warning"].as_str() {
            log::warn!("speech run {name}: {w}");
        }
        return Ok(true);
    }
}

/// How far the remote trainer said it is, where a run on this computer writes it (`out/progress.jsonl`): the page
/// shows both the same way. The result's own replaces it at the end.
fn keep_progress(home: &Path, name: &str, ck: &Value) {
    let Some(lines) = ck["progress"].as_array().filter(|l| !l.is_empty()) else {
        return;
    };
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let out = run_dir(home, name).join("out");
    let done = std::fs::create_dir_all(&out)
        .and_then(|()| fusion_crypt::door::put(out.join("progress.jsonl"), body));
    if let Err(e) = done {
        log::warn!("speech run {name}: its progress can't be kept: {e}");
    }
}

/// A file the plugin names, in its work folder.
pub fn in_work(work: &Path, name: &str) -> Option<PathBuf> {
    let p = Path::new(name.strip_prefix("/work/").unwrap_or(name));
    p.components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
        .then(|| work.join(p))
}

/// Stops a remote run: its thread told to, or, when none follows it (after a restart), the plugin itself.
/// None when it isn't a remote run.
pub fn stop(home: &Path, name: &str) -> Option<Result<super::job::State>> {
    let k = kept(home, name)?;
    let tx = FOLLOWING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .remove(name);
    if let Some(tx) = tx {
        let _ = tx.send(());
        return Some(set_state(home, name, |s| s.message = "stopping".into()));
    }
    if k["checkpoint"].is_null() {
        return None;
    }
    let (call, _) = hooks()?;
    let plugin = k["plugin"].as_str().unwrap_or("");
    let r = call(
        plugin,
        k["node"].as_str().unwrap_or("train"),
        json!({"action": "stop", "name": name}),
        Some(k["checkpoint"].clone()),
        &remote_dir(home, name),
    );
    settle(home, name, &k["checkpoint"], None);
    keep_checkpoint(home, name, Value::Null);
    super::job::close_up(home, name);
    Some(set_state(home, name, |s| {
        match r.map(|v| reply_error(&v)) {
            Ok(None) => {
                s.state = "stopped".into();
                s.message = String::new();
            }
            Ok(Some(e)) | Err(e) => {
                s.state = "failed".into();
                s.message = format!("stopping on {plugin}: {e}");
            }
        }
    }))
}
