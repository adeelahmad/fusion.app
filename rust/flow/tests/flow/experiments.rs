//! Shadows, A/B variants and scores (ADR-079 part 3): a shadow runs on what its flow takes and writes nothing, sends
//! nothing; variants split a live flow's resources by weight; nodes keep scores; two flows compare.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fusion_flow::step::Role;
use fusion_flow::{
    Catalog, Class, Event, Flow, ItemFilter, Port, PortType, ResourceView, RunId, Runner, Scope,
    ScoreIn, Step, StepCtx, StepError, StepOutputs, StepSpec, Values,
};
use serde_json::{Value, json};

use crate::common::{FakeHost, FakeResources, FakeStore, config, dir, until};

/// Puts out `quality`: the resource's id times its `k` param, and whether that is over 10.
struct Measure {
    spec: StepSpec,
}

#[async_trait::async_trait]
impl Step for Measure {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Values) -> Result<StepOutputs, StepError> {
        let k = ctx.params["k"].as_f64().unwrap_or(1.0);
        let q = ctx.resource.id as f64 * k;
        Ok(StepOutputs::default()
            .value("quality", json!(q))
            .value("good", json!(q > 10.0)))
    }
}

/// Sends something out (an output step): counts its calls.
struct Send {
    spec: StepSpec,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Step for Send {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, _ctx: StepCtx<'_>, _inputs: Values) -> Result<StepOutputs, StepError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(StepOutputs::default().value("sent", json!(true)))
    }
}

struct Rig {
    runner: Arc<Runner>,
    res: Arc<FakeResources>,
    store: Arc<FakeStore>,
    send: Arc<Send>,
}

fn start(name: &str) -> Rig {
    let d = dir(name);
    let res = FakeResources::new();
    let store = FakeStore::new();
    let cfg = config(&d, &res, &store);
    let mut cat = Catalog::new();
    cat.register(Arc::new(Measure {
        spec: StepSpec::new("t.measure", 1, Class::Cpu)
            .input(Port::new("resource", PortType::Resource))
            .output(Port::new("quality", PortType::Json))
            .output(Port::new("good", PortType::Json))
            .params(
                json!({"type": "object", "properties": {"k": {"type": "number", "default": 1}}}),
            )
            .memo(false),
    }))
    .unwrap();
    let send = Arc::new(Send {
        spec: StepSpec::new("t.send", 1, Class::Io)
            .input(Port::new("value", PortType::Json))
            .output(Port::new("sent", PortType::Json))
            .role(Role::Output)
            .memo(false),
        calls: AtomicUsize::new(0),
    });
    cat.register(send.clone()).unwrap();
    let runner = Runner::start(cfg, cat, FakeHost::new()).unwrap();
    Rig {
        runner,
        res,
        store,
        send,
    }
}

impl Rig {
    fn add(&self, ids: impl IntoIterator<Item = i64>) {
        for id in ids {
            self.res.add(ResourceView {
                id,
                kind: "audio".into(),
                path: Some(format!("/a/{id}")),
                ..Default::default()
            });
        }
    }

    fn put(&self, flow: Value) {
        let f: Flow = serde_json::from_value(flow).unwrap();
        self.runner.put_flow(f).unwrap();
    }

    fn runs_of(&self, flow: &str) -> Vec<RunId> {
        self.runner
            .runs(100)
            .unwrap()
            .into_iter()
            .filter(|r| r.flow == flow)
            .map(|r| RunId(r.id))
            .collect()
    }

    fn done(&self, run: &RunId, node: &str) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .runner
            .items(run, &ItemFilter::default(), None, 10_000)
            .unwrap()
            .into_iter()
            .filter(|i| i.node == node && matches!(i.state.as_str(), "done" | "cached"))
            .map(|i| i.resource)
            .collect();
        ids.sort();
        ids
    }

    fn state_of(&self, run: &RunId, node: &str, resource: i64) -> String {
        self.runner
            .items(run, &ItemFilter::default(), None, 10_000)
            .unwrap()
            .into_iter()
            .find(|i| i.node == node && i.resource == resource)
            .map(|i| i.state)
            .unwrap_or_default()
    }
}

fn measured(id: &str, k: f64, extra: Value) -> Value {
    let mut f = json!({"format": 1, "id": id, "triggers": ["event:go"],
        "nodes": [{"id": "m", "step": "t.measure", "params": {"k": k}, "score": {"name": "quality", "from": "quality"}},
                  {"id": "s", "step": "t.send"}],
        "edges": [{"from": "m.good", "to": "s.value"}]});
    for (k, v) in extra.as_object().unwrap() {
        f[k] = v.clone();
    }
    f
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shadow_runs_beside_its_flow_and_writes_and_sends_nothing() {
    let rig = start("exp-shadow");
    rig.add(1..=4);
    rig.put(measured("main", 1.0, json!({})));
    rig.put(measured(
        "try",
        5.0,
        json!({"shadow_of": "main", "triggers": []}),
    ));
    until(5.0, "both live runs", || {
        !rig.runs_of("main").is_empty() && !rig.runs_of("try").is_empty()
    })
    .await;
    let commits_before = rig.store.commits.lock().unwrap().len();
    rig.runner.send_event(Event {
        name: "go".into(),
        resources: vec![1, 2, 3, 4],
        data: Value::Null,
        at: 0.0,
    });
    let main = rig.runs_of("main")[0].clone();
    let shadow = rig.runs_of("try")[0].clone();
    assert_eq!(rig.runner.run_info(&shadow).unwrap().trigger, "shadow:main");
    until(10.0, "both to measure all four", || {
        rig.done(&main, "s").len() == 4 && rig.done(&shadow, "m").len() == 4
    })
    .await;
    until(5.0, "the shadow's send skipped", || {
        rig.state_of(&shadow, "s", 4) == "skipped"
    })
    .await;
    // the main flow sent four; the shadow none, and committed nothing more than main did
    assert_eq!(rig.send.calls.load(Ordering::SeqCst), 4);
    let commits: Vec<_> = rig.store.commits.lock().unwrap()[commits_before..]
        .iter()
        .map(|c| c.run.0.clone())
        .collect();
    assert!(commits.iter().all(|r| *r == main.0), "{commits:?}");
    // scores: main 1..4, shadow 5..20; compared pairwise, the shadow is higher for all four
    let c = rig.runner.compare("main", "try", 1.0).unwrap();
    let q = &c["scores"][0];
    assert_eq!(q["name"], "quality");
    assert_eq!(q["a"]["n"], 4, "{c}");
    assert_eq!(q["a"]["mean"], 2.5, "{c}");
    assert_eq!(q["b"]["mean"], 12.5, "{c}");
    assert_eq!(q["paired"]["n"], 4, "{c}");
    assert_eq!(q["paired"]["b_higher"], 4, "{c}");
    assert_eq!(q["paired"]["mean_diff"], 10.0, "{c}");
    let m = c["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["node"] == "m")
        .cloned()
        .unwrap();
    assert_eq!(m["n"], 4, "{c}");
    assert_eq!(m["same"], 0, "{c}");
    // the eval rows carry where they came from
    let rows = rig.runner.scores(Some("try"), None, 0.0, 100).unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["shadow_of"], "main");
    assert_eq!(rows[0]["source"], "node");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn variants_split_the_resources_by_weight_the_same_way_each_time() {
    let rig = start("exp-variants");
    rig.add(1..=200);
    rig.put(measured(
        "a",
        1.0,
        json!({"variant": {"group": "g", "weight": 3}}),
    ));
    rig.put(measured(
        "b",
        2.0,
        json!({"variant": {"group": "g", "weight": 1}}),
    ));
    until(5.0, "both live runs", || {
        !rig.runs_of("a").is_empty() && !rig.runs_of("b").is_empty()
    })
    .await;
    rig.runner.send_event(Event {
        name: "go".into(),
        resources: (1..=200).collect(),
        data: Value::Null,
        at: 0.0,
    });
    let a = rig.runs_of("a")[0].clone();
    let b = rig.runs_of("b")[0].clone();
    until(15.0, "all 200 measured once", || {
        rig.done(&a, "m").len() + rig.done(&b, "m").len() == 200
    })
    .await;
    let (na, nb) = (rig.done(&a, "m"), rig.done(&b, "m"));
    // no resource went to both; about three in four went to a
    assert!(na.iter().all(|id| !nb.contains(id)));
    assert!((120..=180).contains(&na.len()), "a took {}", na.len());
    // a run started by hand takes everything it's given
    let manual = rig
        .runner
        .start_run("b", Scope::Ids { ids: vec![na[0]] }, Default::default())
        .unwrap();
    until(5.0, "the manual run", || {
        rig.done(&manual, "m") == vec![na[0]]
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scores_come_from_the_api_too_and_the_format_is_checked() {
    let rig = start("exp-scores");
    rig.add(1..=1);
    rig.put(measured("main", 1.0, json!({"triggers": ["manual"]})));
    let run = rig
        .runner
        .start_run("main", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    until(5.0, "the run", || rig.done(&run, "s").len() == 1).await;
    rig.runner
        .add_score(ScoreIn {
            run: run.0.clone(),
            resource: 1,
            node: None,
            name: "review".into(),
            value: 0.5,
            note: Some("close enough".into()),
        })
        .unwrap();
    let rows = rig
        .runner
        .scores(Some("main"), Some("review"), 0.0, 10)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["source"], "api");
    assert_eq!(rows[0]["note"], "close enough");
    assert!(
        rig.runner
            .add_score(ScoreIn {
                run: "nope".into(),
                name: "x".into(),
                ..Default::default()
            })
            .is_err()
    );
    assert!(
        rig.runner
            .add_score(ScoreIn {
                run: run.0.clone(),
                name: "bad name!".into(),
                ..Default::default()
            })
            .is_err()
    );
    // problems: a score on a port the step doesn't have, a shadow of itself, a variant without a group
    for (f, code) in [
        (
            json!({"format": 1, "id": "x", "nodes": [{"id": "m", "step": "t.measure", "score": {"name": "q", "from": "nope"}}]}),
            "score",
        ),
        (
            json!({"format": 1, "id": "x", "shadow_of": "x", "nodes": [{"id": "m", "step": "t.measure"}]}),
            "shadow",
        ),
        (
            json!({"format": 1, "id": "x", "variant": {"group": ""}, "nodes": [{"id": "m", "step": "t.measure"}]}),
            "variant",
        ),
        (
            json!({"format": 1, "id": "x", "triggers": ["shadow:main"], "nodes": [{"id": "m", "step": "t.measure"}]}),
            "trigger",
        ),
    ] {
        let flow: Flow = serde_json::from_value(f).unwrap();
        let p = rig.runner.validate(&flow);
        assert!(p.iter().any(|p| p.code == code), "{code}: {p:?}");
    }
}
