//! The iPhone keyboard's pencil (`/api/writing…`, ADR-174): tones and prompt templates, and a text rewritten with one.
//!
//! - `GET /api/writing`: every template (`{"tap", "items": [{"id", "name", "ask", "group", "hidden"}]}`); `tap` is what
//!   a tap on the pencil does.
//! - `POST /api/writing` (`{"name", "ask"}`, `"id"` to change one): keep a template of your own.
//! - `PATCH /api/writing/{id}` (`{"tap": true}` or `{"hidden": true|false}`): what a tap does, what the menu lists.
//! - `DELETE /api/writing/{id}`: delete one of your own.
//! - `POST /api/writing/run` (`{"text", "id"}`, or `{"text", "ask"}` with your own words): `{"text", "by"}` when it's
//!   written within a few seconds, else `{"run": id}`, asked for at
//! - `GET /api/writing/run/{id}`: the same answer. A phone's calls end after 20 seconds; a small model may take longer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_dictionary::writing::{FILE, MAX_ASK, MAX_TEXT, Writing};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 6] = [
    "GET /api/writing",
    "POST /api/writing",
    "PATCH /api/writing/{id}",
    "DELETE /api/writing/{id}",
    "POST /api/writing/run",
    "GET /api/writing/run/{id}",
];

/// How long a call waits for the text before it says to ask again.
const WAIT: Duration = Duration::from_secs(12);
/// How long a text nobody came for is kept.
const KEPT: Duration = Duration::from_secs(300);
/// The most at once: a keyboard asks for one.
const RUNS: usize = 8;
/// The most of the dictionary's spellings given with a text.
const SPELLINGS: usize = 20;

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/writing", get(all).post(keep))
        .route("/api/writing/run", post(run))
        .route("/api/writing/run/{id}", get(so_far))
        .route("/api/writing/{id}", patch(change).delete(remove))
        .with_state(state)
}

fn home() -> PathBuf {
    fusion_reads::api::home(&crate::added::api())
}

static ONE: Mutex<()> = Mutex::new(());

fn load(home: &Path) -> Result<Writing, String> {
    match std::fs::read_to_string(home.join(FILE)) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{FILE} in Fusion's folder can't be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Writing::default()),
        Err(e) => Err(format!("{FILE} in Fusion's folder can't be read: {e}")),
    }
}

/// Change the file under its lock. Err: its status and what to say.
fn edit<T>(
    home: &Path,
    f: impl FnOnce(&mut Writing) -> Result<T, (StatusCode, String)>,
) -> Result<T, (StatusCode, String)> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let broken = |e| (StatusCode::INTERNAL_SERVER_ERROR, e);
    let mut w = load(home).map_err(broken)?;
    let out = f(&mut w)?;
    let text = serde_json::to_string_pretty(&w).map_err(|e| broken(e.to_string()))?;
    fusion_reads::sidecars::write_atomic(&home.join(FILE), &text)
        .map_err(|e| broken(format!("{FILE} wasn't saved: {e}")))?;
    Ok(out)
}

fn said(r: Result<Value, (StatusCode, String)>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err((code, why)) => fail(code, &why),
    }
}

fn none() -> (StatusCode, String) {
    (
        StatusCode::NOT_FOUND,
        "There's no such template any more.".into(),
    )
}

fn object(b: &Bytes) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    said(
        load(&home())
            .map(|w| json!(w.shown()))
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e)),
    )
}

async fn keep(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let v = object(&b);
    let word = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let id = match word("id") {
        id if id.is_empty() => crate::dictionary::new_id(),
        id => id,
    };
    said(edit(&home(), |w| {
        w.keep(&id, &word("name"), &word("ask"))
            .map(|t| json!(t))
            .map_err(|e| (StatusCode::BAD_REQUEST, e))
    }))
}

async fn change(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    b: Bytes,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let v = object(&b);
    said(edit(&home(), |w| {
        let there = match (v["tap"].as_bool(), v["hidden"].as_bool()) {
            (Some(true), _) => w.use_for_tap(&id),
            (_, Some(hidden)) => w.show(&id, !hidden),
            _ => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Send {\"tap\": true} or {\"hidden\": true or false}.".into(),
                ));
            }
        };
        if there {
            Ok(json!(w.shown()))
        } else {
            Err(none())
        }
    }))
}

async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    said(edit(&home(), |w| {
        if w.delete(&id) {
            Ok(json!({"ok": true}))
        } else {
            Err(none())
        }
    }))
}

type Told = Option<Result<Value, String>>;

struct Run {
    told: watch::Receiver<Told>,
    at: Instant,
    /// Dropped with the run: the model stops.
    _stop: tokio_util::sync::DropGuard,
}

static RUNNING: LazyLock<Mutex<HashMap<String, Run>>> = LazyLock::new(Mutex::default);

/// What to do with the text, in words for the model.
fn wanted(v: &Value, w: &Writing) -> Result<(String, String), (StatusCode, String)> {
    let bad = |why: &str| Err((StatusCode::BAD_REQUEST, why.to_string()));
    let text = v["text"].as_str().unwrap_or_default();
    if text.chars().count() > MAX_TEXT {
        return bad("The text is too long. Select a part of it and try again.");
    }
    let own = v["ask"].as_str().unwrap_or_default().trim();
    let id = v["id"].as_str().unwrap_or_default();
    let ask = if !own.is_empty() {
        own.to_string()
    } else if !id.is_empty() {
        w.shown().get(id).ok_or_else(none)?.ask.clone()
    } else {
        return bad("Say what to do with the text.");
    };
    if ask.chars().count() > MAX_ASK {
        return bad("That's too long. Say it in fewer words.");
    }
    // (a template works on a text; the person's own words may ask for a new one)
    if own.is_empty() && text.trim().is_empty() {
        return bad("Type something first, then tap the pencil.");
    }
    Ok((ask, text.to_string()))
}

/// The dictionary's words that are in the text already: the model would "correct" a name it doesn't know.
fn spellings(home: &Path, text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    crate::dictionary::found(home, "", 2000)
        .into_iter()
        .filter(|e| e.kind == fusion_dictionary::Kind::Word)
        .filter(|e| low.contains(&e.text.to_lowercase()))
        .map(|e| e.text)
        .take(SPELLINGS)
        .collect()
}

async fn run(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let home = home();
    let w = match load(&home) {
        Ok(w) => w,
        Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let (ask, text) = match wanted(&object(&b), &w) {
        Ok(x) => x,
        Err((code, why)) => return fail(code, &why),
    };
    let id = crate::dictionary::new_id();
    let (tell, told) = watch::channel::<Told>(None);
    let stop = CancellationToken::new();
    {
        let mut all = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, r| r.at.elapsed() < KEPT);
        if all.len() >= RUNS {
            return fail(
                StatusCode::TOO_MANY_REQUESTS,
                "Fusion is writing several texts already. Try again in a moment.",
            );
        }
        let run = Run {
            told: told.clone(),
            at: Instant::now(),
            _stop: stop.clone().drop_guard(),
        };
        all.insert(id.clone(), run);
    }
    tokio::spawn(async move {
        let words = text.clone();
        let known = tokio::task::spawn_blocking(move || spellings(&home, &words))
            .await
            .unwrap_or_default();
        let r = s.ask.reword(&ask, &text, &known, &stop).await;
        let _ = tell.send(Some(r.map(|(text, by)| json!({"text": text, "by": by}))));
    });
    wait(&id, told).await
}

async fn so_far(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let told = {
        let all = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(&id).map(|r| r.told.clone())
    };
    match told {
        Some(t) => wait(&id, t).await,
        None => fail(
            StatusCode::NOT_FOUND,
            "This text isn't here any more. Try again.",
        ),
    }
}

/// The text once it's written, or that it's still being written.
async fn wait(id: &str, mut told: watch::Receiver<Told>) -> Response {
    let done = match tokio::time::timeout(WAIT, told.wait_for(Option::is_some)).await {
        Err(_) => return ok(json!({"run": id})),
        Ok(Ok(v)) => v.clone(),
        Ok(Err(_)) => None,
    };
    // (kept a little longer: an answer lost on its way is asked for again)
    match done {
        Some(Ok(v)) => ok(v),
        Some(Err(why)) => fail(StatusCode::BAD_GATEWAY, &why),
        None => fail(
            StatusCode::BAD_GATEWAY,
            "The writing stopped part way. Try again.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_comes_from_a_template_or_the_persons_words() {
        let mut w = Writing::default();
        assert!(w.keep("m1", "Mum", "In Roman Punjabi").is_ok());
        let of = |v: Value| wanted(&v, &w);
        assert_eq!(
            of(json!({"id": "m1", "text": "hi"})),
            Ok(("In Roman Punjabi".into(), "hi".into()))
        );
        assert_eq!(
            of(json!({"id": "m1", "ask": "Rhyme it", "text": "hi"})),
            Ok(("Rhyme it".into(), "hi".into()))
        );
        assert!(of(json!({"ask": "Wish Ali a happy birthday", "text": ""})).is_ok());
        for v in [
            json!({"id": "m1", "text": " "}),
            json!({"text": "hi"}),
            json!({"id": "gone", "text": "hi"}),
            json!({"ask": "x".repeat(MAX_ASK + 1), "text": "hi"}),
            json!({"id": "m1", "text": "x".repeat(MAX_TEXT + 1)}),
        ] {
            assert!(of(v.clone()).is_err(), "{v}");
        }
    }

    #[test]
    fn templates_are_kept_in_the_home() {
        let dir = std::env::temp_dir().join(format!("fusion-writing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = (StatusCode::BAD_REQUEST, String::new());
        let made = edit(&dir, |w| {
            w.keep("m1", "Mum", "Shorter").map_err(|_| bad.clone())
        });
        assert!(made.is_ok());
        assert!(edit(&dir, |w| Ok(w.use_for_tap("m1"))).is_ok());
        assert_eq!(load(&dir).unwrap().shown().tap, "m1");
        std::fs::write(dir.join(FILE), "{").unwrap();
        assert!(
            edit(&dir, |_| Ok(())).is_err(),
            "a broken file isn't written over"
        );
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "{");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
