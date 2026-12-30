//! The library behind an OpenAI-compatible address (ADR-211): a chat app or a program that can talk to a model can ask
//! this library instead. Its base address is `http://<Fusion>/library/v1`.
//!
//! - `GET /library/v1/models`: `fusion` (a quick answer) and `fusion-deep` (planned, researched and checked);
//! - `POST /library/v1/chat/completions`: the last message is asked of Ask, the ones before it are what it knows of the
//!   conversation. Whole, or streamed: the words come once the answer is ready, since Ask may start one again.
//!
//! Each app has a key of its own (`<home>/app-keys.json` has its SHA-256 only), made and taken away under Settings ›
//! Apps that ask: `GET`/`POST /api/app-keys`, `DELETE /api/app-keys/{id}`. A key only asks: whatever is asked, nothing
//! can be changed, no folder opened and no action of the app used, as for `/api/talk`.
//!
//! The questions are kept as conversations in Ask, so the owner sees what was asked. An app sends the whole
//! conversation each time; one whose earlier answers are known goes on in the same one.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_mcp::settings::write_atomic;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;
use crate::phones::{digest, lock, object, random, same, tidy};

/// Where the apps' keys are kept, in Fusion's home.
pub const FILE: &str = "app-keys.json";
const PREFIX: &str = "/library/v1/";
const KEY_PREFIX: &str = "fak_";
const MOST: usize = 50;
/// How many conversations an app may go on with are remembered.
const REMEMBERED: usize = 500;
/// How often a waiting app is told that Ask is still at it.
const STILL: Duration = Duration::from_secs(10);

/// Whether this is an app's: its own key is the check, here, instead of the sign-in.
pub fn is_call(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|c| matches!(c, "models" | "chat/completions"))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct App {
    id: String,
    name: String,
    /// The SHA-256 of its key.
    key: String,
    added: i64,
    #[serde(default)]
    seen: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    apps: Vec<App>,
}

struct Apps {
    home: PathBuf,
    file: Mutex<()>,
    /// The conversation each exchange so far belongs to: what an app sends next starts with it.
    known: Mutex<(HashMap<String, i64>, VecDeque<String>)>,
}

fn now() -> i64 {
    fusion_catalogue::clock::time() as i64
}

impl Apps {
    fn new(home: &Path) -> Apps {
        Apps {
            home: home.to_path_buf(),
            file: Mutex::new(()),
            known: Mutex::default(),
        }
    }

    /// A file that can't be read is an error, never "no apps": saving would lose them.
    fn load(&self) -> Result<Vec<App>, String> {
        let path = self.home.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Saved>(&text)
                .map(|s| s.apps)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn change<T>(&self, f: impl FnOnce(&mut Vec<App>) -> Result<T, String>) -> Result<T, String> {
        let _held = lock(&self.file);
        let mut all = self.load()?;
        let out = f(&mut all)?;
        let text = serde_json::to_string_pretty(&Saved { apps: all })
            .map_err(|e| format!("{FILE}: {e}"))?;
        write_atomic(&self.home.join(FILE), &text, true)?;
        Ok(out)
    }

    /// A key for an app. It's shown this once: only its SHA-256 is kept.
    fn add(&self, name: &str) -> Result<String, String> {
        let name = Some(tidy(name))
            .filter(|n| !n.is_empty())
            .ok_or("Give the app a name, so you know whose key it is.")?;
        let key = format!("{KEY_PREFIX}{}", random(32)?);
        let d = digest(&key);
        self.change(|all| {
            if all.len() >= MOST {
                return Err(format!("There are {MOST} keys already. Remove one first."));
            }
            all.push(App {
                id: d[..12].to_string(),
                name,
                key: d,
                added: now(),
                seen: 0,
            });
            Ok(())
        })?;
        Ok(key)
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        self.change(|all| {
            let before = all.len();
            all.retain(|a| a.id != id);
            Ok(all.len() < before)
        })
    }

    fn who(&self, headers: &HeaderMap) -> Result<Option<App>, String> {
        let Some(key) = key_of(headers) else {
            return Ok(None);
        };
        let d = digest(&key);
        Ok(self.load()?.into_iter().find(|a| same(&a.key, &d)))
    }

    /// When it last asked, written at most once in ten minutes.
    fn used(&self, a: &App) {
        if now() - a.seen > 600 {
            let _ = self.change(|all| {
                if let Some(x) = all.iter_mut().find(|x| x.id == a.id) {
                    x.seen = now();
                }
                Ok(())
            });
        }
    }

    fn view(&self) -> Result<Value, String> {
        let all: Vec<Value> = self
            .load()?
            .iter()
            .map(|a| json!({"id": a.id, "name": a.name, "added": a.added, "seen": a.seen}))
            .collect();
        Ok(json!({"apps": all}))
    }

    fn chat_of(&self, key: &str) -> Option<i64> {
        lock(&self.known).0.get(key).copied()
    }

    fn remember(&self, key: String, chat: i64) {
        let mut known = lock(&self.known);
        if known.0.insert(key.clone(), chat).is_none() {
            known.1.push_back(key);
        }
        while known.1.len() > REMEMBERED {
            if let Some(old) = known.1.pop_front() {
                known.0.remove(&old);
            }
        }
    }
}

fn key_of(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let key = v.strip_prefix("Bearer ")?.trim();
    key.starts_with(KEY_PREFIX).then(|| key.to_string())
}

/// What an app asked, taken out of its request.
#[derive(Debug, PartialEq)]
struct Asked {
    question: String,
    /// The messages before it, as `{role, content}`.
    before: Vec<Value>,
    deep: bool,
    stream: bool,
    usage: bool,
}

fn words(content: &Value) -> String {
    match content {
        Value::String(t) => t.trim().to_string(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string(),
        _ => String::new(),
    }
}

fn asked(v: &Value) -> Result<Asked, String> {
    let deep = match v["model"].as_str().unwrap_or("fusion") {
        "" | "fusion" => false,
        "fusion-deep" => true,
        other => {
            return Err(format!(
                "There's no model {other:?} here. Use fusion or fusion-deep."
            ));
        }
    };
    if v["n"].as_i64().is_some_and(|n| n != 1) {
        return Err("One answer at a time: leave n out.".into());
    }
    let mut all: Vec<Value> = v["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let text = words(&m["content"]);
            let role = match m["role"].as_str()? {
                "assistant" => "assistant",
                "user" => "user",
                // (the app's own instructions: how to answer, not what to do in Fusion)
                "system" | "developer" => {
                    return (!text.is_empty()).then(
                        || json!({"role": "user", "content": format!("How this app wants its answers: {text}")}),
                    );
                }
                _ => return None,
            };
            (!text.is_empty()).then(|| json!({"role": role, "content": text}))
        })
        .collect();
    let last = all
        .pop()
        .filter(|m| m["role"] == "user")
        .ok_or("messages: the last one is the question, with role user and its words.")?;
    Ok(Asked {
        question: words(&last["content"]),
        before: all,
        deep,
        stream: v["stream"] == true,
        usage: v["stream_options"]["include_usage"] == true,
    })
}

/// Which exchange this is, for one app. An answer goes in as the app got it, so what it sends back is found.
fn exchange(app: &str, messages: &[Value]) -> String {
    digest(&format!("{app}\n{}", Value::from(messages.to_vec())))
}

/// What Ask is asked: only the question, how deep and its conversation are the app's.
fn question(a: &Asked, chat: Option<i64>) -> Value {
    let mut o = json!({
        "question": a.question, "recordings": true, "depth": if a.deep { "deep" } else { "quick" },
        "fixes": false, "assistant": false, "act": false, "sandbox_write": false, "report": false,
        "folders": [], "dirs": [],
    });
    match chat {
        Some(c) => o["chat_id"] = json!(c),
        None => o["earlier"] = json!(a.before),
    }
    o
}

#[derive(Clone)]
struct Askers {
    apps: Arc<Apps>,
    ask: AskState,
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.ask.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

fn answered(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn list(State(s): State<Askers>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    answered(s.apps.view())
}

async fn add(State(s): State<Askers>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    answered(object(&b).and_then(|v| {
        let key = s.apps.add(v["name"].as_str().unwrap_or_default())?;
        let mut all = s.apps.view()?;
        all["key"] = json!(key);
        Ok(all)
    }))
}

async fn remove(
    State(s): State<Askers>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    match s.apps.remove(&id) {
        Ok(true) => answered(s.apps.view()),
        Ok(false) => fail(StatusCode::NOT_FOUND, "That key isn't there any more."),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// An error the way OpenAI's clients read one.
fn wrong(status: StatusCode, message: &str) -> Response {
    let kind = if status == StatusCode::UNAUTHORIZED {
        "invalid_api_key"
    } else if status.is_server_error() {
        "server_error"
    } else {
        "invalid_request_error"
    };
    (
        status,
        axum::Json(
            json!({"error": {"message": message, "type": kind, "param": null, "code": kind}}),
        ),
    )
        .into_response()
}

/// The app whose key this is, or the answer that says why not.
fn let_in(s: &Askers, m: &Method, h: &HeaderMap, path: &str) -> Result<App, Response> {
    s.ask
        .guard
        .check_at(m, h, path)
        .map_err(IntoResponse::into_response)?;
    match s.apps.who(h) {
        Ok(Some(a)) => Ok(a),
        Ok(None) => Err(wrong(
            StatusCode::UNAUTHORIZED,
            "This key isn't one of this Fusion's. Make one in Settings › Apps that ask.",
        )),
        Err(e) => Err(wrong(StatusCode::INTERNAL_SERVER_ERROR, &e)),
    }
}

async fn models(State(s): State<Askers>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = let_in(&s, &m, &h, "/library/v1/models") {
        return r;
    }
    let one = |id: &str| json!({"id": id, "object": "model", "created": 0, "owned_by": "fusion"});
    ok(json!({"object": "list", "data": [one("fusion"), one("fusion-deep")]}))
}

/// A question being answered for an app: stopped when the app goes away.
struct Going {
    s: Askers,
    app: String,
    run: String,
    chat: i64,
    before: Vec<Value>,
    over: bool,
}

impl Drop for Going {
    fn drop(&mut self) {
        if !self.over {
            let _ = self.s.ask.ask.stop(&self.run);
        }
    }
}

impl Going {
    /// The answer with its sources, once it's there; None while it isn't, after [`STILL`].
    async fn wait(&mut self) -> Option<Result<String, String>> {
        let end = tokio::time::Instant::now() + STILL;
        while tokio::time::Instant::now() < end {
            let Some(v) = self.s.ask.ask.view(&self.run) else {
                self.over = true;
                return Some(Err("That question isn't here any more.".into()));
            };
            if v["state"] != "running" {
                self.over = true;
                let text = v["result"]["answer"].as_str().unwrap_or_default();
                if text.is_empty() {
                    let why = v["error"].as_str().filter(|e| !e.is_empty());
                    return Some(Err(why.unwrap_or("There was no answer.").to_string()));
                }
                let text = with_sources(text, &v["result"]["sources"]);
                let mut all = std::mem::take(&mut self.before);
                all.push(json!({"role": "assistant", "content": text}));
                self.s.apps.remember(exchange(&self.app, &all), self.chat);
                return Some(Ok(text));
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        None
    }
}

/// The answer, and under it what its [#12] and [W1] stand for: another app has no pages of Fusion's to open.
fn with_sources(text: &str, sources: &Value) -> String {
    let lines: Vec<String> = sources
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(fusion_ask::export::source_line)
        .map(|l| format!("- {l}"))
        .collect();
    let text = text.trim_end();
    if lines.is_empty() {
        text.to_string()
    } else {
        format!("{text}\n\nSources:\n{}", lines.join("\n"))
    }
}

async fn completions(State(s): State<Askers>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    let app = match let_in(&s, &m, &h, "/library/v1/chat/completions") {
        Ok(a) => a,
        Err(r) => return r,
    };
    let a = match object(&b).and_then(|v| asked(&v)) {
        Ok(a) => a,
        Err(e) => return wrong(StatusCode::BAD_REQUEST, &e),
    };
    let known = s.apps.chat_of(&exchange(&app.id, &a.before));
    let mut started = s.ask.ask.start(&question(&a, known)).await;
    if started.is_err() && known.is_some() {
        // (the owner deleted that conversation since: a new one, with what the app says was said)
        started = s.ask.ask.start(&question(&a, None)).await;
    }
    let v = match started {
        Ok(v) => v,
        Err(e) => return wrong(StatusCode::BAD_REQUEST, &e.0),
    };
    s.apps.used(&app);
    let mut before = a.before;
    before.push(json!({"role": "user", "content": a.question}));
    let mut going = Going {
        app: app.id,
        run: v["run"].as_str().unwrap_or_default().to_string(),
        chat: v["chat_id"].as_i64().unwrap_or_default(),
        before,
        over: false,
        s,
    };
    let head = json!({"id": format!("chatcmpl-{}", going.run), "created": now(), "model": if a.deep { "fusion-deep" } else { "fusion" }});
    if !a.stream {
        loop {
            match going.wait().await {
                Some(Ok(text)) => {
                    let mut out = head;
                    out["object"] = json!("chat.completion");
                    out["choices"] = json!([{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}]);
                    out["usage"] = none_counted();
                    return ok(out);
                }
                Some(Err(e)) => return wrong(StatusCode::BAD_GATEWAY, &e),
                None => {}
            }
        }
    }
    let pieces = futures_util::stream::unfold(Some(going), move |state| {
        let (head, usage) = (head.clone(), a.usage);
        async move {
            let mut going = state?;
            let (text, next) = match going.wait().await {
                Some(done) => (events(&head, done, usage), None),
                None => (": still looking\n\n".to_string(), Some(going)),
            };
            Some((Ok::<_, std::convert::Infallible>(Bytes::from(text)), next))
        }
    });
    let mut out = Response::new(Body::from_stream(pieces));
    let headers = out.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    out
}

/// Fusion's own count of a question's tokens is under Settings › Costs; an app has none to pay for.
fn none_counted() -> Value {
    json!({"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0})
}

/// The answer as the events of a streamed one.
fn events(head: &Value, done: Result<String, String>, usage: bool) -> String {
    let say = |v: Value| format!("data: {v}\n\n");
    let text = match done {
        Ok(t) => t,
        Err(e) => {
            return say(json!({"error": {"message": e, "type": "server_error"}}))
                + "data: [DONE]\n\n";
        }
    };
    let chunk = |choices: Value| {
        let mut c = head.clone();
        c["object"] = json!("chat.completion.chunk");
        c["choices"] = choices;
        c
    };
    let delta =
        |d: Value, end: Value| chunk(json!([{"index": 0, "delta": d, "finish_reason": end}]));
    let mut out = say(delta(
        json!({"role": "assistant", "content": ""}),
        Value::Null,
    ));
    for line in text.split_inclusive('\n') {
        out += &say(delta(json!({"content": line}), Value::Null));
    }
    out += &say(delta(json!({}), json!("stop")));
    if usage {
        let mut c = chunk(json!([]));
        c["usage"] = none_counted();
        out += &say(c);
    }
    out + "data: [DONE]\n\n"
}

pub fn router(ask: AskState, home: &Path) -> Router<Original> {
    let s = Askers {
        apps: Arc::new(Apps::new(home)),
        ask,
    };
    Router::new()
        .route("/api/app-keys", get(list).post(add))
        .route("/api/app-keys/{id}", delete(remove))
        .route("/library/v1/models", get(models))
        .route("/library/v1/chat/completions", post(completions))
        .with_state(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_a_question_and_what_was_said_before() {
        let a = asked(&json!({"model": "fusion-deep", "stream": true, "temperature": 0.2, "tools": [{"type": "function"}],
            "messages": [{"role": "system", "content": "Be brief."}, {"role": "user", "content": "Who called?"},
                         {"role": "assistant", "content": "Clara did."}, {"role": "tool", "content": "x"},
                         {"role": "user", "content": [{"type": "text", "text": "And "}, {"type": "text", "text": "when?"}]}]}))
        .unwrap();
        assert_eq!(a.question, "And \nwhen?");
        assert!(a.deep && a.stream && !a.usage);
        assert_eq!(a.before.len(), 3);
        assert_eq!(
            a.before[0]["content"],
            "How this app wants its answers: Be brief."
        );
        for bad in [
            json!({"messages": []}),
            json!({"messages": [{"role": "assistant", "content": "Hello"}]}),
            json!({"model": "gpt-4o", "messages": [{"role": "user", "content": "Hi"}]}),
            json!({"n": 2, "messages": [{"role": "user", "content": "Hi"}]}),
        ] {
            assert!(asked(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn it_only_reads() {
        let a = asked(&json!({"act": true, "fixes": true, "dirs": ["/"], "messages": [{"role": "user", "content": "Hi"}]}))
            .unwrap();
        let q = question(&a, None);
        for k in ["fixes", "assistant", "act", "sandbox_write"] {
            assert_eq!(q[k], false, "{k}");
        }
        assert_eq!((&q["dirs"], &q["folders"]), (&json!([]), &json!([])));
        assert!(q.get("chat_id").is_none());
        assert_eq!(question(&a, Some(4))["chat_id"], 4);
    }

    #[test]
    fn a_key_is_shown_once_and_can_be_taken_away() {
        let dir = std::env::temp_dir().join(format!("app-keys-{}", random(8).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let apps = Apps::new(&dir);
        assert!(apps.add("  ").is_err());
        let key = apps.add("Notes app").unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {key}").parse().unwrap(),
        );
        let who = apps.who(&h).unwrap().unwrap();
        assert_eq!(who.name, "Notes app");
        let kept = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!kept.contains(&key) && !apps.view().unwrap().to_string().contains(&who.key));
        apps.remember("a".into(), 7);
        assert_eq!(apps.chat_of("a"), Some(7));
        for n in 0..REMEMBERED {
            apps.remember(format!("b{n}"), 1);
        }
        assert_eq!(apps.chat_of("a"), None);
        assert!(apps.remove(&who.id).unwrap() && apps.who(&h).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_streamed_answer_is_what_openai_clients_read() {
        let head = json!({"id": "chatcmpl-a1", "created": 1, "model": "fusion"});
        let out = events(&head, Ok("One.\nTwo.".into()), true);
        let all: Vec<Value> = out
            .split("\n\n")
            .filter_map(|e| e.strip_prefix("data: "))
            .filter(|e| *e != "[DONE]")
            .map(|e| serde_json::from_str(e).unwrap())
            .collect();
        let text: String = all
            .iter()
            .filter_map(|c| c["choices"][0]["delta"]["content"].as_str())
            .collect();
        assert_eq!(text, "One.\nTwo.");
        assert_eq!(all[all.len() - 2]["choices"][0]["finish_reason"], "stop");
        assert!(all.last().unwrap()["usage"].is_object());
        assert!(out.ends_with("data: [DONE]\n\n"));
        assert!(events(&head, Err("no".into()), false).contains("server_error"));
        assert_eq!(
            with_sources(
                "Clara [#1].",
                &json!([{"kind": "recording", "id": 1, "name": "The call"},
                        {"kind": "web", "n": 1, "title": "Tides", "url": "https://tides.example"}])
            ),
            "Clara [#1].\n\nSources:\n- #1 The call\n- W1 Tides <https://tides.example>"
        );
    }
}
