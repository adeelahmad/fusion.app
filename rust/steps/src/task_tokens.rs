//! Task tokens (`.waitForTaskToken`, ADR-106 amended): a state machine's Task that waits for someone to call back.
//!
//! The Task's work runs first (it's handed `$$.Task.Token` in its Parameters, to pass on: a message, a function, a
//! person); then the Task waits until the token comes back through `SendTaskSuccess`, `SendTaskFailure` or
//! `SendTaskHeartbeat`, its `TimeoutSeconds` passes, or `HeartbeatSeconds` pass without a heartbeat.
//!
//! - `GET /api/states/tasks`: the Tasks waiting now (`{tasks: [{token, state, resource, since, heartbeat_s}]}`).
//! - `POST /api/states/task-success` `{taskToken, output}`, `POST /api/states/task-failure`
//!   `{taskToken, error, cause}`, `POST /api/states/task-heartbeat` `{taskToken}`: as Step Functions' own calls.
//! - `POST /api/states`: the same three in Step Functions' own protocol (`X-Amz-Target:
//!   AWSStepFunctions.SendTaskSuccess`, JSON 1.0), so an AWS SDK pointed at Fusion (`AWS_ENDPOINT_URL_SFN`) works
//!   unchanged. Other actions answer `UnknownOperationException`.
//!
//! Tokens live in memory only: a run taken up after a restart runs its waiting Task again, with a new token.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_states::AslError;
use fusion_states::error::names;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;

pub const ROUTES: [&str; 5] = [
    "GET /api/states/tasks",
    "POST /api/states/task-success",
    "POST /api/states/task-failure",
    "POST /api/states/task-heartbeat",
    "POST /api/states",
];

/// The most a token or an output may be, as Step Functions limits them.
const MOST_TOKEN: usize = 1024;
const MOST_OUTPUT: usize = 256 * 1024;

type Answer = std::result::Result<Value, AslError>;

struct Waiting {
    answer: Option<oneshot::Sender<Answer>>,
    beat: Arc<Notify>,
    state: String,
    resource: String,
    since: f64,
    heartbeat: Option<Duration>,
}

fn waiting() -> &'static Mutex<HashMap<String, Waiting>> {
    static W: OnceLock<Mutex<HashMap<String, Waiting>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

/// A token being waited for; dropping it forgets the token (a late answer is then refused).
pub struct Ticket {
    token: String,
    answer: Option<oneshot::Receiver<Answer>>,
    beat: Arc<Notify>,
    heartbeat: Option<Duration>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Ok(mut w) = waiting().lock() {
            w.remove(&self.token);
        }
    }
}

/// Starts waiting for `token`, before the Task's work runs (its answer may come while it runs).
pub fn open(token: &str, state: &str, resource: &str, heartbeat: Option<Duration>) -> Ticket {
    let (tx, rx) = oneshot::channel();
    let beat = Arc::new(Notify::new());
    if let Ok(mut w) = waiting().lock() {
        w.insert(
            token.to_string(),
            Waiting {
                answer: Some(tx),
                beat: beat.clone(),
                state: state.to_string(),
                resource: resource.to_string(),
                since: now(),
                heartbeat,
            },
        );
    }
    Ticket {
        token: token.to_string(),
        answer: Some(rx),
        beat,
        heartbeat,
    }
}

/// Why a wait ended without an answer.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Cancelled,
    Failed(AslError),
}

impl Ticket {
    /// Waits for the answer; `HeartbeatSeconds` without a heartbeat (counted from now) is `States.HeartbeatTimeout`.
    pub async fn wait(mut self, cancel: &CancellationToken) -> std::result::Result<Value, Ended> {
        let Some(mut rx) = self.answer.take() else {
            return Err(Ended::Cancelled);
        };
        loop {
            let beat = self.beat.clone();
            let quiet = async {
                match self.heartbeat {
                    Some(h) => tokio::time::sleep(h).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                r = &mut rx => return match r {
                    Ok(Ok(v)) => Ok(v),
                    Ok(Err(e)) => Err(Ended::Failed(e)),
                    Err(_) => Err(Ended::Cancelled),
                },
                () = beat.notified() => {}
                () = quiet => {
                    let h = self.heartbeat.map_or(0.0, |h| h.as_secs_f64());
                    return Err(Ended::Failed(AslError::new(
                        names::HEARTBEAT_TIMEOUT,
                        format!("no heartbeat for {h} s"),
                    )));
                }
                () = cancel.cancelled() => return Err(Ended::Cancelled),
            }
        }
    }
}

fn check_token(token: &str) -> std::result::Result<(), Refused> {
    if token.is_empty() || token.len() > MOST_TOKEN {
        return Err(Refused::invalid_token(
            "taskToken: give the token the Task was handed",
        ));
    }
    Ok(())
}

/// A refused call, named as Step Functions names it.
#[derive(Debug, PartialEq)]
pub struct Refused {
    pub kind: &'static str,
    pub message: String,
}

impl Refused {
    fn gone(token: &str) -> Refused {
        let short: String = token.chars().take(12).collect();
        Refused {
            kind: "TaskDoesNotExist",
            message: format!(
                "no Task is waiting for the token {short}…: it was answered, timed out, or its run ended"
            ),
        }
    }
    fn invalid_token(m: &str) -> Refused {
        Refused {
            kind: "InvalidToken",
            message: m.into(),
        }
    }
    fn invalid_output(m: String) -> Refused {
        Refused {
            kind: "InvalidOutput",
            message: m,
        }
    }
}

fn answer(token: &str, a: Answer) -> std::result::Result<(), Refused> {
    check_token(token)?;
    let tx = waiting()
        .lock()
        .ok()
        .and_then(|mut w| w.get_mut(token).and_then(|t| t.answer.take()));
    match tx.map(|tx| tx.send(a)) {
        Some(Ok(())) => Ok(()),
        _ => Err(Refused::gone(token)),
    }
}

/// `SendTaskSuccess`: `output` is the Task's result.
pub fn success(token: &str, output: Value) -> std::result::Result<(), Refused> {
    if output.to_string().len() > MOST_OUTPUT {
        return Err(Refused::invalid_output(format!(
            "output: at most {} KB",
            MOST_OUTPUT / 1024
        )));
    }
    answer(token, Ok(output))
}

/// `SendTaskFailure`: the Task fails with `error` (else `States.TaskFailed`) and `cause`.
pub fn failure(token: &str, error: &str, cause: &str) -> std::result::Result<(), Refused> {
    let error = if error.is_empty() {
        names::TASK_FAILED
    } else {
        error
    };
    answer(token, Err(AslError::new(error, cause)))
}

/// `SendTaskHeartbeat`: the Task's work is still going.
pub fn heartbeat(token: &str) -> std::result::Result<(), Refused> {
    check_token(token)?;
    let beat = waiting().lock().ok().and_then(|w| {
        w.get(token)
            .filter(|t| t.answer.is_some())
            .map(|t| t.beat.clone())
    });
    match beat {
        Some(b) => {
            b.notify_one();
            Ok(())
        }
        None => Err(Refused::gone(token)),
    }
}

/// The Tasks waiting now, oldest first.
pub fn list() -> Value {
    let mut tasks: Vec<Value> = waiting()
        .lock()
        .map(|w| {
            w.iter()
                .filter(|(_, t)| t.answer.is_some())
                .map(|(token, t)| {
                    json!({"token": token, "state": t.state, "resource": t.resource, "since": t.since,
                           "heartbeat_s": t.heartbeat.map(|h| h.as_secs_f64())})
                })
                .collect()
        })
        .unwrap_or_default();
    tasks.sort_by(|a, b| {
        a["since"]
            .as_f64()
            .partial_cmp(&b["since"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    json!({"tasks": tasks})
}

/// One of the three calls, from its body (Step Functions' field names). `output` may be JSON text, as the AWS API
/// sends it, or JSON itself.
pub fn call(action: &str, body: &Value) -> std::result::Result<(), Refused> {
    let text = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or_default();
    let token = text("taskToken");
    match action {
        "SendTaskSuccess" => {
            let output = match body.get("output") {
                Some(Value::String(s)) => serde_json::from_str(s).map_err(|e| {
                    Refused::invalid_output(format!("output: the text isn't JSON: {e}"))
                })?,
                Some(v) => v.clone(),
                None => {
                    return Err(Refused::invalid_output(
                        "output: give the Task's result".into(),
                    ));
                }
            };
            success(token, output)
        }
        "SendTaskFailure" => failure(token, text("error"), text("cause")),
        "SendTaskHeartbeat" => heartbeat(token),
        other => Err(Refused {
            kind: "UnknownOperationException",
            message: format!(
                "Fusion answers SendTaskSuccess, SendTaskFailure and SendTaskHeartbeat here, not {other}"
            ),
        }),
    }
}

pub fn route(_api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    if route == "GET /api/states/tasks" {
        return Some(Ok(ok(&list())));
    }
    let aws = route == "POST /api/states";
    let action = match route {
        "POST /api/states/task-success" => "SendTaskSuccess".to_string(),
        "POST /api/states/task-failure" => "SendTaskFailure".to_string(),
        "POST /api/states/task-heartbeat" => "SendTaskHeartbeat".to_string(),
        _ => req
            .headers
            .iter()
            .find(|(k, _)| k == "x-amz-target")
            .map(|(_, v)| v.rsplit('.').next().unwrap_or_default().to_string())
            .unwrap_or_default(),
    };
    let body = if req.body.iter().all(u8::is_ascii_whitespace) {
        Ok(json!({}))
    } else {
        serde_json::from_slice::<Value>(&req.body).map_err(|e| Refused {
            kind: "SerializationException",
            message: format!("the body isn't JSON: {e}"),
        })
    };
    let r = body.and_then(|b| call(&action, &b));
    Some(Ok(match (r, aws) {
        (Ok(()), true) => ok(&json!({})),
        (Ok(()), false) => ok(&json!({"ok": true})),
        (Err(e), true) => Reply::Json {
            status: 400,
            body: fusion_resources::model::py_of_json(
                &json!({"__type": e.kind, "message": e.message}),
            ),
        },
        (Err(e), false) => Reply::Json {
            status: if e.kind == "TaskDoesNotExist" {
                404
            } else {
                400
            },
            body: fusion_resources::model::py_of_json(&json!({"error": e.message, "kind": e.kind})),
        },
    }))
}

fn ok(v: &Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_token_answered_ends_the_wait() {
        let t = open("tok-ok", "Ask", "fusion:step:x.waitForTaskToken", None);
        assert!(
            list()["tasks"]
                .as_array()
                .is_some_and(|a| a.iter().any(|t| t["token"] == "tok-ok"))
        );
        assert_eq!(
            call(
                "SendTaskSuccess",
                &json!({"taskToken": "tok-ok", "output": "{\"done\": 1}"})
            ),
            Ok(())
        );
        assert_eq!(
            t.wait(&CancellationToken::new()).await,
            Ok(json!({"done": 1}))
        );
        // answered and gone
        assert_eq!(
            heartbeat("tok-ok").map_err(|e| e.kind),
            Err("TaskDoesNotExist")
        );
        assert_eq!(
            call(
                "SendTaskSuccess",
                &json!({"taskToken": "tok-ok", "output": {}})
            )
            .map_err(|e| e.kind),
            Err("TaskDoesNotExist")
        );
    }

    #[tokio::test]
    async fn failures_heartbeats_and_quiet_tasks() {
        let t = open("tok-fail", "Ask", "r", None);
        assert_eq!(failure("tok-fail", "Order.Rejected", "no stock"), Ok(()));
        assert_eq!(
            t.wait(&CancellationToken::new()).await,
            Err(Ended::Failed(AslError::new("Order.Rejected", "no stock")))
        );

        let t = open("tok-beat", "Ask", "r", Some(Duration::from_millis(300)));
        tokio::spawn(async {
            for _ in 0..4 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let _ = heartbeat("tok-beat");
            }
            let _ = success("tok-beat", json!("late but alive"));
        });
        assert_eq!(
            t.wait(&CancellationToken::new()).await,
            Ok(json!("late but alive"))
        );

        let t = open("tok-quiet", "Ask", "r", Some(Duration::from_millis(100)));
        let quiet = t.wait(&CancellationToken::new()).await;
        assert!(
            matches!(&quiet, Err(Ended::Failed(e)) if e.error == names::HEARTBEAT_TIMEOUT),
            "{quiet:?}"
        );
        assert!(
            !list()["tasks"]
                .as_array()
                .is_some_and(|a| a.iter().any(|t| t["token"] == "tok-quiet"))
        );

        let t = open("tok-stop", "Ask", "r", None);
        let stop = CancellationToken::new();
        stop.cancel();
        assert_eq!(t.wait(&stop).await, Err(Ended::Cancelled));
        assert_eq!(
            call("StartExecution", &json!({})).map_err(|e| e.kind),
            Err("UnknownOperationException")
        );
        assert_eq!(heartbeat("").map_err(|e| e.kind), Err("InvalidToken"));
    }
}
