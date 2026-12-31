//! Fusion's memory limit (ADR-053): one budget, set by the owner in Settings › Memory, for everything
//! Fusion holds in memory, so it stays under the limit and waits, or says why, rather than taking the
//! computer's memory or being killed for it.
//!
//! - **Models stay while there's room** ([`Lease::keep`]): whisper.cpp, the text embedder, SenseVoice
//!   register what they hold with a way to let it go. A model nobody is using is unloaded, least recently
//!   used first, when something else needs the room, and after [`Config::idle`] unused.
//! - **Work asks first** ([`admit`], [`try_admit`]): a model about to load, a flow step that says what it
//!   needs (its node's `memory_mb`), a VM (the chat's shell, Label Studio, training), a plugin. It gets a
//!   [`Lease`] for its size, given back when it's dropped; when there's no room it waits (the flow keeps
//!   the item ready) or is refused with what to do ([`NoRoom`]: free memory, raise the limit, or run it
//!   elsewhere, a remote AI provider or a compute plugin).
//! - **What's in use** is the larger of what's registered and what the process tree really holds (its
//!   resident memory, children included), so memory nobody registered still counts.
//! - **Programs Fusion starts** get the OS's own limit where there is one that works ([`limit_pid`]):
//!   RLIMIT_DATA on Linux, a Job Object on Windows. macOS enforces neither RLIMIT_AS nor RLIMIT_DATA, so
//!   there they're held to the budget by the accounting alone. A transcription run in its own process gets
//!   what's free as its own limit, enough for its speech model whatever else is loaded ([`ENV`], [`share_with`]).
//!
//! - **Caches that keep no [`Resident`]** say how to let them go with [`also`], so they're unloaded too.
//!
//! No limit (the default) admits everything. Models are still unloaded once they've been unused for
//! [`Config::idle`], and while Fusion is paused.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod child;
mod free;
pub use child::limit_pid;
pub use free::{also, footprint, give_back, let_go};

/// A mebibyte.
pub const MIB: u64 = 1 << 20;
/// A gibibyte.
pub const GIB: u64 = 1 << 30;

/// The environment variable a process Fusion starts reads its limit from (MiB), over the settings: a
/// transcription run gets what was free when it started.
pub const ENV: &str = "FUSION_MEMORY_LIMIT_MB";

/// What the owner set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes; 0: no limit.
    pub limit: u64,
    /// A model unused this long is unloaded, limit or not; zero: never.
    pub idle: Duration,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            limit: 0,
            idle: Duration::from_secs(10 * 60),
        }
    }
}

type Unload = Arc<dyn Fn() -> bool + Send + Sync>;

enum Hold {
    /// Work running now.
    Lease,
    /// A model kept loaded: `unload` lets it go (false: it's in use).
    Resident { last: Instant, unload: Unload },
}

struct Entry {
    what: String,
    bytes: u64,
    since: Instant,
    hold: Hold,
}

#[derive(Default)]
struct Book {
    config: Config,
    next: u64,
    entries: BTreeMap<u64, Entry>,
    /// Waiting for room: id -> (what, bytes, since).
    waiting: BTreeMap<u64, (String, u64, Instant)>,
    /// Refused lately (what -> bytes, when), so the flow's waiting items show why.
    refused: BTreeMap<String, (u64, Instant)>,
    /// The last measurement of the process tree (when, bytes).
    measured: Option<(Instant, u64)>,
}

/// Measures what the process tree holds now, in bytes.
pub type Probe = Box<dyn Fn() -> u64 + Send + Sync>;

/// One budget. The process has one ([`global`]); tests make their own.
pub struct Budget {
    book: Mutex<Book>,
    changed: Condvar,
    probe: Probe,
}

/// How long a measurement of the process tree is used before it's taken again.
const MEASURE_EVERY: Duration = Duration::from_millis(500);
/// Refusals shown in the status this long.
const REFUSED_FOR: Duration = Duration::from_secs(30);

fn lock(m: &Mutex<Book>) -> MutexGuard<'_, Book> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sizes for messages: `1.5 GB`, `300 MB`.
pub fn size(bytes: u64) -> String {
    if bytes >= GIB {
        format!("{:.1} GB", bytes as f64 / GIB as f64)
    } else {
        format!("{} MB", bytes.div_ceil(MIB))
    }
}

/// Why something can't have the memory it asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoRoom {
    pub what: String,
    pub need: u64,
    pub used: u64,
    pub limit: u64,
    /// It needs more than the whole limit: waiting won't help.
    pub too_big: bool,
}

impl NoRoom {
    pub fn free(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }
}

impl fmt::Display for NoRoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.too_big {
            write!(
                f,
                "{} needs about {}, more than Fusion's memory limit of {}. Raise the limit in Settings › \
                 Memory, or run it elsewhere: a remote model provider (Settings › AI), or a compute plugin \
                 (RunPod, AWS) for training.",
                self.what,
                size(self.need),
                size(self.limit)
            )
        } else {
            write!(
                f,
                "{} needs about {} and Fusion's memory limit of {} has {} free ({} in use). It runs once \
                 other work finishes; to start it now, free memory in Settings › Memory, raise the limit, or \
                 run it elsewhere: a remote model provider (Settings › AI), or a compute plugin (RunPod, AWS) \
                 for training.",
                self.what,
                size(self.need),
                size(self.limit),
                size(self.free()),
                size(self.used)
            )
        }
    }
}

impl std::error::Error for NoRoom {}

/// Room for work while it runs; given back when dropped.
pub struct Lease {
    budget: &'static Budget,
    id: u64,
    bytes: u64,
    live: bool,
}

impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Lease({}, {})", self.id, size(self.bytes))
    }
}

impl Lease {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Kept as a loaded model: it stays counted until the [`Resident`] is dropped, and `unload` is asked
    /// to let it go (dropping the `Resident`) when room is needed or it has been idle; it answers false
    /// while the model is in use.
    pub fn keep(mut self, unload: impl Fn() -> bool + Send + Sync + 'static) -> Resident {
        self.live = false;
        let mut b = lock(&self.budget.book);
        if let Some(e) = b.entries.get_mut(&self.id) {
            e.hold = Hold::Resident {
                last: Instant::now(),
                unload: Arc::new(unload),
            };
        }
        Resident {
            budget: self.budget,
            id: self.id,
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.live {
            self.budget.release(self.id);
        }
    }
}

/// A loaded model's place in the budget: dropped with the model.
pub struct Resident {
    budget: &'static Budget,
    id: u64,
}

impl fmt::Debug for Resident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Resident({})", self.id)
    }
}

impl Resident {
    /// It was just used (so it's the last to be unloaded).
    pub fn touch(&self) {
        let mut b = lock(&self.budget.book);
        if let Some(Entry {
            hold: Hold::Resident { last, .. },
            ..
        }) = b.entries.get_mut(&self.id)
        {
            *last = Instant::now();
        }
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        self.budget.release(self.id);
    }
}

impl Budget {
    /// A budget measuring the process tree with `probe`.
    pub fn new(probe: Probe) -> Budget {
        Budget {
            book: Mutex::new(Book::default()),
            changed: Condvar::new(),
            probe,
        }
    }

    pub fn configure(&self, config: Config) {
        lock(&self.book).config = config;
        self.changed.notify_all();
    }

    pub fn config(&self) -> Config {
        lock(&self.book).config
    }

    fn release(&self, id: u64) {
        let mut b = lock(&self.book);
        b.entries.remove(&id);
        b.measured = None;
        drop(b);
        self.changed.notify_all();
    }

    fn tracked(b: &Book) -> u64 {
        b.entries.values().map(|e| e.bytes).sum()
    }

    /// What the process tree holds (measured at most every [`MEASURE_EVERY`]).
    fn measure(&self, b: &mut Book) -> u64 {
        match b.measured {
            Some((at, bytes)) if at.elapsed() < MEASURE_EVERY => bytes,
            _ => {
                let bytes = (self.probe)();
                b.measured = Some((Instant::now(), bytes));
                bytes
            }
        }
    }

    fn used(&self, b: &mut Book) -> u64 {
        Self::tracked(b).max(self.measure(b))
    }

    fn insert(b: &mut Book, what: &str, bytes: u64) -> u64 {
        b.next += 1;
        let id = b.next;
        b.entries.insert(
            id,
            Entry {
                what: what.to_string(),
                bytes,
                since: Instant::now(),
                hold: Hold::Lease,
            },
        );
        b.refused.remove(what);
        id
    }

    /// Unload models nobody is using, least recently used first, until `enough` says so (or all of
    /// them). Called without the book's lock held: an unload drops its `Resident`, which takes it.
    fn evict(
        &self,
        mut enough: impl FnMut(&Budget) -> bool,
        old: &dyn Fn(Instant) -> bool,
    ) -> Vec<String> {
        let mut candidates: Vec<(Instant, u64, String, Unload)> = {
            let b = lock(&self.book);
            b.entries
                .iter()
                .filter_map(|(id, e)| match &e.hold {
                    Hold::Resident { last, unload } => {
                        Some((*last, *id, e.what.clone(), unload.clone()))
                    }
                    Hold::Lease => None,
                })
                .filter(|(last, ..)| old(*last))
                .collect()
        };
        candidates.sort_by_key(|c| (c.0, c.1));
        let mut gone = Vec::new();
        for (_, _, what, unload) in candidates {
            if enough(self) {
                break;
            }
            if unload() {
                gone.push(what);
                lock(&self.book).measured = None;
            }
        }
        gone
    }

    fn fits(&self, bytes: u64) -> bool {
        let mut b = lock(&self.book);
        let limit = b.config.limit;
        limit == 0 || self.used(&mut b).saturating_add(bytes) <= limit
    }

    /// Room for `bytes` for `what`, waiting up to `wait` for it (other work finishing, idle models
    /// unloaded); refused with why when there isn't any by then.
    pub fn admit(&'static self, what: &str, bytes: u64, wait: Duration) -> Result<Lease, NoRoom> {
        let deadline = Instant::now() + wait;
        let mut waiting: Option<u64> = None;
        loop {
            {
                let mut b = lock(&self.book);
                let limit = b.config.limit;
                let used = self.used(&mut b);
                let refuse = |b: &mut Book, used: u64, too_big: bool| {
                    b.refused.insert(what.to_string(), (bytes, Instant::now()));
                    NoRoom {
                        what: what.to_string(),
                        need: bytes,
                        used,
                        limit,
                        too_big,
                    }
                };
                if limit > 0 && bytes > limit {
                    if let Some(w) = waiting {
                        b.waiting.remove(&w);
                    }
                    return Err(refuse(&mut b, used, true));
                }
                if limit == 0 || used.saturating_add(bytes) <= limit {
                    if let Some(w) = waiting {
                        b.waiting.remove(&w);
                    }
                    let id = Self::insert(&mut b, what, bytes);
                    return Ok(Lease {
                        budget: self,
                        id,
                        bytes,
                        live: true,
                    });
                }
            }
            // no room: let idle models go first
            self.evict(|me| me.fits(bytes), &|_| true);
            if self.fits(bytes) {
                continue;
            }
            let mut b = lock(&self.book);
            let now = Instant::now();
            if now >= deadline {
                if let Some(w) = waiting {
                    b.waiting.remove(&w);
                }
                let used = self.used(&mut b);
                let limit = b.config.limit;
                b.refused.insert(what.to_string(), (bytes, now));
                return Err(NoRoom {
                    what: what.to_string(),
                    need: bytes,
                    used,
                    limit,
                    too_big: false,
                });
            }
            if waiting.is_none() {
                b.next += 1;
                let id = b.next;
                b.waiting.insert(id, (what.to_string(), bytes, now));
                waiting = Some(id);
            }
            // woken when something is given back; looked at again every half second anyway (memory
            // nobody registered comes and goes)
            let step = (deadline - now).min(Duration::from_millis(500));
            let (b, _) = self
                .changed
                .wait_timeout(b, step)
                .unwrap_or_else(PoisonError::into_inner);
            drop(b);
        }
    }

    /// Models unused for `older_than` (all unused ones when None) unloaded; their names.
    pub fn unload_idle(&self, older_than: Option<Duration>) -> Vec<String> {
        self.evict(|_| false, &|last| {
            older_than.is_none_or(|d| last.elapsed() >= d)
        })
    }

    /// The models kept now, by name.
    pub fn kept(&self) -> Vec<String> {
        lock(&self.book)
            .entries
            .values()
            .filter(|e| matches!(e.hold, Hold::Resident { .. }))
            .map(|e| e.what.clone())
            .collect()
    }

    /// What's free under the limit now (None: no limit).
    pub fn free(&self) -> Option<u64> {
        let mut b = lock(&self.book);
        let limit = b.config.limit;
        (limit > 0).then(|| limit.saturating_sub(self.used(&mut b)))
    }

    /// The limit a process that needs `least` gets: what's free now once models nobody uses have made room, and never
    /// under `least` (or two thirds of the limit). Its limit stays what it was at its start, so one started while
    /// everything here was in use would wait for room that never comes, long after there is plenty (None: no limit).
    pub fn share(&self, least: u64) -> Option<u64> {
        let limit = self.config().limit;
        if limit == 0 {
            return None;
        }
        let least = least.min(limit / 3 * 2);
        self.evict(|me| me.fits(least), &|_| true);
        self.free().map(|f| f.max(least))
    }

    /// The limit, what's in use, the models kept, the work running and waiting, what was refused lately.
    pub fn status(&self) -> Value {
        let mut b = lock(&self.book);
        let tracked = Self::tracked(&b);
        let measured = self.measure(&mut b);
        let used = tracked.max(measured);
        let mb = |x: u64| x.div_ceil(MIB);
        let mut models = Vec::new();
        let mut work = Vec::new();
        for e in b.entries.values() {
            match &e.hold {
                Hold::Resident { last, .. } => models.push(json!({
                    "name": e.what,
                    "mb": mb(e.bytes),
                    "idle_s": last.elapsed().as_secs(),
                    "loaded_s": e.since.elapsed().as_secs(),
                })),
                Hold::Lease => work.push(json!({
                    "name": e.what,
                    "mb": mb(e.bytes),
                    "running_s": e.since.elapsed().as_secs(),
                })),
            }
        }
        let waiting: Vec<Value> = b
            .waiting
            .values()
            .map(|(what, bytes, since)| {
                json!({"name": what, "mb": mb(*bytes), "waiting_s": since.elapsed().as_secs()})
            })
            .collect();
        b.refused.retain(|_, (_, at)| at.elapsed() < REFUSED_FOR);
        let refused: Vec<Value> = b
            .refused
            .iter()
            .map(|(what, (bytes, at))| {
                json!({"name": what, "mb": mb(*bytes), "ago_s": at.elapsed().as_secs()})
            })
            .collect();
        let c = b.config;
        json!({
            "limit_mb": mb(c.limit),
            "idle_minutes": c.idle.as_secs() / 60,
            "used_mb": mb(used),
            "registered_mb": mb(tracked),
            "process_mb": mb(measured),
            "free_mb": (c.limit > 0).then(|| mb(c.limit.saturating_sub(used))),
            "models": models,
            "running": work,
            "waiting": waiting,
            "refused": refused,
        })
    }
}

/// The process tree's resident memory: this process and every process under it.
pub fn process_tree() -> u64 {
    sum_tree(|_, resident| resident)
}

/// `each` of this process and every process under it (its pid, its resident memory), added up.
pub(crate) fn sum_tree(each: impl Fn(u32, u64) -> u64) -> u64 {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    static SYS: LazyLock<Mutex<Option<System>>> = LazyLock::new(|| Mutex::new(System::new().ok()));
    let mut sys = SYS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(sys) = sys.as_mut() else {
        return 0;
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    let Ok(me) = sysinfo::get_current_pid() else {
        return 0;
    };
    let procs = sys.processes();
    let mut found = vec![me];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        found.extend(
            procs
                .iter()
                .filter(|(_, p)| p.parent() == Some(parent) && p.thread_kind().is_none())
                .map(|(pid, _)| *pid),
        );
        i += 1;
    }
    found
        .iter()
        .filter_map(|pid| procs.get(pid).map(|p| each(pid.as_u32(), p.memory())))
        .sum()
}

/// The computer's memory, in bytes.
pub fn total_memory() -> u64 {
    let Ok(mut sys) = sysinfo::System::new() else {
        return 0;
    };
    sys.refresh_memory();
    sys.total_memory()
}

static GLOBAL: LazyLock<Budget> = LazyLock::new(|| Budget::new(Box::new(process_tree)));

/// The process's budget.
pub fn global() -> &'static Budget {
    &GLOBAL
}

/// Set the limit, and start unloading idle models.
pub fn configure(config: Config) {
    GLOBAL.configure(config);
    if !config.idle.is_zero() {
        start_idle_unloader();
    }
}

fn start_idle_unloader() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("memory-idle".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    let c = GLOBAL.config();
                    if c.idle.is_zero() {
                        continue;
                    }
                    let gone = let_go(c.idle);
                    for m in &gone {
                        eprintln!(
                            "fusion: unloaded {m} (unused for {} min)",
                            c.idle.as_secs() / 60
                        );
                    }
                    if !gone.is_empty() {
                        give_back();
                    }
                }
            });
    });
}

/// [`Budget::admit`] on the process's budget.
pub fn admit(what: &str, bytes: u64, wait: Duration) -> Result<Lease, NoRoom> {
    GLOBAL.admit(what, bytes, wait)
}

/// Room now or not at all (idle models are still unloaded to make it).
pub fn try_admit(what: &str, bytes: u64) -> Result<Lease, NoRoom> {
    GLOBAL.admit(what, bytes, Duration::ZERO)
}

/// The limit a process Fusion starts gets: what's free now, at least 256 MB (None: no limit).
pub fn share_for_child() -> Option<u64> {
    GLOBAL.free().map(|f| f.max(256 * MIB))
}

/// The limit a process that needs at least `least` gets ([`Budget::share`]).
pub fn share_with(least: u64) -> Option<u64> {
    GLOBAL.share(least)
}

/// The limit this process was given by the one that started it ([`ENV`]), if any.
pub fn from_env() -> Option<u64> {
    std::env::var(ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|mb| mb.saturating_mul(MIB))
}

/// What a model file takes once loaded: its size, a fifth more for its working buffers, and `extra`.
pub fn model_size(path: &std::path::Path, extra: u64) -> u64 {
    let file = std::fs::metadata(path).map_or(0, |m| m.len());
    file + file / 5 + extra
}

#[cfg(test)]
mod tests;
