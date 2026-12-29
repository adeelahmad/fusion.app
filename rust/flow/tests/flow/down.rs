//! Servers that aren't answering (ADR-029): items blocked on `<server>:down` wait without re-checks of their own and
//! one at a time tries the server again, after 15 s doubling to at most 5 minutes; the first that gets through lets
//! every other one of a running run go at once. Waiting and trying count no try; paused runs are left alone; the
//! wait survives a restart; a capability event still lets them go at once; 10,000 of them go in one go.

use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use fusion_flow::{
    Catalog, Class, FailureClass, HookEvent, ItemFilter, ItemInfo, ManualClock, Port, PortType,
    RunId, Runner, RunnerConfig, Scope, Step, StepCtx, StepError, StepOutputs, StepSpec, Values,
};
use serde_json::{Value, json};

use crate::common::{
    Behave, Fake, FakeHost, FakeResources, FakeStore, config, dir, one_node, until, view,
};

/// A step whose server may be down: while `up` is off it says so (blocked on `<server>:down`), as the LLM steps do
/// when nothing answers; while `hold` is on, each call waits (a try that takes long).
struct OnServer {
    spec: StepSpec,
    need: String,
    up: AtomicBool,
    hold: AtomicBool,
    calls: AtomicUsize,
    /// (resource, attempt) of each call.
    seen: Mutex<Vec<(i64, u32)>>,
}

impl OnServer {
    fn new(kind: &str, server: &str) -> Arc<OnServer> {
        Arc::new(OnServer {
            spec: StepSpec::new(kind, 1, Class::Remote)
                .remote(server)
                .input(Port::new("resource", PortType::Resource))
                .output(Port::new("out", PortType::Json)),
            need: format!("{server}:down"),
            up: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn seen(&self) -> Vec<(i64, u32)> {
        self.seen.lock().unwrap().clone()
    }

    fn set_up(&self, up: bool) {
        self.up.store(up, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Step for OnServer {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Values) -> Result<StepOutputs, StepError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap()
            .push((ctx.resource.id, ctx.attempt));
        while self.hold.load(Ordering::SeqCst) {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                _ = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
            }
        }
        if self.up.load(Ordering::SeqCst) {
            Ok(StepOutputs::default().value("out", json!({"resource": ctx.resource.id})))
        } else {
            let server = self.need.trim_end_matches(":down");
            Err(StepError::blocked(
                self.need.clone(),
                format!("{server} isn't answering. These items wait and go on by themselves once it answers."),
            )
            .with_kind("down"))
        }
    }
}

struct Rig {
    runner: Arc<Runner>,
    res: Arc<FakeResources>,
    store: Arc<FakeStore>,
    host: Arc<FakeHost>,
    clock: ManualClock,
}

/// A runner over `steps` in `dir` (kept: a second one starts on the same flows.db), on `clock`, every remote server
/// four wide unless `tune` says.
fn start(
    dir: &Path,
    steps: &[Arc<dyn Step>],
    clock: &ManualClock,
    res: Arc<FakeResources>,
    store: Arc<FakeStore>,
    tune: impl FnOnce(&mut RunnerConfig),
) -> Rig {
    let host = FakeHost::new();
    let mut cfg = config(dir, &res, &store);
    cfg.clock = Arc::new(clock.clone());
    cfg.lanes.remote_default = 4;
    tune(&mut cfg);
    let catalog = || {
        let mut cat = Catalog::new();
        for s in steps {
            cat.register(s.clone()).unwrap();
        }
        cat
    };
    // the last runner's lock goes when its thread does
    let started = Instant::now();
    let runner = loop {
        match Runner::start(cfg.clone(), catalog(), host.clone()) {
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
    Rig {
        runner,
        res,
        store,
        host,
        clock: clock.clone(),
    }
}

impl Rig {
    fn put(&self, flow: Value) {
        self.runner
            .put_flow(serde_json::from_value(flow).unwrap())
            .unwrap();
    }

    fn run(&self, flow: &str, ids: std::ops::RangeInclusive<i64>) -> RunId {
        self.runner
            .start_run(flow, Scope::Ids { ids: ids.collect() }, Default::default())
            .unwrap()
    }

    fn items(&self, run: &RunId) -> Vec<ItemInfo> {
        self.runner
            .items(run, &ItemFilter::default(), None, 1_000_000)
            .unwrap()
    }

    fn count(&self, run: &RunId, state: &str) -> i64 {
        self.runner.run_info(run).unwrap().counts["a"][state]
            .as_i64()
            .unwrap_or(0)
    }

    fn state(&self, run: &RunId) -> String {
        self.runner.run_info(run).unwrap().state
    }

    /// The clock moved to `t` and the runner told.
    fn at(&self, t: f64) {
        self.clock.set(t);
        self.runner.wake();
    }
}

/// A server's wait as flows.db keeps it (meta `down:<need>`), read beside the runner.
fn kept(dir: &Path, need: &str) -> Option<Value> {
    let c = fusion_db::open_with_flags(
        dir.join("flows.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    c.query_row(
        "SELECT value FROM meta WHERE key = ?1",
        [format!("down:{need}")],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|s| serde_json::from_str(&s).ok())
}

fn resources(res: &FakeResources, ids: std::ops::RangeInclusive<i64>) {
    for i in ids {
        res.add(view(i, "document", Some(&format!("d{i}"))));
    }
}

fn blocked_on(items: &[ItemInfo], need: &str) -> usize {
    items
        .iter()
        .filter(|i| {
            i.state == "blocked" && i.failure == Some(FailureClass::Blocked { needs: need.into() })
        })
        .count()
}

/// Nothing changes for a moment (the clock is the runner's; this waits in real time).
async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_try_at_a_time_after_a_doubling_wait() {
    let d = dir("down-cadence");
    let clock = ManualClock::new(1000.0);
    let srv = OnServer::new("srv.ask", "srv");
    let rig = start(
        &d,
        &[srv.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        |_| {},
    );
    resources(&rig.res, 1..=3);
    rig.put(one_node("f", "srv.ask", json!({})));
    let run = rig.run("f", 1..=3);
    until(5.0, "three items waiting for the server", || {
        rig.count(&run, "blocked") == 3
    })
    .await;
    // started together, each tried it once; none has a re-check of its own, and no try counted
    assert_eq!(srv.calls(), 3);
    let items = rig.items(&run);
    assert_eq!(blocked_on(&items, "srv:down"), 3);
    for it in &items {
        assert_eq!((it.attempt, it.next_at), (0, None), "{it:?}");
        assert_eq!(
            it.error.as_deref(),
            Some(
                "down: srv isn't answering. These items wait and go on by themselves once it answers."
            )
        );
    }
    assert_eq!(
        kept(&d, "srv:down"),
        Some(json!({"wait_s": 15.0, "next_at": 1015.0, "probe": null}))
    );
    let events = rig.host.events_of("flow.item").len();
    assert_eq!(events, 3, "each item's block is told once");

    // 15 s, then 30, 60, 120, 240, and 300 from then on: one item each time, the oldest first
    let mut t = 1000.0;
    for (k, wait) in [15.0, 30.0, 60.0, 120.0, 240.0, 300.0, 300.0]
        .into_iter()
        .enumerate()
    {
        t += wait;
        rig.at(t - 0.5);
        settle().await;
        assert_eq!(srv.calls(), 3 + k, "no try before {t}");
        rig.at(t);
        until(5.0, "the next try", || {
            srv.calls() == 4 + k && rig.count(&run, "blocked") == 3
        })
        .await;
        let next = (wait * 2.0_f64).min(300.0);
        until(5.0, "the next wait kept", || {
            kept(&d, "srv:down")
                == Some(json!({"wait_s": next, "next_at": t + next, "probe": null}))
        })
        .await;
        // the items take turns: the one that waited longest goes first
        let tried = srv.seen().last().map(|s| s.0);
        assert_eq!(tried, Some(1 + (k as i64 % 3)), "try {k}");
    }
    for it in rig.items(&run) {
        assert_eq!(
            it.attempt, 0,
            "a try that found it down isn't counted: {it:?}"
        );
    }
    assert_eq!(
        rig.host.events_of("flow.item").len(),
        events,
        "a try that finds it still down tells nothing new"
    );
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_probe_per_server_and_the_rest_wait_without_trying() {
    let d = dir("down-one-each");
    let clock = ManualClock::new(5000.0);
    let a = OnServer::new("a.ask", "a");
    let b = OnServer::new("b.ask", "b");
    let rig = start(
        &d,
        &[a.clone() as Arc<dyn Step>, b.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        // one at a time: the first finds it down, the rest of its lane wait without trying it
        |c| c.lanes.remote_default = 1,
    );
    resources(&rig.res, 1..=4);
    rig.put(one_node("fa", "a.ask", json!({})));
    rig.put(one_node("fb", "b.ask", json!({})));
    let ra = rig.run("fa", 1..=4);
    let rb = rig.run("fb", 1..=4);
    until(5.0, "every item waiting", || {
        rig.count(&ra, "blocked") == 4 && rig.count(&rb, "blocked") == 4
    })
    .await;
    assert_eq!(
        (a.calls(), b.calls()),
        (1, 1),
        "only the first item of each tried"
    );
    for it in rig.items(&ra).iter().chain(rig.items(&rb).iter()) {
        assert_eq!(it.attempt, 0, "{it:?}");
    }

    // each server's probe is out (and takes long): no second one, however long it takes
    a.hold.store(true, Ordering::SeqCst);
    b.hold.store(true, Ordering::SeqCst);
    rig.at(5015.0);
    until(5.0, "one probe each", || a.calls() == 2 && b.calls() == 2).await;
    for t in [5100.0, 6000.0, 9000.0] {
        rig.at(t);
        settle().await;
        assert_eq!((a.calls(), b.calls()), (2, 2), "one probe each at {t}");
    }
    assert_eq!(
        (rig.count(&ra, "running"), rig.count(&ra, "blocked")),
        (1, 3)
    );
    // a's answers; b's still doesn't
    a.set_up(true);
    a.hold.store(false, Ordering::SeqCst);
    until(5.0, "a's run to end", || rig.state(&ra) == "done").await;
    assert_eq!(a.calls(), 5, "the probe, then the other three at once");
    assert_eq!(rig.count(&rb, "running"), 1);
    b.hold.store(false, Ordering::SeqCst);
    until(5.0, "b's probe to find it down", || {
        rig.count(&rb, "blocked") == 4
    })
    .await;
    assert_eq!(
        kept(&d, "b:down"),
        Some(json!({"wait_s": 30.0, "next_at": 9030.0, "probe": null}))
    );
    assert_eq!(kept(&d, "a:down"), None, "a answers: nothing kept for it");
    for it in rig.items(&ra) {
        assert_eq!((it.state.as_str(), it.attempt), ("done", 1), "{it:?}");
    }
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_through_lets_the_rest_go_but_paused_runs_wait() {
    let d = dir("down-release");
    let clock = ManualClock::new(2000.0);
    let srv = OnServer::new("srv.ask", "srv");
    let missing = StepError::blocked("ffmpeg", "ffmpeg is missing");
    let tool = Fake::new(
        Fake::spec("tool", Class::Cpu),
        Behave::Fail(vec![missing.clone(); 9]),
    );
    let rig = start(
        &d,
        &[srv.clone() as Arc<dyn Step>, tool.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        |c| c.lanes.remote_default = 8,
    );
    resources(&rig.res, 1..=8);
    rig.put(one_node("f", "srv.ask", json!({})));
    rig.put(one_node("t", "tool", json!({})));
    let run = rig.run("f", 1..=5);
    let paused = rig.run("f", 6..=8);
    let tool_run = rig.run("t", 1..=1);
    until(5.0, "everything waiting", || {
        rig.count(&run, "blocked") == 5 && rig.count(&paused, "blocked") == 3
    })
    .await;
    until(5.0, "the tool waiting for ffmpeg", || {
        rig.count(&tool_run, "blocked") == 1
    })
    .await;
    rig.runner.pause(&paused).unwrap();
    // (the second run may have come in after the first found it down: its items then waited without trying)
    let initial = srv.calls();

    // two tries that find it down
    rig.at(2015.0);
    until(5.0, "a try", || srv.calls() == initial + 1).await;
    until(5.0, "its wait doubled", || {
        kept(&d, "srv:down").is_some_and(|k| k["wait_s"] == json!(30.0))
    })
    .await;
    rig.at(2045.0);
    until(5.0, "a second try", || srv.calls() == initial + 2).await;
    until(5.0, "its wait doubled again", || {
        kept(&d, "srv:down").is_some_and(|k| k["wait_s"] == json!(60.0))
    })
    .await;
    // the paused run's items were never tried
    let tried: Vec<i64> = srv.seen()[initial..].iter().map(|s| s.0).collect();
    assert!(tried.iter().all(|r| *r <= 5), "{tried:?}");

    // it answers: the next try gets through and the rest of the running run go at once, no clock moved past it
    srv.set_up(true);
    rig.at(2105.0);
    until(5.0, "the run to end", || rig.state(&run) == "done").await;
    assert_eq!(srv.calls(), initial + 3 + 4);
    for it in rig.items(&run) {
        assert_eq!(
            (it.state.as_str(), it.attempt),
            ("done", 1),
            "tries that found it down aren't counted: {it:?}"
        );
    }
    // left alone: the paused run's items still wait; the tool's still waits for ffmpeg
    settle().await;
    assert_eq!(rig.count(&paused, "blocked"), 3);
    assert_eq!(rig.count(&tool_run, "blocked"), 1);
    assert_eq!(kept(&d, "srv:down"), None);
    // going on again, it tries at once (the server may have come back meanwhile) and its items go
    rig.runner.resume(&paused).unwrap();
    until(5.0, "the paused run to end", || {
        rig.state(&paused) == "done"
    })
    .await;
    assert_eq!(srv.calls(), initial + 7 + 3);
    assert_eq!(rig.count(&tool_run, "blocked"), 1);
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_capability_event_still_lets_them_go_at_once() {
    let d = dir("down-capability");
    let clock = ManualClock::new(3000.0);
    let srv = OnServer::new("srv.ask", "srv");
    let rig = start(
        &d,
        &[srv.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        |_| {},
    );
    resources(&rig.res, 1..=4);
    rig.put(one_node("f", "srv.ask", json!({})));
    let run = rig.run("f", 1..=4);
    until(5.0, "all waiting", || rig.count(&run, "blocked") == 4).await;
    assert!(kept(&d, "srv:down").is_some());
    srv.set_up(true);
    rig.runner.hook(HookEvent::Capability {
        needs: Some("srv:down".into()),
    });
    until(5.0, "the run to end", || rig.state(&run) == "done").await;
    assert_eq!(srv.calls(), 8);
    assert_eq!(kept(&d, "srv:down"), None, "nothing waits for it now");
    rig.runner.stop(Duration::from_secs(1)).await;
}

#[test]
fn the_wait_survives_a_restart() {
    let d = dir("down-restart");
    let clock = ManualClock::new(4000.0);
    let srv = OnServer::new("srv.ask", "srv");
    let res = FakeResources::new();
    resources(&res, 1..=3);
    let store = FakeStore::new();
    let steps = [srv.clone() as Arc<dyn Step>];
    // a process: its own runtime and runner
    let life = || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let handle = rt.handle().clone();
        let rig = start(&d, &steps, &clock, res.clone(), store.clone(), |c| {
            c.handle = Some(handle)
        });
        rig.put(one_node("f", "srv.ask", json!({})));
        (rt, rig)
    };
    let wait = |what: &str, f: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < end, "waited 5 s for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    // two tries that find it down: 60 s to the next, kept
    let (rt, rig) = life();
    let run = rig.run("f", 1..=3);
    wait("all waiting", &|| rig.count(&run, "blocked") == 3);
    rig.at(4015.0);
    wait("a try", &|| srv.calls() == 4);
    wait("its wait", &|| {
        kept(&d, "srv:down").is_some_and(|k| k["next_at"] == json!(4045.0))
    });
    rig.at(4045.0);
    wait("a second try", &|| srv.calls() == 5);
    wait("its wait", &|| {
        kept(&d, "srv:down") == Some(json!({"wait_s": 60.0, "next_at": 4105.0, "probe": null}))
    });
    rt.block_on(rig.runner.stop(Duration::from_secs(1)));
    drop(rig);
    drop(rt);

    // after a clean restart: the same wait (no try 15 s after it starts), then the next try at 4105
    let (rt, rig) = life();
    rig.at(4060.0);
    std::thread::sleep(Duration::from_millis(200));
    rig.at(4104.0);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(srv.calls(), 5, "the kept wait holds");
    rig.at(4105.0);
    wait("the try after the restart", &|| srv.calls() == 6);
    wait("its wait", &|| {
        kept(&d, "srv:down").is_some_and(|k| k["wait_s"] == json!(120.0))
    });

    // a try out when the app dies: taken back as ready, it's still the one trying, and it gets through
    srv.hold.store(true, Ordering::SeqCst);
    rig.at(4225.0);
    wait("a try out", &|| srv.calls() == 7);
    let probe = kept(&d, "srv:down").and_then(|k| k["probe"].as_i64());
    assert!(probe.is_some());
    // as if the app died: nothing written after this, the try left as it was
    drop(rig);
    rt.shutdown_background();
    srv.set_up(true);
    srv.hold.store(false, Ordering::SeqCst);
    let (rt, rig) = life();
    rig.runner.wake();
    wait("the run to end", &|| rig.state(&run) == "done");
    // the probe ran again (7 before, then it and the other two): no other one was sent
    assert_eq!(srv.calls(), 10);
    let items = rig.items(&run);
    let by_id = |id: i64| {
        items
            .iter()
            .find(|i| i.id == id)
            .cloned()
            .unwrap_or_default()
    };
    let p = by_id(probe.unwrap_or(0));
    assert_eq!((p.state.as_str(), p.crashes), ("done", 1), "{p:?}");
    for it in items.iter().filter(|i| Some(i.id) != probe) {
        assert_eq!((it.state.as_str(), it.attempt), ("done", 1), "{it:?}");
    }
    assert_eq!(kept(&d, "srv:down"), None);
    rt.block_on(rig.runner.stop(Duration::from_secs(1)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_thousand_waiting_go_in_one_go() {
    const N: i64 = 10_000;
    let d = dir("down-many");
    let clock = ManualClock::new(10_000.0);
    let srv = OnServer::new("srv.ask", "srv");
    let rig = start(
        &d,
        &[srv.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        |c| {
            c.lanes.remote_default = 64;
            c.feed_window = 20_000;
            c.feed_page = 2_000;
        },
    );
    rig.store.keep.store(false, Ordering::SeqCst);
    resources(&rig.res, 1..=N);
    rig.put(one_node("f", "srv.ask", json!({})));
    let t = Instant::now();
    let run = rig.run("f", 1..=N);
    until(60.0, "every item waiting", || {
        rig.count(&run, "blocked") == N
    })
    .await;
    let first = srv.calls();
    assert!(
        first <= 64,
        "only the first lane's worth tried it ({first}); the rest waited without trying"
    );
    eprintln!(
        "{N} items waiting for the server after {:.1} s",
        t.elapsed().as_secs_f64()
    );

    srv.set_up(true);
    let t = Instant::now();
    rig.at(10_015.0);
    until(5.0, "the probe through", || srv.calls() > first).await;
    until(60.0, "the run to end", || rig.state(&run) == "done").await;
    eprintln!(
        "{} items released and done in {:.1} s",
        N - 1,
        t.elapsed().as_secs_f64()
    );
    assert_eq!(srv.calls(), first + N as usize);
    let info = rig.runner.run_info(&run).unwrap();
    assert_eq!(info.counts, json!({"a": {"done": N}}));
    let items = rig.items(&run);
    assert!(
        items.iter().all(|i| i.attempt == 1),
        "every item: one try counted"
    );
    assert_eq!(kept(&d, "srv:down"), None);
    rig.runner.stop(Duration::from_secs(1)).await;
}

/// Items finished more than `keep_done_days` ago go, some time after the runner starts, their counts kept with the
/// run; newer ones, and those still waiting for something, stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_finished_items_are_cleaned_away_and_still_counted() {
    let d = dir("cleanup");
    let clock = ManualClock::new(1000.0);
    let (srv, off) = (
        OnServer::new("srv.ask", "srv"),
        OnServer::new("off.ask", "off"),
    );
    srv.set_up(true);
    let rig = start(
        &d,
        &[srv.clone() as Arc<dyn Step>, off.clone() as Arc<dyn Step>],
        &clock,
        FakeResources::new(),
        FakeStore::new(),
        |cfg| cfg.keep_done_days = 1.0,
    );
    resources(&rig.res, 1..=9);
    rig.put(one_node("f", "srv.ask", json!({})));
    rig.put(one_node("g", "off.ask", json!({})));
    let waits = rig.run("g", 1..=2);
    let old = rig.run("f", 1..=5);
    until(5.0, "the first five", || rig.count(&old, "done") == 5).await;
    until(5.0, "two waiting", || rig.count(&waits, "blocked") == 2).await;
    let day = 86400.0;
    rig.at(1000.0 + day);
    let new = rig.run("f", 6..=9);
    until(5.0, "the next four", || rig.count(&new, "done") == 4).await;
    rig.at(1000.0 + day + 7.0 * 3600.0);
    until(5.0, "the old ones to go", || rig.items(&old).is_empty()).await;
    assert_eq!(rig.count(&old, "done"), 5, "still counted");
    assert_eq!(rig.items(&new).len(), 4);
    assert_eq!(rig.items(&waits).len(), 2);
}
