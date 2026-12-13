//! 100k items (plan §13, P3): a two-node flow over 100,000 resources, every item through flows.db, the
//! memo and the output store, in well under a minute in release mode.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_flow::{
    Catalog, Class, Commit, Committed, Feed, Host, MemoKey, OutputStore, Page, Port, PortType,
    Predicate, ResourceView, Resources, Runner, RunnerConfig, Scope, Step, StepCtx, StepError,
    StepOutputs, StepSpec, Values,
};
use serde_json::{Value, json};

const N: i64 = 100_000;

struct Many;

impl Resources for Many {
    fn views(&self, ids: &[i64]) -> Result<Vec<ResourceView>, String> {
        Ok(ids
            .iter()
            .map(|id| ResourceView {
                id: *id,
                kind: "image".into(),
                digest: Some(format!("{id:064x}")),
                ..ResourceView::default()
            })
            .collect())
    }

    fn page(
        &self,
        feed: &Feed,
        _takes: &Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> Result<Page, String> {
        assert!(matches!(feed, Feed::Scope { scope: Scope::All }));
        let after = cursor.and_then(Value::as_i64).unwrap_or(0);
        let last = (after + limit as i64).min(N);
        Ok(Page {
            ids: (after + 1..=last).collect(),
            cursor: Some(json!(last)),
            done: last >= N,
        })
    }

    fn head(&self, _feed: &Feed) -> Result<Option<Value>, String> {
        Ok(None)
    }
}

#[derive(Default)]
struct Store {
    memo: Mutex<HashMap<String, Values>>,
    commits: AtomicUsize,
}

impl OutputStore for Store {
    fn lookup(&self, key: &MemoKey) -> Result<Option<Values>, String> {
        Ok(self.memo.lock().unwrap().get(&key.0).cloned())
    }

    fn commit(&self, batch: &[Commit]) -> Result<Vec<Vec<i64>>, String> {
        let mut memo = self.memo.lock().unwrap();
        for c in batch {
            if let (Some(k), Committed::Ran { outputs, .. }) = (&c.memo, &c.what) {
                memo.insert(k.0.clone(), outputs.values.clone());
            }
        }
        self.commits.fetch_add(batch.len(), Ordering::SeqCst);
        Ok(vec![Vec::new(); batch.len()])
    }
}

struct Quiet;

impl Host for Quiet {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

struct Quick {
    spec: StepSpec,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Step for Quick {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Values) -> Result<StepOutputs, StepError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let from = inputs.get("in").cloned().unwrap_or(Value::Null);
        Ok(StepOutputs::default().value("out", json!({"resource": ctx.resource.id, "from": from})))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hundred_thousand_items() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("fusion-flow-tests")
        .join("scale");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let a = Arc::new(Quick {
        spec: StepSpec::new("scale.a", 1, Class::Cpu)
            .input(Port::new("resource", PortType::Resource))
            .output(Port::new("out", PortType::Json)),
        calls: AtomicUsize::new(0),
    });
    let b = Arc::new(Quick {
        spec: StepSpec::new("scale.b", 1, Class::Cpu)
            .input(Port::new("in", PortType::Json))
            .output(Port::new("out", PortType::Json)),
        calls: AtomicUsize::new(0),
    });
    let mut cat = Catalog::new();
    cat.register(a.clone() as Arc<dyn Step>).unwrap();
    cat.register(b.clone() as Arc<dyn Step>).unwrap();
    let store = Arc::new(Store::default());
    let mut cfg = RunnerConfig::new(
        dir.join("flows.db"),
        dir.join("work"),
        store.clone(),
        Arc::new(Many),
    );
    cfg.lanes.cpu = Some(64);
    let runner = Runner::start(cfg, cat, Arc::new(Quiet)).unwrap();
    runner
        .put_flow(
            serde_json::from_value(json!({
                "format": 1, "id": "scale", "triggers": ["manual"],
                "nodes": [{"id": "a", "step": "scale.a"}, {"id": "b", "step": "scale.b"}],
                "edges": [{"from": "a.out", "to": "b.in"}]
            }))
            .unwrap(),
        )
        .unwrap();

    let t = Instant::now();
    let run = runner
        .start_run("scale", Scope::All, Default::default())
        .unwrap();
    loop {
        let info = runner.run_info(&run).unwrap();
        if info.state == "done" {
            break;
        }
        assert!(
            t.elapsed() < Duration::from_secs(120),
            "still at {} after 120 s",
            info.counts
        );
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    let took = t.elapsed();
    let info = runner.run_info(&run).unwrap();
    eprintln!(
        "100k items: {} items through 2 nodes in {:.1} s ({:.0} items/s)",
        2 * N,
        took.as_secs_f64(),
        (2 * N) as f64 / took.as_secs_f64()
    );
    assert_eq!(info.counts, json!({"a": {"done": N}, "b": {"done": N}}));
    assert_eq!(a.calls.load(Ordering::SeqCst), N as usize);
    assert_eq!(b.calls.load(Ordering::SeqCst), N as usize);
    assert_eq!(store.commits.load(Ordering::SeqCst), 2 * N as usize);
    runner.stop(Duration::from_secs(1)).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(took < Duration::from_secs(60), "{took:?}");
}
