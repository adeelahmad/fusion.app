//! A long remote job (P6): a plugin node answers `pending` with a checkpoint and a wait; the engine
//! keeps the checkpoint, calls again after the wait with it, never counts those calls as failed tries,
//! and keeps the final reply. A node that stays pending past its longest wait fails for good.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fusion_flow::contract::{Exec, ExecFailure, ExecStep, Job, Reply};
use fusion_flow::{Catalog, Class, FailureClass, Port, PortType, Runner, Scope, StepSpec};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::{FakeHost, FakeResources, FakeStore, config, dir, until, view};

/// Each call's try and the checkpoint it was given.
type Seen = Arc<Mutex<Vec<(u32, Option<Value>)>>>;

/// Pending `polls` times (its checkpoint counting up), then done.
struct Poller {
    polls: u64,
    seen: Seen,
}

#[async_trait::async_trait]
impl Exec for Poller {
    async fn call(
        &self,
        job: &Job,
        _cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        self.seen
            .lock()
            .unwrap()
            .push((job.attempt, job.checkpoint.clone()));
        let n = job
            .checkpoint
            .as_ref()
            .and_then(|c| c["n"].as_u64())
            .unwrap_or(0);
        let reply = if n < self.polls {
            json!({"pending": true, "checkpoint": {"job_id": "j-1", "n": n + 1}, "retry_after_s": 1})
        } else {
            json!({"outputs": {"labels": ["cat"]}, "cost": 0.5})
        };
        serde_json::from_value(reply).map_err(|e| ExecFailure::BadReply(e.to_string()))
    }
}

fn spec() -> StepSpec {
    StepSpec::new("plugin.cloud.labels", 1, Class::Remote)
        .output(Port::new("labels", PortType::Json))
        .memo(false)
}

async fn run_one(name: &str, step: ExecStep<Poller>) -> (Arc<Runner>, fusion_flow::RunId) {
    let mut cat = Catalog::new();
    cat.register(Arc::new(step)).unwrap();
    let d = dir(name);
    let res = FakeResources::new();
    let store = FakeStore::new();
    let runner = Runner::start(config(&d, &res, &store), cat, FakeHost::new()).unwrap();
    res.add(view(1, "image", Some("i1")));
    let flow = json!({"format": 1, "id": "f", "triggers": ["manual"],
                      "nodes": [{"id": "labels", "step": "plugin.cloud.labels"}]});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run = runner
        .start_run("f", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    (runner, run)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_replies_are_polled_with_their_checkpoint_and_not_counted_as_failures() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let step = ExecStep::new(
        spec(),
        Poller {
            polls: 2,
            seen: seen.clone(),
        },
        json!({}),
        PathBuf::from("."),
    );
    let (runner, run) = run_one("pending", step).await;
    until(15.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let info = runner.run_info(&run).unwrap();
    assert_eq!(info.counts["labels"]["done"], json!(1), "{:?}", info.counts);
    assert_eq!(info.spent, 0.5);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "{seen:?}");
    // every call is the first try; the program's checkpoint comes back as it gave it
    assert!(seen.iter().all(|(attempt, _)| *attempt == 1), "{seen:?}");
    assert_eq!(seen[0].1, None);
    assert_eq!(seen[1].1, Some(json!({"job_id": "j-1", "n": 1})));
    assert_eq!(seen[2].1, Some(json!({"job_id": "j-1", "n": 2})));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_pending_past_its_longest_wait_fails() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let step = ExecStep::new(
        spec(),
        Poller {
            polls: 1_000,
            seen: seen.clone(),
        },
        json!({}),
        PathBuf::from("."),
    )
    .max_wait(0.5);
    let (runner, run) = run_one("pending-cap", step).await;
    until(15.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let items = runner.items(&run, &Default::default(), None, 10).unwrap();
    assert_eq!(items[0].failure, Some(FailureClass::Permanent));
    let error = items[0].error.clone().unwrap_or_default();
    assert!(error.contains("still not finished"), "{error}");
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pending_item_is_woken_before_its_wait() {
    // the poller asks to be called again in an hour; wake_item brings the call forward (a person answered)
    struct Slow(Seen);
    #[async_trait::async_trait]
    impl Exec for Slow {
        async fn call(
            &self,
            job: &Job,
            _cancel: &CancellationToken,
            _progress: &(dyn Fn(f64) + Send + Sync),
        ) -> Result<Reply, ExecFailure> {
            let mut seen = self.0.lock().unwrap();
            seen.push((job.attempt, job.checkpoint.clone()));
            let reply = if seen.len() == 1 {
                json!({"pending": true, "checkpoint": {"asked": 1}, "retry_after_s": 3600})
            } else {
                json!({"outputs": {"labels": ["yes"]}})
            };
            serde_json::from_value(reply).map_err(|e| ExecFailure::BadReply(e.to_string()))
        }
    }
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let mut cat = Catalog::new();
    cat.register(Arc::new(ExecStep::new(
        spec(),
        Slow(seen.clone()),
        json!({}),
        PathBuf::from("."),
    )))
    .unwrap();
    let d = dir("pending-wake");
    let res = FakeResources::new();
    let store = FakeStore::new();
    let runner = Runner::start(config(&d, &res, &store), cat, FakeHost::new()).unwrap();
    res.add(view(1, "image", Some("i1")));
    let flow = json!({"format": 1, "id": "f", "triggers": ["manual"],
                      "nodes": [{"id": "labels", "step": "plugin.cloud.labels"}]});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run = runner
        .start_run("f", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    until(10.0, "the item to wait", || {
        runner
            .items(&run, &Default::default(), None, 10)
            .unwrap()
            .first()
            .is_some_and(|i| i.state == "retry")
    })
    .await;
    let item = runner.items(&run, &Default::default(), None, 10).unwrap()[0].id;
    assert!(runner.wake_item(item).unwrap());
    until(10.0, "the run to end", || {
        runner.run_info(&run).unwrap().state == "done"
    })
    .await;
    assert_eq!(seen.lock().unwrap().len(), 2);
    // a finished item isn't waiting: nothing to wake; an unknown one is said so
    assert!(!runner.wake_item(item).unwrap());
    assert!(matches!(
        runner.wake_item(987_654),
        Err(fusion_flow::FlowError::NoSuchItem(987_654))
    ));
}
