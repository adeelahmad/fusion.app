//! The MCP server end to end inside the crate: a stand-in for the app's API, the server on its port, and a client
//! speaking JSON-RPC over streamable HTTP as curl would (initialize, tools/list, tools/call); the gate's 401 and
//! 404; the service following its settings (the token, the quick tunnel's start and its error, the named tunnel
//! with a fake Cloudflare and a fake edge connection); the real Cloudflare client against a local stand-in
//! of the v4 API; and cloudflared as a stand-in (examples/fake_cloudflared.rs, which plays Cloudflare's edge on a
//! local port) for both tunnels: the commands pytts runs, what it makes of their log, that it stops them, that
//! they end when pytts ends, and that only the MCP endpoint answers through them. Ports: 18921-18939 (this
//! test's own).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use fusion_mcp::cloudflare_api::{Cloudflare, CloudflareClient, DnsRecord, TunnelInfo};
use fusion_mcp::named::{self, Connector, Ended, Leg, Report};
use fusion_mcp::settings::{
    CLOUDFLARE_API_TOKEN, McpSettings, MemorySecrets, NamedSettings, SecretStore, Secrets,
    TUNNEL_TOKEN, TunnelCredentials, TunnelMode,
};
use fusion_mcp::{Mcp, Setup, app_api::AppApi, server, tools};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn temp_home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pytts-mcp-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("web.token"), "apptok\n").unwrap();
    dir
}

/// The app's API, as far as the tools ask it.
#[derive(Default)]
struct FakeApi {
    seen: Mutex<Vec<String>>,
    /// The bodies of the datasets' changes, by route.
    changes: Mutex<Vec<(String, Value)>>,
    polls: Mutex<u32>,
}

fn file_doc() -> Value {
    json!({
        "media": {"id": 5, "name": "2023-11-11 Budget review.wav", "title": null, "path": "/x/a.wav",
                  "dated": 1699693200.0, "duration": 136.08, "language": "english", "status": "transcribed"},
        "speakers": [{"id": 11, "label": "S1", "seconds": 54.0, "turns": 18, "voice": "Ali", "auto": 0},
                     {"id": 12, "label": "S2", "seconds": 54.0, "turns": 18, "voice": "Unknown 1", "auto": 1}],
        "segments": [
            {"idx": 0, "t0": 0.0, "t1": 2.0, "speaker": "S1", "text": "let's go through the budget", "translation": null},
            {"idx": 1, "t0": 2.89, "t1": 5.9, "speaker": "S2", "text": "the contractor quoted twelve lakh", "translation": null},
            {"idx": 2, "t0": 7.02, "t1": 11.0, "speaker": "S1", "text": "that is more than we planned", "translation": null},
        ],
        "ai_docs": [], "collections": [], "fields": [], "notes": [], "highlights": [],
    })
}

async fn fake_api(
    State(s): State<Arc<FakeApi>>,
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
    if method != Method::GET && (h("x-fusion") != "1" || h("x-pytts") != "1") {
        return (
            StatusCode::FORBIDDEN,
            json!({"error": "missing X-Pytts header"}).to_string(),
        );
    }
    let path = uri.path().to_string();
    lock(&s.seen).push(format!(
        "{method} {}",
        uri.path_and_query().map_or("", |p| p.as_str())
    ));
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let ok = |v: Value| (StatusCode::OK, v.to_string());
    let bad = |code: StatusCode, m: &str| (code, json!({"error": m}).to_string());
    match (method.as_str(), path.as_str()) {
        ("GET", "/api/search") => ok(json!({
            "total": 1, "page": 1, "per_page": 5, "warning": "",
            "results": [{"id": 5, "name": "2023-11-11 Budget review.wav", "title": null, "dated": 1699693200.0,
                         "duration": 136.08, "language": "english", "voices": ["Ali", "Unknown 1"],
                         "snippets": [{"idx": 0, "t0": 0.0, "speaker": "Ali", "html": "go through the <mark>budget</mark>"}]}],
            "facets": {"kind": {"label": "Status"}},
        })),
        ("GET", "/api/files/5") => ok(file_doc()),
        ("GET", "/api/ask/history") => ok(
            json!({"total": 2, "sources": {"fusion": 1, "claude": 1}, "chats": [
                {"id": 7, "title": "Launch budget", "source": "claude", "starred": true, "updated": 1699693200.0, "questions": 2}
            ]}),
        ),
        ("PUT", "/api/ask/chats/7") => ok(json!({"id": 7, "title": body["title"]})),
        ("POST", "/api/ask/import") => ok(json!({"job": "j1", "paths": body["paths"]})),
        ("GET", "/api/assistant") => ok(json!({"mode": "autopilot"})),
        ("POST", "/api/ask") => {
            assert_eq!(body["act"], false, "asked over MCP, it only reads");
            ok(json!({"run": "r7", "chat_id": body["chat_id"]}))
        }
        ("GET", "/api/ask/runs/r7") => ok(json!({"status": "done", "chat_id": 7, "error": null,
            "result": {"answer": "12,000 euros [#5 @ 00:00:00]", "sources": [{"id": 5}]}})),
        ("GET", "/api/ask/export") => ok(
            json!({"name": "ask-7-launch-budget.jsonl", "mime": "application/x-ndjson",
            "text": "{\"messages\":[{\"role\":\"user\",\"content\":\"Budget?\"}]}\n"}),
        ),
        ("GET", p) if p.starts_with("/api/files/") => bad(StatusCode::NOT_FOUND, "no such file"),
        ("GET", "/api/voices") => ok(
            json!({"voices": [{"id": 2, "name": "Ali", "auto": 0, "speakers": 5, "files": 5, "minutes": 3.5}],
                                            "unnamed": {"speakers": 0, "minutes": 0.0}}),
        ),
        ("GET", "/api/people/Unknown%201") => ok(json!({
            "voice": {"id": 4, "name": "Unknown 1"}, "stats": {"recordings": 2, "first": 1699693200.0, "last": 1716239400.0},
            "together": [], "by_month": [],
            "recordings": [{"id": 5, "name": "a", "dated": 1699693200.0, "seconds": 54.0, "lines": 18}],
        })),
        ("GET", "/api/collections") => ok(
            json!([{"id": 1, "name": "Budget talks", "description": "", "text": "transcript contains budget",
                                                   "members": 3, "seconds": 374.7, "first": 1699693200.0, "last": 1716239400.0}]),
        ),
        ("POST", "/api/collections/Budget%20talks/rag/search") => {
            assert_eq!(body, json!({"q": "kitchen", "k": 3}));
            ok(
                json!([{"media_id": 5, "name": "a.wav", "title": null, "dated": 1699693200.0, "t0": 2.89, "t1": 5.9,
                        "first": 1, "last": 1, "speakers": ["Unknown 1"], "text": "the contractor quoted", "score": 0.71}]),
            )
        }
        ("POST", "/api/collections/Empty/rag/search") => bad(
            StatusCode::BAD_REQUEST,
            "this collection isn't indexed yet: build its index first",
        ),
        ("GET", "/api/graph/search") => ok(
            json!([{"id": 7, "name": "Lahore", "type": "Location", "voice_id": null, "mentions": 30}]),
        ),
        ("GET", "/api/graph/node/e7") => ok(json!({
            "kind": "entity", "entity": {"id": 7, "name": "Lahore", "type": "Location", "created": 1.0},
            "aliases": [], "relations": [], "said_by": [{"name": "Sara", "n": 18}], "mentions": 30, "recordings": 3,
            "files": [{"media_id": 1, "name": "dinner", "dated": 1709407800.0,
                       "items": [{"idx": 3, "t": 11.7, "said_by": "Sara", "line": "Lahore wale ghar"}]}],
        })),
        ("GET", "/api/graph/node/e7/dossier") => {
            let q = uri.query().unwrap_or("");
            assert!(q.contains("page=2") && q.contains("qpage=2"), "{q}");
            ok(json!({
                "node": "e7", "name": "Lahore", "type": "Location", "aliases": [{"alias": "Lahor"}],
                "said": [{"text": "Where the family lives."}],
                "connections": [{"type": "talked about by", "reversed": false, "n": 2, "items": [
                    {"node": "v2", "name": "Sara", "type": "Person", "description": null, "hidden": false},
                    {"node": "v9", "name": "Gone", "type": "Person", "description": null, "hidden": true}]}],
                "sources": {"total": 3, "page": 2, "per": 10, "items": [
                    {"media_id": 1, "resource_id": null, "title": "dinner", "kind": "recording", "dated": 1709407800.0, "mentions": 4}]},
                "quotes": {"total": 30, "page": 2, "per": 10, "items": [
                    {"media_id": 1, "t": 11.7, "said_by": "Sara", "line": "Lahore wale ghar", "quote": "Lahore",
                     "title": "dinner", "dated": 1709407800.0, "origin": "rules"}]},
                "said_by": [{"name": "Sara", "n": 18}],
                "people": [{"node": "v2", "name": "Sara", "roles": ["says it"], "n": 18}],
                "places": [{"node": "e8", "name": "Model Town", "roles": ["part of"], "n": 1}],
                "counts": {"connections": 2, "sources": 3, "quotes": 30, "first": 1709407800.0, "last": null},
            }))
        }
        ("POST", "/api/graph/ask") => {
            assert_eq!(body["question"], "who spoke of the budget?");
            assert_eq!(body["scope"], "file");
            assert_eq!(body["ref"], 5);
            ok(json!({"job": "j1"}))
        }
        ("GET", "/api/jobs/j1") => {
            let mut n = lock(&s.polls);
            *n += 1;
            if *n < 2 {
                ok(json!({"id": "j1", "status": "running", "title": "who", "result": null}))
            } else {
                ok(json!({"id": "j1", "status": "done", "title": "who",
                          "result": {"answer": "Ali did [#5 @ 00:00:00]", "citations": [], "mode": "local"}}))
            }
        }
        ("GET", "/api/resources/results") => ok(json!({
            "query": uri.query().unwrap_or(""), "threshold": 0.5, "more": false,
            "hits": [{"ref": "x9", "name": "street.jpg", "node": "plugin.cams.faces", "kind": "faces",
                      "label": "Ali", "confidence": 0.77, "below": false, "box": [0.4, 0.1, 0.1, 0.15],
                      "resource_id": 9, "producer": "plugin.cams.faces@1"}]})),
        ("GET", "/api/scenes/search") => ok(json!({
            "q": "a red card",
            "indexed": {"videos": 1, "shots": 3},
            "scenes": [{"resource": "x4", "title": "Cards", "shot": 1, "start": 0.0, "end": 4.0, "key": "t=000002.000",
                        "image": "/api/resources/x4/derivatives/7/file", "caption": "a red card",
                        "labels": [{"group": "colour", "label": "warm colours", "p": 0.8}], "clip": null,
                        "similarity": 0.33}]
        })),
        ("POST", "/api/decide") => ok(json!({"answers": {"decision": {
            "type": "choice", "choice": "billing", "confidence": 0.9, "model": "laya",
            "probabilities": {"billing": 0.93, "delivery": 0.07}}}})),
        ("GET", "/api/search/everything") => ok(json!({
            "indexed": {"pictures": 1, "videos": 0, "sounds": 0}, "model": "m", "media_model": "m",
            "groups": [{"kind": "pictures", "hits": [{"resource": "x7", "media_id": null, "name": "sea.jpg",
                "title": "", "t0": null, "t1": null, "key": "", "image": null, "score": 0.71}]}]})),
        ("GET", "/api/pictures/search") => ok(json!({
            "q": "a red card", "pictures": [{"resource": "x9", "key": "", "title": "street.jpg", "similarity": 0.31},
                {"resource": "x4", "key": "t=000012.500", "title": "", "kind": "video", "t": 12.5,
                 "image": "/api/resources/x4/derivatives/7/file", "similarity": 0.28}]})),
        ("GET", "/api/sounds/search") => ok(json!({
            "q": "a dog barking", "sounds": [{"resource": "x7", "media_id": 5, "title": "Garden", "kind": "audio",
                "t0": 20.0, "t1": 30.0, "similarity": 0.41, "name": "garden.m4a"}]})),
        ("GET", "/api/pictures/similar") => ok(json!({"by": "copies", "pictures": [
            {"resource": "x4", "key": "t=000003.000", "title": "Meeting", "kind": "video", "t": 3.0, "bits": 2,
             "similarity": 0.969}]})),
        ("GET", "/api/library/duplicates") => ok(json!({"counts": {"looks alike": 1}, "groups": [
            {"how": "looks alike", "detail": {"bits": 3}, "items": [
                {"resource": "x8", "title": "Card", "kind": "image", "size": 10, "path": "/p/a.jpg"},
                {"resource": "x9", "title": "Card copy", "kind": "image", "size": 9, "path": "/p/b.jpg"}]}]})),
        ("GET", "/api/datasets") => ok(
            json!({"datasets": [{"id": 1, "slug": "tools", "title": "Tools",
            "description": "tool calls", "task": "sft", "card": "long card", "versions": 2,
            "latest": {"version": 2, "state": "draft", "counts": {"kept": 3, "review": 1}, "recipe": {},
                       "created": 1699693200.0, "frozen": null}}], "builtin": []}),
        ),
        ("GET", "/api/datasets/tools") => ok(
            json!({"dataset": {"id": 1, "slug": "tools", "title": "Tools",
            "draft": 2, "versions": [{"version": 1, "state": "frozen", "counts": {"kept": 2}},
                                     {"version": 2, "state": "draft", "counts": {"kept": 3, "review": 1}}],
            "exporters": [{"format": "jsonl", "title": "JSON Lines"}, {"format": "openai", "title": "OpenAI"}]}}),
        ),
        ("GET", "/api/datasets/tools/versions/2/rows") => {
            assert!(uri.query().unwrap_or("").contains("state=review"), "{uri}");
            ok(
                json!({"rows": [{"id": 9, "digest": "ab12", "seq": 4, "split": "train", "state": "review",
                "kind": "pair", "input": "q", "output": "a", "data": {}, "pii": [],
                "source": {"steps": ["build:mcp"], "models": {"build:mcp": "MCP token"}}}], "next": null, "total": 1}),
            )
        }
        ("POST", "/api/datasets")
        | ("POST", "/api/datasets/tools/rows")
        | ("PATCH", "/api/datasets/tools/rows/ab12")
        | ("POST", "/api/pilot/do") => {
            lock(&s.changes).push((format!("{method} {path}"), body.clone()));
            match path.as_str() {
                "/api/datasets" => ok(
                    json!({"dataset": {"id": 2, "slug": body["slug"], "title": body["title"],
                    "draft": null, "versions": [], "exporters": []}}),
                ),
                "/api/pilot/do" => ok(
                    json!({"mcp": true, "jobs": [{"task": "Turn on dark mode", "state": "asking",
                               "lines": [], "question": [1, "Let it?"]}]}),
                ),
                "/api/datasets/tools/rows" => ok(json!({"version": 2, "added": 1, "already": 1})),
                _ => ok(
                    json!({"row": {"id": 10, "digest": "cd34", "state": "review", "kind": "pair",
                    "input": body["input"], "output": "a", "source": {"steps": ["build:mcp", "edit"]}}}),
                ),
            }
        }
        ("POST", "/api/datasets/tools/versions/2/freeze") => {
            assert_eq!(body, json!({}), "never drop_waiting");
            (
                StatusCode::CONFLICT,
                json!({"error": "1 rows still wait for review: keep or drop them first, or \
                freeze with drop_waiting to leave them out", "waiting": 1})
                .to_string(),
            )
        }
        ("POST", "/api/datasets/tools/versions/1/export") => {
            ok(json!({"export": {"id": 3, "format": body["format"],
            "dir": "/home/datasets/tools/v1", "files": [{"name": "train.jsonl", "size": 10, "sha256": "ff"}],
            "digest": "ee", "already": false}}))
        }
        ("GET", "/api/resources/x9") => {
            ok(json!({"ref": "x9", "kind": "image", "name": "street.jpg"}))
        }
        _ => (StatusCode::NOT_FOUND, "404: Not Found".to_string()),
    }
}

async fn serve(port: u16, app: Router) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
}

async fn start_fake_api(port: u16) -> Arc<FakeApi> {
    let state = Arc::new(FakeApi::default());
    serve(
        port,
        Router::new().fallback(fake_api).with_state(state.clone()),
    )
    .await;
    state
}

/// One JSON-RPC message to the MCP endpoint: the status, the headers and the body (JSON when it is).
async fn rpc(
    port: u16,
    token: Option<&str>,
    host: Option<&str>,
    path: &str,
    msg: &Value,
) -> (u16, HeaderMap, Value) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut req = client
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-06-18")
        .body(msg.to_string());
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    if let Some(h) = host {
        req = req.header("Host", h);
    }
    let r = req.send().await.unwrap();
    let (status, headers) = (r.status().as_u16(), r.headers().clone());
    let text = r.text().await.unwrap();
    (
        status,
        headers,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn call(port: u16, token: &str, name: &str, args: Value) -> Value {
    let (status, _, v) = rpc(
        port,
        Some(token),
        None,
        "/mcp",
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}}),
    )
    .await;
    assert_eq!(status, 200, "{name}: {v}");
    v["result"].clone()
}

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#;

/// Ask's tools for the recordings, as far as these tests ask them (the app gives the real ones).
#[derive(Default)]
struct FakeAsk {
    calls: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl tools::RecordingTools for FakeAsk {
    async fn specs(&self) -> Vec<Value> {
        vec![
            json!({"type": "function", "function": {"name": "search_words", "description": "Search the recordings by their words: the catalogue's full-text search.",
                   "parameters": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["query"]}}}),
            json!({"type": "function", "function": {"name": "read_recording", "description": "Read a recording's transcript from a time on.",
                   "parameters": {"type": "object", "properties": {"file_id": {"type": "integer"}}, "required": ["file_id"]}}}),
        ]
    }

    async fn call(&self, name: &str, args: &Value) -> Result<String, String> {
        lock(&self.calls).push((name.to_string(), args.clone()));
        match (name, args["file_id"].as_i64()) {
            ("search_words", _) => Ok("#5 2023-11-11 Budget review.wav\n  [#5 @ 00:00:00] Ali: let's go through the budget".into()),
            ("read_recording", Some(5)) => Ok("[#5 @ 00:00:00] Ali: let's go through the budget".into()),
            _ => Err("no recording #99".into()),
        }
    }
}

#[tokio::test]
async fn the_tools_answer_over_streamable_http() {
    let home = temp_home("tools");
    let api = start_fake_api(18921).await;
    let ask = Arc::new(FakeAsk::default());
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    let api_client = AppApi::new("http://127.0.0.1:18921", home.join("web.token")).unwrap();
    let tools = tools::Tools::new(
        api_client,
        "9.9",
        Some(ask.clone() as Arc<dyn tools::RecordingTools>),
    );
    let running = server::start(18922, gate.clone(), tools).await.unwrap();
    let port = running.port;

    let (status, headers, v) = rpc(
        port,
        Some("mcptok"),
        None,
        "/mcp",
        &serde_json::from_str(INIT).unwrap(),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap()
            .contains("application/json")
    );
    assert_eq!(v["result"]["serverInfo"]["name"], "fusion");
    assert_eq!(v["result"]["serverInfo"]["version"], "9.9");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    assert!(
        v["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("search_words")
    );
    let (status, _, _) = rpc(
        port,
        Some("mcptok"),
        None,
        "/mcp",
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!(status, 202);

    // Ask's tools beside the API's, all read-only
    let (status, _, v) = rpc(
        port,
        Some("mcptok"),
        None,
        "/mcp",
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(status, 200);
    let listed = v["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let mut want: Vec<&str> = tools::API_TOOLS
        .iter()
        .copied()
        .chain(["search_words", "read_recording"])
        .collect();
    want.sort_unstable();
    assert_eq!(names, want);
    for t in listed {
        assert!(
            t["description"].as_str().is_some_and(|d| d.len() > 30),
            "{t}"
        );
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        // (find_login only reads, but is the owner's own token's alone)
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            t["annotations"]["readOnlyHint"],
            !(fusion_mcp::datasets::is_write(name)
                || (tools::OWNER_TOOLS.contains(&name)
                    && !["find_login", "apps_status"].contains(&name))),
            "{t}"
        );
    }
    let search = listed.iter().find(|t| t["name"] == "search_words").unwrap();
    assert_eq!(search["inputSchema"]["required"], json!(["query"]));

    // Ask's: its text for the model, its errors as the tool's
    let r = call(
        port,
        "mcptok",
        "search_words",
        json!({"query": "budget speaker:Ali", "limit": 5}),
    )
    .await;
    assert_ne!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("[#5 @ 00:00:00] Ali"),
        "{r}"
    );
    assert_eq!(
        lock(&ask.calls)[0],
        (
            "search_words".to_string(),
            json!({"query": "budget speaker:Ali", "limit": 5})
        )
    );
    let r = call(port, "mcptok", "read_recording", json!({"file_id": 99})).await;
    assert_eq!(r["isError"], true);
    assert_eq!(r["content"][0]["text"], "no recording #99");

    // the API's
    let r = call(port, "mcptok", "get_person", json!({"name": "Unknown 1"})).await;
    assert_eq!(
        r["structuredContent"]["recordings"][0]["minutes_speaking"], 0.9,
        "{r}"
    );
    let r = call(
        port,
        "mcptok",
        "get_dossier",
        json!({"node": "e7", "page": 2}),
    )
    .await;
    let d = &r["structuredContent"];
    assert_eq!(d["name"], "Lahore", "{r}");
    assert_eq!(d["also_called"][0], "Lahor");
    assert_eq!(
        d["connections"][0]["with"].as_array().map(Vec::len),
        Some(1),
        "hidden ones left out: {r}"
    );
    assert_eq!(d["quotes"]["items"][0]["text"], "Lahore wale ghar");
    assert_eq!(d["sources"]["items"][0]["mentions"], 4);
    assert_eq!(d["people"][0]["how"][0], "says it");
    assert_eq!(d["places"][0]["name"], "Model Town");
    let r = call(port, "mcptok", "list_chats", json!({})).await;
    assert_eq!(
        r["structuredContent"]["chats"][0]["title"], "Launch budget",
        "{r}"
    );
    assert_eq!(r["structuredContent"]["chats"][0]["source"], "claude");
    assert_eq!(r["structuredContent"]["more"], true);
    let r = call(
        port,
        "mcptok",
        "change_chat",
        json!({"chat": 7, "title": "Budget"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["title"], "Budget", "{r}");
    let r = call(port, "mcptok", "change_chat", json!({"chat": 7})).await;
    assert_eq!(r["isError"], true, "{r}");
    let r = call(
        port,
        "mcptok",
        "import_chats",
        json!({"paths": ["/home/you/export.zip"]}),
    )
    .await;
    assert_eq!(r["structuredContent"]["job"], "j1", "{r}");
    let r = call(
        port,
        "mcptok",
        "ask_chat",
        json!({"chat": 7, "question": "How much?"}),
    )
    .await;
    assert_eq!(
        r["structuredContent"]["answer"], "12,000 euros [#5 @ 00:00:00]",
        "{r}"
    );
    // (deleting asks first, and here there's nobody to ask)
    for (tool, args) in [
        ("delete_chats", json!({"chats": [7]})),
        ("undo_chat_import", json!({})),
    ] {
        let r = call(port, "mcptok", tool, args).await;
        assert!(
            r["isError"] == true && r.to_string().contains("asks the owner first"),
            "{r}"
        );
    }
    let r = call(
        port,
        "mcptok",
        "export_chat",
        json!({"chats": "7", "format": "jsonl"}),
    )
    .await;
    assert!(
        r["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("{\"messages\"")),
        "{r}"
    );
    let r = call(
        port,
        "mcptok",
        "export_chat",
        json!({"chats": "7", "format": "pdf"}),
    )
    .await;
    assert_eq!(r["isError"], true, "{r}");
    let r = call(port, "mcptok", "list_collections", json!({})).await;
    assert_eq!(
        r["structuredContent"]["collections"][0]["rule"],
        "transcript contains budget"
    );
    let r = call(
        port,
        "mcptok",
        "graph_ask",
        json!({"question": "who spoke of the budget?", "scope": "recording",
                                                     "scope_ref": "5", "wait_seconds": 30}),
    )
    .await;
    assert_eq!(
        r["structuredContent"]["answer"], "Ali did [#5 @ 00:00:00]",
        "{r}"
    );
    let r = call(
        port,
        "mcptok",
        "graph_ask",
        json!({"question": "x", "scope": "galaxy"}),
    )
    .await;
    assert_eq!(r["isError"], true);
    let r = call(port, "mcptok", "job_status", json!({"job": "nope"})).await;
    assert_eq!(r["isError"], true);
    // resources (P16): every node's results, a face by name, one resource
    let r = call(
        port,
        "mcptok",
        "search_faces",
        json!({"name": "Ali Khan", "min_confidence": 0.6}),
    )
    .await;
    let hit = &r["structuredContent"]["results"][0];
    assert_eq!(
        (hit["ref"].as_str(), hit["label"].as_str()),
        (Some("x9"), Some("Ali")),
        "{r}"
    );
    assert!(hit.get("producer").is_none(), "cut down: {hit}");
    let r = call(
        port,
        "mcptok",
        "search_results",
        json!({"query": "label:car", "resource": "x9", "limit": 900}),
    )
    .await;
    assert_eq!(r["structuredContent"]["more"], false, "{r}");
    let r = call(port, "mcptok", "resource_info", json!({"resource": "x9"})).await;
    assert_eq!(r["structuredContent"]["kind"], "image", "{r}");
    // pictures by what they show (CLIP): the file and how close, nothing else
    let r = call(
        port,
        "mcptok",
        "search_pictures",
        json!({"query": "a red card", "limit": 900}),
    )
    .await;
    let pic = &r["structuredContent"]["pictures"][0];
    assert_eq!(
        (pic["ref"].as_str(), pic["similarity"].as_f64()),
        (Some("x9"), Some(0.31)),
        "{r}"
    );
    assert!(pic.get("key").is_none(), "cut down: {pic}");
    let at = &r["structuredContent"]["pictures"][1];
    assert_eq!(
        (at["ref"].as_str(), at["t"].as_f64(), at["kind"].as_str()),
        (Some("x4"), Some(12.5), Some("video")),
        "{r}"
    );
    assert!(at.get("image").is_none() && pic.get("t").is_none(), "{r}");
    // scenes: the video, the shot and when, its caption and labels; nothing else
    let r = call(
        port,
        "mcptok",
        "search_scenes",
        json!({"query": "a red card"}),
    )
    .await;
    let sc = &r["structuredContent"]["scenes"][0];
    assert_eq!(
        (sc["ref"].as_str(), sc["shot"].as_i64(), sc["end"].as_f64()),
        (Some("x4"), Some(1), Some(4.0)),
        "{r}"
    );
    assert_eq!(sc["labels"], json!(["warm colours"]), "{r}");
    assert!(
        sc.get("image").is_none() && sc.get("key").is_none(),
        "cut down: {sc}"
    );
    // everything by meaning: each kind's hits cut down, and nothing asked for is refused in words
    let r = call(
        port,
        "mcptok",
        "search_everything",
        json!({"query": "the sea", "tag": "family"}),
    )
    .await;
    let g = &r["structuredContent"]["groups"][0];
    assert_eq!(
        (
            g["kind"].as_str(),
            g["hits"][0]["ref"].as_str(),
            g["hits"][0]["closeness"].as_f64()
        ),
        (Some("pictures"), Some("x7"), Some(0.71)),
        "{r}"
    );
    assert!(
        g["hits"][0].get("image").is_none() && g["hits"][0].get("start").is_none(),
        "{r}"
    );
    let r = call(port, "mcptok", "search_everything", json!({})).await;
    assert_eq!(r["isError"], json!(true), "{r}");
    // a decision: the answer and how sure; a kind there isn't is refused in words
    let about = |kind: &str| {
        json!({"text": "I was charged twice", "kind": kind, "question": "Which team?",
               "answers": ["billing: money", "delivery"]})
    };
    let r = call(port, "mcptok", "decide", about("choice")).await;
    assert_eq!(r["structuredContent"]["choice"], "billing", "{r}");
    let r = call(port, "mcptok", "decide", about("essay")).await;
    assert_eq!(r["isError"], true, "{r}");
    let r = call(port, "mcptok", "search_scenes", json!({})).await;
    assert_eq!(r["isError"], true, "{r}");
    let r = call(port, "mcptok", "search_pictures", json!({"query": "  "})).await;
    assert_eq!(r["isError"], true, "{r}");
    // sounds by what they are (CLAP): the moment and the recording to cite
    let r = call(
        port,
        "mcptok",
        "search_sounds",
        json!({"query": "a dog barking"}),
    )
    .await;
    let snd = &r["structuredContent"]["sounds"][0];
    assert_eq!(
        (
            snd["ref"].as_str(),
            snd["t0"].as_f64(),
            snd["recording"].as_i64()
        ),
        (Some("x7"), Some(20.0), Some(5)),
        "{r}"
    );
    assert!(snd.get("name").is_none(), "cut down: {snd}");
    let r = call(port, "mcptok", "search_sounds", json!({"query": ""})).await;
    assert_eq!(r["isError"], true, "{r}");
    // pictures like one (CLIP by default, or near-copies), and the library's duplicates, cut down
    let r = call(
        port,
        "mcptok",
        "similar_pictures",
        json!({"resource": "x9", "by": "copies", "key": "t=000012.500"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["pictures"][0]["ref"], "x4", "{r}");
    let r = call(
        port,
        "mcptok",
        "similar_pictures",
        json!({"resource": "x9", "by": "sideways"}),
    )
    .await;
    assert_eq!(r["isError"], true, "{r}");
    let r = call(port, "mcptok", "find_duplicates", json!({"kind": "image"})).await;
    let g = &r["structuredContent"]["groups"][0];
    assert_eq!(
        (g["how"].as_str(), g["files"][1]["ref"].as_str()),
        (Some("looks alike"), Some("x9")),
        "{r}"
    );
    assert!(g["files"][0].get("path").is_none(), "cut down: {g}");
    let seen = lock(&api.seen).clone();
    assert!(
        seen.iter().any(|q| q == "GET /api/people/Unknown%201"),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|q| q.starts_with("GET /api/resources/results?q=kind%3Afaces+label%3A%22Ali+Khan%22+confidence%3A%3E%3D0.6")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|q| q.contains("q=label%3Acar") && q.contains("limit=500") && q.contains("of=x9")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|q| q == "GET /api/pictures/search?q=a+red+card&limit=200"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|q| q
                == "GET /api/pictures/similar?resource=x9&by=copies&limit=20&key=t%3D000012.500"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|q| q == "GET /api/library/duplicates?limit=50&kind=image"),
        "{seen:?}"
    );

    // the datasets' (ADR-127): read, and with the MCP token made; what's added waits for the owner's review
    let r = call(port, "mcptok", "list_datasets", json!({})).await;
    let d = &r["structuredContent"]["datasets"][0];
    assert_eq!(d["latest"]["counts"]["review"], 1, "{r}");
    assert!(d.get("card").is_none());
    let r = call(port, "mcptok", "get_dataset", json!({"dataset": "tools"})).await;
    assert_eq!(
        r["structuredContent"]["export_formats"],
        json!(["jsonl", "openai"]),
        "{r}"
    );
    let r = call(
        port,
        "mcptok",
        "read_examples",
        json!({"dataset": "tools", "state": "review"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["version"], 2, "the draft: {r}");
    assert_eq!(
        r["structuredContent"]["examples"][0]["made"],
        json!(["build:mcp"])
    );
    let r = call(
        port,
        "mcptok",
        "create_dataset",
        json!({"slug": " support ", "title": "Support"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["slug"], "support", "{r}");
    let r = call(
        port,
        "mcptok",
        "add_examples",
        json!({"dataset": "tools", "examples": [
        {"kind": "pair", "input": "q", "output": "a", "state": "kept"}]}),
    )
    .await;
    assert_eq!(r["structuredContent"]["added"], 1, "{r}");
    assert_eq!(r["structuredContent"]["already_there"], 1);
    let r = call(
        port,
        "mcptok",
        "edit_example",
        json!({"dataset": "tools", "example": "ab12", "input": "q2"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["example"]["state"], "review", "{r}");
    let r = call(
        port,
        "mcptok",
        "edit_example",
        json!({"dataset": "tools", "example": "ab12"}),
    )
    .await;
    assert_eq!(r["isError"], true, "nothing to change: {r}");
    let r = call(
        port,
        "mcptok",
        "edit_example",
        json!({"dataset": "tools", "example": 12, "input": "q2"}),
    )
    .await;
    assert_ne!(
        r["error"]["code"], -32602,
        "the id read_examples gives is taken as it is: {r}"
    );
    let r = call(
        port,
        "mcptok",
        "freeze_dataset_version",
        json!({"dataset": "tools", "version": 2}),
    )
    .await;
    assert_eq!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("wait for review"),
        "{r}"
    );
    let r = call(
        port,
        "mcptok",
        "export_dataset_version",
        json!({"dataset": "tools", "version": 1}),
    )
    .await;
    assert_eq!(r["structuredContent"]["format"], "jsonl", "{r}");
    assert_eq!(r["structuredContent"]["files"][0]["name"], "train.jsonl");
    let changes = lock(&api.changes).clone();
    assert_eq!(changes[0].0, "POST /api/datasets");
    assert_eq!(changes[0].1["slug"], "support");
    assert_eq!(changes[1].0, "POST /api/datasets/tools/rows");
    assert_eq!(
        changes[1].1,
        json!({"rows": [{"kind": "pair", "input": "q", "output": "a"}], "made": "build:mcp",
               "model": "MCP token", "state": "review"})
    );
    assert_eq!(changes[2].0, "PATCH /api/datasets/tools/rows/ab12");
    assert_eq!(changes[2].1, json!({"app": "MCP token", "input": "q2"}));
    assert_eq!(changes.len(), 3, "the empty edit reached nothing");

    // the Mac's apps: the app is told who asks, and only the task goes along
    let r = call(
        port,
        "mcptok",
        "use_apps",
        json!({"task": "Turn on dark mode", "from": "me"}),
    )
    .await;
    assert_eq!(r["structuredContent"]["tasks"][0]["state"], "asking", "{r}");
    assert_eq!(
        lock(&api.changes)[3],
        (
            "POST /api/pilot/do".to_string(),
            json!({"task": "Turn on dark mode", "from": "mcp"})
        )
    );

    // a tool that doesn't exist, and arguments that don't fit: errors, not a crash
    let (status, _, v) = rpc(port, Some("mcptok"), None, "/mcp",
        &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "delete_everything", "arguments": {}}})).await;
    assert_eq!(status, 200);
    assert!(v["error"].is_object(), "{v}");
    let (_, _, v) = rpc(port, Some("mcptok"), None, "/mcp",
        &json!({"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {"name": "get_person", "arguments": {"name": 5}}})).await;
    assert!(
        v["error"].is_object() || v["result"]["isError"] == true,
        "{v}"
    );
    assert_eq!(lock(&ask.calls).len(), 2, "nothing else reached Ask");

    // without Ask's tools (the app gave none): the API's alone
    let tools = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18921", home.join("web.token")).unwrap(),
        "9.9",
        None,
    );
    let mut want: Vec<&str> = tools::API_TOOLS.to_vec();
    want.sort_unstable();
    assert_eq!(tools.names().await, want);

    running.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}
#[tokio::test]
async fn the_gate_wants_the_token_and_a_known_host() {
    let home = temp_home("gate");
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    let tools = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18929", home.join("web.token")).unwrap(),
        "1",
        None,
    );
    let running = server::start(18928, gate.clone(), tools).await.unwrap();
    let init: Value = serde_json::from_str(INIT).unwrap();

    let (status, headers, v) = rpc(18928, None, None, "/mcp", &init).await;
    assert_eq!(status, 401);
    assert_eq!(headers["www-authenticate"], "Bearer realm=\"Fusion\"");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("Authorization: Bearer")
    );
    assert_eq!(rpc(18928, Some("wrong"), None, "/mcp", &init).await.0, 401);
    assert_eq!(
        rpc(18928, Some("mcptok"), Some("evil.example"), "/mcp", &init)
            .await
            .0,
        404
    );
    assert_eq!(
        rpc(18928, Some("mcptok"), None, "/api/settings", &init)
            .await
            .0,
        404
    );
    assert_eq!(
        rpc(18928, None, None, "/api/settings", &init).await.0,
        404,
        "another path: 404 with no token too"
    );
    assert_eq!(
        rpc(
            18928,
            Some("mcptok"),
            Some("mcp.example.com"),
            "/mcp",
            &init
        )
        .await
        .0,
        404
    );
    gate.allow_host("mcp.example.com");
    assert_eq!(
        rpc(
            18928,
            Some("mcptok"),
            Some("mcp.example.com"),
            "/mcp",
            &init
        )
        .await
        .0,
        200
    );
    assert_eq!(
        rpc(18928, None, Some("mcp.example.com"), "/mcp", &init)
            .await
            .0,
        401
    );
    // a port that's taken is said plainly
    let gate2 = Arc::new(server::Gate::default());
    let tools2 = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18929", home.join("web.token")).unwrap(),
        "1",
        None,
    );
    let e = server::start(18928, gate2, tools2).await.err().unwrap();
    assert!(e.contains("port 18928 is taken"), "{e}");
    running.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}

/// Cloudflare as a fake for the service's test: a tunnel made, routed and pointed at.
#[derive(Default)]
struct FakeCloudflare {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl Cloudflare for FakeCloudflare {
    async fn zone_id(&self, zone: &str) -> Result<String, String> {
        lock(&self.calls).push(format!("zone {zone}"));
        Ok("z".into())
    }
    async fn tunnels(&self, _account: &str, _name: &str) -> Result<Vec<TunnelInfo>, String> {
        Ok(Vec::new())
    }
    async fn create_tunnel(
        &self,
        _account: &str,
        name: &str,
        _secret: &[u8],
    ) -> Result<TunnelInfo, String> {
        lock(&self.calls).push("create".into());
        Ok(TunnelInfo {
            id: "11111111-2222-3333-4444-555555555555".into(),
            name: name.into(),
        })
    }
    async fn tunnel_token(&self, _account: &str, _tunnel_id: &str) -> Result<String, String> {
        Err("not used".into())
    }
    async fn put_ingress(
        &self,
        _account: &str,
        _tunnel_id: &str,
        ingress: &Value,
    ) -> Result<(), String> {
        lock(&self.calls).push(format!("ingress {ingress}"));
        Ok(())
    }
    async fn dns_records(&self, _zone_id: &str, _name: &str) -> Result<Vec<DnsRecord>, String> {
        Ok(Vec::new())
    }
    async fn create_cname(&self, _zone_id: &str, name: &str, target: &str) -> Result<(), String> {
        lock(&self.calls).push(format!("cname {name} {target}"));
        Ok(())
    }
    async fn update_cname(&self, _z: &str, _r: &str, _n: &str, _t: &str) -> Result<(), String> {
        Ok(())
    }
}

/// An edge connection that comes up at once and stays until stopped (the port it's given: where requests go).
#[derive(Default)]
struct AlwaysUp {
    ports: Mutex<Vec<u16>>,
}

#[async_trait]
impl Connector for AlwaysUp {
    async fn run(
        &self,
        _c: &TunnelCredentials,
        port: u16,
        stop: CancellationToken,
        report: Report,
    ) -> Ended {
        lock(&self.ports).push(port);
        report(Leg::Up(0, "mel01".into()));
        stop.cancelled().await;
        Ended::Stopped
    }
}

async fn wait_for(mcp: &Mcp, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let v = mcp.view().await;
        if ok(&v) {
            return v;
        }
        assert!(tokio::time::Instant::now() < deadline, "{what}: {v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_service_follows_its_settings() {
    let home = temp_home("service");
    start_fake_api(18924).await;
    // the quick tunnel's service, refusing (no tunnel can reach the edge from here anyway)
    serve(
        18926,
        Router::new().fallback(|| async {
            (StatusCode::OK, r#"{"success": false, "result": null, "errors": [{"code": 1013, "message": "too many tunnels"}]}"#)
        }),
    )
    .await;
    let cf = Arc::new(FakeCloudflare::default());
    let logged: Arc<Mutex<Vec<String>>> = Arc::default();
    let store = Arc::new(MemorySecrets::default());
    let edge = Arc::new(AlwaysUp::default());
    let mcp = Mcp::new(Setup {
        home: home.clone(),
        secrets: store.clone(),
        api_base: "http://127.0.0.1:18924".into(),
        recordings: None,
        actions: None,
        version: "1".into(),
        log: {
            let logged = logged.clone();
            Arc::new(move |m: &str| lock(&logged).push(m.to_string()))
        },
        find: Arc::new(|_| None),
        cloudflare_api: None,
        quick_service: Some("http://127.0.0.1:18926".into()),
        cloudflare: Some({
            let cf = cf.clone();
            Arc::new(move |token: &str| {
                assert_eq!(token, "cf-token");
                Ok(cf.clone() as Arc<dyn Cloudflare>)
            })
        }),
        connector: Some(edge.clone()),
        quick: None,
        watch: None,
        oauth_fetch: None,
        github: None,
    })
    .unwrap();
    mcp.start().await;
    let v = mcp.view().await;
    assert_eq!(v["server"]["state"], "off");
    assert_eq!(v["settings"]["enabled"], false);
    assert_eq!(v["settings"]["port"], 8769);
    assert!(
        !home.join("mcp.json").exists(),
        "nothing written until something is saved"
    );

    let on = |extra: Value| {
        let mut s = json!({"enabled": true, "port": 18925, "tunnel": "off"});
        for (k, x) in extra.as_object().unwrap() {
            s[k] = x.clone();
        }
        json!({"settings": s})
    };
    let v = mcp.put_settings(&on(json!({}))).await.unwrap();
    assert_eq!(v["server"]["state"], "running", "{v}");
    assert_eq!(v["local"], "http://127.0.0.1:18925/mcp");
    let init: Value = serde_json::from_str(INIT).unwrap();
    let t1 = mcp.token().unwrap()["token"].as_str().unwrap().to_string();
    assert_eq!(rpc(18925, Some(&t1), None, "/mcp", &init).await.0, 200);
    let t2 = mcp.new_token().unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(t1, t2);
    assert_eq!(
        rpc(18925, Some(&t1), None, "/mcp", &init).await.0,
        401,
        "the old token stops working at once"
    );
    assert_eq!(rpc(18925, Some(&t2), None, "/mcp", &init).await.0, 200);
    assert!(
        !mcp.view().await.to_string().contains(&t2),
        "the page's view never holds the token"
    );

    // the quick tunnel: only by hand, only in its mode
    assert!(
        mcp.quick_start()
            .await
            .unwrap_err()
            .contains("choose the quick tunnel")
    );
    mcp.put_settings(&on(json!({"tunnel": "quick"})))
        .await
        .unwrap();
    let v = mcp.view().await;
    assert_eq!(
        v["quick"]["state"], "off",
        "saving the mode doesn't start it"
    );
    let v = mcp.quick_start().await.unwrap();
    assert_eq!(v["quick"]["state"], "starting");
    let v = wait_for(&mcp, "the quick tunnel's error", |v| {
        v["quick"]["state"] == "error"
    })
    .await;
    assert!(
        v["quick"]["error"]
            .as_str()
            .unwrap()
            .contains("too many tunnels"),
        "{v}"
    );
    let v = mcp.quick_stop().await.unwrap();
    assert_eq!(v["quick"]["state"], "off");

    // the named tunnel: missing settings are said, then it's set up and connected
    let named = json!({"tunnel": "named", "named": {"account_id": "0123456789ABCDEF0123456789abcdef",
                                                    "zone": "example.com", "hostname": "mcp.example.com"}});
    mcp.put_settings(&on(named.clone())).await.unwrap();
    let v = wait_for(&mcp, "the token is missing", |v| {
        v["named"]["state"] == "error"
    })
    .await;
    assert!(
        v["named"]["reason"]
            .as_str()
            .unwrap()
            .contains("a Cloudflare API token"),
        "{v}"
    );
    assert_eq!(v["cloudflare_token"], false);
    let mut body = on(named);
    body["cloudflare_api_token"] = json!("cf-token");
    mcp.put_settings(&body).await.unwrap();
    let v = wait_for(&mcp, "connected", |v| v["named"]["state"] == "connected").await;
    assert_eq!(v["named"]["endpoint"], "https://mcp.example.com/mcp");
    assert_eq!(v["named"]["locations"], json!(["mel01"]));
    assert_eq!(
        v["named"]["tunnel_id"],
        "11111111-2222-3333-4444-555555555555"
    );
    assert_eq!(
        v["settings"]["named"]["account_id"],
        "0123456789abcdef0123456789abcdef"
    );
    assert_eq!(v["cloudflare_token"], true);
    assert!(!v.to_string().contains("cf-token"));
    let calls = lock(&cf.calls).clone();
    assert!(
        calls
            .iter()
            .any(|c| c.contains("\"service\":\"http://127.0.0.1:18925\"")),
        "{calls:?}"
    );
    assert!(calls.contains(
        &"cname mcp.example.com 11111111-2222-3333-4444-555555555555.cfargotunnel.com".to_string()
    ));
    // the secrets are in the store (the app's: secrets.yml), never in mcp.json
    let tunnel = named::parse_token(&store.get(TUNNEL_TOKEN).unwrap()).unwrap();
    assert_eq!(tunnel.tunnel_id, "11111111-2222-3333-4444-555555555555");
    assert_eq!(store.get(CLOUDFLARE_API_TOKEN).unwrap(), "cf-token");
    assert_eq!(store.get("mcp_token").unwrap(), t2);
    let saved = std::fs::read_to_string(home.join("mcp.json")).unwrap();
    assert!(
        !saved.contains("cf-token") && !saved.contains(&t2) && !saved.contains("token\""),
        "{saved}"
    );
    // the edge connection's only place to send requests is the MCP server
    assert_eq!(*lock(&edge.ports), [18925]);
    assert_eq!(
        rpc(18925, Some(&t2), Some("mcp.example.com"), "/mcp", &init)
            .await
            .0,
        200
    );

    // off again: the hostname is no longer answered; then the server stops
    mcp.put_settings(&on(json!({"tunnel": "off"})))
        .await
        .unwrap();
    assert_eq!(mcp.view().await["named"]["state"], "off");
    assert_eq!(
        rpc(18925, Some(&t2), Some("mcp.example.com"), "/mcp", &init)
            .await
            .0,
        404
    );
    let v = mcp
        .put_settings(&json!({"settings": {"enabled": false, "port": 18925}}))
        .await
        .unwrap();
    assert_eq!(v["server"]["state"], "off");
    let refused = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get("http://127.0.0.1:18925/mcp")
        .send()
        .await;
    assert!(refused.is_err(), "nothing listens once it's off");
    assert!(
        mcp.put_settings(&json!({"settings": {"enabled": true, "port": 0}}))
            .await
            .is_err()
    );
    assert!(
        lock(&logged)
            .iter()
            .any(|m| m.contains("the named tunnel is connected"))
    );
    mcp.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}

/// Cloudflare's v4 API as a stand-in: what it was asked, and the answers a real one gives (with fields the
/// client doesn't read).
#[derive(Default)]
struct FakeV4 {
    asked: Mutex<Vec<(String, String, String, Value)>>,
    /// Where the fake cloudflared reads the tunnel's ingress (as cloudflared takes it from Cloudflare).
    ingress_file: Option<std::path::PathBuf>,
}

async fn fake_v4(
    State(s): State<Arc<FakeV4>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let path = uri.path().to_string();
    let query = uri.query().unwrap_or("").to_string();
    lock(&s.asked).push((
        format!("{method} {path}"),
        query.clone(),
        auth.clone(),
        body,
    ));
    let ok = |result: Value| {
        (
            StatusCode::OK,
            json!({"success": true, "errors": [], "messages": [], "result": result}).to_string(),
        )
    };
    if auth != "Bearer cf-token" {
        return (
            StatusCode::FORBIDDEN,
            json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}], "messages": [], "result": null}).to_string(),
        );
    }
    let tid = "11111111-2222-3333-4444-555555555555";
    match (method.as_str(), path.as_str()) {
        ("GET", "/client/v4/zones") => ok(json!([{"id": "zone1", "name": "example.com", "status": "pending", "activated_on": null}])),
        ("GET", "/client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel") => ok(json!([])),
        ("POST", "/client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel") => ok(json!({
            "id": tid, "account_tag": "0123456789abcdef0123456789abcdef", "created_at": "2026-12-01T00:00:00Z",
            "deleted_at": null, "name": "pytts-mcp", "connections": [], "metadata": {}, "status": "inactive",
            "tun_type": "cfd_tunnel", "remote_config": true,
        })),
        ("PUT", p) if p == format!("/client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel/{tid}/configurations") => {
            if let Some(file) = &s.ingress_file {
                let asked = lock(&s.asked).last().map(|a| a.3.clone()).unwrap_or_default();
                let rules: Vec<String> = asked["config"]["ingress"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| format!("{} {}", r["hostname"].as_str().unwrap_or("*"), r["service"].as_str().unwrap_or("")))
                    .collect();
                std::fs::write(file, rules.join("\n") + "\n").unwrap();
            }
            ok(json!({"tunnel_id": tid, "version": 1, "config": {}, "source": "cloudflare"}))
        }
        ("GET", "/client/v4/zones/zone1/dns_records") => ok(json!([])),
        ("POST", "/client/v4/zones/zone1/dns_records") => ok(json!({"id": "rec1", "type": "CNAME", "name": "mcp.example.com",
                                                                      "content": format!("{tid}.cfargotunnel.com"), "proxied": true,
                                                                      "ttl": 1, "proxiable": true, "comment": null, "tags": []})),
        _ => (StatusCode::NOT_FOUND, json!({"success": false, "errors": [{"code": 7003, "message": "No route for that URI"}], "result": null}).to_string()),
    }
}

#[tokio::test]
async fn the_real_client_speaks_cloudflares_api() {
    let state = Arc::new(FakeV4::default());
    serve(
        18927,
        Router::new().fallback(fake_v4).with_state(state.clone()),
    )
    .await;
    let base = "http://127.0.0.1:18927/client/v4";
    let settings = McpSettings {
        enabled: true,
        port: 8769,
        tunnel: TunnelMode::Named,
        named: NamedSettings {
            account_id: "0123456789abcdef0123456789abcdef".into(),
            zone: "example.com".into(),
            hostname: "mcp.example.com".into(),
        },
        ..McpSettings::default()
    };
    let secrets = Secrets {
        cloudflare_api_token: "cf-token".into(),
        ..Secrets::default()
    };
    let client = CloudflareClient::new("cf-token", Some(base)).unwrap();
    let creds = named::provision(&client, &settings, &secrets)
        .await
        .unwrap();
    assert_eq!(creds.tunnel_id, "11111111-2222-3333-4444-555555555555");
    let asked = lock(&state.asked).clone();
    let what: Vec<&str> = asked.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        what,
        [
            "GET /client/v4/zones",
            "GET /client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel",
            "GET /client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel",
            "POST /client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel",
            "PUT /client/v4/accounts/0123456789abcdef0123456789abcdef/cfd_tunnel/11111111-2222-3333-4444-555555555555/configurations",
            "GET /client/v4/zones/zone1/dns_records",
            "POST /client/v4/zones/zone1/dns_records",
        ]
    );
    assert!(asked.iter().all(|a| a.2 == "Bearer cf-token"));
    assert_eq!(asked[0].1, "name=example.com");
    // a new set-up: the tunnel looked for by its name, then by its name before the rename (ADR-026), then made
    assert_eq!(asked[1].1, "name=fusion-mcp&is_deleted=false");
    assert_eq!(asked[2].1, "name=pytts-mcp&is_deleted=false");
    let made = &asked[3].3;
    assert_eq!(made["name"], "fusion-mcp");
    assert_eq!(made["config_src"], "cloudflare");
    assert_eq!(made["tunnel_secret"].as_str().unwrap(), creds.secret);
    assert_eq!(
        asked[4].3,
        json!({"config": {"ingress": [{"hostname": "mcp.example.com", "service": "http://127.0.0.1:8769"},
                                      {"service": "http_status:404"}]}})
    );
    assert_eq!(asked[5].1, "name=mcp.example.com");
    assert_eq!(
        asked[6].3,
        json!({"ttl": 1, "proxied": true, "name": "mcp.example.com", "type": "CNAME",
               "content": "11111111-2222-3333-4444-555555555555.cfargotunnel.com"})
    );
    // a token Cloudflare doesn't take: its own words
    let wrong = CloudflareClient::new("nope", Some(base)).unwrap();
    let e = named::provision(
        &wrong,
        &settings,
        &Secrets {
            cloudflare_api_token: "nope".into(),
            ..Secrets::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e, "Cloudflare: Authentication error (code 10000)");
}

// cloudflared, as a stand-in: examples/fake_cloudflared.rs, linked as `<folder>/cloudflared` (it keeps its
// record there and reads its ingress, refusals and early ends from there).

#[cfg(unix)]
fn fake_cloudflared(dir: &std::path::Path) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    // beside the test's own folder, or further up where cargo keeps each crate's files apart
    let fake = exe
        .ancestors()
        .map(|a| a.join("examples").join("fake_cloudflared"))
        .find(|p| p.exists())
        .expect("fake_cloudflared isn't built (cargo test builds the examples)");
    std::fs::create_dir_all(dir).unwrap();
    let link = dir.join("cloudflared");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&fake, &link).unwrap();
    link
}

/// One run of the stand-in, as its record says.
#[derive(Debug, Clone)]
struct FakeRun {
    pid: u32,
    edge: u16,
    tunnel: String,
    args: String,
}

fn runs(dir: &std::path::Path) -> Vec<FakeRun> {
    let text = std::fs::read_to_string(dir.join("record")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (fields, args) = l.split_once(" args=")?;
            let get = |k: &str| {
                fields
                    .split(' ')
                    .find_map(|f| f.strip_prefix(k)?.strip_prefix('='))
                    .map(str::to_string)
            };
            Some(FakeRun {
                pid: get("pid")?.parse().ok()?,
                edge: get("edge")?.parse().ok()?,
                tunnel: get("tunnel")?,
                args: args.to_string(),
            })
        })
        .collect()
}

async fn wait_runs(dir: &std::path::Path, n: usize) -> Vec<FakeRun> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let r = runs(dir);
        if r.len() >= n {
            return r;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stand-in ran {} times, not {n}",
            r.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The process is still there.
fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

async fn gone(pid: u32, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: process {pid} is still running"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A GET through the stand-in's edge, with this Host: its status (0: no answer).
async fn get_via(edge: u16, host: &str, path: &str) -> u16 {
    let client = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let sent = client
        .get(format!("http://127.0.0.1:{edge}{path}"))
        .header("Host", host)
        .send()
        .await;
    sent.map_or(0, |r| r.status().as_u16())
}

/// The service with the stand-in as cloudflared (and Cloudflare's API at `cloudflare_api`).
#[cfg(unix)]
fn with_fake_cloudflared(
    home: &std::path::Path,
    store: Arc<MemorySecrets>,
    cf_dir: &std::path::Path,
    cloudflare_api: Option<String>,
    watch: Option<u32>,
) -> Arc<Mcp> {
    let program = fake_cloudflared(cf_dir);
    Mcp::new(Setup {
        home: home.to_path_buf(),
        secrets: store,
        api_base: "http://127.0.0.1:18939".into(),
        recordings: None,
        actions: None,
        version: "1".into(),
        log: Arc::new(|_: &str| {}),
        find: Arc::new(move |name: &str| (name == "cloudflared").then(|| program.clone())),
        cloudflare_api,
        quick_service: None,
        cloudflare: None,
        connector: None,
        quick: None,
        watch,
        oauth_fetch: None,
        github: None,
    })
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn cloudflared_runs_the_quick_tunnel_and_only_the_mcp_endpoint_is_behind_it() {
    let home = temp_home("quick-cloudflared");
    let cf_dir = home.join("cf");
    let mcp = with_fake_cloudflared(
        &home,
        Arc::new(MemorySecrets::default()),
        &cf_dir,
        None,
        None,
    );
    mcp.start().await;
    let quick = json!({"settings": {"enabled": true, "port": 18930, "tunnel": "quick", "connector": "cloudflared"}});
    let v = mcp.put_settings(&quick).await.unwrap();
    assert_eq!(v["server"]["state"], "running", "{v}");
    assert!(
        v["cloudflared"]
            .as_str()
            .unwrap()
            .ends_with("cf/cloudflared"),
        "{v}"
    );
    assert_eq!(
        v["quick"]["state"], "off",
        "saving the mode doesn't start it"
    );
    assert!(runs(&cf_dir).is_empty());
    let v = mcp.quick_start().await.unwrap();
    assert_eq!(v["quick"]["state"], "starting");
    let v = wait_for(&mcp, "the quick tunnel runs", |v| {
        v["quick"]["state"] == "running"
    })
    .await;
    let run = wait_runs(&cf_dir, 1).await.remove(0);
    // the command: a quick tunnel to the MCP server's port (not the API's), and no token
    assert_eq!(
        run.args,
        "tunnel --no-autoupdate --url http://127.0.0.1:18930"
    );
    assert_eq!(run.tunnel, "-");
    // what pytts made of its log: the address, the connections
    let host = format!("fake-{}.trycloudflare.com", run.pid);
    assert_eq!(v["quick"]["url"], format!("https://{host}"));
    assert_eq!(v["quick"]["endpoint"], format!("https://{host}/mcp"));
    assert_eq!(v["quick"]["locations"], json!(["fake00", "fake01"]));
    // through the tunnel: the MCP endpoint with the token, and nothing else
    let token = mcp.token().unwrap()["token"].as_str().unwrap().to_string();
    let init: Value = serde_json::from_str(INIT).unwrap();
    let (status, _, answer) = rpc(run.edge, Some(&token), Some(&host), "/mcp", &init).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["result"]["serverInfo"]["name"], "fusion");
    let (status, _, answer) = rpc(
        run.edge,
        Some(&token),
        Some(&host),
        "/mcp",
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        answer["result"]["tools"].as_array().unwrap().len(),
        tools::API_TOOLS.len()
    );
    assert_eq!(rpc(run.edge, None, Some(&host), "/mcp", &init).await.0, 401);
    assert_eq!(
        rpc(run.edge, Some("wrong"), Some(&host), "/mcp", &init)
            .await
            .0,
        401
    );
    for path in [
        "/",
        "/api/settings",
        "/api/mcp/token",
        "/api/files/1",
        "/index.html",
        "/mcp/x",
        "/api/login",
    ] {
        assert_eq!(get_via(run.edge, &host, path).await, 404, "{path}");
    }
    assert_eq!(
        rpc(
            run.edge,
            Some(&token),
            Some(&host),
            "/api/mcp/settings",
            &init
        )
        .await
        .0,
        404
    );
    // stopped by hand: cloudflared is gone, and its hostname no longer answers
    let v = mcp.quick_stop().await.unwrap();
    assert_eq!(v["quick"]["state"], "off");
    assert_eq!(v["quick"]["url"], "");
    gone(run.pid, "after quick/stop").await;
    assert_eq!(
        get_via(run.edge, &host, "/mcp").await,
        0,
        "nothing listens where its edge was"
    );
    assert_eq!(
        rpc(18930, Some(&token), Some(&host), "/mcp", &init).await.0,
        404
    );

    // cloudflared that ends by itself: said, and not started again (a quick tunnel is started by hand)
    std::fs::write(cf_dir.join("exit_ms"), "300").unwrap();
    mcp.quick_start().await.unwrap();
    let v = wait_for(&mcp, "its end is said", |v| v["quick"]["state"] == "error").await;
    assert!(
        v["quick"]["error"]
            .as_str()
            .unwrap()
            .contains("cloudflared stopped"),
        "{v}"
    );
    let ended = wait_runs(&cf_dir, 2).await.remove(1);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(runs(&cf_dir).len(), 2, "not started again by itself");
    assert_eq!(
        rpc(
            18930,
            Some(&token),
            Some(&format!("fake-{}.trycloudflare.com", ended.pid)),
            "/mcp",
            &init
        )
        .await
        .0,
        404
    );
    std::fs::remove_file(cf_dir.join("exit_ms")).unwrap();

    // started again by hand (a new address), then the app stops: cloudflared goes with it
    mcp.quick_start().await.unwrap();
    wait_for(&mcp, "the quick tunnel runs again", |v| {
        v["quick"]["state"] == "running"
    })
    .await;
    let again = wait_runs(&cf_dir, 3).await.remove(2);
    assert!(alive(again.pid));
    assert_eq!(
        rpc(
            again.edge,
            Some(&token),
            Some(&format!("fake-{}.trycloudflare.com", again.pid)),
            "/mcp",
            &init
        )
        .await
        .0,
        200
    );
    mcp.stop().await;
    gone(again.pid, "after the app stopped").await;
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn cloudflared_keeps_the_named_tunnel_set_up_through_cloudflares_api() {
    let home = temp_home("named-cloudflared");
    let cf_dir = home.join("cf");
    let api = Arc::new(FakeV4 {
        ingress_file: Some(cf_dir.join("ingress")),
        ..FakeV4::default()
    });
    serve(
        18931,
        Router::new().fallback(fake_v4).with_state(api.clone()),
    )
    .await;
    let store = Arc::new(MemorySecrets::default());
    let mcp = with_fake_cloudflared(
        &home,
        store.clone(),
        &cf_dir,
        Some("http://127.0.0.1:18931/client/v4".into()),
        None,
    );
    mcp.start().await;
    let settings = json!({"enabled": true, "port": 18932, "tunnel": "named", "connector": "cloudflared",
                          "named": {"account_id": "0123456789abcdef0123456789abcdef", "zone": "example.com",
                                    "hostname": "mcp.example.com"}});
    mcp.put_settings(&json!({"settings": settings, "cloudflare_api_token": "cf-token"}))
        .await
        .unwrap();
    let both_up = |v: &Value| {
        v["named"]["state"] == "connected"
            && v["named"]["locations"]
                .as_array()
                .is_some_and(|l| l.len() == 2)
    };
    let v = wait_for(&mcp, "connected", both_up).await;
    let tid = "11111111-2222-3333-4444-555555555555";
    assert_eq!(v["named"]["tunnel_id"], tid);
    assert_eq!(v["named"]["endpoint"], "https://mcp.example.com/mcp");
    // set up through the API: the ingress sends the hostname, and only it, to the MCP server
    assert_eq!(
        std::fs::read_to_string(cf_dir.join("ingress")).unwrap(),
        "mcp.example.com http://127.0.0.1:18932\n* http_status:404\n"
    );
    // the command: the named tunnel, its token (for this tunnel) in TUNNEL_TOKEN, never on the command line
    let run = wait_runs(&cf_dir, 1).await.remove(0);
    assert_eq!(run.args, "tunnel --no-autoupdate run");
    assert_eq!(run.tunnel, tid);
    let saved = named::parse_token(&store.get(TUNNEL_TOKEN).unwrap()).unwrap();
    assert_eq!(saved.tunnel_id, tid);
    assert!(!run.args.contains(&saved.secret));
    // through the tunnel: the MCP endpoint at its hostname, with the token; nothing else
    let token = mcp.token().unwrap()["token"].as_str().unwrap().to_string();
    let init: Value = serde_json::from_str(INIT).unwrap();
    let (status, _, answer) = rpc(
        run.edge,
        Some(&token),
        Some("mcp.example.com"),
        "/mcp",
        &init,
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        rpc(run.edge, None, Some("mcp.example.com"), "/mcp", &init)
            .await
            .0,
        401
    );
    for path in [
        "/",
        "/api/settings",
        "/api/mcp/token",
        "/api/files/1",
        "/iiif/1/info.json",
    ] {
        assert_eq!(
            get_via(run.edge, "mcp.example.com", path).await,
            404,
            "{path}"
        );
    }
    assert_eq!(
        get_via(run.edge, "other.example.com", "/mcp").await,
        404,
        "another hostname: the ingress's 404"
    );
    assert_eq!(
        rpc(
            run.edge,
            Some(&token),
            Some("other.example.com"),
            "/mcp",
            &init
        )
        .await
        .0,
        404
    );

    // kept running: cloudflared that dies is started again (here twice: killed, then ending by itself)
    std::fs::write(cf_dir.join("exit_ms"), "300").unwrap();
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &run.pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait_runs(&cf_dir, 2).await;
    std::fs::remove_file(cf_dir.join("exit_ms")).unwrap();
    let third = wait_runs(&cf_dir, 3).await.remove(2);
    wait_for(&mcp, "connected again", both_up).await;
    assert_eq!(
        rpc(
            third.edge,
            Some(&token),
            Some("mcp.example.com"),
            "/mcp",
            &init
        )
        .await
        .0,
        200
    );

    // refused by the edge (the tunnel deleted, its secret changed): set up again through the API, then connected
    let puts = || {
        lock(&api.asked)
            .iter()
            .filter(|a| a.0.starts_with("PUT"))
            .count()
    };
    let before = puts();
    std::fs::write(cf_dir.join("refuse"), "4").unwrap();
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &third.pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let fifth = wait_runs(&cf_dir, 5).await.remove(4);
    let v = wait_for(&mcp, "connected after being set up again", both_up).await;
    assert!(
        puts() > before,
        "set up again: {:?}",
        lock(&api.asked)
            .iter()
            .map(|a| a.0.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(v["named"]["reason"], "");
    assert_eq!(
        rpc(
            fifth.edge,
            Some(&token),
            Some("mcp.example.com"),
            "/mcp",
            &init
        )
        .await
        .0,
        200
    );

    // off: cloudflared is stopped and the hostname is no longer answered
    let mut off = settings.clone();
    off["tunnel"] = json!("off");
    let v = mcp.put_settings(&json!({"settings": off})).await.unwrap();
    assert_eq!(v["named"]["state"], "off");
    gone(fifth.pid, "after the tunnel was turned off").await;
    assert_eq!(
        rpc(18932, Some(&token), Some("mcp.example.com"), "/mcp", &init)
            .await
            .0,
        404
    );
    mcp.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn cloudflared_ends_when_the_app_ends_however_it_ends() {
    let home = temp_home("watchdog");
    let cf_dir = home.join("cf");
    // the app, as far as the watchdog knows: a process this test kills
    let mut app = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    let mcp = with_fake_cloudflared(
        &home,
        Arc::new(MemorySecrets::default()),
        &cf_dir,
        None,
        Some(app.id()),
    );
    mcp.start().await;
    let quick = json!({"settings": {"enabled": true, "port": 18933, "tunnel": "quick", "connector": "cloudflared"}});
    mcp.put_settings(&quick).await.unwrap();
    mcp.quick_start().await.unwrap();
    wait_for(&mcp, "the quick tunnel runs", |v| {
        v["quick"]["state"] == "running"
    })
    .await;
    let run = wait_runs(&cf_dir, 1).await.remove(0);
    assert!(alive(run.pid));
    // killed: no chance to stop anything; cloudflared ends all the same, within a couple of seconds
    app.kill().unwrap();
    app.wait().unwrap();
    gone(run.pid, "after the app was killed").await;
    let v = wait_for(&mcp, "its end is said", |v| v["quick"]["state"] == "error").await;
    assert!(
        v["quick"]["error"]
            .as_str()
            .unwrap()
            .contains("cloudflared stopped"),
        "{v}"
    );
    mcp.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}

#[tokio::test]
async fn without_cloudflared_its_choice_says_so() {
    let home = temp_home("no-cloudflared");
    let mcp = Mcp::new(Setup {
        home: home.clone(),
        secrets: Arc::new(MemorySecrets::default()),
        api_base: "http://127.0.0.1:18939".into(),
        recordings: None,
        actions: None,
        version: "1".into(),
        log: Arc::new(|_: &str| {}),
        find: Arc::new(|_| None),
        cloudflare_api: None,
        quick_service: None,
        cloudflare: None,
        connector: None,
        quick: None,
        watch: None,
        oauth_fetch: None,
        github: None,
    })
    .unwrap();
    mcp.start().await;
    let v = mcp.put_settings(&json!({"settings": {"enabled": true, "port": 18934, "tunnel": "quick", "connector": "cloudflared"}}))
        .await
        .unwrap();
    assert_eq!(v["cloudflared"], "");
    assert!(
        mcp.quick_start()
            .await
            .unwrap_err()
            .contains("cloudflared isn't installed")
    );
    let named = json!({"enabled": true, "port": 18934, "tunnel": "named", "connector": "cloudflared",
                       "named": {"account_id": "0123456789abcdef0123456789abcdef", "zone": "example.com",
                                 "hostname": "mcp.example.com"}});
    let v = mcp.put_settings(&json!({"settings": named})).await.unwrap();
    assert_eq!(v["named"]["state"], "error");
    assert!(
        v["named"]["reason"]
            .as_str()
            .unwrap()
            .contains("cloudflared isn't installed"),
        "{v}"
    );
    mcp.stop().await;
    std::fs::remove_dir_all(home).unwrap();
}

/// Links someone shares (ADR-194): a way in with AI apps and the app itself both off, for the links and nothing else.
#[cfg(unix)]
#[tokio::test]
async fn a_way_in_for_links_opens_nothing_else() {
    use axum::response::IntoResponse;
    let home = temp_home("links-cloudflared");
    let cf_dir = home.join("cf");
    let mcp = with_fake_cloudflared(
        &home,
        Arc::new(MemorySecrets::default()),
        &cf_dir,
        None,
        None,
    );
    mcp.start().await;
    let off = json!({"settings": {"enabled": false, "port": 18936, "tunnel": "off", "connector": "cloudflared"}});
    mcp.put_settings(&off).await.unwrap();
    // as Fusion starts with links there already: no quick tunnel by itself
    let v = mcp.open_for_links(false).await.unwrap();
    assert_eq!(v["server"]["state"], "running", "{v}");
    assert!(runs(&cf_dir).is_empty());
    let v = mcp.open_for_links(true).await.unwrap();
    assert_eq!(v["settings"]["tunnel"], "quick", "{v}");
    assert_eq!(v["settings"]["enabled"], false, "AI apps stay off");
    let v = wait_for(&mcp, "the way in", |v| v["quick"]["state"] == "running").await;
    let host = v["quick"]["url"]
        .as_str()
        .unwrap()
        .trim_start_matches("https://")
        .to_string();
    let run = wait_runs(&cf_dir, 1).await.remove(0);
    let link = "0123456789abcdef".repeat(4);
    let (page, file) = (format!("/s/{link}"), format!("/s/{link}/file"));
    assert_eq!(get_via(run.edge, &host, &page).await, 404, "no handler yet");
    server::set_shared_handler(Some(Arc::new(|req| {
        Box::pin(async move {
            assert_eq!(req.headers()["x-fusion-via"], "tunnel");
            "shared".into_response()
        })
    })));
    assert_eq!(get_via(run.edge, &host, &page).await, 200);
    assert_eq!(get_via(run.edge, &host, &file).await, 200);
    let piece = format!("{page}/stream/480-1.ts");
    assert_eq!(get_via(run.edge, &host, &piece).await, 200);
    assert_eq!(get_via(run.edge, "other.example.com", &page).await, 404);
    for p in [
        "/",
        "/mcp",
        "/api/files/shared",
        "/s/",
        "/s/abc",
        "/files",
        &format!("{page}/other"),
        &format!("{file}/x"),
        &format!("{piece}/x"),
        &format!("{page}/stream/"),
        &format!("/x{page}"),
    ] {
        assert_eq!(get_via(run.edge, &host, p).await, 404, "{p}");
    }
    server::set_shared_handler(None);
    mcp.stop().await;
    let _ = std::fs::remove_dir_all(&home);
}
