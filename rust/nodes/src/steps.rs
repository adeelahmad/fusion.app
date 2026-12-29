//! Fusion's own steps on another machine (ADR-134): this machine sends one step's work
//! ([`fusion_sandbox::native::Task`]) to a node's Fusion, or to a rented machine's, and gets its answer as JSON.
//! Same link and same rule as the sandboxes (ADR-100): the nodes' Noise link, at a private address or on the mesh.
//! The other machine needs no catalogue: the task carries its settings and its files.
//!
//! On the wire (requests on a session; the node answers on the same one):
//! - `step.hello`: whether it runs steps for other nodes, which (`asr.whisper@1`), and on what (`cuda`, `metal`,
//!   `cpu`).
//! - `step.have`, `step.put`: the task's files, each a folder of one file, as `sandbox.have` and `sandbox.put`.
//! - `step.run {run, order}`: starts it, and answers at once. One task at a time has the machine; others wait.
//! - `step.wait {run, hold}`: the answer once there is one, else `running` after `hold` seconds. Short waits rather
//!   than one long request, so a machine that vanished is noticed within a minute; a task nobody has asked about for
//!   [`ABANDONED`] is stopped.
//! - `step.done {run, fps}`: stops the task if it still runs, forgets it, and deletes the files that aren't kept.
//!
//! A machine whose Fusion says it `keeps` tasks is handed them instead ([`crate::handed`], [`crate::kept`]): it goes
//! on without this one.
//!
//! A rented machine can be asked these but may not ask them ([`crate::rented::allows`]).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_reads::py::{int, s};
use fusion_sandbox::native::{self, Fault, Order, StepMachine, Task, TaskError};
use fusion_sandbox::{Machine, Place};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, watch};

use crate::kept::Kept;
use crate::nodes_api::NodesApi;
use crate::peer::{self, Session};
use crate::sandboxes::{
    Held, Outgoing, allowed, bad, cache_dir, d, have, hex_id, lock, new_id, number, outgoing,
    peer_name, put, send_folder, serves_others, text, touch,
};

/// How long the node holds one `step.wait`.
const HOLD: Duration = Duration::from_secs(20);
/// A task nobody has asked about for this long is stopped, and its answer forgotten.
const ABANDONED: Duration = Duration::from_secs(180);
/// How many times in a row a broken link is dialled again while a task runs.
const REDIALS: u32 = 3;

// ------------------------------------------------------------------------------------------------ the wire

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct WireFile {
    pub name: String,
    /// The folder's fingerprint, and the file's name in it.
    pub fp: String,
    pub file: String,
    pub keep: bool,
    /// Of a task that's kept (ADR-156): a file that comes in pieces, and is checked once it's whole.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct WireOrder {
    pub kind: String,
    pub version: u32,
    pub params: Value,
    pub files: Vec<WireFile>,
    pub timeout_s: u64,
}

pub(crate) fn fault(e: &TaskError) -> Dict {
    d(vec![(
        "fault",
        s(serde_json::to_string(e).unwrap_or_default()),
    )])
}

/// What a node says in its hello: its steps, and what they run on. None when it runs none for others.
pub fn hello(home: &Path) -> Option<(Py, Py)> {
    let w = native::worker()?;
    if !serves_others(home) {
        return None;
    }
    let steps = w
        .offers()
        .iter()
        .map(|(k, v)| s(native::tag(k, *v)))
        .collect();
    Some((Py::List(steps), s(w.device())))
}

fn tags(m: &Dict) -> Vec<String> {
    match m.get_str("steps") {
        Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    }
}

/// A node as a place for a step of this kind, from what its last hello said.
pub fn machine(p: &Dict, kind: &str, mesh: (Ipv4Addr, u8)) -> StepMachine {
    let info = match p.get_str("info") {
        Some(Py::Dict(i)) => i.clone(),
        _ => Dict::new(),
    };
    let theirs = tags(&info);
    let device = text(&info, "steps_device");
    let ours = native::worker()
        .and_then(|w| w.offers().into_iter().find(|(k, _)| k == kind))
        .map(|(k, v)| native::tag(&k, v));
    let has = match &ours {
        Some(t) => theirs.contains(t),
        None => theirs.iter().any(|t| t.starts_with(&format!("{kind}@"))),
    };
    let (ok, refused) = allowed(p, mesh);
    let (ready, note) = if ok.is_empty() {
        (
            false,
            refused
                .first()
                .cloned()
                .unwrap_or_else(|| "no address".into()),
        )
    } else if !has {
        (
            false,
            "it can't run this step for other machines (turned off there, or another version of Fusion: update it)"
                .into(),
        )
    } else if device == "cpu" {
        let why = if text(&info, "gpu").is_empty() {
            "on its processor, it has no GPU"
        } else {
            "on its processor: its Fusion is built without its GPU"
        };
        (true, format!("{why}; {}", ok[0].1))
    } else {
        (true, format!("on its GPU; {}", ok[0].1))
    };
    StepMachine {
        machine: Machine {
            place: Place::Node(text(p, "id")).text(),
            name: peer_name(p),
            ready,
            note,
        },
        gpu: has && !device.is_empty() && device != "cpu",
    }
}

// ------------------------------------------------------------------------------------------------ this machine's side

/// A node by its id or name, when it can be reached at an allowed address.
pub(crate) fn look_up(
    api: &NodesApi,
    home: &Path,
    node: &str,
) -> std::result::Result<There, TaskError> {
    let peers = api.peers_now().map_err(|e| TaskError::away(e.message))?;
    let p = peers
        .iter()
        .find(|p| text(p, "id") == node || peer_name(p) == node)
        .ok_or_else(|| TaskError::cant(format!("there's no node {node} (see Nodes)")))?;
    let there = There {
        id: text(p, "id"),
        name: peer_name(p),
        rented: crate::rented::row_is_rented(p),
    };
    let (ok, refused) = allowed(p, crate::sandboxes::mesh_network(home));
    if ok.is_empty() {
        return Err(TaskError::cant(format!(
            "{} has no private or mesh address, so nothing of yours goes there: {}. Give it its LAN or VPN address \
             in Nodes, or add it to the mesh",
            there.name,
            if refused.is_empty() {
                "it has no address".into()
            } else {
                refused.join("; ")
            }
        )));
    }
    Ok(there)
}

/// Runs a task on a node, reached at an allowed address only.
pub async fn run_on(
    api: &Arc<NodesApi>,
    home: &Path,
    node: &str,
    task: &Task,
) -> std::result::Result<Value, TaskError> {
    let there = look_up(api, home, node)?;
    let id = there.id.clone();
    let (api, home2) = (api.clone(), home.to_path_buf());
    let dial = move || {
        let (api, home, id) = (api.clone(), home2.clone(), id.clone());
        async move { crate::sandboxes::connect(&api, &home, &id).await }
    };
    drive(dial, &there, task).await
}

/// The machine a task goes to.
pub(crate) struct There {
    pub id: String,
    pub name: String,
    pub rented: bool,
}

/// One machine at a time is sent files by one task at a time, so two tasks don't send the same model at once.
fn sending(node: &str) -> Arc<tokio::sync::Mutex<()>> {
    type Locks = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;
    static L: OnceLock<Locks> = OnceLock::new();
    lock(L.get_or_init(Mutex::default))
        .entry(node.to_string())
        .or_default()
        .clone()
}

/// Tells the machine a task is over (or no longer wanted) when this side is done with it, however that is.
struct Over {
    session: Arc<Session>,
    run: String,
    fps: Vec<String>,
}

impl Drop for Over {
    fn drop(&mut self) {
        let (session, run, fps) = (
            self.session.clone(),
            self.run.clone(),
            std::mem::take(&mut self.fps),
        );
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                let msg = d(vec![
                    ("t", s("step.done")),
                    ("run", s(run)),
                    ("fps", Py::List(fps.into_iter().map(s).collect())),
                ]);
                let _ = session.request(msg, 30.0).await;
                session.close().await;
            });
        }
    }
}

/// An answer's fault, if it has one.
pub(crate) fn faulted(m: Dict, name: &str) -> std::result::Result<Dict, TaskError> {
    let t = text(&m, "fault");
    if t.is_empty() {
        return Ok(m);
    }
    let mut e: TaskError = serde_json::from_str(&t).unwrap_or_else(|_| TaskError::failed(t));
    e.message = format!("on {name}: {}", e.message);
    Err(e)
}

pub(crate) fn stopped(name: &str, e: &fusion_config::PyError) -> TaskError {
    TaskError::away(format!("{name} stopped answering: {}", e.message))
}

/// Asks the machine what it can do, and whether that's this task. True: it keeps tasks (ADR-156).
pub(crate) async fn greet(
    session: &Session,
    there: &There,
    task: &Task,
) -> std::result::Result<bool, TaskError> {
    let name = there.name.as_str();
    let hello = match session.request(d(vec![("t", s("step.hello"))]), 30.0).await {
        Ok(h) => faulted(h, name)?,
        // it answered, with an error: an older Fusion that doesn't know the request
        Err(e) if e.kind != "TimeoutError" && !session.closed.is_set() => {
            return Err(TaskError::cant(format!(
                "{name} doesn't run Fusion's steps for other machines ({}): update its Fusion (Nodes › Update)",
                e.message
            )));
        }
        Err(e) => return Err(stopped(name, &e)),
    };
    let tag = native::tag(&task.kind, task.version);
    if !tags(&hello).contains(&tag) {
        let why = text(&hello, "why");
        return Err(TaskError::cant(if why.is_empty() {
            format!(
                "{name} can't run {} as this Fusion does (it has {}): run the same version of Fusion on both",
                task.kind,
                tags(&hello).join(", ")
            )
        } else {
            format!("{name}: {why}")
        }));
    }
    let (device, gpu) = (text(&hello, "device"), text(&hello, "gpu"));
    if there.rented && device == "cpu" && !gpu.is_empty() {
        return Err(TaskError::cant(format!(
            "the rented machine {name} has a GPU ({gpu}) but its Fusion can't use it, so it would be paid for and \
             idle: set the pool's build address to a Linux build with CUDA (docs: Rented machines, GPU pools)"
        )));
    }
    Ok(hello.get_str("keeps").is_some_and(Py::truthy))
}

/// The files a machine keeps for every task that needs them (a model), sent unless they're there; one that was cut
/// off goes on from where it stopped.
pub(crate) async fn send_shared(
    session: &Session,
    there: &There,
    files: &[(WireFile, Outgoing)],
) -> std::result::Result<(), TaskError> {
    let name = there.name.as_str();
    let one = sending(&there.id);
    let _one = one.lock().await;
    let fps = files.iter().map(|(w, _)| s(&w.fp)).collect();
    let held = session
        .request(d(vec![("t", s("step.have")), ("fps", Py::List(fps))]), 60.0)
        .await
        .map_err(|e| stopped(name, &e))?;
    let held = Held::of(&faulted(held, name)?);
    for (w, o) in files.iter().filter(|(w, _)| !held.has(&w.fp)) {
        send_folder(session, o, "step.put", held.part(&w.fp))
            .await
            .map_err(|e| {
                TaskError::away(format!("the {} couldn't be sent to {name}: {e}", w.name))
            })?;
    }
    Ok(())
}

/// A task's file as it's told to the other machine, and the folder of one file it's sent as.
pub(crate) fn wire_file(
    f: &native::TaskFile,
) -> std::result::Result<(WireFile, Outgoing), TaskError> {
    let real = std::fs::canonicalize(&f.path)
        .map_err(|e| TaskError::failed(format!("{}: {e}", f.path.display())))?;
    let (Some(dir), Some(file)) = (real.parent(), real.file_name().and_then(|n| n.to_str())) else {
        return Err(TaskError::failed(format!(
            "{} can't be sent to another machine (its name)",
            f.path.display()
        )));
    };
    let o = outgoing(dir, &[file.to_string()], &[]);
    if o.manifest.is_empty() {
        return Err(TaskError::failed(format!(
            "{} isn't a file",
            f.path.display()
        )));
    }
    let w = WireFile {
        name: f.name.clone(),
        fp: o.fp.clone(),
        file: file.to_string(),
        keep: f.keep,
        ..WireFile::default()
    };
    Ok((w, o))
}

async fn drive<F, Fut>(dial: F, there: &There, task: &Task) -> std::result::Result<Value, TaskError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = std::result::Result<Arc<Session>, String>>,
{
    let name = there.name.as_str();
    let session = dial().await.map_err(TaskError::away)?;
    let run = new_id();
    let mut over = Over {
        session: session.clone(),
        run: run.clone(),
        fps: Vec::new(),
    };
    let away = |e: fusion_config::PyError| stopped(name, &e);
    greet(&session, there, task).await?;

    // the files, one folder each; a model already there isn't sent again
    let mut files: Vec<(WireFile, Outgoing)> = Vec::new();
    for f in &task.files {
        let (mut w, mut o) = wire_file(f)?;
        if !f.keep {
            // this task's own copy: deleted with it, so never shared with another task
            let mut h = Sha256::new();
            h.update(o.fp.as_bytes());
            h.update(run.as_bytes());
            h.update(f.name.as_bytes());
            o.fp = peer::hex(&h.finalize()[..16]);
            w.fp = o.fp.clone();
            over.fps.push(o.fp.clone());
        }
        files.push((w, o));
    }
    send_shared(&session, there, &files).await?;

    let order = WireOrder {
        kind: task.kind.clone(),
        version: task.version,
        params: task.params.clone(),
        files: files.into_iter().map(|(w, _)| w).collect(),
        timeout_s: task.timeout.as_secs().max(1),
    };
    let order = serde_json::to_string(&order).map_err(|e| TaskError::failed(e.to_string()))?;
    let started = session
        .request(
            d(vec![
                ("t", s("step.run")),
                ("run", s(&run)),
                ("order", s(order)),
            ]),
            60.0,
        )
        .await
        .map_err(away)?;
    faulted(started, name)?;

    let mut broken = 0;
    loop {
        let msg = d(vec![
            ("t", s("step.wait")),
            ("run", s(&run)),
            ("hold", int(HOLD.as_secs() as i64)),
        ]);
        match over.session.request(msg, HOLD.as_secs_f64() + 20.0).await {
            Ok(m) => {
                broken = 0;
                let m = faulted(m, name)?;
                if let Some(Py::Str(r)) = m.get_str("result") {
                    return serde_json::from_str(r).map_err(|e| {
                        TaskError::failed(format!("{name}'s answer can't be read: {e}"))
                    });
                }
            }
            // the link broke, maybe not the task: ask again on a new one
            Err(e) => {
                broken += 1;
                if broken > REDIALS {
                    return Err(away(e));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Ok(s) = dial().await {
                    let old = std::mem::replace(&mut over.session, s);
                    old.close().await;
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ the node's side

pub(crate) type Answer = std::result::Result<String, TaskError>;

struct TaskRun {
    peer: String,
    cancel: Arc<AtomicBool>,
    answer: watch::Receiver<Option<Answer>>,
    /// When the machine that asked last asked about it.
    seen: Instant,
}

fn runs() -> &'static Mutex<HashMap<String, TaskRun>> {
    static R: OnceLock<Mutex<HashMap<String, TaskRun>>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// One task at a time: a GPU does one whisper run faster than two at once, and has the memory for one.
pub(crate) fn gate() -> Arc<Semaphore> {
    static G: OnceLock<Arc<Semaphore>> = OnceLock::new();
    G.get_or_init(|| Arc::new(Semaphore::new(1))).clone()
}

fn drop_files(home: &Path, fps: &[String]) {
    for fp in fps.iter().filter(|fp| hex_id(fp, 32)) {
        let dir = cache_dir(home, fp);
        let _ = std::fs::remove_file(dir.with_extension("part"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A node's answers to the machine sending it a step's work. A refusal is an answer (`fault`), so the asker can
/// tell it from a broken link.
pub async fn on_node(home: &Path, peer_id: &str, t: &str, msg: Dict) -> Result<Dict> {
    let worker = native::worker().filter(|_| serves_others(home));
    if t == "step.hello" {
        let why = if native::worker().is_none() {
            "its Fusion can't run steps for other machines"
        } else if worker.is_none() {
            "it's set not to run things for other nodes (its Settings › Sandboxes)"
        } else {
            ""
        };
        let (steps, device) = hello(home).unwrap_or((Py::List(Vec::new()), s("")));
        return Ok(d(vec![
            ("steps", steps),
            ("device", device),
            ("gpu", s(crate::nodes::gpu_name())),
            ("why", s(why)),
            ("keeps", int(1)),
        ]));
    }
    // the tasks kept for that machine (ADR-156): their answers are given, and they're ended, whatever the settings
    // say now; a new one needs a worker that does this step
    if matches!(t, "step.begin" | "step.piece" | "step.ready" | "step.tasks")
        || (matches!(t, "step.wait" | "step.done") && kept_here(home, peer_id, &msg))
    {
        if t == "step.begin" {
            let order: WireOrder = serde_json::from_str(&text(&msg, "order")).unwrap_or_default();
            if let Err(e) = offered(worker.as_deref(), &order) {
                return Ok(fault(&e));
            }
        }
        let kept = Kept::of(home).map_err(|e| bad(format!("its disk: {e}")))?;
        if t == "step.done" {
            kept.done(peer_id, &text(&msg, "run"));
            return Ok(Dict::new());
        }
        if let Some(out) = kept.answer(peer_id, t, &msg).await {
            return out;
        }
    }
    // ending a task is always allowed, also right after the setting was turned off
    if t == "step.done" {
        let run = text(&msg, "run");
        let mut mine = true;
        {
            let mut all = lock(runs());
            if let Some(r) = all.get(&run) {
                mine = r.peer == peer_id;
                if mine {
                    r.cancel.store(true, Ordering::SeqCst);
                    all.remove(&run);
                }
            }
        }
        if mine && let Some(Py::List(l)) = msg.get_str("fps") {
            drop_files(home, &l.iter().map(Py::to_str).collect::<Vec<_>>());
        }
        return Ok(Dict::new());
    }
    let Some(worker) = worker else {
        return Ok(fault(&TaskError::cant(
            "this node doesn't run steps for other nodes",
        )));
    };
    match t {
        "step.have" => Ok(have(home, &msg)),
        "step.put" => put(home, &msg).await,
        "step.run" => Ok(match start(home, peer_id, &msg, worker) {
            Ok(()) => Dict::new(),
            Err(e) => fault(&e),
        }),
        "step.wait" => {
            let run = text(&msg, "run");
            let rx = {
                let mut all = lock(runs());
                all.get_mut(&run).filter(|r| r.peer == peer_id).map(|r| {
                    r.seen = Instant::now();
                    r.answer.clone()
                })
            };
            let Some(mut rx) = rx else {
                return Ok(fault(&TaskError::away(
                    "it no longer knows this task (it restarted)",
                )));
            };
            let hold = Duration::from_secs(number(&msg, "hold").clamp(0, 60) as u64);
            let got = tokio::time::timeout(hold, rx.wait_for(Option::is_some)).await;
            Ok(match got {
                Err(_) => d(vec![("state", s("running"))]),
                Ok(Err(_)) => fault(&TaskError::failed("the task stopped unexpectedly")),
                Ok(Ok(a)) => match a.as_ref() {
                    Some(Ok(v)) => d(vec![("result", s(v))]),
                    Some(Err(e)) => fault(e),
                    None => d(vec![("state", s("running"))]),
                },
            })
        }
        _ => Err(bad("unknown request")),
    }
}

/// Whether this machine does that step for others, in that version.
fn offered(
    worker: Option<&dyn native::Worker>,
    wire: &WireOrder,
) -> std::result::Result<(), TaskError> {
    let Some(w) = worker else {
        return Err(TaskError::cant(
            "this node doesn't run steps for other nodes",
        ));
    };
    if w.offers()
        .iter()
        .any(|(k, v)| *k == wire.kind && *v == wire.version)
    {
        return Ok(());
    }
    Err(TaskError::cant(format!(
        "it can't run {}",
        native::tag(&wire.kind, wire.version)
    )))
}

/// Whether the request is about a task kept for that machine. (Nothing is read, or made, where none ever was.)
fn kept_here(home: &Path, peer: &str, msg: &Dict) -> bool {
    Kept::any(home) && Kept::of(home).is_ok_and(|k| k.has(peer, &text(msg, "run")))
}

fn start(
    home: &Path,
    peer_id: &str,
    msg: &Dict,
    worker: Arc<dyn native::Worker>,
) -> std::result::Result<(), TaskError> {
    let run = text(msg, "run");
    if !hex_id(&run, 16) {
        return Err(TaskError::cant("a bad run id"));
    }
    let wire: WireOrder = serde_json::from_str(&text(msg, "order"))
        .map_err(|e| TaskError::cant(format!("a bad order: {e}")))?;
    offered(Some(worker.as_ref()), &wire)?;
    let mut files = BTreeMap::new();
    let mut private = Vec::new();
    for f in &wire.files {
        let plain = crate::kept::plain(&f.file);
        let dir = cache_dir(home, &f.fp);
        if !hex_id(&f.fp, 32) || !plain || !dir.join(".fusion-ok").is_file() {
            return Err(TaskError::away(format!("the {} didn't arrive", f.name)));
        }
        touch(&dir);
        files.insert(f.name.clone(), dir.join(&f.file));
        if !f.keep {
            private.push(f.fp.clone());
        }
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = watch::channel(None);
    {
        let mut all = lock(runs());
        // answers nobody came back for
        all.retain(|_, r| r.answer.borrow().is_none() || r.seen.elapsed() < ABANDONED);
        if all.contains_key(&run) {
            return Err(TaskError::cant("that task is already here"));
        }
        all.insert(
            run.clone(),
            TaskRun {
                peer: peer_id.to_string(),
                cancel: cancel.clone(),
                answer: rx,
                seen: Instant::now(),
            },
        );
    }
    let order = Order {
        kind: wire.kind,
        params: wire.params,
        files,
    };
    let timeout = Duration::from_secs(wire.timeout_s.max(1));
    let home = home.to_path_buf();
    tokio::spawn(async move {
        let out = tokio::select! {
            r = work(worker, order, cancel.clone(), timeout) => r,
            e = given_up(&run, &cancel) => Err(e),
        };
        // the work looks at it if it's still going
        cancel.store(true, Ordering::SeqCst);
        drop_files(&home, &private);
        let out = out
            .and_then(|v| serde_json::to_string(&v).map_err(|e| TaskError::failed(e.to_string())));
        let _ = tx.send(Some(out));
    });
    Ok(())
}

/// Ends when the task is no longer wanted: cancelled, or nobody has asked about it for a while.
async fn given_up(run: &str, cancel: &AtomicBool) -> TaskError {
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if cancel.load(Ordering::SeqCst) {
            return TaskError::new(Fault::Cancelled, "stopped");
        }
        let gone = lock(runs())
            .get(run)
            .is_none_or(|r| r.seen.elapsed() > ABANDONED);
        if gone {
            return TaskError::new(
                Fault::Cancelled,
                "stopped: the machine that asked went away",
            );
        }
    }
}

async fn work(
    worker: Arc<dyn native::Worker>,
    order: Order,
    cancel: Arc<AtomicBool>,
    timeout: Duration,
) -> std::result::Result<Value, TaskError> {
    let permit = gate()
        .acquire_owned()
        .await
        .map_err(|_| TaskError::away("it's shutting down"))?;
    let doing = tokio::task::spawn_blocking(move || {
        // held until the work really ends, also when it was given up on
        let _permit = permit;
        if cancel.load(Ordering::SeqCst) {
            return Err(TaskError::new(Fault::Cancelled, "stopped"));
        }
        worker.run(&order, &cancel)
    });
    match tokio::time::timeout(timeout, doing).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(TaskError::failed(format!("the work stopped: {e}"))),
        Err(_) => Err(TaskError::failed(format!(
            "it took over {} minutes",
            timeout.as_secs().div_ceil(60)
        ))),
    }
}

/// The tests that put in a worker of their own take turns.
#[cfg(test)]
pub(crate) static WORKER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU32;

    use serde_json::json;

    use super::*;
    use crate::peer::{Handler, Identity, connect, serve};

    /// Reads its files, answers with what they said; `wait` in the params makes it run until cancelled.
    #[derive(Default)]
    struct FakeWhisper {
        ran: AtomicU32,
        cancelled: AtomicBool,
        saw: Mutex<Vec<PathBuf>>,
    }

    impl native::Worker for FakeWhisper {
        fn offers(&self) -> Vec<(String, u32)> {
            vec![("asr.whisper".into(), 1)]
        }
        fn device(&self) -> String {
            "cuda".into()
        }
        fn run(
            &self,
            o: &Order,
            cancel: &Arc<AtomicBool>,
        ) -> std::result::Result<Value, TaskError> {
            self.ran.fetch_add(1, Ordering::SeqCst);
            lock(&self.saw).extend(o.files.values().cloned());
            while o.params["wait"] == json!(true) {
                if cancel.load(Ordering::SeqCst) {
                    self.cancelled.store(true, Ordering::SeqCst);
                    return Err(TaskError::new(Fault::Cancelled, "stopped"));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if o.params["fail"] == json!(true) {
                return Err(TaskError::failed("the model can't be read"));
            }
            let read = |n: &str| std::fs::read_to_string(&o.files[n]).unwrap_or_default();
            Ok(json!({"heard": read("audio"), "with": read("model")}))
        }
    }

    fn task(dir: &Path, params: Value) -> Task {
        std::fs::create_dir_all(dir).unwrap();
        for (f, body) in [("talk.wav", "hello there"), ("tiny.bin", "a model")] {
            if !dir.join(f).exists() {
                std::fs::write(dir.join(f), body).unwrap();
            }
        }
        Task {
            kind: "asr.whisper".into(),
            version: 1,
            what: "whisper".into(),
            params,
            files: vec![
                native::TaskFile {
                    name: "audio".into(),
                    path: dir.join("talk.wav"),
                    keep: false,
                },
                native::TaskFile {
                    name: "model".into(),
                    path: dir.join("tiny.bin"),
                    keep: true,
                },
            ],
            timeout: Duration::from_secs(30),
        }
    }

    fn cached(home: &Path) -> usize {
        std::fs::read_dir(crate::sandboxes::root(home).join("cache"))
            .map(|r| r.count())
            .unwrap_or(0)
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..400 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never happened: {what}");
    }

    /// A big file whose link breaks half-way isn't sent again from the start, and sending it writes nothing here.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_model_cut_off_goes_on_from_where_it_stopped() {
        const MIB: usize = 1024 * 1024;
        let base = std::env::temp_dir().join(format!("fusion-steps-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (hub, node, files) = (base.join("hub"), base.join("node"), base.join("files"));
        for f in [&hub, &node, &files] {
            std::fs::create_dir_all(f).unwrap();
        }
        let model: Vec<u8> = (0..6 * MIB as u32).map(|i| (i / 7 % 251) as u8).collect();
        std::fs::write(files.join("big.bin"), &model).unwrap();
        let file = native::TaskFile {
            name: "model".into(),
            path: files.join("big.bin"),
            keep: true,
        };
        let one = [wire_file(&file).unwrap()];
        let fp = one[0].0.fp.clone();
        let there = There {
            id: "NODE".into(),
            name: "gpu box".into(),
            rented: false,
        };

        // what each piece said, and after how many the link breaks
        let pieces: Arc<Mutex<Vec<(i64, usize)>>> = Arc::default();
        let cut_after = Arc::new(AtomicU32::new(3));
        let a = Arc::new(Identity::load(&hub).unwrap());
        let b = Arc::new(Identity::load(&node).unwrap());
        let (home, pieces2, cut2) = (node.clone(), pieces.clone(), cut_after.clone());
        let on: Handler = Arc::new(move |m: Dict| {
            let (home, pieces, cut) = (home.clone(), pieces2.clone(), cut2.clone());
            Box::pin(async move {
                if text(&m, "t") == "step.have" {
                    return Ok(have(&home, &m));
                }
                let n = {
                    let mut all = lock(&pieces);
                    all.push((number(&m, "offset"), text(&m, "data").len()));
                    all.len() as u32
                };
                let out = put(&home, &m).await;
                if n == cut.load(Ordering::SeqCst) {
                    return Err(bad("the link broke"));
                }
                out
            })
        });
        let server = serve(
            "127.0.0.1",
            0,
            b.clone(),
            Arc::new(|_| Box::pin(async { true })),
            Arc::new(move |ch| {
                let s = Session::new(ch, on.clone()).start();
                Box::pin(async move { s.closed.wait().await })
            }),
        )
        .await
        .unwrap();
        let at = format!("127.0.0.1:{}", server.port);
        let nothing: Handler = Arc::new(|_| Box::pin(async { Ok(Dict::new()) }));
        let send = async || {
            let ch = connect(&at, &a, 8.0).await.unwrap();
            let s = Session::new(Arc::new(ch), nothing.clone()).start();
            let out = send_shared(&s, &there, &one).await;
            s.close().await;
            out
        };
        let part = cache_dir(&node, &fp).with_extension("part");

        // broken after three pieces, which stay there
        assert_eq!(send().await.unwrap_err().fault, Fault::Away);
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 3 * MIB as u64);
        // the rest, and only the rest: 6 MiB and the tar's own few bytes are 7 pieces in all
        send().await.unwrap();
        let said: Vec<i64> = lock(&pieces).iter().map(|p| p.0 / MIB as i64).collect();
        assert_eq!(said, (0..7).collect::<Vec<_>>());
        let got = cache_dir(&node, &fp).join("big.bin");
        assert!(std::fs::read(&got).unwrap() == model);
        assert!(!part.exists());
        // it's there now
        send().await.unwrap();
        assert_eq!(lock(&pieces).len(), 7);

        // what arrived was damaged meanwhile: noticed, and sent again from the start
        std::fs::remove_dir_all(cache_dir(&node, &fp)).unwrap();
        std::fs::write(&part, vec![9; 2 * MIB]).unwrap();
        let e = send().await.unwrap_err();
        assert!(e.message.contains("SHA-256"), "{e}");
        assert!(!part.exists());
        send().await.unwrap();
        assert!(std::fs::read(&got).unwrap() == model);
        // all of it had arrived, and only the end was missed
        std::fs::remove_dir_all(cache_dir(&node, &fp)).unwrap();
        let whole = fusion_sandbox::sync::pack(&files, [&"big.bin".to_string()], Vec::new());
        std::fs::write(&part, whole.unwrap()).unwrap();
        let before = lock(&pieces).len();
        send().await.unwrap();
        assert_eq!(
            lock(&pieces)[before..].iter().map(|p| p.1).sum::<usize>(),
            0
        );
        assert!(std::fs::read(&got).unwrap() == model);

        // nothing was written on the side that sent
        assert!(!crate::sandboxes::root(&hub).exists());
        server.close();
        let _ = std::fs::remove_dir_all(&base);
    }

    // one test: the process has one worker
    #[tokio::test(flavor = "multi_thread")]
    async fn a_step_runs_on_the_other_machine_over_the_link() {
        let _one = WORKER.lock().await;
        let base = std::env::temp_dir().join(format!("fusion-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (hub, node) = (base.join("hub"), base.join("node"));
        std::fs::create_dir_all(&node).unwrap();
        let fake = Arc::new(FakeWhisper::default());
        native::set_worker(Some(fake.clone()));

        let a = Arc::new(Identity::load(&hub).unwrap());
        let b = Arc::new(Identity::load(&node).unwrap());
        let puts = Arc::new(AtomicU32::new(0));
        let (node2, puts2) = (node.clone(), puts.clone());
        let on: Handler = Arc::new(move |m: Dict| {
            let (home, puts) = (node2.clone(), puts2.clone());
            Box::pin(async move {
                let t = text(&m, "t");
                if t == "step.put" {
                    puts.fetch_add(1, Ordering::SeqCst);
                }
                on_node(&home, "HUB", &t, m).await
            })
        });
        let server = serve(
            "127.0.0.1",
            0,
            b.clone(),
            Arc::new(|_| Box::pin(async { true })),
            Arc::new(move |ch| {
                let s = Session::new(ch, on.clone()).start();
                Box::pin(async move { s.closed.wait().await })
            }),
        )
        .await
        .unwrap();
        let at = format!("127.0.0.1:{}", server.port);
        let nothing: Handler = Arc::new(|_| Box::pin(async { Ok(Dict::new()) }));
        let last: Arc<Mutex<Option<Arc<Session>>>> = Arc::default();
        let last2 = last.clone();
        let dial = move || {
            let (at, a, nothing, last) = (at.clone(), a.clone(), nothing.clone(), last2.clone());
            async move {
                let ch = connect(&at, &a, 8.0).await.map_err(|e| e.message)?;
                let s = Session::new(Arc::new(ch), nothing).start();
                *lock(&last) = Some(s.clone());
                Ok(s)
            }
        };
        let there = There {
            id: "NODE".into(),
            name: "gpu box".into(),
            rented: false,
        };
        let files = base.join("files");

        // there and back; the model stays there, the audio doesn't
        let out = drive(&dial, &there, &task(&files, json!({})))
            .await
            .unwrap();
        assert_eq!(out, json!({"heard": "hello there", "with": "a model"}));
        assert_eq!(puts.load(Ordering::SeqCst), 2);
        assert!(lock(&fake.saw).iter().all(|p| p.starts_with(&node)));
        until("the audio deleted", || cached(&node) == 1).await;

        // the second time only the audio is sent
        drive(&dial, &there, &task(&files, json!({})))
            .await
            .unwrap();
        assert_eq!(puts.load(Ordering::SeqCst), 3);

        // the work's own failure comes back as one
        let e = drive(&dial, &there, &task(&files, json!({"fail": true})))
            .await
            .unwrap_err();
        assert_eq!(e.fault, Fault::Failed);
        assert!(e.message.contains("gpu box"), "{e}");

        // a step the other Fusion doesn't have
        let mut t = task(&files, json!({}));
        t.version = 2;
        let e = drive(&dial, &there, &t).await.unwrap_err();
        assert_eq!(e.fault, Fault::Cant);

        // the link breaks while it runs: the answer still comes, over a new one
        let ran = fake.ran.load(Ordering::SeqCst);
        let slow = tokio::spawn({
            let (dial, t) = (dial.clone(), task(&files, json!({"wait": true})));
            async move {
                let there = There {
                    id: "NODE".into(),
                    name: "gpu box".into(),
                    rented: false,
                };
                drive(&dial, &there, &t).await
            }
        });
        until("it runs", || fake.ran.load(Ordering::SeqCst) > ran).await;
        let first = lock(&last).clone().unwrap();
        first.close().await;
        until("a new link", || {
            lock(&last)
                .as_ref()
                .is_some_and(|s| !Arc::ptr_eq(s, &first))
        })
        .await;
        assert!(!slow.is_finished());

        // dropped here: stopped there, and its audio deleted
        slow.abort();
        until("stopped there", || fake.cancelled.load(Ordering::SeqCst)).await;
        until("its audio deleted", || cached(&node) == 1).await;
        until("forgotten there", || lock(runs()).is_empty()).await;

        // turned off for other nodes
        std::fs::write(node.join("sandboxes.json"), r#"{"serve_nodes": false}"#).unwrap();
        let e = drive(&dial, &there, &task(&files, json!({})))
            .await
            .unwrap_err();
        assert_eq!(e.fault, Fault::Cant);
        assert!(e.message.contains("set not to"), "{e}");
        assert!(hello(&node).is_none());

        // what a picker says of a node, from its last hello
        let peer = |steps: &str, device: &str, gpu: &str, at: &str| {
            d(vec![
                ("id", s("N1")),
                ("name", s("box")),
                ("addresses", Py::List(vec![s(at)])),
                (
                    "info",
                    Py::Dict(d(vec![
                        ("steps", Py::List(vec![s(steps)])),
                        ("steps_device", s(device)),
                        ("gpu", s(gpu)),
                    ])),
                ),
            ])
        };
        let mesh = fusion_sandbox::route::MESH;
        let see = |p: &Dict| {
            let m = machine(p, "asr.whisper", mesh);
            (m.machine.ready, m.gpu)
        };
        let at = "10.0.20.11:8790";
        assert_eq!(see(&peer("asr.whisper@1", "cuda", "RTX", at)), (true, true));
        assert_eq!(see(&peer("asr.whisper@1", "cpu", "RTX", at)), (true, false));
        assert_eq!(
            see(&peer("asr.whisper@9", "cuda", "RTX", at)),
            (false, false)
        );
        assert!(!see(&peer("asr.whisper@1", "cuda", "RTX", "8.8.8.8")).0);

        native::set_worker(None);
        server.close();
        let _ = std::fs::remove_dir_all(&base);
    }
}
