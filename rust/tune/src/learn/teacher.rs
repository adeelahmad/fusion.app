//! A model another part of Fusion teaches, in the learning loop like the rest (ADR-184).
//!
//! The loop knows when to learn, freezes what it learns from, judges, switches and rolls back. How a model is taught
//! is the [`Teacher`]'s: the part of the app that owns the model gives one at start-up ([`set`]) and its loop is
//! there; without one it isn't. There are two: the model
//! behind Ask ([`Loop::Ask`]) and the one that uses the computer ([`Loop::Agent`], ADR-216).
//!
//! A training may take longer than a night: a teacher told to stop says [`Taught::Paused`], and the same run carries
//! on where it was the next time ([`Job::going_on`]).

use std::cell::Cell;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, TryLockError};
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::Api;
use serde_json::json;

use super::{Loop, Run, decide_on, end, more, put, settings};
use crate::store::value_error;

/// What a training is asked to do.
pub struct Job<'a> {
    /// The frozen version of [`Teacher::dataset`] to learn from.
    pub version: Option<i64>,
    /// The training to carry on with: what [`Taught::Paused`] or [`Taught::Done`] named. One that is done already
    /// answers `Done` again at once.
    pub going_on: Option<String>,
    /// Looked at between steps: true, and the training puts away what it has and answers [`Taught::Paused`].
    pub stop: &'a dyn Fn() -> bool,
    /// Told how far it is, in words for the person ("120 of 1516 steps"), as often as it likes.
    pub far: &'a dyn Fn(&str),
}

/// How often how far a training is gets written down, at most.
const TOLD_EVERY: Duration = Duration::from_secs(10);

/// How a training went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taught {
    /// Trained: its name, for [`Teacher::score`] and [`Teacher::switch`]. Nothing uses it yet.
    Done(String),
    /// Stopped on the way, kept so far under `name`; `note` says how far it is, for the person.
    Paused { name: String, note: String },
}

/// How one model learns. Every method is called off the async runtime and may block.
pub trait Teacher: Send + Sync {
    /// The dataset it learns from; its draft is frozen before each training.
    fn dataset(&self) -> &'static str;
    /// How many examples there are to learn from (they only grow: new ones are counted from the last training).
    fn corrections(&self, st: &Store, home: &Path) -> Result<i64>;
    /// Why it can't train now, in words for the person; None when it can.
    fn ready(&self, st: &Store, home: &Path) -> Option<String>;
    /// More examples made by itself from what is new in the library, before a night's training: how many. `stop` is
    /// looked at between two of them. What people did stays what a model is judged by.
    fn gather(&self, st: &Store, home: &Path, stop: &dyn Fn() -> bool) -> Result<usize> {
        let _ = (st, home, stop);
        Ok(0)
    }
    /// Whether it has examples of its own to practise on, so that it can be taught, when asked to, before there's
    /// anything of the person's.
    fn practises(&self) -> bool {
        false
    }
    fn train(&self, st: &Store, home: &Path, job: &Job) -> Result<Taught>;
    /// The model `name` (None: as it comes) on the version's held-out examples: a score from 0 to 1 for each, always
    /// in the same order. Told to stop, it gives fewer.
    fn score(
        &self,
        st: &Store,
        home: &Path,
        name: Option<&str>,
        version: Option<i64>,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<f64>>;
    /// What is used now (None: the model as it comes).
    fn in_use(&self, home: &Path) -> Option<String>;
    fn switch(&self, st: &Store, home: &Path, name: Option<&str>) -> Result<()>;
}

/// The fewest held-out examples a model is judged by.
pub const LEAST_HELD: usize = 5;

type Given = RwLock<Option<Arc<dyn Teacher>>>;
static ASK: Given = RwLock::new(None);
static AGENT: Given = RwLock::new(None);

fn given(lp: Loop) -> Option<&'static Given> {
    match lp {
        Loop::Ask => Some(&ASK),
        Loop::Agent => Some(&AGENT),
        _ => None,
    }
}

/// One long training at a time; the loops' own lock is free meanwhile.
static BUSY: Mutex<()> = Mutex::new(());

/// The teacher of a loop, given at start-up (None: taken away, for tests).
pub fn set(lp: Loop, teacher: Option<Arc<dyn Teacher>>) -> Result<()> {
    let Some(at) = given(lp) else {
        return Err(value_error(format!(
            "the {} loop has its own way to learn",
            lp.name()
        )));
    };
    *at.write().unwrap_or_else(PoisonError::into_inner) = teacher;
    Ok(())
}

/// The teacher of a loop, when it has one.
pub fn of(lp: Loop) -> Option<Arc<dyn Teacher>> {
    given(lp)?
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub(super) fn needed(lp: Loop) -> Result<Arc<dyn Teacher>> {
    of(lp).ok_or_else(|| value_error(format!("{} can't be taught here", lp.title())))
}

fn try_busy() -> Option<MutexGuard<'static, ()>> {
    match BUSY.try_lock() {
        Ok(g) => Some(g),
        Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// A training begun or carried on, then judged: the run as it is after. With `apart` it goes on in a thread of its
/// own and the run comes back as it is now (a page's press doesn't wait hours for its answer).
pub(super) fn go(
    st: &Store,
    home: &Path,
    lp: Loop,
    r: Run,
    by_night: bool,
    apart: bool,
    api: Option<&Arc<Api>>,
) -> Result<Run> {
    if let (true, Some(api)) = (apart, api) {
        let Some(free) = try_busy() else { return Ok(r) };
        drop(free);
        let (api, home, run) = (api.clone(), home.to_path_buf(), r.clone());
        std::thread::Builder::new()
            .name("teaching".into())
            .spawn(move || {
                let _work = fusion_reads::rest::begin("teaching a model");
                let done = api
                    .store()
                    .and_then(|st| on(&st, &home, lp, run, by_night, Some(&api)));
                if let Err(e) = done {
                    log::warn!("learning: the {} loop: {}", lp.name(), e.message);
                }
            })
            .map_err(|e| value_error(format!("the training couldn't start: {e}")))?;
        return Ok(r);
    }
    on(st, home, lp, r, by_night, api)
}

fn on(
    st: &Store,
    home: &Path,
    lp: Loop,
    r: Run,
    by_night: bool,
    api: Option<&Arc<Api>>,
) -> Result<Run> {
    let Some(_one) = try_busy() else {
        return Ok(r);
    };
    let started = r.clone();
    match teach(st, home, lp, r, by_night, api) {
        Ok(r) => Ok(r),
        Err(e) => end(st, started, "failed", e.message),
    }
}

fn teach(
    st: &Store,
    home: &Path,
    lp: Loop,
    mut r: Run,
    by_night: bool,
    api: Option<&Arc<Api>>,
) -> Result<Run> {
    let teacher = needed(lp)?;
    let stop = || super::stopping(by_night);
    // how far it is, on the run where the pages look, now and then
    let (going, told) = (r.clone(), Cell::new(None::<Instant>));
    let far = |note: &str| {
        if told.get().is_some_and(|t| t.elapsed() < TOLD_EVERY) {
            return;
        }
        told.set(Some(Instant::now()));
        let now = Run {
            note: Some(note.into()),
            ..going.clone()
        };
        if let Err(e) = put(st, &now) {
            log::warn!("learning: how far it is wasn't written: {}", e.message);
        }
    };
    let job = Job {
        version: r.version,
        going_on: r.candidate.clone(),
        stop: &stop,
        far: &far,
    };
    let paused = |mut r: Run, note: String| -> Result<Run> {
        r.note = Some(note);
        r.id = put(st, &r)?;
        Ok(r)
    };
    let name = match teacher.train(st, home, &job)? {
        Taught::Done(name) => name,
        Taught::Paused { name, note } => {
            r.candidate = Some(name);
            return paused(r, note);
        }
    };
    r.candidate = Some(name.clone());
    // the model as it comes, what is in use and the new one, on the same held-out examples
    let waits = "trained; it's judged the next time there's room for it";
    let base = teacher.score(st, home, None, r.version, &stop)?;
    if stop() {
        return paused(r, waits.into());
    }
    let using = teacher.in_use(home);
    let current = match using.as_deref() {
        Some(n) => teacher.score(st, home, Some(n), r.version, &stop)?,
        None => base.clone(),
    };
    if stop() {
        return paused(r, waits.into());
    }
    let cand = teacher.score(st, home, Some(&name), r.version, &stop)?;
    if stop() {
        return paused(r, waits.into());
    }
    if cand.len() < LEAST_HELD || current.len() != cand.len() || base.len() != cand.len() {
        return Err(value_error(format!(
            "{name} is trained, but there are too few held-out examples to judge it by ({}, at least {LEAST_HELD})",
            cand.len().min(current.len()).min(base.len())
        )));
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (b, c, n) = (mean(&base), mean(&current), mean(&cand));
    let judged = more::Judged {
        candidate: name,
        base: Some(b),
        current: Some(c),
        cand: Some(n),
        report: json!({"report": {"metric": lp.metric(), "before": b, "current": c, "after": n,
                                  "held_out": cand.len()},
                       "sure": crate::eval::sure(&current, &cand)}),
        ..more::Judged::default()
    };
    r.current = Some(using.unwrap_or_default());
    let _turns = super::turn_lock()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let s = settings(st, lp)?;
    decide_on(st, home, lp, &s, judged.into_run(r), by_night, api)
}
