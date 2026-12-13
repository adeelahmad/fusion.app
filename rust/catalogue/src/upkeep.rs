//! pytts/upkeep.py: upkeep a page asks for but shouldn't wait on (collections brought up to date,
//! notes indexed for search, the activity log), on the store's second connection, waited for only
//! briefly: when another process holds the write lock, the wait happens there.
//!
//! An asyncio task in the original is a thread here, running from the moment it's made. Where the
//! original can only see a task done once the event loop has run it, so can this: a task made by the
//! call that looks at it (with no time to wait) is never yet done.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::store::Store;

/// What a task's work can ask: whether it was cancelled, and a sleep that ends when it is.
#[derive(Clone, Default)]
pub struct Cancel(Arc<(Mutex<bool>, Condvar)>);

impl Cancel {
    pub fn cancelled(&self) -> bool {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.0.1.notify_all();
    }

    /// `await asyncio.sleep(seconds)`: Err (CancelledError) when the task is cancelled meanwhile.
    pub fn sleep(&self, seconds: f64) -> Result<()> {
        let until = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        let mut flag = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *flag {
                return Err(cancelled());
            }
            let now = Instant::now();
            if now >= until {
                return Ok(());
            }
            flag = self
                .0
                .1
                .wait_timeout(flag, until - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

fn cancelled() -> PyError {
    PyError::new("asyncio.CancelledError", "")
}

/// Work done on the side connection.
pub type Work = Box<dyn FnOnce(&Store, &Cancel) -> Result<Py> + Send + 'static>;

#[derive(Clone)]
enum Outcome {
    Running,
    Done(std::result::Result<Py, PyError>),
}

/// A task: its outcome once its thread is through, and the way to cancel it.
pub struct Task {
    outcome: Mutex<Outcome>,
    finished: Condvar,
    cancel: Cancel,
    was_cancelled: AtomicBool,
}

impl Task {
    fn outcome(&self) -> MutexGuard<'_, Outcome> {
        self.outcome.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn done(&self) -> bool {
        !matches!(*self.outcome(), Outcome::Running)
    }

    /// `t.done() and not t.cancelled() and t.exception() is None`.
    fn succeeded(&self) -> bool {
        matches!(*self.outcome(), Outcome::Done(Ok(_)))
            && !self.was_cancelled.load(Ordering::Relaxed)
    }

    /// Waits up to `seconds` for it to finish: None when it hasn't.
    fn wait(&self, seconds: Option<f64>) -> Option<std::result::Result<Py, PyError>> {
        let until = seconds.map(|s| Instant::now() + Duration::from_secs_f64(s.max(0.0)));
        let mut g = self.outcome();
        loop {
            if let Outcome::Done(r) = &*g {
                return Some(r.clone());
            }
            match until {
                None => g = self.finished.wait(g).unwrap_or_else(|e| e.into_inner()),
                Some(until) => {
                    let now = Instant::now();
                    if now >= until {
                        return None;
                    }
                    g = self
                        .finished
                        .wait_timeout(g, until - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        }
    }

    fn cancel(&self) {
        if !self.done() {
            self.was_cancelled.store(true, Ordering::Relaxed);
            self.cancel.set();
        }
    }
}

#[derive(Default)]
struct Registry {
    running: HashMap<u64, Vec<(String, Arc<Task>)>>,
    loose: HashMap<u64, Vec<Arc<Task>>>,
    stuck: HashMap<u64, Vec<Arc<Task>>>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut g = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Registry::default))
}

/// `_on_side`: the work on the side store; a failure rolls back what it left open there.
fn start(store: &Arc<Store>, work: Work) -> Arc<Task> {
    let task = Arc::new(Task {
        outcome: Mutex::new(Outcome::Running),
        finished: Condvar::new(),
        cancel: Cancel::default(),
        was_cancelled: AtomicBool::new(false),
    });
    let (t, store) = (task.clone(), store.clone());
    std::thread::spawn(move || {
        let result = (|| {
            if t.cancel.cancelled() {
                return Err(cancelled());
            }
            let side = store.side()?;
            match work(&side, &t.cancel) {
                Ok(v) => Ok(v),
                Err(e) => {
                    let _ = side.with(|db| db.rollback());
                    Err(e)
                }
            }
        })();
        *t.outcome() = Outcome::Done(result);
        t.finished.notify_all();
    });
    task
}

/// `_wait`: up to `wait` seconds (none while earlier upkeep still waits for the lock); true when the
/// work finished.
fn wait_for(store: &Store, t: &Arc<Task>, wait: f64, new: bool) -> bool {
    let busy = registry(|r| {
        let stuck = r.stuck.entry(store.id).or_default();
        stuck.retain(|x| !x.done());
        !stuck.is_empty()
    });
    let wait = if busy { 0.0 } else { wait };
    if wait <= 0.0 || wait.is_nan() {
        return !new && t.succeeded();
    }
    match t.wait(Some(wait)) {
        Some(Ok(_)) => !t.was_cancelled.load(Ordering::Relaxed),
        Some(Err(_)) => false,
        None => {
            registry(|r| r.stuck.entry(store.id).or_default().push(t.clone()));
            false
        }
    }
}

/// `soon(store, name, work, wait)`: one at a time per name and store; true when it finished.
pub fn soon(store: &Arc<Store>, name: &str, work: Work, wait: f64) -> bool {
    let existing = registry(|r| {
        r.running
            .entry(store.id)
            .or_default()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.clone())
    });
    let (t, new) = match existing {
        Some(t) if !t.done() => (t, false),
        _ => {
            let t = start(store, work);
            registry(|r| {
                let tasks = r.running.entry(store.id).or_default();
                match tasks.iter_mut().find(|(n, _)| n == name) {
                    Some(slot) => slot.1 = t.clone(),
                    None => tasks.push((name.to_string(), t.clone())),
                }
            });
            (t, true)
        }
    };
    wait_for(store, &t, wait, new)
}

/// `side_task(store, work, wait)`: work on its own (each call runs); true when it finished.
pub fn side_task(store: &Arc<Store>, work: Work, wait: f64) -> bool {
    let t = start(store, work);
    registry(|r| {
        let pending = r.loose.entry(store.id).or_default();
        pending.retain(|x| !x.done());
        pending.push(t.clone());
    });
    wait_for(store, &t, wait, true)
}

/// `settle(store, timeout)`: before the store closes, its upkeep let finish (a little while), then
/// what's left cancelled.
pub fn settle(store: &Store, timeout: f64) {
    let left: Vec<Arc<Task>> = registry(|r| {
        r.stuck.remove(&store.id);
        let mut left: Vec<Arc<Task>> = r
            .running
            .remove(&store.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        left.extend(r.loose.remove(&store.id).unwrap_or_default());
        left.retain(|t| !t.done());
        left
    });
    if left.is_empty() {
        return;
    }
    let until = Instant::now()
        + Duration::from_secs_f64(if timeout.is_nan() {
            0.0
        } else {
            timeout.max(0.0)
        });
    let mut all = true;
    for t in &left {
        let rest = until
            .saturating_duration_since(Instant::now())
            .as_secs_f64();
        if t.wait(Some(rest)).is_none() {
            all = false;
            break;
        }
    }
    if !all {
        // cancelled, and waited for as the original's wait_for waits for the cancellation
        for t in &left {
            t.cancel();
        }
        for t in &left {
            t.wait(None);
        }
    }
}
