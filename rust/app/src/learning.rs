//! The learning loop as workflow nodes (ADR-103, ADR-126): `learn.turn` and `learn.switch`, and the built-in
//! workflows `learning-faces`, `learning-voices`, `learning-pictures`, `learning-meaning`, `learning-rerank`,
//! `learning-speech` and `learning-cheap` that put them together with an approval:
//!
//! turn (corrections frozen in a dataset version, an adapter trained and judged against the model in use) → if it is
//! better and waits for the owner → *Ask a person to approve* (the Approvals page, Telegram's buttons) → switch.
//!
//! The workflows run by hand on any one item (each node works once a run; the loop is about the kind, not the file).
//! The loops also run by themselves (`fusion_tune::learn::keep_learning`: every loop but the cheap model's is on
//! unless the owner turns it off), with the Learning page as the place to answer. The speech model and the cheap
//! model train away from this process: their turn starts a training, and the loop judges it when it is done.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Flow, Port, PortType, StepError};
use fusion_tune::learn::{self, TurnOptions, Why};
use serde_json::{Value, json};

/// Every loop's name (`fusion_tune::learn::LOOPS`).
const KINDS: [&str; 7] = [
    "face", "voice", "picture", "meaning", "rerank", "speech", "cheap",
];

/// The nodes, for the app's catalogue.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Turn::new()), Arc::new(Switch::new())]
}

fn kind_param() -> Value {
    json!({"type": "string", "enum": KINDS, "default": "face",
           "description": "the loop: faces, voices or pictures (Same or not? answers), meaning (passage answers), \
                           rerank (Which passage answers? picks), speech (corrected lines) or cheap (Better answer? \
                           picks)"})
}

fn failure(e: &fusion_config::PyError) -> StepError {
    if e.kind == "ValueError" || e.kind == "LookupError" {
        StepError::permanent(e.message.clone()).with_kind("learning")
    } else {
        StepError::transient(e.message.clone()).with_kind("learning")
    }
}

async fn blocking<T: Send + 'static>(
    ctx: &StepCtx<'_>,
    f: impl FnOnce() -> Result<T, StepError> + Send + 'static,
) -> Result<T, StepError> {
    let task = tokio::task::spawn_blocking(f);
    tokio::select! {
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
        done = task => match done {
            Ok(r) => r,
            Err(e) => Err(StepError::crash(format!("the step's work stopped: {e}"))),
        },
    }
}

/// `learn.turn`.
pub struct Turn {
    spec: StepSpec,
}

impl Turn {
    fn new() -> Turn {
        Turn {
            spec: StepSpec::new("learn.turn", 1, Class::Cpu)
                .title("Learn from corrections")
                .doc(
                    "One turn of a learning loop: your corrections frozen in a new version of the loop's dataset, a \
                     model trained on them, judged against the one in use on corrections it never saw. A better one \
                     is used at once only when the loop is set to switch by itself; otherwise it waits (`waiting` is \
                     true) for a person (connect it to Ask a person to approve, then Use what was learnt). The speech \
                     model and the cheap model train elsewhere: their turn starts a training (`training`), judged when \
                     it ends. Every turn is on the Learning page.",
                )
                .group("learning")
                .role(Role::Dataset)
                .input(Port::new("value", PortType::Any).optional().doc("ignored: starts the turn"))
                .output(Port::new("run", PortType::Json).doc(
                    "the turn: id, state (waiting, switched, kept, training, no_new, needs_corrections, \
                     needs_setup, stopped, failed), \
                     corrections, new, dataset, version, candidate, current, base_score, current_score, \
                     candidate_score, gain, note",
                ))
                .output(Port::new("waiting", PortType::Json).doc("true when a better adapter waits for a person"))
                .output(Port::new("gain", PortType::Json).doc("held-out score of the new one minus the one in use"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "kind": kind_param(),
                        "again": {"type": "boolean", "default": false,
                                  "description": "train even with no new corrections"}
                    }
                }))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Turn {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = fusion_steps::app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("the learning nodes run in the app").with_kind("host")
        })?;
        let api = app.api.clone();
        let kind = learn::kind_of(
            ctx.params
                .get("kind")
                .and_then(Value::as_str)
                .or(Some("face")),
        )
        .map_err(|e| failure(&e))?;
        let again = ctx
            .params
            .get("again")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let r = blocking(&ctx, move || {
            let st = api.store().map_err(|e| failure(&e))?;
            let home = fusion_reads::api::home(&api);
            let opts = TurnOptions {
                again,
                ..TurnOptions::default()
            };
            learn::turn(&st, &home, kind, Why::Flow, &opts, Some(&api)).map_err(|e| failure(&e))
        })
        .await?;
        if r.state == "failed" {
            return Err(StepError::permanent(r.note.unwrap_or_default()).with_kind("learning"));
        }
        Ok(StepOutputs::default()
            .value("waiting", json!(r.state == "waiting"))
            .value("gain", json!(r.gain))
            .value("run", r.to_json()))
    }
}

/// `learn.switch`.
pub struct Switch {
    spec: StepSpec,
}

impl Switch {
    fn new() -> Switch {
        Switch {
            spec: StepSpec::new("learn.switch", 1, Class::Cpu)
                .title("Use what was learnt")
                .doc(
                    "Uses the adapter a turn of the learning loop trained (the run it is given), in place of what is \
                     in use; the Learning page can roll it back in one click.",
                )
                .group("learning")
                .role(Role::Dataset)
                .input(Port::new("run", PortType::Json).doc("a turn, from Learn from corrections"))
                .output(Port::new("run", PortType::Json).doc("the turn, now switched"))
                .params(json!({"type": "object", "properties": {}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Switch {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = fusion_steps::app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("the learning nodes run in the app").with_kind("host")
        })?;
        let api = app.api.clone();
        let id = inputs
            .get("run")
            .and_then(|r| r.get("id"))
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                StepError::permanent("no turn given: connect Learn from corrections' run")
                    .with_kind("params")
            })?;
        let r = blocking(&ctx, move || {
            let st = api.store().map_err(|e| failure(&e))?;
            let home = fusion_reads::api::home(&api);
            learn::decide(&st, &home, id, true, Some(&api)).map_err(|e| failure(&e))
        })
        .await?;
        Ok(StepOutputs::default().value("run", r.to_json()))
    }
}

/// A built-in learning workflow's id, by kind (`learning-faces` … for Same or not?'s, `learning-<kind>` for the rest).
pub fn flow_id(kind: &str) -> String {
    match kind {
        "face" | "voice" | "picture" => format!("learning-{kind}s"),
        other => format!("learning-{other}"),
    }
}

/// What a loop is called in a sentence.
fn called(kind: &str) -> String {
    match kind {
        "face" | "voice" | "picture" => format!("{kind}s"),
        "meaning" => "search by meaning".into(),
        "rerank" => "reranking".into(),
        "speech" => "the speech model".into(),
        "cheap" => "the cheap model".into(),
        other => other.into(),
    }
}

/// `learning-<kind>s`: a turn, and when it waits for a person, an approval, then the switch. By hand, on any one item.
pub fn flow_json(kind: &str) -> Value {
    json!({
        "format": 1,
        "id": flow_id(kind),
        "version": 1,
        "title": format!("Learning loop: {} (learn, check, ask, use)", called(kind)),
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video", "image", "document"]},
        "nodes": [
            {"id": "turn", "step": "learn.turn", "title": "Learn from corrections", "params": {"kind": kind}},
            {"id": "better", "step": "control.if", "title": "Better, waiting for you?",
             "params": {"test": {"op": "output", "port": "value", "test": {"path": "/state", "cmp": "eq", "value": "waiting"}}}},
            {"id": "ask", "step": "flow.approve", "title": "Use what was learnt?",
             "params": {"title": format!("Use what {} learnt?", called(kind)),
                        "message": "It scored better than what is in use on answers it never saw: {value}"}},
            {"id": "use", "step": "learn.switch", "title": "Use what was learnt"}
        ],
        "edges": [
            {"from": "turn.run", "to": "better.value"},
            {"from": "better.then", "to": "ask.value"},
            {"from": "ask.approved", "to": "use.run"}
        ],
        "layout": {"nodes": {"turn": {"x": 0, "y": 0}, "better": {"x": 280, "y": 0}, "ask": {"x": 560, "y": 0},
                             "use": {"x": 840, "y": 0}}}
    })
}

/// The built-in learning workflows (the app puts them in beside the others).
pub fn flows() -> Vec<Flow> {
    let mut out = Vec::new();
    for kind in KINDS {
        match Flow::from_json(&flow_json(kind).to_string()) {
            Ok(f) => out.push(f),
            Err(p) => eprintln!("learning: the {kind} workflow doesn't read: {p:?}"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_learning_workflows_read_and_their_nodes_are_known() {
        let mut cat = fusion_steps::catalog().unwrap();
        for s in steps() {
            cat.register(s).unwrap();
        }
        let flows = flows();
        assert_eq!(flows.len(), 7);
        for f in &flows {
            assert!(f.id.starts_with("learning-"), "{}", f.id);
            let problems = f.validate(&cat);
            assert!(problems.is_empty(), "{}: {problems:?}", f.id);
        }
    }
}
