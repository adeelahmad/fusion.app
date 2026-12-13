//! Unit 2b: Ask, served by the front door itself (ADR-016): /api/ask/... behind the original's guard.
//! The original keeps /api/ai/ask for the recording and collection pages.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_ask::{Ask, Refused};
use futures_util::stream::Stream;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::guard::{Denied, Guard, fail};
use crate::original::Original;

#[derive(Clone)]
pub struct AskState {
    pub ask: Arc<Ask>,
    pub guard: Guard,
}

fn ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

fn refused(e: Refused) -> Response {
    fail(StatusCode::BAD_REQUEST, &e.0)
}

fn body(bytes: &Bytes) -> Result<Value, Denied> {
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    let message = match serde_json::from_slice::<Value>(bytes) {
        Ok(v @ Value::Object(_)) => return Ok(v),
        Ok(_) => "expected a JSON object",
        Err(_) => "expected a JSON body",
    };
    Err(Denied {
        status: StatusCode::BAD_REQUEST,
        message,
    })
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

async fn options(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    match s.ask.options().await {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(serde::Deserialize, Default)]
struct ModelsQuery {
    #[serde(default)]
    endpoint: String,
    #[serde(default)]
    refresh: Option<String>,
}

async fn models(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<ModelsQuery>,
) -> Response {
    guarded!(s, m, h);
    match s
        .ask
        .models(
            &q.endpoint,
            q.refresh.is_some_and(|r| r != "0" && !r.is_empty()),
        )
        .await
    {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn start(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match s.ask.start(&v).await {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

#[derive(serde::Deserialize, Default)]
struct RunsQuery {
    chat_id: Option<i64>,
}

async fn runs(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<RunsQuery>,
) -> Response {
    guarded!(s, m, h);
    ok(s.ask.list(q.chat_id))
}

async fn run(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guarded!(s, m, h);
    match s.ask.view(&id) {
        Some(v) => ok(v),
        None => fail(StatusCode::NOT_FOUND, "no such question"),
    }
}

async fn stop(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guarded!(s, m, h);
    match s.ask.stop(&id) {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

async fn retry(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match s.ask.retry(&id, &v).await {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

async fn get_settings(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(s.ask.settings_view())
}

async fn put_settings(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match s.ask.put_settings(&v) {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

async fn test(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    ok(s.ask.test(&v).await)
}

/// A conversation's id in a path (None: it isn't a number).
fn chat_id(raw: &str) -> Option<i64> {
    raw.trim().parse::<i64>().ok()
}

fn not_a_chat() -> Response {
    fail(StatusCode::BAD_REQUEST, "a conversation is a number")
}

/// A conversation's own settings over the defaults (0: a new conversation's).
async fn get_chat_settings(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guarded!(s, m, h);
    match chat_id(&id).map(|c| s.ask.chat_settings(c)) {
        Some(Ok(v)) => ok(v),
        Some(Err(e)) => refused(e),
        None => not_a_chat(),
    }
}

async fn put_chat_settings(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match chat_id(&id).map(|c| s.ask.put_chat_settings(c, &v)) {
        Some(Ok(v)) => ok(v),
        Some(Err(e)) => refused(e),
        None => not_a_chat(),
    }
}

/// The whole archive's index of meanings: how much is indexed, and its build.
async fn meaning(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(s.ask.meaning_status())
}

async fn build_meaning(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match s.ask.build_meaning(&v) {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

async fn stop_meaning(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(s.ask.stop_meaning())
}

#[derive(serde::Deserialize, Default)]
struct EventsQuery {
    after: Option<u64>,
}

/// A run's events as server-sent events: those so far (after Last-Event-ID or ?after=), then the live
/// ones, until it ends. A reader that falls behind catches up from what's kept.
async fn events(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    guarded!(s, m, h);
    let after = h
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or(q.after)
        .unwrap_or(0);
    let Some((past, rx)) = s.ask.subscribe(&id, after) else {
        return fail(StatusCode::NOT_FOUND, "no such question");
    };
    let (tx, out) = tokio::sync::mpsc::channel::<Event>(256);
    let ask = s.ask.clone();
    tokio::spawn(async move {
        let mut last = after;
        let mut ended = false;
        let send = |seq: u64, ev: &Value| Event::default().id(seq.to_string()).data(ev.to_string());
        for (seq, ev) in past {
            ended |= ev["type"] == "end";
            last = seq;
            if tx.send(send(seq, &ev)).await.is_err() {
                return;
            }
        }
        if let Some(mut rx) = rx {
            while !ended {
                match rx.recv().await {
                    Ok((seq, ev)) => {
                        if seq <= last {
                            continue;
                        }
                        ended = ev["type"] == "end";
                        last = seq;
                        if tx.send(send(seq, &ev)).await.is_err() {
                            return;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        let Some((more, _)) = ask.subscribe(&id, last) else {
                            break;
                        };
                        for (seq, ev) in more {
                            ended |= ev["type"] == "end";
                            last = seq;
                            if tx.send(send(seq, &ev)).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
        if !ended {
            let view = ask.view(&id).unwrap_or(Value::Null);
            let _ = tx
                .send(
                    Event::default().data(
                        json!({"type": "end", "status": view["status"], "result": view["result"]})
                            .to_string(),
                    ),
                )
                .await;
        }
    });
    let stream = futures_util::stream::unfold(out, |mut rx| async move {
        rx.recv().await.map(|e| (Ok::<Event, Infallible>(e), rx))
    });
    sse(stream).into_response()
}

fn sse(
    stream: impl Stream<Item = Result<Event, Infallible>> + Send + 'static,
) -> impl IntoResponse {
    (
        [("cache-control", "no-cache"), ("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))),
    )
}

/// The Ask routes; every other request still goes to the original.
/// Ask's routes (for the 405 answers' Allow when the front door runs without the original).
pub const ROUTES: [&str; 17] = [
    "POST /api/ask",
    "GET /api/ask/options",
    "GET /api/ask/models",
    "GET /api/ask/runs",
    "GET /api/ask/runs/{id}",
    "GET /api/ask/runs/{id}/events",
    "POST /api/ask/runs/{id}/stop",
    "POST /api/ask/runs/{id}/retry",
    "GET /api/ask/settings",
    "PUT /api/ask/settings",
    "POST /api/ask/settings/test",
    "GET /api/ask/chats/{id}/settings",
    "PUT /api/ask/chats/{id}/settings",
    "GET /api/ask/meaning",
    "POST /api/ask/meaning/build",
    "POST /api/ask/meaning/stop",
    "GET /api/events",
];

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        // a question may bring attachments (base64: 128 MB in all, 25 MB a file)
        .route(
            "/api/ask",
            post(start).layer(DefaultBodyLimit::max(128 * 1024 * 1024)),
        )
        .route("/api/ask/options", get(options))
        .route("/api/ask/models", get(models))
        .route("/api/ask/runs", get(runs))
        .route("/api/ask/runs/{id}", get(run))
        .route("/api/ask/runs/{id}/events", get(events))
        .route("/api/ask/runs/{id}/stop", post(stop))
        .route("/api/ask/runs/{id}/retry", post(retry))
        .route("/api/ask/settings", get(get_settings).put(put_settings))
        .route("/api/ask/settings/test", post(test))
        .route(
            "/api/ask/chats/{id}/settings",
            get(get_chat_settings).put(put_chat_settings),
        )
        .route("/api/ask/meaning", get(meaning))
        .route("/api/ask/meaning/build", post(build_meaning))
        .route("/api/ask/meaning/stop", post(stop_meaning))
        .with_state(state)
}
