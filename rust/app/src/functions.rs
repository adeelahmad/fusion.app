//! Workflows › Functions (`/api/functions…`) and `fusion functions ls|add|show|invoke|stop|rm` (ADR-106, ADR-114):
//! AWS Lambda handlers kept in `<home>/functions/<name>/` and run unchanged in sandboxes (fusion-functions).
//!
//! - `GET /api/functions`: `{available, runtimes, functions: [{name, ...function.json, warm, sandboxes, idle_for_s, error?}]}`.
//! - `GET /api/functions/{name}`: the function, its code files (names and sizes; text files up to 64 KB with their
//!   text) and its last log lines.
//! - `PUT /api/functions/{name}`: saves `function.json` from the body (`{runtime, handler, …}`); `files` (`{"app.py":
//!   "text"}`) writes those code files too.
//! - `PUT /api/functions/{name}/code`: the body is a deployment package (.zip) that replaces the code.
//! - `POST /api/functions/{name}/invoke`: the body is the event; `{ok, result, logs, duration_ms, cold}` or
//!   `{ok: false, error: {errorType, errorMessage, stackTrace}, logs}`.
//! - `POST /api/functions/{name}/stop`: stops its warm sandbox. `DELETE /api/functions/{name}`: removes it.
//! - `POST /2015-03-31/functions/{name}/invocations`: the invoke address (ADR-128), Lambda's own Invoke API for
//!   programs elsewhere, on private and mesh routes only, with invoke keys (fusion-functions' `outside`).
//! - `GET|POST /api/function-keys`, `DELETE /api/function-keys/{id}`: the invoke keys (a new key's secret is shown
//!   once, in the POST's answer).
//! - `GET /api/function-layers`, `PUT|DELETE /api/function-layers/{name}`, `PUT /api/function-layers/{name}/content`
//!   (a .zip): layers (ADR-128).

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use fusion_functions::{FnError, Function, Net, layers, outside, runtimes, store};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

pub const ROUTES: [&str; 15] = [
    "POST /2015-03-31/functions/{name}/invocations",
    "GET /api/function-keys",
    "POST /api/function-keys",
    "DELETE /api/function-keys/{id}",
    "GET /api/function-layers",
    "PUT /api/function-layers/{name}",
    "DELETE /api/function-layers/{name}",
    "PUT /api/function-layers/{name}/content",
    "GET /api/functions",
    "GET /api/functions/{name}",
    "PUT /api/functions/{name}",
    "DELETE /api/functions/{name}",
    "PUT /api/functions/{name}/code",
    "POST /api/functions/{name}/invoke",
    "POST /api/functions/{name}/stop",
];

/// The header the router puts the invoke address's path in, as it was sent (for its signature).
pub const RAW_PATH_HEADER: &str = "x-fusion-raw-path";

/// The most of a code file shown with its text.
const MAX_SHOWN: u64 = 64 * 1024;

struct Failure {
    status: u16,
    message: String,
}

impl Failure {
    fn new(status: u16, message: impl Into<String>) -> Failure {
        Failure {
            status,
            message: message.into(),
        }
    }
}

type Done<T> = Result<T, Failure>;

fn reply(v: Value) -> Reply {
    Reply::Json {
        status: 200,
        body: fusion_resources::model::py_of_json(&v),
    }
}

fn runtimes_json() -> Value {
    Value::Array(
        runtimes::RUNTIMES
            .iter()
            .map(|r| {
                json!({"id": r.id, "language": r.language, "image": r.image, "digest": r.digest,
                       "handler_hint": r.handler_hint, "custom": r.custom()})
            })
            .collect(),
    )
}

fn function_json(name: &str, f: &Result<Function, String>, warm: &[(String, u64)]) -> Value {
    let mut v = match f {
        Ok(f) => serde_json::to_value(f).unwrap_or_else(|_| json!({})),
        Err(e) => json!({"error": e}),
    };
    v["name"] = json!(name);
    // its sandboxes: how many are warm, and how long since the last one was used
    let idle: Vec<u64> = warm
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, s)| *s)
        .collect();
    v["warm"] = json!(!idle.is_empty());
    v["sandboxes"] = json!(idle.len());
    v["idle_for_s"] = json!(idle.iter().min());
    v
}

/// Every function, for the page and `fusion functions ls`.
pub fn list(home: &Path) -> Value {
    let warm = fusion_functions::warm_blocking(home);
    let functions: Vec<Value> = store::list(home)
        .iter()
        .map(|(n, f)| function_json(n, f, &warm))
        .collect();
    json!({
        "available": fusion_sandbox::any(),
        "runtimes": runtimes_json(),
        "functions": functions,
    })
}

fn files(dir: &Path, rel: &Path, out: &mut Vec<Value>) {
    let Ok(rd) = std::fs::read_dir(dir.join(rel)) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        if out.len() >= 500 {
            return;
        }
        let r = rel.join(e.file_name());
        match e.metadata() {
            Ok(m) if m.is_dir() => files(dir, &r, out),
            Ok(m) => {
                let text = (m.len() <= MAX_SHOWN)
                    .then(|| std::fs::read(e.path()).ok())
                    .flatten()
                    .and_then(|b| String::from_utf8(b).ok());
                out.push(json!({"path": r.to_string_lossy(), "size": m.len(), "text": text}));
            }
            Err(_) => {}
        }
    }
}

/// One function with its code and last log lines.
fn show(home: &Path, name: &str) -> Done<Value> {
    let f = store::get(home, name).map_err(|e| Failure::new(404, e))?;
    let warm = fusion_functions::warm_blocking(home);
    let mut v = function_json(name, &Ok(f), &warm);
    let mut code = Vec::new();
    files(&store::code_dir(home, name), Path::new(""), &mut code);
    v["files"] = Value::Array(code);
    v["log"] = json!(fusion_functions::pool::printed(home, name, 200));
    Ok(v)
}

/// A code file's path inside the function's folder, refusing one that climbs out.
fn inside(code: &Path, rel: &str) -> Done<PathBuf> {
    let p = Path::new(rel);
    let ok = !rel.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(code.join(p))
    } else {
        Err(Failure::new(
            400,
            format!("\"{rel}\" isn't a file name inside the function's code"),
        ))
    }
}

/// Saves the function from the page's body: its settings, and the code files it sends.
fn save(home: &Path, name: &str, body: &Map<String, Value>) -> Done<Value> {
    let mut settings = body.clone();
    let sent_files = settings.remove("files");
    settings.remove("name");
    for k in ["warm", "sandboxes", "idle_for_s", "log", "error"] {
        settings.remove(k);
    }
    let f: Function = serde_json::from_value(Value::Object(settings))
        .map_err(|e| Failure::new(400, format!("the function's settings: {e}")))?;
    store::save(home, name, &f).map_err(|e| Failure::new(400, e))?;
    if let Some(Value::Object(fs)) = sent_files {
        let code = store::code_dir(home, name);
        for (rel, text) in fs {
            let path = inside(&code, &rel)?;
            match text {
                Value::Null => {
                    let _ = std::fs::remove_file(&path);
                }
                Value::String(t) => {
                    if let Some(p) = path.parent() {
                        std::fs::create_dir_all(p)
                            .map_err(|e| Failure::new(500, format!("{}: {e}", p.display())))?;
                    }
                    std::fs::write(&path, t)
                        .map_err(|e| Failure::new(500, format!("{rel}: {e}")))?;
                    // a custom runtime's bootstrap must be a program
                    #[cfg(unix)]
                    if rel == "bootstrap" {
                        use std::os::unix::fs::PermissionsExt as _;
                        let _ =
                            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
                    }
                }
                _ => {
                    return Err(Failure::new(
                        400,
                        format!("files.{rel}: the file's text, or null to remove it"),
                    ));
                }
            }
        }
    }
    show(home, name)
}

/// What an invocation answers, for the page and the command line.
pub fn invoked(r: Result<fusion_functions::Invoked, FnError>) -> Value {
    match r {
        Ok(d) => json!({"ok": true, "result": d.result, "logs": d.logs,
                        "duration_ms": d.duration_ms, "cold": d.cold}),
        Err(e) => json!({"ok": false, "error": e.to_lambda(), "logs": e.logs}),
    }
}

fn name_of(req: &Request) -> Done<String> {
    let n = req.params.get("name").cloned().unwrap_or_default();
    store::check_name(&n).map_err(|e| Failure::new(400, e))?;
    Ok(n)
}

fn body_object(req: &Request) -> Done<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(Failure::new(400, "the body must be a JSON object")),
        Err(e) => Err(Failure::new(400, format!("the body isn't JSON: {e}"))),
    }
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The invoke keys (no secrets) and where the invoke address is.
pub fn keys_json(home: &Path, api_port: u16) -> Value {
    let mesh = fusion_mesh::tunnel::status();
    let mesh_address = mesh["address"].as_str().filter(|a| !a.is_empty());
    let mut addresses = vec![format!("http://127.0.0.1:{api_port}")];
    if let Some(a) = mesh_address {
        addresses.push(format!("http://{a}:{api_port}"));
    }
    let keys: Vec<Value> = outside::keys(home)
        .iter()
        .map(outside::Key::shown)
        .collect();
    json!({"on": !keys.is_empty(), "keys": keys, "addresses": addresses,
           "path": "/2015-03-31/functions/<name>/invocations"})
}

/// Every layer, with the functions that use it.
pub fn layers_json(home: &Path) -> Value {
    let all: Vec<Value> = layers::list(home)
        .into_iter()
        .map(|(name, l)| {
            let mut v = match l {
                Ok(l) => serde_json::to_value(l).unwrap_or_else(|_| json!({})),
                Err(e) => json!({"error": e}),
            };
            let mut files = Vec::new();
            fn_files(&layers::content_dir(home, &name), &mut files);
            v["files"] = json!(files.len());
            v["size"] = json!(files.iter().sum::<u64>());
            v["used_by"] = json!(layers::used_by(home, &name));
            v["name"] = json!(name);
            v
        })
        .collect();
    json!({"layers": all, "max_per_function": layers::MAX_PER_FUNCTION})
}

/// The sizes of the files under `dir`.
fn fn_files(dir: &Path, out: &mut Vec<u64>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        match e.metadata() {
            Ok(m) if m.is_dir() => fn_files(&e.path(), out),
            Ok(m) => out.push(m.len()),
            Err(_) => {}
        }
    }
}

fn keys_and_layers(home: &Path, route: &str, req: &Request, api_port: u16) -> Option<Done<Value>> {
    let param = |k: &str| req.params.get(k).cloned().unwrap_or_default();
    Some(match route {
        "GET /api/function-keys" => Ok(keys_json(home, api_port)),
        "POST /api/function-keys" => body_object(req).and_then(|b| {
            let label = b.get("label").and_then(Value::as_str).unwrap_or("");
            let functions: Vec<String> = b
                .get("functions")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let key = outside::add_key(home, label, &functions, now_s())
                .map_err(|e| Failure::new(400, e))?;
            let mut v = keys_json(home, api_port);
            v["key"] = serde_json::to_value(&key).unwrap_or_default();
            Ok(v)
        }),
        "DELETE /api/function-keys/{id}" => outside::remove_key(home, &param("id"))
            .map_err(|e| Failure::new(404, e))
            .map(|()| keys_json(home, api_port)),
        "GET /api/function-layers" => Ok(layers_json(home)),
        "PUT /api/function-layers/{name}" => body_object(req).and_then(|b| {
            let l: layers::Layer = serde_json::from_value(Value::Object(b))
                .map_err(|e| Failure::new(400, format!("the layer's settings: {e}")))?;
            layers::save(home, &param("name"), &l).map_err(|e| Failure::new(400, e))?;
            Ok(layers_json(home))
        }),
        "PUT /api/function-layers/{name}/content" => {
            layers::put_zip(home, &param("name"), &req.body)
                .map_err(|e| Failure::new(400, e))
                .map(|(l, n)| {
                    let mut v = layers_json(home);
                    v["layer"] = serde_json::to_value(l).unwrap_or_default();
                    v["unpacked"] = json!(n);
                    v
                })
        }
        "DELETE /api/function-layers/{name}" => layers::remove(home, &param("name"))
            .map_err(|e| Failure::new(400, e))
            .map(|()| layers_json(home)),
        _ => return None,
    })
}

fn answer(home: &Path, route: &str, req: &Request) -> Done<Value> {
    if route == "GET /api/functions" {
        return Ok(list(home));
    }
    let name = name_of(req)?;
    match route {
        "GET /api/functions/{name}" => show(home, &name),
        "PUT /api/functions/{name}" => {
            let body = match serde_json::from_slice::<Value>(&req.body) {
                Ok(Value::Object(m)) => m,
                Ok(_) => return Err(Failure::new(400, "the body must be a JSON object")),
                Err(e) => return Err(Failure::new(400, format!("the body isn't JSON: {e}"))),
            };
            save(home, &name, &body)
        }
        "PUT /api/functions/{name}/code" => {
            if !store::exists(home, &name) {
                return Err(Failure::new(
                    404,
                    format!("there's no function called {name}"),
                ));
            }
            let n = store::put_zip(home, &name, &req.body).map_err(|e| Failure::new(400, e))?;
            let mut v = show(home, &name)?;
            v["unpacked"] = json!(n);
            Ok(v)
        }
        "DELETE /api/functions/{name}" => {
            fusion_functions::stop_blocking(home, &name);
            store::remove(home, &name).map_err(|e| Failure::new(404, e))?;
            Ok(json!({"removed": name}))
        }
        "POST /api/functions/{name}/stop" => {
            fusion_functions::stop_blocking(home, &name);
            Ok(json!({"stopped": name}))
        }
        "POST /api/functions/{name}/invoke" => {
            let event = if req.body.iter().all(u8::is_ascii_whitespace) {
                json!({})
            } else {
                serde_json::from_slice::<Value>(&req.body)
                    .map_err(|e| Failure::new(400, format!("the event isn't JSON: {e}")))?
            };
            Ok(invoked(fusion_functions::invoke_blocking(
                home, &name, &event,
            )))
        }
        _ => Err(Failure::new(404, "no such route")),
    }
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    if route == "POST /2015-03-31/functions/{name}/invocations" {
        return Some(Ok(invocation(&home, req)));
    }
    let api_port = api
        .cfg()
        .ok()
        .and_then(|c| c.get("api_port").to_str().trim().parse::<u16>().ok())
        .unwrap_or(8767);
    if let Some(done) = keys_and_layers(&home, route, req, api_port) {
        return Some(Ok(match done {
            Ok(v) => reply(v),
            Err(f) => fusion_reads::api::fail(&f.message, f.status),
        }));
    }
    Some(Ok(match answer(&home, route, req) {
        Ok(v) => reply(v),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
}

/// One call of the invoke address, answered as Lambda answers it.
fn invocation(home: &Path, req: &Request) -> Reply {
    let header = |n: &str| {
        req.headers
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    let given = req.params.get("name").cloned().unwrap_or_default();
    let fallback = format!("{}{given}{}", outside::PREFIX, outside::SUFFIX);
    let raw_path = header(RAW_PATH_HEADER).unwrap_or(&fallback).to_string();
    // (the router's own header isn't one the caller signed)
    let headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|(k, _)| k != RAW_PATH_HEADER)
        .cloned()
        .collect();
    let signed = outside::Signed {
        method: "POST",
        raw_path: &raw_path,
        query: &req.query,
        headers: &headers,
        body: &req.body,
    };
    let now = i64::try_from(now_s()).unwrap_or(i64::MAX);
    let a = outside::answer(home, &given, &signed, now, |h| {
        fusion_mesh::tunnel::is_mesh_address(Some(home), h)
    });
    Reply::Raw {
        status: a.status,
        headers: a.headers,
        body: a.body,
    }
}

fn home() -> PathBuf {
    let env = fusion_config::Env::process();
    PathBuf::from(fusion_config::brand::home(&env).to_string())
}

const USAGE: &str = "fusion functions: AWS Lambda handlers run unchanged in sandboxes (docs/user/functions.md)
  fusion functions ls                      every function, and which are warm
  fusion functions add NAME --code DIR|ZIP [--runtime python3.12] [--handler app.handler]
                       [--memory 512] [--timeout 30] [--env KEY=VALUE]... [--net none|host,host] [--run-on here|node:ID]
                                           make or change a function (its code copied in)
  fusion functions show NAME               its settings and code files
  fusion functions invoke NAME [EVENT_JSON | --event FILE] [--logs]
                                           run it once and print what it returned
  fusion functions stop NAME               stop its warm sandboxes
  fusion functions rm NAME                 remove it and its code
  fusion functions layers ls               every layer, and the functions that use it
  fusion functions layers add NAME --code DIR|ZIP [--runtimes python3.12,...] [--description TEXT]
                                           make a layer or give it new content (a new version)
  fusion functions layers rm NAME          remove a layer no function uses
  fusion functions keys ls                 the invoke keys for the invoke address (no secrets)
  fusion functions keys add [--label TEXT] [--only NAME,NAME]
                                           make an invoke key (its secret is printed once)
  fusion functions keys rm ID              remove an invoke key
  (add takes --layers NAME,NAME too: up to 5, laid at /opt in that order; --concurrency N, how many sandboxes at
   once, 1 to 20; and --event-retries 0|1|2, how often a failed background call is run again)
Invoke address (private and mesh routes only): POST http://127.0.0.1:<api port>/2015-03-31/functions/NAME/invocations
Runtimes: python3.13, python3.12, nodejs22.x, nodejs20.x, java21, ruby3.3, provided.al2023";

fn flag<'a>(words: &'a [String], name: &str) -> Option<&'a str> {
    words
        .iter()
        .position(|w| w == name)
        .and_then(|i| words.get(i + 1))
        .map(String::as_str)
}

fn flags<'a>(words: &'a [String], name: &str) -> Vec<&'a str> {
    words
        .windows(2)
        .filter(|w| w[0] == name)
        .map(|w| w[1].as_str())
        .collect()
}

fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("{message}");
    ExitCode::FAILURE
}

fn add(home: &Path, words: &[String]) -> Result<String, String> {
    let name = words
        .first()
        .filter(|w| !w.starts_with("--"))
        .ok_or("which function? fusion functions add NAME --code DIR")?;
    let mut f = store::get(home, name).unwrap_or_default();
    if let Some(r) = flag(words, "--runtime") {
        f.runtime = r.into();
    }
    if let Some(h) = flag(words, "--handler") {
        f.handler = h.into();
    }
    if let Some(m) = flag(words, "--memory") {
        f.memory_mb = m
            .parse()
            .map_err(|_| format!("--memory {m}: a number of MB"))?;
    }
    if let Some(t) = flag(words, "--timeout") {
        f.timeout_s = t
            .parse()
            .map_err(|_| format!("--timeout {t}: a number of seconds"))?;
    }
    for kv in flags(words, "--env") {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| format!("--env {kv}: give KEY=VALUE"))?;
        f.env.insert(k.into(), v.into());
    }
    if let Some(n) = flag(words, "--net") {
        f.net = if n == "none" {
            Net::None
        } else {
            Net::Https(
                n.split(',')
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty())
                    .collect(),
            )
        };
    }
    if let Some(p) = flag(words, "--run-on") {
        f.run_on = p.into();
    }
    for (option, to) in [
        ("--concurrency", &mut f.concurrency),
        ("--event-retries", &mut f.event_retries),
    ] {
        if let Some(n) = flag(words, option) {
            *to = n.parse().map_err(|_| format!("{option} {n}: a number"))?;
        }
    }
    if let Some(l) = flag(words, "--layers") {
        f.layers = l
            .split(',')
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
    }
    store::save(home, name, &f)?;
    let Some(code) = flag(words, "--code") else {
        return Ok(format!(
            "Saved the function {name} (its code is unchanged)."
        ));
    };
    let path = Path::new(code);
    let n = if path.is_dir() {
        store::put_dir(home, name, path)?
    } else {
        let bytes = std::fs::read(path).map_err(|e| format!("{code}: {e}"))?;
        store::put_zip(home, name, &bytes)?
    };
    Ok(format!("Saved the function {name} with {n} code files."))
}

fn layers_command(home: &Path, words: &[String]) -> Result<String, String> {
    let name = words.get(1).map(String::as_str).unwrap_or("");
    match words.first().map(String::as_str) {
        Some("ls") | None => {
            let v = layers_json(home);
            let ls = v["layers"].as_array().cloned().unwrap_or_default();
            if ls.is_empty() {
                return Ok(
                    "No layers yet. Add one: fusion functions layers add NAME --code DIR".into(),
                );
            }
            Ok(ls
                .iter()
                .map(|l| {
                    format!(
                        "{:<24} v{:<4} {:>6} files  {}",
                        l["name"].as_str().unwrap_or(""),
                        l["version"].as_u64().unwrap_or(0),
                        l["files"].as_u64().unwrap_or(0),
                        l["used_by"]
                            .as_array()
                            .map(|u| u
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", "))
                            .filter(|u| !u.is_empty())
                            .map_or_else(String::new, |u| format!("used by {u}")),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Some("add") => {
            let rest = words.get(2..).unwrap_or(&[]);
            let mut l = layers::get(home, name).unwrap_or_default();
            if let Some(d) = flag(rest, "--description") {
                l.description = d.into();
            }
            if let Some(r) = flag(rest, "--runtimes") {
                l.compatible_runtimes = r
                    .split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect();
            }
            layers::save(home, name, &l)?;
            let Some(code) = flag(rest, "--code") else {
                return Ok(format!(
                    "Saved the layer {name} (its content is unchanged)."
                ));
            };
            let path = Path::new(code);
            let (l, n) = if path.is_dir() {
                layers::put_dir(home, name, path)?
            } else {
                let bytes = std::fs::read(path).map_err(|e| format!("{code}: {e}"))?;
                layers::put_zip(home, name, &bytes)?
            };
            Ok(format!(
                "Saved the layer {name}, version {}, with {n} files.",
                l.version
            ))
        }
        Some("rm") => layers::remove(home, name).map(|()| format!("Removed the layer {name}.")),
        Some(other) => Err(format!(
            "`fusion functions layers {other}` isn't a command (ls, add, rm)"
        )),
    }
}

fn keys_command(home: &Path, words: &[String]) -> Result<String, String> {
    match words.first().map(String::as_str) {
        Some("ls") | None => {
            let ks = outside::keys(home);
            if ks.is_empty() {
                return Ok(
                    "No invoke keys: the invoke address is off. Make one: fusion functions keys add --label NAME"
                        .into(),
                );
            }
            Ok(ks
                .iter()
                .map(|k| {
                    format!(
                        "{}  {:<24} {}",
                        k.id,
                        k.label,
                        if k.functions.is_empty() {
                            "every function".to_string()
                        } else {
                            k.functions.join(", ")
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Some("add") => {
            let rest = words.get(1..).unwrap_or(&[]);
            let only: Vec<String> = flag(rest, "--only")
                .map(|o| {
                    o.split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let k = outside::add_key(home, flag(rest, "--label").unwrap_or(""), &only, now_s())?;
            Ok(format!(
                "Made the invoke key {id}. Its secret is shown only now:\n\n  AWS_ACCESS_KEY_ID={id}\n  AWS_SECRET_ACCESS_KEY={secret}\n\nCall a function: aws lambda invoke --endpoint-url http://127.0.0.1:<api port> --function-name NAME out.json",
                id = k.id,
                secret = k.secret
            ))
        }
        Some("rm") => {
            let id = words.get(1).map(String::as_str).unwrap_or("");
            outside::remove_key(home, id).map(|()| format!("Removed the invoke key {id}."))
        }
        Some(other) => Err(format!(
            "`fusion functions keys {other}` isn't a command (ls, add, rm)"
        )),
    }
}

pub fn command(words: &[String]) -> ExitCode {
    let home = home();
    if let Some(which @ ("keys" | "layers")) = words.first().map(String::as_str) {
        let rest = words.get(1..).unwrap_or(&[]);
        let done = if which == "keys" {
            keys_command(&home, rest)
        } else {
            layers_command(&home, rest)
        };
        return match done {
            Ok(said) => {
                println!("{said}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        };
    }
    let rest = words.get(1..).unwrap_or(&[]);
    let name = rest.first().map(String::as_str).unwrap_or("");
    match words.first().map(String::as_str) {
        Some("ls") | None => {
            let v = list(&home);
            if rest.iter().any(|w| w == "--json") {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                return ExitCode::SUCCESS;
            }
            let fs = v["functions"].as_array().cloned().unwrap_or_default();
            if fs.is_empty() {
                println!("No functions yet. Add one: fusion functions add NAME --code DIR");
            }
            for f in fs {
                println!(
                    "{:<24} {:<16} {:<28} {}",
                    f["name"].as_str().unwrap_or(""),
                    f["runtime"].as_str().unwrap_or(""),
                    f["handler"].as_str().unwrap_or(""),
                    f["error"]
                        .as_str()
                        .unwrap_or(if f["warm"] == true { "warm" } else { "" }),
                );
            }
            if v["available"] != true {
                println!(
                    "This Fusion can't run sandboxes: build it with --features sandbox, or pick a node under Settings › Sandboxes."
                );
            }
            ExitCode::SUCCESS
        }
        Some("add") => match add(&home, rest) {
            Ok(said) => {
                println!("{said}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Some("show") => match show(&home, name) {
            Ok(v) => {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                ExitCode::SUCCESS
            }
            Err(f) => fail(f.message),
        },
        Some("invoke") => {
            let event = if let Some(file) = flag(rest, "--event") {
                match std::fs::read(file).map(|b| serde_json::from_slice::<Value>(&b)) {
                    Ok(Ok(v)) => v,
                    Ok(Err(e)) => return fail(format!("{file} isn't JSON: {e}")),
                    Err(e) => return fail(format!("{file}: {e}")),
                }
            } else {
                match rest.get(1).filter(|w| !w.starts_with("--")) {
                    Some(t) => match serde_json::from_str::<Value>(t) {
                        Ok(v) => v,
                        Err(e) => return fail(format!("the event isn't JSON: {e}")),
                    },
                    None => json!({}),
                }
            };
            let v = invoked(fusion_functions::invoke_blocking(&home, name, &event));
            // this process ends now: its sandbox goes with it rather than staying behind
            fusion_functions::stop_blocking(&home, name);
            if rest.iter().any(|w| w == "--logs") {
                eprintln!("{}", v["logs"].as_str().unwrap_or(""));
            }
            if v["ok"] == true {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&v["result"]).unwrap_or_default()
                );
                ExitCode::SUCCESS
            } else {
                fail(serde_json::to_string_pretty(&v["error"]).unwrap_or_default())
            }
        }
        Some("stop") => {
            fusion_functions::stop_blocking(&home, name);
            println!("Stopped {name}'s sandbox (if it was running).");
            ExitCode::SUCCESS
        }
        Some("rm") => match store::remove(&home, name) {
            Ok(()) => {
                println!("Removed the function {name}.");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_files_stay_inside_the_function() {
        let code = Path::new("/h/functions/f/code");
        assert!(inside(code, "app.py").is_ok());
        assert!(inside(code, "lib/util.py").is_ok());
        assert!(inside(code, "../function.json").is_err());
        assert!(inside(code, "/etc/passwd").is_err());
        assert!(inside(code, "").is_err());
    }

    #[test]
    fn the_page_saves_settings_and_files() {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let home = base.join(format!("fapp-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let body = json!({"name": "hello", "runtime": "python3.12", "handler": "app.handler",
                          "net": ["api.example.com"], "warm": false,
                          "files": {"app.py": "def handler(e, c):\n    return {'hi': e}\n"}});
        let v = save(&home, "hello", body.as_object().unwrap_or(&Map::new()))
            .unwrap_or_else(|f| json!({"failed": f.message}));
        assert_eq!(v["runtime"], "python3.12", "{v}");
        assert_eq!(v["files"][0]["path"], "app.py");
        assert!(
            v["files"][0]["text"]
                .as_str()
                .is_some_and(|t| t.contains("handler"))
        );
        let listed = store::list(&home);
        assert_eq!(listed.len(), 1);
        let bad = json!({"runtime": "cobol", "handler": "x"});
        assert!(save(&home, "hello", bad.as_object().unwrap_or(&Map::new())).is_err());
        let escape = json!({"files": {"../x": "no"}});
        assert!(save(&home, "hello", escape.as_object().unwrap_or(&Map::new())).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
