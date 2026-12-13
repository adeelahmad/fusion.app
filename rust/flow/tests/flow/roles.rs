//! Node roles (unit RL): a plugin node of each role, from the starter template `fusion plugin new
//! --role` writes, runs end to end through the engine with no core change, and the core keeps what
//! its role keeps: facts, derived files, found resources (routed on), text, made things with their
//! provenance, an output's idempotency key; a node that writes what its role doesn't fails for good.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fusion_flow::contract::{Exec, ExecFailure, ExecStep, Job, Reply};
use fusion_flow::manifest::{PluginManifest, from_template_yaml, template, template_manifest};
use fusion_flow::step::idempotency_key;
use fusion_flow::{
    Catalog, Committed, FailureClass, Readiness, Role, RunId, Runner, Scope, Step, StepOutputs,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::{FakeHost, FakeResources, FakeStore, config, dir, until, view};

/// A plugin program: answers with `reply`, after writing the files it names into its work folder.
struct Program {
    reply: Value,
    jobs: Mutex<Vec<Job>>,
}

#[async_trait::async_trait]
impl Exec for Program {
    async fn call(
        &self,
        job: &Job,
        _cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        self.jobs.lock().unwrap().push(job.clone());
        let work = PathBuf::from(&job.work);
        for f in self.reply["files"].as_array().into_iter().flatten() {
            std::fs::create_dir_all(&work).map_err(|e| ExecFailure::Io(e.to_string()))?;
            let p = f["path"].as_str().unwrap_or("x");
            std::fs::write(work.join(p), b"made").map_err(|e| ExecFailure::Io(e.to_string()))?;
        }
        serde_json::from_value(self.reply.clone()).map_err(|e| ExecFailure::BadReply(e.to_string()))
    }

    fn ready(&self) -> Readiness {
        Readiness::Ready
    }
}

struct Plugin {
    kind: String,
    program: Arc<Program>,
}

/// The starter plugin of a role, read back from its plugin.yml, as an engine step whose program gives
/// `reply` (the template's example when None). Inputs that aren't resources are made optional so a
/// one-node flow takes it.
fn plugin(role: Role, reply: Option<Value>) -> (Plugin, Arc<dyn Step>) {
    let files = template("hello", role);
    let yml = files.iter().find(|(n, _)| n == "plugin.yml").unwrap();
    let manifest: PluginManifest =
        serde_json::from_value(from_template_yaml(&yml.1).unwrap()).unwrap();
    let mut spec = manifest.specs().unwrap().remove(0);
    for p in &mut spec.inputs {
        p.optional = true;
    }
    let (_, example) = template_manifest("hello", role);
    let program = Arc::new(Program {
        reply: reply.unwrap_or(example),
        jobs: Mutex::new(Vec::new()),
    });
    let kind = spec.kind.clone();
    let step = ExecStep::new(
        spec,
        ProgramRef(program.clone()),
        json!({}),
        PathBuf::from("."),
    );
    (Plugin { kind, program }, Arc::new(step))
}

struct ProgramRef(Arc<Program>);

#[async_trait::async_trait]
impl Exec for ProgramRef {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        self.0.call(job, cancel, progress).await
    }
}

fn outputs_of(store: &FakeStore, node: &str) -> Vec<StepOutputs> {
    store
        .commits
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.node == node)
        .filter_map(|c| match &c.what {
            Committed::Ran { outputs, .. } => Some((**outputs).clone()),
            Committed::Cached => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_node_of_each_role_runs_end_to_end() {
    let mut plugins = Vec::new();
    let mut cat = Catalog::new();
    for role in Role::ALL {
        let (p, step) = plugin(role, None);
        cat.register(step).unwrap();
        plugins.push((role, p));
    }
    // a query node that writes facts: refused by the core
    let (bad, step) = plugin(Role::Query, Some(json!({"outputs": {}, "facts": {"x": 1}})));
    let bad_kind = format!("{}2", bad.kind);
    let mut spec = step.spec().clone();
    spec.kind = bad_kind.clone();
    cat.register(Arc::new(ExecStep::new(
        spec,
        ProgramRef(bad.program.clone()),
        json!({}),
        PathBuf::from("."),
    )))
    .unwrap();

    let d = dir("roles");
    let res = FakeResources::new();
    let store = FakeStore::new();
    *store.children_to.lock().unwrap() = Some(res.clone());
    let host = FakeHost::new();
    let runner = Runner::start(config(&d, &res, &store), cat, host).unwrap();
    res.add(view(1, "audio", Some("a1")));

    let mut nodes: Vec<Value> = plugins
        .iter()
        .map(|(role, p)| json!({"id": role.as_str(), "step": p.kind, "params": {"n": 1}}))
        .collect();
    nodes.push(json!({"id": "bad", "step": bad_kind}));
    // the source's found resources (webpages) are routed on, to the meta node only
    for n in &mut nodes {
        if n["id"] == "meta" {
            n["when"] = json!({"op": "kind", "any": ["audio", "webpage"]});
        } else {
            n["when"] = json!({"op": "kind", "any": ["audio"]});
        }
    }
    let flow = json!({"format": 1, "id": "roles", "triggers": ["manual"], "nodes": nodes});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run: RunId = runner
        .start_run("roles", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    until(10.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let counts = runner.run_info(&run).unwrap().counts;

    // every role's node is done; the source's find went on to the meta node; the bad one failed
    for role in Role::ALL {
        assert!(
            counts[role.as_str()]["done"].as_i64().unwrap_or(0) >= 1,
            "{role}: {counts}"
        );
    }
    assert_eq!(counts["meta"]["done"], json!(2), "{counts}");
    assert_eq!(counts["bad"]["failed"], json!(1), "{counts}");
    let failed = runner
        .items(
            &run,
            &fusion_flow::ItemFilter {
                node: Some("bad".into()),
                ..Default::default()
            },
            None,
            10,
        )
        .unwrap();
    let error = failed[0].error.clone().unwrap_or_default();
    assert!(error.contains("a query node gave back facts"), "{error}");
    assert_eq!(failed[0].failure, Some(FailureClass::Permanent));

    // what the core kept, by role
    let source = &outputs_of(&store, "source")[0];
    assert_eq!(source.children[0].kind, "webpage");
    let meta = &outputs_of(&store, "meta")[0];
    assert_eq!(meta.facts[0].data["title"], "An example");
    let derive = &outputs_of(&store, "derive")[0];
    assert_eq!(derive.derivatives[0].kind, "thumb");
    assert!(derive.derivatives[0].file.is_some() && derive.made.is_empty());
    let extract = &outputs_of(&store, "extract")[0];
    assert_eq!(extract.texts[0].text, "Hello from the example.");
    assert_eq!(extract.facts[0].data["lang"], "en");
    let make = &outputs_of(&store, "make")[0];
    assert!(
        make.derivatives.is_empty(),
        "made files aren't derived files"
    );
    assert_eq!(make.made[0].executor, "plugin:hello/make");
    assert_eq!(make.made[0].params, Some(json!({"n": 1})));
    for role in ["dataset", "output", "control", "query"] {
        for o in outputs_of(&store, role) {
            assert!(o.values_only(), "{role} kept more than values");
        }
    }

    // every job says its role; only the output's carries the idempotency key
    for (role, p) in &plugins {
        let jobs = p.program.jobs.lock().unwrap();
        let job = &jobs[0];
        assert_eq!(job.role, Some(*role));
        if *role == Role::Output {
            assert_eq!(
                job.idempotency_key.as_deref(),
                Some(idempotency_key(&run, "output", job.item, "").as_str())
            );
        } else {
            assert_eq!(job.idempotency_key, None, "{role}");
        }
    }
    runner.stop(std::time::Duration::from_secs(1)).await;
}
