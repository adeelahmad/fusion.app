//! This node's pause (pytts/pausing.py) and the pause routes (pytts/web/pause_api.py): pause (what's in progress
//! finishes, nothing new starts) or pause now (it all stops within seconds, keeping what it has done), here, on
//! another node or everywhere, and resume; this node's workers (a limit, a schedule), here or another node's.
//!
//! Either way the memory goes back: the programs doing the work end, and the models nobody is using are unloaded, for
//! as long as the pause lasts (one the person uses meanwhile, in a chat say, is unloaded again half a minute later).
//! Everything that works in the background asks [`fusion_reads::rest`] whether it may.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_nodes::nodes::{self as N, Control};
use fusion_nodes::peer::BoxFuture;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::limit as LM;
use fusion_reads::py::{dict, get_or_none as at, int, list, s};
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

const MODES: [&str; 2] = ["finish", "now"];

/// How long a transcription stopped now has to finish and save the pieces it's on, before it's stopped without them.
pub const SOON: Duration = Duration::from_secs(15);
/// The same for one that may finish what it's on.
const IN_TIME: Duration = Duration::from_secs(60 * 60);
/// While paused, a model used since is unloaded once it's been idle this long.
const USED_SINCE: Duration = Duration::from_secs(30);

/// Lets models go, and gives their memory back to the computer, for as long as work is paused (one thread).
fn keep_letting_go() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let started = std::thread::Builder::new()
            .name("pause-memory".into())
            .spawn(|| {
                let mut said = false;
                loop {
                    let paused = fusion_reads::rest::since();
                    let early = fusion_reads::rest::settling();
                    if let Some(unused) = paused
                        .map(|at| at.elapsed().min(USED_SINCE))
                        .or(early.then_some(Duration::from_secs(5)))
                    {
                        let gone = fusion_memory::let_go(unused);
                        if !gone.is_empty() {
                            fusion_reads::logs::info(&format!(
                                "pause: unloaded {}",
                                gone.join(", ")
                            ));
                        }
                        // (again for a while: what the work itself held is freed as it ends)
                        let fresh = paused.is_none_or(|at| at.elapsed() < Duration::from_secs(120));
                        if fresh || !gone.is_empty() {
                            fusion_memory::give_back();
                        }
                        // (a transcription program has had its time to end by then)
                        if paused.is_some_and(|at| at.elapsed() > SOON + Duration::from_secs(10))
                            && !said
                            && fusion_reads::rest::going().is_empty()
                            && fusion_memory::global().kept().is_empty()
                        {
                            said = true;
                            fusion_reads::logs::info(&format!(
                                "pause: Fusion uses {} now",
                                fusion_memory::size(fusion_memory::footprint())
                            ));
                        }
                    }
                    said &= paused.is_some();
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        if let Err(e) = started {
            fusion_reads::logs::warning(&format!("pause: models can't be unloaded: {e}"));
        }
    });
}

/// Tells the rest of Fusion how it's paused.
fn rest(state: Option<&Dict>) {
    let how = state
        .and_then(|st| st.get_str("mode").map(Py::to_str))
        .map(|m| match m.as_str() {
            "now" => fusion_reads::rest::How::Now,
            _ => fusion_reads::rest::How::Finish,
        });
    fusion_reads::rest::set(how);
    keep_letting_go();
}

/// This node's pause, held over the watcher, the sender and the copier (as they are, and as they start).
pub struct Pausing {
    api: Arc<Api>,
    state: Mutex<Option<Dict>>,
    pub runtime: Mutex<Weak<Runtime>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn state_file(api: &Api) -> Option<std::path::PathBuf> {
    let db = fusion_reads::py::str_or_empty(api.cfg().ok()?.get("db"));
    Some(
        std::path::Path::new(&fusion_config::path::expanduser(&db, &api.env))
            .parent()?
            .join("paused.json"),
    )
}

impl Pausing {
    pub fn new(api: Arc<Api>) -> Arc<Pausing> {
        let state = crate::runtime::pause_state(&api);
        if let Some(st) = &state {
            let since = fusion_reads::py::number(at(&Py::Dict(st.clone()), "since")).unwrap_or(0.0);
            let when = pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", since);
            let by = match at(&Py::Dict(st.clone()), "by") {
                v if v.truthy() => v.to_str(),
                _ => "from the app".into(),
            };
            fusion_reads::logs::info(&format!(
                "pause: this node's work is paused (since {when}, {by}); Resume ends it"
            ));
        }
        rest(state.as_ref());
        if state.is_some() {
            fusion_reads::llmgate::GATE.pause(true);
        }
        Arc::new(Pausing {
            api,
            state: Mutex::new(state),
            runtime: Mutex::new(Weak::new()),
        })
    }

    pub fn active(&self) -> bool {
        lock(&self.state).is_some()
    }

    fn rt(&self) -> Option<Arc<Runtime>> {
        lock(&self.runtime).upgrade()
    }

    fn save(&self, state: Option<&Dict>) {
        let Some(p) = state_file(&self.api) else {
            return;
        };
        let done = match state {
            None => match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            Some(st) => {
                let tmp = p.with_file_name("paused.json.tmp");
                p.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| {
                        std::fs::write(
                            &tmp,
                            pycompat::json_dumps(&Py::Dict(st.clone()), true).unwrap_or_default(),
                        )
                    })
                    .and_then(|()| std::fs::rename(&tmp, &p))
            }
        };
        if let Err(e) = done {
            // the pause still holds until pytts restarts
            fusion_reads::logs::warning(&format!(
                "pause: couldn't keep it in {}: {e}",
                p.display()
            ));
        }
    }

    /// What's still at work: finishing, or on its way to a stop.
    fn going(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Some(me) = self.rt() else {
            return out;
        };
        if let Some(w) = lock(&me.watcher).clone()
            && w.run_going()
        {
            let n = w
                .in_progress()
                .iter()
                .filter(|(_, st)| *st == "running")
                .count();
            let what = if n == 0 {
                "a transcription run".to_string()
            } else {
                format!(
                    "a transcription run ({n} file{})",
                    if n == 1 { "" } else { "s" }
                )
            };
            out.push(what);
        }
        if let Some(snd) = lock(&me.sender).clone()
            && let Some(cur) = snd
                .current
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        {
            let path = cur.get_str("path").map(Py::to_str).unwrap_or_default();
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(format!(
                "sending {name} to {}",
                cur.get_str("peer").map(Py::to_str).unwrap_or_default()
            ));
        }
        if let Some(cp) = lock(&me.storage.copier).clone()
            && let Some(what) = cp.copying()
        {
            out.push(format!("copying {what} to the default store"));
        }
        out.extend(fusion_reads::rest::going());
        out
    }

    pub fn status(&self) -> Py {
        let Some(st) = lock(&self.state).clone() else {
            return dict([("paused", Py::Bool(false))]);
        };
        let going = self.going();
        let still = !going.is_empty();
        let kept = fusion_memory::global().kept();
        let used = fusion_memory::footprint().div_ceil(fusion_memory::MIB);
        let queued = self
            .rt()
            .and_then(|me| lock(&me.watcher).clone())
            .map_or(0, |w| {
                w.in_progress()
                    .iter()
                    .filter(|(_, st)| *st == "queued")
                    .count()
            });
        let st = Py::Dict(st);
        let by = match at(&st, "by") {
            v if v.truthy() => v.clone(),
            _ => s(""),
        };
        dict([
            ("paused", Py::Bool(true)),
            ("mode", at(&st, "mode").clone()),
            ("since", at(&st, "since").clone()),
            ("by", by),
            ("state", s(if still { "pausing" } else { "paused" })),
            ("going", list(going.into_iter().map(s).collect())),
            ("queued", int(i64::try_from(queued).unwrap_or(0))),
            // what Fusion takes of the computer's memory now, and the models it hasn't let go of yet
            ("memory_mb", int(i64::try_from(used).unwrap_or(0))),
            ("models", list(kept.into_iter().map(s).collect())),
        ])
    }

    pub async fn pause(&self, mode: &str, by: &str) -> Result<Py> {
        if !MODES.contains(&mode) {
            return Err(value_error(
                "a pause either finishes what's in progress (finish) or stops it all now (now)",
            ));
        }
        let was = lock(&self.state).clone();
        if was
            .as_ref()
            .is_some_and(|w| w.get_str("mode").is_some_and(|m| m.to_str() == "now"))
            && mode == "finish"
        {
            self.hold().await; // (what started meanwhile stops too)
            return Ok(self.status()); // stopped already: a gentler pause changes nothing
        }
        let since = was
            .as_ref()
            .and_then(|w| w.get_str("since").cloned())
            .filter(Py::truthy)
            .unwrap_or_else(|| Py::Float(fusion_catalogue::clock::time()));
        let mut st = Dict::new();
        st.insert(s("mode"), s(mode));
        st.insert(s("since"), since);
        st.insert(s("by"), s(by));
        self.save(Some(&st));
        rest(Some(&st));
        *lock(&self.state) = Some(st);
        let how = if mode == "finish" {
            "finishing what's in progress, then paused"
        } else {
            "stopping now, keeping what's done"
        };
        fusion_reads::logs::info(&format!(
            "pause: {how} ({})",
            if by.is_empty() { "from the app" } else { by }
        ));
        fusion_reads::llmgate::GATE.pause(true); // AI calls: those going finish, the rest wait
        self.hold().await;
        self.tell();
        Ok(self.status())
    }

    pub fn resume(&self, by: &str) -> Py {
        let was = lock(&self.state).take();
        self.save(None);
        rest(None);
        fusion_reads::llmgate::GATE.pause(false);
        if let Some(me) = self.rt() {
            if let Some(w) = lock(&me.watcher).clone() {
                w.resume(); // (a run stopped part way carries on from what it saved)
            }
            if let Some(snd) = lock(&me.sender).clone() {
                snd.resume();
            }
            if let Some(cp) = lock(&me.storage.copier).clone() {
                cp.resume();
            }
        }
        if was.is_some() {
            fusion_reads::logs::info(&format!(
                "pause: resumed ({})",
                if by.is_empty() { "from the app" } else { by }
            ));
        }
        self.tell();
        self.status()
    }

    /// Hold the workers to the pause: at once (pause), and again when one starts.
    pub async fn hold(&self) {
        let Some(mode) = lock(&self.state)
            .as_ref()
            .and_then(|st| st.get_str("mode").map(Py::to_str))
        else {
            return;
        };
        let now = mode == "now";
        let Some(me) = self.rt() else {
            return;
        };
        let watcher = lock(&me.watcher).clone();
        if let Some(w) = watcher {
            let st = w.status();
            let flag = |k: &str| st.get_str(k).is_some_and(Py::truthy);
            if now {
                w.put_down(SOON); // no looks, no new runs; the one going stops, what it did saved
            } else if w.run_going() {
                if !flag("draining") && !flag("paused") {
                    w.drain_run(true); // the files it's on finish; the rest wait in the queue
                }
            } else {
                w.pause();
            }
        }
        let own = lock(&me.own_runs).clone();
        for w in own {
            w.put_down(if now { SOON } else { IN_TIME });
        }
        let sender = lock(&me.sender).clone();
        if let Some(snd) = sender {
            snd.pause(now);
        }
        let copier = lock(&me.storage.copier).clone();
        if let Some(cp) = copier {
            cp.pause(now);
        }
        let snapshots = lock(&me.storage.snapshots).clone();
        if let Some(sn) = snapshots.filter(|_| now) {
            sn.put_down();
        }
    }

    fn tell(&self) {
        self.api
            .publish(&dict([("type", s("pause")), ("status", self.status())]));
    }
}

/// Another node asks this one to pause or resume (the node service).
pub struct NodeControl(pub Arc<Pausing>);

impl Control for NodeControl {
    fn status(&self) -> Py {
        self.0.status()
    }

    fn pause(&self, mode: String, by: String) -> BoxFuture<Result<Py>> {
        let p = self.0.clone();
        Box::pin(async move { p.pause(&mode, &by).await })
    }

    fn resume(&self, by: String) -> BoxFuture<Result<Py>> {
        let p = self.0.clone();
        Box::pin(async move { Ok(p.resume(&by)) })
    }
}

// ------------------------------------------------------------------------- the routes

/// `getattr(cfg, "node_name", "") or socket.gethostname()`.
fn name(api: &Api) -> String {
    api.cfg()
        .map(|cfg| {
            N::Ctx {
                cfg: (*cfg).clone(),
                env: api.env.clone(),
                paths: api.paths.clone(),
            }
            .node_name()
        })
        .unwrap_or_default()
}

/// The other nodes as they said last (each sync, and each pause / resume).
fn nodes(api: &Api) -> Result<Vec<Py>> {
    let st = api.store()?;
    if !N::has_peers(&st)? {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let waiting = wishes(api);
    for p in N::peers(&st)? {
        let p = Py::Dict(p);
        let info = at(&p, "info").clone();
        let id = at(&p, "id").to_str();
        let named = match at(&p, "name") {
            v if v.truthy() => v.to_str(),
            _ => id.chars().take(7).collect(),
        };
        let status = match at(&p, "status") {
            v if v.truthy() => v.clone(),
            _ => s(""),
        };
        let paused = match at(&info, "paused") {
            Py::Dict(d) => Py::Dict(d.clone()),
            _ => dict([("paused", Py::Bool(false))]),
        };
        let can_pause = matches!(&info, Py::Dict(d) if d.get_str("paused").is_some());
        // what it's told once it can be reached: pause or resume
        let wish = waiting
            .get_str(&id)
            .map_or(Py::None, |w| at(w, "t").clone());
        out.push(dict([
            ("id", s(id)),
            ("name", s(named)),
            ("waiting", wish),
            ("status", status),
            ("version", at(&info, "version").clone()),
            ("can_pause", Py::Bool(can_pause)),
            ("paused", paused),
        ]));
    }
    Ok(out)
}

fn body(req: &Request) -> Result<Dict> {
    if req.body.is_empty() {
        Ok(Dict::new())
    } else {
        req.json()
    }
}

fn workers_here(api: &Api) -> Result<Py> {
    let cfg = api.cfg()?;
    let mut out = dict([("name", s(name(api)))]);
    if let Py::Dict(o) = &mut out {
        for (k, v) in LM::view(&cfg, &api.env)?.iter() {
            o.insert(k.clone(), v.clone());
        }
    }
    Ok(out)
}

/// A change to this node's workers (from the app here, or from another node).
pub fn apply_workers(api: &Api, change: &Dict, by: &str) -> Result<Py> {
    let cfg = api.cfg()?;
    if let Some(v) = change.get_str("limit") {
        let lim = match v {
            Py::None | Py::Bool(false) => None,
            Py::Str(t) if t.is_empty() => None,
            other => match fusion_reads::py::py_int(other) {
                Ok(0) => None,
                Ok(n) => Some(n),
                Err(_) => {
                    return Err(value_error(
                        "limit: a number of files at once, or null for as configured",
                    ));
                }
            },
        };
        LM::save(&cfg, &api.env, lim, by)?;
        let how = lim.map_or_else(
            || "as configured".to_string(),
            |n| format!("limited to {n}"),
        );
        fusion_reads::logs::info(&format!("workers {how} (from the {by})"));
    }
    if let Some(rows) = change.get_str("schedule") {
        let saved = LM::save_schedule(&cfg, &api.env, rows, by)?;
        let said: Vec<String> = match saved.get_str("schedule") {
            Some(Py::List(rs)) => rs
                .iter()
                .filter_map(|r| match r {
                    Py::Dict(d) => Some(format!(
                        "{}: {}",
                        LM::describe(d),
                        at(r, "workers").to_str()
                    )),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let what = if said.is_empty() {
            "none".to_string()
        } else {
            said.join("; ")
        };
        fusion_reads::logs::info(&format!("workers: schedule {what} (from the {by})"));
    }
    let out = workers_here(api)?;
    let mut ev = dict([("type", s("workers"))]);
    if let (Py::Dict(e), Py::Dict(o)) = (&mut ev, &out) {
        for (k, v) in o.iter() {
            e.insert(k.clone(), v.clone());
        }
    }
    api.publish(&ev);
    Ok(out)
}

/// Another node's: asked over the node service.
async fn ask_node(me: &Runtime, node: &str, msg: Dict) -> Result<(Py, Dict)> {
    let ns = nodes(&me.api)?;
    let Some(n) = ns.into_iter().find(|x| at(x, "id").to_str() == node) else {
        return Err(PyError::new("KeyError", "no such node"));
    };
    let svc = me.nodes.ready().await?;
    let named = at(&n, "name").to_str();
    let r = svc
        .ask(&at(&n, "id").to_str(), msg, 30.0)
        .await
        .map_err(|e| value_error(format!("{named} didn't answer: {}", e.message)))?;
    Ok((n, r))
}

async fn node_workers(me: &Runtime, node: &str, change: Option<Dict>) -> Result<Py> {
    let mut msg = dict([("t", s("workers"))]);
    if let (Some(c), Py::Dict(m)) = (change, &mut msg) {
        m.insert(s("set"), Py::Dict(c));
    }
    let Py::Dict(msg) = msg else {
        return Err(value_error("workers"));
    };
    let (n, r) = ask_node(me, node, msg).await?;
    let named = at(&n, "name").to_str();
    if let Some(e) = r.get_str("error").filter(|e| e.truthy()) {
        let e = e.to_str();
        if e.contains("unknown request") {
            let version = match at(&n, "version") {
                v if v.truthy() => v.to_str(),
                _ => "?".into(),
            };
            return Err(value_error(format!(
                "{named} runs an older Fusion ({version}) that can't show or take a schedule from here: update it (Nodes > Update)"
            )));
        }
        return Err(value_error(format!("{named}: {e}")));
    }
    let mut out = match r.get_str("workers") {
        Some(Py::Dict(w)) => w.clone(),
        _ => Dict::new(),
    };
    out.insert(s("name"), s(named));
    out.insert(s("node"), at(&n, "id").clone());
    Ok(Py::Dict(out))
}

async fn everywhere(me: &Runtime, where_: &str, msg: Dict) -> Result<Vec<Py>> {
    let mut out = Vec::new();
    let pause = msg.get_str("t").is_some_and(|t| t.to_str() == "pause");
    if where_ == "here" || where_ == "everywhere" {
        let st = if pause {
            let mode = msg.get_str("mode").map(Py::to_str).unwrap_or_default();
            me.pausing.pause(&mode, "from the app").await?
        } else {
            me.pausing.resume("from the app")
        };
        out.push(dict([
            ("node", s("here")),
            ("name", s(name(&me.api))),
            ("paused", st),
        ]));
    }
    if where_ != "here" {
        let targets: Vec<Py> = nodes(&me.api)?
            .into_iter()
            .filter(|n| where_ == "everywhere" || at(n, "id").to_str() == where_)
            .collect();
        if targets.is_empty() && where_ != "everywhere" {
            return Err(PyError::new("KeyError", "no such node"));
        }
        for n in targets {
            out.push(ask_pause(me, &n, &msg).await);
        }
    }
    me.api.publish(&dict([
        ("type", s("pause")),
        ("results", list(out.clone())),
    ]));
    Ok(out)
}

async fn ask_pause(me: &Runtime, n: &Py, msg: &Dict) -> Py {
    let (id, named) = (at(n, "id").to_str(), at(n, "name").to_str());
    let mut m = msg.clone();
    m.insert(s("by"), s(name(&me.api)));
    let mut res = dict([("node", s(id.as_str())), ("name", s(named.as_str()))]);
    let set = |res: &mut Py, k: &str, v: Py| fusion_reads::py::set(res, k, v);
    let asked = match me.nodes.ready().await {
        Ok(svc) => svc.ask_if_up(&id, m, 30.0).await,
        Err(e) => Err(e),
    };
    // the last press counts: one from before that never got there is forgotten
    let away = matches!(asked, Ok(None));
    if let Err(e) = wish(&me.api, &id, away.then_some(msg)) {
        fusion_reads::logs::warning(&format!("pause: {named}'s couldn't be kept: {e}"));
    } else if away {
        if let Some(me) = me.pausing.rt() {
            me.keep_asking_pauses();
        }
        set(&mut res, "waiting", Py::Bool(true));
        return res;
    }
    let asked = asked.map(Option::unwrap_or_default);
    let r = match asked {
        Ok(r) => r,
        Err(e) => {
            let t = msg.get_str("t").map(Py::to_str).unwrap_or_default();
            fusion_reads::logs::info(&format!("pause: {t} {named}: {}: {}", e.kind, e.message));
            set(
                &mut res,
                "error",
                s(format!("{named} didn't answer: {}", e.message)),
            );
            return res;
        }
    };
    if let Some(e) = r.get_str("error").filter(|e| e.truthy()) {
        let e = e.to_str();
        let why = if e.contains("unknown request") {
            let version = match at(n, "version") {
                v if v.truthy() => v.to_str(),
                _ => "?".into(),
            };
            format!(
                "{named} runs an older Fusion ({version}) that can't be paused from here: update it (Nodes > Update)"
            )
        } else {
            format!("{named}: {e}")
        };
        set(&mut res, "error", s(why));
        return res;
    }
    let paused = r.get_str("paused").cloned().unwrap_or(Py::None);
    remember(&me.api, &id, &paused);
    set(&mut res, "paused", paused);
    res
}

fn wishes_file(api: &Api) -> Option<std::path::PathBuf> {
    Some(state_file(api)?.with_file_name("pause-wishes.json"))
}

/// The pauses and resumes that nodes don't know of yet, by node: they couldn't be reached.
fn wishes(api: &Api) -> Dict {
    let read = || match db_loads(&std::fs::read_to_string(wishes_file(api)?).ok()?) {
        Some(Py::Dict(d)) => Some(d),
        _ => None,
    };
    read().unwrap_or_default()
}

fn db_loads(t: &str) -> Option<Py> {
    pycompat::json_loads(t).ok()
}

/// Keeps what a node is to do once it can be reached (None: nothing any more).
fn wish(api: &Api, id: &str, msg: Option<&Dict>) -> std::io::Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let mut all = wishes(api);
    if msg.is_none() && all.get_str(id).is_none() {
        return Ok(());
    }
    match msg {
        Some(m) => {
            all.insert(s(id), Py::Dict(m.clone()));
        }
        None => {
            all.remove_str(id);
        }
    }
    let Some(p) = wishes_file(api) else {
        return Ok(());
    };
    if all.0.is_empty() {
        return std::fs::remove_file(&p);
    }
    let text = pycompat::json_dumps(&Py::Dict(all), true)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    fusion_config::vault::write_disk(&p, text.as_bytes(), true)
}

impl Runtime {
    /// Tells the nodes that couldn't be reached to pause or resume, as soon as they can be.
    pub fn keep_asking_pauses(self: &Arc<Self>) {
        static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering::SeqCst;
        if wishes(&self.api).0.is_empty() || ASKING.swap(true, SeqCst) {
            return;
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let Some(me) = me.upgrade() else {
                    break;
                };
                let known = nodes(&me.api).unwrap_or_default();
                for (id, msg) in wishes(&me.api).0 {
                    let Py::Dict(msg) = msg else {
                        continue;
                    };
                    let id = id.to_str();
                    match known.iter().find(|n| at(n, "id").to_str() == id) {
                        Some(n) => {
                            let r = ask_pause(&me, n, &msg).await;
                            if !at(&r, "waiting").truthy() {
                                me.api.publish(&dict([
                                    ("type", s("pause")),
                                    ("results", list(vec![r])),
                                ]));
                            }
                        }
                        None => {
                            let _ = wish(&me.api, &id, None);
                        }
                    }
                }
                if wishes(&me.api).0.is_empty() {
                    ASKING.store(false, SeqCst);
                    // (one may have come in between)
                    me.keep_asking_pauses();
                    break;
                }
            }
        });
    }
}

/// What the node said, kept with it (the next sync says it again).
fn remember(api: &Api, pid: &str, paused: &Py) {
    let kept = (|| -> Result<()> {
        let st = api.store()?;
        let row = fusion_reads::db::one(&st, "SELECT info FROM peers WHERE id = ?", &[s(pid)])?;
        let mut info = match row
            .as_ref()
            .and_then(|r| r.get_str("info"))
            .filter(|i| i.truthy())
        {
            Some(i) => pycompat::json_loads(&i.to_str()).map_err(|e| value_error(e.to_string()))?,
            None => Py::Dict(Dict::new()),
        };
        let p = if matches!(paused, Py::Dict(_)) {
            paused.clone()
        } else {
            dict([("paused", Py::Bool(false))])
        };
        fusion_reads::py::set(&mut info, "paused", p);
        let text = pycompat::json_dumps(&info, true).unwrap_or_default();
        fusion_reads::db::exec(
            &st,
            "UPDATE peers SET info = ? WHERE id = ?",
            &[s(text), s(pid)],
        )?;
        fusion_reads::db::commit(&st)
    })();
    if let Err(e) = kept {
        let short: String = pid.chars().take(7).collect();
        fusion_reads::logs::info(&format!(
            "pause: couldn't note {short}'s pause: {}",
            e.message
        ));
    }
}

pub async fn route(me: &Runtime, route: &str, req: &Request) -> Option<Result<Reply>> {
    let api = &me.api;
    Some(match route {
        "GET /api/pause" => (|| {
            let here = dict([("name", s(name(api))), ("paused", me.pausing.status())]);
            Ok(Reply::ok(dict([
                ("here", here),
                ("nodes", list(nodes(api)?)),
            ])))
        })(),
        "POST /api/pause" | "POST /api/pause/resume" => {
            let b = match body(req) {
                Ok(b) => Py::Dict(b),
                Err(e) => return Some(Err(e)),
            };
            let where_ = match at(&b, "where") {
                v if v.truthy() => v.to_str(),
                _ => "here".into(),
            };
            let msg = if route == "POST /api/pause" {
                let mode = match at(&b, "mode") {
                    v if v.truthy() => v.to_str(),
                    _ => "finish".into(),
                };
                if !MODES.contains(&mode.as_str()) {
                    return Some(Err(value_error(
                        "mode is finish (what's in progress finishes) or now (it all stops within seconds)",
                    )));
                }
                dict([("t", s("pause")), ("mode", s(mode))])
            } else {
                dict([("t", s("resume"))])
            };
            let Py::Dict(msg) = msg else {
                return None;
            };
            everywhere(me, &where_, msg)
                .await
                .map(|out| Reply::ok(dict([("results", list(out))])))
        }
        "GET /api/workers" => match req.q("node").filter(|n| !n.is_empty() && *n != "here") {
            Some(node) => node_workers(me, node, None).await.map(Reply::ok),
            None => workers_here(api).map(Reply::ok),
        },
        "POST /api/workers" => {
            let b = match body(req) {
                Ok(b) => b,
                Err(e) => return Some(Err(e)),
            };
            let mut change = Dict::new();
            for k in ["limit", "schedule"] {
                if let Some(v) = b.get_str(k) {
                    change.insert(s(k), v.clone());
                }
            }
            match b
                .get_str("node")
                .filter(|n| n.truthy())
                .map(Py::to_str)
                .filter(|n| n != "here")
            {
                Some(node) => {
                    change.insert(s("by"), s(name(api)));
                    node_workers(me, &node, Some(change)).await.map(Reply::ok)
                }
                None => {
                    let by: String = match b.get_str("by").filter(|v| v.truthy()) {
                        Some(v) => v.to_str(),
                        None => "app".into(),
                    }
                    .chars()
                    .take(40)
                    .collect();
                    apply_workers(api, &change, &by).map(Reply::ok)
                }
            }
        }
        _ => return None,
    })
}
