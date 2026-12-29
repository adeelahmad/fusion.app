//! pytts/nodes.py: other machines running pytts, each a full node that keeps in step with the others
//! whenever they can reach each other. The service listens, and syncs with every node every so often
//! (replicate.rs over peer.rs); a file both nodes can see is claimed by the first that starts on it;
//! a node set up over SSH gets pytts copied there, its settings, both nodes each other's keys, and a
//! service that carries on when this machine is off.

use std::io::{BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_catalogue::clock;
use fusion_catalogue::store::is_busy;
use fusion_config::{Env, Paths, PyError, Result, Settings};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use sha1::Digest as _;

use crate::peer::{self, BoxFuture, Event, Handler, Identity, Server, Session, described};
use crate::replicate::{self as r, PathMap, blocking, head};
use crate::sends::Inbox;
use crate::turn::Turns;
use crate::{crossbuild, releases};

pub const DEFAULT_PORT: i64 = 8790;
pub const ENV_FILE: &str = "node.env";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

pub(crate) fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn py_int(v: &Py) -> Result<i64> {
    fusion_reads::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

fn py_float(v: &Py) -> Result<f64> {
    fusion_reads::py::py_float(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

fn truthy_or<'a>(v: &'a Py, default: &'a Py) -> &'a Py {
    if v.truthy() { v } else { default }
}

/// `socket.gethostname()`.
#[cfg(unix)]
pub fn hostname() -> String {
    nix::unistd::gethostname()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// `socket.gethostname()` (Windows: the DNS host name, as CPython asks for it).
#[cfg(not(unix))]
pub fn hostname() -> String {
    fusion_config::win::hostname().unwrap_or_default()
}

/// What the original takes from its settings module: the settings, the environment, pytts's home.
#[derive(Clone)]
pub struct Ctx {
    pub cfg: Settings,
    pub env: Env,
    pub paths: Paths,
}

impl Ctx {
    pub fn home(&self) -> PathBuf {
        PathBuf::from(self.paths.home.to_string())
    }

    fn text(&self, name: &str) -> String {
        fusion_reads::py::str_or_empty(self.cfg.get(name))
    }

    /// `getattr(cfg, "node_name", "") or socket.gethostname()`.
    pub fn node_name(&self) -> String {
        let n = self.text("node_name");
        if n.is_empty() { hostname() } else { n }
    }
}

pub fn identity(ctx: &Ctx) -> Result<Identity> {
    Identity::load(&ctx.home())
}

/// The overrides node.env gave this node, for the programs it runs (Rust can't change its own
/// environment safely once threads run, so they go to each child process instead).
static NODE_ENV: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// node.env (KEY=VALUE lines: this node's environment overrides).
pub fn load_env(ctx: &Ctx) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(ctx.home().join(ENV_FILE)) {
        for line in pycompat::splitlines(&text) {
            let line = pycompat::strip(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let (k, v) = (
                    pycompat::strip(k).to_string(),
                    pycompat::strip(v).to_string(),
                );
                match out.iter_mut().find(|(x, _)| *x == k) {
                    Some(slot) => slot.1 = v,
                    None => out.push((k, v)),
                }
            }
        }
    }
    *lock(&NODE_ENV) = out.clone();
    out
}

/// What load_env read last.
pub fn node_env() -> Vec<(String, String)> {
    lock(&NODE_ENV).clone()
}

pub fn write_env(ctx: &Ctx, env: &[(String, String)]) -> Result<()> {
    let p = ctx.home().join(ENV_FILE);
    let shown = p.to_string_lossy().to_string();
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    }
    let bad: Vec<&str> = env
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| {
            let bare = k.replace('_', "");
            bare.is_empty()
                || !bare.chars().all(pycompat::is_alnum)
                || k.chars().next().is_some_and(pycompat::is_digit)
        })
        .collect();
    if !bad.is_empty() {
        return Err(PyError::new(
            "ValueError",
            format!("not environment variable names: {}", bad.join(", ")),
        ));
    }
    let text: String = env.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    std::fs::write(&p, text).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    }
    Ok(())
}

// --------------------------------------------------------------------------------- peers

/// The nodes this one syncs with (an SSH password, if one was kept, never shown).
pub fn peers(st: &Store) -> Result<Vec<Dict>> {
    r::ensure(st)?;
    let mut rows = db::all(st, "SELECT * FROM peers ORDER BY name", &[])?;
    for row in &mut rows {
        for k in ["addresses", "options", "info"] {
            let v = at(row, k).clone();
            let value = if v.truthy() {
                pycompat::json_loads(&v.to_str()).map_err(|e| PyError::parse(&e, "ValueError"))?
            } else if k == "addresses" {
                Py::List(Vec::new())
            } else {
                Py::Dict(Dict::new())
            };
            row.insert(s(k), value);
        }
        if let Some((_, Py::Dict(opts))) = row
            .0
            .iter_mut()
            .find(|(k, _)| k.str_value() == Some("options"))
            && let Some((_, Py::Dict(ssh))) = opts
                .0
                .iter_mut()
                .find(|(k, _)| k.str_value() == Some("ssh"))
        {
            ssh.remove_str("password");
        }
    }
    Ok(rows)
}

pub fn add_peer(
    st: &Store,
    ctx: &Ctx,
    pubkey: &str,
    name: &str,
    addresses: &Py,
    options: &Py,
) -> Result<String> {
    r::ensure(st)?;
    let public = peer::from_hex(pycompat::strip(pubkey))?;
    if public.len() != 32 {
        return Err(PyError::new("ValueError", "a node's key is 64 hex digits"));
    }
    let pid = peer::node_id(&public);
    if pid == identity(ctx)?.id {
        return Err(PyError::new("ValueError", "that's this node's own key"));
    }
    let addresses = if addresses.truthy() {
        addresses.clone()
    } else {
        Py::List(Vec::new())
    };
    let options = if options.truthy() {
        options.clone()
    } else {
        Py::Dict(Dict::new())
    };
    let _turn = r::turn(st);
    db::exec(
        st,
        "INSERT INTO peers(id, name, pubkey, addresses, options, added, status) VALUES (?, ?, ?, ?, ?, ?, 'new') \
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, addresses = excluded.addresses, \
         options = excluded.options",
        &[
            s(&pid),
            s(if name.is_empty() {
                head(&pid, 7)
            } else {
                name.to_string()
            }),
            s(peer::hex(&public)),
            s(db::dumps(&addresses)),
            s(db::dumps(&options)),
            Py::Float(clock::time()),
        ],
    )?;
    db::commit(st)?;
    Ok(pid)
}

/// A node's name, addresses or options changed (those given).
pub fn update_peer(st: &Store, pid: &str, changes: &Dict) -> Result<()> {
    if db::one(st, "SELECT * FROM peers WHERE id = ?", &[s(pid)])?.is_none() {
        return Err(db::key_error(format!("no node {pid}")));
    }
    let (mut sets, mut args) = (Vec::new(), Vec::new());
    for k in ["name", "addresses", "options"] {
        if let Some(v) = changes.get_str(k) {
            sets.push(format!("{k} = ?"));
            args.push(if k == "name" {
                v.clone()
            } else {
                s(db::dumps(v))
            });
        }
    }
    if !sets.is_empty() {
        args.push(s(pid));
        let _turn = r::turn(st);
        db::exec(
            st,
            &format!("UPDATE peers SET {} WHERE id = ?", sets.join(", ")),
            &args,
        )?;
        db::commit(st)?;
    }
    Ok(())
}

pub fn remove_peer(st: &Store, pid: &str) -> Result<()> {
    let _turn = r::turn(st);
    db::exec(st, "DELETE FROM peers WHERE id = ?", &[s(pid)])?;
    // (its feeds from before it was replaced too, see `turn`)
    db::exec(
        st,
        "DELETE FROM node_checkpoints WHERE peer = ? OR peer LIKE ?",
        &[s(pid), s(format!("{pid}#%"))],
    )?;
    db::commit(st)
}

/// A program's output in `seconds`, or None.
fn output_within(cmd: &str, args: &[&str], seconds: f64) -> Option<std::process::Output> {
    let child = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let id = child.id();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs_f64(seconds)) {
        Ok(out) => out.ok(),
        Err(_) => {
            // its own child, past its time
            #[cfg(unix)]
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(i32::try_from(id).unwrap_or(0)),
                nix::sys::signal::Signal::SIGKILL,
            );
            #[cfg(not(unix))]
            fusion_config::win::kill(id);
            None
        }
    }
}

static GPU: OnceLock<String> = OnceLock::new();

/// This machine's GPU, found once (nvidia-smi, or Apple silicon).
pub fn gpu_name() -> String {
    GPU.get_or_init(|| {
        let mut gpu = String::new();
        if let Some(out) = output_within(
            "nvidia-smi",
            &["--query-gpu=name,memory.total", "--format=csv,noheader"],
            5.0,
        ) && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let text = pycompat::strip(&text);
            if !text.is_empty() {
                gpu = pycompat::splitlines(text)
                    .first()
                    .map(|l| l.to_string())
                    .unwrap_or_default();
            }
        }
        if gpu.is_empty() && cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
            gpu = "Apple silicon (MPS)".into();
        }
        gpu
    })
    .clone()
}

/// How busy this node's watcher is, for the others (in its hello): {"free": bool, "queued": n, "at":
/// epoch}.
pub static LOAD: Mutex<Dict> = Mutex::new(Dict(Vec::new()));

pub fn hello_info(ctx: &Ctx) -> Dict {
    let gpu = gpu_name();
    let set = py_float(truthy_or(ctx.cfg.get("node_weight"), &int(0))).unwrap_or(0.0);
    let weight = if set != 0.0 {
        set
    } else if !gpu.is_empty() && !gpu.contains("MPS") {
        10.0
    } else if !gpu.is_empty() {
        5.0
    } else {
        1.0
    };
    let mut out = d(vec![
        ("version", s(fusion_config::VERSION)),
        ("name", s(ctx.node_name())),
        ("device", ctx.cfg.get("device").clone()),
        ("gpu", s(gpu)),
        ("weight", Py::Float(weight)),
        // runs sandboxes for other nodes (ADR-100)
        ("sandbox", Py::Bool(crate::sandboxes::serves(&ctx.home()))),
    ]);
    // Fusion's own steps it runs for other nodes, and on what (ADR-134)
    if let Some((steps, device)) = crate::steps::hello(&ctx.home()) {
        out.insert(s("steps"), steps);
        out.insert(s("steps_device"), device);
    }
    // what it is on the mesh (ADR-102)
    if let Some(m) = crate::meshlink::hello(&ctx.home()) {
        out.insert(s("mesh"), m);
    }
    let load = lock(&LOAD).clone();
    if !load.is_empty() {
        out.insert(s("load"), Py::Dict(load));
    }
    out
}

// --------------------------------------------------------------------------------- the service

/// This node's pause (the web app's), for other nodes to pause / resume it.
pub trait Control: Send + Sync {
    fn status(&self) -> Py;
    fn pause(&self, mode: String, by: String) -> BoxFuture<Result<Py>>;
    fn resume(&self, by: String) -> BoxFuture<Result<Py>>;
}

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;
pub type OnEvent = Arc<dyn Fn(Dict) + Send + Sync>;

/// Listen, and sync with every node every so often.
pub struct NodeService {
    pub ctx: Ctx,
    pub store: Arc<Store>,
    log: Log,
    on_event: OnEvent,
    pub ident: Arc<Identity>,
    server: Mutex<Option<Server>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    wake: Arc<Event>,
    /// The nodes being synced with now, since when.
    pub syncing: Mutex<Vec<(String, f64)>>,
    stopping: AtomicBool,
    pub inbox: Arc<Inbox>,
    pub control: Mutex<Option<Arc<dyn Control>>>,
    /// Why it can't listen (said once; tried again with each sync).
    pub not_listening: Mutex<String>,
    /// Who has the node port, when it's taken.
    held_by: Mutex<String>,
    /// When to look for who has it again.
    next_look: Mutex<f64>,
}

type Holder = Arc<OnceLock<Weak<Session>>>;

impl NodeService {
    pub fn new(
        ctx: Ctx,
        store: Arc<Store>,
        log: Log,
        on_event: Option<OnEvent>,
        ident: Option<Identity>,
    ) -> Result<Arc<NodeService>> {
        let on_event = on_event.unwrap_or_else(|| Arc::new(|_| {}));
        let ident = match ident {
            Some(i) => i,
            None => identity(&ctx)?,
        };
        let inbox = Arc::new(Inbox::new(
            ctx.cfg.clone(),
            ctx.env.clone(),
            Some(store.clone()),
            on_event.clone(),
        ));
        Ok(Arc::new(NodeService {
            ctx,
            store,
            log,
            on_event,
            ident: Arc::new(ident),
            server: Mutex::new(None),
            task: Mutex::new(None),
            wake: Arc::default(),
            syncing: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
            inbox,
            control: Mutex::new(None),
            not_listening: Mutex::new(String::new()),
            held_by: Mutex::new(String::new()),
            next_look: Mutex::new(0.0),
        }))
    }

    pub fn port(&self) -> i64 {
        py_int(truthy_or(self.ctx.cfg.get("node_port"), &int(DEFAULT_PORT))).unwrap_or(DEFAULT_PORT)
    }

    pub fn listening(&self) -> bool {
        lock(&self.server).is_some()
    }

    async fn trusted(st: Arc<Store>, public: [u8; 32]) -> bool {
        blocking(move || {
            db::one(
                &st,
                "SELECT 1 FROM peers WHERE pubkey = ?",
                &[s(peer::hex(&public))],
            )
        })
        .await
        .ok()
        .flatten()
        .is_some()
    }

    pub async fn start(self: &Arc<Self>, listen: Option<bool>) -> Result<()> {
        let st = self.store.clone();
        let any = blocking(move || {
            r::ensure(&st)?;
            Ok(db::one(&st, "SELECT 1 FROM peers LIMIT 1", &[])?.is_some())
        })
        .await?;
        if listen.unwrap_or(any) && !self.listening() {
            self.listen().await;
        }
        let mut task = lock(&self.task);
        if task.is_none() {
            let me = self.clone();
            *task = Some(tokio::spawn(async move { me.run_loop().await }));
        }
        Ok(())
    }

    pub async fn listen(self: &Arc<Self>) {
        if self.listening() {
            return;
        }
        let host = match self.ctx.text("node_host") {
            h if h.is_empty() => "0.0.0.0".to_string(),
            h => h,
        };
        let port = self.port();
        let port16 = u16::try_from(port).unwrap_or(0);
        for first in [true, false] {
            let weak = Arc::downgrade(self);
            let st = self.store.clone();
            let served = peer::serve(
                &host,
                port16,
                self.ident.clone(),
                Arc::new(move |k| Box::pin(NodeService::trusted(st.clone(), k))),
                Arc::new(move |ch| {
                    let weak = weak.clone();
                    Box::pin(async move {
                        if let Some(me) = weak.upgrade() {
                            me.on_session(ch).await;
                        }
                    })
                }),
            )
            .await;
            let e = match served {
                Ok(server) => {
                    *lock(&self.server) = Some(server);
                    (self.log)(&format!(
                        "node {}: listening on {host}:{port}",
                        head(&self.ident.id, 7)
                    ));
                    lock(&self.not_listening).clear();
                    return;
                }
                Err(e) => e,
            };
            let taken = fusion_config::ports::in_use(None, &e.message);
            let due = taken && clock::time() >= *lock(&self.next_look);
            if due {
                // who has it (a lookup over every process: not often)
                *lock(&self.next_look) = clock::time() + 300.0;
                let stuck =
                    tokio::task::spawn_blocking(move || fusion_config::ports::stuck_holder(port16))
                        .await
                        .ok()
                        .flatten();
                if first && let Some(h) = &stuck {
                    let pid = h.pid;
                    let stopped = tokio::task::spawn_blocking(move || {
                        fusion_config::ports::stop(pid, Duration::from_secs(8))
                    })
                    .await
                    .unwrap_or(false);
                    if stopped {
                        (self.log)(&format!(
                            "node: port {port} was held by a Fusion that never finished stopping \
                             (pid {pid}): stopped it"
                        ));
                        continue;
                    }
                }
                let held = match stuck {
                    Some(h) => Some(h),
                    None => {
                        tokio::task::spawn_blocking(move || fusion_config::ports::holder(port16))
                            .await
                            .ok()
                            .flatten()
                    }
                };
                *lock(&self.held_by) = held.map_or_else(String::new, |h| {
                    let who = if !h.pytts.is_empty() {
                        format!("Fusion {}", h.pytts)
                    } else if !h.name.is_empty() {
                        h.name.clone()
                    } else {
                        "a program".to_string()
                    };
                    format!("{who} (pid {})", h.pid)
                });
            }
            let held_by = lock(&self.held_by).clone();
            let why = if taken && !held_by.is_empty() {
                format!(
                    "node: can't listen on {host}:{port}: port {port} is taken by {held_by}: stop it, \
                     or give this node another port (node_port)"
                )
            } else {
                format!("node: can't listen on {host}:{port}: {}", e.message)
            };
            // once (it's tried again with each sync, every node_sync_seconds)
            let fresh = {
                let mut last = lock(&self.not_listening);
                let fresh = *last != why;
                if fresh {
                    last.clone_from(&why);
                }
                fresh
            };
            if fresh {
                (self.log)(&why);
            }
            return;
        }
    }

    pub async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.wake.set();
        if let Some(server) = lock(&self.server).as_ref() {
            server.close();
        }
        if let Some(t) = lock(&self.task).take() {
            t.abort();
        }
    }

    pub fn poke(&self) {
        self.wake.set();
    }

    fn handler(self: &Arc<Self>, holder: Holder, peer_id: String) -> Handler {
        let base = r::handler(self.store.clone(), self.ident.id.clone());
        let weak = Arc::downgrade(self);
        Arc::new(move |msg: Dict| {
            let (base, weak, holder, peer_id) =
                (base.clone(), weak.clone(), holder.clone(), peer_id.clone());
            Box::pin(async move {
                let Some(me) = weak.upgrade() else {
                    return base(msg).await;
                };
                me.handle(msg, &holder, &peer_id, base).await
            })
        })
    }

    async fn handle(
        self: &Arc<Self>,
        msg: Dict,
        holder: &Holder,
        peer_id: &str,
        base: Handler,
    ) -> Result<Dict> {
        let t = get(&msg, "t").clone();
        let t = t.str_value().unwrap_or_default();
        if crate::rented::is_rented(peer_id) && !crate::rented::allows(t) {
            // a rented machine never reads or writes the catalogue (ADR-107)
            return Err(PyError::new(
                "PermissionError",
                format!("a rented machine can't ask for {t}"),
            ));
        }
        let control = lock(&self.control).clone();
        match t {
            "hello" => {
                let mut info = hello_info(&self.ctx);
                if let Some(c) = &control {
                    info.insert(s("paused"), c.status());
                }
                Ok(d(vec![
                    ("node", s(&self.ident.id)),
                    ("info", Py::Dict(info)),
                ]))
            }
            // this machine's live readings for the asker's Monitor page: the latest, and those after `since`
            "vitals" => {
                let since = py_float(get(&msg, "since")).unwrap_or(0.0);
                let m = fusion_vitals::monitor::global();
                Ok(d(vec![
                    ("latest", m.latest().map_or(Py::None, Py::Dict)),
                    (
                        "history",
                        Py::List(m.history(since, false).into_iter().map(Py::Dict).collect()),
                    ),
                    (
                        "alerts",
                        Py::List(m.alerts().into_iter().map(Py::Dict).collect()),
                    ),
                ]))
            }
            // the mesh managed by Fusion (ADR-102)
            "mesh.key" | "mesh.join" | "mesh.enrol" | "mesh.leave" => {
                crate::meshlink::answer(self.ctx.home(), self.ctx.node_name(), peer_id, t, &msg)
                    .await
            }
            // another node pausing (or resuming) this node's work
            "pause" | "resume" | "paused" => {
                let Some(c) = control else {
                    return Err(PyError::new(
                        "ValueError",
                        "this node's work can't be paused from another node here (no fusion serve)",
                    ));
                };
                let by = match get(&msg, "by") {
                    x if x.truthy() && !x.to_str().is_empty() => x.to_str(),
                    _ => format!("node {}", head(peer_id, 7)),
                };
                let paused = match t {
                    "pause" => {
                        let mode = match get(&msg, "mode") {
                            x if x.truthy() => x.to_str(),
                            _ => "finish".into(),
                        };
                        c.pause(mode, format!("from {by}")).await?
                    }
                    "resume" => c.resume(format!("from {by}")).await?,
                    _ => c.status(),
                };
                Ok(d(vec![("paused", paused)]))
            }
            // this node's workers (its schedule, its limit), shown or set from another node
            "workers" => {
                let ctx = self.ctx.clone();
                let log = self.log.clone();
                let change = get(&msg, "set").clone();
                let peer = head(peer_id, 7);
                blocking(move || {
                    if let Py::Dict(change) = &change {
                        let who = match get(change, "by") {
                            x if x.truthy() && !x.to_str().is_empty() => x.to_str(),
                            _ => format!("node {peer}"),
                        };
                        let by = format!("from {who}");
                        if let Some(v) = change.get_str("limit") {
                            let off = [Py::None, s(""), int(0), Py::Bool(false)].contains(v);
                            let value = if off { None } else { Some(py_int(v)?) };
                            fusion_reads::limit::save(&ctx.cfg, &ctx.env, value, &by)?;
                        }
                        if let Some(rows) = change.get_str("schedule") {
                            fusion_reads::limit::save_schedule(&ctx.cfg, &ctx.env, rows, &by)?;
                        }
                        log(&format!("node: workers set {by}"));
                    }
                    let mut view = fusion_reads::limit::view(&ctx.cfg, &ctx.env)?;
                    view.insert(s("name"), s(ctx.node_name()));
                    Ok(d(vec![("workers", Py::Dict(view))]))
                })
                .await
            }
            // the other node wants us to take its changes too, over this connection
            "pull" => {
                let Some(session) = holder.get().and_then(Weak::upgrade) else {
                    return Err(peer::peer_error("the other node went away"));
                };
                let mut notes = Vec::new();
                let counts = self.pull_from(&session, peer_id, Some(&mut notes)).await?;
                let mut out = d(vec![("counts", Py::Dict(r::counts_dict(&counts)))]);
                if let Some(n) = notes.first() {
                    out.insert(s("busy"), s(n));
                }
                Ok(out)
            }
            // a recording sent here to be transcribed
            t if t.starts_with("put.") => self.inbox.handle(msg, peer_id.to_string()).await,
            // a sandbox this machine runs for another (ADR-100), and that one's answers while it runs
            "sandbox.rpc" | "sandbox.ports" => {
                let session = holder.get().and_then(Weak::upgrade);
                crate::sandboxes::on_host(session, peer_id, t, &msg).await
            }
            t if t.starts_with("sandbox.") => {
                let session = holder.get().and_then(Weak::upgrade);
                crate::sandboxes::on_node(self, session, peer_id, t, msg).await
            }
            // one of Fusion's own steps, run here for another node (ADR-134)
            t if t.starts_with("step.") => {
                crate::steps::on_node(&self.ctx.home(), peer_id, t, msg).await
            }
            // is there such a folder here (one to watch on this node)?
            "folder" => {
                let raw = match get(&msg, "path") {
                    x if x.truthy() => x.to_str(),
                    _ => String::new(),
                };
                let p = fusion_config::path::PurePath::new(&raw)
                    .expanduser(&self.ctx.env)?
                    .to_string();
                Ok(d(vec![
                    ("exists", Py::Bool(Path::new(&p).is_dir())),
                    ("path", s(p)),
                ]))
            }
            // a storage remote another node shares (to watch the same folders on it here)
            "remotes" => {
                let ctx = self.ctx.clone();
                let sections = match get(&msg, "sections") {
                    Py::List(x) => x.clone(),
                    _ => Vec::new(),
                };
                let replace = get(&msg, "replace").truthy();
                let got = blocking(move || {
                    let home = ctx.home();
                    let c = fusion_reads::storage::Ctx {
                        cfg: &ctx.cfg,
                        env: &ctx.env,
                        home: &home,
                    };
                    fusion_reads::storage::import_remotes(&c, &sections, replace)
                })
                .await?;
                let said: Vec<String> = got
                    .iter()
                    .map(|(k, v)| format!("{} {}", k.to_str(), v.to_str()))
                    .collect();
                (self.log)(&format!(
                    "node: remotes from {}: {}",
                    head(peer_id, 7),
                    said.join(", ")
                ));
                Ok(d(vec![("results", Py::Dict(got))]))
            }
            // another node's DBpedia question, answered from this machine's own services only (ADR-101)
            "dbpedia" => {
                let cfg = self.ctx.cfg.clone();
                blocking(move || fusion_reads::dbpedia::serve(&cfg, &msg)).await
            }
            // this machine's DBpedia service VM, started, stopped or looked at from another node
            "dbpedia.service" => {
                let action = match get(&msg, "action") {
                    x if x.truthy() => x.to_str(),
                    _ => "state".into(),
                };
                if !["start", "stop", "state"].contains(&action.as_str()) {
                    return Err(PyError::new("ValueError", "action: start, stop or state"));
                }
                (self.log)(&format!(
                    "node: DBpedia service {action} from {}",
                    head(peer_id, 7)
                ));
                blocking(move || fusion_reads::dbpedia::service(&action)).await
            }
            _ => base(msg).await,
        }
    }

    fn run_session(self: &Arc<Self>, ch: Arc<peer::Channel>, peer_id: &str) -> Arc<Session> {
        let holder: Holder = Arc::default();
        let turns = (Turns::of(&self.ctx.home()), peer_id.to_string());
        let handler = self.handler(holder.clone(), peer_id.to_string());
        let session = Session::with(ch, handler, Some(turns)).start();
        let _ = holder.set(Arc::downgrade(&session));
        session
    }

    /// A session with a node (its addresses in turn), for requests other than a sync.
    pub async fn session_to(self: &Arc<Self>, p: &Dict) -> Result<Arc<Session>> {
        let mut errors = Vec::new();
        let pubkey = get(p, "pubkey").to_str();
        let pid = get(p, "id").to_str();
        // on the mesh first, when both are on it (ADR-102)
        for addr in crate::meshlink::reach(p, DEFAULT_PORT) {
            let (host, port) = peer::parse_address(&addr, DEFAULT_PORT);
            let ch = match peer::connect(&format!("{host}:{port}"), &self.ident, 8.0).await {
                Ok(ch) => Arc::new(ch),
                Err(e) => {
                    errors.push(format!("{addr}: {}", described(&e)));
                    continue;
                }
            };
            if peer::hex(&ch.remote) != pubkey {
                ch.close().await;
                errors.push(format!(
                    "{addr}: a different node answered (its key doesn't match)"
                ));
                continue;
            }
            return Ok(self.run_session(ch, &pid));
        }
        Err(peer::peer_error(if errors.is_empty() {
            "no address to try".to_string()
        } else {
            errors.join("; ")
        }))
    }

    /// One request to one node.
    pub async fn ask(self: &Arc<Self>, peer_id: &str, msg: Dict, timeout: f64) -> Result<Dict> {
        let st = self.store.clone();
        let all = blocking(move || peers(&st)).await?;
        let Some(p) = all.into_iter().find(|x| get(x, "id").to_str() == peer_id) else {
            return Err(db::key_error("no such node"));
        };
        let session = self.session_to(&p).await?;
        let out = session.request(msg, timeout).await;
        session.close().await;
        out
    }

    /// The same, where None says that the node can't be reached now, or went away before it answered.
    pub async fn ask_if_up(
        self: &Arc<Self>,
        peer_id: &str,
        msg: Dict,
        timeout: f64,
    ) -> Result<Option<Dict>> {
        let st = self.store.clone();
        let all = blocking(move || peers(&st)).await?;
        let Some(p) = all.into_iter().find(|x| get(x, "id").to_str() == peer_id) else {
            return Err(db::key_error("no such node"));
        };
        let Ok(session) = self.session_to(&p).await else {
            return Ok(None);
        };
        let out = session.request(msg, timeout).await;
        let lost = session.closed.is_set();
        session.close().await;
        match out {
            Err(e) if lost || e.kind == "TimeoutError" => {
                fusion_reads::logs::info(&format!("node: {}: {}", head(peer_id, 7), e.message));
                Ok(None)
            }
            out => out.map(Some),
        }
    }

    async fn pull_from(
        &self,
        session: &Session,
        peer_id: &str,
        notes: Option<&mut Vec<String>>,
    ) -> Result<r::Counts> {
        let (st, pid) = (self.store.clone(), peer_id.to_string());
        let paths = blocking(move || {
            let p = db::one(&st, "SELECT options FROM peers WHERE id = ?", &[s(&pid)])?;
            let opts = match p.as_ref().map(|p| at(p, "options").clone()) {
                Some(v) if v.truthy() => pycompat::json_loads(&v.to_str())
                    .map_err(|e| PyError::parse(&e, "ValueError"))?,
                _ => Py::Dict(Dict::new()),
            };
            let pairs = match &opts {
                Py::Dict(o) => get(o, "paths").clone(),
                _ => Py::None,
            };
            Ok(PathMap::new(&pairs))
        })
        .await?;
        let feed = Turns::of(&self.ctx.home()).feed(peer_id);
        let counts = r::pull(
            &self.store,
            session,
            (peer_id, &feed),
            &self.ident.id,
            &paths,
            notes,
        )
        .await?;
        if counts
            .iter()
            .any(|(k, _)| ["take", "take-conflict", "keep-conflict"].contains(&k.as_str()))
        {
            (self.on_event)(d(vec![
                ("type", s("node.synced")),
                ("peer", s(peer_id)),
                ("counts", Py::Dict(r::counts_dict(&counts))),
            ]));
        }
        Ok(counts)
    }

    pub async fn on_session(self: &Arc<Self>, ch: Arc<peer::Channel>) {
        let pid = ch.remote_id();
        let session = self.run_session(ch, &pid);
        let _ = self.seen(&pid, "online", "", None, false).await;
        let _ = tokio::time::timeout(Duration::from_secs(3600), session.closed.wait()).await;
    }

    async fn seen(
        &self,
        pid: &str,
        status: &str,
        error: &str,
        info: Option<&Py>,
        synced: bool,
    ) -> Result<()> {
        let now = clock::time();
        let info = match info {
            Some(i) if i.truthy() => s(db::dumps(i)),
            _ => Py::None,
        };
        let (st, pid2, status2, error2) = (
            self.store.clone(),
            pid.to_string(),
            status.to_string(),
            error.to_string(),
        );
        let written = blocking(move || {
            let _turn = r::turn(&st);
            let done = db::exec(
                &st,
                "UPDATE peers SET status = ?, error = ?, last_seen = CASE WHEN ? = 'offline' THEN last_seen ELSE ? END, \
                 last_sync = CASE WHEN ? THEN ? ELSE last_sync END, info = COALESCE(?, info) WHERE id = ?",
                &[s(&status2), s(&error2), s(&status2), Py::Float(now), int(i64::from(synced)), Py::Float(now), info, s(&pid2)],
            )
            .and_then(|_| db::commit(&st));
            if done.is_err() {
                let _ = st.with(|db| db.rollback());
            }
            done
        })
        .await;
        if let Err(e) = written {
            // a busy catalogue here: the status is written next time
            if !is_busy(&e.message) {
                return Err(e);
            }
        }
        (self.on_event)(d(vec![
            ("type", s("node.status")),
            ("peer", s(pid)),
            ("status", s(status)),
            ("error", s(error)),
        ]));
        Ok(())
    }

    /// Connect to a node (its addresses in turn), take its changes, and have it take ours.
    pub async fn sync_peer(self: &Arc<Self>, p: &Dict) -> Result<Dict> {
        let pid = get(p, "id").to_str();
        {
            let mut syncing = lock(&self.syncing);
            if syncing
                .iter()
                .any(|(k, t)| *k == pid && *t > clock::time() - 600.0)
            {
                return Ok(d(vec![("busy", Py::Bool(true))]));
            }
            syncing.retain(|(k, _)| *k != pid);
            syncing.push((pid.clone(), clock::time()));
        }
        let out = self.sync_now(p, &pid).await;
        lock(&self.syncing).retain(|(k, _)| *k != pid);
        out
    }

    async fn sync_now(self: &Arc<Self>, p: &Dict, pid: &str) -> Result<Dict> {
        let mut errors: Vec<String> = Vec::new();
        let pubkey = get(p, "pubkey").to_str();
        let name = match get(p, "name") {
            x if x.truthy() => x.to_str(),
            _ => head(pid, 7),
        };
        // on the mesh first, when both are on it (ADR-102)
        for addr in crate::meshlink::reach(p, DEFAULT_PORT) {
            let (host, port) = peer::parse_address(&addr, DEFAULT_PORT);
            let ch = match peer::connect(&format!("{host}:{port}"), &self.ident, 8.0).await {
                Ok(ch) => Arc::new(ch),
                Err(e) => {
                    errors.push(format!("{addr}: {}", described(&e)));
                    continue;
                }
            };
            if peer::hex(&ch.remote) != pubkey {
                ch.close().await;
                errors.push(format!(
                    "{addr}: a different node answered (its key doesn't match)"
                ));
                continue;
            }
            let session = self.run_session(ch, pid);
            let mut hello = Dict::new();
            let rented = crate::rented::row_is_rented(p);
            let tried = self
                .exchange(&session, pid, &name, &addr, &mut hello, rented)
                .await;
            session.close().await;
            match tried {
                Ok(out) => return Ok(out),
                Err(e) => {
                    let theirs = match get(&hello, "info") {
                        Py::Dict(i) => get(i, "version").clone(),
                        _ => Py::None,
                    };
                    let hint = if theirs.truthy() && theirs != s(fusion_config::VERSION) {
                        format!(
                            " (it runs Fusion {}, this node {}: update it - Nodes > Update)",
                            theirs.to_str(),
                            fusion_config::VERSION
                        )
                    } else {
                        String::new()
                    };
                    let info = get(&hello, "info").clone();
                    if e.kind == "TimeoutError" && !hello.is_empty() {
                        // it answered, then not in time
                        let asked = session.last_asked();
                        let msg = format!(
                            "{name} didn't answer in time ({}): it's busy (a long write, or a lot to publish); \
                             the sync goes on next time{hint}",
                            if asked.is_empty() {
                                "a request".to_string()
                            } else {
                                asked
                            }
                        );
                        fusion_reads::logs::info(&format!("sync with {name}: {msg}"));
                        self.seen(pid, "busy", &tail(&msg, 500), Some(&info), false)
                            .await?;
                        return Ok(d(vec![("busy", s(msg)), ("address", s(addr))]));
                    }
                    if is_busy(&e.message) {
                        // its catalogue (an older pytts says it so), or ours, was locked too long
                        let at_ = if e.kind == "PeerError" {
                            name.clone()
                        } else {
                            "this node".into()
                        };
                        let msg = format!(
                            "{at_}: its catalogue was busy - another program using it (a transcription run or a \
                             Fusion command) held it for over a minute; the sync goes on next time{hint}"
                        );
                        fusion_reads::logs::info(&format!("sync with {name}: {msg}"));
                        self.seen(pid, "busy", &tail(&msg, 500), Some(&info), false)
                            .await?;
                        return Ok(d(vec![("busy", s(msg)), ("address", s(addr))]));
                    }
                    errors.push(format!("{addr}: {}{hint}", described(&e)));
                    fusion_reads::logs::warning(&format!(
                        "sync with {name} at {addr}: {}{hint}",
                        described(&e)
                    ));
                }
            }
        }
        let error = tail(&errors.join("; "), 500);
        self.seen(
            pid,
            "offline",
            if error.is_empty() {
                "no address to try"
            } else {
                &error
            },
            None,
            false,
        )
        .await?;
        Ok(d(vec![(
            "error",
            Py::List(errors.into_iter().map(s).collect()),
        )]))
    }

    async fn exchange(
        self: &Arc<Self>,
        session: &Session,
        pid: &str,
        name: &str,
        addr: &str,
        hello: &mut Dict,
        rented: bool,
    ) -> Result<Dict> {
        *hello = session.request(d(vec![("t", s("hello"))]), 30.0).await?;
        crate::meshlink::after_hello(
            self.ctx.home(),
            self.ctx.node_name(),
            session,
            addr,
            get(hello, "info"),
        )
        .await;
        if rented {
            // a rented machine (ADR-107): its hello and the mesh, never the catalogue
            let info = get(hello, "info").clone();
            self.seen(pid, "online", "", Some(&info), true).await?;
            return Ok(d(vec![("address", s(addr)), ("rented", Py::Bool(true))]));
        }
        let (st, me) = (self.store.clone(), self.ident.id.clone());
        blocking(move || r::publish(&st, &me, 5000, None)).await?;
        let mut notes = Vec::new();
        let got = self.pull_from(session, pid, Some(&mut notes)).await?;
        let reply = session.request(d(vec![("t", s("pull"))]), 3600.0).await?;
        let gave = reply
            .get_str("counts")
            .cloned()
            .unwrap_or_else(|| Py::Dict(Dict::new()));
        let mut busy: Vec<String> = notes.iter().map(|n| format!("this node: {n}")).collect();
        if let Some(b) = reply.get_str("busy")
            && b.truthy()
        {
            busy.push(format!("{name}: {}", b.to_str()));
        }
        let info = get(hello, "info").clone();
        let mut out = d(vec![
            ("took", Py::Dict(r::counts_dict(&got))),
            ("gave", gave),
            ("address", s(addr)),
        ]);
        if !busy.is_empty() {
            // it answered: not offline, just not all of it this time
            let msg = format!("{}. The rest comes with the next sync.", busy.join("; "));
            self.seen(pid, "busy", &tail(&msg, 500), Some(&info), false)
                .await?;
            out.insert(s("busy"), s(msg));
            return Ok(out);
        }
        self.seen(pid, "online", "", Some(&info), true).await?;
        Ok(out)
    }

    pub async fn sync_all(self: &Arc<Self>) -> Result<Dict> {
        let (st, me) = (self.store.clone(), self.ident.id.clone());
        let all = blocking(move || {
            r::publish(&st, &me, 5000, None)?;
            peers(&st)
        })
        .await?;
        let mut out = Dict::new();
        for p in all {
            let res = self.sync_peer(&p).await?;
            out.insert(get(&p, "id").clone(), Py::Dict(res));
        }
        Ok(out)
    }

    async fn run_loop(self: Arc<Self>) {
        let every =
            py_float(truthy_or(self.ctx.cfg.get("node_sync_seconds"), &int(30))).unwrap_or(30.0);
        while !self.stopping.load(Ordering::SeqCst) {
            let st = self.store.clone();
            let any =
                blocking(move || Ok(db::one(&st, "SELECT 1 FROM peers LIMIT 1", &[])?.is_some()))
                    .await;
            let went = match any {
                Ok(true) => {
                    if !self.listening() {
                        self.listen().await;
                    }
                    self.sync_all().await.map(|_| ())
                }
                Ok(false) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = went {
                (self.log)(&format!("node: sync: {}", described(&e)));
            }
            self.wake.clear();
            let _ = tokio::time::timeout(Duration::from_secs_f64(every.max(0.0)), self.wake.wait())
                .await;
        }
    }

    pub fn status(&self) -> Dict {
        d(vec![
            ("id", s(&self.ident.id)),
            ("pubkey", s(self.ident.pubkey())),
            ("port", int(self.port())),
            ("listening", Py::Bool(self.listening())),
            ("info", Py::Dict(hello_info(&self.ctx))),
        ])
    }
}

/// The node service as the sender reaches it.
pub struct ForSender(pub Arc<NodeService>);

impl crate::sends::Nodes for ForSender {
    fn session_to(&self, peer: Dict) -> BoxFuture<Result<Arc<Session>>> {
        let me = self.0.clone();
        Box::pin(async move { me.session_to(&peer).await })
    }

    fn name(&self) -> String {
        get(&hello_info(&self.0.ctx), "name").to_str()
    }
}

fn items(v: &Py) -> Vec<Py> {
    match v {
        Py::List(x) | Py::Tuple(x) => x.clone(),
        _ => Vec::new(),
    }
}

/// `text[-n:]`.
fn tail(text: &str, n: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(n)).collect()
}

/// Any nodes to sync with (without setting replication up when there are none).
pub fn has_peers(st: &Store) -> Result<bool> {
    if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'peers'",
        &[],
    )?
    .is_none()
    {
        return Ok(false);
    }
    Ok(db::one(st, "SELECT 1 FROM peers LIMIT 1", &[])?.is_some())
}

// --------------------------------------------------------------------------------- claims

/// With nodes: transcribe a file only once among them (a claim), and leave new ones to a faster
/// node seen recently for node_defer_minutes. `why` gets the reason when it's no.
pub fn may_transcribe(
    st: &Store,
    ctx: &Ctx,
    path: &Path,
    first_seen: f64,
    why: Option<&mut Dict>,
) -> Result<bool> {
    if !has_peers(st)? {
        return Ok(true);
    }
    let Ok(fp) = r::content_key(path, None) else {
        return Ok(true);
    };
    may_take(st, ctx, &fp, first_seen, why, 6.0)
}

/// A recording on a remote, the same on every node that lists it (its path, size and time).
pub fn remote_fp(uri: &str, size: f64, modified: f64) -> String {
    let mut h = sha1::Sha1::new();
    sha1::Digest::update(
        &mut h,
        format!("{uri}|{}|{}", size.trunc() as i64, modified.trunc() as i64).as_bytes(),
    );
    format!("remote:{}", peer::hex(&sha1::Digest::finalize(h)))
}

/// Another node's live claim on fp (without claiming it): {reason, node, until}, else None.
pub fn held_elsewhere(st: &Store, ctx: &Ctx, fp: &str) -> Result<Option<Dict>> {
    r::ensure(st)?;
    let Some(c) = db::one(
        st,
        "SELECT node, until FROM node_claims WHERE fp = ?",
        &[s(fp)],
    )?
    else {
        return Ok(None);
    };
    let until = py_float(truthy_or(at(&c, "until"), &int(0)))?;
    if at(&c, "node").to_str() == identity(ctx)?.id || until <= clock::time() {
        return Ok(None);
    }
    let p = db::one(
        st,
        "SELECT name FROM peers WHERE id = ?",
        &[at(&c, "node").clone()],
    )?;
    let node = match p.as_ref().map(|p| at(p, "name").clone()) {
        Some(n) if n.truthy() => n,
        _ => s(head(&at(&c, "node").to_str(), 7)),
    };
    Ok(Some(d(vec![
        ("reason", s("claimed")),
        ("node", node),
        ("until", at(&c, "until").clone()),
    ])))
}

/// A claim on fp for this node, so only one node takes it; a new one is left to a faster node seen
/// recently for node_defer_minutes, unless that node says it's busy.
pub fn may_take(
    st: &Store,
    ctx: &Ctx,
    fp: &str,
    first_seen: f64,
    why: Option<&mut Dict>,
    hours: f64,
) -> Result<bool> {
    if !has_peers(st)? {
        return Ok(true);
    }
    r::ensure(st)?;
    let defer = py_float(truthy_or(ctx.cfg.get("node_defer_minutes"), &int(0))).unwrap_or(0.0);
    let now = clock::time();
    let mut why = why;
    if defer > 0.0 && now - first_seen < defer * 60.0 {
        let mine = py_float(get(&hello_info(ctx), "weight")).unwrap_or(1.0);
        for p in peers(st)? {
            let info = match get(&p, "info") {
                Py::Dict(i) => i.clone(),
                _ => Dict::new(),
            };
            let load = match get(&info, "load") {
                Py::Dict(l) => l.clone(),
                _ => Dict::new(),
            };
            let busy = *get(&load, "free") == Py::Bool(false)
                && py_float(truthy_or(get(&load, "at"), &int(0))).unwrap_or(0.0) > now - 900.0;
            let seen = py_float(truthy_or(get(&p, "last_seen"), &int(0))).unwrap_or(0.0);
            let weight = py_float(truthy_or(get(&info, "weight"), &int(0))).unwrap_or(0.0);
            if seen > now - 900.0 && weight > mine && !busy {
                if let Some(w) = why.as_deref_mut() {
                    let name = match get(&p, "name") {
                        x if x.truthy() => x.clone(),
                        _ => s(head(&get(&p, "id").to_str(), 7)),
                    };
                    w.insert(s("reason"), s("deferred"));
                    w.insert(s("node"), name);
                    w.insert(s("until"), Py::Float(first_seen + defer * 60.0));
                }
                return Ok(false); // a faster node is about (and not busy): give it the first go
            }
        }
    }
    if r::claim(st, fp, &identity(ctx)?.id, hours)? {
        return Ok(true);
    }
    if let Some(w) = why {
        let c = db::one(
            st,
            "SELECT node, until FROM node_claims WHERE fp = ?",
            &[s(fp)],
        )?;
        let p = match &c {
            Some(c) => db::one(
                st,
                "SELECT name FROM peers WHERE id = ?",
                &[at(c, "node").clone()],
            )?,
            None => None,
        };
        let node = match p.as_ref().map(|p| at(p, "name").clone()) {
            Some(n) if n.truthy() => n,
            _ => s(head(
                &c.as_ref()
                    .map(|c| at(c, "node").to_str())
                    .unwrap_or_default(),
                7,
            )),
        };
        w.insert(s("reason"), s("claimed"));
        w.insert(s("node"), node);
        w.insert(
            s("until"),
            c.as_ref().map_or(Py::None, |c| at(c, "until").clone()),
        );
    }
    Ok(false)
}

// --------------------------------------------------------------------------------- SSH set-up

/// What a set-up reports as it goes: {"type": "progress" | "log" | "note", ...}.
pub type Emit = Arc<dyn Fn(Dict) + Send + Sync>;

/// The command start for ssh to the machine.
pub fn ssh_base(spec: &Dict, askpass: bool, env: &Env) -> Result<Vec<String>> {
    let port = py_int(truthy_or(get(spec, "port"), &int(22)))?;
    let mut cmd: Vec<String> = [
        "ssh",
        "-p",
        &port.to_string(),
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=30",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    if get(spec, "key").truthy() {
        cmd.push("-i".into());
        cmd.push(fusion_config::path::expanduser(
            &get(spec, "key").to_str(),
            env,
        ));
    }
    if !askpass {
        cmd.push("-o".into());
        cmd.push("BatchMode=yes".into());
    }
    let host = get(spec, "host").to_str();
    cmd.push(match get(spec, "user") {
        u if u.truthy() => format!("{}@{host}", u.to_str()),
        _ => host,
    });
    Ok(cmd)
}

/// A password, when given, goes to ssh through SSH_ASKPASS (never on a command line or on disk for
/// long): the environment for ssh, or None.
pub fn ssh_env(spec: &Dict, tmp: &Path, env: &Env) -> Result<Option<Vec<(String, String)>>> {
    if !get(spec, "password").truthy() {
        return Ok(None);
    }
    let helper = tmp.join("askpass.sh");
    let shown = helper.to_string_lossy().to_string();
    std::fs::write(
        &helper,
        "#!/bin/sh\nprintf \"%s\\n\" \"$PYTTS_SSH_PASSWORD\"\n",
    )
    .map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    }
    let mut out: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let display = env.get("DISPLAY").unwrap_or(":0").to_string();
    for (k, v) in [
        ("SSH_ASKPASS", shown.clone()),
        ("SSH_ASKPASS_REQUIRE", "force".into()),
        ("DISPLAY", display),
        ("PYTTS_SSH_PASSWORD", get(spec, "password").to_str()),
    ] {
        match out.iter_mut().find(|(x, _)| x == k) {
            Some(slot) => slot.1 = v,
            None => out.push((k.into(), v)),
        }
    }
    Ok(Some(out))
}

/// A command run, its output (stdout and stderr together) emitted line by line; RuntimeError with
/// the last lines when it fails, TimeoutError past `timeout` (and then it's stopped).
pub async fn run(
    cmd: Vec<String>,
    env: Option<Vec<(String, String)>>,
    emit: Emit,
    stdin: Option<Vec<u8>>,
    timeout: f64,
) -> Result<String> {
    let (reader, writer) = std::io::pipe().map_err(|e| PyError::new("OSError", e.to_string()))?;
    let mut c = std::process::Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    if let Some(env) = env {
        c.env_clear();
        c.envs(env);
    }
    c.stdin(if stdin.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    let w2 = writer
        .try_clone()
        .map_err(|e| PyError::new("OSError", e.to_string()))?;
    c.stdout(writer);
    c.stderr(w2);
    let mut child = c.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            PyError::new(
                "FileNotFoundError",
                format!(
                    "[Errno 2] No such file or directory: {}",
                    pycompat::str_repr(&cmd[0])
                ),
            )
        } else {
            fusion_config::path::os_error(&e, &cmd[0])
        }
    })?;
    drop(c); // its copies of the pipe: the output ends when the program does
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let mut r = std::io::BufReader::new(reader);
        let mut raw = Vec::new();
        while r
            .read_until(b'\n', &mut raw)
            .map(|n| n > 0)
            .unwrap_or(false)
        {
            let line = String::from_utf8_lossy(&raw).to_string();
            let line = line.trim_end_matches(pycompat::is_space).to_string();
            if tx.send(line).is_err() {
                break;
            }
            raw.clear();
        }
    });
    let mut lines: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(line)) => {
                if !line.is_empty() {
                    emit(d(vec![
                        ("type", s("log")),
                        ("message", s(head(&line, 300))),
                    ]));
                }
                lines.push(line);
            }
            Ok(None) => break,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PyError::new("TimeoutError", ""));
            }
        }
    }
    let status = tokio::task::spawn_blocking(move || child.wait())
        .await
        .map_err(|e| PyError::new("RuntimeError", e.to_string()))?
        .map_err(|e| PyError::new("OSError", e.to_string()))?;
    #[cfg_attr(
        not(unix),
        expect(
            clippy::unnecessary_lazy_evaluations,
            reason = "a closure for Unix's signal"
        )
    )]
    let code = status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            -status.signal().unwrap_or(0)
        }
        #[cfg(not(unix))]
        {
            -1
        }
    });
    if code != 0 {
        let said: Vec<&String> = lines
            .iter()
            .filter(|x| !pycompat::strip(x).is_empty())
            .collect();
        let last: Vec<&str> = said[said.len().saturating_sub(3)..]
            .iter()
            .map(|x| x.as_str())
            .collect();
        return Err(PyError::new(
            "RuntimeError",
            format!("{} exited {code}: {}", cmd[0], last.join(" / ")),
        ));
    }
    Ok(lines.join("\n"))
}

/// What a node set up over SSH gets: this Fusion binary as `bin/fusion`, `bin/pytts` linked to it (the
/// name the node's commands use), and the shared libraries it loads from beside itself (ONNX Runtime and
/// sherpa-onnx's), as a gzipped tar. One binary and nothing to install there (unit SB): the original sent
/// its Python source and let its launcher install Python on the node.
pub fn bundle(exe: &Path) -> Result<Vec<u8>> {
    let fail = |e: std::io::Error| PyError::new("OSError", e.to_string());
    let dir = exe.parent().unwrap_or(Path::new("."));
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(true);
    tar.append_dir("bin", dir).map_err(fail)?;
    let mut file = |path: &Path, name: &str| -> std::io::Result<()> {
        let data = std::fs::read(path)?;
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_mtime(0);
        h.set_cksum();
        tar.append_data(&mut h, name, data.as_slice())
    };
    file(exe, "bin/fusion").map_err(fail)?;
    let mut libs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(fail)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && shared_library(p))
        .collect();
    libs.sort();
    for lib in libs {
        if let Some(name) = lib.file_name() {
            file(&lib, &format!("bin/{}", name.to_string_lossy())).map_err(fail)?;
        }
    }
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    link.set_mode(0o777);
    link.set_mtime(0);
    tar.append_link(&mut link, "bin/pytts", "fusion")
        .map_err(fail)?;
    tar.into_inner().and_then(|gz| gz.finish()).map_err(fail)
}

/// The libraries Fusion loads from beside itself: ONNX Runtime's and sherpa-onnx's.
fn shared_library(p: &Path) -> bool {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let lib = name.ends_with(".so")
        || name.contains(".so.")
        || name.ends_with(".dylib")
        || name.ends_with(".dll");
    lib && (name.contains("onnxruntime") || name.contains("sherpa-onnx"))
}

/// The remote's `uname -sm` ("Linux x86_64", "Darwin arm64") as Rust names it (os, arch).
fn remote_platform(uname: &str) -> Option<(&'static str, &'static str)> {
    let mut words = uname.split_whitespace();
    let os = match words.next()? {
        "Linux" => "linux",
        "Darwin" => "macos",
        _ => return None,
    };
    let arch = match words.next()? {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => return None,
    };
    Some((os, arch))
}

/// The probe's answers (`uname -sm`, the GPU nvidia-smi names, the CPU count) as one line:
/// "10.0.20.11: Linux x86_64, NVIDIA GeForce RTX 3050 OEM (8192 MiB), 12 CPU cores".
fn machine_summary(host: &str, lines: &[&str]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        if let Some((name, mem)) = l.split_once(',').filter(|_| l.contains("MiB")) {
            parts.push(format!("{} ({})", name.trim(), mem.trim()));
        } else if l.chars().all(|c| c.is_ascii_digit()) {
            let one = if l == "1" { "core" } else { "cores" };
            parts.push(format!("{l} CPU {one}"));
        } else {
            parts.push(l.to_string());
        }
    }
    if lines.first().is_some_and(|l| l.starts_with("Linux"))
        && !lines.iter().any(|l| l.contains("MiB"))
    {
        parts.push("no NVIDIA GPU".into());
    }
    format!("{host}: {}", parts.join(", "))
}

/// The remote's platform from its `uname -sm` (os, arch), or what to do when Fusion can't set it up.
fn platform_there(uname: &str, host: &str) -> Result<(&'static str, &'static str)> {
    remote_platform(uname).ok_or_else(|| {
        PyError::new(
            "RuntimeError",
            format!(
                "{host} answered \"{}\" to uname: Fusion can set up nodes only on Linux and macOS (x86_64 or \
                 arm64). Install Fusion there yourself and add it as a node.",
                uname.trim()
            ),
        )
    })
}

/// Put Fusion into `<target>/bin` on the node over `ssh`: this binary when the node's platform is this
/// one's; else a build for its platform kept in `<home>/node-builds/`; else one built there from this
/// binary's source (crossbuild.rs). What it put there, for the log and the result.
#[expect(
    clippy::too_many_arguments,
    reason = "the SSH command, its environment and what the node is"
)]
async fn put_fusion(
    ctx: &Ctx,
    ssh: &[String],
    env: Option<Vec<(String, String)>>,
    emit: &Emit,
    target: &str,
    there: (&str, &str),
    host: &str,
    device: &str,
) -> Result<String> {
    let with = |extra: &str| {
        let mut c = ssh.to_vec();
        c.push(extra.to_string());
        c
    };
    let unpack_into = |dir: &str| with(&format!("mkdir -p \"{dir}\" && tar xzf - -C \"{dir}\""));
    let note = |text: String| emit(d(vec![("type", s("note")), ("text", s(text))]));
    let here = (std::env::consts::OS, std::env::consts::ARCH);
    if there == here {
        let exe = this_binary()?;
        run(
            unpack_into(target),
            env,
            emit.clone(),
            Some(bundle(&exe)?),
            1800.0,
        )
        .await?;
        return Ok(format!("this Fusion ({} on {})", here.0, here.1));
    }
    let (os, arch) = there;
    let copy_build = |file: PathBuf| {
        let env = env.clone();
        let emit = emit.clone();
        async move {
            let data = std::fs::read(&file)
                .map_err(|e| fusion_config::path::os_error(&e, &file.to_string_lossy()))?;
            // unpacked aside and started once before it replaces what's there: a build for a newer
            // system (its glibc) fails here and leaves the node as it was
            run(
                with(&format!(
                    "set -e; N=\"{target}/bin.new\"; rm -rf \"$N\"; mkdir -p \"$N\" \"{target}/bin\"; \
                     tar xzf - -C \"$N\"; if ! v=$(\"$N/fusion\" --version 2>&1); then \
                     echo \"{WONT_RUN} $(echo \"$v\" | head -n 1)\"; rm -rf \"$N\"; exit 4; fi; \
                     cp -fP \"$N\"/* \"{target}/bin/\"; rm -rf \"$N\"; ln -sfn fusion \"{target}/bin/pytts\""
                )),
                env,
                emit,
                Some(data),
                1800.0,
            )
            .await
        }
    };
    // why the node's own line said a build won't start there, in plain words
    let wont_run = |e: &PyError| {
        let line = e
            .message
            .split(WONT_RUN)
            .nth(1)
            .unwrap_or_default()
            .split(" / ")
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        crossbuild::too_new(&line).unwrap_or(line)
    };
    let has_source = crossbuild::has_source();
    // this Fusion's own release (else the newest) for that platform comes first. A CUDA build can only be
    // made there from source (releases run on the processor), so a CUDA node skips it, unless this Fusion
    // is an installed release with no source to send, when the released build is the one there is.
    let mut problem: Option<String> = None;
    if device != "cuda" || !has_source {
        if device == "cuda" {
            note(format!(
                "{host} has an NVIDIA graphics card, but a CUDA build of Fusion is made there from source, and \
                 this Fusion is an installed release with no source. {host} gets the released build, which runs \
                 on the processor."
            ));
        }
        let home = ctx.home();
        let say = emit.clone();
        let (o, a) = (os.to_string(), arch.to_string());
        let got = blocking(move || {
            Ok(releases::fetch(&home, &o, &a, &|m: &str| {
                say(d(vec![("type", s("note")), ("text", s(m))]))
            }))
        })
        .await?;
        match got {
            Ok((file, tag)) => match copy_build(file).await {
                Ok(_) => return Ok(format!("Fusion {tag}, released for {os} on {arch}")),
                Err(e) if e.message.contains(WONT_RUN) => {
                    let why = format!(
                        "the released Fusion {tag} doesn't start on {host}: {}",
                        wont_run(&e)
                    );
                    note(format!("{}.", capitalised(&why)));
                    problem = Some(why);
                }
                Err(e) => return Err(e),
            },
            Err(why) => {
                note(format!(
                    "No released Fusion for {os} on {arch} could be used: {why}."
                ));
                problem = Some(format!(
                    "no released Fusion for {os} on {arch} could be used: {why}"
                ));
            }
        }
    }
    let put_one_there = |why: &str| {
        PyError::new(
            "RuntimeError",
            format!(
                "{host} couldn't get Fusion: {why}. This Fusion is an installed release, so it has no source to \
                 build one there. Put a {os} {arch} build of Fusion that runs there ({}) in {} and try again, or \
                 install Fusion on {host} yourself and add it as a node.",
                crossbuild::artifact_name(os, arch),
                ctx.home().join("node-builds").display()
            ),
        )
    };
    if let Some(kept) = crossbuild::prebuilt(&ctx.home(), os, arch) {
        note(format!(
            "{host} is {os} on {arch}: copying the {os} {arch} build kept in {}",
            kept.display()
        ));
        match copy_build(kept.clone()).await {
            Ok(_) => return Ok(format!("the {os} {arch} build from {}", kept.display())),
            Err(e) if e.message.contains(WONT_RUN) => {
                let why = format!(
                    "the build in {} doesn't start there: {}",
                    kept.display(),
                    wont_run(&e)
                );
                if !has_source {
                    return Err(put_one_there(&why));
                }
                note(format!("{}.", capitalised(&why)));
            }
            Err(e) => return Err(e),
        }
    }
    if !has_source {
        return Err(put_one_there(
            problem
                .as_deref()
                .unwrap_or("there's no released or kept build for it"),
        ));
    }
    note(format!(
        "{host} is {os} on {arch} and this Fusion is built for {} on {}: building Fusion {} there from its \
         source instead (the first time takes 10 to 30 minutes; updates are quicker)",
        here.0,
        here.1,
        fusion_config::VERSION
    ));
    let src = crossbuild::source_root();
    let data = blocking(move || crossbuild::source_bundle(&src))
        .await
        .map_err(|e| {
            PyError::new(
                "RuntimeError",
                format!(
                    "{} Put a {os} {arch} build of Fusion ({}) in {} and try again, or install Fusion on {host} \
                     yourself and add it as a node.",
                    e.message,
                    crossbuild::artifact_name(os, arch),
                    ctx.home().join("node-builds").display()
                ),
            )
        })?;
    run(
        with(&format!(
            "rm -rf \"{target}/build/src\" && mkdir -p \"{target}/build/src\" && tar xzf - -C \"{target}/build/src\""
        )),
        env.clone(),
        emit.clone(),
        Some(data),
        1800.0,
    )
    .await?;
    let script = crossbuild::build_script(target, device);
    let out = match run(
        with("sh -s"),
        env,
        emit.clone(),
        Some(script.into_bytes()),
        3.0 * 3600.0,
    )
    .await
    {
        Ok(out) => out,
        Err(e) => {
            if let Some(cmd) = crossbuild::needs(&e.message) {
                return Err(PyError::new(
                    "RuntimeError",
                    format!(
                        "{host} needs build tools to build Fusion, and it asks for a password to install them. \
                         Run this there once, then Set it up again: {cmd}"
                    ),
                ));
            }
            if let Some(why) = crossbuild::said(&e.message, crossbuild::WHY) {
                return Err(PyError::new(
                    "RuntimeError",
                    format!("Building Fusion on {host} failed: {why}"),
                ));
            }
            return Err(e);
        }
    };
    let kind = crossbuild::built_kind(&out).unwrap_or_else(|| "cpu".into());
    let how = match (
        kind.as_str(),
        crossbuild::said(&out, crossbuild::CUDA_FAILED),
    ) {
        ("cuda", _) => "with CUDA".to_string(),
        (_, Some(why)) => format!("CPU only: the CUDA build failed, {why}"),
        _ => "CPU only".to_string(),
    };
    Ok(format!("Fusion built there for {os} on {arch} ({how})"))
}

/// What the node prints when a copied build won't start there (too new a glibc, another CPU).
const WONT_RUN: &str = "FUSION_WONT_RUN";

/// `text` with its first letter in capitals, to start a sentence.
fn capitalised(text: &str) -> String {
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// This program's own file (the binary itself, when it was started through a link).
fn this_binary() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| PyError::new("OSError", e.to_string()))?;
    Ok(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// This machine's address as the node will see it.
pub fn local_address(host: &str, port: i64) -> String {
    use std::net::ToSocketAddrs;
    let found = (host, 9u16)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.find(|x| x.is_ipv4()))
        .and_then(|target| {
            let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
            sock.connect(target).ok()?;
            sock.local_addr().ok()
        });
    match found {
        Some(a) => format!("{}:{port}", a.ip()),
        None => format!("{}:{port}", hostname()),
    }
}

/// The last JSON object with `key` in a command's output, printed compact or over several lines,
/// after whatever else it printed.
pub fn json_in(text: &str, key: &str) -> Result<Dict> {
    let chars: Vec<char> = text.chars().collect();
    let starts = pycompat::re!(r"(?m)^[ \t]*\{").find_iter(text);
    for m in starts.iter().rev() {
        let from = m.span_chars().0;
        let Some(brace) = chars[from..]
            .iter()
            .position(|c| *c == '{')
            .map(|i| i + from)
        else {
            continue;
        };
        if let Ok((Py::Dict(obj), _)) = pycompat::json_raw_decode(&chars, brace)
            && obj.get_str(key).is_some()
        {
            return Ok(obj);
        }
    }
    let stripped = pycompat::strip(text);
    let lines = pycompat::splitlines(stripped);
    let tail: Vec<&str> = if stripped.is_empty() {
        vec!["nothing"]
    } else {
        lines[lines.len().saturating_sub(3)..].to_vec()
    };
    Err(PyError::new(
        "RuntimeError",
        format!(
            "fusion node init there didn't answer as expected (it said: {})",
            tail.join(" / ")
        ),
    ))
}

/// A temporary folder of our own, gone when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Result<TempDir> {
        let mut n = [0u8; 6];
        getrandom::fill(&mut n).map_err(|e| PyError::new("OSError", e.to_string()))?;
        let p = std::env::temp_dir().join(format!("{prefix}{}", peer::hex(&n)));
        std::fs::create_dir(&p)
            .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
        Ok(TempDir(p))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A step of `total`: `done` steps are behind it, and the log reads "Step 2 of 6: copying Fusion".
fn progress(emit: &Emit, step: &str, done: i64, total: i64) {
    let text = if done >= total {
        "Done".to_string()
    } else {
        let mut words = step.chars();
        let step = words
            .next()
            .map(|c| c.to_uppercase().chain(words).collect::<String>())
            .unwrap_or_default();
        format!("Step {} of {total}: {step}", done + 1)
    };
    emit(d(vec![
        ("type", s("progress")),
        ("step", s(step)),
        ("text", s(text)),
        ("done", int(done)),
        ("total", int(total)),
    ]));
}

/// `install.replace("~/", "$HOME/", 1)` unless it's absolute.
fn target_of(install: &str) -> String {
    if install.starts_with('/') {
        install.to_string()
    } else {
        install.replacen("~/", "$HOME/", 1)
    }
}

/// Install pytts on a machine over SSH, make it a node that trusts this one (and the other way),
/// start it.
pub async fn setup_node(
    ctx: &Ctx,
    st: &Arc<Store>,
    spec: &Dict,
    emit: Emit,
    service: Option<Arc<NodeService>>,
) -> Result<Dict> {
    if !get(spec, "host").truthy() {
        return Err(PyError::new("ValueError", "which machine? (host)"));
    }
    let me = identity(ctx)?;
    let install = truthy_or(get(spec, "dir"), &s("~/pytts")).to_str();
    let port = py_int(truthy_or(get(spec, "node_port"), &int(DEFAULT_PORT)))?;
    let device = truthy_or(get(spec, "device"), &s("auto")).to_str();
    if !["auto", "cuda", "mps", "cpu"].contains(&device.as_str()) {
        return Err(PyError::new("ValueError", "device: auto, cuda, mps or cpu"));
    }
    let host = get(spec, "host").to_str();
    let q = fusion_reads::logs::shlex_quote;
    let (pid, gpu, info) = {
        let tmp = TempDir::new("pytts_node_")?;
        let env = ssh_env(spec, &tmp.0, &ctx.env)?;
        let ssh = ssh_base(spec, env.is_some(), &ctx.env)?;
        let with = |extra: &str| {
            let mut c = ssh.clone();
            c.push(extra.to_string());
            c
        };
        progress(&emit, &format!("connecting to {host}"), 0, 6);
        // its answers are summed up in one line below, not logged one by one
        let quiet: Emit = Arc::new(|_| {});
        let probe = run(
            with(
                "uname -sm; \
                 (nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null | head -1) \
                 || true; nproc 2>/dev/null || sysctl -n hw.ncpu",
            ),
            env.clone(),
            quiet,
            None,
            60.0,
        )
        .await?;
        let lines = pycompat::splitlines(&probe);
        let uname = lines.first().copied().unwrap_or_default();
        let there = platform_there(uname, &host)?;
        let gpu = lines
            .iter()
            .find(|l| l.contains("MiB"))
            .copied()
            .unwrap_or_default()
            .to_string();
        emit(d(vec![
            ("type", s("note")),
            ("text", s(machine_summary(&host, &lines))),
        ]));
        if device == "cuda" && gpu.is_empty() {
            emit(d(vec![
                ("type", s("note")),
                (
                    "text",
                    s("no NVIDIA GPU answered nvidia-smi there; cuda is set anyway, as you asked"),
                ),
            ]));
        }
        progress(&emit, "copying Fusion", 1, 6);
        let target = target_of(&install);
        let put = put_fusion(
            ctx,
            &ssh,
            env.clone(),
            &emit,
            &target,
            there,
            &host,
            &device,
        )
        .await?;
        emit(d(vec![
            ("type", s("note")),
            ("text", s(format!("Installed {put}"))),
        ]));
        for name in ["rclone.conf", "storage-keys.json"] {
            // its remotes and stores, so the same paths work there
            let src = ctx.home().join(name);
            // (an encrypted config's password never leaves this computer, so it would open nothing there)
            if src.is_file() && fusion_reads::storage::encrypted(&src) != Some(true) {
                let data = std::fs::read(&src)
                    .map_err(|e| fusion_config::path::os_error(&e, &src.to_string_lossy()))?;
                // there, the home by the same rule as here (fusion_config::brand::home)
                run(
                    with(&format!(
                        "{}; mkdir -p \"$h\" && umask 077 && cat > \"$h/{name}\"",
                        fusion_config::brand::home_sh()
                    )),
                    env.clone(),
                    emit.clone(),
                    Some(data),
                    120.0,
                )
                .await?;
            }
        }
        progress(&emit, "setting it up as a node", 2, 6);
        let ours = match get(spec, "this_address") {
            x if x.truthy() => x.to_str(),
            _ => {
                let mine = py_int(truthy_or(ctx.cfg.get("node_port"), &int(DEFAULT_PORT)))?;
                local_address(&host, mine)
            }
        };
        let back: Vec<Py> = items(get(spec, "paths"))
            .iter()
            .filter_map(|m| match m {
                Py::Dict(m) if get(m, "here").truthy() && get(m, "there").truthy() => {
                    Some(Py::Dict(d(vec![
                        ("there", get(m, "here").clone()),
                        ("here", get(m, "there").clone()),
                    ])))
                }
                _ => None,
            })
            .collect();
        let mut init: Vec<String> = vec![
            format!("\"{target}/bin/pytts\""),
            "node".into(),
            "init".into(),
            "--name".into(),
            q(&truthy_or(get(spec, "name"), get(spec, "host")).to_str()),
            "--port".into(),
            port.to_string(),
            "--device".into(),
            device.clone(),
            "--trust-pubkey".into(),
            me.pubkey(),
            "--trust-name".into(),
            q(&ctx.node_name()),
            "--trust-address".into(),
            q(&ours),
            "--paths".into(),
            q(&db::dumps(&Py::List(back))),
            "--json".into(),
        ];
        if let Py::Dict(vars) = get(spec, "env") {
            for (k, v) in vars.iter() {
                init.push("--env".into());
                init.push(q(&format!("{}={}", k.to_str(), v.to_str())));
            }
        }
        let out = run(
            with(&init.join(" ")),
            env.clone(),
            emit.clone(),
            None,
            3600.0,
        )
        .await?;
        let info = json_in(&out, "pubkey")?;
        progress(&emit, "starting it as a service", 3, 6);
        if spec.get_str("service").is_none_or(Py::truthy) {
            // sync only: it keeps a copy, transcribes nothing
            let watch = if spec.get_str("transcribe").is_none_or(Py::truthy) {
                ""
            } else {
                " --no-watch"
            };
            run(
                with(&format!(
                    "\"{target}/bin/pytts\" service install{watch} && (loginctl enable-linger \"$USER\" 2>/dev/null || true)"
                )),
                env.clone(),
                emit.clone(),
                None,
                300.0,
            )
            .await?;
        }
        progress(&emit, "trusting it here", 4, 6);
        let mut ssh_opts = Dict::new();
        for k in ["host", "user", "port", "key"] {
            if get(spec, k).truthy() {
                ssh_opts.insert(s(k), get(spec, k).clone());
            }
        }
        let opts = d(vec![
            ("ssh", Py::Dict(ssh_opts)),
            ("dir", s(&install)),
            ("device", s(&device)),
            (
                "env",
                truthy_or(get(spec, "env"), &Py::Dict(Dict::new())).clone(),
            ),
            (
                "paths",
                truthy_or(get(spec, "paths"), &Py::List(Vec::new())).clone(),
            ),
            (
                "transcribe",
                Py::Bool(spec.get_str("transcribe").is_none_or(Py::truthy)),
            ),
        ]);
        let (st2, ctx2) = (st.clone(), ctx.clone());
        let (pubkey, name) = (
            get(&info, "pubkey").to_str(),
            truthy_or(get(spec, "name"), get(spec, "host")).to_str(),
        );
        let address = Py::List(vec![s(format!("{host}:{port}"))]);
        let pid =
            blocking(move || add_peer(&st2, &ctx2, &pubkey, &name, &address, &Py::Dict(opts)))
                .await?;
        if get(&info, "id").to_str() != pid {
            return Err(PyError::new(
                "RuntimeError",
                "the node's id doesn't match its key",
            ));
        }
        (pid, gpu, info)
    };
    progress(&emit, "first sync", 5, 6);
    let gpu = if gpu.is_empty() {
        truthy_or(get(&info, "gpu"), &s("")).to_str()
    } else {
        gpu
    };
    let mut result = d(vec![
        ("id", s(&pid)),
        ("gpu", s(gpu)),
        ("device", s(&device)),
    ]);
    if let Some(service) = service {
        service.start(Some(true)).await?;
        let st2 = st.clone();
        let all = blocking(move || peers(&st2)).await?;
        if let Some(p) = all.into_iter().find(|x| get(x, "id").to_str() == pid) {
            result.insert(s("sync"), first_syncs(&service, &p, 12).await?);
        }
    }
    progress(&emit, "done", 6, 6);
    Ok(result)
}

/// Its service may take a little while to come up: tried `times`, ten seconds apart.
async fn first_syncs(service: &Arc<NodeService>, p: &Dict, times: usize) -> Result<Py> {
    for _ in 0..times {
        let res = service.sync_peer(p).await?;
        if res.get_str("error").is_none() {
            return Ok(Py::Dict(res));
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    Ok(Py::Dict(d(vec![(
        "error",
        s("not answering yet: it will sync when it's up"),
    )])))
}

/// Bring a node set up from here to this node's pytts: copy it over SSH again and restart its
/// service.
pub async fn update_node(
    ctx: &Ctx,
    p: &Dict,
    emit: Emit,
    password: &str,
    service: Option<Arc<NodeService>>,
) -> Result<Dict> {
    let opts = match get(p, "options") {
        Py::Dict(o) => o.clone(),
        _ => Dict::new(),
    };
    let mut spec = Dict::new();
    if let Py::Dict(ssh) = get(&opts, "ssh") {
        for (k, v) in ssh.iter() {
            if v.truthy() {
                spec.insert(k.clone(), v.clone());
            }
        }
    }
    if !get(&spec, "host").truthy() {
        return Err(PyError::new(
            "ValueError",
            "this node wasn't set up from here (no SSH details kept): update it there - unzip the new \
             Fusion over the old one and restart fusion serve (or its service)",
        ));
    }
    spec.insert(s("password"), s(password));
    let install = truthy_or(get(&opts, "dir"), &s("~/pytts")).to_str();
    let target = target_of(&install);
    {
        let tmp = TempDir::new("pytts_node_")?;
        let env = ssh_env(&spec, &tmp.0, &ctx.env)?;
        let ssh = ssh_base(&spec, env.is_some(), &ctx.env)?;
        let with = |extra: &str| {
            let mut c = ssh.clone();
            c.push(extra.to_string());
            c
        };
        let host = get(&spec, "host").to_str();
        progress(&emit, &format!("connecting to {host}"), 0, 4);
        let quiet: Emit = Arc::new(|_| {});
        let uname = run(with("uname -sm"), env.clone(), quiet, None, 60.0).await?;
        let there = platform_there(&uname, &host)?;
        progress(
            &emit,
            &format!("copying Fusion {}", fusion_config::VERSION),
            1,
            4,
        );
        let device = truthy_or(get(&opts, "device"), &s("auto")).to_str();
        let put = put_fusion(
            ctx,
            &ssh,
            env.clone(),
            &emit,
            &target,
            there,
            &host,
            &device,
        )
        .await?;
        emit(d(vec![
            ("type", s("note")),
            ("text", s(format!("Installed {put}"))),
        ]));
        progress(&emit, "restarting it", 2, 4);
        let watch = if opts.get_str("transcribe").is_none_or(Py::truthy) {
            ""
        } else {
            " --no-watch"
        };
        run(
            with(&format!(
                "\"{target}/bin/pytts\" service install{watch} && (systemctl --user restart pytts.service \
                 2>/dev/null || true) && (loginctl enable-linger \"$USER\" 2>/dev/null || true)"
            )),
            env.clone(),
            emit.clone(),
            None,
            1800.0,
        )
        .await?;
    }
    progress(&emit, "syncing", 3, 4);
    let mut result = d(vec![
        ("id", get(p, "id").clone()),
        ("version", s(fusion_config::VERSION)),
    ]);
    if let Some(service) = service {
        // its first start may set Python up again
        result.insert(s("sync"), first_syncs(&service, p, 18).await?);
    }
    progress(&emit, "done", 4, 4);
    Ok(result)
}

/// `pytts node init` on a new node: its settings and key, and trust in the node that set it up.
#[expect(
    clippy::too_many_arguments,
    reason = "the command's options, as the original takes them"
)]
pub fn init_here(
    ctx: &Ctx,
    st: &Store,
    name: &str,
    port: i64,
    device: &str,
    env: &[(String, String)],
    trust_pubkey: &str,
    trust_name: &str,
    trust_address: &str,
    paths: &Py,
) -> Result<Dict> {
    let mut values = d(vec![("node_name", s(name)), ("node_port", int(port))]);
    if !device.is_empty() {
        values.insert(s("device"), s(device));
    }
    fusion_config::settings::set_config_values(&Py::Dict(values), &ctx.paths)?;
    if !env.is_empty() {
        write_env(ctx, env)?;
    }
    let ident = identity(ctx)?;
    if !trust_pubkey.is_empty() {
        let addresses = if trust_address.is_empty() {
            Py::List(Vec::new())
        } else {
            Py::List(vec![s(trust_address)])
        };
        let options = d(vec![
            ("paths", truthy_or(paths, &Py::List(Vec::new())).clone()),
            ("set_us_up", Py::Bool(true)),
        ]);
        add_peer(
            st,
            ctx,
            trust_pubkey,
            trust_name,
            &addresses,
            &Py::Dict(options),
        )?;
    }
    Ok(d(vec![
        ("id", s(&ident.id)),
        ("pubkey", s(ident.pubkey())),
        ("name", s(name)),
        ("port", int(port)),
        ("gpu", get(&hello_info(ctx), "gpu").clone()),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_gets_this_binary_its_libraries_and_the_pytts_link() {
        let dir = TempDir::new("fusion_bundle_").unwrap();
        let exe = dir.0.join("fusion");
        std::fs::write(&exe, b"the binary").unwrap();
        std::fs::write(dir.0.join("libonnxruntime.so.1.28.2"), b"ort").unwrap();
        std::fs::write(dir.0.join("libsherpa-onnx-c-api.so"), b"sherpa").unwrap();
        std::fs::write(dir.0.join("notes.txt"), b"not sent").unwrap();
        let gz = bundle(&exe).unwrap();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(gz.as_slice()));
        let mut got = Vec::new();
        for e in tar.entries().unwrap() {
            let mut e = e.unwrap();
            let name = e.path().unwrap().to_string_lossy().into_owned();
            let link = e
                .link_name()
                .unwrap()
                .map(|l| l.to_string_lossy().into_owned());
            let mode = e.header().mode().unwrap();
            let mut body = String::new();
            std::io::Read::read_to_string(&mut e, &mut body).unwrap();
            got.push((name, link, mode, body));
        }
        let names: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "bin",
                "bin/fusion",
                "bin/libonnxruntime.so.1.28.2",
                "bin/libsherpa-onnx-c-api.so",
                "bin/pytts"
            ]
        );
        assert_eq!((got[1].2, got[1].3.as_str()), (0o755, "the binary"));
        assert_eq!(got[4].1.as_deref(), Some("fusion"));
        assert!(
            !names
                .iter()
                .any(|n| n.contains("python") || n.ends_with(".py"))
        );
    }

    #[test]
    fn the_platform_there() {
        assert_eq!(remote_platform("Linux x86_64\n"), Some(("linux", "x86_64")));
        assert_eq!(remote_platform("Darwin arm64"), Some(("macos", "aarch64")));
        assert_eq!(remote_platform("Linux aarch64"), Some(("linux", "aarch64")));
        assert_eq!(remote_platform("FreeBSD amd64"), None);
        let here = format!(
            "{} {}",
            if std::env::consts::OS == "macos" {
                "Darwin"
            } else {
                "Linux"
            },
            if std::env::consts::ARCH == "aarch64" {
                "aarch64"
            } else {
                "x86_64"
            }
        );
        assert!(platform_there(&here, "box").is_ok());
        assert_eq!(
            platform_there("Linux x86_64", "box").ok(),
            Some(("linux", "x86_64"))
        );
        let e = platform_there("MINGW64_NT x86_64", "pc").unwrap_err();
        assert!(
            e.message.contains("only on Linux and macOS"),
            "{}",
            e.message
        );
    }

    #[test]
    fn the_machine_in_one_line() {
        assert_eq!(
            machine_summary(
                "10.0.20.11",
                &[
                    "Linux x86_64",
                    "NVIDIA GeForce RTX 3050 OEM, 8192 MiB",
                    "12"
                ]
            ),
            "10.0.20.11: Linux x86_64, NVIDIA GeForce RTX 3050 OEM (8192 MiB), 12 CPU cores"
        );
        assert_eq!(
            machine_summary("box", &["Linux aarch64", "4"]),
            "box: Linux aarch64, 4 CPU cores, no NVIDIA GPU"
        );
        assert_eq!(
            machine_summary("mac", &["Darwin arm64", "1"]),
            "mac: Darwin arm64, 1 CPU core"
        );
    }

    #[test]
    fn steps_read_as_words() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let emit: Emit = Arc::new(move |e: Dict| s2.lock().unwrap().push(get(&e, "text").to_str()));
        progress(&emit, "connecting to box", 0, 6);
        progress(&emit, "done", 6, 6);
        assert_eq!(
            *seen.lock().unwrap(),
            ["Step 1 of 6: Connecting to box", "Done"]
        );
    }

    #[test]
    fn node_init_output() {
        let pretty = "fusion: installing\n{\n  \"id\": \"PFLS4TT-X\",\n  \"pubkey\": \"36ce\",\n  \"port\": 8795\n}\n";
        let got = json_in(pretty, "pubkey").unwrap();
        assert_eq!(get(&got, "port"), &int(8795));
        let two = "noise {\"x\": 1}\n{\"id\": \"A\", \"pubkey\": \"ff\"}\nbye\n";
        assert_eq!(get(&json_in(two, "pubkey").unwrap(), "id"), &s("A"));
        let e = json_in("Traceback: boom\n", "pubkey").unwrap_err();
        assert!(e.message.contains("boom"), "{}", e.message);
    }

    #[test]
    fn remote_fingerprints() {
        assert_eq!(
            remote_fp("gdrive:calls/a.m4a", 1234.0, 1700000000.9),
            format!("remote:{}", {
                let mut h = sha1::Sha1::new();
                sha1::Digest::update(&mut h, b"gdrive:calls/a.m4a|1234|1700000000");
                peer::hex(&sha1::Digest::finalize(h))
            })
        );
    }

    #[tokio::test]
    async fn commands_and_their_output() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let emit: Emit = Arc::new(move |e: Dict| lock(&s2).push(get(&e, "message").to_str()));
        let out = run(
            vec![
                "sh".into(),
                "-c".into(),
                "echo one; echo two >&2; cat".into(),
            ],
            None,
            emit.clone(),
            Some(b"three\n".to_vec()),
            10.0,
        )
        .await
        .unwrap();
        assert_eq!(out, "one\ntwo\nthree");
        assert_eq!(lock(&seen).len(), 3);
        let e = run(
            vec!["sh".into(), "-c".into(), "echo a; echo b; exit 3".into()],
            None,
            emit.clone(),
            None,
            10.0,
        )
        .await
        .unwrap_err();
        assert_eq!(e.message, "sh exited 3: a / b");
        let e = run(vec!["sleep".into(), "5".into()], None, emit, None, 0.2)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "TimeoutError");
    }
}
