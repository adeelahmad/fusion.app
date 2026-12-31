//! `POST /api/mail/drafts/{id}/answer {say?}` (ADR-221): an answer to an email, drafted from what the archive knows,
//! shown as it's written. The model gets the email without what it quotes, and passages found by words and by meaning;
//! it's the model that writes the search's answers (Settings › AI: on this computer unless the owner picked another).
//! Fusion's own small model gets one question at a time over one passage (`fusion_mail::found`); another writes the whole letter.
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
use fusion_ask::answer::{Plan, Writer, cited};
use fusion_mail::answer as drafts;
use fusion_mail::asks::{self, Question};
use fusion_mail::found::{self, Found, Passage};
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
/// The most of a passage one question is asked over, in characters.
const PIECE: usize = 1200;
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
    let looked = drafts::searches(asked, say);
    // (what was said before in the conversation, and in other email, beside the library)
    let mut lists = vec![drafts::letters(
        &st,
        asked,
        &looked,
        PASSAGES / 2,
        chars / 3,
    )?];
    for q in looked {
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

/// The passages each question is answered from, one at a time (by their places in the list), and the list.
type Picked = (Vec<Value>, Vec<Vec<usize>>);

/// Everything found for any of the questions, and the few that fit each best.
fn picked(asked: &drafts::Asked, all: &[Question]) -> fusion_config::Result<Picked> {
    let api = api();
    let st = api.store()?;
    let own = asked.file.map(|f| format!("x{f}"));
    let looked = drafts::searches_each(asked, all);
    let mut pool = drafts::letters(&st, asked, &looked, 2 * looked.len() + 2, PIECE)?;
    for q in &looked {
        pool.extend(finder::sources::sources(
            &api,
            &st,
            &finder::Ask::new(q),
            PASSAGES,
            PIECE * PASSAGES,
        )?);
    }
    let mut seen = std::collections::HashSet::new();
    let said = |v: &Value| v["text"].as_str().unwrap_or_default().trim().to_string();
    pool.retain(|v| {
        v["ref"].as_str() != own.as_deref()
            && !said(v).is_empty()
            && seen.insert(v["ref"].to_string())
            && seen.insert(said(v))
    });
    for v in &mut pool {
        let mut t: String = said(v).chars().take(PIECE).collect();
        // (who wrote an email is often the answer, and a letter found in the library doesn't say)
        if let Some(from) = v["email"]["from"][0].as_str() {
            let name = from.split('<').next().unwrap_or_default().trim();
            t = format!("From {}:\n{t}", if name.is_empty() { from } else { name });
        }
        v["text"] = json!(t);
    }
    let w = found::weights(&st, all, &asked.subject)?;
    let order = found::picked(all, &asked.subject, &pieces(&pool), &w);
    // the list holds only what's read, so each number stands for a file that was
    let mut list: Vec<Value> = Vec::new();
    let mut by = Vec::new();
    for (q, order) in all.iter().zip(order) {
        let mut mine = Vec::new();
        for i in order
            .into_iter()
            .take(if q.theirs { 0 } else { found::TRIES })
        {
            let at = match list.iter().position(|v| v["ref"] == pool[i]["ref"]) {
                Some(at) => at,
                None => {
                    list.push(pool[i].clone());
                    list.len() - 1
                }
            };
            mine.push(at);
        }
        by.push(mine);
    }
    Ok((list, by))
}

fn pieces(l: &[Value]) -> Vec<Passage> {
    l.iter()
        .map(|v| {
            let t = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            Passage {
                title: t("title"),
                text: t("text"),
                web: v["type"] == "page",
            }
        })
        .collect()
}

fn numbered(l: &[Value]) -> Vec<Value> {
    l.iter()
        .enumerate()
        .map(|(i, v)| {
            let mut v = v.clone();
            v["n"] = json!(i + 1);
            v
        })
        .collect()
}

/// Asks a small model for a few words: what's asked, and over what. An `Err` is an end as the page is told it.
pub(crate) type FewWords<'a> = dyn Fn(String, String) -> std::pin::Pin<Box<dyn Future<Output = Result<String, Value>> + Send + 'a>>
    + Sync
    + 'a;

/// An answer to an email of the Inbox for an agent (ADR-205), by a small model's few words. None: there's nobody to
/// answer. The flag: the email puts no question, so there's only its greeting.
pub(crate) async fn for_agent(
    id: i64,
    few: &FewWords<'_>,
) -> Result<Option<(String, bool)>, Value> {
    let asked = tokio::task::spawn_blocking(move || {
        let api = api();
        drafts::letter(&*api.store()?, &fusion_reads::api::home(&api), id, "")
    })
    .await;
    let asked = match asked {
        Ok(Ok(a)) => a,
        // (no-reply, a mailing list, one's own)
        Ok(Err(e)) if e.kind == "ValueError" => return Ok(None),
        Ok(Err(e)) => return Err(failed(&e.message)),
        Err(_) => return Err(failed("The writing stopped part way. Try again.")),
    };
    let all = asks::questions(&asked.body);
    if all.is_empty() {
        return Ok(Some((found::hello(&asked), true)));
    }
    let (tx, _heard) = tokio::sync::mpsc::unbounded_channel();
    let end = each(&asked, "", all, few, &Value::Null, &tx).await;
    if end["status"] != "done" {
        return Err(end);
    }
    Ok(Some((
        end["plain"].as_str().unwrap_or_default().to_string(),
        false,
    )))
}

/// The answer of Fusion's own model: each question by itself over the file that fits it best, then the next, and kept
/// only when that file says it. What none says is in the letter as something to confirm.
async fn each(
    asked: &drafts::Asked,
    say: &str,
    all: Vec<Question>,
    few: &FewWords<'_>,
    model: &Value,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Value {
    let (a, qs) = (asked.clone(), all.clone());
    let (list, by) = match tokio::task::spawn_blocking(move || picked(&a, &qs)).await {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => return failed(&e.message),
        Err(_) => return failed("The writing stopped part way. Try again."),
    };
    let _ = tx.send(json!({"type": "sources", "sources": numbered(&list)}));
    let files = pieces(&list);
    let mut text = found::hello(asked);
    let show = |t: &str| {
        let _ = tx.send(json!({"type": "text", "text": t}));
    };
    show(&text);
    if !say.is_empty() {
        // (their own words, unless they say what to do: "tell her the plumber can come")
        let t = if found::orders(say) {
            match few(found::how_said(asked), say.to_string()).await {
                Ok(t) => found::said_back(say, Some(&t)),
                Err(end) => return end,
            }
        } else {
            found::said_back(say, None)
        };
        show(&format!("{t} "));
        text.push_str(&format!("{t} "));
    }
    // what's asked of the files, each with what came of it
    let theirs = all.iter().filter(|q| q.theirs).count();
    let mut got: Vec<Option<Found>> = all
        .iter()
        .map(|q| {
            if found::answers(say, q, theirs) {
                None
            } else if q.theirs {
                Some(Found::Theirs)
            } else {
                Some(Found::Nothing)
            }
        })
        .collect();
    let mut good: Vec<usize> = Vec::new();
    for closer in [false, true] {
        for (n, q) in all.iter().enumerate() {
            if got[n] != Some(Found::Nothing) {
                continue;
            }
            // (read again: those that answered something else, then the one that fits best)
            let mut tries = by[n].clone();
            if closer {
                let best = tries.first().copied();
                tries.retain(|i| good.contains(i));
                tries.sort_by_key(|i| std::cmp::Reverse(good.iter().filter(|g| *g == i).count()));
                tries.extend(best.filter(|b| !tries.contains(b)));
            }
            for i in &tries {
                let how = found::how(asked, closer);
                let over = found::material(asked, q, &files[*i]);
                match few(how, over).await {
                    Ok(t) => {
                        if let Some(t) = found::held(asked, q, &files[*i], &t)
                            .filter(|t| !closer || !found::denies(t))
                        {
                            got[n] = Some(Found::Said(t, i + 1));
                            good.push(*i);
                            break;
                        }
                    }
                    Err(end) => return end,
                }
            }
        }
    }
    for (q, f) in all.iter().zip(&got) {
        let l = f
            .as_ref()
            .map_or(String::new(), |f| found::line(q, f, &drafts::plain(&text)));
        show(&l);
        text.push_str(&l);
    }
    let known = format!(
        "{}\n{say}\n{}",
        asked.body,
        list.iter()
            .map(|v| v["text"].to_string())
            .collect::<String>()
    );
    let (text, used) = cited(&drafts::tidy(&text, &known), list.len());
    let mut end = json!({"type": "end", "status": "done", "model": model});
    end["plain"] = json!(drafts::plain(&text));
    end["confirm"] = json!(drafts::to_confirm(&text));
    end["cited"] = json!(used);
    end["text"] = json!(text);
    end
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
    let all = asks::questions(&asked.body);
    if w.own() && !all.is_empty() {
        let writer: &Writer = &w;
        let few = move |how: String,
                        over: String|
              -> std::pin::Pin<
            Box<dyn Future<Output = Result<String, Value>> + Send + '_>,
        > {
            Box::pin(async move { s.ask.few_words(&how, &over, writer, stop).await })
        };
        return each(&asked, &say, all, &few, &w.view(), tx).await;
    }
    // a third of what the model reads for the email, the rest for the files
    let (mail, files) = (w.chars / 3, w.chars - w.chars / 3);
    let (a, said) = (asked.clone(), say.clone());
    let passed = match tokio::task::spawn_blocking(move || passages(&a, &said, files)).await {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => return failed(&e.message),
        Err(_) => return failed("The writing stopped part way. Try again."),
    };
    let _ = tx.send(json!({"type": "sources", "sources": numbered(&passed)}));
    let given: Vec<(String, String)> = passed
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
