//! The `/api/resources…` routes (research/fusion-plan-2026-12-02.md §10), behind the API's guard as every route is:
//! listed in rust/app's rust-anything.json (so wired, and known for 405s) and answered by [`route`], which the app
//! adds with `fusion_reads::api::add_handler`. Errors are the API's: ValueError 400, KeyError and LookupError 404.
//!
//! `POST /api/resources/scan` comes with the scanner (unit P10).

use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::activity::Entry;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::Py;

use crate::derived::DerivedStore;
use crate::highlights;
use crate::model::{Kind, Origin, Ref};
use crate::read::{self, Cursor, DEFAULT_LIMIT, Filter};

pub const ROUTES: [&str; 35] = [
    "GET /api/resources",
    "GET /api/resources/frames",
    "GET /api/resources/{id}/frames",
    "GET /api/resources/results",
    "POST /api/resources/find",
    "GET /api/resources/{id}/analysis",
    "GET /api/resources/{id}/objects",
    "GET /api/resources/objects",
    "GET /api/resources/kinds",
    "GET /api/resources/search",
    "GET /api/resources/{id}",
    "GET /api/resources/{id}/derivatives",
    "GET /api/resources/{id}/derivatives/{did}/file",
    "DELETE /api/resources/{id}/derivatives/{did}",
    "GET /api/resources/{id}/file",
    "GET /api/resources/{id}/stream/{part}",
    "GET /api/resources/{id}/parts",
    "POST /api/resources/collect",
    "GET /api/resources/collections/{id}",
    "GET /api/resources/{id}/people",
    "PUT /api/resources/{id}/people",
    "GET /api/people/{name}/resources",
    "GET /api/resources/{id}/reader",
    "POST /api/resources/names",
    "GET /api/changes",
    "GET /api/languages",
    "POST /api/languages/detect",
    "GET /api/resources/{id}/highlights",
    "POST /api/resources/{id}/highlights",
    "GET /api/resource-highlights/{id}",
    "PATCH /api/resource-highlights/{id}",
    "DELETE /api/resource-highlights/{id}",
    "POST /api/resource-highlights/{id}/comments",
    "PATCH /api/resource-comments/{id}",
    "DELETE /api/resource-comments/{id}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn people_reply(people: Vec<Py>) -> Py {
    fusion_reads::py::dict([("people", Py::List(people))])
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

fn limit(req: &Request) -> Result<i64> {
    req.int_query("limit", DEFAULT_LIMIT)
}

fn offset(req: &Request) -> Result<i64> {
    req.int_query("offset", 0)
}

fn flag(req: &Request, k: &str) -> bool {
    req.q_given(k)
        .is_some_and(|v| ["1", "true", "yes", "on"].contains(&pycompat::lower(v).as_str()))
}

/// A comma-separated list of names (`kind=image,document`), each one of `all`.
fn names<T: Copy>(
    req: &Request,
    k: &str,
    all: &[T],
    parse: fn(&str) -> Option<T>,
    show: fn(T) -> &'static str,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for word in req.q_given(k).unwrap_or_default().split(',') {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        match parse(word) {
            Some(x) => out.push(x),
            None => {
                let known: Vec<&str> = all.iter().map(|x| show(*x)).collect();
                return Err(value_error(format!(
                    "{k}: one of {}, not {}",
                    known.join(", "),
                    pycompat::str_repr(word)
                )));
            }
        }
    }
    Ok(out)
}

/// The display threshold asked for (0..1; a percentage over 1), else the default.
fn threshold(req: &Request) -> Result<f64> {
    match req.q_given("threshold") {
        None => Ok(crate::results::DEFAULT_THRESHOLD),
        Some(t) => {
            let n: f64 = t
                .trim()
                .parse()
                .map_err(|_| value_error("threshold: a number from 0 to 1"))?;
            Ok(if n > 1.0 { n / 100.0 } else { n }.clamp(0.0, 1.0))
        }
    }
}

/// `language=ur,en-GB`: BCP-47 ranges (ADR-121); any label Fusion knows (`english`, `roman-urdu`) is taken too.
fn languages(req: &Request) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for word in req.q_given("language").unwrap_or_default().split(',') {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        match fusion_reads::lang::tag(word) {
            Some(t) => out.push(t),
            None => {
                return Err(value_error(format!(
                    "language: a language tag such as en, ur or ur-Latn, not {}",
                    pycompat::str_repr(word)
                )));
            }
        }
    }
    Ok(out)
}

/// The `limit` of a POST's body (default `default`, at most 5000).
fn body_limit(req: &Request, default: i64) -> Result<i64> {
    let d = if req.body.is_empty() {
        pycompat::Dict::new()
    } else {
        req.json()?
    };
    Ok(match d.get_str("limit") {
        Some(v) => fusion_reads::db::i(v).unwrap_or(default),
        None => default,
    }
    .clamp(1, 5000))
}

fn kinds(req: &Request) -> Result<Vec<Kind>> {
    names(req, "kind", &Kind::ALL, Kind::parse, Kind::as_str)
}

/// A highlight as a change left it, once the activity list and the pages showing it have heard.
fn highlight_changed(api: &Api, st: &Arc<fusion_catalogue::Store>, what: &str, h: Py) -> Reply {
    let (of, id) = match &h {
        Py::Dict(d) => (db::at(d, "ref").clone(), db::at(d, "id").clone()),
        _ => (Py::None, Py::None),
    };
    api.log(
        st,
        Entry::new("edit").detail(fusion_reads::py::dict([
            ("what", Py::Str(what.into())),
            ("resource", of.clone()),
        ])),
    );
    api.publish(&fusion_reads::py::dict([
        ("type", Py::Str("highlights".into())),
        ("ref", of),
        ("id", id),
    ]));
    Reply::ok(h)
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    match route {
        "GET /api/resources" => {
            let f = Filter {
                kinds: kinds(req)?,
                origins: names(req, "origin", &Origin::ALL, Origin::parse, Origin::as_str)?,
                parts: flag(req, "parts"),
                languages: languages(req)?,
            };
            let after = req.q_given("after").map(Cursor::parse).transpose()?;
            Ok(Reply::ok(read::list(&st, &f, limit(req)?, after.as_ref())?))
        }
        "GET /api/changes" => Ok(Reply::ok(crate::changes::since(
            &st,
            req.q_given("after").unwrap_or_default(),
            req.int_query("limit", 200)?,
        )?)),
        "GET /api/resources/kinds" => Ok(Reply::ok(read::kinds(&st)?)),
        "GET /api/resources/search" => {
            let q = req.q("q").unwrap_or_default();
            Ok(Reply::ok(read::search_in(
                &st,
                q,
                &kinds(req)?,
                &languages(req)?,
                limit(req)?,
            )?))
        }
        "GET /api/resources/results" => {
            let of = req.q_given("of").map(Ref::parse).transpose()?;
            Ok(Reply::ok(crate::results::search(
                &st,
                req.q("q").unwrap_or_default(),
                of,
                threshold(req)?,
                limit(req)?,
            )?))
        }
        "GET /api/resources/{id}/analysis" => Ok(Reply::ok(crate::results::analysis(
            &st,
            Ref::parse(req.param("id"))?,
            threshold(req)?,
        )?)),
        "GET /api/resources/{id}/objects" => Ok(Reply::ok(crate::objects::of(
            &st,
            Ref::parse(req.param("id"))?,
        )?)),
        "GET /api/resources/objects" => Ok(Reply::ok(crate::objects::elsewhere(
            &st,
            req.q("label").unwrap_or_default(),
            req.q_given("not").map(Ref::parse).transpose()?,
            req.int_query("limit", crate::objects::ELSEWHERE)?,
        )?)),
        "POST /api/resources/find" => {
            let d = req.json()?;
            let path = match d.get_str("path") {
                Some(Py::Str(p)) if !p.trim().is_empty() => p.trim().to_string(),
                _ => return Err(value_error("path: the file's full path")),
            };
            let add = d.get_str("add").is_some_and(Py::truthy);
            Ok(Reply::ok(crate::model::find_path(&st, &path, add)?))
        }
        "GET /api/resources/{id}/reader" => Ok(Reply::ok(crate::reader::reader(
            &st,
            Ref::parse(req.param("id"))?,
            offset(req)?,
            req.int_query("limit", crate::reader::MAX_PIECES)?,
        )?)),
        "POST /api/resources/names" => Ok(Reply::ok(crate::reader::graph_backfill(
            &st,
            body_limit(req, 200)?,
        )?)),
        "GET /api/languages" => Ok(Reply::ok(crate::language::languages(&st)?)),
        "POST /api/languages/detect" => Ok(Reply::ok(crate::language::backfill(
            &st,
            body_limit(req, 500)?,
        )?)),
        "GET /api/resources/{id}/highlights" => {
            let all = highlights::list(&st, Ref::parse(req.param("id"))?)?;
            Ok(Reply::ok(fusion_reads::py::dict([(
                "highlights",
                Py::List(all),
            )])))
        }
        "POST /api/resources/{id}/highlights" => {
            let r = Ref::parse(req.param("id"))?;
            let h = highlights::add(&st, r, &req.json()?)?;
            Ok(highlight_changed(api, &st, "highlight", h))
        }
        "GET /api/resource-highlights/{id}" => {
            Ok(Reply::ok(highlights::get(&st, req.int_param("id")?)?))
        }
        "PATCH /api/resource-highlights/{id}" => {
            let h = highlights::recolor(&st, req.int_param("id")?, &req.json()?)?;
            Ok(highlight_changed(api, &st, "highlight", h))
        }
        "DELETE /api/resource-highlights/{id}" => {
            let h = highlights::remove(&st, req.int_param("id")?)?;
            Ok(highlight_changed(api, &st, "highlight removed", h))
        }
        "POST /api/resource-highlights/{id}/comments" => {
            let h = highlights::comment(&st, req.int_param("id")?, &req.json()?)?;
            Ok(highlight_changed(api, &st, "comment", h))
        }
        "PATCH /api/resource-comments/{id}" => {
            let h = highlights::comment_edit(&st, req.int_param("id")?, &req.json()?)?;
            Ok(highlight_changed(api, &st, "comment", h))
        }
        "DELETE /api/resource-comments/{id}" => {
            let h = highlights::comment_remove(&st, req.int_param("id")?)?;
            Ok(highlight_changed(api, &st, "comment removed", h))
        }
        "GET /api/resources/{id}" => Ok(Reply::ok(read::get(&st, Ref::parse(req.param("id"))?)?)),
        "GET /api/resources/{id}/derivatives" => {
            let r = Ref::parse(req.param("id"))?;
            Ok(Reply::ok(read::derivatives(
                &st,
                r,
                req.q_given("kind"),
                offset(req)?,
                limit(req)?,
            )?))
        }
        "DELETE /api/resources/{id}/derivatives/{did}" => {
            let r = Ref::parse(req.param("id"))?;
            let store = DerivedStore::for_home(&fusion_reads::api::home(api), &api.env);
            Ok(Reply::ok(read::delete_copy(
                &st,
                &store,
                r,
                req.int_param("did")?,
            )?))
        }
        "GET /api/resources/{id}/derivatives/{did}/file" => {
            let r = Ref::parse(req.param("id"))?;
            let did = req.int_param("did")?;
            let home = fusion_reads::api::home(api);
            let store = DerivedStore::for_home(&home, &api.env);
            let cfg = api.cfg()?;
            // a file moved to the default store streams from there (rclone serve: its cache keeps what's read)
            let away = |p: &std::path::Path| Ok(fusion_reads::budget::remote_of(p).is_some());
            let (path, mime) = read::derivative_file(&st, &store, r, did, &away)?;
            if let Some(uri) = fusion_reads::budget::remote_of(&path) {
                // (in a locked archive the copy there may be a locked one, which only this computer opens)
                if fusion_crypt::door::has_key() {
                    fusion_reads::budget::ensure_api(api, &path)?;
                    let headers = mime
                        .map(|m| vec![("Content-Type".to_string(), m)])
                        .unwrap_or_default();
                    return Ok(Reply::File { path, headers });
                }
                return fusion_reads::files_api::stream_remote(api, &cfg, req, &uri);
            }
            let headers = mime
                .map(|m| vec![("Content-Type".to_string(), m)])
                .unwrap_or_default();
            Ok(Reply::File { path, headers })
        }
        "GET /api/resources/frames" => Ok(Reply::ok(read::person_frames(
            &st,
            req.q("person").unwrap_or_default(),
            offset(req)?,
            limit(req)?,
        )?)),
        "GET /api/resources/{id}/frames" => {
            let r = Ref::parse(req.param("id"))?;
            Ok(Reply::ok(read::frames(&st, r, offset(req)?, limit(req)?)?))
        }
        "GET /api/resources/{id}/file" => resource_file(api, &st, req),
        "GET /api/resources/{id}/stream/{part}" => resource_stream(api, &st, req),
        "GET /api/resources/{id}/parts" => {
            let r = Ref::parse(req.param("id"))?;
            Ok(Reply::ok(read::parts(&st, r, offset(req)?, limit(req)?)?))
        }
        "POST /api/resources/collect" => {
            let d = req.json()?;
            let which = d
                .get_str("collection")
                .filter(|v| db::given(Some(v)))
                .ok_or_else(|| value_error("collection: its id or name"))?;
            let cid = fusion_reads::collect::resolve(&st, which)?;
            let action = match d.get_str("action") {
                None | Some(Py::None) => "add".to_string(),
                Some(v) => v.to_str(),
            };
            let refs = fusion_reads::py::iter_or_empty(d.get_str("resources"))?
                .iter()
                .map(Ref::of_py)
                .collect::<Result<Vec<Ref>>>()?;
            if refs.is_empty() {
                return Err(value_error(
                    "resources: the ones to take (x<id> for a resource, m<id> for a recording)",
                ));
            }
            let mut out = read::collect(&st, cid, &action, &refs)?;
            api.log(
                &st,
                Entry::new("collection")
                    .collection(cid)
                    .detail(fusion_reads::py::dict([
                        ("did", Py::Str(action)),
                        ("count", Py::Int((refs.len() as i64).into())),
                    ])),
            );
            fusion_reads::py::set(
                &mut out,
                "collection",
                Py::Dict(fusion_reads::collect::get(&st, cid)?),
            );
            Ok(Reply::ok(out))
        }
        "GET /api/resources/collections/{id}" => {
            let cid = fusion_reads::collect::resolve(&st, &Py::Str(req.param("id").to_string()))?;
            Ok(Reply::ok(read::members(
                &st,
                cid,
                flag(req, "excluded"),
                offset(req)?,
                limit(req)?,
            )?))
        }
        "GET /api/resources/{id}/people" => {
            let r = Ref::parse(req.param("id"))?;
            Ok(Reply::ok(people_reply(crate::people::of_resource(&st, r)?)))
        }
        "PUT /api/resources/{id}/people" => {
            let r = Ref::parse(req.param("id"))?;
            let d = req.json()?;
            let names = match d.get_str("people") {
                Some(Py::List(l)) => l
                    .iter()
                    .map(|v| match v {
                        Py::Str(t) => Ok(t.clone()),
                        _ => Err(value_error("people: the people's names, as text")),
                    })
                    .collect::<Result<Vec<String>>>()?,
                _ => return Err(value_error("people: a list of the people's names")),
            };
            let now = crate::people::set(&st, r, &names, "you")?;
            api.log(
                &st,
                Entry::new("people").detail(fusion_reads::py::dict([
                    ("resource", Py::Str(r.to_string())),
                    ("count", Py::Int((now.len() as i64).into())),
                ])),
            );
            Ok(Reply::ok(people_reply(now)))
        }
        "GET /api/people/{name}/resources" => {
            let kind = req.q("kind").map(str::trim).filter(|k| !k.is_empty());
            if let Some(k) = kind
                && Kind::parse(k).is_none()
            {
                return Err(value_error(format!(
                    "kind: one of {}",
                    Kind::ALL
                        .iter()
                        .map(|k| k.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            Ok(Reply::ok(crate::people::of_person(
                &st,
                req.param("name"),
                kind,
                limit(req)?,
            )?))
        }
        _ => Err(PyError::new("LookupError", format!("no route {route}"))),
    }
}

/// `GET /api/resources/{id}/stream/{part}`: a video in pieces (HLS, `fusion_reads::pieces`), for a slow way here or a
/// format the browser doesn't play.
fn resource_stream(
    api: &Arc<Api>,
    st: &Arc<fusion_catalogue::Store>,
    req: &Request,
) -> Result<Reply> {
    let r = Ref::parse(req.param("id"))?;
    let here = crate::schema::here(st)?;
    let found = read::resolve(st, &here, r)?;
    let part = req.param("part");
    if let Some(mid) = found.media_id {
        return Ok(Reply::Raw {
            status: 307,
            headers: vec![(
                "Location".into(),
                format!("/media/{mid}/stream/{}", fusion_reads::storage::quote(part)),
            )],
            body: Vec::new(),
        });
    }
    let path = match found.resource_id {
        Some(rid) => db::scalar(
            st,
            "SELECT path FROM resources WHERE id = ? AND (kind = 'video' OR mime LIKE 'video/%')",
            &[fusion_reads::py::int(rid)],
        )?,
        None => Py::None,
    };
    match path {
        Py::Str(p) if !p.is_empty() => {
            fusion_reads::files_api::stream_file(api, &p, part, &str::to_string)
        }
        _ => Err(db::key_error("no such video")),
    }
}

/// `GET /api/resources/{id}/file`: a resource's own file, streamed: a recording's sound through `/api/files/{id}/
/// audio` (its local copy, or its remote through rclone serve); a file here as it is (byte ranges); one on a remote
/// (`remote:path`) through rclone serve, whose cache keeps what was read within the local storage limit.
fn resource_file(
    api: &Arc<Api>,
    st: &Arc<fusion_catalogue::Store>,
    req: &Request,
) -> Result<Reply> {
    let r = Ref::parse(req.param("id"))?;
    let here = crate::schema::here(st)?;
    let found = read::resolve(st, &here, r)?;
    if let Some(mid) = found.media_id {
        return Ok(Reply::Raw {
            status: 307,
            headers: vec![("Location".into(), format!("/api/files/{mid}/audio"))],
            body: Vec::new(),
        });
    }
    let Some(rid) = found.resource_id else {
        return Err(db::key_error("no such resource"));
    };
    let row = db::one(
        st,
        "SELECT path, mime, name FROM resources WHERE id = ?",
        &[fusion_reads::py::int(rid)],
    )?
    .ok_or_else(|| db::key_error("no such resource"))?;
    let path = match db::at(&row, "path") {
        Py::Str(p) if !p.is_empty() => p.clone(),
        _ => {
            return Err(db::key_error(
                "this resource has no file of its own (a part, or a page by its address)",
            ));
        }
    };
    let mut headers = vec![("Cache-Control".to_string(), "private".to_string())];
    if let Py::Str(m) = db::at(&row, "mime")
        && !m.is_empty()
    {
        headers.push(("Content-Type".into(), m.clone()));
    }
    let local = std::path::PathBuf::from(&path);
    if local.is_file() {
        return Ok(Reply::File {
            path: local,
            headers,
        });
    }
    if fusion_reads::storage::is_remote(&path, None) {
        let cfg = api.cfg()?;
        return fusion_reads::files_api::stream_remote(api, &cfg, req, &path);
    }
    Err(db::key_error(
        "its file isn't there any more (moved, or its volume isn't mounted)",
    ))
}
