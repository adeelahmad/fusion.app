//! The server's jobs (pytts/web/server.py's Job and new_job): background work with a title, its
//! events as it goes (a growing text, progress, AI waits), its result or why it failed. A
//! background action that fails for a passing reason (the network, a busy catalogue or AI) is tried
//! again by itself in 1, 5, then 30 minutes. Each job's AI calls are its own (their turn, the waits
//! they hear about); a cancelled job's calls stop waiting.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;

use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::api::Api;
use crate::llmgate::Caller;
use crate::py::{dict, float, int, s};

pub const RETRY_KINDS: [&str; 11] = [
    "graph",
    "index",
    "repair",
    "listen",
    "profile",
    "copies",
    "snapshot",
    "storage",
    "workflow",
    "catalogue",
    "ai_fix",
];
pub const RETRY_WAITS: [u64; 3] = [60, 300, 1800];
const KEEP: usize = 200;

pub type Work = Arc<dyn Fn(&Arc<Job>) -> Result<Py> + Send + Sync>;

struct State {
    status: String,
    result: Py,
    error: String,
    retry: Py,
    events: Vec<Py>,
    finished: f64,
    woken: bool,
    /// Bumped at every change (the event streams wait on it).
    version: u64,
}

/// A job.
pub struct Job {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub created: f64,
    st: Mutex<State>,
    changed: Condvar,
    cancelled: AtomicBool,
    /// Standing still between two items while Fusion is paused.
    still: AtomicBool,
    pub caller: Arc<Caller>,
    /// A failed background one can be run again (Try again).
    pub factory: Option<Work>,
}

impl Job {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `job.add(ev)`: a text event grows the last one; "restart" takes back what was written.
    pub fn add(&self, ev: Py) {
        let mut g = self.lock();
        let typ = crate::py::get_or_none(&ev, "type").to_str();
        let last_is_text = |g: &State| {
            g.events
                .last()
                .is_some_and(|e| crate::py::get_or_none(e, "type").str_value() == Some("text"))
        };
        if typ == "text" && last_is_text(&g) {
            let before =
                crate::py::get_or_none(g.events.last().unwrap_or(&Py::None), "text").to_str();
            let more = crate::py::get_or_none(&ev, "text").to_str();
            if let Some(l) = g.events.last_mut() {
                *l = dict([("type", s("text")), ("text", s(before + &more))]);
            }
        } else if typ == "restart" {
            while last_is_text(&g) {
                g.events.pop();
            }
            g.events.push(ev);
        } else {
            g.events.push(ev);
        }
        g.version += 1;
        self.changed.notify_all();
    }

    pub fn status(&self) -> String {
        self.lock().status.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Whether to go on with the next item: asked between two of them, with no transaction open. While Fusion is
    /// paused it stands still here; false when the job was stopped.
    pub fn go_on(&self) -> bool {
        if crate::rest::state().is_none() {
            return !self.is_cancelled();
        }
        self.still.store(true, Ordering::Relaxed);
        self.lock().version += 1;
        self.changed.notify_all();
        let go = crate::rest::wait(&|| self.is_cancelled());
        self.still.store(false, Ordering::Relaxed);
        go
    }

    /// `job.view(events)`.
    pub fn view(&self, events: bool) -> Py {
        let g = self.lock();
        let mut d = Dict::new();
        crate::db::set(&mut d, "id", s(self.id.clone()));
        crate::db::set(&mut d, "kind", s(self.kind.clone()));
        crate::db::set(&mut d, "title", s(self.title.clone()));
        crate::db::set(&mut d, "status", s(g.status.clone()));
        crate::db::set(&mut d, "error", s(g.error.clone()));
        crate::db::set(&mut d, "created", float(self.created));
        crate::db::set(
            &mut d,
            "finished",
            if g.finished != 0.0 {
                float(g.finished)
            } else {
                Py::None
            },
        );
        crate::db::set(&mut d, "result", g.result.clone());
        crate::db::set(&mut d, "retry", g.retry.clone());
        let (progress, now) = progress_of(&g.events);
        crate::db::set(&mut d, "progress", progress);
        crate::db::set(&mut d, "now", s(now));
        if self.still.load(Ordering::Relaxed) {
            crate::db::set(&mut d, "paused", Py::Bool(true)); // (it carries on after Resume)
        }
        if events {
            crate::db::set(&mut d, "events", Py::List(g.events.clone()));
        }
        Py::Dict(d)
    }

    /// Ends the wait to try again (Try now).
    pub fn wake(&self) {
        let mut g = self.lock();
        g.woken = true;
        g.version += 1;
        self.changed.notify_all();
    }

    fn waiting_retry(&self) -> bool {
        !matches!(self.lock().retry, Py::None)
    }

    /// The events from `from` on, the version they're as of, whether it has ended (for a stream).
    pub fn since(&self, from: usize, version: u64, wait: Duration) -> (Vec<Py>, u64, String) {
        let mut g = self.lock();
        if g.version == version {
            g = self
                .changed
                .wait_timeout(g, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        (
            g.events.iter().skip(from).cloned().collect(),
            g.version,
            g.status.clone(),
        )
    }

    /// The last event, for a text that grew in place.
    pub fn last_event(&self) -> Option<Py> {
        self.lock().events.last().cloned()
    }

    pub fn event_count(&self) -> usize {
        self.lock().events.len()
    }

    /// `task.cancel()`: cancelled now; its AI calls still waiting stop waiting, and the work stops
    /// at its next look.
    pub fn cancel(&self, api: &Api) {
        if self.status() != "running" {
            return;
        }
        self.cancelled.store(true, Ordering::Relaxed);
        self.caller.cancelled.store(true, Ordering::Relaxed);
        {
            let mut g = self.lock();
            g.status = "cancelled".into();
            g.error = "cancelled".into();
            g.retry = Py::None;
            g.finished = crate::graph::now();
            g.version += 1;
        }
        self.changed.notify_all();
        api.publish(&dict([("type", s("job")), ("job", self.view(false))]));
    }
}

/// How far a job has got and what it's doing now, from its newest events: the last `progress`
/// (or the watcher's `watch.progress`) with a total, and the last event that says something
/// (for the jobs list in the header, so a long action can run in the background).
fn progress_of(events: &[Py]) -> (Py, String) {
    fn get<'a>(e: &'a Py, k: &str) -> &'a Py {
        crate::py::get_or_none(e, k)
    }
    let mut progress = Py::None;
    let mut now = String::new();
    for e in events.iter().rev() {
        let typ = get(e, "type").to_str();
        if matches!(progress, Py::None) {
            let (done, total) = match typ.as_str() {
                "progress" => (get(e, "done"), get(e, "total")),
                "watch.progress" => (get(e, "files_done"), get(e, "files_total")),
                _ => (&Py::None, &Py::None),
            };
            if crate::py::number(total).is_some_and(|n| n > 0.0) {
                progress = dict([("done", done.clone()), ("total", total.clone())]);
            }
        }
        if now.is_empty() {
            let text = |k: &str| get(e, k).str_value().unwrap_or_default().to_string();
            now = match typ.as_str() {
                // (an AI call's own "step" events are left out: the job's progress says more)
                "progress"
                    if text("text").is_empty() && crate::py::number(get(e, "total")).is_some() =>
                {
                    let step = text("step");
                    let of = format!(
                        "{} of {}",
                        get(e, "done").to_str(),
                        get(e, "total").to_str()
                    );
                    if step.is_empty() {
                        of
                    } else {
                        format!("{step}: {of}")
                    }
                }
                "progress" | "note" => text("text"),
                "log" => text("message"),
                "watch.file" => format!("{} {}", text("status"), text("file")),
                _ => String::new(),
            };
            now = now.trim().to_string();
        }
        if !matches!(progress, Py::None) && !now.is_empty() {
            break;
        }
    }
    (progress, now.trim().chars().take(160).collect())
}

static JOBS: LazyLock<Mutex<IndexMap<String, Arc<Job>>>> =
    LazyLock::new(|| Mutex::new(IndexMap::new()));

fn jobs() -> std::sync::MutexGuard<'static, IndexMap<String, Arc<Job>>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn get(id: &str) -> Option<Arc<Job>> {
    jobs().get(id).cloned()
}

/// Every job, newest first.
pub fn all() -> Vec<Arc<Job>> {
    let mut v: Vec<Arc<Job>> = jobs().values().cloned().collect();
    v.sort_by(|a, b| b.created.total_cmp(&a.created));
    v
}

/// Answers to the person, which a pause doesn't hold.
const ANSWERS: [&str; 2] = ["chat", "ask"];
/// What the person asks for that a pause doesn't hold either: it's quick, or it's their safety net.
const REGARDLESS: [&str; 6] = ["chat", "ask", "install", "backup", "restore", "chats"];

/// The job of this kind that's running, when there is one.
pub fn running(kind: &str) -> Option<Arc<Job>> {
    jobs()
        .values()
        .find(|j| j.kind == kind && j.status() == "running")
        .cloned()
}

/// The jobs at work now (not the ones standing still, nor an answer being written).
pub fn going() -> Vec<String> {
    jobs()
        .values()
        .filter(|j| {
            !ANSWERS.contains(&j.kind.as_str())
                && !j.still.load(Ordering::Relaxed)
                && j.status() == "running"
                && !j.waiting_retry()
                && !crate::llmgate::held(&j.caller)
        })
        .map(|j| j.title.clone())
        .collect()
}

fn token_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if getrandom::fill(&mut b).is_err() {
        for x in &mut b {
            *x = fastrand::u8(..);
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `server.retryable(kind, e)`: a failed action worth trying again by itself.
pub fn retryable(api: &Api, kind: &str, e: &PyError) -> bool {
    let on = api
        .cfg()
        .map(|c| !matches!(c.get("retry_failed"), Py::Bool(false)))
        .unwrap_or(true);
    if !RETRY_KINDS.contains(&kind) || !on {
        return false;
    }
    passing(e)
}

/// A failure that may pass when tried again (the rule `retryable` tries again by, and Fusion's flow steps' failure
/// classes): not a wrong value, something missing, a permission, a missing tool, a rule, or a damaged catalogue.
pub fn passing(e: &PyError) -> bool {
    let cls = e.kind.rsplit('.').next().unwrap_or(e.kind);
    !(matches!(
        cls,
        "ValueError"
            | "LookupError"
            | "KeyError"
            | "IndexError"
            | "PermissionError"
            | "NotImplementedError"
            | "ToolMissing"
            | "RuleError"
    ) || fusion_catalogue::dbcare::is_corrupt(e))
}

/// `f"{type(e).__name__}: {e}"`, or the message alone for a RuntimeError.
pub fn why(e: &PyError) -> String {
    let cls = e.kind.rsplit('.').next().unwrap_or(e.kind);
    let runtime = matches!(
        cls,
        "RuntimeError"
            | "LLMError"
            | "RcloneError"
            | "LinkDown"
            | "ToolMissing"
            | "PeerError"
            | "PoolDead"
            | "ToolError"
            | "OffsiteError"
            | "SetupError"
            | "Busy"
            | "SonicError"
    );
    if runtime {
        e.message.clone()
    } else {
        format!("{cls}: {}", e.message)
    }
}

/// `server.new_job(kind, title, work)`: started now on a thread of its own.
pub fn new_job(api: &Arc<Api>, kind: &str, title: &str, work: Work) -> Arc<Job> {
    let id = token_hex(6);
    let job_ref: Arc<Mutex<Option<std::sync::Weak<Job>>>> = Arc::new(Mutex::new(None));
    let note_ref = job_ref.clone();
    let caller = Arc::new(Caller {
        what: Mutex::new(title.to_string()),
        priority: match kind {
            "chat" | "ask" => "interactive",
            "index" => "background",
            _ => "normal",
        }
        .into(),
        note: Some(Box::new(move |ev: Py| {
            let j = note_ref
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(std::sync::Weak::upgrade);
            if let Some(j) = j {
                j.add(ev);
            }
        })),
        cancelled: AtomicBool::new(false),
        retries: None,
    });
    let job = Arc::new(Job {
        id: id.clone(),
        kind: kind.to_string(),
        title: title.to_string(),
        created: crate::graph::now(),
        st: Mutex::new(State {
            status: "running".into(),
            result: Py::None,
            error: String::new(),
            retry: Py::None,
            events: Vec::new(),
            finished: 0.0,
            woken: false,
            version: 0,
        }),
        changed: Condvar::new(),
        cancelled: AtomicBool::new(false),
        still: AtomicBool::new(false),
        caller,
        factory: RETRY_KINDS.contains(&kind).then(|| work.clone()),
    });
    *job_ref.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(&job));
    {
        let mut all = jobs();
        all.insert(id, job.clone());
        if all.len() > KEEP {
            let mut old: Vec<(String, f64, bool)> = all
                .values()
                .map(|j| (j.id.clone(), j.created, j.status() == "running"))
                .collect();
            old.sort_by(|a, b| a.1.total_cmp(&b.1));
            let n = all.len() - KEEP;
            for (jid, _, running) in old.into_iter().take(n) {
                if !running {
                    all.shift_remove(&jid);
                }
            }
        }
    }
    let (j, a) = (job.clone(), api.clone());
    std::thread::spawn(move || run(&a, &j, &work));
    api.publish(&dict([("type", s("job")), ("job", job.view(false))]));
    job
}

fn run(api: &Arc<Api>, job: &Arc<Job>, work: &Work) {
    crate::llmgate::set_caller(Some(job.caller.clone())); // (its AI calls: their turn and waits are this job's)
    let mut tries = 0usize;
    loop {
        // begun while Fusion is paused: it waits for Resume
        if job.is_cancelled() || (!REGARDLESS.contains(&job.kind.as_str()) && !job.go_on()) {
            break;
        }
        match work(job) {
            Ok(v) => {
                if !job.is_cancelled() {
                    let mut g = job.lock();
                    g.result = v;
                    g.status = "done".into();
                }
                break;
            }
            Err(e) => {
                if job.is_cancelled() {
                    break;
                }
                let w = why(&e);
                if tries < RETRY_WAITS.len() && retryable(api, &job.kind, &e) {
                    // failed for now: tried again in 1, 5, then 30 minutes (still "running" meanwhile)
                    let wait = RETRY_WAITS[tries];
                    tries += 1;
                    let at = crate::graph::now() + wait as f64;
                    let retry = dict([
                        ("attempt", int(tries as i64)),
                        ("of", int(RETRY_WAITS.len() as i64)),
                        ("at", float(at)),
                        ("error", s(w.clone())),
                    ]);
                    {
                        let mut g = job.lock();
                        g.retry = retry.clone();
                        g.woken = false;
                    }
                    let mut ev = dict([("type", s("retry"))]);
                    if let (Py::Dict(d), Py::Dict(r)) = (&mut ev, &retry) {
                        for (k, v) in r.iter() {
                            d.insert(k.clone(), v.clone());
                        }
                    }
                    job.add(ev);
                    crate::logs::info(&format!(
                        "job {} ({}) failed, trying again in {} min ({tries} of {}): {w}",
                        job.id,
                        job.kind,
                        wait / 60,
                        RETRY_WAITS.len()
                    ));
                    api.publish(&dict([("type", s("job")), ("job", job.view(false))]));
                    let end = std::time::Instant::now() + Duration::from_secs(wait);
                    {
                        let mut g = job.lock();
                        while !g.woken && !job.is_cancelled() {
                            let left = end.saturating_duration_since(std::time::Instant::now());
                            if left.is_zero() {
                                break;
                            }
                            g = job
                                .changed
                                .wait_timeout(g, left.min(Duration::from_secs(1)))
                                .unwrap_or_else(|e| e.into_inner())
                                .0;
                        }
                        g.retry = Py::None;
                    }
                    if job.is_cancelled() {
                        break;
                    }
                    job.add(dict([
                        ("type", s("retrying")),
                        ("attempt", int(tries as i64)),
                    ]));
                    api.publish(&dict([("type", s("job")), ("job", job.view(false))]));
                    continue;
                }
                let mut err = w;
                if tries > 0 {
                    err.push_str(&format!(" (tried {} times)", tries + 1));
                }
                let mut g = job.lock();
                g.status = "failed".into();
                g.error = err;
                break;
            }
        }
    }
    let (status, error) = {
        let mut g = job.lock();
        if g.finished == 0.0 {
            g.finished = crate::graph::now();
        }
        g.version += 1;
        (g.status.clone(), g.error.clone())
    };
    job.changed.notify_all();
    api.publish(&dict([("type", s("job")), ("job", job.view(false))]));
    // AI work that ended: told in the notifications (pytts/notify.py turns it into one)
    crate::notify::job_ended(
        &crate::api::home(api),
        &job.kind,
        &job.title,
        &status,
        &error,
    );
}

/// `job_list`: the newest 50, with whether each can be run again.
pub fn listing() -> Py {
    Py::List(
        all()
            .into_iter()
            .take(50)
            .map(|j| {
                let mut v = j.view(false);
                crate::py::set(&mut v, "can_retry", Py::Bool(j.factory.is_some()));
                v
            })
            .collect(),
    )
}

/// `job_retry`: a job waiting to try again, now; a failed background one, run again (a new job).
pub fn retry(api: &Arc<Api>, id: &str) -> Result<Py> {
    let Some(j) = get(id) else {
        return Err(crate::db::key_error("no such job"));
    };
    if j.waiting_retry() {
        j.wake();
        return Ok(j.view(false));
    }
    let Some(f) = j.factory.clone().filter(|_| j.status() == "failed") else {
        return Err(crate::db::value_error(
            "only a failed background action can be tried again",
        ));
    };
    Ok(new_job(api, &j.kind, &j.title, f).view(false))
}

/// The SSE frames of `/api/jobs/{id}/events`, sent as they come (a thread writes them; the
/// receiver ends when the job has).
pub fn event_stream(job: Arc<Job>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let frame = |v: &Py| format!("data: {}\n\n", crate::db::dumps_u(v)).into_bytes();
        let (mut sent, mut last_text, mut version) = (0usize, String::new(), u64::MAX);
        loop {
            let (new, ver, status) = job.since(sent, version, Duration::from_secs(15));
            let changed = ver != version;
            version = ver;
            for ev in &new {
                if tx.send(frame(ev)).is_err() {
                    return; // the browser went away
                }
                if crate::py::get_or_none(ev, "type").str_value() == Some("text") {
                    last_text = crate::py::get_or_none(ev, "text").to_str();
                }
                sent += 1;
            }
            if sent > 0
                && let Some(last) = job.last_event()
                && crate::py::get_or_none(&last, "type").str_value() == Some("text")
            {
                let grown = crate::py::get_or_none(&last, "text").to_str();
                if grown != last_text {
                    let more: String = grown.chars().skip(last_text.chars().count()).collect();
                    if tx
                        .send(frame(&dict([("type", s("text")), ("text", s(more))])))
                        .is_err()
                    {
                        return;
                    }
                    last_text = grown;
                }
            }
            if status != "running" {
                let _ = tx.send(frame(&dict([("type", s("end")), ("job", job.view(false))])));
                return;
            }
            if !changed && tx.send(b": keep-alive\n\n".to_vec()).is_err() {
                return;
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_grow_and_restart() {
        let j = Job {
            id: "x".into(),
            kind: "chat".into(),
            title: "t".into(),
            created: 0.0,
            st: Mutex::new(State {
                status: "running".into(),
                result: Py::None,
                error: String::new(),
                retry: Py::None,
                events: Vec::new(),
                finished: 0.0,
                woken: false,
                version: 0,
            }),
            changed: Condvar::new(),
            cancelled: AtomicBool::new(false),
            still: AtomicBool::new(false),
            caller: Arc::new(Caller::default()),
            factory: None,
        };
        j.add(dict([("type", s("text")), ("text", s("Hel"))]));
        j.add(dict([("type", s("text")), ("text", s("lo"))]));
        assert_eq!(j.event_count(), 1);
        j.add(dict([("type", s("restart"))]));
        assert_eq!(j.event_count(), 1);
        assert_eq!(why(&PyError::new("ValueError", "bad")), "ValueError: bad");
        assert_eq!(why(&PyError::new("LLMError", "busy")), "busy");
    }

    /// `passing`: what `retryable` tried again by, taken out unchanged (Fusion's steps classify failures with it).
    #[test]
    fn what_passes() {
        for kind in [
            "RuntimeError",
            "OSError",
            "sqlite3.OperationalError",
            "LLMError",
            "TimeoutError",
        ] {
            assert!(passing(&PyError::new(kind, "x")), "{kind}");
        }
        for kind in [
            "ValueError",
            "LookupError",
            "KeyError",
            "IndexError",
            "PermissionError",
            "NotImplementedError",
            "ToolMissing",
            "pytts.audio.ToolMissing",
            "pytts.rules.RuleError",
        ] {
            assert!(!passing(&PyError::new(kind, "x")), "{kind}");
        }
        assert!(!passing(&PyError::new(
            "sqlite3.DatabaseError",
            "database disk image is malformed"
        )));
    }

    #[test]
    fn progress_and_now_come_from_the_newest_events() {
        let evs = vec![
            dict([
                ("type", s("progress")),
                ("done", int(1)),
                ("total", int(10)),
                ("text", s("old")),
            ]),
            dict([
                ("type", s("watch.progress")),
                ("files_done", int(3)),
                ("files_total", int(150)),
            ]),
            dict([("type", s("text")), ("text", s("ignored"))]),
            dict([
                ("type", s("note")),
                ("text", s("watch: transcribing 150 files")),
            ]),
        ];
        let (p, now) = progress_of(&evs);
        assert_eq!(
            crate::py::number(crate::py::get_or_none(&p, "done")),
            Some(3.0)
        );
        assert_eq!(
            crate::py::number(crate::py::get_or_none(&p, "total")),
            Some(150.0)
        );
        assert_eq!(now, "watch: transcribing 150 files");
        let (p, now) = progress_of(&[]);
        assert!(matches!(p, Py::None));
        assert!(now.is_empty());
    }
}
