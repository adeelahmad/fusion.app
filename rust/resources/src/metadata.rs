//! A resource's metadata and tags (ADR-066). Metadata is the resource's facts (`resource_facts`): each source's
//! row, and for each key the value of the best source that has it (the person's, then the file's own, ...). What the
//! person, a flow's node or a plugin sets goes in one row, the person's own (source and producer `user`), changed in
//! place, so a key or a tag is one whoever set it. Tags are that row's `tags`: a list of short texts, trimmed, lower
//! case, each once ([`fusion_flow::tag_norm`]).
//!
//! The core makes the changes a node gives back ([`fusion_flow::MetaChange`], in the commit's transaction); the
//! app's routes and the tag nodes call [`change`]. A tag new to a resource is published as
//! `{"type": "tag.added", "resource": <id>, "tag": "<tag>", "by": "user" | "step:<kind>"}`.

use std::collections::BTreeSet;

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_flow::{MetaChange, tag_norm};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::model::{self, Source, py_of_json};
use crate::schema;

/// The key tags are kept under. Saved flows, plugins and searches name it: it never changes.
pub const TAGS: &str = "tags";

/// The most tags a resource keeps.
pub const MAX_TAGS: usize = 200;

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

fn json_of(v: &Py) -> Value {
    match v {
        Py::Str(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// A tag added: the resource, the tag, who added it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub resource: i64,
    pub tag: String,
    pub by: String,
}

impl Added {
    /// The event the app's bus carries (`tag.added`).
    pub fn event(&self) -> Value {
        json!({"type": "tag.added", "resource": self.resource, "tag": self.tag, "by": self.by})
    }
}

/// The person's own facts of a resource (an empty object when there are none).
pub fn own_in(db: &Db, rid: i64) -> Result<Map<String, Value>> {
    let row = db.first(
        "SELECT data FROM resource_facts WHERE resource_id = ? AND source = 'user' AND producer = 'user'",
        &[int(rid)],
    )?;
    Ok(row
        .and_then(|r| r.values.into_iter().next())
        .map(|v| json_of(&v))
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default())
}

/// A tag list as kept: each a text, normalised, once, in the order first given.
pub fn tags_of(v: Option<&Value>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(tag_norm)
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

fn path_of(key: &str) -> Result<Vec<&str>> {
    let parts: Vec<&str> = key.split('.').map(str::trim).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(value_error(format!(
            "`{key}` isn't a metadata key: words joined by dots (rating, exif.make)"
        )));
    }
    Ok(parts)
}

/// Sets `key` (a dot path: objects are made on the way) in `m`.
pub fn set_path(m: &mut Map<String, Value>, key: &str, v: Value) -> Result<()> {
    let parts = path_of(key)?;
    let (last, head) = parts
        .split_last()
        .ok_or_else(|| value_error("a metadata key is needed"))?;
    let mut at = m;
    for p in head {
        let slot = at
            .entry((*p).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !slot.is_object() {
            *slot = Value::Object(Map::new());
        }
        let Value::Object(next) = slot else {
            return Err(value_error("unreachable: an object was just made"));
        };
        at = next;
    }
    at.insert((*last).to_string(), v);
    Ok(())
}

/// Takes `key` (a dot path) out of `m`: whether it was there.
pub fn remove_path(m: &mut Map<String, Value>, key: &str) -> Result<bool> {
    let parts = path_of(key)?;
    let (last, head) = parts
        .split_last()
        .ok_or_else(|| value_error("a metadata key is needed"))?;
    let mut at = m;
    for p in head {
        match at.get_mut(*p) {
            Some(Value::Object(next)) => at = next,
            _ => return Ok(false),
        }
    }
    Ok(at.remove(*last).is_some())
}

/// `m`'s value at `key` (a dot path), if any.
pub fn get_path<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    if let Some(v) = m.get(key) {
        return Some(v);
    }
    let mut parts = key.split('.');
    let mut at = m.get(parts.next()?)?;
    for p in parts {
        at = match at {
            Value::Object(o) => o.get(p)?,
            Value::Array(xs) => xs.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// Makes `change` on the resource's own facts, in a transaction already open: the tags it added (new to the
/// resource). `by` is who made it, for the events.
pub fn change_in(db: &mut Db, rid: i64, change: &MetaChange, by: &str) -> Result<Vec<Added>> {
    if change.is_empty() {
        return Ok(Vec::new());
    }
    let mut own = own_in(db, rid)?;
    let before_any = tags_of(own.get(TAGS));
    for (k, v) in &change.set {
        if k == TAGS {
            // the tag list set whole: kept normalised, as tag/untag keep it
            let new = tags_of(Some(v));
            if new.len() > MAX_TAGS {
                return Err(value_error(format!(
                    "a resource keeps at most {MAX_TAGS} tags"
                )));
            }
            own.insert(TAGS.into(), json!(new));
            continue;
        }
        set_path(&mut own, k, v.clone())?;
    }
    for k in &change.remove {
        remove_path(&mut own, k)?;
    }
    let before = tags_of(own.get(TAGS));
    let mut tags = before.clone();
    for t in change.tag.iter().filter_map(|t| tag_norm(t)) {
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    let gone: Vec<String> = change.untag.iter().filter_map(|t| tag_norm(t)).collect();
    tags.retain(|t| !gone.contains(t));
    if tags.len() > MAX_TAGS {
        return Err(value_error(format!(
            "a resource keeps at most {MAX_TAGS} tags"
        )));
    }
    if tags.is_empty() {
        own.remove(TAGS);
    } else {
        own.insert(TAGS.into(), json!(tags));
    }
    model::write_facts_in(
        db,
        rid,
        Source::User.as_str(),
        "user",
        &py_of_json(&Value::Object(own)),
        None,
    )?;
    // new: not in the list as it was before this change
    let had: BTreeSet<String> = before_any.into_iter().collect();
    Ok(tags
        .into_iter()
        .filter(|t| !had.contains(t))
        .map(|tag| Added {
            resource: rid,
            tag,
            by: by.to_string(),
        })
        .collect())
}

/// [`change_in`] in its own transaction.
pub fn change(st: &Store, rid: i64, change: &MetaChange, by: &str) -> Result<Vec<Added>> {
    schema::ensure(st)?;
    model::in_txn(st, |db| {
        if db
            .first("SELECT 1 FROM resources WHERE id = ?", &[int(rid)])?
            .is_none()
        {
            return Err(PyError::new("KeyError", format!("no resource x{rid}")));
        }
        change_in(db, rid, change, by)
    })
}

/// The resource's metadata: for each key, the value of the best source that has it (then the newest), with that
/// source; and the person's own row (`own`).
pub fn of(st: &Store, rid: i64) -> Result<Value> {
    if !schema::here(st)?.present() {
        return Ok(json!({"facts": {}, "sources": {}, "own": {}, "tags": []}));
    }
    let mut rows: Vec<(usize, f64, String, String, Value)> = db::all(
        st,
        "SELECT source, producer, data, at FROM resource_facts WHERE resource_id = ?",
        &[int(rid)],
    )?
    .into_iter()
    .map(|r| {
        let source = db::at(&r, "source").to_str();
        (
            Source::rank_of(&source),
            fusion_reads::py::number(db::at(&r, "at")).unwrap_or(0.0),
            db::at(&r, "producer").to_str(),
            source,
            json_of(db::at(&r, "data")),
        )
    })
    .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let (mut facts, mut sources, mut own) = (Map::new(), Map::new(), Map::new());
    for (_, _, producer, source, data) in rows {
        let Value::Object(m) = data else { continue };
        if source == "user" && producer == "user" {
            own = m.clone();
        }
        for (k, v) in m {
            if !facts.contains_key(&k) {
                sources.insert(k.clone(), json!(source));
                facts.insert(k, v);
            }
        }
    }
    let tags = tags_of(own.get(TAGS));
    Ok(json!({"facts": facts, "sources": sources, "own": own, "tags": tags}))
}

/// The properties in use: the keys of people's own facts (the tags aside), with how many resources have each and
/// some of their values, most used first; `q` keeps the keys holding it. What a page suggests, and what a search
/// can ask for (`budget>1000`).
pub fn properties(st: &Store, q: &str, limit: i64) -> Result<Value> {
    if !schema::here(st)?.present() {
        return Ok(json!({"properties": []}));
    }
    let rows = db::all(
        st,
        "SELECT p.key AS key, COUNT(DISTINCT f.resource_id) AS n, json_group_array(DISTINCT CASE WHEN p.type IN \
         ('text', 'integer', 'real') AND length(p.value) <= 60 THEN p.value END) AS vals FROM resource_facts f, \
         json_each(CASE WHEN json_valid(f.data) THEN f.data ELSE '{}' END) p WHERE f.source = 'user' AND \
         f.producer = 'user' AND p.key != 'tags' AND instr(lower(p.key), ?) > 0 GROUP BY lower(p.key) \
         ORDER BY n DESC, key LIMIT ?",
        &[Py::Str(q.trim().to_lowercase()), int(limit.clamp(1, 1000))],
    )?;
    Ok(json!({"properties": rows.iter().map(|r| {
        let values: Vec<Value> = match json_of(db::at(r, "vals")) {
            Value::Array(l) => l.into_iter().filter(|v| !v.is_null()).take(20).collect(),
            _ => Vec::new(),
        };
        json!({
            "key": db::at(r, "key").to_str(),
            "resources": db::i(db::at(r, "n")).unwrap_or(0),
            "values": values,
        })
    }).collect::<Vec<_>>()}))
}

/// The tags in use, with how many resources have each, most used first; `q` keeps those holding it.
pub fn all_tags(st: &Store, q: &str, limit: i64) -> Result<Value> {
    if !schema::here(st)?.present() {
        return Ok(json!({"tags": []}));
    }
    let q = q.trim().to_lowercase();
    let rows = db::all(
        st,
        "SELECT t.value AS tag, COUNT(DISTINCT f.resource_id) AS n FROM resource_facts f, \
         json_each(f.data, '$.tags') t WHERE f.source = 'user' AND f.producer = 'user' AND json_valid(f.data) \
         AND t.type = 'text' AND instr(lower(t.value), ?) > 0 GROUP BY lower(t.value) ORDER BY n DESC, tag LIMIT ?",
        &[Py::Str(q), int(limit.clamp(1, 1000))],
    )?;
    Ok(json!({"tags": rows.iter().map(|r| json!({
        "tag": db::at(r, "tag").to_str(),
        "resources": db::i(db::at(r, "n")).unwrap_or(0),
    })).collect::<Vec<_>>()}))
}

/// The resources with all these tags (newest first): `[{"id", "ref", "kind", "name", "tags"}]`.
pub fn tagged(st: &Store, tags: &[String], limit: i64) -> Result<Value> {
    let want: Vec<String> = tags.iter().filter_map(|t| tag_norm(t)).collect();
    if want.is_empty() {
        return Err(value_error("which tags? (tag)"));
    }
    if !schema::here(st)?.present() {
        return Ok(json!({"tags": want, "resources": []}));
    }
    let mut sql = String::from(
        "SELECT r.id, r.kind, COALESCE(r.title, r.name) AS name, f.data FROM resource_facts f JOIN resources r \
         ON r.id = f.resource_id WHERE f.source = 'user' AND f.producer = 'user' AND json_valid(f.data)",
    );
    let mut args = Vec::new();
    for t in &want {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM json_each(f.data, '$.tags') x WHERE x.type = 'text' AND lower(x.value) = ?)",
        );
        args.push(Py::Str(t.clone()));
    }
    sql.push_str(" ORDER BY f.at DESC, r.id DESC LIMIT ?");
    args.push(int(limit.clamp(1, 5000)));
    let rows = db::all(st, &sql, &args)?;
    Ok(json!({"tags": want, "resources": rows.iter().map(|r| {
        let id = db::i(db::at(r, "id")).unwrap_or(0);
        let data = json_of(db::at(r, "data"));
        json!({
            "id": id,
            "ref": format!("x{id}"),
            "kind": db::at(r, "kind").to_str(),
            "name": match db::at(r, "name") { Py::None => Value::Null, n => Value::String(n.to_str()) },
            "tags": tags_of(data.get(TAGS)),
        })
    }).collect::<Vec<_>>()}))
}
