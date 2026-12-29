//! pytts/fieldsets.py: fields on everything besides recordings (collections, people, names in the
//! graph and the links between them), each kind with its own set (field_defs) and values
//! (field_data, by target: c3, v5, e7, r9); and what a ref value points at.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::{self, at, set};
use crate::metadata as md;
use crate::py::{dict, int, s};

pub const SCOPES: [(&str, &str); 5] = [
    ("recording", "Recordings"),
    ("collection", "Collections"),
    ("person", "People"),
    ("entity", "Names in the graph"),
    ("link", "Links"),
];

/// A column of one collection (ADR-175): its sub-type is the collection (`c3`), its targets whatever the collection
/// holds. Not among [`SCOPES`]: it's shown and changed on the collection's page, not among the kinds of fields.
pub const ITEM: &str = "item";

fn scope_label(scope: &str) -> &'static str {
    if scope == ITEM {
        return "This collection's columns";
    }
    SCOPES
        .iter()
        .find(|(k, _)| *k == scope)
        .map_or("", |(_, v)| v)
}

fn prefix_kind(p: char) -> &'static str {
    match p {
        'm' => "recording",
        'c' => "collection",
        'v' => "person",
        'e' => "entity",
        _ => "link",
    }
}

/// `TARGET.match(text)`: (prefix letter, id).
fn target(text: &str) -> Option<(char, i64)> {
    let m = pycompat::re!(r"^([mcver])([1-9][0-9]*)$").search(text)?;
    let p = m.group(1)?.chars().next()?;
    Some((p, m.group(2)?.parse().ok()?))
}

/// 'e12' -> ('entity', 12).
pub fn parse(t: &str) -> Result<(&'static str, i64)> {
    target(pycompat::strip(t)).map(|(p, n)| (prefix_kind(p), n)).ok_or_else(|| {
        db::value_error("a target is like m12 (a recording), c3 (a collection), v5 (a person), e7 (a name in the graph) or r9 (a link)")
    })
}

fn check_scope(scope: &str) -> Result<()> {
    if scope == ITEM || SCOPES.iter().any(|(k, _)| *k == scope) {
        Ok(())
    } else {
        Err(db::value_error(format!(
            "which kind? {}",
            SCOPES
                .iter()
                .map(|(k, _)| *k)
                .collect::<Vec<_>>()
                .join(", ")
        )))
    }
}

pub fn stem(name: &Py) -> String {
    let n = if name.truthy() {
        name.to_str()
    } else {
        String::new()
    };
    if pycompat::re!(r"\.[A-Za-z0-9]{2,4}$").is_match(&n) {
        n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
    } else {
        n
    }
}

/// {ref: {ref, kind, name, href}} for recordings, collections, people, names, links and files that aren't recordings
/// (`x12`), in that order (unknown ones left out).
pub fn resolve(st: &Store, refs: &[String]) -> Result<indexmap::IndexMap<String, Py>> {
    let mut by: Vec<(char, Vec<i64>)> = Vec::new();
    let mut seen: Vec<&String> = Vec::new();
    let mut files: Vec<i64> = Vec::new();
    for r in refs {
        if seen.contains(&r) {
            continue;
        }
        seen.push(r);
        if let Some(n) = r.strip_prefix('x').and_then(|n| n.parse().ok()) {
            files.push(n);
        }
        if let Some((p, n)) = target(r) {
            match by.iter_mut().find(|(k, _)| *k == p) {
                Some((_, v)) => v.push(n),
                None => by.push((p, vec![n])),
            }
        }
    }
    let ids = |p: char| by.iter().find(|(k, _)| *k == p).map(|(_, v)| v.clone());
    let rows = |sql: &str, ids: &[i64]| {
        db::all(
            st,
            &format!("{sql} IN (SELECT value FROM json_each(?))"),
            &[s(db::ids_json(ids))],
        )
    };
    let mut out = indexmap::IndexMap::new();
    if let Some(v) = ids('m').filter(|v| !v.is_empty()) {
        for r in rows(
            "SELECT id, COALESCE(title, name) AS name, dated FROM media WHERE id",
            &v,
        )? {
            let id = at(&r, "id").to_str();
            out.insert(
                format!("m{id}"),
                dict([
                    ("ref", s(format!("m{id}"))),
                    ("kind", s("recording")),
                    ("name", s(stem(at(&r, "name")))),
                    ("href", s(format!("/file/{id}"))),
                ]),
            );
        }
    }
    if let Some(v) = ids('c').filter(|v| !v.is_empty()) {
        for r in rows("SELECT id, name FROM collections WHERE id", &v)? {
            let id = at(&r, "id").to_str();
            out.insert(
                format!("c{id}"),
                dict([
                    ("ref", s(format!("c{id}"))),
                    ("kind", s("collection")),
                    ("name", at(&r, "name").clone()),
                    ("href", s(format!("/collections/{id}"))),
                ]),
            );
        }
    }
    if let Some(v) = ids('v').filter(|v| !v.is_empty()) {
        for r in rows("SELECT id, name FROM voices WHERE id", &v)? {
            let id = at(&r, "id").to_str();
            out.insert(
                format!("v{id}"),
                dict([
                    ("ref", s(format!("v{id}"))),
                    ("kind", s("person")),
                    ("name", at(&r, "name").clone()),
                    (
                        "href",
                        s(format!("/people/{}", db::quote(&at(&r, "name").to_str()))),
                    ),
                ]),
            );
        }
    }
    if let Some(v) = ids('e').filter(|v| !v.is_empty()) {
        for r in rows(
            "SELECT id, name, type, voice_id FROM kg_entities WHERE id",
            &v,
        )? {
            let id = at(&r, "id").to_str();
            let node = if at(&r, "voice_id").truthy() {
                format!("v{}", at(&r, "voice_id").to_str())
            } else {
                format!("e{id}")
            };
            out.insert(
                format!("e{id}"),
                dict([
                    ("ref", s(format!("e{id}"))),
                    ("kind", s("entity")),
                    ("name", at(&r, "name").clone()),
                    ("type", at(&r, "type").clone()),
                    ("href", s(format!("/graph/node/{node}"))),
                ]),
            );
        }
    }
    if let Some(v) = ids('r').filter(|v| !v.is_empty()) {
        for r in rows(
            "SELECT r.id, r.type, a.name AS a, b.name AS b FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE r.id",
            &v,
        )? {
            let id = at(&r, "id").to_str();
            out.insert(
                format!("r{id}"),
                dict([
                    ("ref", s(format!("r{id}"))),
                    ("kind", s("link")),
                    (
                        "name",
                        s(format!(
                            "{} {} {}",
                            at(&r, "a").to_str(),
                            at(&r, "type").to_str(),
                            at(&r, "b").to_str()
                        )),
                    ),
                    ("href", Py::None),
                ]),
            );
        }
    }
    if !files.is_empty()
        && db::one(
            st,
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'resources'",
            &[],
        )?
        .is_some()
    {
        for r in rows(
            "SELECT id, COALESCE(NULLIF(title, ''), name) AS name FROM resources WHERE id",
            &files,
        )? {
            let id = at(&r, "id").to_str();
            out.insert(
                format!("x{id}"),
                dict([
                    ("ref", s(format!("x{id}"))),
                    ("kind", s("file")),
                    ("name", s(stem(at(&r, "name")))),
                    ("href", s(format!("/resource/x{id}"))),
                ]),
            );
        }
    }
    crate::links::names(st, refs, &mut out)?;
    Ok(out)
}

/// What decides a target's own fields: a name's type (Person, Location...) or a link's type.
pub fn subtype_of(st: &Store, scope: &str, ident: i64) -> Result<String> {
    let sql = match scope {
        "entity" => "SELECT type FROM kg_entities WHERE id = ?",
        "link" => "SELECT type FROM kg_relations WHERE id = ?",
        _ => return Ok(String::new()),
    };
    Ok(db::one(st, sql, &[int(ident)])?.map_or(String::new(), |r| at(&r, "type").to_str()))
}

fn row(mut r: Dict) -> Result<Dict> {
    let o = db::loads_or(at(&r, "options"), Py::Dict(Dict::new()))?;
    set(&mut r, "options", o);
    Ok(r)
}

/// A kind's fields: all of them (subtype None), or those a sub-type has.
pub fn defs(st: &Store, scope: &str, subtype: Option<&str>) -> Result<Vec<Dict>> {
    check_scope(scope)?;
    if scope == "recording" {
        return md::fields(st, None);
    }
    let mut where_ = "d.scope = ?".to_string();
    let mut args = vec![s(scope)];
    if let Some(t) = subtype {
        where_ += " AND (d.subtype = '' OR d.subtype = ? COLLATE NOCASE)";
        args.push(s(t));
    }
    db::all(
        st,
        &format!("SELECT d.*, (SELECT COUNT(*) FROM field_data v WHERE v.def_id = d.id) AS used FROM field_defs d WHERE {where_} ORDER BY d.subtype != '', d.subtype, d.position, d.id"),
        &args,
    )?
    .into_iter()
    .map(row)
    .collect()
}

pub fn def_by_name(st: &Store, scope: &str, name: &str, subtype: &str) -> Result<Option<Dict>> {
    db::one(
        st,
        "SELECT * FROM field_defs WHERE scope = ? AND subtype = ? COLLATE NOCASE AND name = ? COLLATE NOCASE",
        &[s(scope), s(subtype), s(name)],
    )?
    .map(row)
    .transpose()
}

/// The fields a target has, set or not, with its values (links resolved).
pub fn get(st: &Arc<Store>, t: &str) -> Result<Py> {
    let (scope, ident) = parse(t)?;
    if scope == "recording" {
        let rows = md::values(st, ident)?;
        return Ok(dict([
            ("target", s(t)),
            ("scope", s(scope)),
            ("subtype", s("")),
            ("fields", Py::List(rows.into_iter().map(Py::Dict).collect())),
        ]));
    }
    let subtype = subtype_of(st, scope, ident)?;
    let mut rows = db::all(
        st,
        "SELECT d.id, d.name, d.label, d.type, d.options, d.help, d.subtype, v.value, v.updated FROM field_defs d LEFT JOIN field_data v ON v.def_id = d.id AND v.target = ? WHERE d.scope = ? AND (d.subtype = '' OR d.subtype = ? COLLATE NOCASE) ORDER BY d.subtype != '', d.position, d.id",
        &[s(t), s(scope), s(subtype.clone())],
    )?;
    for r in &mut rows {
        md::inherit(r)?;
    }
    md::with_refs(st, &mut rows)?;
    Ok(dict([
        ("target", s(t)),
        ("scope", s(scope)),
        ("subtype", s(subtype)),
        ("fields", Py::List(rows.into_iter().map(Py::Dict).collect())),
    ]))
}

fn exists(st: &Store, scope: &str, ident: i64) -> Result<()> {
    let table = match scope {
        "collection" => "collections",
        "person" => "voices",
        "entity" => "kg_entities",
        _ => "kg_relations",
    };
    if db::one(
        st,
        &format!("SELECT 1 FROM {table} WHERE id = ?"),
        &[int(ident)],
    )?
    .is_none()
    {
        return Err(db::lookup_error(format!("no such {scope}")));
    }
    Ok(())
}

/// {field name: value} on one target (None or "" removes it); a field it doesn't have is refused.
pub fn put(st: &Arc<Store>, t: &str, changes: &Py) -> Result<Py> {
    let Py::Dict(ch) = changes else {
        return Err(db::value_error("changes: {field name: value}"));
    };
    if ch.is_empty() {
        return Err(db::value_error("changes: {field name: value}"));
    }
    let (scope, ident) = parse(t)?;
    if scope == "recording" {
        let mine: Vec<String> = md::values(st, ident)?
            .iter()
            .map(|f| at(f, "name").to_str().to_lowercase())
            .collect();
        let missing: Vec<String> = ch
            .iter()
            .map(|(k, _)| k.to_str())
            .filter(|k| !mine.contains(&k.to_lowercase()) && !mine.contains(&md::slug(k)))
            .collect();
        if !missing.is_empty() {
            return Err(db::lookup_error(format!(
                "this recording has no field {}",
                missing.join(", ")
            )));
        }
        return md::set_values(st, &[ident], ch, false, None);
    }
    exists(st, scope, ident)?;
    let subtype = subtype_of(st, scope, ident)?;
    let now = fusion_catalogue::clock::time();
    let mut done = Dict::new();
    for (key, value) in ch.iter() {
        let key = key.to_str();
        let d = match def_by_name(st, scope, &key, &subtype)? {
            Some(d) => Some(d),
            None => match def_by_name(st, scope, &key, "")? {
                Some(d) => Some(d),
                None => match def_by_name(st, scope, &md::slug(&key), &subtype)? {
                    Some(d) => Some(d),
                    None => def_by_name(st, scope, &md::slug(&key), "")?,
                },
            },
        };
        let Some(d) = d else {
            return Err(db::lookup_error(format!(
                "{} have no field {key}{}",
                scope_label(scope).to_lowercase(),
                if subtype.is_empty() {
                    String::new()
                } else {
                    format!(" (for {subtype})")
                }
            )));
        };
        let opts = match at(&d, "options") {
            Py::Dict(o) => Some(o.clone()),
            _ => None,
        };
        let stored = md::clean(&at(&d, "type").to_str(), value, opts.as_ref())?;
        match &stored {
            None => {
                db::exec(
                    st,
                    "DELETE FROM field_data WHERE def_id = ? AND target = ?",
                    &[at(&d, "id").clone(), s(t)],
                )?;
            }
            Some(v) => {
                db::exec(
                    st,
                    "INSERT INTO field_data(def_id, target, value, updated) VALUES (?, ?, ?, ?) ON CONFLICT(def_id, target) DO UPDATE SET value = excluded.value, updated = excluded.updated",
                    &[at(&d, "id").clone(), s(t), s(v.clone()), Py::Float(now)],
                )?;
            }
        }
        let shown = stored
            .as_ref()
            .and_then(|v| pycompat::json_loads(v).ok())
            .unwrap_or(Py::None);
        done.insert(at(&d, "name").clone(), shown);
    }
    db::commit(st)?;
    Ok(dict([("target", s(t)), ("fields", Py::Dict(done))]))
}

/// A target that's gone (a collection deleted, a link removed): its values go too.
pub fn forget(st: &Store, t: &str) -> Result<()> {
    db::exec(st, "DELETE FROM field_data WHERE target = ?", &[s(t)])?;
    Ok(())
}

/// When two become one (a merge): the gone one's values move to the kept one where it has none.
pub fn move_values(st: &Store, gone: &str, kept: &str) -> Result<()> {
    db::exec(
        st,
        "UPDATE OR IGNORE field_data SET target = ? WHERE target = ?",
        &[s(kept), s(gone)],
    )?;
    db::exec(st, "DELETE FROM field_data WHERE target = ?", &[s(gone)])?;
    Ok(())
}

// --------------------------------------------------------------------------- defining fields

#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn add_def(
    st: &Store,
    scope: &str,
    label: &str,
    ftype: &str,
    options: &Py,
    help: &str,
    name: &str,
    subtype: &str,
) -> Result<Py> {
    check_scope(scope)?;
    if scope == "recording" {
        return Err(db::value_error(
            "recordings' fields are added through metadata (POST /api/fields)",
        ));
    }
    let label = pycompat::strip(if label.is_empty() { name } else { label }).to_string();
    if label.is_empty() {
        return Err(db::value_error("a field needs a name"));
    }
    if !md::TYPES.contains(&ftype) {
        return Err(db::value_error(format!("type: {}", md::TYPES.join(", "))));
    }
    let name = pycompat::strip(&if name.is_empty() {
        md::slug(&label)
    } else {
        name.to_string()
    })
    .to_string();
    if !md::good_name(&name) {
        return Err(db::value_error(
            "a field's short name is letters, digits, _ or -, starting with a letter",
        ));
    }
    let subtype = pycompat::strip(subtype).to_string();
    if def_by_name(st, scope, &name, &subtype)?.is_some()
        || (!subtype.is_empty() && def_by_name(st, scope, &name, "")?.is_some())
    {
        return Err(db::value_error(format!(
            "{} have a field called {name} already",
            pycompat::lower(scope_label(scope))
        )));
    }
    let top = db::scalar(
        st,
        "SELECT COALESCE(MAX(position), 0) + 1 AS n FROM field_defs WHERE scope = ?",
        &[s(scope)],
    )?;
    db::exec(
        st,
        "INSERT INTO field_defs(scope, subtype, name, label, type, options, help, position, created) VALUES \
         (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            s(scope),
            s(subtype.clone()),
            s(name.clone()),
            s(label),
            s(ftype),
            s(db::dumps(&Py::Dict(md::with_default(ftype, options)?))),
            s(help),
            top,
            Py::Float(fusion_catalogue::clock::time()),
        ],
    )?;
    db::commit(st)?;
    Ok(def_by_name(st, scope, &name, &subtype)?.map_or(Py::None, Py::Dict))
}

pub fn update_def(st: &Store, def_id: i64, kw: &Dict) -> Result<Py> {
    let Some(cur) = db::one(st, "SELECT * FROM field_defs WHERE id = ?", &[int(def_id)])? else {
        return Err(db::lookup_error("no such field"));
    };
    let mut sets: Vec<(&str, Py)> = Vec::new();
    let label = pycompat::strip(&crate::py::str_or_empty(at(kw, "label"))).to_string();
    if !label.is_empty() {
        sets.push(("label", s(label)));
    }
    if let Some(h) = kw.get_str("help") {
        sets.push(("help", s(crate::py::str_or_empty(h))));
    }
    if let Some(p) = kw.get_str("position") {
        let n = crate::py::py_int(p).map_err(|e| {
            db::value_error(e.split_once(": ").map_or(e.as_str(), |x| x.1).to_string())
        })?;
        sets.push(("position", int(n)));
    }
    let given = at(kw, "type");
    let ftype = if given.truthy() {
        given.clone()
    } else {
        at(&cur, "type").clone()
    };
    if let Some(o) = kw.get_str("options") {
        sets.push((
            "options",
            s(db::dumps(&Py::Dict(md::with_default(&ftype.to_str(), o)?))),
        ));
    }
    if ftype != *at(&cur, "type") {
        let t = ftype.to_str();
        if !matches!(ftype, Py::Str(_)) || !md::TYPES.contains(&t.as_str()) {
            return Err(db::value_error(format!("type: {}", md::TYPES.join(", "))));
        }
        let opts: Option<Dict> = match kw.get_str("options").filter(|o| o.truthy()) {
            Some(Py::Dict(d)) => Some(d.clone()),
            Some(_) => None,
            None => match db::loads_or(at(&cur, "options"), Py::Dict(Dict::new()))? {
                Py::Dict(d) => Some(d),
                _ => None,
            },
        };
        let old_type = at(&cur, "type").to_str();
        for r in db::all(
            st,
            "SELECT target, value FROM field_data WHERE def_id = ?",
            &[int(def_id)],
        )? {
            let raw = at(&r, "value");
            let first = (|| -> Result<Option<String>> {
                let v = if raw.truthy() {
                    db::loads_or(raw, Py::None)?
                } else {
                    Py::None
                };
                md::clean(&t, &v, opts.as_ref())
            })();
            let v = match first {
                Ok(v) => v,
                Err(e)
                    if matches!(
                        e.kind,
                        "ValueError" | "TypeError" | "json.decoder.JSONDecodeError"
                    ) =>
                {
                    if t == "text" || t == "longtext" {
                        md::clean(&t, &s(md::shown(&old_type, raw)), opts.as_ref())?
                    } else {
                        None
                    }
                }
                Err(e) => return Err(e),
            };
            match v {
                None => {
                    db::exec(
                        st,
                        "DELETE FROM field_data WHERE def_id = ? AND target = ?",
                        &[int(def_id), at(&r, "target").clone()],
                    )?;
                }
                Some(v) => {
                    db::exec(
                        st,
                        "UPDATE field_data SET value = ? WHERE def_id = ? AND target = ?",
                        &[s(v), int(def_id), at(&r, "target").clone()],
                    )?;
                }
            }
        }
        sets.push(("type", s(t)));
    }
    if !sets.is_empty() {
        let cols = sets
            .iter()
            .map(|(k, _)| format!("{k} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
        args.push(int(def_id));
        db::exec(
            st,
            &format!("UPDATE field_defs SET {cols} WHERE id = ?"),
            &args,
        )?;
        db::commit(st)?;
    }
    match db::one(st, "SELECT * FROM field_defs WHERE id = ?", &[int(def_id)])? {
        Some(r) => Ok(Py::Dict(row(r)?)),
        None => Err(PyError::new(
            "TypeError",
            "'NoneType' object does not support item assignment",
        )),
    }
}

pub fn delete_def(st: &Store, def_id: i64) -> Result<Py> {
    let n = db::scalar(
        st,
        "SELECT COUNT(*) AS n FROM field_data WHERE def_id = ?",
        &[int(def_id)],
    )?;
    db::exec(
        st,
        "DELETE FROM field_data WHERE def_id = ?",
        &[int(def_id)],
    )?;
    db::exec(st, "DELETE FROM field_defs WHERE id = ?", &[int(def_id)])?;
    db::commit(st)?;
    Ok(n)
}
