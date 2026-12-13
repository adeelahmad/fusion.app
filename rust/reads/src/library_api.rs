//! pytts/web/library_api.py: what a recording is and how it's labelled: its class (the music page
//! lists the music, kept out of everything else), its cover and your changes to its tags.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request};
use crate::db;
use crate::py::{dict, s};
use crate::{audioclass as AC, covers as CV, tagedits as TE};

pub const ROUTES: [&str; 10] = [
    "GET /api/music",
    "GET /api/classes",
    "GET /api/files/{id}/class",
    "PUT /api/files/{id}/class",
    "GET /api/files/{id}/cover",
    "GET /api/files/{id}/cover/info",
    "PUT /api/files/{id}/cover",
    "DELETE /api/files/{id}/cover",
    "GET /api/files/{id}/tags",
    "PATCH /api/files/{id}/tags",
];

pub fn handle(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/music" => (|| {
            let q = req.q("q").unwrap_or("");
            let page = int_or(req.q("page"), 1)?;
            let per = int_or(req.q("per"), 50)?;
            Ok(Reply::ok(AC::music(st, q, page, per)?))
        })(),
        "GET /api/classes" => AC::counts(st).map(Reply::ok),
        "GET /api/files/{id}/class" => req
            .int_param("id")
            .and_then(|m| AC::get(st, m))
            .map(Reply::ok),
        "PUT /api/files/{id}/class" => set_class(api, st, req),
        "GET /api/files/{id}/cover" => (|| {
            let mid = req.int_param("id")?;
            let cfg = api.cfg()?;
            let (data, kind, source) =
                CV::get(st, mid, &crate::py::str_or_empty(cfg.get("ffmpeg_path")))?;
            Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), kind),
                    ("X-Cover-Source".into(), source.into()),
                    ("Cache-Control".into(), "private, no-cache".into()),
                ],
                body: data,
            })
        })(),
        "GET /api/files/{id}/cover/info" => req
            .int_param("id")
            .and_then(|m| CV::info(st, m))
            .map(Reply::ok),
        "PUT /api/files/{id}/cover" => upload_cover(api, st, req),
        "DELETE /api/files/{id}/cover" => (|| {
            let mid = req.int_param("id")?;
            let out = CV::remove(st, mid)?;
            api.log(
                st,
                Entry::new("edit")
                    .media(mid)
                    .detail(dict([("cover", s("removed"))])),
            );
            Ok(Reply::ok(out))
        })(),
        "GET /api/files/{id}/tags" => req
            .int_param("id")
            .and_then(|m| TE::get(st, m))
            .map(Reply::ok),
        "PATCH /api/files/{id}/tags" => edit_tags(api, st, req),
        _ => return None,
    })
}

/// `int(q.get(k) or default)`.
fn int_or(v: Option<&str>, default: i64) -> Result<i64> {
    match v {
        Some(t) if !t.is_empty() => crate::api::to_int(t),
        _ => Ok(default),
    }
}

/// `{class: conversation | mixed | music | auto}`. A recording skipped as music that isn't music
/// any more is transcribed: a job, which the original runs during the transition.
fn set_class(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let cls = match d.get_str("class") {
        None | Some(Py::None) => None,
        Some(Py::Str(t)) if t.is_empty() || t == "auto" => None,
        Some(other) => Some(other.to_str()),
    };
    if AC::needs_transcribing(st, mid, cls.as_deref())? {
        return Ok(Reply::Original);
    }
    let out = AC::choose(st, mid, cls.as_deref())?;
    api.log(
        st,
        Entry::new("edit").media(mid).detail(dict([(
            "class",
            crate::py::get_or_none(&out, "class").clone(),
        )])),
    );
    Ok(Reply::ok(out))
}

/// The picture as the body (image/*), or `{data: a data: URL or base64}`; at most 10 MB.
fn upload_cover(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let raw = crate::meta_api::read_limited(req, CV::MAX_BYTES * 4 / 3 + 4096)?;
    let ctype = req
        .header("content-type")
        .map(|c| {
            c.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let data = if ctype.starts_with("image/") {
        raw.to_vec()
    } else {
        let body = if raw.is_empty() {
            Py::Dict(Dict::new())
        } else {
            let bad = || db::value_error("expected a picture, or {data: a data: URL or base64}");
            let text = std::str::from_utf8(raw).map_err(|_| bad())?;
            pycompat::json_loads(text).map_err(|_| bad())?
        };
        let Py::Dict(body) = body else {
            return Err(db::value_error("expected a JSON object"));
        };
        CV::decode(&body)?
    };
    let out = CV::upload(st, mid, &data)?;
    api.log(
        st,
        Entry::new("edit")
            .media(mid)
            .detail(dict([("cover", s("uploaded"))])),
    );
    Ok(Reply::ok(out))
}

/// `{set: {tag: value}, remove: [tag], reset: true | [tag]}`.
fn edit_tags(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let d = req.json()?;
    let or_empty = |k: &str, empty: Py| match d.get_str(k) {
        Some(v) if v.truthy() => v.clone(),
        _ => empty,
    };
    let set_ = or_empty("set", Py::Dict(Dict::new()));
    let remove = or_empty("remove", Py::List(Vec::new()));
    let (Py::Dict(set_), Py::List(remove)) = (set_, remove) else {
        return Err(db::value_error("set is {tag: value} and remove is [tag]"));
    };
    let reset = d.get_str("reset").cloned().unwrap_or(Py::None);
    let reset: Option<Option<&[Py]>> = match &reset {
        Py::None | Py::Bool(false) => None,
        Py::Bool(true) => Some(None),
        Py::List(keys) if keys.is_empty() => None,
        Py::List(keys) => Some(Some(keys.as_slice())),
        _ => return Err(db::value_error("reset is true (every change) or [tag]")),
    };
    let out = TE::edit(st, mid, &set_, &remove, reset)?;
    let mut names: Vec<String> = set_.iter().map(|(k, _)| k.to_str()).collect();
    names.extend(remove.iter().map(Py::to_str));
    names.sort();
    names.dedup();
    api.log(
        st,
        Entry::new("edit")
            .media(mid)
            .detail(dict([("tags", crate::py::strs(&names))])),
    );
    Ok(Reply::ok(out))
}
