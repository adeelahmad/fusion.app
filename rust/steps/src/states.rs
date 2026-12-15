//! `flow.states` (*State machine*, ADR-106): runs an Amazon States Language definition, kept exactly as AWS Step
//! Functions writes it, as one control node. The interpreter is fusion-states; this is its host here:
//!
//! - its place is the item's checkpoint, saved after every transition, so a paused, stopped or crashed run takes up
//!   at the state it was in (a Task that was running then runs again);
//! - each Task runs as a nested run on the same resource, named by its `Resource`:
//!   - `fusion:step:<kind>`: that step; `Parameters` fields named after its input ports feed them, the rest are its
//!     params, and the result is its outputs by port;
//!   - `fusion:flow:<id>`: a saved flow, handed the input as Loop input's `value`; the result is its Loop result;
//!   - `fusion:function:<name>`, a Lambda function ARN, or `arn:aws:states:::lambda:invoke`: a local function
//!     (`function.invoke`), or AWS Lambda through the aws plugin when there's no local runner;
//!   - `arn:aws:states:::<service>:<action>`: the aws plugin's `plugin.aws.<service>_<action>` node.
//! - A resource that maps to nothing here is refused before anything runs.
//! - A failed Fusion step is `States.TaskFailed` (the cause names its kind); a function keeps its own error name.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use fusion_states::run::{Execution, Host, Options, Outcome, Stop, TaskCall, TaskFault};
use fusion_states::{AslError, Machine};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::control::run_nested;
use crate::loops::round_result;

pub const KIND: &str = "flow.states";
/// The step a local function runs with (unit 4).
pub const FUNCTION_STEP: &str = "function.invoke";
/// The aws plugin's Lambda node.
pub const AWS_LAMBDA_STEP: &str = "plugin.aws.lambda_invoke";
/// Where `.asl.json` files live, under the home.
pub const STATES_DIR: &str = "flows/states";
/// The prefix of the flows made for `fusion:step:` Tasks (in the runner only, never saved or listed).
pub const TASK_FLOW_PREFIX: &str = "states-task-";

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(States::new())]
}

/// What a Task's `Resource` runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A step: its kind, params fixed by the resource, the input port the whole input goes to (else by field), and
    /// how the result is wrapped.
    Step {
        kind: String,
        fixed: Map<String, Value>,
        whole_to: Option<String>,
        result_port: Option<String>,
        wrap: Wrap,
    },
    Flow(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    None,
    /// As `arn:aws:states:::lambda:invoke` answers: `{"Payload": ..., "StatusCode": 200, "ExecutedVersion": "$LATEST"}`.
    LambdaInvoke,
}

/// `PascalCase` (or camelCase) to snake_case: `PutObject` → `put_object`, `FunctionName` → `function_name`.
pub fn snake(s: &str) -> String {
    let mut out = String::new();
    let cs: Vec<char> = s.chars().collect();
    for (i, c) in cs.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower =
                i > 0 && (cs[i - 1].is_ascii_lowercase() || cs[i - 1].is_ascii_digit());
            let next_lower = cs.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if i > 0 && (prev_lower || (next_lower && cs[i - 1].is_ascii_uppercase())) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if *c == '-' {
            out.push('_');
        } else {
            out.push(*c);
        }
    }
    out
}

/// The integration pattern that waits for the Task's token to come back (`task_tokens`).
pub const WAIT_FOR_TOKEN: &str = ".waitForTaskToken";

/// Whether a Task's resource waits for its token after its work.
pub fn waits_for_token(resource: &str) -> bool {
    resource.ends_with(WAIT_FOR_TOKEN)
}

/// What a resource runs, given which step kinds this place has; an error says why it can't run here.
pub fn resolve(resource: &str, has: &dyn Fn(&str) -> bool) -> Result<Target, String> {
    if let Some(inner) = resource.strip_suffix(WAIT_FOR_TOKEN) {
        if inner.starts_with("fusion:") {
            return resolve(inner, has);
        }
        if !inner.starts_with("arn:aws:states:::") {
            return Err(format!(
                "'{resource}': only arn:aws:states:::<service>:<action> and fusion: resources wait for a task token"
            ));
        }
    }
    let step = |kind: &str| Target::Step {
        kind: kind.to_string(),
        fixed: Map::new(),
        whole_to: None,
        result_port: None,
        wrap: Wrap::None,
    };
    if let Some(kind) = resource.strip_prefix("fusion:step:") {
        if kind == KIND {
            return Err(
                "a state machine can't run flow.states as a Task; use a Parallel or Map".into(),
            );
        }
        return if has(kind) {
            Ok(step(kind))
        } else {
            Err(format!(
                "there's no step '{kind}' here (is its plugin installed and on?)"
            ))
        };
    }
    if let Some(id) = resource.strip_prefix("fusion:flow:") {
        if id.is_empty() {
            return Err("name the flow after fusion:flow:".into());
        }
        return Ok(Target::Flow(id.to_string()));
    }
    let function = |name: &str, wrap: Wrap| -> Result<Target, String> {
        let (kind, fixed_key, whole, result) = if has(FUNCTION_STEP) {
            (FUNCTION_STEP, "function", "payload", "result")
        } else if has(AWS_LAMBDA_STEP) {
            (AWS_LAMBDA_STEP, "function_name", "payload", "payload")
        } else {
            return Err(format!(
                "nothing here runs functions: set up local functions (Workflows › Functions) or the AWS plugin for '{name}'"
            ));
        };
        let mut fixed = Map::new();
        if !name.is_empty() {
            fixed.insert(fixed_key.into(), json!(name));
        }
        Ok(Target::Step {
            kind: kind.to_string(),
            fixed,
            whole_to: Some(whole.into()),
            result_port: Some(result.into()),
            wrap,
        })
    };
    if let Some(name) = resource.strip_prefix("fusion:function:") {
        if name.is_empty() {
            return Err("name the function after fusion:function:".into());
        }
        return function(name, Wrap::None);
    }
    if let Some(rest) = resource.strip_prefix("arn:aws:lambda:") {
        // arn:aws:lambda:<region>:<account>:function:<name>[:qualifier]
        let parts: Vec<&str> = rest.splitn(4, ':').collect();
        return match parts.as_slice() {
            [_, _, "function", name] if !name.is_empty() => function(name, Wrap::None),
            _ => Err(format!("'{resource}' isn't a Lambda function ARN")),
        };
    }
    if let Some(rest) = resource.strip_prefix("arn:aws:states:::") {
        // the integration pattern: .sync runs to its end anyway; .waitForTaskToken waits afterwards (Host::task)
        let rest = match rest.rsplit_once('.') {
            Some((r, p)) if p == "sync" || p == "waitForTaskToken" || p.starts_with("sync:") => r,
            _ => rest,
        };
        if rest == "lambda:invoke" {
            return function("", Wrap::LambdaInvoke);
        }
        let Some((service, action)) = rest.split_once(':') else {
            return Err(format!(
                "'{resource}' isn't a service integration (arn:aws:states:::<service>:<action>)"
            ));
        };
        let kind = format!("plugin.aws.{}_{}", snake(service), snake(action));
        return if has(&kind) {
            Ok(step(&kind))
        } else {
            Err(format!(
                "'{resource}' needs the AWS plugin's node {kind}, which isn't here (set up the AWS plugin)"
            ))
        };
    }
    Err(format!(
        "'{resource}' isn't a resource Fusion runs (fusion:step:<kind>, fusion:flow:<id>, fusion:function:<name>, \
         a Lambda ARN or arn:aws:states:::<service>:<action>)"
    ))
}

/// `flow.states`
pub struct States {
    spec: StepSpec,
}

impl States {
    fn new() -> States {
        States {
            spec: StepSpec::new(KIND, 1, Class::Io)
                .title("State machine")
                .doc(
                    "Runs an Amazon States Language state machine (AWS Step Functions' format, JSONPath or JSONata) as \
                     it is written: Pass, Task, Choice, Wait, Succeed, Fail, Parallel and Map (inline or Distributed), with Retry, Catch, \
                     variables and the intrinsic functions. Tasks run Fusion steps (fusion:step:<kind>), flows \
                     (fusion:flow:<id>) and functions. Its place is kept after every state, so a stopped run takes up \
                     where it was. Paste the definition, or name an .asl.json file in flows/states.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("input", PortType::Json).optional().doc("the execution's input (JSON); {} when nothing is connected"))
                .output(Port::new("output", PortType::Json).doc("what the machine ended with"))
                .output(Port::new("status", PortType::Json).doc("SUCCEEDED or FAILED"))
                .output(Port::new("error", PortType::Json).doc("the error's name when it failed"))
                .output(Port::new("cause", PortType::Json).doc("what went wrong when it failed"))
                .params(json!({"type": "object", "properties": {
                    "definition": {"title": "Definition", "format": "json",
                                   "description": "the state machine (ASL JSON, as Step Functions writes it); or leave empty and name a file"},
                    "file": {"type": "string", "title": "File",
                             "description": "an .asl.json file in the home's flows/states folder"},
                    "input": {"title": "Test input", "format": "json", "description": "the input when nothing is connected to `input`"},
                    "on_fail": {"enum": ["fail", "output"], "default": "fail", "title": "When the machine fails",
                                "description": "fail: the node fails with the machine's error; output: it puts out status FAILED with error and cause"},
                    "max_transitions": {"type": "integer", "minimum": 1, "maximum": 1_000_000, "default": 25_000,
                                        "title": "Most transitions",
                                        "description": "a safety cap on states run, so a loop can't go on for ever"}}}))
                .memo(false),
        }
    }
}

/// The definition the node names: its own, or its file's.
pub fn definition(params: &Value, home: Option<PathBuf>) -> Result<(Value, String), String> {
    match params.get("definition") {
        Some(Value::Object(_)) => return Ok((params["definition"].clone(), "inline".into())),
        Some(Value::String(t)) if !t.trim().is_empty() => {
            return serde_json::from_str(t)
                .map(|v| (v, "inline".into()))
                .map_err(|e| format!("the definition isn't JSON: {e}"));
        }
        _ => {}
    }
    let file = params
        .get("file")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if file.is_empty() {
        return Err("paste a state machine (definition) or name its file (file)".into());
    }
    if file.contains('/') || file.contains('\\') || file.starts_with('.') {
        return Err(format!(
            "'{file}': name a file in flows/states, without folders"
        ));
    }
    let name = if file.ends_with(".json") {
        file.to_string()
    } else {
        format!("{file}.asl.json")
    };
    let home = home.ok_or("there's no home folder here to read flows/states from")?;
    let path = home.join(STATES_DIR).join(&name);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text)
        .map(|v| (v, name))
        .map_err(|e| format!("{}: not JSON: {e}", path.display()))
}

/// Reads and checks a definition against the steps this runner has.
pub fn check(def: &Value) -> Result<Machine, Vec<String>> {
    let runner = fusion_flow::runner();
    let has = |kind: &str| {
        runner
            .as_ref()
            .is_some_and(|r| r.catalog().get(kind).is_some())
    };
    fusion_states::parse(def, &|res: &str| match resolve(res, &has)? {
        Target::Flow(id) if runner.as_ref().is_some_and(|r| r.flow(&id).is_none()) => {
            Err(format!("there's no workflow '{id}' here"))
        }
        _ => Ok(()),
    })
}

fn short_hash(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(v.to_string().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct StepHost<'c, 'a> {
    ctx: &'c StepCtx<'a>,
    hash: String,
    /// A save the engine refused (a pause): handed back as it is.
    refused: Mutex<Option<StepError>>,
}

fn task_failed(kind: &str, message: &str) -> TaskFault {
    TaskFault::Error(AslError::new(
        fusion_states::error::names::TASK_FAILED,
        json!({"kind": kind, "message": message}).to_string(),
    ))
}

impl StepHost<'_, '_> {
    /// The flow that runs one step on its input: `in` (Loop input) → a pick per fed port → the step.
    fn task_flow(
        &self,
        kind: &str,
        params: &Map<String, Value>,
        ports: &[String],
    ) -> Result<String, TaskFault> {
        let runner = fusion_flow::runner()
            .ok_or_else(|| task_failed("runner", "the flow runner isn't running here"))?;
        let key = json!({"kind": kind, "params": params, "ports": ports});
        let id = format!("{TASK_FLOW_PREFIX}{}", short_hash(&key));
        if runner.flow(&id).is_some() {
            return Ok(id);
        }
        let mut nodes = vec![json!({"id": "in", "step": fusion_flow::INPUT_STEP})];
        let mut edges = Vec::new();
        for p in ports {
            let pick = format!("p_{}", nodes.len());
            nodes.push(json!({"id": pick, "step": "control.pick", "params": {"path": format!("/{}", p.replace('~', "~0").replace('/', "~1"))}}));
            edges.push(json!({"from": "in.value", "to": format!("{pick}.value")}));
            edges.push(json!({"from": format!("{pick}.value"), "to": format!("task.{p}")}));
        }
        nodes.push(json!({"id": "task", "step": kind, "params": params}));
        let flow: fusion_flow::Flow = serde_json::from_value(json!({
            "format": 1, "id": id, "title": format!("State machine task: {kind}"), "nodes": nodes, "edges": edges}))
        .map_err(|e| task_failed("params", &format!("the task's flow: {e}")))?;
        runner.put_flow(flow).map_err(|ps| {
            let why: Vec<String> = ps.iter().map(ToString::to_string).collect();
            task_failed(
                "params",
                &format!("{kind} can't run with these Parameters: {}", why.join("; ")),
            )
        })?;
        Ok(id)
    }

    /// The failed node's error kind and message, from the nested run's trace.
    async fn why(&self, run: &fusion_flow::RunId, node: &str) -> (String, String) {
        let Some(runner) = fusion_flow::runner() else {
            return ("flow".into(), "it failed".into());
        };
        let (run, node, resource) = (run.clone(), node.to_string(), self.ctx.resource.id);
        tokio::task::spawn_blocking(move || {
            let t = runner.trace(&run, Some(resource), 5000).unwrap_or_default();
            t["spans"]
                .as_array()
                .and_then(|spans| {
                    spans
                        .iter()
                        .rev()
                        .find(|s| s["node"] == json!(node) && s["state"] == json!("failed"))
                        .map(|s| {
                            (
                                s["kind"].as_str().unwrap_or("failed").to_string(),
                                s["error"].as_str().unwrap_or("it failed").to_string(),
                            )
                        })
                })
                .unwrap_or_else(|| ("flow".into(), format!("its run {} failed", run.as_str())))
        })
        .await
        .unwrap_or_else(|e| ("crash".into(), e.to_string()))
    }
}

#[async_trait::async_trait]
impl Host for StepHost<'_, '_> {
    async fn task(&self, call: TaskCall, cancel: CancellationToken) -> Result<Value, TaskFault> {
        if !waits_for_token(&call.resource) {
            return self.work(call, cancel).await;
        }
        // waiting starts before the work, which may hand the token back while it runs
        let ticket =
            crate::task_tokens::open(&call.token, &call.state, &call.resource, call.heartbeat);
        let state = call.state.clone();
        self.work(call, cancel.clone()).await?;
        self.ctx.log(
            "info",
            &format!("task {state}: waiting for its token to come back"),
            json!({"state": state}),
        );
        match ticket.wait(&cancel).await {
            Ok(v) => Ok(v),
            Err(crate::task_tokens::Ended::Cancelled) => Err(TaskFault::Cancelled),
            Err(crate::task_tokens::Ended::Failed(e)) => Err(TaskFault::Error(e)),
        }
    }

    fn save(&self, state: &Value) -> Result<(), String> {
        self.keep(state)
    }

    fn log(&self, event: &str, fields: Value) {
        self.note(event, fields);
    }
}

impl StepHost<'_, '_> {
    /// The Task's own work: what its resource names.
    async fn work(&self, call: TaskCall, cancel: CancellationToken) -> Result<Value, TaskFault> {
        let runner = fusion_flow::runner()
            .ok_or_else(|| task_failed("runner", "the flow runner isn't running here"))?;
        let has = |kind: &str| runner.catalog().get(kind).is_some();
        let target = resolve(&call.resource, &has).map_err(|e| task_failed("params", &e))?;
        self.ctx.log(
            "info",
            &format!("task {}: {}", call.state, call.resource),
            json!({"state": call.state, "retry": call.retry}),
        );
        match target {
            Target::Flow(id) => {
                let n = run_nested(
                    self.ctx,
                    &id,
                    Some(json!({"value": call.input, "index": 0})),
                    &cancel,
                )
                .await
                .map_err(|e| fault(&e))?;
                if n.state != "done" || !n.failed.is_empty() {
                    let (kind, msg) = match n.failed.first() {
                        Some(node) => self.why(&n.run, node).await,
                        None => (
                            "flow".into(),
                            n.error
                                .unwrap_or_else(|| format!("its run ended {}", n.state)),
                        ),
                    };
                    return Err(task_failed(&kind, &format!("'{id}': {msg}")));
                }
                let body: Vec<(String, String)> = runner
                    .flow(&id)
                    .map(|f| {
                        f.nodes
                            .iter()
                            .map(|n| (n.id.clone(), n.step.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(round_result(&body, &n.values).0)
            }
            Target::Step {
                kind,
                fixed,
                whole_to,
                result_port,
                wrap,
            } => {
                let Some(step) = runner.catalog().get(&kind).cloned() else {
                    return Err(task_failed(
                        "params",
                        &format!("there's no step '{kind}' here"),
                    ));
                };
                let spec = step.spec();
                let mut params = fixed.clone();
                let mut fed: Map<String, Value> = Map::new();
                let mut input = call.input.clone();
                if wrap == Wrap::LambdaInvoke {
                    // Parameters: {FunctionName, Payload}
                    let name = input
                        .get("FunctionName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if name.is_empty() {
                        return Err(task_failed(
                            "params",
                            "lambda:invoke needs Parameters.FunctionName",
                        ));
                    }
                    let fname = name
                        .rsplit_once(":function:")
                        .map_or(name.as_str(), |(_, n)| n)
                        .to_string();
                    let key = if kind == FUNCTION_STEP {
                        "function"
                    } else {
                        "function_name"
                    };
                    params.insert(key.into(), json!(fname));
                    input = input.get("Payload").cloned().unwrap_or(json!({}));
                }
                match &whole_to {
                    Some(port) => {
                        fed.insert(port.clone(), input);
                    }
                    None => match input {
                        Value::Object(o) => {
                            for (k, v) in o {
                                if spec.find_input(&k).is_some() {
                                    fed.insert(k, v);
                                } else {
                                    params.insert(k, v);
                                }
                            }
                        }
                        Value::Null => {}
                        other => {
                            return Err(task_failed(
                                "params",
                                &format!(
                                    "{kind} needs its Parameters as an object (port and param names), not {other}"
                                ),
                            ));
                        }
                    },
                }
                let ports: Vec<String> = fed.keys().cloned().collect();
                let id = self.task_flow(&kind, &params, &ports)?;
                let n = run_nested(
                    self.ctx,
                    &id,
                    Some(json!({"value": Value::Object(fed), "index": 0})),
                    &cancel,
                )
                .await
                .map_err(|e| fault(&e))?;
                if n.state != "done" || !n.failed.is_empty() {
                    let (k, msg) = match n.failed.first() {
                        Some(node) => self.why(&n.run, node).await,
                        None => (
                            "flow".into(),
                            n.error
                                .unwrap_or_else(|| format!("its run ended {}", n.state)),
                        ),
                    };
                    if whole_to.is_some() {
                        // a function keeps its own error name (Lambda's errorType)
                        let name = if k.is_empty() || k == "flow" {
                            "Lambda.Unknown".to_string()
                        } else {
                            k
                        };
                        return Err(TaskFault::Error(AslError::new(
                            name.clone(),
                            json!({"errorType": name, "errorMessage": msg}).to_string(),
                        )));
                    }
                    if k == "timeout" {
                        return Err(TaskFault::Error(AslError::new(
                            fusion_states::error::names::TIMEOUT,
                            msg,
                        )));
                    }
                    return Err(task_failed(&k, &msg));
                }
                let outs = n.values.get("task").cloned().unwrap_or(Value::Null);
                let result = match &result_port {
                    Some(p) => outs.get(p).cloned().unwrap_or(Value::Null),
                    None => outs,
                };
                Ok(match wrap {
                    Wrap::None => result,
                    Wrap::LambdaInvoke => {
                        json!({"Payload": result, "StatusCode": 200, "ExecutedVersion": "$LATEST"})
                    }
                })
            }
        }
    }

    fn keep(&self, state: &Value) -> Result<(), String> {
        match self
            .ctx
            .checkpoint
            .save(&json!({"asl": self.hash, "execution": state}))
        {
            Ok(()) => Ok(()),
            Err(e) => {
                let msg = e.message.clone();
                if let Ok(mut r) = self.refused.lock() {
                    *r = Some(e);
                }
                Err(msg)
            }
        }
    }

    fn note(&self, event: &str, fields: Value) {
        let level = if event == "state.failed" {
            "warn"
        } else {
            "debug"
        };
        let msg = match fields.get("state").and_then(Value::as_str) {
            Some(s) => format!("{event}: {s}"),
            None => event.to_string(),
        };
        self.ctx.log(level, &msg, fields);
    }
}

fn fault(e: &StepError) -> TaskFault {
    if matches!(e.class, fusion_flow::FailureClass::Cancelled) {
        TaskFault::Cancelled
    } else {
        task_failed(&e.kind, &e.message)
    }
}

#[async_trait::async_trait]
impl Step for States {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let home = crate::app_of(ctx.env).map(|a| fusion_reads::api::home(&a.api));
        let (def, name) = definition(ctx.params, home)
            .map_err(|e| StepError::permanent(e).with_kind("params"))?;
        let machine = check(&def).map_err(|ps| {
            StepError::permanent(format!("the state machine has problems: {}", ps.join("; ")))
                .with_kind("definition")
        })?;
        let input = match inputs.get("input") {
            Some(Value::Null) | None => ctx
                .params
                .get("input")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or(json!({})),
            Some(v) => v.clone(),
        };
        let hash = short_hash(&def);
        // taken up from the checkpoint only when it's the same definition
        let resume = ctx
            .checkpoint
            .load()
            .filter(|c| c["asl"] == json!(hash))
            .map(|c| c["execution"].clone());
        if resume.is_some() {
            ctx.log("info", "state machine: taking up where it was", json!({}));
        }
        let opts = Options {
            execution_id: format!("fusion:execution:{}:{}", ctx.run.as_str(), ctx.item),
            execution_name: format!("{}-{}", ctx.run.as_str(), ctx.item),
            state_machine_id: format!("fusion:stateMachine:{name}"),
            state_machine_name: name,
            max_transitions: ctx
                .params
                .get("max_transitions")
                .and_then(Value::as_u64)
                .unwrap_or(fusion_states::run::MOST_TRANSITIONS),
        };
        let host = StepHost {
            ctx: &ctx,
            hash,
            refused: Mutex::new(None),
        };
        let outcome = Execution::new(&machine, &host, input, resume, opts)
            .run(ctx.cancel.clone())
            .await;
        let to_output = ctx.params.get("on_fail").and_then(Value::as_str) == Some("output");
        match outcome {
            Ok(Outcome::Succeeded(v)) => Ok(StepOutputs::default()
                .value("output", v)
                .value("status", json!("SUCCEEDED"))
                .value("error", Value::Null)
                .value("cause", Value::Null)),
            Ok(Outcome::Failed(e)) if to_output => Ok(StepOutputs::default()
                .value("output", Value::Null)
                .value("status", json!("FAILED"))
                .value("error", json!(e.error))
                .value("cause", json!(e.cause))),
            Ok(Outcome::Failed(e)) => {
                let kind = if e.error.is_empty() {
                    "failed".to_string()
                } else {
                    e.error.clone()
                };
                Err(StepError::permanent(format!("the state machine failed: {e}")).with_kind(kind))
            }
            Err(Stop::Cancelled) => Err(StepError::cancelled()),
            Err(Stop::Save(msg)) => Err(host
                .refused
                .lock()
                .ok()
                .and_then(|mut r| r.take())
                .unwrap_or_else(|| {
                    StepError::transient(format!(
                        "the state machine's place couldn't be kept: {msg}"
                    ))
                })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_map_to_steps_flows_and_functions() {
        let has = |k: &str| {
            matches!(
                k,
                "image.ocr" | "function.invoke" | "plugin.aws.s3_put_object" | "control.pick"
            )
        };
        let kind = |r: &str| match resolve(r, &has) {
            Ok(Target::Step { kind, fixed, .. }) => format!("{kind} {}", Value::Object(fixed)),
            Ok(Target::Flow(id)) => format!("flow {id}"),
            Err(e) => format!("error {e}"),
        };
        assert_eq!(kind("fusion:step:image.ocr"), "image.ocr {}");
        assert!(kind("fusion:step:nope").starts_with("error there's no step 'nope'"));
        assert!(kind("fusion:step:flow.states").starts_with("error"));
        assert_eq!(kind("fusion:flow:my-flow"), "flow my-flow");
        assert_eq!(
            kind("fusion:function:resize"),
            "function.invoke {\"function\":\"resize\"}"
        );
        assert_eq!(
            kind("arn:aws:lambda:us-east-1:123456789012:function:resize:prod"),
            "function.invoke {\"function\":\"resize:prod\"}"
        );
        assert_eq!(kind("arn:aws:states:::lambda:invoke"), "function.invoke {}");
        assert_eq!(
            kind("arn:aws:states:::s3:putObject"),
            "plugin.aws.s3_put_object {}"
        );
        assert!(
            kind("arn:aws:states:::sqs:sendMessage.waitForTaskToken")
                .contains("set up the AWS plugin")
        );
        assert_eq!(
            kind("arn:aws:states:::s3:putObject.waitForTaskToken"),
            "plugin.aws.s3_put_object {}"
        );
        assert_eq!(
            kind("arn:aws:states:::lambda:invoke.waitForTaskToken"),
            "function.invoke {}"
        );
        assert_eq!(
            kind("fusion:step:image.ocr.waitForTaskToken"),
            "image.ocr {}"
        );
        assert_eq!(
            kind("fusion:flow:ask-a-person.waitForTaskToken"),
            "flow ask-a-person"
        );
        assert!(
            kind("arn:aws:lambda:us-east-1:1:function:f.waitForTaskToken").starts_with("error")
        );
        assert!(
            waits_for_token("fusion:flow:x.waitForTaskToken") && !waits_for_token("fusion:flow:x")
        );
        assert!(kind("arn:aws:states:::sqs:sendMessage").contains("set up the AWS plugin"));
        assert!(kind("https://example.com").starts_with("error"));
        let none = |_: &str| false;
        assert!(resolve("fusion:function:x", &none).is_err());
        let aws = |k: &str| k == AWS_LAMBDA_STEP;
        assert!(
            matches!(resolve("fusion:function:x", &aws), Ok(Target::Step { kind, .. }) if kind == AWS_LAMBDA_STEP)
        );
    }

    #[test]
    fn names_turn_snake_case() {
        assert_eq!(snake("PutObject"), "put_object");
        assert_eq!(snake("putObject"), "put_object");
        assert_eq!(snake("FunctionName"), "function_name");
        assert_eq!(snake("startExecution"), "start_execution");
        assert_eq!(snake("SSEKMSKeyId"), "ssekms_key_id");
        assert_eq!(snake("dynamodb"), "dynamodb");
    }

    #[test]
    fn definitions_come_inline_or_from_a_file() -> Result<(), String> {
        let (d, n) = definition(&json!({"definition": {"StartAt": "A"}}), None)?;
        assert_eq!((d, n.as_str()), (json!({"StartAt": "A"}), "inline"));
        let (d, _) = definition(&json!({"definition": "{\"StartAt\": \"B\"}"}), None)?;
        assert_eq!(d, json!({"StartAt": "B"}));
        assert!(definition(&json!({}), None).is_err());
        assert!(definition(&json!({"file": "../x"}), None).is_err());
        let home = PathBuf::from(std::env::var("TMPDIR").unwrap_or_else(|_| ".".into()))
            .join(format!("states-{}", std::process::id()));
        std::fs::create_dir_all(home.join(STATES_DIR)).map_err(|e| e.to_string())?;
        std::fs::write(
            home.join(STATES_DIR).join("hello.asl.json"),
            "{\"StartAt\": \"H\"}",
        )
        .map_err(|e| e.to_string())?;
        let (d, n) = definition(&json!({"file": "hello"}), Some(home.clone()))?;
        assert_eq!((d, n.as_str()), (json!({"StartAt": "H"}), "hello.asl.json"));
        std::fs::remove_dir_all(&home).map_err(|e| e.to_string())?;
        Ok(())
    }
}
