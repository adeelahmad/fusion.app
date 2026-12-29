//! What pytts/web/server.py starts as the API starts and keeps going (its `startup`): the processing table,
//! the sender, the watcher (when there are folders, or it was asked for), the copier and snapshots, the node
//! service; and the routes that reach them (the nodes', the storage's that need the server).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_nodes::nodes::{Ctx, ForSender};
use fusion_nodes::nodes_api::NodesApi;
use fusion_nodes::sends::{self, Nodes, Sender};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, s};
use fusion_stores::copies::Copier;
use fusion_stores::offsite::{Here, Snapshotter};
use fusion_stores::storage_api::StorageMore;
use fusion_watch::Watcher;
use pycompat::{Dict, Py};

/// The server's running parts.
pub struct Runtime {
    pub api: Arc<Api>,
    pub rt: tokio::runtime::Handle,
    pub nodes: Arc<NodesApi>,
    pub storage: Arc<StorageMore>,
    pub pausing: Arc<crate::pause::Pausing>,
    pub sender: Mutex<Option<Arc<Sender>>>,
    pub watcher: Mutex<Option<Arc<Watcher>>>,
    watch_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Recordings transcribed by a job of their own now (path -> state).
    pub transcribing: Mutex<BTreeMap<String, String>>,
    /// The runs the app started itself (re-transcribing, files added), going now: a pause stops them too.
    pub own_runs: Mutex<Vec<Arc<Watcher>>>,
    /// Where the API listens (the settings' api_host and api_port as it was started).
    pub host: String,
    pub port: u16,
    pub closing: AtomicBool,
    /// When this API started.
    pub started: f64,
}

static RUNTIME: OnceLock<Arc<Runtime>> = OnceLock::new();

/// The running server (none until `start`, and none while the original runs).
pub fn get() -> Option<Arc<Runtime>> {
    RUNTIME.get().cloned()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// This node's pause (paused.json beside the catalogue): `{mode, since, by}` or None.
pub fn pause_state(api: &Api) -> Option<Dict> {
    let db = fusion_reads::py::str_or_empty(api.cfg().ok()?.get("db"));
    let file = std::path::Path::new(&fusion_config::path::expanduser(&db, &api.env))
        .parent()?
        .join("paused.json");
    match pycompat::json_loads(&std::fs::read_to_string(file).ok()?).ok()? {
        Py::Dict(d) if matches!(d.get_str("mode"), Some(Py::Str(m)) if m == "finish" || m == "now") => {
            Some(d)
        }
        _ => None,
    }
}

impl Runtime {
    /// A line for the app's activity strip, and the log.
    pub fn note(&self, message: &str) {
        fusion_reads::logs::info(message);
        self.api
            .publish(&dict([("type", s("log")), ("message", s(message))]));
    }

    pub fn here(&self) -> Result<Here> {
        Ok(Here::new(
            (*self.api.cfg()?).clone(),
            self.api.env.clone(),
            fusion_reads::api::home(&self.api),
        ))
    }

    fn ctx(&self) -> Result<Ctx> {
        Ok(Ctx {
            cfg: (*self.api.cfg()?).clone(),
            env: self.api.env.clone(),
            paths: self.api.paths.clone(),
        })
    }

    pub fn paused(&self) -> bool {
        self.pausing.active()
    }

    pub fn watching(&self) -> bool {
        lock(&self.watcher).is_some()
    }

    /// Recordings queued or being transcribed now (path -> queued | running).
    pub fn in_progress(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(w) = lock(&self.watcher).clone() {
            for (p, state) in w.in_progress() {
                out.insert(p, state.to_string());
            }
        }
        out.extend(lock(&self.transcribing).clone());
        out
    }

    /// The watcher started (once): its events go to the app; a finished run's recordings go to the default
    /// store.
    pub fn start_watch(self: &Arc<Self>) -> Result<()> {
        let mut slot = lock(&self.watcher);
        if slot.is_some() {
            return Ok(());
        }
        let me = Arc::downgrade(self);
        let on_event: fusion_watch::OnEvent = Arc::new(move |ev: Dict| {
            let Some(me) = me.upgrade() else {
                return;
            };
            let typ = ev.get_str("type").map(Py::to_str).unwrap_or_default();
            me.api.publish(&Py::Dict(ev));
            if typ == "watch.done" && !me.closing.load(Ordering::SeqCst) {
                me.poke_copier();
            }
        });
        let me = Arc::downgrade(self);
        let log: fusion_watch::Log = Arc::new(move |m: &str| {
            if let Some(me) = me.upgrade() {
                me.note(m);
            }
        });
        let w = Watcher::new(self.ctx()?, &[], log, Some(on_event), true);
        // files no run transcribes (other kinds, transcription off for the folder, no speech model yet) are
        // catalogued as they're found, so their flows see them (ADR-060)
        w.set_catalogue_rest(true);
        if let Some(sender) = lock(&self.sender).clone() {
            *lock(&w.on_send) = Some(Arc::new(move || sender.poke()));
        }
        if self.paused() {
            w.pause(); // this node's work is paused: no looks, no runs until Resume
        }
        let task = {
            let w = w.clone();
            self.rt.spawn(async move { w.run_forever(false).await })
        };
        *lock(&self.watch_task) = Some(task);
        *slot = Some(w);
        Ok(())
    }

    /// Stop watching (a run going is asked to stop as Ctrl-C would, then stopped now, then killed).
    pub async fn stop_watch(&self, wait: Duration) {
        let Some(w) = lock(&self.watcher).take() else {
            return;
        };
        w.stop();
        let task = lock(&self.watch_task).take();
        if let Some(mut task) = task {
            for step in 0..3 {
                if tokio::time::timeout(wait, &mut task).await.is_ok() {
                    break;
                }
                match step {
                    0 => w.stop_run(),
                    1 => w.kill_run(),
                    _ => task.abort(),
                }
            }
        }
        self.api.publish(&dict([("type", s("watch.stopped"))]));
    }

    pub fn poke_copier(&self) {
        let store = self
            .api
            .cfg()
            .map(|c| fusion_reads::py::str_or_empty(c.get("archive_store")))
            .unwrap_or_default();
        if pycompat::strip(&store).is_empty() {
            return;
        }
        if let Some(c) = lock(&self.storage.copier).clone() {
            c.poke();
        }
    }

    /// Anything to watch: folders in the catalogue or the config, or recordings other nodes sent here.
    pub fn has_folders(&self) -> Result<bool> {
        let cfg = self.api.cfg()?;
        if cfg.get("watch_dirs").truthy() {
            return Ok(true);
        }
        let st = self.api.store()?;
        if fusion_reads::db::one(&st, "SELECT 1 FROM watches WHERE enabled = 1 LIMIT 1", &[])?
            .is_some()
        {
            return Ok(true);
        }
        Ok(!sends::inbox_folders(&cfg, &self.api.env).is_empty())
    }
}

/// The processing table follows `in_progress` (the Status facet's "in progress"); emptied as pytts starts.
async fn keep_processing(me: Arc<Runtime>) {
    let Ok(st) = me.api.store() else {
        return;
    };
    let _ = fusion_reads::db::exec(&st, "DELETE FROM processing", &[]);
    let _ = fusion_reads::db::commit(&st);
    let mut last: BTreeMap<String, String> = BTreeMap::new();
    while !me.closing.load(Ordering::SeqCst) {
        let now = me.in_progress();
        if now != last {
            let (st2, now2, last2) = (st.clone(), now.clone(), last.clone());
            let done = tokio::task::spawn_blocking(move || -> Result<()> {
                for p in last2.keys().filter(|p| !now2.contains_key(*p)) {
                    fusion_reads::db::exec(&st2, "DELETE FROM processing WHERE path = ?", &[s(p.as_str())])?;
                }
                let t = fusion_catalogue::clock::time();
                for (p, state) in now2.iter().filter(|(p, v)| last2.get(*p) != Some(v)) {
                    fusion_reads::db::exec(
                        &st2,
                        "INSERT INTO processing(path, state, since) VALUES (?, ?, ?) ON CONFLICT(path) DO UPDATE SET \
                         state = excluded.state",
                        &[s(p.as_str()), s(state.as_str()), Py::Float(t)],
                    )?;
                }
                fusion_reads::db::commit(&st2)
            })
            .await;
            if matches!(done, Ok(Ok(()))) {
                last = now;
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// A look at the graph now (graph_api.py's `poke`): what changed is read sooner than the next round.
static GRAPH_POKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub fn poke_graph() {
    GRAPH_POKE.notify_one();
}

/// graph_api.py `_keep`: the graph kept built - new and changed recordings read, names linked to DBpedia (left
/// alone ten minutes when it can't be reached) - unless graph_auto is off or work is paused.
async fn keep_graph(me: Arc<Runtime>) {
    tokio::time::sleep(Duration::from_secs(3)).await;
    if let Ok(st) = me.api.store() {
        let _ = fusion_reads::graph::ensure(&st);
    }
    let mut link_pause = 0.0f64;
    // the name review's AI batches (ADR-096): a minute apart while there's work, ten minutes when there's none or a
    // call failed (over budget, model away)
    let mut review_next = 0.0f64;
    while !me.closing.load(Ordering::SeqCst) {
        let mut more = false;
        let auto = me
            .api
            .cfg()
            .map(|c| !matches!(c.get("graph_auto"), Py::Bool(false)))
            .unwrap_or(false);
        if auto && !fusion_reads::rest::held() {
            let m = me.clone();
            let dbp_on = fusion_catalogue::clock::time() >= link_pause;
            let got = tokio::task::spawn_blocking(move || -> Result<Py> {
                let _going = fusion_reads::rest::begin("reading names in new recordings");
                let st = m.api.store()?;
                let cfg = m.api.cfg()?;
                fusion_reads::graph_build::catch_up(
                    &st,
                    dbp_on.then_some(cfg),
                    25,
                    None,
                    false,
                    None,
                )
            })
            .await;
            match got {
                Ok(Ok(r)) => {
                    let n = |k: &str| {
                        fusion_reads::db::i(fusion_reads::py::get_or_none(&r, k)).unwrap_or(0)
                    };
                    if fusion_reads::py::get_or_none(&r, "dbpedia_down").truthy() {
                        link_pause = fusion_catalogue::clock::time() + 600.0;
                        me.note("graph: DBpedia can't be reached; names are linked when it can (tried again in 10 minutes)");
                    }
                    if n("built") > 0 || n("linked") > 0 {
                        let mut ev = Dict::new();
                        ev.insert(s("type"), s("graph"));
                        if let Py::Dict(d) = &r {
                            for (k, v) in d.iter() {
                                ev.insert(k.clone(), v.clone());
                            }
                        }
                        me.api.publish(&Py::Dict(ev));
                    }
                    more = n("built") + n("unchanged") + n("failed") >= 25;
                }
                Ok(Err(e)) => me.note(&format!(
                    "graph: {}: {}",
                    e.kind.rsplit('.').next().unwrap_or(e.kind),
                    e.message
                )),
                Err(_) => {}
            }
            let m = me.clone();
            let now = fusion_catalogue::clock::time();
            let ai_due = now >= review_next;
            let got = tokio::task::spawn_blocking(
                move || -> Result<fusion_reads::graph_review::Tally> {
                    let _going = fusion_reads::rest::begin("cleaning up names");
                    let st = m.api.store()?;
                    let cfg = m.api.cfg()?;
                    let owners: Vec<String> = match cfg.get("graph_owner_names") {
                        Py::List(v) | Py::Tuple(v) => v.iter().map(Py::to_str).collect(),
                        _ => Vec::new(),
                    };
                    fusion_reads::graph_review::scheduled(&st, &cfg, &owners, ai_due)
                },
            )
            .await;
            match got {
                Ok(Ok(t)) => {
                    if ai_due {
                        review_next = now + if t.asked + t.pairs > 0 { 60.0 } else { 600.0 };
                    }
                    if t.words + t.dropped + t.retyped + t.renamed + t.merged + t.same > 0 {
                        let mut ev = Dict::new();
                        ev.insert(s("type"), s("graph"));
                        ev.insert(s("reviewed"), t.to_py());
                        me.api.publish(&Py::Dict(ev));
                    }
                }
                Ok(Err(e)) => {
                    review_next = now + 600.0;
                    me.note(&format!(
                        "graph: cleaning up names: {} (tried again in 10 minutes)",
                        e.message
                    ));
                }
                Err(_) => {}
            }
        }
        let wait = Duration::from_secs(if more { 1 } else { 20 });
        let _ = tokio::time::timeout(wait, GRAPH_POKE.notified()).await;
    }
}

/// The server's parts started, as server.py's startup starts them.
pub async fn start(api: Arc<Api>, host: &str, port: u16, watch: bool) -> Arc<Runtime> {
    let rt = tokio::runtime::Handle::current();
    let weak: Arc<Mutex<Option<std::sync::Weak<Runtime>>>> = Arc::new(Mutex::new(None));
    let (w1, w2) = (weak.clone(), weak.clone());
    let log: fusion_nodes::nodes::Log = Arc::new(move |m: &str| {
        if let Some(me) = lock(&w1).as_ref().and_then(std::sync::Weak::upgrade) {
            me.note(m);
        }
    });
    let on_event: fusion_nodes::nodes::OnEvent = Arc::new(move |ev: Dict| {
        let Some(me) = lock(&w2).as_ref().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        let received = ev
            .get_str("type")
            .is_some_and(|t| t.to_str() == "node.received");
        me.api.publish(&Py::Dict(ev));
        if received
            && me.start_watch().is_ok()
            && let Some(w) = lock(&me.watcher).clone()
        {
            w.poke(); // a recording another node sent here gets watched (transcribed)
        }
    });
    let pausing = crate::pause::Pausing::new(api.clone());
    let control: Arc<dyn fusion_nodes::nodes::Control> =
        Arc::new(crate::pause::NodeControl(pausing.clone()));
    let nodes = NodesApi::new(api.clone(), Some(control), log, on_event);
    // sandboxes on nodes (ADR-100): the chat's shell, exec.cli, OpenRefine… can run on one
    fusion_nodes::sandboxes::install(&nodes, &fusion_reads::api::home(&api));
    // pools of rented machines (ADR-107): off until a pool is made in Settings › Sandboxes
    fusion_nodes::rented::install(&nodes, &fusion_reads::api::home(&api));
    // DBpedia's questions reach a node over the node link (ADR-101)
    fusion_reads::dbpedia::set_via(nodes.dbpedia_via());
    let storage = StorageMore::new(api.clone(), Some(nodes.clone()));
    let me = Arc::new(Runtime {
        api: api.clone(),
        rt: rt.clone(),
        nodes: nodes.clone(),
        storage,
        pausing: pausing.clone(),
        sender: Mutex::new(None),
        watcher: Mutex::new(None),
        watch_task: Mutex::new(None),
        transcribing: Mutex::new(BTreeMap::new()),
        own_runs: Mutex::new(Vec::new()),
        host: host.to_string(),
        port,
        closing: AtomicBool::new(false),
        started: fusion_catalogue::clock::time(),
    });
    *lock(&weak) = Some(Arc::downgrade(&me));
    *lock(&pausing.runtime) = Arc::downgrade(&me);
    let _ = RUNTIME.set(me.clone());
    rt.spawn(keep_processing(me.clone()));
    {
        let _in = rt.enter();
        me.keep_asking_pauses();
    }
    if let Ok(cfg) = api.cfg() {
        fusion_reads::stopwords::configure(&cfg);
    }
    rt.spawn(keep_graph(me.clone()));
    if let Ok(st) = api.store() {
        let n = nodes.clone();
        let get_nodes: sends::GetNodes = Arc::new(move || {
            let n = n.clone();
            Box::pin(async move {
                let svc = n.ready().await?;
                Ok(Arc::new(ForSender(svc)) as Arc<dyn Nodes>)
            })
        });
        let m = Arc::downgrade(&me);
        let say: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |t: &str| {
            if let Some(me) = m.upgrade() {
                me.note(t);
            }
        });
        let sender = Sender::new(st.clone(), get_nodes, say, 120.0);
        if me.paused() {
            sender.pause(false);
        }
        if sends::pending(&st, 1).is_ok_and(|p| !p.is_empty()) {
            sender.poke(); // what was still to send when the API stopped
        }
        *lock(&me.sender) = Some(sender);
    }
    let auto = api
        .cfg()
        .map(|c| !matches!(c.get("watch_on_start"), Py::Bool(false)))
        .unwrap_or(true);
    if (watch || (auto && me.has_folders().unwrap_or(false)))
        && let Err(e) = me.start_watch()
    {
        me.note(&format!("watching: {}: {}", e.kind, e.message));
    }
    if let Ok(h) = me.here() {
        let m = Arc::downgrade(&me);
        let say: fusion_stores::copies::Log = Arc::new(move |t: &str| {
            if let Some(me) = m.upgrade() {
                me.note(t);
            }
        });
        let copier = Copier::new(
            h.cfg.clone(),
            h.env.clone(),
            h.home.clone(),
            say.clone(),
            300.0,
        );
        if me.paused() {
            copier.pause(false);
        }
        *lock(&me.storage.copier) = Some(copier);
        me.poke_copier();
        let p = pausing.clone();
        let paused: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || p.active());
        let snaps = Snapshotter::new(h, say, None, Some(paused), 60.0);
        snaps.start();
        *lock(&me.storage.snapshots) = Some(snaps);
    }
    // Off the start's path: the node's key may come from the OS secret store, and macOS can hold that read
    // until the owner answers its prompt (every rebuilt binary asks again). The API answers meanwhile.
    let m = Arc::downgrade(&me);
    tokio::spawn(async move {
        if let Err(e) = nodes.start().await
            && let Some(me) = m.upgrade()
        {
            me.note(&format!("nodes: {}: {}", e.kind, e.message));
        }
    });
    start_capture(&me);
    me
}

/// Screen capture (ADR-045): the recorder's thread (idle until the owner turns it on). A finished file with sound (the
/// microphone) goes to the watcher's queue like a recording dropped in a watched folder, so it's transcribed; one
/// without is catalogued as a video at once (`resource.added`). Either way the built-in flow `video-frames` keeps its
/// keyframes.
fn start_capture(me: &Arc<Runtime>) {
    let home = fusion_reads::api::home(&me.api);
    let ffmpeg = me
        .api
        .cfg()
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default();
    let m = Arc::downgrade(me);
    crate::capture::start(
        &home,
        &ffmpeg,
        Arc::new(move |p: &std::path::Path, sound: bool| {
            let Some(me) = m.upgrade() else {
                return;
            };
            if !sound {
                match crate::capture::catalogue(&me.api, p) {
                    Ok(id) => me.api.publish(&dict([
                        ("type", s("resource.added")),
                        ("resource_id", Py::Int(id.into())),
                    ])),
                    Err(e) => me.note(&format!("screen capture: {}: {}", e.kind, e.message)),
                }
                return;
            }
            if let Err(e) = me.start_watch() {
                me.note(&format!("screen capture: {}: {}", e.kind, e.message));
                return;
            }
            if let Some(w) = lock(&me.watcher).clone() {
                w.retry(&[p.to_string_lossy().into_owned()]);
            }
        }),
    );
}

/// The nodes' routes (pytts/web/nodes_api.py).
async fn nodes_route(me: &Runtime, route: &str, req: &Request) -> Result<Reply> {
    let n = &me.nodes;
    let id = req.param("id").to_string();
    let out = match route {
        "GET /api/nodes" => n.overview().await?,
        "POST /api/nodes/install" => n.install(),
        "POST /api/nodes" => n.add(req.json()?).await?,
        "POST /api/nodes/trust" => n.trust(req.json()?).await?,
        "PATCH /api/nodes/{id}" => n.change(&id, req.json()?).await?,
        "POST /api/nodes/{id}/update" => n.update(&id, req.json().ok()).await?,
        "DELETE /api/nodes/{id}" => n.forget(&id).await?,
        "POST /api/nodes/{id}/sync" => n.sync(&id).await?,
        "POST /api/nodes/sync" => n.sync_all().await?,
        _ => return Err(PyError::new("LookupError", format!("no route {route}"))),
    };
    Ok(Reply::ok(out))
}

/// The routes that reach the running parts: answered on the runtime (from the handler's blocking thread).
pub fn handle(route: &str, req: &Request) -> Option<Result<Reply>> {
    let me = get()?;
    if let Some(r) = me.rt.block_on(crate::pause::route(&me, route, req)) {
        return Some(r);
    }
    if let Some(r) = crate::system::route(&me, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::watch::route(&me, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::folders::route(&me, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::runs::route(&me, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::archive::route(&me, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::sensevoice::route(&me.api, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::repair::route_jobs(&me.api, route, req) {
        return Some(r);
    }
    if let Some(r) = crate::downloads::route(&me, route, req) {
        return Some(r);
    }
    if route.starts_with("GET /api/nodes") || route.contains(" /api/nodes") {
        return Some(me.rt.block_on(nodes_route(&me, route, req)));
    }
    if fusion_stores::storage_api::ROUTES.contains(&route) {
        let st = match me.api.store() {
            Ok(st) => st,
            Err(e) => return Some(Err(e)),
        };
        return me.rt.block_on(me.storage.handle(&st, route, req));
    }
    None
}
