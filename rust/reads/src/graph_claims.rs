//! pytts/graph_claims.py and graph_profile.py, the parts that don't need AI: a page of the claims
//! the recordings make (matching words, one recording, one entity, a status, a type), your say on
//! one, taking one out; and the lines around a mention, for reading it in its place. Reading claims
//! and writing profiles with AI are graph_ai.rs.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, set};
use crate::graph::{self as G, pstr};
use crate::py::{dict, int, s};

pub const STATUSES: [&str; 3] = ["true", "false", "suspected"];

/// `listing(store, q, media_id, entity, status, kind, page, per)`: newest recordings first.
#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn listing(
    st: &Store,
    q: &str,
    media_id: Option<i64>,
    entity: Option<i64>,
    status: &str,
    kind: &str,
    page: i64,
    per: i64,
) -> Result<Py> {
    G::ensure(st)?;
    let mut wh: Vec<&str> = vec!["1"];
    let mut args: Vec<Py> = Vec::new();
    let qq = pycompat::strip(q);
    if !qq.is_empty() {
        let like = format!("%{qq}%");
        wh.push("(c.claim LIKE ? OR c.quote LIKE ? OR c.subject LIKE ? OR c.object LIKE ?)");
        args.extend(std::iter::repeat_n(s(like), 4));
    }
    if let Some(m) = media_id.filter(|m| *m != 0) {
        wh.push("c.media_id = ?");
        args.push(int(m));
    }
    if let Some(e) = entity.filter(|e| *e != 0) {
        wh.push("(c.subject_id = ? OR c.object_id = ?)");
        args.extend([int(e), int(e)]);
    }
    if STATUSES.contains(&status) {
        wh.push("c.status = ?");
        args.push(s(status));
    }
    if !kind.is_empty() {
        wh.push("c.type = ?");
        args.push(s(kind));
    }
    let w = wh.join(" AND ");
    let total = db::one(
        st,
        &format!("SELECT COUNT(*) AS n FROM kg_claims c WHERE {w}"),
        &args,
    )?
    .map_or(Py::None, |r| at(&r, "n").clone());
    let mut largs = args.clone();
    largs.extend([int(per), int(0.max(page - 1) * per)]);
    let mut rows = db::all(
        st,
        &format!(
            "SELECT c.*, COALESCE(m.title, m.name) AS title, m.dated, es.name AS subject_name, eo.name AS object_name FROM \
             kg_claims c JOIN media m ON m.id = c.media_id LEFT JOIN kg_entities es ON es.id = c.subject_id LEFT JOIN \
             kg_entities eo ON eo.id = c.object_id WHERE {w} ORDER BY m.dated DESC, c.media_id DESC, c.idx LIMIT ? OFFSET ?"
        ),
        &largs,
    )?;
    for r in &mut rows {
        let t = G::stem_of(at(r, "title"));
        set(r, "title", s(t));
    }
    let mut counts = Dict::new();
    for r in db::all(
        st,
        "SELECT status, COUNT(*) AS n FROM kg_claims GROUP BY status",
        &[],
    )? {
        let k = if at(&r, "status").truthy() {
            at(&r, "status").clone()
        } else {
            s("?")
        };
        counts.insert(k, at(&r, "n").clone());
    }
    let types = db::all(
        st,
        "SELECT type, COUNT(*) AS n FROM kg_claims WHERE type IS NOT NULL GROUP BY type \
         ORDER BY n DESC LIMIT 30",
        &[],
    )?;
    let done = db::one(
        st,
        "SELECT COUNT(DISTINCT media_id) AS n FROM kg_claims",
        &[],
    )?
    .map_or(Py::None, |r| at(&r, "n").clone());
    Ok(dict([
        ("claims", Py::List(rows.into_iter().map(Py::Dict).collect())),
        ("total", total),
        ("page", int(page)),
        ("per", int(per)),
        ("statuses", Py::Dict(counts)),
        ("types", Py::List(types.into_iter().map(Py::Dict).collect())),
        ("recordings", done),
    ]))
}

/// `set_status(store, cid, status)`: your say on a claim (kept when its recording is read again).
pub fn set_status(st: &Store, cid: i64, status: &str) -> Result<Py> {
    if !STATUSES.contains(&status) {
        return Err(db::value_error("status: true, false or suspected"));
    }
    let cur = db::exec(
        st,
        "UPDATE kg_claims SET status = ?, model = 'you' WHERE id = ?",
        &[s(status), int(cid)],
    )?;
    if cur.rowcount == 0 {
        return Err(db::lookup_error("no such claim"));
    }
    db::commit(st)?;
    Ok(dict([("id", int(cid)), ("status", s(status))]))
}

pub fn delete(st: &Store, cid: i64) -> Result<()> {
    db::exec(st, "DELETE FROM kg_claims WHERE id = ?", &[int(cid)])?;
    db::commit(st)
}

/// `graph_profile.context(store, media_id, idx, around)`: the lines around one line of a recording.
pub fn context(st: &Store, media_id: i64, idx: i64, around: i64) -> Result<Py> {
    let around = around.clamp(0, 20);
    let rows = db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, COALESCE(v.name, s.speaker) AS who FROM segments s LEFT JOIN speakers \
         sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE \
         s.media_id = ? AND s.idx BETWEEN ? AND ? ORDER BY s.idx",
        &[int(media_id), int(idx - around), int(idx + around)],
    )?;
    let Some(m) = db::one(
        st,
        "SELECT id, COALESCE(title, name) AS title, dated FROM media WHERE id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    Ok(dict([
        ("media_id", at(&m, "id").clone()),
        ("title", s(G::stem_of(at(&m, "title")))),
        ("dated", at(&m, "dated").clone()),
        ("idx", int(idx)),
        ("lines", Py::List(rows.into_iter().map(Py::Dict).collect())),
    ]))
}

/// `graph_profile.read_profile(e)`: the profile AI wrote, as stored.
pub fn read_profile(e: &Dict) -> Py {
    match at(e, "profile") {
        Py::Str(t) if !t.is_empty() => pycompat::json_loads(t).unwrap_or(Py::None),
        _ => Py::None,
    }
}

/// `pstr` for callers that format claims.
pub fn text_of(v: &Py) -> String {
    pstr(v)
}
