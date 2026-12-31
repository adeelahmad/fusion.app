//! What a search shows beside the files it finds (ADR-141): the AI answer, streamed as it's written, and the web's
//! results. The files themselves are `/api/search/all` (fusion-steps' finder); neither of these holds them up.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fusion_ask::answer::{Plan, SOURCES, Writer};
use fusion_reads::api::{Api, Request};
use fusion_steps::finder;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::ask::{AskState, ok, sse};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 2] = ["GET /api/search/answer", "GET /api/search/web"];

/// The same files for a question in Chats, for Fusion's own model to answer from.
pub fn start() {
    fusion_ask::service::set_finder(|q, chars| {
        let api = api();
        api.store()
            .and_then(|st| {
                finder::sources::sources(&api, &st, &finder::Ask::new(q), SOURCES, chars)
            })
            .map_err(|e| e.message)
    });
}

type Pairs = Query<Vec<(String, String)>>;

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/search/answer", get(answer))
        .route("/api/search/web", get(web))
        .with_state(state)
}

/// The search as `/api/search/all` reads it from the same query.
fn asked(query: Vec<(String, String)>) -> Request {
    Request {
        method: "GET".into(),
        query,
        ..Request::default()
    }
}

fn api() -> Arc<Api> {
    let place = crate::place::get();
    fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone())
}

fn ends(status: &str, message: &str) -> Value {
    json!({"type": "end", "status": status, "message": message})
}

/// `GET /api/search/answer?q=…` (and the search's other parameters): server-sent events, `reading`, `sources`, `text`
/// as it's written, then `end`. `ask=1` answers whatever was typed. A caller that doesn't ask for `text/event-stream`
/// gets the end alone, as JSON. Closing the request stops the model.
async fn answer(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(query): Pairs,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let req = asked(query);
    let on = |k: &str| req.q(k).is_some_and(|v| v == "1");
    let a = match finder::Ask::of(&req) {
        Ok(a) => a,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e.message),
    };
    let forced = on("ask");
    let whole = !h
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/event-stream"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    // dropped with the reply's stream (the page closed or moved on): the work stops
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    tokio::spawn(async move {
        let end = write(&s, a, forced, &stopped, &tx).await;
        let _ = tx.send(end);
    });
    let guard = stop.drop_guard();
    if whole {
        let mut sources = Value::Null;
        let mut end = ends("failed", "The answer stopped part way. Try again.");
        while let Some(v) = rx.recv().await {
            match v["type"].as_str() {
                Some("sources") => sources = v["sources"].clone(),
                Some("end") => end = v,
                _ => {}
            }
        }
        drop(guard);
        end["sources"] = sources;
        return ok(end);
    }
    let stream = futures_util::stream::unfold((rx, guard), |(mut rx, guard)| async move {
        rx.recv().await.map(|v| {
            (
                Ok::<Event, Infallible>(Event::default().data(v.to_string())),
                (rx, guard),
            )
        })
    });
    sse(stream).into_response()
}

async fn write(
    s: &AskState,
    a: finder::Ask,
    forced: bool,
    stop: &CancellationToken,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Value {
    if a.q.is_empty() {
        return ends("not_a_question", "");
    }
    // (the first use of Fusion's own model starts it: off the async threads)
    let (ask, q) = (s.ask.clone(), a.q.clone());
    let plan = tokio::task::spawn_blocking(move || ask.answer_plan(&q, forced)).await;
    let w: Box<Writer> = match plan {
        Ok(Plan::Write(w)) => w,
        Ok(Plan::None(status, message)) => return ends(status, &message),
        Err(_) => return ends("failed", "The answer stopped part way. Try again."),
    };
    let _ = tx.send(json!({"type": "reading", "model": w.view()}));
    let (q, chars) = (a.q.clone(), w.chars);
    let sources = tokio::task::spawn_blocking(move || {
        let api = api();
        let st = api.store()?;
        finder::sources::sources(&api, &st, &a, SOURCES, chars)
    })
    .await;
    let sources = match sources {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => return ends("failed", &e.message),
        Err(_) => return ends("failed", "The answer stopped part way. Try again."),
    };
    s.ask
        .answer(&q, &w, &sources, stop, &|v| {
            let _ = tx.send(v);
        })
        .await
}

/// `GET /api/search/web?q=…&page=&when=`: the web's results for the words typed, from the owner's SearXNG address. What
/// only means something in the archive (a person, a folder, a tag, a date range) is left out before anything is sent.
async fn web(State(s): State<AskState>, m: Method, h: HeaderMap, Query(query): Pairs) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let req = asked(query);
    let q = finder::language::for_the_web(req.q("q").unwrap_or_default());
    let page = req
        .q("page")
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 50);
    ok(s.ask
        .web_results(&q, page, req.q("when").unwrap_or_default())
        .await)
}
