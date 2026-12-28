//! Fusion's sandboxes (ADR-031, ADR-100): every microVM Fusion starts (the chat's shell, `exec.cli`, `agent.run`'s
//! shell, OpenRefine, Label Studio, speech training, `fusion sandbox check`) is one [`Plan`] run by an [`Exec`], and
//! *where* it runs is a [`Place`]: this machine, or one of the owner's nodes.
//!
//! - **Here**: microsandbox on this machine (builds with `--features sandbox`).
//! - **On a node**: the node's own Fusion runs the same plan in its own microVM. The plan's folders go there over
//!   the nodes' encrypted link (Noise, `fusion-nodes`), only to a node reached at a private address (a LAN or VPN
//!   address) or on the mesh, never over the public internet ([`route`]); what the VM writes into a writable folder
//!   comes back; a published port is reachable here at `127.0.0.1` through the same link. The nodes crate puts the
//!   remote side in with [`set_remote`].
//! - **Default**: what Settings › Sandboxes says (`<home>/sandboxes.json`, `place`; this machine unless changed).
//!
//! - **In a pool** (ADR-107, the serverless track): any machine of a pool of rented machines that Fusion starts when
//!   work waits and stops when it's idle (`fusion-scale`); the run goes to one that has room, as to a node.
//!
//! Fusion's own steps (whisper) go to a node or a pool too, outside any sandbox: [`native`] (ADR-134).
//!
//! A saved flow or setting carries a place as text: `""` (the default), `here`, `node:<node id>` or `pool:<pool id>`
//! ([`Place`]).

pub mod native;
pub mod route;
pub mod spread;
pub mod sync;

#[cfg(feature = "sandbox")]
mod microvm;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The image a sandbox runs in when its plan names none: Alpine (busybox sh and coreutils).
pub const IMAGE: &str = "alpine:3.22";

/// Where a sandbox runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Place {
    /// What Settings › Sandboxes says.
    #[default]
    Default,
    /// This machine.
    Here,
    /// One of the owner's nodes (its id, as in Nodes).
    Node(String),
    /// Any machine of a pool of rented machines (its id, as in `pools.json`; ADR-107).
    Pool(String),
}

impl Place {
    /// From the text a flow or a setting keeps: `""`/`default`, `here`/`this`, `node:<id>` (a bare id is a node).
    pub fn parse(text: &str) -> Place {
        let t = text.trim();
        match t {
            "" | "default" => Place::Default,
            "here" | "this" | "local" => Place::Here,
            _ if t.starts_with("pool:") => Place::Pool(t["pool:".len()..].trim().to_string()),
            _ => Place::Node(t.strip_prefix("node:").unwrap_or(t).trim().to_string()),
        }
    }

    /// The text kept for it.
    pub fn text(&self) -> String {
        match self {
            Place::Default => String::new(),
            Place::Here => "here".into(),
            Place::Node(id) => format!("node:{id}"),
            Place::Pool(id) => format!("pool:{id}"),
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Place::Node(_) | Place::Pool(_))
    }
}

impl Serialize for Place {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text())
    }
}

impl<'de> Deserialize<'de> for Place {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Place, D::Error> {
        let t = String::deserialize(d)?;
        Ok(Place::parse(&t))
    }
}

/// A host folder inside the sandbox.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mount {
    pub host: PathBuf,
    pub guest: String,
    pub write: bool,
    /// The folder lives where the VM runs instead of being sent along (a service's own data: OpenRefine's
    /// workspace, Label Studio's projects, a training venv). On a node it's `<node home>/sandbox-remote/keep/…`.
    pub stays: bool,
    /// Only these files of the folder are needed (names under it); empty: all of it. On a node, only they go.
    pub only: Vec<String>,
}

impl Mount {
    pub fn read(host: impl Into<PathBuf>, guest: impl Into<String>) -> Mount {
        Mount {
            host: host.into(),
            guest: guest.into(),
            ..Mount::default()
        }
    }

    pub fn write(host: impl Into<PathBuf>, guest: impl Into<String>) -> Mount {
        Mount {
            write: true,
            ..Mount::read(host, guest)
        }
    }

    /// Writable when `write`.
    pub fn new(host: impl Into<PathBuf>, guest: impl Into<String>, write: bool) -> Mount {
        Mount {
            write,
            ..Mount::read(host, guest)
        }
    }

    /// Lives where the VM runs (see [`Mount::stays`]); always writable.
    pub fn staying(host: impl Into<PathBuf>, guest: impl Into<String>) -> Mount {
        Mount {
            stays: true,
            ..Mount::write(host, guest)
        }
    }

    pub fn only(mut self, files: Vec<String>) -> Mount {
        self.only = files;
        self
    }
}

/// What the VM may reach.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "hosts")]
pub enum Net {
    /// Nothing.
    #[default]
    None,
    /// Nothing out, but its published ports answer.
    Ingress,
    /// HTTPS (port 443) to these domains and their subdomains only.
    Https(Vec<String>),
}

/// A VM port published on the machine it runs on, at 127.0.0.1 only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Publish {
    pub guest: u16,
    /// The port here (`127.0.0.1:<host>`); 0: any free one. On a node the node picks its own and this machine
    /// forwards `127.0.0.1:<host>` to it over the nodes' link.
    pub host: u16,
}

/// One sandbox: its name (the VM's), folders, image, size, network and ports.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub name: String,
    pub mounts: Vec<Mount>,
    /// The chat's bridge: a host folder seen at `/fusion`, where Fusion's own commands ask Fusion for things over
    /// files (`rpc/<id>.req` → `rpc/<id>.res`). On a node the requests come back here as they're made.
    pub bridge: Option<PathBuf>,
    /// The OCI image (None: Alpine); fetched on first use.
    pub image: Option<String>,
    /// Labels kept on the VM (`fusion.by`, `fusion.what`, `fusion.chat`, `fusion.run`, …), for the Sandboxes page.
    pub labels: Vec<(String, String)>,
    /// Remove the VM (its disk too) once the command ends: for one-off VMs such as `exec.cli`'s.
    pub remove_after: bool,
    /// CPUs (0: 1).
    pub cpus: u8,
    /// Memory in MiB (0: 512).
    pub memory_mb: u32,
    /// The user in the VM (None: the image's).
    pub user: Option<String>,
    pub env: Vec<(String, String)>,
    pub net: Net,
    pub ports: Vec<Publish>,
    /// The working folder (None: `/work` when a folder is mounted under it, else `/`).
    pub workdir: Option<String>,
    /// A fresh VM even when one of this name exists (its disk goes): services start clean each time.
    pub replace: bool,
}

impl Plan {
    pub fn new(name: impl Into<String>) -> Plan {
        Plan {
            name: name.into(),
            ..Plan::default()
        }
    }

    pub fn cpus(&self) -> u8 {
        self.cpus.max(1)
    }

    pub fn memory_mb(&self) -> u32 {
        if self.memory_mb == 0 {
            512
        } else {
            self.memory_mb
        }
    }

    pub fn workdir(&self) -> String {
        if let Some(w) = &self.workdir {
            return w.clone();
        }
        if self.mounts.iter().any(|m| m.guest.starts_with("/work/")) {
            "/work".into()
        } else {
            "/".into()
        }
    }

    pub fn label(&self, key: &str) -> Option<&str> {
        self.labels
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// What it is, for messages: its `fusion.what` label, else its name.
    pub fn what(&self) -> String {
        self.label("fusion.what")
            .map_or_else(|| self.name.clone(), str::to_string)
    }
}

/// What a command printed, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub type ExecFuture<'a> = Pin<Box<dyn Future<Output = Result<Output, String>> + Send + 'a>>;
pub type DoneFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// Where commands run: a microVM here, one on a node, or (tests only) this computer's own shell.
pub trait Exec: Send + Sync {
    /// Runs `script` (with `sh -c`) in the plan's VM, made or found by name; it's stopped when the command ends
    /// (removed too with [`Plan::remove_after`]). Dropping the future stops the command and the VM. An empty
    /// script runs the image's own program (a service) until the timeout or the drop.
    fn run<'a>(&'a self, plan: &'a Plan, script: &'a str, timeout: Duration) -> ExecFuture<'a>;
    /// Stops the VM of this name (a service's), if it runs.
    fn stop<'a>(&'a self, name: &'a str) -> DoneFuture<'a> {
        let _ = name;
        Box::pin(async { Ok(()) })
    }
    /// For people and the model: what the shell is and where.
    fn about(&self) -> String;
    /// Where it runs.
    fn place(&self) -> Place {
        Place::Here
    }
}

/// A machine a sandbox can run on, for pickers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// `here` or `node:<id>`.
    pub place: String,
    pub name: String,
    /// It can run sandboxes now (this build has them, the node answers and says it has them).
    pub ready: bool,
    /// Why not, or how it's reached (`over the mesh (10.73.0.5)`, `on the private network (10.0.20.11)`).
    pub note: String,
}

/// The other side of [`Place::Node`]: the nodes crate.
pub trait Remote: Send + Sync {
    /// The sandbox runner for one node (errors say plainly why it can't be used).
    fn exec(&self, node: &str) -> Result<Arc<dyn Exec>, String>;
    /// The nodes, and whether each can run sandboxes.
    fn machines(&self) -> Vec<Machine>;
    /// The node's Sandboxes page: `verb` as [`Manager::act`] takes it (blocking; call it off the async runtime or
    /// from any thread).
    fn manage(&self, node: &str, verb: &str, name: &str, tail: usize) -> Result<Value, String>;
    /// The nodes, and whether each can run this step of Fusion's own ([`native`]).
    fn step_machines(&self, kind: &str) -> Vec<native::StepMachine> {
        let _ = kind;
        Vec::new()
    }
    /// Runs a step's work on a node.
    fn run_step<'a>(&'a self, node: &'a str, task: &'a native::Task) -> native::TaskFuture<'a> {
        let _ = (node, task);
        Box::pin(async {
            Err(native::TaskError::cant(
                "steps can't run on other machines in this process",
            ))
        })
    }
    /// Hands a step's work over ([`native::hand`]).
    fn hand<'a>(
        &'a self,
        place: &'a Place,
        key: &'a str,
        item: i64,
        task: &'a native::Task,
    ) -> native::HandedFuture<'a> {
        let _ = (place, key, item, task);
        Box::pin(async { Ok(native::Handed::Old) })
    }
}

/// A machine of a pool, held for one run: the node it is. Dropping it gives the room back (and starts the pool's
/// idle clock when it was the last run there).
pub struct Lease {
    pub node: String,
    pub guard: Box<dyn Send + Sync>,
}

pub type LeaseFuture<'a> = Pin<Box<dyn Future<Output = Result<Lease, String>> + Send + 'a>>;

/// The other side of [`Place::Pool`]: the pools of rented machines (`fusion-scale`).
pub trait Pools: Send + Sync {
    /// A machine of the pool with room for one more run, started first when none has (it waits while one boots
    /// and joins). `what` says what the run is, for the pool's log.
    fn acquire<'a>(&'a self, pool: &'a str, what: &'a str) -> LeaseFuture<'a>;
    /// The same for one of Fusion's own steps (`kind`): of the owner's own machines, only one that runs that step
    /// on a GPU is tried before renting.
    fn acquire_step<'a>(&'a self, pool: &'a str, what: &'a str, kind: &'a str) -> LeaseFuture<'a> {
        let _ = kind;
        self.acquire(pool, what)
    }
    /// A machine that still has work handed to it before this Fusion restarted, held again: so it isn't stopped for
    /// having nothing to do. None: no pool has it.
    fn hold(&self, node: &str) -> Option<Lease> {
        let _ = node;
        None
    }
    /// The pools, for pickers (`pool:<id>`).
    fn machines(&self) -> Vec<Machine>;
    /// After a run on `node` failed: whether its machine was taken back by the provider (a spot machine
    /// interrupted), so the run may be tried again on another. The pools look at the provider first.
    fn lost<'a>(&'a self, node: &'a str) -> LostFuture<'a> {
        let _ = node;
        Box::pin(async { false })
    }
}

pub type LostFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// How many times a run on a pool is tried when its machine is taken back (spot) under it.
pub const POOL_TRIES: u32 = 3;

fn pools_cell() -> &'static RwLock<Option<Arc<dyn Pools>>> {
    static P: OnceLock<RwLock<Option<Arc<dyn Pools>>>> = OnceLock::new();
    P.get_or_init(|| RwLock::new(None))
}

/// The pools' side, put in when Fusion starts (only when the serverless track is turned on).
pub fn set_pools(p: Option<Arc<dyn Pools>>) {
    if let Ok(mut g) = pools_cell().write() {
        *g = p;
    }
}

pub fn pools() -> Option<Arc<dyn Pools>> {
    pools_cell().read().ok().and_then(|g| g.clone())
}

/// Runs a plan on a machine of a pool: takes one ([`Pools::acquire`]), runs there as on a node, gives it back.
pub struct PoolExec {
    pub pool: String,
}

/// Which node a pool's service VM (by name) went to, so a stop reaches it.
fn pool_runs() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static R: OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        OnceLock::new();
    R.get_or_init(Default::default)
}

impl Exec for PoolExec {
    fn run<'a>(&'a self, plan: &'a Plan, script: &'a str, timeout: Duration) -> ExecFuture<'a> {
        Box::pin(async move {
            let pools = pools().ok_or_else(|| {
                format!(
                    "the pool {} can't be used: rented machines are off in this Fusion (Settings › Sandboxes › \
                     Rented machines)",
                    self.pool
                )
            })?;
            let remote = remote().ok_or("sandboxes on nodes aren't available in this process")?;
            let mut tries = 0;
            loop {
                tries += 1;
                let lease = pools.acquire(&self.pool, &plan.what()).await?;
                let exec = remote.exec(&lease.node)?;
                if let Ok(mut m) = pool_runs().lock() {
                    m.insert(plan.name.clone(), lease.node.clone());
                }
                let out = exec.run(plan, script, timeout).await;
                if let Ok(mut m) = pool_runs().lock() {
                    m.remove(&plan.name);
                }
                let node = lease.node.clone();
                drop(lease);
                match out {
                    // the machine was taken back under the run (spot): once more on another
                    Err(e) if tries < POOL_TRIES && pools.lost(&node).await => {
                        eprintln!(
                            "sandbox {}: the pool {}'s machine was taken back by its provider ({e}); trying again \
                             on another ({} of {POOL_TRIES})",
                            plan.name,
                            self.pool,
                            tries + 1
                        );
                    }
                    Err(e) if pools.lost(&node).await => {
                        break Err(format!(
                            "{e} (the pool {}'s machine was taken back by its provider {tries} times; use a pool \
                             without spot for this)",
                            self.pool
                        ));
                    }
                    other => break other,
                }
            }
        })
    }

    fn stop<'a>(&'a self, name: &'a str) -> DoneFuture<'a> {
        Box::pin(async move {
            let node = pool_runs().lock().ok().and_then(|m| m.get(name).cloned());
            match (node, remote()) {
                (Some(node), Some(r)) => r.exec(&node)?.stop(name).await,
                _ => Ok(()),
            }
        })
    }

    fn about(&self) -> String {
        format!("a sandbox on a rented machine of the pool {}", self.pool)
    }

    fn place(&self) -> Place {
        Place::Pool(self.pool.clone())
    }
}

/// This machine's Sandboxes page (the app puts it in): `overview`, `logs`, `stop`, `start`, `restart`, `rm`,
/// `images`, `df`, `prune`; so a node can show and manage its VMs for the machine that asks.
pub trait Manager: Send + Sync {
    fn act(&self, verb: &str, name: &str, tail: usize) -> Result<Value, String>;
}

fn manager_cell() -> &'static RwLock<Option<Arc<dyn Manager>>> {
    static M: OnceLock<RwLock<Option<Arc<dyn Manager>>>> = OnceLock::new();
    M.get_or_init(|| RwLock::new(None))
}

pub fn set_manager(m: Option<Arc<dyn Manager>>) {
    if let Ok(mut g) = manager_cell().write() {
        *g = m;
    }
}

pub fn manager() -> Option<Arc<dyn Manager>> {
    manager_cell().read().ok().and_then(|g| g.clone())
}

fn remote_cell() -> &'static RwLock<Option<Arc<dyn Remote>>> {
    static R: OnceLock<RwLock<Option<Arc<dyn Remote>>>> = OnceLock::new();
    R.get_or_init(|| RwLock::new(None))
}

fn home_cell() -> &'static RwLock<Option<PathBuf>> {
    static H: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
    H.get_or_init(|| RwLock::new(None))
}

/// The nodes' side, put in when Fusion starts.
pub fn set_remote(r: Option<Arc<dyn Remote>>) {
    if let Ok(mut g) = remote_cell().write() {
        *g = r;
    }
}

pub fn remote() -> Option<Arc<dyn Remote>> {
    remote_cell().read().ok().and_then(|g| g.clone())
}

/// Fusion's home, where the default place is kept (`sandboxes.json`).
pub fn set_home(home: &Path) {
    if let Ok(mut g) = home_cell().write() {
        *g = Some(home.to_path_buf());
    }
}

pub fn home() -> Option<PathBuf> {
    home_cell().read().ok().and_then(|g| g.clone())
}

/// The settings file (shared with the Sandboxes page's clean-up setting).
pub fn settings_path(home: &Path) -> PathBuf {
    home.join("sandboxes.json")
}

/// Settings › Sandboxes › Run sandboxes on: where [`Place::Default`] runs.
pub fn default_place(home: &Path) -> Place {
    std::fs::read_to_string(settings_path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("place").and_then(Value::as_str).map(Place::parse))
        .filter(|p| *p != Place::Default)
        .unwrap_or(Place::Here)
}

/// Saves the default place, keeping the file's other settings.
pub fn set_default_place(home: &Path, place: &Place) -> Result<(), String> {
    let p = settings_path(home);
    let mut v = std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let text = match place {
        Place::Default | Place::Here => "here".to_string(),
        other => other.text(),
    };
    v["place"] = Value::String(text);
    let body = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    std::fs::write(&p, body).map_err(|e| format!("{}: {e}", p.display()))
}

/// Where a place really is: [`Place::Default`] becomes the setting's (this machine when no home is known).
pub fn resolve(place: &Place) -> Place {
    match place {
        Place::Default => home().map_or(Place::Here, |h| default_place(&h)),
        other => other.clone(),
    }
}

/// The microVM on this machine, when this build has it (`--features sandbox`).
pub fn local() -> Option<Arc<dyn Exec>> {
    #[cfg(feature = "sandbox")]
    {
        static VM: OnceLock<Arc<microvm::MicroVm>> = OnceLock::new();
        let vm = VM
            .get_or_init(|| Arc::new(microvm::MicroVm::default()))
            .clone();
        Some(vm)
    }
    #[cfg(not(feature = "sandbox"))]
    {
        None
    }
}

/// Whether any sandbox can run: here, or on a node.
pub fn any() -> bool {
    local().is_some() || remote().is_some()
}

/// The runner for a place (the default resolved first). Errors say plainly what's missing.
pub fn exec_for(place: &Place) -> Result<Arc<dyn Exec>, String> {
    match resolve(place) {
        Place::Node(id) => match remote() {
            Some(r) => r.exec(&id),
            None => Err("sandboxes on nodes aren't available in this process".into()),
        },
        Place::Pool(id) => Ok(Arc::new(PoolExec { pool: id })),
        _ => local().ok_or_else(|| {
            "this machine's Fusion was built without the sandbox (build it with --features sandbox); a node's \
             sandbox can run it instead: pick one under Settings › Sandboxes"
                .to_string()
        }),
    }
}

/// The machines a sandbox can run on: this one first, then the nodes.
pub fn machines() -> Vec<Machine> {
    let mut out = vec![Machine {
        place: "here".into(),
        name: "This machine".into(),
        ready: local().is_some(),
        note: if local().is_some() {
            String::new()
        } else {
            "this build has no sandbox".into()
        },
    }];
    if let Some(r) = remote() {
        out.extend(r.machines());
    }
    if let Some(p) = pools() {
        out.extend(p.machines());
    }
    out
}

/// This machine's own shell, for tests only: the plan's folders are not isolated.
pub struct HostShell;

impl Exec for HostShell {
    fn run<'a>(&'a self, plan: &'a Plan, script: &'a str, timeout: Duration) -> ExecFuture<'a> {
        Box::pin(async move {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.arg("-c").arg(script).kill_on_drop(true);
            if let Some(b) = &plan.bridge {
                cmd.env("FUSION_BRIDGE", b);
            }
            for (k, v) in &plan.env {
                cmd.env(k, v);
            }
            if let Some(w) = plan
                .mounts
                .first()
                .map(|m| m.host.clone())
                .or_else(|| plan.bridge.clone())
            {
                cmd.env("FUSION_WORK", w);
            }
            let out = tokio::time::timeout(timeout, cmd.output())
                .await
                .map_err(|_| format!("the command ran over {} s", timeout.as_secs()))?
                .map_err(|e| e.to_string())?;
            Ok(Output {
                code: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).into(),
                stderr: String::from_utf8_lossy(&out.stderr).into(),
            })
        })
    }

    fn about(&self) -> String {
        "this computer's shell (tests)".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_read_and_write_as_text() {
        assert_eq!(Place::parse(""), Place::Default);
        assert_eq!(Place::parse("here"), Place::Here);
        assert_eq!(Place::parse("node:abc"), Place::Node("abc".into()));
        assert_eq!(Place::parse("abc"), Place::Node("abc".into()));
        assert_eq!(Place::parse("pool:gpu"), Place::Pool("gpu".into()));
        assert!(Place::Pool("gpu".into()).is_remote());
        for p in [
            Place::Default,
            Place::Here,
            Place::Node("x1".into()),
            Place::Pool("gpu".into()),
        ] {
            assert_eq!(Place::parse(&p.text()), p);
            let j = serde_json::to_string(&p).unwrap_or_default();
            assert_eq!(serde_json::from_str::<Place>(&j).ok(), Some(p));
        }
    }

    #[test]
    fn the_default_place_is_kept_beside_other_settings() {
        let dir = std::env::temp_dir().join(format!("fsb-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(settings_path(&dir), r#"{"keep_days": 5}"#);
        assert_eq!(default_place(&dir), Place::Here);
        assert!(set_default_place(&dir, &Place::Node("n1".into())).is_ok());
        assert_eq!(default_place(&dir), Place::Node("n1".into()));
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(settings_path(&dir)).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(v["keep_days"], 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plans_have_sane_defaults() {
        let mut p = Plan::new("x");
        assert_eq!((p.cpus(), p.memory_mb(), p.workdir()), (1, 512, "/".into()));
        p.mounts.push(Mount::read("/a", "/work/a"));
        assert_eq!(p.workdir(), "/work");
        p.labels.push(("fusion.what".into(), "a test".into()));
        assert_eq!(p.what(), "a test");
    }
}
