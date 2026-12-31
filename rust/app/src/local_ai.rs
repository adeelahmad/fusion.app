//! Fusion's own model (the `fusion` AI provider): a small chat model it runs itself, so the AI features work with
//! nothing set up. fusion-candle's chat model (Qwen2.5-1.5B-Instruct, 1.1 GB, downloaded once on first use, pinned by
//! revision, size and SHA-256) answers on a server of its own that only this computer can reach: 127.0.0.1, a port
//! the system picks, a key made at random for this run. It speaks the OpenAI chat API (`GET /v1/models`, `POST
//! /v1/chat/completions`, streamed or not, tool calls as Qwen2.5 writes them), so every AI client Fusion has talks
//! to it as to Ollama or LM Studio, with nothing of their own changed.
//!
//! Gemma 4 E2B answers there too, for who picks it (`gemma-4-e2b-it`, ADR-179): larger (3.4 GB), and it takes the
//! pictures and sounds a message carries.
//!
//! - The server starts the first time AI is asked for ([`server`]); the model loads the first time a reply is.
//! - While its files download (once) a request is answered 503 with Retry-After, which the clients wait on.
//! - One reply at a time: the model is held behind a lock.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_candle::chat::{self, ChatModel, Finish, Own, Sample};
use fusion_ml::gemma4;
use serde_json::{Value, json};

/// The model's files are kept here (tests point it elsewhere first).
pub static CACHE: OnceLock<PathBuf> = OnceLock::new();

/// The server's address and key, once started (or why it couldn't start).
static SERVER: OnceLock<Result<(String, String), String>> = OnceLock::new();

/// Where a taught model is kept: a folder, or inside Fusion itself (its configuration and its weights).
pub enum Kept {
    Folder(PathBuf),
    Inside((&'static [u8], &'static [u8])),
}

/// The model as it stands: not yet asked for, downloading and loading, loaded, or failed (why).
enum Held {
    Idle,
    Loading,
    Ready(Box<Loaded>, fusion_memory::Resident),
    Failed(String),
}

/// The model, and which of your own models it answers as (`mine/…`, ADR-146, or `ask/…`, ADR-183; empty: as it is).
struct Loaded {
    own: &'static Own,
    model: ChatModel,
    taught: String,
}

impl Loaded {
    /// Answer as the model asked for: a taught one's weights go on top of the same base, or come off again.
    fn answer_as(&mut self, name: &str) -> Result<&mut ChatModel, String> {
        let name = if learned(name).is_some() { name } else { "" };
        if self.taught != name {
            let lora = match learned(name) {
                Some(kept) => Some(
                    match kept? {
                        Kept::Folder(dir) => self.model.read_lora(&dir),
                        Kept::Inside(files) => self.model.read_lora_of(files),
                    }
                    .map_err(|e| e.0)?,
                ),
                None => None,
            };
            self.model.set_lora(lora).map_err(|e| e.0)?;
            self.taught = name.to_string();
        }
        Ok(&mut self.model)
    }
}

static MODEL: Mutex<Held> = Mutex::new(Held::Idle);

/// Where what a taught model learned is kept, by its name (None: it isn't one).
fn learned(name: &str) -> Option<Result<Kept, String>> {
    crate::mine::weights(name)
        .map(|dir| dir.map(Kept::Folder))
        .or_else(|| crate::ask_model::weights(name))
        .or_else(|| crate::routines::agent::weights(name))
}

/// The model a name runs on: its own, or the one it was taught on.
fn runs_on(name: &str) -> &'static Own {
    match crate::ask_model::taught_on(name).or_else(|| crate::routines::agent::taught_on(name)) {
        Some(own) => own,
        None => Own::named(name),
    }
}

/// Let the model go when the memory limit needs the room, or it has been idle: not while it replies (it holds the
/// lock). The next request loads it again.
pub fn unload() -> bool {
    MODEL.try_lock().is_ok_and(|mut held| {
        let ready = matches!(*held, Held::Ready(..));
        if ready {
            *held = Held::Idle;
        }
        ready
    })
}

/// A taught model was taught again or deleted: its weights are read again the next time it's asked.
pub fn changed(name: &str) {
    if let Ok(mut held) = MODEL.lock()
        && let Held::Ready(m, _) = &mut *held
        && m.taught == name
        && m.model.set_lora(None).is_ok()
    {
        m.taught = String::new();
    }
}

/// The model's weights and tokenizer, downloaded first when they aren't here.
pub fn files() -> Result<(PathBuf, PathBuf), String> {
    files_of(Own::named(chat::MODEL))
}

/// The same for another of Fusion's own models.
pub fn files_of(own: &Own) -> Result<(PathBuf, PathBuf), String> {
    let log = |line: &str| eprintln!("fusion: Fusion's own model: {line}");
    own.fetch(&cache(), &log)
        .map_err(|e| format!("Fusion's own model couldn't be had: {}", e.0))
}

/// Whether a model's files are here already.
pub fn is_here(own: &Own) -> bool {
    own.is_downloaded(&cache())
}

fn cache() -> PathBuf {
    CACHE
        .get_or_init(|| fusion_pipeline::work::cache_dir().join("chat"))
        .clone()
}

/// The server's base URL and key, started on first use (a thread of its own, its own small runtime).
pub fn server() -> Result<(String, String), String> {
    SERVER.get_or_init(start).clone()
}

fn start() -> Result<(String, String), String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Fusion's own model couldn't get a port on this computer: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Fusion's own model's port couldn't be read: {e}"))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Fusion's own model's port: {e}"))?;
    let key = random_key();
    let app = router(Arc::new(key.clone()));
    std::thread::Builder::new()
        .name("fusion-own-model".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                eprintln!("fusion: Fusion's own model's server couldn't start a runtime");
                return;
            };
            rt.block_on(async move {
                let Ok(l) = tokio::net::TcpListener::from_std(listener) else {
                    eprintln!("fusion: Fusion's own model's server couldn't take its port");
                    return;
                };
                if let Err(e) = axum::serve(l, app).await {
                    eprintln!("fusion: Fusion's own model's server stopped: {e}");
                }
            });
        })
        .map_err(|e| format!("Fusion's own model's server couldn't start: {e}"))?;
    Ok((format!("http://127.0.0.1:{port}/v1"), key))
}

fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::from("fusion-");
    for i in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
        );
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn router(key: Arc<String>) -> Router {
    Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(completions))
        // (messages carry pictures and sounds in them)
        .layer(axum::extract::DefaultBodyLimit::max(256 << 20))
        .with_state(key)
}

fn error(status: StatusCode, message: &str) -> Response {
    let kind = if status == StatusCode::UNAUTHORIZED {
        "invalid_api_key"
    } else if status == StatusCode::SERVICE_UNAVAILABLE {
        "model_loading"
    } else {
        "invalid_request_error"
    };
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error": {"message": message, "type": kind}}).to_string(),
    )
        .into_response()
}

fn signed_in(key: &str, headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|k| k.trim() == key)
}

async fn models(State(key): State<Arc<String>>, headers: HeaderMap) -> Response {
    if !signed_in(&key, &headers) {
        return error(StatusCode::UNAUTHORIZED, "wrong key");
    }
    let one = |id: &str, title: &str| {
        json!({"id": id, "object": "model", "owned_by": "fusion", "name": title,
               "context_length": chat::CONTEXT, "max_model_len": chat::CONTEXT})
    };
    let mut data = vec![
        one(chat::MODEL, "Fusion's own model"),
        one(gemma4::MODEL, "Gemma 4 E2B (reads, sees and hears)"),
    ];
    data.extend(
        crate::mine::ready()
            .iter()
            .map(|(id, title)| one(id, title)),
    );
    let body = json!({"object": "list", "data": data});
    (
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// Why the model isn't used, when it was turned off under Storage (ADR-213).
fn off() -> Option<String> {
    crate::storage_features::off_now("ai")
}

/// The model, loaded: Ok(true) when it's ready, Ok(false) while it downloads or loads (started here when it hadn't
/// been), Err when it can't be had. One model at a time: another one that was asked for before makes room for it.
fn ensure_loaded(own: &'static Own) -> Result<bool, String> {
    if let Some(why) = off() {
        return Err(why);
    }
    let mut held = match MODEL.try_lock() {
        Ok(h) => h,
        // busy making a reply, so it's loaded (or another is): this one waits its turn off the server's threads
        Err(std::sync::TryLockError::WouldBlock) => return Ok(true),
        Err(std::sync::TryLockError::Poisoned(_)) => {
            return Err("Fusion's own model broke on an earlier reply; restart Fusion".to_string());
        }
    };
    match &*held {
        Held::Ready(m, kept) if m.own.name == own.name => {
            kept.touch(); // (so it isn't let go between here and the reply)
            return Ok(true);
        }
        Held::Ready(..) => *held = Held::Idle,
        Held::Loading => return Ok(false),
        Held::Failed(why) => {
            let why = why.clone();
            // tried again on the next request: a download cut short can finish later
            *held = Held::Idle;
            return Err(why);
        }
        Held::Idle => {}
    }
    *held = Held::Loading;
    drop(held);
    std::thread::spawn(move || {
        let log = |line: &str| eprintln!("fusion: Fusion's own model: {line}");
        let got = own.fetch(&cache(), &log).and_then(|(w, t)| {
            let lease = fusion_memory::admit(
                "Fusion's own model",
                fusion_memory::model_size(&w, 1000 * fusion_memory::MIB),
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| fusion_candle::Error(e.to_string()))?;
            let device = fusion_candle::pick_device("auto", true);
            let model = ChatModel::load(&w, &t, &device)?;
            Ok((
                Loaded {
                    own,
                    model,
                    taught: String::new(),
                },
                lease,
            ))
        });
        if let Ok(mut held) = MODEL.lock() {
            *held = match got {
                Ok((m, lease)) => Held::Ready(Box::new(m), lease.keep(unload)),
                Err(e) => Held::Failed(format!("Fusion's own model couldn't be had: {}", e.0)),
            };
        }
    });
    Ok(false)
}

/// Where Gemma 4 is kept: with the other models that read meaning, as the nodes that use it keep it.
fn gemma_cache() -> PathBuf {
    crate::assistant::home().join("models").join("fastembed")
}

/// Gemma 4's words' part is here: Ok(true) when it is, Ok(false) while it downloads (started here when it hadn't
/// been), Err when it can't be had.
fn ensure_gemma() -> Result<bool, String> {
    if let Some(why) = off() {
        return Err(why);
    }
    static GETTING: Mutex<Option<Option<String>>> = Mutex::new(None);
    if gemma4::is_here(&gemma_cache()) {
        return Ok(true);
    }
    let held = || {
        GETTING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let mut getting = held();
    match &*getting {
        Some(None) => return Ok(false),
        Some(Some(why)) => {
            let why = why.clone();
            // tried again on the next request: a download cut short can finish later
            *getting = None;
            return Err(why);
        }
        None => *getting = Some(None),
    }
    drop(getting);
    std::thread::spawn(move || {
        let got = gemma4::files(&gemma_cache());
        *held() = got
            .err()
            .map(|e| Some(format!("Gemma 4 couldn't be had: {}", e.0)));
    });
    Ok(false)
}

/// This model, loaded and held for a reply. Waits while it downloads and loads, or while another replies, at most
/// `wait`.
fn ready(
    own: &'static Own,
    wait: std::time::Duration,
) -> Result<std::sync::MutexGuard<'static, Held>, String> {
    let until = std::time::Instant::now() + wait;
    loop {
        if ensure_loaded(own)? {
            let held = MODEL.lock().map_err(|_| {
                "Fusion's own model broke on an earlier reply; restart Fusion".to_string()
            })?;
            // (another may have been asked for while this one waited its turn)
            if matches!(&*held, Held::Ready(m, _) if m.own.name == own.name) {
                return Ok(held);
            }
        }
        if std::time::Instant::now() >= until {
            return Err("Fusion's own model is still getting ready; try again later".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// A reply from Fusion's own model to a conversation (OpenAI-style messages), at temperature 0, for work done in
/// the background (ADR-132: questions written in other languages). Waits while the model downloads and loads, at
/// most `wait`.
pub fn reply_blocking(
    messages: &[Value],
    max_tokens: usize,
    wait: std::time::Duration,
) -> Result<String, String> {
    reply_as("", messages, max_tokens, wait)
}

/// The same, from one of your own models (`mine/…`), or from Fusion's as it is (an empty name).
pub fn reply_as(
    name: &str,
    messages: &[Value],
    max_tokens: usize,
    wait: std::time::Duration,
) -> Result<String, String> {
    let mut held = ready(runs_on(name), wait)?;
    let Held::Ready(model, _) = &mut *held else {
        return Err("Fusion's own model isn't loaded".to_string());
    };
    let sample = Sample {
        temperature: 0.0,
        max_tokens: max_tokens.max(1),
        ..Sample::default()
    };
    model
        .answer_as(name)?
        .generate(&chat::render(messages, &[]), &sample, &mut |_| true)
        .map(|r| r.text)
        .map_err(|e| e.0)
}

/// What the model is told before the ask.
fn told(messages: &[Value]) -> &str {
    messages
        .first()
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
}

/// One line from a model for the next step on this Mac (ADR-218): Gemma 4, or Fusion's own larger one. The prompt
/// stays in memory, so that the next step reads only what's new in it.
pub fn line(gemma: bool, messages: &[Value], wait: std::time::Duration) -> Result<String, String> {
    let sample = Sample {
        temperature: 0.0,
        max_tokens: 160,
        hold: true,
        ..Sample::default()
    };
    let mut said = String::new();
    let mut piece = |p: &str| {
        said.push_str(p);
        !fusion_pilot::step::enough(told(messages), &said)
    };
    if gemma {
        let until = std::time::Instant::now() + wait;
        while !ensure_gemma()? {
            if std::time::Instant::now() >= until {
                return Err("Gemma 4 is still downloading; try again later".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        return gemma4::reply(&gemma_cache(), messages, &[], &[], &sample, &mut piece)
            .map(|r| r.text)
            .map_err(|e| e.0);
    }
    let mut held = ready(Own::named(chat::MODEL_4B), wait)?;
    let Held::Ready(model, _) = &mut *held else {
        return Err("Fusion's own model isn't loaded".to_string());
    };
    model
        .answer_as("")?
        .generate(&chat::render(messages, &[]), &sample, &mut piece)
        .map(|r| r.text)
        .map_err(|e| e.0)
}

/// The same from the person's own agent (`agent/…`), or from any other of Fusion's own by its name.
pub fn line_as(
    name: &str,
    messages: &[Value],
    wait: std::time::Duration,
) -> Result<String, String> {
    let mut held = ready(runs_on(name), wait)?;
    let Held::Ready(model, _) = &mut *held else {
        return Err("Fusion's own model isn't loaded".to_string());
    };
    let sample = Sample {
        temperature: 0.0,
        max_tokens: 260,
        hold: true,
        ..Sample::default()
    };
    let mut said = String::new();
    model
        .answer_as(name)?
        .generate(&chat::render(messages, &[]), &sample, &mut |p| {
            said.push_str(p);
            !fusion_pilot::step::enough(told(messages), &said)
        })
        .map(|r| r.text)
        .map_err(|e| e.0)
}

/// Whether [`line`]'s model is on this computer already.
pub fn step_model_here(gemma: bool) -> bool {
    if gemma {
        gemma4::is_here(&gemma_cache())
    } else {
        is_here(Own::named(chat::MODEL_4B))
    }
}

/// What a request asks for.
struct Asked {
    model: String,
    /// It has something open to read (a tool's answer). A taught model then answers without what it learned: with that
    /// on, it says what it remembers over what's on the page (measured, ADR-146).
    reads: bool,
    messages: Vec<Value>,
    offered: Vec<Value>,
    sample: Sample,
    stream: bool,
    usage: bool,
    tools: bool,
}

fn asked(body: &Value) -> Result<Asked, String> {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|m| !m.is_empty())
        .ok_or("`messages` must be a list of messages")?;
    let tools: Vec<Value> = body
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tools = if body.get("tool_choice").and_then(Value::as_str) == Some("none") {
        Vec::new()
    } else {
        tools
    };
    let num = |k: &str| body.get(k).and_then(Value::as_f64);
    let max = ["max_completion_tokens", "max_tokens"]
        .iter()
        .find_map(|k| num(k))
        .map(|n| n.max(1.0) as usize)
        .unwrap_or(1024);
    let d = Sample::default();
    // (a name that isn't one of yours, Gemma's or the larger one's is Fusion's own model's, as it always was)
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| {
            m.starts_with(crate::mine::PREFIX)
                || *m == gemma4::MODEL
                || chat::OWN.iter().any(|o| o.name == *m)
        })
        .unwrap_or(chat::MODEL)
        .to_string();
    Ok(Asked {
        model,
        reads: messages
            .iter()
            .any(|m| m.get("role").and_then(Value::as_str) == Some("tool")),
        messages: messages.clone(),
        sample: Sample {
            temperature: num("temperature").unwrap_or(d.temperature),
            top_p: num("top_p").unwrap_or(d.top_p),
            max_tokens: max,
            seed: num("seed").map(|s| s as u64).unwrap_or(d.seed),
            ..d
        },
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        usage: body
            .pointer("/stream_options/include_usage")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        tools: !tools.is_empty(),
        offered: tools,
    })
}

/// The words and the calls of a reply, as its model writes calls.
fn calls_in(model: &str, reply: &str) -> (String, Vec<(String, Value)>) {
    if model == gemma4::MODEL {
        gemma4::tool_calls(reply)
    } else {
        chat::tool_calls(reply)
    }
}

/// The reply `a` asks for, each new piece of it going to `piece`.
fn reply_to(a: &Asked, piece: &mut dyn FnMut(&str) -> bool) -> Result<chat::Reply, String> {
    if a.model == gemma4::MODEL {
        let things = fusion_steps::gemma4::things(&a.messages)?;
        return gemma4::reply(
            &gemma_cache(),
            &a.messages,
            &a.offered,
            &things,
            &a.sample,
            piece,
        )
        .map_err(|e| e.0);
    }
    let mut held = ready(runs_on(&a.model), std::time::Duration::from_secs(15 * 60))?;
    let Held::Ready(model, _) = &mut *held else {
        return Err("Fusion's own model isn't loaded".to_string());
    };
    model
        .answer_as(if a.reads { "" } else { &a.model })?
        .generate(&chat::render(&a.messages, &a.offered), &a.sample, piece)
        .map_err(|e| e.0)
}

fn finish_reason(f: Finish, calls: bool) -> &'static str {
    if calls {
        "tool_calls"
    } else if f == Finish::Length {
        "length"
    } else {
        "stop"
    }
}

fn calls_json(calls: &[(String, Value)], id: &str) -> Vec<Value> {
    calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            json!({"index": i, "id": format!("call_{id}_{i}"), "type": "function",
                   "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

async fn completions(
    State(key): State<Arc<String>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !signed_in(&key, &headers) {
        return error(StatusCode::UNAUTHORIZED, "wrong key");
    }
    let body: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("the request isn't JSON: {e}"),
            );
        }
    };
    let a = match asked(&body) {
        Ok(a) => a,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    if let Some(Err(e)) = crate::mine::weights(&a.model) {
        return error(StatusCode::NOT_FOUND, &e);
    }
    let (ready, waiting) = if a.model == gemma4::MODEL {
        (ensure_gemma(), "Gemma 4 is downloading (3.4 GB, once)")
    } else {
        let own = runs_on(&a.model);
        (
            ensure_loaded(own),
            if own.name == chat::MODEL {
                "Fusion's own model is getting ready (the first time it downloads, 1.1 GB, once)"
            } else {
                "Fusion's larger model is getting ready (the first time it downloads, 2.5 GB, once)"
            },
        )
    };
    match ready {
        Ok(true) => {}
        Ok(false) => {
            let waiting = format!("{waiting}; {}", fusion_reads::llm::COMES_BY_ITSELF);
            let mut r = error(StatusCode::SERVICE_UNAVAILABLE, &waiting);
            r.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("20"));
            return r;
        }
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
    let id = format!("{:x}", now() ^ u64::from(std::process::id()));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let stream = a.stream;
    let usage = a.usage;
    let tools = a.tools;
    let created = now();
    let chunk_id = id.clone();
    let name = a.model.clone();
    let work = tokio::task::spawn_blocking(move || {
        let chunk = |delta: Value, finish: Value| {
            json!({"id": format!("chatcmpl-{chunk_id}"), "object": "chat.completion.chunk", "created": created,
                   "model": a.model, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
        };
        if stream {
            let _ = tx.send(chunk(
                json!({"role": "assistant", "content": ""}),
                Value::Null,
            ));
        }
        let mut piece = |p: &str| {
            // with tools the words wait for the end: a call is only known once it's written
            if stream && !tools {
                return tx.send(chunk(json!({"content": p}), Value::Null)).is_ok();
            }
            !tx.is_closed()
        };
        reply_to(&a, &mut piece)
    });
    if stream {
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let out = async_stream(rx, work, (id, name), created, usage, tools);
        return Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(out))
            .unwrap_or_else(|_| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the reply couldn't be sent",
                )
            });
    }
    // kept open while the reply is made: a closed channel means the caller went away
    let _listening = rx;
    let reply = match work.await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return error(StatusCode::BAD_REQUEST, &e),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let (text, calls) = if tools {
        calls_in(&name, &reply.text)
    } else {
        (reply.text.clone(), Vec::new())
    };
    let mut message = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { Value::String(text) }});
    if !calls.is_empty() {
        message["tool_calls"] = Value::Array(calls_json(&calls, &id));
    }
    let body = json!({
        "id": format!("chatcmpl-{id}"), "object": "chat.completion", "created": created, "model": name,
        "choices": [{"index": 0, "message": message, "finish_reason": finish_reason(reply.finish, !calls.is_empty())}],
        "usage": {"prompt_tokens": reply.prompt_tokens, "completion_tokens": reply.completion_tokens,
                  "total_tokens": reply.prompt_tokens + reply.completion_tokens},
    });
    (
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// The longest a streamed reply says nothing.
const QUIET: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 20 } else { 15_000 });

type Work = tokio::task::JoinHandle<Result<chat::Reply, String>>;

/// The streamed reply as server-sent events: the pieces as they come, then (with tools) the words and calls, the
/// finish, the usage when asked for, and `[DONE]`.
fn async_stream(
    rx: Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Value>>>,
    work: Work,
    (id, name): (String, String),
    created: u64,
    usage: bool,
    tools: bool,
) -> impl futures_util::Stream<Item = Result<String, std::io::Error>> {
    enum Step {
        Pieces,
        End,
        Done,
    }
    let state = (rx, Some(work), Step::Pieces);
    futures_util::stream::unfold(state, move |(rx, mut work, step)| {
        let (id, name) = (id.clone(), name.clone());
        async move {
            match step {
                Step::Pieces => {
                    let mut from = rx.lock().await;
                    let next = tokio::time::timeout(QUIET, from.recv()).await;
                    drop(from);
                    let Ok(next) = next else {
                        // still reading or thinking (or another reply is being made): a line that says nothing, so
                        // the caller doesn't take it for a broken connection
                        return Some((Ok(": working\n\n".to_string()), (rx, work, Step::Pieces)));
                    };
                    match next {
                        Some(v) => Some((Ok(format!("data: {v}\n\n")), (rx, work, Step::Pieces))),
                        None => Some((Ok(String::new()), (rx, work, Step::End))),
                    }
                }
                Step::End => {
                    let got = match work.take() {
                        Some(w) => w.await.map_err(|e| e.to_string()).and_then(|r| r),
                        None => Err("the reply ended early".into()),
                    };
                    let mut out = String::new();
                    let chunk = |delta: Value, finish: Value| {
                        json!({"id": format!("chatcmpl-{id}"), "object": "chat.completion.chunk", "created": created,
                               "model": name, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
                    };
                    match got {
                        Ok(reply) => {
                            let (text, calls) = if tools {
                                calls_in(&name, &reply.text)
                            } else {
                                (String::new(), Vec::new())
                            };
                            if tools {
                                let mut delta = json!({"content": text});
                                if !calls.is_empty() {
                                    delta["tool_calls"] = Value::Array(calls_json(&calls, &id));
                                }
                                out.push_str(&format!("data: {}\n\n", chunk(delta, Value::Null)));
                            }
                            let fin = finish_reason(reply.finish, !calls.is_empty());
                            out.push_str(&format!("data: {}\n\n", chunk(json!({}), json!(fin))));
                            if usage {
                                let u = json!({"id": format!("chatcmpl-{id}"), "object": "chat.completion.chunk",
                                    "created": created, "model": name, "choices": [],
                                    "usage": {"prompt_tokens": reply.prompt_tokens,
                                              "completion_tokens": reply.completion_tokens,
                                              "total_tokens": reply.prompt_tokens + reply.completion_tokens}});
                                out.push_str(&format!("data: {u}\n\n"));
                            }
                        }
                        Err(e) => {
                            let err = json!({"error": {"message": e, "type": "server_error"}});
                            out.push_str(&format!("data: {err}\n\n"));
                        }
                    }
                    out.push_str("data: [DONE]\n\n");
                    Some((Ok(out), (rx, work, Step::Done)))
                }
                Step::Done => None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_read() {
        let a = asked(&json!({
            "model": "x", "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 50,
            "temperature": 0, "stream": true, "stream_options": {"include_usage": true},
            "tools": [{"type": "function", "function": {"name": "f"}}]
        }));
        let Ok(a) = a else { panic!("not read") };
        assert_eq!(a.sample.max_tokens, 50);
        assert_eq!(a.sample.temperature, 0.0);
        assert!(a.stream && a.usage && a.tools && !a.reads);
        let read = asked(&json!({"model": "mine/x", "messages": [
            {"role": "user", "content": "Hi"}, {"role": "tool", "tool_call_id": "1", "content": "a page"}]}));
        assert!(read.is_ok_and(|a| a.reads && a.model == "mine/x"));
        assert_eq!((a.messages.len(), a.offered.len()), (1, 1));
        let g = asked(
            &json!({"model": "gemma-4-e2b-it", "messages": [{"role": "user", "content": "Hi"}]}),
        );
        assert!(g.is_ok_and(|a| a.model == gemma4::MODEL));
        assert_eq!(
            calls_in(gemma4::MODEL, "<|tool_call>call:f{n:1}<tool_call|>").1,
            vec![("f".to_string(), json!({"n": 1}))]
        );
        // the larger one is asked when it's picked, and not the small one in its name
        for (name, is) in [
            (chat::MODEL_4B, chat::MODEL_4B),
            (chat::MODEL, chat::MODEL),
            ("gpt-4o", chat::MODEL),
        ] {
            let a = asked(&json!({"model": name, "messages": [{"role": "user", "content": "Hi"}]}));
            assert_eq!(a.map(|a| a.model).unwrap_or_default(), is);
            assert_eq!(runs_on(name).name, is);
        }
        assert!(asked(&json!({"messages": []})).is_err());
        let Ok(a) = asked(&json!({"messages": [{"role": "user", "content": "Hi"}],
            "tools": [{"type": "function", "function": {"name": "f"}}], "tool_choice": "none"}))
        else {
            panic!("not read")
        };
        assert!(!a.tools);
    }

    /// A model that takes minutes over a reply with tools doesn't look like one that broke.
    #[tokio::test]
    async fn a_slow_reply_says_its_still_there() {
        use futures_util::StreamExt as _;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let work: Work = tokio::spawn(async move {
            tokio::time::sleep(QUIET * 20).await;
            drop(tx);
            Err("no model here".to_string())
        });
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let out: Vec<String> = async_stream(rx, work, ("1".into(), "m".into()), 0, false, true)
            .filter_map(|x| async { x.ok() })
            .collect()
            .await;
        assert!(out.iter().filter(|l| l.starts_with(':')).count() >= 5);
        assert!(
            out.last()
                .is_some_and(|l| l.contains("no model here") && l.ends_with("[DONE]\n\n"))
        );
    }

    #[test]
    fn calls_as_the_api_gives_them() {
        let c = calls_json(&[("search".into(), json!({"q": "cats"}))], "7");
        assert_eq!(c[0]["function"]["arguments"], "{\"q\":\"cats\"}");
        assert_eq!(c[0]["id"], "call_7_0");
        assert_eq!(finish_reason(Finish::Stop, true), "tool_calls");
        assert_eq!(finish_reason(Finish::Length, false), "length");
    }

    /// The server answers only with its key, and lists the model; a reply waits for the model (503) the first time.
    #[test]
    fn the_server_on_this_computer() {
        let dir = std::env::current_dir()
            .unwrap_or_default()
            .join("target")
            .join("own-model-test-cache");
        let _ = CACHE.set(dir);
        let Ok((base, key)) = server() else {
            panic!("no server")
        };
        assert!(base.starts_with("http://127.0.0.1:"));
        let addr = base
            .trim_start_matches("http://")
            .trim_end_matches("/v1")
            .to_string();
        let get = |auth: Option<&str>| -> String {
            use std::io::{Read as _, Write as _};
            let Ok(mut c) = std::net::TcpStream::connect(&addr) else {
                return String::new();
            };
            let auth = auth
                .map(|k| format!("Authorization: Bearer {k}\r\n"))
                .unwrap_or_default();
            let _ = write!(
                c,
                "GET /v1/models HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n"
            );
            let mut out = String::new();
            let _ = c.read_to_string(&mut out);
            out
        };
        assert!(get(None).starts_with("HTTP/1.1 401"), "{}", get(None));
        let ok = get(Some(&key));
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(
            ok.contains(chat::MODEL) && ok.contains(gemma4::MODEL),
            "{ok}"
        );
        assert_eq!(fusion_reads::llm::BUILTIN_MODEL, chat::MODEL);
    }
}
