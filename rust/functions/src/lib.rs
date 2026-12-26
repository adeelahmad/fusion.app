//! Fusion's functions (ADR-106, ADR-114): an AWS Lambda handler, unchanged, run on the owner's own machines.
//!
//! A function is a folder (`<home>/functions/<name>/`: `function.json` and `code/`, [`store`]). It runs in a
//! sandbox (ADR-100: here or on a node) made from AWS's own Lambda base image for its runtime ([`runtimes`], pinned
//! by digest), with the code at `/var/task` and AWS's Runtime Interface Emulator in front of the runtime, so the
//! handler sees what it sees on Lambda: the event, a context, the same environment variables, the same error shape.
//!
//! The first invocation starts the sandbox (a cold start); it then stays warm for the next ones until it's idle for
//! the function's `idle_s` ([`pool`]). One sandbox serves one invocation at a time, as a Lambda execution
//! environment does; a function may have several (`concurrency`), and the rest wait their turn.
//!
//! What a handler raises comes back as [`FnError`] with Lambda's own `errorType` (`ValueError`,
//! `Runtime.ExitError`, `Sandbox.Timedout`, …): Step Functions' `Retry`/`Catch` (flow.states) match on it.

pub mod layers;
pub mod outside;
pub mod pool;
pub mod runtimes;
pub mod store;
mod wire;

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use pool::{Layout, Pool};
pub use store::{Function, Net};

/// How an invocation failed, as Lambda says it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FnError {
    /// Lambda's `errorType`: the exception's class (`ValueError`), `Runtime.ExitError`, `Sandbox.Timedout`, or
    /// Fusion's own `Lambda.ServiceException` (the sandbox couldn't run it) and `Lambda.ResourceNotFoundException`
    /// (no such function).
    pub error_type: String,
    pub error_message: String,
    #[serde(default)]
    pub stack_trace: Vec<String>,
    /// What the function printed during the invocation (on this machine; empty on a node).
    #[serde(default)]
    pub logs: String,
}

impl FnError {
    pub fn new(error_type: impl Into<String>, message: impl Into<String>) -> FnError {
        FnError {
            error_type: error_type.into(),
            error_message: message.into(),
            ..FnError::default()
        }
    }

    /// The sandbox couldn't run the function (no sandbox, the image didn't come, the VM didn't start).
    pub fn service(message: impl Into<String>) -> FnError {
        FnError::new(SERVICE, message)
    }

    /// The error as Lambda's API returns it (`errorType`, `errorMessage`, `stackTrace`).
    pub fn to_lambda(&self) -> Value {
        let mut v = serde_json::json!({
            "errorType": self.error_type,
            "errorMessage": self.error_message,
        });
        if !self.stack_trace.is_empty() {
            v["stackTrace"] = Value::from(self.stack_trace.clone());
        }
        v
    }
}

impl std::fmt::Display for FnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.error_type, self.error_message)
    }
}

/// Fusion couldn't run the function.
pub const SERVICE: &str = "Lambda.ServiceException";
/// There's no function of that name.
pub const NOT_FOUND: &str = "Lambda.ResourceNotFoundException";
/// The function ran past its time limit (what Step Functions reports for a Lambda timeout).
pub const TIMED_OUT: &str = "Sandbox.Timedout";

/// A finished invocation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Invoked {
    /// What the handler returned (JSON; text that isn't JSON comes as a string).
    pub result: Value,
    /// What it printed meanwhile (the emulator's START/END/REPORT lines too), on this machine.
    pub logs: String,
    pub duration_ms: u64,
    /// The sandbox was started for it.
    pub cold: bool,
}

/// Runs the function `name` (a `:qualifier` such as `:$LATEST` is accepted and ignored: a function here has one
/// version) with `payload`, in the shared [`Pool`].
pub async fn invoke(home: &Path, name: &str, payload: &Value) -> Result<Invoked, FnError> {
    Pool::shared().invoke(home, name, payload).await
}

/// [`invoke`] from code that isn't async (the API's handlers, the command line): it runs on the sandboxes' own
/// runtime and this thread waits.
pub fn invoke_blocking(home: &Path, name: &str, payload: &Value) -> Result<Invoked, FnError> {
    let (home, name, payload) = (home.to_path_buf(), name.to_string(), payload.clone());
    pool::on_background(async move { invoke(&home, &name, &payload).await })
        .unwrap_or_else(|| Err(FnError::service("the function's runner stopped")))
}

/// How long Lambda waits before it runs a failed `Event` invocation again: a minute, then two.
pub const EVENT_WAITS: [Duration; 2] = [Duration::from_secs(60), Duration::from_secs(120)];

/// Starts [`invoke`] and doesn't wait (Lambda's `Event` invocation): what it returns or raises goes only to its logs,
/// and a failure is run again up to the function's `event_retries` times ([`Pool::event`]). The ones waiting are kept
/// in memory only: closing Fusion drops them.
pub fn invoke_later(home: &Path, name: &str, payload: &Value) {
    let (home, name, payload) = (home.to_path_buf(), name.to_string(), payload.clone());
    pool::spawn_background(async move {
        let _ = Pool::shared()
            .event(&home, &name, &payload, &EVENT_WAITS)
            .await;
    });
}

/// Stops the function's warm sandboxes, if it has any (from code that isn't async).
pub fn stop_blocking(home: &Path, name: &str) {
    let (home, name) = (home.to_path_buf(), name.to_string());
    let _ = pool::on_background(async move { Pool::shared().stop(&home, &name).await });
}

/// The warm sandboxes now for `home`, one entry each: the function's name and how long it has been idle (seconds).
pub fn warm_blocking(home: &Path) -> Vec<(String, u64)> {
    let prefix = format!("{}#", home.display());
    pool::on_background(async move { Pool::shared().warm().await })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, _, idle)| k.strip_prefix(&prefix).map(|n| (n.to_string(), idle)))
        .collect()
}

/// The bare function name from what a caller may give: `name`, `name:qualifier`, or a Lambda function ARN
/// (`arn:aws:lambda:<region>:<account>:function:<name>[:qualifier]`).
pub fn bare_name(given: &str) -> &str {
    let g = given.trim();
    let g = match g.split_once(":function:") {
        Some((head, rest)) if head.starts_with("arn:") => rest,
        _ => g,
    };
    g.split(':').next().unwrap_or(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_bare_from_arns_and_qualifiers() {
        assert_eq!(bare_name("orders"), "orders");
        assert_eq!(bare_name("orders:$LATEST"), "orders");
        assert_eq!(
            bare_name("arn:aws:lambda:eu-west-1:123456789012:function:orders"),
            "orders"
        );
        assert_eq!(
            bare_name("arn:aws:lambda:eu-west-1:123456789012:function:orders:prod"),
            "orders"
        );
    }

    #[test]
    fn errors_read_as_lambdas() {
        let mut e = FnError::new("ValueError", "bad input");
        assert_eq!(e.to_string(), "ValueError: bad input");
        e.stack_trace = vec!["  File \"app.py\"".into()];
        assert_eq!(e.to_lambda()["errorType"], "ValueError");
        assert_eq!(e.to_lambda()["stackTrace"][0], "  File \"app.py\"");
    }
}
