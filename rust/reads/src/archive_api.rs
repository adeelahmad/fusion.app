//! pytts/web/archive_api.py: selections, collections and their voice rules, the rule builder's
//! fields and preview, word clouds and trends, and a recording's versions and batch changes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request, to_int};
use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};
use crate::{
    catalog as C, collect as K, metadata as MD, rules as R, versions as V, voicerules as VR,
};

pub const ROUTES: [&str; 27] = [
    "POST /api/selection",
    "GET /api/collections",
    "POST /api/collections",
    "GET /api/collections/{id}",
    "PATCH /api/collections/{id}",
    "DELETE /api/collections/{id}",
    "POST /api/collections/{id}/items",
    "POST /api/collections/{id}/seen",
    "GET /api/collections/{id}/voices",
    "PUT /api/collections/{id}/voices",
    "GET /api/voice-rules",
    "GET /api/rules/fields",
    "POST /api/rules/preview",
    "GET /api/words",
    "GET /api/words/trend",
    "GET /api/files/{id}/history",
    "POST /api/files/{id}/versions",
    "GET /api/files/{id}/versions/{vid}",
    "POST /api/files/{id}/versions/{vid}/restore",
    "POST /api/files/{id}/changes/{batch}/revert",
    "POST /api/files/{id}/apply",
    "GET /api/people/{name}",
    "GET /api/people/{name}/feed",
    "GET /api/people/{name}/sentiment",
    "GET /api/files/{id}/peaks",
    "GET /api/collections/{id}/duplicates",
    "POST /api/files/prep",
];

const PREP_MEASURES: [&str; 6] = [
    "snr_db",
    "hum_hz",
    "hum_db",
    "clipped_ratio",
    "clicks_per_min",
    "bandwidth_hz",
];

/// "TypeError: message" (py_int, py_float) as the exception.
fn py_error(e: String) -> PyError {
    let (kind, message) = e.split_once(": ").unwrap_or(("ValueError", e.as_str()));
    let kind = match kind {
        "TypeError" => "TypeError",
        "OverflowError" => "OverflowError",
        _ => "ValueError",
    };
    PyError::new(kind, message.to_string())
}

/// `_json(v)`: a JSON column's value (None when it isn't JSON).
fn json_of(v: &Py) -> Py {
    match v {
        Py::Str(_) => db::loads(v).unwrap_or(Py::None),
        other => other.clone(),
    }
}

/// What was done to recordings before they were transcribed, beyond the usual clean-up: the repairs
/// and transcripts taken from a copy or from parts heard before. {"items": {id: {...}}}.
fn prep(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let given = at(&d, "ids");
    let items: Vec<Py> = match given {
        v if !v.truthy() => Vec::new(),
        Py::List(items) => items.clone(),
        Py::Dict(keys) => keys.iter().map(|(k, _)| k.clone()).collect(),
        Py::Str(t) => t.chars().map(|c| s(c.to_string())).collect(),
        other => {
            return Err(PyError::new(
                "TypeError",
                format!("'{}' object is not iterable", other.type_name()),
            ));
        }
    };
    let mut ids: Vec<i64> = Vec::new();
    for x in &items {
        ids.push(crate::py::py_int(x).map_err(py_error)?);
    }
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(500);
    let mut out = Dict::new();
    if ids.is_empty() {
        return Ok(Reply::ok(dict([("items", Py::Dict(out))])));
    }
    let rows = db::all(
        st,
        &format!(
            "SELECT r.media_id, r.restore, r.quality, r.reused_from, r.reused_parts, \
             CASE WHEN json_valid(r.settings) THEN json_extract(r.settings, '$.voice_rules') END AS voice_rules, \
             CASE WHEN json_valid(r.settings) THEN json_extract(r.settings, '$.known_voices') END AS known_voices, \
             CASE WHEN json_valid(r.settings) THEN json_extract(r.settings, '$.filled_gaps') END AS filled_gaps, \
             (SELECT o.name FROM media o WHERE o.id = r.reused_from) AS reused_from_name FROM results r \
             WHERE r.media_id IN ({}) ORDER BY r.media_id",
            vec!["?"; ids.len()].join(", ")
        ),
        &db::ints(&ids),
    )?;
    for r in &rows {
        let restore = json_of(at(r, "restore"));
        let quality = json_of(at(r, "quality"));
        let parts = json_of(at(r, "reused_parts"));
        let steps: Vec<Py> = match &restore {
            Py::Dict(_) => match crate::py::get_or_none(&restore, "steps") {
                Py::List(l) => l.iter().map(|x| s(x.to_str())).collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let parts: Vec<Py> = match parts {
            Py::List(l) => l,
            _ => Vec::new(),
        };
        let rules = json_of(at(r, "voice_rules"));
        let known = json_of(at(r, "known_voices"));
        let applied = crate::py::get_or_none(&rules, "applied");
        let left_out = crate::py::get_or_none(&rules, "lines_left_out");
        // only some voices' lines were transcribed (the voice rules)
        // (none once the rest was transcribed: ADR-133)
        let voices = if matches!(rules, Py::Dict(_))
            && (applied.truthy() || left_out.truthy())
            && matches!(at(r, "filled_gaps"), Py::None)
        {
            let strs = |v: &Py| match v {
                Py::List(l) => Py::List(l.iter().map(|x| s(x.to_str())).collect()),
                _ => Py::List(Vec::new()),
            };
            let n = if left_out.truthy() {
                crate::py::py_int(left_out).map_err(py_error)?
            } else {
                0
            };
            dict([
                ("rules", strs(applied)),
                ("kept", strs(&known)),
                ("lines_left_out", int(n)),
            ])
        } else {
            Py::None
        };
        if steps.is_empty()
            && matches!(at(r, "reused_from"), Py::None)
            && parts.is_empty()
            && matches!(voices, Py::None)
        {
            continue;
        }
        let mut measured = Dict::new();
        if let Py::Dict(_) = &quality {
            for k in PREP_MEASURES {
                let v = crate::py::get_or_none(&quality, k);
                if !matches!(v, Py::None) {
                    set(&mut measured, k, v.clone());
                }
            }
        }
        let mut secs: Option<f64> = None; // sum() of nothing is the int 0
        for x in &parts {
            if let Py::Dict(_) = x {
                let f = |k: &str| match crate::py::get(x, k) {
                    None => Ok(0.0),
                    Some(v) => crate::py::py_float(v).map_err(py_error),
                };
                secs = Some(secs.unwrap_or(0.0) + (f("end")? - f("start")?));
            }
        }
        let n = i64::try_from(parts.len()).unwrap_or(0);
        out.insert(
            s(at(r, "media_id").to_str()),
            dict([
                ("restore", Py::List(steps)),
                ("measured", Py::Dict(measured)),
                ("reused_from", at(r, "reused_from").clone()),
                ("reused_from_name", at(r, "reused_from_name").clone()),
                ("reused_parts", int(n)),
                (
                    "reused_s",
                    secs.map_or(int(0), |t| Py::Float(pycompat::round_float(t, 1))),
                ),
                ("voices", voices),
            ]),
        );
    }
    Ok(Reply::ok(dict([("items", Py::Dict(out))])))
}

fn dicts(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

fn collections_changed(api: &Api) {
    api.publish(&dict([("type", s("collections"))]));
}

/// `{k: (v if isinstance(v, list) else [v]) for k, v in dict(q).items()}`.
fn as_params(q: &Py) -> Result<Dict> {
    let Py::Dict(d) = q else {
        return Err(PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", q.type_name()),
        ));
    };
    let mut out = Dict::new();
    for (k, v) in d.iter() {
        let v = match v {
            Py::List(_) => v.clone(),
            other => Py::List(vec![other.clone()]),
        };
        out.insert(k.clone(), v);
    }
    Ok(out)
}

/// What a batch action applies to: ids, a search (its parameters), or a collection, less any
/// `except`.
pub fn ids_of(st: &Arc<Store>, data: &Dict, limit: usize) -> Result<Vec<i64>> {
    let except = crate::py::iter_or_empty(data.get_str("except"))?;
    let ids = ids_of_inner(st, data, limit + except.len())?;
    let mut drop: HashSet<i64> = HashSet::new();
    for x in &except {
        drop.insert(crate::py::py_int(x).map_err(py_err)?);
    }
    let mut out: Vec<i64> = if drop.is_empty() {
        ids
    } else {
        ids.into_iter().filter(|x| !drop.contains(x)).collect()
    };
    out.truncate(limit);
    Ok(out)
}

fn py_err(e: String) -> PyError {
    for kind in ["ValueError", "TypeError", "OverflowError"] {
        if let Some(m) = e.strip_prefix(kind).and_then(|m| m.strip_prefix(": ")) {
            return PyError::new(kind, m);
        }
    }
    PyError::new("ValueError", e)
}

fn ids_of_inner(st: &Arc<Store>, data: &Dict, limit: usize) -> Result<Vec<i64>> {
    let given = |k: &str| data.get_str(k).filter(|v| !matches!(v, Py::None));
    if let Some(ids) = given("ids") {
        let mut out = Vec::new();
        for x in crate::py::iter_or_empty(Some(ids))? {
            out.push(crate::py::py_int(&x).map_err(py_err)?);
        }
        out.truncate(limit);
        return Ok(out);
    }
    if let Some(c) = given("collection") {
        let mut out = K::member_ids(st, K::resolve(st, c)?)?;
        out.truncate(limit);
        return Ok(out);
    }
    if let Some(q) = given("query") {
        let params = as_params(q)?;
        let mut q = C::Query::from_params(&params)?;
        q.page = 1;
        q.per_page = 1;
        q.prepare(st)?;
        let (cte, cte_args) = q.hits_cte(st.fts());
        let (where_, args) = q.where_("")?;
        let sort = C::SORTS
            .iter()
            .find(|(k, _)| *k == q.sort)
            .map_or("m.dated DESC", |(_, v)| *v);
        let mut all: Vec<Py> = cte_args;
        all.extend(args);
        all.push(int(limit as i64));
        let rows = db::rows(
            st,
            &format!(
                "{cte}SELECT m.id {}{where_} ORDER BY {sort}, m.id DESC LIMIT ?",
                q.from_clause()
            ),
            &all,
        )?;
        return Ok(rows.iter().filter_map(|r| r.first().and_then(i)).collect());
    }
    Err(db::value_error(
        "say which recordings: ids, query or collection",
    ))
}

/// `_scope(q)`: one recording, a collection's, a search's, or every one.
fn scope(st: &Arc<Store>, req: &Request) -> Result<Option<Vec<i64>>> {
    if let Some(f) = req.q_given("file") {
        return Ok(Some(vec![to_int(f)?]));
    }
    if let Some(c) = req.q_given("collection") {
        return Ok(Some(K::member_ids(st, K::resolve(st, &s(c))?)?));
    }
    let mut keys: Vec<&str> = Vec::new();
    for (k, _) in &req.query {
        if (k == "q" || k.starts_with("f.") || ["from", "to", "min", "max"].contains(&k.as_str()))
            && !keys.contains(&k.as_str())
        {
            keys.push(k);
        }
    }
    if keys.is_empty() {
        return Ok(None);
    }
    let mut query = Dict::new();
    for k in keys {
        let all: Vec<Py> = req
            .query
            .iter()
            .filter(|(n, _)| n == k)
            .map(|(_, v)| s(v.clone()))
            .collect();
        query.insert(s(k), Py::List(all));
    }
    let mut data = Dict::new();
    set(&mut data, "query", Py::Dict(query));
    Ok(Some(ids_of(st, &data, 50_000)?))
}

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    let r = match route {
        "POST /api/selection" => selection(st, req),
        "GET /api/collections" => K::listing(st).map(|l| Reply::ok(dicts(l))),
        "POST /api/collections" => create_collection(api, st, req),
        "GET /api/collections/{id}" => collection(st, req),
        "PATCH /api/collections/{id}" => edit_collection(api, st, req),
        "DELETE /api/collections/{id}" => delete_collection(api, st, req),
        "POST /api/collections/{id}/items" => collection_items(api, st, req),
        "POST /api/collections/{id}/seen" => (|| {
            let cid = K::resolve(st, &s(req.param("id")))?;
            K::seen(st, cid)?;
            collections_changed(api);
            Ok(Reply::ok(dict([("id", int(cid)), ("new", int(0))])))
        })(),
        "GET /api/collections/{id}/voices" => (|| {
            let cid = K::resolve(st, &s(req.param("id")))?;
            Ok(Reply::ok(VR::get(st, cid)?))
        })(),
        "GET /api/collections/{id}/duplicates" => (|| {
            let cid = K::resolve(st, &s(req.param("id")))?;
            Ok(Reply::ok(K::duplicates(st, cid)?))
        })(),
        "POST /api/files/prep" => prep(st, req),
        "PUT /api/collections/{id}/voices" => (|| {
            let cid = K::resolve(st, &s(req.param("id")))?;
            let body = req.json()?;
            let out = VR::put(st, cid, &Py::Dict(body))?;
            let policy = crate::py::get_or_none(&out, "policy").clone();
            api.log(
                st,
                Entry::new("collection")
                    .collection(cid)
                    .detail(dict([("voice_rule", policy)])),
            );
            Ok(Reply::ok(out))
        })(),
        "GET /api/voice-rules" => voice_rules(api, st),
        "GET /api/rules/fields" => rule_fields(st),
        "POST /api/rules/preview" => rule_preview(st, req),
        "GET /api/words" => (|| {
            let ids = scope(st, req)?;
            let top = req.int_query("top", 80)?;
            let stop = crate::stopwords::words("clouds");
            let extra = crate::words::Words::new();
            let res = crate::words::counts(
                st,
                &crate::words::Ask {
                    media_ids: ids.as_deref(),
                    field: req.q("field").unwrap_or("text"),
                    top: usize::try_from(top.max(0)).unwrap_or(0),
                    mode: req.q("mode").unwrap_or("frequent"),
                    speaker: req.q_given("voice"),
                    extra_stop: &extra,
                    min_len: 3,
                    stop: Some(&stop),
                },
            )?;
            Ok(Reply::ok(res))
        })(),
        "GET /api/words/trend" => (|| {
            let ids = scope(st, req)?;
            let rows = crate::words::trend(
                st,
                req.q("word").unwrap_or(""),
                ids.as_deref(),
                req.q("field").unwrap_or("text"),
            )?;
            Ok(Reply::ok(Py::List(rows)))
        })(),
        "GET /api/files/{id}/peaks" => (|| {
            let mid = req.int_param("id")?;
            let n = req.int_query("n", 1600)?.clamp(100, 4000);
            let cfg = api.cfg()?;
            // (not here: drawn from the copy in a store, read through rclone serve)
            let got = crate::waveform::get_from(
                st,
                mid,
                n,
                req.q("cached") != Some("1"),
                &crate::py::str_or_empty(cfg.get("ffmpeg_path")),
                &|| crate::files_api::elsewhere(api, st, &cfg, mid),
            )?;
            Ok(Reply::ok(got.unwrap_or_else(|| {
                dict([
                    ("n", int(0)),
                    ("peaks", Py::List(Vec::new())),
                    ("duration", Py::None),
                ])
            })))
        })(),
        "GET /api/files/{id}/history" => {
            (|| Ok(Reply::ok(V::history(st, req.int_param("id")?)?)))()
        }
        "POST /api/files/{id}/versions" => (|| {
            let mid = req.int_param("id")?;
            let d = req.json()?;
            V::ensure_original(st, mid)?;
            let label = crate::py::str_or_empty(at(&d, "label"));
            let label = if label.is_empty() {
                "Saved by hand".to_string()
            } else {
                label
            };
            let vid = V::snapshot(st, mid, &label, "hand", None, None)?;
            Ok(Reply::ok(dict([("id", vid.map_or(Py::None, int))])))
        })(),
        "GET /api/files/{id}/versions/{vid}" => (|| {
            let mid = req.int_param("id")?;
            let vid = req.int_param("vid")?;
            let mut v = V::version(st, vid)?;
            if *at(&v, "media_id") != int(mid) {
                return Err(db::key_error("no such version"));
            }
            let diffs = V::compare(st, mid, vid)?;
            set(&mut v, "differences", Py::List(diffs));
            Ok(Reply::ok(Py::Dict(v)))
        })(),
        "POST /api/files/{id}/versions/{vid}/restore" => (|| {
            let mid = req.int_param("id")?;
            let vid = req.int_param("vid")?;
            let res = V::restore(st, mid, vid)?;
            api.log(
                st,
                Entry::new("revert")
                    .media(mid)
                    .detail(dict([("version", int(vid))])),
            );
            Ok(Reply::ok(res))
        })(),
        "POST /api/files/{id}/changes/{batch}/revert" => (|| {
            let mid = req.int_param("id")?;
            let batch = req.param("batch").to_string();
            let res = V::revert_batch(st, mid, &batch)?;
            api.log(
                st,
                Entry::new("revert")
                    .media(mid)
                    .detail(dict([("batch", s(batch))])),
            );
            Ok(Reply::ok(res))
        })(),
        "POST /api/files/{id}/apply" => apply(api, st, req),
        "GET /api/people/{name}" => {
            (|| Ok(Reply::ok(crate::people::profile(st, req.param("name"))?)))()
        }
        "GET /api/people/{name}/feed" => (|| {
            let page = req.int_query("page", 1)?;
            let per = req.int_query("per", 10)?;
            let lines = req.int_query("lines", 6)?;
            Ok(Reply::ok(crate::people::feed(
                st,
                req.param("name"),
                page,
                per,
                lines,
                req.q("q").unwrap_or(""),
            )?))
        })(),
        "GET /api/people/{name}/sentiment" => (|| {
            Ok(Reply::ok(crate::people::sentiment(
                st,
                req.param("name"),
                20_000,
            )?))
        })(),
        _ => return None,
    };
    Some(r)
}

fn selection(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let ids = ids_of(st, &req.json()?, 20_000)?;
    let secs = if ids.is_empty() {
        Py::Float(0.0)
    } else {
        db::scalar(
            st,
            &format!(
                "SELECT COALESCE(SUM(duration), 0) FROM media WHERE id IN ({})",
                db::marks(ids.len())
            ),
            &db::ints(&ids),
        )?
    };
    Ok(Reply::ok(dict([
        ("ids", Py::List(db::ints(&ids))),
        ("count", int(ids.len() as i64)),
        ("seconds", secs),
    ])))
}

fn create_collection(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let mut rules = at(&d, "rules").clone();
    let mut text = d.get_str("text").cloned();
    let mut skipped: Vec<String> = Vec::new();
    if let Some(fs) = d.get_str("from_search").filter(|v| !matches!(v, Py::None)) {
        let q = C::Query::from_params(&as_params(fs)?)?;
        let (r, sk) = R::from_search(&R::SearchAsk {
            q: &q.q,
            filters: q.filters.clone(),
            date_from: &q.date_from,
            date_to: &q.date_to,
            min_minutes: q.min_minutes,
            max_minutes: q.max_minutes,
        });
        rules = r;
        skipped = sk;
        text = None;
    }
    let wants = ["ids", "query", "collection"]
        .iter()
        .any(|k| d.get_str(k).is_some_and(|v| !matches!(v, Py::None)));
    let add = if wants {
        ids_of(st, &d, 20_000)?
    } else {
        Vec::new()
    };
    let name = d.get_str("name").cloned().unwrap_or(s(""));
    let description = match d.get_str("description") {
        None => String::new(),
        Some(v) => crate::py::str_or_empty(v),
    };
    let text = text.filter(|t| !matches!(t, Py::None));
    let cid = K::create(st, &name, &description, &rules, text.as_ref(), &add)?;
    api.log(
        st,
        Entry::new("collection").collection(cid).detail(dict([
            ("did", s("created")),
            ("name", at(&d, "name").clone()),
        ])),
    );
    collections_changed(api);
    let mut out = K::get(st, cid)?;
    set(&mut out, "skipped", crate::py::strs(&skipped));
    Ok(Reply::ok(Py::Dict(out)))
}

fn collection(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let cid = K::resolve(st, &s(req.param("id")))?;
    let mut out = K::get(st, cid)?;
    set(
        &mut out,
        "docs",
        dicts(C::docs(st, None, None, 100, Some(cid), None)?),
    );
    set(&mut out, "chats", dicts(C::chats(st, None, 50, Some(cid))?));
    Ok(Reply::ok(Py::Dict(out)))
}

fn edit_collection(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let cid = K::resolve(st, &s(req.param("id")))?;
    let d = req.json()?;
    if let Some(v) = d.get_str("starred") {
        K::star(st, cid, v.truthy())?;
        collections_changed(api);
    }
    let pick = |k: &str| d.get_str(k).cloned();
    let ch = K::Changes {
        name: pick("name"),
        description: pick("description"),
        rules: pick("rules"),
        text: pick("text"),
    };
    let mut fields: Vec<&str> = ["name", "description", "rules", "text"]
        .into_iter()
        .filter(|k| d.get_str(k).is_some())
        .collect();
    if fields.is_empty() {
        return Ok(Reply::ok(Py::Dict(K::get(st, cid)?)));
    }
    K::update(st, cid, &ch)?;
    fields.sort_unstable();
    api.log(
        st,
        Entry::new("collection").collection(cid).detail(dict([
            ("did", s("changed")),
            ("fields", crate::py::strs(&fields)),
        ])),
    );
    collections_changed(api);
    Ok(Reply::ok(Py::Dict(K::get(st, cid)?)))
}

fn delete_collection(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let cid = K::resolve(st, &s(req.param("id")))?;
    K::delete(st, cid)?;
    api.log(
        st,
        Entry::new("collection").detail(dict([("did", s("deleted")), ("id", int(cid))])),
    );
    collections_changed(api);
    Ok(Reply::done())
}

fn collection_items(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let cid = K::resolve(st, &s(req.param("id")))?;
    let d = req.json()?;
    let how = match d.get_str("action") {
        None => "add".to_string(),
        Some(v) => v.to_str(),
    };
    if !["add", "remove", "exclude", "include"].contains(&how.as_str()) {
        return Err(db::value_error("action: add, remove, exclude or include"));
    }
    let ids = ids_of(st, &d, 20_000)?;
    let none: [i64; 0] = [];
    let pick = |k: &str| if how == k { &ids[..] } else { &none[..] };
    let done = K::set_items(
        st,
        cid,
        pick("add"),
        pick("remove"),
        pick("exclude"),
        pick("include"),
    )?;
    api.log(
        st,
        Entry::new("collection").collection(cid).detail(dict([
            ("did", s(how.clone())),
            ("count", int(ids.len() as i64)),
        ])),
    );
    let mut out = match done {
        Py::Dict(d) => d,
        _ => Dict::new(),
    };
    set(&mut out, "collection", Py::Dict(K::get(st, cid)?));
    Ok(Reply::ok(Py::Dict(out)))
}

fn voice_rules(api: &Api, st: &Arc<Store>) -> Result<Reply> {
    K::up_to_date(st, 1.0);
    let rules = VR::active(st, false)?;
    let mut ids: Vec<i64> = rules
        .iter()
        .flat_map(|r| match crate::py::get_or_none(r, "voices") {
            Py::List(l) => l.iter().filter_map(i).collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    ids.sort_unstable();
    let mut names: HashMap<i64, Py> = HashMap::new();
    if !ids.is_empty() {
        for r in db::all(
            st,
            &format!(
                "SELECT id, name FROM voices WHERE id IN ({})",
                vec!["?"; ids.len()].join(",")
            ),
            &db::ints(&ids),
        )? {
            names.insert(i(at(&r, "id")).unwrap_or(0), at(&r, "name").clone());
        }
    }
    let out_rules: Vec<Py> = rules
        .iter()
        .map(|r| {
            let mut d = match r {
                Py::Dict(d) => d.clone(),
                _ => Dict::new(),
            };
            set(&mut d, "label", s(VR::describe(r)));
            let voice_names: Vec<Py> = match crate::py::get_or_none(r, "voices") {
                Py::List(l) => l
                    .iter()
                    .filter_map(|v| i(v).and_then(|x| names.get(&x).cloned()))
                    .collect(),
                _ => Vec::new(),
            };
            set(&mut d, "voice_names", Py::List(voice_names));
            Py::Dict(d)
        })
        .collect();
    let cfg = api.cfg()?;
    let mut only =
        cfg.get("only_known_voices").truthy() || cfg.get("watch_only_known_voices").truthy();
    if !only {
        only = C::watches(st)?.iter().any(|w| {
            crate::py::get(&Py::Dict(w.clone()), "options")
                .is_some_and(|o| crate::py::get(o, "only_known_voices").is_some_and(Py::truthy))
        });
    }
    let known = cfg.get("known_voices");
    let known = if matches!(known, Py::None) {
        s("named")
    } else {
        known.clone()
    };
    Ok(Reply::ok(dict([
        ("rules", Py::List(out_rules)),
        ("only_known_voices", Py::Bool(only)),
        ("known_voices", known),
    ])))
}

fn rule_fields(st: &Store) -> Result<Reply> {
    let known = R::known_values(st);
    let mut out = match R::describe_fields(Some(&known)) {
        Py::List(l) => l,
        _ => Vec::new(),
    };
    for f in MD::fields(st, None)? {
        let name = at(&f, "name").to_str();
        let field = R::get_field(&s(format!("field.{name}"))).map_err(K::rule_error)?;
        let ftype = match at(&f, "type").to_str().as_str() {
            "number" => "number",
            "date" => "date",
            "boolean" => "bool",
            _ => "text",
        };
        let rows: Vec<Vec<Py>> = if field.values.is_empty() {
            Vec::new()
        } else {
            db::rows(st, &field.values, &[]).unwrap_or_default()
        };
        let label = at(&f, "label");
        let help = at(&f, "help");
        let ops: Vec<Py> = R::ops_by_type("json")
            .into_iter()
            .map(|o| {
                let value = if R::NO_VALUE.contains(&o) {
                    Py::None
                } else if o == "in" || o == "not in" {
                    s("list")
                } else if o.contains("matches") {
                    s("pattern")
                } else if ftype == "number" && R::NUMBER_OPS.contains(&o) {
                    s("number")
                } else {
                    s("text")
                };
                dict([("op", s(o)), ("label", s(R::op_label(o))), ("value", value)])
            })
            .collect();
        let choices = crate::py::get(at(&f, "options"), "choices")
            .filter(|c| c.truthy())
            .cloned();
        let values: Vec<Py> = match choices {
            Some(Py::List(l)) => l,
            Some(other) => crate::py::iter_or_empty(Some(&other))?,
            None => rows
                .iter()
                .filter_map(|r| r.first())
                .filter(|v| !matches!(v, Py::None) && **v != s(""))
                .map(|v| s(v.to_str()))
                .collect(),
        };
        let mut d = Dict::new();
        set(&mut d, "name", s(format!("field.{name}")));
        set(
            &mut d,
            "label",
            if label.truthy() {
                label.clone()
            } else {
                at(&f, "name").clone()
            },
        );
        set(&mut d, "type", s(ftype));
        set(&mut d, "group", s("Your fields"));
        set(
            &mut d,
            "help",
            if help.truthy() {
                help.clone()
            } else {
                s(MD::type_label(&at(&f, "type").to_str()))
            },
        );
        set(&mut d, "line", Py::Bool(false));
        set(&mut d, "unit", s(""));
        set(&mut d, "ops", Py::List(ops));
        set(
            &mut d,
            "values",
            Py::List(values.into_iter().take(80).collect()),
        );
        out.push(Py::Dict(d));
    }
    let mut cols: Vec<&str> = R::JSON_COLUMNS.iter().map(|(k, _)| *k).collect();
    cols.sort_unstable();
    Ok(Reply::ok(dict([
        ("fields", Py::List(out)),
        ("json_columns", crate::py::strs(&cols)),
    ])))
}

fn rule_preview(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let limit = at(&d, "limit");
    let limit = if limit.truthy() {
        crate::py::py_int(limit).map_err(py_err)?
    } else {
        8
    };
    let text = d.get_str("text").filter(|t| !matches!(t, Py::None));
    match K::preview(st, at(&d, "rules"), text, limit) {
        Ok(v) => Ok(Reply::ok(v)),
        Err(e) if e.kind == "pytts.rules.RuleError" => {
            let (where_, at_) = K::last_rule_error_place();
            Ok(Reply::ok(dict([
                ("error", s(e.message)),
                ("where", s(where_)),
                ("at", at_.map_or(Py::None, |a| int(a as i64))),
            ])))
        }
        Err(e) => Err(e),
    }
}

fn apply(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let source = match d.get_str("source") {
        Some(Py::Str(x)) if x == "ai" || x == "hand" => x.clone(),
        _ => "hand".to_string(),
    };
    let changes: Vec<Dict> = match d.get_str("changes").filter(|c| c.truthy()) {
        Some(c) => {
            let mut out = Vec::new();
            for x in crate::py::iter_or_empty(Some(c))? {
                match x {
                    Py::Dict(dd) => out.push(dd),
                    other => {
                        return Err(PyError::new(
                            "TypeError",
                            format!("'{}' object is not subscriptable", other.type_name()),
                        ));
                    }
                }
            }
            out
        }
        None => Vec::new(),
    };
    let label = crate::py::str_or_empty(at(&d, "label"));
    let label = if label.is_empty() {
        if source == "ai" { "AI fix" } else { "edits" }.to_string()
    } else {
        label
    };
    let res = V::apply_changes(st, mid, &changes, &source, &label)?;
    let changed = crate::py::get_or_none(&res, "changed").clone();
    api.log(
        st,
        Entry::new(if source == "ai" { "ai_fix" } else { "edit" })
            .media(mid)
            .detail(dict([("lines", changed)])),
    );
    Ok(Reply::ok(res))
}
