//! Labelling in Label Studio: pairs pushed as tasks, answers pulled back, against a stand-in that answers the routes
//! Fusion uses as Label Studio 1.23 does (checked against the real one, which this also runs against when
//! `FUSION_TEST_LABEL_STUDIO_URL` and `FUSION_TEST_LABEL_STUDIO_TOKEN` name one).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::flow::index;
use super::{call, fixture};
use crate::labelstudio::{self, Client};
use crate::store::Label;

const TOKEN: &str = "test-token-0123456789";
const PASSWORD: &str = "pa55w0rd";

#[derive(Default)]
struct Ls {
    projects: Vec<Value>,
    /// (id, project, data, annotations)
    tasks: Vec<(i64, i64, Value, Vec<Value>)>,
}

/// A stand-in Label Studio on 127.0.0.1: its address and its state.
fn stand_in() -> (String, Arc<Mutex<Ls>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let state = Arc::new(Mutex::new(Ls::default()));
    let st = state.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (method, target) = (
                parts.next().unwrap_or("").to_string(),
                parts.next().unwrap_or("").to_string(),
            );
            let (mut len, mut auth, mut cookie) = (0usize, String::new(), String::new());
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                    break;
                }
                let (k, v) = h.split_once(':').unwrap_or((&h, ""));
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap_or(0),
                    "authorization" => auth = v.trim().to_string(),
                    "cookie" => cookie = v.trim().to_string(),
                    _ => {}
                }
            }
            let mut body = vec![0u8; len];
            let _ = r.read_exact(&mut body);
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let q = |k: &str| {
                query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
                    .unwrap_or("")
                    .to_string()
            };
            if path == "/user/login/" {
                // Django's login form: a CSRF cookie from the page, then the form posted with it
                let form = String::from_utf8_lossy(&body).to_string();
                let good = cookie == "csrftoken=c5rf"
                    && form.contains("csrfmiddlewaretoken=c5rf")
                    && form.contains("email=owner%40fusion.local")
                    && form.contains(&format!("password={PASSWORD}"));
                let head = match (method.as_str(), good) {
                    ("GET", _) => "200 OK\r\nSet-Cookie: csrftoken=c5rf; Path=/; SameSite=Lax",
                    ("POST", true) => {
                        "302 Found\r\nLocation: /projects/\r\nSet-Cookie: sessionid=s3ss10n; HttpOnly; Path=/; SameSite=Lax"
                    }
                    _ => "200 OK",
                };
                let _ = write!(
                    c,
                    "HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            let mut s = st.lock().unwrap();
            let (status, out) = if path == "/health" {
                (200, json!({"status": "UP"}))
            } else if auth != format!("Token {TOKEN}") {
                (401, json!({"detail": "Invalid token."}))
            } else if method == "GET" && path == "/api/projects" {
                (
                    200,
                    json!({"count": s.projects.len(), "results": s.projects}),
                )
            } else if method == "POST" && path == "/api/projects" {
                let mut p: Value = serde_json::from_slice(&body).unwrap();
                let id = s.projects.len() as i64 + 1;
                p["id"] = json!(id);
                s.projects.push(p.clone());
                (201, p)
            } else if method == "POST" && path.ends_with("/import") {
                let project: i64 = path.split('/').nth(3).unwrap().parse().unwrap();
                let tasks: Vec<Value> = serde_json::from_slice(&body).unwrap();
                for t in &tasks {
                    let id = s.tasks.len() as i64 + 1;
                    s.tasks.push((id, project, t["data"].clone(), Vec::new()));
                }
                (201, json!({"task_count": tasks.len()}))
            } else if method == "GET" && path == "/api/tasks" {
                let project: i64 = q("project").parse().unwrap_or(0);
                let page: usize = q("page").parse().unwrap_or(1);
                let size: usize = q("page_size").parse().unwrap_or(100);
                let mine: Vec<Value> = s
                    .tasks
                    .iter()
                    .filter(|t| t.1 == project)
                    .map(|t| json!({"id": t.0, "data": t.2}))
                    .collect();
                let from = (page - 1) * size;
                if from >= mine.len() && page > 1 {
                    (404, json!({"detail": "Invalid page."}))
                } else {
                    let to = (from + size).min(mine.len());
                    (200, json!({"total": mine.len(), "tasks": mine[from..to]}))
                }
            } else if method == "GET" && path.ends_with("/export") {
                let project: i64 = path.split('/').nth(3).unwrap().parse().unwrap();
                let out: Vec<Value> = s
                    .tasks
                    .iter()
                    .filter(|t| t.1 == project)
                    .map(|t| json!({"id": t.0, "data": t.2, "annotations": t.3}))
                    .collect();
                (200, Value::Array(out))
            } else {
                (404, json!({"detail": "Not found."}))
            };
            drop(s);
            let text = out.to_string();
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, state)
}

fn annotate(st: &Arc<Mutex<Ls>>, task: i64, what: Option<&str>) {
    let mut s = st.lock().unwrap();
    let t = s.tasks.iter_mut().find(|t| t.0 == task).unwrap();
    t.3.push(match what {
        Some(c) => json!({"was_cancelled": false, "updated_at": "2026-12-04T05:00:00Z",
                          "result": [{"from_name": "similar", "to_name": "a", "type": "choices", "value": {"choices": [c]}}]}),
        None => json!({"was_cancelled": true, "updated_at": "2026-12-04T05:00:00Z", "result": []}),
    });
}

#[test]
fn pairs_go_to_label_studio_and_the_answers_come_back() {
    let (url, ls) = stand_in();
    let h = fixture("ls").unwrap();
    index(&h);
    let st = h.api.store().unwrap();

    // not set up: says what to do
    let (s, v) = call(&h.api, "POST /api/tune/labelstudio/sync", &[], &[], "{}");
    assert_eq!(s, 400, "{v}");
    let (s, v) = call(
        &h.api,
        "PUT /api/tune/labelstudio",
        &[],
        &[],
        &json!({"url": "ftp://x", "token": "t"}).to_string(),
    );
    assert_eq!(s, 400, "{v}");
    let (s, v) = call(
        &h.api,
        "PUT /api/tune/labelstudio",
        &[],
        &[],
        &json!({"url": format!("{url}/"), "token": TOKEN}).to_string(),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["mode"], "address");
    assert_eq!(v["url"], url.as_str());
    assert_eq!(v["login"], Value::Null);
    assert_eq!(v["token_set"], true);
    // the token is kept for the owner only, and never shown back
    assert!(!v.to_string().contains(TOKEN));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(h.home().join("tune/label-studio.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // Fusion doesn't start a Label Studio at an address the owner gave
    let (s, _) = call(&h.api, "POST /api/tune/labelstudio/start", &[], &[], "");
    assert_eq!(s, 400);

    // pairs picked and pushed: one project, a task each
    let (s, v) = call(
        &h.api,
        "POST /api/tune/labelstudio/sync",
        &[],
        &[],
        r#"{"n": 6}"#,
    );
    assert_eq!(s, 200, "{v}");
    let pushed = v["synced"]["pushed"].as_u64().unwrap() as usize;
    assert!(pushed > 2, "{v}");
    assert_eq!(v["synced"]["project"], 1);
    {
        let s = ls.lock().unwrap();
        assert_eq!(s.projects.len(), 1);
        assert_eq!(s.projects[0]["label_config"], labelstudio::CONFIG);
        assert_eq!(s.tasks.len(), pushed);
    }
    let (_, waiting) = call(&h.api, "GET /api/tune/pairs", &[], &[], "");
    let waiting = waiting["pairs"].as_array().unwrap().clone();
    assert!(waiting.iter().all(|p| p["task"].is_i64()), "{waiting:?}");

    // the owner answers three in Label Studio (one skipped); a sync brings them in and pushes nothing twice
    let task_of = |n: usize| waiting[n]["task"].as_i64().unwrap();
    annotate(&ls, task_of(0), Some("Similar"));
    annotate(&ls, task_of(1), Some("Not similar"));
    annotate(&ls, task_of(2), None);
    let (s, v) = call(
        &h.api,
        "POST /api/tune/labelstudio/sync",
        &[],
        &[],
        r#"{"n": 0}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["synced"]["pulled"], 3, "{v}");
    assert_eq!(v["synced"]["pushed"], 0, "{v}");
    assert_eq!(v["answers"]["similar"], 1);
    assert_eq!(v["answers"]["not_similar"], 1);
    assert_eq!(v["answers"]["skipped"], 1);
    let got = crate::store::pair(&st, waiting[0]["id"].as_i64().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(got["via"], "labelstudio");
    assert_eq!(got["label"], Label::Similar.code());
    // again: nothing new
    let (_, v) = call(
        &h.api,
        "POST /api/tune/labelstudio/sync",
        &[],
        &[],
        r#"{"n": 0}"#,
    );
    assert_eq!(v["synced"]["pulled"], 0, "{v}");
    assert_eq!(ls.lock().unwrap().tasks.len(), pushed);

    // a wrong token is said plainly
    let err = Client::new(&url, "wrong").project().unwrap_err();
    assert_eq!(err.kind, "PermissionError");
    assert!(err.message.contains("refused the token"), "{}", err.message);
    // nobody there
    let err = Client::new("http://127.0.0.1:9", TOKEN)
        .project()
        .unwrap_err();
    assert!(err.message.contains("isn't answering"), "{}", err.message);
}

#[test]
fn an_export_reads_the_newest_answer_of_each_task() {
    let export = json!([
        {"id": 7, "data": {"pair": 3}, "annotations": [
            {"was_cancelled": false, "updated_at": "2026-12-04T01:00:00Z", "result": [{"value": {"choices": ["Similar"]}}]},
            {"was_cancelled": false, "updated_at": "2026-12-04T02:00:00Z", "result": [{"value": {"choices": ["Not similar"]}}]}]},
        {"id": 8, "data": {"pair": 4}, "annotations": []},
        {"id": 9, "data": {"a": "no pair"}, "annotations": [{"result": [{"value": {"choices": ["Similar"]}}]}]},
        {"id": 10, "data": {"pair": 5}, "annotations": [{"was_cancelled": true, "result": []}]}
    ]);
    assert_eq!(
        labelstudio::parse_export(&export),
        vec![(3, Label::NotSimilar, 7), (5, Label::Skipped, 10)]
    );
}

/// Fusion signs in to Label Studio's web pages as a browser would, to hand the session to the owner's browser; a wrong
/// password gives an error, not a session.
#[test]
fn fusion_signs_in_to_label_studio_for_the_owner() {
    let (url, _) = stand_in();
    let c = Client::new(&url, TOKEN);
    assert_eq!(
        c.sign_in("owner@fusion.local", PASSWORD).unwrap(),
        "s3ss10n"
    );
    let e = c.sign_in("owner@fusion.local", "wrong").unwrap_err();
    assert!(e.message.contains("sign in by hand"), "{}", e.message);
}

/// Against a real Label Studio, when one is named (`docker run -p 8099:8080 -e LABEL_STUDIO_USER_TOKEN=...
/// -e LABEL_STUDIO_ENABLE_LEGACY_API_TOKEN=true -e LABEL_STUDIO_USERNAME=... -e LABEL_STUDIO_PASSWORD=...
/// heartexlabs/label-studio`).
#[test]
fn a_real_label_studio_when_there_is_one() {
    let (Ok(url), Ok(token)) = (
        std::env::var("FUSION_TEST_LABEL_STUDIO_URL"),
        std::env::var("FUSION_TEST_LABEL_STUDIO_TOKEN"),
    ) else {
        return;
    };
    let h = fixture("ls-real").unwrap();
    index(&h);
    let (s, v) = call(
        &h.api,
        "PUT /api/tune/labelstudio",
        &[],
        &[],
        &json!({"url": url, "token": token}).to_string(),
    );
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(
        &h.api,
        "POST /api/tune/labelstudio/sync",
        &[],
        &[],
        r#"{"n": 4}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert!(v["synced"]["pushed"].as_u64().unwrap() > 0, "{v}");
    let (_, waiting) = call(&h.api, "GET /api/tune/pairs", &[], &[], "");
    let task = waiting["pairs"][0]["task"].as_i64().unwrap();
    // answered as the owner would, through Label Studio's own API
    let agent: ureq::Agent = ureq::Agent::config_builder().proxy(None).build().into();
    agent
        .post(&format!("{url}/api/tasks/{task}/annotations"))
        .header("Authorization", &format!("Token {token}"))
        .header("Content-Type", "application/json")
        .send(
            json!({"result": [{"from_name": "similar", "to_name": "a", "type": "choices",
                                "value": {"choices": ["Similar"]}}]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let (s, v) = call(
        &h.api,
        "POST /api/tune/labelstudio/sync",
        &[],
        &[],
        r#"{"n": 0}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert!(v["synced"]["pulled"].as_u64().unwrap() >= 1, "{v}");
}
