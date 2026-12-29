//! Sandboxes on nodes (ADR-100): this machine asks a node's Fusion to run a sandbox plan in the node's own microVM,
//! over the nodes' Noise link, reached only at a private address or on the mesh (`fusion_sandbox::route`).
//!
//! On the wire (requests on one session; the node answers on the same one):
//! - `sandbox.hello`: whether the node runs sandboxes for other nodes.
//! - `sandbox.have {fps}` → the folder fingerprints it already holds (`have`), and how much of the others arrived
//!   before a link broke (`parts`, bytes by fingerprint); `sandbox.put {fp, offset, data, last, sha256}`: a folder's
//!   tar in 1 MiB pieces, from where it stopped, unpacked into `<home>/sandbox-remote/cache/<fp>` once whole and,
//!   when the last piece says the whole tar's SHA-256, checked. A sender that knows no `parts` starts at 0.
//! - `sandbox.run {run, plan}`: runs it (writable folders copied into `runs/<run>`, folders that stay in
//!   `keep/<name>`). While it runs the node asks back: `sandbox.rpc {run, id, data}` (a request the VM's `fusion`
//!   command made in the bridge, answered by this machine's chat) and `sandbox.ports {run, ports}` (the loopback
//!   ports it published: this machine forwards its own `127.0.0.1:<port>` to them, each connection a byte stream
//!   on the session opened with `sandbox.connect`). The answer: the output and what changed in writable folders.
//! - `sandbox.get {run, key, offset}`: a writable folder's changes as a tar; `sandbox.done {run}` clears the run.
//! - `sandbox.stop {run | name}`; `sandbox.manage {verb, name, tail}`: the node's Sandboxes page.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use base64::Engine;
use fusion_config::{PyError, Result};
use fusion_reads::py::{int, py_int, s};
use fusion_sandbox::{
    self as sb, DoneFuture, Exec, ExecFuture, Machine, Mount, Net, Output, Place, Plan, Publish,
};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::nodes::{self, NodeService};
use crate::nodes_api::NodesApi;
use crate::peer::{self, Session};
use crate::replicate::blocking;

/// A piece of a folder on the wire.
pub const CHUNK: usize = 1024 * 1024;
/// The most a plan's folders may weigh together (sent to a node).
pub const MAX_SEND: u64 = 16 * 1024 * 1024 * 1024;
/// Cached folders unused this long are dropped from a node.
const CACHE_DAYS: u64 = 7;

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

pub(crate) fn text(m: &Dict, k: &str) -> String {
    match m.get_str(k) {
        Some(Py::Str(t)) => t.clone(),
        Some(v) if v.truthy() => v.to_str(),
        _ => String::new(),
    }
}

pub(crate) fn number(m: &Dict, k: &str) -> i64 {
    m.get_str(k).and_then(|v| py_int(v).ok()).unwrap_or(0)
}

pub(crate) fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub(crate) fn b64(data: &[u8]) -> Py {
    s(base64::engine::general_purpose::STANDARD.encode(data))
}

pub(crate) fn unb64(m: &Dict, k: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(text(m, k))
        .map_err(|e| bad(format!("bad data: {e}")))
}

pub(crate) fn hex_id(t: &str, len: usize) -> bool {
    t.len() == len && t.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn new_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    peer::hex(&b)
}

/// A name safe as one folder name.
fn safe(name: &str) -> String {
    let t: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let t = t.trim_matches('.').to_string();
    if t.is_empty() { "x".into() } else { t }
}

/// `<home>/sandbox-remote`.
pub fn root(home: &Path) -> PathBuf {
    home.join("sandbox-remote")
}

/// The mesh's network, from `mesh.json` (ADR-080), else 10.73.0.0/16.
pub fn mesh_network(home: &Path) -> (Ipv4Addr, u8) {
    std::fs::read_to_string(home.join("mesh.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("network")
                .and_then(|n| n.as_str())
                .map(str::to_string)
        })
        .and_then(|n| {
            let (a, b) = n.split_once('/')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or(sb::route::MESH)
}

/// Whether this node runs sandboxes other nodes ask for (Settings › Sandboxes; on unless turned off).
pub fn serves(home: &Path) -> bool {
    sb::local().is_some() && serves_others(home)
}

/// The setting itself: whether other nodes may run things here (sandboxes, and Fusion's own steps, ADR-134).
pub fn serves_others(home: &Path) -> bool {
    std::fs::read_to_string(sb::settings_path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("serve_nodes").and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

// ------------------------------------------------------------------------------------------------ the wire

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WireMount {
    guest: String,
    write: bool,
    stays: bool,
    /// The folder's fingerprint (sent before); None for one that stays.
    fp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WirePlan {
    name: String,
    image: Option<String>,
    labels: Vec<(String, String)>,
    remove_after: bool,
    cpus: u8,
    memory_mb: u32,
    user: Option<String>,
    env: Vec<(String, String)>,
    net: Net,
    ports: Vec<u16>,
    workdir: Option<String>,
    replace: bool,
    mounts: Vec<WireMount>,
    bridge: Option<String>,
    script: String,
    timeout_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Back {
    key: String,
    deleted: Vec<String>,
    bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Done {
    output: Output,
    back: Vec<Back>,
}

// ------------------------------------------------------------------------------------------------ this machine's side

/// A run started from here: where its bridge is, and the ports to forward.
struct HostRun {
    node: String,
    bridge: Option<PathBuf>,
    publish: Vec<Publish>,
    forwards: Vec<JoinHandle<()>>,
}

fn host_runs() -> &'static Mutex<HashMap<String, HostRun>> {
    static R: OnceLock<Mutex<HashMap<String, HostRun>>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// The nodes' side of `fusion_sandbox` (put in by [`install`]).
pub struct Remote {
    api: Weak<NodesApi>,
    home: PathBuf,
    rt: tokio::runtime::Handle,
}

/// Makes sandboxes on nodes available in this process.
pub fn install(api: &Arc<NodesApi>, home: &Path) {
    sb::set_home(home);
    sb::set_remote(Some(Arc::new(Remote {
        api: Arc::downgrade(api),
        home: home.to_path_buf(),
        rt: tokio::runtime::Handle::current(),
    })));
    // the work this machine keeps for others, and what others keep for it (ADR-156), from before a restart
    let weak = Arc::downgrade(api);
    crate::kept::set_trusts(Arc::new(move |peer| {
        // (when that can't be known now, nothing is deleted)
        weak.upgrade()
            .and_then(|a| a.peers_now().ok())
            .is_none_or(|l| l.iter().any(|p| text(p, "id") == peer))
    }));
    crate::kept::Kept::start(home);
    crate::handed::Ledger::start(api, home);
}

impl Remote {
    fn peers(&self) -> Vec<Dict> {
        let Some(api) = self.api.upgrade() else {
            return Vec::new();
        };
        api.peers_now().unwrap_or_default()
    }

    /// Runs `f` on the nodes' runtime from any thread, and waits.
    fn wait<T: Send + 'static>(
        &self,
        f: impl std::future::Future<Output = T> + Send + 'static,
    ) -> T {
        let rt = self.rt.clone();
        std::thread::scope(|sc| sc.spawn(move || rt.block_on(f)).join())
            .unwrap_or_else(|_| std::panic::resume_unwind(Box::new("a sandbox request panicked")))
    }
}

pub(crate) fn peer_name(p: &Dict) -> String {
    match text(p, "name") {
        n if n.is_empty() => crate::replicate::head(&text(p, "id"), 7),
        n => n,
    }
}

/// The node's addresses, its mesh address first when this machine's tunnel reaches it (ADR-102).
fn addresses(p: &Dict) -> Vec<String> {
    crate::meshlink::reach(p, nodes::DEFAULT_PORT)
}

/// The node's addresses that a sandbox may use: on the mesh first, then private ones; with why others were left.
pub fn allowed(p: &Dict, mesh: (Ipv4Addr, u8)) -> (Vec<(String, String)>, Vec<String>) {
    let mut mesh_first = Vec::new();
    let mut private = Vec::new();
    let mut refused = Vec::new();
    for a in addresses(p) {
        let (host, _) = peer::parse_address(&a, nodes::DEFAULT_PORT);
        match sb::route::check(&host, mesh) {
            Ok((sb::route::Via::Mesh, ip)) => mesh_first.push((a, sb::route::Via::Mesh.says(ip))),
            Ok((v, ip)) => private.push((a, v.says(ip))),
            Err(e) => refused.push(e),
        }
    }
    mesh_first.extend(private);
    (mesh_first, refused)
}

impl sb::Remote for Remote {
    fn exec(&self, node: &str) -> std::result::Result<Arc<dyn Exec>, String> {
        let peers = self.peers();
        let Some(p) = peers
            .iter()
            .find(|p| text(p, "id") == node || peer_name(p) == node)
        else {
            return Err(format!("there's no node {node} (see Nodes)"));
        };
        let (ok, refused) = allowed(p, mesh_network(&self.home));
        if ok.is_empty() {
            return Err(format!(
                "{} has no private or mesh address, so sandboxes don't go there: {}. Give it its LAN or VPN address \
                 in Nodes, or add it to the mesh",
                peer_name(p),
                if refused.is_empty() {
                    "it has no address".into()
                } else {
                    refused.join("; ")
                }
            ));
        }
        Ok(Arc::new(RemoteExec {
            api: self.api.clone(),
            home: self.home.clone(),
            node: text(p, "id"),
            name: peer_name(p),
            via: ok[0].1.clone(),
        }))
    }

    fn machines(&self) -> Vec<Machine> {
        let mesh = mesh_network(&self.home);
        self.peers()
            .iter()
            // rented machines are picked through their pool (`pool:<id>`, ADR-107)
            .filter(|p| !crate::rented::row_is_rented(p))
            .map(|p| {
                let info = match p.get_str("info") {
                    Some(Py::Dict(i)) => i.clone(),
                    _ => Dict::new(),
                };
                let has = info.get_str("sandbox").is_some_and(Py::truthy);
                let (ok, refused) = allowed(p, mesh);
                let (ready, note) = if ok.is_empty() {
                    (false, refused.first().cloned().unwrap_or_else(|| "no address".into()))
                } else if !has {
                    (false, "it doesn't run sandboxes (no sandbox in its build, turned off, or an older Fusion: update it)".into())
                } else {
                    (true, ok[0].1.clone())
                };
                Machine {
                    place: Place::Node(text(p, "id")).text(),
                    name: peer_name(p),
                    ready,
                    note,
                }
            })
            .collect()
    }

    fn step_machines(&self, kind: &str) -> Vec<sb::native::StepMachine> {
        let mesh = mesh_network(&self.home);
        self.peers()
            .iter()
            .filter(|p| !crate::rented::row_is_rented(p))
            .map(|p| crate::steps::machine(p, kind, mesh))
            .collect()
    }

    fn run_step<'a>(
        &'a self,
        node: &'a str,
        task: &'a sb::native::Task,
    ) -> sb::native::TaskFuture<'a> {
        Box::pin(async move {
            let api = self
                .api
                .upgrade()
                .ok_or_else(|| sb::native::TaskError::away("the nodes aren't running"))?;
            crate::steps::run_on(&api, &self.home, node, task).await
        })
    }

    fn hand<'a>(
        &'a self,
        place: &'a Place,
        key: &'a str,
        item: i64,
        task: &'a sb::native::Task,
    ) -> sb::native::HandedFuture<'a> {
        Box::pin(async move {
            let api = self
                .api
                .upgrade()
                .ok_or_else(|| sb::native::TaskError::away("the nodes aren't running"))?;
            let ledger = crate::handed::Ledger::of(&api, &self.home)
                .map_err(|e| sb::native::TaskError::away(format!("this machine's disk: {e}")))?;
            ledger.hand(place, key, item, task).await
        })
    }

    fn manage(
        &self,
        node: &str,
        verb: &str,
        name: &str,
        tail: usize,
    ) -> std::result::Result<serde_json::Value, String> {
        let exec = self.exec(node)?;
        let Some(api) = self.api.upgrade() else {
            return Err("the nodes aren't running".into());
        };
        let node = node.to_string();
        let home = self.home.clone();
        let msg = d(vec![
            ("t", s("sandbox.manage")),
            ("verb", s(verb)),
            ("name", s(name)),
            ("tail", int(tail as i64)),
        ]);
        drop(exec);
        self.wait(async move {
            let session = connect(&api, &home, &node).await?;
            let out = session.request(msg, 120.0).await;
            session.close().await;
            let out = out.map_err(|e| e.message)?;
            serde_json::from_str(&text(&out, "result")).map_err(|e| e.to_string())
        })
    }
}

/// A session with a node at an allowed address only.
pub(crate) async fn connect(
    api: &Arc<NodesApi>,
    home: &Path,
    node: &str,
) -> std::result::Result<Arc<Session>, String> {
    // Fusion used to write what it sent here first, and one that was stopped meanwhile left it behind
    let _ = std::fs::remove_dir_all(root(home).join("out"));
    let svc = api.ready().await.map_err(|e| e.message)?;
    let peers = api.peers_now().map_err(|e| e.message)?;
    let p = peers
        .into_iter()
        .find(|p| text(p, "id") == node)
        .ok_or_else(|| format!("there's no node {node}"))?;
    let (ok, refused) = allowed(&p, mesh_network(home));
    if ok.is_empty() {
        return Err(format!(
            "{} has no private or mesh address: {}",
            peer_name(&p),
            refused.join("; ")
        ));
    }
    let mut only = p.clone();
    only.insert(
        s("addresses"),
        Py::List(ok.into_iter().map(|(a, _)| s(a)).collect()),
    );
    svc.session_to(&only).await.map_err(|e| {
        format!(
            "{} can't be reached: {}",
            peer_name(&p),
            peer::described(&e)
        )
    })
}

/// A sandbox run on one node.
pub struct RemoteExec {
    api: Weak<NodesApi>,
    home: PathBuf,
    node: String,
    name: String,
    via: String,
}

/// Tells the node to stop a run when this side drops it half-way.
struct StopOnDrop {
    session: Arc<Session>,
    run: String,
    armed: bool,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(r) = lock(host_runs()).remove(&self.run) {
            for f in r.forwards {
                f.abort();
            }
        }
        let (session, run, armed) = (self.session.clone(), self.run.clone(), self.armed);
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                if armed {
                    let _ = session
                        .request(d(vec![("t", s("sandbox.stop")), ("run", s(&run))]), 30.0)
                        .await;
                }
                let _ = session
                    .request(d(vec![("t", s("sandbox.done")), ("run", s(&run))]), 30.0)
                    .await;
                session.close().await;
            });
        }
    }
}

/// A folder to send: its manifest, fingerprint and where it is here.
pub(crate) struct Outgoing {
    pub dir: PathBuf,
    pub manifest: sb::sync::Manifest,
    pub fp: String,
}

pub(crate) fn outgoing(dir: &Path, only: &[String], skip: &[&str]) -> Outgoing {
    let manifest = sb::sync::manifest(dir, only, skip);
    let fp = sb::sync::fingerprint(&manifest);
    Outgoing {
        dir: dir.to_path_buf(),
        manifest,
        fp,
    }
}

/// What a machine says it holds of the folders asked about: whole ones, and the bytes that arrived of others.
#[derive(Default)]
pub(crate) struct Held {
    whole: Vec<String>,
    parts: HashMap<String, u64>,
}

impl Held {
    pub fn of(m: &Dict) -> Held {
        let whole = match m.get_str("have") {
            Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        let parts = match m.get_str("parts") {
            Some(Py::Dict(p)) => p
                .iter()
                .filter_map(|(k, v)| Some((k.to_str(), u64::try_from(py_int(v).ok()?).ok()?)))
                .collect(),
            _ => HashMap::new(),
        };
        Held { whole, parts }
    }

    pub fn has(&self, fp: &str) -> bool {
        self.whole.iter().any(|f| f == fp)
    }

    /// How much of it is there already.
    pub fn part(&self, fp: &str) -> u64 {
        self.parts.get(fp).copied().unwrap_or(0)
    }
}

/// A tar cut into pieces for the wire as it's made, so nothing is written to this machine's disk. The first `skip`
/// bytes are there already: they're only read, for the whole tar's SHA-256.
struct Pieces {
    skip: u64,
    buf: Vec<u8>,
    sum: Sha256,
    out: mpsc::Sender<Vec<u8>>,
}

impl Pieces {
    fn give(&mut self) -> std::io::Result<()> {
        let piece = std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK));
        self.out
            .blocking_send(piece)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
}

impl Write for Pieces {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.skip > 0 {
            if self.out.is_closed() {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let n = usize::try_from(self.skip).map_or(b.len(), |s| s.min(b.len()));
            self.sum.update(&b[..n]);
            self.skip -= n as u64;
            return Ok(n);
        }
        let n = b.len().min(CHUNK - self.buf.len());
        self.sum.update(&b[..n]);
        self.buf.extend_from_slice(&b[..n]);
        if self.buf.len() == CHUNK {
            self.give()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Sends a folder in pieces, each as a request `t` (`sandbox.put`, `step.put`), after the `there` bytes of it that
/// arrived before.
pub(crate) async fn send_folder(
    session: &Session,
    f: &Outgoing,
    t: &str,
    there: u64,
) -> std::result::Result<(), String> {
    let (tx, mut rx) = mpsc::channel(2);
    let (dir, files) = (
        f.dir.clone(),
        f.manifest.keys().cloned().collect::<Vec<_>>(),
    );
    let making = tokio::task::spawn_blocking(move || {
        let out = Pieces {
            skip: there,
            buf: Vec::with_capacity(CHUNK),
            sum: Sha256::new(),
            out: tx,
        };
        let mut out = sb::sync::pack(&dir, files.iter(), out)?;
        // (more there than the folder has isn't this folder: the sum says so, and it's sent again from the start)
        if !out.buf.is_empty() {
            out.give().map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(peer::hex(&out.sum.finalize()))
    });
    let mut offset = there;
    let mut put = async |data: Vec<u8>, sum: Option<String>| -> std::result::Result<(), String> {
        let mut msg = d(vec![
            ("t", s(t)),
            ("fp", s(&f.fp)),
            ("offset", int(offset as i64)),
            ("data", b64(&data)),
            ("last", Py::Bool(sum.is_some())),
        ]);
        if let Some(sum) = sum {
            msg.insert(s("sha256"), s(sum));
        }
        offset += data.len() as u64;
        let sent = session.request(msg, 300.0).await;
        sent.map(|_| ()).map_err(|e| e.message)
    };
    // one is held back: the last one says it's the last
    let mut next = None;
    while let Some(piece) = rx.recv().await {
        if let Some(ready) = next.replace(piece) {
            put(ready, None).await?;
        }
    }
    let sum = making.await.map_err(|e| e.to_string())??;
    put(next.unwrap_or_default(), Some(sum)).await
}

impl Exec for RemoteExec {
    fn run<'a>(&'a self, plan: &'a Plan, script: &'a str, timeout: Duration) -> ExecFuture<'a> {
        Box::pin(async move {
            let api = self.api.upgrade().ok_or("the nodes aren't running")?;
            let session = connect(&api, &self.home, &self.node).await?;
            let hello = session
                .request(d(vec![("t", s("sandbox.hello"))]), 30.0)
                .await
                .map_err(|e| {
                    format!(
                        "{} doesn't run sandboxes for other nodes ({}): update its Fusion (Nodes › Update)",
                        self.name, e.message
                    )
                })?;
            if !hello.get_str("serves").is_some_and(Py::truthy) {
                session.close().await;
                return Err(format!("{}: {}", self.name, text(&hello, "why")));
            }
            let run = new_id();
            // the folders, once each (unchanged ones are already there)
            let mut folders: Vec<Option<Outgoing>> = Vec::new();
            for m in &plan.mounts {
                folders.push((!m.stays).then(|| outgoing(&m.host, &m.only, &[])));
            }
            let bridge = plan.bridge.as_ref().map(|b| outgoing(b, &[], &["rpc"]));
            let all: Vec<&Outgoing> = folders.iter().flatten().chain(bridge.iter()).collect();
            let total: u64 = all.iter().map(|o| sb::sync::size(&o.manifest)).sum();
            if total > MAX_SEND {
                session.close().await;
                return Err(format!(
                    "the sandbox's folders hold {} GB, more than the {} GB sent to a node at once",
                    total / (1 << 30),
                    MAX_SEND / (1 << 30)
                ));
            }
            let fps: Vec<Py> = all.iter().map(|o| s(&o.fp)).collect();
            let have = session
                .request(
                    d(vec![("t", s("sandbox.have")), ("fps", Py::List(fps))]),
                    60.0,
                )
                .await
                .map_err(|e| e.message)?;
            let have = Held::of(&have);
            let mut sent = Vec::new();
            for o in &all {
                if have.has(&o.fp) || sent.contains(&o.fp) {
                    continue;
                }
                send_folder(&session, o, "sandbox.put", have.part(&o.fp)).await?;
                sent.push(o.fp.clone());
            }
            let wire = WirePlan {
                name: plan.name.clone(),
                image: plan.image.clone(),
                labels: plan.labels.clone(),
                remove_after: plan.remove_after,
                cpus: plan.cpus,
                memory_mb: plan.memory_mb,
                user: plan.user.clone(),
                env: plan.env.clone(),
                net: plan.net.clone(),
                ports: plan.ports.iter().map(|p| p.guest).collect(),
                workdir: Some(plan.workdir()),
                replace: plan.replace,
                mounts: plan
                    .mounts
                    .iter()
                    .zip(&folders)
                    .map(|(m, o)| WireMount {
                        guest: m.guest.clone(),
                        write: m.write,
                        stays: m.stays,
                        fp: o.as_ref().map(|o| o.fp.clone()),
                    })
                    .collect(),
                bridge: bridge.as_ref().map(|o| o.fp.clone()),
                script: script.to_string(),
                timeout_s: timeout.as_secs().max(1),
            };
            lock(host_runs()).insert(
                run.clone(),
                HostRun {
                    node: self.node.clone(),
                    bridge: plan.bridge.clone(),
                    publish: plan.ports.clone(),
                    forwards: Vec::new(),
                },
            );
            let mut guard = StopOnDrop {
                session: session.clone(),
                run: run.clone(),
                armed: true,
            };
            let body = serde_json::to_string(&wire).map_err(|e| e.to_string())?;
            // the image may need fetching there first
            let wait = timeout.as_secs_f64() + 900.0;
            let reply = session
                .request(
                    d(vec![
                        ("t", s("sandbox.run")),
                        ("run", s(&run)),
                        ("plan", s(body)),
                    ]),
                    wait,
                )
                .await
                .map_err(|e| format!("on {}: {}", self.name, e.message))?;
            guard.armed = false;
            let done: Done =
                serde_json::from_str(&text(&reply, "result")).map_err(|e| e.to_string())?;
            // what the VM wrote comes back
            for b in &done.back {
                let target = if b.key == "bridge" {
                    plan.bridge.clone()
                } else {
                    b.key
                        .strip_prefix('m')
                        .and_then(|i| i.parse::<usize>().ok())
                        .and_then(|i| plan.mounts.get(i))
                        .map(|m| m.host.clone())
                };
                let Some(target) = target else {
                    continue;
                };
                if b.bytes > 0 {
                    fetch_back(&session, &self.home, &run, &b.key, &target).await?;
                }
                sb::sync::delete(&target, &b.deleted);
            }
            drop(guard);
            Ok(done.output)
        })
    }

    fn stop<'a>(&'a self, name: &'a str) -> DoneFuture<'a> {
        Box::pin(async move {
            let api = self.api.upgrade().ok_or("the nodes aren't running")?;
            let session = connect(&api, &self.home, &self.node).await?;
            let out = session
                .request(d(vec![("t", s("sandbox.stop")), ("name", s(name))]), 60.0)
                .await;
            session.close().await;
            out.map(|_| ()).map_err(|e| e.message)
        })
    }

    fn about(&self) -> String {
        format!(
            "a Linux microVM on the node {} (reached {}); Alpine: busybox sh, grep, sed, awk, find; no network",
            self.name, self.via
        )
    }

    fn place(&self) -> Place {
        Place::Node(self.node.clone())
    }
}

async fn fetch_back(
    session: &Session,
    home: &Path,
    run: &str,
    key: &str,
    target: &Path,
) -> std::result::Result<(), String> {
    let dir = root(home).join("in");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tar = dir.join(format!("{run}-{}.tar", safe(key)));
    let mut file = std::fs::File::create(&tar).map_err(|e| format!("{}: {e}", tar.display()))?;
    let mut offset = 0i64;
    loop {
        let r = session
            .request(
                d(vec![
                    ("t", s("sandbox.get")),
                    ("run", s(run)),
                    ("key", s(key)),
                    ("offset", int(offset)),
                ]),
                300.0,
            )
            .await
            .map_err(|e| e.message)?;
        let data = unb64(&r, "data").map_err(|e| e.message)?;
        file.write_all(&data).map_err(|e| e.to_string())?;
        offset += data.len() as i64;
        if r.get_str("last").is_some_and(Py::truthy) || data.is_empty() {
            break;
        }
    }
    drop(file);
    let (tar2, target) = (tar.clone(), target.to_path_buf());
    let out = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&tar2).map_err(|e| e.to_string())?;
        sb::sync::unpack(std::io::BufReader::new(f), &target).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tar);
    out
}

/// This machine's answers to a node running one of its sandboxes (`sandbox.rpc`, `sandbox.ports`).
pub async fn on_host(
    session: Option<Arc<Session>>,
    peer_id: &str,
    t: &str,
    msg: &Dict,
) -> Result<Dict> {
    let run = text(msg, "run");
    let (bridge, publish) = {
        let runs = lock(host_runs());
        let Some(r) = runs.get(&run).filter(|r| r.node == peer_id) else {
            return Err(bad("no such sandbox run from this node"));
        };
        (r.bridge.clone(), r.publish.clone())
    };
    match t {
        "sandbox.rpc" => {
            let Some(bridge) = bridge else {
                return Err(bad("that sandbox has no bridge"));
            };
            let id = text(msg, "id");
            if id.is_empty()
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(bad("a bad request id"));
            }
            let data = unb64(msg, "data")?;
            let rpc = bridge.join("rpc");
            let (req, res) = (rpc.join(format!("{id}.req")), rpc.join(format!("{id}.res")));
            let tmp = rpc.join(format!("{id}.reqtmp"));
            std::fs::create_dir_all(&rpc)
                .map_err(|e| fusion_config::path::os_error(&e, &rpc.to_string_lossy()))?;
            std::fs::write(&tmp, &data)
                .and_then(|()| std::fs::rename(&tmp, &req))
                .map_err(|e| fusion_config::path::os_error(&e, &req.to_string_lossy()))?;
            // the chat's own loop answers it
            for _ in 0..(300 * 20) {
                if let Ok(body) = std::fs::read(&res) {
                    let _ = std::fs::remove_file(&res);
                    return Ok(d(vec![("data", b64(&body))]));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let _ = std::fs::remove_file(&req);
            Err(bad(
                "Fusion didn't answer the sandbox's request in 5 minutes",
            ))
        }
        "sandbox.ports" => {
            let Some(session) = session else {
                return Err(bad("no session"));
            };
            let pairs: Vec<(u16, u16)> = match msg.get_str("ports") {
                Some(Py::List(l)) => l
                    .iter()
                    .filter_map(|x| match x {
                        Py::List(p) if p.len() == 2 => Some((
                            u16::try_from(py_int(&p[0]).ok()?).ok()?,
                            u16::try_from(py_int(&p[1]).ok()?).ok()?,
                        )),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let mut tasks = Vec::new();
            let mut said = Vec::new();
            for (guest, theirs) in pairs {
                let here = publish
                    .iter()
                    .find(|p| p.guest == guest)
                    .map_or(0, |p| p.host);
                let listener = tokio::net::TcpListener::bind(("127.0.0.1", here))
                    .await
                    .map_err(|e| {
                        bad(format!(
                            "127.0.0.1:{here} can't be used to reach the node's port {guest}: {e}"
                        ))
                    })?;
                let local = listener.local_addr().map(|a| a.port()).unwrap_or(here);
                said.push(Py::List(vec![int(i64::from(guest)), int(i64::from(local))]));
                tasks.push(tokio::spawn(forward_listener(
                    listener,
                    session.clone(),
                    run.clone(),
                    theirs,
                )));
            }
            if let Some(r) = lock(host_runs()).get_mut(&run) {
                r.forwards.extend(tasks);
            } else {
                for t in tasks {
                    t.abort();
                }
            }
            Ok(d(vec![("here", Py::List(said))]))
        }
        _ => Err(bad("unknown request")),
    }
}

async fn forward_listener(
    listener: tokio::net::TcpListener,
    session: Arc<Session>,
    run: String,
    port: u16,
) {
    while let Ok((tcp, _)) = listener.accept().await {
        let (session, run) = (session.clone(), run.clone());
        tokio::spawn(async move {
            let id = session.new_stream_id();
            let rx = session.open_stream(id);
            let opened = session
                .request(
                    d(vec![
                        ("t", s("sandbox.connect")),
                        ("run", s(&run)),
                        ("port", int(i64::from(port))),
                        ("s", int(id)),
                    ]),
                    30.0,
                )
                .await;
            if opened.is_err() {
                session.forget_stream(id);
                return;
            }
            pump(tcp, session, id, rx).await;
        });
    }
}

/// Copies a TCP connection to a stream on the session and back, until either side ends.
async fn pump(tcp: tokio::net::TcpStream, session: Arc<Session>, id: i64, mut rx: peer::StreamRx) {
    let (mut r, mut w) = tcp.into_split();
    let s2 = session.clone();
    let up = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if s2.stream_send(id, &buf[..n]).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = s2.stream_end(id).await;
    });
    while let Some(Some(piece)) = rx.recv().await {
        if w.write_all(&piece).await.is_err() {
            break;
        }
    }
    let _ = w.shutdown().await;
    session.forget_stream(id);
    let _ = up.await;
}

// ------------------------------------------------------------------------------------------------ the node's side

struct NodeRun {
    peer: String,
    name: String,
    ports: Vec<u16>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

fn node_runs() -> &'static Mutex<HashMap<String, NodeRun>> {
    static R: OnceLock<Mutex<HashMap<String, NodeRun>>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// The sandboxes this node started for other nodes, by name: the node each was started for. A node stops by name
/// only the ones started for it (since this Fusion started), never this machine's own.
fn started_for() -> &'static Mutex<HashMap<String, String>> {
    static S: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    S.get_or_init(Mutex::default)
}

fn started_for_peer(name: &str, peer_id: &str) -> bool {
    lock(started_for()).get(name).is_some_and(|p| p == peer_id)
}

/// What another node may do on this node's Sandboxes page: only look at the list while this node doesn't run
/// sandboxes for other nodes (logs, stopping, removing and images need it on).
fn manage_allowed(serves: bool, verb: &str) -> bool {
    serves || verb == "overview"
}

pub(crate) fn cache_dir(home: &Path, fp: &str) -> PathBuf {
    root(home).join("cache").join(fp)
}

fn run_dir(home: &Path, run: &str) -> PathBuf {
    root(home).join("runs").join(run)
}

pub(crate) fn touch(p: &Path) {
    let _ = std::fs::File::open(p).and_then(|f| f.set_modified(SystemTime::now()));
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let m = std::fs::symlink_metadata(e.path())?;
        let dest = to.join(e.file_name());
        if m.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else if m.is_file() {
            std::fs::copy(e.path(), &dest)?;
        }
    }
    Ok(())
}

fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| bad(format!("no free port: {e}")))?;
    l.local_addr()
        .map(|a| a.port())
        .map_err(|e| bad(e.to_string()))
}

pub(crate) fn drop_old_cache(home: &Path) {
    let Ok(rd) = std::fs::read_dir(root(home).join("cache")) else {
        return;
    };
    let old = Duration::from_secs(CACHE_DAYS * 86_400);
    for e in rd.flatten() {
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > old);
        if stale {
            let _ = std::fs::remove_dir_all(e.path());
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Where a folder's tar grows until it's whole.
fn part_of(home: &Path, fp: &str) -> PathBuf {
    root(home).join("cache").join(format!("{fp}.part"))
}

/// Which of these folders this node already holds, and how much of the others.
pub(crate) fn have(home: &Path, msg: &Dict) -> Dict {
    drop_old_cache(home);
    let fps: Vec<String> = match msg.get_str("fps") {
        Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let (have, not): (Vec<String>, Vec<String>) = fps
        .into_iter()
        .filter(|fp| hex_id(fp, 32))
        .partition(|fp| cache_dir(home, fp).join(".fusion-ok").is_file());
    let mut parts = Dict::new();
    for fp in not {
        if let Ok(m) = std::fs::metadata(part_of(home, &fp))
            && m.len() > 0
        {
            parts.insert(s(fp), int(m.len() as i64));
        }
    }
    d(vec![
        ("have", Py::List(have.into_iter().map(s).collect())),
        ("parts", Py::Dict(parts)),
    ])
}

/// A piece of a folder; whole, it's unpacked into the cache.
pub(crate) async fn put(home: &Path, msg: &Dict) -> Result<Dict> {
    let fp = text(msg, "fp");
    if !hex_id(&fp, 32) {
        return Err(bad("a bad folder fingerprint"));
    }
    let data = unb64(msg, "data")?;
    let offset = number(msg, "offset").max(0) as u64;
    let cache = root(home).join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| bad(e.to_string()))?;
    let part = part_of(home, &fp);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .open(&part)
        .map_err(|e| bad(e.to_string()))?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len != offset {
        return Err(bad(format!(
            "the folder's pieces are out of step ({len} ≠ {offset})"
        )));
    }
    f.seek(SeekFrom::End(0)).map_err(|e| bad(e.to_string()))?;
    f.write_all(&data).map_err(|e| bad(e.to_string()))?;
    drop(f);
    if msg.get_str("last").is_some_and(Py::truthy) {
        let dir = cache_dir(home, &fp);
        let tmp = cache.join(format!("{fp}.unpacking"));
        let sum = text(msg, "sha256");
        blocking(move || {
            let _ = std::fs::remove_dir_all(&tmp);
            // it may have come over several links, and this machine may have stopped in between
            if !sum.is_empty()
                && crate::sends::sha256_file(&part).map_err(|e| bad(e.to_string()))? != sum
            {
                let _ = std::fs::remove_file(&part);
                return Err(bad(
                    "what arrived isn't what was sent (SHA-256), so it's sent again from the start",
                ));
            }
            let file = std::fs::File::open(&part).map_err(|e| bad(e.to_string()))?;
            if let Err(e) = sb::sync::unpack(std::io::BufReader::new(file), &tmp) {
                // no room, say: what arrived stays, and only this is tried again
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(bad(e));
            }
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::rename(&tmp, &dir).map_err(|e| bad(e.to_string()))?;
            std::fs::write(dir.join(".fusion-ok"), "").map_err(|e| bad(e.to_string()))?;
            let _ = std::fs::remove_file(&part);
            Ok(())
        })
        .await?;
    }
    Ok(Dict::new())
}

/// A node's answers to the machine running a sandbox here.
pub async fn on_node(
    svc: &Arc<NodeService>,
    session: Option<Arc<Session>>,
    peer_id: &str,
    t: &str,
    msg: Dict,
) -> Result<Dict> {
    let home = svc.ctx.home();
    if t == "sandbox.hello" {
        let serves = serves(&home);
        let why = if sb::local().is_none() {
            "this node's Fusion is built without the sandbox"
        } else if !serves {
            "this node is set not to run sandboxes for other nodes (its Settings › Sandboxes)"
        } else {
            ""
        };
        return Ok(d(vec![("serves", Py::Bool(serves)), ("why", s(why))]));
    }
    if t == "sandbox.manage" {
        if !manage_allowed(serves(&home), &text(&msg, "verb")) {
            return Err(bad(
                "this node is set not to run sandboxes for other nodes (its Settings › Sandboxes), so they can only \
                 see its list",
            ));
        }
        let Some(m) = sb::manager() else {
            return Err(bad("this node can't show its sandboxes"));
        };
        let (verb, name, tail) = (
            text(&msg, "verb"),
            text(&msg, "name"),
            number(&msg, "tail").max(0) as usize,
        );
        let out = blocking(move || m.act(&verb, &name, tail).map_err(bad)).await?;
        return Ok(d(vec![("result", s(out.to_string()))]));
    }
    if !serves(&home) {
        return Err(bad("this node doesn't run sandboxes for other nodes"));
    }
    match t {
        "sandbox.have" => Ok(have(&home, &msg)),
        "sandbox.put" => put(&home, &msg).await,
        "sandbox.run" => run_here(svc, session, peer_id, &home, &msg).await,
        "sandbox.get" => {
            let run = text(&msg, "run");
            let key = text(&msg, "key");
            if !hex_id(&run, 16)
                || !(key == "bridge"
                    || key
                        .strip_prefix('m')
                        .is_some_and(|i| i.parse::<u32>().is_ok()))
            {
                return Err(bad("a bad request"));
            }
            let path = run_dir(&home, &run).join(format!("back-{key}.tar"));
            let offset = number(&msg, "offset").max(0) as u64;
            let mut f = std::fs::File::open(&path).map_err(|e| bad(e.to_string()))?;
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            f.seek(SeekFrom::Start(offset))
                .map_err(|e| bad(e.to_string()))?;
            let mut buf = vec![0u8; CHUNK];
            let n = f.read(&mut buf).map_err(|e| bad(e.to_string()))?;
            Ok(d(vec![
                ("data", b64(&buf[..n])),
                ("last", Py::Bool(offset + n as u64 >= size)),
            ]))
        }
        "sandbox.done" => {
            let run = text(&msg, "run");
            if hex_id(&run, 16) {
                lock(node_runs()).remove(&run);
                let dir = run_dir(&home, &run);
                let _ = blocking(move || {
                    let _ = std::fs::remove_dir_all(dir);
                    Ok(())
                })
                .await;
            }
            Ok(Dict::new())
        }
        "sandbox.stop" => {
            let (run, name) = (text(&msg, "run"), text(&msg, "name"));
            let mut stopped = false;
            for (id, r) in lock(node_runs()).iter_mut() {
                if r.peer == peer_id
                    && ((!run.is_empty() && *id == run) || (!name.is_empty() && r.name == name))
                {
                    if let Some(tx) = r.stop.take() {
                        let _ = tx.send(());
                    }
                    stopped = true;
                }
            }
            if !stopped
                && !name.is_empty()
                && started_for_peer(&name, peer_id)
                && let Some(vm) = sb::local()
            {
                vm.stop(&name).await.map_err(bad)?;
            }
            Ok(Dict::new())
        }
        "sandbox.connect" => {
            let Some(session) = session else {
                return Err(bad("no session"));
            };
            let run = text(&msg, "run");
            let port = u16::try_from(number(&msg, "port")).unwrap_or(0);
            let allowed = lock(node_runs())
                .get(&run)
                .is_some_and(|r| r.peer == peer_id && r.ports.contains(&port));
            if !allowed {
                return Err(bad("that port isn't one of this sandbox's"));
            }
            let id = number(&msg, "s");
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .map_err(|e| bad(format!("the sandbox's port {port} doesn't answer: {e}")))?;
            let rx = session.open_stream(id);
            tokio::spawn(pump(tcp, session, id, rx));
            Ok(Dict::new())
        }
        _ => Err(bad("unknown request")),
    }
}

async fn run_here(
    svc: &Arc<NodeService>,
    session: Option<Arc<Session>>,
    peer_id: &str,
    home: &Path,
    msg: &Dict,
) -> Result<Dict> {
    let Some(exec) = sb::local() else {
        return Err(bad("this node's Fusion is built without the sandbox"));
    };
    let run = text(msg, "run");
    if !hex_id(&run, 16) {
        return Err(bad("a bad run id"));
    }
    let wire: WirePlan =
        serde_json::from_str(&text(msg, "plan")).map_err(|e| bad(format!("a bad plan: {e}")))?;
    let dir = run_dir(home, &run);
    std::fs::create_dir_all(&dir).map_err(|e| bad(e.to_string()))?;
    let keep = root(home).join("keep").join(safe(&wire.name));
    let from = svc.store.clone();
    let peer_id2 = peer_id.to_string();
    let from_name = blocking(move || {
        Ok(nodes::peers(&from)?
            .into_iter()
            .find(|p| text(p, "id") == peer_id2)
            .map(|p| peer_name(&p))
            .unwrap_or_default())
    })
    .await
    .unwrap_or_default();
    // the plan with this node's folders
    let mut plan = Plan::new(&wire.name);
    plan.image = wire.image.clone();
    plan.labels = wire.labels.clone();
    plan.labels.push((
        "fusion.from".into(),
        if from_name.is_empty() {
            crate::replicate::head(peer_id, 7)
        } else {
            from_name
        },
    ));
    plan.remove_after = wire.remove_after;
    plan.cpus = wire.cpus;
    plan.memory_mb = wire.memory_mb;
    plan.user = wire.user.clone();
    plan.env = wire.env.clone();
    plan.net = wire.net.clone();
    plan.workdir = wire.workdir.clone();
    plan.replace = wire.replace;
    let mut watched: Vec<(String, PathBuf, sb::sync::Manifest)> = Vec::new();
    for (i, m) in wire.mounts.iter().enumerate() {
        let host = if m.stays {
            let p = keep.join(safe(&m.guest));
            std::fs::create_dir_all(&p).map_err(|e| bad(e.to_string()))?;
            p
        } else {
            let fp = m.fp.clone().unwrap_or_default();
            let cached = cache_dir(home, &fp);
            if !hex_id(&fp, 32) || !cached.join(".fusion-ok").is_file() {
                return Err(bad(format!("the folder for {} didn't arrive", m.guest)));
            }
            touch(&cached);
            if m.write {
                let p = dir.join(format!("m{i}"));
                let (c, p2) = (cached.clone(), p.clone());
                blocking(move || copy_dir(&c, &p2).map_err(|e| bad(e.to_string()))).await?;
                let _ = std::fs::remove_file(p.join(".fusion-ok"));
                watched.push((format!("m{i}"), p.clone(), sb::sync::manifest(&p, &[], &[])));
                p
            } else {
                cached
            }
        };
        plan.mounts.push(Mount {
            host,
            guest: m.guest.clone(),
            write: m.write || m.stays,
            stays: m.stays,
            only: Vec::new(),
        });
    }
    if let Some(fp) = &wire.bridge {
        let cached = cache_dir(home, fp);
        if !hex_id(fp, 32) || !cached.join(".fusion-ok").is_file() {
            return Err(bad("the sandbox's bridge didn't arrive"));
        }
        let b = dir.join("bridge");
        let (c, b2) = (cached.clone(), b.clone());
        blocking(move || copy_dir(&c, &b2).map_err(|e| bad(e.to_string()))).await?;
        let _ = std::fs::remove_file(b.join(".fusion-ok"));
        std::fs::create_dir_all(b.join("rpc")).map_err(|e| bad(e.to_string()))?;
        watched.push((
            "bridge".into(),
            b.clone(),
            sb::sync::manifest(&b, &[], &["rpc"]),
        ));
        plan.bridge = Some(b);
    }
    let mut ports = Vec::new();
    for g in &wire.ports {
        let p = free_port()?;
        ports.push((*g, p));
        plan.ports.push(Publish { guest: *g, host: p });
    }
    let (tx, mut stop_rx) = tokio::sync::oneshot::channel();
    lock(started_for()).insert(wire.name.clone(), peer_id.to_string());
    lock(node_runs()).insert(
        run.clone(),
        NodeRun {
            peer: peer_id.to_string(),
            name: wire.name.clone(),
            ports: ports.iter().map(|(_, p)| *p).collect(),
            stop: Some(tx),
        },
    );
    if !ports.is_empty()
        && let Some(sess) = session.clone()
    {
        let list = Py::List(
            ports
                .iter()
                .map(|(g, p)| Py::List(vec![int(i64::from(*g)), int(i64::from(*p))]))
                .collect(),
        );
        let run2 = run.clone();
        tokio::spawn(async move {
            let _ = sess
                .request(
                    d(vec![
                        ("t", s("sandbox.ports")),
                        ("run", s(run2)),
                        ("ports", list),
                    ]),
                    60.0,
                )
                .await;
        });
    }
    let timeout = Duration::from_secs(wire.timeout_s.max(1));
    let rpc = plan.bridge.as_ref().map(|b| b.join("rpc"));
    let output = {
        let running = exec.run(&plan, &wire.script, timeout);
        tokio::pin!(running);
        loop {
            tokio::select! {
                o = &mut running => break o,
                _ = &mut stop_rx => break Err("stopped".to_string()),
                () = tokio::time::sleep(Duration::from_millis(50)) => {
                    if let (Some(rpc), Some(sess)) = (&rpc, &session) {
                        relay(rpc, sess, &run);
                    }
                }
            }
        }
    };
    let output = match output {
        Ok(o) => o,
        Err(e) => {
            lock(node_runs()).remove(&run);
            return Err(bad(e));
        }
    };
    // what changed in writable folders goes back
    let mut back = Vec::new();
    for (key, path, before) in watched {
        let skip: &[&str] = if key == "bridge" { &["rpc"] } else { &[] };
        let after = sb::sync::manifest(&path, &[], skip);
        let (written, deleted) = sb::sync::changes(&before, &after);
        let mut bytes = 0;
        if !written.is_empty() {
            let tar = dir.join(format!("back-{key}.tar"));
            let (p, tar2) = (path.clone(), tar.clone());
            blocking(move || {
                let f = std::fs::File::create(&tar2).map_err(|e| bad(e.to_string()))?;
                sb::sync::pack(&p, written.iter(), std::io::BufWriter::new(f))
                    .and_then(|mut w| w.flush().map_err(|e| e.to_string()))
                    .map_err(bad)
            })
            .await?;
            bytes = std::fs::metadata(&tar).map(|m| m.len()).unwrap_or(1).max(1);
        }
        back.push(Back {
            key,
            deleted,
            bytes,
        });
    }
    let done = Done { output, back };
    Ok(d(vec![(
        "result",
        s(serde_json::to_string(&done).map_err(|e| bad(e.to_string()))?),
    )]))
}

/// The VM's `fusion` requests in the bridge, sent to the machine that started it; each answer is written back.
fn relay(rpc: &Path, session: &Arc<Session>, run: &str) {
    let Ok(rd) = std::fs::read_dir(rpc) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "req") {
            continue;
        }
        let Some(id) = p.file_stem().and_then(|x| x.to_str()).map(str::to_string) else {
            continue;
        };
        let Ok(data) = std::fs::read(&p) else {
            continue;
        };
        let _ = std::fs::remove_file(&p);
        let (session, run, res) = (session.clone(), run.to_string(), p.with_extension("res"));
        tokio::spawn(async move {
            let got = session
                .request(
                    d(vec![
                        ("t", s("sandbox.rpc")),
                        ("run", s(&run)),
                        ("id", s(&id)),
                        ("data", b64(&data)),
                    ]),
                    330.0,
                )
                .await;
            let body = match got.as_ref().map(|r| unb64(r, "data")) {
                Ok(Ok(b)) => b,
                _ => b"1\nthe machine that started this sandbox didn't answer\n".to_vec(),
            };
            let tmp = res.with_extension("restmp");
            if std::fs::write(&tmp, body).is_ok() {
                let _ = std::fs::rename(&tmp, &res);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_and_mesh_addresses_are_used() {
        let p = d(vec![
            ("id", s("n1")),
            ("name", s("gpu")),
            (
                "addresses",
                Py::List(vec![
                    s("8.8.8.8:8790"),
                    s("10.0.20.11:8790"),
                    s("10.73.0.5"),
                ]),
            ),
        ]);
        let (ok, refused) = allowed(&p, sb::route::MESH);
        assert_eq!(
            ok.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(),
            vec!["10.73.0.5", "10.0.20.11:8790"]
        );
        assert!(ok[0].1.contains("mesh"));
        assert_eq!(refused.len(), 1);
        assert!(refused[0].contains("public"));
    }

    #[test]
    fn a_node_not_serving_others_only_shows_its_list() {
        assert!(manage_allowed(false, "overview"));
        for verb in [
            "logs", "stop", "start", "restart", "rm", "pull", "rmi", "prune",
        ] {
            assert!(!manage_allowed(false, verb), "{verb}");
            assert!(manage_allowed(true, verb), "{verb}");
        }
    }

    #[test]
    fn a_node_stops_by_name_only_what_was_started_for_it() {
        lock(started_for()).insert("fusion-job-1".into(), "peer-a".into());
        assert!(started_for_peer("fusion-job-1", "peer-a"));
        assert!(!started_for_peer("fusion-job-1", "peer-b"));
        // this machine's own sandboxes were never started for a node
        assert!(!started_for_peer("fusion-chat-owner", "peer-a"));
    }

    #[test]
    fn ids_and_names_are_checked() {
        assert!(hex_id(&new_id(), 16));
        assert!(!hex_id("../etc", 6));
        assert_eq!(safe("/work/out"), "_work_out");
        assert_eq!(safe(".."), "x");
    }
}
