//! Fusion's own steps on another machine (ADR-134): one step's work (whisper over one recording's audio) done by the
//! Fusion of a node, or of a machine of a pool, outside any sandbox, so it can use that machine's GPU.
//!
//! The other machine gets no catalogue and no database: a [`Task`] carries everything the work needs (its settings
//! as JSON, its input files by name), and what comes back is JSON. The machine that asks reads its catalogue before
//! and writes the results after. What a build can do is its [`Worker`], put in by the app; the nodes crate carries
//! tasks there ([`crate::Remote::run_step`]).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Machine, POOL_TRIES, Place, pools, remote};

/// A step's work as it travels.
#[derive(Debug, Clone, Default)]
pub struct Task {
    /// The step (`asr.whisper`) and its version: the other machine must have the same.
    pub kind: String,
    pub version: u32,
    /// What it is, for logs.
    pub what: String,
    pub params: Value,
    pub files: Vec<TaskFile>,
    /// How long the work may take once it has the machine to itself.
    pub timeout: Duration,
}

/// A file the work reads.
#[derive(Debug, Clone, Default)]
pub struct TaskFile {
    /// What the step calls it (`audio`, `model`).
    pub name: String,
    pub path: PathBuf,
    /// Kept on the other machine for the next task (a model). Anything else is deleted there when the task ends.
    pub keep: bool,
}

/// A task as the machine doing it sees it: its files are here now.
#[derive(Debug, Clone, Default)]
pub struct Order {
    pub kind: String,
    pub params: Value,
    pub files: BTreeMap<String, PathBuf>,
}

/// Why a task has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fault {
    /// The machine went away or can't be reached: another try may work.
    Away,
    /// It can't be done there as things are (an older Fusion, no such step, no machine allowed): trying again
    /// changes nothing.
    Cant,
    /// The work itself failed.
    Failed,
    /// Stopped by the one who asked.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskError {
    pub fault: Fault,
    pub message: String,
}

impl TaskError {
    pub fn new(fault: Fault, message: impl Into<String>) -> TaskError {
        TaskError {
            fault,
            message: message.into(),
        }
    }

    pub fn away(message: impl Into<String>) -> TaskError {
        TaskError::new(Fault::Away, message)
    }

    pub fn cant(message: impl Into<String>) -> TaskError {
        TaskError::new(Fault::Cant, message)
    }

    pub fn failed(message: impl Into<String>) -> TaskError {
        TaskError::new(Fault::Failed, message)
    }
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// What this machine's Fusion can do for another: its steps (kind and version), what they run on, and the work.
pub trait Worker: Send + Sync {
    fn offers(&self) -> Vec<(String, u32)>;
    /// `cuda`, `metal` or `cpu`: what this build runs them on.
    fn device(&self) -> String;
    /// Does the work (blocking). It looks at `cancel` now and then and stops when it's set.
    fn run(&self, order: &Order, cancel: &Arc<AtomicBool>) -> Result<Value, TaskError>;
}

fn worker_cell() -> &'static RwLock<Option<Arc<dyn Worker>>> {
    static W: OnceLock<RwLock<Option<Arc<dyn Worker>>>> = OnceLock::new();
    W.get_or_init(|| RwLock::new(None))
}

/// This build's worker, put in by the app when it starts.
pub fn set_worker(w: Option<Arc<dyn Worker>>) {
    if let Ok(mut g) = worker_cell().write() {
        *g = w;
    }
}

pub fn worker() -> Option<Arc<dyn Worker>> {
    worker_cell().read().ok().and_then(|g| g.clone())
}

/// A step's name and version on the wire: `asr.whisper@1`.
pub fn tag(kind: &str, version: u32) -> String {
    format!("{kind}@{version}")
}

/// A machine that a step can run on, for pickers and for a pool's own-machines-first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepMachine {
    #[serde(flatten)]
    pub machine: Machine,
    /// Its build runs the step on a GPU.
    pub gpu: bool,
}

/// What became of a task that was handed over (ADR-156).
#[derive(Debug, Clone, PartialEq)]
pub enum Handed {
    /// Its answer, kept on this machine too until its item has come to an end.
    Done(Value),
    /// The other machine has it, or will once it can be reached: come back when woken ([`Items::wake`]), or after
    /// `look_s`. `said` tells the person how it stands.
    Waiting { said: String, look_s: u64 },
    /// The machine's Fusion doesn't keep tasks: [`run`] it, waiting for the answer.
    Old,
}

pub type HandedFuture<'a> = Pin<Box<dyn Future<Output = Result<Handed, TaskError>> + Send + 'a>>;

/// What the one who asked wants now of a task it handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Go,
    /// Its run is paused: it isn't started now; one that's going comes to its end.
    Hold,
    /// It was cancelled, or its answer is safely used: nobody needs it.
    Drop,
}

/// The items behind the tasks: the flow engine, put in by the app.
pub trait Items: Send + Sync {
    /// None: the engine isn't up yet, so nothing can be said.
    fn want(&self, item: i64) -> Option<Want>;
    /// The item's answer is here (or its task has to be handed over again). False: it wasn't waiting (yet).
    fn wake(&self, item: i64) -> bool;
}

fn items_cell() -> &'static RwLock<Option<Arc<dyn Items>>> {
    static I: OnceLock<RwLock<Option<Arc<dyn Items>>>> = OnceLock::new();
    I.get_or_init(|| RwLock::new(None))
}

pub fn set_items(i: Option<Arc<dyn Items>>) {
    since();
    if let Ok(mut g) = items_cell().write() {
        *g = i;
    }
}

pub fn items() -> Option<Arc<dyn Items>> {
    items_cell().read().ok().and_then(|g| g.clone())
}

/// Hands a task to a node, or to a machine of a pool, that carries on with it whatever becomes of this machine.
/// `key` is the same on every try of the same item, so asking again (after a restart too) finds the task already
/// there. A machine that can't be reached isn't an error: the task waits for it.
pub async fn hand(place: &Place, key: &str, item: i64, task: &Task) -> Result<Handed, TaskError> {
    let Some(_) = items() else {
        return Ok(Handed::Old);
    };
    let far = match place {
        Place::Pool(_) => pools().and(remote()),
        _ => remote(),
    };
    match far {
        Some(r) => r.hand(place, key, item, task).await,
        // the flows start a moment before the nodes do
        None if since().elapsed() < STARTING => Ok(Handed::Waiting {
            said: "Fusion is starting".into(),
            look_s: 2,
        }),
        None => Ok(Handed::Old),
    }
}

/// How long after its start a process may have no nodes yet.
const STARTING: Duration = Duration::from_secs(60);

fn since() -> Instant {
    static S: OnceLock<Instant> = OnceLock::new();
    *S.get_or_init(Instant::now)
}

pub type TaskFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, TaskError>> + Send + 'a>>;

/// The places a step of this kind can run: this machine, the nodes, the pools.
pub fn machines(kind: &str) -> Vec<StepMachine> {
    let w = worker();
    let gpu = w.as_ref().is_some_and(|w| w.device() != "cpu");
    let mut out = vec![StepMachine {
        machine: Machine {
            place: "here".into(),
            name: "This machine".into(),
            ready: true,
            note: String::new(),
        },
        gpu,
    }];
    if let Some(r) = remote() {
        out.extend(r.step_machines(kind));
    }
    if let Some(p) = pools() {
        out.extend(
            p.machines()
                .into_iter()
                .map(|machine| StepMachine { machine, gpu: true }),
        );
    }
    out
}

/// Runs a task on a node or on a machine of a pool. A run whose rented machine is taken back under it is tried
/// again on another, like a sandbox's. Dropping the future stops the work there.
pub async fn run(place: &Place, task: &Task) -> Result<Value, TaskError> {
    let far = || {
        remote().ok_or_else(|| {
            TaskError::cant(
                "other machines can't be reached from this process (is Fusion's server running?)",
            )
        })
    };
    let pool = match place {
        Place::Node(id) => return far()?.run_step(id, task).await,
        Place::Pool(id) => id,
        Place::Default | Place::Here => {
            return Err(TaskError::cant("this step's place is this machine"));
        }
    };
    let pools = pools().ok_or_else(|| {
        TaskError::cant(format!(
            "the pool {pool} can't be used: rented machines are off in this Fusion (Settings › Sandboxes › Rented \
             machines)"
        ))
    })?;
    let remote = far()?;
    let mut tries = 0;
    loop {
        tries += 1;
        // a refusal here (no such pool, the budget, the owner's no) isn't something another try changes
        let lease = pools
            .acquire_step(pool, &task.what, &task.kind)
            .await
            .map_err(TaskError::cant)?;
        let out = remote.run_step(&lease.node, task).await;
        let node = lease.node.clone();
        drop(lease);
        match out {
            Err(e) if e.fault == Fault::Away && pools.lost(&node).await => {
                if tries >= POOL_TRIES {
                    return Err(TaskError::away(format!(
                        "{e} (the pool {pool}'s machine was taken back by its provider {tries} times; use a pool \
                         without spot for this)"
                    )));
                }
                eprintln!(
                    "{}: the pool {pool}'s machine was taken back by its provider ({e}); trying again on another \
                     ({} of {POOL_TRIES})",
                    task.what,
                    tries + 1
                );
            }
            other => return other,
        }
    }
}
