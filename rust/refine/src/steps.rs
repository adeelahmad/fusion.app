//! The nodes (ADR-056), both optional and off every default flow but `dataset-refine`:
//!
//! - **`data.python`**: a Python script over the examples coming through (the Python node's sandbox, P6b: no
//!   network, capped; code runs once approved by its hash). `run(job)` gets `job['inputs']['input']['rows']` and
//!   returns the rows (a list, or `{"rows": [...]}`); a row's `row` names the example it came from, `state:
//!   "dropped"` leaves it out.
//! - **`data.openrefine`**: OpenRefine operations replayed over the examples (OpenRefine's Undo/Redo › Extract, or
//!   those that made a version of the dataset): what the owner did by hand once runs on every new batch. Needs an
//!   OpenRefine running (Fusion's VM or the owner's); items wait for it (`openrefine`).
//!
//! Both mask a changed field again before it goes on, as a refine brought back does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_datasets::rows::{Example, examples_of, examples_value};
use fusion_datasets::store::{self, DROPPED, KEPT};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use fusion_plugins::python::{Approvals, PythonExec, code_of, needs, sha256_hex};
use serde_json::{Value, json};

use crate::table::{self, Edited, MaskFn, Member};

/// What a `data.openrefine` item waits for while OpenRefine isn't there.
pub const NEED: &str = "openrefine";

/// The nodes, for the app's catalogue.
pub fn steps(home: &Path) -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(PythonFix::new(home)),
        Arc::new(OpenRefine::new(home)),
    ]
}

/// The examples as table members (their digests the row ids; their state `kept`).
pub fn members(examples: &[Example]) -> Vec<Member> {
    examples
        .iter()
        .map(|e| Member {
            digest: e.digest.clone(),
            kind: e.row.kind.clone(),
            split: e.split.clone().unwrap_or_else(|| "train".into()),
            state: KEPT.into(),
            input: e.row.input.clone(),
            output: e.row.output.clone(),
            data: e.row.data.as_object().cloned().unwrap_or_default(),
            pii: e.row.pii.clone(),
        })
        .collect()
}

/// The examples a refine gives back: each line made into a row (changed fields masked again), keeping where its
/// example came from; lines dropped come out on `dropped`. A line that names no example takes the first one's place.
pub fn refined(
    examples: &[Example],
    back: &[Edited],
    mask: &MaskFn<'_>,
    step: &str,
) -> (Vec<Example>, Vec<Value>) {
    let ms = members(examples);
    let by: HashMap<&str, (&Example, &Member)> = examples
        .iter()
        .zip(ms.iter())
        .map(|(e, m)| (e.digest.as_str(), (e, m)))
        .collect();
    let mut out: Vec<Example> = Vec::new();
    let mut dropped = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for e in back {
        let found = e.from.as_deref().and_then(|d| by.get(d)).copied();
        if e.state == DROPPED {
            dropped.push(json!({"digest": e.from, "why": format!("dropped by {step}")}));
            continue;
        }
        let (row, _) = table::rebuild(e, found.map(|(_, m)| m), mask);
        let base = found.map(|(x, _)| x).or_else(|| examples.first());
        let Some(base) = base else { continue };
        let mut x = base.clone();
        x.row = row;
        x.refresh();
        x.split = Some(e.split.clone())
            .filter(|s| !s.is_empty())
            .or(base.split.clone());
        x.trace.step(step);
        if seen.insert(x.digest.clone()) {
            out.push(x);
        }
    }
    for x in examples {
        if !back
            .iter()
            .any(|e| e.from.as_deref() == Some(x.digest.as_str()))
        {
            dropped.push(json!({"digest": x.digest, "why": format!("left out by {step}")}));
        }
    }
    (out, dropped)
}

fn masker_of(
    ctx: &StepCtx<'_>,
    examples: &[Example],
) -> Result<fusion_datasets::mask::Masker, StepError> {
    let app = fusion_steps::app_of(ctx.env).ok_or_else(|| {
        StepError::blocked("app", "this step runs inside the app").with_kind("no app")
    })?;
    let given = ctx
        .params
        .get("dataset")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let slug = if given.is_empty() {
        examples
            .iter()
            .find_map(|e| e.dataset.clone())
            .unwrap_or_default()
    } else {
        given
    };
    if !store::slug_ok(&slug) {
        return Err(StepError::permanent(
            "no dataset named: set the step's dataset, or put data.mask (which names it) before it",
        )
        .with_kind("no dataset"));
    }
    crate::api::masker(&app.api, &slug).map_err(|e| {
        StepError::blocked(
            "dataset-key",
            format!("the dataset's masking: {}", e.message),
        )
        .with_kind("dataset key")
    })
}

fn outputs(kept: Vec<Example>, dropped: Vec<Value>) -> StepOutputs {
    let mut out = StepOutputs::default().value("dropped", json!(dropped));
    if !kept.is_empty() {
        out.values.insert("examples".into(), examples_value(&kept));
    }
    out
}

fn dataset_param() -> Value {
    json!({"type": "string", "default": "", "title": "Dataset",
           "description": "Whose masking edits get (empty: the one the examples name)."})
}

// ------------------------------------------------------------------------------------------------ data.python

/// `data.python`.
pub struct PythonFix {
    spec: StepSpec,
    home: PathBuf,
    approvals: Approvals,
}

impl PythonFix {
    pub fn new(home: &Path) -> PythonFix {
        PythonFix {
            spec: StepSpec::new("data.python", 1, Class::Cpu)
                .title("Fix with Python")
                .doc(
                    "A Python script over the examples, in Fusion's sandbox (no network, capped): define run(job); \
                     job['inputs']['input']['rows'] holds the rows ({row, kind, split, state, input, output, data}); \
                     return the rows (a list, or {'rows': [...]}). Keep `row` so a row stays tied to where it came \
                     from; set state 'dropped' (or leave a row out) to drop it. Edited text is masked again. New \
                     code runs once you approve it.",
                )
                .group("datasets/refine")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("examples", PortType::Examples).doc("the script's rows"))
                .output(Port::new("dropped", PortType::Json).doc("[{digest, why}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "code": {"type": "string", "default": "", "title": "Code", "format": "python",
                                 "description": "def run(job):\n    rows = job['inputs']['input']['rows']\n    ...\n    return rows"},
                        "file": {"type": "string", "default": "", "title": "File",
                                 "description": "A .py file to run instead of Code."},
                        "dataset": dataset_param(),
                        "timeout_s": {"type": "number", "exclusiveMinimum": 0, "maximum": 86400, "default": 120, "title": "Time cap (s)"},
                        "memory_mb": {"type": "integer", "minimum": 16, "maximum": 16384, "default": 512, "title": "Memory cap (MiB)"},
                        "cpu": {"type": "number", "exclusiveMinimum": 0, "maximum": 100000, "default": 400, "title": "CPU cap (billions of instructions)"}
                    }
                })),
            home: home.to_path_buf(),
            approvals: Approvals::in_home(home),
        }
    }
}

#[async_trait::async_trait]
impl Step for PythonFix {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn memory_mb(&self, params: &Value) -> Option<u64> {
        let cap = params
            .get("memory_mb")
            .and_then(Value::as_f64)
            .unwrap_or(512.0)
            .clamp(16.0, 16384.0) as u64;
        Some(cap + 64)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let examples = examples_of(inputs.get("examples").unwrap_or(&Value::Null))
            .map_err(|e| StepError::permanent(e).with_kind("input"))?;
        if examples.is_empty() {
            return Ok(outputs(Vec::new(), Vec::new()));
        }
        let code = code_of(ctx.params).map_err(|e| StepError::permanent(e).with_kind("code"))?;
        let hash = sha256_hex(code.as_bytes());
        if !self.approvals.is_approved(&hash) {
            let at = format!("{}/{}", ctx.run.0, ctx.node);
            if let Err(e) = self.approvals.ask(&hash, &code, &at) {
                log::warn!("data.python: {e}");
            }
            return Err(StepError::blocked(
                needs(&hash),
                format!(
                    "this Python code hasn't been approved to run yet: approve it under Settings › Plugins › Python, \
                     or run `fusion python approve {}`",
                    &hash[..12]
                ),
            )
            .with_kind("approval"));
        }
        let mask = masker_of(&ctx, &examples)?;
        let ms = members(&examples);
        let input = crate::work::script_input("", 0, &ms);
        let exec = PythonExec::new(&self.home);
        if !exec.runtime.is_there() {
            if !self.approvals.download_allowed() {
                return Err(StepError::blocked(
                    format!("python-{}", fusion_plugins::python::VERSION),
                    "the Python runtime isn't downloaded, and downloading it is off: run `fusion python fetch`",
                ));
            }
            let rt = exec.runtime.clone();
            tokio::task::spawn_blocking(move || rt.fetch())
                .await
                .map_err(|e| StepError::transient(e.to_string()))?
                .map_err(|e| StepError::transient(format!("the Python runtime: {e}")))?;
        }
        let work = ctx.work_dir.join("data-python");
        let mut params = ctx.params.clone();
        if let Value::Object(o) = &mut params {
            o.entry("timeout_s").or_insert(json!(120));
            o.entry("cpu").or_insert(json!(400));
        }
        let mut job_inputs = Inputs::new();
        job_inputs.insert("input".into(), input);
        let job = fusion_flow::contract::Job {
            node: ctx.node.to_string(),
            kind: "data.python".into(),
            run: ctx.run.0.clone(),
            item: 0,
            attempt: 1,
            resource: Default::default(),
            inputs: job_inputs,
            params,
            settings: json!({}),
            dir: String::new(),
            work: work.to_string_lossy().into_owned(),
            shard: String::new(),
            checkpoint: None,
            server: None,
            role: Some(Role::Dataset),
            idempotency_key: None,
        };
        let ran = exec.run_code(&code, &job, &ctx.cancel, &|_| {}).await;
        let _ = std::fs::remove_dir_all(&work);
        let reply =
            ran.map_err(|e| StepError::permanent(crate::work::explain(e)).with_kind("script"))?;
        let out = reply.outputs.get("out").cloned().unwrap_or(Value::Null);
        let rows = crate::work::script_rows(&out)
            .map_err(|e| StepError::permanent(e).with_kind("script"))?;
        let originals: HashMap<String, Member> =
            ms.into_iter().map(|m| (m.digest.clone(), m)).collect();
        let back = table::from_json(&rows, &originals)
            .map_err(|e| StepError::permanent(e).with_kind("script"))?;
        let (kept, dropped) = refined(
            &examples,
            &back,
            &|f, t| mask.mask(f, t),
            &format!("{}@{}", self.spec.kind, self.spec.version),
        );
        Ok(outputs(kept, dropped))
    }
}

// ------------------------------------------------------------------------------------------------ data.openrefine

/// `data.openrefine`.
pub struct OpenRefine {
    spec: StepSpec,
    home: PathBuf,
}

impl OpenRefine {
    pub fn new(home: &Path) -> OpenRefine {
        OpenRefine {
            spec: StepSpec::new("data.openrefine", 1, Class::Cpu)
                .title("Replay OpenRefine")
                .doc(
                    "Replays OpenRefine operations over the examples: the ones in Operations (OpenRefine's \
                     Undo/Redo › Extract), or, when that's empty, those that made the dataset's newest version \
                     refined in OpenRefine. Needs OpenRefine running (Open in OpenRefine on a dataset's page starts it); items wait for it. Edited \
                     text is masked again; rows removed there come out on `dropped`.",
                )
                .group("datasets/refine")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("examples", PortType::Examples).doc("after the operations"))
                .output(Port::new("dropped", PortType::Json).doc("[{digest, why}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "operations": {"type": "string", "default": "", "title": "Operations", "format": "json",
                                       "description": "OpenRefine's operations (a JSON list). Empty: the dataset's own, from its newest version refined in OpenRefine."},
                        "dataset": dataset_param()
                    }
                })),
            home: home.to_path_buf(),
        }
    }
}

/// The operations a `data.openrefine` node replays: its own, or those of the dataset's newest version refined in
/// OpenRefine.
pub fn operations_for(
    st: Option<&fusion_catalogue::Store>,
    params: &Value,
    slug: &str,
) -> Result<Vec<Value>, String> {
    let own = match params.get("operations") {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let v: Value =
                serde_json::from_str(s).map_err(|e| format!("Operations isn't JSON: {e}"))?;
            crate::client::operations_in(&v)
        }
        Some(v @ Value::Array(_)) => crate::client::operations_in(v),
        _ => Vec::new(),
    };
    if !own.is_empty() {
        return Ok(own);
    }
    let Some(st) = st else {
        return Ok(Vec::new());
    };
    let Some(d) = store::find(st, slug).map_err(|e| e.message)? else {
        return Ok(Vec::new());
    };
    for v in store::versions(st, d.id).map_err(|e| e.message)? {
        let ops = crate::work::saved_operations(&v);
        if !ops.is_empty() {
            return Ok(ops);
        }
    }
    Ok(Vec::new())
}

#[async_trait::async_trait]
impl Step for OpenRefine {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> fusion_flow::step::Readiness {
        fusion_flow::step::Readiness::Ready
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let examples = examples_of(inputs.get("examples").unwrap_or(&Value::Null))
            .map_err(|e| StepError::permanent(e).with_kind("input"))?;
        if examples.is_empty() {
            return Ok(outputs(Vec::new(), Vec::new()));
        }
        let mask = masker_of(&ctx, &examples)?;
        let slug = examples
            .iter()
            .find_map(|e| e.dataset.clone())
            .unwrap_or_default();
        let slug = ctx
            .params
            .get("dataset")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map_or(slug, str::to_string);
        let app = fusion_steps::app_of(ctx.env);
        let st = app.and_then(|a| a.api.store().ok());
        let ops = operations_for(st.as_deref(), ctx.params, &slug)
            .map_err(|e| StepError::permanent(e).with_kind("operations"))?;
        if ops.is_empty() {
            return Err(StepError::permanent(format!(
                "no operations to replay: paste them in Operations, or refine a version of '{slug}' in OpenRefine first"
            ))
            .with_kind("operations"));
        }
        let Some(url) = crate::host::url(&self.home) else {
            return Err(StepError::blocked(
                NEED,
                "OpenRefine isn't set up: Open in OpenRefine on a dataset's page starts it",
            ));
        };
        let client = crate::client::Client::new(&url);
        let ms = members(&examples);
        let csv = table::to_csv(&ms).map_err(StepError::permanent)?;
        let name = format!("Fusion: {} (flow {})", slug, ctx.run.0);
        let back = tokio::task::spawn_blocking(move || -> Result<String, (bool, String)> {
            if !client.alive() {
                return Err((
                    true,
                    "OpenRefine isn't running: Open in OpenRefine on a dataset's page starts it"
                        .into(),
                ));
            }
            let project = client.create(&name, &csv).map_err(|e| (false, e))?;
            let r = client
                .apply(project, &ops)
                .and_then(|()| client.export_csv(project));
            let _ = client.delete(project);
            r.map_err(|e| (false, e))
        })
        .await
        .map_err(|e| StepError::transient(e.to_string()))?;
        let csv = match back {
            Ok(c) => c,
            Err((true, m)) => return Err(StepError::blocked(NEED, m)),
            Err((false, m)) => return Err(StepError::transient(m).with_kind("openrefine")),
        };
        let originals: HashMap<String, Member> =
            ms.into_iter().map(|m| (m.digest.clone(), m)).collect();
        let back = table::from_csv(&csv, &originals).map_err(StepError::permanent)?;
        let (kept, dropped) = refined(
            &examples,
            &back,
            &|f, t| mask.mask(f, t),
            &format!("{}@{}", self.spec.kind, self.spec.version),
        );
        Ok(outputs(kept, dropped))
    }
}
