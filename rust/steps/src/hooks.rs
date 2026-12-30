//! Webhooks (ADR-062): an HTTP call from outside starts a workflow, or lets a run waiting at a `hook.wait` step go on.
//!
//! - **What a hook is.** An entry in `<home>/hooks.json`: its id, the workflow it belongs to, what a call does
//!   (`action`: `start` a run, or `resume` the items waiting at this hook's `hook.wait` steps), the scope a started
//!   run takes when the call names none, on or off, and its last 20 calls (when, from where, what came of it). Its
//!   token is a secret: `<home>/hook-secrets.json`, kept in the Keychain, Credential Manager or Secret Service with
//!   the home's other secrets (ADR-042), on disk (owner-only) when the home keeps its secrets in files.
//! - **The call.** `POST /hooks/<id>` on Fusion's own address, and through the Cloudflare tunnel when it's
//!   connected (the MCP server hands `/hooks/…` here). The app's guard lets it through without signing in; the
//!   hook's token is the check: `Authorization: Bearer <token>`, `X-Fusion-Hook-Token: <token>`, or a GitHub-style
//!   `X-Hub-Signature-256: sha256=<HMAC-SHA256 of the body, keyed with the token>`. A wrong token and an unknown hook
//!   answer the same 401. The body is JSON (or nothing): for `start`, `{"scope": {...}}` as a run by hand takes it,
//!   or `{"ids": ["x12"]}`; for `resume`, `{"run", "item", "resource"}` narrow which waiting items go on, and the
//!   whole body is what `hook.wait` puts out on `payload`.
//! - **`hook.wait`.** A control step that holds its item (a `pending` answer, looked at again hourly) until its hook
//!   is called; `Runner::wake_item` then runs it at once. The call's body is kept in
//!   `<home>/hooks/payloads/<item>.json` until the item takes it.
//! - **Routes.** `GET|POST /api/hooks`, `GET|PATCH|DELETE /api/hooks/{id}`, `GET|POST /api/hooks/{id}/token` (see the
//!   token; a new one, the old one stops working), `POST /api/hooks/{id}/test` (a call as if from outside, signed in),
//!   `POST /hooks/{id}` (the call). Agents use the same routes.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{
    ItemFilter, ItemState, Port, PortType, RunId, RunOptions, Runner, Scope, StepError,
};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use crate::app_of;

/// The hooks (no secrets in it).
pub const FILE: &str = "hooks.json";
/// The hooks' tokens, by hook id: a secrets file (ADR-042).
pub const SECRETS: &str = "hook-secrets.json";
/// The path a hook is called at: `/hooks/<id>`.
pub const PREFIX: &str = "/hooks/";
/// The calls kept per hook.
pub const RECENT: usize = 20;
/// The step that waits for a hook.
pub const WAIT: &str = "hook.wait";
/// How long a waiting item sleeps before it looks again by itself (a call wakes it at once).
const LOOK_AGAIN_S: u64 = 3600;
/// The calls a minute a new hook takes, unless it's made with another number (0: no limit).
pub const PER_MINUTE: u32 = 60;
/// The most `per_minute` can be.
const MOST_PER_MINUTE: u64 = 100_000;
/// Most of a call's body kept with the call (for the Workflows page).
const PEEK: usize = 2048;

pub const ROUTES: [&str; 10] = [
    "GET /api/hooks",
    "POST /api/hooks",
    "GET /api/hooks/{id}",
    "PATCH /api/hooks/{id}",
    "DELETE /api/hooks/{id}",
    "GET /api/hooks/{id}/token",
    "POST /api/hooks/{id}/token",
    "POST /api/hooks/{id}/test",
    "POST /hooks/{id}",
    "GET /api/flows/runs/{run}/steps",
];

/// What a call does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// A run of the workflow, over the scope the call names (else the hook's).
    #[default]
    Start,
    /// The items waiting at this hook's `hook.wait` steps go on.
    Resume,
    /// An event (ADR-079): `{"name"?, "resource"|"resources"?, "data"?}` (the name `hook.<id>` when none is given;
    /// the whole body as its data when `data` isn't given), heard by `event:<name>` triggers, `flow.wait_event` steps
    /// and `cancel_on`.
    Event,
}

/// One call, as kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub at: f64,
    /// `local`, `tunnel` or `test`.
    pub via: String,
    pub status: u16,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<i64>,
    pub bytes: usize,
    /// The start of the body (text), for debugging.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peek: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hook {
    pub id: String,
    pub flow: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub action: Action,
    /// A started run's scope when the call names none (`{"by": "all"}` when this is None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Value>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The most calls taken in a minute (None: no limit); the rest get 429.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_minute: Option<u32>,
    pub created: f64,
    #[serde(default)]
    pub recent: Vec<Call>,
}

fn yes() -> bool {
    true
}

#[derive(Default, Serialize, Deserialize)]
struct HookFile {
    #[serde(default)]
    hooks: Vec<Hook>,
}

/// One writer of hooks.json and hook-secrets.json at a time in this process.
static LOCK: Mutex<()> = Mutex::new(());

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn io(e: impl std::fmt::Display) -> PyError {
    PyError::new("OSError", e.to_string())
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

fn lookup_error(message: impl Into<String>) -> PyError {
    PyError::new("LookupError", message)
}

/// The hooks in the home (none when the file isn't there).
pub fn load(home: &Path) -> Vec<Hook> {
    std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<HookFile>(&b).ok())
        .map(|f| f.hooks)
        .unwrap_or_default()
}

fn save(home: &Path, hooks: &[Hook]) -> Result<()> {
    let body = serde_json::to_vec_pretty(&json!({"hooks": hooks})).map_err(io)?;
    fusion_config::vault::write_disk(&home.join(FILE), &body, false).map_err(io)
}

fn tokens(home: &Path) -> BTreeMap<String, String> {
    fusion_config::vault::read(home, SECRETS)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_tokens(home: &Path, t: &BTreeMap<String, String>) -> Result<()> {
    let body = serde_json::to_vec_pretty(t).map_err(io)?;
    fusion_config::vault::write_or_disk(home, SECRETS, &body).map_err(io)
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| io(format!("no random bytes: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// A new token: `fh_` and 64 hex digits (256 bits).
pub fn new_token() -> Result<String> {
    Ok(format!("fh_{}", random_hex(32)?))
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn hex_of(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The call carries the hook's token: as a Bearer header, as `X-Fusion-Hook-Token`, or as the HMAC-SHA256 of the body
/// keyed with it (`X-Hub-Signature-256: sha256=<hex>`, as GitHub signs).
pub fn authorized(token: &str, header: &dyn Fn(&str) -> Option<String>, body: &[u8]) -> bool {
    if token.is_empty() {
        return false;
    }
    if let Some(a) = header("authorization") {
        let given = a
            .strip_prefix("Bearer ")
            .or_else(|| a.strip_prefix("bearer "))
            .unwrap_or("")
            .trim();
        if same(given.as_bytes(), token.as_bytes()) {
            return true;
        }
    }
    if let Some(t) = header("x-fusion-hook-token")
        && same(t.trim().as_bytes(), token.as_bytes())
    {
        return true;
    }
    if let Some(sig) = header("x-hub-signature-256")
        && let Some(given) = sig.trim().strip_prefix("sha256=").and_then(hex_of)
        && let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(token.as_bytes())
    {
        mac.update(body);
        return mac.verify_slice(&given).is_ok();
    }
    false
}

/// A hook as the API shows it (no token).
fn view(h: &Hook) -> Value {
    let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        m.insert("path".into(), json!(format!("{PREFIX}{}", h.id)));
        m.insert(
            "last".into(),
            h.recent.last().map_or(Value::Null, |c| json!(c)),
        );
    }
    v
}

fn ok(v: Value) -> Reply {
    Reply::ok(py_of_json(&v))
}

fn with_status(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: py_of_json(&v),
    }
}

fn object(req: &Request) -> Result<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(value_error("the body is a JSON object")),
        Err(e) => Err(value_error(format!("the body isn't JSON: {e}"))),
    }
}

fn action_of(v: Option<&Value>) -> Result<Option<Action>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s == "start" => Ok(Some(Action::Start)),
        Some(Value::String(s)) if s == "resume" => Ok(Some(Action::Resume)),
        Some(Value::String(s)) if s == "event" => Ok(Some(Action::Event)),
        Some(_) => Err(value_error(
            "action: \"start\" (a call starts a run), \"resume\" (a call lets items waiting at its hook.wait steps go on) or \"event\" (a call sends an event)",
        )),
    }
}

/// `per_minute` as given: 0 is no limit.
fn per_minute(v: &Value) -> Result<Option<u32>> {
    match v {
        Value::Null => Ok(None),
        v => match v.as_u64().filter(|n| *n <= MOST_PER_MINUTE) {
            Some(0) => Ok(None),
            Some(n) => Ok(u32::try_from(n).ok()),
            None => Err(value_error(format!(
                "per_minute: the most calls taken in a minute, 1 to {MOST_PER_MINUTE}, or 0 for no limit"
            ))),
        },
    }
}

/// When each hook's calls of the last minute came (this process's; a restart starts afresh).
static TAKEN: Mutex<BTreeMap<String, VecDeque<f64>>> = Mutex::new(BTreeMap::new());

/// Takes one more call at `at` when fewer than `most` came in the minute before; else the seconds until one can.
fn take(calls: &mut VecDeque<f64>, most: u32, at: f64) -> std::result::Result<(), u64> {
    // (a clock put back doesn't hold calls for longer than a minute)
    while calls.front().is_some_and(|t| at - t >= 60.0 || *t > at) {
        calls.pop_front();
    }
    match calls.front() {
        Some(first) if calls.len() >= most as usize => {
            Err((first + 60.0 - at).ceil().clamp(1.0, 60.0) as u64)
        }
        _ => {
            calls.push_back(at);
            Ok(())
        }
    }
}

/// Whether the hook takes this call now, or how many seconds from now.
fn within_limit(hook: &Hook) -> std::result::Result<(), u64> {
    let Some(most) = hook.per_minute else {
        return Ok(());
    };
    let mut taken = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    take(taken.entry(hook.id.clone()).or_default(), most, now())
}

fn scope_given(v: Option<&Value>) -> Result<Option<Option<Value>>> {
    match v {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v @ Value::Object(_)) => Ok(Some(Some(v.clone()))),
        Some(_) => Err(value_error(
            "scope: {\"by\": \"all\"}, {\"by\": \"collection\", \"id\": ...}, {\"by\": \"search\", \"q\": ...} or {\"by\": \"ids\", \"ids\": [...]}",
        )),
    }
}

fn runner_of() -> Result<Arc<Runner>> {
    fusion_flow::runner().ok_or_else(|| PyError::new("RuntimeError", crate::api::NOT_RUNNING))
}

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/hooks" => {
            let flow = req.q_given("flow");
            let hooks: Vec<Value> = load(&home)
                .iter()
                .filter(|h| flow.is_none_or(|f| h.flow == f))
                .map(view)
                .collect();
            Ok(ok(json!({"hooks": hooks, "prefix": PREFIX})))
        }
        "POST /api/hooks" => create(&home, req),
        "GET /api/hooks/{id}" => {
            let id = req.param("id");
            let h = load(&home)
                .into_iter()
                .find(|h| h.id == id)
                .ok_or_else(|| lookup_error(format!("no hook '{id}'")))?;
            let waiting = match (h.action, fusion_flow::runner()) {
                (Action::Resume, Some(r)) => waiting(&r, &h, &Map::new()).len(),
                _ => 0,
            };
            let mut v = view(&h);
            if let Value::Object(m) = &mut v {
                m.insert("waiting".into(), json!(waiting));
            }
            Ok(ok(v))
        }
        "PATCH /api/hooks/{id}" => change(&home, req),
        "DELETE /api/hooks/{id}" => {
            let id = req.param("id");
            let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut hooks = load(&home);
            let before = hooks.len();
            hooks.retain(|h| h.id != id);
            if hooks.len() == before {
                return Err(lookup_error(format!("no hook '{id}'")));
            }
            save(&home, &hooks)?;
            let mut t = tokens(&home);
            t.remove(id);
            save_tokens(&home, &t)?;
            Ok(ok(json!({"ok": true, "deleted": id})))
        }
        "GET /api/hooks/{id}/token" => {
            let id = req.param("id");
            if !load(&home).iter().any(|h| h.id == id) {
                return Err(lookup_error(format!("no hook '{id}'")));
            }
            let token = tokens(&home).get(id).cloned().unwrap_or_default();
            Ok(ok(json!({"token": token})))
        }
        "POST /api/hooks/{id}/token" => {
            let id = req.param("id");
            let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if !load(&home).iter().any(|h| h.id == id) {
                return Err(lookup_error(format!("no hook '{id}'")));
            }
            let token = new_token()?;
            let mut t = tokens(&home);
            t.insert(id.to_string(), token.clone());
            save_tokens(&home, &t)?;
            Ok(ok(json!({"token": token})))
        }
        "POST /api/hooks/{id}/test" => {
            let (status, v) = deliver(api, req.param("id"), &|_| None, &req.body, "test");
            Ok(with_status(status, v))
        }
        "POST /hooks/{id}" => {
            let via = match req.header("x-fusion-via") {
                Some("tunnel") => "tunnel",
                _ => "local",
            };
            let header = |k: &str| req.header(k).map(str::to_string);
            let (status, v) = deliver(api, req.param("id"), &header, &req.body, via);
            if let Some(wait) = v.get("retry_after_s").and_then(Value::as_u64) {
                return Ok(Reply::Raw {
                    status,
                    headers: vec![
                        ("Content-Type".into(), "application/json".into()),
                        ("Retry-After".into(), wait.to_string()),
                    ],
                    body: v.to_string().into_bytes(),
                });
            }
            Ok(with_status(status, v))
        }
        "GET /api/flows/runs/{run}/steps" => {
            let runner = runner_of()?;
            let run = RunId(req.param("run").to_string());
            match runner.step_stats(&run) {
                Ok(s) => {
                    runner
                        .run_info(&run)
                        .map_err(|e| lookup_error(e.to_string()))?;
                    Ok(ok(json!({"steps": s})))
                }
                Err(e) => Err(PyError::new("RuntimeError", e.to_string())),
            }
        }
        _ => Err(lookup_error(format!("no route {route}"))),
    }
}

fn create(home: &Path, req: &Request) -> Result<Reply> {
    let b = object(req)?;
    let flow = b
        .get("flow")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| value_error("flow: the workflow the hook belongs to"))?
        .to_string();
    let known = fusion_flow::runner().is_some_and(|r| r.flow(&flow).is_some())
        || crate::files::FlowFiles::for_home(home)
            .read(&flow)
            .is_some()
        || crate::builtin::is_builtin(&flow);
    if !known {
        return Err(lookup_error(format!("no flow '{flow}'")));
    }
    let action = action_of(b.get("action"))?.unwrap_or_default();
    let scope = scope_given(b.get("scope"))?.flatten();
    let title = b
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let per_minute = match b.get("per_minute") {
        None | Some(Value::Null) => Some(PER_MINUTE),
        Some(v) => per_minute(v)?,
    };
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hooks = load(home);
    let id = loop {
        let id = format!("h{}", random_hex(6)?);
        if !hooks.iter().any(|h| h.id == id) {
            break id;
        }
    };
    let token = new_token()?;
    let mut t = tokens(home);
    t.insert(id.clone(), token.clone());
    save_tokens(home, &t)?;
    let h = Hook {
        id,
        flow,
        title,
        action,
        scope,
        enabled: true,
        per_minute,
        created: now(),
        recent: Vec::new(),
    };
    hooks.push(h.clone());
    save(home, &hooks)?;
    Ok(with_status(201, json!({"hook": view(&h), "token": token})))
}

fn change(home: &Path, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    let b = object(req)?;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hooks = load(home);
    let h = hooks
        .iter_mut()
        .find(|h| h.id == id)
        .ok_or_else(|| lookup_error(format!("no hook '{id}'")))?;
    for (k, v) in &b {
        match k.as_str() {
            "title" => {
                h.title = v
                    .as_str()
                    .ok_or_else(|| value_error("title: text"))?
                    .trim()
                    .to_string()
            }
            "enabled" => {
                h.enabled = v
                    .as_bool()
                    .ok_or_else(|| value_error("enabled: true or false"))?
            }
            "action" => {
                if let Some(a) = action_of(Some(v))? {
                    h.action = a;
                }
            }
            "scope" => h.scope = scope_given(Some(v))?.flatten(),
            "per_minute" => h.per_minute = per_minute(v)?,
            other => {
                return Err(value_error(format!(
                    "PATCH changes title, enabled, action, scope and per_minute, not {other}"
                )));
            }
        }
    }
    let v = view(h);
    save(home, &hooks)?;
    Ok(ok(v))
}

/// Keeps a call with its hook (the last [`RECENT`]).
fn remember(home: &Path, id: &str, call: Call) {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hooks = load(home);
    if let Some(h) = hooks.iter_mut().find(|h| h.id == id) {
        h.recent.push(call);
        let over = h.recent.len().saturating_sub(RECENT);
        h.recent.drain(..over);
        if let Err(e) = save(home, &hooks) {
            log::warn!("hooks: can't keep the call to {id}: {}", e.message);
        }
    }
}

fn peek(body: &[u8]) -> String {
    let end = body.len().min(PEEK);
    let mut s = String::from_utf8_lossy(&body[..end]).into_owned();
    if body.len() > end {
        s.push('…');
    }
    s
}

/// A call to a hook: checked, done, kept. `test` is the signed-in owner's own call (no token asked).
pub fn deliver(
    api: &Arc<Api>,
    id: &str,
    header: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
    via: &str,
) -> (u16, Value) {
    let home = fusion_reads::api::home(api);
    let Some(hook) = load(&home).into_iter().find(|h| h.id == id) else {
        if via == "test" {
            return (404, json!({"error": format!("no hook '{id}'")}));
        }
        return (
            401,
            json!({"error": "unknown hook, or the token is wrong: send it as Authorization: Bearer <token>"}),
        );
    };
    let token = tokens(&home).get(id).cloned().unwrap_or_default();
    if via != "test" && !authorized(&token, header, body) {
        return (
            401,
            json!({"error": "unknown hook, or the token is wrong: send it as Authorization: Bearer <token>"}),
        );
    }
    let mut call = Call {
        at: now(),
        via: via.to_string(),
        bytes: body.len(),
        peek: peek(body),
        ..Call::default()
    };
    let (status, answer) = if !hook.enabled {
        (
            403,
            json!({"error": "this hook is off: turn it on in Workflows › the workflow › Triggers"}),
        )
    } else if let Some(wait) = (via != "test").then(|| within_limit(&hook).err()).flatten() {
        too_many(&hook, wait)
    } else {
        let payload: Value = if body.iter().all(u8::is_ascii_whitespace) {
            json!({})
        } else {
            match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(_) => json!({"text": String::from_utf8_lossy(body)}),
            }
        };
        match run_hook(api, &home, &hook, &payload) {
            Ok((status, v)) => (status, v),
            Err(e) => (
                match e.kind {
                    "ValueError" => 400,
                    "LookupError" => 404,
                    _ => 500,
                },
                json!({"error": e.message}),
            ),
        }
    };
    call.status = status;
    call.message = answer
        .get("message")
        .or_else(|| answer.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    call.run = answer
        .get("run")
        .and_then(Value::as_str)
        .map(str::to_string);
    call.items = answer
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    // (one refusal of a burst is kept, so the calls that came through stay in the list)
    if status != 429 || hook.recent.last().is_none_or(|c| c.status != 429) {
        remember(&home, id, call);
    }
    (status, answer)
}

fn too_many(hook: &Hook, wait: u64) -> (u16, Value) {
    (
        429,
        json!({
            "error": format!(
                "this hook takes {} calls a minute and has had them: try again in {wait} s",
                hook.per_minute.unwrap_or_default()
            ),
            "retry_after_s": wait,
        }),
    )
}

fn run_hook(api: &Arc<Api>, home: &Path, hook: &Hook, payload: &Value) -> Result<(u16, Value)> {
    let runner = runner_of()?;
    let given = payload.as_object().cloned().unwrap_or_default();
    match hook.action {
        Action::Start => {
            if runner.flow(&hook.flow).is_none() {
                return Err(value_error(format!(
                    "the workflow '{}' isn't taken by the engine (it's gone, or has problems)",
                    hook.flow
                )));
            }
            let scope_v = match (given.get("scope"), given.get("ids")) {
                (Some(s), _) => s.clone(),
                (None, Some(ids)) => json!({"by": "ids", "ids": ids}),
                _ => hook.scope.clone().unwrap_or(json!({"by": "all"})),
            };
            let scope = crate::api::scope_of(api, Some(&scope_v))?;
            // a run with no resource (ADR-113) works on what was sent: the payload is its input's value
            let input = match scope {
                Scope::None => {
                    let mut sent = given.clone();
                    sent.remove("scope");
                    Some(json!({"value": Value::Object(sent)}))
                }
                _ => None,
            };
            let opts = RunOptions {
                hook: Some(hook.id.clone()),
                input,
                ..RunOptions::default()
            };
            match runner.start_run(&hook.flow, scope, opts) {
                Ok(run) => Ok((
                    202,
                    json!({"ok": true, "run": run.as_str(), "message": format!("run {} started", run.as_str()),
                           "page": format!("/workflows/runs/{}", run.as_str())}),
                )),
                Err(ps) => {
                    let first = ps
                        .first()
                        .map(|p| p.message.clone())
                        .unwrap_or_else(|| "the run couldn't start".into());
                    Ok((400, json!({"error": first, "problems": ps})))
                }
            }
        }
        Action::Resume => {
            let found = waiting(&runner, hook, &given);
            if found.is_empty() {
                return Ok((
                    409,
                    json!({"error": "nothing is waiting for this hook now (a run of the workflow reaches its hook.wait step first)"}),
                ));
            }
            let dir = payloads(home);
            std::fs::create_dir_all(&dir).map_err(io)?;
            let mut woke = Vec::new();
            for item in &found {
                let body = serde_json::to_vec(payload).map_err(io)?;
                // (locked when the library is, whole or not at all, and only this user's to read)
                let part = dir.join(format!("{item}.part"));
                fusion_crypt::door::write(&part, &body[..]).map_err(io)?;
                std::fs::rename(&part, dir.join(format!("{item}.json"))).map_err(io)?;
                if runner.wake_item(*item).unwrap_or(false) {
                    woke.push(*item);
                }
            }
            Ok((
                200,
                json!({"ok": true, "items": woke, "message": format!("{} item(s) go on", woke.len())}),
            ))
        }
        Action::Event => {
            let ev = hook_event(&hook.id, &given).map_err(value_error)?;
            let name = ev.name.clone();
            runner.send_event(ev);
            Ok((
                202,
                json!({"ok": true, "event": name, "message": format!("event {name} sent")}),
            ))
        }
    }
}

/// The event a hook with the `event` action sends for a call's body.
pub fn hook_event(
    hook_id: &str,
    given: &Map<String, Value>,
) -> std::result::Result<fusion_flow::Event, String> {
    let mut req = Map::new();
    req.insert(
        "name".into(),
        given
            .get("name")
            .cloned()
            .unwrap_or_else(|| json!(format!("hook.{hook_id}"))),
    );
    for k in ["resource", "resources"] {
        if let Some(v) = given.get(k) {
            req.insert(k.into(), v.clone());
        }
    }
    req.insert(
        "data".into(),
        given
            .get("data")
            .cloned()
            .unwrap_or_else(|| Value::Object(given.clone())),
    );
    fusion_flow::Event::from_request(&Value::Object(req))
}

fn payloads(home: &Path) -> PathBuf {
    home.join("hooks").join("payloads")
}

/// The items waiting at this hook's `hook.wait` steps, in the workflow's runs that are going: all of them, or those
/// the call names (`run`, `item`, `resource`).
fn waiting(runner: &Runner, hook: &Hook, given: &Map<String, Value>) -> Vec<i64> {
    let want_run = given.get("run").and_then(Value::as_str);
    let want_item = given.get("item").and_then(Value::as_i64);
    let want_resource = match given.get("resource") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().trim_start_matches('x').parse().ok(),
        _ => None,
    };
    let mut out = Vec::new();
    let Ok(runs) = runner.runs(500) else {
        return out;
    };
    for r in runs.iter().filter(|r| {
        r.flow == hook.flow
            && matches!(r.state.as_str(), "running" | "paused")
            && want_run.is_none_or(|w| w == r.id)
    }) {
        let run = RunId(r.id.clone());
        let def = runner.run_definition(&run).unwrap_or(Value::Null);
        let nodes: Vec<String> = def
            .get("nodes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| {
                n.get("step").and_then(Value::as_str) == Some(WAIT)
                    && n.pointer("/params/hook").and_then(Value::as_str) == Some(hook.id.as_str())
            })
            .filter_map(|n| n.get("id").and_then(Value::as_str).map(str::to_string))
            .collect();
        for node in nodes {
            let f = ItemFilter {
                node: Some(node),
                states: vec![ItemState::Retry],
                ids: want_item.into_iter().collect(),
                resource: want_resource,
            };
            if let Ok(items) = runner.items(&run, &f, None, 1000) {
                out.extend(items.iter().map(|i| i.id));
            }
        }
    }
    out
}

/// The hook steps.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Wait::new())]
}

/// `hook.wait`: holds its item until its webhook is called.
pub struct Wait {
    spec: StepSpec,
}

impl Wait {
    fn new() -> Wait {
        Wait {
            spec: StepSpec::new(WAIT, 1, Class::Io)
                .title("Wait for a webhook")
                .doc(
                    "Holds each item here until the webhook named in `hook` is called (POST /hooks/<id> with its \
                     token; make one with action \"resume\" on the workflow's page). Puts out what it was given on \
                     `value` and the call's JSON body on `payload`. A call can name a run, an item or a resource to \
                     let only those go on. With `timeout_minutes`, an item whose call hasn't come by then fails, or \
                     goes on along `late`.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("passed on when the hook is called"))
                .output(Port::new("value", PortType::Any).doc("what it was given"))
                .output(Port::new("payload", PortType::Json).doc("the call's JSON body"))
                .output(Port::new("late", PortType::Any).doc("what it was given, when no call came in time and `on_timeout` is go_on"))
                .params(json!({"type": "object", "required": ["hook"], "properties": {
                    "hook": {"type": "string",
                             "description": "the id of the webhook (action \"resume\") that lets items go on"},
                    "timeout_minutes": {"type": "number", "title": "Time limit (minutes)", "default": 0, "minimum": 0,
                                        "description": "wait at most this long for the call (0: for as long as it takes)"},
                    "on_timeout": {"type": "string", "title": "When the time is up", "enum": ["fail", "go_on"], "default": "fail",
                                   "x-names": {"fail": "The item fails", "go_on": "It goes on along “late”"},
                                   "description": "what happens to an item whose call didn't come in time"}}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Wait {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let hook = ctx
            .params
            .get("hook")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                StepError::permanent("hook: the id of the webhook that lets items go on")
                    .with_kind("params")
            })?;
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let file = payloads(&fusion_reads::api::home(&app.api)).join(format!("{}.json", ctx.item));
        match fusion_crypt::door::read(&file) {
            Ok(b) => {
                let payload: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
                let _ = std::fs::remove_file(&file);
                let value = inputs.get("value").cloned().unwrap_or(Value::Bool(true));
                Ok(StepOutputs::default()
                    .value("value", value)
                    .value("payload", payload)
                    .value("late", Value::Null))
            }
            Err(_) => {
                let minutes = ctx
                    .params
                    .get("timeout_minutes")
                    .and_then(Value::as_f64)
                    .filter(|m| *m > 0.0);
                let Some(minutes) = minutes else {
                    return Err(StepError::pending(
                        LOOK_AGAIN_S,
                        format!("waiting for webhook {hook} to be called"),
                    ));
                };
                let since = ctx
                    .checkpoint
                    .load()
                    .and_then(|c| c.get("since").and_then(Value::as_f64));
                let since = match since {
                    Some(t) => t,
                    None => {
                        let t = now();
                        ctx.checkpoint.save(&json!({"since": t}))?;
                        t
                    }
                };
                let left = since + minutes * 60.0 - now();
                if left > 0.0 {
                    return Err(StepError::pending(
                        (left.ceil() as u64).clamp(1, LOOK_AGAIN_S),
                        format!(
                            "waiting for webhook {hook} to be called ({} min left)",
                            (left / 60.0).ceil()
                        ),
                    ));
                }
                if ctx.params.get("on_timeout").and_then(Value::as_str) == Some("go_on") {
                    let value = inputs.get("value").cloned().unwrap_or(Value::Bool(true));
                    return Ok(StepOutputs::default()
                        .value("value", Value::Null)
                        .value("payload", Value::Null)
                        .value("late", value));
                }
                Err(StepError::permanent(format!(
                    "webhook {hook} wasn't called within {minutes} min"
                ))
                .with_kind("timeout"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let v: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.clone())
    }

    #[test]
    fn tokens_are_taken_three_ways() {
        let t = "fh_secret";
        let body = br#"{"ids": ["x1"]}"#;
        assert!(authorized(
            t,
            &headers(&[("authorization", "Bearer fh_secret")]),
            body
        ));
        assert!(authorized(
            t,
            &headers(&[("x-fusion-hook-token", "fh_secret")]),
            body
        ));
        let mut mac = Hmac::<Sha256>::new_from_slice(t.as_bytes()).unwrap();
        mac.update(body);
        let sig: String = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let signed = format!("sha256={sig}");
        assert!(authorized(
            t,
            &headers(&[("x-hub-signature-256", &signed)]),
            body
        ));
        // the signature is over these bytes only
        assert!(!authorized(
            t,
            &headers(&[("x-hub-signature-256", &signed)]),
            b"{}"
        ));
        assert!(!authorized(
            t,
            &headers(&[("authorization", "Bearer nope")]),
            body
        ));
        assert!(!authorized(t, &headers(&[]), body));
        assert!(!authorized(
            "",
            &headers(&[("authorization", "Bearer ")]),
            body
        ));
    }

    #[test]
    fn a_hook_takes_so_many_calls_a_minute() {
        let mut calls = VecDeque::new();
        assert_eq!(take(&mut calls, 2, 100.0), Ok(()));
        assert_eq!(take(&mut calls, 2, 110.0), Ok(()));
        // the third waits until the first is a minute old; a refused call isn't counted
        assert_eq!(take(&mut calls, 2, 120.0), Err(40));
        assert_eq!(take(&mut calls, 2, 159.5), Err(1));
        assert_eq!(take(&mut calls, 2, 160.0), Ok(()));
        assert_eq!(calls.len(), 2);
        // the clock put back: what's from later doesn't count
        assert_eq!(take(&mut calls, 1, 50.0), Ok(()));
        assert_eq!(per_minute(&json!(0)).unwrap(), None);
        assert_eq!(per_minute(&json!(5)).unwrap(), Some(5));
        assert!(per_minute(&json!("many")).is_err());
        assert!(per_minute(&json!(-1)).is_err());
    }

    #[test]
    fn tokens_are_new_each_time() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("fh_") && a.len() == 67, "{a}");
    }

    #[test]
    fn calls_kept_are_the_last_twenty() {
        let home = std::env::temp_dir().join(format!("fusion-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let h = Hook {
            id: "h1".into(),
            flow: "f".into(),
            title: String::new(),
            action: Action::Start,
            scope: None,
            enabled: true,
            per_minute: None,
            created: 0.0,
            recent: Vec::new(),
        };
        save(&home, &[h]).unwrap();
        for i in 0..25 {
            remember(
                &home,
                "h1",
                Call {
                    at: i as f64,
                    ..Call::default()
                },
            );
        }
        let kept = load(&home).remove(0).recent;
        assert_eq!(kept.len(), RECENT);
        assert_eq!(kept[0].at, 5.0);
        let _ = std::fs::remove_dir_all(&home);
    }
}
