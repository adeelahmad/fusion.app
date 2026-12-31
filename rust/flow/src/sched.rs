//! The scheduler thread. It alone writes flows.db (one writer connection); callers talk to it through
//! messages, and running steps report back the same way. Each turn it:
//!
//! 1. applies what finished (successes wait for their catalogue commit; failures go to retry, blocked,
//!    failed, cancelled or back to ready);
//! 2. commits outputs and memo rows to the catalogue in batches (50 items or 200 ms), then marks the
//!    items done or cached and makes the items after them (a node's item is made once every node before
//!    it has finished, with what the open edges carried);
//! 3. brings due retries and blocked re-checks back to ready (a server that isn't answering is re-checked
//!    by one of its items at a time, ADR-029), starts scheduled runs, pages resources in from the runs'
//!    feeds (scopes and live cursors), up to a window of unfinished items per run;
//! 4. starts ready items lane by lane (runs by priority), up to each lane's width;
//! 5. finishes runs with nothing left, sends coalesced events, renews leases, cleans old rows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;

use crate::control::{Event, key_of};
use crate::db;
use crate::error::{FailureClass, FlowError, Problem, StepError};
use crate::events::Coalescer;
use crate::flow::{
    Budget, Flow, Plan, PlanNode, Trigger, When, parse_schedule, schedule_without_resource,
};
use crate::memo::MemoKey;
use crate::predicate::{FactSource, Predicate, ResourceView, Router};
use crate::retry::down_wait;
use crate::runner::{
    Compiled, HookEvent, ItemFilter, ItemState, RunOptions, RunPhase, ScoreIn, Shared, down_server,
    is_down, priority,
};
use crate::step::{
    Checkpoint, MAP_CHUNK, Pause, Readiness, Role, RunId, Shard, StepCtx, StepOutputs, Values,
};
use crate::store::{Commit, Committed, Feed, Landed, Page, Scope};

pub(crate) enum Msg {
    Done {
        item: i64,
        result: Box<Result<StepOutputs, StepError>>,
    },
    Checkpoint {
        item: i64,
        state: Value,
    },
    /// A step's log line (`StepCtx::log`, ADR-079 part 2).
    Log {
        item: i64,
        level: String,
        msg: String,
        fields: Value,
    },
    Cmd(Cmd),
    Wake {
        host: bool,
    },
    Stop {
        grace: Duration,
        done: tokio::sync::oneshot::Sender<()>,
    },
    Abandon,
}

pub(crate) enum Cmd {
    PutFlow(Arc<Compiled>, Sender<()>),
    RemoveFlow(String, Sender<bool>),
    StartRun {
        flow: String,
        scope: Scope,
        opts: RunOptions,
        reply: Sender<Result<RunId, Vec<Problem>>>,
    },
    Pause(RunId, Sender<Result<(), FlowError>>),
    Resume(RunId, Sender<Result<(), FlowError>>),
    Cancel(RunId, Sender<Result<(), FlowError>>),
    Retry(RunId, ItemFilter, Sender<Result<usize, FlowError>>),
    Approve(i64, bool, Sender<Result<(), FlowError>>),
    Wake(i64, Sender<Result<bool, FlowError>>),
    Replay(RunId, i64, Sender<Result<i64, FlowError>>),
    SetBudget(RunId, Option<Budget>, Sender<Result<(), FlowError>>),
    Hook(HookEvent),
    Observe(Value),
    Event(Event),
    /// A score given through the API (ADR-079 part 3): run, resource, node, name, value, note.
    Score(ScoreIn, Sender<Result<(), FlowError>>),
}

const N_STATES: usize = ItemState::ALL.len();
const TERMINAL_SQL: &str = "('done', 'cached', 'skipped', 'failed', 'cancelled')";
const COMPLETE_SQL: &str = "('done', 'cached', 'skipped')";
const OPEN_SQL: &str = "('pending', 'ready', 'retry', 'blocked', 'waiting', 'sharded')";
const KEEP_EVENTS: i64 = 10_000;
/// Ready items looked at beyond those to start, for a flow with priority rules or concurrency keys (ADR-079).
const PICK_WINDOW: usize = 512;
/// The `items_ready` partial index's own condition: SQLite uses a partial index only when a query's
/// WHERE has its condition as a term, so every query over these states starts with it.
const WAITING: &str = "state IN ('ready', 'retry', 'blocked')";

type Res<T> = Result<T, String>;

fn sq(e: rusqlite::Error) -> String {
    db::e(e)
}

/// Items by node and state.
#[derive(Default)]
struct Counts {
    nodes: BTreeMap<String, [i64; N_STATES]>,
    /// Rows already cleaned away (`keep_done_days`).
    archived: BTreeMap<String, [i64; N_STATES]>,
}

impl Counts {
    /// `n` items of `node` moved from one state to another.
    fn bump_by(&mut self, node: &str, from: Option<ItemState>, to: Option<ItemState>, n: i64) {
        if from == to || n == 0 {
            return;
        }
        let row = match self.nodes.get_mut(node) {
            Some(r) => r,
            None => self.nodes.entry(node.to_string()).or_insert([0; N_STATES]),
        };
        if let Some(f) = from {
            row[f.index()] -= n;
        }
        if let Some(t) = to {
            row[t.index()] += n;
        }
    }

    /// Items in one state now.
    fn in_state(&self, state: ItemState) -> i64 {
        self.nodes.values().map(|row| row[state.index()]).sum()
    }

    /// Unfinished items.
    fn active(&self) -> i64 {
        self.nodes
            .values()
            .map(|row| {
                ItemState::ALL
                    .iter()
                    .filter(|s| !s.is_terminal())
                    .map(|s| row[s.index()])
                    .sum::<i64>()
            })
            .sum()
    }

    fn table(rows: &BTreeMap<String, [i64; N_STATES]>) -> Value {
        Value::Object(
            rows.iter()
                .map(|(node, row)| {
                    let states = ItemState::ALL
                        .iter()
                        .filter(|s| row[s.index()] != 0)
                        .map(|s| (s.as_str().to_string(), Value::from(row[s.index()])))
                        .collect();
                    (node.clone(), Value::Object(states))
                })
                .collect(),
        )
    }

    fn json(&self) -> Value {
        let mut all = self.archived.clone();
        for (node, row) in &self.nodes {
            let a = all.entry(node.clone()).or_insert([0; N_STATES]);
            for (i, n) in row.iter().enumerate() {
                a[i] += n;
            }
        }
        Counts::table(&all)
    }

    fn stored(&self) -> Value {
        json!({"archived": Counts::table(&self.archived)})
    }

    fn load_archived(&mut self, stored: &Value) {
        let Some(arch) = stored.get("archived").and_then(Value::as_object) else {
            return;
        };
        for (node, states) in arch {
            let row = self.archived.entry(node.clone()).or_insert([0; N_STATES]);
            for (s, n) in states.as_object().into_iter().flatten() {
                if let Some(st) = ItemState::parse(s) {
                    row[st.index()] += n.as_i64().unwrap_or(0);
                }
            }
        }
    }
}

struct FeedState {
    /// None: fed only by other flows' steps (`step.done`).
    feed: Option<Feed>,
    /// A `Scope::Ids` run's ids (paged here).
    ids: Option<Arc<Vec<i64>>>,
    cursor: Option<Value>,
    done: bool,
    next_poll: f64,
    live: bool,
}

impl FeedState {
    fn stored(&self) -> Value {
        json!({"after": self.cursor, "done": self.done})
    }
}

struct ActiveRun {
    id: RunId,
    flow: String,
    plan: Arc<Plan>,
    phase: RunPhase,
    priority: i64,
    trigger: Trigger,
    feed: Option<FeedState>,
    token: CancellationToken,
    pausing: Arc<AtomicBool>,
    /// Since when it's paused.
    paused_at: Option<Instant>,
    counts: Counts,
    budget: Option<Budget>,
    spent: f64,
    running: usize,
    created: f64,
    seq: i64,
    max_running: Option<usize>,
    /// A sub-flow's run (`flow.call`): no place taken under `max_parallel_runs`.
    nested: bool,
}

impl ActiveRun {
    /// Nobody waits for it: it gives way when the computer is busy with something else ([`Host::own_limit`]).
    fn own(&self) -> bool {
        self.priority <= priority::LIVE
    }

    fn live(&self) -> bool {
        self.feed.as_ref().is_some_and(|f| f.live)
    }

    /// How many more resources its feed may bring now, `window` being the most under way at once: 0 while the run is
    /// paused, its feed is at its end or the window is full.
    fn feed_room(&self, window: i64) -> i64 {
        let feeding = self.phase == RunPhase::Running
            && self
                .feed
                .as_ref()
                .is_some_and(|f| !f.done && f.feed.is_some());
        if feeding {
            (window - self.counts.active()).max(0)
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Cancel,
    PauseNow,
    Shutdown,
}

/// A step running now.
struct Running {
    run: String,
    lane: String,
    node: String,
    step: String,
    version: u32,
    resource: i64,
    shard: String,
    parent: Option<i64>,
    token: CancellationToken,
    reason: Option<Reason>,
    signalled: Option<Instant>,
    abort: AbortHandle,
    memo: Option<MemoKey>,
    digests: Value,
    attempt: u32,
    crashes: u32,
    work_dir: PathBuf,
    /// The concurrency counters it holds (ADR-079).
    slots: Vec<String>,
}

/// An item left running at start: id, run, node, crashes, attempt, parent.
type Left = (i64, String, String, i64, i64, Option<i64>);

/// An item that finished (or hit the memo) and waits for its catalogue commit.
struct Pending {
    item: i64,
    run: String,
    node: String,
    step: String,
    resource: i64,
    parent: Option<i64>,
    /// What it's counted as until committed (running, or sharded for a merged node).
    from: ItemState,
    state: ItemState,
    values: Values,
    memo: Option<MemoKey>,
    commit: Option<Commit>,
    /// The step ran (not a memo hit): `step.done` flows take the resource.
    ran: bool,
    work_dir: Option<PathBuf>,
    attempt: u32,
    crashes: u32,
    /// The catalogue took its commit before the app stopped (found at start): the children it made, and nothing to
    /// commit again.
    landed: Option<Vec<i64>>,
}

/// A ready item picked to start.
struct Candidate {
    id: i64,
    resource: i64,
    node: String,
    shard: String,
    parent: Option<i64>,
    attempt: u32,
    crashes: u32,
    inputs: Values,
    checkpoint: Option<Value>,
    /// Replayed (`Runner::replay`): it runs without looking in the memo.
    replay: bool,
}

/// What a step's task needs (spawned once the claim is committed).
struct Spawn {
    item: i64,
    run: String,
    node: String,
    lane: String,
    plan: Arc<Plan>,
    view: ResourceView,
    inputs: Values,
    shard: String,
    parent: Option<i64>,
    attempt: u32,
    crashes: u32,
    checkpoint: Option<Value>,
    token: CancellationToken,
    pausing: Arc<AtomicBool>,
    memo: Option<MemoKey>,
    digests: Value,
    /// Its room in the app's memory budget, held while its step runs.
    memory: Option<Box<dyn std::any::Any + Send>>,
}

/// An item's failure, wherever it happened.
struct Fail {
    item: i64,
    run: String,
    node: String,
    resource: i64,
    parent: Option<i64>,
    from: ItemState,
    /// Tries when this one doesn't count (blocked, requeued), and when it does.
    attempt_before: u32,
    attempt_after: u32,
    crashes: u32,
    reason: Option<Reason>,
    work_dir: Option<PathBuf>,
}

#[derive(Clone, Copy)]
struct HostState {
    paused: Pause,
    transcribing: bool,
    cpu: Option<usize>,
    /// [`Host::own_limit`].
    own: Option<usize>,
    /// Since when that has been 0.
    own_held: Option<Instant>,
}

struct Stopping {
    deadline: Instant,
    signalled_at: Option<Instant>,
    done: Option<tokio::sync::oneshot::Sender<()>>,
}

/// The blocked re-check of a server that isn't answering (ADR-029): the items blocked on `<server>:down` have no
/// re-checks of their own (`RetryPolicy::next`), and one of them at a time re-checks the server, after a wait that
/// doubles each time it still doesn't answer (`retry::down_wait`). Kept in flows.db's meta as `down:<need>`, so a
/// restart goes on with the same wait.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Down {
    /// The wait before the next try.
    wait_s: f64,
    /// When the next try may start.
    next_at: f64,
    /// The item trying it now (ready or running), if one is.
    probe: Option<i64>,
}

/// Where a probe is.
enum Probe {
    /// Still out: ready in a running run, running, or its answer waiting for the catalogue.
    Out,
    /// Blocked on the same need again: the server still doesn't answer.
    StillDown,
    /// Past the step without the server failing it (done, failed or blocked for another reason): it answers.
    Through,
    /// It ended without telling (cancelled, its run paused, split in shards, gone): another one tries.
    Lost,
}

/// What was running when the app stopped. Found in the index first: `state` alone would read every item's row, and with
/// a few hundred thousand of them (gigabytes, with what each was given and put out) Fusion took most of a minute to open.
const LEFT_RUNNING: &str = "SELECT id, run_id, node, crashes, attempt, parent_item FROM items \
     WHERE id IN (SELECT id FROM items INDEXED BY items_run WHERE state = 'running')";

/// Finished items are cleaned away this long after Fusion opens, not as it opens: it's the one thing here that reads
/// rows by the thousand, and everything else would wait for it.
const FIRST_CLEANUP: f64 = 600.0;
/// And again this often. What goes is a week old, so a few hours more don't matter.
const CLEANUP_EVERY: f64 = 6.0 * 3600.0;

/// The runs with finished items from before ?1, among the items up to ?2 ([`made_before`]).
fn old_runs_sql() -> String {
    format!(
        "SELECT DISTINCT run_id FROM items INDEXED BY items_run WHERE state IN {COMPLETE_SQL} AND id <= ?2 AND updated < ?1"
    )
}

/// The last item made before `cutoff` (0 when there is none). Ids only go up, so a few rows are read, not all of
/// them. No later item was last changed before `cutoff` either.
fn made_before(db: &Connection, cutoff: f64) -> Res<i64> {
    let (mut lo, mut hi): (i64, i64) = (
        0,
        db.query_row("SELECT COALESCE(MAX(id), 0) FROM items", [], |r| r.get(0))
            .map_err(sq)?,
    );
    let mut stmt = db
        .prepare("SELECT id, created FROM items WHERE id <= ?1 ORDER BY id DESC LIMIT 1")
        .map_err(sq)?;
    while lo < hi {
        let mid = hi - (hi - lo) / 2;
        let row: Option<(i64, f64)> = stmt
            .query_row(params![mid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(sq)?;
        match row {
            Some((id, created)) if created >= cutoff => hi = (id - 1).max(lo),
            _ => lo = mid,
        }
    }
    Ok(lo)
}

/// flows.db meta keys of [`Down`]s.
const DOWN_KEY: &str = "down:";

pub(crate) struct Sched {
    sh: Arc<Shared>,
    db: Connection,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    handle: Handle,
    _lock: File,
    lease: String,
    runs: BTreeMap<String, ActiveRun>,
    running: HashMap<i64, Running>,
    lanes: HashMap<String, usize>,
    done_buf: Vec<(i64, Result<StepOutputs, StepError>)>,
    pending: Vec<Pending>,
    /// Resources whose file changed while a live run still worked on them: (run, resource), taken again once it's done.
    again: Vec<(String, i64)>,
    pending_since: Option<Instant>,
    commit_wait_until: Option<Instant>,
    commit_failures: u32,
    checkpoints: Vec<(i64, String)>,
    progress: Arc<Mutex<HashMap<i64, f64>>>,
    progress_written: Instant,
    host: HostState,
    host_at: Option<Instant>,
    host_pausing: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    events: Coalescer,
    rng: fastrand::Rng,
    stopping: Option<Stopping>,
    next_timer: Option<f64>,
    next_heartbeat: f64,
    next_cleanup: f64,
    /// When the queue is next sampled into `gauges` (each minute).
    next_sample: f64,
    poll_now: bool,
    busy: bool,
    schedule_last: HashMap<String, f64>,
    /// Claims wait after the resources couldn't be looked at.
    claim_wait_until: Option<Instant>,
    /// An item found no room in the memory budget this turn: claiming waits a second.
    memory_wait: bool,
    /// Servers that aren't answering, by the need their items are blocked on (`<server>:down`).
    downs: BTreeMap<String, Down>,
    /// Steps running by concurrency counter (ADR-079).
    slots: crate::control::Slots,
    /// This machine's processors, asked once: the system is slow to say, and the scheduler needs it at every turn.
    cores: usize,
}

/// What flow control says of a resource starting a flow (ADR-079).
enum Gate {
    Go,
    /// Not yet: tried again after these seconds (throttle, debounce).
    Wait(f64, String, &'static str),
    /// Not at all (rate limit, a newer one for the debounce's key).
    Skip(String, &'static str),
}

/// Resources' views by id.
type Views = HashMap<i64, ResourceView>;

/// Events kept in `bus`.
const KEEP_BUS: i64 = 10_000;
/// How long tries (`spans`) and queue samples (`gauges`) are kept, in days, and how many log lines (ADR-079 part 2).
const KEEP_SPANS_DAYS: f64 = 30.0;
const KEEP_LOGS: i64 = 200_000;
/// A log line's fields are cut to this many bytes of JSON.
const LOG_FIELDS_MAX: usize = 4096;

fn remove_work(dir: &Path) {
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn to_json(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

fn parse_values(s: Option<String>) -> Values {
    s.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn exec(db: &Connection, sql: &str, p: impl rusqlite::Params) -> Res<usize> {
    db.prepare(sql).and_then(|mut s| s.execute(p)).map_err(sq)
}

/// What a panic said.
fn panic_text(e: tokio::task::JoinError) -> String {
    match e.try_into_panic() {
        Ok(p) => p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into()),
        Err(_) => "aborted".into(),
    }
}

/// A checkpoint that keeps nothing (for working out shards).
struct NoCheckpoint;

impl Checkpoint for NoCheckpoint {
    fn load(&self) -> Option<Value> {
        None
    }

    fn save(&self, _state: &Value) -> Result<(), StepError> {
        Ok(())
    }
}

/// An item's checkpoint: what it saved before, and saving through the scheduler. While its run (or
/// the app) pauses or stops, saving answers `paused`, so the step stops there.
struct ItemCheckpoint {
    item: i64,
    initial: Option<Value>,
    tx: Sender<Msg>,
    run_pausing: Arc<AtomicBool>,
    host_pausing: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
}

impl Checkpoint for ItemCheckpoint {
    fn load(&self) -> Option<Value> {
        self.initial.clone()
    }

    fn log(&self, level: &str, msg: &str, fields: Value) {
        let _ = self.tx.send(Msg::Log {
            item: self.item,
            level: level.to_string(),
            msg: msg.to_string(),
            fields,
        });
    }

    fn save(&self, state: &Value) -> Result<(), StepError> {
        let _ = self.tx.send(Msg::Checkpoint {
            item: self.item,
            state: state.clone(),
        });
        let yield_now = self.run_pausing.load(Ordering::SeqCst)
            || self.host_pausing.load(Ordering::SeqCst)
            || self.stopping.load(Ordering::SeqCst);
        if yield_now {
            Err(StepError::paused())
        } else {
            Ok(())
        }
    }
}

fn feed_for(trigger: &Trigger) -> Option<Feed> {
    match trigger {
        Trigger::ResourceAdded => Some(Feed::ResourceAdded),
        Trigger::MediaAdded => Some(Feed::MediaAdded),
        Trigger::MediaTranscribed => Some(Feed::MediaTranscribed),
        _ => None,
    }
}

impl Sched {
    pub(crate) fn new(
        sh: Arc<Shared>,
        db: Connection,
        rx: Receiver<Msg>,
        tx: Sender<Msg>,
        handle: Handle,
        lock: File,
    ) -> Sched {
        let rng = sh
            .cfg
            .seed
            .map(fastrand::Rng::with_seed)
            .unwrap_or_default();
        let events = Coalescer::new(sh.cfg.progress_every_s, sh.cfg.item_events_per_s);
        Sched {
            lease: format!("{:016x}", fastrand::u64(..)),
            sh,
            db,
            rx,
            tx,
            handle,
            _lock: lock,
            runs: BTreeMap::new(),
            running: HashMap::new(),
            lanes: HashMap::new(),
            done_buf: Vec::new(),
            pending: Vec::new(),
            again: Vec::new(),
            pending_since: None,
            commit_wait_until: None,
            commit_failures: 0,
            checkpoints: Vec::new(),
            progress: Arc::new(Mutex::new(HashMap::new())),
            progress_written: Instant::now(),
            host: HostState {
                paused: Pause::None,
                transcribing: false,
                cpu: None,
                own: None,
                own_held: None,
            },
            host_at: None,
            host_pausing: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            events,
            rng,
            stopping: None,
            next_timer: None,
            next_heartbeat: 0.0,
            next_cleanup: 0.0,
            next_sample: 0.0,
            poll_now: false,
            busy: false,
            schedule_last: HashMap::new(),
            claim_wait_until: None,
            memory_wait: false,
            downs: BTreeMap::new(),
            slots: BTreeMap::new(),
            cores: std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get),
        }
    }

    /// The engine's limits now.
    fn limits(&self) -> crate::runner::EngineLimits {
        self.sh
            .limits
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn now(&self) -> f64 {
        self.sh.cfg.clock.now()
    }

    /// Runs `f` in one flows.db transaction.
    fn in_txn<T>(&mut self, f: impl FnOnce(&mut Sched) -> Res<T>) -> Res<T> {
        self.db.execute_batch("BEGIN").map_err(sq)?;
        match f(self) {
            Ok(v) => match self.db.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => {
                    let _ = self.db.execute_batch("ROLLBACK");
                    Err(sq(e))
                }
            },
            Err(e) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn count(&mut self, run: &str, node: &str, from: Option<ItemState>, to: Option<ItemState>) {
        self.count_by(run, node, from, to, 1);
    }

    fn count_by(
        &mut self,
        run: &str,
        node: &str,
        from: Option<ItemState>,
        to: Option<ItemState>,
        n: i64,
    ) {
        if let Some(r) = self.runs.get_mut(run) {
            r.counts.bump_by(node, from, to, n);
            self.events.mark(run);
        }
    }

    fn timer_at(&mut self, t: f64) {
        self.next_timer = Some(self.next_timer.map_or(t, |n| n.min(t)));
    }

    // ---- start ----

    /// Takes back what the last process left: its active runs, its running items (ready again; after a
    /// crash each counts one, and an item at `max_crashes` is poisoned), shards that all finished.
    /// Of the items left running, those whose commit the catalogue already took (`OutputStore::landed`, ADR-035)
    /// as pending items to mark done with what it kept, and the rest. A store that can't say leaves them all to run
    /// again (its commit still writes nothing twice).
    fn landed_of(&self, left: Vec<Left>) -> (Vec<Pending>, Vec<Left>) {
        if left.is_empty() {
            return (Vec::new(), left);
        }
        let keys: Vec<(RunId, i64)> = left.iter().map(|l| (RunId(l.1.clone()), l.0)).collect();
        let found = match self.sh.cfg.store.landed(&keys) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("flows: couldn't read the catalogue's commit ledger: {e}");
                return (Vec::new(), left);
            }
        };
        let mut by_item: BTreeMap<(String, i64), Landed> = found
            .into_iter()
            .filter(|l| l.values.is_some())
            .map(|l| ((l.run.0.clone(), l.item), l))
            .collect();
        let mut done = Vec::new();
        let mut rest = Vec::new();
        for l in left {
            let (id, run, node, crashes, attempt, parent) = l.clone();
            let step = self
                .runs
                .get(&run)
                .and_then(|r| r.plan.node(&node).map(|n| n.spec().kind.clone()));
            let resource: Option<i64> = self
                .db
                .query_row(
                    "SELECT resource_id FROM items WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .ok();
            match (by_item.remove(&(run.clone(), id)), step, resource) {
                (Some(got), Some(step), Some(resource)) => done.push(Pending {
                    item: id,
                    run,
                    node,
                    step,
                    resource,
                    parent,
                    from: ItemState::Running,
                    state: ItemState::Done,
                    values: got.values.unwrap_or_default(),
                    memo: got.memo,
                    commit: None,
                    ran: true,
                    work_dir: None,
                    attempt: attempt as u32,
                    crashes: crashes as u32,
                    landed: Some(got.children),
                }),
                _ => rest.push(l),
            }
        }
        (done, rest)
    }

    pub(crate) fn recover(&mut self) -> Res<()> {
        let now = self.now();
        let clean = db::meta_get(&self.db, "clean_shutdown")?.as_deref() != Some("0");
        db::meta_set(&self.db, "clean_shutdown", "0")?;
        type RunRow = (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            f64,
        );
        let rows: Vec<RunRow> = {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT id, flow, definition, trigger, scope, state, priority, budget, spent, counts, cursor, created \
                     FROM runs WHERE state IN ('running', 'paused', 'cancelling') ORDER BY created",
                )
                .map_err(sq)?;
            let it = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                    ))
                })
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        for (
            id,
            flow,
            definition,
            trigger,
            scope,
            state,
            prio,
            budget,
            spent,
            counts,
            cursor,
            created,
        ) in rows
        {
            let compiled = Flow::from_json(&definition).and_then(|f| f.compile(&self.sh.catalog));
            let plan = match compiled {
                Ok(p) => Arc::new(p),
                Err(problems) => {
                    let why: Vec<String> = problems.iter().map(|p| p.to_string()).collect();
                    exec(
                        &self.db,
                        "UPDATE runs SET state = 'failed', error = ?2, finished = ?3, updated = ?3 WHERE id = ?1",
                        params![
                            id,
                            format!("its flow no longer compiles: {}", why.join("; ")),
                            now
                        ],
                    )?;
                    continue;
                }
            };
            let trigger = Trigger::parse(&trigger).unwrap_or(Trigger::Manual);
            let scope: Option<Scope> = scope.and_then(|s| serde_json::from_str(&s).ok());
            let cursor: Value = cursor
                .and_then(|c| serde_json::from_str(&c).ok())
                .unwrap_or(Value::Null);
            let feed = self.feed_state(
                &trigger,
                scope,
                cursor.get("after").cloned().filter(|v| !v.is_null()),
                now,
            );
            let mut feed = feed;
            if let Some(f) = feed.as_mut() {
                f.done = cursor.get("done").and_then(Value::as_bool).unwrap_or(false);
            }
            let mut c = Counts::default();
            if let Some(stored) = counts.and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                c.load_archived(&stored);
            }
            let seq: i64 = self
                .db
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) FROM events WHERE run_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(sq)?;
            let phase = RunPhase::parse(&state).unwrap_or(RunPhase::Running);
            let max_running = plan.flow.limits.as_ref().and_then(|l| l.max_running);
            self.runs.insert(
                id.clone(),
                ActiveRun {
                    id: RunId(id),
                    flow,
                    phase,
                    priority: prio,
                    trigger,
                    feed,
                    token: CancellationToken::new(),
                    pausing: Arc::new(AtomicBool::new(phase == RunPhase::Paused)),
                    paused_at: (phase == RunPhase::Paused).then(Instant::now),
                    counts: c,
                    budget: budget.and_then(|b| serde_json::from_str(&b).ok()),
                    spent: spent.and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    running: 0,
                    created,
                    seq,
                    max_running,
                    plan,
                    nested: false,
                },
            );
        }
        // counts
        let counted: Vec<(String, String, String, i64)> = {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT run_id, node, state, COUNT(*) FROM items GROUP BY run_id, node, state",
                )
                .map_err(sq)?;
            let it = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        for (run, node, state, n) in counted {
            if let (Some(r), Some(s)) = (self.runs.get_mut(&run), ItemState::parse(&state)) {
                r.counts.nodes.entry(node).or_insert([0; N_STATES])[s.index()] += n;
            }
        }
        // what was running
        let left: Vec<Left> = {
            let mut stmt = self.db.prepare(LEFT_RUNNING).map_err(sq)?;
            let it = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        // what was running whose outputs the catalogue took before the app stopped: done with them (ADR-035)
        let (landed, left) = self.landed_of(left);
        self.in_txn(|s| {
            let mut parents = BTreeSet::new();
            for (id, run, node, crashes, attempt, parent) in left {
                let policy = s
                    .runs
                    .get(&run)
                    .and_then(|r| r.plan.node(&node).map(|n| n.retry.clone()))
                    .unwrap_or_default();
                let policy = s.limits().policy(&policy);
                if clean {
                    exec(
                        &s.db,
                        "UPDATE items SET state = 'ready', attempt = MAX(attempt - 1, 0), lease = NULL, lease_until = NULL, \
                         updated = ?2 WHERE id = ?1",
                        params![id, now],
                    )?;
                    s.count(&run, &node, Some(ItemState::Running), Some(ItemState::Ready));
                    continue;
                }
                let crashes = crashes + 1;
                if crashes >= i64::from(policy.max_crashes) {
                    let error = format!("the app stopped while this ran, {crashes} times: it's left out from now on");
                    exec(
                        &s.db,
                        "UPDATE items SET state = 'failed', crashes = ?2, failure = ?3, error = ?4, lease = NULL, \
                         lease_until = NULL, checkpoint = NULL, updated = ?5 WHERE id = ?1",
                        params![id, crashes, to_json(&FailureClass::Crash), error, now],
                    )?;
                    s.count(&run, &node, Some(ItemState::Running), Some(ItemState::Failed));
                    if let Some(p) = parent {
                        parents.insert(p);
                    }
                    log::warn!("flows: item {id} ({node}) poisoned after {crashes} crashes (attempt {attempt})");
                } else {
                    exec(
                        &s.db,
                        "UPDATE items SET state = 'ready', crashes = ?2, lease = NULL, lease_until = NULL, updated = ?3 WHERE id = ?1",
                        params![id, crashes, now],
                    )?;
                    s.count(&run, &node, Some(ItemState::Running), Some(ItemState::Ready));
                }
            }
            // shards that all finished before the merge
            let sharded: Vec<i64> = {
                let mut stmt = s.db.prepare("SELECT id FROM items WHERE state = 'sharded'").map_err(sq)?;
                let it = stmt.query_map([], |r| r.get(0)).map_err(sq)?;
                it.collect::<Result<_, _>>().map_err(sq)?
            };
            parents.extend(sharded);
            for p in parents {
                s.finish_parent(p, now)?;
            }
            let cancelling: Vec<String> = s
                .runs
                .values()
                .filter(|r| r.phase == RunPhase::Cancelling)
                .map(|r| r.id.0.clone())
                .collect();
            for run in cancelling {
                s.cancel_items(&run, now)?;
            }
            Ok(())
        })?;
        if !landed.is_empty() {
            log::info!(
                "flows: {} items' outputs were in the catalogue already: done with them, not run again",
                landed.len()
            );
            self.in_txn(|s| s.committed(landed, Vec::new(), now))?;
        }
        self.next_timer = self
            .db
            .query_row(
                &format!("SELECT MIN(next_at) FROM items WHERE {WAITING} AND state IN ('retry', 'blocked')"),
                [],
                |r| r.get(0),
            )
            .map_err(sq)?;
        self.load_downs(now)
    }

    /// Servers that weren't answering, with their waits as they were kept; a server that has items blocked on it
    /// and none kept (rebuilt) is tried after the first wait. A probe left out is looked at as the first turn finds
    /// it (what ran is ready again by now).
    fn load_downs(&mut self, now: f64) -> Res<()> {
        let kept: Vec<(String, String)> = {
            let mut stmt = self
                .db
                .prepare("SELECT key, value FROM meta WHERE substr(key, 1, 5) = ?1")
                .map_err(sq)?;
            let it = stmt
                .query_map(params![DOWN_KEY], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        for (key, value) in kept {
            let need = key.strip_prefix(DOWN_KEY).unwrap_or_default().to_string();
            match serde_json::from_str::<Down>(&value) {
                Ok(d) if is_down(&need) && d.wait_s.is_finite() && d.next_at.is_finite() => {
                    self.downs.insert(need, d);
                }
                _ => exec(&self.db, "DELETE FROM meta WHERE key = ?1", params![key]).map(|_| ())?,
            }
        }
        let waiting: Vec<Option<String>> = {
            let mut stmt = self
                .db
                .prepare(&format!(
                    "SELECT DISTINCT json_extract(failure, '$.needs') FROM items WHERE {WAITING} AND state = 'blocked'"
                ))
                .map_err(sq)?;
            let it = stmt.query_map([], |r| r.get(0)).map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        for need in waiting.into_iter().flatten() {
            if is_down(&need) && !self.downs.contains_key(&need) {
                let first = self.down_wait(None);
                self.down_set(&need, first, now + first, None)?;
            }
        }
        Ok(())
    }

    fn feed_state(
        &self,
        trigger: &Trigger,
        scope: Option<Scope>,
        cursor: Option<Value>,
        now: f64,
    ) -> Option<FeedState> {
        match trigger {
            Trigger::StepDone(_)
            | Trigger::TagAdded(_)
            | Trigger::Event(_)
            | Trigger::Shadow(_) => Some(FeedState {
                feed: None,
                ids: None,
                cursor: None,
                done: false,
                next_poll: now,
                live: true,
            }),
            t if t.is_live() => Some(FeedState {
                feed: feed_for(t),
                ids: None,
                cursor,
                done: false,
                next_poll: now,
                live: true,
            }),
            _ => {
                let scope = scope.unwrap_or(Scope::All);
                let ids = match &scope {
                    Scope::Ids { ids } => Some(Arc::new(ids.clone())),
                    _ => None,
                };
                Some(FeedState {
                    feed: Some(Feed::Scope { scope }),
                    ids,
                    cursor,
                    done: false,
                    next_poll: now,
                    live: false,
                })
            }
        }
    }

    // ---- the loop ----

    pub(crate) fn run(mut self) {
        loop {
            let wait = self.next_wait();
            match self.rx.recv_timeout(wait) {
                Ok(m) => {
                    if self.handle_msg(m) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            for _ in 0..100_000 {
                match self.rx.try_recv() {
                    Ok(m) => {
                        if self.handle_msg(m) {
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
            self.tick();
            if self.stopped() {
                return;
            }
        }
    }

    /// Handles a message; true: end now (abandoned).
    fn handle_msg(&mut self, m: Msg) -> bool {
        match m {
            Msg::Done { item, result } => self.done_buf.push((item, *result)),
            Msg::Checkpoint { item, state } => self.checkpoints.push((item, state.to_string())),
            Msg::Log {
                item,
                level,
                msg,
                fields,
            } => {
                let now = self.now();
                let at = self
                    .running
                    .get(&item)
                    .map(|r| (r.run.clone(), r.resource, r.node.clone()));
                let (run, resource, node) = match at {
                    Some((a, b, c)) => (Some(a), Some(b), Some(c)),
                    None => (None, None, None),
                };
                if let Err(e) = self.note(
                    run.as_deref(),
                    Some(item),
                    resource,
                    node.as_deref(),
                    &level,
                    &msg,
                    &fields,
                    now,
                ) {
                    log::warn!("flows: a step's log line wasn't kept: {e}");
                }
            }
            Msg::Cmd(c) => self.command(c),
            Msg::Wake { host } => {
                if host {
                    self.host_at = None;
                }
                self.poll_now = true;
            }
            Msg::Stop { grace, done } => {
                self.stop_flag.store(true, Ordering::SeqCst);
                self.stopping = Some(Stopping {
                    deadline: Instant::now() + grace,
                    signalled_at: None,
                    done: Some(done),
                });
            }
            Msg::Abandon => return true,
        }
        false
    }

    fn next_wait(&self) -> Duration {
        if !self.done_buf.is_empty() || self.busy || self.poll_now {
            return Duration::ZERO;
        }
        let now = self.now();
        let mut wait: f64 = 1.0;
        if let Some(since) = self.pending_since {
            let left = Duration::from_millis(self.sh.cfg.commit_ms).saturating_sub(since.elapsed());
            wait = wait.min(left.as_secs_f64());
        }
        if let Some(t) = self.next_timer {
            wait = wait.min(t - now);
        }
        if let Some(t) = self.events.next_due() {
            wait = wait.min(t - now);
        }
        if self.stopping.is_none() && self.host.paused == Pause::None {
            for d in self.downs.values().filter(|d| d.probe.is_none()) {
                wait = wait.min(d.next_at - now);
            }
        }
        // only a feed that may bring something: one that `feeds` passes over keeps a poll in the past, and waiting for
        // that would be no wait at all
        let window = self.feed_window();
        for r in self.runs.values() {
            if let Some(f) = r.feed.as_ref().filter(|f| f.live)
                && r.feed_room(window) > 0
            {
                wait = wait.min(f.next_poll - now);
            }
        }
        if self.stopping.is_some() || self.running.values().any(|r| r.signalled.is_some()) {
            wait = wait.min(0.05);
        }
        Duration::from_secs_f64(wait.clamp(0.0, 1.0))
    }

    fn tick(&mut self) {
        let now = self.now();
        self.refresh_host();
        self.busy = false;
        if let Err(e) = self.turn(now) {
            log::warn!("flows: {e}");
            self.resync();
        }
        self.poll_now = false;
    }

    fn turn(&mut self, now: f64) -> Res<()> {
        self.apply_done(now)?;
        self.flush(false, now)?;
        self.write_checkpoints()?;
        self.signals();
        self.timers(now)?;
        self.schedules(now)?;
        self.feeds(now)?;
        self.take_again(now)?;
        self.claim(now)?;
        self.finish_runs(now)?;
        self.progress_events(now)?;
        self.housekeeping(now)?;
        self.publish_view();
        Ok(())
    }

    /// After a failed transaction: counts again from flows.db.
    fn resync(&mut self) {
        let rows: Res<Vec<(String, String, String, i64)>> = (|| {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT run_id, node, state, COUNT(*) FROM items GROUP BY run_id, node, state",
                )
                .map_err(sq)?;
            let it = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)
        })();
        let Ok(rows) = rows else { return };
        for r in self.runs.values_mut() {
            r.counts.nodes.clear();
        }
        for (run, node, state, n) in rows {
            if let (Some(r), Some(s)) = (self.runs.get_mut(&run), ItemState::parse(&state)) {
                r.counts.nodes.entry(node).or_insert([0; N_STATES])[s.index()] += n;
            }
        }
    }

    fn refresh_host(&mut self) {
        if self
            .host_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        let h = &self.sh.host;
        let own = h.own_limit();
        let held = own == Some(0);
        self.host = HostState {
            paused: h.paused(),
            transcribing: h.transcribing(),
            cpu: h.cpu_limit(),
            own,
            own_held: held.then(|| self.host.own_held.unwrap_or_else(Instant::now)),
        };
        for r in self.runs.values() {
            let pausing = r.phase == RunPhase::Paused || (held && r.own());
            r.pausing.store(pausing, Ordering::SeqCst);
        }
        self.host_at = Some(Instant::now());
        self.host_pausing
            .store(self.host.paused != Pause::None, Ordering::SeqCst);
    }

    // ---- what finished ----

    fn apply_done(&mut self, now: f64) -> Res<()> {
        if self.done_buf.is_empty() {
            return Ok(());
        }
        let buf = std::mem::take(&mut self.done_buf);
        self.in_txn(|s| {
            for (item, result) in buf {
                s.on_done(item, result, now)?;
            }
            Ok(())
        })
    }

    fn on_done(&mut self, item: i64, result: Result<StepOutputs, StepError>, now: f64) -> Res<()> {
        let Some(r) = self.running.remove(&item) else {
            return Ok(());
        };
        if let Some(n) = self.lanes.get_mut(&r.lane) {
            *n = n.saturating_sub(1);
        }
        for k in &r.slots {
            if let Some(n) = self.slots.get_mut(k) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    self.slots.remove(k);
                }
            }
        }
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&item);
        let Some(run) = self.runs.get_mut(&r.run) else {
            exec(
                &self.db,
                "UPDATE items SET state = 'cancelled', lease = NULL, updated = ?2 WHERE id = ?1",
                params![item, now],
            )?;
            return Ok(());
        };
        run.running = run.running.saturating_sub(1);
        let phase = run.phase;
        let plan = run.plan.clone();
        let result = match result {
            Ok(out) => {
                let stray: Vec<String> = plan
                    .node(&r.node)
                    .map(|n| {
                        out.values
                            .keys()
                            .filter(|k| n.spec().find_output(k).is_none())
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                if stray.is_empty() {
                    match plan.node(&r.node) {
                        Some(n) => by_role(n.spec(), out),
                        None => Ok(out),
                    }
                } else {
                    Err(StepError::permanent(format!(
                        "it put out values on ports it doesn't have: {}",
                        stray.join(", ")
                    )))
                }
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(out) => {
                if let Some(c) = out.cost {
                    run.spent += c;
                }
                let cancelled = phase == RunPhase::Cancelling || r.reason == Some(Reason::Cancel);
                let state = if cancelled {
                    ItemState::Cancelled
                } else {
                    ItemState::Done
                };
                self.span(
                    item,
                    &r.step,
                    r.attempt,
                    state.as_str(),
                    true,
                    None,
                    None,
                    now,
                )?;
                if state == ItemState::Done
                    && let Some(sc) = plan.node(&r.node).and_then(|n| n.score.clone())
                    && let Some(x) = out.values.get(&sc.from).and_then(score_value)
                {
                    self.keep_score(&r.run, r.resource, &r.node, &sc.name, x, "node", None, now)?;
                }
                let shadow = self.is_shadow(&r.run);
                let values = out.values.clone();
                // (a later version that found nothing still says so: what an older one found may have to go)
                let nothing = out.values_only() && r.memo.is_none() && r.version == 1;
                let commit = if shadow || nothing {
                    None
                } else {
                    Some(Commit {
                        resource: r.resource,
                        run: RunId(r.run.clone()),
                        item,
                        node: r.node.clone(),
                        step: r.step.clone(),
                        version: r.version,
                        shard: r.shard.clone(),
                        memo: r.memo.clone(),
                        what: Committed::Ran {
                            inputs: r.digests.clone(),
                            outputs: Box::new(out),
                            work_dir: r.work_dir.clone(),
                            parts: Vec::new(),
                        },
                    })
                };
                self.push_pending(Pending {
                    item,
                    run: r.run,
                    node: r.node,
                    step: r.step,
                    resource: r.resource,
                    parent: r.parent,
                    from: ItemState::Running,
                    state,
                    values,
                    memo: r.memo,
                    commit,
                    ran: !shadow,
                    work_dir: Some(r.work_dir),
                    attempt: r.attempt,
                    crashes: r.crashes,
                    landed: None,
                });
                Ok(())
            }
            Err(e) => {
                let f = Fail {
                    item,
                    run: r.run,
                    node: r.node,
                    resource: r.resource,
                    parent: r.parent,
                    from: ItemState::Running,
                    attempt_before: r.attempt.saturating_sub(1),
                    attempt_after: r.attempt,
                    crashes: r.crashes,
                    reason: r.reason,
                    work_dir: Some(r.work_dir),
                };
                self.fail(f, e, now)
            }
        }
    }

    fn push_pending(&mut self, p: Pending) {
        self.pending.push(p);
        if self.pending_since.is_none() {
            self.pending_since = Some(Instant::now());
        }
    }

    /// Where a failure takes an item (in a transaction).
    fn fail(&mut self, f: Fail, e: StepError, now: f64) -> Res<()> {
        let (phase, run_pausing, policy) = match self.runs.get(&f.run) {
            Some(r) => (
                r.phase,
                r.pausing.load(Ordering::SeqCst),
                r.plan
                    .node(&f.node)
                    .map(|n| n.retry.clone())
                    .unwrap_or_default(),
            ),
            None => (RunPhase::Cancelled, false, Default::default()),
        };
        let policy = self.limits().policy(&policy);
        let yielded = e.class == FailureClass::Cancelled
            && f.reason.is_none()
            && (run_pausing || self.host.paused != Pause::None || self.stopping.is_some());
        let requeue = matches!(f.reason, Some(Reason::PauseNow | Reason::Shutdown)) || yielded;
        let cancelled = f.reason == Some(Reason::Cancel) || phase == RunPhase::Cancelling;
        let unit = self.rng.f64() * 2.0 - 1.0;
        let mut attempt = f.attempt_after;
        let mut crashes = f.crashes;
        let mut next_at = None;
        let mut failure = Some(e.class.clone());
        let mut error = Some(e.to_string());
        let state = if cancelled {
            ItemState::Cancelled
        } else if requeue {
            attempt = f.attempt_before;
            failure = None;
            error = None;
            ItemState::Ready
        } else {
            match &e.class {
                FailureClass::Cancelled => ItemState::Cancelled,
                // its re-check (none of its own on a server that isn't answering: see `recheck_down`)
                FailureClass::Blocked { .. } => {
                    attempt = f.attempt_before;
                    next_at = policy.next_with(attempt, &e.class, now, unit);
                    ItemState::Blocked
                }
                // a long remote job not finished yet: called again after its wait, the try not counted
                FailureClass::Pending { .. } => {
                    attempt = f.attempt_before;
                    next_at = policy.next_with(attempt, &e.class, now, unit);
                    ItemState::Retry
                }
                FailureClass::Transient | FailureClass::RateLimited { .. } => {
                    match policy.next_with(attempt, &e.class, now, unit) {
                        Some(t) => {
                            next_at = Some(t);
                            ItemState::Retry
                        }
                        None => {
                            error = Some(format!("{e} (after {attempt} tries)"));
                            ItemState::Failed
                        }
                    }
                }
                FailureClass::Crash => {
                    crashes += 1;
                    if crashes >= policy.max_crashes {
                        error = Some(format!(
                            "{e} ({crashes} crashes: it's left out from now on)"
                        ));
                        ItemState::Failed
                    } else {
                        match policy.next_with(attempt, &e.class, now, unit) {
                            Some(t) => {
                                next_at = Some(t);
                                ItemState::Retry
                            }
                            None => ItemState::Failed,
                        }
                    }
                }
                FailureClass::Permanent => ItemState::Failed,
            }
        };
        let terminal = state.is_terminal();
        exec(
            &self.db,
            "UPDATE items SET state = ?2, attempt = ?3, crashes = ?4, next_at = ?5, failure = ?6, error = ?7, lease = NULL, \
             lease_until = NULL, checkpoint = CASE WHEN ?8 THEN NULL ELSE checkpoint END, updated = ?9 WHERE id = ?1",
            params![
                f.item,
                state.as_str(),
                attempt,
                crashes,
                next_at,
                failure.as_ref().map(to_json),
                error,
                terminal,
                now
            ],
        )?;
        self.count(&f.run, &f.node, Some(f.from), Some(state));
        // its trace (ADR-079 part 2): the try, and a log line when it failed or will try again
        let step = self
            .runs
            .get(&f.run)
            .and_then(|r| r.plan.node(&f.node))
            .map(|n| n.spec().kind.clone())
            .unwrap_or_default();
        let word = match (state, &e.class) {
            (ItemState::Ready, _) => "paused",
            (ItemState::Retry, FailureClass::Pending { .. }) => "waiting",
            _ => state.as_str(),
        };
        let ran = f.from == ItemState::Running;
        self.span(
            f.item,
            &step,
            f.attempt_after,
            word,
            ran,
            Some(&e.kind),
            error.as_deref(),
            now,
        )?;
        if ran && matches!(state, ItemState::Failed | ItemState::Retry) && word != "waiting" {
            let level = if state == ItemState::Failed {
                "error"
            } else {
                "warn"
            };
            let msg = match next_at {
                Some(t) => format!("{e}; it tries again in {:.0} s", (t - now).max(0.0)),
                None => e.to_string(),
            };
            self.note(
                Some(&f.run),
                Some(f.item),
                Some(f.resource),
                Some(&f.node),
                level,
                &msg,
                &serde_json::json!({"attempt": f.attempt_after, "kind": e.kind}),
                now,
            )?;
        }
        if let Some(t) = next_at {
            self.timer_at(t);
        }
        if terminal && let Some(w) = &f.work_dir {
            remove_work(w);
        }
        // blocked on a server that isn't answering: its wait starts with the first item; a probe blocked on it again
        // tells nothing new (its re-check looks at it)
        let mut quiet = false;
        if let (ItemState::Blocked, FailureClass::Blocked { needs }) = (state, &e.class)
            && is_down(needs)
        {
            match self.downs.get(needs) {
                Some(d) => quiet = d.probe == Some(f.item),
                None => {
                    let first = self.down_wait(None);
                    self.down_set(needs, first, now + first, None)?;
                }
            }
        }
        if matches!(state, ItemState::Failed | ItemState::Blocked) && !quiet {
            self.item_event(
                now,
                &f.run,
                f.item,
                &f.node,
                f.resource,
                state,
                failure.as_ref(),
                error.as_deref(),
            );
        }
        if terminal && let Some(p) = f.parent {
            self.finish_parent(p, now)?;
        }
        Ok(())
    }

    fn write_checkpoints(&mut self) -> Res<()> {
        if self.checkpoints.is_empty() {
            return Ok(());
        }
        let cps = std::mem::take(&mut self.checkpoints);
        self.in_txn(|s| {
            for (item, state) in cps {
                exec(
                    &s.db,
                    "UPDATE items SET checkpoint = ?2 WHERE id = ?1 AND state NOT IN ('done', 'cached', 'skipped', 'failed', 'cancelled')",
                    params![item, state],
                )?;
            }
            Ok(())
        })
    }

    // ---- commits ----

    fn flush(&mut self, force: bool, now: f64) -> Res<()> {
        if self.pending.is_empty() {
            self.pending_since = None;
            return Ok(());
        }
        let age = self.pending_since.map(|t| t.elapsed()).unwrap_or_default();
        let rows = self.sh.cfg.commit_rows.max(1);
        let due = force
            || self.pending.len() >= rows
            || age >= Duration::from_millis(self.sh.cfg.commit_ms);
        if !due || (!force && self.commit_wait_until.is_some_and(|t| Instant::now() < t)) {
            return Ok(());
        }
        let mut batch = std::mem::take(&mut self.pending);
        self.pending_since = None;
        while !batch.is_empty() {
            let rest = batch.split_off(rows.min(batch.len()));
            let chunk = std::mem::replace(&mut batch, rest);
            let commits: Vec<Commit> = chunk.iter().filter_map(|p| p.commit.clone()).collect();
            let result = if commits.is_empty() {
                Ok(Vec::new())
            } else {
                self.sh.cfg.store.commit(&commits)
            };
            match result {
                Ok(children) => {
                    self.commit_failures = 0;
                    self.commit_wait_until = None;
                    self.in_txn(|s| s.committed(chunk, children, now))?;
                }
                Err(e) => {
                    self.commit_failures += 1;
                    log::warn!(
                        "flows: the catalogue didn't take {} items' outputs: {e}",
                        chunk.len()
                    );
                    if self.commit_failures < 5 {
                        let mut back = chunk;
                        back.append(&mut batch);
                        back.append(&mut self.pending);
                        self.pending = back;
                        self.pending_since = Some(Instant::now());
                        self.commit_wait_until = Some(Instant::now() + Duration::from_secs(1));
                        return Ok(());
                    }
                    self.commit_failures = 0;
                    let err =
                        StepError::transient(format!("the catalogue didn't take its outputs: {e}"))
                            .with_kind("commit");
                    self.in_txn(|s| {
                        for p in chunk {
                            let f = Fail {
                                item: p.item,
                                run: p.run,
                                node: p.node,
                                resource: p.resource,
                                parent: p.parent,
                                from: p.from,
                                attempt_before: p.attempt,
                                attempt_after: p.attempt,
                                crashes: p.crashes,
                                reason: None,
                                work_dir: p.work_dir,
                            };
                            s.fail(f, err.clone(), now)?;
                        }
                        Ok(())
                    })?;
                }
            }
        }
        Ok(())
    }

    /// The catalogue has the chunk's outputs: the items are done (or cached), and what comes after them
    /// is made (in a transaction).
    fn committed(&mut self, chunk: Vec<Pending>, children: Vec<Vec<i64>>, now: f64) -> Res<()> {
        let mut children = children.into_iter();
        let mut resources: BTreeSet<(String, i64)> = BTreeSet::new();
        let mut parents: BTreeSet<i64> = BTreeSet::new();
        let mut kids: Vec<(String, i64, Vec<i64>)> = Vec::new();
        let mut step_done: Vec<(String, i64, String)> = Vec::new();
        for p in chunk {
            let made = match (&p.landed, &p.commit) {
                (Some(ids), _) => ids.clone(),
                (None, Some(_)) => children.next().unwrap_or_default(),
                (None, None) => Vec::new(),
            };
            exec(
                &self.db,
                "UPDATE items SET state = ?2, outputs = ?3, memo = ?4, progress = 1.0, checkpoint = NULL, lease = NULL, \
                 lease_until = NULL, failure = NULL, error = NULL, next_at = NULL, updated = ?5 WHERE id = ?1",
                params![
                    p.item,
                    p.state.as_str(),
                    to_json(&p.values),
                    p.memo.as_ref().map(|m| m.0.clone()),
                    now
                ],
            )?;
            self.count(&p.run, &p.node, Some(p.from), Some(p.state));
            if let Some(w) = &p.work_dir {
                remove_work(w);
            }
            match p.parent {
                Some(parent) => {
                    parents.insert(parent);
                }
                None if p.state.is_complete() => {
                    resources.insert((p.run.clone(), p.resource));
                    if p.ran {
                        step_done.push((p.step.clone(), p.resource, p.run.clone()));
                    }
                }
                None => {}
            }
            if !made.is_empty() {
                kids.push((p.run, p.item, made));
            }
        }
        for parent in parents {
            self.finish_parent(parent, now)?;
        }
        self.propagate_many(resources, now)?;
        for (run, item, ids) in kids {
            self.enter_ids(&run, &ids, Some(item), false, now)?;
        }
        self.step_done(step_done, now)?;
        Ok(())
    }

    /// A sharded item whose shards have all finished: merged and done, or failed (in a transaction).
    fn finish_parent(&mut self, parent: i64, now: f64) -> Res<()> {
        let open: i64 = self
            .db
            .query_row(
                &format!("SELECT COUNT(*) FROM items WHERE parent_item = ?1 AND shard != '' AND state NOT IN {TERMINAL_SQL}"),
                params![parent],
                |r| r.get(0),
            )
            .map_err(sq)?;
        if open > 0 {
            return Ok(());
        }
        let row: Option<(String, i64, String, Option<String>, i64, i64)> = self
            .db
            .query_row(
                "SELECT run_id, resource_id, node, memo, attempt, crashes FROM items WHERE id = ?1 AND state = 'sharded'",
                params![parent],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()
            .map_err(sq)?;
        let Some((run, resource, node, memo, attempt, crashes)) = row else {
            return Ok(());
        };
        if self.pending.iter().any(|p| p.item == parent) {
            return Ok(());
        }
        type Kid = (
            String,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
        );
        let shards: Vec<Kid> = {
            let mut stmt = self
                .db
                .prepare("SELECT state, outputs, shard, memo, error FROM items WHERE parent_item = ?1 AND shard != '' ORDER BY id")
                .map_err(sq)?;
            let it = stmt
                .query_map(params![parent], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        let Some(plan) = self.runs.get(&run).map(|r| r.plan.clone()) else {
            return Ok(());
        };
        let Some(pnode) = plan.node(&node) else {
            return Ok(());
        };
        let all_complete = shards
            .iter()
            .all(|k| ItemState::parse(&k.0).is_some_and(ItemState::is_complete));
        let fail = |run: &str, node: &str| Fail {
            item: parent,
            run: run.to_string(),
            node: node.to_string(),
            resource,
            parent: None,
            from: ItemState::Sharded,
            attempt_before: attempt as u32,
            attempt_after: attempt as u32,
            crashes: crashes as u32,
            reason: None,
            work_dir: None,
        };
        if all_complete {
            let parts: Vec<(Shard, Values)> = shards
                .iter()
                .map(|(_, outputs, shard, _, _)| {
                    (Shard::new(shard.clone()), parse_values(outputs.clone()))
                })
                .collect();
            let merged = if pnode.each.is_some() {
                Ok(crate::step::each_values(parts))
            } else {
                pnode.step.merge(parts)
            };
            match merged {
                Ok(values) => {
                    let memo = memo.map(MemoKey);
                    let commit = match &memo {
                        Some(k) => {
                            let digests = self.digests_of(pnode, parent, resource);
                            Some(Commit {
                                resource,
                                run: RunId(run.clone()),
                                item: parent,
                                node: node.clone(),
                                step: pnode.spec().kind.clone(),
                                version: pnode.spec().version,
                                shard: String::new(),
                                memo: Some(k.clone()),
                                what: Committed::Ran {
                                    inputs: digests,
                                    outputs: Box::new(StepOutputs::values(values.clone())),
                                    work_dir: PathBuf::new(),
                                    parts: shards
                                        .iter()
                                        .filter_map(|k| k.3.clone().map(MemoKey))
                                        .collect(),
                                },
                            })
                        }
                        None => None,
                    };
                    self.push_pending(Pending {
                        item: parent,
                        run,
                        node,
                        step: pnode.spec().kind.clone(),
                        resource,
                        parent: None,
                        from: ItemState::Sharded,
                        state: ItemState::Done,
                        values,
                        memo,
                        commit,
                        ran: true,
                        work_dir: None,
                        attempt: attempt as u32,
                        crashes: crashes as u32,
                        landed: None,
                    });
                    Ok(())
                }
                Err(e) => self.fail(fail(&run, &node), e, now),
            }
        } else {
            let failed: Vec<&Kid> = shards.iter().filter(|k| k.0 == "failed").collect();
            let e = if failed.is_empty() {
                StepError::cancelled()
            } else {
                let first = failed[0].4.clone().unwrap_or_default();
                StepError::permanent(format!(
                    "{} of {} shards failed; the first: {first}",
                    failed.len(),
                    shards.len()
                ))
            };
            self.fail(fail(&run, &node), e, now)
        }
    }

    /// A sharded node's input digests, for its merged memo row.
    fn digests_of(&self, node: &PlanNode, item: i64, resource: i64) -> Value {
        let views = self.sh.cfg.resources.views(&[resource]).unwrap_or_default();
        let inputs: Values = self
            .db
            .query_row(
                "SELECT inputs FROM items WHERE id = ?1",
                params![item],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .map(parse_values)
            .unwrap_or_default();
        views
            .first()
            .and_then(|v| node.memo_key(v, &inputs, "", &self.sh.env))
            .map(|(_, d)| serde_json::to_value(d).unwrap_or(Value::Null))
            .unwrap_or(Value::Null)
    }

    // ---- what comes after ----

    fn propagate_many(&mut self, resources: BTreeSet<(String, i64)>, now: f64) -> Res<()> {
        if resources.is_empty() {
            return Ok(());
        }
        let need: Vec<i64> = resources
            .iter()
            .filter(|(run, _)| self.runs.get(run).is_some_and(|r| r.plan.edges_need_view))
            .map(|(_, id)| *id)
            .collect();
        let views: HashMap<i64, ResourceView> = if need.is_empty() {
            HashMap::new()
        } else {
            self.sh
                .cfg
                .resources
                .views(&need)
                .unwrap_or_default()
                .into_iter()
                .map(|v| (v.id, v))
                .collect()
        };
        for (run, resource) in resources {
            self.propagate(&run, resource, views.get(&resource), now)?;
        }
        Ok(())
    }

    /// Makes the items of `resource` whose nodes have every node before them finished (in a
    /// transaction): with the values the open edges carry, or skipped when a required input is empty.
    fn propagate(
        &mut self,
        run_id: &str,
        resource: i64,
        view: Option<&ResourceView>,
        now: f64,
    ) -> Res<()> {
        let Some(run) = self.runs.get(run_id) else {
            return Ok(());
        };
        if !matches!(run.phase, RunPhase::Running | RunPhase::Paused) {
            return Ok(());
        }
        let plan = run.plan.clone();
        let mut replayed: HashSet<String> = HashSet::new();
        let rows: HashMap<String, (ItemState, Option<String>)> = {
            let mut stmt = self
                .db
                .prepare("SELECT node, state, outputs, replay FROM items WHERE run_id = ?1 AND resource_id = ?2 AND shard = ''")
                .map_err(sq)?;
            let it = stmt
                .query_map(params![run_id, resource], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .map_err(sq)?;
            let mut m = HashMap::new();
            for row in it {
                let (node, state, outputs, replay) = row.map_err(sq)?;
                if replay != 0 {
                    replayed.insert(node.clone());
                }
                if let Some(s) = ItemState::parse(&state) {
                    m.insert(node, (s, outputs));
                }
            }
            m
        };
        #[derive(Clone)]
        enum St {
            /// It ran (done, or a memo hit): its values.
            Ran(Values),
            Skipped,
            /// The resource never came here: an entry it didn't enter, or a node every node before
            /// which it never came to. No row is made for it (a flow routing many kinds would
            /// otherwise keep a skipped row per resource for every branch it didn't take).
            Unreached,
            Open,
            Dead,
        }
        let empty = ResourceView::default();
        let mut status: Vec<St> = Vec::with_capacity(plan.nodes.len());
        for node in &plan.nodes {
            if let Some((state, outputs)) = rows.get(&node.id) {
                status.push(match state {
                    ItemState::Done | ItemState::Cached => St::Ran(parse_values(outputs.clone())),
                    ItemState::Skipped => St::Skipped,
                    ItemState::Failed | ItemState::Cancelled => St::Dead,
                    _ => St::Open,
                });
                continue;
            }
            if node.entry {
                status.push(St::Unreached);
                continue;
            }
            let (mut ready, mut dead, mut reached) = (true, false, false);
            for p in &node.preds {
                match status.get(*p) {
                    Some(St::Ran(_) | St::Skipped) => reached = true,
                    Some(St::Unreached) => {}
                    Some(St::Dead) => dead = true,
                    _ => ready = false,
                }
            }
            if dead {
                status.push(St::Dead);
                continue;
            }
            if !ready {
                status.push(St::Open);
                continue;
            }
            if !reached {
                status.push(St::Unreached);
                continue;
            }
            let mut inputs = Values::new();
            let mut missing = false;
            for inp in node.inputs.iter().filter(|i| !i.bound) {
                let mut vals = Vec::new();
                for ei in &inp.edges {
                    let Some(e) = plan.edges.get(*ei) else {
                        continue;
                    };
                    let Some(from) = plan.index(&e.from.node) else {
                        continue;
                    };
                    let Some(St::Ran(out)) = status.get(from) else {
                        continue;
                    };
                    let open = match &e.when {
                        None => true,
                        Some(w) if w.needs_resource() && view.is_none() => false,
                        Some(w) => Router::matches(w, view.unwrap_or(&empty), Some(out)),
                    };
                    if !open {
                        continue;
                    }
                    if let Some(v) = out.get(&e.from.port).filter(|v| !v.is_null()) {
                        vals.push(v.clone());
                    }
                }
                if vals.is_empty() {
                    if !inp.port.optional {
                        missing = true;
                    }
                    continue;
                }
                let v = if inp.port.is_list() {
                    Value::Array(vals)
                } else {
                    vals.swap_remove(0)
                };
                inputs.insert(inp.port.name.clone(), v);
            }
            // `go`: it runs only when some edge into it carried a value (an if/else's branch)
            if !node.go.is_empty() {
                let carried = node.go.iter().any(|ei| {
                    let Some(e) = plan.edges.get(*ei) else {
                        return false;
                    };
                    let Some(St::Ran(out)) = plan.index(&e.from.node).and_then(|f| status.get(f))
                    else {
                        return false;
                    };
                    let open = match &e.when {
                        None => true,
                        Some(w) if w.needs_resource() && view.is_none() => false,
                        Some(w) => Router::matches(w, view.unwrap_or(&empty), Some(out)),
                    };
                    open && out.get(&e.from.port).is_some_and(|v| !v.is_null())
                });
                if !carried {
                    missing = true;
                }
            }
            let state = if missing {
                ItemState::Skipped
            } else if node.gate() {
                ItemState::Waiting
            } else {
                ItemState::Ready
            };
            // after a replayed item, the nodes it reaches run again too (no memo)
            let replay = node.preds.iter().any(|p| {
                plan.nodes
                    .get(*p)
                    .is_some_and(|pn| replayed.contains(&pn.id))
            });
            let n = exec(
                &self.db,
                "INSERT OR IGNORE INTO items (run_id, resource_id, node, shard, parent_item, state, class, inputs, created, updated, replay) \
                 VALUES (?1, ?2, ?3, '', NULL, ?4, ?5, ?6, ?7, ?7, ?8)",
                params![
                    run_id,
                    resource,
                    node.id,
                    state.as_str(),
                    node.lane,
                    to_json(&inputs),
                    now,
                    replay
                ],
            )?;
            if n == 1 {
                self.count(run_id, &node.id, None, Some(state));
                if state == ItemState::Waiting {
                    let id = self.db.last_insert_rowid();
                    self.item_event(now, run_id, id, &node.id, resource, state, None, None);
                }
            }
            status.push(if state == ItemState::Skipped {
                St::Skipped
            } else {
                St::Open
            });
        }
        Ok(())
    }

    /// Whether `resource` may enter a live run again: not while its items are unfinished; once they're
    /// all finished, they're cleared and it runs again (unchanged steps are memo hits).
    fn refeed(&mut self, run: &str, resource: i64) -> Res<bool> {
        let rows: Vec<(String, String)> = {
            let mut stmt = self
                .db
                .prepare("SELECT node, state FROM items WHERE run_id = ?1 AND resource_id = ?2")
                .map_err(sq)?;
            let it = stmt
                .query_map(params![run, resource], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        if rows.is_empty() {
            return Ok(true);
        }
        if rows
            .iter()
            .any(|(_, s)| ItemState::parse(s).is_some_and(|s| !s.is_terminal()))
        {
            return Ok(false);
        }
        exec(
            &self.db,
            "DELETE FROM items WHERE run_id = ?1 AND resource_id = ?2",
            params![run, resource],
        )?;
        for (node, state) in rows {
            self.count(run, &node, ItemState::parse(&state), None);
        }
        Ok(true)
    }

    /// Resources entering a run at its entry nodes (in a transaction); `parent` is the item that found
    /// them (child resources).
    fn enter_ids(
        &mut self,
        run: &str,
        ids: &[i64],
        parent: Option<i64>,
        refeed: bool,
        now: f64,
    ) -> Res<()> {
        if ids.is_empty() || !self.runs.contains_key(run) {
            return Ok(());
        }
        let views = match self.sh.cfg.resources.views(ids) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("flows: can't look at resources {ids:?}: {e}");
                return Ok(());
            }
        };
        for v in &views {
            self.enter(run, v, parent, refeed, now)?;
        }
        Ok(())
    }

    fn enter(
        &mut self,
        run: &str,
        v: &ResourceView,
        parent: Option<i64>,
        refeed: bool,
        now: f64,
    ) -> Res<()> {
        let Some(r) = self.runs.get(run) else {
            return Ok(());
        };
        let plan = r.plan.clone();
        if !Router::matches(&plan.flow.takes, v, None) {
            return Ok(());
        }
        // an automatic run takes what the resource's source lets it (ADR-060); one started by hand takes all
        if parent.is_none() && r.trigger.automatic() && !self.sh.host.admits(&r.flow, v) {
            return Ok(());
        }
        // an A/B variant (ADR-079 part 3): of the flows in its group, the resource goes to one only, always the same
        if r.trigger.automatic()
            && let Some(var) = &plan.flow.variant
            && self.variant_of(&var.group, v.id).as_deref() != Some(plan.flow.id.as_str())
        {
            return Ok(());
        }
        let shadow = matches!(r.trigger, Trigger::Shadow(_));
        if refeed && !self.refeed(run, v.id)? {
            return Ok(());
        }
        for node in plan.entries() {
            if !node.takes(v, None) {
                continue;
            }
            let state = if node.gate() {
                ItemState::Waiting
            } else {
                ItemState::Ready
            };
            let n = exec(
                &self.db,
                "INSERT OR IGNORE INTO items (run_id, resource_id, node, shard, parent_item, state, class, inputs, created, updated) \
                 VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, '{}', ?7, ?7)",
                params![run, v.id, node.id, parent, state.as_str(), node.lane, now],
            )?;
            if n == 1 {
                self.count(run, &node.id, None, Some(state));
                if state == ItemState::Waiting {
                    let id = self.db.last_insert_rowid();
                    self.item_event(now, run, id, &node.id, v.id, state, None, None);
                }
            }
        }
        // its shadows' live runs take the resource too
        if !shadow {
            let main = Trigger::Shadow(plan.flow.id.clone());
            let shadows: Vec<String> = self
                .runs
                .values()
                .filter(|r| r.trigger == main && r.live())
                .map(|r| r.id.0.clone())
                .collect();
            for s in shadows {
                self.enter(&s, v, None, false, now)?;
            }
        }
        Ok(())
    }

    /// Which flow of an A/B group (ADR-079 part 3) a resource goes to: the enabled flows naming the group, by weight,
    /// picked by a hash of the group and the resource (so always the same one while the group stays the same).
    fn variant_of(&self, group: &str, resource: i64) -> Option<String> {
        let flows = self.sh.flows.read().unwrap_or_else(PoisonError::into_inner);
        let mut members: Vec<(String, u64)> = flows
            .values()
            .filter(|c| c.flow.enabled)
            .filter_map(|c| {
                let v = c.flow.variant.as_ref()?;
                (v.group == group).then(|| (c.flow.id.clone(), u64::from(v.weight.max(1))))
            })
            .collect();
        members.sort();
        let total: u64 = members.iter().map(|(_, w)| w).sum();
        if total == 0 {
            return None;
        }
        // FNV-1a over "group:resource"
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in format!("{group}:{resource}").bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let mut pick = h % total;
        for (id, w) in members {
            if pick < w {
                return Some(id);
            }
            pick -= w;
        }
        None
    }

    /// The run is a shadow's (ADR-079 part 3): it writes nothing to the catalogue and sends nothing out.
    fn is_shadow(&self, run: &str) -> bool {
        self.runs
            .get(run)
            .is_some_and(|r| matches!(r.trigger, Trigger::Shadow(_)))
    }

    /// Keeps a score (ADR-079 part 3): a node's (`score` on it) or one given through the API.
    #[expect(clippy::too_many_arguments, reason = "one row's fields")]
    fn keep_score(
        &self,
        run: &str,
        resource: i64,
        node: &str,
        name: &str,
        value: f64,
        source: &str,
        note: Option<&str>,
        now: f64,
    ) -> Res<()> {
        let (flow, shadow_of, variant) = match self.runs.get(run) {
            Some(r) => (
                r.flow.clone(),
                r.plan.flow.shadow_of.clone(),
                r.plan.flow.variant.as_ref().map(|v| v.group.clone()),
            ),
            None => {
                let flow: Option<String> = self
                    .db
                    .query_row("SELECT flow FROM runs WHERE id = ?1", params![run], |r| {
                        r.get(0)
                    })
                    .optional()
                    .map_err(sq)?;
                (flow.unwrap_or_default(), None, None)
            }
        };
        exec(
            &self.db,
            "INSERT INTO scores (at, flow, run_id, resource_id, node, name, value, source, note, shadow_of, variant) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                now, flow, run, resource, node, name, value, source, note, shadow_of, variant
            ],
        )?;
        Ok(())
    }

    /// Keeps one try of an item (`spans`, ADR-079 part 2): from when it became ready (`ran`: it started) to now, as it
    /// ended (done, cached, failed, retry, waiting, blocked, skipped, cancelled, paused).
    #[expect(clippy::too_many_arguments, reason = "one row's fields")]
    fn span(
        &self,
        item: i64,
        step: &str,
        attempt: u32,
        state: &str,
        ran: bool,
        kind: Option<&str>,
        error: Option<&str>,
        now: f64,
    ) -> Res<()> {
        exec(
            &self.db,
            "INSERT INTO spans (flow, run_id, item, resource_id, node, step, attempt, queued, started, ended, state, kind, error) \
             SELECT COALESCE((SELECT flow FROM runs WHERE runs.id = items.run_id), ''), run_id, id, resource_id, node, ?2, ?3, \
             CASE WHEN ?4 THEN queued ELSE updated END, CASE WHEN ?4 THEN started END, ?5, ?6, ?7, ?8 FROM items WHERE id = ?1",
            params![
                item,
                step,
                attempt,
                ran,
                now,
                state,
                kind.filter(|k| !k.is_empty()),
                error
            ],
        )?;
        Ok(())
    }

    /// Keeps a log line, a step's or the engine's own (`logs`, ADR-079 part 2).
    #[expect(clippy::too_many_arguments, reason = "one row's fields")]
    fn note(
        &self,
        run: Option<&str>,
        item: Option<i64>,
        resource: Option<i64>,
        node: Option<&str>,
        level: &str,
        msg: &str,
        fields: &Value,
        now: f64,
    ) -> Res<()> {
        let level = match level {
            "debug" | "info" | "warn" | "error" => level,
            _ => "info",
        };
        let fields = (!fields.is_null()).then(|| {
            let t = fields.to_string();
            if t.len() > LOG_FIELDS_MAX {
                serde_json::json!({"cut": true, "bytes": t.len()}).to_string()
            } else {
                t
            }
        });
        let msg: String = msg.chars().take(2000).collect();
        exec(
            &self.db,
            "INSERT INTO logs (at, run_id, item, resource_id, node, level, msg, fields) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![now, run, item, resource, node, level, msg, fields],
        )?;
        Ok(())
    }

    /// A sample of the queue each minute (`gauges`): ready, running, waiting (retry), blocked items, and runs going.
    fn sample(&mut self, now: f64) -> Res<()> {
        let at = (now / 60.0).floor() * 60.0;
        let (mut ready, mut retry, mut blocked) = (0i64, 0i64, 0i64);
        let mut runs = 0i64;
        for r in self.runs.values() {
            if r.counts.active() > 0 {
                runs += 1;
            }
            ready += r.counts.in_state(ItemState::Ready);
            retry += r.counts.in_state(ItemState::Retry);
            blocked += r.counts.in_state(ItemState::Blocked);
        }
        exec(
            &self.db,
            "INSERT OR REPLACE INTO gauges (at, ready, running, waiting, blocked, runs) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![at, ready, self.running.len() as i64, retry, blocked, runs],
        )?;
        Ok(())
    }

    /// Marks a ready item skipped (with why, when there's a reason to show) and makes what comes after it.
    fn skip_item(
        &mut self,
        run_id: &str,
        c: &Candidate,
        view: &ResourceView,
        why: Option<String>,
        now: f64,
    ) -> Res<()> {
        exec(
            &self.db,
            "UPDATE items SET state = 'skipped', error = ?2, updated = ?3 WHERE id = ?1",
            params![c.id, why, now],
        )?;
        let step = self
            .runs
            .get(run_id)
            .and_then(|r| r.plan.node(&c.node))
            .map(|n| n.spec().kind.clone())
            .unwrap_or_default();
        self.span(
            c.id,
            &step,
            c.attempt,
            "skipped",
            false,
            None,
            why.as_deref(),
            now,
        )?;
        self.count(
            run_id,
            &c.node,
            Some(ItemState::Ready),
            Some(ItemState::Skipped),
        );
        let v = view.clone();
        self.propagate(run_id, c.resource, Some(&v), now)
    }

    /// Flow control on a resource starting a flow (its first step, ADR-079): a debounce holds it until its key has
    /// been quiet (a newer one for the key leaves it out), a rate limit leaves it out past the limit, a throttle holds
    /// it until the window has room. Once it goes, its other first steps go too.
    fn gate_start(&mut self, run: &str, plan: &Plan, v: &ResourceView, now: f64) -> Res<Gate> {
        let flow = plan.flow.id.as_str();
        let fc = &plan.flow.control;
        let has = |s: &Sched, what: &str| -> Res<bool> {
            s.db.query_row(
                "SELECT EXISTS (SELECT 1 FROM control WHERE flow = ?1 AND what = ?2 AND run_id = ?3 AND resource_id = ?4)",
                params![flow, what, run, v.id],
                |r| r.get(0),
            )
            .map_err(sq)
        };
        if has(self, "start")? {
            return Ok(Gate::Go);
        }
        if has(self, "debounced")? {
            return Ok(Gate::Skip(
                "a newer resource came for the same key while it waited".into(),
                "debounced",
            ));
        }
        if let Some(d) = &fc.debounce {
            let k = key_of(d.key.as_deref(), v);
            let period = d.period.secs_or_zero();
            let timeout = d.timeout.as_ref().map(|t| t.secs_or_zero());
            let row: Option<(String, i64, f64, f64)> = self
                .db
                .query_row(
                    "SELECT run_id, resource_id, at, COALESCE(first, at) FROM control WHERE flow = ?1 AND what = 'debounce' AND key = ?2",
                    params![flow, k],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(sq)?;
            let due = |at: f64, first: f64| {
                let by_quiet = at + period;
                timeout.map_or(by_quiet, |t| by_quiet.min(first + t))
            };
            let wait = match row {
                None => {
                    exec(
                        &self.db,
                        "INSERT OR REPLACE INTO control (flow, what, key, run_id, resource_id, at, first) VALUES (?1, 'debounce', ?2, ?3, ?4, ?5, ?5)",
                        params![flow, k, run, v.id, now],
                    )?;
                    due(now, now) - now
                }
                Some((r, id, at, first)) if r == run && id == v.id => {
                    let left = due(at, first) - now;
                    if left <= 0.0 {
                        exec(
                            &self.db,
                            "DELETE FROM control WHERE flow = ?1 AND what = 'debounce' AND run_id = ?2 AND resource_id = ?3",
                            params![flow, run, v.id],
                        )?;
                    }
                    left
                }
                Some((r, id, _, first)) => {
                    // this one is newer: the one waiting is left out when it wakes
                    exec(
                        &self.db,
                        "UPDATE control SET what = 'debounced', at = ?4 WHERE flow = ?1 AND what = 'debounce' AND run_id = ?2 AND resource_id = ?3",
                        params![flow, r, id, now],
                    )?;
                    exec(
                        &self.db,
                        "INSERT OR REPLACE INTO control (flow, what, key, run_id, resource_id, at, first) VALUES (?1, 'debounce', ?2, ?3, ?4, ?5, ?6)",
                        params![flow, k, run, v.id, now, first],
                    )?;
                    due(now, first) - now
                }
            };
            if wait > 0.0 {
                let shown = if k.is_empty() {
                    String::new()
                } else {
                    format!(" for {k}")
                };
                return Ok(Gate::Wait(
                    wait,
                    format!("debounce: waiting until nothing new comes{shown} for {period}s"),
                    "debounce",
                ));
            }
        }
        let count = |s: &Sched, what: &str, k: &str, since: f64| -> Res<Vec<f64>> {
            let mut stmt = s
                .db
                .prepare("SELECT at FROM control WHERE flow = ?1 AND what = ?2 AND key = ?3 AND at > ?4 ORDER BY at")
                .map_err(sq)?;
            let it = stmt
                .query_map(params![flow, what, k, since], |r| r.get(0))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)
        };
        let rate_key = match &fc.rate_limit {
            Some(r) => {
                let k = key_of(r.key.as_deref(), v);
                let period = r.period.secs_or_zero();
                if count(self, "rate", &k, now - period)?.len() >= r.limit {
                    return Ok(Gate::Skip(
                        format!(
                            "{} started this flow in the last {period}s, the most its rate limit lets",
                            r.limit
                        ),
                        "rate_limited",
                    ));
                }
                Some(k)
            }
            None => None,
        };
        let throttle_key = match &fc.throttle {
            Some(t) => {
                let k = key_of(t.key.as_deref(), v);
                let period = t.period.secs_or_zero();
                let starts = count(self, "throttle", &k, now - period)?;
                let room = t.limit + t.burst;
                if starts.len() >= room {
                    let at = starts[starts.len() - room];
                    return Ok(Gate::Wait(
                        (at + period - now).max(0.5),
                        format!(
                            "throttle: {} start this flow per {period}s; its turn comes",
                            t.limit
                        ),
                        "throttled",
                    ));
                }
                Some(k)
            }
            None => None,
        };
        let mark = |s: &Sched, what: &str, k: &str| {
            exec(
                &s.db,
                "INSERT OR REPLACE INTO control (flow, what, key, run_id, resource_id, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![flow, what, k, run, v.id, now],
            )
        };
        if let Some(k) = rate_key {
            mark(self, "rate", &k)?;
        }
        if let Some(k) = throttle_key {
            mark(self, "throttle", &k)?;
        }
        mark(self, "start", "")?;
        Ok(Gate::Go)
    }

    /// An event (ADR-079): the resources it names enter the live `event:<name>` runs, `flow.wait_event` steps waiting
    /// for it go on, `cancel_on` cancels what it names; kept in `bus` with what took it (in a transaction).
    fn event(&mut self, mut ev: Event, app: bool, now: f64) -> Res<()> {
        ev.at = now;
        let mut took: Vec<String> = Vec::new();
        let targets: Vec<String> = self
            .runs
            .values()
            .filter(|r| {
                r.phase == RunPhase::Running && r.feed.as_ref().is_some_and(|f| f.live && !f.done)
            })
            .filter(|r| matches!(&r.trigger, Trigger::Event(n) if *n == ev.name))
            .map(|r| r.id.0.clone())
            .collect();
        for t in targets {
            if !ev.resources.is_empty() {
                self.enter_ids(&t, &ev.resources, None, true, now)?;
                took.push(format!("run:{t}"));
            }
        }
        took.extend(self.wake_waits(&ev, now)?);
        took.extend(self.cancel_on(&ev, now)?);
        // the app's chatter (watch.*, media.* nothing listened for) isn't kept: only what was sent or taken
        if !app || !took.is_empty() {
            exec(
                &self.db,
                "INSERT INTO bus (at, name, resources, data, took) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    now,
                    ev.name,
                    to_json(&ev.resources),
                    to_json(&ev.data),
                    to_json(&took)
                ],
            )?;
        }
        Ok(())
    }

    /// `flow.wait_event` items waiting for `ev` go on with it in their checkpoint.
    fn wake_waits(&mut self, ev: &Event, now: f64) -> Res<Vec<String>> {
        let mut took = Vec::new();
        let waits: Vec<(String, String, crate::control::EventMatch)> = self
            .runs
            .values()
            .filter(|r| r.phase.is_active())
            .flat_map(|r| {
                r.plan
                    .nodes
                    .iter()
                    .filter(|n| n.spec().kind == crate::waits::WAIT_EVENT)
                    .filter_map(|n| {
                        crate::waits::wait_match(&n.params)
                            .ok()
                            .filter(|m| m.event == ev.name)
                            .map(|m| (r.id.0.clone(), n.id.clone(), m))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let event =
            json!({"name": ev.name, "resources": ev.resources, "data": ev.data, "at": ev.at});
        for (run, node, m) in waits {
            let rows: Vec<(i64, i64, Option<String>)> = {
                let mut stmt = self
                    .db
                    .prepare(&format!(
                        "SELECT id, resource_id, checkpoint FROM items WHERE {WAITING} AND state = 'retry' AND run_id = ?1 AND node = ?2"
                    ))
                    .map_err(sq)?;
                let it = stmt
                    .query_map(params![run, node], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .map_err(sq)?;
                it.collect::<Result<_, _>>().map_err(sq)?
            };
            for (id, resource, cp) in rows {
                if !m.matches(ev, resource) {
                    continue;
                }
                let mut cp: Value = cp
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                cp["event"] = event.clone();
                let n = exec(
                    &self.db,
                    "UPDATE items SET state = 'ready', next_at = NULL, checkpoint = ?2, updated = ?3 WHERE id = ?1 AND state = 'retry'",
                    params![id, to_json(&cp), now],
                )?;
                if n == 1 {
                    self.count(&run, &node, Some(ItemState::Retry), Some(ItemState::Ready));
                    self.busy = true;
                    took.push(format!("wait:{id}"));
                }
            }
        }
        Ok(took)
    }

    /// Unfinished steps of the resources `ev` names, in runs of flows that cancel on it, are cancelled (running ones
    /// stopped); with `match: any`, every unfinished step of those flows' runs.
    fn cancel_on(&mut self, ev: &Event, now: f64) -> Res<Vec<String>> {
        let mut took = Vec::new();
        let targets: Vec<(String, crate::control::EventMatch)> = self
            .runs
            .values()
            .filter(|r| r.phase.is_active())
            .flat_map(|r| {
                r.plan
                    .flow
                    .control
                    .cancel_on
                    .iter()
                    .filter(|c| c.event == ev.name)
                    .map(|c| (r.id.0.clone(), c.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        for (run, m) in targets {
            let resources: Vec<i64> = if m.on.as_deref() == Some("any") {
                let mut stmt = self
                    .db
                    .prepare(&format!("SELECT DISTINCT resource_id FROM items WHERE run_id = ?1 AND state IN {OPEN_SQL}"))
                    .map_err(sq)?;
                let it = stmt.query_map(params![run], |r| r.get(0)).map_err(sq)?;
                it.collect::<Result<_, _>>().map_err(sq)?
            } else {
                ev.resources.clone()
            };
            for resource in resources {
                if !m.matches(ev, resource) {
                    continue;
                }
                if self.cancel_resource(&run, resource, &ev.name, now)? > 0 {
                    took.push(format!("cancel:{run}:{resource}"));
                }
            }
        }
        Ok(took)
    }

    /// Cancels a resource's unfinished items in a run (running ones get their token); how many.
    fn cancel_resource(&mut self, run: &str, resource: i64, why: &str, now: f64) -> Res<i64> {
        let rows: Vec<(String, String, i64)> = {
            let mut stmt = self
                .db
                .prepare(&format!("SELECT node, state, COUNT(*) FROM items WHERE run_id = ?1 AND resource_id = ?2 AND state IN {OPEN_SQL} GROUP BY node, state"))
                .map_err(sq)?;
            let it = stmt
                .query_map(params![run, resource], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        exec(
            &self.db,
            &format!(
                "UPDATE items SET state = 'cancelled', next_at = NULL, lease = NULL, lease_until = NULL, checkpoint = NULL, \
                 error = ?3, updated = ?4 WHERE run_id = ?1 AND resource_id = ?2 AND state IN {OPEN_SQL}"
            ),
            params![run, resource, format!("cancelled by the event {why}"), now],
        )?;
        let mut n = 0;
        for (node, state, k) in rows {
            if let Some(st) = ItemState::parse(&state) {
                self.count_by(run, &node, Some(st), Some(ItemState::Cancelled), k);
                n += k;
            }
        }
        for x in self
            .running
            .values_mut()
            .filter(|x| x.run == run && x.resource == resource)
        {
            x.reason = Some(Reason::Cancel);
            x.signalled = Some(Instant::now());
            x.token.cancel();
            n += 1;
        }
        Ok(n)
    }

    /// Steps that ran feed the live `step.done:<kind>` runs of other flows (in a transaction).
    fn step_done(&mut self, done: Vec<(String, i64, String)>, now: f64) -> Res<()> {
        if done.is_empty() {
            return Ok(());
        }
        let targets: Vec<(String, String, String)> = self
            .runs
            .values()
            .filter(|r| {
                r.phase == RunPhase::Running && r.feed.as_ref().is_some_and(|f| f.live && !f.done)
            })
            .filter_map(|r| match &r.trigger {
                Trigger::StepDone(kind) => Some((r.id.0.clone(), r.flow.clone(), kind.clone())),
                _ => None,
            })
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        for (target, flow, kind) in targets {
            let ids: Vec<i64> = done
                .iter()
                .filter(|(k, _, from_run)| {
                    *k == kind && self.runs.get(from_run).is_none_or(|r| r.flow != flow)
                })
                .map(|(_, id, _)| *id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            self.enter_ids(&target, &ids, None, true, now)?;
        }
        Ok(())
    }

    /// A resource got a tag: it enters the live `tag.added` (any tag) and `tag.added:<tag>` runs (in a
    /// transaction). A run takes a resource once, so a flow that tags what it runs over doesn't loop.
    fn tag_added(&mut self, resource: i64, tag: &str, now: f64) -> Res<()> {
        let tag = crate::step::tag_norm(tag).unwrap_or_default();
        let targets: Vec<String> = self
            .runs
            .values()
            .filter(|r| {
                r.phase == RunPhase::Running && r.feed.as_ref().is_some_and(|f| f.live && !f.done)
            })
            .filter(|r| matches!(&r.trigger, Trigger::TagAdded(t) if t.is_empty() || *t == tag))
            .map(|r| r.id.0.clone())
            .collect();
        for target in targets {
            self.enter_ids(&target, &[resource], None, true, now)?;
        }
        Ok(())
    }

    // ---- feeds, timers, schedules ----

    /// Retries and blocked re-checks that came due go back to ready: each item's own (retries; a blocked item
    /// every `blocked_recheck_s`), and for a server that isn't answering, one item at a time (`recheck_down`).
    fn timers(&mut self, now: f64) -> Res<()> {
        self.recheck_down(now)?;
        if self.next_timer.is_none_or(|t| t > now) {
            return Ok(());
        }
        let due: Vec<(i64, String, String, String)> = {
            let mut stmt = self
                .db
                .prepare(&format!(
                    "SELECT id, run_id, node, state FROM items WHERE {WAITING} AND state IN ('retry', 'blocked') AND next_at <= ?1"
                ))
                .map_err(sq)?;
            let it = stmt
                .query_map(params![now], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        self.in_txn(|s| {
            for (id, run, node, state) in due {
                exec(
                    &s.db,
                    "UPDATE items SET state = 'ready', next_at = NULL, updated = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
                s.count(
                    &run,
                    &node,
                    ItemState::parse(&state),
                    Some(ItemState::Ready),
                );
            }
            Ok(())
        })?;
        self.next_timer = self
            .db
            .query_row(
                &format!("SELECT MIN(next_at) FROM items WHERE {WAITING} AND state IN ('retry', 'blocked')"),
                [],
                |r| r.get(0),
            )
            .map_err(sq)?;
        Ok(())
    }

    /// Blocked items back to ready: those waiting for `needs` (None: all), of one run or all.
    fn rearm(&mut self, needs: Option<&str>, run: Option<&str>, now: f64) -> Res<usize> {
        let runs = run.map(|r| vec![r.to_string()]);
        self.release(needs, runs.as_deref(), now)
    }

    /// Blocked items back to ready, at once (one transaction, one statement): those waiting for `needs` (None: any),
    /// of the runs in `runs` (None: every run).
    fn release(&mut self, needs: Option<&str>, runs: Option<&[String]>, now: f64) -> Res<usize> {
        let runs = runs.map(|r| to_json(&r));
        let these = format!(
            "{WAITING} AND state = 'blocked' AND (?1 IS NULL OR json_extract(failure, '$.needs') = ?1) \
             AND (?2 IS NULL OR run_id IN (SELECT value FROM json_each(?2)))"
        );
        self.in_txn(|s| {
            let groups: Vec<(String, String, i64)> = {
                let mut stmt = s
                    .db
                    .prepare(&format!(
                        "SELECT run_id, node, COUNT(*) FROM items WHERE {these} GROUP BY run_id, node"
                    ))
                    .map_err(sq)?;
                let it = stmt
                    .query_map(params![needs, runs], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .map_err(sq)?;
                it.collect::<Result<_, _>>().map_err(sq)?
            };
            let n = exec(
                &s.db,
                &format!(
                    "UPDATE items SET state = 'ready', next_at = NULL, updated = ?3 WHERE {these}"
                ),
                params![needs, runs, now],
            )?;
            for (run, node, k) in groups {
                s.count_by(
                    &run,
                    &node,
                    Some(ItemState::Blocked),
                    Some(ItemState::Ready),
                    k,
                );
            }
            if n > 0 {
                s.busy = true;
            }
            Ok(n)
        })
    }

    // ---- the blocked re-check of servers that aren't answering (ADR-029) ----

    /// The wait before a server's next re-check (`previous`: the one before; None: its first).
    fn down_wait(&self, previous: Option<f64>) -> f64 {
        down_wait(previous, self.sh.cfg.down_first_s, self.sh.cfg.down_max_s)
    }

    /// A server's wait, set and kept in flows.db's meta.
    fn down_set(&mut self, need: &str, wait_s: f64, next_at: f64, probe: Option<i64>) -> Res<()> {
        let d = Down {
            wait_s,
            next_at,
            probe,
        };
        db::meta_set(&self.db, &format!("{DOWN_KEY}{need}"), &to_json(&d))?;
        self.downs.insert(need.to_string(), d);
        Ok(())
    }

    /// A server forgotten: it answers, or nothing waits for it.
    fn down_drop(&mut self, need: &str) -> Res<()> {
        self.downs.remove(need);
        exec(
            &self.db,
            "DELETE FROM meta WHERE key = ?1",
            params![format!("{DOWN_KEY}{need}")],
        )
        .map(|_| ())
    }

    /// The runs whose items may start (not paused, not being cancelled).
    fn running_runs(&self) -> Vec<String> {
        self.runs
            .values()
            .filter(|r| r.phase == RunPhase::Running)
            .map(|r| r.id.0.clone())
            .collect()
    }

    /// Items blocked on `need`, in any run.
    fn blocked_on(&self, need: &str) -> Res<i64> {
        self.db
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM items WHERE {WAITING} AND state = 'blocked' \
                     AND json_extract(failure, '$.needs') = ?1"
                ),
                params![need],
                |r| r.get(0),
            )
            .map_err(sq)
    }

    /// The blocked re-check of each server that isn't answering (`<server>:down`): its items have none of their own
    /// (`RetryPolicy::next`); one at a time re-checks it. Its probe is looked at (out still, through, blocked on it
    /// again), and when its wait is over and none is out, the oldest of its items in a running run goes back to ready
    /// to try it. Paused and cancelled runs are left alone.
    fn recheck_down(&mut self, now: f64) -> Res<()> {
        if self.downs.is_empty() {
            return Ok(());
        }
        let can_start = self.stopping.is_none() && self.host.paused == Pause::None;
        let needs: Vec<String> = self.downs.keys().cloned().collect();
        for need in needs {
            self.look_at_probe(&need, now)?;
            let due = self
                .downs
                .get(&need)
                .is_some_and(|d| d.probe.is_none() && d.next_at <= now);
            if due && can_start {
                self.send_probe(&need, now)?;
            }
        }
        Ok(())
    }

    /// What became of a server's probe, and what follows: wait longer, let everything waiting for it go, or send
    /// another.
    fn look_at_probe(&mut self, need: &str, now: f64) -> Res<()> {
        let Some(d) = self.downs.get(need).cloned() else {
            return Ok(());
        };
        let Some(item) = d.probe else {
            return Ok(());
        };
        if self.running.contains_key(&item) {
            return Ok(());
        }
        let row: Option<(String, String, Option<String>)> = self
            .db
            .query_row(
                "SELECT run_id, state, json_extract(failure, '$.needs') FROM items WHERE id = ?1",
                params![item],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sq)?;
        let outcome = match row {
            None => Probe::Lost,
            Some((run, state, needs)) => {
                let going = self
                    .runs
                    .get(&run)
                    .is_some_and(|r| r.phase == RunPhase::Running);
                match ItemState::parse(&state) {
                    Some(ItemState::Running) => Probe::Out,
                    Some(ItemState::Ready) if going => Probe::Out,
                    Some(ItemState::Blocked) if needs.as_deref() == Some(need) => Probe::StillDown,
                    Some(
                        ItemState::Blocked
                        | ItemState::Retry
                        | ItemState::Failed
                        | ItemState::Done
                        | ItemState::Cached
                        | ItemState::Skipped,
                    ) => Probe::Through,
                    _ => Probe::Lost,
                }
            }
        };
        match outcome {
            Probe::Out => Ok(()),
            Probe::StillDown => {
                let wait = self.down_wait(Some(d.wait_s));
                self.down_set(need, wait, now + wait, None)?;
                log::info!(
                    "flows: {} still isn't answering: tried again in {wait:.0} s",
                    down_server(need)
                );
                Ok(())
            }
            Probe::Through => {
                let running = self.running_runs();
                let n = self.release(Some(need), Some(&running), now)?;
                // what paused runs have waits for them (left alone): they try it when they go on
                self.down_drop(need)?;
                log::info!(
                    "flows: {} answers again: {n} items waiting for it go on",
                    down_server(need)
                );
                Ok(())
            }
            Probe::Lost => self.down_set(need, d.wait_s, now, None),
        }
    }

    /// The oldest item of a running run blocked on `need` made ready, to try the server again; none: the wait starts
    /// over (paused runs' items wait for their run), or the server is forgotten (nothing waits for it).
    fn send_probe(&mut self, need: &str, now: f64) -> Res<()> {
        let Some(d) = self.downs.get(need).cloned() else {
            return Ok(());
        };
        let running = to_json(&self.running_runs());
        let found: Option<(i64, String, String)> = self
            .db
            .query_row(
                &format!(
                    "SELECT id, run_id, node FROM items WHERE {WAITING} AND state = 'blocked' \
                     AND json_extract(failure, '$.needs') = ?1 AND run_id IN (SELECT value FROM json_each(?2)) \
                     ORDER BY updated, id LIMIT 1"
                ),
                params![need, running],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sq)?;
        match found {
            Some((id, run, node)) => {
                let need = need.to_string();
                self.in_txn(|s| {
                    exec(
                        &s.db,
                        "UPDATE items SET state = 'ready', next_at = NULL, updated = ?2 WHERE id = ?1",
                        params![id, now],
                    )?;
                    s.count(
                        &run,
                        &node,
                        Some(ItemState::Blocked),
                        Some(ItemState::Ready),
                    );
                    s.down_set(&need, d.wait_s, d.next_at, Some(id))
                })?;
                self.busy = true;
                Ok(())
            }
            None if self.blocked_on(need)? == 0 => self.down_drop(need),
            None => self.down_set(need, d.wait_s, now + d.wait_s, None),
        }
    }

    /// A run going on again: what it has waiting for servers that aren't answering is tried at once when nothing
    /// else waits for them (its wait is kept otherwise).
    fn resume_downs(&mut self, run: &str, now: f64) -> Res<()> {
        let needs: Vec<Option<String>> = {
            let mut stmt = self
                .db
                .prepare(&format!(
                    "SELECT DISTINCT json_extract(failure, '$.needs') FROM items WHERE {WAITING} AND state = 'blocked' \
                     AND run_id = ?1"
                ))
                .map_err(sq)?;
            let it = stmt.query_map(params![run], |r| r.get(0)).map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        for need in needs.into_iter().flatten() {
            if is_down(&need) && !self.downs.contains_key(&need) {
                let first = self.down_wait(None);
                self.down_set(&need, first, now, None)?;
            }
        }
        Ok(())
    }

    fn schedules(&mut self, now: f64) -> Res<()> {
        let flows: Vec<(String, bool, String, When)> = {
            let flows = self.sh.flows.read().unwrap_or_else(PoisonError::into_inner);
            flows
                .values()
                .flat_map(|c| {
                    c.flow.triggers.iter().filter_map(|t| match t {
                        Trigger::Schedule(spec) => parse_schedule(spec)
                            .ok()
                            .filter(|w| c.flow.enabled || matches!(w, When::At { .. }))
                            .map(|w| (c.flow.id.clone(), c.flow.enabled, spec.clone(), w)),
                        _ => None,
                    })
                })
                .collect()
        };
        let host = self.sh.env.host.clone();
        let offset = |t: f64| host.utc_offset(t);
        for (flow, enabled, spec, when) in flows {
            // a time of day keeps its own mark, so that changing 08:00 to 09:00 at ten o'clock starts nothing
            let key = match when {
                When::Every(_) => format!("schedule:{flow}"),
                When::At { .. } => format!("schedule:{flow}:{spec}"),
            };
            let last = match self.schedule_last.get(&key) {
                Some(t) => *t,
                None => {
                    let stored = db::meta_get(&self.db, &key)?.and_then(|v| v.parse().ok());
                    let t = match stored {
                        Some(t) => t,
                        None => {
                            db::meta_set(&self.db, &key, &now.to_string())?;
                            now
                        }
                    };
                    self.schedule_last.insert(key.clone(), t);
                    t
                }
            };
            // one every so often waits for the one before it; a day's own run starts though yesterday's may still be
            // waiting for an answer
            let going = matches!(when, When::Every(_))
                && self
                    .runs
                    .values()
                    .any(|r| r.flow == flow && matches!(r.trigger, Trigger::Schedule(_)));
            if when.due(last, now, &offset) && !going {
                db::meta_set(&self.db, &key, &now.to_string())?;
                self.schedule_last.insert(key, now);
                if !enabled {
                    // a time that passed while the flow was off is passed: turning it on starts nothing
                    continue;
                }
                let whole = {
                    let flows = self.sh.flows.read().unwrap_or_else(PoisonError::into_inner);
                    flows.get(&flow).map(|c| c.flow.clone())
                };
                if whole.is_some_and(|f| !host.worth_starting(&f)) {
                    continue;
                }
                // `every 5m none`: once with no resource (ADR-113), as an S3 import or a queue poll wants
                let scope = if schedule_without_resource(&spec) {
                    Scope::None
                } else {
                    Scope::All
                };
                let trigger = Trigger::Schedule(spec);
                if let Err(p) = self.new_run(
                    &flow,
                    trigger,
                    Some(scope),
                    None,
                    priority::LIVE,
                    now,
                    &RunOptions::default(),
                ) {
                    log::warn!("flows: the schedule of '{flow}' couldn't start a run: {p:?}");
                }
            }
        }
        Ok(())
    }

    /// The most resources a run's feed keeps under way at once.
    fn feed_window(&self) -> i64 {
        self.sh.cfg.feed_window.max(1) as i64
    }

    fn feeds(&mut self, now: f64) -> Res<()> {
        let window = self.feed_window();
        let ids: Vec<String> = self
            .runs
            .values()
            .filter(|r| r.feed_room(window) > 0)
            .map(|r| r.id.0.clone())
            .collect();
        for run_id in ids {
            let Some(r) = self.runs.get(&run_id) else {
                continue;
            };
            let room = r.feed_room(window);
            let Some(f) = r.feed.as_ref() else { continue };
            // a feed that failed waits until next_poll; a live one also waits for its poll (or an event)
            let due = now >= f.next_poll || (f.live && self.poll_now);
            if room <= 0 || !due {
                continue;
            }
            let limit = (room as usize).min(self.sh.cfg.feed_page.max(1));
            let live = f.live;
            let page = match (&f.ids, &f.feed) {
                (Some(ids), _) => {
                    let start = f.cursor.as_ref().and_then(Value::as_u64).unwrap_or(0) as usize;
                    let end = (start + limit).min(ids.len());
                    Ok(Page {
                        ids: ids.get(start..end).map(<[i64]>::to_vec).unwrap_or_default(),
                        cursor: Some(Value::from(end as u64)),
                        done: end >= ids.len(),
                    })
                }
                (None, Some(feed)) => {
                    self.sh
                        .cfg
                        .resources
                        .page(feed, &r.plan.flow.takes, f.cursor.as_ref(), limit)
                }
                (None, None) => continue,
            };
            let page = match page {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("flows: run {run_id} can't read its resources: {e}");
                    if let Some(f) = self.runs.get_mut(&run_id).and_then(|r| r.feed.as_mut()) {
                        f.next_poll = now + self.sh.cfg.feed_poll_s;
                    }
                    continue;
                }
            };
            let views = match self.sh.cfg.resources.views(&page.ids) {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("flows: run {run_id} can't look at its resources: {e}");
                    if let Some(f) = self.runs.get_mut(&run_id).and_then(|r| r.feed.as_mut()) {
                        f.next_poll = now + self.sh.cfg.feed_poll_s;
                    }
                    continue;
                }
            };
            let by_id: HashMap<i64, ResourceView> = views.into_iter().map(|v| (v.id, v)).collect();
            let got = page.ids.len();
            let full = got >= limit;
            self.in_txn(|s| {
                for id in &page.ids {
                    if let Some(v) = by_id.get(id) {
                        s.enter(&run_id, v, None, live, now)?;
                    }
                }
                let Some(f) = s.runs.get_mut(&run_id).and_then(|r| r.feed.as_mut()) else {
                    return Ok(());
                };
                let was = (f.cursor.clone(), f.done);
                if page.cursor.is_some() {
                    f.cursor = page.cursor.clone();
                }
                if page.done && !f.live {
                    f.done = true;
                }
                f.next_poll = if f.live && !full {
                    now + s.sh.cfg.feed_poll_s
                } else {
                    now
                };
                // a poll that brought nothing writes nothing: every live run polls every few seconds, all day
                if was == (f.cursor.clone(), f.done) {
                    return Ok(());
                }
                let stored = to_json(&f.stored());
                exec(
                    &s.db,
                    "UPDATE runs SET cursor = ?2, updated = ?3 WHERE id = ?1",
                    params![run_id, stored, now],
                )?;
                Ok(())
            })?;
            if full && !page.done {
                self.busy = true;
            }
        }
        Ok(())
    }

    // ---- starting items ----

    fn cap(&self, lane: &str) -> usize {
        let lanes = &self.sh.cfg.lanes;
        match lane {
            "gpu" if self.host.transcribing && !self.sh.cfg.gpu_with_whisper => 0,
            "gpu" => lanes.gpu,
            "cpu" => {
                let n = lanes.cpu.unwrap_or(self.cores);
                self.host.cpu.map_or(n, |h| n.min(h.max(1)))
            }
            "io" => lanes.io,
            l => l
                .strip_prefix("remote:")
                .map(|name| {
                    lanes
                        .remote
                        .get(name)
                        .copied()
                        // a pool of machines keeps its own count of what runs at once (fusion-scale), and so does
                        // work spread over the owner's machines (fusion-sandbox's spread)
                        .unwrap_or(if name.starts_with("pool:") || name == "spread" {
                            lanes.io.max(lanes.remote_default)
                        } else {
                            lanes.remote_default
                        })
                })
                .unwrap_or(1),
        }
    }

    fn claim(&mut self, now: f64) -> Res<()> {
        if self.stopping.is_some() || self.host.paused != Pause::None {
            return Ok(());
        }
        if self.claim_wait_until.is_some_and(|t| Instant::now() < t) {
            return Ok(());
        }
        self.claim_wait_until = None;
        let mut order: Vec<(i64, f64, String)> = self
            .runs
            .values()
            .filter(|r| r.phase == RunPhase::Running)
            .filter(|r| self.host.own != Some(0) || !r.own())
            .map(|r| (-r.priority, r.created, r.id.0.clone()))
            .collect();
        if order.is_empty() {
            return Ok(());
        }
        order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        // at most `max_parallel_runs` runs start steps: those working now, then the first in order with steps ready
        let (admitted, _) = self.admitted(&order);
        order.retain(|(_, _, id)| admitted.contains(id));
        let lanes: BTreeSet<String> = order
            .iter()
            .filter_map(|(_, _, id)| self.runs.get(id))
            .flat_map(|r| r.plan.nodes.iter().map(|n| n.lane.clone()))
            .collect();
        // every run's work first, then what can wait
        for (lane, late) in lanes
            .iter()
            .flat_map(|l| (0..=crate::step::LAST).map(move |w| (l, w)))
        {
            for round in 0..8 {
                let mut any = false;
                for (_, _, run_id) in &order {
                    let used = self.lanes.get(lane).copied().unwrap_or(0);
                    let mut free = self.cap(lane).saturating_sub(used);
                    if free == 0 {
                        break;
                    }
                    let Some(r) = self.runs.get(run_id) else {
                        continue;
                    };
                    if let Some(own) = self.host.own.filter(|_| lane == "cpu" && r.own()) {
                        free = free.min(own.saturating_sub(used));
                    }
                    if r.phase != RunPhase::Running {
                        continue;
                    }
                    let room = r
                        .max_running
                        .map_or(usize::MAX, |m| m.saturating_sub(r.running));
                    let n = free.min(room);
                    if n == 0 {
                        continue;
                    }
                    let (cands, views) = self.pick(lane, run_id, n, late)?;
                    if cands.is_empty() {
                        continue;
                    }
                    any = true;
                    self.start_items(run_id, lane, cands, views, now)?;
                    if std::mem::take(&mut self.memory_wait) {
                        // the memory budget is full: look again in a second, not in a loop
                        self.claim_wait_until = Some(Instant::now() + Duration::from_secs(1));
                        return Ok(());
                    }
                }
                if !any {
                    break;
                }
                if round == 7 {
                    self.busy = true;
                }
            }
        }
        Ok(())
    }

    /// Of running runs in `order`, those that may start steps under `max_parallel_runs`, and those with steps ready
    /// that wait for a place: a run working now keeps its place, a sub-flow's run takes none, and the places left
    /// go to the first in order with steps ready.
    fn admitted(&self, order: &[(i64, f64, String)]) -> (BTreeSet<String>, Vec<String>) {
        let cap = self.limits().max_parallel_runs;
        let all = || order.iter().map(|(_, _, id)| id.clone());
        if cap == 0 {
            return (all().collect(), Vec::new());
        }
        let working = order
            .iter()
            .filter_map(|(_, _, id)| self.runs.get(id))
            .filter(|r| !r.nested && r.running > 0)
            .count();
        let mut places = cap.saturating_sub(working);
        let (mut admitted, mut waiting) = (BTreeSet::new(), Vec::new());
        for id in all() {
            let Some(r) = self.runs.get(&id) else {
                continue;
            };
            if r.nested || r.running > 0 {
                admitted.insert(id);
            } else if r.counts.in_state(ItemState::Ready) > 0 {
                if places > 0 {
                    places -= 1;
                    admitted.insert(id);
                } else {
                    waiting.push(id);
                }
            }
        }
        (admitted, waiting)
    }

    /// The items one resource has in a run (its steps so far, shards included).
    fn steps_of(&self, run: &str, resource: i64) -> Res<i64> {
        self.db
            .query_row(
                "SELECT COUNT(*) FROM items WHERE run_id = ?1 AND resource_id = ?2",
                params![run, resource],
                |r| r.get(0),
            )
            .map_err(sq)
    }

    /// What the engine is doing, for [`crate::Runner::view`].
    fn publish_view(&self) {
        let mut order: Vec<(i64, f64, String)> = self
            .runs
            .values()
            .filter(|r| r.phase == RunPhase::Running)
            .map(|r| (-r.priority, r.created, r.id.0.clone()))
            .collect();
        order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let (_, runs_waiting) = self.admitted(&order);
        // each lane once, however many steps the runs have in it
        let names: BTreeSet<&str> = self
            .runs
            .values()
            .flat_map(|r| r.plan.nodes.iter().map(|n| n.lane.as_str()))
            .chain(self.lanes.keys().map(String::as_str))
            .collect();
        let lanes: BTreeMap<String, [usize; 2]> = names
            .into_iter()
            .map(|lane| {
                let used = self.lanes.get(lane).copied().unwrap_or(0);
                (lane.to_string(), [used, self.cap(lane)])
            })
            .collect();
        let view = crate::runner::EngineView {
            runs_active: self.runs.values().filter(|r| r.phase.is_active()).count(),
            runs_working: self.runs.values().filter(|r| r.running > 0).count(),
            runs_waiting,
            steps_running: self.running.len(),
            steps_ready: self
                .runs
                .values()
                .filter(|r| r.phase.is_active())
                .map(|r| r.counts.in_state(ItemState::Ready))
                .sum(),
            lanes,
            paused: match self.host.paused {
                Pause::None => None,
                Pause::Now => Some("now".into()),
                Pause::Finish => Some("finish".into()),
            },
            transcribing: self.host.transcribing,
        };
        *self.sh.view.lock().unwrap_or_else(PoisonError::into_inner) = view;
    }

    /// Ready items of a run's lane by id: those of steps that wait this long (`late`; 0: that don't).
    fn candidates(&self, lane: &str, run: &str, n: usize, late: u8) -> Res<Vec<Candidate>> {
        // the nodes whose work can wait
        let waiting: Vec<&str> = self.runs.get(run).map_or_else(Vec::new, |r| {
            r.plan
                .nodes
                .iter()
                .filter(|x| x.spec().waits > 0 && (late == 0 || x.spec().waits == late))
                .map(|x| x.id.as_str())
                .collect()
        });
        if waiting.is_empty() {
            return if late > 0 {
                Ok(Vec::new())
            } else {
                self.ready_items(lane, run, n, "", "[]")
            };
        }
        let which = if late > 0 { "IN" } else { "NOT IN" };
        self.ready_items(
            lane,
            run,
            n,
            &format!("AND node {which} (SELECT value FROM json_each(?4))"),
            &Value::from(waiting).to_string(),
        )
    }

    /// Ready items by id: those `which` picks out, with `late` (node ids as JSON) as its `?4`.
    fn ready_items(
        &self,
        lane: &str,
        run: &str,
        n: usize,
        which: &str,
        late: &str,
    ) -> Res<Vec<Candidate>> {
        let mut stmt = self
            .db
            .prepare(
                &format!("SELECT id, resource_id, node, shard, parent_item, attempt, crashes, inputs, checkpoint, replay FROM items \
                 WHERE {WAITING} AND state = 'ready' AND class = ?1 AND run_id = ?2 AND ?4 = ?4 {which} ORDER BY id LIMIT ?3"),
            )
            .map_err(sq)?;
        let it = stmt
            .query_map(params![lane, run, n as i64, late], |r| {
                Ok(Candidate {
                    id: r.get(0)?,
                    resource: r.get(1)?,
                    node: r.get(2)?,
                    shard: r.get(3)?,
                    // a shard's whole item; a resource found inside another keeps its finder in
                    // parent_item too, but it's a whole item of its own (no shard key)
                    parent: r
                        .get::<_, Option<i64>>(4)?
                        .filter(|_| !r.get::<_, String>(3).unwrap_or_default().is_empty()),
                    attempt: r.get::<_, i64>(5)?.max(0) as u32,
                    crashes: r.get::<_, i64>(6)?.max(0) as u32,
                    inputs: parse_values(r.get(7)?),
                    checkpoint: r
                        .get::<_, Option<String>>(8)?
                        .and_then(|s| serde_json::from_str(&s).ok()),
                    replay: r.get::<_, i64>(9)? != 0,
                })
            })
            .map_err(sq)?;
        it.collect::<Result<_, _>>().map_err(sq)
    }

    /// The resources' views for `cands`; None (and claims wait a second) when they can't be looked at.
    fn views_of(&mut self, cands: &[Candidate]) -> Option<HashMap<i64, ResourceView>> {
        let ids: Vec<i64> = cands
            .iter()
            .map(|c| c.resource)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        match self.sh.cfg.resources.views(&ids) {
            Ok(v) => Some(v.into_iter().map(|v| (v.id, v)).collect()),
            Err(e) => {
                log::warn!("flows: can't look at resources to start items: {e}");
                self.claim_wait_until = Some(Instant::now() + Duration::from_secs(1));
                None
            }
        }
    }

    /// Up to `n` ready items of a run's lane to start, in order: by id; a flow with priority rules puts the
    /// resources they favour first, and one with concurrency limits leaves out items whose key is full and takes
    /// the keys in turn, so a busy key can't hold every place (ADR-079).
    fn pick(
        &mut self,
        lane: &str,
        run: &str,
        n: usize,
        late: u8,
    ) -> Res<(Vec<Candidate>, Option<Views>)> {
        let Some(plan) = self.runs.get(run).map(|r| r.plan.clone()) else {
            return Ok((Vec::new(), None));
        };
        let fc = &plan.flow.control;
        if fc.concurrency.is_empty() && fc.priority.is_none() {
            return Ok((self.candidates(lane, run, n, late)?, None));
        }
        let cands = self.candidates(lane, run, n.saturating_add(PICK_WINDOW), late)?;
        if cands.is_empty() {
            return Ok((cands, None));
        }
        let Some(views) = self.views_of(&cands) else {
            return Ok((Vec::new(), None));
        };
        let prio = |c: &Candidate| {
            fc.priority
                .as_ref()
                .zip(views.get(&c.resource))
                .map_or(0, |(p, v)| p.of(v))
        };
        let mut order: Vec<(i64, Candidate)> = cands.into_iter().map(|c| (prio(&c), c)).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
        // the first keyed limit's keys take turns
        let turn_key = fc.concurrency.iter().find_map(|c| c.key.clone());
        let order: Vec<Candidate> = match turn_key {
            None => order.into_iter().map(|(_, c)| c).collect(),
            Some(k) => {
                let mut groups: Vec<(String, std::collections::VecDeque<Candidate>)> = Vec::new();
                for (_, c) in order {
                    let g = views
                        .get(&c.resource)
                        .map(|v| key_of(Some(&k), v))
                        .unwrap_or_default();
                    match groups.iter_mut().find(|(x, _)| *x == g) {
                        Some((_, q)) => q.push_back(c),
                        None => groups.push((g, std::collections::VecDeque::from([c]))),
                    }
                }
                let mut out = Vec::new();
                while groups.iter().any(|(_, q)| !q.is_empty()) {
                    for (_, q) in &mut groups {
                        if let Some(c) = q.pop_front() {
                            out.push(c);
                        }
                    }
                }
                out
            }
        };
        let mut taken: BTreeMap<String, usize> = BTreeMap::new();
        let mut out = Vec::new();
        for c in order {
            if out.len() >= n {
                break;
            }
            let Some(v) = views.get(&c.resource) else {
                out.push(c);
                continue;
            };
            let slots = fc.slots(&plan.flow.id, v);
            let full = slots.iter().any(|(k, limit)| {
                self.slots.get(k).copied().unwrap_or(0) + taken.get(k).copied().unwrap_or(0)
                    >= *limit
            });
            if full {
                continue;
            }
            for (k, _) in slots {
                *taken.entry(k).or_insert(0) += 1;
            }
            out.push(c);
        }
        Ok((out, Some(views)))
    }

    fn start_items(
        &mut self,
        run: &str,
        lane: &str,
        cands: Vec<Candidate>,
        views: Option<Views>,
        now: f64,
    ) -> Res<()> {
        let views = match views {
            Some(v) => v,
            None => match self.views_of(&cands) {
                Some(v) => v,
                None => return Ok(()),
            },
        };
        let mut ready: HashMap<String, Readiness> = HashMap::new();
        let spawns = self.in_txn(|s| {
            let mut spawns = Vec::new();
            for c in cands {
                if let Some(sp) = s.start_one(run, lane, c, &views, &mut ready, now)? {
                    spawns.push(sp);
                }
            }
            Ok(spawns)
        })?;
        for sp in spawns {
            self.spawn(sp);
        }
        Ok(())
    }

    /// Starts one item, or settles it without running: skipped, blocked, a memo hit, split in shards
    /// (in a transaction).
    fn start_one(
        &mut self,
        run_id: &str,
        lane: &str,
        c: Candidate,
        views: &HashMap<i64, ResourceView>,
        ready: &mut HashMap<String, Readiness>,
        now: f64,
    ) -> Res<Option<Spawn>> {
        let Some(run) = self.runs.get(run_id) else {
            return Ok(None);
        };
        let plan = run.plan.clone();
        let token = run.token.child_token();
        let pausing = run.pausing.clone();
        let over_budget = run
            .budget
            .as_ref()
            .and_then(|b| b.max_cost)
            .is_some_and(|max| run.spent >= max);
        let fail = |c: &Candidate, attempt_after: u32| Fail {
            item: c.id,
            run: run_id.to_string(),
            node: c.node.clone(),
            resource: c.resource,
            parent: c.parent,
            from: ItemState::Ready,
            attempt_before: c.attempt,
            attempt_after,
            crashes: c.crashes,
            reason: None,
            work_dir: None,
        };
        let Some(node) = plan.node(&c.node) else {
            self.fail(
                fail(&c, c.attempt),
                StepError::permanent(format!("the flow has no node `{}` now", c.node)),
                now,
            )?;
            return Ok(None);
        };
        let Some(view) = views.get(&c.resource) else {
            self.fail(
                fail(&c, c.attempt),
                StepError::permanent("the resource is no longer in the catalogue")
                    .with_kind("gone"),
                now,
            )?;
            return Ok(None);
        };
        // the engine's most steps for one resource in a run: a flow that fans out without end stops here
        let max_steps = self.limits().max_steps;
        if max_steps > 0 {
            let taken = self.steps_of(run_id, c.resource)?;
            if taken > max_steps as i64 {
                self.fail(fail(&c, c.attempt), too_many_steps(taken, max_steps), now)?;
                return Ok(None);
            }
        }
        // flow control (ADR-079): a resource starting the flow may wait its turn, or be left out
        if c.parent.is_none()
            && c.shard.is_empty()
            && node.entry
            && !c.replay
            && plan.flow.control.gates_start()
        {
            match self.gate_start(run_id, &plan, view, now)? {
                Gate::Go => {}
                Gate::Wait(secs, why, kind) => {
                    let e = StepError::pending(secs.ceil().max(1.0) as u64, why).with_kind(kind);
                    self.fail(fail(&c, c.attempt), e, now)?;
                    return Ok(None);
                }
                Gate::Skip(why, kind) => {
                    self.skip_item(run_id, &c, view, Some(format!("{kind}: {why}")), now)?;
                    return Ok(None);
                }
            }
        }
        let spec = node.spec();
        if let Some(why) = self.sh.host.off(&spec.kind) {
            self.skip_item(run_id, &c, view, Some(why), now)?;
            return Ok(None);
        }
        let readiness = ready
            .entry(spec.kind.clone())
            .or_insert_with(|| node.step.ready(&self.sh.env))
            .clone();
        if let Readiness::Blocked(needs) = readiness {
            let e = StepError::blocked(needs.clone(), format!("it needs {needs}"));
            self.fail(fail(&c, c.attempt), e, now)?;
            return Ok(None);
        }
        if over_budget && spec.class == crate::step::Class::Remote {
            self.fail(
                fail(&c, c.attempt),
                StepError::blocked("budget", "the run's budget is spent"),
                now,
            )?;
            return Ok(None);
        }
        let mut inputs = c.inputs.clone();
        let resource_json = serde_json::to_value(view).unwrap_or(Value::Null);
        for i in node.inputs.iter().filter(|i| i.bound) {
            inputs.insert(i.port.name.clone(), resource_json.clone());
        }
        let whole = c.parent.is_none();
        let first_skip = whole && !node.entry && !node.takes(view, Some(&inputs));
        let known = whole
            && spec
                .source_first
                .as_ref()
                .and_then(|k| view.facts.get(k))
                .is_some_and(|f| f.source.better_than(FactSource::Model));
        if first_skip || known {
            exec(
                &self.db,
                "UPDATE items SET state = 'skipped', updated = ?2 WHERE id = ?1",
                params![c.id, now],
            )?;
            self.count(
                run_id,
                &c.node,
                Some(ItemState::Ready),
                Some(ItemState::Skipped),
            );
            let v = view.clone();
            self.propagate(run_id, c.resource, Some(&v), now)?;
            return Ok(None);
        }
        // a shadow's run (ADR-079 part 3) sends nothing out and keeps no dataset: those steps are skipped
        if matches!(spec.role, Role::Output | Role::Dataset | Role::Source)
            && self.is_shadow(run_id)
        {
            let v = view.clone();
            self.skip_item(
                run_id,
                &c,
                &v,
                Some("a shadow run sends nothing out and keeps no dataset".into()),
                now,
            )?;
            return Ok(None);
        }
        let keyed = node.memo_key(view, &c.inputs, &c.shard, &self.sh.env);
        let (memo, digests) = match keyed {
            Some((k, d)) => (Some(k), serde_json::to_value(d).unwrap_or(Value::Null)),
            None => (None, Value::Null),
        };
        let lease_until = now + self.sh.cfg.lease_s;
        if let Some(k) = memo.as_ref().filter(|_| !c.replay) {
            match self.sh.cfg.store.lookup(k) {
                Ok(Some(values)) => {
                    exec(
                        &self.db,
                        "UPDATE items SET state = 'running', lease = ?2, lease_until = ?3, memo = ?4, queued = updated, updated = ?5, started = ?5 WHERE id = ?1",
                        params![c.id, self.lease, lease_until, k.0, now],
                    )?;
                    self.span(c.id, &spec.kind, c.attempt, "cached", true, None, None, now)?;
                    let shadow = self.is_shadow(run_id);
                    if let Some(sc) = &node.score
                        && let Some(x) = values.get(&sc.from).and_then(score_value)
                    {
                        self.keep_score(
                            run_id, c.resource, &c.node, &sc.name, x, "node", None, now,
                        )?;
                    }
                    self.count(
                        run_id,
                        &c.node,
                        Some(ItemState::Ready),
                        Some(ItemState::Running),
                    );
                    let commit = Commit {
                        resource: c.resource,
                        run: RunId(run_id.to_string()),
                        item: c.id,
                        node: c.node.clone(),
                        step: spec.kind.clone(),
                        version: spec.version,
                        shard: c.shard.clone(),
                        memo: Some(k.clone()),
                        what: Committed::Cached,
                    };
                    self.push_pending(Pending {
                        item: c.id,
                        run: run_id.to_string(),
                        node: c.node.clone(),
                        step: spec.kind.clone(),
                        resource: c.resource,
                        parent: c.parent,
                        from: ItemState::Running,
                        state: ItemState::Cached,
                        values,
                        memo: memo.clone(),
                        // a shadow's run writes nothing to the catalogue (ADR-079 part 3)
                        commit: (!shadow).then_some(commit),
                        ran: false,
                        work_dir: None,
                        attempt: c.attempt,
                        crashes: c.crashes,
                        landed: None,
                    });
                    return Ok(None);
                }
                Ok(None) => {}
                Err(e) => log::warn!("flows: memo lookup failed (running it instead): {e}"),
            }
        }
        if whole && c.shard.is_empty() {
            match self.shards_of(node, view, &inputs, &c, run_id) {
                Err(e) => {
                    self.fail(fail(&c, c.attempt + 1), e, now)?;
                    return Ok(None);
                }
                Ok(Some(shards)) if shards.is_empty() => {
                    exec(
                        &self.db,
                        "UPDATE items SET state = 'skipped', updated = ?2 WHERE id = ?1",
                        params![c.id, now],
                    )?;
                    self.count(
                        run_id,
                        &c.node,
                        Some(ItemState::Ready),
                        Some(ItemState::Skipped),
                    );
                    let v = view.clone();
                    self.propagate(run_id, c.resource, Some(&v), now)?;
                    return Ok(None);
                }
                Ok(Some(shards)) => {
                    if max_steps > 0 {
                        let after = self.steps_of(run_id, c.resource)? + shards.len() as i64;
                        if after > max_steps as i64 {
                            self.fail(fail(&c, c.attempt), too_many_steps(after, max_steps), now)?;
                            return Ok(None);
                        }
                    }
                    for (shard, shard_inputs) in shards {
                        let n = exec(
                            &self.db,
                            "INSERT OR IGNORE INTO items (run_id, resource_id, node, shard, parent_item, state, class, inputs, created, updated, replay) \
                             VALUES (?1, ?2, ?3, ?4, ?5, 'ready', ?6, ?7, ?8, ?8, ?9)",
                            params![
                                run_id,
                                c.resource,
                                c.node,
                                shard.key,
                                c.id,
                                lane,
                                to_json(&shard_inputs),
                                now,
                                c.replay
                            ],
                        )?;
                        if n == 1 {
                            self.count(run_id, &c.node, None, Some(ItemState::Ready));
                        }
                    }
                    exec(
                        &self.db,
                        "UPDATE items SET state = 'sharded', memo = ?2, updated = ?3 WHERE id = ?1",
                        params![c.id, memo.as_ref().map(|m| m.0.clone()), now],
                    )?;
                    self.count(
                        run_id,
                        &c.node,
                        Some(ItemState::Ready),
                        Some(ItemState::Sharded),
                    );
                    self.busy = true;
                    return Ok(None);
                }
                Ok(None) => {}
            }
        }
        // its lane's server isn't answering: only that server's probe tries it; this one waits with the rest (no
        // try counted)
        if let Some(server) = lane.strip_prefix("remote:") {
            let need = format!("{server}:down");
            if self.downs.get(&need).is_some_and(|d| d.probe != Some(c.id)) {
                let e = StepError::blocked(
                    need,
                    format!(
                        "{server} isn't answering. These items wait and go on by themselves once it answers."
                    ),
                )
                .with_kind("down");
                self.fail(fail(&c, c.attempt), e, now)?;
                return Ok(None);
            }
        }
        // room in the app's memory budget for what it holds while it runs (ADR-053): none now, it stays ready
        // and is tried again; never under this limit, it fails with what to do
        let memory = match (
            node.step.memory_mb(&node.params),
            self.sh.cfg.memory.as_ref(),
        ) {
            (Some(mb), Some(gate)) => {
                let what = format!("the flow step {} ({})", c.node, spec.kind);
                match gate.admit(&what, mb) {
                    crate::runner::Room::Held(h) => Some(h),
                    crate::runner::Room::Wait(why) => {
                        log::debug!("flows: {why}");
                        self.memory_wait = true;
                        return Ok(None);
                    }
                    crate::runner::Room::Never(why) => {
                        self.fail(
                            fail(&c, c.attempt + 1),
                            StepError::permanent(why).with_kind("memory"),
                            now,
                        )?;
                        return Ok(None);
                    }
                }
            }
            _ => None,
        };
        let n = exec(
            &self.db,
            "UPDATE items SET state = 'running', lease = ?2, lease_until = ?3, attempt = attempt + 1, memo = ?4, queued = updated, updated = ?5, started = ?5 \
             WHERE id = ?1 AND state = 'ready'",
            params![
                c.id,
                self.lease,
                lease_until,
                memo.as_ref().map(|m| m.0.clone()),
                now
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.count(
            run_id,
            &c.node,
            Some(ItemState::Ready),
            Some(ItemState::Running),
        );
        Ok(Some(Spawn {
            item: c.id,
            run: run_id.to_string(),
            node: c.node,
            lane: lane.to_string(),
            plan,
            view: view.clone(),
            inputs,
            shard: c.shard,
            parent: c.parent,
            attempt: c.attempt + 1,
            crashes: c.crashes,
            checkpoint: c.checkpoint,
            token,
            pausing,
            memo,
            digests,
            memory,
        }))
    }

    /// A whole item's shards with their inputs; None: it runs whole. A step mapping over an array input
    /// gets shards of `MAP_CHUNK` elements; otherwise the step's own `shards`.
    fn shards_of(
        &self,
        node: &PlanNode,
        view: &ResourceView,
        inputs: &Values,
        c: &Candidate,
        run: &str,
    ) -> Result<Option<Vec<(Shard, Values)>>, StepError> {
        let spec = node.spec();
        // for each (ADR-061): one shard per element, given the element itself
        if let Some(port) = &node.each
            && let Some(Value::Array(xs)) = c.inputs.get(port)
        {
            let width = (xs.len().saturating_sub(1)).to_string().len().max(6);
            let out = xs
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    let mut ins = c.inputs.clone();
                    ins.insert(port.clone(), x.clone());
                    (Shard::range("e", i as u64, i as u64, width), ins)
                })
                .collect();
            return Ok(Some(out));
        }
        if let Some(port) = &spec.map_over {
            let mapped_edge_fed = node.inputs.iter().any(|i| i.port.name == *port && !i.bound);
            if let (true, Some(Value::Array(xs))) = (mapped_edge_fed, c.inputs.get(port)) {
                if xs.len() <= MAP_CHUNK {
                    return Ok(None);
                }
                let width = (xs.len().saturating_sub(1)).to_string().len().max(6);
                let mut out = Vec::new();
                for (i, chunk) in xs.chunks(MAP_CHUNK).enumerate() {
                    let start = i * MAP_CHUNK;
                    let mut ins = c.inputs.clone();
                    ins.insert(port.clone(), Value::Array(chunk.to_vec()));
                    out.push((
                        Shard::range("i", start as u64, (start + chunk.len() - 1) as u64, width),
                        ins,
                    ));
                }
                return Ok(Some(out));
            }
        }
        let shard = Shard::whole();
        let run_id = RunId(run.to_string());
        let noop = |_: f64| {};
        let ctx = StepCtx {
            resource: view,
            params: &node.params,
            shard: &shard,
            run: &run_id,
            node: &node.id,
            item: c.id,
            attempt: c.attempt + 1,
            cancel: CancellationToken::new(),
            work_dir: self.sh.cfg.work_root.join(run).join(c.id.to_string()),
            env: &self.sh.env,
            progress: &noop,
            checkpoint: &NoCheckpoint,
        };
        let shards = node.step.shards(&ctx, inputs)?;
        if shards.len() == 1 && shards[0].is_whole() {
            return Ok(None);
        }
        Ok(Some(
            shards.into_iter().map(|s| (s, c.inputs.clone())).collect(),
        ))
    }

    fn spawn(&mut self, sp: Spawn) {
        let Some(node) = sp.plan.node(&sp.node) else {
            return;
        };
        let step = node.step.clone();
        let params = node.params.clone();
        let spec = node.spec();
        let (kind, version) = (spec.kind.clone(), spec.version);
        let work_dir = self
            .sh
            .cfg
            .work_root
            .join(&sp.run)
            .join(sp.item.to_string());
        let cp = ItemCheckpoint {
            item: sp.item,
            initial: sp.checkpoint,
            tx: self.tx.clone(),
            run_pausing: sp.pausing,
            host_pausing: self.host_pausing.clone(),
            stopping: self.stop_flag.clone(),
        };
        let env = self.sh.env.clone();
        let progress = self.progress.clone();
        let token = sp.token.clone();
        let resource = sp.view.id;
        let (item, run_id, node_id, view, inputs, shard) = (
            sp.item,
            RunId(sp.run.clone()),
            sp.node.clone(),
            sp.view,
            sp.inputs,
            Shard::new(sp.shard.clone()),
        );
        let attempt = sp.attempt;
        let dir = work_dir.clone();
        let memory = sp.memory;
        let slots: Vec<String> = sp
            .plan
            .flow
            .control
            .slots(&sp.plan.flow.id, &view)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for k in &slots {
            *self.slots.entry(k.clone()).or_insert(0) += 1;
        }
        let inner = self.handle.spawn(async move {
            // its room in the memory budget, given back when the step ends
            let _memory = memory;
            let report = move |p: f64| {
                if p.is_finite() {
                    progress
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(item, p.clamp(0.0, 1.0));
                }
            };
            let ctx = StepCtx {
                resource: &view,
                params: &params,
                shard: &shard,
                run: &run_id,
                node: &node_id,
                item,
                attempt,
                cancel: token,
                work_dir: dir,
                env: &env,
                progress: &report,
                checkpoint: &cp,
            };
            step.run(ctx, inputs).await
        });
        let abort = inner.abort_handle();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let result = match inner.await {
                Ok(r) => r,
                Err(e) if e.is_panic() => Err(StepError::crash(format!(
                    "the step panicked: {}",
                    panic_text(e)
                ))
                .with_kind("panic")),
                Err(_) => Err(StepError::cancelled()),
            };
            let _ = tx.send(Msg::Done {
                item,
                result: Box::new(result),
            });
        });
        *self.lanes.entry(sp.lane.clone()).or_insert(0) += 1;
        if let Some(r) = self.runs.get_mut(&sp.run) {
            r.running += 1;
        }
        self.running.insert(
            sp.item,
            Running {
                run: sp.run,
                lane: sp.lane,
                node: sp.node,
                step: kind,
                version,
                resource,
                shard: sp.shard,
                parent: sp.parent,
                token: sp.token,
                reason: None,
                signalled: None,
                abort,
                memo: sp.memo,
                digests: sp.digests,
                attempt: sp.attempt,
                crashes: sp.crashes,
                work_dir,
                slots,
            },
        );
    }

    /// Cancels, pauses now and stops: tokens fired, and steps that don't stop aborted after the grace.
    fn signals(&mut self) {
        let grace = Duration::from_secs_f64(self.sh.cfg.cancel_grace_s.max(0.0));
        if self.host.paused == Pause::Now {
            for r in self.running.values_mut().filter(|r| r.reason.is_none()) {
                r.reason = Some(Reason::PauseNow);
                r.signalled = Some(Instant::now());
                r.token.cancel();
            }
        }
        // a paused run: a step that saves its place stops there; one that hasn't by now is stopped, and runs again
        // after Resume
        let patience = Duration::from_secs_f64(self.sh.cfg.pause_patience_s.max(0.0));
        for r in self.running.values_mut().filter(|r| r.reason.is_none()) {
            if self
                .runs
                .get(&r.run)
                .and_then(|x| x.paused_at.or(self.host.own_held.filter(|_| x.own())))
                .is_some_and(|t| t.elapsed() >= patience)
            {
                r.reason = Some(Reason::PauseNow);
                r.signalled = Some(Instant::now());
                r.token.cancel();
            }
        }
        if let Some(s) = self.stopping.as_mut()
            && s.signalled_at.is_none()
            && Instant::now() >= s.deadline
        {
            s.signalled_at = Some(Instant::now());
            for r in self.running.values_mut() {
                if r.reason.is_none() {
                    r.reason = Some(Reason::Shutdown);
                    r.signalled = Some(Instant::now());
                }
                r.token.cancel();
            }
        }
        for r in self.running.values() {
            if r.signalled.is_some_and(|t| t.elapsed() >= grace) {
                r.abort.abort();
            }
        }
    }

    // ---- runs ----

    fn finish_runs(&mut self, now: f64) -> Res<()> {
        let done: Vec<(String, RunPhase)> = self
            .runs
            .values()
            .filter_map(|r| {
                let idle = r.counts.active() == 0 && r.running == 0;
                match r.phase {
                    RunPhase::Cancelling if idle => Some((r.id.0.clone(), RunPhase::Cancelled)),
                    RunPhase::Running | RunPhase::Paused
                        if idle && r.feed.as_ref().is_none_or(|f| f.done) =>
                    {
                        Some((r.id.0.clone(), RunPhase::Done))
                    }
                    _ => None,
                }
            })
            .collect();
        for (id, phase) in done {
            if self.pending.iter().any(|p| p.run == id) {
                continue;
            }
            let Some(r) = self.runs.remove(&id) else {
                continue;
            };
            exec(
                &self.db,
                "UPDATE runs SET state = ?2, finished = ?3, updated = ?3, counts = ?4, spent = ?5 WHERE id = ?1",
                params![
                    id,
                    phase.as_str(),
                    now,
                    to_json(&r.counts.stored()),
                    r.spent.to_string()
                ],
            )?;
            let counts = r.counts.json();
            let suppressed = self.events.sent_progress(now, &id);
            self.sh.host.publish(&json!({
                "type": "flow.progress", "run": id, "flow": r.flow, "counts": counts, "suppressed": suppressed, "at": now,
            }));
            let ev = json!({"type": "flow.run", "run": id, "flow": r.flow, "state": phase.as_str(), "counts": counts, "at": now});
            self.keep_event(&id, r.seq + 1, now, &ev)?;
            self.sh.host.publish(&ev);
            self.events.forget(&id);
            remove_work(&self.sh.cfg.work_root.join(&id));
        }
        Ok(())
    }

    fn keep_event(&self, run: &str, seq: i64, now: f64, ev: &Value) -> Res<()> {
        exec(
            &self.db,
            "INSERT OR REPLACE INTO events (run_id, seq, at, data) VALUES (?1, ?2, ?3, ?4)",
            params![run, seq, now, ev.to_string()],
        )
        .map(|_| ())
    }

    fn run_event(&mut self, run: &str, now: f64) {
        let Some(r) = self.runs.get_mut(run) else {
            return;
        };
        r.seq += 1;
        let ev = json!({
            "type": "flow.run", "run": run, "flow": r.flow, "state": r.phase.as_str(), "counts": r.counts.json(), "at": now,
        });
        let seq = r.seq;
        if let Err(e) = self.keep_event(run, seq, now, &ev) {
            log::warn!("flows: {e}");
        }
        self.sh.host.publish(&ev);
    }

    #[expect(clippy::too_many_arguments, reason = "an item event's fields")]
    fn item_event(
        &mut self,
        now: f64,
        run: &str,
        item: i64,
        node: &str,
        resource: i64,
        state: ItemState,
        failure: Option<&FailureClass>,
        error: Option<&str>,
    ) {
        if !self.events.item_allowed(now, run) {
            return;
        }
        let Some(r) = self.runs.get_mut(run) else {
            return;
        };
        r.seq += 1;
        let seq = r.seq;
        let ev = json!({
            "type": "flow.item", "run": run, "item": item, "node": node, "resource": resource, "state": state.as_str(),
            "failure": failure, "error": error, "at": now,
        });
        if let Err(e) = self.keep_event(run, seq, now, &ev) {
            log::warn!("flows: {e}");
        }
        self.sh.host.publish(&ev);
    }

    fn progress_events(&mut self, now: f64) -> Res<()> {
        for run in self.events.dirty_runs() {
            if !self.events.progress_due(now, &run) {
                continue;
            }
            let Some(r) = self.runs.get(&run) else {
                self.events.forget(&run);
                continue;
            };
            let (flow, counts) = (r.flow.clone(), r.counts.json());
            let suppressed = self.events.sent_progress(now, &run);
            self.sh.host.publish(&json!({
                "type": "flow.progress", "run": run, "flow": flow, "counts": counts, "suppressed": suppressed, "at": now,
            }));
        }
        if self.progress_written.elapsed() >= Duration::from_secs(1) {
            self.progress_written = Instant::now();
            let shown: Vec<(i64, f64)> = {
                let mut p = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
                p.drain().collect()
            };
            if !shown.is_empty() {
                self.in_txn(|s| {
                    for (item, p) in shown {
                        exec(
                            &s.db,
                            "UPDATE items SET progress = ?2 WHERE id = ?1 AND state = 'running'",
                            params![item, p],
                        )?;
                    }
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    fn housekeeping(&mut self, now: f64) -> Res<()> {
        if now >= self.next_heartbeat {
            self.next_heartbeat = now + self.sh.cfg.heartbeat_s;
            if !self.running.is_empty() {
                // by id: the scheduler knows what runs (a WHERE on the lease would scan every item)
                let ids: Vec<i64> = self.running.keys().copied().collect();
                let until = now + self.sh.cfg.lease_s;
                self.in_txn(|s| {
                    let mut stmt =
                        s.db.prepare(
                            "UPDATE items SET lease_until = ?1 WHERE id = ?2 AND state = 'running'",
                        )
                        .map_err(sq)?;
                    for id in ids {
                        stmt.execute(params![until, id]).map_err(sq)?;
                    }
                    Ok(())
                })?;
            }
        }
        if now >= self.next_sample {
            self.next_sample = (now / 60.0).floor() * 60.0 + 60.0;
            self.sample(now)?;
        }
        if self.next_cleanup == 0.0 {
            self.next_cleanup = now + FIRST_CLEANUP;
        } else if now >= self.next_cleanup {
            self.next_cleanup = now + CLEANUP_EVERY;
            self.cleanup(now)?;
        }
        Ok(())
    }

    /// Rows of resources whose items all finished more than `keep_done_days` ago go, their counts kept
    /// with the run; runs keep their last events only.
    fn cleanup(&mut self, now: f64) -> Res<()> {
        let cutoff = now - self.sh.cfg.keep_done_days * 86400.0;
        let last = made_before(&self.db, cutoff)?;
        let runs: Vec<String> = {
            let mut stmt = self.db.prepare(&old_runs_sql()).map_err(sq)?;
            let it = stmt
                .query_map(params![cutoff, last], |r| r.get(0))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        let old = format!(
            "run_id = ?1 AND state IN {COMPLETE_SQL} AND id <= ?3 AND updated < ?2 AND resource_id NOT IN \
             (SELECT resource_id FROM items WHERE run_id = ?1 AND (state NOT IN {COMPLETE_SQL} OR id > ?3 OR updated >= ?2))"
        );
        for run in runs {
            self.in_txn(|s| {
                let gone: Vec<(String, String, i64)> = {
                    let mut stmt = s
                        .db
                        .prepare(&format!("SELECT node, state, COUNT(*) FROM items WHERE {old} GROUP BY node, state"))
                        .map_err(sq)?;
                    let it = stmt
                        .query_map(params![run, cutoff, last], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                        .map_err(sq)?;
                    it.collect::<Result<_, _>>().map_err(sq)?
                };
                if gone.is_empty() {
                    return Ok(());
                }
                exec(&s.db, &format!("DELETE FROM items WHERE {old}"), params![run, cutoff, last])?;
                let stored: Value = s
                    .db
                    .query_row("SELECT counts FROM runs WHERE id = ?1", params![run], |r| r.get::<_, Option<String>>(0))
                    .optional()
                    .map_err(sq)?
                    .flatten()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(Value::Null);
                let mut c = Counts::default();
                c.load_archived(&stored);
                for (node, state, n) in &gone {
                    if let Some(st) = ItemState::parse(state) {
                        c.archived.entry(node.clone()).or_insert([0; N_STATES])[st.index()] += n;
                        if let Some(r) = s.runs.get_mut(&run) {
                            r.counts.archived.entry(node.clone()).or_insert([0; N_STATES])[st.index()] += n;
                            if let Some(row) = r.counts.nodes.get_mut(node) {
                                row[st.index()] -= n;
                            }
                        }
                    }
                }
                exec(&s.db, "UPDATE runs SET counts = ?2 WHERE id = ?1", params![run, to_json(&c.stored())])?;
                Ok(())
            })?;
        }
        // flow control's memory (ADR-079): starts past the longest window, and markers of runs gone
        exec(
            &self.db,
            "DELETE FROM control WHERE at < ?1 OR run_id NOT IN (SELECT id FROM runs)",
            params![cutoff],
        )?;
        exec(
            &self.db,
            "DELETE FROM bus WHERE seq <= (SELECT MAX(seq) FROM bus) - ?1",
            params![KEEP_BUS],
        )?;
        // traces (ADR-079 part 2): tries and queue samples for a month, the last log lines
        let old_spans = now - KEEP_SPANS_DAYS * 86400.0;
        exec(
            &self.db,
            "DELETE FROM spans WHERE ended < ?1",
            params![old_spans],
        )?;
        exec(
            &self.db,
            "DELETE FROM gauges WHERE at < ?1",
            params![old_spans],
        )?;
        exec(
            &self.db,
            "DELETE FROM logs WHERE id <= (SELECT MAX(id) FROM logs) - ?1",
            params![KEEP_LOGS],
        )?;
        // each run keeps its last events only
        exec(
            &self.db,
            "DELETE FROM events WHERE seq <= (SELECT MAX(e.seq) FROM events e WHERE e.run_id = events.run_id) - ?1",
            params![KEEP_EVENTS],
        )?;
        Ok(())
    }

    // ---- stopping ----

    /// When stopping: done once nothing runs (after the grace, what still runs goes back to ready) and
    /// every output is committed.
    fn stopped(&mut self) -> bool {
        let Some(signalled_at) = self.stopping.as_ref().map(|s| s.signalled_at) else {
            return false;
        };
        let grace =
            Duration::from_secs_f64(self.sh.cfg.cancel_grace_s.max(0.0)) + Duration::from_secs(1);
        let now = self.now();
        let _ = self.flush(true, now);
        if !self.running.is_empty() {
            let gave_up = signalled_at.is_some_and(|t| t.elapsed() >= grace);
            if !gave_up {
                return false;
            }
            let left: Vec<(i64, Running)> = self.running.drain().collect();
            let r = self.in_txn(|s| {
                for (item, r) in left {
                    exec(
                        &s.db,
                        "UPDATE items SET state = 'ready', attempt = MAX(attempt - 1, 0), lease = NULL, lease_until = NULL, \
                         updated = ?2 WHERE id = ?1 AND state = 'running'",
                        params![item, now],
                    )?;
                    r.abort.abort();
                }
                Ok(())
            });
            if let Err(e) = r {
                log::warn!("flows: {e}");
            }
        }
        for _ in 0..3 {
            if self.pending.is_empty() {
                break;
            }
            let _ = self.flush(true, now);
        }
        let _ = self.write_checkpoints();
        for r in self.runs.values() {
            let _ = exec(
                &self.db,
                "UPDATE runs SET counts = ?2, spent = ?3, updated = ?4 WHERE id = ?1",
                params![
                    r.id.0,
                    to_json(&r.counts.stored()),
                    r.spent.to_string(),
                    now
                ],
            );
        }
        if let Err(e) = db::meta_set(&self.db, "clean_shutdown", "1") {
            log::warn!("flows: {e}");
        }
        if let Some(done) = self.stopping.as_mut().and_then(|s| s.done.take()) {
            let _ = done.send(());
        }
        true
    }

    // ---- commands ----

    fn command(&mut self, c: Cmd) {
        let now = self.now();
        match c {
            Cmd::PutFlow(compiled, reply) => {
                let id = compiled.flow.id.clone();
                self.sh
                    .flows
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.clone(), compiled);
                if let Err(e) = self.arm_live(&id, now) {
                    log::warn!("flows: {e}");
                }
                let _ = reply.send(());
            }
            Cmd::RemoveFlow(id, reply) => {
                let had = self
                    .sh
                    .flows
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id)
                    .is_some();
                if let Err(e) = self.arm_live(&id, now) {
                    log::warn!("flows: {e}");
                }
                let _ = reply.send(had);
            }
            Cmd::StartRun {
                flow,
                scope,
                opts,
                reply,
            } => {
                let prio = opts.priority.unwrap_or(if opts.backfill {
                    priority::BACKFILL
                } else {
                    priority::MANUAL
                });
                let trigger = match &opts.hook {
                    Some(id) => Trigger::Hook(id.clone()),
                    None => Trigger::Manual,
                };
                let r = self.new_run(&flow, trigger, Some(scope), None, prio, now, &opts);
                if let (Ok(id), true) = (&r, opts.nested)
                    && let Some(run) = self.runs.get_mut(&id.0)
                {
                    run.nested = true;
                }
                let _ = reply.send(r);
            }
            Cmd::Pause(run, reply) => {
                let r = self.set_phase(&run, RunPhase::Paused, now);
                let _ = reply.send(r);
            }
            Cmd::Resume(run, reply) => {
                let r = self.set_phase(&run, RunPhase::Running, now);
                let _ = reply.send(r);
            }
            Cmd::Cancel(run, reply) => {
                let r = self.cancel(&run, now);
                let _ = reply.send(r);
            }
            Cmd::Retry(run, filter, reply) => {
                let r = self.retry(&run, &filter, now);
                let _ = reply.send(r);
            }
            Cmd::Approve(item, ok, reply) => {
                let r = self.approve(item, ok, now);
                let _ = reply.send(r);
            }
            Cmd::Wake(item, reply) => {
                let r = self.wake_item(item, now);
                let _ = reply.send(r);
            }
            Cmd::Replay(run, item, reply) => {
                let r = self.replay(&run, item, now);
                let _ = reply.send(r);
            }
            Cmd::SetBudget(run, budget, reply) => {
                let r = self.set_budget(&run, budget, now);
                let _ = reply.send(r);
            }
            Cmd::Hook(ev) => {
                if let Err(e) = self.hook(ev, now) {
                    log::warn!("flows: {e}");
                }
            }
            Cmd::Event(ev) => {
                if let Err(e) = self.in_txn(|s| s.event(ev, false, now)) {
                    log::warn!("flows: {e}");
                }
            }
            Cmd::Score(sc, reply) => {
                let known: bool = self.runs.contains_key(&sc.run)
                    || self
                        .db
                        .query_row("SELECT 1 FROM runs WHERE id = ?1", params![sc.run], |_| {
                            Ok(())
                        })
                        .optional()
                        .ok()
                        .flatten()
                        .is_some();
                let r = if !known {
                    Err(FlowError::NoSuchRun(sc.run.clone()))
                } else {
                    self.keep_score(
                        &sc.run,
                        sc.resource,
                        sc.node.as_deref().unwrap_or(""),
                        &sc.name,
                        sc.value,
                        "api",
                        sc.note.as_deref(),
                        now,
                    )
                    .map_err(FlowError::Db)
                };
                let _ = reply.send(r);
            }
            Cmd::Observe(v) => {
                // the app's events are events too: waits, cancels and `event:<type>` runs hear them (ADR-079)
                if let Some(ev) = Event::from_app(&v)
                    && let Err(e) = self.in_txn(|s| s.event(ev, true, now))
                {
                    log::warn!("flows: {e}");
                }
                let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
                if kind.starts_with("watch.") {
                    // the watcher's runs start and end: ask the host again (the GPU lane yields to them)
                    self.host_at = None;
                }
                if kind == "tag.added" {
                    let resource = match v.get("resource") {
                        Some(Value::Number(n)) => n.as_i64(),
                        Some(Value::String(t)) => t.trim().trim_start_matches('x').parse().ok(),
                        _ => None,
                    };
                    let tag = v.get("tag").and_then(Value::as_str).unwrap_or("");
                    if let Some(resource) = resource.filter(|_| !tag.trim().is_empty()) {
                        let ev = HookEvent::TagAdded {
                            resource,
                            tag: tag.to_string(),
                        };
                        if let Err(e) = self.hook(ev, now) {
                            log::warn!("flows: {e}");
                        }
                    }
                    return;
                }
                let feeds: &[Feed] = match kind {
                    "watch.file" | "watch.done" => &[Feed::MediaAdded, Feed::MediaTranscribed],
                    "media.added" => &[Feed::MediaAdded],
                    "media.transcribed" => &[Feed::MediaTranscribed],
                    "resource.added" => &[Feed::ResourceAdded],
                    _ => &[],
                };
                self.poll_feeds(feeds, now);
                // a file known already, with other contents now: the flows that took it take it again
                if kind == "resource.added"
                    && v.get("changed").and_then(Value::as_bool) == Some(true)
                    && let Some(id) = v.get("resource_id").and_then(Value::as_i64)
                {
                    let runs = self.runs.values().filter(|r| {
                        r.phase.is_active()
                            && r.feed.as_ref().is_some_and(|f| {
                                f.live && matches!(f.feed, Some(Feed::ResourceAdded))
                            })
                    });
                    let more: Vec<(String, i64)> = runs
                        .map(|r| (r.id.0.clone(), id))
                        .filter(|x| !self.again.contains(x))
                        .collect();
                    self.again.extend(more);
                }
            }
        }
    }

    /// Changed files enter their live runs again, each once what's left of the time before is done.
    fn take_again(&mut self, now: f64) -> Res<()> {
        for (run, id) in std::mem::take(&mut self.again) {
            if !self.runs.contains_key(&run) {
                continue;
            }
            let busy: bool = {
                let mut stmt = self
                    .db
                    .prepare("SELECT state FROM items WHERE run_id = ?1 AND resource_id = ?2")
                    .map_err(sq)?;
                let states = stmt
                    .query_map(params![run, id], |r| r.get::<_, String>(0))
                    .map_err(sq)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sq)?;
                states
                    .iter()
                    .any(|s| ItemState::parse(s).is_some_and(|s| !s.is_terminal()))
            };
            if busy {
                self.again.push((run, id));
            } else {
                self.in_txn(|s| s.enter_ids(&run, &[id], None, true, now))?;
            }
        }
        Ok(())
    }

    fn poll_feeds(&mut self, feeds: &[Feed], now: f64) {
        for r in self.runs.values_mut() {
            if let Some(f) = r.feed.as_mut().filter(|f| f.live)
                && f.feed.as_ref().is_some_and(|x| feeds.contains(x))
            {
                f.next_poll = now;
            }
        }
    }

    fn hook(&mut self, ev: HookEvent, now: f64) -> Res<()> {
        match ev {
            HookEvent::ResourceAdded => self.poll_feeds(&[Feed::ResourceAdded], now),
            HookEvent::MediaAdded => self.poll_feeds(&[Feed::MediaAdded], now),
            HookEvent::MediaTranscribed => self.poll_feeds(&[Feed::MediaTranscribed], now),
            HookEvent::Capability { needs } => {
                self.rearm(needs.as_deref(), None, now)?;
                // a server said to be back is no longer waited on (its items try it again themselves)
                let back: Vec<String> = match needs {
                    Some(n) => self
                        .downs
                        .contains_key(&n)
                        .then_some(n)
                        .into_iter()
                        .collect(),
                    None => self.downs.keys().cloned().collect(),
                };
                for need in back {
                    self.down_drop(&need)?;
                }
            }
            HookEvent::StepDone { step, resource } => {
                self.in_txn(|s| s.step_done(vec![(step, resource, String::new())], now))?;
            }
            HookEvent::TagAdded { resource, tag } => {
                self.in_txn(|s| s.tag_added(resource, &tag, now))?;
            }
        }
        Ok(())
    }

    /// A new run of `flow` (its definition as the registry has it now).
    #[expect(
        clippy::too_many_arguments,
        reason = "a run's every starting value, each from a different caller"
    )]
    fn new_run(
        &mut self,
        flow: &str,
        trigger: Trigger,
        scope: Option<Scope>,
        cursor: Option<Value>,
        prio: i64,
        now: f64,
        opts: &RunOptions,
    ) -> Result<RunId, Vec<Problem>> {
        let compiled = {
            let flows = self.sh.flows.read().unwrap_or_else(PoisonError::into_inner);
            flows.get(flow).cloned()
        };
        let Some(mut c) = compiled else {
            return Err(vec![Problem::new(
                "flow",
                "unknown_flow",
                format!("no flow '{flow}'"),
            )]);
        };
        if !opts.off.is_empty() || opts.input.is_some() || !opts.params.is_empty() {
            c = Arc::new(for_this_run(&c.flow, opts, &self.sh.catalog)?);
        }
        let prio = c
            .flow
            .limits
            .as_ref()
            .and_then(|l| l.priority)
            .unwrap_or(prio);
        let id = RunId(format!(
            "{:x}{:08x}",
            (now * 1000.0) as u64,
            self.rng.u32(..)
        ));
        let feed = self.feed_state(&trigger, scope.clone(), cursor, now);
        let stored_cursor = feed.as_ref().map(|f| to_json(&f.stored()));
        let r = exec(
            &self.db,
            "INSERT INTO runs (id, flow, flow_version, definition, trigger, scope, state, priority, budget, spent, counts, cursor, \
             created, started, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', ?7, ?8, '0', NULL, ?9, ?10, ?10, ?10)",
            params![
                id.0,
                c.flow.id,
                c.flow.version,
                c.flow.to_json(),
                trigger.to_string(),
                scope.as_ref().map(to_json),
                prio,
                c.flow.budget.as_ref().map(to_json),
                stored_cursor,
                now
            ],
        );
        if let Err(e) = r {
            return Err(vec![Problem::new("", "runner", e)]);
        }
        self.runs.insert(
            id.0.clone(),
            ActiveRun {
                id: id.clone(),
                flow: c.flow.id.clone(),
                plan: c.plan.clone(),
                phase: RunPhase::Running,
                priority: prio,
                trigger,
                feed,
                token: CancellationToken::new(),
                pausing: Arc::new(AtomicBool::new(false)),
                paused_at: None,
                counts: Counts::default(),
                budget: c.flow.budget.clone(),
                spent: 0.0,
                running: 0,
                created: now,
                seq: 0,
                max_running: c.flow.limits.as_ref().and_then(|l| l.max_running),
                nested: false,
            },
        );
        self.run_event(&id.0, now);
        self.busy = true;
        Ok(id)
    }

    /// Keeps one live run per live trigger of an enabled flow; a new version's run carries on from the
    /// old one's cursor (the old one finishes what it has).
    fn arm_live(&mut self, flow: &str, now: f64) -> Res<()> {
        let compiled = {
            let flows = self.sh.flows.read().unwrap_or_else(PoisonError::into_inner);
            flows.get(flow).cloned()
        };
        let wanted: Vec<Trigger> = compiled
            .as_ref()
            .filter(|c| c.flow.enabled)
            .map(|c| match &c.flow.shadow_of {
                // a shadow (ADR-079 part 3) has one live run, fed by its flow's runs as they take resources
                Some(main) => vec![Trigger::Shadow(main.clone())],
                None => c
                    .flow
                    .triggers
                    .iter()
                    .filter(|t| t.is_live())
                    .cloned()
                    .collect(),
            })
            .unwrap_or_default();
        let mut have: BTreeSet<Trigger> = BTreeSet::new();
        let mut carried: HashMap<Trigger, Option<Value>> = HashMap::new();
        let live: Vec<String> = self
            .runs
            .values()
            .filter(|r| r.flow == flow && r.live() && r.feed.as_ref().is_some_and(|f| !f.done))
            .map(|r| r.id.0.clone())
            .collect();
        for id in live {
            let Some(r) = self.runs.get_mut(&id) else {
                continue;
            };
            let same = compiled.as_ref().is_some_and(|c| c.flow == r.plan.flow);
            if same && wanted.contains(&r.trigger) && !have.contains(&r.trigger) {
                have.insert(r.trigger.clone());
                continue;
            }
            if let Some(f) = r.feed.as_mut() {
                f.done = true;
                carried.insert(r.trigger.clone(), f.cursor.clone());
                let stored = to_json(&f.stored());
                exec(
                    &self.db,
                    "UPDATE runs SET cursor = ?2, updated = ?3 WHERE id = ?1",
                    params![id, stored, now],
                )?;
            }
        }
        for t in wanted {
            if have.contains(&t) {
                continue;
            }
            let cursor = match carried.remove(&t).flatten() {
                Some(c) => Some(c),
                None => {
                    let last: Option<String> = self
                        .db
                        .query_row(
                            "SELECT cursor FROM runs WHERE flow = ?1 AND trigger = ?2 ORDER BY created DESC LIMIT 1",
                            params![flow, t.to_string()],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(sq)?
                        .flatten();
                    let last = last
                        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                        .and_then(|v| v.get("after").cloned())
                        .filter(|v| !v.is_null());
                    match (last, feed_for(&t)) {
                        (Some(c), _) => Some(c),
                        (None, Some(feed)) => {
                            self.sh.cfg.resources.head(&feed).unwrap_or_else(|e| {
                                log::warn!("flows: can't find where '{flow}' starts: {e}");
                                None
                            })
                        }
                        (None, None) => None,
                    }
                }
            };
            if let Err(p) = self.new_run(
                flow,
                t,
                None,
                cursor,
                priority::LIVE,
                now,
                &RunOptions::default(),
            ) {
                log::warn!("flows: '{flow}' couldn't start its live run: {p:?}");
            }
        }
        Ok(())
    }

    fn known_run(&self, run: &RunId) -> FlowError {
        let exists = self
            .db
            .query_row("SELECT 1 FROM runs WHERE id = ?1", params![run.0], |_| {
                Ok(())
            })
            .optional()
            .ok()
            .flatten()
            .is_some();
        if exists {
            FlowError::State(format!("run '{run}' has finished"))
        } else {
            FlowError::NoSuchRun(run.0.clone())
        }
    }

    fn set_phase(&mut self, run: &RunId, to: RunPhase, now: f64) -> Result<(), FlowError> {
        let Some(r) = self.runs.get_mut(&run.0) else {
            return Err(self.known_run(run));
        };
        match (r.phase, to) {
            (a, b) if a == b => return Ok(()),
            (RunPhase::Cancelling, _) => {
                return Err(FlowError::State(format!("run '{run}' is being cancelled")));
            }
            _ => {}
        }
        r.phase = to;
        r.pausing.store(to == RunPhase::Paused, Ordering::SeqCst);
        r.paused_at = (to == RunPhase::Paused).then(Instant::now);
        exec(
            &self.db,
            "UPDATE runs SET state = ?2, updated = ?3 WHERE id = ?1",
            params![run.0, to.as_str(), now],
        )
        .map_err(FlowError::Db)?;
        if to == RunPhase::Running {
            self.resume_downs(&run.0, now).map_err(FlowError::Db)?;
        }
        self.run_event(&run.0, now);
        self.busy = true;
        Ok(())
    }

    /// Cancels a run's items that aren't running (in a transaction).
    fn cancel_items(&mut self, run: &str, now: f64) -> Res<()> {
        let rows: Vec<(String, String, i64)> = {
            let mut stmt = self
                .db
                .prepare(&format!("SELECT node, state, COUNT(*) FROM items WHERE run_id = ?1 AND state IN {OPEN_SQL} GROUP BY node, state"))
                .map_err(sq)?;
            let it = stmt
                .query_map(params![run], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(sq)?;
            it.collect::<Result<_, _>>().map_err(sq)?
        };
        exec(
            &self.db,
            &format!(
                "UPDATE items SET state = 'cancelled', next_at = NULL, lease = NULL, lease_until = NULL, checkpoint = NULL, \
                 updated = ?2 WHERE run_id = ?1 AND state IN {OPEN_SQL}"
            ),
            params![run, now],
        )?;
        if let Some(r) = self.runs.get_mut(run) {
            for (node, state, n) in rows {
                if let Some(st) = ItemState::parse(&state) {
                    let row = r.counts.nodes.entry(node).or_insert([0; N_STATES]);
                    row[st.index()] -= n;
                    row[ItemState::Cancelled.index()] += n;
                }
            }
            self.events.mark(run);
        }
        Ok(())
    }

    fn cancel(&mut self, run: &RunId, now: f64) -> Result<(), FlowError> {
        let Some(r) = self.runs.get_mut(&run.0) else {
            return Err(self.known_run(run));
        };
        if r.phase == RunPhase::Cancelling {
            return Ok(());
        }
        r.phase = RunPhase::Cancelling;
        r.pausing.store(false, Ordering::SeqCst);
        r.token.cancel();
        if let Some(f) = r.feed.as_mut() {
            f.done = true;
        }
        for x in self.running.values_mut().filter(|x| x.run == run.0) {
            x.reason = Some(Reason::Cancel);
            x.signalled = Some(Instant::now());
        }
        let id = run.0.clone();
        self.in_txn(|s| {
            s.cancel_items(&id, now)?;
            exec(
                &s.db,
                "UPDATE runs SET state = 'cancelling', updated = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
        .map_err(FlowError::Db)?;
        self.run_event(&run.0, now);
        Ok(())
    }

    /// Brings a finished run back (to retry its items).
    fn reopen(&mut self, run: &RunId, now: f64) -> Result<(), FlowError> {
        type Row = (
            String,
            String,
            String,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            f64,
            Option<String>,
        );
        let row: Option<Row> = self
            .db
            .query_row(
                "SELECT flow, definition, trigger, priority, budget, spent, counts, created, cursor FROM runs WHERE id = ?1",
                params![run.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .optional()?;
        let Some((flow, definition, trigger, prio, budget, spent, counts, created, cursor)) = row
        else {
            return Err(FlowError::NoSuchRun(run.0.clone()));
        };
        let plan = Flow::from_json(&definition)
            .and_then(|f| f.compile(&self.sh.catalog))
            .map_err(|p| {
                let why: Vec<String> = p.iter().map(|p| p.to_string()).collect();
                FlowError::State(format!("its flow no longer compiles: {}", why.join("; ")))
            })?;
        let mut c = Counts::default();
        if let Some(stored) = counts.and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
            c.load_archived(&stored);
        }
        {
            let mut stmt = self.db.prepare(
                "SELECT node, state, COUNT(*) FROM items WHERE run_id = ?1 GROUP BY node, state",
            )?;
            let rows = stmt.query_map(params![run.0], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (node, state, n) = row?;
                if let Some(st) = ItemState::parse(&state) {
                    c.nodes.entry(node).or_insert([0; N_STATES])[st.index()] += n;
                }
            }
        }
        let seq: i64 = self.db.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE run_id = ?1",
            params![run.0],
            |r| r.get(0),
        )?;
        let cursor: Value = cursor
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);
        let trigger = Trigger::parse(&trigger).unwrap_or(Trigger::Manual);
        let mut feed = self.feed_state(
            &trigger,
            None,
            cursor.get("after").cloned().filter(|v| !v.is_null()),
            now,
        );
        if let Some(f) = feed.as_mut() {
            // what it took in stays; a live run reopened doesn't feed again (its flow's new live run does)
            f.done = true;
        }
        exec(&self.db, "UPDATE runs SET state = 'running', finished = NULL, error = NULL, updated = ?2 WHERE id = ?1", params![run.0, now])
            .map_err(FlowError::Db)?;
        let max_running = plan.flow.limits.as_ref().and_then(|l| l.max_running);
        self.runs.insert(
            run.0.clone(),
            ActiveRun {
                id: run.clone(),
                flow,
                plan: Arc::new(plan),
                phase: RunPhase::Running,
                priority: prio,
                trigger,
                feed,
                token: CancellationToken::new(),
                pausing: Arc::new(AtomicBool::new(false)),
                paused_at: None,
                counts: c,
                budget: budget.and_then(|b| serde_json::from_str(&b).ok()),
                spent: spent.and_then(|s| s.parse().ok()).unwrap_or(0.0),
                running: 0,
                created,
                seq,
                max_running,
                nested: false,
            },
        );
        Ok(())
    }

    fn retry(&mut self, run: &RunId, f: &ItemFilter, now: f64) -> Result<usize, FlowError> {
        match self.runs.get(&run.0).map(|r| r.phase) {
            None => self.reopen(run, now)?,
            Some(RunPhase::Cancelling) => {
                return Err(FlowError::State(format!("run '{run}' is being cancelled")));
            }
            Some(_) => {}
        }
        let states: Vec<ItemState> = if f.states.is_empty() {
            vec![
                ItemState::Failed,
                ItemState::Cancelled,
                ItemState::Retry,
                ItemState::Blocked,
            ]
        } else {
            f.states
                .iter()
                .copied()
                .filter(|s| {
                    matches!(
                        s,
                        ItemState::Failed
                            | ItemState::Cancelled
                            | ItemState::Retry
                            | ItemState::Blocked
                    )
                })
                .collect()
        };
        let rows: Vec<(i64, String, String, Option<i64>)> = {
            let mut stmt = self.db.prepare(
                "SELECT id, node, state, parent_item FROM items WHERE run_id = ?1 ORDER BY id",
            )?;
            let rows = stmt.query_map(params![run.0], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })?;
            let all: Vec<(i64, String, String, Option<i64>)> = rows.collect::<Result<_, _>>()?;
            all.into_iter()
                .filter(|(id, node, state, _)| {
                    ItemState::parse(state).is_some_and(|s| states.contains(&s))
                        && f.node.as_ref().is_none_or(|n| n == node)
                        && (f.ids.is_empty() || f.ids.contains(id))
                })
                .collect()
        };
        let run_id = run.0.clone();
        let n = self
            .in_txn(|s| {
                let mut n = 0;
                for (id, node, state, parent) in rows {
                    let from = ItemState::parse(&state);
                    let kids: Vec<(i64, String)> = {
                        let mut stmt = s
                            .db
                            .prepare("SELECT id, state FROM items WHERE parent_item = ?1 AND shard != '' AND state IN ('failed', 'cancelled')")
                            .map_err(sq)?;
                        let it = stmt
                            .query_map(params![id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                            .map_err(sq)?;
                        it.collect::<Result<_, _>>().map_err(sq)?
                    };
                    let has_kids: bool = s
                        .db
                        .query_row("SELECT EXISTS (SELECT 1 FROM items WHERE parent_item = ?1 AND shard != '')", params![id], |r| r.get(0))
                        .map_err(sq)?;
                    let reset = "UPDATE items SET state = ?2, attempt = 0, crashes = 0, next_at = NULL, failure = NULL, error = NULL, \
                                 updated = ?3 WHERE id = ?1";
                    if has_kids {
                        for (kid, kstate) in kids {
                            exec(&s.db, reset, params![kid, "ready", now])?;
                            s.count(&run_id, &node, ItemState::parse(&kstate), Some(ItemState::Ready));
                        }
                        exec(&s.db, reset, params![id, "sharded", now])?;
                        s.count(&run_id, &node, from, Some(ItemState::Sharded));
                    } else {
                        exec(&s.db, reset, params![id, "ready", now])?;
                        s.count(&run_id, &node, from, Some(ItemState::Ready));
                    }
                    if let Some(p) = parent {
                        let pstate: Option<String> = s
                            .db
                            .query_row("SELECT state FROM items WHERE id = ?1", params![p], |r| r.get(0))
                            .optional()
                            .map_err(sq)?;
                        if let Some(ps) = pstate.filter(|ps| ps == "failed" || ps == "cancelled") {
                            exec(&s.db, reset, params![p, "sharded", now])?;
                            s.count(&run_id, &node, ItemState::parse(&ps), Some(ItemState::Sharded));
                        }
                    }
                    n += 1;
                }
                Ok(n)
            })
            .map_err(FlowError::Db)?;
        self.busy = true;
        Ok(n)
    }

    /// `Runner::replay`: clears `item` and the items after it for the same resource (the shards of each
    /// too), and makes the item again, ready (or waiting at a review gate), with the inputs it had and
    /// `replay` set, so it and what it reaches run without the memo. A new item, so the commit ledger
    /// (keyed by run and item) writes its result.
    fn replay(&mut self, run: &RunId, item: i64, now: f64) -> Result<i64, FlowError> {
        type Row = (
            String,
            String,
            String,
            i64,
            String,
            Option<i64>,
            Option<String>,
        );
        let row: Option<Row> = self
            .db
            .query_row(
                "SELECT run_id, node, state, resource_id, shard, parent_item, inputs FROM items WHERE id = ?1",
                params![item],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let Some((run_id, node, state, resource, shard, parent, inputs)) =
            row.filter(|r| r.0 == run.0)
        else {
            return Err(FlowError::NoSuchItem(item));
        };
        if !shard.is_empty() {
            return Err(FlowError::State(format!(
                "item {item} is one part of a step: replay the step's whole item"
            )));
        }
        let open: Vec<String> = {
            let mut stmt = self.db.prepare(
                "SELECT DISTINCT state FROM items WHERE run_id = ?1 AND resource_id = ?2",
            )?;
            let it = stmt.query_map(params![run_id, resource], |r| r.get::<_, String>(0))?;
            it.collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|s| ItemState::parse(s).is_some_and(|s| !s.is_terminal()))
                .collect()
        };
        if !ItemState::parse(&state).is_some_and(ItemState::is_terminal) || !open.is_empty() {
            return Err(FlowError::State(format!(
                "this resource is still going through the run ({}): replay it once it has finished",
                if open.is_empty() {
                    state
                } else {
                    open.join(", ")
                }
            )));
        }
        if self
            .pending
            .iter()
            .any(|p| p.run == run_id && p.resource == resource)
        {
            return Err(FlowError::State(
                "this resource's last results are still being saved: try again in a moment".into(),
            ));
        }
        match self.runs.get(&run_id).map(|r| r.phase) {
            None => self.reopen(run, now)?,
            Some(RunPhase::Cancelling) => {
                return Err(FlowError::State(format!("run '{run}' is being cancelled")));
            }
            Some(_) => {}
        }
        let Some(plan) = self.runs.get(&run_id).map(|r| r.plan.clone()) else {
            return Err(FlowError::NoSuchRun(run.0.clone()));
        };
        let Some(start) = plan.index(&node) else {
            return Err(FlowError::State(format!(
                "the flow this run started with has no node `{node}`"
            )));
        };
        // the node and every node it reaches
        let mut after: Vec<usize> = vec![start];
        let mut seen: HashSet<usize> = HashSet::from([start]);
        let mut i = 0;
        while let Some(&n) = after.get(i) {
            i += 1;
            for &s in plan
                .nodes
                .get(n)
                .map(|p| p.succs.as_slice())
                .unwrap_or_default()
            {
                if seen.insert(s) {
                    after.push(s);
                }
            }
        }
        let names: HashSet<String> = after
            .iter()
            .filter_map(|n| plan.nodes.get(*n).map(|p| p.id.clone()))
            .collect();
        let lane = plan
            .nodes
            .get(start)
            .map(|p| p.lane.clone())
            .unwrap_or_default();
        let to = if plan.nodes.get(start).is_some_and(|p| p.gate()) {
            ItemState::Waiting
        } else {
            ItemState::Ready
        };
        let new_id = self
            .in_txn(|s| {
                let gone: Vec<(i64, String, String)> = {
                    let mut stmt = s
                        .db
                        .prepare("SELECT id, node, state FROM items WHERE run_id = ?1 AND resource_id = ?2")
                        .map_err(sq)?;
                    let it = stmt
                        .query_map(params![run_id, resource], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                        .map_err(sq)?;
                    it.collect::<Result<Vec<_>, _>>()
                        .map_err(sq)?
                        .into_iter()
                        .filter(|(_, n, _)| names.contains(n))
                        .collect()
                };
                for (id, n, st) in &gone {
                    exec(&s.db, "DELETE FROM items WHERE id = ?1", params![id])?;
                    s.count(&run_id, n, ItemState::parse(st), None);
                }
                exec(
                    &s.db,
                    "INSERT INTO items (run_id, resource_id, node, shard, parent_item, state, class, inputs, created, updated, replay) \
                     VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, ?7, ?8, ?8, 1)",
                    params![run_id, resource, node, parent, to.as_str(), lane, inputs, now],
                )?;
                let id = s.db.last_insert_rowid();
                s.count(&run_id, &node, None, Some(to));
                Ok(id)
            })
            .map_err(FlowError::Db)?;
        self.item_event(now, &run_id, new_id, &node, resource, to, None, None);
        self.busy = true;
        Ok(new_id)
    }

    /// An item waiting for its next try (a `pending` step: a webhook's answer, a person's approval; a retry; a
    /// blocked re-check) goes to ready now. False when it isn't waiting like that.
    fn wake_item(&mut self, item: i64, now: f64) -> Result<bool, FlowError> {
        let row: Option<(String, String, String)> = self
            .db
            .query_row(
                "SELECT run_id, node, state FROM items WHERE id = ?1",
                params![item],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((run, node, state)) = row else {
            return Err(FlowError::NoSuchItem(item));
        };
        if !matches!(state.as_str(), "retry" | "blocked") || !self.runs.contains_key(&run) {
            return Ok(false);
        }
        self.in_txn(|s| {
            exec(
                &s.db,
                "UPDATE items SET state = 'ready', next_at = NULL, updated = ?2 WHERE id = ?1",
                params![item, now],
            )?;
            s.count(
                &run,
                &node,
                ItemState::parse(&state),
                Some(ItemState::Ready),
            );
            Ok(())
        })
        .map_err(FlowError::Db)?;
        self.busy = true;
        Ok(true)
    }

    fn approve(&mut self, item: i64, ok: bool, now: f64) -> Result<(), FlowError> {
        let row: Option<(String, String, String, i64, Option<i64>)> = self
            .db
            .query_row(
                "SELECT run_id, node, state, resource_id, parent_item FROM items WHERE id = ?1",
                params![item],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((run, node, state, _resource, parent)) = row else {
            return Err(FlowError::NoSuchItem(item));
        };
        if state != "waiting" {
            return Err(FlowError::State(format!(
                "item {item} isn't waiting for approval (it's {state})"
            )));
        }
        if !self.runs.contains_key(&run) {
            return Err(FlowError::State(format!("run '{run}' has finished")));
        }
        let to = if ok {
            ItemState::Ready
        } else {
            ItemState::Cancelled
        };
        self.in_txn(|s| {
            exec(
                &s.db,
                "UPDATE items SET state = ?2, updated = ?3 WHERE id = ?1",
                params![item, to.as_str(), now],
            )?;
            s.count(&run, &node, Some(ItemState::Waiting), Some(to));
            if let (false, Some(p)) = (ok, parent) {
                s.finish_parent(p, now)?;
            }
            Ok(())
        })
        .map_err(FlowError::Db)?;
        self.busy = true;
        Ok(())
    }

    fn set_budget(
        &mut self,
        run: &RunId,
        budget: Option<Budget>,
        now: f64,
    ) -> Result<(), FlowError> {
        let Some(r) = self.runs.get_mut(&run.0) else {
            return Err(self.known_run(run));
        };
        r.budget = budget.clone();
        exec(
            &self.db,
            "UPDATE runs SET budget = ?2, updated = ?3 WHERE id = ?1",
            params![run.0, budget.as_ref().map(to_json), now],
        )
        .map_err(FlowError::Db)?;
        self.rearm(Some("budget"), Some(&run.0), now)
            .map_err(FlowError::Db)?;
        self.busy = true;
        Ok(())
    }
}

/// A step's outputs as its role has the core keep them (unit RL): what the role may not write fails
/// the item for good, and made things without an executor are marked with the step that made them.
/// A resource past the engine's most steps in a run (`max_steps`): it fails for good, with what to do.
/// A score from an output: a number, or true/false as 1/0.
fn score_value(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        v => v.as_f64().filter(|x| x.is_finite()),
    }
}

fn too_many_steps(steps: i64, max: usize) -> StepError {
    StepError::permanent(format!(
        "this file would take {steps} steps in this run, past the engine's limit of {max}: it stops here so a flow \
         can't go on without end. If the flow needs more, raise \"Most steps for one file in a run\" in Flows › \
         Engine settings, then retry"
    ))
    .with_kind("limit")
}

fn by_role(spec: &crate::step::StepSpec, mut out: StepOutputs) -> Result<StepOutputs, StepError> {
    spec.role
        .allows(&out)
        .map_err(|why| StepError::permanent(why).with_kind("role"))?;
    for m in &mut out.made {
        if m.executor.trim().is_empty() {
            m.executor = format!("step:{}@{}", spec.kind, spec.version);
        }
    }
    Ok(out)
}

/// Lays `given`'s fields over a node's params.
fn lay_over(params: &mut Value, given: &serde_json::Map<String, Value>) {
    if !params.is_object() {
        *params = Value::Object(serde_json::Map::new());
    }
    if let Value::Object(p) = params {
        for (k, v) in given {
            p.insert(k.clone(), v.clone());
        }
    }
}

/// The flow as this run takes it: `off`'s nodes switched off (the run dialog's toggles, P16: each one's `when` never
/// holds, so its items are skipped, and so are the items of nodes that depend only on it), `input`'s fields laid over
/// the params of its input nodes (a loop's element or round, [`crate::runner::INPUT_STEP`]), and `params`' over the
/// nodes they name. A node it doesn't have is a problem.
fn for_this_run(
    flow: &Flow,
    opts: &RunOptions,
    cat: &crate::catalog::Catalog,
) -> Result<Compiled, Vec<Problem>> {
    let mut f = flow.clone();
    if let Some(Value::Object(given)) = &opts.input {
        for n in f
            .nodes
            .iter_mut()
            .filter(|n| n.step == crate::runner::INPUT_STEP)
        {
            lay_over(&mut n.params, given);
        }
    }
    let mut problems = Vec::new();
    for (id, given) in &opts.params {
        match (f.nodes.iter_mut().find(|n| &n.id == id), given) {
            (Some(n), Value::Object(g)) => lay_over(&mut n.params, g),
            (Some(_), _) => problems.push(Problem::new(
                "params",
                "params",
                format!("the settings for '{id}' must be an object"),
            )),
            (None, _) => problems.push(Problem::new(
                "params",
                "unknown_node",
                format!("the flow has no node '{id}' to set"),
            )),
        }
    }
    for id in &opts.off {
        match f.nodes.iter_mut().find(|n| &n.id == id) {
            Some(n) => {
                n.when = Some(Predicate::Not {
                    of: Box::new(Predicate::Always),
                });
            }
            None => problems.push(Problem::new(
                "off",
                "unknown_node",
                format!("the flow has no node '{id}' to switch off"),
            )),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let plan = f.compile(cat)?;
    Ok(Compiled {
        flow: f,
        plan: Arc::new(plan),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opening Fusion reads the rows of what was running, not every item's.
    #[test]
    fn what_was_running_is_found_by_index() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        db::ensure(&db).unwrap();
        let mut stmt = db
            .prepare(&format!("EXPLAIN QUERY PLAN {LEFT_RUNNING}"))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .all(|l| !l.starts_with("SCAN") || l.contains("COVERING INDEX")),
            "{plan:?}"
        );
    }

    /// Cleaning up reads the rows old enough to go, not every item's.
    #[test]
    fn what_is_old_enough_to_go_is_found_without_reading_every_item() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        db::ensure(&db).unwrap();
        assert_eq!(made_before(&db, 100.0).unwrap(), 0);
        db.execute_batch(
            "INSERT INTO runs(id, flow, flow_version, definition, trigger, state, created, updated) \
             VALUES ('a', 'f', 1, '{}', 'manual', 'running', 0, 0), ('b', 'f', 1, '{}', 'manual', 'running', 0, 0);",
        )
        .unwrap();
        // (with gaps: what was cleaned away before)
        for id in (1..200i64).filter(|i| i % 7 != 0 && !(40..60).contains(i)) {
            db.execute(
                "INSERT INTO items(id, run_id, resource_id, node, state, class, created, updated) \
                 VALUES (?1, ?2, ?1, 'n', 'done', 'cpu', ?1, ?1)",
                params![id, if id < 100 { "a" } else { "b" }],
            )
            .unwrap();
        }
        for cutoff in [0.0, 1.0, 2.0, 41.0, 50.0, 60.0, 61.0, 100.0, 199.0, 500.0] {
            let last = made_before(&db, cutoff).unwrap();
            let (wrongly_in, wrongly_out): (i64, i64) = db
                .query_row(
                    "SELECT SUM(id <= ?1 AND created >= ?2), SUM(id > ?1 AND created < ?2) FROM items",
                    params![last, cutoff],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!((wrongly_in, wrongly_out), (0, 0), "{cutoff}: {last}");
        }
        let mut stmt = db.prepare(&old_runs_sql()).unwrap();
        let runs: Vec<String> = stmt
            .query_map(params![50.0, made_before(&db, 50.0).unwrap()], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(runs, ["a"]);
    }
}
