//! Jobs that bill by the hour (ADR-112): a reply's `meter` goes to the app's cost layer. A quote that
//! needs the owner's OK holds the item; while running, a stop from the cost layer reaches the job in
//! its next checkpoint as `fusion_stop`, and the job's final reply ends it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fusion_flow::contract::{
    CostNote, CostVerdict, Exec, ExecFailure, ExecStep, Job, Reply, set_cost_hook,
};
use fusion_flow::{Catalog, Class, Port, PortType, Runner, Scope, StepSpec};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::{FakeHost, FakeResources, FakeStore, config, dir, until, view};

/// What the hook was shown: (running, finished, cost).
/// (kind, running, finished, cost)
type Note = (String, bool, bool, Option<f64>);

static NOTES: Mutex<Vec<Note>> = Mutex::new(Vec::new());

/// Only the test steps' kinds: other tests' replies carry `cost` too and go on as before.
fn hook(note: &CostNote<'_>) -> CostVerdict {
    if !note.kind.starts_with("plugin.meter.") {
        return CostVerdict::Go;
    }
    let running = note
        .meter
        .and_then(|m| m["running"].as_bool())
        .unwrap_or(false);
    NOTES
        .lock()
        .unwrap()
        .push((note.kind.to_string(), running, note.finished, note.cost));
    if note.kind == "plugin.meter.ask" && !running && !note.finished {
        return CostVerdict::Wait {
            needs: "grant".into(),
            why: "waiting for your OK".into(),
        };
    }
    let polls = NOTES
        .lock()
        .unwrap()
        .iter()
        .filter(|n| n.0 == note.kind && n.1)
        .count();
    if running && polls >= 2 {
        return CostVerdict::Stop("the OK's $5.00 is used up".into());
    }
    CostVerdict::Go
}

type Seen = Arc<Mutex<Vec<Option<Value>>>>;

/// Quotes, then runs, polling with a meter until told to stop.
struct Job1(Seen);

#[async_trait::async_trait]
impl Exec for Job1 {
    async fn call(
        &self,
        job: &Job,
        _cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        self.0.lock().unwrap().push(job.checkpoint.clone());
        let c = job.checkpoint.clone().unwrap_or(Value::Null);
        let meter = |running: bool| {
            json!({"key": "j-1", "service": "aws:sagemaker:ml.g5.xlarge", "usd_per_hour": 1.41,
                   "hours": 1, "running": running})
        };
        let reply = if let Some(why) = c["fusion_stop"].as_str() {
            json!({"outputs": {"done": why}, "cost": 0.7})
        } else if c.is_null() {
            json!({"pending": true, "checkpoint": {"started": true}, "meter": meter(true), "retry_after_s": 1})
        } else {
            json!({"pending": true, "checkpoint": c, "meter": meter(true), "retry_after_s": 1})
        };
        serde_json::from_value(reply).map_err(|e| ExecFailure::BadReply(e.to_string()))
    }
}

/// Only ever quotes.
struct Quote;

#[async_trait::async_trait]
impl Exec for Quote {
    async fn call(
        &self,
        _job: &Job,
        _cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        serde_json::from_value(
            json!({"pending": true, "meter": {"key": "q", "service": "aws:batch:job",
            "usd_per_hour": 3.0, "hours": 2, "running": false}, "retry_after_s": 1}),
        )
        .map_err(|e| ExecFailure::BadReply(e.to_string()))
    }
}

async fn run_one<E: Exec + 'static>(
    name: &str,
    kind: &str,
    exec: E,
) -> (Arc<Runner>, fusion_flow::RunId) {
    set_cost_hook(hook);
    let spec = StepSpec::new(kind, 1, Class::Remote)
        .output(Port::new("done", PortType::Json))
        .memo(false);
    let mut cat = Catalog::new();
    cat.register(Arc::new(ExecStep::new(
        spec,
        exec,
        json!({}),
        PathBuf::from("."),
    )))
    .unwrap();
    let d = dir(name);
    let res = FakeResources::new();
    let store = FakeStore::new();
    let runner = Runner::start(config(&d, &res, &store), cat, FakeHost::new()).unwrap();
    res.add(view(1, "image", Some("i1")));
    let flow = json!({"format": 1, "id": "f", "triggers": ["manual"],
                      "nodes": [{"id": "job", "step": kind}]});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run = runner
        .start_run("f", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    (runner, run)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_metered_job_is_told_to_stop_and_its_bill_is_kept() {
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let (runner, run) = run_one("meter-stop", "plugin.meter.run", Job1(seen.clone())).await;
    until(15.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let info = runner.run_info(&run).unwrap();
    assert_eq!(info.counts["job"]["done"], json!(1), "{:?}", info.counts);
    assert_eq!(info.spent, 0.7);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(
        seen[2],
        Some(json!({"started": true, "fusion_stop": "the OK's $5.00 is used up"}))
    );
    let notes: Vec<_> = NOTES
        .lock()
        .unwrap()
        .iter()
        .filter(|n| n.0 == "plugin.meter.run")
        .cloned()
        .collect();
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[2].2 && notes[2].3 == Some(0.7), "{notes:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_quote_waiting_for_the_owner_holds_the_item() {
    let (runner, run) = run_one("meter-wait", "plugin.meter.ask", Quote).await;
    until(15.0, "the item to wait", || {
        let info = runner.run_info(&run).unwrap();
        info.counts["job"]["blocked"].as_u64() == Some(1)
    })
    .await;
    let items = runner.items(&run, &Default::default(), None, 10).unwrap();
    let error = items[0].error.clone().unwrap_or_default();
    assert!(error.contains("waiting for your OK"), "{error}");
}
