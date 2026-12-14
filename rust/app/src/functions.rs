//! Workflows › Functions (`/api/functions…`) and `fusion functions ls|add|show|invoke|stop|rm` (ADR-106, ADR-114):
//! AWS Lambda handlers kept in `<home>/functions/<name>/` and run unchanged in sandboxes (fusion-functions).
//!
//! - `GET /api/functions`: `{available, runtimes, functions: [{name, ...function.json, warm, idle_s, error?}]}`.
//! - `GET /api/functions/{name}`: the function, its code files (names and sizes; text files up to 64 KB with their
//!   text) and its last log lines.
//! - `PUT /api/functions/{name}`: saves `function.json` from the body (`{runtime, handler, …}`); `files` (`{"app.py":
//!   "text"}`) writes those code files too.
//! - `PUT /api/functions/{name}/code`: the body is a deployment package (.zip) that replaces the code.
//! - `POST /api/functions/{name}/invoke`: the body is the event; `{ok, result, logs, duration_ms, cold}` or
//!   `{ok: false, error: {errorType, errorMessage, stackTrace}, logs}`.
//! - `POST /api/functions/{name}/stop`: stops its warm sandbox. `DELETE /api/functions/{name}`: removes it.

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use fusion_functions::{FnError, Function, Net, runtimes, store};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

pub const ROUTES: [&str; 7] = [
    "GET /api/functions",
    "GET /api/functions/{name}",
    "PUT /api/functions/{name}",
    "DELETE /api/functions/{name}",
    "PUT /api/functions/{name}/code",
    "POST /api/functions/{name}/invoke",
    "POST /api/functions/{name}/stop",
];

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
    let w = warm.iter().find(|(n, _)| n == name);
    v["warm"] = json!(w.is_some());
    v["idle_for_s"] = json!(w.map(|(_, s)| *s));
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
    let log = std::fs::read_to_string(store::dir(home, name).join("logs/invocations.log"))
        .unwrap_or_default();
    let tail: Vec<&str> = log.lines().rev().take(200).collect();
    v["log"] = json!(tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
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
    for k in ["warm", "idle_for_s", "log", "error"] {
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
    Some(Ok(match answer(&home, route, req) {
        Ok(v) => reply(v),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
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
  fusion functions stop NAME               stop its warm sandbox
  fusion functions rm NAME                 remove it and its code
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

pub fn command(words: &[String]) -> ExitCode {
    let home = home();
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
