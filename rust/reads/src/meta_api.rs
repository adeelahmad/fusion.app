//! pytts/web/meta_api.py: what you add to recordings: fields and their definitions (recordings,
//! and the other kinds through fieldsets), field values, a recording's metadata (one or many at
//! once), notes and highlights.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request, to_int};
use crate::db::{self, at, set};
use crate::py::{dict, int, s, str_or_empty};
use crate::{fieldsets as FS, metadata as MD};

pub const ROUTES: [&str; 18] = [
    "GET /api/fields",
    "POST /api/fields",
    "PATCH /api/fields/{id}",
    "DELETE /api/fields/{id}",
    "PATCH /api/field-defs/{id}",
    "DELETE /api/field-defs/{id}",
    "GET /api/field-values",
    "PUT /api/field-values",
    "GET /api/files/{id}/meta",
    "PATCH /api/files/{id}/meta",
    "POST /api/meta",
    "GET /api/files/{id}/notes",
    "POST /api/files/{id}/notes",
    "PATCH /api/notes/{nid}",
    "DELETE /api/notes/{nid}",
    "GET /api/files/{id}/highlights",
    "POST /api/files/{id}/highlights",
    "PATCH /api/highlights/{hid}",
];

/// Also answered here (the array above stays a size the compiler counts).
pub const MORE_ROUTES: [&str; 11] = [
    "DELETE /api/highlights/{hid}",
    "GET /api/files/{id}/lines",
    "GET /api/pages/{target}",
    "PUT /api/pages/{target}",
    "GET /api/page-blobs",
    "GET /api/page-blobs/{key}",
    "PUT /api/page-blobs/{key}",
    "DELETE /api/page-blobs/{key}",
    "GET /api/files/{id}/iiif",
    "GET /api/collections/{id}/iiif",
    "GET /iiif/{id}/manifest",
];

/// `_read(request, limit)`: the body, up to `limit` bytes.
pub(crate) fn read_limited(req: &Request, limit: usize) -> Result<&[u8]> {
    if req.body.len() > limit {
        return Err(db::value_error(format!(
            "too big: at most {} MB",
            limit / (1024 * 1024)
        )));
    }
    Ok(&req.body)
}

fn ld_json(doc: &Py, extra: Vec<(String, String)>) -> Reply {
    let mut headers = vec![(
        "Content-Type".to_string(),
        "application/ld+json; charset=utf-8".to_string(),
    )];
    headers.extend(extra);
    Reply::Raw {
        status: 200,
        headers,
        body: crate::iiif::text(doc).into_bytes(),
    }
}

fn dicts(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

fn py_err(e: String) -> PyError {
    for kind in ["ValueError", "TypeError", "OverflowError"] {
        if let Some(m) = e.strip_prefix(kind).and_then(|m| m.strip_prefix(": ")) {
            return PyError::new(kind, m);
        }
    }
    PyError::new("ValueError", e)
}

/// `{k: d[k] for k in keys if k in d}`.
fn pick(d: &Dict, keys: &[&str]) -> Dict {
    let mut out = Dict::new();
    for k in keys {
        if let Some(v) = d.get_str(k) {
            set(&mut out, k, v.clone());
        }
    }
    out
}

/// `str(d.get(a) or d.get(b) or "")`.
fn either(d: &Dict, a: &str, b: &str) -> String {
    let x = at(d, a);
    if x.truthy() {
        return x.to_str();
    }
    str_or_empty(at(d, b))
}

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    let r = match route {
        "GET /api/fields" => fields(st, req),
        "POST /api/fields" => add_field(api, st, req),
        "PATCH /api/fields/{id}" => (|| {
            let d = req.json()?;
            let kw = pick(&d, &["label", "type", "options", "help", "position"]);
            Ok(Reply::ok(MD::update_field(st, req.int_param("id")?, &kw)?))
        })(),
        "DELETE /api/fields/{id}" => (|| {
            let n = MD::delete_field(st, req.int_param("id")?)?;
            Ok(Reply::ok(dict([("removed_values", n)])))
        })(),
        "PATCH /api/field-defs/{id}" => (|| {
            let d = req.json()?;
            let kw = pick(&d, &["label", "type", "options", "help", "position"]);
            Ok(Reply::ok(FS::update_def(st, req.int_param("id")?, &kw)?))
        })(),
        "DELETE /api/field-defs/{id}" => (|| {
            let n = FS::delete_def(st, req.int_param("id")?)?;
            Ok(Reply::ok(dict([("removed_values", n)])))
        })(),
        "GET /api/field-values" => {
            (|| Ok(Reply::ok(FS::get(st, req.q("target").unwrap_or(""))?)))()
        }
        "PUT /api/field-values" => (|| {
            let d = req.json()?;
            let target = str_or_empty(at(&d, "target"));
            let changes = match d.get_str("changes").filter(|c| c.truthy()) {
                Some(c) => c.clone(),
                None => Py::Dict(Dict::new()),
            };
            let out = FS::put(st, &target, &changes)?;
            let names: Vec<Py> = match crate::py::get(&out, "fields") {
                Some(Py::Dict(f)) => f.iter().map(|(k, _)| k.clone()).collect(),
                Some(Py::List(l)) => l.clone(),
                _ => Vec::new(),
            };
            api.log(
                st,
                Entry::new("edit").detail(dict([
                    ("fields", Py::List(names)),
                    ("target", at(&d, "target").clone()),
                ])),
            );
            Ok(Reply::ok(out))
        })(),
        "GET /api/files/{id}/meta" => (|| {
            let mid = req.int_param("id")?;
            let Some(mut m) = db::one(
                st,
                "SELECT id, name, title, description, notes, dated, date_set FROM media WHERE id = ?",
                &[int(mid)],
            )?
            else {
                return Err(db::key_error("no such recording"));
            };
            set(&mut m, "fields", dicts(MD::values(st, mid)?));
            set(&mut m, "notes_list", dicts(MD::notes(st, mid)?));
            Ok(Reply::ok(Py::Dict(m)))
        })(),
        "PATCH /api/files/{id}/meta" => (|| {
            let mid = req.int_param("id")?;
            let d = req.json()?;
            let out = apply(st, &[mid], &d)?;
            let mut changed: Vec<String> = Vec::new();
            if let Some(Py::List(l)) =
                crate::py::get(&out, "metadata").and_then(|m| crate::py::get(m, "changed"))
            {
                changed.extend(l.iter().map(Py::to_str));
            }
            match crate::py::get(&out, "fields").and_then(|f| crate::py::get(f, "fields")) {
                Some(Py::Dict(f)) => changed.extend(f.iter().map(|(k, _)| k.to_str())),
                Some(Py::List(l)) => changed.extend(l.iter().map(Py::to_str)),
                _ => {}
            }
            changed.sort();
            api.log(
                st,
                Entry::new("edit").media(mid).detail(dict([
                    ("what", s("metadata")),
                    ("changed", crate::py::strs(&changed)),
                ])),
            );
            Ok(Reply::ok(out))
        })(),
        "POST /api/meta" => (|| {
            let d = req.json()?;
            let ids = crate::archive_api::ids_of(st, &d, 20_000)?;
            let out = apply(st, &ids, &d)?;
            api.log(
                st,
                Entry::new("edit").many(ids.clone()).detail(dict([
                    ("what", s("metadata")),
                    ("count", int(ids.len() as i64)),
                ])),
            );
            let mut o = match out {
                Py::Dict(o) => o,
                _ => Dict::new(),
            };
            set(&mut o, "count", int(ids.len() as i64));
            Ok(Reply::ok(Py::Dict(o)))
        })(),
        "GET /api/files/{id}/notes" => {
            (|| Ok(Reply::ok(dicts(MD::notes(st, req.int_param("id")?)?))))()
        }
        "POST /api/files/{id}/notes" => add_note(api, st, req),
        "PATCH /api/notes/{nid}" => (|| {
            let d = req.json()?;
            MD::edit_note(st, req.int_param("nid")?, &str_or_empty(at(&d, "text")))?;
            Ok(Reply::done())
        })(),
        "DELETE /api/notes/{nid}" => (|| {
            MD::delete_note(st, req.int_param("nid")?)?;
            Ok(Reply::done())
        })(),
        "GET /api/files/{id}/highlights" => {
            (|| Ok(Reply::ok(dicts(MD::highlights(st, req.int_param("id")?)?))))()
        }
        "POST /api/files/{id}/highlights" => add_highlight(api, st, req),
        "PATCH /api/highlights/{hid}" => (|| {
            let d = req.json()?;
            let mid = MD::set_highlight(st, req.int_param("hid")?, &str_or_empty(at(&d, "color")))?;
            Ok(Reply::ok(dict([(
                "highlights",
                dicts(MD::highlights(st, mid)?),
            )])))
        })(),
        "DELETE /api/highlights/{hid}" => (|| {
            let mid = MD::delete_highlight(st, req.int_param("hid")?)?;
            api.log(
                st,
                Entry::new("edit")
                    .media(mid)
                    .detail(dict([("what", s("highlight removed"))])),
            );
            Ok(Reply::ok(dict([
                ("highlights", dicts(MD::highlights(st, mid)?)),
                ("notes", dicts(MD::notes(st, mid)?)),
            ])))
        })(),
        "GET /api/files/{id}/lines" => (|| {
            let mid = req.int_param("id")?;
            Ok(Reply::ok(crate::lines::analyse(
                st,
                mid,
                &crate::api::home(api),
            )?))
        })(),
        "GET /api/pages/{target}" => {
            (|| Ok(Reply::ok(crate::pages::get(st, req.param("target"))?)))()
        }
        "PUT /api/pages/{target}" => (|| {
            let raw = read_limited(req, crate::pages::MAX_STATE * 2)?;
            let text = if raw.is_empty() {
                "{}"
            } else {
                std::str::from_utf8(raw).map_err(|_| db::value_error("expected a JSON body"))?
            };
            let d = match pycompat::json_loads(text) {
                Ok(Py::Dict(d)) => d,
                Ok(_) => return Err(db::value_error("expected a JSON object")),
                Err(_) => return Err(db::value_error("expected a JSON body")),
            };
            let get = |k: &str| d.get_str(k).cloned();
            let ch = crate::pages::Changes {
                state: get("state"),
                text: get("text"),
                title: get("title"),
                mode: get("mode"),
                links: get("links"),
            };
            Ok(Reply::ok(crate::pages::put(st, req.param("target"), &ch)?))
        })(),
        "GET /api/page-blobs" => (|| {
            Ok(Reply::ok(dict([(
                "keys",
                Py::List(crate::pages::blob_keys(st)?),
            )])))
        })(),
        "GET /api/page-blobs/{key}" => (|| {
            let Some(b) = crate::pages::get_blob(st, req.param("key"))? else {
                return Err(db::key_error("no such attachment"));
            };
            let mime = str_or_empty(at(&b, "mime"));
            let body = match at(&b, "data") {
                Py::Bytes(x) => x.clone(),
                other => other.to_str().into_bytes(),
            };
            Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    (
                        "Content-Type".into(),
                        if mime.is_empty() {
                            "application/octet-stream".into()
                        } else {
                            mime
                        },
                    ),
                    (
                        "Cache-Control".into(),
                        "private, max-age=31536000, immutable".into(),
                    ),
                    // (a picture off the web can be an SVG with a script in it: opened by itself, it runs nothing)
                    ("Content-Security-Policy".into(), "sandbox".into()),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                ],
                body,
            })
        })(),
        "PUT /api/page-blobs/{key}" => (|| {
            let data = read_limited(req, crate::pages::MAX_BLOB)?;
            let mime = req
                .header("content-type")
                .unwrap_or("application/octet-stream");
            let key = crate::pages::put_blob(st, req.param("key"), data, mime)?;
            Ok(Reply::ok(dict([
                ("key", s(key)),
                ("size", int(data.len() as i64)),
            ])))
        })(),
        "DELETE /api/page-blobs/{key}" => (|| {
            crate::pages::delete_blob(st, req.param("key"))?;
            Ok(Reply::done())
        })(),
        "GET /api/files/{id}/iiif" => (|| {
            let mid = req.int_param("id")?;
            let doc = crate::iiif::manifest(st, mid, &api.base(req)?, false)?;
            let mut headers = Vec::new();
            if req.q_given("download").is_some() {
                headers.push((
                    "Content-Disposition".to_string(),
                    format!("attachment; filename=\"manifest-{mid}.json\""),
                ));
                api.log(
                    st,
                    Entry::new("download")
                        .media(mid)
                        .detail(dict([("format", s("iiif"))])),
                );
            }
            Ok(ld_json(&doc, headers))
        })(),
        "GET /api/collections/{id}/iiif" => (|| {
            let id = req.param("id").to_string();
            let doc = crate::iiif::collection(st, &s(id.clone()), &api.base(req)?)?;
            let mut headers = Vec::new();
            if req.q_given("download").is_some() {
                headers.push((
                    "Content-Disposition".to_string(),
                    format!("attachment; filename=\"collection-{id}.json\""),
                ));
            }
            Ok(ld_json(&doc, headers))
        })(),
        "GET /iiif/{id}/manifest" => (|| {
            let mid = req.int_param("id")?;
            let doc = crate::iiif::manifest(st, mid, &api.base(req)?, true)?;
            Ok(ld_json(
                &doc,
                vec![
                    ("Access-Control-Allow-Origin".into(), "*".into()),
                    ("Cache-Control".into(), "public, max-age=300".into()),
                ],
            ))
        })(),
        _ => return None,
    };
    Some(r)
}

fn fields(st: &Store, req: &Request) -> Result<Reply> {
    let scope = req.q("scope").unwrap_or("recording").to_string();
    let rows = if scope == "recording" {
        let c = req.q_given("collection").map(to_int).transpose()?;
        MD::fields(st, c)?
    } else {
        FS::defs(st, &scope, req.q("subtype"))?
    };
    let scopes: Vec<Py> = FS::SCOPES
        .iter()
        .map(|(k, v)| dict([("scope", s(*k)), ("label", s(*v))]))
        .collect();
    let types: Vec<Py> = MD::TYPES
        .iter()
        .map(|t| dict([("type", s(*t)), ("label", s(MD::type_label(t)))]))
        .collect();
    Ok(Reply::ok(dict([
        ("fields", dicts(rows)),
        ("scope", s(scope)),
        ("scopes", Py::List(scopes)),
        ("types", Py::List(types)),
    ])))
}

fn add_field(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let scope = {
        let v = at(&d, "scope");
        if v.truthy() {
            v.to_str()
        } else {
            "recording".into()
        }
    };
    let label = either(&d, "label", "name");
    let ftype = {
        let v = at(&d, "type");
        if v.truthy() {
            v.to_str()
        } else {
            "text".into()
        }
    };
    let options = match at(&d, "options") {
        v if v.truthy() => v.clone(),
        _ => Py::Dict(Dict::new()),
    };
    let help = str_or_empty(at(&d, "help"));
    let name = str_or_empty(at(&d, "name"));
    let f = if scope == "recording" {
        let cid = at(&d, "collection_id");
        let cid = if matches!(cid, Py::None) || *cid == s("") {
            None
        } else {
            Some(crate::py::py_int(cid).map_err(py_err)?)
        };
        MD::add_field(st, &label, &ftype, &options, &help, &name, cid)?.map_or(Py::None, Py::Dict)
    } else {
        FS::add_def(
            st,
            &scope,
            &label,
            &ftype,
            &options,
            &help,
            &name,
            &str_or_empty(at(&d, "subtype")),
        )?
    };
    let fname = crate::py::get_attr(&f, "name")
        .map_err(|_| PyError::new("TypeError", "'NoneType' object is not subscriptable"))?
        .clone();
    api.log(
        st,
        Entry::new("edit").detail(dict([("field_added", fname), ("scope", s(scope))])),
    );
    Ok(Reply::ok(f))
}

/// `_apply(ids, d)`: the built-in metadata and the fields given.
fn apply(st: &Store, ids: &[i64], d: &Dict) -> Result<Py> {
    let mut out = Dict::new();
    let built = pick(d, &MD::EDITABLE);
    if !built.is_empty() {
        set(&mut out, "metadata", MD::edit_media(st, ids, &built)?);
    }
    if at(d, "fields").truthy() {
        let Py::Dict(f) = at(d, "fields") else {
            return Err(db::value_error("fields: {name: value}"));
        };
        let create = d.get_str("create").is_none_or(Py::truthy);
        let types = match d.get_str("types") {
            Some(Py::Dict(t)) => Some(t.clone()),
            _ => None,
        };
        set(
            &mut out,
            "fields",
            MD::set_values(st, ids, f, create, types.as_ref())?,
        );
    }
    if out.is_empty() {
        return Err(db::value_error(
            "nothing to change: title, description, notes, date, language or fields",
        ));
    }
    Ok(Py::Dict(out))
}

fn opt_int(d: &Dict, k: &str) -> Result<Option<i64>> {
    match d.get_str(k) {
        None | Some(Py::None) => Ok(None),
        Some(v) => crate::py::py_int(v).map(Some).map_err(py_err),
    }
}

fn add_note(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let text = str_or_empty(at(&d, "text"));
    let idx = opt_int(&d, "idx")?;
    let t = match d.get_str("t") {
        None | Some(Py::None) => None,
        Some(v) => Some(crate::py::py_float(v).map_err(py_err)?),
    };
    let hid = opt_int(&d, "highlight_id")?;
    let nid = MD::add_note(st, mid, &text, idx, t, hid)?;
    api.log(
        st,
        Entry::new("edit")
            .media(mid)
            .detail(dict([("what", s("note"))])),
    );
    Ok(Reply::ok(dict([
        ("id", int(nid)),
        ("notes", dicts(MD::notes(st, mid)?)),
    ])))
}

fn add_highlight(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let mut span = [0i64; 4];
    for (n, k) in ["idx0", "off0", "idx1", "off1"].iter().enumerate() {
        let v = d
            .get_str(k)
            .ok_or_else(|| db::value_error("a highlight needs idx0, off0, idx1 and off1"))?;
        span[n] = crate::py::py_int(v)
            .map_err(|_| db::value_error("a highlight needs idx0, off0, idx1 and off1"))?;
    }
    let color = {
        let c = at(&d, "color");
        if c.truthy() {
            c.to_str()
        } else {
            "yellow".into()
        }
    };
    let note = at(&d, "note");
    let note = if note.truthy() {
        Some(note.to_str())
    } else {
        None
    };
    let hid = MD::add_highlight(
        st,
        mid,
        span[0],
        span[1],
        span[2],
        span[3],
        &color,
        note.as_deref(),
    )?;
    api.log(
        st,
        Entry::new("edit")
            .media(mid)
            .detail(dict([("what", s("highlight"))])),
    );
    Ok(Reply::ok(dict([
        ("id", int(hid)),
        ("highlights", dicts(MD::highlights(st, mid)?)),
        ("notes", dicts(MD::notes(st, mid)?)),
    ])))
}
