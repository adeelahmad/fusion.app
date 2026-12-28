//! Loops on the canvas, as Rivet's *Loop Until* does it: a loop node runs a body flow as a sub-flow, once per element
//! or round, since the engine itself runs no cycles.
//!
//! - `flow.for_each` (*For each*): the body once per element of a list, one after the other; its results as a list.
//! - `flow.repeat` (*Repeat*): the body again and again, each round handed the last round's result, until a test
//!   holds, the body says stop, or the most rounds allowed have gone ("while true" with a cap). A cancelled run stops
//!   it between rounds and inside one.
//! - `flow.input` (*Loop input*): in the body, what it was handed: the element or the last result (`value`) and its
//!   place (`index`, from 0). Run by itself, the body gets the node's own test value.
//! - `flow.output` (*Loop result*): in the body, what the round gives back (`value`), and `stop` to end the loop
//!   there (a break).
//!
//! A body is any flow, so it can use every node, if/else included, and be run and debugged by itself. Each round is
//! its own nested run (listed with the caller's), and a loop can't run the flow it is in, directly or through others.

use std::sync::Arc;
use std::time::Duration;

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{OutputTest, Port, PortType, Predicate, Router, StepError, Values};
use serde_json::{Map, Value, json};

use crate::control::{run_sub, sub_flow};

/// The loop steps.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Input::new()),
        Arc::new(Output::new()),
        Arc::new(ForEach::new()),
        Arc::new(Repeat::new()),
    ]
}

/// The step that ends a body's round: what it gives back and whether to stop.
pub const OUTPUT_STEP: &str = "flow.output";
/// The most elements or rounds a loop may be set to.
pub const MOST: u64 = 10_000;

fn flow_param() -> Value {
    json!({"type": "string", "title": "Body flow", "x-pick": "flow",
           "description": "the flow run for each element or round (start it with Loop input, end it with Loop result)"})
}

// ------------------------------------------------------------------------------------------------ flow.input

/// `flow.input`: what the body was handed.
pub struct Input {
    spec: StepSpec,
}

impl Input {
    fn new() -> Input {
        Input {
            spec: StepSpec::new(fusion_flow::INPUT_STEP, 1, Class::Cpu)
                .title("Loop input")
                .doc(
                    "Starts a loop's body: what the loop handed it, the element (For each) or the last round's \
                     result (Repeat) on `value`, and its place on `index` (0 first). Run by itself, the body gets \
                     the test value set here. A run with no resource (ADR-113) gets what it was handed on `value`.",
                )
                .group("control")
                .role(Role::Control)
                .output(Port::new("value", PortType::Any).doc("the element, or the last round's result"))
                .output(Port::new("index", PortType::Json).doc("which element or round, 0 first"))
                .params(json!({"type": "object", "properties": {
                    "value": {"title": "Test value",
                              "description": "what `value` is when the flow runs by itself (a loop hands its own)"},
                    "index": {"type": "integer", "minimum": 0, "default": 0, "title": "Test index"}}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Input {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        Ok(StepOutputs::default()
            .value(
                "value",
                ctx.params.get("value").cloned().unwrap_or(Value::Null),
            )
            .value(
                "index",
                ctx.params.get("index").cloned().unwrap_or(json!(0)),
            ))
    }
}

// ------------------------------------------------------------------------------------------------ flow.output

/// `flow.output`: what the round gives back.
pub struct Output {
    spec: StepSpec,
}

impl Output {
    fn new() -> Output {
        Output {
            spec: StepSpec::new(OUTPUT_STEP, 1, Class::Cpu)
                .title("Loop result")
                .doc(
                    "Ends a loop's body: what this element or round gives back (`value`; Repeat hands it to the \
                     next round). Anything that reaches `stop` ends the loop after this round, as a break does: \
                     connect an if's `then` to it.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("what the round gives back"))
                .input(Port::new("stop", PortType::Any).optional().doc("connect to stop the loop (break)"))
                .output(Port::new("value", PortType::Any).doc("what it was given"))
                .output(Port::new("stop", PortType::Json).doc("true when the loop is to stop"))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Output {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, _ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let stop = inputs
            .get("stop")
            .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
        Ok(StepOutputs::default()
            .value("value", inputs.get("value").cloned().unwrap_or(Value::Null))
            .value("stop", Value::Bool(stop)))
    }
}

/// What one round of a body gave back: its Loop result's value (or, with none, every node's outputs) and whether it
/// said stop.
pub fn round_result(body: &[(String, String)], values: &Map<String, Value>) -> (Value, bool) {
    let outs: Vec<&Value> = body
        .iter()
        .filter(|(_, step)| step == OUTPUT_STEP)
        .filter_map(|(id, _)| values.get(id))
        .collect();
    if outs.is_empty() {
        return (Value::Object(values.clone()), false);
    }
    let stop = outs.iter().any(|o| o["stop"] == Value::Bool(true));
    let value = outs
        .iter()
        .map(|o| o["value"].clone())
        .find(|v| !v.is_null())
        .unwrap_or(Value::Null);
    (value, stop)
}

/// The body's nodes (id, step), for finding its Loop results.
fn body_nodes(target: &str) -> Vec<(String, String)> {
    fusion_flow::runner()
        .and_then(|r| r.flow(target))
        .map(|f| {
            f.nodes
                .iter()
                .map(|n| (n.id.clone(), n.step.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn count(ctx: &StepCtx<'_>, key: &str, default: u64) -> u64 {
    ctx.params
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, MOST)
}

fn handed(value: Value, index: u64) -> Option<Value> {
    Some(json!({"value": value, "index": index}))
}

// ------------------------------------------------------------------------------------------------ flow.for_each

/// `flow.for_each`: a body run once per element.
pub struct ForEach {
    spec: StepSpec,
}

impl ForEach {
    fn new() -> ForEach {
        ForEach {
            spec: StepSpec::new("flow.for_each", 1, Class::Io)
                .title("For each (loop)")
                .doc(
                    "Loops over a list: runs the body flow once per element, one after the other, each handed its \
                     element and place (Loop input), and puts out what each gave back (Loop result) as a list. A \
                     round that says stop ends the loop there. To run one step per element instead, set that \
                     step's For each.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("list", PortType::Json).doc("the list to go through"))
                .output(Port::new("results", PortType::Json).doc("what each element gave back, in order"))
                .output(Port::new("count", PortType::Json).doc("how many elements were done"))
                .output(Port::new("done", PortType::Signal))
                .params(json!({"type": "object", "properties": {
                    "flow": flow_param(),
                    "max_items": {"type": "integer", "minimum": 1, "maximum": MOST, "default": 1000,
                                  "title": "Most elements",
                                  "description": "a longer list fails, so nothing runs without end"},
                    "on_error": {"enum": ["stop", "skip"], "default": "stop", "title": "When an element fails",
                                 "description": "stop: the loop fails with it; skip: its result is null and the loop goes on"}},
                    "required": ["flow"]}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for ForEach {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let target = sub_flow(&ctx)?;
        let list = match inputs.get("list") {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => {
                return Err(StepError::permanent(format!(
                    "For each needs a list, and was given {}",
                    kind_of(other)
                ))
                .with_kind("params"));
            }
        };
        let most = count(&ctx, "max_items", 1000);
        if list.len() as u64 > most {
            return Err(StepError::permanent(format!(
                "the list has {} elements, more than the {most} allowed (Most elements)",
                list.len()
            ))
            .with_kind("params"));
        }
        let skip = ctx.params.get("on_error").and_then(Value::as_str) == Some("skip");
        let body = body_nodes(&target);
        let mut results = Vec::with_capacity(list.len());
        let total = list.len().max(1) as f64;
        for (i, item) in list.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let values = match run_sub(&ctx, &target, handed(item, i as u64)).await {
                Ok(v) => v,
                Err(e) if skip && !ctx.cancel.is_cancelled() => {
                    log::warn!("flows: for each, element {i} of '{target}': {}", e.message);
                    results.push(Value::Null);
                    continue;
                }
                Err(e) => {
                    return Err(StepError::permanent(format!("element {i}: {}", e.message))
                        .with_kind("flow"));
                }
            };
            let (value, stop) = round_result(&body, &values);
            results.push(value);
            (ctx.progress)((i + 1) as f64 / total);
            if stop {
                break;
            }
        }
        let n = results.len();
        Ok(StepOutputs::default()
            .value("results", Value::Array(results))
            .value("count", json!(n))
            .value("done", Value::Bool(true)))
    }
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "nothing",
        Value::Bool(_) => "true/false",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

// ------------------------------------------------------------------------------------------------ flow.repeat

/// `flow.repeat`: a body run until something holds.
pub struct Repeat {
    spec: StepSpec,
}

impl Repeat {
    fn new() -> Repeat {
        Repeat {
            spec: StepSpec::new("flow.repeat", 1, Class::Io)
                .title("Repeat (while / until loop)")
                .doc(
                    "Runs the body flow again and again, each round handed the last round's result (Loop input; \
                     the first gets `value`), until the test holds on a result, the body says stop (Loop result's \
                     `stop`), or the most rounds have gone. With no test it's a \"while true\" loop that only a stop \
                     or the cap ends. Cancelling the run stops it.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("what the first round is handed"))
                .output(Port::new("value", PortType::Any).doc("the last round's result"))
                .output(Port::new("rounds", PortType::Json).doc("how many rounds ran"))
                .output(Port::new("results", PortType::Json).doc("each round's result, in order"))
                .output(Port::new("hit_limit", PortType::Json).doc("true when it stopped at the most rounds"))
                .output(Port::new("done", PortType::Signal))
                .params(json!({"type": "object", "properties": {
                    "flow": flow_param(),
                    "until": {"type": "object", "title": "Until", "x-pick": "test",
                              "description": "stop once a round's result passes this test, such as {\"path\": \"/status\", \"cmp\": \"eq\", \"value\": \"ready\"} or {\"cmp\": \"ge\", \"value\": 5}; empty: until the body says stop"},
                    "max_rounds": {"type": "integer", "minimum": 1, "maximum": MOST, "default": 100,
                                   "title": "Most rounds", "description": "the safety cap: no loop runs without end"},
                    "wait_seconds": {"type": "number", "minimum": 0, "maximum": 86400, "default": 0,
                                     "title": "Wait between rounds", "description": "seconds, for example 60 to check something every minute"},
                    "on_limit": {"enum": ["stop", "fail"], "default": "stop", "title": "At the most rounds",
                                 "description": "stop: put out the last result with hit_limit true; fail: the step fails"}},
                    "required": ["flow"]}))
                .memo(false),
        }
    }
}

/// The `until` test, if one is set.
fn until(params: &Value) -> Result<Option<OutputTest>, StepError> {
    match params.get("until") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) if m.is_empty() => Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| {
            StepError::permanent(format!(
                "until: {e} (write it as {{\"path\": \"/field\", \"cmp\": \"eq\", \"value\": ...}})"
            ))
            .with_kind("params")
        }),
    }
}

/// Whether a round's result passes the `until` test.
pub fn passes(test: &OutputTest, ctx_resource: &fusion_flow::ResourceView, result: &Value) -> bool {
    let p = Predicate::Output {
        port: "value".into(),
        test: test.clone(),
    };
    let mut v = Values::new();
    v.insert("value".into(), result.clone());
    Router::matches(&p, ctx_resource, Some(&v))
}

#[async_trait::async_trait]
impl Step for Repeat {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let target = sub_flow(&ctx)?;
        let test = until(ctx.params)?;
        let most = count(&ctx, "max_rounds", 100);
        let wait = ctx
            .params
            .get("wait_seconds")
            .and_then(Value::as_f64)
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| Duration::from_secs_f64(w.min(86_400.0)));
        let fail_at_limit = ctx.params.get("on_limit").and_then(Value::as_str) == Some("fail");
        let body = body_nodes(&target);
        let mut value = inputs.get("value").cloned().unwrap_or(Value::Null);
        let mut results = Vec::new();
        let mut ended = false;
        for round in 0..most {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            if let (Some(w), true) = (wait, round > 0) {
                tokio::select! {
                    () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
                    () = tokio::time::sleep(w) => {}
                }
            }
            let values = run_sub(&ctx, &target, handed(value.clone(), round))
                .await
                .map_err(|e| {
                    if ctx.cancel.is_cancelled() {
                        StepError::cancelled()
                    } else {
                        StepError::permanent(format!("round {}: {}", round + 1, e.message))
                            .with_kind("flow")
                    }
                })?;
            let (result, stop) = round_result(&body, &values);
            value = result;
            results.push(value.clone());
            (ctx.progress)((round + 1) as f64 / most as f64);
            if stop
                || test
                    .as_ref()
                    .is_some_and(|t| passes(t, ctx.resource, &value))
            {
                ended = true;
                break;
            }
        }
        if !ended && fail_at_limit {
            return Err(StepError::permanent(format!(
                "still going after {most} rounds (Most rounds); the test never held"
            ))
            .with_kind("limit"));
        }
        let rounds = results.len();
        Ok(StepOutputs::default()
            .value("value", value)
            .value("rounds", json!(rounds))
            .value("results", Value::Array(results))
            .value("hit_limit", Value::Bool(!ended))
            .value("done", Value::Bool(true)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Vec<(String, String)> {
        vec![
            ("in".into(), "flow.input".into()),
            ("out".into(), OUTPUT_STEP.into()),
        ]
    }

    #[test]
    fn a_round_gives_back_its_loop_result() {
        let mut v = Map::new();
        v.insert("in".into(), json!({"value": 1, "index": 0}));
        v.insert("out".into(), json!({"value": 2, "stop": false}));
        assert_eq!(round_result(&body(), &v), (json!(2), false));
        v.insert("out".into(), json!({"value": 5, "stop": true}));
        assert_eq!(round_result(&body(), &v), (json!(5), true));
        // no Loop result: every node's outputs
        let none = vec![("in".to_string(), "flow.input".to_string())];
        assert_eq!(round_result(&none, &v).0, Value::Object(v.clone()));
    }

    #[test]
    fn until_tests_the_result() -> Result<(), String> {
        let r = fusion_flow::ResourceView::default();
        let t = until(&json!({"until": {"cmp": "ge", "value": 5}}))
            .map_err(|e| e.message)?
            .ok_or("no test")?;
        assert!(!passes(&t, &r, &json!(4)));
        assert!(passes(&t, &r, &json!(5)));
        let t = until(&json!({"until": {"path": "/status", "cmp": "eq", "value": "ready"}}))
            .map_err(|e| e.message)?
            .ok_or("no test")?;
        assert!(passes(&t, &r, &json!({"status": "ready"})));
        assert!(
            until(&json!({"until": {}}))
                .map_err(|e| e.message)?
                .is_none()
        );
        assert!(until(&json!({"until": {"cmp": "nearly"}})).is_err());
        Ok(())
    }
}
