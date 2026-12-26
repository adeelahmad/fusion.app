//! People a resource is about (ADR-122): the user assigns a document or an email to one or more people, and each
//! person's page lists it under Resources, as it lists the recordings they speak in. A person is a `voices` row, the
//! one person record voices, faces, names and email addresses point to (never a second identity).
//!
//! The table is `resource_people` (schema v7). Its one relation so far is `about`.
//! A person's resources also take in the emails they're in, found through the addresses linked to them
//! (fusion-mail's `mail_people` and `mail_addresses`, read when those tables are there).

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::{Dict, Py};

use crate::model::{self, Ref};
use crate::schema;

/// The one relation for now: the resource is about this person (or concerns them).
pub const ABOUT: &str = "about";

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn table_there(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

/// The resource row's id that `r` names (a recording's own link row; none: it has no resource row yet).
fn resource_id(st: &Store, r: Ref) -> Result<i64> {
    let id = match r {
        Ref::Resource(i) => db::one(st, "SELECT id FROM resources WHERE id = ?", &[int(i)])?
            .and_then(|row| db::i(db::at(&row, "id"))),
        Ref::Media(m) => model::link_of(st, m)?,
    };
    id.ok_or_else(|| db::lookup_error(format!("{r} isn't in the catalogue")))
}

/// The person called `name` (made when there's no one by that name yet): their `voices` id.
pub fn person(st: &Store, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(db::value_error("a person's name is needed"));
    }
    if let Some(r) = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[s(name)],
    )? && let Some(id) = db::i(db::at(&r, "id"))
    {
        return Ok(id);
    }
    let t = now();
    db::exec(
        st,
        "INSERT INTO voices(name, created, updated) VALUES (?, ?, ?)",
        &[s(name), Py::Float(t), Py::Float(t)],
    )?;
    db::i(&db::scalar(
        st,
        "SELECT id FROM voices WHERE name = ? ORDER BY id DESC LIMIT 1",
        &[s(name)],
    )?)
    .ok_or_else(|| PyError::new("RuntimeError", "the person wasn't made"))
}

/// Who a resource is about: `[{voice_id, name, relation, by, at}]`, by name.
pub fn of_resource(st: &Store, r: Ref) -> Result<Vec<Py>> {
    if !schema::here(st)?.has(7) {
        return Ok(Vec::new());
    }
    let Ok(id) = resource_id(st, r) else {
        return Ok(Vec::new());
    };
    let rows = db::all(
        st,
        "SELECT p.voice_id, v.name, p.relation, p.by, p.at FROM resource_people p JOIN voices v ON v.id = p.voice_id \
         WHERE p.resource_id = ? ORDER BY v.name COLLATE NOCASE",
        &[int(id)],
    )?;
    Ok(rows.into_iter().map(Py::Dict).collect())
}

/// The resource is about exactly these people now (by name; a new name makes the person): who it's about, after.
pub fn set(st: &Store, r: Ref, names: &[String], by: &str) -> Result<Vec<Py>> {
    schema::ensure(st)?;
    let id = resource_id(st, r)?;
    let mut ids = Vec::new();
    for n in names {
        let n = n.trim();
        if n.is_empty() {
            continue;
        }
        let v = person(st, n)?;
        if !ids.contains(&v) {
            ids.push(v);
        }
    }
    let kept = db::all(
        st,
        "SELECT voice_id FROM resource_people WHERE resource_id = ? AND relation = ?",
        &[int(id), s(ABOUT)],
    )?;
    for row in kept {
        let Some(v) = db::i(db::at(&row, "voice_id")) else {
            continue;
        };
        if !ids.contains(&v) {
            db::exec(
                st,
                "DELETE FROM resource_people WHERE resource_id = ? AND voice_id = ? AND relation = ?",
                &[int(id), int(v), s(ABOUT)],
            )?;
        }
    }
    for v in &ids {
        db::exec(
            st,
            "INSERT OR IGNORE INTO resource_people(resource_id, voice_id, relation, by, at) VALUES (?, ?, ?, ?, ?)",
            &[int(id), int(*v), s(ABOUT), s(by), Py::Float(now())],
        )?;
    }
    db::commit(st)?;
    of_resource(st, Ref::Resource(id))
}

/// The person's resources, newest first: the ones assigned to them, the files a workflow heard them in, then the emails
/// they're in through their addresses, each once: `{total, items: [{ref, resource_id, kind, name, title, dated, mime, how}]}`. `how` is
/// `about` (assigned), `heard in it` (a workflow's voiceprint is theirs) or `in the email` (from, to or cc through a linked address).
pub fn of_person(st: &Store, name: &str, kind: Option<&str>, limit: i64) -> Result<Py> {
    let empty = || {
        let mut d = Dict::new();
        d.insert(s("total"), int(0));
        d.insert(s("items"), Py::List(Vec::new()));
        Py::Dict(d)
    };
    let Some(v) = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[s(name.trim())],
    )?
    .and_then(|r| db::i(db::at(&r, "id"))) else {
        return Err(db::lookup_error(format!(
            "no person called {}",
            name.trim()
        )));
    };
    if !schema::here(st)?.present() {
        return Ok(empty());
    }
    let mut parts = Vec::new();
    let mut args = Vec::new();
    if schema::here(st)?.has(7) {
        parts.push("SELECT resource_id AS rid, 'about' AS how, 0 AS rank FROM resource_people WHERE voice_id = ?");
        args.push(int(v));
    }
    if table_there(st, "voice_prints")? {
        parts.push("SELECT DISTINCT resource_id AS rid, 'heard in it' AS how, 1 AS rank FROM voice_prints WHERE voice_id = ?");
        args.push(int(v));
    }
    if table_there(st, "mail_people")? && table_there(st, "mail_addresses")? {
        parts.push(
            "SELECT DISTINCT mp.resource_id AS rid, 'in the email' AS how, 1 AS rank FROM mail_people mp \
             JOIN mail_addresses ma ON ma.address = mp.address WHERE ma.voice_id = ?",
        );
        args.push(int(v));
    }
    if parts.is_empty() {
        return Ok(empty());
    }
    let kind_sql = if kind.is_some() { "AND r.kind = ?" } else { "" };
    if let Some(k) = kind {
        args.push(s(k));
    }
    let sql = format!(
        "SELECT r.id AS resource_id, r.kind, r.name, r.title, r.dated, r.mime, r.first_seen, \
         (SELECT h.how FROM ({u}) h WHERE h.rid = r.id ORDER BY h.rank LIMIT 1) AS how \
         FROM resources r WHERE r.id IN (SELECT rid FROM ({u})) {kind_sql} \
         ORDER BY COALESCE(r.dated, r.first_seen) DESC, r.id DESC",
        u = parts.join(" UNION ALL ")
    );
    // the union appears twice: its arguments twice, then the kind
    let n = parts.len();
    let mut all_args: Vec<Py> = args[..n].to_vec();
    all_args.extend(args[..n].iter().cloned());
    all_args.extend(args[n..].iter().cloned());
    let rows = db::all(st, &sql, &all_args)?;
    let total = rows.len() as i64;
    let items = rows
        .into_iter()
        .take(usize::try_from(limit.clamp(1, 1000)).unwrap_or(200))
        .map(|mut r| {
            let id = db::i(db::at(&r, "resource_id")).unwrap_or(0);
            r.insert(s("ref"), s(format!("x{id}")));
            Py::Dict(r)
        })
        .collect();
    let mut d = Dict::new();
    d.insert(s("total"), int(total));
    d.insert(s("items"), Py::List(items));
    Ok(Py::Dict(d))
}
