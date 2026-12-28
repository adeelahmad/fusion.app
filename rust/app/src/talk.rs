//! A conversation from the iPhone and iPad app (`/api/talk`, ADR-155): a question that was said or typed, and the
//! answer as it's written, asked for again and again because a phone's calls come back whole.
//!
//! - `POST /api/talk` (`{"question", "chat_id"?}`): ask. `{"id", "chat_id"}`; the next question of the same
//!   conversation carries the `chat_id`.
//! - `GET /api/talk/{id}?have=N`: the answer so far, as soon as it isn't `N` characters long any more, or after 2
//!   seconds: `{"text", "over", "wrong", "doing"}`.
//! - `DELETE /api/talk/{id}`: stop (it was talked over).
//!
//! Every question here is an Ask question that only reads the library: it can't fix or change anything, use the app's
//! actions, or open folders, whatever the caller says. A phone can lie on a table.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 3] = [
    "POST /api/talk",
    "GET /api/talk/{id}",
    "DELETE /api/talk/{id}",
];

/// How long an answer that isn't growing is waited for.
const WAIT: Duration = Duration::from_secs(2);

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/talk", post(ask))
        .route("/api/talk/{id}", get(so_far).delete(stop))
        .with_state(state)
}

/// What Ask is asked: only the question and its conversation are the caller's.
fn question(v: &Value) -> Result<Value, &'static str> {
    let q = v["question"].as_str().map(str::trim).unwrap_or_default();
    if q.is_empty() {
        return Err("Nothing was asked.");
    }
    let mut o = json!({
        "question": q, "recordings": true, "depth": "quick",
        "fixes": false, "assistant": false, "act": false, "sandbox_write": false, "report": false,
        "folders": [], "dirs": [],
    });
    if let Some(chat) = v["chat_id"].as_i64().filter(|c| *c > 0) {
        o["chat_id"] = json!(chat);
    }
    Ok(o)
}

async fn ask(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
    let q = match question(&v) {
        Ok(q) => q,
        Err(why) => return fail(StatusCode::BAD_REQUEST, why),
    };
    match s.ask.start(&q).await {
        Ok(v) => ok(json!({"id": v["run"], "chat_id": v["chat_id"]})),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e.0),
    }
}

/// An answer put together from its events.
#[derive(Default, Debug, PartialEq)]
struct Answer {
    text: String,
    over: bool,
    /// What's being done while there are no words yet.
    doing: String,
}

impl Answer {
    fn hear(&mut self, ev: &Value) {
        let text = ev["text"].as_str().unwrap_or_default();
        match ev["type"].as_str().unwrap_or_default() {
            "text" => self.text.push_str(text),
            "restart" => self.text.clear(),
            "answer" if !text.is_empty() => self.text = text.to_string(),
            "tool" | "step" => self.doing = "Looking through your library".into(),
            "end" => self.over = true,
            _ => {}
        }
    }
}

async fn so_far(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let have: usize = q.get("have").and_then(|n| n.parse().ok()).unwrap_or(0);
    let Some((past, live)) = s.ask.subscribe(&id, 0) else {
        return fail(StatusCode::NOT_FOUND, "That question isn't here any more.");
    };
    let mut a = Answer::default();
    let mut seen = 0;
    for (n, ev) in &past {
        a.hear(ev);
        seen = *n;
    }
    // (the pieces of an answer aren't among the events kept)
    if let Some((n, text)) = s.ask.written(&id) {
        a.text = text;
        seen = seen.max(n);
    }
    let until = Instant::now() + WAIT;
    if let Some(mut live) = live {
        while !a.over && a.text.chars().count() == have {
            let left = until.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, live.recv()).await {
                Ok(Ok((n, ev))) if n > seen => a.hear(&ev),
                Ok(Ok(_)) => {}
                // (too far behind, or it ended: the next call reads it all again)
                Ok(Err(_)) | Err(_) => break,
            }
        }
    }
    let mut wrong = String::new();
    if let Some(v) = s.ask.view(&id)
        && v["state"] != "running"
    {
        a.over = true;
        if let Some(all) = v["result"]["answer"].as_str().filter(|t| !t.is_empty()) {
            a.text = all.to_string();
        }
        wrong = v["error"].as_str().unwrap_or_default().to_string();
    }
    ok(json!({"text": a.text, "over": a.over, "wrong": wrong, "doing": a.doing}))
}

async fn stop(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    // (one that ended by itself in the meantime is as good as stopped)
    let _ = s.ask.stop(&id);
    ok(json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_only_reads() {
        let q = question(
            &json!({"question": " who called? ", "chat_id": 7, "fixes": true,
            "assistant": true, "act": true, "sandbox_write": true, "dirs": ["/"], "folders": ["x"]}),
        )
        .unwrap_or_default();
        assert_eq!(q["question"], "who called?");
        assert_eq!(q["chat_id"], 7);
        for k in ["fixes", "assistant", "act", "sandbox_write"] {
            assert_eq!(q[k], false, "{k}");
        }
        for k in ["dirs", "folders"] {
            assert_eq!(q[k], json!([]), "{k}");
        }
        assert!(question(&json!({"question": " "})).is_err());
        assert!(question(&Value::Null).is_err());
    }

    #[test]
    fn an_answer_grows_and_starts_again() {
        let mut a = Answer::default();
        for ev in [
            json!({"type": "tool", "name": "search"}),
            json!({"type": "text", "text": "Let me "}),
            json!({"type": "text", "text": "look."}),
            json!({"type": "restart"}),
            json!({"type": "text", "text": "Sara"}),
        ] {
            a.hear(&ev);
        }
        assert_eq!((a.text.as_str(), a.over), ("Sara", false));
        a.hear(&json!({"type": "answer", "text": "Sara called."}));
        a.hear(&json!({"type": "end"}));
        assert_eq!((a.text.as_str(), a.over), ("Sara called.", true));
    }
}
