//! The watched folders' routes that need no watcher (pytts/web/server.py): the rules every watched
//! folder goes by, "Try a path", and a remote folder's contents to pick one to watch. The watcher's
//! own (status, add, change, scan, stop, send, retry) go with it, at the lift.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::db::{self, at};
use crate::py::{dict, int, s};
use crate::select::{Ignore, expanduser};
use crate::{catalog as C, storage as ST, watchfilter as WF};

pub const ROUTES: [&str; 3] = [
    "GET /api/watch/filters",
    "POST /api/watch/filters/test",
    "GET /api/watch/remote-folder",
];

const FILTER_KEYS: [&str; 10] = [
    "watch_ignore_presets",
    "ignore",
    "watch_skip",
    "extensions",
    "min_size",
    "max_size",
    "include_hidden",
    "remote_poll_minutes",
    "watch_settle",
    "watch_interval",
];

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/watch/filters" => filters(api),
        "POST /api/watch/filters/test" => test(api, st, req),
        "GET /api/watch/remote-folder" => remote_folder(api, req),
        _ => return None,
    })
}

/// What every watched folder leaves out: the ready-made lists, the global rules and their defaults.
fn filters(api: &Api) -> Result<Reply> {
    let cfg = api.cfg()?;
    let paths = fusion_config::Paths::from_env(&api.env);
    let mut settings = Dict::new();
    let mut defaults = Dict::new();
    for k in FILTER_KEYS {
        settings.insert(s(k), cfg.get(k).clone());
        defaults.insert(s(k), fusion_config::settings::default_of(k, &paths)?);
    }
    Ok(Reply::ok(dict([
        ("presets", WF::presets()),
        ("settings", Py::Dict(settings)),
        ("defaults", Py::Dict(defaults)),
    ])))
}

/// `{path, folder?: id, size?}`: would a watched folder take it, and why not?
fn test(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let cfg = api.cfg()?;
    let data = req.json()?;
    let given = data
        .get_str("path")
        .filter(|v| v.truthy())
        .map(Py::to_str)
        .unwrap_or_default();
    let mut raw = pycompat::strip(&given).replace('\\', "/");
    if raw.is_empty() {
        return Err(db::value_error(
            "path: a file's path (in a watched folder, or under one)",
        ));
    }
    if raw.starts_with('~') {
        raw = expanduser(&raw);
    }
    let size = match data.get_str("size") {
        None | Some(Py::None) => None,
        Some(Py::Str(t)) if t.is_empty() => None,
        Some(v) => db::i(&fusion_config::filters::parse_size(&s(v.to_str()))?),
    };
    let folders = C::watches(st)?;
    let mut f: Option<Dict> = None;
    if let Some(want) = data.get_str("folder").filter(|v| v.truthy()) {
        let want = match want {
            Py::Int(_) => db::i(want).unwrap_or(0),
            Py::Bool(b) => i64::from(*b),
            Py::Float(x) => *x as i64,
            other => crate::api::to_int(&other.to_str())?,
        };
        f = folders
            .iter()
            .find(|x| db::i(at(x, "id")) == Some(want))
            .cloned();
        if f.is_none() {
            return Err(db::key_error("no such folder"));
        }
    } else {
        let mut best = 0usize;
        for x in &folders {
            let root = at(x, "path").to_str();
            let root = root.trim_end_matches('/');
            let n = root.chars().count();
            if (raw == root
                || raw.starts_with(&format!("{root}/"))
                || raw.starts_with(&format!("{root}:")))
                && n > best
            {
                f = Some(x.clone());
                best = n;
            }
        }
    }
    let mut rel = raw.clone();
    if let Some(f) = &f {
        let root = at(f, "path").to_str();
        let base = if root.ends_with(':') || root.ends_with('/') {
            root
        } else {
            format!("{root}/")
        };
        if let Some(rest) = raw.strip_prefix(&base) {
            rel = rest.to_string();
        }
    }
    let rel = rel.trim_start_matches('/').to_string();
    let options = match f.as_ref().map(|f| at(f, "options").clone()) {
        Some(Py::Dict(d)) => d,
        _ => Dict::new(),
    };
    let mut out = WF::explain(&cfg, &rel, size, &options)?;
    let never: Vec<String> = match cfg.get("watch_skip") {
        Py::List(l) | Py::Tuple(l) => l.iter().map(|x| expanduser(&x.to_str())).collect(),
        _ => Vec::new(),
    };
    let taken = matches!(out.get_str("taken"), Some(Py::Bool(true)));
    if taken && !never.is_empty() {
        let rules = Ignore::new(&never).map_err(|e| PyError::new("error", e))?;
        if rules.matches(&rel, false, if raw.starts_with('/') { &raw } else { "" }) {
            out.insert(s("taken"), Py::Bool(false));
            out.insert(s("reason"), s("never"));
            out.insert(
                s("why"),
                s("it's in a folder never looked in (Never look in)"),
            );
        }
    }
    out.insert(
        s("folder"),
        f.as_ref().map_or(Py::None, |f| at(f, "path").clone()),
    );
    out.insert(s("relative"), s(rel));
    Ok(Reply::ok(Py::Dict(out)))
}

/// `?path=remote:folder`: its folders, and how many recordings (and other files) are right in it.
fn remote_folder(api: &Api, req: &Request) -> Result<Reply> {
    let cfg = api.cfg()?;
    let home = crate::api::home(api);
    let c = ST::Ctx {
        cfg: &cfg,
        env: &api.env,
        home: &home,
    };
    let path = pycompat::strip(req.q("path").unwrap_or("")).to_string();
    let names: Vec<String> = ST::remotes(&c)?
        .iter()
        .map(|r| crate::py::get_or_none(r, "name").to_str())
        .collect();
    if !ST::is_remote(&path, Some(&names)) {
        return Err(db::value_error(format!(
            "not a remote set up here (remote:path): {path}"
        )));
    }
    let rows = ST::browse(&c, &path, false).map_err(|e| {
        if e.kind == "RcloneError" {
            PyError::new("ValueError", e.message)
        } else {
            e
        }
    })?;
    let exts: Vec<String> = match cfg.get("extensions") {
        Py::List(l) | Py::Tuple(l) => l
            .iter()
            .map(|e| {
                pycompat::lower(&e.to_str())
                    .trim_start_matches('.')
                    .to_string()
            })
            .collect(),
        _ => Vec::new(),
    };
    let g = |r: &Py, k: &str| crate::py::get_or_none(r, k).clone();
    let files: Vec<&Py> = rows.iter().filter(|r| !g(r, "dir").truthy()).collect();
    let media: Vec<&Py> = files
        .iter()
        .copied()
        .filter(|r| {
            let name = g(r, "name").to_str();
            let ext = pycompat::lower(name.rsplit('.').next().unwrap_or(""));
            exts.contains(&ext) && !name.starts_with("._")
        })
        .collect();
    let rules = WF::FolderFilter::of(&cfg, &Dict::new(), &[])?;
    let folders: Vec<Py> = rows
        .iter()
        .filter(|r| g(r, "dir").truthy())
        .map(|r| {
            let name = g(r, "name");
            dict([
                ("name", name.clone()),
                ("path", g(r, "path")),
                ("left_out", Py::Bool(rules.dir_skipped(&name.to_str()))),
            ])
        })
        .collect();
    Ok(Reply::ok(dict([
        ("path", s(path)),
        ("folders", Py::List(folders)),
        ("recordings", int(media.len() as i64)),
        ("other", int((files.len() - media.len()) as i64)),
        (
            "examples",
            Py::List(media.iter().take(5).map(|r| g(r, "name")).collect()),
        ),
    ])))
}
