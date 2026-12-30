//! `POST /api/mail/drafts/{id}/answer {say?}` (ADR-221): an answer to an email, drafted from what the archive knows,
//! shown as it's written. The model gets the email without what it quotes, and passages found by words and by meaning;
//! it's the model that writes the search's answers (Settings › AI: on this computer unless the owner picked another).
//! Nothing is kept, put in the draft or sent: the person does that.
//!
//! Server-sent events: `model`, `sources`, `text` as it's written, then `end` with `text` (each fact with the number of
//! its passage), `plain` (without the numbers, for the letter), `cited` and `confirm` (what's left to confirm).

use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use fusion_ask::answer::{Plan, cited};
use fusion_mail::answer as drafts;
use fusion_reads::api::Api;
use fusion_steps::finder;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::ask::AskState;
use crate::guard::fail;
use crate::original::Original;
use crate::write::{failed, streamed};

pub const ROUTES: [&str; 1] = ["POST /api/mail/drafts/{id}/answer"];
/// The most passages a draft is written from.
const PASSAGES: usize = 6;
/// The most the person says about what to answer, in characters.
const LONGEST: usize = 2000;

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/mail/drafts/{id}/answer", post(answer))
        .with_state(state)
}

async fn answer(
    State(s): State<AskState>,
    Path(id): Path<i64>,
    m: Method,
    h: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let say = body["say"].as_str().unwrap_or_default().trim().to_string();
    if say.chars().count() > LONGEST {
        return fail(
            StatusCode::BAD_REQUEST,
            "Say it in fewer words: up to 2,000 letters.",
        );
    }
    let asked = tokio::task::spawn_blocking(move || {
        let api = api();
        drafts::asked(&*api.store()?, &fusion_reads::api::home(&api), id)
    })
    .await;
    let asked = match asked {
        Ok(Ok(a)) => a,
        Ok(Err(e)) if e.kind == "KeyError" => {
            return fail(StatusCode::NOT_FOUND, "That draft is gone.");
        }
        Ok(Err(e)) => return fail(StatusCode::BAD_REQUEST, &e.message),
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Try again."),
    };
    streamed(&h, move |stop, tx| async move {
        run(&s, asked, say, &stop, &tx).await
    })
    .await
}

fn api() -> Arc<Api> {
    let place = crate::place::get();
    fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone())
}

/// The passages for each search, the best of each first, never the email itself.
fn passages(asked: &drafts::Asked, say: &str, chars: usize) -> fusion_config::Result<Vec<Value>> {
    let api = api();
    let st = api.store()?;
    let own = asked.file.map(|f| format!("x{f}"));
    let mut lists = Vec::new();
    for q in drafts::searches(asked, say) {
        lists.push(finder::sources::sources(
            &api,
            &st,
            &finder::Ask::new(&q),
            PASSAGES,
            chars,
        )?);
    }
    let mut out: Vec<Value> = Vec::new();
    for i in 0..PASSAGES {
        for l in &lists {
            if let Some(v) = l.get(i)
                && out.len() < PASSAGES
                && v["ref"].as_str() != own.as_deref()
                && !v["text"].as_str().unwrap_or_default().trim().is_empty()
                && !out.iter().any(|o| o["ref"] == v["ref"])
            {
                out.push(v.clone());
            }
        }
    }
    let each = chars / out.len().max(1);
    for v in &mut out {
        let said: String = v["text"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(each)
            .collect();
        v["text"] = json!(said);
    }
    Ok(out)
}

async fn run(
    s: &AskState,
    asked: drafts::Asked,
    say: String,
    stop: &CancellationToken,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Value {
    // (the first use of Fusion's own model starts it: off the async threads)
    let ask = s.ask.clone();
    let w = match tokio::task::spawn_blocking(move || ask.answer_plan("", true)).await {
        Ok(Plan::Write(w)) => w,
        Ok(Plan::None(_, message)) => return failed(&message),
        Err(_) => return failed("The writing stopped part way. Try again."),
    };
    let _ = tx.send(json!({"type": "model", "model": w.view()}));
    // a third of what the model reads for the email, the rest for the files
    let (mail, files) = (w.chars / 3, w.chars - w.chars / 3);
    let (a, said) = (asked.clone(), say.clone());
    let found = match tokio::task::spawn_blocking(move || passages(&a, &said, files)).await {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => return failed(&e.message),
        Err(_) => return failed("The writing stopped part way. Try again."),
    };
    let shown: Vec<Value> = found
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mut v = v.clone();
            v["n"] = json!(i + 1);
            v
        })
        .collect();
    let _ = tx.send(json!({"type": "sources", "sources": shown}));
    let given: Vec<(String, String)> = found
        .iter()
        .map(|v| {
            let t = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            (t("title"), t("text"))
        })
        .collect();
    let material = drafts::material(&asked, &say, &given, mail);
    let mut end = s
        .ask
        .write_again(&drafts::how(&asked), &material, &w, stop, &|v| {
            let _ = tx.send(v);
        })
        .await;
    if end["status"] == "done" {
        let text = drafts::tidy(end["text"].as_str().unwrap_or_default(), &material);
        let text = drafts::swept(&text, &asked);
        let text = if say.is_empty() {
            drafts::undecided(&text, &asked)
        } else {
            text
        };
        let known = drafts::material(&asked, &say, &[], usize::MAX);
        let (text, _) = cited(&text, given.len());
        let (text, used) = cited(&drafts::sourced(&text, &known, &given), given.len());
        if text.is_empty() {
            return failed(
                "The model wrote nothing. Try again, or say in a few words what to answer.",
            );
        }
        end["plain"] = json!(drafts::plain(&text));
        end["confirm"] = json!(drafts::to_confirm(&text));
        end["cited"] = json!(used);
        end["text"] = json!(text);
    }
    end
}
