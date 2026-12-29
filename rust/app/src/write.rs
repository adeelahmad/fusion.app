//! `POST /api/write {job: proofread | short | points, text, by?}` (ADR-179): a text proofread or summarised while the
//! person watches, sent word by word as it is written. Google's two small models write English on this computer in a
//! second or two; a text in another language, or `"by": "ai"`, goes to the model that writes the search's answers
//! (Settings › AI: on this computer unless the owner picked another). Nothing is kept. Closing the request stops it.
//!
//! A caller that doesn't ask for `text/event-stream` gets the end alone, as JSON.

use std::convert::Infallible;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use fusion_ask::answer::Plan;
use fusion_ml::slm::Job;
use fusion_steps::writing;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::ask::{AskState, ok, sse};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 1] = ["POST /api/write"];
/// The longest text, in characters: some ten pages.
const LONGEST: usize = 20_000;

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/write", post(write))
        .with_state(state)
}

/// What another model is asked for each job.
fn asked(job: Job) -> &'static str {
    match job {
        Job::Proofread => {
            "You proofread a text: put its spelling, grammar and punctuation right and change nothing else. Keep its \
             words, its line breaks and its meaning."
        }
        Job::Short => "You summarise a text in one or two short sentences.",
        Job::Points => {
            "You summarise a text as 3 to 5 key points, one a line, each starting with \"- \"."
        }
    }
}

fn job(v: &Value) -> Option<Job> {
    match v.as_str()? {
        "proofread" => Some(Job::Proofread),
        "short" => Some(Job::Short),
        "points" => Some(Job::Points),
        _ => None,
    }
}

async fn write(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let Some(job) = job(&body["job"]) else {
        return fail(StatusCode::BAD_REQUEST, "job: proofread, short or points");
    };
    let text = body["text"].as_str().unwrap_or_default().to_string();
    if text.trim().is_empty() {
        return fail(StatusCode::BAD_REQUEST, "There is no text yet.");
    }
    if text.chars().count() > LONGEST {
        return fail(
            StatusCode::BAD_REQUEST,
            "That's more than 20,000 letters. Do it in parts, or add it as a file and use a workflow.",
        );
    }
    let ai = body["by"] == "ai";
    let whole = !h
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/event-stream"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    // dropped with the reply's stream (the page closed, or Stop): the work stops
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    tokio::spawn(async move {
        let end = run(&s, job, text, ai, &stopped, &tx).await;
        let _ = tx.send(end);
    });
    let guard = stop.drop_guard();
    if whole {
        let mut end = failed("The writing stopped part way. Try again.");
        while let Some(v) = rx.recv().await {
            if v["type"] == "end" {
                end = v;
            }
        }
        drop(guard);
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

fn failed(message: &str) -> Value {
    json!({"type": "end", "status": "failed", "message": message})
}

fn pieces(old: &str, new: &str) -> Value {
    writing::changes(old, new)
        .iter()
        .map(|p| json!({"kind": p.kind, "text": p.text}))
        .collect()
}

async fn run(
    s: &AskState,
    job: Job,
    text: String,
    ai: bool,
    stop: &CancellationToken,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Value {
    let other = writing::other_language(&text);
    if ai || other.is_some() {
        // (the first use of Fusion's own model starts it: off the async threads)
        let ask = s.ask.clone();
        let plan = tokio::task::spawn_blocking(move || ask.answer_plan("", true)).await;
        let w = match plan {
            Ok(Plan::Write(w)) => w,
            Ok(Plan::None(_, message)) => {
                return failed(&match other {
                    Some(l) => format!(
                        "This text looks like {l}. The small models read English only, and there's no other model to \
                         write with: {message}"
                    ),
                    None => message,
                });
            }
            Err(_) => return failed("The writing stopped part way. Try again."),
        };
        let _ = tx.send(json!({"type": "model", "model": w.view(), "language": other}));
        let mut end = s
            .ask
            .write_again(asked(job), &text, &w, stop, &|v| {
                let _ = tx.send(v);
            })
            .await;
        if job == Job::Proofread && end["status"] == "done" {
            end["pieces"] = pieces(&text, end["text"].as_str().unwrap_or_default());
        }
        return end;
    }
    let model = json!({"name": job.model_name(), "from": "Google", "local": true});
    let _ = tx.send(json!({"type": "model", "model": model, "language": null}));
    let (stop, say) = (stop.clone(), tx.clone());
    let done = tokio::task::spawn_blocking(move || {
        let r = writing::write(job, &text, &|| stop.is_cancelled(), &mut |p| {
            let _ = say.send(json!({"type": "text", "text": p}));
        });
        r.map(|new| (new, text))
    })
    .await;
    match done {
        Ok(Ok((new, old))) => {
            let mut end = json!({"type": "end", "status": "done", "text": new, "model": model});
            if job == Job::Proofread {
                end["pieces"] = pieces(&old, &new);
            }
            end
        }
        Ok(Err(e)) => failed(&format!("The text couldn't be written: {e}")),
        Err(_) => failed("The writing stopped part way. Try again."),
    }
}
