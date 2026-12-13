//! The API for notifications (pytts/web/notify_api.py): the bell's list, marking read and clearing, the
//! settings (kinds, collections, watched folders, quiet hours, grouping, voices to follow, low space),
//! pop-ups for the desktop app and the browser, and a test one.

use std::sync::Arc;

use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::notify::{self as N, Notifier};
use crate::py::{dict, list, s};

pub const ROUTES: [&str; 7] = [
    "GET /api/notifications",
    "POST /api/notifications/read",
    "POST /api/notifications/dismiss",
    "GET /api/notifications/settings",
    "PUT /api/notifications/settings",
    "GET /api/notifications/popups",
    "POST /api/notifications/test",
];

pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let Some(n) = N::get(api) else {
        return Some(Ok(text_reply(
            503,
            "text/plain; charset=utf-8",
            "notifications are starting",
        )));
    };
    Some(match route {
        "GET /api/notifications" => listing(&n, req),
        "POST /api/notifications/read" => read(&n, req),
        "POST /api/notifications/dismiss" => dismiss(&n, req),
        "GET /api/notifications/settings" => Ok(Reply::ok(settings_view(&n))),
        "PUT /api/notifications/settings" => put_settings(&n, req),
        "GET /api/notifications/popups" => popups(&n, req),
        _ => Ok(Reply::ok(dict([("note", n.test().unwrap_or(Py::None))]))),
    })
}

fn text_reply(status: u16, content_type: &str, body: &str) -> Reply {
    Reply::Raw {
        status,
        headers: vec![("Content-Type".into(), content_type.into())],
        body: body.as_bytes().to_vec(),
    }
}

fn error(status: u16, message: &str) -> Reply {
    Reply::Json {
        status,
        body: dict([("error", s(message))]),
    }
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes"))
}

/// `?limit=50&before=<id>&unread=1`: the newest first.
fn listing(n: &Notifier, req: &Request) -> Result<Reply> {
    let limit = match req.q("limit").filter(|v| !v.is_empty()) {
        Some(v) => crate::api::to_int(v),
        None => Ok(50),
    };
    let before = match req.q("before").filter(|v| !v.is_empty()) {
        Some(v) => crate::api::to_int(v).map(Some),
        None => Ok(None),
    };
    let (Ok(limit), Ok(before)) = (limit, before) else {
        return Ok(error(400, "limit and before are numbers"));
    };
    Ok(Reply::ok(n.listing(limit, before, yes(req.q("unread")))))
}

/// The body and its `ids` (a list of numbers), or the answer to send instead.
fn ids(req: &Request) -> Result<std::result::Result<(Dict, Vec<i64>), Reply>> {
    let data = req.json()?;
    let given = data.get_str("ids").cloned().unwrap_or(Py::None);
    let items = if given.truthy() {
        match given {
            Py::List(items) => Some(items),
            _ => None,
        }
    } else {
        Some(Vec::new())
    };
    let numbers: Option<Vec<i64>> = items.and_then(|items| {
        items
            .iter()
            .map(|i| match i {
                Py::Int(_) => crate::py::py_int(i).ok(),
                _ => None,
            })
            .collect()
    });
    Ok(match numbers {
        Some(ids) => Ok((data, ids)),
        None => Err(text_reply(
            400,
            "application/json; charset=utf-8",
            r#"{"error": "ids: a list of numbers"}"#,
        )),
    })
}

/// `{ids: [...]}` or `{all: true}`: read.
fn read(n: &Notifier, req: &Request) -> Result<Reply> {
    let (data, ids) = match ids(req)? {
        Ok(v) => v,
        Err(reply) => return Ok(reply),
    };
    let everything = data.get_str("all").is_some_and(Py::truthy);
    let count = n.mark_read(&ids, everything);
    Ok(Reply::ok(dict([
        ("read", crate::py::int(count)),
        ("unread", crate::py::int(n.unread())),
    ])))
}

/// `{ids: [...]}` or `{read: true}` (every one already read): gone from the bell.
fn dismiss(n: &Notifier, req: &Request) -> Result<Reply> {
    let (data, ids) = match ids(req)? {
        Ok(v) => v,
        Err(reply) => return Ok(reply),
    };
    let read = data.get_str("read").is_some_and(Py::truthy);
    let count = n.dismiss(&ids, read);
    Ok(Reply::ok(dict([
        ("dismissed", crate::py::int(count)),
        ("unread", crate::py::int(n.unread())),
    ])))
}

fn settings_view(n: &Notifier) -> Py {
    let settings = n.settings();
    let mut out = settings.clone();
    let info: Vec<Py> = N::KINDS
        .iter()
        .map(|(k, label, help, default)| {
            dict([
                ("kind", s(*k)),
                ("label", s(*label)),
                ("help", s(*help)),
                ("default", s(*default)),
            ])
        })
        .collect();
    out.insert(s("kinds_info"), list(info));
    out.insert(s("levels"), list(N::LEVELS.iter().map(|l| s(*l)).collect()));
    out.insert(
        s("folder_kinds"),
        list(N::FOLDER_KINDS.iter().map(|l| s(*l)).collect()),
    );
    out.insert(
        s("collection_kinds"),
        list(N::COLLECTION_KINDS.iter().map(|l| s(*l)).collect()),
    );
    out.insert(s("quiet_now"), Py::Bool(N::quiet_now(&settings, None)));
    Py::Dict(out)
}

fn merged_dict(now: Option<&Py>, given: &Dict) -> Dict {
    let mut out = match now {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    };
    for (k, v) in given.iter() {
        out.insert(k.clone(), v.clone());
    }
    out
}

fn is_level(v: &Py) -> bool {
    matches!(v, Py::Str(t) if N::LEVELS.contains(&t.as_str()))
}

fn is_default(v: &Py) -> bool {
    matches!(v, Py::None) || matches!(v, Py::Str(t) if t == "default")
}

/// The whole settings, or a part: `{kinds: {...}}` changes those kinds and leaves the rest;
/// `{collections: {id: level|null}}` and `{folders: {path: level|null}}` set or (null, "default") drop
/// one.
fn put_settings(n: &Notifier, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let now = n.settings();
    let mut merged = now.clone();
    if let Some(Py::Dict(kinds)) = data.get_str("kinds") {
        merged.insert(
            s("kinds"),
            Py::Dict(merged_dict(now.get_str("kinds"), kinds)),
        );
    }
    if let Some(Py::Dict(quiet)) = data.get_str("quiet") {
        merged.insert(
            s("quiet"),
            Py::Dict(merged_dict(now.get_str("quiet"), quiet)),
        );
    }
    for scope in ["collections", "folders"] {
        if let Some(Py::Dict(given)) = data.get_str(scope) {
            let mut d = match now.get_str(scope) {
                Some(Py::Dict(d)) => d.clone(),
                _ => Dict::new(),
            };
            for (k, v) in given.iter() {
                let key = k.to_str();
                if is_default(v) {
                    d.remove_str(&key);
                } else {
                    d.insert(s(key), v.clone());
                }
            }
            merged.insert(s(scope), Py::Dict(d));
        }
    }
    for k in ["group_minutes", "voices", "low_disk_gb"] {
        if let Some(v) = data.get_str(k) {
            merged.insert(s(k), v.clone());
        }
    }
    let mut bad: Vec<String> = Vec::new();
    if let Some(Py::Dict(kinds)) = data.get_str("kinds") {
        for (k, v) in kinds.iter() {
            let known = matches!(k, Py::Str(t) if N::KINDS.iter().any(|(kind, ..)| kind == t));
            if !known || !is_level(v) {
                bad.push(format!("{}: {}", k.to_str(), v.repr()));
            }
        }
    }
    for scope in ["collections", "folders"] {
        if let Some(Py::Dict(given)) = data.get_str(scope) {
            for (k, v) in given.iter() {
                if !(is_default(v) || is_level(v)) {
                    bad.push(format!("{scope} {}: {}", k.to_str(), v.repr()));
                }
            }
        }
    }
    if !bad.is_empty() {
        bad.truncate(5);
        return Ok(Reply::Json {
            status: 400,
            body: dict([
                (
                    "error",
                    s(format!("not a kind or level: {}", bad.join(", "))),
                ),
                ("levels", list(N::LEVELS.iter().map(|l| s(*l)).collect())),
            ]),
        });
    }
    n.save(&Py::Dict(merged))
        .map_err(|e| fusion_config::PyError::new("OSError", e.to_string()))?;
    Ok(Reply::ok(settings_view(n)))
}

/// `?after=<seq>&desktop=1`: pop-ups since then (the desktop app asks every few seconds and shows them;
/// while it does, the browser leaves them to it).
fn popups(n: &Notifier, req: &Request) -> Result<Reply> {
    let after = match req.q("after").filter(|v| !v.is_empty()) {
        Some(v) => crate::api::to_int(v),
        None => Ok(0),
    };
    let Ok(after) = after else {
        return Ok(error(400, "after is a number"));
    };
    Ok(Reply::ok(n.popups(after, yes(req.q("desktop")))))
}
