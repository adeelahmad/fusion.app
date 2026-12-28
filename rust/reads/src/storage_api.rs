//! Storage in the API (storage_api.py): rclone (version), remotes set up from the app (the
//! backends' own questions, OAuth sign-ins included), secure stores, browsing, testing, downloads
//! and the caches.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request};
use crate::db;
use crate::py::{dict, int, s};
use crate::storage as ST;

pub const ROUTES: [&str; 22] = [
    "GET /api/storage",
    "GET /api/storage/providers",
    "POST /api/storage/remotes",
    "PATCH /api/storage/remotes/{name}",
    "GET /api/storage/remotes/{name}",
    "DELETE /api/storage/remotes/{name}",
    "POST /api/storage/remotes/{name}/continue",
    "POST /api/storage/remotes/{name}/test",
    "GET /api/storage/browse",
    "POST /api/storage/stores",
    "GET /api/storage/stores/{name}/keys",
    "POST /api/storage/cache/clear",
    "POST /api/storage/cache/evict",
    "GET /api/storage/download",
    "POST /api/storage/mkdir",
    "GET /api/storage/local",
    "PUT /api/storage/local",
    "POST /api/storage/local/free",
    "GET /api/storage/local/items",
    "PUT /api/storage/local/pin",
    "GET /api/storage/local/leftovers",
    "DELETE /api/storage/local/leftovers",
];

/// `call(fn)`: what rclone says when it fails, as a ValueError (shown to the person).
fn call<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| {
        if e.kind == "RcloneError" {
            PyError::new("ValueError", e.message)
        } else {
            e
        }
    })
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes"))
}

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some((|| {
        let cfg = api.cfg()?;
        let home = crate::api::home(api);
        let c = ST::Ctx {
            cfg: &cfg,
            env: &api.env,
            home: &home,
        };
        let name = req.param("name");
        Ok(match route {
            "GET /api/storage" => Reply::ok(overview(&c, st)?),
            "GET /api/storage/providers" => Reply::ok(Py::List(call(ST::providers(&c))?)),
            "POST /api/storage/remotes" => {
                let d = req.json()?;
                let params = match d.get_str("params") {
                    Some(Py::Dict(p)) => p.clone(),
                    Some(x) if x.truthy() => {
                        return Err(PyError::new(
                            "ValueError",
                            "dictionary update sequence element #0 has length 1; 2 is required",
                        ));
                    }
                    _ => Dict::new(),
                };
                let text = |k: &str| d.get_str(k).map(Py::to_str).unwrap_or_default();
                Reply::ok(call(ST::create(&c, &text("name"), &text("type"), &params))?)
            }
            "PATCH /api/storage/remotes/{name}" => {
                let d = req.json()?;
                let params = match d.get_str("params") {
                    Some(Py::Dict(p)) => p.clone(),
                    _ => Dict::new(),
                };
                let clear: Vec<String> = crate::py::iter_or_empty(d.get_str("clear"))?
                    .iter()
                    .map(Py::to_str)
                    .collect();
                Reply::ok(call(ST::update(&c, name, &params, &clear))?)
            }
            "GET /api/storage/remotes/{name}" => Reply::ok(call(ST::detail(&c, name))?),
            "DELETE /api/storage/remotes/{name}" => {
                call(ST::delete(&c, name))?;
                Reply::done()
            }
            "POST /api/storage/remotes/{name}/continue" => {
                let d = req.json()?;
                let state = d.get_str("state").map(Py::to_str).unwrap_or_default();
                let result = d.get_str("result").cloned().unwrap_or(Py::None);
                Reply::ok(call(ST::answer(&c, name, &state, &result))?)
            }
            "POST /api/storage/remotes/{name}/test" => {
                Reply::ok(ST::test(&c, name, yes(req.q("room")))?)
            }
            "GET /api/storage/browse" => Reply::ok(Py::List(call(ST::browse(
                &c,
                req.q("path").unwrap_or_default(),
                yes(req.q("dirs")),
            ))?)),
            "POST /api/storage/stores" => {
                let d = req.json()?;
                let text = |k: &str| d.get_str(k).map(Py::to_str).unwrap_or_default();
                let chunk = d
                    .get_str("chunk_size")
                    .filter(|v| v.truthy())
                    .map_or_else(|| "64M".to_string(), Py::to_str);
                let out = call(ST::make_store(&c, &text("name"), &text("base"), &chunk))?;
                api.log(
                    st,
                    Entry::new("settings").detail(dict([
                        ("store", crate::py::get_or_none(&out, "name").clone()),
                        ("base", crate::py::get_or_none(&out, "base").clone()),
                    ])),
                );
                Reply::ok(out)
            }
            "GET /api/storage/stores/{name}/keys" => Reply::ok(ST::store_keys(&home, name)?),
            "POST /api/storage/cache/clear" => {
                ST::stop_serving();
                Reply::ok(dict([("files", int(ST::clear_cache(&c)))]))
            }
            "POST /api/storage/cache/evict" => Reply::ok(ST::evict(&c, &[], 0)),
            "GET /api/storage/download" => download(&c, req)?,
            "GET /api/storage/local" => Reply::ok(crate::budget::usage(&c)),
            "PUT /api/storage/local" => {
                let d = req.json()?;
                let text = pycompat::json_dumps(&Py::Dict(d), false).unwrap_or_default();
                let v: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| PyError::new("ValueError", e.to_string()))?;
                crate::budget::save(&home, &v)?;
                Reply::ok(crate::budget::usage(&c))
            }
            "GET /api/storage/local/items" => {
                let limit = req
                    .q("limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100)
                    .clamp(1, 1000);
                let label = |id: &str| -> Option<String> {
                    let row = db::one(
                        st,
                        "SELECT COALESCE(r.title, r.name, r.path) AS label FROM derivatives d \
                         JOIN resources r ON r.id = d.resource_id WHERE d.memo = ? LIMIT 1",
                        &[s(id)],
                    )
                    .ok()
                    .flatten()?;
                    match db::at(&row, "label") {
                        Py::Str(x) if !x.is_empty() => Some(x.clone()),
                        _ => None,
                    }
                };
                Reply::ok(crate::budget::items_py(&c, limit, &label))
            }
            "PUT /api/storage/local/pin" => {
                let d = req.json()?;
                let id = d.get_str("id").map(Py::to_str).unwrap_or_default();
                let on = d.get_str("pinned").is_none_or(Py::truthy);
                crate::budget::pin(&c, &id, on)?;
                Reply::ok(crate::budget::usage(&c))
            }
            "POST /api/storage/local/free" => {
                Reply::ok(crate::budget::make_room(&c, 0, &[])?.to_py())
            }
            "GET /api/storage/local/leftovers" => {
                Reply::ok(crate::budget::leftovers::find(&c, st)?.to_py())
            }
            "DELETE /api/storage/local/leftovers" => {
                let gone = crate::budget::leftovers::remove(&c, st)?;
                api.log(
                    st,
                    Entry::new("settings").detail(dict([
                        ("leftovers", int(gone.copies.len() as i64)),
                        ("bytes", int(gone.bytes() as i64)),
                    ])),
                );
                Reply::ok(gone.to_py())
            }
            "POST /api/storage/mkdir" => {
                let d = req.json()?;
                let path = remote_path(
                    &c,
                    &d.get_str("path")
                        .map(crate::py::str_or_empty)
                        .unwrap_or_default(),
                    false,
                )?;
                call(ST::run(&c, &["mkdir", &path], 300.0, true, None))?;
                Reply::ok(dict([("path", s(path))]))
            }
            _ => return Err(db::key_error("no such route")),
        })
    })())
}

fn overview(c: &ST::Ctx, st: &Arc<Store>) -> Result<Py> {
    let exe = ST::exe(c);
    let on = !exe.is_empty();
    let version = if on { ST::version(c) } else { String::new() };
    let yours = if on { ST::user_config(c) } else { None };
    let remotes = if on {
        call(ST::remotes(c))?
    } else {
        Vec::new()
    };
    let mut settings = Dict::new();
    for k in [
        "archive_store",
        "archive_layout",
        "archive_outputs",
        "remote_cache_gb",
        "remote_cache_days",
        "vfs_cache_gb",
        "vfs_cache_hours",
        "rclone_path",
        "rclone_config",
        "snapshot_minutes",
        "snapshot_keep",
        "snapshot_store",
    ] {
        settings.insert(s(k), c.cfg.get(k).clone());
    }
    Ok(dict([
        (
            "rclone",
            dict([
                ("path", s(exe)),
                ("version", s(version)),
                ("config", s(ST::conf(c).to_string_lossy())),
                ("yours", yours.unwrap_or(Py::None)),
            ]),
        ),
        ("remotes", Py::List(remotes)),
        ("nodes", int(node_count(st))),
        ("usage", ST::usage(c)),
        ("settings", Py::Dict(settings)),
    ]))
}

/// `_node_count()`: the nodes this one syncs with (0 when it can't say).
fn node_count(st: &Arc<Store>) -> i64 {
    let has = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'peers'",
        &[],
    )
    .ok()
    .flatten()
    .is_some();
    if !has {
        return 0;
    }
    db::scalar(st, "SELECT COUNT(*) FROM peers", &[])
        .ok()
        .and_then(|v| db::i(&v))
        .unwrap_or(0)
}

/// `_remote_path(path, folder)`: a path in one of the remotes set up here, nothing else.
fn remote_path(c: &ST::Ctx, path: &str, folder: bool) -> Result<String> {
    let path = pycompat::strip(path).to_string();
    let names: Vec<String> = ST::remotes(c)?
        .iter()
        .map(|r| crate::py::get_or_none(r, "name").to_str())
        .collect();
    if !ST::is_remote(&path, Some(&names)) {
        return Err(PyError::new(
            "ValueError",
            format!("not a path in a remote set up here (remote:path): {path}"),
        ));
    }
    let (_, rest) = ST::split(&path)?;
    if rest.split('/').any(|p| p == "..") {
        return Err(PyError::new("ValueError", "no .. in paths"));
    }
    if !folder && rest.is_empty() {
        return Err(PyError::new("ValueError", "a file, not the remote itself"));
    }
    Ok(path)
}

/// A file from a remote, streamed through rclone (rclone cat).
fn download(c: &ST::Ctx, req: &Request) -> Result<Reply> {
    let path = remote_path(c, req.q("path").unwrap_or_default(), false)?;
    let rc = ST::exe(c);
    if rc.is_empty() {
        return Err(PyError::new(
            "ValueError",
            "rclone isn't installed (Storage > Install rclone)",
        ));
    }
    let last = path.rsplit('/').next().unwrap_or_default();
    let name = last.split_once(':').map_or(last, |(_, n)| n);
    let name = if name.is_empty() { "file" } else { name };
    let found = ST::run_json(c, &["lsjson", "--stat", "--no-mimetype", &path], 60.0, None)
        .map_err(|e| {
            if e.kind == "RcloneError" {
                db::key_error(format!("can't find {path}: {}", e.message))
            } else {
                e
            }
        })?;
    let mut size = None;
    if let Py::Dict(d) = &found {
        let sz = d.get_str("Size").unwrap_or(&Py::None);
        let is_dir = d.get_str("IsDir").is_some_and(Py::truthy);
        if !matches!(sz, Py::None) && !is_dir {
            size = Some(crate::py::py_int(sz).map_err(|e| PyError::new("ValueError", e))?);
        }
        if is_dir {
            return Err(PyError::new(
                "ValueError",
                "that's a folder: download its files, or copy it",
            ));
        }
    }
    let mut headers = vec![
        (
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        ),
        (
            "Content-Disposition".into(),
            format!("attachment; filename*=UTF-8''{}", ST::quote(name)),
        ),
    ];
    if let Some(n) = size {
        headers.push(("Content-Length".into(), n.to_string()));
    }
    Ok(Reply::Command {
        argv: vec![
            rc,
            "--config".into(),
            ST::conf(c).to_string_lossy().to_string(),
            "cat".into(),
            path,
        ],
        env: ST::env(c),
        headers,
    })
}
