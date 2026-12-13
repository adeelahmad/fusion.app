//! System in the API (system_api.py), the parts that don't need the workers: the read-only SQL
//! console, the catalogue's check, and the logs (read, filtered, downloaded; errors from the
//! browser written to api.log). The workers' own routes (system overview, start/stop, the queue,
//! failed recordings and retries, the log level and the zip, which lists the workers) wait for the
//! watcher's port.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::api::{Api, Reply, Request};
use crate::db;
use crate::logs as L;
use crate::py::{dict, s};

pub const ROUTES: [&str; 9] = [
    "POST /api/sql",
    "GET /api/sql/tables",
    "GET /api/catalogue/check",
    "GET /api/logs",
    "POST /api/logs/client",
    "GET /api/logs/runs/{name}",
    "GET /api/logs/runs/{name}/download",
    "GET /api/logs/{name}",
    "GET /api/logs/{name}/download",
];

/// Errors the browser sent this process (a few a minute at most go to the log).
static CLIENT_ERRORS: AtomicUsize = AtomicUsize::new(0);

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes"))
}

pub fn handle(api: &Api, _st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some((|| {
        let cfg = api.cfg()?;
        let folder = L::folder_for(
            &crate::py::str_or_empty(cfg.get("log_dir")),
            &api.paths.home.to_string(),
            &api.env,
        );
        let sql_on = || {
            if cfg.get("sql_console").truthy() {
                Ok(())
            } else {
                Err(PyError::new(
                    "PermissionError",
                    "the SQL console is off (Settings > Archive > Read-only SQL on the System page)",
                ))
            }
        };
        Ok(match route {
            "POST /api/sql" => {
                sql_on()?;
                let d = req.json()?;
                let q = d
                    .get_str("query")
                    .map(crate::py::str_or_empty)
                    .unwrap_or_default();
                let out = fusion_catalogue::console::run(
                    &api.db_path(),
                    &q,
                    fusion_catalogue::console::MAX_ROWS,
                    fusion_catalogue::console::TIMEOUT,
                )?;
                Reply::ok(Py::Dict(out))
            }
            "GET /api/sql/tables" => {
                sql_on()?;
                let t = fusion_catalogue::console::tables(&api.db_path())?;
                Reply::ok(dict([(
                    "tables",
                    Py::List(t.into_iter().map(Py::Dict).collect()),
                )]))
            }
            "GET /api/catalogue/check" => {
                let dbp = api.db_path();
                if dbp.is_empty() {
                    return Err(db::lookup_error("this Fusion runs without a catalogue"));
                }
                let thorough = yes(req.q("thorough"));
                let mut found = fusion_catalogue::dbcare::check(&dbp, thorough)?;
                let side = fusion_catalogue::dbcare::check_side(&dbp)?;
                found.insert(
                    s("side"),
                    Py::List(side.into_iter().map(Py::Dict).collect()),
                );
                found.insert(
                    s("last_heal"),
                    fusion_catalogue::dbcare::last_heal().map_or(Py::None, Py::Dict),
                );
                Reply::ok(Py::Dict(found))
            }
            "GET /api/logs" => {
                let runs: Vec<Py> = L::files(&folder, "runs")
                    .into_iter()
                    .take(50)
                    .map(Py::Dict)
                    .collect();
                Reply::ok(dict([
                    ("level", s(L::level().name())),
                    ("folder", s(folder.to_string_lossy())),
                    ("debug", Py::Bool(L::debug_on())),
                    (
                        "files",
                        Py::List(L::files(&folder, "").into_iter().map(Py::Dict).collect()),
                    ),
                    ("runs", Py::List(runs)),
                    (
                        "choices",
                        crate::py::strs(&["debug", "info", "warning", "error"]),
                    ),
                ]))
            }
            "GET /api/logs/{name}" if req.param("name") == "bundle" => Reply::Original,
            "GET /api/logs/{name}" | "GET /api/logs/runs/{name}" => {
                let sub = if route.contains("/runs/") { "runs" } else { "" };
                let lines = req.int_query("lines", 500)?;
                Reply::ok(L::read(
                    &folder,
                    req.param("name"),
                    lines,
                    req.q("level").unwrap_or_default(),
                    req.q("q").unwrap_or_default(),
                    sub,
                )?)
            }
            "GET /api/logs/{name}/download" | "GET /api/logs/runs/{name}/download" => {
                let sub = if route.contains("/runs/") { "runs" } else { "" };
                let p = L::path_of(&folder, req.param("name"), sub)?;
                if !p.is_file() {
                    return Err(db::key_error("no such log"));
                }
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                Reply::File {
                    path: p,
                    headers: vec![
                        ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                        (
                            "Content-Disposition".into(),
                            format!("attachment; filename=\"{name}\""),
                        ),
                    ],
                }
            }
            "POST /api/logs/client" => client(req),
            _ => return Err(db::key_error("no such route")),
        })
    })())
}

/// `str(v)[:n]`.
fn cut(v: Option<&Py>, n: usize) -> String {
    v.map(Py::to_str)
        .unwrap_or_default()
        .chars()
        .take(n)
        .collect()
}

/// An error in the web app (the browser), into api.log.
fn client(req: &Request) -> Reply {
    if CLIENT_ERRORS.fetch_add(1, Ordering::Relaxed) + 1 > 200 {
        return Reply::ok(dict([("ok", Py::Bool(false))]));
    }
    let data = std::str::from_utf8(&req.body)
        .ok()
        .and_then(|t| pycompat::json_loads(t).ok())
        .and_then(|v| match v {
            Py::Dict(d) => Some(d),
            _ => None,
        })
        .unwrap_or_default();
    let msg = cut(data.get_str("message"), 2000);
    if msg.contains("ResizeObserver loop") {
        return Reply::ok(dict([("ok", Py::Bool(false))]));
    }
    let stack = cut(data.get_str("stack"), 6000);
    let at = cut(data.get_str("url"), 300);
    let tail = if stack.is_empty() {
        String::new()
    } else {
        format!("\n{stack}")
    };
    L::warning(&format!("web app error at {}: {msg}{tail}", L::masked(&at)));
    Reply::ok(dict([("ok", Py::Bool(true))]))
}
