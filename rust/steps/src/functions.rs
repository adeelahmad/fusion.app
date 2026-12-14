//! `function.invoke` (ADR-106, ADR-114): runs one of the owner's functions, an AWS Lambda handler kept in
//! `<home>/functions/<name>/` and run unchanged in a sandbox from AWS's own runtime image (fusion-functions). The
//! input is the event; the output is what the handler returned. A handler's error stops the node with Lambda's
//! `errorType` as the error kind, so a Step Functions `Retry`/`Catch` (flow.states) matches it; with
//! `fail_on_error` off it goes out on `failed` instead and the flow carries on.

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, Readiness, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, StepError};
use fusion_functions::{FnError, NOT_FOUND, SERVICE};
use serde_json::{Value, json};

use crate::app_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Invoke::new())]
}

/// `function.invoke`.
pub struct Invoke {
    spec: StepSpec,
}

impl Default for Invoke {
    fn default() -> Invoke {
        Invoke::new()
    }
}

impl Invoke {
    pub fn new() -> Invoke {
        let spec = StepSpec::new("function.invoke", 1, Class::Cpu)
            .title("Run a function")
            .doc(
                "Runs one of your functions (Workflows › Functions): an AWS Lambda handler, unchanged, in a sandbox \
                 made from AWS's own image for its runtime. The input is the event; `result` is what the handler \
                 returned. The first run starts the sandbox; it stays warm for the next ones. A handler's error stops \
                 the flow with Lambda's error type, or goes out on `failed` when \"Stop the flow when it fails\" is off.",
            )
            .group("control")
            .role(Role::Output)
            .memo(false)
            .input(
                Port::new("payload", PortType::Any)
                    .optional()
                    .doc("the event the handler gets (none: {})"),
            )
            .output(Port::new("result", PortType::Json).doc("what the handler returned"))
            .output(Port::new("logs", PortType::Text).doc("what it printed meanwhile"))
            .output(
                Port::new("failed", PortType::Json)
                    .doc("its error (errorType, errorMessage, stackTrace), when it failed and the flow goes on"),
            )
            .params(json!({
                "type": "object",
                "properties": {
                    "function": {"type": "string", "title": "Function", "format": "function-name",
                                 "description": "The function's name (a Lambda function ARN or name:qualifier works too)."},
                    "fail_on_error": {"type": "boolean", "default": true, "title": "Stop the flow when it fails",
                                      "description": "Off: the error goes out on `failed` and the flow carries on."}
                },
                "required": ["function"]
            }));
        Invoke { spec }
    }
}

/// The node's error for a function's error: the class by who's at fault, the kind Lambda's `errorType`.
pub fn step_error(e: &FnError) -> StepError {
    let message = if e.error_message.is_empty() {
        e.error_type.clone()
    } else {
        e.error_message.clone()
    };
    let base = match e.error_type.as_str() {
        // the sandbox, not the handler: worth trying again
        SERVICE => StepError::transient(message),
        NOT_FOUND => StepError::permanent(message),
        _ => StepError::permanent(message),
    };
    let mut err = base.with_kind(e.error_type.clone());
    let mut detail = e.stack_trace.join("\n");
    if !e.logs.is_empty() {
        if !detail.is_empty() {
            detail.push_str("\n\n");
        }
        detail.push_str(&e.logs);
    }
    err.detail = detail;
    err
}

#[async_trait::async_trait]
impl Step for Invoke {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        if fusion_sandbox::any() {
            Readiness::Ready
        } else {
            Readiness::Blocked("sandbox".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let name = ctx
            .params
            .get("function")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                StepError::permanent("the node needs a function's name").with_kind("params")
            })?
            .to_string();
        let fail_on_error = ctx
            .params
            .get("fail_on_error")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let home = fusion_reads::api::home(&app.api);
        let payload = match inputs.get("payload") {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        };
        match fusion_functions::invoke(&home, &name, &payload).await {
            Ok(done) => Ok(StepOutputs::default()
                .value("result", done.result)
                .value("logs", Value::String(done.logs))
                .value("failed", Value::Null)),
            Err(e) if !fail_on_error && e.error_type != SERVICE => Ok(StepOutputs::default()
                .value("result", Value::Null)
                .value("logs", Value::String(e.logs.clone()))
                .value("failed", e.to_lambda())),
            Err(e) => Err(step_error(&e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_functions_error_keeps_lambdas_type_as_its_kind() {
        let mut e = FnError::new("OrderError", "no such order");
        e.stack_trace = vec!["app.py line 3".into()];
        e.logs = "START RequestId: 1".into();
        let s = step_error(&e);
        assert_eq!(
            (s.kind.as_str(), s.message.as_str()),
            ("OrderError", "no such order")
        );
        assert!(s.detail.contains("app.py line 3") && s.detail.contains("START"));
        assert_eq!(s.class, fusion_flow::FailureClass::Permanent);
        let s = step_error(&FnError::service("the image didn't come"));
        assert_eq!(s.kind, SERVICE);
        assert_eq!(s.class, fusion_flow::FailureClass::Transient);
        assert_eq!(step_error(&FnError::new(NOT_FOUND, "x")).kind, NOT_FOUND);
    }

    #[test]
    fn the_node_says_what_it_needs() {
        let i = Invoke::new();
        assert_eq!(i.spec().kind, "function.invoke");
        assert!(i.spec().find_input("payload").is_some());
        assert!(i.spec().find_output("result").is_some());
    }
}
