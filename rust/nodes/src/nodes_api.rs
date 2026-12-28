//! pytts/web/nodes_api.py: nodes in the API: this node, the nodes it syncs with (status, what they
//! have), adding one over SSH (a job with the set-up's log), changing its device / environment / path
//! mappings, syncing now, forgetting one. The node service lives with the server process, so these
//! routes go live with the lift (unit 14): the server makes one `NodesApi` and sends the routes here.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::s;
use pycompat::{Dict, Py};

use crate::nodes::{self, Control, Ctx, Log, NodeService, OnEvent};
use crate::peer;
use crate::replicate::{blocking, head};

pub const ROUTES: [&str; 9] = [
    "GET /api/nodes",
    "POST /api/nodes",
    "POST /api/nodes/install",
    "POST /api/nodes/trust",
    "PATCH /api/nodes/{id}",
    "DELETE /api/nodes/{id}",
    "POST /api/nodes/{id}/sync",
    "POST /api/nodes/{id}/update",
    "POST /api/nodes/sync",
];

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

static SHARED: std::sync::Mutex<std::sync::Weak<NodesApi>> =
    std::sync::Mutex::new(std::sync::Weak::new());

/// This process's nodes side, once the server made it (the Monitor page asks the nodes for their readings).
pub fn shared() -> Option<Arc<NodesApi>> {
    SHARED.lock().unwrap_or_else(|p| p.into_inner()).upgrade()
}

/// The server's side of the nodes: its API, the node service once there is one, its own catalogue
/// connection.
pub struct NodesApi {
    api: Arc<Api>,
    rt: tokio::runtime::Handle,
    service: tokio::sync::Mutex<Option<Arc<NodeService>>>,
    own: std::sync::Mutex<Option<Arc<Store>>>,
    control: Option<Arc<dyn Control>>,
    log: Log,
    on_event: OnEvent,
}

impl NodesApi {
    pub fn new(
        api: Arc<Api>,
        control: Option<Arc<dyn Control>>,
        log: Log,
        on_event: OnEvent,
    ) -> Arc<NodesApi> {
        let me = Arc::new(NodesApi {
            api,
            rt: tokio::runtime::Handle::current(),
            service: tokio::sync::Mutex::new(None),
            own: std::sync::Mutex::new(None),
            control,
            log,
            on_event,
        });
        *SHARED.lock().unwrap_or_else(|p| p.into_inner()) = Arc::downgrade(&me);
        me
    }

    /// One question to a node, blocking, on its own thread, so it can be asked from anywhere (the API's handlers).
    pub fn ask_blocking(self: &Arc<Self>, node: &str, msg: Dict, timeout: f64) -> Result<Dict> {
        let me = self.clone();
        let node = node.to_string();
        let rt = self.rt.clone();
        std::thread::scope(|scope| {
            scope
                .spawn(move || rt.block_on(me.ask_node(&node, msg, timeout)))
                .join()
                .unwrap_or_else(|_| Err(PyError::new("ValueError", "the node link failed")))
        })
    }

    fn ctx(&self) -> Result<Ctx> {
        Ok(Ctx {
            cfg: (*self.api.cfg()?).clone(),
            env: self.api.env.clone(),
            paths: self.api.paths.clone(),
        })
    }

    /// This machine's nodes-link public key and name (what a rented machine trusts, ADR-107).
    pub fn me(&self) -> Result<(String, String)> {
        let ctx = self.ctx()?;
        Ok((nodes::identity(&ctx)?.pubkey(), ctx.node_name()))
    }

    fn store(&self) -> Result<Arc<Store>> {
        self.api.store()
    }

    /// Syncing gets its own connection: its writes waiting on another process's lock don't hold up
    /// the pages.
    fn own_store(&self) -> Result<Arc<Store>> {
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = own.as_ref() {
            return Ok(st.clone());
        }
        let st = Arc::new(Store::new(&self.api.db_path())?.open()?);
        *own = Some(st.clone());
        Ok(st)
    }

    async fn has_peers(&self) -> Result<bool> {
        let st = self.store()?;
        blocking(move || nodes::has_peers(&st)).await
    }

    async fn make(&self) -> Result<Arc<NodeService>> {
        let svc = NodeService::new(
            self.ctx()?,
            self.own_store()?,
            self.log.clone(),
            Some(self.on_event.clone()),
            None,
        )?;
        *svc.control.lock().unwrap_or_else(|e| e.into_inner()) = self.control.clone();
        Ok(svc)
    }

    /// With the API: the node service, once there's a node to talk to.
    pub async fn start(&self) -> Result<()> {
        if !self.ctx()?.cfg.get("node_enabled").truthy() {
            return Ok(());
        }
        let ctx = self.ctx()?;
        nodes::load_env(&ctx);
        if !self.has_peers().await? {
            return Ok(()); // it starts when the first node is added
        }
        let svc = self.make().await?;
        svc.start(None).await?;
        *self.service.lock().await = Some(svc);
        Ok(())
    }

    pub async fn stop(&self) {
        if let Some(svc) = self.service.lock().await.take() {
            svc.stop().await;
        }
        if let Some(st) = self.own.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = st.close();
        }
    }

    /// The node service (made, listening, when the first node needs it).
    pub async fn ready(&self) -> Result<Arc<NodeService>> {
        let mut guard = self.service.lock().await;
        if let Some(svc) = guard.as_ref() {
            return Ok(svc.clone());
        }
        let svc = self.make().await?;
        svc.start(Some(true)).await?;
        *guard = Some(svc.clone());
        Ok(svc)
    }

    /// A node by its id or its name (as Settings shows it).
    pub async fn find(&self, node: &str) -> Result<Dict> {
        let all = self.peers().await?;
        let by = |k: &str| {
            all.iter()
                .find(|p| !node.is_empty() && get(p, k).to_str() == node)
                .cloned()
        };
        by("id")
            .or_else(|| by("name"))
            .ok_or_else(|| db::key_error(format!("no node called {node}")))
    }

    /// One question to a node (by id or name) over the node link.
    pub async fn ask_node(&self, node: &str, msg: Dict, timeout: f64) -> Result<Dict> {
        let p = self.find(node).await?;
        let svc = self.ready().await?;
        svc.ask(&get(&p, "id").to_str(), msg, timeout).await
    }

    /// How DBpedia's questions reach a node (ADR-101): blocking, on its own thread, so it can be called from
    /// anywhere (the graph's workers, the API's handlers).
    pub fn dbpedia_via(self: &Arc<Self>) -> fusion_reads::dbpedia::Via {
        let me = Arc::downgrade(self);
        Arc::new(move |node: &str, msg: Dict| {
            let Some(me) = me.upgrade() else {
                return Err(PyError::new("ValueError", "Fusion is stopping"));
            };
            let node = node.to_string();
            let rt = me.rt.clone();
            std::thread::scope(|scope| {
                scope
                    .spawn(move || rt.block_on(me.ask_node(&node, msg, 120.0)))
                    .join()
                    .unwrap_or_else(|_| Err(PyError::new("ValueError", "the node link failed")))
            })
        })
    }

    /// The service, when there is one (the System page's status).
    pub async fn running(&self) -> Option<Arc<NodeService>> {
        self.service.lock().await.clone()
    }

    /// The nodes now (from any thread).
    pub fn peers_now(&self) -> Result<Vec<Dict>> {
        nodes::peers(&*self.store()?)
    }

    async fn peers(&self) -> Result<Vec<Dict>> {
        let st = self.store()?;
        blocking(move || nodes::peers(&st)).await
    }

    async fn peer(&self, pid: &str) -> Result<Dict> {
        self.peers()
            .await?
            .into_iter()
            .find(|p| get(p, "id").to_str() == pid)
            .ok_or_else(|| db::key_error(format!("no node {pid}")))
    }

    /// GET /api/nodes
    pub async fn overview(&self) -> Result<Py> {
        let ctx = self.ctx()?;
        let me = nodes::identity(&ctx)?;
        let (listening, why) = match self.service.lock().await.as_ref() {
            Some(svc) => (
                svc.listening(),
                svc.not_listening
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone(),
            ),
            None => (false, String::new()),
        };
        let port = fusion_reads::py::py_int(ctx.cfg.get("node_port"))
            .map_err(|e| PyError::parse(&e, "ValueError"))?;
        let this = d(vec![
            ("id", s(&me.id)),
            ("pubkey", s(me.pubkey())),
            ("port", Py::Int(port.into())),
            ("listening", Py::Bool(listening)),
            (
                "listen_error",
                if why.is_empty() { Py::None } else { s(&why) },
            ),
            ("info", Py::Dict(nodes::hello_info(&ctx))),
            ("enabled", Py::Bool(ctx.cfg.get("node_enabled").truthy())),
            ("noise", s(peer::noise_ready())),
            ("noise_missing", Py::List(Vec::new())),
            // another computer took this one's place (`turn`)
            (
                "replaced",
                Py::Bool(crate::turn::Turns::of(&ctx.home()).replaced()),
            ),
            // work kept here for other machines, and this one's work on each of them (`kept`, `handed`)
            ("kept", crate::kept::Kept::said(&ctx.home())),
            ("handed", crate::handed::Ledger::counts(&ctx.home())),
        ]);
        let all = self.peers().await?;
        Ok(Py::Dict(d(vec![
            ("self", Py::Dict(this)),
            ("nodes", Py::List(all.into_iter().map(Py::Dict).collect())),
        ])))
    }

    fn job(
        self: &Arc<Self>,
        kind: &str,
        title: &str,
        work: impl Fn(Arc<NodesApi>, Arc<fusion_reads::jobs::Job>) -> Result<Py> + Send + Sync + 'static,
    ) -> Py {
        let me = self.clone();
        let job = fusion_reads::jobs::new_job(
            &self.api,
            kind,
            title,
            Arc::new(move |job| work(me.clone(), job.clone())),
        );
        Py::Dict(d(vec![("job", s(&job.id))]))
    }

    /// POST /api/nodes/install: what Noise needs is built into this pytts: nothing to add.
    pub fn install(self: &Arc<Self>) -> Py {
        self.job("nodes", "Installing node support", |_, _| {
            Ok(Py::Dict(d(vec![("noise", s(""))])))
        })
    }

    /// POST /api/nodes: set a machine up over SSH (a job with its log).
    pub async fn add(self: &Arc<Self>, spec: Dict) -> Result<Py> {
        let service = self.ready().await?;
        let title = format!(
            "Setting up {}",
            if get(&spec, "name").truthy() {
                get(&spec, "name")
            } else {
                get(&spec, "host")
            }
            .to_str()
        );
        Ok(self.job("node", &title, move |me, job| {
            let ctx = me.ctx()?;
            let st = me.store()?;
            let emit: nodes::Emit = {
                let job = job.clone();
                Arc::new(move |ev: Dict| job.add(Py::Dict(ev)))
            };
            let res = me.rt.block_on(nodes::setup_node(
                &ctx,
                &st,
                &spec,
                emit,
                Some(service.clone()),
            ))?;
            let mut entry = fusion_reads::activity::Entry::new("settings");
            entry.detail = Some(Py::Dict(d(vec![
                ("node", get(&res, "id").clone()),
                ("host", get(&spec, "host").clone()),
            ])));
            me.api.log(&st, entry);
            Ok(Py::Dict(res))
        }))
    }

    /// POST /api/nodes/trust
    pub async fn trust(&self, body: Dict) -> Result<Py> {
        let (st, ctx) = (self.store()?, self.ctx()?);
        let addresses = Py::List(match get(&body, "addresses") {
            Py::List(x) => x.iter().map(|a| s(a.to_str())).collect(),
            _ => Vec::new(),
        });
        let options = match get(&body, "options") {
            Py::Dict(o) => Py::Dict(o.clone()),
            _ => Py::Dict(Dict::new()),
        };
        let (pubkey, name) = (
            fusion_reads::py::str_or_empty(get(&body, "pubkey")),
            fusion_reads::py::str_or_empty(get(&body, "name")),
        );
        let pid =
            blocking(move || nodes::add_peer(&st, &ctx, &pubkey, &name, &addresses, &options))
                .await?;
        self.ready().await?.poke();
        Ok(Py::Dict(d(vec![("id", s(pid))])))
    }

    /// PATCH /api/nodes/{id}: its name, addresses, path mappings, device, environment, transcribing.
    pub async fn change(&self, pid: &str, body: Dict) -> Result<Py> {
        let cur = self.peer(pid).await?;
        let mut opts = match get(&cur, "options") {
            Py::Dict(o) => o.clone(),
            _ => Dict::new(),
        };
        for k in ["paths", "transcribe", "device", "env"] {
            if let Some(v) = body.get_str(k) {
                opts.insert(s(k), v.clone());
            }
        }
        let mut changes = Dict::new();
        for k in ["name", "addresses"] {
            if let Some(v) = body.get_str(k) {
                changes.insert(s(k), v.clone());
            }
        }
        changes.insert(s("options"), Py::Dict(opts));
        let (st, id) = (self.store()?, pid.to_string());
        blocking(move || nodes::update_peer(&st, &id, &changes)).await?;
        Ok(Py::Dict(self.peer(pid).await?))
    }

    /// POST /api/nodes/{id}/update: this pytts copied to a node set up from here, restarted (a job).
    pub async fn update(self: &Arc<Self>, pid: &str, body: Option<Dict>) -> Result<Py> {
        let p = self.peer(pid).await?;
        let service = self.ready().await?;
        let password = body
            .map(|b| fusion_reads::py::str_or_empty(get(&b, "password")))
            .unwrap_or_default();
        let name = if get(&p, "name").truthy() {
            get(&p, "name").to_str()
        } else {
            head(pid, 7)
        };
        Ok(
            self.job("node", &format!("Updating {name}"), move |me, job| {
                let ctx = me.ctx()?;
                let emit: nodes::Emit = {
                    let job = job.clone();
                    Arc::new(move |ev: Dict| job.add(Py::Dict(ev)))
                };
                let res = me.rt.block_on(nodes::update_node(
                    &ctx,
                    &p,
                    emit,
                    &password,
                    Some(service.clone()),
                ))?;
                Ok(Py::Dict(res))
            }),
        )
    }

    /// DELETE /api/nodes/{id}
    pub async fn forget(&self, pid: &str) -> Result<Py> {
        let (st, id) = (self.store()?, pid.to_string());
        blocking(move || nodes::remove_peer(&st, &id)).await?;
        Ok(Py::None)
    }

    /// POST /api/nodes/{id}/sync
    pub async fn sync(&self, pid: &str) -> Result<Py> {
        let p = self.peer(pid).await?;
        Ok(Py::Dict(self.ready().await?.sync_peer(&p).await?))
    }

    /// POST /api/nodes/sync
    pub async fn sync_all(&self) -> Result<Py> {
        Ok(Py::Dict(self.ready().await?.sync_all().await?))
    }
}
