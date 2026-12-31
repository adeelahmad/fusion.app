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
use axum::routing::{get, post, put};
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

pub(crate) fn ok(v: Value) -> Response {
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

/// Marks an answer good or not: `{good: true|false|null, note}` (ADR-210).
async fn rate(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    match body(&b).map(|v| s.ask.rate(&id, &v)) {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => refused(e),
        Err(r) => r.into_response(),
    }
}

/// The other versions of a conversation's questions, and how its answers are marked.
async fn versions(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    guarded!(s, m, h);
    match s.ask.versions(id) {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

/// One of them shown; the one shown until now is kept in its place.
async fn show_version(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path((id, version)): Path<(i64, i64)>,
) -> Response {
    guarded!(s, m, h);
    match s.ask.show_version(id, version) {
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

/// A request's fields: a JSON body's, else the query's (as text).
fn given(q: &std::collections::HashMap<String, String>, b: &Bytes) -> Result<Value, Denied> {
    if !b.is_empty() {
        return body(b);
    }
    Ok(Value::Object(
        q.iter().map(|(k, v)| (k.clone(), json!(v))).collect(),
    ))
}

/// Conversations exported (ADR-116): GET ?chats=1,2|all&format=json|jsonl|md|html|pdf&combine=1&system=0&steps=0,
/// or the same as a JSON body. The file comes back to save; with inline=1 a text format comes back as JSON
/// ({name, mime, text}), for the MCP tools.
async fn export(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v = match given(&q, &b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let o = match fusion_ask::export::Options::from_json(&v) {
        Ok(o) => o,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    let inline = fusion_ask::export::flag(&v["inline"], false);
    let ask = s.ask.clone();
    let chats = v.get("chats").cloned().unwrap_or(Value::Null);
    let made = tokio::task::spawn_blocking(move || ask.export_chats(&chats, &o)).await;
    let file = match made {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => return refused(e),
        Err(_) => {
            return fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the export stopped part way: try again",
            );
        }
    };
    if inline {
        return match String::from_utf8(file.bytes) {
            Ok(text) => ok(json!({"name": file.name, "mime": file.mime, "text": text})),
            Err(_) => fail(
                StatusCode::BAD_REQUEST,
                "this export isn't text (a PDF or a zip): download it instead of asking for it inline",
            ),
        };
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, file.mime.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", file.name.replace('"', "")),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        file.bytes,
    )
        .into_response()
}

/// Every conversation that has a message (Ask's, a recording's, a collection's), newest first.
async fn chat_list(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    let ask = s.ask.clone();
    match tokio::task::spawn_blocking(move || ask.chat_list()).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => refused(e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "couldn't list the conversations: try again",
        ),
    }
}

/// Runs `f` off the server's own threads; `what` is said when it falls over.
async fn aside<T: Send + 'static>(
    what: &'static str,
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Response> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(refused(e)),
        Err(_) => Err(fail(StatusCode::INTERNAL_SERVER_ERROR, what)),
    }
}

fn said(r: Result<Value, Response>) -> Response {
    r.map_or_else(|r| r, ok)
}

/// The Chats page's list (ADR-220): GET ?q=&source=chatgpt&starred=1&own=1&limit=&offset=.
async fn history(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    guarded!(s, m, h);
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    let yes = |k: &str| fusion_ask::export::flag(&json!(get(k)), false);
    let which = fusion_ask::kept::Which {
        q: get("q"),
        source: get("source"),
        starred: yes("starred"),
        own: yes("own"),
        id: get("id").parse().ok(),
    };
    let number = |k: &str, or: usize| get(k).parse().unwrap_or(or);
    let (limit, offset) = (number("limit", 60), number("offset", 0));
    let ask = s.ask.clone();
    said(
        aside("couldn't list the chats: try again", move || {
            ask.history(&which, limit, offset)
        })
        .await,
    )
}

/// Renames or stars a chat: PUT {title?, starred?}.
async fn change_chat(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<i64>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ask = s.ask.clone();
    said(
        aside("the chat wasn't changed: try again", move || {
            ask.change_chat(id, &v)
        })
        .await,
    )
}

/// Deletes chats for good: POST {chats: [1, 2]}.
async fn remove_chats(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ids: Vec<i64> = v["chats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    if ids.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "which chats? Give their numbers");
    }
    let ask = s.ask.clone();
    said(
        aside("the chats weren't deleted: try again", move || {
            for id in &ids {
                ask.delete_chat(*id)?;
            }
            Ok(json!({"deleted": ids.len()}))
        })
        .await,
    )
}

/// A file kept with a chat. Only what can't run anything is shown in the browser; the rest is saved.
async fn chat_file(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path((id, name)): Path<(i64, String)>,
) -> Response {
    guarded!(s, m, h);
    let missing = || fail(StatusCode::NOT_FOUND, "that file isn't with this chat");
    if name != fusion_ask::service::safe_name(&name) {
        return missing();
    }
    let path = s.ask.attachments_dir(id).join(&name);
    let read = tokio::task::spawn_blocking(move || fusion_crypt::door::read(path)).await;
    let Ok(Ok(bytes)) = read else {
        return missing();
    };
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    let shown = match ext.as_deref().unwrap_or_default() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "pdf" => Some("application/pdf"),
        "wav" => Some("audio/wav"),
        "mp3" => Some("audio/mpeg"),
        "mp4" => Some("video/mp4"),
        // (words, whatever they'd do as a page)
        _ if !bytes.iter().take(8192).any(|b| *b == 0) && std::str::from_utf8(&bytes).is_ok() => {
            Some("text/plain; charset=utf-8")
        }
        _ => None,
    };
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                shown.unwrap_or("application/octet-stream"),
            ),
            (
                header::CONTENT_DISPOSITION,
                if shown.is_some() {
                    "inline"
                } else {
                    "attachment"
                },
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        bytes,
    )
        .into_response()
}

/// How the last import of chats went, and the one at work.
async fn imported(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(crate::chats_in::state())
}

/// Brings chats in from another app's export: POST {uploads: [id]} (sent to /api/import/upload) or {paths: [...]}.
async fn import(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ask = s.ask.clone();
    said(
        aside("the chats weren't brought in: try again", move || {
            Ok(crate::chats_in::start(ask, &v)?)
        })
        .await,
    )
}

/// Takes the last import back out: POST {batch}.
async fn undo_import(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ask = s.ask.clone();
    said(
        aside("the import wasn't undone: try again", move || {
            Ok(crate::chats_in::undo(&ask, &v)?)
        })
        .await,
    )
}

/// What the AI read in these conversations: GET ?chats=1,2|all&cited=1.
async fn chats_read(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    guarded!(s, m, h);
    let chats = q.get("chats").map_or(Value::Null, |c| json!(c));
    let cited = fusion_ask::export::flag(&q.get("cited").map_or(Value::Null, |c| json!(c)), false);
    let ask = s.ask.clone();
    match tokio::task::spawn_blocking(move || ask.chats_read(&chats, cited)).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => refused(e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "couldn't read the conversations: try again",
        ),
    }
}

/// A collection of what the AI read in these conversations: POST {chats, name?, description?, cited?}.
async fn chats_collection(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ask = s.ask.clone();
    match tokio::task::spawn_blocking(move || ask.collection_from_chats(&v)).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => refused(e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the collection wasn't made: try again",
        ),
    }
}

/// The newest questions looked at for ones Ask's own model could learn from.
const LOOKED_AT: usize = 400;

/// The person's own requests that could teach Ask's model, and what each came to (ADR-183).
async fn teachable(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    let ask = s.ask.clone();
    let got = tokio::task::spawn_blocking(move || {
        let st = crate::added::api().store().map_err(|e| e.message)?;
        crate::ask_model::requests(&st, &ask.did(LOOKED_AT)?)
    });
    match got.await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "couldn't list your requests: try again",
        ),
    }
}

/// Some of them picked: `{runs: [...]}`.
async fn teach_with(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    let ids: Vec<String> = v["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(str::to_string))
        .collect();
    let ask = s.ask.clone();
    let got = tokio::task::spawn_blocking(move || {
        let st = crate::added::api().store().map_err(|e| e.message)?;
        crate::ask_model::pick(&st, &ask.did(LOOKED_AT)?, &ids)
    });
    match got.await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "your requests weren't kept: try again",
        ),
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

async fn remove_meaning(State(s): State<AskState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match body(&b) {
        Ok(v) => v,
        Err(r) => return r.into_response(),
    };
    match s.ask.remove_meaning_index(&v) {
        Ok(v) => ok(v),
        Err(e) => refused(e),
    }
}

async fn stop_meaning(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    ok(s.ask.stop_meaning())
}

/// Everything a conversation changed, oldest first: what its AI corrected in the archive (Ask's own list), and what
/// the assistant did in it with Fusion's actions.
fn changes_of(s: &AskState, chat: i64) -> Result<Vec<Value>, String> {
    let mut all = s.ask.changes(chat)?;
    all.extend(
        crate::assistant::shared(&crate::assistant::home())
            .steps(Some(chat))
            .into_iter()
            .map(|st| {
                json!({"id": st.id, "at": st.at, "tool": st.tool, "label": st.label, "detail": st.detail(),
                       "can_undo": st.can_undo(), "undone": st.undone})
            }),
    );
    all.sort_by(|a, b| {
        let at = |v: &Value| v["at"].as_f64().unwrap_or(0.0);
        at(a).total_cmp(&at(b))
    });
    Ok(all)
}

async fn undo_one(s: &AskState, chat: i64, id: &str) -> Result<(), String> {
    if id.starts_with('f') {
        let (ask, id) = (s.ask.clone(), id.to_string());
        return tokio::task::spawn_blocking(move || ask.undo_change(chat, &id))
            .await
            .map_err(|e| e.to_string())?
            .map(|_| ())
            .map_err(|e| e.0);
    }
    let a = crate::assistant::shared(&crate::assistant::home());
    if !a.steps(Some(chat)).iter().any(|x| x.id == id) {
        return Err("this conversation has no such change".into());
    }
    a.undo(id).await.map(|_| ())
}

async fn chat_changes(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    guarded!(s, m, h);
    match changes_of(&s, id) {
        Ok(v) => ok(json!({"changes": v})),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Undoes one change (`f12`, or an assistant step's id), `last` for the newest that can be, or with `all` every one that
/// can be, newest first. Answers
/// `{undone, failed: [{id, label, why}], changes}`.
async fn undo_changes(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Path((chat, change)): Path<(i64, String)>,
) -> Response {
    guarded!(s, m, h);
    let wanted: Vec<Value> = match changes_of(&s, chat) {
        Ok(v) if change == "all" => v
            .into_iter()
            .rev()
            .filter(|c| c["can_undo"] == true)
            .collect(),
        Ok(v) if change == "last" => v
            .into_iter()
            .rev()
            .find(|c| c["can_undo"] == true)
            .into_iter()
            .collect(),
        Ok(v) => v
            .into_iter()
            .filter(|c| c["id"] == change.as_str())
            .collect(),
        Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    if wanted.is_empty() && change != "all" {
        return fail(
            StatusCode::NOT_FOUND,
            "this conversation has no such change",
        );
    }
    let (mut undone, mut failed) = (0, Vec::new());
    for c in &wanted {
        match undo_one(&s, chat, c["id"].as_str().unwrap_or_default()).await {
            Ok(()) => undone += 1,
            Err(why) if change != "all" => return fail(StatusCode::CONFLICT, &why),
            Err(why) => failed.push(json!({"id": c["id"], "label": c["label"], "why": why})),
        }
    }
    ok(
        json!({"undone": undone, "failed": failed, "changes": changes_of(&s, chat).unwrap_or_default()}),
    )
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

pub(crate) fn sse(
    stream: impl Stream<Item = Result<Event, Infallible>> + Send + 'static,
) -> impl IntoResponse {
    (
        [("cache-control", "no-cache"), ("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))),
    )
}

/// The Ask routes; every other request still goes to the original.
/// Ask's routes (for the 405 answers' Allow when the front door runs without the original).
pub const ROUTES: [&str; 34] = [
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
    "GET /api/ask/chats/{id}/changes",
    "POST /api/ask/chats/{id}/changes/{change}/undo",
    "GET /api/ask/meaning",
    "POST /api/ask/meaning/build",
    "POST /api/ask/meaning/stop",
    "POST /api/ask/meaning/remove",
    "GET /api/ask/chats",
    "GET /api/ask/history",
    "PUT /api/ask/chats/{id}",
    "POST /api/ask/chats/remove",
    "GET /api/ask/chats/{id}/files/{name}",
    "GET /api/ask/import",
    "POST /api/ask/import",
    "POST /api/ask/import/undo",
    "GET /api/ask/export",
    "POST /api/ask/export",
    "GET /api/ask/read",
    "GET /api/ask/teach",
    "POST /api/ask/teach",
    "POST /api/ask/collection",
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
        .route("/api/ask/runs/{id}/rating", post(rate))
        .route("/api/ask/chats/{id}/versions", get(versions))
        .route(
            "/api/ask/chats/{id}/versions/{version}/show",
            post(show_version),
        )
        .route("/api/ask/settings", get(get_settings).put(put_settings))
        .route("/api/ask/settings/test", post(test))
        .route(
            "/api/ask/chats/{id}/settings",
            get(get_chat_settings).put(put_chat_settings),
        )
        .route("/api/ask/chats/{id}/changes", get(chat_changes))
        .route(
            "/api/ask/chats/{id}/changes/{change}/undo",
            post(undo_changes),
        )
        .route("/api/ask/meaning", get(meaning))
        .route("/api/ask/meaning/build", post(build_meaning))
        .route("/api/ask/meaning/stop", post(stop_meaning))
        .route("/api/ask/meaning/remove", post(remove_meaning))
        .route("/api/ask/chats", get(chat_list))
        .route("/api/ask/history", get(history))
        .route("/api/ask/chats/remove", post(remove_chats))
        .route("/api/ask/chats/{id}", put(change_chat))
        .route("/api/ask/chats/{id}/files/{name}", get(chat_file))
        .route("/api/ask/import", get(imported).post(import))
        .route("/api/ask/import/undo", post(undo_import))
        .route("/api/ask/export", get(export).post(export))
        .route("/api/ask/read", get(chats_read))
        .route("/api/ask/collection", post(chats_collection))
        .route("/api/ask/teach", get(teachable).post(teach_with))
        .with_state(state)
}
