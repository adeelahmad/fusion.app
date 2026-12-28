//! `fusion python ...` and `/api/python` (plan P6b, ADR-038): the Python node's runtime and approvals.
//!
//! - `fusion python` (or `status`): the runtime (there or not, its version, the download's size), whether
//!   it may be downloaded, and the code waiting for approval.
//! - `fetch`: the runtime downloaded now (pinned by checksum). `download on|off`: whether it may be
//!   downloaded on first use.
//! - `approve <hash>` / `refuse <hash>`: code waiting for approval (its first 12 characters are enough);
//!   approved code's blocked nodes go on at once.
//! - `run <file.py> [--input <json>] [--params <json>]` (or `-c <code>`): one run outside any flow; the
//!   owner asked for it, so the code counts as approved. The reply is printed.
//!
//! - `packages`, `add <name>`, `remove <name>`: pure-Python packages from PyPI the code may import (ADR-161).
//!
//! The API: `GET /api/python`, `POST /api/python/approve` (`{"hash", "ok": true|false}`), `POST
//! /api/python/fetch`, `PUT /api/python/settings` (`{"download": bool}`), `POST /api/python/run` (`{"code",
//! "input", "params"}`), `POST /api/python/packages` (`{"name"}`), `DELETE /api/python/packages/{name}`. A flow saved through `PUT /api/flows/{id}` (the canvas) has its Python code
//! approved as it's saved; flows that arrive any other way (files in the flows folder, plugins' hooks)
//! wait for the owner.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use fusion_plugins::python::{Approvals, NEEDS_PREFIX, PIN, Runtime, VERSION, codes_in, try_code};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

const USAGE: &str = "usage: fusion python [status] | fetch | download on|off | approve <hash> | refuse <hash>\n\
       fusion python packages | add <package> | remove <package>\n\
       fusion python run <file.py> [--input <json>] [--params <json>]\n\
       fusion python run -c <code> [--input <json>] [--params <json>]";

fn home() -> PathBuf {
    let env = fusion_config::Env::process();
    PathBuf::from(fusion_config::brand::home(&env).to_string())
}

/// What `fusion python` and `GET /api/python` say.
pub fn status(home: &Path) -> Value {
    let rt = Runtime::in_home(home);
    let a = Approvals::in_home(home);
    let s = a.read().unwrap_or_default();
    let waiting: Vec<Value> = s
        .waiting
        .iter()
        .map(|(h, w)| {
            json!({"hash": h, "short": &h[..h.len().min(12)], "preview": w.preview, "nodes": w.nodes})
        })
        .collect();
    json!({
        "runtime": {
            "version": VERSION,
            "there": rt.is_there(),
            "path": rt.wasm().to_string_lossy(),
            "download_mb": PIN.size.div_ceil(1_000_000),
            "license": "Python Software Foundation License (CPython); built for WASI by VMware Labs (Apache-2.0)",
        },
        "download": a.download_allowed(),
        "approved": s.approved.len(),
        "packages": packages(home),
        "waiting": waiting,
    })
}

/// The packages the code may import.
fn packages(home: &Path) -> Vec<Value> {
    fusion_plugins::pypi::list(home)
        .iter()
        .map(package)
        .collect()
}

fn package(p: &fusion_plugins::pypi::Package) -> Value {
    json!({"name": p.name, "version": p.version, "summary": p.summary})
}

/// Code approved or refused; approved code's blocked items go on at once.
pub fn decide(home: &Path, hash: &str, ok: bool) -> Result<Vec<String>, String> {
    let named = Approvals::in_home(home).decide(hash, ok)?;
    if ok && let Some(r) = fusion_flow::runner() {
        for h in &named {
            r.hook(fusion_flow::HookEvent::Capability {
                needs: Some(fusion_plugins::python::needs(h)),
            });
        }
    }
    Ok(named)
}

/// The runtime downloaded (if it isn't there), and the items waiting for it woken.
pub fn fetch(home: &Path) -> Result<PathBuf, String> {
    let p = Runtime::in_home(home).fetch()?;
    if let Some(r) = fusion_flow::runner() {
        r.hook(fusion_flow::HookEvent::Capability {
            needs: Some(format!("python-{VERSION}")),
        });
    }
    Ok(p)
}

/// The Python code of a flow saved from the canvas, approved as it's saved.
pub fn approve_saved(home: &Path, flow: &Value) {
    let a = Approvals::in_home(home);
    for code in codes_in(flow) {
        match a.approve_code(&code) {
            Ok(h) => {
                if let Some(r) = fusion_flow::runner() {
                    r.hook(fusion_flow::HookEvent::Capability {
                        needs: Some(fusion_plugins::python::needs(&h)),
                    });
                }
            }
            Err(e) => fusion_reads::logs::warning(&format!("python: {e}")),
        }
    }
}

fn run_once(home: &Path, code: &str, input: Value, params: Value) -> Result<Value, String> {
    let work = home.join("cache").join("python-run").join(format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let r = rt.block_on(try_code(home, code, input, params, &work));
    let shown = match r {
        Ok(reply) => serde_json::to_value(&reply).map_err(|e| e.to_string()),
        Err(fusion_flow::contract::ExecFailure::Exit { reply, stderr, .. }) => Ok(json!({
            "error": reply.and_then(|r| r.error).unwrap_or_else(|| "the code failed".into()),
            "log": stderr,
        })),
        Err(fusion_flow::contract::ExecFailure::Timeout(s)) => {
            Ok(json!({"error": format!("it ran past its {s} s")}))
        }
        Err(e) => Err(format!("{e:?}")),
    };
    let _ = std::fs::remove_dir_all(&work);
    shown
}

fn json_arg(v: Option<&String>, what: &str) -> Result<Value, String> {
    match v {
        Some(t) => serde_json::from_str(t).map_err(|e| format!("{what} isn't JSON: {e}")),
        None => Ok(Value::Null),
    }
}

fn cli(args: &[String]) -> Result<ExitCode, String> {
    let h = home();
    let cmd = args.first().map(String::as_str).unwrap_or("status");
    match cmd {
        "status" => {
            let s = status(&h);
            let rt = &s["runtime"];
            if rt["there"] == true {
                println!(
                    "Python {VERSION}: downloaded ({})",
                    rt["path"].as_str().unwrap_or("")
                );
            } else {
                println!(
                    "Python {VERSION}: not downloaded yet (about {} MB, {}).",
                    rt["download_mb"],
                    if s["download"] == true {
                        "downloaded the first time a Python node runs, or now with `fusion python fetch`"
                    } else {
                        "downloading is off: `fusion python download on`, or `fusion python fetch`"
                    }
                );
            }
            println!("Approved code: {}", s["approved"]);
            let waiting = s["waiting"].as_array().cloned().unwrap_or_default();
            if waiting.is_empty() {
                println!("No code is waiting for approval.");
            }
            for w in waiting {
                println!(
                    "\nWaiting for approval: {} (in {})\n{}\n  approve: fusion python approve {}",
                    w["short"].as_str().unwrap_or(""),
                    w["nodes"]
                        .as_array()
                        .map(|n| n
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", "))
                        .unwrap_or_default(),
                    w["preview"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .take(20)
                        .map(|l| format!("  | {l}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    w["short"].as_str().unwrap_or(""),
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        "fetch" => {
            let p = fetch(&h)?;
            println!("Python {VERSION} is ready: {}", p.display());
            Ok(ExitCode::SUCCESS)
        }
        "download" => {
            let on = match args.get(1).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err("download needs on or off".into()),
            };
            Approvals::in_home(&h).set_download(on)?;
            println!(
                "Downloading the Python runtime on first use is {}.",
                if on { "on" } else { "off" }
            );
            Ok(ExitCode::SUCCESS)
        }
        "approve" | "refuse" => {
            let hash = args
                .get(1)
                .ok_or_else(|| format!("{cmd} needs the code's hash"))?;
            let ok = cmd == "approve";
            let named = decide(&h, hash, ok)?;
            for n in named {
                println!("{} {}", if ok { "Approved" } else { "Refused" }, &n[..12]);
            }
            Ok(ExitCode::SUCCESS)
        }
        "packages" => {
            let there = fusion_plugins::pypi::list(&h);
            if there.is_empty() {
                println!("No packages. Add one: fusion python add <package>");
            }
            for p in there {
                println!("{} {}  {}", p.name, p.version, p.summary);
            }
            Ok(ExitCode::SUCCESS)
        }
        "add" => {
            let name = args.get(1).ok_or("add needs a package's name")?;
            let came = fusion_plugins::pypi::install(&h, name)?;
            if came.is_empty() {
                println!("`{name}` is already there.");
            }
            for p in came {
                println!("Added {} {}.", p.name, p.version);
            }
            Ok(ExitCode::SUCCESS)
        }
        "remove" => {
            let name = args.get(1).ok_or("remove needs a package's name")?;
            if fusion_plugins::pypi::remove(&h, name)? {
                println!("Removed {name}.");
                Ok(ExitCode::SUCCESS)
            } else {
                Err(format!("there's no package `{name}`"))
            }
        }
        "run" => {
            let mut code = None;
            let mut input = None;
            let mut params = None;
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-c" => code = it.next().cloned(),
                    "--input" => input = it.next().cloned(),
                    "--params" => params = it.next().cloned(),
                    f if code.is_none() => {
                        code = Some(std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?);
                    }
                    other => return Err(format!("`{other}` isn't something run takes")),
                }
            }
            let code = code.ok_or("run needs a .py file or -c <code>")?;
            let input = json_arg(input.as_ref(), "--input")?;
            let params = match json_arg(params.as_ref(), "--params")? {
                Value::Null => json!({}),
                p => p,
            };
            let out = run_once(&h, &code, input, params)?;
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
            Ok(if out.get("error").is_some_and(|e| !e.is_null()) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            })
        }
        other => Err(format!("`fusion python {other}` isn't a python command")),
    }
}

/// `fusion python ...`.
pub fn run(args: &[String]) -> ExitCode {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match cli(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fusion python: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

pub const ROUTES: [&str; 7] = [
    "GET /api/python",
    "POST /api/python/approve",
    "POST /api/python/fetch",
    "PUT /api/python/settings",
    "POST /api/python/run",
    "POST /api/python/packages",
    "DELETE /api/python/packages/{name}",
];

fn reply(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: fusion_resources::model::py_of_json(&v),
    }
}

/// `/api/python…` (`fusion_reads::api::Extra`); also approves the Python code of a flow saved from the canvas
/// (`PUT /api/flows/{id}`), then leaves that route to the flows' handler.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    let home = fusion_reads::api::home(api);
    let body = || -> Result<Value, Reply> {
        if req.body.iter().all(u8::is_ascii_whitespace) {
            Ok(json!({}))
        } else {
            serde_json::from_slice(&req.body)
                .map_err(|e| fusion_reads::api::fail(&format!("the body isn't JSON: {e}"), 400))
        }
    };
    if route == "PUT /api/flows/{id}" {
        if let Ok(flow) = body() {
            approve_saved(&home, &flow);
        }
        return None;
    }
    if !ROUTES.contains(&route) {
        return None;
    }
    let body = match body() {
        Ok(b) => b,
        Err(r) => return Some(Ok(r)),
    };
    let fail = fusion_reads::api::fail;
    Some(Ok(match route {
        "GET /api/python" => reply(200, status(&home)),
        "POST /api/python/approve" => {
            let hash = body.get("hash").and_then(Value::as_str).unwrap_or("");
            let ok = body.get("ok").and_then(Value::as_bool).unwrap_or(true);
            match decide(&home, hash.trim_start_matches(NEEDS_PREFIX), ok) {
                Ok(named) => reply(200, json!({"hashes": named, "ok": ok})),
                Err(e) => fail(&e, 404),
            }
        }
        "POST /api/python/fetch" => match fetch(&home) {
            Ok(p) => reply(200, json!({"there": true, "path": p.to_string_lossy()})),
            Err(e) => fail(&e, 502),
        },
        "PUT /api/python/settings" => match body.get("download").and_then(Value::as_bool) {
            Some(on) => match Approvals::in_home(&home).set_download(on) {
                Ok(()) => reply(200, status(&home)),
                Err(e) => fail(&e, 500),
            },
            None => fail("say {\"download\": true} or false", 400),
        },
        "POST /api/python/run" => {
            let Some(code) = body.get("code").and_then(Value::as_str) else {
                return Some(Ok(fail("there's no code", 400)));
            };
            let input = body.get("input").cloned().unwrap_or(Value::Null);
            let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
            let (home, code) = (home.clone(), code.to_string());
            // (its own thread: the run makes a runtime of its own)
            let out = std::thread::spawn(move || run_once(&home, &code, input, params))
                .join()
                .unwrap_or_else(|_| Err("the run stopped".into()));
            match out {
                Ok(v) => reply(200, v),
                Err(e) => fail(&e, 500),
            }
        }
        "POST /api/python/packages" => {
            let name = body
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if name.is_empty() {
                return Some(Ok(fail(
                    "say which package: {\"name\": \"python-dateutil\"}",
                    400,
                )));
            }
            match fusion_plugins::pypi::install(&home, name) {
                Ok(came) => reply(
                    200,
                    json!({"added": came.iter().map(package).collect::<Vec<_>>(), "packages": packages(&home)}),
                ),
                Err(e) => fail(&e, 422),
            }
        }
        "DELETE /api/python/packages/{name}" => {
            let name = req.params.get("name").cloned().unwrap_or_default();
            match fusion_plugins::pypi::remove(&home, &name) {
                Ok(true) => reply(200, json!({"packages": packages(&home)})),
                Ok(false) => fail(&format!("there's no package `{name}`"), 404),
                Err(e) => fail(&e, 500),
            }
        }
        _ => return None,
    }))
}
