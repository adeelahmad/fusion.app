//! Control flow on the canvas, as Rivet's nodes do it (ADR-061): `control.if` (if/else), `control.switch` (the first
//! of up to four cases), `control.by_kind` (a file sent on by its kind: audio, video, picture, document, ...),
//! `control.merge` (the branches joined again), `control.pick` (a part of a value, say a list to go through) and
//! `flow.call` (another flow run on the same resource, as a sub-flow, waited for).
//!
//! Two things every node has go with them, in the engine: `each` (run a node once per element of a list input, its
//! outputs then lists) and the `go` input (a node with an edge into `go` runs only when one carried a value). A branch
//! not taken puts out nothing on its port, so what hangs off it is skipped, and a merge after the branches runs with
//! whichever came. The loop nodes (`flow.for_each`, `flow.repeat`, in `loops.rs`) run a body flow as a sub-flow, once
//! per element or round, since the engine runs no cycles.

use std::sync::Arc;
use std::time::Duration;

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{
    ItemFilter, ItemState, Port, PortType, Predicate, Router, RunId, RunOptions, Scope, StepError,
};
use serde_json::{Map, Value, json};

/// The control steps.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(If::new()),
        Arc::new(Switch::new()),
        Arc::new(ByKind::new()),
        Arc::new(Merge::new()),
        Arc::new(Pick::new()),
        Arc::new(Call::new()),
    ]
}

/// How many cases a switch has.
pub const CASES: usize = 4;

/// The kinds `control.by_kind` sends on, each its own output (the rest go out on `other`).
pub const KINDS: [&str; 6] = ["audio", "video", "image", "document", "email", "webpage"];

fn predicate_schema() -> Value {
    json!({"type": "object", "x-pick": "condition", "description": "a test, as a node's `when` is written: {\"op\": \"output\", \"port\": \"value\", \"test\": {\"path\": \"/language\", \"cmp\": \"eq\", \"value\": \"ur\"}}, {\"op\": \"kind\", \"any\": [\"video\"]}, {\"op\": \"fact\", \"key\": \"duration\", \"cmp\": \"gt\", \"value\": 600}, all/any/not"})
}

/// A test from params (None: not given).
fn predicate(v: Option<&Value>, at: &str) -> Result<Option<Predicate>, StepError> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let p: Predicate = serde_json::from_value(v.clone()).map_err(|e| {
                StepError::permanent(format!("{at} isn't a test this build reads: {e}"))
                    .with_kind("params")
            })?;
            if let Some(m) = p.check().into_iter().next() {
                return Err(StepError::permanent(format!("{at}: {m}")).with_kind("params"));
            }
            Ok(Some(p))
        }
    }
}

/// What a branch passes on: the value it was given, or `true` when it was given none (so `go` edges still fire).
pub(crate) fn passed(inputs: &Inputs) -> Value {
    match inputs.get("value") {
        Some(v) if !v.is_null() => v.clone(),
        _ => Value::Bool(true),
    }
}

/// Whether `p` holds for this resource and the value given (output tests look at port `value`).
fn holds(p: &Predicate, ctx: &StepCtx<'_>, inputs: &Inputs) -> bool {
    Router::matches(p, ctx.resource, Some(inputs))
}

fn value_input() -> Port {
    Port::new("value", PortType::Any)
        .optional()
        .doc("what is tested and passed on (none: the resource alone is tested)")
}

/// `control.if`: if/else.
pub struct If {
    spec: StepSpec,
}

impl If {
    fn new() -> If {
        If {
            spec: StepSpec::new("control.if", 1, Class::Cpu)
                .title("If / else")
                .doc(
                    "Tests the value it is given (or the resource) and passes the value on `then` when the test \
                     holds, else on `else`. What hangs off the other port is skipped. Connect a port to a node's \
                     `go` input to run that node only on that branch.",
                )
                .group("control")
                .role(Role::Control)
                .input(value_input())
                .output(Port::new("then", PortType::Any).doc("the value, when the test holds"))
                .output(Port::new("else", PortType::Any).doc("the value, when it doesn't"))
                .output(Port::new("result", PortType::Json).doc("true or false"))
                .params(json!({"type": "object", "properties": {"test": predicate_schema()}, "required": ["test"]}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for If {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let Some(test) = predicate(ctx.params.get("test"), "test")? else {
            return Err(StepError::permanent("an if needs a test").with_kind("params"));
        };
        let yes = holds(&test, &ctx, &inputs);
        let v = passed(&inputs);
        let (then, other) = if yes {
            (v, Value::Null)
        } else {
            (Value::Null, v)
        };
        Ok(StepOutputs::default()
            .value("then", then)
            .value("else", other)
            .value("result", Value::Bool(yes)))
    }
}

/// `control.switch`: the first case that holds.
pub struct Switch {
    spec: StepSpec,
}

impl Switch {
    fn new() -> Switch {
        let mut spec = StepSpec::new("control.switch", 1, Class::Cpu)
            .title("Switch")
            .doc(
                "Tests up to four cases in order and passes the value on the first one that holds (`case1` to \
                 `case4`), else on `other`. Each case is a test as an if's is.",
            )
            .group("control")
            .role(Role::Control)
            .input(value_input());
        for i in 1..=CASES {
            spec = spec.output(Port::new(&format!("case{i}"), PortType::Any));
        }
        spec = spec
            .output(Port::new("other", PortType::Any).doc("no case held"))
            .output(Port::new("matched", PortType::Json).doc("the case's number, or 0"))
            .params(json!({"type": "object", "properties": {"cases": {
                "type": "array", "maxItems": CASES, "items": predicate_schema(),
                "description": "the tests, in order"}}, "required": ["cases"]}))
            .memo(false);
        Switch { spec }
    }
}

/// The number (1-based) of the first case that holds, or 0.
pub fn first_case(cases: &[Predicate], holds: impl Fn(&Predicate) -> bool) -> usize {
    cases.iter().position(holds).map_or(0, |i| i + 1)
}

#[async_trait::async_trait]
impl Step for Switch {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let given = ctx
            .params
            .get("cases")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if given.len() > CASES {
            return Err(
                StepError::permanent(format!("a switch has at most {CASES} cases"))
                    .with_kind("params"),
            );
        }
        let mut cases = Vec::new();
        for (i, c) in given.iter().enumerate() {
            if let Some(p) = predicate(Some(c), &format!("case {}", i + 1))? {
                cases.push(p);
            }
        }
        let n = first_case(&cases, |p| holds(p, &ctx, &inputs));
        let v = passed(&inputs);
        let mut out = StepOutputs::default();
        for i in 1..=CASES {
            out = out.value(
                &format!("case{i}"),
                if i == n { v.clone() } else { Value::Null },
            );
        }
        Ok(out
            .value("other", if n == 0 { v } else { Value::Null })
            .value("matched", json!(n)))
    }
}

/// `control.by_kind`: a resource sent on by its kind.
pub struct ByKind {
    spec: StepSpec,
}

impl ByKind {
    fn new() -> ByKind {
        let mut spec = StepSpec::new("control.by_kind", 1, Class::Cpu)
            .title("By kind of file")
            .doc(
                "Sends the resource on the output for its kind (audio, video, picture, document, email, web page), \
                 else on `other`: one flow takes everything in and gives each kind its own sub-flow.",
            )
            .group("control")
            .role(Role::Control)
            .input(Port::new("resource", PortType::Resource).doc("what came in"));
        for k in KINDS {
            spec = spec.output(Port::new(k, PortType::Resource));
        }
        spec = spec
            .output(Port::new("other", PortType::Resource).doc("any other kind"))
            .output(Port::new("kind", PortType::Json).doc("its kind"))
            .memo(false);
        ByKind { spec }
    }
}

/// The output a kind goes out on (a mailbox's an email's, a picture sequence a picture's).
pub fn kind_port(kind: &str) -> &'static str {
    match kind {
        "mailbox" => "email",
        "sequence" => "image",
        k => KINDS.into_iter().find(|x| *x == k).unwrap_or("other"),
    }
}

#[async_trait::async_trait]
impl Step for ByKind {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let port = kind_port(&ctx.resource.kind);
        let view = serde_json::to_value(ctx.resource).unwrap_or(Value::Null);
        let mut out = StepOutputs::default();
        for k in KINDS.into_iter().chain(["other"]) {
            out = out.value(k, if k == port { view.clone() } else { Value::Null });
        }
        Ok(out.value("kind", Value::String(ctx.resource.kind.clone())))
    }
}

/// `control.merge`: branches joined.
pub struct Merge {
    spec: StepSpec,
}

/// Its inputs, in the order the first value is taken.
pub const MERGED: [&str; 4] = ["a", "b", "c", "d"];

impl Merge {
    fn new() -> Merge {
        let mut spec = StepSpec::new("control.merge", 1, Class::Cpu)
            .title("Merge")
            .doc(
                "Joins branches again: it waits for every node before it, then passes on the first value that came \
                 (a, then b, c, d) and all of them as a list. A branch that wasn't taken brings nothing.",
            )
            .group("control")
            .role(Role::Control);
        for p in MERGED {
            spec = spec.input(Port::new(p, PortType::Any).optional());
        }
        spec = spec
            .output(Port::new("value", PortType::Any).doc("the first value that came"))
            .output(Port::new("all", PortType::Any.list()).doc("every value that came, in order"))
            .memo(false);
        Merge { spec }
    }
}

/// The first value and all of them, in port order.
pub fn merged(inputs: &Inputs) -> (Value, Vec<Value>) {
    let all: Vec<Value> = MERGED
        .iter()
        .filter_map(|p| inputs.get(*p).filter(|v| !v.is_null()).cloned())
        .collect();
    (all.first().cloned().unwrap_or(Value::Null), all)
}

#[async_trait::async_trait]
impl Step for Merge {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, _ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (first, all) = merged(&inputs);
        Ok(StepOutputs::default()
            .value("value", first)
            .value("all", Value::Array(all)))
    }
}

/// `control.pick`: a part of a value.
pub struct Pick {
    spec: StepSpec,
}

impl Pick {
    fn new() -> Pick {
        Pick {
            spec: StepSpec::new("control.pick", 1, Class::Cpu)
                .title("Pick a part")
                .doc(
                    "Passes on the part of a value at `path` (a JSON pointer, as /speakers or /items/0/text); with \
                     `each` on the next node, a list picked here is gone through one element at a time.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any))
                .output(Port::new("value", PortType::Any).doc("the part (none when the path isn't there)"))
                .params(json!({"type": "object", "properties": {"path": {"type": "string", "default": "",
                    "description": "a JSON pointer; empty for the whole value"}}}))
                .memo(false),
        }
    }
}

/// The part at a JSON pointer (an empty path: the whole; a path without its leading / is read with one).
pub fn pick(v: &Value, path: &str) -> Value {
    let path = path.trim();
    if path.is_empty() {
        return v.clone();
    }
    let pointer = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    v.pointer(&pointer).cloned().unwrap_or(Value::Null)
}

#[async_trait::async_trait]
impl Step for Pick {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = ctx.params.get("path").and_then(Value::as_str).unwrap_or("");
        let v = inputs.get("value").cloned().unwrap_or(Value::Null);
        Ok(StepOutputs::default().value("value", pick(&v, path)))
    }
}

/// `flow.call`: another flow, as a sub-flow.
pub struct Call {
    spec: StepSpec,
}

impl Call {
    fn new() -> Call {
        Call {
            spec: StepSpec::new("flow.call", 1, Class::Io)
                .title("Run another flow")
                .doc(
                    "Runs another flow on this resource as a sub-flow and waits for it: a step-by-step pipeline \
                     made once and used in many flows. Puts out what each of its nodes put out. A flow can't call \
                     itself, directly or through others.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("connect to order it after a node"))
                .output(Port::new("values", PortType::Json).doc("each of its nodes' outputs, by node id"))
                .output(Port::new("done", PortType::Signal))
                .params(json!({"type": "object", "properties": {"flow": {"type": "string", "x-pick": "flow",
                    "title": "Flow", "description": "the flow to run"}}, "required": ["flow"]}))
                .memo(false),
        }
    }
}

/// The flows `flow` calls, directly or through others (by `flow.call` nodes), with `flows` naming each flow's calls.
pub fn calls_reach(flows: &dyn Fn(&str) -> Vec<String>, from: &str, to: &str) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut next = vec![from.to_string()];
    while let Some(f) = next.pop() {
        if f == to {
            return true;
        }
        if seen.insert(f.clone()) {
            next.extend(flows(&f));
        }
    }
    false
}

/// The steps that run another flow (the one their `flow` names).
pub const CALLERS: [&str; 3] = ["flow.call", "flow.for_each", "flow.repeat"];

/// The flows a flow's `flow.call` and loop nodes name.
fn called_by(runner: &fusion_flow::Runner, id: &str) -> Vec<String> {
    runner
        .flow(id)
        .map(|f| {
            f.nodes
                .iter()
                .filter(|n| CALLERS.contains(&n.step.as_str()))
                .filter_map(|n| {
                    n.params
                        .get("flow")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, StepError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))
}

#[async_trait::async_trait]
impl Step for Call {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let target = sub_flow(&ctx)?;
        let values = run_sub(&ctx, &target, None).await?;
        Ok(StepOutputs::default()
            .value("values", Value::Object(values))
            .value("done", Value::Bool(true)))
    }
}

/// The flow a `flow.call` or loop node names (its `flow`).
pub(crate) fn sub_flow(ctx: &StepCtx<'_>) -> Result<String, StepError> {
    ctx.params
        .get("flow")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| StepError::permanent("name the flow to run (flow)").with_kind("params"))
}

/// Runs `target` on this resource as a sub-flow, handed `input` (its `flow.input` nodes' `value` and `index`), and
/// waits for it: what each of its nodes put out, by node id. A cancelled caller cancels it; a failed step fails it.
pub(crate) async fn run_sub(
    ctx: &StepCtx<'_>,
    target: &str,
    input: Option<Value>,
) -> Result<Map<String, Value>, StepError> {
    let n = run_nested(ctx, target, input, &ctx.cancel).await?;
    if n.state != "done" {
        let why = n
            .error
            .unwrap_or_else(|| format!("its run ended {}", n.state));
        return Err(StepError::permanent(format!("'{target}': {why}")).with_kind("flow"));
    }
    if !n.failed.is_empty() {
        return Err(StepError::permanent(format!(
            "'{target}': {} of its steps failed (run {})",
            n.failed.len(),
            n.run.as_str()
        ))
        .with_kind("flow"));
    }
    Ok(n.values)
}

/// A nested run that ended: its id, how it ended, what its nodes put out and which failed.
pub(crate) struct Nested {
    pub run: RunId,
    /// The run's end state (`done`, `failed`, `cancelled`).
    pub state: String,
    pub error: Option<String>,
    pub values: Map<String, Value>,
    pub failed: Vec<String>,
}

/// Starts `target` as a nested run on this resource and waits for it to end, however it ends; `cancel` cancels it.
pub(crate) async fn run_nested(
    ctx: &StepCtx<'_>,
    target: &str,
    input: Option<Value>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Nested, StepError> {
    let target = target.to_string();
    let runner = fusion_flow::runner()
        .ok_or_else(|| StepError::blocked("runner", "the flow runner isn't running here"))?;
    let (r, run) = (runner.clone(), ctx.run.clone());
    let (caller, urgent) = blocking(move || r.run_info(&run).map(|i| (i.flow, i.priority)))
        .await?
        .ok()
        .unzip();
    // called by a run nobody waits for, it gives way as that one does (`Host::own_limit`)
    let live = fusion_flow::priority::LIVE;
    let priority = urgent.filter(|p| *p <= live).map(|_| live);
    if runner.flow(&target).is_none() {
        return Err(
            StepError::permanent(format!("there's no flow '{target}' to run")).with_kind("params"),
        );
    }
    if let Some(caller) = caller {
        let r = runner.clone();
        if calls_reach(&move |f: &str| called_by(&r, f), &target, &caller) {
            return Err(StepError::permanent(format!(
                "'{target}' calls '{caller}' back (a flow can't call itself, directly or through others)"
            ))
            .with_kind("params"));
        }
    }
    let resource = ctx.resource.id;
    let (r, t) = (runner.clone(), target.clone());
    let child = blocking(move || {
        r.start_run(
            &t,
            Scope::Ids {
                ids: vec![resource],
            },
            // a sub-flow's run takes no place among the engine's parallel runs: its caller already holds one
            RunOptions {
                nested: true,
                input,
                priority,
                ..RunOptions::default()
            },
        )
    })
    .await?
    .map_err(|ps| {
        let why = ps.first().map(|p| p.message.clone()).unwrap_or_default();
        StepError::permanent(format!("'{target}' couldn't start: {why}")).with_kind("flow")
    })?;
    // short sub-flows (a loop's rounds) come back fast: look often at first, then every quarter second
    let mut wait = Duration::from_millis(20);
    let info = loop {
        tokio::select! {
            () = cancel.cancelled() => {
                let (r, c) = (runner.clone(), child.clone());
                let _ = blocking(move || r.cancel(&c)).await;
                return Err(StepError::cancelled());
            }
            () = tokio::time::sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_millis(250));
        let (r, c) = (runner.clone(), child.clone());
        let info = blocking(move || r.run_info(&c))
            .await?
            .map_err(|e| StepError::transient(format!("the sub-flow's run: {e}")))?;
        if !fusion_flow::RunPhase::parse(&info.state).is_some_and(fusion_flow::RunPhase::is_active)
        {
            break info;
        }
    };
    let mut values = child_values(&runner, &child, resource).await?;
    let failed = values
        .remove("@failed")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    Ok(Nested {
        run: child,
        state: info.state,
        error: info.error,
        values,
        failed,
    })
}

/// What each node of the child run put out for the resource; the nodes that failed under `@failed`.
async fn child_values(
    runner: &Arc<fusion_flow::Runner>,
    child: &RunId,
    resource: i64,
) -> Result<Map<String, Value>, StepError> {
    let (r, c) = (runner.clone(), child.clone());
    blocking(move || {
        let items = r
            .items(
                &c,
                &ItemFilter {
                    resource: Some(resource),
                    ..ItemFilter::default()
                },
                None,
                10_000,
            )
            .map_err(|e| StepError::transient(format!("the sub-flow's items: {e}")))?;
        let mut out = Map::new();
        let mut failed = Vec::new();
        for i in items.iter().filter(|i| i.shard.is_empty()) {
            match ItemState::parse(&i.state) {
                Some(ItemState::Done | ItemState::Cached) => {
                    let v = r
                        .item_values(&c, i.id)
                        .map(|v| v["outputs"].clone())
                        .unwrap_or(Value::Null);
                    out.insert(i.node.clone(), v);
                }
                Some(ItemState::Failed) => failed.push(Value::String(i.node.clone())),
                _ => {}
            }
        }
        out.insert("@failed".into(), Value::Array(failed));
        Ok(out)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_parts() {
        assert_eq!(kind_port("audio"), "audio");
        assert_eq!(kind_port("mailbox"), "email");
        assert_eq!(kind_port("sequence"), "image");
        assert_eq!(kind_port("archive"), "other");
        let v = json!({"speakers": [{"name": "Ali"}], "n": 2});
        assert_eq!(pick(&v, "/speakers/0/name"), json!("Ali"));
        assert_eq!(pick(&v, "n"), json!(2));
        assert_eq!(pick(&v, ""), v);
        assert_eq!(pick(&v, "/nope"), Value::Null);
        let ins: Inputs = [("b".to_string(), json!(2)), ("d".to_string(), json!(4))].into();
        assert_eq!(merged(&ins), (json!(2), vec![json!(2), json!(4)]));
        assert_eq!(merged(&Inputs::new()), (Value::Null, vec![]));
    }

    #[test]
    fn the_first_case_wins_and_calls_back_are_found() {
        let p = |v: Value| -> Predicate { serde_json::from_value(v).unwrap() };
        let cases = [
            p(json!({"op": "kind", "any": ["video"]})),
            p(json!({"op": "always"})),
        ];
        assert_eq!(first_case(&cases, |c| *c == Predicate::Always), 2);
        assert_eq!(first_case(&[], |_| true), 0);
        let calls = |f: &str| -> Vec<String> {
            match f {
                "a" => vec!["b".into()],
                "b" => vec!["c".into()],
                "c" => vec!["a".into()],
                _ => vec![],
            }
        };
        assert!(calls_reach(&calls, "b", "a"));
        assert!(!calls_reach(&calls, "x", "a"));
    }
}
