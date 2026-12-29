//! The benchmark loop as nodes (group `datasets/evals`, ADR-083): `bench.simulate` (Prepare), `bench.judge` (Use:
//! calibrate the judge), `bench.improve` (Improve) and `bench.run` (Use: the agent against the references). Enrich is
//! the experts' part, on the Benchmarks page (or `POST /api/bench/{slug}/review`).
//!
//! Flows run per item, but a benchmark isn't an item's: each node does its work once per flow run (kept in the
//! benchmark's `flows/<run>-<node>.json`), and the run's other items read what it did.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use serde_json::{Value, json};

use super::Bench;
use crate::data::{app, int_param, schema, text_param};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Node::new(Kind::Simulate)),
        Arc::new(Node::new(Kind::Judge)),
        Arc::new(Node::new(Kind::Improve)),
        Arc::new(Node::new(Kind::Run)),
    ]
}

/// One node's work at a time: the items of a run wait for the first, then read what it did.
static BENCHING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Simulate,
    Judge,
    Improve,
    Run,
}

pub struct Node {
    kind: Kind,
    spec: StepSpec,
}

fn bench_param() -> Value {
    json!({"type": "string", "default": "", "title": "Benchmark",
           "description": "Which benchmark (its name in addresses; empty: the newest one, from the Benchmarks page)."})
}

impl Node {
    fn new(kind: Kind) -> Node {
        let (id, title, doc, own, with_model) = match kind {
            Kind::Simulate => (
                "bench.simulate",
                "Simulate conversations",
                "Prepare: a model plays customers talking to your agent. Goals come from the agent's own \
                 instructions and tools, so every capability gets exercised; Targeted probes the risky cases \
                 (jailbreaks, advice it shouldn't give, someone else's data, …). Tools answer from the benchmark's \
                 mock data, never anything real. The conversations go to the benchmark, waiting for review.",
                json!({"bench": bench_param(),
                       "kind": {"type": "string", "enum": ["simulated", "targeted"], "default": "simulated",
                                "title": "Kind", "description": "Customers from the agent's design, or risky cases."},
                       "count": {"type": "integer", "minimum": 1, "maximum": 200, "default": 5, "title": "Conversations"},
                       "max_turns": {"type": "integer", "minimum": 1, "maximum": 12, "default": 4,
                                     "title": "Customer messages", "description": "At most this many per conversation."},
                       "category": {"type": "string", "default": "", "title": "Risky category",
                                    "description": "Targeted only: one category's key (empty: all of them)."}}),
                false,
            ),
            Kind::Judge => (
                "bench.judge",
                "Judge replies by the guide",
                "Use: the benchmark's judge model labels replies by the annotation guide, and is compared with the \
                 experts' labels (agreement and Cohen's kappa per question). Trust its scores only where it agrees.",
                json!({"bench": bench_param(),
                       "all": {"type": "boolean", "default": false, "title": "Every item",
                               "description": "Also items no expert labelled yet (off: only those, for calibration)."},
                       "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 200, "title": "At most"}}),
                false,
            ),
            Kind::Improve => (
                "bench.improve",
                "Write weak replies again",
                "Improve: each reply experts didn't rate good is written again from their feedback, with the same \
                 tools, and goes back for review. Good ones are set aside as reference answers.",
                json!({"bench": bench_param(),
                       "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 50, "title": "At most"}}),
                false,
            ),
            Kind::Run => (
                "bench.run",
                "Run the agent on the benchmark",
                "Use: the agent (the model below; empty: the benchmark's agent model) answers every benchmark item, \
                 and the judge labels each reply by the guide and against the experts' reference. `good` is the share \
                 that passed every gate (give the node a score from it to compare runs on Workflows › Compare). Made \
                 once per agent, judge, guide and items.",
                json!({"bench": bench_param(),
                       "portion": {"type": "string", "enum": ["heldout", "dev", "all"], "default": "heldout",
                                   "title": "Portion", "description": "Report on held-out items; tune on dev."},
                       "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 200, "title": "At most"},
                       "label": {"type": "string", "default": "", "title": "Label",
                                 "description": "A name for this run (say, the prompt's version)."}}),
                true,
            ),
        };
        let mut spec = StepSpec::new(id, 1, Class::Remote)
            .title(title)
            .doc(doc)
            .group("datasets/evals")
            .role(Role::Dataset)
            .input(
                Port::new("after", PortType::Json)
                    .optional()
                    .doc("anything: connect a node before it to run after it"),
            )
            .output(Port::new("summary", PortType::Json).doc("what it did"))
            .params(schema(own, &[], with_model))
            .memo(false);
        if kind == Kind::Run {
            spec = spec.output(
                Port::new("good", PortType::Json)
                    .doc("the share of replies that passed every gate, 0 to 1"),
            );
        }
        Node { kind, spec }
    }

    fn job(&self, params: &Value) -> Value {
        match self.kind {
            Kind::Simulate => json!({
                "job": if text_param(params, "kind") == "targeted" { "targeted" } else { "simulate" },
                "count": int_param(params, "count", 5), "max_turns": int_param(params, "max_turns", 4),
                "category": text_param(params, "category")}),
            Kind::Judge => json!({"job": "judge", "all": params["all"].as_bool().unwrap_or(false),
                                  "max": int_param(params, "max", 200)}),
            Kind::Improve => json!({"job": "improve", "max": int_param(params, "max", 50)}),
            Kind::Run => {
                let mut model = serde_json::Map::new();
                for k in crate::llm::model_params().keys() {
                    if let Some(v) = params.get(k).filter(|v| !v.is_null() && *v != "") {
                        model.insert(k.clone(), v.clone());
                    }
                }
                json!({"job": "run", "portion": text_param(params, "portion"), "max": int_param(params, "max", 200),
                       "label": text_param(params, "label"), "model": model})
            }
        }
    }
}

/// The benchmark a node names, else the newest.
pub fn pick(home: &Path, slug: &str) -> Result<Bench, StepError> {
    if slug.is_empty() {
        return super::list(home).into_iter().next().ok_or_else(|| {
            StepError::permanent("there's no benchmark yet: make one on the Benchmarks page")
                .with_kind("no benchmark")
        });
    }
    super::load(home, slug).map_err(|e| StepError::permanent(e.message).with_kind("no benchmark"))
}

#[async_trait::async_trait]
impl Step for Node {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let home = fusion_reads::api::home(&app.api);
        let b = pick(&home, &text_param(ctx.params, "bench"))?;
        let marker = super::dir(&home, &b.slug).join("flows").join(format!(
            "{}-{}.json",
            ctx.run.as_str().replace(['/', '\\'], "_"),
            ctx.node.replace(['/', '\\'], "_")
        ));
        let _one = BENCHING.lock().await;
        let done: Option<Value> = fusion_crypt::door::read(&marker)
            .ok()
            .and_then(|x| serde_json::from_slice(&x).ok());
        let (summary, fresh) = match done {
            Some(v) => (v, false),
            None => {
                let body = self.job(ctx.params);
                let api = app.api.clone();
                let scope = crate::budget::scope_of(&ctx);
                let cancel = ctx.cancel.clone();
                let b2 = b.clone();
                let what = body["job"].as_str().unwrap_or("").to_string();
                let v = crate::meta::blocking(&ctx, move || {
                    super::api::run_job(
                        &api,
                        &b2,
                        &what,
                        &body,
                        &|_| {},
                        &|| cancel.is_cancelled(),
                        Some(scope),
                    )
                })
                .await?;
                super::write_json(&marker, &v).map_err(|e| StepError::transient(e.message))?;
                (v, true)
            }
        };
        let tokens = summary["tokens"].as_f64().unwrap_or(0.0);
        let mut out = StepOutputs::default().value("summary", summary.clone());
        if self.kind == Kind::Run {
            out = out.value("good", summary["good"].clone());
        }
        out.cost = (fresh && tokens > 0.0).then_some(tokens);
        Ok(out)
    }
}
