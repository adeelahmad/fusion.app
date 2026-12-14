//! The one keeper of this process, and what the app gives it: how to call a plugin and the AI spend ledger.
//!
//! The app sets the hooks when it starts ([`set_hooks`]); the server gives the nodes side ([`set_starter`]) and
//! starts the keeper when there's a pool ([`start_if_pools`]); saving the first pool starts it too.

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use crate::cloud::{Call, Plugin};
use crate::join::Joiner;
use crate::pool;
use crate::scaler::{Grants, Scaler, Spend, wall_clock};

struct Running {
    scaler: Arc<Scaler>,
    rt: tokio::runtime::Handle,
}

type Starter = Arc<dyn Fn() -> Option<Arc<dyn Joiner>> + Send + Sync>;
type Hooks = (Call, Option<Spend>);
type Start = (Starter, tokio::runtime::Handle, std::path::PathBuf);

fn hooks() -> &'static RwLock<Option<Hooks>> {
    static H: OnceLock<RwLock<Option<Hooks>>> = OnceLock::new();
    H.get_or_init(|| RwLock::new(None))
}

fn grants_cell() -> &'static RwLock<Option<Grants>> {
    static G: OnceLock<RwLock<Option<Grants>>> = OnceLock::new();
    G.get_or_init(|| RwLock::new(None))
}

/// How the owner approves a pool's starts (the app's Approvals page and Telegram; later the cost layer).
pub fn set_grants(g: Grants) {
    if let Ok(mut w) = grants_cell().write() {
        *w = Some(g.clone());
    }
    if let Some(s) = running() {
        s.set_grants(Some(g));
    }
}

fn running_cell() -> &'static RwLock<Option<Running>> {
    static R: OnceLock<RwLock<Option<Running>>> = OnceLock::new();
    R.get_or_init(|| RwLock::new(None))
}

fn starter_cell() -> &'static RwLock<Option<Start>> {
    static S: OnceLock<RwLock<Option<Start>>> = OnceLock::new();
    S.get_or_init(|| RwLock::new(None))
}

/// How this program calls its plugins, and checks and writes costs (the app).
pub fn set_hooks(call: Call, spend: Option<Spend>) {
    if let Ok(mut g) = hooks().write() {
        *g = Some((call, spend));
    }
}

/// How to make the nodes side, on the server's runtime, for `home` (the server).
pub fn set_starter(
    home: &Path,
    rt: tokio::runtime::Handle,
    make: impl Fn() -> Option<Arc<dyn Joiner>> + Send + Sync + 'static,
) {
    if let Ok(mut g) = starter_cell().write() {
        *g = Some((Arc::new(make), rt, home.to_path_buf()));
    }
}

/// The keeper, when it runs.
pub fn running() -> Option<Arc<Scaler>> {
    running_cell()
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|r| r.scaler.clone()))
}

/// Starts the keeper when there's a pool, or a machine left from before (else nothing runs: the track is off).
pub fn start_if_pools() -> Option<Arc<Scaler>> {
    if let Some(s) = running() {
        return Some(s);
    }
    let (make, rt, home) = starter_cell().read().ok()?.clone()?;
    let any = !pool::load_pools(&home).unwrap_or_default().is_empty()
        || !pool::load_state(&home).machines.is_empty();
    if !any {
        return None;
    }
    let (call, spend) = hooks().read().ok()?.clone()?;
    let joiner = make()?;
    let scaler = Scaler::new(
        &home,
        Arc::new(Plugin { call }),
        joiner,
        spend,
        wall_clock(),
    );
    scaler.set_grants(grants_cell().read().ok().and_then(|g| g.clone()));
    let mut g = running_cell().write().ok()?;
    if let Some(r) = g.as_ref() {
        return Some(r.scaler.clone());
    }
    fusion_sandbox::set_pools(Some(scaler.clone()));
    rt.spawn(scaler.clone().run());
    *g = Some(Running {
        scaler: scaler.clone(),
        rt,
    });
    Some(scaler)
}

/// Runs `f` on the keeper's runtime from any thread (an API handler's), and waits.
pub fn wait<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> Option<T> {
    let rt = running_cell().read().ok()?.as_ref()?.rt.clone();
    std::thread::scope(|sc| sc.spawn(move || rt.block_on(f)).join().ok())
}
