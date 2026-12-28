//! The pools' keeper: every half minute (and whenever a run asks for a machine or gives one back) it compares
//! what each pool has with what the provider says, lets new machines join, and does what [`decide`] says, inside
//! the owner's AI budgets. It is also the sandboxes' [`fusion_sandbox::Pools`]: a run asking for `pool:<id>`
//! waits here for room on a joined machine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use fusion_sandbox::{Lease, LeaseFuture, Pools};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::cloud::Cloud;
use crate::cloud::Seen;
use crate::join::Joiner;
use crate::plan::{Action, decide};
use crate::pool::{self, Asked, Grant, Machine, Phase, Pool, State};

/// How Fusion checks and writes what rented machines cost (the app sets it from the cost layer, ADR-112):
/// `check(pool, usd)` before a start, with the most the machine may cost (its price for the pool's hour limit);
/// then either `meter` (started with the machine, ticked every round, which can say stop, and stopped when it's
/// gone, writing its cost by the hour) or, without one, `record(pool, what, usd)` once it stopped.
#[derive(Clone)]
pub struct Spend {
    pub check: SpendCheck,
    pub record: SpendRecord,
    pub meter: Option<Meters>,
}

/// `(pool, usd)`: Ok, or why it doesn't fit.
pub type SpendCheck = Arc<dyn Fn(&str, f64) -> Result<(), String> + Send + Sync>;
/// `(pool, what, usd)`.
pub type SpendRecord = Arc<dyn Fn(&str, &str, f64) + Send + Sync>;

/// A machine's meter: `start(pool, machine)` gives its id; `tick(id)` says why it must stop (a grant's cap or a
/// budget reached), if it must; `stop(id)` writes the last part and gives what it cost in all.
#[derive(Clone)]
pub struct Meters {
    pub start: MeterStart,
    pub tick: Arc<dyn Fn(i64) -> Option<String> + Send + Sync>,
    pub stop: Arc<dyn Fn(i64) -> f64 + Send + Sync>,
}

/// `(pool, machine)`: the meter's id.
pub type MeterStart = Arc<dyn Fn(&Pool, &Machine) -> i64 + Send + Sync>;

/// How the owner is asked to approve a start (the app sets it from the cost layer's grants, Settings › Costs): `ask(pool, text, usd)` makes a request and gives its id; `answer(id)` is None while
/// nobody has answered, then whether it was approved.
#[derive(Clone)]
pub struct Grants {
    pub ask: GrantAsk,
    pub answer: GrantAnswer,
}

/// `(pool, what to approve in words, the most it may cost)`: the request's id, or why it couldn't be made.
pub type GrantAsk = Arc<dyn Fn(&Pool, &str, f64) -> Result<String, String> + Send + Sync>;
/// `(id)`: None while it waits; `Some(true)` approved.
pub type GrantAnswer = Arc<dyn Fn(&str) -> Option<bool> + Send + Sync>;

/// Why a machine didn't start this round.
enum NoStart {
    /// Waiting for the owner's approval: not a failure.
    Waiting,
    Failed(String),
}

impl From<String> for NoStart {
    fn from(s: String) -> NoStart {
        NoStart::Failed(s)
    }
}

pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub fn wall_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    })
}

#[derive(Default)]
struct Inner {
    state: State,
    /// Runs waiting for room, by pool.
    waiting: HashMap<String, u32>,
    /// Nodes whose machines the provider took back (spot), so a run that failed there is tried again.
    lost: std::collections::HashSet<String>,
    /// Runs of the pools on each of the owner's own machines (node id), held now.
    own: HashMap<String, u32>,
}

/// The owner's own machines (node ids) that can do the work now, for [`Pool::own_first`]: a sandbox (None), or one
/// of Fusion's own steps by its kind (ADR-134). The app's comes from the nodes ([`fusion_sandbox::remote`]), which
/// leave rented machines out.
pub type OwnMachines = Arc<dyn Fn(Option<&str>) -> Vec<String> + Send + Sync>;

/// The nodes that answer and run sandboxes, or run the step on a GPU, rented ones aside.
pub fn own_nodes(step: Option<&str>) -> Vec<String> {
    let Some(r) = fusion_sandbox::remote() else {
        return Vec::new();
    };
    let list = match step {
        None => r.machines(),
        // a pool is picked for its GPUs: an own machine that would use its processor doesn't stand in for one
        Some(kind) => r
            .step_machines(kind)
            .into_iter()
            .filter(|m| m.gpu)
            .map(|m| m.machine)
            .collect(),
    };
    list.into_iter()
        .filter(|m| m.ready)
        .filter_map(|m| m.place.strip_prefix("node:").map(str::to_string))
        .collect()
}

pub struct Scaler {
    home: PathBuf,
    cloud: Arc<dyn Cloud>,
    joiner: Arc<dyn Joiner>,
    spend: Option<Spend>,
    grants: std::sync::RwLock<Option<Grants>>,
    now: Clock,
    inner: Mutex<Inner>,
    /// Something changed (a machine joined, a start failed): waiting runs look again.
    changed: Notify,
    /// Work for the keeper (a run waits, a run ended).
    poke: Notify,
    /// One tick at a time.
    ticking: tokio::sync::Mutex<()>,
    me: Weak<Scaler>,
    own_machines: std::sync::RwLock<OwnMachines>,
}

/// How many steps' work a machine gets ahead of its turn when the pool can't grow.
pub const AHEAD: u32 = 50;

/// How often the keeper looks when nothing pokes it.
pub const EVERY: Duration = Duration::from_secs(30);

impl Scaler {
    pub fn new(
        home: &Path,
        cloud: Arc<dyn Cloud>,
        joiner: Arc<dyn Joiner>,
        spend: Option<Spend>,
        now: Clock,
    ) -> Arc<Scaler> {
        let mut state = pool::load_state(home);
        // a machine may still have work handed to it before the restart (ADR-156): its idle clock starts again
        let t = now();
        for m in &mut state.machines {
            m.last_busy = m.last_busy.max(t);
        }
        Arc::new_cyclic(|me| Scaler {
            home: home.to_path_buf(),
            cloud,
            joiner,
            spend,
            grants: std::sync::RwLock::new(None),
            now,
            inner: Mutex::new(Inner {
                state,
                waiting: HashMap::new(),
                lost: Default::default(),
                own: HashMap::new(),
            }),
            changed: Notify::new(),
            poke: Notify::new(),
            ticking: tokio::sync::Mutex::new(()),
            me: me.clone(),
            own_machines: std::sync::RwLock::new(Arc::new(own_nodes)),
        })
    }

    /// Where the owner's own machines come from (tests put in their own; the app keeps [`own_nodes`]).
    pub fn set_own_machines(&self, f: OwnMachines) {
        if let Ok(mut w) = self.own_machines.write() {
            *w = f;
        }
    }

    /// One of the owner's own machines with room for a run of the pool, held; None when none has.
    fn take_own(&self, p: &Pool, what: &str, step: Option<&str>) -> Option<String> {
        if !p.own_first {
            return None;
        }
        let list = self.own_machines.read().ok().map(|f| f.clone())?;
        let nodes = list(step);
        let now = self.now();
        let mut g = self.lock();
        let rented: std::collections::HashSet<&str> =
            g.state.machines.iter().map(|m| m.node.as_str()).collect();
        let slots = p.own_slots.max(1);
        let node = nodes
            .iter()
            .filter(|n| !rented.contains(n.as_str()))
            .filter(|n| g.own.get(n.as_str()).copied().unwrap_or(0) < slots)
            .min_by_key(|n| g.own.get(n.as_str()).copied().unwrap_or(0))?
            .clone();
        *g.own.entry(node.clone()).or_insert(0) += 1;
        g.state.note(
            now,
            &p.id,
            "",
            format!("{what} runs on your own machine {node}, so nothing is rented for it"),
        );
        Some(node)
    }

    fn give_back_own(&self, node: &str) {
        let mut g = self.lock();
        if let Some(n) = g.own.get_mut(node) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.own.remove(node);
            }
        }
        drop(g);
        self.changed.notify_waiters();
    }

    /// How the owner approves starts (without it, a pool that asks can't start anything).
    pub fn set_grants(&self, g: Option<Grants>) {
        if let Ok(mut w) = self.grants.write() {
            *w = g;
        }
    }

    fn grants(&self) -> Option<Grants> {
        self.grants.read().ok().and_then(|g| g.clone())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> f64 {
        (self.now)()
    }

    fn save(&self, st: &State) {
        if let Err(e) = pool::save_state(&self.home, st) {
            eprintln!("pools: the state couldn't be saved: {e}");
        }
    }

    fn note(&self, pool: &str, machine: &str, what: impl Into<String>) {
        let now = self.now();
        let mut g = self.lock();
        g.state.note(now, pool, machine, what);
        let st = g.state.clone();
        drop(g);
        self.save(&st);
    }

    pub fn pools(&self) -> Vec<Pool> {
        pool::load_pools(&self.home).unwrap_or_default()
    }

    /// A pool by id; one that was removed from the settings but still has machines is kept as turned off, so
    /// they stop.
    fn pools_with_machines(&self) -> Vec<Pool> {
        let mut pools = self.pools();
        let known: Vec<String> = self
            .lock()
            .state
            .machines
            .iter()
            .map(|m| m.pool.clone())
            .collect();
        for id in known {
            if !pools.iter().any(|p| p.id == id) {
                pools.push(Pool {
                    id,
                    enabled: false,
                    ..Pool::default()
                });
            }
        }
        pools
    }

    /// Runs the keeper until the process ends.
    pub async fn run(self: Arc<Self>) {
        loop {
            self.tick().await;
            let _ = tokio::time::timeout(EVERY, self.poke.notified()).await;
        }
    }

    /// One look at every pool.
    pub async fn tick(&self) {
        let _one = self.ticking.lock().await;
        for p in self.pools_with_machines() {
            self.reconcile(&p).await;
            self.join(&p).await;
            for (id, why) in self.metered(&p) {
                self.stop(&p, &id, &why).await;
            }
            let actions = {
                let g = self.lock();
                let mine: Vec<Machine> = g
                    .state
                    .machines
                    .iter()
                    .filter(|m| m.pool == p.id)
                    .cloned()
                    .collect();
                let waiting = g.waiting.get(&p.id).copied().unwrap_or(0);
                decide(&p, &mine, waiting, self.now())
            };
            for a in actions {
                match a {
                    Action::Stop { id, why } => self.stop(&p, &id, &why).await,
                    Action::Launch => {
                        if let Err(no) = self.launch(&p).await {
                            let NoStart::Failed(why) = no else {
                                // waiting for the owner: nothing more starts this round
                                break;
                            };
                            let now = self.now();
                            let mut g = self.lock();
                            g.state.failed(now, &p.id, &why);
                            g.state.note(
                                now,
                                &p.id,
                                "",
                                format!("couldn't start a machine: {why}"),
                            );
                            let st = g.state.clone();
                            drop(g);
                            self.save(&st);
                            // one failed start is enough this round
                            break;
                        }
                    }
                }
            }
            // stops asked for before that didn't go through are tried again
            let stuck: Vec<(String, String)> = self
                .lock()
                .state
                .machines
                .iter()
                .filter(|m| m.pool == p.id && m.phase == Phase::Stopping)
                .map(|m| (m.id.clone(), m.why.clone()))
                .collect();
            for (id, why) in stuck {
                self.stop(&p, &id, &why).await;
            }
        }
        self.changed.notify_waiters();
    }

    /// What the provider says against what this machine thinks: gone ones forgotten (and their cost written),
    /// unknown ones of the pool stopped, addresses noted.
    async fn reconcile(&self, p: &Pool) {
        let seen = match self.cloud.list(p).await {
            Ok(s) => s,
            Err(e) => {
                self.note(&p.id, "", format!("couldn't list the machines: {e}"));
                return;
            }
        };
        let now = self.now();
        let mut gone: Vec<(Machine, bool)> = Vec::new();
        let mut new_address: Vec<(String, String)> = Vec::new();
        let mut strays: Vec<String> = Vec::new();
        {
            let mut g = self.lock();
            let ids: Vec<String> = g
                .state
                .machines
                .iter()
                .filter(|m| m.pool == p.id)
                .map(|m| m.id.clone())
                .collect();
            for id in ids {
                let s = seen.iter().find(|s| s.id == id);
                // a machine just started may not be listed yet: give it two minutes
                let young = g
                    .state
                    .machines
                    .iter()
                    .find(|m| m.id == id)
                    .is_some_and(|m| now - m.launched < 120.0);
                match s {
                    Some(s) if !s.gone() => {
                        if let Some(m) = g.state.machines.iter_mut().find(|m| m.id == id)
                            && !s.address.is_empty()
                            && s.address != m.address
                        {
                            m.address = s.address.clone();
                            new_address.push((m.node.clone(), s.address.clone()));
                        }
                    }
                    None if young => {}
                    _ => {
                        let interrupted = s.is_some_and(Seen::interrupted);
                        if let Some(i) = g.state.machines.iter().position(|m| m.id == id) {
                            let m = g.state.machines.remove(i);
                            if interrupted {
                                g.lost.insert(m.node.clone());
                                g.state.interrupted += 1;
                            }
                            gone.push((m, interrupted));
                        }
                    }
                }
            }
            for s in &seen {
                if !s.gone() && !g.state.machines.iter().any(|m| m.id == s.id) {
                    strays.push(s.id.clone());
                }
            }
        }
        for (node, address) in new_address {
            self.joiner.seen(&node, &address).await;
        }
        for (m, interrupted) in gone {
            let why = if interrupted {
                "the provider took the spot machine back; a run on it is tried again on another"
            } else {
                "the provider says it's gone"
            };
            self.ended(p, &m, why).await;
        }
        for id in strays {
            self.note(
                &p.id,
                &id,
                "stopping a machine of this pool that Fusion doesn't know (left from before a restart)",
            );
            if let Err(e) = self.cloud.terminate(p, &id).await {
                self.note(&p.id, &id, format!("couldn't stop it: {e}"));
            }
        }
        let st = self.lock().state.clone();
        self.save(&st);
    }

    /// Starting machines that have joined become ready.
    async fn join(&self, p: &Pool) {
        let starting: Vec<(String, String)> = self
            .lock()
            .state
            .machines
            .iter()
            .filter(|m| m.pool == p.id && m.phase == Phase::Starting)
            .map(|m| (m.id.clone(), m.node.clone()))
            .collect();
        for (id, node) in starting {
            if self.joiner.ready(&node).await {
                let now = self.now();
                let mut g = self.lock();
                if let Some(m) = g.state.machines.iter_mut().find(|m| m.id == id) {
                    m.phase = Phase::Ready;
                    m.last_busy = now;
                    let took = (now - m.launched).max(0.0) / 60.0;
                    let name = m.name.clone();
                    g.state.note(
                        now,
                        &p.id,
                        &id,
                        format!("{name} joined after {took:.1} minutes"),
                    );
                }
                let st = g.state.clone();
                drop(g);
                self.save(&st);
                self.changed.notify_waiters();
            }
        }
    }

    async fn launch(&self, p: &Pool) -> Result<(), NoStart> {
        let q = self.cloud.quote(p).await?;
        let most = q.usd_per_hour * p.max_hours;
        if let Some(s) = &self.spend {
            (s.check)(&p.id, most).map_err(|e| {
                format!(
                    "a machine may cost up to ${most:.2} ({} hours at ${:.2} an hour) and that doesn't fit the AI \
                     budgets: {e}",
                    p.max_hours, q.usd_per_hour
                )
            })?;
        }
        self.granted(p, &q, most)?;
        let name = {
            let mut g = self.lock();
            g.state.started += 1;
            format!("fusion-{}-{}", p.id, g.state.started)
        };
        let ticket = self.joiner.prepare(p, &name).await?;
        let id = match self.cloud.launch(p, &name, &ticket.user_data).await {
            Ok(id) => id,
            Err(e) => {
                self.joiner.forget(&ticket.node).await;
                return Err(e.into());
            }
        };
        let now = self.now();
        let mut g = self.lock();
        g.state.machines.push(Machine {
            id: id.clone(),
            pool: p.id.clone(),
            node: ticket.node,
            name: name.clone(),
            phase: Phase::Starting,
            launched: now,
            last_busy: now,
            address: String::new(),
            usd_per_hour: q.usd_per_hour,
            estimated: q.estimated,
            why: String::new(),
            spot: p.spot,
            meter: 0,
            active: 0,
        });
        if let Some(meters) = self.spend.as_ref().and_then(|s| s.meter.as_ref())
            && let Some(m) = g.state.machines.last_mut()
        {
            m.meter = (meters.start)(p, m);
        }
        g.state.note(
            now,
            &p.id,
            &id,
            format!(
                "started {name} ({}{}, ${:.2} an hour{})",
                if p.spot { "spot, " } else { "" },
                if q.what.is_empty() {
                    "a machine"
                } else {
                    &q.what
                },
                q.usd_per_hour,
                if q.estimated { ", list price" } else { "" }
            ),
        );
        let st = g.state.clone();
        drop(g);
        self.save(&st);
        Ok(())
    }

    /// Whether the owner lets this start happen: a standing grant still in force, or an approval they gave for
    /// it (asked for here the first time, then waited for; one start per approval).
    fn granted(&self, p: &Pool, q: &crate::cloud::Quote, most: f64) -> Result<(), NoStart> {
        let now = self.now();
        match p.grant {
            Grant::Standing if p.grant_until > 0.0 && now > p.grant_until => {
                Err(NoStart::Failed(
                    "your standing grant for this pool has ended: renew it, or set the pool to ask you each time \
                     (Settings › Sandboxes › Rented machines)"
                        .into(),
                ))
            }
            Grant::Standing => Ok(()),
            Grant::Ask => {
                let grants = self.grants().ok_or_else(|| {
                    NoStart::Failed(
                        "this pool asks you before each start, but nothing here can ask you (the cost layer isn't \
                         running)"
                            .to_string(),
                    )
                })?;
                let asked = self
                    .lock()
                    .state
                    .asks
                    .iter()
                    .find(|a| a.pool == p.id)
                    .cloned();
                let Some(asked) = asked else {
                    let what = format!(
                        "Start a {}machine for the pool {}? {} at ${:.2} an hour, stopped when idle or after {} \
                         hours: at most ${most:.2}.",
                        if p.spot { "spot " } else { "" },
                        p.label(),
                        if q.what.is_empty() { "A machine" } else { &q.what },
                        q.usd_per_hour,
                        p.max_hours
                    );
                    let id = (grants.ask)(p, &what, most).map_err(NoStart::Failed)?;
                    let mut g = self.lock();
                    g.state.asks.push(Asked {
                        pool: p.id.clone(),
                        id: id.clone(),
                        at: now,
                        usd: most,
                    });
                    g.state.note(
                        now,
                        &p.id,
                        "",
                        format!("asked you to approve starting a machine (at most ${most:.2}; approval {id})"),
                    );
                    let st = g.state.clone();
                    drop(g);
                    self.save(&st);
                    return Err(NoStart::Waiting);
                };
                let answer = (grants.answer)(&asked.id);
                if answer.is_some() {
                    let mut g = self.lock();
                    g.state.asks.retain(|a| a.pool != p.id);
                    let st = g.state.clone();
                    drop(g);
                    self.save(&st);
                }
                match answer {
                    None => Err(NoStart::Waiting),
                    Some(true) => Ok(()),
                    Some(false) => Err(NoStart::Failed(format!(
                        "you declined starting a machine (approval {})",
                        asked.id
                    ))),
                }
            }
        }
    }

    /// Ticks the meters of the pool's running machines: the ones the cost layer says must stop (a grant's cap or a
    /// budget reached), with why.
    fn metered(&self, p: &Pool) -> Vec<(String, String)> {
        let Some(meters) = self.spend.as_ref().and_then(|s| s.meter.clone()) else {
            return Vec::new();
        };
        let ids: Vec<(String, i64)> = self
            .lock()
            .state
            .machines
            .iter()
            .filter(|m| m.pool == p.id && m.meter > 0 && m.phase != Phase::Stopping)
            .map(|m| (m.id.clone(), m.meter))
            .collect();
        ids.into_iter()
            .filter_map(|(id, meter)| (meters.tick)(meter).map(|why| (id, why)))
            .collect()
    }

    async fn stop(&self, p: &Pool, id: &str, why: &str) {
        {
            let mut g = self.lock();
            let Some(m) = g.state.machines.iter_mut().find(|m| m.id == id) else {
                return;
            };
            if m.phase != Phase::Stopping {
                m.phase = Phase::Stopping;
                m.why = why.to_string();
                let name = m.name.clone();
                let now = self.now();
                g.state
                    .note(now, &p.id, id, format!("stopping {name}: {why}"));
            }
        }
        match self.cloud.terminate(p, id).await {
            Ok(()) => {
                let m = {
                    let mut g = self.lock();
                    g.state
                        .machines
                        .iter()
                        .position(|m| m.id == id)
                        .map(|i| g.state.machines.remove(i))
                };
                if let Some(m) = m {
                    self.ended(p, &m, why).await;
                }
            }
            Err(e) => self.note(
                &p.id,
                id,
                format!("couldn't stop it yet ({e}); trying again in half a minute"),
            ),
        }
        let st = self.lock().state.clone();
        self.save(&st);
    }

    /// A machine is gone: its cost is written, its key forgotten.
    async fn ended(&self, p: &Pool, m: &Machine, why: &str) {
        let now = self.now();
        let mut usd = m.cost(now);
        if let Some(s) = &self.spend {
            match &s.meter {
                Some(meters) if m.meter > 0 => usd = (meters.stop)(m.meter),
                _ => (s.record)(&p.id, &format!("rented machine {} ({})", m.name, m.id), usd),
            }
        }
        self.joiner.forget(&m.node).await;
        self.note(
            &p.id,
            &m.id,
            format!(
                "{} is gone ({why}); it ran {:.0} minutes, about ${usd:.2}",
                m.name,
                (now - m.launched).max(0.0) / 60.0
            ),
        );
        self.changed.notify_waiters();
    }

    /// Stops every machine of the pool now, busy or not (the "Stop all now" button).
    pub async fn stop_all(&self, pool_id: &str) -> usize {
        let p = self
            .pools_with_machines()
            .into_iter()
            .find(|p| p.id == pool_id);
        let Some(p) = p else { return 0 };
        let ids: Vec<String> = self
            .lock()
            .state
            .machines
            .iter()
            .filter(|m| m.pool == pool_id)
            .map(|m| m.id.clone())
            .collect();
        for id in &ids {
            self.stop(&p, id, "stopped by hand").await;
        }
        ids.len()
    }

    /// Whether the provider's settings work, spending nothing.
    pub async fn check(&self, pool_id: &str) -> Result<Value, String> {
        let p = self
            .pools()
            .into_iter()
            .find(|p| p.id == pool_id)
            .ok_or_else(|| format!("there's no pool {pool_id}"))?;
        self.cloud.check(&p).await
    }

    /// Everything, for Settings › Sandboxes › Rented machines and `fusion pools`.
    pub fn status(&self) -> Value {
        let now = self.now();
        let pools = self.pools();
        let g = self.lock();
        let list: Vec<Value> = pools
            .iter()
            .map(|p| {
                let ms: Vec<Value> = g
                    .state
                    .machines
                    .iter()
                    .filter(|m| m.pool == p.id)
                    .map(|m| {
                        json!({
                            "id": m.id, "name": m.name, "node": m.node, "phase": m.phase,
                            "runs": m.active, "address": m.address,
                            "minutes": ((now - m.launched).max(0.0) / 60.0).round(),
                            "usd_so_far": (m.cost(now) * 100.0).round() / 100.0,
                            "usd_per_hour": m.usd_per_hour, "estimated": m.estimated,
                            "why": m.why, "spot": m.spot,
                        })
                    })
                    .collect();
                json!({
                    "pool": p,
                    "machines": ms,
                    "waiting": g.waiting.get(&p.id).copied().unwrap_or(0),
                    "last_failure": g.state.last_failure(&p.id).map(|(at, why)| json!({"at": at, "why": why})),
                    "asked": g.state.asks.iter().find(|a| a.pool == p.id),
                })
            })
            .collect();
        let log: Vec<&pool::Event> = g.state.log.iter().rev().take(50).collect();
        json!({"pools": list, "log": log, "interrupted": g.state.interrupted})
    }

    fn give_back(&self, machine: &str) {
        let now = self.now();
        let mut g = self.lock();
        if let Some(m) = g.state.machines.iter_mut().find(|m| m.id == machine) {
            m.active = m.active.saturating_sub(1);
            m.last_busy = now;
        }
        drop(g);
        self.poke.notify_one();
        self.changed.notify_waiters();
    }

    /// The pool has all the machines it may have, and they're ready.
    fn full(&self, p: &Pool) -> bool {
        let g = self.lock();
        let mine = || g.state.machines.iter().filter(|m| m.pool == p.id);
        mine().count() as u32 >= p.max.max(1) && mine().all(|m| m.phase == Phase::Ready)
    }

    /// A ready machine of the pool with room, held; None when there's none now.
    fn take(&self, pool_id: &str, slots: u32) -> Option<(String, String)> {
        let now = self.now();
        let mut g = self.lock();
        let m = g
            .state
            .machines
            .iter_mut()
            .filter(|m| m.pool == pool_id && m.phase == Phase::Ready && m.active < slots)
            .min_by_key(|m| m.active)?;
        m.active += 1;
        m.last_busy = now;
        Some((m.id.clone(), m.node.clone()))
    }

    /// A machine for a sandbox run, or for one of Fusion's own steps (`step`, its kind).
    pub async fn acquire_machine(
        &self,
        pool_id: &str,
        what: &str,
        step: Option<&str>,
    ) -> Result<Lease, String> {
        let p = self
            .pools()
            .into_iter()
            .find(|p| p.id == pool_id)
            .ok_or_else(|| {
                format!("there's no pool {pool_id} (Settings › Sandboxes › Rented machines)")
            })?;
        if !p.enabled {
            return Err(format!(
                "the pool {} is turned off (Settings › Sandboxes › Rented machines)",
                p.label()
            ));
        }
        let asked = self.now();
        let limit = Duration::from_secs_f64((p.boot_minutes * 60.0 + 120.0).max(60.0));
        let started = tokio::time::Instant::now();
        let mut counted = false;
        let mut waited_for_owner = Duration::ZERO;
        let me = self.me.upgrade().ok_or("the pools are shutting down")?;
        let out = loop {
            // the owner's own machines first: nothing is rented while one of them has room
            if let Some(node) = self.take_own(&p, what, step) {
                break Ok(Lease {
                    node: node.clone(),
                    guard: Box::new(ReleaseOwn {
                        scaler: Arc::downgrade(&me),
                        node,
                    }),
                });
            }
            if let Some((id, node)) = self.take(&p.id, p.slots()) {
                break Ok(Lease {
                    node,
                    guard: Box::new(Release {
                        scaler: Arc::downgrade(&me),
                        machine: id,
                    }),
                });
            }
            // every machine the pool may have is busy: a step's work goes to one ahead of its turn, so the machine
            // has enough to do while this one is away (ADR-156). Sandboxes wait for room, as ever.
            if step.is_some()
                && self.full(&p)
                && let Some((id, node)) = self.take(&p.id, p.slots() + AHEAD)
            {
                break Ok(Lease {
                    node,
                    guard: Box::new(Release {
                        scaler: Arc::downgrade(&me),
                        machine: id,
                    }),
                });
            }
            {
                let mut g = self.lock();
                if !counted {
                    *g.waiting.entry(p.id.clone()).or_insert(0) += 1;
                    counted = true;
                    g.state
                        .note(asked, &p.id, "", format!("{what} waits for a machine"));
                }
                if let Some((at, why)) = g.state.last_failure(&p.id)
                    && at >= asked
                {
                    break Err(format!(
                        "no machine of the pool {} could start: {why}",
                        p.label()
                    ));
                }
            }
            // while the owner is asked to approve a start, the clock waits too (for a day at most)
            if self.lock().state.asks.iter().any(|a| a.pool == p.id)
                && started.elapsed() < Duration::from_secs(24 * 3600)
            {
                waited_for_owner = started.elapsed();
            }
            if started.elapsed().saturating_sub(waited_for_owner) >= limit {
                break Err(format!(
                    "no machine of the pool {} was ready within {:.0} minutes; see its log in Settings › Sandboxes \
                     › Rented machines",
                    p.label(),
                    limit.as_secs_f64() / 60.0
                ));
            }
            let waiting = self.changed.notified();
            self.poke.notify_one();
            let _ = tokio::time::timeout(Duration::from_secs(5), waiting).await;
        };
        if counted {
            let mut g = self.lock();
            if let Some(w) = g.waiting.get_mut(&p.id) {
                *w = w.saturating_sub(1);
            }
        }
        out
    }
}

/// Gives a machine's room back when the run ends (or is dropped).
struct Release {
    scaler: Weak<Scaler>,
    machine: String,
}

/// Gives an own machine's room back when the run ends (or is dropped).
struct ReleaseOwn {
    scaler: Weak<Scaler>,
    node: String,
}

impl Drop for ReleaseOwn {
    fn drop(&mut self) {
        if let Some(s) = self.scaler.upgrade() {
            s.give_back_own(&self.node);
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(s) = self.scaler.upgrade() {
            s.give_back(&self.machine);
        }
    }
}

impl Pools for Scaler {
    fn acquire<'a>(&'a self, pool: &'a str, what: &'a str) -> LeaseFuture<'a> {
        Box::pin(self.acquire_machine(pool, what, None))
    }

    fn acquire_step<'a>(&'a self, pool: &'a str, what: &'a str, kind: &'a str) -> LeaseFuture<'a> {
        Box::pin(self.acquire_machine(pool, what, Some(kind)))
    }

    fn hold(&self, node: &str) -> Option<Lease> {
        let now = self.now();
        let mut g = self.lock();
        let m = g
            .state
            .machines
            .iter_mut()
            .find(|m| m.node == node && m.phase != Phase::Stopping)?;
        m.active += 1;
        m.last_busy = now;
        Some(Lease {
            node: node.to_string(),
            guard: Box::new(Release {
                scaler: self.me.clone(),
                machine: m.id.clone(),
            }),
        })
    }

    fn lost<'a>(&'a self, node: &'a str) -> fusion_sandbox::LostFuture<'a> {
        Box::pin(async move {
            // the run may have failed before the keeper's last look: look now
            if !self.lock().lost.contains(node) {
                self.tick().await;
            }
            self.lock().lost.contains(node)
        })
    }

    fn machines(&self) -> Vec<fusion_sandbox::Machine> {
        let g = self.lock();
        self.pools()
            .iter()
            .map(|p| {
                let mine: Vec<&Machine> =
                    g.state.machines.iter().filter(|m| m.pool == p.id).collect();
                let ready = mine.iter().filter(|m| m.phase == Phase::Ready).count();
                fusion_sandbox::Machine {
                    place: format!("pool:{}", p.id),
                    name: format!("{} (rented machines)", p.label()),
                    ready: p.enabled,
                    note: if !p.enabled {
                        "the pool is turned off".into()
                    } else if mine.is_empty() {
                        format!("none running; one starts when work waits (up to {})", p.max)
                    } else {
                        format!("{ready} of {} running", mine.len())
                    },
                }
            })
            .collect()
    }
}
