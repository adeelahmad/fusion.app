//! Events (ADR-079): `POST /api/events` sends one (`{"name", "resource"|"resources", "data"}`), which the engine hears
//! as it hears the app's own (`tag.added`, `resource.added`, `media.transcribed`...): `event:<name>` flows take the
//! resources it names, `flow.wait_event` steps waiting for it go on, flows that `cancel_on` it cancel what it names.
//! `GET /api/events/heard` (`name`, `limit`) lists the last ones heard (`GET /api/events` itself is the app's live stream), newest first, each with what took it. Agents send
//! events through the same route; a webhook with the `event` action sends one from outside.
//!
//! Traces and the dashboard (ADR-079 part 2): `GET /api/flows/runs/{run}/trace` (`resource`, `limit`) gives a run's
//! tries (queued, started, ended, how each ended) and log lines; `GET /api/flows/metrics` (`hours`, `bucket` in
//! seconds, `flow`) the engine's numbers over time; `POST /api/flows/bulk` (`{"action": "retry"|"cancel"|"rerun",
//! "flow", "since", "states"}`) acts on many runs at once.
//!
//! Experiments (ADR-079 part 3): `POST /api/flows/scores` (`{"run", "resource", "name", "value", "node"?, "note"?}`)
//! keeps a person's or an agent's score; `GET /api/flows/scores` (`flow`, `name`, `since`, `limit`, `format=jsonl`) lists
//! the scores, as rows for an eval set; `GET /api/flows/compare?a=&b=&hours=` compares two flows (a flow and its
//! shadow, two variants).

use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_flow::Event;
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use serde_json::{Value, json};

pub const ROUTES: [&str; 8] = [
    "GET /api/events/heard",
    "POST /api/events",
    "GET /api/flows/runs/{run}/trace",
    "GET /api/flows/metrics",
    "POST /api/flows/bulk",
    "POST /api/flows/scores",
    "GET /api/flows/scores",
    "GET /api/flows/compare",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(_api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(route, req))
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn answer(route: &str, req: &Request) -> Result<Reply> {
    let Some(runner) = fusion_flow::runner() else {
        return Ok(fusion_reads::api::fail(crate::api::NOT_RUNNING, 503));
    };
    match route {
        "GET /api/events/heard" => {
            let limit = req.int_query("limit", 100)?.clamp(1, 1000) as usize;
            let heard = runner
                .events_heard(req.q_given("name"), limit)
                .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
            Ok(Reply::ok(py_of_json(&json!({"events": heard}))))
        }
        "POST /api/events" => {
            let body: Value = if req.body.iter().all(u8::is_ascii_whitespace) {
                json!({})
            } else {
                serde_json::from_slice(&req.body)
                    .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?
            };
            let ev = Event::from_request(&body).map_err(value_error)?;
            let name = ev.name.clone();
            let n = ev.resources.len();
            runner.send_event(ev);
            Ok(Reply::Json {
                status: 202,
                body: py_of_json(&json!({"ok": true, "event": name, "resources": n,
                                         "message": format!("event {name} sent")})),
            })
        }
        "GET /api/flows/runs/{run}/trace" => {
            let run = fusion_flow::RunId(req.param("run").to_string());
            let resource = match req.q_given("resource") {
                Some(r) => Some(
                    r.trim_start_matches('x')
                        .parse::<i64>()
                        .map_err(|_| value_error(format!("resource '{r}' isn't a file's id")))?,
                ),
                None => None,
            };
            let limit = req.int_query("limit", 5000)?.clamp(1, 20_000) as usize;
            match runner.trace(&run, resource, limit) {
                Ok(t) => Ok(Reply::ok(py_of_json(&t))),
                Err(fusion_flow::FlowError::NoSuchRun(id)) => {
                    Err(PyError::new("LookupError", format!("no run '{id}'")))
                }
                Err(e) => Err(PyError::new("RuntimeError", e.to_string())),
            }
        }
        "GET /api/flows/metrics" => {
            let hours = req.int_query("hours", 24)?.clamp(1, 24 * 30) as f64;
            let bucket = req.int_query("bucket", 3600)?.clamp(60, 7 * 86400) as f64;
            let m = runner
                .metrics(hours, bucket, req.q_given("flow").filter(|f| !f.is_empty()))
                .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
            Ok(Reply::ok(py_of_json(&m)))
        }
        "POST /api/flows/bulk" => {
            let body: Value = serde_json::from_slice(&req.body)
                .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?;
            let action = body["action"].as_str().unwrap_or_default();
            let flow = body["flow"].as_str().filter(|f| !f.is_empty());
            let since = body["since"].as_f64().unwrap_or(0.0);
            let mut states = Vec::new();
            for s in body["states"].as_array().into_iter().flatten() {
                let word = s.as_str().unwrap_or_default();
                states.push(
                    fusion_flow::ItemState::parse(word)
                        .ok_or_else(|| value_error(format!("'{word}' isn't an item state")))?,
                );
            }
            let r = runner
                .bulk(action, flow, since, &states)
                .map_err(|e| match e {
                    fusion_flow::FlowError::State(m) => value_error(m),
                    e => PyError::new("RuntimeError", e.to_string()),
                })?;
            Ok(Reply::ok(py_of_json(&r)))
        }
        "POST /api/flows/scores" => {
            let sc: fusion_flow::ScoreIn = serde_json::from_slice(&req.body)
                .map_err(|e| value_error(format!("the body isn't a score: {e}")))?;
            match runner.add_score(sc) {
                Ok(()) => Ok(Reply::ok(py_of_json(&json!({"ok": true})))),
                Err(fusion_flow::FlowError::NoSuchRun(id)) => {
                    Err(PyError::new("LookupError", format!("no run '{id}'")))
                }
                Err(fusion_flow::FlowError::State(m)) => Err(value_error(m)),
                Err(e) => Err(PyError::new("RuntimeError", e.to_string())),
            }
        }
        "GET /api/flows/scores" => {
            let since = req
                .q_given("since")
                .map(|s| {
                    s.parse::<f64>()
                        .map_err(|_| value_error(format!("since '{s}' isn't a time")))
                })
                .transpose()?
                .unwrap_or(0.0);
            let limit = req.int_query("limit", 1000)?.clamp(1, 100_000) as usize;
            let rows = runner
                .scores(
                    req.q_given("flow").filter(|f| !f.is_empty()),
                    req.q_given("name").filter(|n| !n.is_empty()),
                    since,
                    limit,
                )
                .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
            if req.q_given("format") == Some("jsonl") {
                let mut body = Vec::new();
                for r in &rows {
                    body.extend_from_slice(r.to_string().as_bytes());
                    body.push(b'\n');
                }
                return Ok(Reply::Raw {
                    status: 200,
                    headers: vec![
                        ("Content-Type".into(), "application/x-ndjson".into()),
                        (
                            "Content-Disposition".into(),
                            "attachment; filename=\"scores.jsonl\"".into(),
                        ),
                    ],
                    body,
                });
            }
            Ok(Reply::ok(py_of_json(&json!({"scores": rows}))))
        }
        "GET /api/flows/compare" => {
            let (Some(a), Some(b)) = (req.q_given("a"), req.q_given("b")) else {
                return Err(value_error(
                    "give the two flows to compare: ?a=<flow>&b=<flow>",
                ));
            };
            let hours = req.int_query("hours", 24 * 7)?.clamp(1, 24 * 365) as f64;
            let c = runner
                .compare(a, b, hours)
                .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
            Ok(Reply::ok(py_of_json(&c)))
        }
        _ => Err(PyError::new("LookupError", "no such route")),
    }
}
