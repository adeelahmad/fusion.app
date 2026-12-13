//! The tests: tables out and back (pure), and refining in a copy of the fixture's catalogue against a stand-in
//! OpenRefine (a small HTTP server answering the commands Fusion uses, as 3.10.1 does), plus a Python fix in the real
//! sandbox (its runtime downloaded once into the target folder).

mod refine;
mod table;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_reads::api::Api;
use serde_json::{Value, json};

/// A folder of the test's own (under TMPDIR), gone when dropped.
pub struct Dir(pub PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!(
        "fusion-refine-{name}-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

/// A home with a copy of the fixture's catalogue and config, and an `Api` over it.
pub struct Home {
    pub dir: Dir,
    pub api: Arc<Api>,
}

impl Home {
    pub fn home(&self) -> PathBuf {
        self.dir.0.join("home")
    }
}

pub fn fixture(name: &str) -> Home {
    let dir = dir(name);
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.0.join("cache").to_string_lossy());
    Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    }
}

/// What the stand-in OpenRefine saw and holds.
#[derive(Default)]
pub struct Seen {
    pub uploaded: Vec<String>,
    pub names: Vec<String>,
    pub applied: Vec<Value>,
    pub deleted: Vec<i64>,
    pub without_token: usize,
    pub hosts: Vec<String>,
}

/// A stand-in OpenRefine on 127.0.0.1: projects from uploads, `edit` applied to a project's table when it's
/// exported (the owner's work), a fixed history.
pub struct FakeRefine {
    pub url: String,
    pub seen: Arc<Mutex<Seen>>,
}

pub fn history() -> Value {
    json!({"entries": [
        {"description": "Text transform on 1 cells in column output: grel:value.replace('Khan', 'K.')",
         "operation": {"op": "core/text-transform", "engineConfig": {"facets": [], "mode": "row-based"},
                       "columnName": "output", "expression": "grel:value.replace('Khan', 'K.')",
                       "onError": "keep-original", "repeat": false, "repeatCount": 10,
                       "description": "Text transform on cells in column output"}},
        {"description": "Remove 1 rows",
         "operation": {"op": "core/row-removal", "engineConfig": {"facets": [], "mode": "row-based"},
                       "description": "Remove rows"}},
        {"description": "Edit single cell (not replayable)"}
    ]})
}

impl FakeRefine {
    pub fn start(edit: fn(&str) -> String) -> FakeRefine {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Seen::default()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            let tables: Mutex<Vec<String>> = Mutex::new(Vec::new());
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() || line.is_empty() {
                    continue;
                }
                let target = line.split(' ').nth(1).unwrap_or("").to_string();
                let mut len = 0usize;
                let mut ctype = String::new();
                let mut host = String::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end().to_string();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap_or((&h, ""));
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => len = v.trim().parse().unwrap_or(0),
                        "content-type" => ctype = v.trim().to_string(),
                        "host" => host = v.trim().to_string(),
                        _ => {}
                    }
                }
                let mut body = vec![0u8; len];
                r.read_exact(&mut body).unwrap();
                let body = String::from_utf8_lossy(&body).into_owned();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let q: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes())
                    .into_owned()
                    .collect();
                let form: Vec<(String, String)> =
                    if ctype.starts_with("application/x-www-form-urlencoded") {
                        form_urlencoded::parse(body.as_bytes())
                            .into_owned()
                            .collect()
                    } else {
                        Vec::new()
                    };
                let get = |k: &str| {
                    q.iter()
                        .chain(form.iter())
                        .find(|(n, _)| n == k)
                        .map(|(_, v)| v.clone())
                };
                s2.lock().unwrap().hosts.push(host);
                let post = line.starts_with("POST");
                if post && get("csrf_token").as_deref() != Some("t0k") {
                    s2.lock().unwrap().without_token += 1;
                    reply(
                        &mut c,
                        "403 Forbidden",
                        "",
                        r#"{"code":"error","message":"Missing or invalid csrf_token parameter"}"#,
                    );
                    continue;
                }
                match path {
                    "/command/core/get-version" => reply(
                        &mut c,
                        "200 OK",
                        "",
                        r#"{"version":"3.10.1","full_version":"3.10.1 [TRUNK]"}"#,
                    ),
                    "/command/core/get-csrf-token" => {
                        reply(&mut c, "200 OK", "", r#"{"token":"t0k"}"#)
                    }
                    "/command/core/create-project-from-upload" => {
                        let boundary = ctype.split("boundary=").nth(1).unwrap_or("").to_string();
                        let mut file = String::new();
                        for part in body.split(&format!("--{boundary}")) {
                            let Some((head, value)) = part.split_once("\r\n\r\n") else {
                                continue;
                            };
                            let value = value.strip_suffix("\r\n").unwrap_or(value).to_string();
                            if head.contains("name=\"project-file\"") {
                                file = value;
                            } else if head.contains("name=\"project-name\"") {
                                s2.lock().unwrap().names.push(value);
                            }
                        }
                        s2.lock().unwrap().uploaded.push(file.clone());
                        let mut t = tables.lock().unwrap();
                        t.push(file);
                        let id = 1700 + t.len();
                        let loc = format!("Location: /project?project={id}\r\n");
                        reply(&mut c, "302 Found", &loc, "<html></html>");
                    }
                    "/command/core/get-operations" => {
                        reply(&mut c, "200 OK", "", &history().to_string())
                    }
                    "/command/core/apply-operations" => {
                        let ops: Value =
                            serde_json::from_str(&get("operations").unwrap_or_default())
                                .unwrap_or(Value::Null);
                        s2.lock().unwrap().applied.push(ops);
                        reply(&mut c, "200 OK", "", r#"{"code":"ok"}"#);
                    }
                    "/command/core/export-rows" => {
                        let id: usize = get("project").and_then(|p| p.parse().ok()).unwrap_or(0);
                        let t = tables.lock().unwrap();
                        let table = t.get(id.saturating_sub(1701)).cloned().unwrap_or_default();
                        reply(&mut c, "200 OK", "", &edit(&table));
                    }
                    "/command/core/delete-project" => {
                        let id: i64 = get("project").and_then(|p| p.parse().ok()).unwrap_or(0);
                        s2.lock().unwrap().deleted.push(id);
                        reply(&mut c, "200 OK", "", r#"{"code":"ok"}"#);
                    }
                    _ => reply(&mut c, "404 Not Found", "", "{}"),
                }
            }
        });
        FakeRefine { url, seen }
    }
}

fn reply(c: &mut std::net::TcpStream, status: &str, extra: &str, body: &str) {
    let _ = write!(
        c,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = c.flush();
}
