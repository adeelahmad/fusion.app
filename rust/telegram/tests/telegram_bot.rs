//! The bot end to end inside the crate, against a stand-in for Telegram's Bot API (getMe, getUpdates as a long
//! poll that honours its offset, sendMessage, editMessageText, sendChatAction, setMyCommands; it reads the HTML as
//! Telegram does and refuses what Telegram would: bad HTML, too long a message) and a stand-in for the app's API
//! (Ask's job, the search, the watcher, the jobs). Covered: pairing (the right code, a wrong one, an expired one, a
//! group chat, a second user), alerts (popups / all / off, a grown one edited, HTML escaped, a second between
//! messages), asking (the job followed with "typing…", a 10,000-character answer cut, a follow-up keeps the
//! conversation, /new starts another, errors in one sentence), /search, /status, /help, Telegram's 429 and its
//! retry_after, a revoked token (401) stopping the polling, another poller (409), a token checked before it's
//! saved, and the token never shown. Every server is on 127.0.0.1, on a port of its own.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::routing::post;
use fusion_telegram::settings::{MemorySecrets, SecretStore, TOKEN as TOKEN_NAME};
use fusion_telegram::{Alert, Setup, Telegram, Timing, format};
use serde_json::{Value, json};

/// Made up: the stand-in takes it, Telegram never would.
const TOKEN: &str = "123456789:AAFakeTokenForTestsOnly_abcdefghijkl";
/// Another made-up bot's.
const OTHER: &str = "555555555:AAAnotherFakeTokenForTests_xyz12345";
const SECRET_PART: &str = "AAFakeTokenForTestsOnly";
const STRANGER: &str = "This is a private Fusion bot.";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------- the Bot API

#[derive(Debug, Clone)]
struct Call {
    method: String,
    body: Value,
    at: Instant,
}

struct FakeBot {
    /// The tokens it takes, and the bot each one is.
    bots: HashMap<String, Value>,
    /// Every call answers 401 (the token revoked).
    refuse: AtomicBool,
    /// getUpdates answers 409 (another program polls this bot).
    conflict: AtomicBool,
    /// The next answers of a method, before its own: (method, status, body).
    script: Mutex<Vec<(String, u16, Value)>>,
    updates: Mutex<Vec<Value>>,
    next_update: AtomicI64,
    next_message: AtomicI64,
    calls: Mutex<Vec<Call>>,
    arrived: tokio::sync::Notify,
}

fn tg_err(code: u16, description: &str) -> (StatusCode, String) {
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
    (
        status,
        json!({"ok": false, "error_code": code, "description": description}).to_string(),
    )
}

fn tg_ok(result: Value) -> (StatusCode, String) {
    (
        StatusCode::OK,
        json!({"ok": true, "result": result}).to_string(),
    )
}

/// Whether a tag may open inside another, as Telegram nests its entities: bold, italic and the like with anything
/// but code and pre; of the rest only code inside pre, and anything but a quote inside a quote.
fn nests(outer: &str, inner: &str) -> bool {
    const STYLE: [&str; 11] = [
        "b",
        "strong",
        "i",
        "em",
        "u",
        "ins",
        "s",
        "strike",
        "del",
        "tg-spoiler",
        "span",
    ];
    let fixed = |t: &str| t == "code" || t == "pre";
    match (STYLE.contains(&outer), STYLE.contains(&inner)) {
        (true, true) => true,
        (true, false) | (false, true) => !fixed(outer) && !fixed(inner),
        (false, false) => {
            (outer == "pre" && inner == "code") || (outer == "blockquote" && inner != "blockquote")
        }
    }
}

/// Telegram's HTML as it reads it: only its tags, nested as it allows and closed in order; `&` only as an entity it
/// knows.
fn check_html(text: &str) -> Result<(), String> {
    const TAGS: [&str; 15] = [
        "b",
        "strong",
        "i",
        "em",
        "u",
        "ins",
        "s",
        "strike",
        "del",
        "a",
        "code",
        "pre",
        "tg-spoiler",
        "blockquote",
        "span",
    ];
    let mut open: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(['<', '&']) {
        rest = &rest[i..];
        if rest.starts_with('<') {
            let end = rest.find('>').ok_or("an unclosed tag")?;
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                if open.pop().as_deref() != Some(name.trim()) {
                    return Err(format!("unexpected end tag \"{name}\""));
                }
            } else {
                let name = tag.split_whitespace().next().unwrap_or("");
                if !TAGS.contains(&name) {
                    return Err(format!("unsupported start tag \"{name}\""));
                }
                if let Some(outer) = open.iter().find(|o| !nests(o, name)) {
                    return Err(format!("\"{name}\" can't be inside \"{outer}\""));
                }
                open.push(name.to_string());
            }
        } else {
            let end = rest.find(';').filter(|e| *e < 10).ok_or("a lone &")?;
            let ent = &rest[1..end];
            let numeric = ent.strip_prefix('#').is_some_and(|n| !n.is_empty());
            if !numeric && !["lt", "gt", "amp", "quot"].contains(&ent) {
                return Err(format!("unknown entity {ent}"));
            }
            rest = &rest[end + 1..];
        }
    }
    if open.is_empty() {
        Ok(())
    } else {
        Err(format!("unclosed {open:?}"))
    }
}

impl FakeBot {
    fn new() -> FakeBot {
        let bot = |id: i64, name: &str, user: &str| json!({"id": id, "is_bot": true, "first_name": name, "username": user});
        FakeBot {
            bots: HashMap::from([
                (
                    TOKEN.to_string(),
                    bot(123_456_789, "Fusion test", "pytts_test_bot"),
                ),
                (
                    OTHER.to_string(),
                    bot(555_555_555, "Fusion other", "pytts_other_bot"),
                ),
            ]),
            refuse: AtomicBool::new(false),
            conflict: AtomicBool::new(false),
            script: Mutex::new(Vec::new()),
            updates: Mutex::new(Vec::new()),
            next_update: AtomicI64::new(1000),
            next_message: AtomicI64::new(1),
            calls: Mutex::new(Vec::new()),
            arrived: tokio::sync::Notify::new(),
        }
    }

    /// A message to the bot, from `from` in chat `chat` of type `kind`.
    fn push(&self, chat: i64, kind: &str, from: i64, name: &str, text: &str) {
        let id = self.next_update.fetch_add(1, SeqCst);
        let message = json!({"message_id": id, "date": 0, "text": text, "chat": {"id": chat, "type": kind},
                             "from": {"id": from, "is_bot": false, "first_name": name, "username": name.to_lowercase()}});
        lock(&self.updates).push(json!({"update_id": id, "message": message}));
        self.arrived.notify_waiters();
    }

    /// A press of a button with `data`, by `from`, on message `message` in chat `chat`.
    fn press(&self, chat: i64, from: i64, message: i64, data: &str) {
        let id = self.next_update.fetch_add(1, SeqCst);
        let callback = json!({"id": format!("cb{id}"), "data": data,
                              "from": {"id": from, "is_bot": false, "first_name": "Owner", "username": "owner"},
                              "message": {"message_id": message, "date": 0, "chat": {"id": chat, "type": "private"}}});
        lock(&self.updates).push(json!({"update_id": id, "callback_query": callback}));
        self.arrived.notify_waiters();
    }

    fn calls_of(&self, method: &str) -> Vec<Call> {
        lock(&self.calls)
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    /// What was sent to a chat (sendMessage), as it reads there.
    fn texts_to(&self, chat: i64) -> Vec<String> {
        self.calls_of("sendMessage")
            .into_iter()
            .filter(|c| c.body["chat_id"] == chat)
            .map(|c| c.body["text"].as_str().unwrap_or("").to_string())
            .collect()
    }

    /// The next call of `method` answered with this status and body (once).
    fn script(&self, method: &str, status: u16, body: Value) {
        lock(&self.script).push((method.to_string(), status, body));
    }
}

async fn bot_api(
    State(f): State<Arc<FakeBot>>,
    Path((bot, method)): Path<(String, String)>,
    body: Bytes,
) -> (StatusCode, String) {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    lock(&f.calls).push(Call {
        method: method.clone(),
        body: body.clone(),
        at: Instant::now(),
    });
    let me = bot.strip_prefix("bot").and_then(|t| f.bots.get(t)).cloned();
    let Some(me) = me.filter(|_| !f.refuse.load(SeqCst)) else {
        return tg_err(401, "Unauthorized");
    };
    let scripted = {
        let mut s = lock(&f.script);
        s.iter()
            .position(|(m, _, _)| *m == method)
            .map(|i| s.remove(i))
    };
    if let Some((_, status, v)) = scripted {
        return (
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            v.to_string(),
        );
    }
    match method.as_str() {
        "getMe" => tg_ok(me),
        "getUpdates" => {
            let offset = body["offset"].as_i64().unwrap_or(0);
            let deadline =
                Instant::now() + Duration::from_secs(body["timeout"].as_u64().unwrap_or(0));
            loop {
                if f.refuse.load(SeqCst) {
                    return tg_err(401, "Unauthorized");
                }
                if f.conflict.load(SeqCst) {
                    return tg_err(
                        409,
                        "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running",
                    );
                }
                let ready: Vec<Value> = {
                    let mut u = lock(&f.updates);
                    // those before the offset are confirmed: Telegram forgets them
                    u.retain(|x| x["update_id"].as_i64().unwrap_or(0) >= offset);
                    u.clone()
                };
                if !ready.is_empty() || Instant::now() >= deadline {
                    return tg_ok(Value::Array(ready));
                }
                let left = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(100));
                let _ = tokio::time::timeout(left, f.arrived.notified()).await;
            }
        }
        "sendMessage" | "editMessageText" => {
            let text = body["text"].as_str().unwrap_or("");
            let html = body["parse_mode"] == "HTML";
            if html && let Err(why) = check_html(text) {
                return tg_err(400, &format!("Bad Request: can't parse entities: {why}"));
            }
            let shown = if html {
                format::strip(text)
            } else {
                text.to_string()
            };
            if shown.trim().is_empty() {
                return tg_err(400, "Bad Request: message text is empty");
            }
            if shown.encode_utf16().count() > 4096 {
                return tg_err(400, "Bad Request: message is too long");
            }
            let id = if method == "sendMessage" {
                f.next_message.fetch_add(1, SeqCst)
            } else {
                body["message_id"].as_i64().unwrap_or(0)
            };
            tg_ok(json!({"message_id": id, "chat": {"id": body["chat_id"]}, "text": shown}))
        }
        "sendChatAction" | "setMyCommands" | "answerCallbackQuery" => tg_ok(json!(true)),
        _ => tg_err(404, "Not Found"),
    }
}

// ---------------------------------------------------------------------------------------------- the app's API

struct FakeApp {
    asks: Mutex<Vec<Value>>,
    searches: Mutex<Vec<String>>,
    no_ai: AtomicBool,
    fail: AtomicBool,
    answer: Mutex<String>,
    /// A job's looks so far and its question.
    jobs: Mutex<HashMap<String, (u32, Value)>>,
    /// Approval answers taken: (request, body).
    answers: Mutex<Vec<(i64, Value)>>,
}

async fn app_api(
    State(a): State<Arc<FakeApp>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    let h = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    if h("authorization") != "Bearer apptok" {
        return (
            StatusCode::UNAUTHORIZED,
            json!({"error": "not signed in"}).to_string(),
        );
    }
    // (the app takes either; its clients send both, for an app from before the rename too: ADR-026)
    if method == Method::POST && (h("x-fusion") != "1" || h("x-pytts") != "1") {
        return (
            StatusCode::FORBIDDEN,
            json!({"error": "missing X-Pytts header"}).to_string(),
        );
    }
    let ok = |v: Value| (StatusCode::OK, v.to_string());
    let path = uri.path().to_string();
    match (method.as_str(), path.as_str()) {
        ("POST", "/api/ai/ask") => {
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            lock(&a.asks).push(body.clone());
            if a.no_ai.load(SeqCst) {
                return (
                    StatusCode::BAD_REQUEST,
                    json!({"error": "AI isn't set up: no API key is set (Settings)"}).to_string(),
                );
            }
            let mut jobs = lock(&a.jobs);
            let id = format!("j{}", jobs.len() + 1);
            jobs.insert(id.clone(), (0, body));
            ok(json!({"job": id}))
        }
        ("GET", p) if p.starts_with("/api/jobs/") => {
            let id = &p["/api/jobs/".len()..];
            let mut jobs = lock(&a.jobs);
            let Some((looks, asked)) = jobs.get_mut(id) else {
                return (
                    StatusCode::NOT_FOUND,
                    json!({"error": "no such job"}).to_string(),
                );
            };
            *looks += 1;
            if *looks <= 3 {
                return ok(
                    json!({"id": id, "kind": "ask", "status": "running", "error": "", "result": null}),
                );
            }
            if a.fail.load(SeqCst) {
                return ok(
                    json!({"id": id, "kind": "ask", "status": "failed", "error": "the model didn't answer (tried 3 times)"}),
                );
            }
            let chat = asked["chat_id"].as_i64().unwrap_or(17);
            ok(
                json!({"id": id, "kind": "ask", "status": "done", "error": "", "result": {
                "answer": *lock(&a.answer), "chat_id": chat, "tool_calls": 2,
                "sources": [{"id": 5, "name": "2023-11-11 Budget review.wav"}]}}),
            )
        }
        ("GET", "/api/search") => {
            lock(&a.searches).push(uri.query().unwrap_or("").to_string());
            ok(json!({"total": 2, "page": 1, "results": [
                {"id": 5, "name": "2023-11-11 Budget review.wav", "title": null, "dated": 1699693200.0,
                 "snippets": [{"idx": 0, "t0": 2.0, "speaker": "Ali", "html": "let's go through the <mark>budget</mark>"}]},
                {"id": 7, "name": "2024-04-15 Budget meeting.wav", "title": null, "dated": 1713139200.0,
                 "snippets": [{"idx": 3, "t0": 75.0, "speaker": null, "html": "the <mark>budget</mark> &amp; the plan"}]}]}))
        }
        ("POST", p) if p.starts_with("/api/approvals/") && p.ends_with("/answer") => {
            let id: i64 = p["/api/approvals/".len()..p.len() - "/answer".len()]
                .parse()
                .unwrap_or(0);
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mut answers = lock(&a.answers);
            if answers.iter().any(|(i, _)| *i == id) {
                return (
                    StatusCode::BAD_REQUEST,
                    json!({"error": "this request was already approved by @owner (Telegram)"})
                        .to_string(),
                );
            }
            answers.push((id, body));
            ok(json!({"ok": true}))
        }
        ("GET", "/api/watch") => ok(
            json!({"active": true, "status": {"paused": false, "queued": 4, "settling": 1,
            "waiting": 0, "running": {"files": 10, "done": 3, "current": "/rec/call.m4a"}}}),
        ),
        ("GET", "/api/jobs") => ok(
            json!([{"id": "x1", "kind": "graph", "title": "Build the graph", "status": "running"}]),
        ),
        _ => (
            StatusCode::NOT_FOUND,
            json!({"error": "404: Not Found"}).to_string(),
        ),
    }
}

// ---------------------------------------------------------------------------------------------- the harness

struct Harness {
    bot: Arc<FakeBot>,
    app: Arc<FakeApp>,
    tg: Arc<Telegram>,
    secrets: Arc<MemorySecrets>,
    home: PathBuf,
    logs: Arc<Mutex<Vec<String>>>,
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

/// Short waits where they'd make the tests slow; a second between messages, as the bot keeps it.
fn timing() -> Timing {
    Timing {
        job_look: Duration::from_millis(100),
        typing: Duration::from_millis(150),
        backoff: (Duration::from_millis(100), Duration::from_millis(400)),
        conflict: Duration::from_millis(300),
        ..Timing::default()
    }
}

/// The stand-ins, a home (web.token; telegram.json with `owner` linked) and the bot, not started yet. With an
/// owner the token is saved too.
async fn harness(
    name: &str,
    owner: Option<i64>,
    timing: Timing,
    telegram_api: Option<&str>,
) -> Harness {
    let bot = Arc::new(FakeBot::new());
    let bot_url = serve(
        Router::new()
            .route("/{bot}/{method}", post(bot_api))
            .with_state(bot.clone()),
    )
    .await;
    let app = Arc::new(FakeApp {
        asks: Mutex::new(Vec::new()),
        searches: Mutex::new(Vec::new()),
        no_ai: AtomicBool::new(false),
        fail: AtomicBool::new(false),
        answer: Mutex::new("The budget is 12 lakh [#5 @ 00:00:02].".into()),
        jobs: Mutex::new(HashMap::new()),
        answers: Mutex::new(Vec::new()),
    });
    let app_url = serve(Router::new().fallback(app_api).with_state(app.clone())).await;
    let home = std::env::temp_dir().join(format!(
        "fusion-telegram-test-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("web.token"), "apptok\n").unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    if let Some(id) = owner {
        let s = json!({"enabled": true, "send": "popups",
                       "chat": {"id": id, "first_name": "Owner", "username": "owner", "linked_at": 1.0},
                       "pairing": null, "ask_chat": null});
        std::fs::write(home.join("telegram.json"), s.to_string()).unwrap();
        secrets.set(&[(TOKEN_NAME, TOKEN)]).unwrap();
    }
    let logs = Arc::new(Mutex::new(Vec::new()));
    let kept = logs.clone();
    let tg = Telegram::new(Setup {
        home: home.clone(),
        secrets: secrets.clone(),
        api_base: app_url,
        telegram_api: telegram_api.map_or(bot_url, str::to_string),
        hostname: "testhost".into(),
        log: Arc::new(move |m: &str| lock(&kept).push(m.to_string())),
        timing,
    })
    .unwrap();
    Harness {
        bot,
        app,
        tg,
        secrets,
        home,
        logs,
    }
}

impl Harness {
    async fn polling(&self) {
        until("the bot polls", 10, || {
            (self.tg.view()["polling"]["state"] == "polling").then_some(())
        })
        .await;
    }

    fn saved(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.home.join("telegram.json")).unwrap())
            .unwrap()
    }

    /// Nothing said in the log, or shown, carries the token.
    fn no_token_shown(&self) {
        for line in lock(&self.logs).iter() {
            assert!(!line.contains(SECRET_PART), "the token in the log: {line}");
        }
        assert!(!self.tg.view().to_string().contains(SECRET_PART));
    }

    async fn done(self) {
        self.no_token_shown();
        self.tg.stop().await;
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

async fn until<T>(what: &str, secs: u64, mut ok: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = ok() {
            return v;
        }
        assert!(Instant::now() < end, "waited {secs} s for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn alert(id: i64, title: &str, body: &str, fresh: bool, popup: bool, listed: bool) -> Alert {
    Alert {
        id,
        title: title.into(),
        body: body.into(),
        fresh,
        popup,
        listed,
    }
}

// ---------------------------------------------------------------------------------------------- the tests

#[tokio::test(flavor = "multi_thread")]
async fn pairing_links_the_first_private_chat_with_a_valid_code() {
    let h = harness("pairing", None, timing(), None).await;
    h.tg.start().await;
    assert_eq!(
        h.tg.view()["polling"]["state"],
        "off",
        "no token: nothing polled"
    );
    assert!(h.tg.pair().unwrap_err().contains("token first"));
    // the token: checked with Telegram, saved in the secrets, never shown
    let v = h.tg.set(&json!({"token": TOKEN})).await.unwrap();
    assert_eq!(v["token"], true);
    assert_eq!(v["bot"]["username"], "pytts_test_bot");
    assert_eq!(h.secrets.get(TOKEN_NAME).unwrap(), TOKEN);
    assert!(
        !std::fs::read_to_string(h.home.join("telegram.json"))
            .unwrap_or_default()
            .contains(SECRET_PART)
    );
    h.polling().await;
    let commands = until("setMyCommands", 5, || h.bot.calls_of("setMyCommands").pop()).await;
    let names: Vec<&str> = commands.body["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["command"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["start", "help", "search", "status", "new"]);
    let first = until("a long poll", 5, || {
        h.bot.calls_of("getUpdates").first().cloned()
    })
    .await;
    assert_eq!(
        first.body["timeout"], 50,
        "getUpdates is a 50-second long poll"
    );
    assert_eq!(
        first.body["allowed_updates"],
        json!(["message", "callback_query"])
    );

    let v = h.tg.pair().unwrap();
    let link = v["pairing"]["link"].as_str().unwrap().to_string();
    let code = link
        .strip_prefix("https://t.me/pytts_test_bot?start=")
        .expect(&link)
        .to_string();
    assert_eq!(code.len(), 8);
    assert!(v["pairing"]["until"].as_f64().unwrap() > fusion_telegram::settings::now() + 590.0);
    // a wrong code: the one short reply
    h.bot.push(7, "private", 7, "Mallory", "/start WRONGCOD");
    assert_eq!(
        until("a reply to 7", 10, || h.bot.texts_to(7).first().cloned()).await,
        STRANGER
    );
    // the right code from a group: no link
    h.bot
        .push(-100, "group", 8, "Grouped", &format!("/start {code}"));
    assert_eq!(
        until("a reply in the group", 10, || h
            .bot
            .texts_to(-100)
            .first()
            .cloned())
        .await,
        STRANGER
    );
    assert!(h.tg.view()["owner"].is_null());
    // the right code from a private chat: that's the owner
    h.bot
        .push(42, "private", 42, "Sara", &format!("/start {code}"));
    let hello = until("the link's message", 10, || {
        h.bot.texts_to(42).first().cloned()
    })
    .await;
    assert_eq!(
        hello,
        "Linked to Fusion on testhost. You'll get alerts here; send a question to ask Fusion."
    );
    let v = h.tg.view();
    assert_eq!(v["owner"]["id"], 42);
    assert_eq!(v["owner"]["first_name"], "Sara");
    assert!(v["pairing"].is_null(), "the code is used up");
    let saved = h.saved();
    assert_eq!(saved["chat"]["id"], 42);
    assert!(saved["pairing"].is_null());
    // a second user with the same code: a stranger; strangers again within the hour: no reply at all
    h.bot
        .push(43, "private", 43, "Eve", &format!("/start {code}"));
    assert_eq!(
        until("a reply to 43", 10, || h.bot.texts_to(43).first().cloned()).await,
        STRANGER
    );
    h.bot
        .push(43, "private", 43, "Eve", "what's in the recordings?");
    h.bot.push(7, "private", 7, "Mallory", "/status");
    h.bot.push(42, "private", 42, "Sara", "/help");
    let help = until("the owner's help", 10, || {
        h.bot.texts_to(42).get(1).cloned()
    })
    .await;
    assert!(
        help.starts_with("This bot is Fusion on testhost.") && help.contains("/search words"),
        "{help}"
    );
    assert_eq!(h.bot.texts_to(43).len(), 1);
    assert_eq!(h.bot.texts_to(7).len(), 1);
    assert_eq!(h.bot.texts_to(-100).len(), 1);
    assert!(
        lock(&h.app.asks).is_empty(),
        "nothing a stranger sends is acted on"
    );
    assert_eq!(h.tg.view()["owner"]["id"], 42);
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_code_links_no_one() {
    let t = Timing {
        pairing: Duration::from_millis(300),
        ..timing()
    };
    let h = harness("expired", None, t, None).await;
    h.secrets.set(&[(TOKEN_NAME, TOKEN)]).unwrap();
    h.tg.start().await;
    h.polling().await;
    let v = h.tg.pair().unwrap();
    let code = v["pairing"]["link"]
        .as_str()
        .unwrap()
        .rsplit('=')
        .next()
        .unwrap()
        .to_string();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        h.tg.view()["pairing"].is_null(),
        "the link isn't shown once the code is too old"
    );
    h.bot
        .push(42, "private", 42, "Sara", &format!("/start {code}"));
    assert_eq!(
        until("a reply", 10, || h.bot.texts_to(42).first().cloned()).await,
        STRANGER
    );
    assert!(h.tg.view()["owner"].is_null());
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn alerts_follow_what_to_send() {
    let h = harness("alerts", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    // popups (the default): one that pops up goes, one only in the bell doesn't; HTML escaped, the title bold
    h.tg.alert(alert(
        1,
        "<Budget> & co failed to transcribe",
        "ffmpeg: no audio",
        true,
        true,
        true,
    ));
    h.tg.alert(alert(2, "call is transcribed", "/rec", true, false, true));
    let first = until("the alert", 10, || {
        h.bot.calls_of("sendMessage").first().cloned()
    })
    .await;
    assert_eq!(first.body["chat_id"], 42);
    assert_eq!(first.body["parse_mode"], "HTML");
    assert_eq!(
        first.body["text"],
        "<b>&lt;Budget&gt; &amp; co failed to transcribe</b>\nffmpeg: no audio"
    );
    // the same notification grown: its message edited, not another sent
    h.tg.alert(alert(
        1,
        "2 recordings failed in rec",
        "<call> and other",
        false,
        true,
        true,
    ));
    let edit = until("the edit", 10, || {
        h.bot.calls_of("editMessageText").first().cloned()
    })
    .await;
    assert_eq!(edit.body["message_id"], 1);
    assert_eq!(
        edit.body["text"],
        "<b>2 recordings failed in rec</b>\n&lt;call&gt; and other"
    );
    // one that grew but was never sent isn't edited
    h.tg.alert(alert(
        2,
        "2 recordings transcribed",
        "call and more",
        false,
        false,
        true,
    ));
    // all: what's only in the bell goes too
    h.tg.set(&json!({"send": "all"})).await.unwrap();
    assert_eq!(h.saved()["send"], "all");
    h.tg.alert(alert(3, "Duplicates are found", "", true, false, true));
    until("the bell's one", 10, || {
        h.bot
            .texts_to(42)
            .iter()
            .any(|t| t == "<b>Duplicates are found</b>")
            .then_some(())
    })
    .await;
    // off: none, and nothing edited
    h.tg.set(&json!({"send": "off"})).await.unwrap();
    h.tg.alert(alert(
        4,
        "A backup fails",
        "the disk is full",
        true,
        true,
        true,
    ));
    h.tg.alert(alert(3, "2 duplicates are found", "", false, false, true));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let texts = h.bot.texts_to(42);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("transcribed") || t.contains("backup"))
    );
    assert_eq!(h.bot.calls_of("editMessageText").len(), 1);
    // a second at least between two messages to the chat
    let mut times: Vec<Instant> = lock(&h.bot.calls)
        .iter()
        .filter(|c| {
            matches!(c.method.as_str(), "sendMessage" | "editMessageText")
                && c.body["chat_id"] == 42
        })
        .map(|c| c.at)
        .collect();
    times.sort();
    assert_eq!(times.len(), 3);
    for w in times.windows(2) {
        assert!(
            w[1] - w[0] >= Duration::from_millis(990),
            "{:?} apart",
            w[1] - w[0]
        );
    }
    // no owner: nothing goes
    h.tg.set(&json!({"send": "popups"})).await.unwrap();
    h.tg.unlink().unwrap();
    h.tg.alert(alert(5, "Space runs low", "", true, true, true));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.bot.calls_of("sendMessage").len(), 2);
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_go_to_ask_and_long_answers_come_back_in_pieces() {
    let h = harness("ask", Some(42), timing(), None).await;
    let paragraph = |n: usize| {
        format!(
            "**Point {n}.** {}",
            "The contractor quoted twelve lakh for the work. "
                .repeat(10)
                .trim_end()
        )
    };
    let long = (0..21).map(paragraph).collect::<Vec<_>>().join("\n\n");
    assert!(long.chars().count() > 10_000);
    *lock(&h.app.answer) = long.clone();
    h.tg.start().await;
    h.polling().await;
    h.bot.push(
        42,
        "private",
        42,
        "Owner",
        "What did we decide about the budget?",
    );
    let replies = until("the answer in pieces", 20, || {
        let t = h.bot.texts_to(42);
        t.last().is_some_and(|l| l.contains("Sources")).then_some(t)
    })
    .await;
    assert!(replies.len() >= 3, "{} messages", replies.len());
    let sends = h.bot.calls_of("sendMessage");
    assert!(sends.iter().all(|c| c.body["parse_mode"] == "HTML"));
    for c in &sends {
        let text = c.body["text"].as_str().unwrap();
        assert!(format::strip(text).encode_utf16().count() <= 4096);
    }
    let all = sends
        .iter()
        .map(|c| format::strip(c.body["text"].as_str().unwrap()))
        .collect::<Vec<_>>()
        .join("\n\n");
    for n in 0..21 {
        assert!(
            all.contains(&format!("Point {n}. The contractor")),
            "paragraph {n} is there"
        );
    }
    assert!(
        sends[0].body["text"]
            .as_str()
            .unwrap()
            .starts_with("<b>Point 0.</b> The contractor")
    );
    assert!(
        all.ends_with("Sources\n• #5 2023-11-11 Budget review.wav"),
        "{}",
        &all[all.len() - 80..]
    );
    let typing = h.bot.calls_of("sendChatAction");
    assert!(
        typing.len() >= 2,
        "typing… while the job ran ({})",
        typing.len()
    );
    assert!(
        typing
            .iter()
            .all(|c| c.body["action"] == "typing" && c.body["chat_id"] == 42)
    );
    assert_eq!(
        lock(&h.app.asks)[0],
        json!({"question": "What did we decide about the budget?"})
    );
    assert_eq!(h.saved()["ask_chat"], 17, "the conversation is kept");
    // a follow-up continues it
    *lock(&h.app.answer) = "It was **12 lakh**, said at [#5 @ 00:00:02].".into();
    h.bot
        .push(42, "private", 42, "Owner", "And the contractor?");
    let n = replies.len();
    let next = until("the follow-up's answer", 10, || {
        h.bot.texts_to(42).get(n).cloned()
    })
    .await;
    assert_eq!(
        next,
        "It was <b>12 lakh</b>, said at [#5 @ 00:00:02].\n\n<b>Sources</b>\n• #5 2023-11-11 Budget review.wav"
    );
    assert_eq!(
        lock(&h.app.asks)[1],
        json!({"question": "And the contractor?", "chat_id": 17})
    );
    // /new: the next question starts another conversation
    h.bot.push(42, "private", 42, "Owner", "/new");
    let said = until("/new's reply", 10, || {
        h.bot.texts_to(42).get(n + 1).cloned()
    })
    .await;
    assert_eq!(said, "A new conversation: your next question starts it.");
    assert!(h.saved()["ask_chat"].is_null());
    // (code in a heading or in bold: Telegram takes no code inside bold, so it stays as written there)
    *lock(&h.app.answer) = "# The `config` file\n\nIt's **in `/etc`**, see `fusion config`.".into();
    h.bot.push(42, "private", 42, "Owner", "Something else?");
    let third = until("the third answer", 10, || {
        h.bot.calls_of("sendMessage").get(n + 2).cloned()
    })
    .await;
    assert_eq!(lock(&h.app.asks)[2], json!({"question": "Something else?"}));
    // (HTML Telegram refused would go again as plain text, a second later)
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        h.bot.calls_of("sendMessage").len(),
        n + 3,
        "one message: Telegram took its HTML"
    );
    assert_eq!(third.body["parse_mode"], "HTML");
    assert!(third.body["text"].as_str().unwrap().starts_with(
        "<b>The `config` file</b>\n\nIt's <b>in `/etc`</b>, see <code>fusion config</code>."
    ));
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn html_telegram_refuses_goes_again_as_plain_text() {
    let h = harness("plain", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    h.bot.script(
        "sendMessage",
        400,
        json!({"ok": false, "error_code": 400, "description": "Bad Request: can't parse entities: unsupported start tag"}),
    );
    h.tg.alert(alert(
        9,
        "call & co failed to transcribe",
        "no audio",
        true,
        true,
        true,
    ));
    let sends = until("the alert, twice", 10, || {
        let s = h.bot.calls_of("sendMessage");
        (s.len() >= 2).then_some(s)
    })
    .await;
    assert_eq!(sends[0].body["parse_mode"], "HTML");
    assert!(
        sends[1].body.get("parse_mode").is_none(),
        "{:?}",
        sends[1].body
    );
    assert_eq!(
        sends[1].body["text"],
        "call & co failed to transcribe\nno audio"
    );
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_cant_be_answered_says_why_in_one_sentence() {
    let h = harness("errors", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    h.app.no_ai.store(true, SeqCst);
    h.bot.push(42, "private", 42, "Owner", "Who called?");
    let said = until("the error", 10, || h.bot.texts_to(42).first().cloned()).await;
    assert_eq!(
        said,
        "Fusion couldn't answer that: AI isn't set up: no API key is set (Settings). Try /search with a few words instead."
    );
    h.app.no_ai.store(false, SeqCst);
    h.app.fail.store(true, SeqCst);
    h.bot.push(42, "private", 42, "Owner", "Who called again?");
    let said = until("the job's error", 10, || h.bot.texts_to(42).get(1).cloned()).await;
    assert_eq!(
        said,
        "Fusion couldn't answer that: the model didn't answer (tried 3 times). Try /search with a few words instead."
    );
    assert!(
        h.saved()["ask_chat"].is_null(),
        "no conversation kept from a failure"
    );
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn search_status_and_help() {
    let h = harness("commands", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    h.bot.push(42, "private", 42, "Owner", "/search budget");
    let found = until("the search", 10, || h.bot.texts_to(42).first().cloned()).await;
    assert!(
        found.starts_with(
            "2 recordings match “budget”:\n\n1. <b>2023-11-11 Budget review.wav</b> · "
        ),
        "{found}"
    );
    assert!(
        found.contains(" · at 0:02\nAli: let's go through the <b>budget</b>"),
        "{found}"
    );
    assert!(
        found.contains(" · at 1:15\nthe <b>budget</b> &amp; the plan"),
        "{found}"
    );
    assert_eq!(*lock(&h.app.searches), ["q=budget&per=5"]);
    h.bot.push(42, "private", 42, "Owner", "/search");
    let said = until("an empty search", 10, || h.bot.texts_to(42).get(1).cloned()).await;
    assert_eq!(
        said,
        "Send /search and some words, like /search budget meeting."
    );
    h.bot.push(42, "private", 42, "Owner", "/status");
    let said = until("the status", 10, || h.bot.texts_to(42).get(2).cloned()).await;
    assert_eq!(
        said,
        "Transcribing: 3 of 10 done in this run, now call.m4a.\nRecordings: 4 queued, 1 still being written.\n\
         Jobs running: 1\n• Build the graph (graph)"
    );
    h.bot.push(42, "private", 42, "Owner", "/frobnicate");
    let said = until("an unknown command", 10, || {
        h.bot.texts_to(42).get(3).cloned()
    })
    .await;
    assert_eq!(said, "Fusion has no /frobnicate. /help lists what it does.");
    // the owner's /start (no code) is help, as is /help
    h.bot.push(42, "private", 42, "Owner", "/start");
    let said = until("/start", 10, || h.bot.texts_to(42).get(4).cloned()).await;
    assert!(said.starts_with("This bot is Fusion on testhost."));
    assert!(lock(&h.app.asks).is_empty());
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn telegram_asks_to_wait_and_fusion_waits() {
    let h = harness("toomany", Some(42), timing(), None).await;
    let wait = json!({"ok": false, "error_code": 429, "description": "Too Many Requests: retry after 1",
                      "parameters": {"retry_after": 1}});
    h.bot.script("getUpdates", 429, wait.clone());
    h.tg.start().await;
    h.polling().await;
    let polls = until("two polls", 10, || {
        let p = h.bot.calls_of("getUpdates");
        (p.len() >= 2).then_some(p)
    })
    .await;
    assert!(
        polls[1].at - polls[0].at >= Duration::from_millis(990),
        "{:?}",
        polls[1].at - polls[0].at
    );
    // a message Telegram asks to wait for is sent again after the wait
    h.bot.script("sendMessage", 429, wait);
    h.tg.test().await.unwrap();
    let sends = h.bot.calls_of("sendMessage");
    assert_eq!(sends.len(), 2);
    assert!(sends[1].at - sends[0].at >= Duration::from_millis(990));
    assert_eq!(
        h.bot.texts_to(42),
        ["Fusion is connected.", "Fusion is connected."]
    );
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_token_stops_the_polling() {
    let h = harness("revoked", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    h.bot.refuse.store(true, SeqCst);
    h.bot.arrived.notify_waiters();
    let v = until("refused", 10, || {
        let v = h.tg.view();
        (v["polling"]["state"] == "refused").then_some(v)
    })
    .await;
    assert!(
        v["polling"]["error"].as_str().unwrap().contains("revoked"),
        "{v}"
    );
    let n = h.bot.calls_of("getUpdates").len();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(h.bot.calls_of("getUpdates").len(), n, "no more polling");
    assert!(h.tg.pair().unwrap_err().contains("refused"));
    assert!(lock(&h.logs).iter().any(|l| l.contains("Polling stopped")));
    // a token that works again starts it again
    h.bot.refuse.store(false, SeqCst);
    h.tg.set(&json!({"token": TOKEN})).await.unwrap();
    h.polling().await;
    assert_eq!(
        h.tg.view()["owner"]["id"],
        42,
        "the same bot's token keeps the owner"
    );
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_poller_is_said_and_waited_out() {
    let h = harness("conflict", Some(42), timing(), None).await;
    h.bot.conflict.store(true, SeqCst);
    h.tg.start().await;
    let v = until("the conflict", 10, || {
        let v = h.tg.view();
        (v["polling"]["state"] == "conflict").then_some(v)
    })
    .await;
    assert!(
        v["polling"]["error"]
            .as_str()
            .unwrap()
            .starts_with("Another program is taking this bot's messages")
    );
    h.bot.conflict.store(false, SeqCst);
    h.polling().await;
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_checked_before_it_is_saved() {
    let h = harness("token", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    let e =
        h.tg.set(&json!({"token": "not a token"}))
            .await
            .unwrap_err();
    assert!(e.starts_with("That isn't a bot token"), "{e}");
    let e =
        h.tg.set(&json!({"token": "987654321:AAUnknownFakeTokenForTests_000000"}))
            .await
            .unwrap_err();
    assert!(e.starts_with("Telegram didn't take that token"), "{e}");
    assert_eq!(h.secrets.get(TOKEN_NAME).unwrap(), TOKEN, "nothing saved");
    assert_eq!(h.tg.view()["owner"]["id"], 42);
    // another bot's token: saved, and the owner is forgotten (they'd start the new bot and link again)
    let v = h.tg.set(&json!({"token": OTHER})).await.unwrap();
    assert_eq!(v["bot"]["username"], "pytts_other_bot");
    assert!(v["owner"].is_null());
    assert_eq!(h.secrets.get(TOKEN_NAME).unwrap(), OTHER);
    // test needs an owner; unlink and remove
    assert!(h.tg.test().await.unwrap_err().contains("linked"));
    let v = h.tg.forget_token().await.unwrap();
    assert_eq!(v["token"], false);
    assert_eq!(v["polling"]["state"], "off");
    assert_eq!(h.secrets.get(TOKEN_NAME).unwrap(), "");
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn telegram_out_of_reach_is_said_without_the_token() {
    let h = harness(
        "unreachable",
        Some(42),
        timing(),
        Some("http://127.0.0.1:1"),
    )
    .await;
    h.tg.start().await;
    let v = until("retrying", 10, || {
        let v = h.tg.view();
        (v["polling"]["state"] == "retrying").then_some(v)
    })
    .await;
    let error = v["polling"]["error"].as_str().unwrap();
    assert!(error.starts_with("Telegram can't be reached"), "{error}");
    assert!(
        !error.contains(SECRET_PART) && !error.contains("/bot"),
        "{error}"
    );
    let e = h.tg.set(&json!({"token": OTHER})).await.unwrap_err();
    assert!(
        e.starts_with("The token couldn't be checked: Telegram can't be reached"),
        "{e}"
    );
    assert!(!e.contains("AAAnother"), "{e}");
    h.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_come_with_buttons_and_only_the_owner_answers() {
    let h = harness("approvals", Some(42), timing(), None).await;
    h.tg.start().await;
    h.polling().await;
    // sent whatever "what to send" says, with Approve and Reject buttons; HTML escaped
    h.tg.set(&json!({"send": "off"})).await.unwrap();
    h.tg.ask_approval(7, "Send <a.wav>?", "Flow: mail");
    let asked = until("the request", 10, || {
        h.bot.calls_of("sendMessage").first().cloned()
    })
    .await;
    assert_eq!(asked.body["chat_id"], 42);
    assert_eq!(
        asked.body["text"],
        "🙋 <b>Approval needed</b>\n<b>Send &lt;a.wav&gt;?</b>\nFlow: mail"
    );
    let row = &asked.body["reply_markup"]["inline_keyboard"][0];
    assert_eq!(row[0]["callback_data"], "ap:7:y");
    assert_eq!(row[1]["callback_data"], "ap:7:n");
    let message = 1;
    // someone else's press changes nothing
    h.bot.press(99, 99, message, "ap:7:y");
    until("the stranger answered", 10, || {
        h.bot
            .calls_of("answerCallbackQuery")
            .iter()
            .any(|c| c.body["text"] == STRANGER)
            .then_some(())
    })
    .await;
    assert!(lock(&h.app.answers).is_empty());
    // the owner's press is recorded through the app's API, and said
    h.bot.press(42, 42, message, "ap:7:n");
    until("the answer", 10, || {
        (!lock(&h.app.answers).is_empty()).then_some(())
    })
    .await;
    let (id, body) = lock(&h.app.answers)[0].clone();
    assert_eq!(id, 7);
    assert_eq!(
        body,
        json!({"approve": false, "via": "telegram", "by": "@owner (Telegram)"})
    );
    until("the press answered", 10, || {
        h.bot
            .calls_of("answerCallbackQuery")
            .iter()
            .any(|c| {
                c.body["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Rejected"))
            })
            .then_some(())
    })
    .await;
    // a second press: the app refuses, and the owner is told why
    h.bot.press(42, 42, message, "ap:7:y");
    until("the refusal", 10, || {
        h.bot
            .calls_of("answerCallbackQuery")
            .iter()
            .any(|c| {
                c.body["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("already approved"))
            })
            .then_some(())
    })
    .await;
    // decided: the message says how, its buttons gone
    h.tg.settle_approval(7, "Rejected by @owner (Telegram)");
    let edit = until("the edit", 10, || {
        h.bot.calls_of("editMessageText").first().cloned()
    })
    .await;
    assert_eq!(edit.body["message_id"], message);
    assert!(
        edit.body["text"]
            .as_str()
            .is_some_and(|t| t.ends_with("\n\n<b>Rejected by @owner (Telegram)</b>")),
        "{}",
        edit.body
    );
    assert!(edit.body.get("reply_markup").is_none());
    // a request never sent isn't edited
    h.tg.settle_approval(8, "Approved");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.bot.calls_of("editMessageText").len(), 1);
    h.done().await;
}
