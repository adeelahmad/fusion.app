//! pytts/llmgate.py: every call to the AI from this process goes through one gate: how many at once
//! (ai_concurrent) and a minute (ai_per_minute), in order of who's waiting (someone waiting, work
//! started from a page, work running on its own); a call that fails in a way trying again can mend
//! (busy, rate-limited, unreachable, cut off, too slow) waits and tries again, longer each time, up
//! to ai_retries times (or without end: ai_retry_forever); one that can't succeed fails at once.
//! While a call waits, the job it's part of hears so; a cancelled job's call stops waiting.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use fusion_config::Settings;
use pycompat::Py;

use crate::llm::LlmError;
use crate::py::{dict, float, int, s};

pub fn priority(name: &str) -> u8 {
    match name {
        "interactive" => 0,
        "background" => 2,
        _ => 1,
    }
}

fn priority_name(p: u8) -> &'static str {
    match p {
        0 => "someone's waiting",
        1 => "started from a page",
        2 => "in the background",
        _ => "",
    }
}

/// Who's asking (set for a job's thread): what for, how urgent, where to tell.
#[derive(Default)]
pub struct Caller {
    /// What for (a job may name it better once it knows: `caller.what = ...`).
    pub what: Mutex<String>,
    pub priority: String,
    /// Events for the job (callable from any thread).
    pub note: Option<Box<dyn Fn(Py) + Send + Sync>>,
    pub cancelled: AtomicBool,
    /// Tries again at most this often, whatever's set (a connection test: 0).
    pub retries: Option<u32>,
}

/// The callers whose call waits because Fusion is paused (by address: each is alive while its call waits).
static HELD: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Whether this caller's AI call is waiting for the pause to end.
pub fn held(c: &Arc<Caller>) -> bool {
    let at = Arc::as_ptr(c) as usize;
    HELD.lock().unwrap_or_else(|e| e.into_inner()).contains(&at)
}

/// Marks a caller as waiting for the pause to end, until it's dropped.
struct Hold(usize);

impl Hold {
    fn of(c: Option<&Arc<Caller>>) -> Option<Hold> {
        let at = Arc::as_ptr(c?) as usize;
        HELD.lock().unwrap_or_else(|e| e.into_inner()).push(at);
        Some(Hold(at))
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut all = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = all.iter().position(|a| *a == self.0) {
            all.swap_remove(i);
        }
    }
}

thread_local! {
    static CALLER: RefCell<Option<Arc<Caller>>> = const { RefCell::new(None) };
}

/// `CALLER.set(caller)` for this thread (a job's work, and the threads it starts).
pub fn set_caller(c: Option<Arc<Caller>>) {
    CALLER.with(|x| *x.borrow_mut() = c);
}

impl Caller {
    pub fn what(&self) -> String {
        self.what.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_what(&self, what: &str) {
        *self.what.lock().unwrap_or_else(|e| e.into_inner()) = what.to_string();
    }
}

pub fn caller() -> Option<Arc<Caller>> {
    CALLER.with(|x| x.borrow().clone())
}

#[derive(Debug, Clone)]
struct Ticket {
    id: u64,
    what: String,
    kind: String,
    priority: u8,
    queued: f64,
    state: String,
    started: f64,
    tries: u32,
    next_try: f64,
    error: String,
}

impl Ticket {
    fn view(&self) -> Py {
        dict([
            ("id", int(self.id as i64)),
            ("what", s(self.what.clone())),
            ("kind", s(self.kind.clone())),
            ("priority", s(priority_name(self.priority))),
            ("state", s(self.state.clone())),
            ("queued", float(self.queued)),
            (
                "started",
                if self.started != 0.0 {
                    float(self.started)
                } else {
                    Py::None
                },
            ),
            ("tries", int(i64::from(self.tries))),
            (
                "next_try",
                if self.next_try != 0.0 {
                    float(self.next_try)
                } else {
                    Py::None
                },
            ),
            ("error", s(self.error.clone())),
        ])
    }
}

struct State {
    waiting: Vec<Ticket>,
    running: HashMap<u64, Ticket>,
    retrying: HashMap<u64, Ticket>,
    /// A wait to try again cut short (Try now), or a call cancelled from the System page.
    now: HashMap<u64, bool>,
    cancelled: HashMap<u64, bool>,
    starts: VecDeque<Instant>,
    next_id: u64,
    concurrent: usize,
    per_minute: usize,
    retries: u32,
    forever: bool,
    backoff_max: f64,
    call_timeout: f64,
    paused: bool,
    done: u64,
    failed: u64,
    retried: u64,
    recent: VecDeque<Py>,
}

pub struct Gate {
    st: Mutex<State>,
    cv: Condvar,
}

pub static GATE: LazyLock<Gate> = LazyLock::new(|| Gate {
    st: Mutex::new(State {
        waiting: Vec::new(),
        running: HashMap::new(),
        retrying: HashMap::new(),
        now: HashMap::new(),
        cancelled: HashMap::new(),
        starts: VecDeque::new(),
        next_id: 1,
        concurrent: 2,
        per_minute: 0,
        retries: 5,
        forever: false,
        backoff_max: 300.0,
        call_timeout: 900.0,
        paused: false,
        done: 0,
        failed: 0,
        retried: 0,
        recent: VecDeque::new(),
    }),
    cv: Condvar::new(),
});

fn now() -> f64 {
    crate::graph::now()
}

fn setting_f(cfg: &Settings, name: &str, default: f64) -> f64 {
    let v = cfg.get(name);
    if matches!(v, Py::None) {
        return default;
    }
    crate::py::py_float(v).unwrap_or(default)
}

impl Gate {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `configure(cfg)`: the limits and retries as they're set now.
    pub fn configure(&self, cfg: &Settings) {
        let mut g = self.lock();
        g.concurrent = setting_f(cfg, "ai_concurrent", 2.0).max(0.0) as usize;
        g.per_minute = setting_f(cfg, "ai_per_minute", 0.0).max(0.0) as usize;
        g.retries = setting_f(cfg, "ai_retries", 5.0).max(0.0) as u32;
        g.forever = cfg.get("ai_retry_forever").truthy();
        g.backoff_max = setting_f(cfg, "ai_backoff_max", 300.0).max(0.01);
        g.call_timeout = setting_f(cfg, "ai_call_timeout", 900.0).max(0.0);
        self.cv.notify_all();
    }

    pub fn call_timeout(&self) -> f64 {
        self.lock().call_timeout
    }

    /// `run(fn, what, kind, on_retry)`: `once` makes the call; errors that can be mended are tried
    /// again.
    pub fn run<T>(
        &self,
        mut once: impl FnMut() -> Result<T, LlmError>,
        what: &str,
        kind: &str,
        mut on_retry: Option<&mut dyn FnMut()>,
    ) -> Result<T, LlmError> {
        let c = caller();
        let base = c.as_ref().map(|c| c.what()).unwrap_or_default();
        let name = if !base.is_empty() && !what.is_empty() {
            format!("{base}: {what}")
        } else if !base.is_empty() {
            base
        } else if !what.is_empty() {
            what.to_string()
        } else if kind == "chat" {
            "an answer".into()
        } else {
            "embeddings".into()
        };
        let prio = priority(c.as_ref().map_or("normal", |c| c.priority.as_str()));
        let id = {
            let mut g = self.lock();
            let id = g.next_id;
            g.next_id += 1;
            id
        };
        let mut t = Ticket {
            id,
            what: name,
            kind: kind.into(),
            priority: prio,
            queued: now(),
            state: "waiting".into(),
            started: 0.0,
            tries: 0,
            next_try: 0.0,
            error: String::new(),
        };
        let began = Instant::now();
        loop {
            if let Err(e) = self.enter(&mut t, c.as_ref()) {
                self.finished(&t, began, "cancelled");
                return Err(e);
            }
            match once() {
                Ok(out) => {
                    self.leave(&t);
                    self.finished(&t, began, "");
                    return Ok(out);
                }
                Err(e) => {
                    self.leave(&t);
                    if !e.retryable {
                        self.finished(&t, began, &e.message);
                        return Err(e);
                    }
                    t.tries += 1;
                    let own = c.as_ref().and_then(|c| c.retries);
                    let (retries, forever) = {
                        let g = self.lock();
                        (g.retries, g.forever)
                    };
                    if let Some(own) = own {
                        if t.tries > own {
                            self.finished(&t, began, &e.message);
                            return Err(e);
                        }
                    } else if !forever && t.tries > retries {
                        let err = LlmError {
                            message: format!(
                                "{} - gave up after {} {} (ai_retries: {retries}; ai_retry_forever keeps trying)",
                                e.message,
                                t.tries,
                                if t.tries == 1 { "try" } else { "tries" }
                            ),
                            status: e.status,
                            ..LlmError::default()
                        };
                        self.finished(&t, began, &err.message);
                        return Err(err);
                    }
                    if let Some(f) = on_retry.as_mut() {
                        f();
                    }
                    if let Err(x) = self.back_off(&mut t, &e, c.as_ref()) {
                        self.finished(&t, began, "cancelled");
                        return Err(x);
                    }
                }
            }
        }
    }

    fn is_cancelled(&self, g: &State, t: &Ticket, c: Option<&Arc<Caller>>) -> bool {
        c.is_some_and(|c| c.cancelled.load(Ordering::Relaxed))
            || g.cancelled.get(&t.id).copied().unwrap_or(false)
    }

    fn note(c: Option<&Arc<Caller>>, ev: Py) {
        if let Some(n) = c.and_then(|c| c.note.as_ref()) {
            n(ev);
        }
    }

    fn rate_wait(g: &mut State) -> f64 {
        if g.per_minute == 0 {
            return 0.0;
        }
        let now = Instant::now();
        while g
            .starts
            .front()
            .is_some_and(|s| now.duration_since(*s).as_secs_f64() >= 60.0)
        {
            g.starts.pop_front();
        }
        if g.starts.len() < g.per_minute {
            0.0
        } else {
            60.0 - now.duration_since(g.starts[0]).as_secs_f64()
        }
    }

    fn enter(&self, t: &mut Ticket, c: Option<&Arc<Caller>>) -> Result<(), LlmError> {
        let mut told: Option<(String, usize, usize)> = None;
        let mut holding: Option<Hold> = None;
        let mut g = self.lock();
        t.state = "waiting".into();
        t.next_try = 0.0;
        g.waiting.push(t.clone());
        loop {
            if self.is_cancelled(&g, t, c) {
                g.waiting.retain(|x| x.id != t.id);
                self.cv.notify_all();
                return Err(LlmError::new("cancelled"));
            }
            let ahead = g
                .waiting
                .iter()
                .filter(|o| (o.priority, o.id) < (t.priority, t.id))
                .count();
            let room = g.concurrent == 0 || g.running.len() < g.concurrent;
            let rate = Self::rate_wait(&mut g);
            let held = g.paused && t.priority > 0;
            if held != holding.is_some() {
                holding = if held { Hold::of(c) } else { None };
            }
            if !held && ahead == 0 && room && rate <= 0.0 {
                g.waiting.retain(|x| x.id != t.id);
                t.state = "running".into();
                t.started = now();
                g.running.insert(t.id, t.clone());
                g.starts.push_back(Instant::now());
                return Ok(());
            }
            let why = (
                if held {
                    "paused"
                } else if ahead > 0 || !room {
                    "ahead"
                } else {
                    "rate"
                }
                .to_string(),
                ahead,
                g.running.len(),
            );
            if told.as_ref() != Some(&why) {
                told = Some(why);
                let ev = dict([
                    ("type", s("ai.waiting")),
                    ("ahead", int(ahead as i64)),
                    ("going", int(g.running.len() as i64)),
                    ("paused", Py::Bool(held)),
                    ("rate", Py::Bool(rate > 0.0)),
                    ("per_minute", int(g.per_minute as i64)),
                ]);
                drop(g);
                Self::note(c, ev);
                g = self.lock();
                continue;
            }
            let wait = if rate > 0.0 { rate.min(1.0) } else { 1.0 };
            g = self
                .cv
                .wait_timeout(g, Duration::from_secs_f64(wait.max(0.001)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn leave(&self, t: &Ticket) {
        let mut g = self.lock();
        g.running.remove(&t.id);
        self.cv.notify_all();
    }

    fn back_off(
        &self,
        t: &mut Ticket,
        e: &LlmError,
        c: Option<&Arc<Caller>>,
    ) -> Result<(), LlmError> {
        let (backoff_max, forever, retries) = {
            let g = self.lock();
            (g.backoff_max, g.forever, g.retries)
        };
        let wait = match e.retry_after.filter(|x| *x != 0.0) {
            Some(asked) => asked.min(3600.0), // (as long as the server asks, within reason)
            None => {
                backoff_max.min(2.0 * 2f64.powi(t.tries as i32 - 1))
                    * (0.85 + fastrand::f64() * 0.3)
            }
        };
        {
            let mut g = self.lock();
            t.state = "retrying".into();
            t.error = e.message.clone();
            t.next_try = now() + wait;
            g.retrying.insert(t.id, t.clone());
            g.retried += 1;
        }
        let of = if forever {
            String::new()
        } else {
            format!(" of {}", retries + 1)
        };
        crate::logs::info(&format!(
            "AI: {}: {} - trying again in {wait:.0} s (try {}{of})",
            t.what,
            e.message,
            t.tries + 1
        ));
        Self::note(
            c,
            dict([
                ("type", s("ai.retry")),
                ("in", int(wait.round() as i64)),
                ("try", int(i64::from(t.tries + 1))),
                (
                    "of",
                    if forever {
                        Py::None
                    } else {
                        int(i64::from(retries + 1))
                    },
                ),
                ("why", s(e.message.chars().take(200).collect::<String>())),
            ]),
        );
        let end = Instant::now() + Duration::from_secs_f64(wait.max(0.0));
        let mut g = self.lock();
        let out = loop {
            if g.now.remove(&t.id).unwrap_or(false) {
                break Ok(());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Ok(());
            }
            if self.is_cancelled(&g, t, c) {
                break Err(LlmError::new("cancelled"));
            }
            g = self
                .cv
                .wait_timeout(g, left.min(Duration::from_secs(1)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        };
        g.retrying.remove(&t.id);
        out
    }

    fn finished(&self, t: &Ticket, began: Instant, error: &str) {
        let mut g = self.lock();
        if error.is_empty() {
            g.done += 1;
        } else {
            g.failed += 1;
        }
        g.cancelled.remove(&t.id);
        g.recent.push_front(dict([
            ("what", s(t.what.clone())),
            ("kind", s(t.kind.clone())),
            ("at", float(now())),
            (
                "took",
                float(pycompat::round_float(began.elapsed().as_secs_f64(), 1)),
            ),
            ("tries", int(i64::from(t.tries + 1))),
            ("error", s(error.chars().take(300).collect::<String>())),
        ]));
        g.recent.truncate(40);
    }

    /// `try_now(ticket)`: the waits to try again cut short (one, or all); how many.
    pub fn try_now(&self, ticket: Option<u64>) -> usize {
        let mut g = self.lock();
        let ids: Vec<u64> = g
            .retrying
            .keys()
            .copied()
            .filter(|x| ticket.is_none_or(|t| t == *x))
            .collect();
        for id in &ids {
            g.now.insert(*id, true);
        }
        self.cv.notify_all();
        ids.len()
    }

    /// `cancel(ticket)`: a call still waiting (its turn, or to try again) stops waiting.
    pub fn cancel(&self, ticket: u64) -> bool {
        let mut g = self.lock();
        let found = g.waiting.iter().any(|t| t.id == ticket) || g.retrying.contains_key(&ticket);
        if found {
            g.cancelled.insert(ticket, true);
            g.now.insert(ticket, true);
            self.cv.notify_all();
        }
        found
    }

    /// Calls being answered now.
    pub fn answering(&self) -> usize {
        self.lock().running.len()
    }

    pub fn pause(&self, on: bool) {
        let mut g = self.lock();
        g.paused = on;
        self.cv.notify_all();
    }

    pub fn view(&self) -> Py {
        let g = self.lock();
        let mut waiting = g.waiting.clone();
        waiting.sort_by_key(|t| (t.priority, t.id));
        let mut retrying: Vec<Ticket> = g.retrying.values().cloned().collect();
        retrying.sort_by(|a, b| a.next_try.total_cmp(&b.next_try));
        let now_i = Instant::now();
        dict([
            ("concurrent", int(g.concurrent as i64)),
            ("per_minute", int(g.per_minute as i64)),
            ("retries", int(i64::from(g.retries))),
            ("forever", Py::Bool(g.forever)),
            ("backoff_max", float(g.backoff_max)),
            ("call_timeout", float(g.call_timeout)),
            ("paused", Py::Bool(g.paused)),
            (
                "running",
                Py::List(g.running.values().map(Ticket::view).collect()),
            ),
            (
                "waiting",
                Py::List(waiting.iter().map(Ticket::view).collect()),
            ),
            (
                "retrying",
                Py::List(retrying.iter().map(Ticket::view).collect()),
            ),
            (
                "started_last_minute",
                int(g
                    .starts
                    .iter()
                    .filter(|x| now_i.duration_since(**x).as_secs_f64() < 60.0)
                    .count() as i64),
            ),
            ("done", int(g.done as i64)),
            ("failed", int(g.failed as i64)),
            ("retried", int(g.retried as i64)),
            ("recent", Py::List(g.recent.iter().cloned().collect())),
        ])
    }
}
