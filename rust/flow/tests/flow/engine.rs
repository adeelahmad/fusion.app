//! The runner against fake steps (plan §13, P3's tests).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use fusion_flow::{
    Class, Committed, Fact, FactSource, FailureClass, FlowError, HookEvent, ItemFilter, ItemInfo,
    ManualClock, Pause, Port, PortType, Predicate, ResourceView, Resources, Role, Router, RunId,
    Runner, Scope, StepError, StepSpec,
};
use serde_json::{Value, json};

use crate::common::{
    Behave, Fake, FakeHost, FakeResources, FakeStore, Rig, catalog, config, dir, one_node, until,
    until_blocking, view,
};

fn ids(range: std::ops::RangeInclusive<i64>) -> Scope {
    Scope::Ids {
        ids: range.collect(),
    }
}

fn of_node(items: &[ItemInfo], node: &str) -> Vec<ItemInfo> {
    items.iter().filter(|i| i.node == node).cloned().collect()
}

fn items_of(r: &Runner, run: &RunId) -> Vec<ItemInfo> {
    r.items(run, &ItemFilter::default(), None, 100_000).unwrap()
}

/// The values a node put out for a resource, as the output store got them.
fn committed_out(rig: &Rig, node: &str, resource: i64) -> Option<Value> {
    rig.store
        .commits
        .lock()
        .unwrap()
        .iter()
        .find_map(|c| match &c.what {
            Committed::Ran { outputs, .. }
                if c.node == node && c.resource == resource && c.shard.is_empty() =>
            {
                outputs.values.get("out").cloned()
            }
            _ => None,
        })
}

#[test]
fn router_predicates() {
    let mut r = view(1, "image", Some("d"));
    r.mime = Some("image/jpeg".into());
    r.ext = Some("JPG".into());
    r.size = Some(5_000_000);
    r.collections = vec![7];
    r.facts.insert(
        "width".into(),
        Fact {
            value: json!(4032),
            source: FactSource::Embedded,
        },
    );
    r.facts.insert(
        "caption".into(),
        Fact {
            value: json!("a dog"),
            source: FactSource::Model,
        },
    );
    let p = |v: Value| -> Predicate { serde_json::from_value(v).unwrap() };
    let yes = |v: Value| assert!(Router::matches(&p(v.clone()), &r, None), "{v}");
    let no = |v: Value| assert!(!Router::matches(&p(v.clone()), &r, None), "{v}");
    yes(json!({"op": "kind", "any": ["video", "image"]}));
    yes(json!({"op": "mime", "glob": "image/*"}));
    yes(json!({"op": "ext", "any": [".jpg"]}));
    yes(json!({"op": "size", "cmp": "gt", "bytes": 1_000_000}));
    yes(json!({"op": "path", "glob": "/media/**"}));
    yes(json!({"op": "collection", "id": 7}));
    yes(json!({"op": "fact", "key": "width", "cmp": "ge", "value": 4000}));
    // a caption from a model doesn't count when it must come from something better than a model
    yes(json!({"op": "fact", "key": "caption", "cmp": "exists"}));
    no(json!({"op": "fact", "key": "caption", "cmp": "exists", "better_than": "model"}));
    yes(json!({"op": "fact", "key": "caption", "cmp": "missing", "better_than": "model"}));
    yes(json!({"op": "not", "of": {"op": "kind", "any": ["video"]}}));
    no(json!({"op": "all", "of": [{"op": "always"}, {"op": "collection", "id": 8}]}));
    // outputs: tested only where there are values
    let out = p(
        json!({"op": "output", "port": "tags", "test": {"path": "/0", "cmp": "eq", "value": "speech"}}),
    );
    assert!(!Router::matches(&out, &r, None));
    let values = BTreeMap::from([("tags".to_string(), json!(["speech", "music"]))]);
    assert!(Router::matches(&out, &r, Some(&values)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn routing() {
    let probe = Fake::new(Fake::spec("probe", Class::Cpu), Behave::Echo);
    let vid = Fake::new(Fake::spec("vid", Class::Cpu), Behave::Echo);
    let img = Fake::new(Fake::chain("img", Class::Cpu), Behave::Echo);
    let doc = Fake::new(Fake::chain("doc", Class::Cpu), Behave::Echo);
    let loud = Fake::new(Fake::chain("loud", Class::Cpu), Behave::Echo);
    let merge = Fake::new(
        StepSpec::new("merge", 1, Class::Cpu)
            .input(Port::new("parts", PortType::Json.list()))
            .output(Port::new("out", PortType::Json)),
        Behave::Echo,
    );
    let acc = Fake::new(
        Fake::spec("acc", Class::Io)
            .accepts(serde_json::from_value(json!({"op": "kind", "any": ["image"]})).unwrap()),
        Behave::Echo,
    );
    let typed = Fake::new(
        StepSpec::new("typed", 1, Class::Cpu)
            .input(Port::new("video", PortType::Video))
            .output(Port::new("out", PortType::Json)),
        Behave::Echo,
    );
    let rig = Rig::start(
        "routing",
        &[
            probe.clone(),
            vid.clone(),
            img.clone(),
            doc.clone(),
            loud.clone(),
            merge.clone(),
            acc.clone(),
            typed.clone(),
        ],
        |_| {},
    );
    rig.put(json!({
        "format": 1, "id": "route", "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image", "document", "video"]},
        "nodes": [
            {"id": "probe", "step": "probe"},
            {"id": "vid", "step": "vid", "when": {"op": "kind", "any": ["video"]}},
            {"id": "img", "step": "img"}, {"id": "doc", "step": "doc"}, {"id": "loud", "step": "loud"},
            {"id": "merge", "step": "merge"}, {"id": "acc", "step": "acc"}, {"id": "typed", "step": "typed"}
        ],
        "edges": [
            {"from": "probe.out", "to": "img.in", "when": {"op": "kind", "any": ["image"]}},
            {"from": "probe.out", "to": "doc.in", "when": {"op": "kind", "any": ["document"]}},
            {"from": "probe.out", "to": "loud.in",
             "when": {"op": "output", "port": "out", "test": {"path": "/resource", "cmp": "eq", "value": 2}}},
            {"from": "img.out", "to": "merge.parts"}, {"from": "doc.out", "to": "merge.parts"}
        ]
    }));
    rig.res.add(view(1, "image", Some("i")));
    rig.res.add(view(2, "document", Some("d")));
    rig.res.add(view(3, "video", Some("v")));
    rig.res.add(view(4, "audio", Some("a")));
    let run = rig.run("route", Scope::All);
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    let c = rig.info(&run).counts;
    assert_eq!(c["probe"], json!({"done": 3}));
    assert_eq!(c["vid"], json!({"done": 1}));
    assert_eq!(c["img"], json!({"done": 1, "skipped": 2}));
    assert_eq!(c["doc"], json!({"done": 1, "skipped": 2}));
    assert_eq!(c["loud"], json!({"done": 1, "skipped": 2}));
    assert_eq!(c["merge"], json!({"done": 2, "skipped": 1}));
    assert_eq!(c["acc"], json!({"done": 1}));
    assert_eq!(c["typed"], json!({"done": 1}));
    let items = rig.items(&run);
    assert!(items.iter().all(|i| i.resource != 4), "audio isn't taken");
    assert_eq!(of_node(&items, "acc")[0].resource, 1);
    assert_eq!(of_node(&items, "typed")[0].resource, 3);
    assert_eq!(of_node(&items, "vid")[0].resource, 3);
    let loud_done: Vec<i64> = of_node(&items, "loud")
        .iter()
        .filter(|i| i.state == "done")
        .map(|i| i.resource)
        .collect();
    assert_eq!(loud_done, [2]);
    // the merge got what the open branch carried, as a list
    let m1 = committed_out(&rig, "merge", 1).unwrap();
    assert_eq!(m1["got"]["parts"][0]["step"], json!("img"));
    assert_eq!(m1["got"]["parts"].as_array().unwrap().len(), 1);
    let m2 = committed_out(&rig, "merge", 2).unwrap();
    assert_eq!(m2["got"]["parts"][0]["step"], json!("doc"));
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A step whose feature is off (ADR-213) is skipped with the reason, whichever flow it's in; the others run, and once
/// it's on again the next run runs it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_feature_that_is_off() {
    let a = Fake::new(Fake::spec("a", Class::Cpu), Behave::Echo);
    let b = Fake::new(Fake::chain("b", Class::Cpu), Behave::Echo);
    let c = Fake::new(Fake::spec("c", Class::Cpu), Behave::Echo);
    let rig = Rig::start("feature-off", &[a.clone(), b.clone(), c.clone()], |_| {});
    rig.put(json!({
        "format": 1, "id": "three", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "a"}, {"id": "b", "step": "b"}, {"id": "c", "step": "c"}],
        "edges": [{"from": "a.out", "to": "b.in"}]
    }));
    rig.res.add(view(1, "image", Some("i1")));
    *rig.host.off.lock().unwrap() = Some("a".into());
    let run = rig.run("three", ids(1..=1));
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!((a.calls(), b.calls(), c.calls()), (0, 0, 1));
    let items = items_of(&rig.runner, &run);
    let skipped = of_node(&items, "a");
    assert_eq!(skipped[0].state, "skipped");
    assert_eq!(skipped[0].error.as_deref(), Some("a is off."));
    *rig.host.off.lock().unwrap() = None;
    let run = rig.run("three", ids(1..=1));
    until(10.0, "the next run to end", || {
        rig.info(&run).state == "done"
    })
    .await;
    assert_eq!((a.calls(), b.calls()), (1, 1));
}

/// The run dialog's toggles (P16): a node switched off for one run is skipped, and so is what depends on it; the
/// flow itself is unchanged, the next run runs it, and an unknown node is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodes_switched_off_for_one_run() {
    let a = Fake::new(Fake::spec("a", Class::Cpu), Behave::Echo);
    let b = Fake::new(Fake::chain("b", Class::Cpu), Behave::Echo);
    let c = Fake::new(Fake::spec("c", Class::Cpu), Behave::Echo);
    let rig = Rig::start("switched-off", &[a.clone(), b.clone(), c.clone()], |_| {});
    rig.put(json!({
        "format": 1, "id": "three", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "a"}, {"id": "b", "step": "b"}, {"id": "c", "step": "c"}],
        "edges": [{"from": "a.out", "to": "b.in"}]
    }));
    rig.res.add(view(1, "image", Some("i1")));
    let off = fusion_flow::RunOptions {
        off: vec!["a".into()],
        ..Default::default()
    };
    let run = rig.runner.start_run("three", ids(1..=1), off).unwrap();
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    let counts = rig.info(&run).counts;
    // (a node whose `when` doesn't hold gets no item, nor does what depends only on it)
    assert!(counts["a"].get("done").is_none(), "{counts}");
    assert!(counts["b"].get("done").is_none(), "{counts}");
    assert_eq!(counts["c"], json!({"done": 1}));
    assert_eq!((a.calls(), b.calls(), c.calls()), (0, 0, 1));
    // the run keeps the flow as it ran; the flow itself is as it was
    let def = rig.runner.run_definition(&run).unwrap();
    assert_eq!(
        def["nodes"][0]["when"],
        json!({"op": "not", "of": {"op": "always"}})
    );
    let run2 = rig.run("three", ids(1..=1));
    until(10.0, "the next run to end", || {
        rig.info(&run2).state == "done"
    })
    .await;
    assert_eq!(rig.info(&run2).counts["a"], json!({"done": 1}));
    // a node the flow doesn't have
    let bad = fusion_flow::RunOptions {
        off: vec!["zz".into()],
        ..Default::default()
    };
    let problems = rig.runner.start_run("three", ids(1..=1), bad).unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p.to_string().contains("no node 'zz'")),
        "{problems:?}"
    );
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// Settings for one run: laid over the named node's params, kept in the run's own definition, gone the next time; a
/// node the flow doesn't have is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_for_one_run() {
    let a = Fake::new(Fake::spec("a", Class::Cpu), Behave::Echo);
    let rig = Rig::start("settings-one-run", std::slice::from_ref(&a), |_| {});
    rig.put(json!({
        "format": 1, "id": "one", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "a", "params": {"x": 1, "y": 2}}], "edges": []
    }));
    rig.res.add(view(1, "image", Some("i1")));
    let with = |id: &str, v: Value| fusion_flow::RunOptions {
        params: [(id.to_string(), v)].into(),
        ..Default::default()
    };
    let run = rig
        .runner
        .start_run("one", ids(1..=1), with("a", json!({"x": 5})))
        .unwrap();
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    let def = rig.runner.run_definition(&run).unwrap();
    assert_eq!(def["nodes"][0]["params"], json!({"x": 5, "y": 2}));
    let run2 = rig.run("one", ids(1..=1));
    let def = rig.runner.run_definition(&run2).unwrap();
    assert_eq!(def["nodes"][0]["params"], json!({"x": 1, "y": 2}));
    for bad in [with("zz", json!({"x": 1})), with("a", json!(3))] {
        assert!(rig.runner.start_run("one", ids(1..=1), bad).is_err());
    }
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backoff_on_a_fake_clock() {
    let clock = ManualClock::new(1000.0);
    let busy = StepError::transient("busy");
    let flaky = Fake::new(
        Fake::spec("flaky", Class::Cpu),
        Behave::Fail(vec![busy.clone(), busy.clone()]),
    );
    let always = Fake::new(
        Fake::spec("always", Class::Cpu),
        Behave::Fail(vec![busy.clone(); 9]),
    );
    let limited = Fake::new(
        Fake::spec("limited", Class::Cpu),
        Behave::Fail(vec![StepError::rate_limited(7, "slow down")]),
    );
    let c2 = clock.clone();
    let rig = Rig::start(
        "backoff",
        &[flaky.clone(), always.clone(), limited.clone()],
        move |c| c.clock = Arc::new(c2),
    );
    let policy = json!({"retry": {"waits_s": [60, 300], "jitter": 0}});
    rig.put(one_node("f", "flaky", policy.clone()));
    rig.put(one_node("g", "always", policy.clone()));
    rig.put(one_node("h", "limited", policy));
    rig.res.add(view(1, "image", Some("d1")));
    let run = rig.run("f", ids(1..=1));
    let item = || rig.first(&run);
    until(5.0, "the first try to fail", || item().state == "retry").await;
    let it = item();
    assert_eq!(
        (it.attempt, it.next_at, it.failure.clone()),
        (1, Some(1060.0), Some(FailureClass::Transient))
    );
    assert_eq!(it.error.as_deref(), Some("busy"));
    clock.set(1059.0);
    rig.runner.wake();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!((item().state.as_str(), flaky.calls()), ("retry", 1));
    clock.set(1060.0);
    rig.runner.wake();
    until(5.0, "the second try to fail", || {
        item().attempt == 2 && item().state == "retry"
    })
    .await;
    assert_eq!(item().next_at, Some(1360.0));
    clock.set(1360.0);
    rig.runner.wake();
    until(5.0, "the third try to work", || {
        rig.info(&run).state == "done"
    })
    .await;
    assert_eq!(
        (item().state.as_str(), item().attempt, flaky.calls()),
        ("done", 3, 3)
    );
    assert_eq!(item().next_at, None);

    // out of tries: failed after the first try and one per wait
    let run = rig.run("g", ids(1..=1));
    let item = || rig.first(&run);
    until(5.0, "a retry", || item().state == "retry").await;
    clock.set(1420.0);
    rig.runner.wake();
    until(5.0, "the second retry", || {
        item().attempt == 2 && item().state == "retry"
    })
    .await;
    assert_eq!(item().next_at, Some(1720.0));
    clock.set(1720.0);
    rig.runner.wake();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    let it = item();
    assert_eq!((it.state.as_str(), it.attempt), ("failed", 3));
    assert_eq!(it.error.as_deref(), Some("busy (after 3 tries)"));
    assert_eq!(always.calls(), 3);

    // a rate limit waits what the server said
    let run = rig.run("h", ids(1..=1));
    let item = || rig.first(&run);
    until(5.0, "the rate limit", || item().state == "retry").await;
    assert_eq!(item().next_at, Some(1727.0));
    assert_eq!(
        item().failure,
        Some(FailureClass::RateLimited { retry_after_s: 7 })
    );
    clock.set(1727.0);
    rig.runner.wake();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(item().state, "done");
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_re_arm() {
    let clock = ManualClock::new(5000.0);
    let comfy = Fake::new(
        Fake::spec("comfy", Class::Remote).remote("comfyui:main"),
        Behave::Echo,
    );
    *comfy.blocked.lock().unwrap() = Some("comfyui:main".into());
    let missing = StepError::blocked("ffmpeg", "ffmpeg is missing");
    let tool = Fake::new(
        Fake::spec("tool", Class::Cpu),
        Behave::Fail(vec![missing.clone(), missing]),
    );
    let c2 = clock.clone();
    let rig = Rig::start("blocked", &[comfy.clone(), tool.clone()], move |c| {
        c.clock = Arc::new(c2)
    });
    rig.put(one_node("c", "comfy", json!({})));
    rig.put(one_node("t", "tool", json!({})));
    for i in 1..=3 {
        rig.res.add(view(i, "image", Some(&format!("d{i}"))));
    }
    let run = rig.run("c", ids(1..=3));
    let run_t = rig.run("t", ids(1..=1));
    until(5.0, "three blocked items", || {
        rig.count(&run, "a", "blocked") == 3
    })
    .await;
    until(5.0, "the tool's item blocked", || {
        rig.count(&run_t, "a", "blocked") == 1
    })
    .await;
    for it in rig.items(&run) {
        assert_eq!(
            it.failure,
            Some(FailureClass::Blocked {
                needs: "comfyui:main".into()
            })
        );
        assert_eq!(
            (it.next_at, it.attempt, it.lane.as_str()),
            (Some(5600.0), 0, "remote:comfyui:main")
        );
    }
    assert_eq!(comfy.calls(), 0);
    let t = rig.first(&run_t);
    assert_eq!(
        (t.attempt, t.next_at, t.error.as_deref()),
        (0, Some(5600.0), Some("ffmpeg is missing"))
    );
    assert!(!rig.host.events_of("flow.item").is_empty());

    // the re-check: still not there, so blocked again until the next one
    clock.set(5600.0);
    rig.runner.wake();
    until(5.0, "the re-check", || {
        rig.items(&run).iter().all(|i| i.next_at == Some(6200.0))
    })
    .await;
    assert_eq!(comfy.calls(), 0);
    // the tool ran again at its re-check, and still found no ffmpeg
    until(5.0, "the tool's re-check", || {
        rig.first(&run_t).next_at == Some(6200.0)
    })
    .await;
    assert_eq!(
        (tool.calls(), rig.first(&run_t).state.as_str()),
        (2, "blocked")
    );

    // ComfyUI is back: at once, not at the next re-check
    *comfy.blocked.lock().unwrap() = None;
    rig.runner.hook(HookEvent::Capability {
        needs: Some("comfyui:main".into()),
    });
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(comfy.calls(), 3);
    assert_eq!(
        rig.count(&run_t, "a", "blocked"),
        1,
        "the tool still waits for ffmpeg"
    );
    rig.runner.hook(HookEvent::Capability {
        needs: Some("ffmpeg".into()),
    });
    until(5.0, "the tool's run to end", || {
        rig.info(&run_t).state == "done"
    })
    .await;
    let t = rig.first(&run_t);
    assert_eq!((t.state.as_str(), t.attempt), ("done", 1));
    assert_eq!(tool.calls(), 3);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[test]
fn crash_poison() {
    let dir = dir("crash");
    let res = FakeResources::new();
    res.add(view(1, "image", Some("d1")));
    res.add(view(2, "image", Some("d2")));
    let store = FakeStore::new();
    let hang = Fake::new(
        Fake::spec("hang", Class::Cpu),
        Behave::Hang { cooperative: false },
    );
    let flow: fusion_flow::Flow = serde_json::from_value(one_node("h", "hang", json!({}))).unwrap();
    // a process: its own runtime and runner (the last one's lock goes when its thread does)
    let life = || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let mut cfg = config(&dir, &res, &store);
        cfg.handle = Some(rt.handle().clone());
        cfg.cancel_grace_s = 0.2;
        let started = Instant::now();
        let runner = loop {
            match Runner::start(
                cfg.clone(),
                catalog(std::slice::from_ref(&hang)),
                FakeHost::new(),
            ) {
                Ok(r) => break r,
                Err(e)
                    if e.contains("another flow runner")
                        && started.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("{e}"),
            }
        };
        runner.put_flow(flow.clone()).unwrap();
        (rt, runner)
    };
    let one = |r: &Runner, run: &RunId| items_of(r, run).into_iter().next().unwrap_or_default();

    // the item runs, and the app dies under it
    let (rt, runner) = life();
    let run = runner
        .start_run("h", ids(1..=1), Default::default())
        .unwrap();
    // (claimed in flows.db comes before the step is called: wait for the call itself, or a loaded machine drops the
    // runner between the two)
    until_blocking(5.0, "it to run", || {
        one(&runner, &run).state == "running" && hang.calls() == 1
    });
    drop(runner);
    rt.shutdown_background();
    // the next start counts a crash and runs it again; it dies again
    let (rt, runner) = life();
    until_blocking(5.0, "it to run again", || {
        let i = one(&runner, &run);
        i.state == "running" && i.crashes == 1 && hang.calls() == 2
    });
    drop(runner);
    rt.shutdown_background();
    // the second crash poisons it
    let (rt, runner) = life();
    until_blocking(5.0, "the run to end", || {
        runner.run_info(&run).unwrap().state == "done"
    });
    let i = one(&runner, &run);
    assert_eq!(
        (i.state.as_str(), i.crashes, i.failure.clone()),
        ("failed", 2, Some(FailureClass::Crash))
    );
    assert!(
        i.error.as_deref().unwrap_or("").contains("2 times"),
        "{:?}",
        i.error
    );
    assert_eq!(hang.calls(), 2);

    // a clean stop isn't a crash: what ran goes back to ready, counted as nothing
    let run2 = runner
        .start_run("h", ids(2..=2), Default::default())
        .unwrap();
    until_blocking(5.0, "it to run", || one(&runner, &run2).state == "running");
    rt.block_on(runner.stop(Duration::ZERO));
    let i = one(&runner, &run2);
    assert_eq!((i.state.as_str(), i.crashes, i.attempt), ("ready", 0, 0));
    drop(runner);
    drop(rt);
    let (rt, runner) = life();
    until_blocking(5.0, "it to run once more", || {
        one(&runner, &run2).state == "running"
    });
    let i = one(&runner, &run2);
    assert_eq!((i.crashes, i.attempt), (0, 1));
    runner.cancel(&run2).unwrap();
    rt.block_on(runner.stop(Duration::ZERO));
}

/// Exactly once (ADR-035): the app dies after the catalogue took an item's outputs but before flows.db marked it done.
/// The next start finds the commit in the store's ledger: the item is done with the values it put out, the
/// resources it found enter the run, the next node gets its values, and nothing runs or is written twice.
#[test]
fn outputs_the_catalogue_took_are_not_made_again() {
    let dir = dir("landed");
    let res = FakeResources::new();
    res.add(view(1, "mailbox", Some("mbox")));
    let store = FakeStore::new();
    *store.children_to.lock().unwrap() = Some(res.clone());
    let split = Fake::new(Fake::spec("split", Class::Io).memo(false), Behave::Split(2));
    let parse = Fake::new(Fake::spec("parse", Class::Cpu), Behave::Echo);
    let next = Fake::new(Fake::chain("next", Class::Cpu), Behave::Echo);
    let steps = [split.clone(), parse.clone(), next.clone()];
    let flow: fusion_flow::Flow = serde_json::from_value(json!({
        "format": 1, "id": "mail", "triggers": ["manual"],
        "nodes": [
            {"id": "split", "step": "split", "when": {"op": "kind", "any": ["mailbox"]}},
            {"id": "parse", "step": "parse", "when": {"op": "kind", "any": ["email"]}},
            {"id": "next", "step": "next"}
        ],
        "edges": [{"from": "split.out", "to": "next.in"}]
    }))
    .unwrap();
    let life = || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let mut cfg = config(&dir, &res, &store);
        cfg.handle = Some(rt.handle().clone());
        let started = Instant::now();
        let runner = loop {
            match Runner::start(cfg.clone(), catalog(&steps), FakeHost::new()) {
                Ok(r) => break r,
                Err(e)
                    if e.contains("another flow runner")
                        && started.elapsed() < Duration::from_secs(30) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("{e}"),
            }
        };
        runner.put_flow(flow.clone()).unwrap();
        (rt, runner)
    };

    // the split's outputs are taken, and the app dies before it hears so
    store.dies_after.store(true, Ordering::SeqCst);
    let (rt, runner) = life();
    let run = runner
        .start_run("mail", ids(1..=1), Default::default())
        .unwrap();
    until_blocking(30.0, "the split's commit", || {
        !store.ledger.lock().unwrap().is_empty()
    });
    drop(runner);
    rt.shutdown_background();
    let left = items_of_runner_db(&dir, &run);
    assert_eq!(left, [("split".to_string(), "running".to_string())]);

    // the next start: done with what the catalogue kept
    store.dies_after.store(false, Ordering::SeqCst);
    let (rt, runner) = life();
    until_blocking(30.0, "the run to end", || {
        runner.run_info(&run).unwrap().state == "done"
    });
    let items = items_of(&runner, &run);
    let c = runner.run_info(&run).unwrap().counts;
    assert_eq!(
        c,
        json!({"split": {"done": 1}, "parse": {"done": 2}, "next": {"done": 1}}),
        "{items:?}"
    );
    let s = of_node(&items, "split")[0].clone();
    assert_eq!((s.crashes, s.attempt), (0, 1), "not a crash, not run again");
    assert_eq!(split.calls(), 1);
    assert_eq!(next.calls(), 1);
    let outputs = |node: &str| -> Value {
        let db = fusion_db::open(dir.join("flows.db")).unwrap();
        let t: String = db
            .query_row(
                "SELECT outputs FROM items WHERE run_id = ?1 AND node = ?2",
                [&run.0, node],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&t).unwrap()
    };
    let kept = store
        .ledger
        .lock()
        .unwrap()
        .get(&(run.0.clone(), s.id))
        .cloned();
    let kept_out = kept.and_then(|l| l.values).map(|v| v["out"].clone());
    assert_eq!(Some(outputs("split")["out"].clone()), kept_out);
    assert_eq!(
        outputs("next")["out"]["got"]["in"],
        outputs("split")["out"],
        "the next node got the values the catalogue kept"
    );
    let split_commits = store
        .commits
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.node == "split")
        .count();
    assert_eq!(split_commits, 1, "written once");
    assert_eq!(
        res.views(&[1000, 1001, 1002]).unwrap().len(),
        2,
        "its two emails catalogued once"
    );
    rt.block_on(runner.stop(Duration::ZERO));
}

/// (node, state) of a run's items, read from flows.db itself (no runner holds it).
fn items_of_runner_db(dir: &std::path::Path, run: &RunId) -> Vec<(String, String)> {
    let db = fusion_db::open(dir.join("flows.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT node, state FROM items WHERE run_id = ?1 ORDER BY id")
        .unwrap();
    stmt.query_map([&run.0], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_is_a_crash() {
    let boom = Fake::new(Fake::spec("boom", Class::Cpu), Behave::Panic);
    let rig = Rig::start("panic", std::slice::from_ref(&boom), |_| {});
    rig.put(one_node(
        "p",
        "boom",
        json!({"retry": {"waits_s": [0, 0, 0], "jitter": 0, "max_crashes": 2}}),
    ));
    rig.res.add(view(1, "image", Some("d")));
    let run = rig.run("p", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    let i = rig.first(&run);
    assert_eq!(
        (i.state.as_str(), i.crashes, i.failure),
        ("failed", 2, Some(FailureClass::Crash))
    );
    assert!(
        i.error
            .unwrap()
            .contains("the step panicked: the fake step panics")
    );
    assert_eq!(boom.calls(), 2);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A node's lane can come from its params (a server of its own), and what a step says its outputs
/// depend on beside its params and inputs (`Step::memo_extra`) is part of the memo key: a change of it is
/// new work, the same again is a hit; a step that says nothing keeps the key it had.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lanes_from_params_and_memo_extras() {
    let echo = Fake::new(Fake::spec("echo", Class::Remote), Behave::Echo);
    let rig = Rig::start("extras", std::slice::from_ref(&echo), |c| {
        c.lanes.remote.insert("a".into(), 2);
    });
    rig.put(one_node("x", "echo", json!({"params": {"server": "a"}})));
    rig.put(one_node("y", "echo", json!({})));
    rig.res.add(view(1, "image", Some("aaa")));
    let done = |run: &RunId| rig.info(run).state == "done";
    let run1 = rig.run("x", ids(1..=1));
    until(5.0, "the first run", || done(&run1)).await;
    let first = rig.items(&run1);
    assert_eq!(first[0].lane, "remote:a");
    assert_eq!(echo.calls(), 1);
    let run2 = rig.run("y", ids(1..=1));
    until(5.0, "the run without a server", || done(&run2)).await;
    assert_eq!(rig.items(&run2)[0].lane, "remote:default");
    // the same params (without the server) and no extra: a hit on the key it always had
    let key_plain = rig.items(&run2)[0].memo.clone();
    assert!(key_plain.is_some());
    assert_eq!(
        echo.calls(),
        2,
        "x's params differ from y's: their own work"
    );

    *echo.extra.lock().unwrap() = Some(json!({"model": "m1"}));
    let run3 = rig.run("y", ids(1..=1));
    until(5.0, "the run with an extra", || done(&run3)).await;
    assert_eq!(echo.calls(), 3, "a new extra is new work");
    assert_ne!(rig.items(&run3)[0].memo, key_plain);
    let run4 = rig.run("y", ids(1..=1));
    until(5.0, "the same extra again", || done(&run4)).await;
    assert_eq!(echo.calls(), 3);
    assert_eq!(rig.count(&run4, "a", "cached"), 1);
    *echo.extra.lock().unwrap() = Some(json!({"model": "m2"}));
    let run5 = rig.run("y", ids(1..=1));
    until(5.0, "another extra", || done(&run5)).await;
    assert_eq!(echo.calls(), 4);
    *echo.extra.lock().unwrap() = None;
    let run6 = rig.run("y", ids(1..=1));
    until(5.0, "no extra again", || done(&run6)).await;
    assert_eq!(echo.calls(), 4, "back to the key it had without one");
    assert_eq!(rig.items(&run6)[0].memo, key_plain);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn memo_hits() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let next = Fake::new(Fake::chain("next", Class::Cpu), Behave::Echo);
    let off = Fake::new(Fake::spec("off", Class::Cpu).memo(false), Behave::Echo);
    let rig = Rig::start("memo", &[echo.clone(), next.clone(), off.clone()], |_| {});
    rig.put(json!({
        "format": 1, "id": "m", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "echo"}, {"id": "b", "step": "next"}],
        "edges": [{"from": "a.out", "to": "b.in"}]
    }));
    rig.res.add(view(1, "image", Some("aaa")));
    rig.res.add(view(2, "image", Some("aaa")));
    rig.res.add(view(3, "image", Some("bbb")));
    rig.res.add(view(4, "image", None));
    let mut ck = view(5, "video", None);
    ck.content_key = Some("ck5".into());
    rig.res.add(ck);
    let done = |run: &RunId| rig.info(run).state == "done";

    let run1 = rig.run("m", Scope::Ids { ids: vec![1, 3, 4] });
    until(5.0, "the first run", || done(&run1)).await;
    assert_eq!((echo.calls(), next.calls()), (3, 3));

    // a copy of 1 (the same bytes elsewhere): both its steps are memo hits
    let run2 = rig.run("m", ids(2..=2));
    until(5.0, "the copy's run", || done(&run2)).await;
    assert_eq!((echo.calls(), next.calls()), (3, 3));
    let items = rig.items(&run2);
    assert!(items.iter().all(|i| i.state == "cached"), "{items:?}");
    let first: BTreeMap<String, Option<String>> = rig
        .items(&run1)
        .into_iter()
        .filter(|i| i.resource == 1)
        .map(|i| (i.node, i.memo))
        .collect();
    let copy: BTreeMap<String, Option<String>> =
        items.into_iter().map(|i| (i.node, i.memo)).collect();
    assert_eq!(first, copy);
    let cached: Vec<(i64, String)> = rig
        .store
        .cached_commits()
        .into_iter()
        .map(|c| (c.resource, c.node))
        .collect();
    assert_eq!(cached, [(2, "a".to_string()), (2, "b".to_string())]);

    // again over all: only what has no known content runs (4), and what's new (5, by its content key)
    let run3 = rig.run("m", ids(1..=5));
    until(5.0, "the third run", || done(&run3)).await;
    assert_eq!((echo.calls(), next.calls()), (5, 5));
    assert_eq!(rig.count(&run3, "a", "cached"), 3);
    assert_eq!(rig.count(&run3, "a", "done"), 2);

    // a param written out at its default is the same work; another value isn't
    rig.put(one_node(
        "plain",
        "echo",
        json!({"params": {"mode": "plain"}}),
    ));
    rig.put(one_node(
        "fancy",
        "echo",
        json!({"params": {"mode": "fancy"}}),
    ));
    let run4 = rig.run("plain", ids(1..=1));
    until(5.0, "the plain run", || done(&run4)).await;
    assert_eq!(echo.calls(), 5);
    let run5 = rig.run("fancy", ids(1..=1));
    until(5.0, "the fancy run", || done(&run5)).await;
    assert_eq!(echo.calls(), 6);

    // a step without a memo runs every time
    rig.put(one_node("o", "off", json!({})));
    for _ in 0..2 {
        let run = rig.run("o", ids(1..=1));
        until(5.0, "the run", || done(&run)).await;
    }
    assert_eq!(off.calls(), 2);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_commit_is_tried_again() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let rig = Rig::start("refused", std::slice::from_ref(&echo), |_| {});
    rig.put(one_node("e", "echo", json!({})));
    for i in 1..=5 {
        rig.res.add(view(i, "image", Some(&format!("r{i}"))));
    }
    rig.store.refuse.store(2, Ordering::SeqCst);
    let run = rig.run("e", ids(1..=5));
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(rig.count(&run, "a", "done"), 5);
    assert_eq!(
        echo.calls(),
        5,
        "the steps didn't run again: only their commit was tried again"
    );
    assert_eq!(rig.store.memo_len(), 5);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_under_a_second() {
    let hang = Fake::new(
        Fake::spec("hang", Class::Cpu),
        Behave::Hang { cooperative: true },
    );
    let stuck = Fake::new(
        Fake::spec("stuck", Class::Cpu),
        Behave::Hang { cooperative: false },
    );
    let rig = Rig::start("cancel", &[hang.clone(), stuck.clone()], |c| {
        c.cancel_grace_s = 0.3
    });
    rig.put(one_node("h", "hang", json!({})));
    rig.put(one_node("s", "stuck", json!({})));
    for i in 1..=50 {
        rig.res.add(view(i, "image", Some(&format!("c{i}"))));
    }
    let run = rig.run("h", ids(1..=50));
    until(5.0, "four running", || rig.count(&run, "a", "running") == 4).await;
    let t = Instant::now();
    rig.runner.cancel(&run).unwrap();
    until(1.0, "the cancel", || rig.info(&run).state == "cancelled").await;
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert_eq!(rig.info(&run).counts["a"], json!({"cancelled": 50}));
    assert_eq!(hang.cancels.load(Ordering::SeqCst), 4);
    assert!(matches!(rig.runner.cancel(&run), Err(FlowError::State(_))));

    // a step that ignores its token is aborted after the grace
    let run = rig.run("s", ids(1..=2));
    until(5.0, "two running", || rig.count(&run, "a", "running") == 2).await;
    let t = Instant::now();
    rig.runner.cancel(&run).unwrap();
    until(1.0, "the cancel", || rig.info(&run).state == "cancelled").await;
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_finish_and_now() {
    // (not memoized: the second run below works again rather than hitting the first one's memo)
    let sleepy = Fake::new(
        Fake::spec("sleepy", Class::Cpu).memo(false),
        Behave::Sleep {
            ms: 300,
            cooperative: false,
        },
    );
    let slow = Fake::new(
        Fake::spec("slow", Class::Cpu),
        Behave::SlowFirst { n: 2, ms: 30_000 },
    );
    let count = Fake::new(
        Fake::spec("count", Class::Cpu),
        Behave::Countdown { to: 20, ms: 20 },
    );
    let rig = Rig::start(
        "pause",
        &[sleepy.clone(), slow.clone(), count.clone()],
        |c| c.lanes.cpu = Some(2),
    );
    rig.put(one_node("s", "sleepy", json!({})));
    rig.put(one_node("w", "slow", json!({})));
    rig.put(one_node("c", "count", json!({})));
    for i in 1..=6 {
        rig.res.add(view(i, "image", Some(&format!("p{i}"))));
    }

    // a run paused: what runs finishes, nothing more starts until it resumes
    let run = rig.run("s", ids(1..=6));
    until(5.0, "two running", || rig.count(&run, "a", "running") == 2).await;
    rig.runner.pause(&run).unwrap();
    assert_eq!(rig.info(&run).state, "paused");
    until(5.0, "the two to finish", || {
        rig.count(&run, "a", "done") == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        (rig.count(&run, "a", "done"), rig.count(&run, "a", "ready")),
        (2, 4)
    );
    rig.runner.resume(&run).unwrap();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(sleepy.calls(), 6);

    // the node pause, finish: the same for every run
    let run = rig.run("s", ids(1..=6));
    until(5.0, "two running", || rig.count(&run, "a", "running") == 2).await;
    rig.host.set_pause(Pause::Finish);
    rig.runner.wake();
    until(5.0, "the two to finish", || {
        rig.count(&run, "a", "done") == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(rig.count(&run, "a", "ready"), 4);
    rig.host.set_pause(Pause::None);
    rig.runner.wake();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;

    // the node pause, now: running items stop and go back to ready, not counted
    let run = rig.run("w", ids(1..=3));
    until(5.0, "two running", || rig.count(&run, "a", "running") == 2).await;
    let t = Instant::now();
    rig.host.set_pause(Pause::Now);
    rig.runner.wake();
    until(1.0, "them to stop", || rig.count(&run, "a", "ready") == 3).await;
    assert!(t.elapsed() < Duration::from_secs(1));
    assert_eq!(slow.cancels.load(Ordering::SeqCst), 2);
    assert!(
        rig.items(&run)
            .iter()
            .all(|i| i.attempt == 0 && i.crashes == 0)
    );
    rig.host.set_pause(Pause::None);
    rig.runner.wake();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert!(
        rig.items(&run).iter().all(|i| i.attempt == 1),
        "{:?}",
        rig.items(&run)
    );

    // a long step stops at its next checkpoint while its run pauses, and goes on from there
    let run = rig.run("c", ids(1..=1));
    until(5.0, "some counting", || {
        count.counted.load(Ordering::SeqCst) >= 5
    })
    .await;
    rig.runner.pause(&run).unwrap();
    until(5.0, "it to stop at a checkpoint", || {
        rig.first(&run).state == "ready"
    })
    .await;
    let counted = count.counted.load(Ordering::SeqCst);
    assert!((5..20).contains(&counted), "{counted}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(count.counted.load(Ordering::SeqCst), counted);
    rig.runner.resume(&run).unwrap();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(
        count.counted.load(Ordering::SeqCst),
        20,
        "nothing counted twice"
    );
    assert_eq!(count.calls(), 2);
    assert_eq!(rig.first(&run).attempt, 1);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_run_doesnt_wait_for_a_long_step() {
    let slow = Fake::new(
        Fake::spec("slow", Class::Cpu),
        Behave::SlowFirst { n: 2, ms: 30_000 },
    );
    let rig = Rig::start("patience", std::slice::from_ref(&slow), |c| {
        c.lanes.cpu = Some(2);
        c.pause_patience_s = 0.5;
    });
    rig.put(one_node("w", "slow", json!({})));
    for i in 1..=3 {
        rig.res.add(view(i, "image", Some(&format!("l{i}"))));
    }
    let run = rig.run("w", ids(1..=3));
    until(5.0, "two running", || rig.count(&run, "a", "running") == 2).await;
    assert!(!rig.runner.at_work().is_empty());
    let t = Instant::now();
    rig.runner.pause(&run).unwrap();
    until(3.0, "them to stop", || rig.count(&run, "a", "ready") == 3).await;
    assert!(
        t.elapsed() >= Duration::from_millis(400),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(slow.cancels.load(Ordering::SeqCst), 2);
    until(2.0, "nothing at work", || rig.runner.at_work().is_empty()).await;
    assert!(rig.items(&run).iter().all(|i| i.attempt == 0));
    rig.runner.resume(&run).unwrap();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runs_nobody_waits_for_give_way_and_others_dont() {
    let slow = Fake::new(
        Fake::spec("slow", Class::Cpu),
        Behave::SlowFirst { n: 2, ms: 30_000 },
    );
    let rig = Rig::start("own", std::slice::from_ref(&slow), |c| {
        c.lanes.cpu = Some(4);
        c.pause_patience_s = 0.5;
    });
    rig.put(one_node("w", "slow", json!({})));
    rig.put(one_node("m", "slow", json!({"other": 1})));
    for i in 1..=5 {
        rig.res.add(view(i, "image", Some(&format!("l{i}"))));
    }
    let limit = |n| {
        *rig.host.own.lock().unwrap() = n;
        rig.runner.wake();
    };
    // slowed down: two of the four places
    limit(Some(2));
    tokio::time::sleep(Duration::from_millis(700)).await;
    let opts = fusion_flow::RunOptions {
        backfill: true,
        ..Default::default()
    };
    let own = rig.runner.start_run("w", ids(1..=4), opts).unwrap();
    until(5.0, "two running", || rig.count(&own, "a", "running") == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.count(&own, "a", "running"), 2);
    // held: what it was doing stops and waits, no try counted; what a person started goes on
    limit(Some(0));
    until(5.0, "them to stop", || rig.count(&own, "a", "ready") == 4).await;
    assert!(rig.items(&own).iter().all(|i| i.attempt == 0));
    assert_eq!(rig.info(&own).state, "running");
    let asked = rig.run("m", ids(5..=5));
    until(5.0, "the one asked for", || {
        rig.info(&asked).state == "done"
    })
    .await;
    assert_eq!(rig.count(&own, "a", "ready"), 4);
    // calm again
    limit(None);
    until(5.0, "the rest", || rig.info(&own).state == "done").await;
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gpu_waits_for_whisper() {
    let gpu = Fake::new(Fake::spec("gpu", Class::Gpu), Behave::Echo);
    let rig = Rig::start("gpu", std::slice::from_ref(&gpu), |_| {});
    rig.put(one_node("g", "gpu", json!({})));
    rig.res.add(view(1, "image", Some("g1")));
    rig.host.transcribing.store(true, Ordering::SeqCst);
    rig.runner.wake();
    let run = rig.run("g", ids(1..=1));
    until(5.0, "the item", || rig.count(&run, "a", "ready") == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(gpu.calls(), 0);
    rig.host.transcribing.store(false, Ordering::SeqCst);
    rig.runner.wake();
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[test]
fn shards_resume() {
    let dir = dir("shards");
    let res = FakeResources::new();
    res.add(view(1, "sequence", Some("seq")));
    let store = FakeStore::new();
    let frames = Fake::new(
        Fake::spec("frames", Class::Cpu),
        Behave::Shards { n: 10, ms: 100 },
    );
    let flow: fusion_flow::Flow =
        serde_json::from_value(one_node("sh", "frames", json!({}))).unwrap();
    let life = || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let mut cfg = config(&dir, &res, &store);
        cfg.handle = Some(rt.handle().clone());
        cfg.lanes.cpu = Some(1);
        let runner =
            Runner::start(cfg, catalog(std::slice::from_ref(&frames)), FakeHost::new()).unwrap();
        runner.put_flow(flow.clone()).unwrap();
        (rt, runner)
    };
    let (rt, runner) = life();
    let run = runner
        .start_run("sh", ids(1..=1), Default::default())
        .unwrap();
    let done_shards = |r: &Runner| -> BTreeSet<String> {
        items_of(r, &run)
            .into_iter()
            .filter(|i| !i.shard.is_empty() && i.state == "done")
            .map(|i| i.shard)
            .collect()
    };
    until_blocking(10.0, "four shards", || done_shards(&runner).len() >= 4);
    rt.block_on(runner.stop(Duration::ZERO));
    let before = done_shards(&runner);
    drop(runner);
    drop(rt);
    let ran_before = frames.calls();
    assert!((4..10).contains(&before.len()), "{before:?}");

    let (rt, runner) = life();
    until_blocking(10.0, "the run to end", || {
        runner.run_info(&run).unwrap().state == "done"
    });
    let seen: Vec<String> = frames
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(_, s, _)| s.clone())
        .collect();
    let after: Vec<&String> = seen[ran_before..].iter().collect();
    assert!(
        after.iter().all(|s| !before.contains(*s)),
        "finished shards ran again: {after:?}"
    );
    assert_eq!(after.len() + before.len(), 10, "{seen:?}");
    let items = items_of(&runner, &run);
    let whole = items.iter().find(|i| i.shard.is_empty()).unwrap();
    assert_eq!(whole.state, "done");
    assert!(
        items
            .iter()
            .filter(|i| !i.shard.is_empty())
            .all(|i| i.parent == Some(whole.id))
    );
    let merged = store
        .commits
        .lock()
        .unwrap()
        .iter()
        .find_map(|c| match &c.what {
            Committed::Ran { outputs, parts, .. } if c.item == whole.id => {
                Some((outputs.values["out"].clone(), parts.len()))
            }
            _ => None,
        })
        .unwrap();
    let keys: Vec<String> = (0..10).map(|i| format!("s={i:03}-{i:03}")).collect();
    assert_eq!(merged, (json!(keys), 10));
    rt.block_on(runner.stop(Duration::from_secs(1)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn map_over_in_shards() {
    let count = Fake::new(
        StepSpec::new("count", 1, Class::Cpu)
            .input(Port::new("resource", PortType::Resource))
            .output(Port::new("items", PortType::Json.list())),
        Behave::Count(600),
    );
    let double = Fake::new(
        StepSpec::new("double", 1, Class::Cpu)
            .input(Port::new("items", PortType::Json))
            .output(Port::new("out", PortType::Json.list()))
            .map_over("items"),
        Behave::Double,
    );
    let rig = Rig::start("map", &[count.clone(), double.clone()], |_| {});
    rig.put(json!({
        "format": 1, "id": "map", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "count"}, {"id": "b", "step": "double"}],
        "edges": [{"from": "a.items", "to": "b.items"}]
    }));
    rig.res.add(view(1, "document", Some("m")));
    let run = rig.run("map", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(double.calls(), 3);
    let shards: Vec<String> = of_node(&rig.items(&run), "b")
        .into_iter()
        .map(|i| i.shard)
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(
        shards,
        ["i=000000-000255", "i=000256-000511", "i=000512-000599"]
    );
    let out = rig
        .store
        .commits
        .lock()
        .unwrap()
        .iter()
        .find_map(|c| match &c.what {
            Committed::Ran { outputs, .. } if c.node == "b" && c.shard.is_empty() => {
                Some(outputs.values["out"].clone())
            }
            _ => None,
        });
    let want: Vec<i64> = (0..600).map(|i| i * 2).collect();
    assert_eq!(out, Some(json!(want)));
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A step that keeps nothing and has no memo writes nothing to the catalogue, but a later version of it does: what an
/// older version found there may have to go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_version_says_so_when_it_found_nothing() {
    let look = |kind: &str, version: u32| {
        let spec = StepSpec::new(kind, version, Class::Cpu)
            .input(Port::new("resource", PortType::Resource))
            .output(Port::new("out", PortType::Json))
            .memo(false);
        Fake::new(spec, Behave::Echo)
    };
    let rig = Rig::start("later", &[look("first", 1), look("second", 2)], |_| {});
    rig.put(json!({
        "format": 1, "id": "later", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "first"}, {"id": "b", "step": "second"}], "edges": []
    }));
    rig.res.add(view(1, "document", Some("m")));
    let run = rig.run("later", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    let said: Vec<String> = {
        let commits = rig.store.commits.lock().unwrap();
        commits.iter().map(|c| c.node.clone()).collect()
    };
    assert_eq!(said, ["b"]);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_coalesced() {
    let clock = ManualClock::new(2000.0);
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let bad = Fake::new(
        Fake::spec("bad", Class::Cpu),
        Behave::Fail(vec![StepError::permanent("nope")]),
    );
    let c2 = clock.clone();
    let rig = Rig::start("events", &[echo.clone(), bad.clone()], move |c| {
        c.clock = Arc::new(c2);
        c.lanes.cpu = Some(8);
    });
    rig.put(one_node("e", "echo", json!({})));
    rig.put(one_node("b", "bad", json!({})));
    for i in 1..=500 {
        rig.res.add(view(i, "image", Some(&format!("e{i}"))));
    }
    let of_run = |kind: &str, run: &RunId| -> Vec<Value> {
        rig.host
            .events_of(kind)
            .into_iter()
            .filter(|e| e["run"] == json!(run.0))
            .collect()
    };

    // 500 items while the clock stands still: one progress event when it began, one at the end
    let run = rig.run("e", ids(1..=500));
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    let progress = of_run("flow.progress", &run);
    assert!((1..=2).contains(&progress.len()), "{}", progress.len());
    assert_eq!(
        progress.last().unwrap()["counts"],
        json!({"a": {"done": 500}})
    );
    let states: Vec<Value> = of_run("flow.run", &run)
        .iter()
        .map(|e| e["state"].clone())
        .collect();
    assert_eq!(states, [json!("running"), json!("done")]);
    assert!(of_run("flow.item", &run).is_empty(), "nothing failed");

    // 300 failures in the same second: 20 item events, the rest counted in progress
    let run = rig.run("b", ids(1..=300));
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(of_run("flow.item", &run).len(), 20);
    let suppressed: u64 = of_run("flow.progress", &run)
        .iter()
        .map(|e| e["suppressed"].as_u64().unwrap())
        .sum();
    assert_eq!(suppressed, 280);
    assert_eq!(rig.info(&run).counts, json!({"a": {"failed": 300}}));
    // the kept events: the run's states and the item events that went out
    let kept = rig.runner.events(&run, 0, 1000).unwrap();
    assert_eq!(kept.len(), 22);
    assert_eq!(kept[0].data["state"], json!("running"));
    assert_eq!(kept[21].data["state"], json!("done"));
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A source that keeps a flow off its files (ADR-060): the live run passes them by; the rest go in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sources_keep_flows_off_their_files() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let dir = dir("sources");
    let res = FakeResources::new();
    let store = FakeStore::new();
    let host = FakeHost::new();
    host.refused.lock().unwrap().push(("live".into(), 2));
    let runner = Runner::start(
        config(&dir, &res, &store),
        catalog(std::slice::from_ref(&echo)),
        host.clone(),
    )
    .unwrap();
    let live = json!({"format": 1, "id": "live", "triggers": ["resource.added"], "nodes": [{"id": "a", "step": "echo"}]});
    runner
        .put_flow(serde_json::from_value(live).unwrap())
        .unwrap();
    res.arrive(view(1, "image", Some("s1")));
    res.arrive(view(2, "image", Some("s2")));
    res.arrive(view(3, "image", Some("s3")));
    runner.observe(&json!({"type": "resource.added", "id": 3}));
    until(5.0, "the two it may take", || echo.calls() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut seen: Vec<i64> = echo
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(r, _, _)| *r)
        .collect();
    seen.sort();
    assert_eq!(seen, [1, 3], "resource 2's source keeps `live` off");
    runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_file_goes_through_its_live_flows_again() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let dir = dir("changed");
    let res = FakeResources::new();
    let runner = Runner::start(
        config(&dir, &res, &FakeStore::new()),
        catalog(std::slice::from_ref(&echo)),
        FakeHost::new(),
    )
    .unwrap();
    let live = json!({"format": 1, "id": "live", "triggers": ["resource.added"], "nodes": [{"id": "a", "step": "echo"}]});
    runner
        .put_flow(serde_json::from_value(live).unwrap())
        .unwrap();
    res.arrive(view(1, "document", Some("before")));
    runner.observe(&json!({"type": "resource.added", "resource_id": 1, "changed": false}));
    until(5.0, "the first time", || echo.calls() == 1).await;
    // told again without a change: nothing to do
    runner.observe(&json!({"type": "resource.added", "resource_id": 1, "changed": false}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(echo.calls(), 1);
    res.add(view(1, "document", Some("after")));
    runner.observe(&json!({"type": "resource.added", "resource_id": 1, "changed": true}));
    until(5.0, "the file as it is now", || echo.calls() == 2).await;
    runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cursors_feed_live_runs() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let after = Fake::new(Fake::spec("after", Class::Cpu), Behave::Echo);
    let dir = dir("cursors");
    let res = FakeResources::new();
    let store = FakeStore::new();
    let start = || {
        let runner = Runner::start(
            config(&dir, &res, &store),
            catalog(&[echo.clone(), after.clone()]),
            FakeHost::new(),
        )
        .unwrap();
        let live = json!({"format": 1, "id": "live", "triggers": ["resource.added"], "nodes": [{"id": "a", "step": "echo"}]});
        let follow = json!({"format": 1, "id": "follow", "triggers": ["step.done:echo"], "nodes": [{"id": "a", "step": "after"}]});
        runner
            .put_flow(serde_json::from_value(live).unwrap())
            .unwrap();
        runner
            .put_flow(serde_json::from_value(follow).unwrap())
            .unwrap();
        runner
    };
    // what came before the flow isn't its work
    res.arrive(view(1, "image", Some("l1")));
    res.arrive(view(2, "image", Some("l2")));
    let runner = start();
    let live_run = || {
        runner
            .runs(20)
            .unwrap()
            .into_iter()
            .find(|r| r.flow == "live" && r.state == "running")
            .unwrap()
    };
    assert_eq!(live_run().cursor, Some(json!({"after": 2, "done": false})));
    res.arrive(view(3, "image", Some("l3")));
    res.arrive(view(4, "image", Some("l4")));
    runner.observe(&json!({"type": "resource.added", "id": 4}));
    until(5.0, "the two new ones", || echo.calls() == 2).await;
    until(5.0, "the cursor", || {
        live_run().cursor == Some(json!({"after": 4, "done": false}))
    })
    .await;
    // the step.done flow took what echo ran on
    until(5.0, "the follow flow", || after.calls() == 2).await;
    let first = live_run().id;
    runner.stop(Duration::from_secs(1)).await;
    drop(runner);

    // while it's stopped one more comes; started again, it goes on from its cursor
    res.arrive(view(5, "image", Some("l5")));
    let runner = start();
    until(5.0, "the one that came", || echo.calls() == 3).await;
    let r = runner
        .runs(20)
        .unwrap()
        .into_iter()
        .find(|r| r.flow == "live" && r.state == "running")
        .unwrap();
    assert_eq!(r.id, first, "the same live run");
    assert_eq!(r.cursor, Some(json!({"after": 5, "done": false})));
    let mut seen: Vec<i64> = echo
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(r, _, _)| *r)
        .collect();
    seen.sort();
    assert_eq!(seen, [3, 4, 5]);

    // a new version: the old live run ends, the new one carries on from its cursor
    let v2 = json!({"format": 1, "id": "live", "version": 2, "triggers": ["resource.added"], "nodes": [{"id": "a", "step": "echo", "params": {"mode": "v2"}}]});
    runner
        .put_flow(serde_json::from_value(v2).unwrap())
        .unwrap();
    res.arrive(view(6, "image", Some("l6")));
    runner.hook(HookEvent::ResourceAdded);
    until(5.0, "the new version's work", || echo.calls() == 4).await;
    let runs = runner.runs(20).unwrap();
    let old = runs.iter().find(|r| r.id == first).unwrap();
    until(5.0, "the old live run to end", || {
        runner.run_info(&RunId(first.clone())).unwrap().state == "done"
    })
    .await;
    let new = runs
        .iter()
        .find(|r| r.flow == "live" && r.flow_version == 2)
        .unwrap();
    assert_eq!(new.cursor, Some(json!({"after": 6, "done": false})));
    assert_eq!(old.flow_version, 1);
    runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_gates_and_retry() {
    let review = Fake::new(
        Fake::spec("review", Class::Cpu)
            .gate(true)
            .memo(false)
            .role(Role::Control),
        Behave::Echo,
    );
    let next = Fake::new(Fake::chain("next", Class::Cpu), Behave::Echo);
    let picky = Fake::new(
        Fake::spec("picky", Class::Cpu),
        Behave::Fail(vec![StepError::permanent("not today")]),
    );
    let rig = Rig::start(
        "review",
        &[review.clone(), next.clone(), picky.clone()],
        |_| {},
    );
    rig.put(json!({
        "format": 1, "id": "r", "triggers": ["manual"],
        "nodes": [{"id": "gate", "step": "review"}, {"id": "next", "step": "next"}],
        "edges": [{"from": "gate.out", "to": "next.in"}]
    }));
    rig.res.add(view(1, "image", Some("g1")));
    rig.res.add(view(2, "image", Some("g2")));
    let run = rig.run("r", ids(1..=2));
    until(5.0, "two waiting", || {
        rig.count(&run, "gate", "waiting") == 2
    })
    .await;
    assert_eq!(review.calls(), 0);
    let waiting: Vec<Value> = rig
        .host
        .events_of("flow.item")
        .into_iter()
        .filter(|e| e["run"] == json!(run.0) && e["state"] == "waiting")
        .collect();
    assert_eq!(waiting.len(), 2);
    let gates = of_node(&rig.items(&run), "gate");
    rig.runner.approve(gates[0].id, true).unwrap();
    rig.runner.approve(gates[1].id, false).unwrap();
    assert!(matches!(
        rig.runner.approve(gates[1].id, true),
        Err(FlowError::State(_))
    ));
    assert!(matches!(
        rig.runner.approve(999_999, true),
        Err(FlowError::NoSuchItem(999_999))
    ));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    let c = rig.info(&run).counts;
    assert_eq!(c["gate"], json!({"done": 1, "cancelled": 1}));
    assert_eq!(c["next"], json!({"done": 1}));

    // a failed item tried again on request: the finished run comes back for it
    rig.put(one_node("p", "picky", json!({})));
    let run = rig.run("p", ids(1..=1));
    until(5.0, "the failure", || rig.info(&run).state == "done").await;
    assert_eq!(rig.count(&run, "a", "failed"), 1);
    let n = rig
        .runner
        .retry(
            &run,
            ItemFilter {
                states: vec![fusion_flow::ItemState::Failed],
                ..ItemFilter::default()
            },
        )
        .unwrap();
    assert_eq!(n, 1);
    until(5.0, "the retry", || rig.count(&run, "a", "done") == 1).await;
    until(5.0, "the run to end again", || {
        rig.info(&run).state == "done"
    })
    .await;
    assert_eq!(picky.calls(), 2);
    assert!(matches!(
        rig.runner
            .retry(&RunId("nope".into()), ItemFilter::default()),
        Err(FlowError::NoSuchRun(_))
    ));
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dry_run_and_steps() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let gpu = Fake::new(Fake::spec("gpu", Class::Gpu), Behave::Echo);
    *gpu.blocked.lock().unwrap() = Some("a model".into());
    let rig = Rig::start("plan", &[echo.clone(), gpu.clone()], |_| {});
    rig.put(json!({
        "format": 1, "id": "p", "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "a", "step": "echo"}, {"id": "b", "step": "echo", "when": {"op": "ext", "any": ["png"]}}]
    }));
    for i in 1..=10 {
        let mut v: ResourceView = view(
            i,
            if i <= 8 { "image" } else { "video" },
            Some(&format!("dr{i}")),
        );
        v.ext = Some(if i <= 3 { "png".into() } else { "jpg".into() });
        rig.res.add(v);
    }
    let run = rig.run("p", ids(1..=2));
    until(5.0, "two done", || rig.info(&run).state == "done").await;
    let p = rig.runner.plan("p", &Scope::All, 100).unwrap();
    assert_eq!((p.resources, p.taken, p.truncated), (10, 8, false));
    assert_eq!((p.nodes["a"].items, p.nodes["a"].cached), (8, 2));
    assert_eq!((p.nodes["b"].items, p.nodes["b"].cached), (3, 2));
    let p = rig.runner.plan("p", &Scope::All, 5).unwrap();
    assert!(p.truncated);
    // the flow as the run started with it, for its page
    let def = rig.runner.run_definition(&run).unwrap();
    assert_eq!(
        (def["id"].clone(), def["nodes"][1]["id"].clone()),
        (json!("p"), json!("b"))
    );
    assert!(rig.runner.run_definition(&RunId("nope".into())).is_err());
    let steps = rig.runner.describe_steps();
    let g = steps["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "gpu")
        .unwrap();
    assert_eq!(
        (g["ready"].clone(), g["needs"].clone(), g["lane"].clone()),
        (json!(false), json!("a model"), json!("gpu"))
    );
    assert!(rig.runner.plan("nope", &Scope::All, 5).is_err());
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn found_resources_enter_the_run() {
    let split = Fake::new(Fake::spec("split", Class::Io), Behave::Split(3));
    let parse = Fake::new(Fake::spec("parse", Class::Cpu), Behave::Echo);
    let next = Fake::new(Fake::chain("next", Class::Cpu), Behave::Echo);
    let rig = Rig::start(
        "children",
        &[split.clone(), parse.clone(), next.clone()],
        |_| {},
    );
    *rig.store.children_to.lock().unwrap() = Some(rig.res.clone());
    rig.put(json!({
        "format": 1, "id": "mail", "triggers": ["manual"],
        "nodes": [
            {"id": "split", "step": "split", "when": {"op": "kind", "any": ["mailbox"]}},
            {"id": "parse", "step": "parse", "when": {"op": "kind", "any": ["email"]}},
            {"id": "next", "step": "next"}
        ],
        "edges": [{"from": "parse.out", "to": "next.in"}]
    }));
    rig.res.add(view(1, "mailbox", Some("mbox")));
    let run = rig.run("mail", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    let c = rig.info(&run).counts;
    assert_eq!(
        c,
        json!({"split": {"done": 1}, "parse": {"done": 3}, "next": {"done": 3}})
    );
    let items = rig.items(&run);
    let finder = of_node(&items, "split")[0].id;
    let parsed = of_node(&items, "parse");
    assert!(
        parsed
            .iter()
            .all(|i| i.parent == Some(finder) && i.shard.is_empty() && i.resource >= 1000)
    );
    assert_eq!(next.calls(), 3);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// Rivet's "replay from this step": the step and the steps after it run again for one resource,
/// past the memo, as new items; the steps before it are left as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replay_from_a_step() {
    let first = Fake::new(Fake::spec("first", Class::Cpu), Behave::Echo);
    let mid = Fake::new(Fake::chain("mid", Class::Cpu), Behave::Echo);
    let last = Fake::new(Fake::chain("last", Class::Cpu), Behave::Echo);
    let rig = Rig::start(
        "replay",
        &[first.clone(), mid.clone(), last.clone()],
        |_| {},
    );
    rig.put(json!({
        "format": 1, "id": "rp", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "first"}, {"id": "b", "step": "mid"}, {"id": "c", "step": "last"}],
        "edges": [{"from": "a.out", "to": "b.in"}, {"from": "b.out", "to": "c.in"}]
    }));
    rig.res.add(view(1, "image", Some("rp1")));
    rig.res.add(view(2, "image", Some("rp2")));
    let run = rig.run("rp", ids(1..=2));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!((first.calls(), mid.calls(), last.calls()), (2, 2, 2));
    let items = rig.items(&run);
    let b1 = items
        .iter()
        .find(|i| i.node == "b" && i.resource == 1)
        .unwrap()
        .clone();
    let a1 = items
        .iter()
        .find(|i| i.node == "a" && i.resource == 1)
        .unwrap()
        .id;

    let new = rig.runner.replay(&run, b1.id).unwrap();
    assert_ne!(new, b1.id);
    until(5.0, "the replay to end", || {
        rig.info(&run).state == "done" && rig.count(&run, "c", "done") == 2
    })
    .await;
    // b and c ran again for resource 1 only (no memo), a didn't
    assert_eq!((first.calls(), mid.calls(), last.calls()), (2, 3, 3));
    let items = rig.items(&run);
    assert!(items.iter().any(|i| i.id == a1), "a's item is kept");
    assert!(!items.iter().any(|i| i.id == b1.id), "b's old item is gone");
    let c1 = items
        .iter()
        .find(|i| i.node == "c" && i.resource == 1)
        .unwrap();
    assert!(rig.runner.item_values(&run, c1.id).unwrap()["replay"] == json!(true));
    assert_eq!(
        rig.runner.item_values(&run, a1).unwrap()["replay"],
        json!(false)
    );
    let c = rig.info(&run).counts;
    assert_eq!(c["b"], json!({"done": 2}));
    assert_eq!(c["c"], json!({"done": 2}));
    // one resource's path
    let path = rig
        .runner
        .items(
            &run,
            &ItemFilter {
                resource: Some(1),
                ..ItemFilter::default()
            },
            None,
            100,
        )
        .unwrap();
    assert_eq!(path.len(), 3);
    assert!(path.iter().all(|i| i.resource == 1));

    assert!(matches!(
        rig.runner.replay(&run, 999_999),
        Err(FlowError::NoSuchItem(999_999))
    ));
    assert!(matches!(
        rig.runner.replay(&RunId("nope".into()), a1),
        Err(FlowError::NoSuchItem(_))
    ));
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// The app's memory budget as a test sees it: room while `open`, never for more than 1000 MiB; what's held.
struct Gate {
    open: std::sync::atomic::AtomicBool,
    held: Arc<std::sync::atomic::AtomicU64>,
}

struct Hold(u64, Arc<std::sync::atomic::AtomicU64>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.1.fetch_sub(self.0, Ordering::SeqCst);
    }
}

impl fusion_flow::MemoryGate for Gate {
    fn admit(&self, what: &str, mb: u64) -> fusion_flow::Room {
        if mb > 1000 {
            return fusion_flow::Room::Never(format!("{what} needs {mb} MB, more than the limit"));
        }
        if !self.open.load(Ordering::SeqCst) {
            return fusion_flow::Room::Wait(format!("{what} waits for memory"));
        }
        self.held.fetch_add(mb, Ordering::SeqCst);
        fusion_flow::Room::Held(Box::new(Hold(mb, self.held.clone())))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn items_wait_for_room_in_the_memory_budget_and_give_it_back() {
    let small = Fake::new(Fake::spec("small", Class::Cpu).memory_mb(100), Behave::Echo);
    let huge = Fake::new(Fake::spec("huge", Class::Cpu).memory_mb(4000), Behave::Echo);
    let free = Fake::new(Fake::spec("free", Class::Cpu), Behave::Echo);
    let held = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let gate = Arc::new(Gate {
        open: std::sync::atomic::AtomicBool::new(false),
        held: held.clone(),
    });
    let g = gate.clone();
    let rig = Rig::start(
        "memory",
        &[small.clone(), huge.clone(), free.clone()],
        move |c| c.memory = Some(g),
    );
    rig.put(json!({
        "format": 1, "id": "mem", "triggers": ["manual"],
        "nodes": [{"id": "s", "step": "small"}, {"id": "h", "step": "huge"}, {"id": "f", "step": "free"}],
        "edges": []
    }));
    rig.res.add(view(1, "image", Some("i1")));
    rig.res.add(view(2, "image", Some("i2")));
    let run = rig.run("mem", ids(1..=2));
    // a step that asks for nothing runs; one bigger than the whole limit fails with why; one that fits waits
    until(10.0, "the free and huge items to end", || {
        let c = rig.info(&run).counts;
        c["f"]["done"] == 2 && c["h"]["failed"] == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(small.calls(), 0);
    assert_eq!(rig.info(&run).counts["s"], json!({"ready": 2}));
    let failed = of_node(&items_of(&rig.runner, &run), "h");
    assert!(
        failed[0]
            .error
            .as_ref()
            .is_some_and(|e| e.contains("more than the limit")),
        "{:?}",
        failed[0].error
    );
    // room: they run, and give it back when they end
    gate.open.store(true, Ordering::SeqCst);
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(small.calls(), 2);
    assert_eq!(held.load(Ordering::SeqCst), 0);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// ADR-061: a node run for each element of a list (Rivet's split), and the `go` input every node has (it runs only
/// when an edge into `go` carried a value).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn for_each_and_go() {
    let list = Fake::new(
        Fake::spec("list", Class::Cpu),
        Behave::Const(json!([1, 2, 3])),
    );
    let none = Fake::new(Fake::spec("none", Class::Cpu), Behave::Const(Value::Null));
    let per = Fake::new(Fake::chain("per", Class::Cpu), Behave::Echo);
    let all = Fake::new(
        StepSpec::new("all", 1, Class::Cpu)
            .input(Port::new("parts", PortType::Json.list()))
            .output(Port::new("out", PortType::Json)),
        Behave::Echo,
    );
    let yes = Fake::new(Fake::spec("yes", Class::Cpu), Behave::Echo);
    let no = Fake::new(Fake::spec("no", Class::Cpu), Behave::Echo);
    let after_no = Fake::new(Fake::chain("after_no", Class::Cpu), Behave::Echo);
    let rig = Rig::start(
        "each",
        &[
            list.clone(),
            none.clone(),
            per.clone(),
            all.clone(),
            yes.clone(),
            no.clone(),
            after_no.clone(),
        ],
        |_| {},
    );
    rig.put(json!({
        "format": 1, "id": "each", "triggers": ["manual"],
        "nodes": [
            {"id": "list", "step": "list"}, {"id": "none", "step": "none"},
            {"id": "per", "step": "per", "each": "in"}, {"id": "all", "step": "all"},
            {"id": "yes", "step": "yes"}, {"id": "no", "step": "no"}, {"id": "after_no", "step": "after_no"}
        ],
        "edges": [
            {"from": "list.out", "to": "per.in"}, {"from": "per.out", "to": "all.parts"},
            {"from": "list.out", "to": "yes.go"}, {"from": "none.out", "to": "no.go"},
            {"from": "no.out", "to": "after_no.in"}
        ]
    }));
    rig.res.add(view(1, "image", Some("each1")));
    let run = rig.run("each", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    // three elements, three shards, one list of three values in order
    assert_eq!(per.calls(), 3);
    let items = rig.items(&run);
    let whole = items
        .iter()
        .find(|i| i.node == "per" && i.shard.is_empty())
        .unwrap();
    let out = &rig.runner.item_values(&run, whole.id).unwrap()["outputs"]["out"];
    let got: Vec<Value> = out
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["got"]["in"].clone())
        .collect();
    assert_eq!(got, vec![json!(1), json!(2), json!(3)]);
    assert_eq!(all.calls(), 1);
    // go: carried a value -> ran (and wasn't given it); null -> skipped, and so was what came after it
    assert_eq!((yes.calls(), no.calls(), after_no.calls()), (1, 0, 0));
    assert_eq!(rig.count(&run, "no", "skipped"), 1);
    assert_eq!(rig.count(&run, "after_no", "skipped"), 1);
    let y = of_node(&items, "yes");
    let yv = rig.runner.item_values(&run, y[0].id).unwrap();
    assert!(yv["inputs"].get("go").is_none(), "{yv}");

    // checked when saved: `each` names an input; a node run for each puts out lists
    let bad = rig.runner.put_flow(
        serde_json::from_value(json!({
            "format": 1, "id": "bad", "triggers": ["manual"],
            "nodes": [{"id": "list", "step": "list"}, {"id": "per", "step": "per", "each": "nope"}],
            "edges": [{"from": "list.out", "to": "per.in"}]
        }))
        .unwrap(),
    );
    let codes: Vec<String> = bad.unwrap_err().into_iter().map(|p| p.code).collect();
    assert_eq!(codes, ["each"]);
}

/// The engine's limits (flows.json): at most `max_parallel_runs` runs start steps at once, the rest wait their turn
/// (a sub-flow's run takes no place), and the limit changes while it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_limits_runs_at_once() {
    let slow = Fake::new(
        Fake::spec("slow", Class::Cpu),
        Behave::Sleep {
            ms: 600,
            cooperative: true,
        },
    );
    let rig = Rig::start("runs-at-once", std::slice::from_ref(&slow), |c| {
        c.limits.max_parallel_runs = 1;
    });
    rig.put(one_node("s", "slow", json!({})));
    rig.res.add(view(1, "image", Some("a")));
    rig.res.add(view(2, "image", Some("b")));
    rig.res.add(view(3, "image", Some("c")));
    let first = rig.run("s", ids(1..=1));
    until(5.0, "the first run's step to start", || {
        rig.first(&first).state == "running"
    })
    .await;
    let second = rig.run("s", ids(2..=2));
    let nested = rig
        .runner
        .start_run(
            "s",
            ids(3..=3),
            fusion_flow::RunOptions {
                nested: true,
                ..Default::default()
            },
        )
        .unwrap();
    // the sub-flow's run goes at once; the second waits for a place
    until(5.0, "the nested run to start", || {
        rig.first(&nested).state != "ready"
    })
    .await;
    until(5.0, "the engine to see the second waiting", || {
        rig.runner.view().runs_waiting == vec![second.0.clone()]
    })
    .await;
    assert_eq!(rig.first(&second).state, "ready");
    let v = rig.runner.view();
    assert!(v.runs_active >= 2, "{v:?}");
    assert_eq!(v.lanes.get("cpu").map(|l| l[0] >= 1), Some(true), "{v:?}");
    until(5.0, "the first run to end", || {
        rig.info(&first).state == "done"
    })
    .await;
    until(5.0, "the second run to end", || {
        rig.info(&second).state == "done"
    })
    .await;
    // and changed while it runs: none waits
    let mut l = rig.runner.limits();
    l.max_parallel_runs = 0;
    rig.runner.set_limits(l).unwrap();
    rig.res.add(view(4, "image", Some("d")));
    rig.res.add(view(5, "image", Some("e")));
    let a = rig.run("s", ids(4..=4));
    let b = rig.run("s", ids(5..=5));
    until(5.0, "both to run together", || {
        rig.first(&a).state == "running" && rig.first(&b).state == "running"
    })
    .await;
    // limits that don't hold are refused
    let bad = fusion_flow::EngineLimits {
        retry_waits_s: Some(Vec::new()),
        ..Default::default()
    };
    assert!(rig.runner.set_limits(bad).is_err());
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// `max_steps`: a resource that would take more steps in a run than the engine allows fails, with why and what to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_limits_steps_per_resource() {
    let count = Fake::new(
        StepSpec::new("count", 1, Class::Cpu)
            .input(Port::new("resource", PortType::Resource))
            .output(Port::new("items", PortType::Json.list())),
        Behave::Count(600),
    );
    let double = Fake::new(
        StepSpec::new("double", 1, Class::Cpu)
            .input(Port::new("items", PortType::Json))
            .output(Port::new("out", PortType::Json.list()))
            .map_over("items"),
        Behave::Double,
    );
    let rig = Rig::start("max-steps", &[count.clone(), double.clone()], |c| {
        c.limits.max_steps = 3;
    });
    rig.put(json!({
        "format": 1, "id": "map", "triggers": ["manual"],
        "nodes": [{"id": "a", "step": "count"}, {"id": "b", "step": "double"}],
        "edges": [{"from": "a.items", "to": "b.items"}]
    }));
    rig.res.add(view(1, "document", Some("m")));
    let run = rig.run("map", ids(1..=1));
    until(5.0, "the run to end", || rig.info(&run).state == "done").await;
    // a and b, then b's three shards: five, past three
    let b = of_node(&rig.items(&run), "b");
    assert_eq!(b.len(), 1, "{b:?}");
    assert_eq!(b[0].state, "failed");
    let why = b[0].error.clone().unwrap_or_default();
    assert!(
        why.contains("limit of 3") && why.contains("Engine settings"),
        "{why}"
    );
    assert_eq!(double.calls(), 0);
    // raised, the retry goes through
    let mut l = rig.runner.limits();
    l.max_steps = 100;
    rig.runner.set_limits(l).unwrap();
    rig.runner.retry(&run, ItemFilter::default()).unwrap();
    until(5.0, "the run to end again", || {
        rig.info(&run).state == "done"
            && of_node(&rig.items(&run), "b")
                .iter()
                .all(|i| i.state == "done")
    })
    .await;
    assert_eq!(double.calls(), 3);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// The engine's tries again: its waits for steps that keep the built-in ones, `max_retries` over any step's.
#[test]
fn engine_limits_retries() {
    use fusion_flow::{EngineLimits, RetryPolicy};
    let builtin = RetryPolicy::default();
    let own = RetryPolicy {
        waits_s: vec![5, 10, 20, 40],
        ..RetryPolicy::default()
    };
    let none = EngineLimits::default();
    assert_eq!(none.policy(&builtin), builtin);
    assert_eq!(none.policy(&own), own);
    let l = EngineLimits {
        max_retries: Some(5),
        retry_waits_s: Some(vec![30, 120]),
        ..EngineLimits::default()
    };
    assert_eq!(l.policy(&builtin).waits_s, vec![30, 120, 120, 120, 120]);
    // a step's own waits are kept, and capped
    assert_eq!(l.policy(&own).waits_s, vec![5, 10, 20, 40]);
    let fewer = EngineLimits {
        max_retries: Some(1),
        ..EngineLimits::default()
    };
    assert_eq!(fewer.policy(&own).waits_s, vec![5]);
    assert_eq!(fewer.policy(&builtin).waits_s, vec![60]);
    let off = EngineLimits {
        max_retries: Some(0),
        ..EngineLimits::default()
    };
    assert!(off.policy(&builtin).waits_s.is_empty());
    assert!(
        EngineLimits {
            max_retries: Some(101),
            ..EngineLimits::default()
        }
        .check()
        .iter()
        .any(|m| m.contains("max_retries"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tags_start_flows_hooks_name_their_runs_and_items_wake() {
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let any = Fake::new(Fake::spec("any", Class::Cpu), Behave::Echo);
    // answers `pending` (a long wait) once, as hook.wait does until its webhook is called
    let wait = Fake::new(
        Fake::spec("wait", Class::Cpu),
        Behave::Fail(vec![StepError::pending(3600, "waiting for its webhook")]),
    );
    let dir = dir("tags-hooks");
    let res = FakeResources::new();
    let store = FakeStore::new();
    for i in 1..=4 {
        res.add(view(i, "image", Some(&format!("t{i}"))));
    }
    let runner = Runner::start(
        config(&dir, &res, &store),
        catalog(&[echo.clone(), any.clone(), wait.clone()]),
        FakeHost::new(),
    )
    .unwrap();
    for f in [
        json!({"format": 1, "id": "invoices", "triggers": ["tag.added:invoice"], "nodes": [{"id": "a", "step": "echo"}]}),
        json!({"format": 1, "id": "tagged", "triggers": ["tag.added"], "nodes": [{"id": "a", "step": "any"}]}),
        json!({"format": 1, "id": "waits", "triggers": ["manual"], "nodes": [{"id": "w", "step": "wait"}]}),
    ] {
        runner.put_flow(serde_json::from_value(f).unwrap()).unwrap();
    }
    // a tag on the app's bus: the flow for that tag (any case) and the flow for any tag take the resource
    runner.observe(&json!({"type": "tag.added", "resource": 3, "tag": "Invoice", "by": "user"}));
    until(5.0, "the invoice flow", || echo.calls() == 1).await;
    until(5.0, "the any-tag flow", || any.calls() == 1).await;
    runner.observe(&json!({"type": "tag.added", "resource": "x4", "tag": "receipt"}));
    until(5.0, "the any-tag flow again", || any.calls() == 2).await;
    runner.hook(HookEvent::TagAdded {
        resource: 3,
        tag: "invoice".into(),
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(echo.calls(), 1, "a run takes a resource once");
    assert_eq!(any.calls(), 2);

    // a webhook's run: its trigger names the hook, with the step's timings and stats
    let run = runner
        .start_run(
            "invoices",
            ids(1..=2),
            fusion_flow::RunOptions {
                hook: Some("h1".into()),
                ..Default::default()
            },
        )
        .unwrap();
    until(5.0, "the hook's run", || {
        runner.run_info(&run).unwrap().state == "done"
    })
    .await;
    assert_eq!(runner.run_info(&run).unwrap().trigger, "hook:h1");
    let items = items_of(&runner, &run);
    assert!(items.iter().all(|i| i.started.is_some()), "{items:?}");
    let stats = runner.step_stats(&run).unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(
        (stats[0].node.as_str(), stats[0].items, stats[0].tries),
        ("a", 2, 2)
    );
    assert_eq!(stats[0].states.get("done"), Some(&2));
    assert_eq!(stats[0].timed, 2);
    assert!(stats[0].mean_s.is_some() && stats[0].error.is_none());

    // a pending item waits its hour; woken, it goes on now
    let run = runner
        .start_run("waits", ids(1..=1), Default::default())
        .unwrap();
    until(5.0, "the item to wait", || {
        items_of(&runner, &run)
            .first()
            .is_some_and(|i| i.state == "retry")
    })
    .await;
    let item = items_of(&runner, &run)[0].id;
    assert_eq!(runner.wake_item(item), Ok(true));
    until(5.0, "the woken item", || {
        runner.run_info(&run).unwrap().state == "done"
    })
    .await;
    assert_eq!(runner.wake_item(item), Ok(false), "done: nothing to wake");
    assert!(matches!(
        runner.wake_item(99_999),
        Err(FlowError::NoSuchItem(_))
    ));
    runner.stop(Duration::from_secs(1)).await;
}

/// A run with no resource (ADR-113): one item for resource 0 with the `none` view, whatever the catalogue holds; a
/// flow that takes only some kinds takes none of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_with_no_resource() {
    let a = Fake::new(Fake::spec("a", Class::Io), Behave::Echo);
    let rig = Rig::start("no-resource", std::slice::from_ref(&a), |_| {});
    rig.put(one_node("lone", "a", json!({})));
    rig.res.add(view(1, "audio", Some("a1")));
    let opts = fusion_flow::RunOptions {
        input: Some(json!({"value": {"bucket": "b", "key": "k"}})),
        ..Default::default()
    };
    let run = rig.runner.start_run("lone", Scope::None, opts).unwrap();
    until(10.0, "the run to end", || rig.info(&run).state == "done").await;
    assert_eq!(rig.info(&run).counts["a"], json!({"done": 1}));
    let seen = a.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].0, fusion_flow::NO_RESOURCE);
    let commits = rig.store.commits.lock().unwrap().clone();
    assert!(commits.iter().all(|c| c.resource == 0), "{commits:?}");
    // the scope as saved and read back
    assert_eq!(
        serde_json::to_value(Scope::None).unwrap(),
        json!({"by": "none"})
    );
    // a flow over audio only: nothing to do
    let mut picky = one_node("picky", "a", json!({}));
    picky["takes"] = json!({"op": "kind", "any": ["audio"]});
    rig.put(picky);
    let run = rig.run("picky", Scope::None);
    until(10.0, "the picky run to end", || {
        rig.info(&run).state == "done"
    })
    .await;
    assert_eq!(a.calls(), 1);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A schedule written `every <n> none` starts runs with no resource (ADR-113): an S3 import or a queue poll, not
/// one item per resource of the catalogue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_with_no_resource() {
    let a = Fake::new(Fake::spec("a", Class::Io), Behave::Echo);
    let rig = Rig::start("schedule-none", std::slice::from_ref(&a), |_| {});
    rig.res.add(view(1, "audio", Some("a1")));
    rig.res.add(view(2, "audio", Some("a2")));
    let mut f = one_node("poll", "a", json!({}));
    f["triggers"] = json!(["schedule:every 1s none"]);
    rig.put(f);
    until(15.0, "a scheduled run", || a.calls() >= 1).await;
    let seen = a.seen.lock().unwrap().clone();
    assert!(
        seen.iter().all(|s| s.0 == fusion_flow::NO_RESOURCE),
        "only the no-resource item: {seen:?}"
    );
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// A schedule at a time of day goes by the clock on the wall, starts once a day, isn't started by being turned on
/// after its time, and starts nothing while the app says there's nothing to do (ADR-205).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_at_a_time_of_day() {
    // Thursday 1 January 1970, 05:00 UTC, which is 07:00 two hours east
    let clock = ManualClock::new(5.0 * 3600.0);
    let a = Fake::new(Fake::spec("a", Class::Io), Behave::Echo);
    let rig = Rig::start("schedule-at", std::slice::from_ref(&a), |c| {
        c.clock = Arc::new(clock.clone());
    });
    rig.host.offset.store(7200, Ordering::SeqCst);
    let flow = |id: &str, spec: &str, on: bool| {
        let mut f = one_node(id, "a", json!({}));
        f["triggers"] = json!([spec]);
        f["enabled"] = json!(on);
        f
    };
    rig.put(flow("day", "schedule:at 08:00 none", true));
    rig.put(flow("friday", "schedule:at 08:00 on fri none", true));
    rig.put(flow("off", "schedule:at 08:00 none", false));
    let runs = |id: &str| {
        rig.runner
            .runs(100)
            .unwrap()
            .iter()
            .filter(|r| r.flow == id)
            .count()
    };
    let settle = || async {
        rig.runner.wake();
        tokio::time::sleep(Duration::from_millis(1500)).await;
    };
    settle().await;
    assert_eq!(runs("day"), 0, "seven isn't eight");
    clock.advance(3700.0);
    rig.runner.wake();
    until(10.0, "the day's run", || runs("day") == 1).await;
    settle().await;
    assert_eq!((runs("day"), runs("friday"), runs("off")), (1, 0, 0));
    // turned on at eleven: today's time is gone
    clock.advance(3.0 * 3600.0);
    rig.put(flow("off", "schedule:at 08:00 none", true));
    settle().await;
    assert_eq!((runs("day"), runs("off")), (1, 0));
    clock.advance(21.0 * 3600.0);
    rig.runner.wake();
    until(10.0, "Friday's runs", || {
        (runs("day"), runs("friday"), runs("off")) == (2, 1, 1)
    })
    .await;
    // nothing to do: no run, and the time is over
    rig.host.idle.store(true, Ordering::SeqCst);
    clock.advance(86_400.0);
    settle().await;
    rig.host.idle.store(false, Ordering::SeqCst);
    settle().await;
    assert_eq!(runs("day"), 2);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// The computer's clock, counting how often it's read: the scheduler reads it at every turn.
#[derive(Default)]
struct CountedClock(AtomicUsize);

impl fusion_flow::Clock for CountedClock {
    fn now(&self) -> f64 {
        self.0.fetch_add(1, Ordering::SeqCst);
        fusion_flow::SystemClock.now()
    }
}

/// A live feed that can bring nothing (work paused with its window full, or its run paused) leaves the scheduler
/// asleep between its looks each second: it once turned without a rest, a whole processor's worth, for as long as
/// the pause lasted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_feed_that_waits_uses_no_processor() {
    async fn reads(clock: &CountedClock) -> usize {
        // what it still had to do first
        tokio::time::sleep(Duration::from_millis(500)).await;
        let before = clock.0.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(2)).await;
        clock.0.load(Ordering::SeqCst) - before
    }
    let clock = Arc::new(CountedClock::default());
    let echo = Fake::new(Fake::spec("echo", Class::Cpu), Behave::Echo);
    let rig = Rig::start("feed-rests", std::slice::from_ref(&echo), |c| {
        c.feed_window = 4;
        c.feed_page = 4;
        c.feed_poll_s = 0.2;
        c.clock = clock.clone();
    });
    rig.host.set_pause(Pause::Finish);
    rig.runner.wake();
    let mut f = one_node("live", "echo", json!({}));
    f["triggers"] = json!(["resource.added"]);
    rig.put(f);
    for i in 1..=10 {
        rig.res.arrive(view(i, "image", Some(&format!("p{i}"))));
    }
    let ready = || rig.runner.view().steps_ready;
    until(5.0, "the window to fill", || ready() == 4).await;
    let n = reads(&clock).await;
    assert!(n < 200, "work paused, window full: {n} reads in 2 s");
    assert_eq!((ready(), echo.calls()), (4, 0));

    // the pause over: everything comes through, by itself
    rig.host.set_pause(Pause::None);
    rig.runner.wake();
    until(10.0, "all ten", || echo.calls() == 10).await;

    // polls that bring nothing write nothing
    let run = RunId(rig.runner.runs(10).unwrap()[0].id.clone());
    until(5.0, "all ten kept", || rig.count(&run, "a", "done") == 10).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (written, polls) = (rig.info(&run).updated, rig.res.pages.load(Ordering::SeqCst));
    until(5.0, "three more polls", || {
        rig.res.pages.load(Ordering::SeqCst) >= polls + 3
    })
    .await;
    assert_eq!(rig.info(&run).updated, written);

    // the run itself paused, with room in its window
    rig.runner.pause(&run).unwrap();
    let n = reads(&clock).await;
    assert!(n < 200, "the run paused: {n} reads in 2 s");
    rig.res.arrive(view(11, "image", Some("p11")));
    rig.runner.resume(&run).unwrap();
    until(5.0, "the one added meanwhile", || echo.calls() == 11).await;
    rig.runner.stop(Duration::from_secs(1)).await;
}
