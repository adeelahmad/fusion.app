//! Fakes for the engine's tests: resources in memory, an output store with a memo in memory, a host
//! whose pause the test sets, and steps that echo, fail, hang, sleep, shard and checkpoint.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_flow::{
    Catalog, Class, Commit, Committed, Feed, Flow, Host, ItemFilter, ItemInfo, Landed, Pause, Port,
    PortType, Readiness, ResourceView, Resources, RunId, RunInfo, Runner, RunnerConfig, Scope,
    Shard, Step, StepCtx, StepEnv, StepError, StepOutputs, StepSpec, Values, store::OutputStore,
    store::Page,
};
use serde_json::{Value, json};

pub fn view(id: i64, kind: &str, digest: Option<&str>) -> ResourceView {
    ResourceView {
        id,
        kind: kind.to_string(),
        path: Some(format!("/media/{kind}/{id}")),
        digest: digest.map(str::to_string),
        ..ResourceView::default()
    }
}

#[derive(Default)]
pub struct FakeResources {
    views: Mutex<BTreeMap<i64, ResourceView>>,
    arrivals: Mutex<Vec<i64>>,
    pub pages: AtomicUsize,
}

impl FakeResources {
    pub fn new() -> Arc<FakeResources> {
        Arc::new(FakeResources::default())
    }

    pub fn add(&self, v: ResourceView) {
        self.views.lock().unwrap().insert(v.id, v);
    }

    /// A new resource for live `resource.added` feeds.
    pub fn arrive(&self, v: ResourceView) {
        let id = v.id;
        self.add(v);
        self.arrivals.lock().unwrap().push(id);
    }
}

impl Resources for FakeResources {
    fn views(&self, ids: &[i64]) -> Result<Vec<ResourceView>, String> {
        let views = self.views.lock().unwrap();
        Ok(ids.iter().filter_map(|i| views.get(i).cloned()).collect())
    }

    fn page(
        &self,
        feed: &Feed,
        _takes: &fusion_flow::Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> Result<Page, String> {
        self.pages.fetch_add(1, Ordering::SeqCst);
        match feed {
            Feed::Scope { scope } => {
                let after = cursor.and_then(Value::as_i64).unwrap_or(i64::MIN);
                let views = self.views.lock().unwrap();
                let mut ids: Vec<i64> = views
                    .range(after.saturating_add(1)..)
                    .filter(|(_, v)| match scope {
                        Scope::Collection { id } => v.collections.contains(id),
                        _ => true,
                    })
                    .map(|(id, _)| *id)
                    .take(limit + 1)
                    .collect();
                let done = ids.len() <= limit;
                ids.truncate(limit);
                Ok(Page {
                    cursor: ids.last().map(|i| json!(i)).or_else(|| cursor.cloned()),
                    ids,
                    done,
                })
            }
            _ => {
                let at = cursor.and_then(Value::as_u64).unwrap_or(0) as usize;
                let arrivals = self.arrivals.lock().unwrap();
                let ids: Vec<i64> = arrivals.iter().skip(at).take(limit).copied().collect();
                Ok(Page {
                    cursor: Some(json!(at + ids.len())),
                    ids,
                    done: false,
                })
            }
        }
    }

    fn head(&self, _feed: &Feed) -> Result<Option<Value>, String> {
        Ok(Some(json!(self.arrivals.lock().unwrap().len())))
    }
}

#[derive(Default)]
pub struct FakeStore {
    memo: Mutex<HashMap<String, Values>>,
    pub commits: Mutex<Vec<Commit>>,
    pub batches: AtomicUsize,
    /// The next commits refused.
    pub refuse: AtomicUsize,
    /// Keep every commit (tests that look at them); off for the big ones.
    pub keep: AtomicBool,
    /// Where child resources are catalogued (ids from 1000).
    pub children_to: Mutex<Option<Arc<FakeResources>>>,
    next_child: AtomicUsize,
    /// The commit ledger: what was taken, by run and item.
    pub ledger: Mutex<HashMap<(String, i64), Landed>>,
    /// The app dies right after the store's transaction: commits are taken (and kept in the ledger), but the
    /// engine hears they weren't.
    pub dies_after: AtomicBool,
}

impl FakeStore {
    pub fn new() -> Arc<FakeStore> {
        let s = FakeStore::default();
        s.keep.store(true, Ordering::SeqCst);
        Arc::new(s)
    }

    pub fn memo_len(&self) -> usize {
        self.memo.lock().unwrap().len()
    }

    pub fn cached_commits(&self) -> Vec<Commit> {
        self.commits
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.what == Committed::Cached)
            .cloned()
            .collect()
    }
}

impl OutputStore for FakeStore {
    fn lookup(&self, key: &fusion_flow::MemoKey) -> Result<Option<Values>, String> {
        Ok(self.memo.lock().unwrap().get(&key.0).cloned())
    }

    fn commit(&self, batch: &[Commit]) -> Result<Vec<Vec<i64>>, String> {
        if self
            .refuse
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err("database is locked".into());
        }
        self.batches.fetch_add(1, Ordering::SeqCst);
        let mut memo = self.memo.lock().unwrap();
        let mut ledger = self.ledger.lock().unwrap();
        let mut made = Vec::new();
        let mut taken = Vec::new();
        for c in batch {
            if let Some(l) = ledger.get(&(c.run.0.clone(), c.item)) {
                made.push(l.children.clone());
                continue;
            }
            taken.push(c.clone());
            if let (Some(k), Committed::Ran { outputs, .. }) = (&c.memo, &c.what) {
                memo.insert(k.0.clone(), outputs.values.clone());
            }
            let mut ids = Vec::new();
            if let (Committed::Ran { outputs, .. }, Some(res)) =
                (&c.what, self.children_to.lock().unwrap().as_ref())
            {
                for child in &outputs.children {
                    let id = 1000 + self.next_child.fetch_add(1, Ordering::SeqCst) as i64;
                    let mut v = view(id, &child.kind, Some(&format!("child{id}")));
                    v.parent_id = Some(c.resource);
                    res.add(v);
                    ids.push(id);
                }
            }
            ledger.insert(
                (c.run.0.clone(), c.item),
                Landed {
                    run: c.run.clone(),
                    item: c.item,
                    values: match &c.what {
                        Committed::Ran { outputs, .. } => Some(outputs.values.clone()),
                        Committed::Cached => None,
                    },
                    memo: c.memo.clone(),
                    children: ids.clone(),
                },
            );
            made.push(ids);
        }
        if self.keep.load(Ordering::SeqCst) {
            self.commits.lock().unwrap().extend(taken);
        }
        if self.dies_after.load(Ordering::SeqCst) {
            return Err("the app stopped".into());
        }
        Ok(made)
    }

    fn landed(&self, items: &[(RunId, i64)]) -> Result<Vec<Landed>, String> {
        let ledger = self.ledger.lock().unwrap();
        Ok(items
            .iter()
            .filter_map(|(run, item)| ledger.get(&(run.0.clone(), *item)).cloned())
            .collect())
    }
}

#[derive(Default)]
pub struct FakeHost {
    pub pause: Mutex<Option<Pause>>,
    pub transcribing: AtomicBool,
    pub own: Mutex<Option<usize>>,
    pub events: Mutex<Vec<Value>>,
    /// (flow, resource) pairs a source keeps a flow off (ADR-060).
    pub refused: Mutex<Vec<(String, i64)>>,
    /// How far ahead of UTC the clock on the wall is, and whether there is nothing to start a schedule for (ADR-205).
    pub offset: std::sync::atomic::AtomicI64,
    pub idle: AtomicBool,
    /// A step whose feature is off (ADR-213).
    pub off: Mutex<Option<String>>,
}

impl FakeHost {
    pub fn new() -> Arc<FakeHost> {
        Arc::new(FakeHost::default())
    }

    pub fn set_pause(&self, p: Pause) {
        *self.pause.lock().unwrap() = Some(p);
    }

    pub fn events_of(&self, kind: &str) -> Vec<Value> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == kind)
            .cloned()
            .collect()
    }
}

impl Host for FakeHost {
    fn paused(&self) -> Pause {
        self.pause.lock().unwrap().unwrap_or(Pause::None)
    }

    fn transcribing(&self) -> bool {
        self.transcribing.load(Ordering::SeqCst)
    }

    fn own_limit(&self) -> Option<usize> {
        *self.own.lock().unwrap()
    }

    fn utc_offset(&self, _at: f64) -> i64 {
        self.offset.load(Ordering::SeqCst)
    }

    fn worth_starting(&self, _flow: &fusion_flow::Flow) -> bool {
        !self.idle.load(Ordering::SeqCst)
    }

    fn publish(&self, event: &Value) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn admits(&self, flow: &str, resource: &fusion_flow::ResourceView) -> bool {
        !self
            .refused
            .lock()
            .unwrap()
            .iter()
            .any(|(f, r)| f == flow && *r == resource.id)
    }

    fn off(&self, step: &str) -> Option<String> {
        (self.off.lock().unwrap().as_deref() == Some(step)).then(|| format!("{step} is off."))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// What a fake step does.
pub enum Behave {
    /// `{"out": {...}}` at once: its kind, the resource and what it got.
    Echo,
    /// The n-th call for a resource (and shard) fails with `errors[n]`; after them, it echoes.
    Fail(Vec<StepError>),
    /// Waits for its cancel token (cooperative) or forever (not).
    Hang {
        cooperative: bool,
    },
    /// Sleeps, then echoes; cooperative: a cancel ends it early.
    Sleep {
        ms: u64,
        cooperative: bool,
    },
    /// The first `n` calls sleep `ms` (stopping on cancel), the rest echo at once.
    SlowFirst {
        n: usize,
        ms: u64,
    },
    /// `n` shards (`s=000-000`...), each sleeping `ms`; puts out `[its shard key]`.
    Shards {
        n: usize,
        ms: u64,
    },
    /// Counts to `to` from its checkpoint, `ms` a step, saving each step; puts out the count.
    Countdown {
        to: u64,
        ms: u64,
    },
    /// Echoes its mapped input `items`, each element doubled.
    Double,
    /// Puts out this value on `out`.
    Const(Value),
    /// Puts out `items`: 0 to n - 1.
    Count(usize),
    /// Finds `n` emails inside its resource (child resources) and echoes.
    Split(usize),
    Panic,
}

pub struct Fake {
    pub spec: StepSpec,
    pub behave: Behave,
    pub calls: AtomicUsize,
    /// (resource, shard, attempt) of each call.
    pub seen: Mutex<Vec<(i64, String, u32)>>,
    tries: Mutex<HashMap<(i64, String), usize>>,
    pub cancels: AtomicUsize,
    pub blocked: Mutex<Option<String>>,
    /// Countdown: steps actually counted, over every call.
    pub counted: AtomicUsize,
    /// What it says its outputs depend on beside its params and inputs (`Step::memo_extra`).
    pub extra: Mutex<Option<Value>>,
}

impl Fake {
    pub fn new(spec: StepSpec, behave: Behave) -> Arc<Fake> {
        Arc::new(Fake {
            spec,
            behave,
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
            tries: Mutex::new(HashMap::new()),
            cancels: AtomicUsize::new(0),
            blocked: Mutex::new(None),
            counted: AtomicUsize::new(0),
            extra: Mutex::new(None),
        })
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// A step `kind` with a resource input `resource`, an optional Json input `in` and a Json output
    /// `out`.
    pub fn spec(kind: &str, class: Class) -> StepSpec {
        StepSpec::new(kind, 1, class)
            .input(Port::new("resource", PortType::Resource))
            .input(Port::new("in", PortType::Json).optional())
            .output(Port::new("out", PortType::Json))
            .params(json!({"type": "object", "properties": {"mode": {"type": "string", "default": "plain"}}}))
    }

    /// A step `kind` whose Json input `in` must be fed, with a Json output `out`.
    pub fn chain(kind: &str, class: Class) -> StepSpec {
        StepSpec::new(kind, 1, class)
            .input(Port::new("in", PortType::Json))
            .output(Port::new("out", PortType::Json))
    }

    fn echo(&self, ctx: &StepCtx<'_>, inputs: &Values) -> StepOutputs {
        let mut got = inputs.clone();
        got.remove("resource");
        StepOutputs::default().value(
            "out",
            json!({"step": self.spec.kind, "resource": ctx.resource.id, "got": got, "shard": ctx.shard.key}),
        )
    }
}

#[async_trait::async_trait]
impl Step for Fake {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        match self.blocked.lock().unwrap().clone() {
            Some(needs) => Readiness::Blocked(needs),
            None => Readiness::Ready,
        }
    }

    /// A node's param `server` names its lane (`remote:<server>`).
    fn lane(&self, params: &Value) -> String {
        match params.get("server").and_then(Value::as_str) {
            Some(server) => format!("remote:{server}"),
            None => self.spec.lane(),
        }
    }

    fn memo_extra(
        &self,
        _params: &Value,
        _resource: &ResourceView,
        _inputs: &Values,
        _env: &StepEnv,
    ) -> Option<Value> {
        self.extra.lock().unwrap().clone()
    }

    fn shards(&self, _ctx: &StepCtx<'_>, _inputs: &Values) -> Result<Vec<Shard>, StepError> {
        match self.behave {
            Behave::Shards { n, .. } => {
                Ok((0..n as u64).map(|i| Shard::range("s", i, i, 3)).collect())
            }
            _ => Ok(vec![Shard::whole()]),
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Values) -> Result<StepOutputs, StepError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap()
            .push((ctx.resource.id, ctx.shard.key.clone(), ctx.attempt));
        let nth = {
            let mut t = self.tries.lock().unwrap();
            let n = t
                .entry((ctx.resource.id, ctx.shard.key.clone()))
                .or_insert(0);
            *n += 1;
            *n - 1
        };
        match &self.behave {
            Behave::Echo => Ok(self.echo(&ctx, &inputs)),
            Behave::Fail(errors) => match errors.get(nth) {
                Some(e) => Err(e.clone()),
                None => Ok(self.echo(&ctx, &inputs)),
            },
            Behave::Hang { cooperative } => {
                if *cooperative {
                    ctx.cancel.cancelled().await;
                    self.cancels.fetch_add(1, Ordering::SeqCst);
                    Err(StepError::cancelled())
                } else {
                    std::future::pending::<()>().await;
                    Ok(StepOutputs::default())
                }
            }
            Behave::Sleep { ms, cooperative } => {
                let sleep = tokio::time::sleep(Duration::from_millis(*ms));
                if *cooperative {
                    tokio::select! {
                        _ = sleep => Ok(self.echo(&ctx, &inputs)),
                        _ = ctx.cancel.cancelled() => {
                            self.cancels.fetch_add(1, Ordering::SeqCst);
                            Err(StepError::cancelled())
                        }
                    }
                } else {
                    sleep.await;
                    Ok(self.echo(&ctx, &inputs))
                }
            }
            Behave::SlowFirst { n, ms } => {
                if call < *n {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(*ms)) => Ok(self.echo(&ctx, &inputs)),
                        _ = ctx.cancel.cancelled() => {
                            self.cancels.fetch_add(1, Ordering::SeqCst);
                            Err(StepError::cancelled())
                        }
                    }
                } else {
                    Ok(self.echo(&ctx, &inputs))
                }
            }
            Behave::Shards { ms, .. } => {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(*ms)) => {
                        Ok(StepOutputs::default().value("out", json!([ctx.shard.key])))
                    }
                    _ = ctx.cancel.cancelled() => {
                        self.cancels.fetch_add(1, Ordering::SeqCst);
                        Err(StepError::cancelled())
                    }
                }
            }
            Behave::Countdown { to, ms } => {
                let mut i = ctx
                    .checkpoint
                    .load()
                    .and_then(|v| v["i"].as_u64())
                    .unwrap_or(0);
                while i < *to {
                    tokio::time::sleep(Duration::from_millis(*ms)).await;
                    i += 1;
                    self.counted.fetch_add(1, Ordering::SeqCst);
                    ctx.checkpoint.save(&json!({"i": i}))?;
                    (ctx.progress)(i as f64 / *to as f64);
                }
                Ok(StepOutputs::default().value("out", json!(i)))
            }
            Behave::Split(n) => {
                let mut out = self.echo(&ctx, &inputs);
                out.children = (0..*n)
                    .map(|i| fusion_flow::step::NewResource {
                        kind: "email".into(),
                        part: Some(format!("msg:{i}")),
                        ..Default::default()
                    })
                    .collect();
                Ok(out)
            }
            Behave::Count(n) => {
                Ok(StepOutputs::default().value("items", json!((0..*n).collect::<Vec<usize>>())))
            }
            Behave::Double => {
                let items = inputs
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let doubled: Vec<Value> = items
                    .iter()
                    .map(|v| json!(v.as_i64().unwrap_or(0) * 2))
                    .collect();
                Ok(StepOutputs::default().value("out", Value::Array(doubled)))
            }
            Behave::Const(v) => Ok(StepOutputs::default().value("out", v.clone())),
            Behave::Panic => panic!("the fake step panics"),
        }
    }
}

/// A runner with fakes, in its own folder under the target's test folder (never /tmp).
pub struct Rig {
    pub runner: Arc<Runner>,
    pub res: Arc<FakeResources>,
    pub store: Arc<FakeStore>,
    pub host: Arc<FakeHost>,
}

pub fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("fusion-flow-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn config(
    dir: &std::path::Path,
    res: &Arc<FakeResources>,
    store: &Arc<FakeStore>,
) -> RunnerConfig {
    let mut cfg = RunnerConfig::new(
        dir.join("flows.db"),
        dir.join("work"),
        store.clone(),
        res.clone(),
    );
    cfg.seed = Some(7);
    cfg.lanes.cpu = Some(4);
    cfg
}

pub fn catalog(steps: &[Arc<Fake>]) -> Catalog {
    let mut cat = Catalog::new();
    for s in steps {
        cat.register(s.clone() as Arc<dyn Step>).unwrap();
    }
    cat
}

impl Rig {
    pub fn start(name: &str, steps: &[Arc<Fake>], tune: impl FnOnce(&mut RunnerConfig)) -> Rig {
        let dir = dir(name);
        let res = FakeResources::new();
        let store = FakeStore::new();
        let host = FakeHost::new();
        let mut cfg = config(&dir, &res, &store);
        tune(&mut cfg);
        let runner = Runner::start(cfg, catalog(steps), host.clone()).unwrap();
        Rig {
            runner,
            res,
            store,
            host,
        }
    }

    pub fn put(&self, flow: Value) {
        let flow: Flow = serde_json::from_value(flow).unwrap();
        self.runner.put_flow(flow).unwrap();
    }

    pub fn run(&self, flow: &str, scope: Scope) -> RunId {
        self.runner
            .start_run(flow, scope, Default::default())
            .unwrap()
    }

    pub fn info(&self, run: &RunId) -> RunInfo {
        self.runner.run_info(run).unwrap()
    }

    pub fn items(&self, run: &RunId) -> Vec<ItemInfo> {
        self.runner
            .items(run, &ItemFilter::default(), None, 1_000_000)
            .unwrap()
    }

    /// The run's first item (a default one until the feed has made it).
    pub fn first(&self, run: &RunId) -> ItemInfo {
        self.items(run).into_iter().next().unwrap_or_default()
    }

    pub fn count(&self, run: &RunId, node: &str, state: &str) -> i64 {
        self.info(run).counts[node][state].as_i64().unwrap_or(0)
    }
}

/// Polls `f` every 5 ms until it holds; panics after `secs`.
pub async fn until(secs: f64, what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        if start.elapsed().as_secs_f64() > secs {
            panic!("waited {secs} s for {what}");
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The same, for tests without a runtime of their own.
pub fn until_blocking(secs: f64, what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        if start.elapsed().as_secs_f64() > secs {
            panic!("waited {secs} s for {what}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A one-node flow over `step`.
pub fn one_node(id: &str, step: &str, extra: Value) -> Value {
    let mut node = json!({"id": "a", "step": step});
    if let (Some(n), Some(e)) = (node.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            n.insert(k.clone(), v.clone());
        }
    }
    json!({"format": 1, "id": id, "triggers": ["manual"], "nodes": [node]})
}
