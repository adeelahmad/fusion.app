//! The runner: flows.db, the step catalogue, the host, the lanes and the scheduler thread. One per
//! home (a lock file beside flows.db makes sure), in the API process (P4 starts it in
//! `start_services` and stops it in `serve`).

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::Catalog;
use crate::clock::{Clock, SystemClock};
use crate::db;
use crate::error::{FailureClass, FlowError, Problem};
use crate::flow::{Budget, Flow, Plan};
use crate::predicate::Router;
use crate::retry::RetryPolicy;
use crate::sched::{Cmd, Msg, Sched};
use crate::step::{Host, RunId, StepEnv};
use crate::store::{Feed, OutputStore, Resources, Scope};

/// Where an item is (§7's state machine, with `sharded`: a node item whose shards are items of their
/// own, waiting for them):
///
/// ```text
/// pending ──inputs ready──▶ ready ──claim──▶ running ──▶ done | cached | skipped
///                             ▲                 │──transient/rate──▶ retry ──next_at──▶ ready
///                             │                 │──blocked──▶ blocked ──capability back / recheck──▶ ready
///                             │                 │──blocked on <server>:down──▶ blocked ──one probe answered──▶ ready
///                             │                 │──permanent / out of tries / crashes ≥ 2──▶ failed
///                             │                 │──review node──▶ waiting ──approve──▶ ready (reject: cancelled)
///                             │                 │──shards──▶ sharded ──all shards finished──▶ done | failed
///                             └── crash recovery (running at start) ─┘          cancel: any ──▶ cancelled
/// ```
///
/// A need ending in `:down` ([`is_down`]) is a server that isn't answering (ADR-029). The blocked re-check is the
/// server's, not each item's: one of its items at a time (the oldest of a running run) goes back to ready after a
/// wait (`down_first_s`, doubled each time it's still down, at most `down_max_s`: `retry::down_wait`), and once it
/// gets past the step without that need, every item blocked on it in a running run goes on at once. Items of the
/// server's lane (`remote:<server>`) wait with them without trying it while it's down. Waiting and re-checking
/// count no try; every other need keeps its items' own re-check (`blocked_recheck_s`, 600 s).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemState {
    Pending,
    Ready,
    Running,
    Sharded,
    Waiting,
    Retry,
    Blocked,
    Done,
    Cached,
    Skipped,
    Failed,
    Cancelled,
}

impl ItemState {
    pub const ALL: [ItemState; 12] = [
        ItemState::Pending,
        ItemState::Ready,
        ItemState::Running,
        ItemState::Sharded,
        ItemState::Waiting,
        ItemState::Retry,
        ItemState::Blocked,
        ItemState::Done,
        ItemState::Cached,
        ItemState::Skipped,
        ItemState::Failed,
        ItemState::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ItemState::Pending => "pending",
            ItemState::Ready => "ready",
            ItemState::Running => "running",
            ItemState::Sharded => "sharded",
            ItemState::Waiting => "waiting",
            ItemState::Retry => "retry",
            ItemState::Blocked => "blocked",
            ItemState::Done => "done",
            ItemState::Cached => "cached",
            ItemState::Skipped => "skipped",
            ItemState::Failed => "failed",
            ItemState::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<ItemState> {
        ItemState::ALL.into_iter().find(|x| x.as_str() == s)
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// Nothing more happens to it unless asked (retry) or fed again.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ItemState::Done
                | ItemState::Cached
                | ItemState::Skipped
                | ItemState::Failed
                | ItemState::Cancelled
        )
    }

    /// Finished with its values final: the nodes after it can go on.
    pub fn is_complete(self) -> bool {
        matches!(
            self,
            ItemState::Done | ItemState::Cached | ItemState::Skipped
        )
    }
}

/// Where a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunPhase {
    Running,
    Paused,
    Cancelling,
    Done,
    Cancelled,
    /// It couldn't go on (its flow no longer compiles: a step is gone).
    Failed,
}

impl RunPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            RunPhase::Running => "running",
            RunPhase::Paused => "paused",
            RunPhase::Cancelling => "cancelling",
            RunPhase::Done => "done",
            RunPhase::Cancelled => "cancelled",
            RunPhase::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<RunPhase> {
        [
            RunPhase::Running,
            RunPhase::Paused,
            RunPhase::Cancelling,
            RunPhase::Done,
            RunPhase::Cancelled,
            RunPhase::Failed,
        ]
        .into_iter()
        .find(|p| p.as_str() == s)
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            RunPhase::Running | RunPhase::Paused | RunPhase::Cancelling
        )
    }
}

/// Runs' priorities: interactive and manual runs before live ones, live before backfills.
pub mod priority {
    pub const INTERACTIVE: i64 = 30;
    pub const MANUAL: i64 = 20;
    pub const LIVE: i64 = 10;
    pub const BACKFILL: i64 = 0;
}

/// The lanes' widths (flows.json `classes: {gpu: 1, cpu: N, io: 8, remote: {"comfyui:main": 1}}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lanes {
    pub gpu: usize,
    /// None: the computer's CPU count (always capped by the host's worker limit).
    pub cpu: Option<usize>,
    pub io: usize,
    /// Per remote server.
    pub remote: BTreeMap<String, usize>,
    /// A remote server not named above.
    pub remote_default: usize,
}

impl Default for Lanes {
    fn default() -> Lanes {
        Lanes {
            gpu: 1,
            cpu: None,
            io: 8,
            remote: BTreeMap::new(),
            remote_default: 1,
        }
    }
}

/// How a runner is set up. P4 fills it from `<home>` and flows.json.
#[derive(Clone)]
pub struct RunnerConfig {
    /// `<home>/flows.db`
    pub db: PathBuf,
    /// Items' work folders go under it (`<home>/cache/flows`).
    pub work_root: PathBuf,
    pub lanes: Lanes,
    /// Let GPU steps run while a transcription run is going (off: they wait for it).
    pub gpu_with_whisper: bool,
    pub store: Arc<dyn OutputStore>,
    pub resources: Arc<dyn Resources>,
    pub clock: Arc<dyn Clock>,
    /// Where steps run; None: the runtime `Runner::start` is called in.
    pub handle: Option<tokio::runtime::Handle>,
    /// Finished items' rows are deleted after this long (their counts kept with the run).
    pub keep_done_days: f64,
    /// At most this many of a run's items are unfinished at once; its feed waits for room.
    pub feed_window: usize,
    /// Resources asked for at a time.
    pub feed_page: usize,
    /// How often live feeds look for new resources (events wake them sooner).
    pub feed_poll_s: f64,
    /// Catalogue commits are batched at this many items, or after `commit_ms`.
    pub commit_rows: usize,
    pub commit_ms: u64,
    /// After a cancel, a step that doesn't stop is aborted after this long.
    pub cancel_grace_s: f64,
    /// A paused run's step that hasn't come to a place it can stop at after this long is stopped there (it runs
    /// again after Resume).
    pub pause_patience_s: f64,
    /// Running items' leases are renewed this often, and last `lease_s`.
    pub heartbeat_s: f64,
    pub lease_s: f64,
    /// flow.progress at most this often per run; flow.item at most this many a second.
    pub progress_every_s: f64,
    pub item_events_per_s: u32,
    /// A seed for the retries' jitter (tests).
    pub seed: Option<u64>,
    /// A server that isn't answering (items blocked on `<server>:down`) is tried again by one of its items after
    /// this wait, doubled each time it still doesn't answer, up to `down_max_s` (ADR-029).
    pub down_first_s: f64,
    pub down_max_s: f64,
    /// The app's memory budget (ADR-053): an item whose step says what it needs (`StepSpec::memory_mb`, a
    /// node's own) starts only once there's room, and holds it while it runs. None: no budget.
    pub memory: Option<Arc<dyn MemoryGate>>,
    /// The engine's limits as it starts ([`Runner::set_limits`] changes them while it runs).
    pub limits: EngineLimits,
}

/// The engine's limits (flows.json; Flows › Engine settings; `fusion flow settings`; `PUT /api/flows/settings`).
/// They apply at once, to runs going too. The defaults here are none: the app's flows.json gives its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineLimits {
    /// At most this many runs start steps at once (0: no limit); the rest wait their turn, oldest and most
    /// urgent first. A sub-flow's run (`flow.call`, [`RunOptions::nested`]) takes no place: its caller waits for it.
    pub max_parallel_runs: usize,
    /// A step is tried again at most this many times after it fails (None: as the step says).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u32>,
    /// The waits (seconds) before each try again, for steps that don't set their own (None: 60, 300, 1800); with
    /// more tries than waits, the last wait repeats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_waits_s: Option<Vec<u64>>,
    /// At most this many steps for one resource in one run (each node, each element of a for-each, each
    /// shard): past it the resource's next steps fail with why (0: no limit). It stops a flow that fans out without end.
    pub max_steps: usize,
}

impl EngineLimits {
    /// A step's retry policy under these limits: the engine's waits where the step keeps the built-in ones, then at
    /// most `max_retries` tries again (the last wait repeated when there are more tries than waits).
    pub fn policy(&self, own: &RetryPolicy) -> RetryPolicy {
        let mut p = own.clone();
        let builtin = *own == RetryPolicy::default();
        if builtin && let Some(w) = self.retry_waits_s.as_ref().filter(|w| !w.is_empty()) {
            p.waits_s = w.clone();
        }
        if let Some(m) = self.max_retries {
            let m = m as usize;
            if p.waits_s.len() > m {
                p.waits_s.truncate(m);
            } else if builtin && let Some(last) = p.waits_s.last().copied() {
                p.waits_s.resize(m, last);
            }
        }
        p
    }

    /// What's wrong with them (empty: nothing).
    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.max_retries.is_some_and(|m| m > 100) {
            out.push("max_retries: at most 100".to_string());
        }
        if let Some(w) = &self.retry_waits_s {
            if w.is_empty() {
                out.push("retry_waits_s: at least one wait (seconds)".to_string());
            }
            if w.iter().any(|s| *s > 7 * 86_400) {
                out.push("retry_waits_s: each wait at most a week (604800 seconds)".to_string());
            }
        }
        out
    }
}

/// What the engine is doing now (`GET /api/flows/engine`, the System page's Workflow engine).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineView {
    /// Runs not finished (running, paused, cancelling).
    pub runs_active: usize,
    /// Runs with steps running now.
    pub runs_working: usize,
    /// Runs with steps ready that wait for a place (`max_parallel_runs`).
    pub runs_waiting: Vec<String>,
    /// Steps running now.
    pub steps_running: usize,
    /// Steps ready to start, over every run.
    pub steps_ready: i64,
    /// Per lane: steps running, and how many may.
    pub lanes: BTreeMap<String, [usize; 2]>,
    /// The app's pause (`now`, `finish`), or None.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// A transcription run is going (GPU steps wait for it unless `gpu_with_whisper`).
    pub transcribing: bool,
}

/// What the memory budget says to an item that needs `mb`.
pub enum Room {
    /// Room, held until this is dropped (when the item's step ends).
    Held(Box<dyn std::any::Any + Send>),
    /// Not now: the item stays ready and is tried again (why, for the log).
    Wait(String),
    /// Never under this limit: the item fails with why and what to do.
    Never(String),
}

/// The app's memory budget, as the runner sees it (ADR-053).
pub trait MemoryGate: Send + Sync {
    /// Room for `mb` MiB for `what`, now or not.
    fn admit(&self, what: &str, mb: u64) -> Room;
}

impl RunnerConfig {
    pub fn new(
        db: PathBuf,
        work_root: PathBuf,
        store: Arc<dyn OutputStore>,
        resources: Arc<dyn Resources>,
    ) -> RunnerConfig {
        RunnerConfig {
            db,
            work_root,
            lanes: Lanes::default(),
            gpu_with_whisper: false,
            store,
            resources,
            clock: Arc::new(SystemClock),
            handle: None,
            keep_done_days: 7.0,
            feed_window: 2048,
            feed_page: 512,
            feed_poll_s: 5.0,
            commit_rows: 50,
            commit_ms: 200,
            cancel_grace_s: 10.0,
            pause_patience_s: 10.0,
            heartbeat_s: 30.0,
            lease_s: 90.0,
            progress_every_s: 1.0,
            item_events_per_s: 20,
            seed: None,
            down_first_s: 15.0,
            down_max_s: 300.0,
            memory: None,
            limits: EngineLimits::default(),
        }
    }
}

/// What a need ends with when its server isn't answering at all (ADR-029): `llm:main:down`, `comfyui:main:down`.
pub const DOWN: &str = ":down";

/// Whether a blocked item's need is a server that isn't answering (`<server>:down`).
pub fn is_down(needs: &str) -> bool {
    needs.len() > DOWN.len() && needs.ends_with(DOWN)
}

/// The server of a `<server>:down` need (the need itself otherwise).
pub fn down_server(needs: &str) -> &str {
    needs.strip_suffix(DOWN).unwrap_or(needs)
}

/// How a manual run starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunOptions {
    /// Over the default (manual; backfill when `backfill`).
    pub priority: Option<i64>,
    pub backfill: bool,
    /// Nodes switched off for this run only (the run dialog's toggles, P16): each is skipped, and so is what
    /// depends only on it. The run keeps the flow as it ran (`runs.definition`), with these nodes' `when` never.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// A sub-flow's run (`flow.call`): its caller waits for it, so it takes no place under `max_parallel_runs`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub nested: bool,
    /// Started by this webhook (its id): the run's trigger is `hook:<id>`, not `manual`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    /// What a loop or a caller hands the flow ([`INPUT_STEP`] nodes): an object whose fields (`value`, `index`) are
    /// laid over the params of each of the flow's input nodes, for this run only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    /// Settings for this run only, by node id: each one's fields are laid over that node's params (a page's own
    /// dialog runs a built-in flow with the choices made there). The flow itself stays as it is.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
}

/// The step that gives a flow what it was handed ([`RunOptions::input`]): a loop's element or round.
pub const INPUT_STEP: &str = "flow.input";

/// A score given through the API (`POST /api/flows/scores`, ADR-079 part 3): a person's or an agent's judgement of a
/// run's result for one resource (a review, an eval), kept beside the nodes' own scores.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScoreIn {
    pub run: String,
    pub resource: i64,
    pub node: Option<String>,
    pub name: String,
    pub value: f64,
    pub note: Option<String>,
}

/// Which items (for listing and retrying): by node, state and id; empty means any.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemFilter {
    pub node: Option<String>,
    pub states: Vec<ItemState>,
    pub ids: Vec<i64>,
    /// One resource's items (its path through the flow, for the run's trace view).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<i64>,
}

/// Events the app (and the plugins' hooks, later) tell the runner about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum HookEvent {
    /// Resources were catalogued: live `resource.added` feeds look now.
    ResourceAdded,
    /// Recordings were catalogued or transcribed: live `media.*` feeds look now.
    MediaAdded,
    MediaTranscribed,
    /// Something blocked items wait for is back (ComfyUI answers, a tool was installed); None: anything. A
    /// `<server>:down` named here is no longer waited on: its items go on at once.
    Capability {
        needs: Option<String>,
    },
    /// A step ran on a resource outside the engine (the watcher's pipeline): `step.done` flows take it.
    StepDone {
        step: String,
        resource: i64,
    },
    /// A resource got a tag (lowercase): live `tag.added` and `tag.added:<tag>` runs take it.
    TagAdded {
        resource: i64,
        tag: String,
    },
}

/// A run, as listed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunInfo {
    pub id: String,
    pub flow: String,
    pub flow_version: u32,
    pub trigger: String,
    pub scope: Option<Value>,
    pub state: String,
    pub priority: i64,
    /// Items by node and state (`{"ocr": {"done": 10, "failed": 1}}`), with those already cleaned away.
    pub counts: Value,
    pub cursor: Option<Value>,
    pub budget: Option<Value>,
    pub spent: f64,
    pub created: f64,
    pub started: Option<f64>,
    pub finished: Option<f64>,
    pub updated: f64,
    pub error: Option<String>,
}

/// An item, as listed.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ItemInfo {
    pub id: i64,
    pub run: String,
    pub resource: i64,
    pub node: String,
    pub shard: String,
    pub parent: Option<i64>,
    pub state: String,
    pub lane: String,
    pub attempt: i64,
    pub crashes: i64,
    pub next_at: Option<f64>,
    pub failure: Option<FailureClass>,
    pub error: Option<String>,
    pub progress: Option<f64>,
    pub memo: Option<String>,
    pub created: f64,
    pub updated: f64,
    /// When its last try started (None before it first runs, and for items made before flows.db schema 3).
    pub started: Option<f64>,
}

/// One node of a run, its items taken together: how many in each state, the tries, how long they took.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StepStats {
    pub node: String,
    pub items: i64,
    pub states: BTreeMap<String, i64>,
    /// Tries over all its items, and the items that took more than one.
    pub tries: i64,
    pub retried: i64,
    pub crashes: i64,
    /// Seconds, over the items that finished (done or failed) and have a start time.
    pub timed: i64,
    pub mean_s: Option<f64>,
    pub max_s: Option<f64>,
    pub total_s: Option<f64>,
    /// When its first item started and its last one finished.
    pub first_start: Option<f64>,
    pub last_end: Option<f64>,
    /// The latest error, and the item it came from.
    pub error: Option<String>,
    pub error_item: Option<i64>,
}

/// One of a run's kept events (`flow.run` and `flow.item`), in order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EventInfo {
    pub seq: i64,
    pub at: f64,
    pub data: Value,
}

/// A dry run's answer: how many items each entry node would get, how many of those the memo already
/// has, over the first `limit` resources of the scope.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PlanPreview {
    pub flow: String,
    pub version: u32,
    /// Resources looked at, and those the flow takes.
    pub resources: u64,
    pub taken: u64,
    pub nodes: BTreeMap<String, NodePreview>,
    /// The scope has more than was looked at.
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NodePreview {
    pub entry: bool,
    /// Entry nodes: the items it would get. Others: at most this many (what they get depends on the
    /// values before them).
    pub items: u64,
    /// Entry nodes: items the memo already has.
    pub cached: u64,
    pub lane: String,
}

/// A flow as the runner keeps it: its definition and its plan.
pub(crate) struct Compiled {
    pub(crate) flow: Flow,
    pub(crate) plan: Arc<Plan>,
}

/// What the caller's threads and the scheduler thread share.
pub(crate) struct Shared {
    pub(crate) cfg: RunnerConfig,
    pub(crate) catalog: Arc<Catalog>,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) env: Arc<StepEnv>,
    pub(crate) flows: RwLock<BTreeMap<String, Arc<Compiled>>>,
    /// The engine's limits now ([`Runner::set_limits`]).
    pub(crate) limits: RwLock<EngineLimits>,
    /// What it's doing, as the scheduler last saw it.
    pub(crate) view: Mutex<EngineView>,
    reader: Mutex<Connection>,
}

pub struct Runner {
    tx: mpsc::Sender<Msg>,
    shared: Arc<Shared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn lock_file(db: &std::path::Path) -> Result<File, String> {
    let mut name = db.as_os_str().to_owned();
    name.push(".lock");
    let path = PathBuf::from(name);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    }
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("can't open {}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "another flow runner is using {} (another Fusion running from this home?)",
            db.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("can't lock {}: {e}", path.display())),
    }
}

impl Runner {
    /// Opens flows.db, takes back what a crash left running (and poisons items that keep crashing), and
    /// starts the scheduler thread.
    pub fn start(
        cfg: RunnerConfig,
        cat: Catalog,
        host: Arc<dyn Host>,
    ) -> Result<Arc<Runner>, String> {
        let mut cfg = cfg;
        cfg.resources = Arc::new(crate::store::WithNone(cfg.resources.clone()));
        let lock = lock_file(&cfg.db)?;
        let conn = db::open(&cfg.db)?;
        let reader = db::open(&cfg.db)?;
        let handle = match cfg.handle.clone() {
            Some(h) => h,
            None => tokio::runtime::Handle::try_current().map_err(|_| {
                "the flow runner starts inside a tokio runtime (or with RunnerConfig::handle)"
                    .to_string()
            })?,
        };
        let env = Arc::new(StepEnv {
            host: host.clone(),
            work_root: cfg.work_root.clone(),
        });
        let limits = RwLock::new(cfg.limits.clone());
        let shared = Arc::new(Shared {
            cfg,
            limits,
            view: Mutex::new(EngineView::default()),
            catalog: Arc::new(cat),
            host,
            env,
            flows: RwLock::new(BTreeMap::new()),
            reader: Mutex::new(reader),
        });
        let (tx, rx) = mpsc::channel();
        let mut sched = Sched::new(shared.clone(), conn, rx, tx.clone(), handle, lock);
        sched.recover()?;
        let thread = std::thread::Builder::new()
            .name("fusion-flow".into())
            .spawn(move || sched.run())
            .map_err(|e| format!("can't start the flow runner's thread: {e}"))?;
        Ok(Arc::new(Runner {
            tx,
            shared,
            thread: Mutex::new(Some(thread)),
        }))
    }

    /// Stops: no more items start; running ones get `grace` to finish, then are cancelled (back to
    /// ready, not counted as crashes); outputs are committed; the next start knows it was clean.
    pub async fn stop(&self, grace: Duration) {
        let (done, wait) = tokio::sync::oneshot::channel();
        if self.tx.send(Msg::Stop { grace, done }).is_ok() {
            let _ = wait.await;
        }
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(t) = thread {
            let _ = tokio::task::spawn_blocking(move || t.join()).await;
        }
    }

    fn ask<T>(&self, make: impl FnOnce(mpsc::Sender<T>) -> Cmd) -> Result<T, FlowError> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Msg::Cmd(make(tx)))
            .map_err(|_| FlowError::Stopped)?;
        rx.recv_timeout(Duration::from_secs(60))
            .map_err(|_| FlowError::Stopped)
    }

    /// The engine's limits now.
    pub fn limits(&self) -> EngineLimits {
        self.shared
            .limits
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// New limits, taken at once (runs going too): runs waiting for a place start when there's one; a step's
    /// next try waits as they say.
    pub fn set_limits(&self, limits: EngineLimits) -> Result<(), Vec<String>> {
        let bad = limits.check();
        if !bad.is_empty() {
            return Err(bad);
        }
        *self
            .shared
            .limits
            .write()
            .unwrap_or_else(PoisonError::into_inner) = limits;
        self.wake();
        Ok(())
    }

    /// What the engine is doing now, as its scheduler last saw it.
    pub fn view(&self) -> EngineView {
        self.shared
            .view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Looks at what came due now (after moving a test clock), and asks the host again.
    pub fn wake(&self) {
        let _ = self.tx.send(Msg::Wake { host: true });
    }

    pub fn catalog(&self) -> &Catalog {
        &self.shared.catalog
    }

    pub fn env(&self) -> &StepEnv {
        &self.shared.env
    }

    /// Every step and whether it can run (`GET /api/flows/steps`).
    pub fn describe_steps(&self) -> Value {
        self.shared.catalog.describe(&self.shared.env)
    }

    /// The role of a step kind registered here (`image.ocr`; a producer's `@<version>` is taken off).
    pub fn role_of(&self, kind: &str) -> Option<crate::step::Role> {
        let kind = kind.split_once('@').map_or(kind, |(k, _)| k);
        self.shared.catalog.get(kind).map(|s| s.spec().role)
    }

    /// What's wrong with a flow (`POST /api/flows/validate`).
    pub fn validate(&self, flow: &Flow) -> Vec<Problem> {
        flow.validate(&self.shared.catalog)
    }

    /// Adds or replaces a flow. When it's on, its live triggers get a run each (a new version's live
    /// runs carry on from the old ones' cursors).
    pub fn put_flow(&self, flow: Flow) -> Result<(), Vec<Problem>> {
        let plan = flow.compile(&self.shared.catalog)?;
        let compiled = Arc::new(Compiled {
            flow,
            plan: Arc::new(plan),
        });
        self.ask(|reply| Cmd::PutFlow(compiled, reply))
            .map_err(|e| vec![Problem::new("", "runner", e.to_string())])
    }

    /// The steps whose kind starts with `prefix` replaced by `steps` (a plugin added, changed or taken away), and
    /// every flow that uses one planned again. Runs already going finish with the steps they started with; a flow
    /// that no longer reads keeps its old plan. Answers what wasn't taken, and why: a step's kind or a flow's id.
    pub fn replace_steps(
        &self,
        prefix: &str,
        steps: Vec<Arc<dyn crate::step::Step>>,
    ) -> Vec<(String, Vec<Problem>)> {
        let mut problems = self.shared.catalog.replace(prefix, steps);
        for flow in self.flows() {
            if !flow.nodes.iter().any(|n| n.step.starts_with(prefix)) {
                continue;
            }
            let id = flow.id.clone();
            if let Err(p) = self.put_flow(flow) {
                problems.push((id, p));
            }
        }
        problems
    }

    /// Takes a flow away; its live runs finish what they have.
    pub fn remove_flow(&self, id: &str) -> bool {
        self.ask(|reply| Cmd::RemoveFlow(id.to_string(), reply))
            .unwrap_or(false)
    }

    pub fn flows(&self) -> Vec<Flow> {
        let flows = self
            .shared
            .flows
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        flows.values().map(|c| c.flow.clone()).collect()
    }

    pub fn flow(&self, id: &str) -> Option<Flow> {
        let flows = self
            .shared
            .flows
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        flows.get(id).map(|c| c.flow.clone())
    }

    /// A dry run over the first `limit` resources of `scope`: items per entry node and memo hits.
    pub fn plan(
        &self,
        flow: &str,
        scope: &Scope,
        limit: usize,
    ) -> Result<PlanPreview, Vec<Problem>> {
        let compiled = {
            let flows = self
                .shared
                .flows
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            flows.get(flow).cloned()
        };
        let Some(c) = compiled else {
            return Err(vec![Problem::new(
                "flow",
                "unknown_flow",
                format!("no flow '{flow}'"),
            )]);
        };
        let plan = &c.plan;
        let res = &self.shared.cfg.resources;
        let store = &self.shared.cfg.store;
        let err = |m: String| vec![Problem::new("scope", "resources", m)];
        let mut preview = PlanPreview {
            flow: c.flow.id.clone(),
            version: c.flow.version,
            ..PlanPreview::default()
        };
        for n in &plan.nodes {
            preview.nodes.insert(
                n.id.clone(),
                NodePreview {
                    entry: n.entry,
                    lane: n.lane.clone(),
                    ..NodePreview::default()
                },
            );
        }
        let mut cursor: Option<Value> = None;
        let mut index = 0usize;
        loop {
            let want = limit.saturating_sub(preview.resources as usize).min(512);
            if want == 0 {
                preview.truncated = true;
                break;
            }
            let page = match scope {
                Scope::Ids { ids } => {
                    let end = (index + want).min(ids.len());
                    let page = crate::store::Page {
                        ids: ids.get(index..end).map(<[i64]>::to_vec).unwrap_or_default(),
                        cursor: None,
                        done: end >= ids.len(),
                    };
                    index = end;
                    page
                }
                _ => res
                    .page(
                        &Feed::Scope {
                            scope: scope.clone(),
                        },
                        &plan.flow.takes,
                        cursor.as_ref(),
                        want,
                    )
                    .map_err(err)?,
            };
            let views = res.views(&page.ids).map_err(err)?;
            preview.resources += page.ids.len() as u64;
            for v in &views {
                if !Router::matches(&plan.flow.takes, v, None) {
                    continue;
                }
                preview.taken += 1;
                for n in &plan.nodes {
                    let entry_takes = n.entry && n.takes(v, None);
                    let Some(np) = preview.nodes.get_mut(&n.id) else {
                        continue;
                    };
                    if !n.entry {
                        np.items += 1;
                        continue;
                    }
                    if !entry_takes {
                        continue;
                    }
                    np.items += 1;
                    if let Some((key, _)) =
                        n.memo_key(v, &crate::step::Values::new(), "", &self.shared.env)
                        && matches!(store.lookup(&key), Ok(Some(_)))
                    {
                        np.cached += 1;
                    }
                }
            }
            if page.done || page.ids.is_empty() {
                break;
            }
            cursor = page.cursor;
        }
        Ok(preview)
    }

    /// Starts a run of `flow` over `scope`.
    pub fn start_run(
        &self,
        flow: &str,
        scope: Scope,
        opts: RunOptions,
    ) -> Result<RunId, Vec<Problem>> {
        self.ask(|reply| Cmd::StartRun {
            flow: flow.to_string(),
            scope,
            opts,
            reply,
        })
        .map_err(|e| vec![Problem::new("", "runner", e.to_string())])?
    }

    /// No more of its items start; running ones finish (long steps stop at their next checkpoint).
    pub fn pause(&self, run: &RunId) -> Result<(), FlowError> {
        self.ask(|reply| Cmd::Pause(run.clone(), reply))?
    }

    /// The steps at work now: the flow, the node, and on how many items.
    pub fn at_work(&self) -> Vec<(String, String, usize)> {
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT r.flow, i.node, COUNT(*) FROM items i JOIN runs r ON r.id = i.run_id \
                 WHERE i.state = 'running' GROUP BY r.flow, i.node ORDER BY r.flow, i.node",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                ))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .unwrap_or_default()
    }

    pub fn resume(&self, run: &RunId) -> Result<(), FlowError> {
        self.ask(|reply| Cmd::Resume(run.clone(), reply))?
    }

    /// Cancels every item: waiting ones at once, running ones through their cancel token (a step that
    /// doesn't stop is aborted after `cancel_grace_s`).
    pub fn cancel(&self, run: &RunId) -> Result<(), FlowError> {
        self.ask(|reply| Cmd::Cancel(run.clone(), reply))?
    }

    /// Sends failed, cancelled, waiting-to-retry and blocked items matching `f` back to ready (tries and
    /// crashes counted from 0 again); a finished run comes back to life. Returns how many.
    pub fn retry(&self, run: &RunId, f: ItemFilter) -> Result<usize, FlowError> {
        self.ask(|reply| Cmd::Retry(run.clone(), f, reply))?
    }

    /// Replays one resource from a step (Rivet's "replay from this step"): the item and the items after it
    /// for the same resource are cleared, and the step runs again for it without the memo, as do the
    /// steps after it. The item must be finished (done, done before, skipped, failed or cancelled), and so
    /// must the resource's other items; a finished run comes back to life. Returns the new item's id.
    pub fn replay(&self, run: &RunId, item: i64) -> Result<i64, FlowError> {
        self.ask(|reply| Cmd::Replay(run.clone(), item, reply))?
    }

    /// What one item was given and what it put out (`inputs`, `outputs`; ports bound to the resource
    /// aren't in `inputs`), and whether it's a replay.
    pub fn item_values(&self, run: &RunId, item: i64) -> Result<Value, FlowError> {
        self.read(|c| {
            let row: Option<(Option<String>, Option<String>, i64)> = c
                .query_row(
                    "SELECT inputs, outputs, replay FROM items WHERE run_id = ?1 AND id = ?2",
                    rusqlite::params![run.0, item],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((inputs, outputs, replay)) = row else {
                return Err(FlowError::NoSuchItem(item));
            };
            let parse = |t: Option<String>| {
                t.and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .unwrap_or(Value::Null)
            };
            Ok(serde_json::json!({
                "item": item, "inputs": parse(inputs), "outputs": parse(outputs), "replay": replay != 0,
            }))
        })
    }

    /// An item waiting for its next try (a step that answered `pending`, as `hook.wait` does until its webhook is
    /// called and an approval does until a person answers; a retry; a blocked re-check) is tried now. `Ok(false)`:
    /// it isn't waiting like that (ready, running, finished), or its run has finished.
    pub fn wake_item(&self, item: i64) -> Result<bool, FlowError> {
        self.ask(|reply| Cmd::Wake(item, reply))?
    }

    /// An item's state and its run's phase; None when there's no such item (its run was deleted).
    pub fn item_state(&self, item: i64) -> Result<Option<(ItemState, RunPhase)>, FlowError> {
        self.read(|c| {
            let row: Option<(String, String)> = c
                .query_row(
                    "SELECT i.state, r.state FROM items i JOIN runs r ON r.id = i.run_id WHERE i.id = ?1",
                    params![item],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(row.and_then(|(i, r)| Some((ItemState::parse(&i)?, RunPhase::parse(&r)?))))
        })
    }

    /// Each node of a run, its items taken together (the run page's Steps table).
    pub fn step_stats(&self, run: &RunId) -> Result<Vec<StepStats>, FlowError> {
        self.read(|c| {
            let mut out: BTreeMap<String, StepStats> = BTreeMap::new();
            let mut stmt = c.prepare(
                "SELECT node, state, COUNT(*), SUM(attempt), SUM(attempt > 1), SUM(crashes), MIN(started), \
                 SUM(CASE WHEN state IN ('done', 'failed') AND started IS NOT NULL THEN 1 ELSE 0 END), \
                 SUM(CASE WHEN state IN ('done', 'failed') AND started IS NOT NULL THEN MAX(updated - started, 0) END), \
                 MAX(CASE WHEN state IN ('done', 'failed') AND started IS NOT NULL THEN MAX(updated - started, 0) END), \
                 MAX(CASE WHEN state IN ('done', 'failed', 'skipped', 'cancelled') THEN updated END) \
                 FROM items WHERE run_id = ?1 AND shard = '' GROUP BY node, state",
            )?;
            let rows = stmt.query_map(params![run.0], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    r.get::<_, Option<f64>>(6)?,
                    r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                    r.get::<_, Option<f64>>(8)?,
                    r.get::<_, Option<f64>>(9)?,
                    r.get::<_, Option<f64>>(10)?,
                ))
            })?;
            let min = |a: Option<f64>, b: Option<f64>| match (a, b) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (x, y) => x.or(y),
            };
            let max = |a: Option<f64>, b: Option<f64>| match (a, b) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (x, y) => x.or(y),
            };
            for row in rows {
                let (node, state, n, tries, retried, crashes, first, timed, total, longest, end) = row?;
                let s = out.entry(node.clone()).or_insert_with(|| StepStats {
                    node,
                    ..StepStats::default()
                });
                s.items += n;
                *s.states.entry(state).or_insert(0) += n;
                s.tries += tries;
                s.retried += retried;
                s.crashes += crashes;
                s.first_start = min(s.first_start, first);
                s.last_end = max(s.last_end, end);
                s.timed += timed;
                if let Some(t) = total {
                    s.total_s = Some(s.total_s.unwrap_or(0.0) + t);
                }
                s.max_s = max(s.max_s, longest);
            }
            for s in out.values_mut() {
                if s.timed > 0 {
                    s.mean_s = s.total_s.map(|t| t / s.timed as f64);
                }
                let last: Option<(i64, String)> = c
                    .query_row(
                        "SELECT id, error FROM items WHERE run_id = ?1 AND node = ?2 AND error IS NOT NULL \
                         ORDER BY updated DESC LIMIT 1",
                        params![run.0, s.node],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((id, e)) = last {
                    s.error_item = Some(id);
                    s.error = Some(e);
                }
            }
            Ok(out.into_values().collect())
        })
    }

    /// A review gate's answer: on, the item runs; off, it's cancelled.
    pub fn approve(&self, item: i64, ok: bool) -> Result<(), FlowError> {
        self.ask(|reply| Cmd::Approve(item, ok, reply))?
    }

    /// A run's budget; items blocked on it look again.
    pub fn set_budget(&self, run: &RunId, budget: Option<Budget>) -> Result<(), FlowError> {
        self.ask(|reply| Cmd::SetBudget(run.clone(), budget, reply))?
    }

    /// An event from the app's bus (`add_observer`): `watch.file`, `watch.done` and `resource.added`
    /// make live feeds look now. Events are lossy; the cursors are the truth.
    pub fn observe(&self, ev: &Value) {
        let _ = self.tx.send(Msg::Cmd(Cmd::Observe(ev.clone())));
    }

    pub fn hook(&self, ev: HookEvent) {
        let _ = self.tx.send(Msg::Cmd(Cmd::Hook(ev)));
    }

    /// An event (ADR-079): the resources it names enter `event:<name>` flows' live runs, `flow.wait_event` steps
    /// waiting for it go on, flows that `cancel_on` it cancel what it names. It's kept, with what took it, for
    /// [`Runner::events_heard`].
    pub fn send_event(&self, ev: crate::control::Event) {
        let _ = self.tx.send(Msg::Cmd(Cmd::Event(ev)));
    }

    /// The last events heard (newest first; `name` narrows them): each with when, its resources and data, and what
    /// took it (`run:<id>`, `wait:<item>`, `cancel:<run>:<resource>`).
    pub fn events_heard(&self, name: Option<&str>, limit: usize) -> Result<Vec<Value>, FlowError> {
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT seq, at, name, resources, data, took FROM bus WHERE (?1 IS NULL OR name = ?1) ORDER BY seq DESC LIMIT ?2",
            )?;
            let parse = |t: Option<String>| -> Value {
                t.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
            };
            let rows = stmt.query_map(params![name, limit.clamp(1, 1000) as i64], |r| {
                Ok(serde_json::json!({
                    "seq": r.get::<_, i64>(0)?,
                    "at": r.get::<_, f64>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "resources": parse(r.get(3)?),
                    "data": parse(r.get(4)?),
                    "took": parse(r.get(5)?),
                }))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    // ---- traces, metrics and bulk actions (ADR-079 part 2) ----

    /// A run's trace: every try of every step (`spans`: queued, started, ended, how it ended), for one resource or
    /// all, and its log lines (steps' own and the engine's), oldest first. At most `limit` of each.
    pub fn trace(
        &self,
        run: &RunId,
        resource: Option<i64>,
        limit: usize,
    ) -> Result<Value, FlowError> {
        let limit = limit.clamp(1, 20_000) as i64;
        self.read(|c| {
            let known: Option<i64> =
                c.query_row("SELECT 1 FROM runs WHERE id = ?1", params![run.0], |r| r.get(0)).optional()?;
            if known.is_none() {
                return Err(FlowError::NoSuchRun(run.0.clone()));
            }
            let mut stmt = c.prepare(
                "SELECT item, resource_id, node, step, attempt, queued, started, ended, state, kind, error FROM spans \
                 WHERE run_id = ?1 AND (?2 IS NULL OR resource_id = ?2) ORDER BY id LIMIT ?3",
            )?;
            let spans = stmt
                .query_map(params![run.0, resource, limit], |r| {
                    Ok(serde_json::json!({
                        "item": r.get::<_, i64>(0)?,
                        "resource": r.get::<_, i64>(1)?,
                        "node": r.get::<_, String>(2)?,
                        "step": r.get::<_, String>(3)?,
                        "attempt": r.get::<_, i64>(4)?,
                        "queued": r.get::<_, Option<f64>>(5)?,
                        "started": r.get::<_, Option<f64>>(6)?,
                        "ended": r.get::<_, f64>(7)?,
                        "state": r.get::<_, String>(8)?,
                        "kind": r.get::<_, Option<String>>(9)?,
                        "error": r.get::<_, Option<String>>(10)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut stmt = c.prepare(
                "SELECT at, item, resource_id, node, level, msg, fields FROM logs \
                 WHERE run_id = ?1 AND (?2 IS NULL OR resource_id = ?2) ORDER BY id LIMIT ?3",
            )?;
            let logs = stmt
                .query_map(params![run.0, resource, limit], |r| {
                    let fields: Option<String> = r.get(6)?;
                    Ok(serde_json::json!({
                        "at": r.get::<_, f64>(0)?,
                        "item": r.get::<_, Option<i64>>(1)?,
                        "resource": r.get::<_, Option<i64>>(2)?,
                        "node": r.get::<_, Option<String>>(3)?,
                        "level": r.get::<_, String>(4)?,
                        "msg": r.get::<_, String>(5)?,
                        "fields": fields.and_then(|t| serde_json::from_str::<Value>(&t).ok()),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(serde_json::json!({"spans": spans, "logs": logs}))
        })
    }

    /// The engine's numbers over `[now - hours, now]` in buckets of `bucket` seconds, for every flow or one: tries
    /// started, done, failed and to try again, how long they took and waited, the queue's depth (sampled each
    /// minute), totals, the queue now, the steps by failures and the latest errors.
    pub fn metrics(&self, hours: f64, bucket: f64, flow: Option<&str>) -> Result<Value, FlowError> {
        let to = self.shared.cfg.clock.now();
        let span = (hours.clamp(1.0 / 60.0, 24.0 * 30.0)) * 3600.0;
        let from = to - span;
        let bucket = bucket.max(span / 500.0).max(60.0);
        let n = (span / bucket).ceil() as usize;
        self.read(|c| {
            let mut series: Vec<serde_json::Map<String, Value>> = (0..n)
                .map(|i| {
                    let mut m = serde_json::Map::new();
                    m.insert("t".into(), (from + i as f64 * bucket).into());
                    for k in ["started", "done", "failed", "retried"] {
                        m.insert(k.into(), 0.into());
                    }
                    for k in ["ms_avg", "ms_max", "wait_ms_avg", "ready", "running", "waiting"] {
                        m.insert(k.into(), Value::Null);
                    }
                    m
                })
                .collect();
            let slot = |t: f64| -> Option<usize> {
                let i = ((t - from) / bucket).floor();
                (i >= 0.0 && (i as usize) < n).then_some(i as usize)
            };
            // tries, by when they ended
            let mut stmt = c.prepare(
                "SELECT CAST((ended - ?1) / ?2 AS INTEGER) AS b, \
                 SUM(started IS NOT NULL AND state NOT IN ('cached', 'paused')), \
                 SUM(state IN ('done', 'cached')), SUM(state = 'failed'), SUM(state = 'retry'), \
                 AVG(CASE WHEN state = 'done' THEN (ended - started) * 1000 END), \
                 MAX(CASE WHEN state = 'done' THEN (ended - started) * 1000 END), \
                 AVG(CASE WHEN started IS NOT NULL AND queued IS NOT NULL AND state != 'cached' THEN (started - queued) * 1000 END) \
                 FROM spans WHERE ended >= ?1 AND ended <= ?3 AND (?4 IS NULL OR flow = ?4) GROUP BY b",
            )?;
            let rows = stmt.query_map(params![from, bucket, to, flow], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    [r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?],
                    [r.get::<_, Option<f64>>(5)?, r.get::<_, Option<f64>>(6)?, r.get::<_, Option<f64>>(7)?],
                ))
            })?;
            for row in rows {
                let (b, counts, times) = row?;
                let Some(m) = usize::try_from(b).ok().filter(|b| *b < n).and_then(|b| series.get_mut(b)) else {
                    continue;
                };
                for (k, v) in ["started", "done", "failed", "retried"].iter().zip(counts) {
                    m.insert((*k).into(), v.into());
                }
                for (k, v) in ["ms_avg", "ms_max", "wait_ms_avg"].iter().zip(times) {
                    m.insert((*k).into(), v.map(Value::from).unwrap_or(Value::Null));
                }
            }
            // the queue's depth: the bucket's largest sample (all flows; per flow isn't sampled)
            if flow.is_none() {
                let mut stmt = c.prepare(
                    "SELECT at, ready, running, waiting FROM gauges WHERE at >= ?1 AND at <= ?2 ORDER BY at",
                )?;
                let rows = stmt.query_map(params![from, to], |r| {
                    Ok((r.get::<_, f64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
                })?;
                for row in rows {
                    let (at, ready, running, waiting) = row?;
                    let Some(m) = slot(at).and_then(|i| series.get_mut(i)) else {
                        continue;
                    };
                    for (k, v) in [("ready", ready), ("running", running), ("waiting", waiting)] {
                        let had = m.get(k).and_then(Value::as_i64).unwrap_or(0);
                        m.insert(k.into(), had.max(v).into());
                    }
                }
            }
            let totals = c.query_row(
                "SELECT COUNT(DISTINCT run_id), SUM(state IN ('done', 'cached')), SUM(state = 'failed'), \
                 SUM(state = 'cancelled'), SUM(state = 'skipped'), SUM(state = 'retry'), \
                 AVG(CASE WHEN state = 'done' THEN (ended - started) * 1000 END), \
                 MAX(CASE WHEN state = 'done' THEN (ended - started) * 1000 END) \
                 FROM spans WHERE ended >= ?1 AND ended <= ?2 AND (?3 IS NULL OR flow = ?3)",
                params![from, to, flow],
                |r| {
                    Ok(serde_json::json!({
                        "runs": r.get::<_, i64>(0)?,
                        "done": r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        "failed": r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        "cancelled": r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        "skipped": r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        "retried": r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                        "ms_avg": r.get::<_, Option<f64>>(6)?,
                        "ms_max": r.get::<_, Option<f64>>(7)?,
                    }))
                },
            )?;
            let now = c.query_row(
                "SELECT SUM(i.state = 'ready'), SUM(i.state = 'running'), \
                 SUM(i.state = 'retry' AND i.failure LIKE '%pending%'), SUM(i.state = 'retry' AND (i.failure IS NULL OR i.failure NOT LIKE '%pending%')), \
                 SUM(i.state = 'blocked'), COUNT(DISTINCT i.run_id) \
                 FROM items i JOIN runs r ON r.id = i.run_id \
                 WHERE i.state IN ('ready', 'running', 'retry', 'blocked') AND (?1 IS NULL OR r.flow = ?1)",
                params![flow],
                |r| {
                    Ok(serde_json::json!({
                        "ready": r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                        "running": r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        "waiting": r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        "retry": r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        "blocked": r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        "runs_active": r.get::<_, i64>(5)?,
                    }))
                },
            )?;
            let mut stmt = c.prepare(
                "SELECT flow, node, step, SUM(state IN ('done', 'cached')), SUM(state = 'failed'), \
                 AVG(CASE WHEN state = 'done' THEN (ended - started) * 1000 END), \
                 MAX(CASE WHEN state = 'done' THEN (ended - started) * 1000 END), \
                 (SELECT s2.error FROM spans s2 WHERE s2.flow = spans.flow AND s2.node = spans.node AND s2.state IN ('failed', 'retry') \
                   AND s2.ended >= ?1 ORDER BY s2.id DESC LIMIT 1) \
                 FROM spans WHERE ended >= ?1 AND ended <= ?2 AND (?3 IS NULL OR flow = ?3) \
                 GROUP BY flow, node, step ORDER BY SUM(state = 'failed') DESC, COUNT(*) DESC LIMIT 50",
            )?;
            let steps = stmt
                .query_map(params![from, to, flow], |r| {
                    Ok(serde_json::json!({
                        "flow": r.get::<_, String>(0)?,
                        "node": r.get::<_, String>(1)?,
                        "step": r.get::<_, String>(2)?,
                        "done": r.get::<_, i64>(3)?,
                        "failed": r.get::<_, i64>(4)?,
                        "ms_avg": r.get::<_, Option<f64>>(5)?,
                        "ms_max": r.get::<_, Option<f64>>(6)?,
                        "last_error": r.get::<_, Option<String>>(7)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut stmt = c.prepare(
                "SELECT ended, run_id, item, flow, node, resource_id, error FROM spans \
                 WHERE state = 'failed' AND ended >= ?1 AND ended <= ?2 AND (?3 IS NULL OR flow = ?3) ORDER BY id DESC LIMIT 20",
            )?;
            let errors = stmt
                .query_map(params![from, to, flow], |r| {
                    Ok(serde_json::json!({
                        "at": r.get::<_, f64>(0)?,
                        "run": r.get::<_, String>(1)?,
                        "item": r.get::<_, i64>(2)?,
                        "flow": r.get::<_, String>(3)?,
                        "node": r.get::<_, String>(4)?,
                        "resource": r.get::<_, i64>(5)?,
                        "error": r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(serde_json::json!({
                "from": from, "to": to, "bucket": bucket,
                "series": series.into_iter().map(Value::Object).collect::<Vec<_>>(),
                "totals": totals, "now": now, "steps": steps, "errors": errors,
            }))
        })
    }

    /// Bulk actions over runs that started since `since` (one flow, or all), Inngest's "replay": `retry` sends their
    /// items in `states` (failed by default) back to ready; `cancel` cancels the runs still going; `rerun` starts a
    /// new run of each flow over the files that failed (steps already done come from the memo). Returns what it did.
    pub fn bulk(
        &self,
        action: &str,
        flow: Option<&str>,
        since: f64,
        states: &[ItemState],
    ) -> Result<Value, FlowError> {
        let states: Vec<ItemState> = if states.is_empty() {
            vec![ItemState::Failed]
        } else {
            states.to_vec()
        };
        let words: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
        let marks = vec!["?"; words.len()].join(", ");
        // (run, flow, resource) of the items in those states, in runs started since then
        let found: Vec<(String, String, i64)> = self.read(|c| {
            let sql = format!(
                "SELECT DISTINCT i.run_id, r.flow, i.resource_id FROM items i JOIN runs r ON r.id = i.run_id \
                 WHERE r.created >= ? AND (? IS NULL OR r.flow = ?) AND i.state IN ({marks}) LIMIT 100000"
            );
            let mut stmt = c.prepare(&sql)?;
            let mut p: Vec<rusqlite::types::Value> = vec![since.into(), flow.map(str::to_string).into(), flow.map(str::to_string).into()];
            p.extend(words.iter().map(|w| rusqlite::types::Value::from(w.to_string())));
            let rows = stmt.query_map(rusqlite::params_from_iter(p), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let runs: std::collections::BTreeSet<String> =
            found.iter().map(|(r, ..)| r.clone()).collect();
        let mut done = 0usize;
        let mut started: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        match action {
            "retry" => {
                for run in &runs {
                    let f = ItemFilter {
                        states: states.clone(),
                        ..Default::default()
                    };
                    match self.retry(&RunId(run.clone()), f) {
                        Ok(n) => done += n,
                        Err(e) => errors.push(format!("{run}: {e}")),
                    }
                }
            }
            "cancel" => {
                let going: Vec<String> = self.read(|c| {
                    let mut stmt = c.prepare(
                        "SELECT id FROM runs WHERE created >= ?1 AND (?2 IS NULL OR flow = ?2) \
                         AND state NOT IN ('done', 'failed', 'cancelled') LIMIT 10000",
                    )?;
                    let rows = stmt.query_map(params![since, flow], |r| r.get(0))?;
                    Ok(rows.collect::<Result<Vec<_>, _>>()?)
                })?;
                for run in going {
                    match self.cancel(&RunId(run.clone())) {
                        Ok(()) => {
                            done += 1;
                            started.push(run);
                        }
                        Err(e) => errors.push(format!("{run}: {e}")),
                    }
                }
            }
            "rerun" => {
                let mut by_flow: BTreeMap<String, Vec<i64>> = BTreeMap::new();
                for (_, f, res) in &found {
                    let ids = by_flow.entry(f.clone()).or_default();
                    if !ids.contains(res) {
                        ids.push(*res);
                    }
                }
                for (f, ids) in by_flow {
                    done += ids.len();
                    match self.start_run(&f, Scope::Ids { ids }, RunOptions::default()) {
                        Ok(run) => started.push(run.0),
                        Err(p) => errors.push(format!(
                            "{f}: {}",
                            p.iter()
                                .map(|p| p.message.clone())
                                .collect::<Vec<_>>()
                                .join("; ")
                        )),
                    }
                }
            }
            other => {
                return Err(FlowError::State(format!(
                    "no bulk action '{other}': retry, cancel or rerun"
                )));
            }
        }
        let message = match action {
            "retry" => format!(
                "{done} item(s) in {} run(s) will be tried again.",
                runs.len()
            ),
            "cancel" => format!("{done} run(s) cancelled."),
            _ => format!("{done} file(s) run again in {} new run(s).", started.len()),
        };
        Ok(serde_json::json!({
            "action": action,
            "count": done,
            "runs": if action == "retry" { runs.into_iter().collect::<Vec<_>>() } else { started },
            "errors": errors,
            "message": message,
        }))
    }

    // ---- shadows, variants and scores (ADR-079 part 3) ----

    /// Keeps a score for a run's resource (from a person, an agent or an eval outside the flow).
    pub fn add_score(&self, sc: ScoreIn) -> Result<(), FlowError> {
        if !crate::flow::label_ok(&sc.name) {
            return Err(FlowError::State(
                "a score's name is 1 to 64 letters, digits, '.', '_' or '-'".into(),
            ));
        }
        if !sc.value.is_finite() {
            return Err(FlowError::State("a score is a number".into()));
        }
        self.ask(|reply| Cmd::Score(sc, reply))?
    }

    /// Compares two flows (a flow and its shadow, two variants, or any two) over the last `hours`: for each score
    /// name, how many, the mean, lowest and highest per flow, and over the resources both scored (each one's latest),
    /// the mean difference (b - a) and how often b was higher, lower or the same; and for nodes both flows have, how
    /// often their outputs for the same resource were the same.
    pub fn compare(&self, a: &str, b: &str, hours: f64) -> Result<Value, FlowError> {
        let since = self.shared.cfg.clock.now() - hours.clamp(1.0, 24.0 * 365.0) * 3600.0;
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT flow, name, COUNT(*), AVG(value), MIN(value), MAX(value) FROM scores \
                 WHERE flow IN (?1, ?2) AND at >= ?3 GROUP BY flow, name ORDER BY name, flow",
            )?;
            let mut names: BTreeMap<String, serde_json::Map<String, Value>> = BTreeMap::new();
            let rows = stmt.query_map(params![a, b, since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    serde_json::json!({"n": r.get::<_, i64>(2)?, "mean": r.get::<_, f64>(3)?,
                                       "min": r.get::<_, f64>(4)?, "max": r.get::<_, f64>(5)?}),
                ))
            })?;
            for row in rows {
                let (flow, name, stats) = row?;
                let side = if flow == a { "a" } else { "b" };
                names.entry(name).or_default().insert(side.into(), stats);
            }
            // paired: each resource's latest score per flow
            let mut stmt = c.prepare(
                "WITH last AS (SELECT flow, resource_id, name, value, \
                   ROW_NUMBER() OVER (PARTITION BY flow, resource_id, name ORDER BY at DESC, id DESC) AS k \
                   FROM scores WHERE flow IN (?1, ?2) AND at >= ?3) \
                 SELECT x.name, COUNT(*), AVG(y.value - x.value), SUM(y.value > x.value), SUM(y.value < x.value), \
                   SUM(y.value = x.value) \
                 FROM last x JOIN last y ON y.resource_id = x.resource_id AND y.name = x.name AND y.flow = ?2 AND y.k = 1 \
                 WHERE x.flow = ?1 AND x.k = 1 GROUP BY x.name",
            )?;
            let rows = stmt.query_map(params![a, b, since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    serde_json::json!({"n": r.get::<_, i64>(1)?, "mean_diff": r.get::<_, f64>(2)?,
                                       "b_higher": r.get::<_, i64>(3)?, "b_lower": r.get::<_, i64>(4)?,
                                       "same": r.get::<_, i64>(5)?}),
                ))
            })?;
            for row in rows {
                let (name, paired) = row?;
                names.entry(name).or_default().insert("paired".into(), paired);
            }
            let scores: Vec<Value> = names
                .into_iter()
                .map(|(name, mut m)| {
                    m.insert("name".into(), name.into());
                    Value::Object(m)
                })
                .collect();
            // outputs: the same node's latest done values for the same resource in both flows' runs
            let mut stmt = c.prepare(
                "WITH last AS (SELECT r.flow, i.resource_id, i.node, i.outputs, \
                   ROW_NUMBER() OVER (PARTITION BY r.flow, i.resource_id, i.node ORDER BY i.updated DESC, i.id DESC) AS k \
                   FROM items i JOIN runs r ON r.id = i.run_id \
                   WHERE r.flow IN (?1, ?2) AND i.state IN ('done', 'cached') AND i.shard = '' AND i.updated >= ?3) \
                 SELECT x.node, COUNT(*), SUM(x.outputs IS y.outputs) FROM last x \
                 JOIN last y ON y.resource_id = x.resource_id AND y.node = x.node AND y.flow = ?2 AND y.k = 1 \
                 WHERE x.flow = ?1 AND x.k = 1 GROUP BY x.node ORDER BY x.node",
            )?;
            let outputs = stmt
                .query_map(params![a, b, since], |r| {
                    Ok(serde_json::json!({"node": r.get::<_, String>(0)?, "n": r.get::<_, i64>(1)?,
                                          "same": r.get::<_, i64>(2)?}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(serde_json::json!({"a": a, "b": b, "since": since, "scores": scores, "outputs": outputs}))
        })
    }

    /// Scores kept since `since`, newest first (one flow, or all; one name, or all): rows for an eval set, each with
    /// the flow, its shadow_of and variant group, run, resource, node, name, value, where it came from and a note.
    pub fn scores(
        &self,
        flow: Option<&str>,
        name: Option<&str>,
        since: f64,
        limit: usize,
    ) -> Result<Vec<Value>, FlowError> {
        self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT at, flow, run_id, resource_id, node, name, value, source, note, shadow_of, variant FROM scores \
                 WHERE (?1 IS NULL OR flow = ?1) AND (?2 IS NULL OR name = ?2) AND at >= ?3 ORDER BY id DESC LIMIT ?4",
            )?;
            let rows = stmt.query_map(params![flow, name, since, limit.clamp(1, 100_000) as i64], |r| {
                Ok(serde_json::json!({
                    "at": r.get::<_, f64>(0)?,
                    "flow": r.get::<_, String>(1)?,
                    "run": r.get::<_, String>(2)?,
                    "resource": r.get::<_, i64>(3)?,
                    "node": r.get::<_, String>(4)?,
                    "name": r.get::<_, String>(5)?,
                    "value": r.get::<_, f64>(6)?,
                    "source": r.get::<_, String>(7)?,
                    "note": r.get::<_, Option<String>>(8)?,
                    "shadow_of": r.get::<_, Option<String>>(9)?,
                    "variant": r.get::<_, Option<String>>(10)?,
                }))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, FlowError>) -> Result<T, FlowError> {
        let conn = self
            .shared
            .reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        f(&conn)
    }

    pub fn run_info(&self, run: &RunId) -> Result<RunInfo, FlowError> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE id = ?1"))?;
            let info = stmt.query_row(params![run.0], run_row).optional()?;
            let mut info = info.ok_or_else(|| FlowError::NoSuchRun(run.0.clone()))?;
            info.counts = live_counts(c, &info.id, &info.counts)?;
            Ok(info)
        })
    }

    /// The flow as the run started with it (`runs.definition`): what a run's page draws, whatever the flow is now.
    pub fn run_definition(&self, run: &RunId) -> Result<Value, FlowError> {
        self.read(|c| {
            let def: Option<String> = c
                .query_row(
                    "SELECT definition FROM runs WHERE id = ?1",
                    params![run.0],
                    |r| r.get(0),
                )
                .optional()?;
            let def = def.ok_or_else(|| FlowError::NoSuchRun(run.0.clone()))?;
            Ok(serde_json::from_str(&def).unwrap_or(Value::Null))
        })
    }

    /// The latest runs first.
    pub fn runs(&self, limit: usize) -> Result<Vec<RunInfo>, FlowError> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!(
                "SELECT {RUN_COLS} FROM runs ORDER BY created DESC, id LIMIT ?1"
            ))?;
            let rows = stmt.query_map(params![limit as i64], run_row)?;
            let mut out = Vec::new();
            for r in rows {
                let mut info = r?;
                info.counts = live_counts(c, &info.id, &info.counts)?;
                out.push(info);
            }
            Ok(out)
        })
    }

    /// A run's items matching `f`, by id after `after` (keyset paging).
    pub fn items(
        &self,
        run: &RunId,
        f: &ItemFilter,
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<ItemInfo>, FlowError> {
        self.read(|c| {
            let mut sql = String::from(
                "SELECT id, run_id, resource_id, node, shard, parent_item, state, class, attempt, crashes, next_at, \
                 failure, error, progress, memo, created, updated, started FROM items WHERE run_id = ?1 AND id > ?2",
            );
            let mut args: Vec<rusqlite::types::Value> = vec![run.0.clone().into(), after.unwrap_or(0).into()];
            if let Some(n) = &f.node {
                args.push(n.clone().into());
                sql.push_str(&format!(" AND node = ?{}", args.len()));
            }
            if let Some(r) = f.resource {
                args.push(r.into());
                sql.push_str(&format!(" AND resource_id = ?{}", args.len()));
            }
            if !f.states.is_empty() {
                let marks: Vec<String> = f
                    .states
                    .iter()
                    .map(|s| {
                        args.push(s.as_str().to_string().into());
                        format!("?{}", args.len())
                    })
                    .collect();
                sql.push_str(&format!(" AND state IN ({})", marks.join(", ")));
            }
            if !f.ids.is_empty() {
                let marks: Vec<String> = f
                    .ids
                    .iter()
                    .map(|i| {
                        args.push((*i).into());
                        format!("?{}", args.len())
                    })
                    .collect();
                sql.push_str(&format!(" AND id IN ({})", marks.join(", ")));
            }
            args.push((limit as i64).into());
            sql.push_str(&format!(" ORDER BY id LIMIT ?{}", args.len()));
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| {
                Ok(ItemInfo {
                    id: r.get(0)?,
                    run: r.get(1)?,
                    resource: r.get(2)?,
                    node: r.get(3)?,
                    shard: r.get(4)?,
                    parent: r.get(5)?,
                    state: r.get(6)?,
                    lane: r.get(7)?,
                    attempt: r.get(8)?,
                    crashes: r.get(9)?,
                    next_at: r.get(10)?,
                    failure: r
                        .get::<_, Option<String>>(11)?
                        .and_then(|s| serde_json::from_str(&s).ok()),
                    error: r.get(12)?,
                    progress: r.get(13)?,
                    memo: r.get(14)?,
                    created: r.get(15)?,
                    started: r.get(17)?,
                    updated: r.get(16)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(FlowError::from)
        })
    }

    /// A run's kept events after `after_seq`.
    pub fn events(
        &self,
        run: &RunId,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<EventInfo>, FlowError> {
        self.read(|c| {
            let mut stmt =
                c.prepare("SELECT seq, at, data FROM events WHERE run_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3")?;
            let rows = stmt.query_map(params![run.0, after_seq, limit as i64], |r| {
                Ok(EventInfo {
                    seq: r.get(0)?,
                    at: r.get(1)?,
                    data: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null),
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(FlowError::from)
        })
    }
}

impl Drop for Runner {
    /// Dropped without `stop`: the scheduler ends at once, as if the app had died (the next start counts
    /// a crash for what was running).
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Abandon);
    }
}

const RUN_COLS: &str = "id, flow, flow_version, trigger, scope, state, priority, counts, cursor, budget, spent, \
                        created, started, finished, updated, error";

fn json_col(s: Option<String>) -> Option<Value> {
    s.and_then(|t| serde_json::from_str(&t).ok())
}

fn run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RunInfo> {
    Ok(RunInfo {
        id: r.get(0)?,
        flow: r.get(1)?,
        flow_version: r.get(2)?,
        trigger: r.get(3)?,
        scope: json_col(r.get(4)?),
        state: r.get(5)?,
        priority: r.get(6)?,
        counts: json_col(r.get(7)?).unwrap_or(Value::Null),
        cursor: json_col(r.get(8)?),
        budget: json_col(r.get(9)?),
        spent: r
            .get::<_, Option<String>>(10)?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0),
        created: r.get(11)?,
        started: r.get(12)?,
        finished: r.get(13)?,
        updated: r.get(14)?,
        error: r.get(15)?,
    })
}

/// A run's counts: its items' now, plus those already cleaned away (`runs.counts` `archived`).
fn live_counts(c: &Connection, run: &str, stored: &Value) -> Result<Value, FlowError> {
    let mut out: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    if let Some(arch) = stored.get("archived").and_then(Value::as_object) {
        for (node, states) in arch {
            if let Some(states) = states.as_object() {
                for (s, n) in states {
                    *out.entry(node.clone())
                        .or_default()
                        .entry(s.clone())
                        .or_default() += n.as_i64().unwrap_or(0);
                }
            }
        }
    }
    let mut stmt = c.prepare(
        "SELECT node, state, COUNT(*) FROM items WHERE run_id = ?1 GROUP BY node, state",
    )?;
    let rows = stmt.query_map(params![run], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (node, state, n) = row?;
        *out.entry(node).or_default().entry(state).or_default() += n;
    }
    Ok(serde_json::to_value(out).unwrap_or(Value::Null))
}

static RUNNER: RwLock<Option<Arc<Runner>>> = RwLock::new(None);

/// The process's runner (route handlers are plain functions, so they find it here).
pub fn runner() -> Option<Arc<Runner>> {
    RUNNER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Sets (or clears, before `stop`) the process's runner.
pub fn set_runner(r: Option<Arc<Runner>>) {
    *RUNNER.write().unwrap_or_else(PoisonError::into_inner) = r;
}
