//! flows.json in the home: the flow runner's settings (research/fusion-plan-2026-12-02.md §7). Every key is optional:
//!
//! ```json
//! {"enabled": true,
//!  "classes": {"gpu": 1, "cpu": null, "io": 8, "remote": {"watcher": 64}, "remote_default": 1},
//!  "gpu_with_whisper": false, "keep_done_days": 7, "derived_dir": "", "made_dir": "",
//!  "http_allow": ["api.example.com", "localhost:8188", "*.example.org", "https://hooks.example.net/flows/"],
//!  "max_parallel_runs": 4, "max_retries": 3, "retry_waits_s": [60, 300, 1800], "max_steps": 5000}
//! ```
//!
//! - `enabled`: the runner runs in the API's process (off: no flow runs, and `/api/flows…` says so);
//! - `classes`: the lanes' widths (`cpu` null: the computer's CPU count; every lane under the worker limit); `remote`
//!   per server, `watcher` being the transcriptions handed to the watcher at once;
//! - `gpu_with_whisper`: GPU steps run while the watcher transcribes (off: they wait for it);
//! - `keep_done_days`: finished items' rows are kept this long (their counts stay with the run);
//! - `derived_dir`, `made_dir`: where steps' files and made things go (`<home>/derived`, `<home>/made`);
//! - `http_allow`: where `http.request` may go (a host, `host:port`, `*.domain`, a URL prefix, or `*`); nowhere until
//!   it says (`crate::http::Allow`). LLM steps' lanes are `remote:llm:<server>` (`llm:main` is Settings › AI), sized
//!   under `classes.remote` like any other server;
//! - the engine's limits (`fusion_flow::EngineLimits`), taken at once by a running engine (`PUT /api/flows/settings`):
//!   `max_parallel_runs` (runs starting steps at once, the rest wait their turn; 0: no limit; a sub-flow's run takes no
//!   place), `max_retries` (tries again after a failure, at most, for every step), `retry_waits_s` (the waits before
//!   each, for steps that don't set their own; the last repeats), `max_steps` (steps one file may take in one run,
//!   for-each elements and shards counted: past it its next steps fail with why; 0: no limit).
//!
//! The runner reads it as it starts. Keys this build doesn't know are kept when the settings are saved.

use std::path::{Path, PathBuf};

use fusion_config::Env;
use fusion_flow::Lanes;
use fusion_resources::DerivedStore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const FILE: &str = "flows.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowSettings {
    pub enabled: bool,
    pub classes: Lanes,
    pub gpu_with_whisper: bool,
    pub keep_done_days: f64,
    pub derived_dir: String,
    pub made_dir: String,
    /// Where `http.request` may go (empty: nowhere).
    pub http_allow: Vec<String>,
    /// Runs starting steps at once (0: no limit).
    pub max_parallel_runs: usize,
    /// Tries again after a failure, at most.
    pub max_retries: u32,
    /// The waits before each try again (seconds; the last repeats).
    pub retry_waits_s: Vec<u64>,
    /// Steps one file may take in one run (0: no limit).
    pub max_steps: usize,
}

/// The engine's limits' defaults: four runs at once, three tries again after 1, 5 and 30 minutes (the jobs' waits,
/// as before), 5000 steps for a file in a run.
pub const MAX_PARALLEL_RUNS: usize = 4;
pub const MAX_RETRIES: u32 = 3;
pub const RETRY_WAITS_S: [u64; 3] = [60, 300, 1800];
pub const MAX_STEPS: usize = 5000;

/// The keys a running engine takes at once (the rest wait for a restart).
pub const LIVE: [&str; 4] = [
    "max_parallel_runs",
    "max_retries",
    "retry_waits_s",
    "max_steps",
];

impl FlowSettings {
    /// The engine's limits these settings say.
    pub fn limits(&self) -> fusion_flow::EngineLimits {
        fusion_flow::EngineLimits {
            max_parallel_runs: self.max_parallel_runs,
            max_retries: Some(self.max_retries),
            retry_waits_s: Some(self.retry_waits_s.clone()),
            max_steps: self.max_steps,
        }
    }
}

impl Default for FlowSettings {
    fn default() -> FlowSettings {
        let mut classes = Lanes::default();
        classes.remote.insert("watcher".into(), 64);
        FlowSettings {
            enabled: true,
            classes,
            gpu_with_whisper: false,
            keep_done_days: 7.0,
            derived_dir: String::new(),
            made_dir: String::new(),
            http_allow: Vec::new(),
            max_parallel_runs: MAX_PARALLEL_RUNS,
            max_retries: MAX_RETRIES,
            retry_waits_s: RETRY_WAITS_S.to_vec(),
            max_steps: MAX_STEPS,
        }
    }
}

fn raw(home: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(home.join(FILE)).ok()?;
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The settings (the defaults where flows.json is missing, can't be read, or doesn't say).
pub fn load(home: &Path) -> FlowSettings {
    let Some(mut m) = raw(home) else {
        return FlowSettings::default();
    };
    // (classes: what it says over the defaults, the watcher's lane included)
    let defaults = FlowSettings::default();
    if let Some(Value::Object(c)) = m.get_mut("classes") {
        let mut merged = serde_json::to_value(&defaults.classes).unwrap_or(Value::Null);
        if let Some(d) = merged.as_object_mut() {
            for (k, v) in c.iter() {
                if k == "remote"
                    && let (Some(Value::Object(dr)), Value::Object(vr)) = (d.get_mut("remote"), v)
                {
                    for (s, n) in vr {
                        dr.insert(s.clone(), n.clone());
                    }
                    continue;
                }
                d.insert(k.clone(), v.clone());
            }
        }
        *c = merged.as_object().cloned().unwrap_or_default();
    }
    serde_json::from_value(Value::Object(m)).unwrap_or(defaults)
}

/// flows.json with `changes` merged in (keys set to null go back to their defaults), written whole; the settings now.
pub fn save(home: &Path, changes: &Map<String, Value>) -> Result<FlowSettings, String> {
    let mut m = raw(home).unwrap_or_default();
    for (k, v) in changes {
        if v.is_null() {
            m.remove(k);
        } else {
            m.insert(k.clone(), v.clone());
        }
    }
    // (what it would read as, refused before it's written when it doesn't)
    let check: FlowSettings =
        serde_json::from_value(Value::Object(m.clone())).map_err(|e| format!("flows.json: {e}"))?;
    if check.keep_done_days < 0.0 || !check.keep_done_days.is_finite() {
        return Err("keep_done_days: a number of days, 0 or more".into());
    }
    if let Some(first) = check.limits().check().into_iter().next() {
        return Err(first);
    }
    let (_, bad) = crate::http::Allow::parse(&check.http_allow);
    if let Some(first) = bad.first() {
        return Err(format!("http_allow: {first}"));
    }
    let text = serde_json::to_string_pretty(&Value::Object(m)).map_err(|e| e.to_string())?;
    let path = home.join(FILE);
    let tmp = home.join(format!(
        ".{FILE}.{}-{:08x}.tmp",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let done = std::fs::write(&tmp, text + "\n").and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(load(home))
}

/// Where made things go: flows.json's `made_dir` (`~` expanded, relative to the home), else `<home>/made`. They stay readable in a
/// locked archive: the person opens them.
pub fn made_store(home: &Path, env: &Env) -> DerivedStore {
    let set = load(home).made_dir;
    let set = set.trim();
    if set.is_empty() {
        return DerivedStore::new(home.join("made")).readable_files();
    }
    let p = PathBuf::from(fusion_config::path::expanduser(set, env));
    DerivedStore::new(if p.is_absolute() { p } else { home.join(p) }).readable_files()
}
