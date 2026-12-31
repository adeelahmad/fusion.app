//! Flow control and events (ADR-079): concurrency per key, throttle, rate limit, debounce, priority rules,
//! cancel on an event, `event:<name>` triggers, and the steps that sleep and wait for an event.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_flow::waits::{Sleep, WaitEvent};
use fusion_flow::{
    Catalog, Class, Event, Flow, ItemFilter, Port, PortType, ResourceView, RunId, Runner, Scope,
    Step, StepCtx, StepError, StepOutputs, StepSpec, Values,
};
use serde_json::{Value, json};

use crate::common::{FakeHost, FakeResources, FakeStore, config, dir, until};

/// Sleeps `ms`, recording how many of its calls run at once per folder and in all, and the order resources start.
struct Gauge {
    spec: StepSpec,
    ms: u64,
    now: Mutex<HashMap<String, usize>>,
    most: Mutex<HashMap<String, usize>>,
    order: Mutex<Vec<i64>>,
    calls: AtomicUsize,
}

impl Gauge {
    fn new(ms: u64) -> Arc<Gauge> {
        Arc::new(Gauge {
            spec: StepSpec::new("t.gauge", 1, Class::Cpu)
                .input(Port::new("resource", PortType::Resource))
                .output(Port::new("out", PortType::Json))
                .memo(false),
            ms,
            now: Mutex::new(HashMap::new()),
            most: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        })
    }

    fn most(&self, folder: &str) -> usize {
        self.most.lock().unwrap().get(folder).copied().unwrap_or(0)
    }
}

fn folder(v: &ResourceView) -> String {
    v.path
        .as_deref()
        .and_then(|p| p.rsplit_once('/'))
        .map(|(d, _)| d.to_string())
        .unwrap_or_default()
}

#[async_trait::async_trait]
impl Step for Gauge {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Values) -> Result<StepOutputs, StepError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.order.lock().unwrap().push(ctx.resource.id);
        let f = folder(ctx.resource);
        for k in [f.clone(), "*".to_string()] {
            let n = {
                let mut now = self.now.lock().unwrap();
                let n = now.entry(k.clone()).or_insert(0);
                *n += 1;
                *n
            };
            let mut most = self.most.lock().unwrap();
            let m = most.entry(k).or_insert(0);
            *m = (*m).max(n);
        }
        tokio::time::sleep(Duration::from_millis(self.ms)).await;
        let mut now = self.now.lock().unwrap();
        for k in [f, "*".to_string()] {
            if let Some(n) = now.get_mut(&k) {
                *n -= 1;
            }
        }
        Ok(StepOutputs::default().value("out", json!(ctx.resource.id)))
    }
}

struct Rig {
    runner: Arc<Runner>,
    res: Arc<FakeResources>,
}

fn start(name: &str, steps: Vec<Arc<dyn Step>>, cpu: usize) -> Rig {
    let d = dir(name);
    let res = FakeResources::new();
    let store = FakeStore::new();
    let mut cfg = config(&d, &res, &store);
    cfg.lanes.cpu = Some(cpu);
    let mut cat = Catalog::new();
    for s in steps {
        cat.register(s).unwrap();
    }
    cat.register(Arc::new(Sleep::new())).unwrap();
    cat.register(Arc::new(WaitEvent::new())).unwrap();
    let runner = Runner::start(cfg, cat, FakeHost::new()).unwrap();
    Rig { runner, res }
}

impl Rig {
    fn add(&self, id: i64, kind: &str, folder: &str) {
        self.res.add(ResourceView {
            id,
            kind: kind.into(),
            path: Some(format!("{folder}/{id}")),
            ..Default::default()
        });
    }

    fn put(&self, flow: Value) {
        let f: Flow = serde_json::from_value(flow).unwrap();
        self.runner.put_flow(f).unwrap();
    }

    fn run(&self, flow: &str, ids: Vec<i64>) -> RunId {
        self.runner
            .start_run(flow, Scope::Ids { ids }, Default::default())
            .unwrap()
    }

    fn state(&self, run: &RunId) -> String {
        self.runner.run_info(run).unwrap().state
    }

    fn items(&self, run: &RunId) -> Vec<fusion_flow::ItemInfo> {
        self.runner
            .items(run, &ItemFilter::default(), None, 10_000)
            .unwrap()
    }

    async fn finished(&self, run: &RunId, secs: f64) {
        until(secs, "the run to end", || {
            matches!(self.state(run).as_str(), "done" | "failed" | "cancelled")
        })
        .await;
    }
}

fn gauge_flow(id: &str, extra: Value) -> Value {
    let mut f = json!({"format": 1, "id": id, "triggers": ["manual"],
                       "nodes": [{"id": "g", "step": "t.gauge"}]});
    for (k, v) in extra.as_object().unwrap() {
        f[k] = v.clone();
    }
    f
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrency_per_key_gives_each_folder_its_own_places() {
    let g = Gauge::new(80);
    let rig = start("ctl-concurrency", vec![g.clone()], 8);
    // a busy folder with ten files and a quiet one with two; one place per folder
    for id in 1..=10 {
        rig.add(id, "audio", "/busy");
    }
    rig.add(11, "audio", "/quiet");
    rig.add(12, "audio", "/quiet");
    rig.put(gauge_flow(
        "f",
        json!({"concurrency": [{"limit": 1, "key": "folder"}]}),
    ));
    let run = rig.run("f", (1..=12).collect());
    rig.finished(&run, 20.0).await;
    assert_eq!(rig.state(&run), "done");
    assert_eq!(g.calls.load(Ordering::SeqCst), 12);
    assert_eq!(g.most("/busy"), 1);
    assert_eq!(g.most("/quiet"), 1);
    // the quiet folder didn't wait behind the busy one: both of its files were among the first four started
    let order = g.order.lock().unwrap().clone();
    let early: Vec<i64> = order.iter().take(4).copied().collect();
    assert!(early.contains(&11) && early.contains(&12), "{order:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_wide_concurrency_limit_holds_across_runs() {
    let g = Gauge::new(60);
    let rig = start("ctl-concurrency-all", vec![g.clone()], 8);
    for id in 1..=8 {
        rig.add(id, "audio", "/a");
    }
    rig.put(gauge_flow("f", json!({"concurrency": [{"limit": 2}]})));
    let a = rig.run("f", (1..=4).collect());
    let b = rig.run("f", (5..=8).collect());
    rig.finished(&a, 20.0).await;
    rig.finished(&b, 20.0).await;
    assert_eq!(g.calls.load(Ordering::SeqCst), 8);
    assert_eq!(g.most("*"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_throttle_holds_starts_back_and_drops_none() {
    let g = Gauge::new(1);
    let rig = start("ctl-throttle", vec![g.clone()], 8);
    for id in 1..=4 {
        rig.add(id, "audio", "/a");
    }
    rig.put(gauge_flow(
        "f",
        json!({"throttle": {"limit": 2, "period": "2s"}}),
    ));
    let run = rig.run("f", (1..=4).collect());
    until(5.0, "two to start and two to wait", || {
        let items = rig.items(&run);
        items.iter().filter(|i| i.state == "done").count() == 2
            && items.iter().filter(|i| i.state == "retry").count() == 2
    })
    .await;
    let waiting = rig
        .items(&run)
        .into_iter()
        .find(|i| i.state == "retry")
        .unwrap();
    assert!(waiting.error.unwrap_or_default().contains("throttle"));
    assert_eq!(g.calls.load(Ordering::SeqCst), 2);
    rig.finished(&run, 10.0).await;
    assert_eq!(rig.state(&run), "done");
    assert_eq!(g.calls.load(Ordering::SeqCst), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rate_limit_skips_past_the_limit_per_key() {
    let g = Gauge::new(1);
    let rig = start("ctl-rate", vec![g.clone()], 8);
    for id in 1..=3 {
        rig.add(id, "audio", "/a");
    }
    for id in 4..=6 {
        rig.add(id, "audio", "/b");
    }
    rig.put(gauge_flow(
        "f",
        json!({"rate_limit": {"limit": 2, "period": "1h", "key": "folder"}}),
    ));
    let run = rig.run("f", (1..=6).collect());
    rig.finished(&run, 10.0).await;
    let items = rig.items(&run);
    assert_eq!(items.iter().filter(|i| i.state == "done").count(), 4);
    let skipped: Vec<_> = items.iter().filter(|i| i.state == "skipped").collect();
    assert_eq!(skipped.len(), 2);
    assert!(
        skipped[0]
            .error
            .clone()
            .unwrap_or_default()
            .contains("rate_limited")
    );
    // the next run within the hour starts none of them
    let again = rig.run("f", vec![1, 4]);
    rig.finished(&again, 10.0).await;
    assert!(rig.items(&again).iter().all(|i| i.state == "skipped"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_debounce_runs_only_the_last_of_a_burst() {
    let g = Gauge::new(1);
    let rig = start("ctl-debounce", vec![g.clone()], 8);
    for id in 1..=3 {
        rig.add(id, "audio", "/a");
    }
    rig.put(gauge_flow(
        "f",
        json!({"debounce": {"period": "1s", "key": "folder"}}),
    ));
    let first = rig.run("f", vec![1]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second = rig.run("f", vec![2]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let third = rig.run("f", vec![3]);
    for r in [&first, &second, &third] {
        rig.finished(r, 10.0).await;
    }
    assert_eq!(*g.order.lock().unwrap(), vec![3]);
    let skipped = rig.items(&first)[0].clone();
    assert_eq!(skipped.state, "skipped");
    assert!(skipped.error.unwrap_or_default().contains("debounced"));
    assert_eq!(rig.items(&second)[0].state, "skipped");
    assert_eq!(rig.items(&third)[0].state, "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_rules_put_favoured_resources_first() {
    let g = Gauge::new(20);
    let rig = start("ctl-priority", vec![g.clone()], 1);
    for id in 1..=6 {
        rig.add(id, if id > 4 { "video" } else { "audio" }, "/a");
    }
    rig.put(gauge_flow(
        "f",
        json!({"priority": {"run": [{"when": {"op": "kind", "any": ["video"]}, "add": 300}]}}),
    ));
    let run = rig.run("f", (1..=6).collect());
    rig.finished(&run, 10.0).await;
    let order = g.order.lock().unwrap().clone();
    assert_eq!(&order[..2], &[5, 6], "{order:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_that_can_wait_lets_the_rest_go_first() {
    let read = Gauge::new(5);
    let waiting = |kind: &str, waits: u8| {
        let mut g = Gauge::new(5);
        let s = Arc::get_mut(&mut g).unwrap();
        s.spec.kind = kind.into();
        s.spec.waits = waits;
        g
    };
    let steps: Vec<Arc<dyn Step>> = vec![read, waiting("t.slow", 2), waiting("t.index", 1)];
    let rig = start("ctl-wait", steps, 1);
    for id in 1..=6 {
        rig.add(id, "audio", "/a");
    }
    rig.put(json!({"format": 1, "id": "f", "triggers": ["manual"],
                   "nodes": [{"id": "facts", "step": "t.slow"}, {"id": "meaning", "step": "t.index"},
                             {"id": "text", "step": "t.gauge"}]}));
    // another flow's run counts too
    rig.put(gauge_flow("later", json!({})));
    let run = rig.run("f", (1..=6).collect());
    let later = rig.run("later", (1..=6).collect());
    rig.finished(&run, 10.0).await;
    let mut items = rig.items(&run);
    items.extend(rig.items(&later));
    items.sort_by(|a, b| {
        a.started
            .partial_cmp(&b.started)
            .unwrap()
            .then(a.id.cmp(&b.id))
    });
    let order: Vec<&str> = items.iter().map(|i| i.node.as_str()).collect();
    let first = order.iter().filter(|n| **n == "facts").count();
    assert_eq!(first, 6, "{order:?}");
    // (one may have started before the second run was there)
    assert!(
        order[order.len() - 5..].iter().all(|n| *n == "facts"),
        "{order:?}"
    );
    // what files are found by comes between
    let at = |node: &str| order.iter().rposition(|n| *n == node);
    assert!(at("text") < at("meaning"), "{order:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_for_an_event_about_its_resource_and_times_out_without_one() {
    let g = Gauge::new(1);
    let rig = start("ctl-wait", vec![g.clone()], 4);
    rig.add(1, "audio", "/a");
    rig.add(2, "audio", "/a");
    rig.put(json!({"format": 1, "id": "f", "triggers": ["manual"],
        "nodes": [{"id": "w", "step": "flow.wait_event",
                   "params": {"event": "review.done", "timeout": "2s",
                              "if": {"path": "/ok", "cmp": "eq", "value": true}}},
                  {"id": "g", "step": "t.gauge"}],
        "edges": [{"from": "w.value", "to": "g.go"}]}));
    let run = rig.run("f", vec![1, 2]);
    until(5.0, "both to wait", || {
        rig.items(&run)
            .iter()
            .filter(|i| i.state == "retry")
            .count()
            == 2
    })
    .await;
    // about another resource, or failing the test: nothing moves
    rig.runner.send_event(Event {
        name: "review.done".into(),
        resources: vec![1],
        data: json!({"ok": false}),
        at: 0.0,
    });
    rig.runner.send_event(Event {
        name: "review.done".into(),
        resources: vec![1],
        data: json!({"ok": true}),
        at: 0.0,
    });
    until(5.0, "resource 1 to go on", || {
        g.order.lock().unwrap().contains(&1)
    })
    .await;
    rig.finished(&run, 10.0).await;
    let items = rig.items(&run);
    let w1 = items
        .iter()
        .find(|i| i.node == "w" && i.resource == 1)
        .unwrap();
    let w2 = items
        .iter()
        .find(|i| i.node == "w" && i.resource == 2)
        .unwrap();
    let io = |id: i64| rig.runner.item_values(&run, id).unwrap()["outputs"].clone();
    let out1 = io(w1.id);
    assert_eq!(out1["event"]["data"]["ok"], json!(true), "{out1:?}");
    assert_eq!(out1["timed_out"], json!(false));
    let out2 = io(w2.id);
    assert_eq!(out2["timed_out"], json!(true));
    assert!(out2["event"].is_null());
    // the heard events are kept with what took them
    let heard = rig.runner.events_heard(Some("review.done"), 10).unwrap();
    assert_eq!(heard.len(), 2);
    assert_eq!(heard[0]["took"][0], json!(format!("wait:{}", w1.id)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sleep_waits_then_goes_on() {
    let g = Gauge::new(1);
    let rig = start("ctl-sleep", vec![g.clone()], 4);
    rig.add(1, "audio", "/a");
    rig.put(json!({"format": 1, "id": "f", "triggers": ["manual"],
        "nodes": [{"id": "s", "step": "flow.sleep", "params": {"for": "1s"}},
                  {"id": "g", "step": "t.gauge"}],
        "edges": [{"from": "s.value", "to": "g.go"}]}));
    let t0 = std::time::Instant::now();
    let run = rig.run("f", vec![1]);
    until(3.0, "the sleep to wait", || {
        rig.items(&run).iter().any(|i| i.state == "retry")
    })
    .await;
    assert_eq!(g.calls.load(Ordering::SeqCst), 0);
    rig.finished(&run, 10.0).await;
    assert_eq!(rig.state(&run), "done");
    assert!(t0.elapsed() >= Duration::from_millis(900));
    assert_eq!(g.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_on_an_event_stops_that_resource_only() {
    let g = Gauge::new(1);
    let rig = start("ctl-cancel", vec![g.clone()], 4);
    rig.add(1, "audio", "/a");
    rig.add(2, "audio", "/a");
    rig.put(json!({"format": 1, "id": "f", "triggers": ["manual"],
        "cancel_on": [{"event": "tag.added", "if": {"path": "/tag", "cmp": "eq", "value": "skip"}}],
        "nodes": [{"id": "s", "step": "flow.sleep", "params": {"for": "2s"}},
                  {"id": "g", "step": "t.gauge"}],
        "edges": [{"from": "s.value", "to": "g.go"}]}));
    let run = rig.run("f", vec![1, 2]);
    until(3.0, "both to sleep", || {
        rig.items(&run)
            .iter()
            .filter(|i| i.state == "retry")
            .count()
            == 2
    })
    .await;
    // the app's own event, as the bus sends it
    rig.runner
        .observe(&json!({"type": "tag.added", "resource": "x2", "tag": "skip"}));
    until(3.0, "resource 2 to be cancelled", || {
        rig.items(&run)
            .iter()
            .any(|i| i.resource == 2 && i.state == "cancelled")
    })
    .await;
    rig.finished(&run, 10.0).await;
    assert_eq!(*g.order.lock().unwrap(), vec![1]);
    let c = rig
        .items(&run)
        .into_iter()
        .find(|i| i.resource == 2)
        .unwrap();
    assert!(c.error.unwrap_or_default().contains("tag.added"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_trigger_takes_the_resources_an_event_names() {
    let g = Gauge::new(1);
    let rig = start("ctl-event-trigger", vec![g.clone()], 4);
    rig.add(7, "document", "/a");
    rig.add(8, "document", "/a");
    rig.put(
        json!({"format": 1, "id": "paid", "triggers": ["event:invoice.paid"],
                   "nodes": [{"id": "g", "step": "t.gauge"}]}),
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ev = Event::from_request(
        &json!({"name": "invoice.paid", "resources": [7, "x8"], "data": {"n": 1}}),
    )
    .unwrap();
    rig.runner.send_event(ev);
    until(5.0, "both to run", || g.calls.load(Ordering::SeqCst) == 2).await;
    let heard = rig.runner.events_heard(None, 10).unwrap();
    assert!(
        heard[0]["took"][0]
            .as_str()
            .unwrap_or("")
            .starts_with("run:")
    );
}

#[test]
fn the_format_reads_writes_and_checks_flow_control() {
    let mut cat = Catalog::new();
    cat.register(Gauge::new(1)).unwrap();
    let f: Flow = serde_json::from_value(gauge_flow(
        "f",
        json!({"concurrency": [{"limit": 2, "key": "folder", "scope": "all"}],
               "throttle": {"limit": 10, "period": "1m", "burst": 2},
               "rate_limit": {"limit": 1, "period": 3600},
               "debounce": {"period": "30s", "timeout": "5m"},
               "priority": {"run": [{"when": {"op": "kind", "any": ["audio"]}, "add": 60}]},
               "cancel_on": [{"event": "tag.added", "match": "resource"}],
               "retries": 1}),
    ))
    .unwrap();
    assert!(f.validate(&cat).is_empty(), "{:?}", f.validate(&cat));
    let back: Value = serde_json::from_str(&f.to_json()).unwrap();
    assert_eq!(back["throttle"]["period"], json!("1m"));
    assert_eq!(back["rate_limit"]["period"], json!(3600.0));
    assert_eq!(back["concurrency"][0]["scope"], json!("all"));
    assert_eq!(back["retries"], json!(1));
    let plan = f.compile(&cat).unwrap();
    assert_eq!(plan.nodes[0].retry.waits_s.len(), 1);
    let bad: Flow = serde_json::from_value(gauge_flow(
        "f",
        json!({"concurrency": [{"limit": 0}], "debounce": {"period": "soon"},
               "triggers": ["event:bad name"]}),
    ))
    .unwrap();
    let p = bad.validate(&cat);
    assert!(p.iter().any(|p| p.code == "flow_control"), "{p:?}");
    assert!(p.iter().any(|p| p.code == "trigger"), "{p:?}");
}

// ---- traces, logs, metrics and bulk actions (ADR-079 part 2) ----

/// Fails its first try (a transient error), logging each try; then passes. `always`: it never passes.
struct Flaky {
    spec: StepSpec,
    always: bool,
}

impl Flaky {
    fn new(always: bool) -> Arc<Flaky> {
        Arc::new(Flaky {
            spec: StepSpec::new("t.flaky", 1, Class::Cpu)
                .input(Port::new("resource", PortType::Resource))
                .output(Port::new("out", PortType::Json))
                .memo(false),
            always,
        })
    }
}

#[async_trait::async_trait]
impl Step for Flaky {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Values) -> Result<StepOutputs, StepError> {
        ctx.log("info", "trying", json!({"attempt": ctx.attempt}));
        if self.always {
            return Err(StepError::permanent("it never works"));
        }
        if ctx.attempt == 1 {
            return Err(StepError::transient("not yet"));
        }
        Ok(StepOutputs::default().value("out", json!(ctx.resource.id)))
    }
}

fn flaky_flow(id: &str) -> Value {
    json!({"format": 1, "id": id, "triggers": ["manual"],
           "nodes": [{"id": "x", "step": "t.flaky", "retry": {"waits_s": [0, 0], "jitter": 0}}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trace_shows_every_try_and_the_log_lines() {
    let rig = start("ctl-trace", vec![Flaky::new(false)], 4);
    rig.add(1, "audio", "/a");
    rig.add(2, "audio", "/a");
    rig.put(flaky_flow("f"));
    let run = rig.run("f", vec![1, 2]);
    rig.finished(&run, 10.0).await;
    assert_eq!(rig.state(&run), "done");
    let t = rig.runner.trace(&run, Some(1), 1000).unwrap();
    let spans = t["spans"].as_array().unwrap();
    let states: Vec<&str> = spans.iter().map(|s| s["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["retry", "done"], "{t}");
    for s in spans {
        assert_eq!(s["step"], "t.flaky");
        assert_eq!(s["resource"], 1);
        let (q, st, end) = (
            s["queued"].as_f64().unwrap(),
            s["started"].as_f64().unwrap(),
            s["ended"].as_f64().unwrap(),
        );
        assert!(q <= st && st <= end, "{s}");
    }
    assert_eq!(spans[0]["error"].as_str().unwrap(), "not yet");
    assert_eq!(spans[1]["attempt"], 2);
    let logs = t["logs"].as_array().unwrap();
    // the step's two lines, and the engine's line on the first failure
    let steps = logs.iter().filter(|l| l["msg"] == "trying").count();
    assert_eq!(steps, 2, "{t}");
    assert!(
        logs.iter()
            .any(|l| l["level"] == "warn" && l["msg"].as_str().unwrap().contains("not yet")),
        "{t}"
    );
    // the whole run: both resources
    let all = rig.runner.trace(&run, None, 1000).unwrap();
    assert_eq!(all["spans"].as_array().unwrap().len(), 4);
    assert!(rig.runner.trace(&RunId("nope".into()), None, 10).is_err());

    let m = rig.runner.metrics(1.0, 60.0, Some("f")).unwrap();
    assert_eq!(m["totals"]["done"], 2, "{m}");
    assert_eq!(m["totals"]["retried"], 2, "{m}");
    assert_eq!(m["totals"]["runs"], 1, "{m}");
    let series = m["series"].as_array().unwrap();
    assert_eq!(
        series
            .iter()
            .map(|p| p["done"].as_i64().unwrap())
            .sum::<i64>(),
        2
    );
    assert_eq!(m["steps"][0]["node"], "x");
    assert_eq!(m["now"]["running"], 0);
    let other = rig.runner.metrics(1.0, 60.0, Some("other")).unwrap();
    assert_eq!(other["totals"]["done"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bulk_actions_retry_and_run_failed_files_again() {
    let rig = start("ctl-bulk", vec![Flaky::new(true)], 4);
    for id in 1..=3 {
        rig.add(id, "audio", "/a");
    }
    rig.put(flaky_flow("f"));
    let run = rig.run("f", vec![1, 2, 3]);
    rig.finished(&run, 10.0).await;
    assert_eq!(
        rig.items(&run)
            .iter()
            .filter(|i| i.state == "failed")
            .count(),
        3
    );
    let m = rig.runner.metrics(1.0, 60.0, None).unwrap();
    assert_eq!(m["totals"]["failed"], 3, "{m}");
    assert_eq!(m["errors"].as_array().unwrap().len(), 3);

    let r = rig.runner.bulk("retry", Some("f"), 0.0, &[]).unwrap();
    assert_eq!(r["count"], 3, "{r}");
    assert_eq!(r["runs"][0], run.0.as_str());
    rig.finished(&run, 10.0).await;

    let r = rig.runner.bulk("rerun", None, 0.0, &[]).unwrap();
    assert_eq!(r["count"], 3, "{r}");
    let new = RunId(r["runs"][0].as_str().unwrap().to_string());
    assert_ne!(new, run);
    rig.finished(&new, 10.0).await;
    assert_eq!(rig.items(&new).len(), 3);

    // nothing in another flow; and an action that isn't one
    let r = rig.runner.bulk("retry", Some("other"), 0.0, &[]).unwrap();
    assert_eq!(r["count"], 0);
    assert!(rig.runner.bulk("explode", None, 0.0, &[]).is_err());
}
