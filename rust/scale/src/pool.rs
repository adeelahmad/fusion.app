//! A pool's settings (`<home>/pools.json`) and the machines Fusion has rented for it (`<home>/pools-state.json`).
//!
//! Both are files on disk, as every other Fusion setting is. The state file is written after every change, so a
//! Fusion that restarts still knows what it rented: it adopts those machines again, and stops any machine of a
//! pool that it no longer knows (see `Scaler::tick`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One pool of rented machines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pool {
    /// The id a flow or a setting names it by (`pool:<id>`): letters, digits, `-` and `_`.
    pub id: String,
    /// What people see.
    pub name: String,
    /// The plugin that rents the machines (`aws`), its node in the group `compute/machine` (`machine`).
    pub plugin: String,
    pub node: String,
    /// What to ask the plugin for (an instance type such as `m8i.xlarge`); empty: the plugin's own setting.
    pub machine_type: String,
    /// Machines kept running even when idle (0: none, so an idle pool costs nothing).
    pub min: u32,
    /// The most machines at once.
    pub max: u32,
    /// Sandboxes one machine runs at once.
    pub slots: u32,
    /// A machine with nothing to do for this long is stopped (unless the pool would go under `min`).
    pub idle_minutes: f64,
    /// A machine is stopped after this long, busy or not: the cost's hard limit.
    pub max_hours: f64,
    /// A machine that hasn't joined in this long is stopped (and counted as a failed start).
    pub boot_minutes: f64,
    /// The Fusion build machines download when they start (a Linux build with the sandbox): its address and its
    /// SHA-256, which the machine checks before running it. Empty: the app fills in the latest release's.
    pub binary_url: String,
    pub binary_sha256: String,
    /// Off: nothing new starts; idle machines stop, busy ones finish first.
    pub enabled: bool,
    /// Whether a machine may start without asking: `ask` (each start waits for the owner's approval, on the
    /// Approvals page and in Telegram) or `standing` (the owner granted it ahead, until `grant_until`).
    pub grant: Grant,
    /// When a standing grant ends (seconds since 1970; 0: it doesn't).
    pub grant_until: f64,
    /// Ask the provider for spot (interruptible) machines: cheaper, but the provider may take one back at any
    /// time; a run on it is then tried again on another.
    pub spot: bool,
    /// Try the owner's own machines first: a run asking for this pool goes to one of the owner's nodes that can
    /// run sandboxes and has room (`own_slots`), and only when none has is a machine rented. On by default.
    pub own_first: bool,
    /// Runs of the pools one of the owner's own machines takes at once (it has its own work too).
    pub own_slots: u32,
}

/// Who says a pool may start a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Grant {
    /// Each start waits for the owner's approval.
    #[default]
    Ask,
    /// The owner granted starts ahead (inside the AI budgets), until `grant_until`.
    Standing,
}

impl Default for Pool {
    fn default() -> Pool {
        Pool {
            id: String::new(),
            name: String::new(),
            plugin: "aws".into(),
            node: "machine".into(),
            machine_type: String::new(),
            min: 0,
            max: 1,
            slots: 2,
            idle_minutes: 10.0,
            max_hours: 8.0,
            boot_minutes: 15.0,
            binary_url: String::new(),
            binary_sha256: String::new(),
            enabled: true,
            grant: Grant::Ask,
            grant_until: 0.0,
            spot: false,
            own_first: true,
            own_slots: 1,
        }
    }
}

impl Pool {
    pub fn slots(&self) -> u32 {
        self.slots.max(1)
    }

    /// What's wrong with it, in words, or nothing.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            out.push(format!(
                "the pool id {:?} must be letters, digits, - and _ only",
                self.id
            ));
        }
        if self.plugin.trim().is_empty() || self.node.trim().is_empty() {
            out.push("pick the plugin that rents the machines (for example aws)".into());
        }
        if self.max == 0 {
            out.push("the most machines at once must be at least 1".into());
        }
        if self.min > self.max {
            out.push(format!(
                "machines kept running ({}) can't be more than the most at once ({})",
                self.min, self.max
            ));
        }
        if !(self.max_hours > 0.0 && self.max_hours <= 72.0) {
            out.push("stop machines after 0 to 72 hours".into());
        }
        if self.idle_minutes.is_nan() || self.idle_minutes < 1.0 {
            out.push("stop idle machines after at least 1 minute".into());
        }
        if self.boot_minutes.is_nan() || self.boot_minutes < 2.0 {
            out.push("give a machine at least 2 minutes to start".into());
        }
        let sha = self.binary_sha256.trim();
        if !sha.is_empty() && (sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit())) {
            out.push("the build's SHA-256 is 64 hex digits".into());
        }
        if self.grant_until.is_nan() || self.grant_until < 0.0 {
            out.push("the standing grant's end must be a date".into());
        }
        if !self.binary_url.is_empty() && !self.binary_url.starts_with("https://") {
            out.push("the build's address must start with https://".into());
        }
        out
    }

    pub fn label(&self) -> String {
        if self.name.trim().is_empty() {
            self.id.clone()
        } else {
            self.name.clone()
        }
    }
}

/// Where a rented machine is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Asked for; booting, downloading Fusion, not yet joined.
    #[default]
    Starting,
    /// Joined: on the mesh, answering on the nodes link, able to run sandboxes.
    Ready,
    /// Asked to stop; gone once the provider says so.
    Stopping,
}

/// One machine Fusion rented.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Machine {
    /// The provider's id (`i-0abc…`).
    pub id: String,
    pub pool: String,
    /// The Fusion node it is (its key's id, made here before it started).
    pub node: String,
    /// The name it was given (`fusion-<pool>-<n>`), also its tag at the provider.
    pub name: String,
    pub phase: Phase,
    /// Seconds since 1970.
    pub launched: f64,
    /// When it last finished a run, or joined (the idle clock starts there).
    pub last_busy: f64,
    /// Its public address at the provider, for the first (key-pinned, encrypted) link; then the mesh.
    pub address: String,
    pub usd_per_hour: f64,
    /// Whether the price is the provider's list price (an estimate) rather than a billed one.
    pub estimated: bool,
    /// Why it's stopping.
    pub why: String,
    /// A spot (interruptible) machine.
    pub spot: bool,
    /// Its meter in the cost layer (ADR-112), 0 when nothing meters it.
    pub meter: i64,
    /// Runs on it now (not kept: a restart drops the runs).
    #[serde(skip)]
    pub active: u32,
}

impl Machine {
    /// What it has cost so far (or in all, once stopped) at its hourly price.
    pub fn cost(&self, now: f64) -> f64 {
        ((now - self.launched).max(0.0) / 3600.0 * self.usd_per_hour).max(0.0)
    }
}

/// What a pool did, for its log (kept short: the last 200).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Event {
    pub at: f64,
    pub pool: String,
    pub machine: String,
    pub what: String,
}

/// The whole state file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    pub machines: Vec<Machine>,
    pub log: Vec<Event>,
    /// Machines started so far (for names).
    pub started: u64,
    /// The last failed start of each pool: (pool, at, why), so a waiting run hears why.
    pub failures: Vec<(String, f64, String)>,
    /// Starts waiting for the owner's approval, one per pool at most.
    pub asks: Vec<Asked>,
    /// Spot machines the provider took back, in all.
    pub interrupted: u64,
}

/// A start the owner was asked to approve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Asked {
    pub pool: String,
    /// The approval's id (where the owner answers it).
    pub id: String,
    pub at: f64,
    /// The most the machine may cost.
    pub usd: f64,
}

pub const LOG_KEPT: usize = 200;

impl State {
    pub fn note(&mut self, at: f64, pool: &str, machine: &str, what: impl Into<String>) {
        self.log.push(Event {
            at,
            pool: pool.into(),
            machine: machine.into(),
            what: what.into(),
        });
        if self.log.len() > LOG_KEPT {
            let extra = self.log.len() - LOG_KEPT;
            self.log.drain(..extra);
        }
    }

    pub fn failed(&mut self, at: f64, pool: &str, why: &str) {
        self.failures.retain(|(p, _, _)| p != pool);
        self.failures.push((pool.into(), at, why.into()));
    }

    pub fn last_failure(&self, pool: &str) -> Option<(f64, String)> {
        self.failures
            .iter()
            .find(|(p, _, _)| p == pool)
            .map(|(_, at, why)| (*at, why.clone()))
    }
}

pub fn pools_path(home: &Path) -> PathBuf {
    home.join("pools.json")
}

pub fn state_path(home: &Path) -> PathBuf {
    home.join("pools-state.json")
}

/// The pools (none when the file is missing: the track is off until a pool is made).
pub fn load_pools(home: &Path) -> Result<Vec<Pool>, String> {
    let p = pools_path(home);
    match std::fs::read_to_string(&p) {
        Ok(t) => {
            #[derive(Deserialize)]
            struct File {
                #[serde(default)]
                pools: Vec<Pool>,
            }
            serde_json::from_str::<File>(&t)
                .map(|f| f.pools)
                .map_err(|e| format!("{} can't be read: {e}", p.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Saves the pools, refusing any with a problem (each said in words).
pub fn save_pools(home: &Path, pools: &[Pool]) -> Result<(), String> {
    let mut problems: Vec<String> = pools
        .iter()
        .flat_map(|p| {
            p.problems()
                .into_iter()
                .map(|e| format!("{}: {e}", p.label()))
        })
        .collect();
    for (i, p) in pools.iter().enumerate() {
        if pools[..i].iter().any(|q| q.id == p.id) {
            problems.push(format!("two pools are called {}", p.id));
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    write_json(&pools_path(home), &serde_json::json!({ "pools": pools }))
}

pub fn load_state(home: &Path) -> State {
    std::fs::read_to_string(state_path(home))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_state(home: &Path, st: &State) -> Result<(), String> {
    write_json(
        &state_path(home),
        &serde_json::to_value(st).map_err(|e| e.to_string())?,
    )
}

/// Written whole and then moved into place, so a crash never leaves half a file.
fn write_json(path: &Path, v: &serde_json::Value) -> Result<(), String> {
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("json.part");
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}
