//! Warm sandboxes: each started by an invocation that finds none free, kept for the next ones until it's idle for
//! the function's `idle_s`, replaced when the function's settings or code change, and replaced after a timeout (a
//! fresh execution environment, as Lambda does). One invocation at a time per sandbox; a function has up to its
//! `concurrency` of them (one unless it says), and an invocation past that waits its turn, first come first served.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fusion_sandbox::{Exec, Mount, Net as SbNet, Output, Place, Plan, Publish};
use serde_json::Value;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

use crate::runtimes::{RIE, TASK_ROOT};
use crate::store::{self, Function, Net};
use crate::wire::{self, INVOKE};
use crate::{FnError, Invoked, NOT_FOUND, SERVICE, TIMED_OUT};

/// The port the emulator listens on inside the sandbox.
pub const GUEST_PORT: u16 = 8080;
/// Where the function's log folder is inside the sandbox.
pub const GUEST_LOGS: &str = "/var/log/fusion";
/// The longest a sandbox lives, even when busy.
const MAX_LIFE: Duration = Duration::from_secs(12 * 3600);
/// How long a sandbox may take to answer the first time (its image may be fetched first: a few hundred MB).
const FIRST_START: Duration = Duration::from_secs(900);
/// A log over this is started afresh when its sandbox starts.
const MAX_LOG: u64 = 16 << 20;

/// Where things are for the emulator.
#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    /// In AWS's image, in a sandbox (the real thing).
    Sandbox,
    /// On this machine with an emulator built here and the function's own `bootstrap` (tests, with
    /// [`fusion_sandbox::HostShell`]).
    Host { rie: PathBuf },
}

/// A sandbox's run, stopped when this is dropped: nothing that gives up on one leaves it running.
struct Running(JoinHandle<Result<Output, String>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Warm {
    /// Which of the function's sandboxes it is, from 0: its VM's name and its log.
    index: usize,
    port: u16,
    task: Running,
    last: StdMutex<Instant>,
    log: PathBuf,
    /// Its runner and VM name, to stop it and wait for that.
    exec: Arc<dyn Exec>,
    vm: String,
}

impl Warm {
    fn alive(&self) -> bool {
        !self.task.0.is_finished()
    }

    fn touch(&self) {
        *locked(&self.last) = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        locked(&self.last).elapsed()
    }
}

/// The lock, whatever a thread that panicked left behind.
fn locked<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One function's sandboxes, all of one version of it: a new version gets a new fleet.
struct Fleet {
    version: String,
    /// A permit for each sandbox it may have. Holding one means a sandbox is free or another may start.
    turns: Arc<Semaphore>,
    state: StdMutex<Fleeting>,
    /// Whether its layers are laid out in its `opt/` (locked while they are being laid).
    laid: Mutex<bool>,
}

#[derive(Default)]
struct Fleeting {
    /// Stopped or replaced: nothing starts in it any more.
    closed: bool,
    /// Waiting for an invocation.
    free: Vec<Arc<Warm>>,
    /// Running one.
    busy: Vec<Arc<Warm>>,
    /// Being started, by their index.
    starting: Vec<usize>,
}

impl Fleeting {
    fn drop_dead(&mut self) {
        self.free.retain(|w| w.alive());
        self.busy.retain(|w| w.alive());
    }

    /// The lowest index no sandbox has.
    fn next(&self) -> usize {
        let taken = |i: &usize| {
            self.starting.contains(i) || self.free.iter().chain(&self.busy).any(|w| w.index == *i)
        };
        (0..).find(|i| !taken(i)).unwrap_or(0)
    }
}

/// What an invocation gets once it has its turn.
enum Turn {
    Warm(Arc<Warm>),
    /// None free: start one, with this index.
    Start(usize),
    /// The fleet was stopped or replaced meanwhile.
    Closed,
}

impl Fleet {
    fn new(version: String, concurrency: usize) -> Fleet {
        Fleet {
            version,
            turns: Arc::new(Semaphore::new(concurrency)),
            state: StdMutex::default(),
            laid: Mutex::new(false),
        }
    }

    fn turn(&self) -> Turn {
        let mut g = locked(&self.state);
        if g.closed {
            return Turn::Closed;
        }
        g.drop_dead();
        // the one used last: the others go idle and stop when there's less to do
        let last = g
            .free
            .iter()
            .enumerate()
            .min_by_key(|(_, w)| w.idle_for())
            .map(|(i, _)| i);
        if let Some(i) = last {
            let w = g.free.swap_remove(i);
            g.busy.push(w.clone());
            return Turn::Warm(w);
        }
        let i = g.next();
        g.starting.push(i);
        Turn::Start(i)
    }

    /// Closes it: every sandbox it had, to stop.
    fn close(&self) -> Vec<Arc<Warm>> {
        let mut g = locked(&self.state);
        g.closed = true;
        let mut all = std::mem::take(&mut g.free);
        all.append(&mut g.busy);
        for w in &all {
            w.task.0.abort();
        }
        all
    }
}

/// An index being started: free again when the start fails or is given up.
struct Starting {
    fleet: Arc<Fleet>,
    index: usize,
}

impl Drop for Starting {
    fn drop(&mut self) {
        let index = self.index;
        locked(&self.fleet.state).starting.retain(|i| *i != index);
    }
}

/// A sandbox running an invocation. Dropped before the answer came (the caller gave up), or when the sandbox is no
/// good any more, the sandbox stops, so the next invocation never waits behind one nobody wants.
struct InUse {
    fleet: Arc<Fleet>,
    warm: Arc<Warm>,
    keep: bool,
    _turn: OwnedSemaphorePermit,
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut g = locked(&self.fleet.state);
        g.busy.retain(|w| !Arc::ptr_eq(w, &self.warm));
        if self.keep && !g.closed && self.warm.alive() {
            self.warm.touch();
            g.free.push(self.warm.clone());
        } else {
            self.warm.task.0.abort();
        }
    }
}

/// The warm sandboxes.
pub struct Pool {
    /// A fixed runner (tests); None: the one for the function's `run_on`.
    exec: Option<Arc<dyn Exec>>,
    layout: Layout,
    fleets: StdMutex<HashMap<String, Arc<Fleet>>>,
}

/// The runtime the sandboxes live on, so they outlast the run or request that started them (None: it couldn't
/// start).
fn background() -> Option<&'static tokio::runtime::Handle> {
    static RT: OnceLock<Option<tokio::runtime::Handle>> = OnceLock::new();
    RT.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("fusion-functions".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("fusion-functions")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        let _ = tx.send(Some(rt.handle().clone()));
                        rt.block_on(std::future::pending::<()>());
                    }
                    Err(_) => {
                        let _ = tx.send(None);
                    }
                }
            });
        spawned.ok().and_then(|_| rx.recv().ok().flatten())
    })
    .as_ref()
}

/// Runs `work` on the sandboxes' runtime and waits for it (None: the runtime is gone). Not from inside an async
/// task: use the async calls there.
pub fn on_background<T: Send + 'static>(
    work: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    background()?.spawn(async move {
        let _ = tx.send(work.await);
    });
    rx.recv().ok()
}

/// Starts `work` on the sandboxes' runtime and doesn't wait for it (false: the runtime is gone).
pub fn spawn_background(work: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
    background().map(|rt| rt.spawn(work)).is_some()
}

impl Pool {
    pub fn new(exec: Option<Arc<dyn Exec>>, layout: Layout) -> Pool {
        Pool {
            exec,
            layout,
            fleets: StdMutex::new(HashMap::new()),
        }
    }

    /// The pool every caller shares (the flows' node, the API, the command line).
    pub fn shared() -> &'static Pool {
        static P: OnceLock<Pool> = OnceLock::new();
        P.get_or_init(|| Pool::new(None, Layout::Sandbox))
    }

    /// The function's fleet at this version: made, or in place of one of another version (whose sandboxes stop).
    fn fleet(&self, key: &str, version: &str, concurrency: usize) -> Arc<Fleet> {
        let mut g = locked(&self.fleets);
        if let Some(f) = g.get(key).filter(|f| f.version == version) {
            return f.clone();
        }
        let f = Arc::new(Fleet::new(version.to_string(), concurrency));
        if let Some(old) = g.insert(key.to_string(), f.clone()) {
            old.close();
        }
        f
    }

    /// The warm sandboxes now, one entry each: `(home's function key, version, idle seconds)`.
    pub async fn warm(&self) -> Vec<(String, String, u64)> {
        let mut out = Vec::new();
        for (k, f) in locked(&self.fleets).iter() {
            let g = locked(&f.state);
            for w in g.free.iter().chain(&g.busy).filter(|w| w.alive()) {
                out.push((k.clone(), f.version.clone(), w.idle_for().as_secs()));
            }
        }
        out.sort();
        out
    }

    /// Stops the function's warm sandboxes, if it has any.
    pub async fn stop(&self, home: &Path, name: &str) {
        let fleet = locked(&self.fleets).remove(&key(home, name));
        for w in fleet.map(|f| f.close()).unwrap_or_default() {
            // and wait for the VM to stop, so a process that ends next leaves none behind
            let _ = w.exec.stop(&w.vm).await;
        }
    }

    /// A sandbox for one invocation: a free one, or a new one (`true`), once it's this invocation's turn. `f` is the
    /// function; when it was saved again while this waited, `f` is what it is now.
    async fn enter(
        &self,
        home: &Path,
        name: &str,
        f: &mut Function,
    ) -> Result<(InUse, bool), FnError> {
        loop {
            let version = store::version(home, name, f);
            let fleet = self.fleet(&key(home, name), &version, f.sandboxes());
            let turn = fleet
                .turns
                .clone()
                .acquire_owned()
                .await
                .map_err(|e| FnError::service(e.to_string()))?;
            let index = match fleet.turn() {
                Turn::Closed => {
                    // stopped, or replaced by a newer version of the function: this invocation runs that one
                    drop(turn);
                    *f = store::get(home, name).map_err(FnError::service)?;
                    f.check().map_err(FnError::service)?;
                    continue;
                }
                Turn::Warm(warm) => {
                    let used = InUse {
                        fleet,
                        warm,
                        keep: false,
                        _turn: turn,
                    };
                    return Ok((used, false));
                }
                Turn::Start(i) => i,
            };
            let starting = Starting {
                fleet: fleet.clone(),
                index,
            };
            let warm = Arc::new(self.start(home, name, f, &fleet, index).await?);
            {
                let mut g = locked(&fleet.state);
                if g.closed {
                    drop(g);
                    continue; // stopped while it started
                }
                g.busy.push(warm.clone());
            }
            drop(starting);
            reap_when_idle(fleet.clone(), warm.clone(), f.idle());
            let used = InUse {
                fleet,
                warm,
                keep: false,
                _turn: turn,
            };
            return Ok((used, true));
        }
    }

    /// Runs the function with `payload`.
    pub async fn invoke(
        &self,
        home: &Path,
        given: &str,
        payload: &Value,
    ) -> Result<Invoked, FnError> {
        let name = crate::bare_name(given);
        let mut f = store::get(home, name).map_err(|e| {
            if store::exists(home, name) {
                FnError::service(e)
            } else {
                FnError::new(NOT_FOUND, e)
            }
        })?;
        f.check().map_err(FnError::service)?;
        let (mut used, cold) = self.enter(home, name, &mut f).await?;
        let warm = used.warm.clone();
        warm.touch();
        let from = std::fs::metadata(&warm.log).map_or(0, |m| m.len());
        let body = serde_json::to_vec(payload).map_err(|e| FnError::service(e.to_string()))?;
        let started = Instant::now();
        let limit = Duration::from_secs(u64::from(f.timeout_s) + 15);
        let answer = wire::request(warm.port, "POST", INVOKE, &body, limit).await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        // the emulator writes its REPORT line just after answering
        tokio::time::sleep(Duration::from_millis(60)).await;
        let logs = read_from(&warm.log, from);
        let out = match answer {
            Ok(a) => wire::outcome(&a, f.timeout_s),
            Err(e) if e == "timed out" => Err(FnError::new(
                TIMED_OUT,
                format!("Task timed out after {}.00 seconds", f.timeout_s),
            )),
            Err(e) => Err(FnError::service(if warm.alive() {
                e
            } else {
                format!("the function's sandbox stopped: {e}")
            })),
        };
        // after a timeout or a failure of the sandbox's own, a fresh one for the next invocation
        used.keep = !out
            .as_ref()
            .is_err_and(|e| e.error_type == TIMED_OUT || e.error_type == SERVICE);
        drop(used);
        match out {
            Ok(result) => Ok(Invoked {
                result,
                logs,
                duration_ms,
                cold,
            }),
            Err(mut e) => {
                e.logs = logs;
                Err(e)
            }
        }
    }

    /// An asynchronous invocation (Lambda's `Event`): when the function fails, it's run again after each of `waits`
    /// (as many of them as the function's `event_retries`), as Lambda does. What it did in the end goes to the
    /// function's `events.log`; the outcome is also returned.
    pub async fn event(
        &self,
        home: &Path,
        given: &str,
        payload: &Value,
        waits: &[Duration],
    ) -> Result<Invoked, FnError> {
        let name = crate::bare_name(given);
        let mut tries = 0;
        loop {
            let done = self.invoke(home, name, payload).await;
            tries += 1;
            let Err(e) = &done else {
                if tries > 1 {
                    note_event(home, name, &format!("try {tries} worked"));
                }
                return done;
            };
            // read again each time: the owner may have turned retries off, or removed the function
            let more = store::get(home, name).map_or(0, |f| f.event_retries as usize);
            let wait = waits
                .get(tries - 1)
                .filter(|_| tries <= more && e.error_type != NOT_FOUND);
            let Some(wait) = wait else {
                note_event(home, name, &format!("try {tries} failed, gave up: {e}"));
                return done;
            };
            note_event(
                home,
                name,
                &format!("try {tries} failed, again in {} s: {e}", wait.as_secs()),
            );
            tokio::time::sleep(*wait).await;
        }
    }

    async fn start(
        &self,
        home: &Path,
        name: &str,
        f: &Function,
        fleet: &Fleet,
        index: usize,
    ) -> Result<Warm, FnError> {
        let exec = match self.exec.clone() {
            Some(e) => e,
            None => fusion_sandbox::exec_for(&Place::parse(&f.run_on))
                .map_err(|e| FnError::service(format!("the function can't run: {e}")))?,
        };
        let logs = store::dir(home, name).join("logs");
        std::fs::create_dir_all(&logs)
            .map_err(|e| FnError::service(format!("{}: {e}", logs.display())))?;
        let log = logs.join(log_name(index));
        if std::fs::metadata(&log).is_ok_and(|m| m.len() > MAX_LOG) {
            let _ = std::fs::remove_file(&log);
        }
        // its layers, laid into its own opt/ (mounted at /opt): once for the sandboxes that share it, and afresh when
        // there are none
        {
            let mut laid = fleet.laid.lock().await;
            let alone = {
                let g = locked(&fleet.state);
                g.free.is_empty() && g.busy.is_empty() && g.starting.iter().all(|i| *i == index)
            };
            if alone || !*laid {
                *laid = false;
                crate::layers::build_opt(home, name, f).map_err(FnError::service)?;
                *laid = true;
            }
        }
        let port = free_port().map_err(FnError::service)?;
        let (plan, script) = plan(home, name, f, index, port, &self.layout)?;
        let (runner, vm) = (exec.clone(), plan.name.clone());
        let life = MAX_LIFE;
        let rt = background()
            .ok_or_else(|| FnError::service("the functions' runner couldn't start a thread"))?;
        let mut task = Running(rt.spawn(async move { exec.run(&plan, &script, life).await }));
        let deadline = Instant::now() + FIRST_START;
        loop {
            if task.0.is_finished() {
                let why = match (&mut task.0).await {
                    Ok(Ok(o)) => {
                        let tail = log_tail(&log);
                        let said = [o.stderr.trim(), o.stdout.trim(), tail.trim()]
                            .into_iter()
                            .find(|s| !s.is_empty())
                            .unwrap_or("")
                            .to_string();
                        format!("the function's sandbox ended (code {}): {said}", o.code)
                    }
                    Ok(Err(e)) => format!("the function's sandbox couldn't start: {e}"),
                    Err(e) => format!("the function's sandbox couldn't start: {e}"),
                };
                return Err(FnError::service(why.trim_end_matches(": ").to_string()));
            }
            // the emulator answers anything but a POST with 404 or 405 once it listens
            if wire::request(port, "GET", INVOKE, b"", Duration::from_secs(3))
                .await
                .is_ok()
            {
                break;
            }
            if Instant::now() > deadline {
                return Err(FnError::service(format!(
                    "the function's sandbox didn't answer within {} minutes",
                    FIRST_START.as_secs() / 60
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(Warm {
            index,
            port,
            task,
            last: StdMutex::new(Instant::now()),
            log,
            exec: runner,
            vm,
        })
    }
}

fn key(home: &Path, name: &str) -> String {
    format!("{}#{name}", home.display())
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("no free port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// Stops the sandbox once it's been idle long enough (never during an invocation).
fn reap_when_idle(fleet: Arc<Fleet>, w: Arc<Warm>, idle_s: u32) {
    let idle = Duration::from_secs(u64::from(idle_s.max(1)));
    let Some(rt) = background() else {
        return;
    };
    rt.spawn(async move {
        loop {
            tokio::time::sleep(idle.min(Duration::from_secs(15))).await;
            let mut g = locked(&fleet.state);
            g.drop_dead();
            if !w.alive() || g.closed {
                break;
            }
            let waiting = g.free.iter().position(|x| Arc::ptr_eq(x, &w));
            if let Some(i) = waiting.filter(|_| w.idle_for() >= idle) {
                g.free.swap_remove(i);
                w.task.0.abort();
                break;
            }
        }
    });
}

/// What the function's sandbox `index` prints goes to this file in its `logs/`: a file each, so what one invocation
/// printed is never mixed with another's.
fn log_name(index: usize) -> String {
    match index {
        0 => "invocations.log".into(),
        i => format!("invocations-{}.log", i + 1),
    }
}

/// A line in the function's `logs/events.log`: how its asynchronous invocations went.
fn note_event(home: &Path, name: &str, what: &str) {
    use std::io::Write as _;
    if !store::exists(home, name) {
        return;
    }
    let logs = store::dir(home, name).join("logs");
    let _ = std::fs::create_dir_all(&logs);
    let file = logs.join("events.log");
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::remove_file(&file);
    }
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(f, "{} Event: {}", utc(at), what.replace('\n', " "));
    }
}

/// `2026-12-26T06:27:28Z` from seconds since 1970 (Howard Hinnant's civil-from-days).
fn utc(secs: u64) -> String {
    let (days, s) = (secs / 86_400, secs % 86_400);
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// The last `lines` the function printed, its sandboxes' logs one after another, the one written last at the end.
pub fn printed(home: &Path, name: &str, lines: usize) -> String {
    let Ok(rd) = std::fs::read_dir(store::dir(home, name).join("logs")) else {
        return String::new();
    };
    let mut files: Vec<_> = rd
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort();
    let all: Vec<String> = files
        .iter()
        .flat_map(|(_, p)| {
            let len = std::fs::metadata(p).map_or(0, |m| m.len());
            read_from(p, len.saturating_sub(64 * 1024))
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn read_from(path: &Path, from: u64) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let start = usize::try_from(from).unwrap_or(usize::MAX).min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[start..]);
    let text = text.trim_end();
    // the most kept: the last 64 KB
    let cut = text.len().saturating_sub(64 * 1024);
    let mut i = cut;
    while !text.is_char_boundary(i) {
        i += 1;
    }
    text[i..].to_string()
}

fn log_tail(path: &Path) -> String {
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    let t = read_from(path, len.saturating_sub(2048));
    t.lines()
        .rev()
        .take(15)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Quotes `s` for a POSIX shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The function's sandbox `index` (from 0) and the command that starts its emulator.
pub fn plan(
    home: &Path,
    name: &str,
    f: &Function,
    index: usize,
    port: u16,
    layout: &Layout,
) -> Result<(Plan, String), FnError> {
    let rt = f.rt().map_err(FnError::service)?;
    let code = store::code_dir(home, name);
    let logs = store::dir(home, name).join("logs");
    let mut env: Vec<(String, String)> = vec![
        ("AWS_LAMBDA_FUNCTION_NAME".into(), name.into()),
        ("AWS_LAMBDA_FUNCTION_VERSION".into(), "$LATEST".into()),
        (
            "AWS_LAMBDA_FUNCTION_MEMORY_SIZE".into(),
            f.memory_mb.to_string(),
        ),
        (
            "AWS_LAMBDA_FUNCTION_TIMEOUT".into(),
            f.timeout_s.to_string(),
        ),
        ("AWS_EXECUTION_ENV".into(), format!("AWS_Lambda_{}", rt.id)),
    ];
    if !f.env.contains_key("AWS_REGION") {
        let region = f
            .env
            .get("AWS_DEFAULT_REGION")
            .cloned()
            .unwrap_or_else(|| "us-east-1".into());
        env.push(("AWS_REGION".into(), region));
    }
    if !f.env.contains_key("AWS_DEFAULT_REGION") {
        let region = f
            .env
            .get("AWS_REGION")
            .cloned()
            .unwrap_or_else(|| "us-east-1".into());
        env.push(("AWS_DEFAULT_REGION".into(), region));
    }
    env.extend(f.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let (script, ports, mounts, image) = match layout {
        Layout::Sandbox => {
            let script = format!(
                "export _HANDLER={h} LAMBDA_TASK_ROOT={TASK_ROOT} LAMBDA_RUNTIME_DIR=/var/runtime \
                 PATH=/var/lang/bin:/usr/local/bin:/usr/bin/:/bin:/opt/bin \
                 LD_LIBRARY_PATH=/var/lang/lib:/lib64:/usr/lib64:/var/runtime:/var/runtime/lib:/var/task:/var/task/lib:/opt/lib; \
                 cd {TASK_ROOT} && exec {RIE} --runtime-interface-emulator-address 0.0.0.0:{GUEST_PORT} {boot} \
                 >> {GUEST_LOGS}/{log} 2>&1",
                log = log_name(index),
                h = quote(&f.handler),
                boot = rt.bootstrap,
            );
            let mut mounts = vec![
                Mount::read(&code, TASK_ROOT),
                Mount::write(&logs, GUEST_LOGS),
            ];
            if !f.layers.is_empty() {
                mounts.push(Mount::read(
                    crate::layers::opt_dir(home, name),
                    crate::layers::GUEST_OPT,
                ));
            }
            (
                script,
                vec![Publish {
                    guest: GUEST_PORT,
                    host: port,
                }],
                mounts,
                Some(rt.reference()),
            )
        }
        Layout::Host { rie } => {
            // on one machine the runtime API needs its own port too (in a sandbox it's the VM's 9001)
            let api = free_port().map_err(FnError::service)?;
            // (no /opt on this machine: a test's bootstrap finds the layers at FUSION_OPT)
            let script = format!(
                "export _HANDLER={h} LAMBDA_TASK_ROOT={c} FUSION_OPT={o}; cd {c} && exec {r} --runtime-api-address \
                 127.0.0.1:{api} --runtime-interface-emulator-address 127.0.0.1:{port} {c}/bootstrap >> {l} 2>&1",
                h = quote(&f.handler),
                c = quote(&code.to_string_lossy()),
                o = quote(&crate::layers::opt_dir(home, name).to_string_lossy()),
                r = quote(&rie.to_string_lossy()),
                l = quote(&logs.join(log_name(index)).to_string_lossy()),
            );
            (script, Vec::new(), Vec::new(), None)
        }
    };
    let plan = Plan {
        name: vm_name(name, index),
        mounts,
        image,
        labels: vec![
            ("fusion.by".into(), "function".into()),
            ("fusion.what".into(), format!("the function {name}")),
            ("fusion.function".into(), name.into()),
        ],
        // Lambda gives a second CPU from 1,769 MB
        cpus: if f.memory_mb >= 1769 { 2 } else { 1 },
        memory_mb: f.memory_mb.max(256),
        env,
        net: match &f.net {
            Net::None => SbNet::Ingress,
            Net::Https(hosts) => SbNet::Https(hosts.clone()),
        },
        ports,
        workdir: Some(TASK_ROOT.into()),
        replace: true,
        ..Plan::default()
    };
    Ok((plan, script))
}

/// The VM's name. A function's name has no dot, so a second sandbox's is never another function's.
fn vm_name(name: &str, index: usize) -> String {
    let first = format!("fusion-fn-{}", name.to_ascii_lowercase().replace('_', "-"));
    match index {
        0 => first,
        i => format!("{first}.{}", i + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_sandbox_has_its_own_name_and_log() {
        assert_eq!(vm_name("Orders_API", 0), "fusion-fn-orders-api");
        assert_eq!(vm_name("Orders_API", 1), "fusion-fn-orders-api.2");
        let f = Function::default();
        let (p, script) = plan(Path::new("/h"), "x", &f, 2, 1, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        assert_eq!(p.name, "fusion-fn-x.3");
        assert!(script.contains("/invocations-3.log"), "{script}");
    }

    #[test]
    fn times_read_as_utc() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_798_266_448), "2026-12-26T06:27:28Z");
        assert_eq!(utc(1_709_164_800), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn the_sandbox_is_awss_image_with_the_code_read_only() {
        let home = PathBuf::from("/h");
        let mut f = Function {
            handler: "app.handler".into(),
            memory_mb: 2048,
            ..Function::default()
        };
        f.env.insert("TABLE".into(), "orders".into());
        let (p, script) = plan(&home, "Orders_API", &f, 0, 4321, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        assert_eq!(p.name, "fusion-fn-orders-api");
        assert!(
            p.image
                .as_deref()
                .is_some_and(|i| i.starts_with("public.ecr.aws/lambda/python@sha256:"))
        );
        assert_eq!(p.mounts[0].guest, TASK_ROOT);
        assert!(!p.mounts[0].write);
        assert_eq!(
            p.ports,
            vec![Publish {
                guest: 8080,
                host: 4321
            }]
        );
        assert_eq!((p.cpus, p.memory_mb), (2, 2048));
        assert_eq!(p.net, SbNet::Ingress);
        assert!(p.env.contains(&("TABLE".into(), "orders".into())));
        assert!(p.env.contains(&("AWS_REGION".into(), "us-east-1".into())));
        assert!(script.contains("exec /usr/local/bin/aws-lambda-rie --runtime-interface-emulator-address 0.0.0.0:8080 /var/runtime/bootstrap"));
        assert!(script.contains("_HANDLER='app.handler'"));
        f.runtime = "provided.al2023".into();
        let (_, script) = plan(&home, "x", &f, 0, 1, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        assert!(script.contains(" /var/task/bootstrap "));
        assert_eq!(p.mounts.len(), 2, "no layers: no /opt");
        f.layers = vec!["pandas".into()];
        let (p, _) = plan(&home, "x", &f, 0, 1, &Layout::Sandbox)
            .unwrap_or_else(|_| (Plan::default(), String::new()));
        let opt = p.mounts.iter().find(|m| m.guest == "/opt");
        assert!(opt.is_some_and(|m| !m.write && m.host.ends_with("functions/x/opt")));
    }
}
