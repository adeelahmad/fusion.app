//! "Better answer?" on a schedule (ADR-084): the node `prefer.fill` keeps the page's queue topped up (prompts about
//! the next topic, answered by the models set up), and the built-in workflow `better-answer-fill` runs it every day.
//! The workflow is off until the owner turns it on, because it asks models (a remote one costs money; every call is
//! metered and held to the budgets, ADR-065).

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Flow, Port, PortType, StepError};
use fusion_tune::prefer::{self, Fill as Opts};
use serde_json::{Value, json};

/// The workflow's id.
pub const FLOW_ID: &str = "better-answer-fill";

/// The node, for the app's catalogue.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Fill::new())]
}

fn failure(e: &fusion_config::PyError) -> StepError {
    if e.kind == "ValueError" || e.kind == "LookupError" {
        StepError::permanent(e.message.clone()).with_kind("prefer")
    } else {
        StepError::transient(e.message.clone()).with_kind("prefer")
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn count(params: &Value, key: &str, default: usize, max: usize) -> usize {
    params
        .get(key)
        .and_then(Value::as_u64)
        .map_or(default, |n| (n as usize).clamp(1, max))
}

/// `prefer.fill`.
pub struct Fill {
    spec: StepSpec,
}

impl Fill {
    fn new() -> Fill {
        Fill {
            spec: StepSpec::new("prefer.fill", 1, Class::Io)
                .title("Fill Better answer?")
                .doc(
                    "Keeps Better answer?'s queue topped up: when fewer than `keep` prompts wait for your picks, the \
                     models write questions about a topic from your archive and answer them, as Write about it does \
                     on the page. With no topic it takes the next one with the fewest prompts so far, so a schedule \
                     goes round your topics. With no models named it uses every model set up (Settings › AI, \
                     Settings › Search and chats › Models).",
                )
                .group("datasets")
                .role(Role::Dataset)
                .input(Port::new("value", PortType::Any).optional().doc("ignored: starts it"))
                .output(Port::new("result", PortType::Json).doc(
                    "what it did: topic, prompts (written, each model's outcome), answers, waiting; or skipped (why)",
                ))
                .output(Port::new("waiting", PortType::Json).doc("prompts waiting for a pick now"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "topic": {"type": "string", "default": "",
                                  "description": "a topic's key (e12, t3, g4) or w:<words>; empty: the next topic"},
                        "keep": {"type": "integer", "default": 20, "minimum": 1, "maximum": 500,
                                 "description": "write only when fewer prompts than this wait for a pick"},
                        "writers": {"type": "array", "items": {"type": "string"}, "default": [],
                                    "description": "models that write the questions (empty: every model set up)"},
                        "answerers": {"type": "array", "items": {"type": "string"}, "default": [],
                                      "description": "models that answer them (empty: every model set up)"},
                        "n": {"type": "integer", "default": prefer::PROMPTS_EACH, "minimum": 1, "maximum": 20,
                              "description": "questions each model writes"},
                        "passages": {"type": "integer", "default": prefer::PASSAGES, "minimum": 1, "maximum": 20,
                                     "description": "passages of your archive they read"}
                    }
                }))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Fill {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = fusion_steps::app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("Fill Better answer? runs in the app").with_kind("host")
        })?;
        let api = app.api.clone();
        let p = &ctx.params;
        let opts = Opts {
            topic: p.get("topic").and_then(Value::as_str).map(str::to_string),
            keep: count(p, "keep", 20, 500),
            writers: texts(p.get("writers")),
            answerers: texts(p.get("answerers")),
            n: count(p, "n", prefer::PROMPTS_EACH, 20),
            passages: count(p, "passages", prefer::PASSAGES, 20),
            ..Opts::default()
        };
        let task = tokio::task::spawn_blocking(move || {
            let st = api.store().map_err(|e| failure(&e))?;
            let cfg = api.cfg().map_err(|e| failure(&e))?;
            let home = fusion_reads::api::home(&api);
            prefer::fill(&st, &cfg, &home, &opts, &|_, _| {}).map_err(|e| failure(&e))
        });
        let out = tokio::select! {
            () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
            done = task => match done {
                Ok(r) => r?,
                Err(e) => return Err(StepError::crash(format!("the step's work stopped: {e}"))),
            },
        };
        Ok(StepOutputs::default()
            .value("waiting", out["waiting"].clone())
            .value("result", out))
    }
}

/// `better-answer-fill`: the node once a day, with no file. Off until the owner turns it on.
pub fn flow_json() -> Value {
    json!({
        "format": 1,
        "id": FLOW_ID,
        "version": 1,
        "title": "Better answer?: new questions every day",
        "enabled": false,
        "triggers": ["manual", "schedule:every 1d none"],
        "nodes": [
            {"id": "fill", "step": "prefer.fill", "title": "Fill Better answer?", "params": {"keep": 20}}
        ],
        "edges": [],
        "layout": {"nodes": {"fill": {"x": 0, "y": 0}}}
    })
}

/// The built-in workflow (the app puts it in beside the others).
pub fn flows() -> Vec<Flow> {
    match Flow::from_json(&flow_json().to_string()) {
        Ok(f) => vec![f],
        Err(p) => {
            eprintln!("better answer: its workflow doesn't read: {p:?}");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fill_workflow_reads_and_its_node_is_known() {
        let mut cat = fusion_steps::catalog().unwrap();
        for s in steps() {
            cat.register(s).unwrap();
        }
        let flows = flows();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].id, FLOW_ID);
        assert!(!flows[0].enabled, "off until the owner turns it on");
        let problems = flows[0].validate(&cat);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
