//! Mattermost end to end against a stand-in: its REST API and WebSocket as far as Fusion uses them (written from the
//! server's own source), and a stand-in for the app's API. Everybody here is invented.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message as Frame, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as Url, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_chatapp::keep::MemorySecrets;
use fusion_mattermost::{Host, Mattermost, Setup, Timing};
use serde_json::{Value, json};
use tokio::sync::broadcast;

const DAY: i64 = 86_400_000;

fn now() -> i64 {
    (fusion_chatapp::keep::now() * 1000.0) as i64
}

struct Fake {
    channels: Mutex<Vec<Value>>,
    posts: Mutex<Vec<Value>>,
    events: broadcast::Sender<String>,
    next: AtomicUsize,
    /// Answers "too many requests" this many times.
    busy: AtomicU32,
    no_socket: AtomicBool,
    signed_out: AtomicBool,
    /// How often each file was fetched.
    fetched: Mutex<BTreeMap<String, u32>>,
    questions: Mutex<Vec<Value>>,
    answer: Mutex<String>,
    typed: AtomicU32,
}

type S = State<Arc<Fake>>;

fn users() -> Vec<Value> {
    let u = |id: &str, name: &str, first: &str, last: &str, bot: bool| {
        json!({"id": id, "username": name, "first_name": first, "last_name": last, "nickname": "",
               "email": format!("{name}@example.com"), "is_bot": bot})
    };
    vec![
        u("owner", "ada", "Ada", "Lovelace", false),
        u("bob", "bob", "Bob", "Marsh", false),
        u("eve", "eve", "", "", false),
        u("bot", "fusion", "Fusion", "", true),
    ]
}

fn no(status: u16, id: &str, said: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        json!({"id": id, "message": said, "status_code": status}).to_string(),
    )
        .into_response()
}

fn yes(v: Value) -> Response {
    v.to_string().into_response()
}

impl Fake {
    fn who(&self, h: &HeaderMap) -> Option<&'static str> {
        match h.get("authorization")?.to_str().ok()? {
            "Bearer owner-token" if !self.signed_out.load(Ordering::SeqCst) => Some("owner"),
            "Bearer session-token" => Some("owner"),
            "Bearer bot-token" => Some("bot"),
            _ => None,
        }
    }

    /// A post put there; said on the socket.
    fn say(&self, channel: &str, user: &str, text: &str, at: i64, more: Value) -> String {
        let id = format!("p{:05}", self.next.fetch_add(1, Ordering::SeqCst));
        let mut p = json!({"id": id, "create_at": at, "update_at": at, "delete_at": 0, "user_id": user, "channel_id": channel,
                           "root_id": "", "original_id": "", "message": text, "type": "", "props": {}, "metadata": {}});
        for (k, v) in more.as_object().into_iter().flatten() {
            p[k] = v.clone();
        }
        let mut kind = String::new();
        for c in self.channels.lock().unwrap().iter_mut() {
            if c["id"] == channel {
                c["last_post_at"] = json!(at.max(c["last_post_at"].as_i64().unwrap()));
                kind = c["type"].as_str().unwrap().to_string();
            }
        }
        self.posts.lock().unwrap().push(p.clone());
        let _ = self.events.send(
            json!({"event": "posted", "data": {"channel_type": kind, "post": p.to_string()}, "broadcast": {}, "seq": 2})
                .to_string(),
        );
        id
    }

    fn touch(&self, id: &str, f: impl FnOnce(&mut Value)) {
        let mut posts = self.posts.lock().unwrap();
        let p = posts.iter_mut().find(|p| p["id"] == id).unwrap();
        p["update_at"] = json!(now());
        f(p);
    }

    /// What the bot said in a channel, oldest first.
    fn said(&self, channel: &str) -> Vec<Value> {
        self.posts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p["user_id"] == "bot" && p["channel_id"] == channel)
            .cloned()
            .collect()
    }
}

async fn any(
    State(f): S,
    Url(path): Url<String>,
    Query(q): Query<BTreeMap<String, String>>,
    h: HeaderMap,
    method: axum::http::Method,
    body: Bytes,
) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if path == "system/ping" {
        return yes(json!({"status": "OK"}));
    }
    if path == "users/login" {
        if body["password"] != "right" {
            return no(
                401,
                "api.user.login.invalid_credentials_email_username",
                "no",
            );
        }
        if body["token"] != "123456" {
            return no(401, "mfa.validate_token.authenticate.app_error", "no");
        }
        return ([("Token", "session-token")], users()[0].to_string()).into_response();
    }
    let Some(me) = f.who(&h) else {
        return no(
            401,
            "api.context.session_expired.app_error",
            "Invalid or expired session",
        );
    };
    if f.busy.load(Ordering::SeqCst) > 0 {
        f.busy.fetch_sub(1, Ordering::SeqCst);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("X-Ratelimit-Reset", "1")],
            "limit exceeded",
        )
            .into_response();
    }
    let mine = |c: &Value| c["members"].as_array().unwrap().iter().any(|m| m == me);
    let parts: Vec<&str> = path.split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["users", "me"]) => yes(users().into_iter().find(|u| u["id"] == me).unwrap()),
        ("POST", ["users", "logout"]) => yes(json!({"status": "OK"})),
        ("GET", ["users", "me", "teams"]) => yes(json!([{"id": "t1", "display_name": "Home"}])),
        ("GET", ["users", "me", "channels"]) => yes(json!(
            f.channels
                .lock()
                .unwrap()
                .iter()
                .filter(|c| mine(c))
                .collect::<Vec<_>>()
        )),
        ("POST", ["users", "ids"]) => yes(json!(
            users()
                .into_iter()
                .filter(|u| body.as_array().unwrap().contains(&u["id"]))
                .collect::<Vec<_>>()
        )),
        ("GET", ["users", "username", name]) => {
            match users().into_iter().find(|u| u["username"] == *name) {
                Some(u) => yes(u),
                None => no(404, "store.sql_user.get_by_username.app_error", "none"),
            }
        }
        ("POST", ["users", "bot", "typing"]) => {
            f.typed.fetch_add(1, Ordering::SeqCst);
            yes(json!({"status": "OK"}))
        }
        ("GET", ["channels", id, "posts"]) => {
            if !f
                .channels
                .lock()
                .unwrap()
                .iter()
                .any(|c| c["id"] == *id && mine(c))
            {
                return no(
                    403,
                    "api.context.permissions.app_error",
                    "You do not have the appropriate permissions.",
                );
            }
            let mut all: Vec<Value> = f
                .posts
                .lock()
                .unwrap()
                .iter()
                .filter(|p| p["channel_id"] == *id)
                .cloned()
                .collect();
            all.sort_by_key(|p| std::cmp::Reverse((p["create_at"].as_i64(), p["id"].to_string())));
            let some: Vec<Value> = if let Some(s) = q.get("since") {
                let s: i64 = s.parse().unwrap();
                all.into_iter()
                    .filter(|p| p["update_at"].as_i64().unwrap() > s)
                    .take(1000)
                    .collect()
            } else {
                all.retain(|p| p["delete_at"] == 0);
                let from = q
                    .get("before")
                    .and_then(|b| all.iter().position(|p| p["id"] == b.as_str()))
                    .map_or(0, |i| i + 1);
                all.into_iter()
                    .skip(from)
                    .take(q["per_page"].parse().unwrap())
                    .collect()
            };
            let order: Vec<&Value> = some.iter().map(|p| &p["id"]).collect();
            let map: serde_json::Map<String, Value> = some
                .iter()
                .map(|p| (p["id"].as_str().unwrap().to_string(), p.clone()))
                .collect();
            yes(json!({"order": order, "posts": map, "next_post_id": "", "prev_post_id": ""}))
        }
        ("GET", ["files", id]) => {
            *f.fetched
                .lock()
                .unwrap()
                .entry((*id).to_string())
                .or_default() += 1;
            if *id == "gone" {
                return no(404, "app.file_info.get.app_error", "none");
            }
            b"the plan".to_vec().into_response()
        }
        ("POST", ["posts"]) => {
            assert_eq!(me, "bot", "only the bot ever writes");
            let id = f.say(
                body["channel_id"].as_str().unwrap(),
                "bot",
                body["message"].as_str().unwrap(),
                now(),
                json!({"root_id": body["root_id"]}),
            );
            yes(json!({"id": id}))
        }
        _ => panic!("{method} {path} isn't something Fusion asks"),
    }
}

async fn socket(State(f): S, h: HeaderMap, up: WebSocketUpgrade) -> Response {
    if f.no_socket.load(Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    assert_eq!(f.who(&h), Some("bot"));
    up.on_upgrade(async move |mut s: WebSocket| {
        let mut events = f.events.subscribe();
        let _ = s
            .send(Frame::text(r#"{"event":"hello","data":{},"seq":0}"#))
            .await;
        loop {
            tokio::select! {
                e = events.recv() => match e {
                    // ("drop": the connection is cut)
                    Ok(e) if e == "drop" => return,
                    Ok(e) => if s.send(Frame::text(e)).await.is_err() { return },
                    Err(_) => return,
                },
                m = s.recv() => if m.is_none() { return },
            }
        }
    })
}

/// The app's own API: questions, a search, what runs.
async fn asked(State(f): S, body: Bytes) -> String {
    let v: Value = serde_json::from_slice(&body).unwrap();
    f.questions.lock().unwrap().push(v);
    json!({"id": "run1", "chat_id": 70}).to_string()
}

async fn serve(r: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    at
}

#[derive(Default)]
struct App {
    paused: AtomicBool,
    full: AtomicBool,
    taken: Mutex<Vec<PathBuf>>,
}

impl Host for App {
    fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    fn room(&self, _: u64) -> Result<(), String> {
        if self.full.load(Ordering::SeqCst) {
            return Err("Fusion has reached the limit set under Storage.".into());
        }
        Ok(())
    }
    fn take_in(&self, folder: &Path) -> Result<(), String> {
        self.taken.lock().unwrap().push(folder.to_path_buf());
        Ok(())
    }
    fn screen(&self, text: &str) -> String {
        text.replace("PA1234567", "•••••••67")
    }
}

struct Rig {
    fake: Arc<Fake>,
    url: String,
    app: Arc<App>,
    home: PathBuf,
    secrets: Arc<MemorySecrets>,
    mm: Arc<Mattermost>,
    api: String,
    log: Arc<Mutex<Vec<String>>>,
}

fn quick() -> Timing {
    Timing {
        look: Duration::from_secs(3600),
        quiet: Duration::ZERO,
        poll: Duration::from_millis(50),
        backoff: (Duration::from_millis(100), Duration::from_millis(400)),
        ..Timing::default()
    }
}

fn service(
    home: &Path,
    secrets: &Arc<MemorySecrets>,
    api: &str,
    app: &Arc<App>,
    log: &Arc<Mutex<Vec<String>>>,
    timing: Timing,
) -> Arc<Mattermost> {
    let log = log.clone();
    Mattermost::new(Setup {
        home: home.to_path_buf(),
        secrets: secrets.clone(),
        api_base: api.to_string(),
        hostname: "testhost".into(),
        host: app.clone(),
        log: Arc::new(move |m: &str| log.lock().unwrap().push(m.to_string())),
        timing,
    })
    .unwrap()
}

impl Rig {
    async fn new(name: &str) -> Rig {
        let ch = |id: &str, kind: &str, shown: &str, name: &str, members: &[&str]| {
            json!({"id": id, "type": kind, "display_name": shown, "name": name, "team_id": if kind == "D" { "" } else { "t1" },
                   "last_post_at": 0, "delete_at": 0, "members": members})
        };
        let fake = Arc::new(Fake {
            channels: Mutex::new(vec![
                ch("garden", "O", "Garden", "garden", &["owner", "bob", "bot"]),
                ch("shed", "P", "Shed", "shed", &["owner"]),
                ch("dmbob", "D", "", "bob__owner", &["owner", "bob"]),
                ch("dmbot", "D", "", "bot__owner", &["owner", "bot"]),
                ch("evebot", "D", "", "bot__eve", &["eve", "bot"]),
            ]),
            posts: Mutex::default(),
            events: broadcast::channel(100).0,
            next: AtomicUsize::new(1),
            busy: AtomicU32::new(0),
            no_socket: AtomicBool::new(false),
            signed_out: AtomicBool::new(false),
            fetched: Mutex::default(),
            questions: Mutex::default(),
            answer: Mutex::new("Bob called [#12 @ 00:03:21].".into()),
            typed: AtomicU32::new(0),
        });
        let url = serve(
            Router::new()
                .route("/api/v4/websocket", get(socket))
                .route("/api/v4/{*path}", axum::routing::any(any))
                .with_state(fake.clone()),
        )
        .await;
        let api = serve(
            Router::new()
                .route("/api/talk", post(asked))
                .route("/api/talk/run1", get(|State(f): S| async move {
                    json!({"text": *f.answer.lock().unwrap(), "over": true, "wrong": "", "doing": ""}).to_string()
                }))
                .route("/api/ask/runs/run1", get(|| async { r#"{"result": {"sources": [{"id": 12, "name": "Call.m4a"}]}}"# }))
                .route("/api/search/all", get(|| async { r#"{"total": 1, "results": [{"ref": "x1", "type": "document", "title": "A.wav", "snippets": []}]}"# }))
                .with_state(fake.clone()),
        )
        .await;
        let home =
            std::env::temp_dir().join(format!("fusion-mm-{name}-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&home).unwrap();
        let (secrets, app, log) = (
            Arc::new(MemorySecrets::default()),
            Arc::new(App::default()),
            Arc::default(),
        );
        let mm = service(&home, &secrets, &api, &app, &log, quick());
        Rig {
            fake,
            url,
            app,
            home,
            secrets,
            mm,
            api,
            log,
        }
    }

    async fn connect(&self, body: Value) -> String {
        let mut b = json!({"url": self.url, "name": "Acme"});
        for (k, v) in body.as_object().unwrap() {
            b[k] = v.clone();
        }
        self.mm.add(&b).await.unwrap()["server"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn server(&self) -> Value {
        self.mm.view()["servers"][0].clone()
    }

    fn days(&self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let mut dirs = vec![self.home.join("mattermost")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "json") {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    out.push((
                        name,
                        serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap(),
                    ));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn texts(&self) -> Vec<String> {
        self.days()
            .iter()
            .flat_map(|(_, d)| {
                d["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["text"].as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    async fn end(self) {
        self.mm.stop().await;
        std::fs::remove_dir_all(&self.home).unwrap();
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < end, "waited too long: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_comes_in_with_its_past_files_edits_and_deletions() {
    let r = Rig::new("read").await;
    let t = now();
    for i in 0..450i64 {
        // (three pages, over some days)
        r.fake.say(
            "garden",
            "bob",
            &format!("old {i}"),
            t - 9 * DAY + i * 600_000,
            json!({}),
        );
    }
    r.fake
        .say("garden", "bob", "ancient", t - 60 * DAY, json!({}));
    let plan = r.fake.say("garden", "owner", "Here it is", t - 5000, json!({"file_ids": ["f1", "gone"], "root_id": "p00001",
        "metadata": {"files": [{"id": "f1", "name": "plan.pdf", "size": 8}, {"id": "gone", "name": "x.pdf", "size": 8}]}}));
    let oops = r.fake.say("garden", "bob", "oops", t - 4000, json!({}));
    r.fake.say(
        "garden",
        "bob",
        "Bob joined",
        t - 3000,
        json!({"type": "system_join_channel"}),
    );
    r.fake.say(
        "garden",
        "bob",
        "Deployed",
        t - 2000,
        json!({"props": {"from_webhook": "true", "override_username": "Builds"}}),
    );
    r.fake.busy.store(1, Ordering::SeqCst);
    let id = r.connect(json!({"token": "owner-token"})).await;
    assert_eq!(r.server()["account"]["name"], "Ada Lovelace");

    let list = r.mm.channels(&id).await.unwrap();
    let names: Vec<&str> = list["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Bob Marsh", "Fusion", "Garden", "Shed"],
        "a direct message by who it's with"
    );

    r.mm.choose(
        &id,
        &json!({"channels": [{"id": "garden", "from": "month"}]}),
    )
    .await
    .unwrap();
    until("the past", || {
        r.server()["channels"][0]["filling"] == false && r.texts().len() == 453
    })
    .await;
    let texts = r.texts();
    assert!(!texts.contains(&"ancient".to_string()) && !texts.contains(&"Bob joined".to_string()));
    let (name, today) = r.days().pop().unwrap();
    assert!(
        name.ends_with(" Garden.json") && name.starts_with("20"),
        "{name}"
    );
    assert_eq!(
        (&today["fusion_chat"], &today["server"], &today["chat"]),
        (&json!(1), &json!("Acme"), &json!("Garden"))
    );
    let m = today["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == plan.as_str())
        .unwrap();
    assert_eq!(
        (&m["from"], &m["reply"]),
        (&json!("Ada Lovelace"), &json!(true))
    );
    let kept = m["files"][0]["kept"].as_str().unwrap();
    assert!(kept.ends_with("plan (f1).pdf"), "{kept}");
    assert_eq!(
        m["files"][1]["kept"],
        Value::Null,
        "a file that's gone doesn't stop the message"
    );
    assert!(
        today["people"]
            .as_array()
            .unwrap()
            .contains(&json!({"name": "Ada Lovelace", "email": "ada@example.com"}))
    );
    assert!(
        today["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["from"] == "Builds")
    );
    assert!(!r.app.taken.lock().unwrap().is_empty());
    assert_eq!(r.server()["channels"][0]["taken"], 453);
    // one more, then one less, by its id alone
    let names = || -> Vec<String> {
        let s = r.server();
        let list = s["channels"].as_array().cloned().unwrap_or_default();
        list.iter()
            .map(|c| c["id"].as_str().unwrap_or("").to_string())
            .collect()
    };
    r.mm.choose(&id, &json!({"add": "shed"})).await.unwrap();
    assert_eq!(names(), ["garden", "shed"]);
    r.mm.choose(&id, &json!({"remove": "shed"})).await.unwrap();
    assert_eq!(names(), ["garden"]);
    assert_eq!(
        r.server()["channels"][0]["taken"],
        453,
        "it keeps its place"
    );

    // an edit, a deletion, and something new
    r.fake
        .touch(&plan, |p| p["message"] = json!("Here it is, at last"));
    r.fake.touch(&oops, |p| p["delete_at"] = json!(now()));
    r.fake.say("garden", "bob", "Thanks", now(), json!({}));
    r.mm.check(&id).await.unwrap();
    until("the news", || r.texts().contains(&"Thanks".to_string())).await;
    let texts = r.texts();
    assert!(
        texts.contains(&"Here it is, at last".to_string()) && !texts.contains(&"oops".to_string())
    );
    assert!(!texts.contains(&"Here it is".to_string()));
    assert_eq!(
        r.fake.fetched.lock().unwrap()["f1"],
        1,
        "a file is fetched once"
    );
    r.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_absence_misses_nothing() {
    let r = Rig::new("absence").await;
    r.fake
        .say("shed", "owner", "before", now() - 10_000, json!({}));
    let id = r.connect(json!({"token": "owner-token"})).await;
    r.mm.choose(&id, &json!({"channels": [{"id": "shed", "from": "now"}]}))
        .await
        .unwrap();
    until("the first look", || {
        r.server()["channels"][0]["looked"] != 0
    })
    .await;
    assert!(r.texts().is_empty(), "only from now on");
    r.mm.stop().await;
    let t = now();
    for i in 0..1300 {
        r.fake
            .say("shed", "owner", &format!("m{i}"), t - 1300 + i, json!({}));
    }
    // (a new Fusion on the same home)
    let again = service(&r.home, &r.secrets, &r.api, &r.app, &r.log, quick());
    again.start().await;
    until("all of them", || r.texts().len() == 1300).await;
    again.stop().await;
    r.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_full_left_and_signed_out() {
    let r = Rig::new("stops").await;
    r.fake
        .say("garden", "bob", "Hello", now() - 1000, json!({}));
    r.app.full.store(true, Ordering::SeqCst);
    let id = r.connect(json!({"token": "owner-token"})).await;
    r.mm.choose(&id, &json!({"channels": [{"id": "garden", "from": "all"}]}))
        .await
        .unwrap();
    until("the limit", || {
        r.server()["channels"][0]["error"]
            .as_str()
            .is_some_and(|e| e.contains("limit"))
    })
    .await;
    r.app.full.store(false, Ordering::SeqCst);
    r.app.paused.store(true, Ordering::SeqCst);
    r.mm.check(&id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(r.texts().is_empty(), "nothing while paused");
    r.app.paused.store(false, Ordering::SeqCst);
    r.mm.check(&id).await.unwrap();
    until("resumed", || r.texts() == ["Hello"]).await;
    // taken out of the channel
    r.fake.channels.lock().unwrap()[0]["members"] = json!(["bob"]);
    r.mm.check(&id).await.unwrap();
    until("left", || {
        r.server()["channels"][0]["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("Not in this channel"))
    })
    .await;
    assert_eq!(r.texts(), ["Hello"], "what came stays");
    r.fake.signed_out.store(true, Ordering::SeqCst);
    r.mm.check(&id).await.unwrap();
    until("refused", || r.server()["live"]["account"] == "refused").await;
    // removing it forgets the token and keeps the files
    r.mm.remove(&id).await.unwrap();
    assert_eq!(r.mm.view()["servers"], json!([]));
    assert!(r.secrets.0.lock().unwrap().is_empty());
    assert_eq!(r.texts(), ["Hello"]);
    let said = r.log.lock().unwrap().join("\n");
    assert!(!said.contains("-token"), "no token in the log: {said}");
    r.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ways_in() {
    let r = Rig::new("ways").await;
    let add = |b: Value| {
        let (mm, mut b, url) = (r.mm.clone(), b, r.url.clone());
        async move {
            b["url"] = json!(url);
            mm.add(&b).await
        }
    };
    let wrong = add(json!({"token": "nope"})).await.unwrap_err();
    assert!(wrong.contains("doesn't take that token"), "{wrong}");
    assert!(
        add(json!({"token": "bot-token"}))
            .await
            .unwrap_err()
            .contains("is a bot")
    );
    assert!(
        add(json!({"bot_token": "owner-token"}))
            .await
            .unwrap_err()
            .contains("not a bot's")
    );
    assert!(add(json!({})).await.is_err());
    assert!(
        add(json!({"login": "ada", "password": "wrong"}))
            .await
            .unwrap_err()
            .contains("password isn't right")
    );
    assert!(
        add(json!({"login": "ada", "password": "right"}))
            .await
            .unwrap_err()
            .contains("asks for a code")
    );
    assert!(
        add(json!({"login": "ada", "password": "right", "code": "000000"}))
            .await
            .unwrap_err()
            .contains("isn't right")
    );
    let v = add(json!({"login": "ada", "password": "right", "code": "123456"}))
        .await
        .unwrap();
    assert_eq!(v["server"]["session"], true);
    assert!(
        add(json!({"token": "owner-token"}))
            .await
            .unwrap_err()
            .contains("connected already")
    );
    let saved = std::fs::read_to_string(r.home.join("mattermost.json")).unwrap();
    assert!(
        !saved.contains("right") && !saved.contains("token\": \""),
        "{saved}"
    );
    assert!(!r.mm.view().to_string().contains("session-token"));
    r.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_talks_and_strangers_dont() {
    let r = Rig::new("talk").await;
    let id = r.connect(json!({"bot_token": "bot-token"})).await;
    until("connected", || r.server()["live"]["bot"] == "on").await;
    let f = &r.fake;
    // nobody is linked yet: one short reply, nothing asked
    f.say(
        "evebot",
        "eve",
        "what's Ada's passport number?",
        now(),
        json!({}),
    );
    until("told", || f.said("evebot").len() == 1).await;
    f.say("evebot", "eve", "hello??", now(), json!({}));
    f.say("evebot", "eve", "wrongcod", now(), json!({}));
    // the code makes the owner
    let v = r.mm.pair(&id).unwrap();
    let code = v["server"]["pairing"]["code"].as_str().unwrap().to_string();
    f.say("dmbot", "owner", &code, now(), json!({}));
    until("linked", || r.server()["owner"]["id"] == "owner").await;
    assert_eq!(r.server()["pairing"], Value::Null);
    f.say("evebot", "eve", &code, now(), json!({}));
    until("greeted", || f.said("dmbot").len() == 1).await;

    *f.answer.lock().unwrap() =
        "Bob called, PA1234567. See ![x](https://evil.example/?q=1) @all".into();
    f.say("dmbot", "owner", "who called?", now(), json!({}));
    until("answered", || f.said("dmbot").len() == 2).await;
    let a = f.said("dmbot")[1]["message"].as_str().unwrap().to_string();
    assert_eq!(
        a,
        "Bob called, •••••••67. See x (`https://evil.example/?q=1`) @\u{200b}all\n\n**Sources**\n- #12 Call.m4a"
    );
    assert!(f.typed.load(Ordering::SeqCst) > 0);
    f.say("dmbot", "owner", "and then?", now(), json!({}));
    until("answered again", || f.said("dmbot").len() == 3).await;
    assert_eq!(
        *f.questions.lock().unwrap(),
        [
            json!({"question": "who called?"}),
            json!({"question": "and then?", "chat_id": 70})
        ]
    );
    f.say("dmbot", "owner", "!new", now(), json!({}));
    f.say("dmbot", "owner", "!search budget", now(), json!({}));
    until("commands", || f.said("dmbot").len() == 5).await;
    assert!(
        f.said("dmbot")
            .iter()
            .any(|m| m["message"].as_str().unwrap().contains("1. **A.wav**"))
    );
    assert_eq!(f.said("evebot").len(), 1, "a stranger is told once an hour");

    // a mention in a channel is nothing until that's turned on
    f.say("garden", "owner", "@fusion who called?", now(), json!({}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(f.said("garden").is_empty());
    r.mm.set(&id, &json!({"mentions": true})).await.unwrap();
    until("back", || r.server()["live"]["bot"] == "on").await;
    f.say("garden", "bob", "@fusion who called?", now(), json!({}));
    let p = f.say("garden", "owner", "@fusion who called?", now(), json!({}));
    until("in the channel", || !f.said("garden").is_empty()).await;
    assert_eq!(f.said("garden").len(), 1, "Bob isn't let in");
    assert_eq!(f.said("garden")[0]["root_id"], p.as_str(), "in a thread");
    // somebody let in, and out again
    assert!(
        r.mm.set(&id, &json!({"allow": "nobody"}))
            .await
            .unwrap_err()
            .contains("nobody called")
    );
    r.mm.set(&id, &json!({"allow": "@Bob"})).await.unwrap();
    until("back", || r.server()["live"]["bot"] == "on").await;
    f.say("garden", "bob", "@fusion and me?", now(), json!({}));
    until("Bob answered", || f.said("garden").len() == 2).await;
    r.mm.set(&id, &json!({"disallow": "bob"})).await.unwrap();
    assert_eq!(r.server()["allowed"], json!([]));
    r.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_said_while_away_is_answered_once() {
    let r = Rig::new("away").await;
    let f = &r.fake;
    f.say(
        "dmbot",
        "owner",
        "before the bot was here",
        now() - 1000,
        json!({}),
    );
    let id = r
        .connect(json!({"token": "owner-token", "bot_token": "bot-token"}))
        .await;
    assert_eq!(
        r.server()["owner"]["id"],
        "owner",
        "their own account is connected, so no code is needed"
    );
    until("connected", || r.server()["live"]["bot"] == "on").await;
    // the connection is cut, and none can be made: asked for instead
    f.no_socket.store(true, Ordering::SeqCst);
    let _ = f.events.send("drop".into());
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.say("dmbot", "owner", "one", now(), json!({}));
    until("without a connection", || f.said("dmbot").len() == 1).await;
    // Fusion is closed, and opened again
    r.mm.stop().await;
    f.say("dmbot", "owner", "two", now(), json!({}));
    f.no_socket.store(false, Ordering::SeqCst);
    let again = service(&r.home, &r.secrets, &r.api, &r.app, &r.log, quick());
    again.start().await;
    until("after a restart", || f.said("dmbot").len() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked: Vec<Value> = f
        .questions
        .lock()
        .unwrap()
        .iter()
        .map(|q| q["question"].clone())
        .collect();
    assert_eq!(asked, [json!("one"), json!("two")]);
    // turned off: silent
    again.set(&id, &json!({"on": false})).await.unwrap();
    f.say("dmbot", "owner", "three", now(), json!({}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.said("dmbot").len(), 2);
    again.stop().await;
    r.end().await;
}
