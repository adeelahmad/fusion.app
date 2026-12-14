//! A run on a pool whose machine is taken back under it (a spot machine interrupted) is tried again on another;
//! a run that fails for its own reasons is not.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_sandbox::{
    DoneFuture, Exec, ExecFuture, Lease, LeaseFuture, LostFuture, Machine, Output, POOL_TRIES,
    Place, Plan, Pools, Remote, exec_for, set_pools, set_remote,
};
use serde_json::Value;

/// Node `n1`, `n2`, … in turn; the nodes listed in `lost` were taken back.
struct FakePools {
    next: AtomicU32,
    lost: Mutex<Vec<String>>,
}

impl Pools for FakePools {
    fn acquire<'a>(&'a self, _pool: &'a str, _what: &'a str) -> LeaseFuture<'a> {
        Box::pin(async move {
            let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Lease {
                node: format!("n{n}"),
                guard: Box::new(()),
            })
        })
    }
    fn machines(&self) -> Vec<Machine> {
        Vec::new()
    }
    fn lost<'a>(&'a self, node: &'a str) -> LostFuture<'a> {
        Box::pin(async move { self.lost.lock().is_ok_and(|l| l.iter().any(|n| n == node)) })
    }
}

/// Every node in `dies` fails the run (its link dropped); the others answer with their name.
struct FakeRemote {
    dies: Vec<String>,
    ran: Mutex<Vec<String>>,
}

struct OnNode {
    node: String,
    remote: Arc<FakeRemote>,
}

impl Exec for OnNode {
    fn run<'a>(&'a self, _plan: &'a Plan, _script: &'a str, _t: Duration) -> ExecFuture<'a> {
        Box::pin(async move {
            if let Ok(mut r) = self.remote.ran.lock() {
                r.push(self.node.clone());
            }
            if self.remote.dies.contains(&self.node) {
                Err(format!("the link to {} dropped", self.node))
            } else {
                Ok(Output {
                    code: 0,
                    stdout: self.node.clone(),
                    stderr: String::new(),
                })
            }
        })
    }
    fn stop<'a>(&'a self, _name: &'a str) -> DoneFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn about(&self) -> String {
        self.node.clone()
    }
    fn place(&self) -> Place {
        Place::Node(self.node.clone())
    }
}

struct RemoteHandle(Arc<FakeRemote>);

impl Remote for RemoteHandle {
    fn exec(&self, node: &str) -> Result<Arc<dyn Exec>, String> {
        Ok(Arc::new(OnNode {
            node: node.into(),
            remote: self.0.clone(),
        }))
    }
    fn machines(&self) -> Vec<Machine> {
        Vec::new()
    }
    fn manage(&self, _n: &str, _v: &str, _name: &str, _t: usize) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

fn setup(dies: &[&str], lost: &[&str]) -> Arc<FakeRemote> {
    let remote = Arc::new(FakeRemote {
        dies: dies.iter().map(|s| s.to_string()).collect(),
        ran: Mutex::new(Vec::new()),
    });
    set_remote(Some(Arc::new(RemoteHandle(remote.clone()))));
    set_pools(Some(Arc::new(FakePools {
        next: AtomicU32::new(0),
        lost: Mutex::new(lost.iter().map(|s| s.to_string()).collect()),
    })));
    remote
}

fn ran(r: &FakeRemote) -> Vec<String> {
    r.ran.lock().map(|v| v.clone()).unwrap_or_default()
}

// one test, so the process-wide pools and remote aren't shared between tests running at once
#[tokio::test]
async fn interrupted_runs_are_tried_again_and_failed_ones_are_not() {
    let exec = exec_for(&Place::Pool("gpu".into())).unwrap_or_else(|e| panic!("{e}"));
    let plan = Plan::new("job");

    // n1 taken back: the run goes again on n2
    let r = setup(&["n1"], &["n1"]);
    let out = exec.run(&plan, "true", Duration::from_secs(5)).await;
    assert_eq!(out.map(|o| o.stdout).ok().as_deref(), Some("n2"));
    assert_eq!(ran(&r), ["n1", "n2"]);

    // n1 failed but wasn't taken back: no second try
    let r = setup(&["n1"], &[]);
    let out = exec.run(&plan, "true", Duration::from_secs(5)).await;
    assert!(out.is_err());
    assert_eq!(ran(&r), ["n1"]);

    // taken back every time: it gives up after POOL_TRIES, saying why
    let all: Vec<String> = (1..=POOL_TRIES + 1).map(|n| format!("n{n}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let r = setup(&all, &all);
    let out = exec.run(&plan, "true", Duration::from_secs(5)).await;
    let e = out.err().unwrap_or_default();
    assert!(e.contains("taken back by its provider"), "{e}");
    assert_eq!(ran(&r).len(), POOL_TRIES as usize);
}
