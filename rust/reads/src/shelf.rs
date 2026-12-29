//! What a collection keeps beside its members (ADR-175), so it can hold anything and be arranged by hand: things that
//! aren't files (a person, a topic, a dataset, a workflow, another collection), your own order, its saved views, and
//! whether its rules pick files as well as recordings.
//!
//! Recordings stay in `collection_items` and `collection_members`, and other files in `collection_resources`: nothing
//! about those changes. The tables here are the catalogue extension `fusion_shelf` (ADR-025's mechanism), made the
//! first time something is written: a collection nobody arranged answers from the tables it always had. Its columns
//! are ordinary field definitions (`field_defs`, [`crate::fieldsets::ITEM`]) and their values `field_data`.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::py::{int, s};

/// The meta key a catalogue with arranged collections has.
pub const KEY: &str = "fusion_shelf";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS collection_things (
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  target TEXT NOT NULL,                  -- c2 | v3 | e7 | t9 | g3 | d4 | f:<id> (as homes' filings)
  at REAL,
  PRIMARY KEY (collection_id, target));
CREATE TABLE IF NOT EXISTS collection_order (
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  target TEXT NOT NULL,                  -- m12 | x45 | or one of the above
  position REAL NOT NULL,
  PRIMARY KEY (collection_id, target));
CREATE TABLE IF NOT EXISTS collection_views (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,                    -- list | gallery | table | board
  settings TEXT NOT NULL DEFAULT '{}',   -- JSON: sort, dir, group, filter, columns
  position REAL NOT NULL DEFAULT 0,
  created REAL, updated REAL);
CREATE INDEX IF NOT EXISTS collection_views_of ON collection_views(collection_id);
CREATE TABLE IF NOT EXISTS collection_options (
  collection_id INTEGER PRIMARY KEY REFERENCES collections(id) ON DELETE CASCADE,
  rule_files INTEGER NOT NULL DEFAULT 0); -- 1: its rules pick files too, not only recordings
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

pub const EXTENSION: Extension = Extension {
    name: "fusion_shelf",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// The ways a view shows a collection.
pub const VIEWS: [&str; 4] = ["list", "gallery", "table", "board"];

fn now() -> Py {
    Py::Float(fusion_catalogue::clock::time())
}

/// A collection is going: what names it goes too (its own rows here go with it, by their foreign keys).
pub fn forget(st: &Store, cid: i64) -> Result<()> {
    let mine = s(format!("c{cid}"));
    db::exec(
        st,
        "DELETE FROM field_data WHERE def_id IN (SELECT id FROM field_defs WHERE scope = ? AND subtype = ?)",
        &[s(crate::fieldsets::ITEM), mine.clone()],
    )?;
    db::exec(
        st,
        "DELETE FROM field_defs WHERE scope = ? AND subtype = ?",
        &[s(crate::fieldsets::ITEM), mine.clone()],
    )?;
    if SCHEMA.present(st)? {
        for table in ["collection_things", "collection_order"] {
            db::exec(
                st,
                &format!("DELETE FROM {table} WHERE target = ? OR collection_id = ?"),
                &[mine.clone(), int(cid)],
            )?;
        }
        for table in ["collection_views", "collection_options"] {
            db::exec(
                st,
                &format!("DELETE FROM {table} WHERE collection_id = ?"),
                &[int(cid)],
            )?;
        }
    }
    Ok(())
}

// ───────────── files ─────────────

/// Brings the files a collection's rules pick up to date.
pub type Refresh = fn(&Store, i64) -> Result<()>;
static REFRESH: std::sync::OnceLock<Refresh> = std::sync::OnceLock::new();

/// Who brings rule files up to date (fusion-steps, whose search language the rules are in). The first one stays.
pub fn refresh_with(f: Refresh) {
    REFRESH.get_or_init(|| f);
}

/// A file in a collection that isn't a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub dated: Option<f64>,
}

impl File {
    /// "2024-05-03", or "undated".
    pub fn day(&self) -> Result<String> {
        match self.dated {
            Some(t) if t != 0.0 => crate::ai::local_date(t, false),
            _ => Ok("undated".into()),
        }
    }
}

/// A collection's files that aren't recordings, oldest first (its rules' files brought up to date).
pub fn files(st: &Store, cid: i64) -> Result<Vec<File>> {
    if let Some(f) = REFRESH.get() {
        f(st, cid)?;
    }
    let there = db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'collection_resources'",
        &[],
    )?;
    if there.is_none() {
        return Ok(Vec::new());
    }
    Ok(db::rows(
        st,
        "SELECT r.id, r.kind, COALESCE(NULLIF(r.title, ''), r.name, ''), r.dated FROM collection_resources c JOIN \
         resources r ON r.id = c.resource_id WHERE c.collection_id = ? AND c.how != 'excluded' AND r.media_id IS NULL \
         AND r.state = 'ok' ORDER BY r.dated IS NULL, r.dated, r.id",
        &[int(cid)],
    )?
    .iter()
    .filter_map(|r| {
        Some(File {
            id: i(&r[0])?,
            kind: r[1].to_str(),
            name: r[2].to_str(),
            dated: crate::py::number(&r[3]),
        })
    })
    .collect())
}

/// What a file says, a line each: `[x12 p.3] ...` (its text, never the lists of words found in it).
pub fn file_lines(st: &Store, id: i64) -> Result<Vec<String>> {
    if !crate::rag_texts::has_texts(st) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for r in db::rows(
        st,
        "SELECT page, text FROM resource_text WHERE resource_id = ? AND kind IN ('subject', 'page', 'body', 'cell', \
         'ocr', 'caption') ORDER BY CASE kind WHEN 'subject' THEN 0 ELSE 1 END, page, t0, id",
        &[int(id)],
    )? {
        let head = match i(&r[0]) {
            Some(p) => format!("[x{id} p.{p}]"),
            None => format!("[x{id}]"),
        };
        for line in pycompat::splitlines(&r[1].to_str()) {
            let line = pycompat::strip(line);
            if !line.is_empty() {
                out.push(format!("{head} {line}"));
            }
        }
    }
    Ok(out)
}

// ───────────── things that aren't files ─────────────

/// The things in a collection that aren't files, with when they came: `(target, at)`.
pub fn things(st: &Store, cid: i64) -> Result<Vec<(String, Option<f64>)>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    Ok(db::rows(
        st,
        "SELECT target, at FROM collection_things WHERE collection_id = ? ORDER BY at, target",
        &[int(cid)],
    )?
    .iter()
    .map(|r| (r[0].to_str(), crate::py::number(&r[1])))
    .collect())
}

/// The collections a thing that isn't a file is in (`c`).
pub fn holding(st: &Store, target: &str) -> Result<Vec<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    db::all(
        st,
        "SELECT collection_id AS c FROM collection_things WHERE target = ? ORDER BY at",
        &[s(target)],
    )
}

/// Every collection inside this one, however deep.
fn inside(st: &Store, cid: i64) -> Result<Vec<i64>> {
    Ok(db::rows(
        st,
        "WITH RECURSIVE w(id) AS (SELECT ?1 UNION SELECT CAST(substr(t.target, 2) AS INTEGER) FROM collection_things t \
         JOIN w ON t.collection_id = w.id WHERE t.target LIKE 'c%') SELECT id FROM w",
        &[int(cid)],
    )?
    .iter()
    .filter_map(|r| i(&r[0]))
    .collect())
}

pub fn add_things(st: &Store, cid: i64, targets: &[String]) -> Result<usize> {
    if targets.is_empty() {
        return Ok(0);
    }
    SCHEMA.ensure(st)?;
    for t in targets {
        if let Some(other) = t.strip_prefix('c').and_then(|n| n.parse::<i64>().ok())
            && inside(st, other)?.contains(&cid)
        {
            return Err(db::value_error(if other == cid {
                "A collection can't be inside itself."
            } else {
                "That collection already holds this one, so it can't go inside it."
            }));
        }
        if crate::homes::describe(st, t)?.is_none() {
            return Err(db::lookup_error(format!("There's no {t} to add.")));
        }
    }
    let mut n = 0;
    for t in targets {
        n += db::exec(
            st,
            "INSERT OR IGNORE INTO collection_things(collection_id, target, at) VALUES (?, ?, ?)",
            &[int(cid), s(t.clone()), now()],
        )?
        .rowcount
        .max(0) as usize;
    }
    touched(st, cid)?;
    Ok(n)
}

/// Taken out: things that aren't files, and any thing's place in the order.
pub fn drop_things(st: &Store, cid: i64, targets: &[String]) -> Result<usize> {
    if !SCHEMA.present(st)? {
        return Ok(0);
    }
    let mut n = 0;
    for t in targets {
        n += db::exec(
            st,
            "DELETE FROM collection_things WHERE collection_id = ? AND target = ?",
            &[int(cid), s(t.clone())],
        )?
        .rowcount
        .max(0) as usize;
        db::exec(
            st,
            "DELETE FROM collection_order WHERE collection_id = ? AND target = ?",
            &[int(cid), s(t.clone())],
        )?;
    }
    touched(st, cid)?;
    Ok(n)
}

fn touched(st: &Store, cid: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE collections SET updated = ? WHERE id = ?",
        &[now(), int(cid)],
    )?;
    db::commit(st)
}

// ───────────── your own order ─────────────

pub fn positions(st: &Store, cid: i64) -> Result<std::collections::HashMap<String, f64>> {
    if !SCHEMA.present(st)? {
        return Ok(std::collections::HashMap::new());
    }
    Ok(db::rows(
        st,
        "SELECT target, position FROM collection_order WHERE collection_id = ?",
        &[int(cid)],
    )?
    .iter()
    .filter_map(|r| Some((r[0].to_str(), crate::py::number(&r[1])?)))
    .collect())
}

/// These things' places (the rest keep theirs).
pub fn place(st: &Store, cid: i64, places: &[(String, f64)]) -> Result<()> {
    SCHEMA.ensure(st)?;
    let rows: Vec<Vec<Py>> = places
        .iter()
        .map(|(t, p)| vec![int(cid), s(t.clone()), Py::Float(*p)])
        .collect();
    db::many(
        st,
        "INSERT INTO collection_order(collection_id, target, position) VALUES (?, ?, ?) \
         ON CONFLICT(collection_id, target) DO UPDATE SET position = excluded.position",
        &rows,
    )?;
    touched(st, cid)
}

// ───────────── whether rules pick files ─────────────

pub fn rule_files(st: &Store, cid: i64) -> Result<bool> {
    if !SCHEMA.present(st)? {
        return Ok(false);
    }
    Ok(db::scalar(
        st,
        "SELECT COALESCE((SELECT rule_files FROM collection_options WHERE collection_id = ?), 0)",
        &[int(cid)],
    )?
    .truthy())
}

/// The collections whose rules pick files.
pub fn with_rule_files(st: &Store) -> Result<Vec<i64>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    Ok(db::rows(
        st,
        "SELECT collection_id FROM collection_options WHERE rule_files = 1",
        &[],
    )?
    .iter()
    .filter_map(|r| i(&r[0]))
    .collect())
}

pub fn set_rule_files(st: &Store, cid: i64, on: bool) -> Result<()> {
    SCHEMA.ensure(st)?;
    db::exec(
        st,
        "INSERT INTO collection_options(collection_id, rule_files) VALUES (?, ?) \
         ON CONFLICT(collection_id) DO UPDATE SET rule_files = excluded.rule_files",
        &[int(cid), int(i64::from(on))],
    )?;
    touched(st, cid)
}

// ───────────── saved views ─────────────

fn view_row(mut r: Dict) -> Dict {
    let settings = match db::loads(at(&r, "settings")) {
        Some(Py::Dict(d)) => d,
        _ => Dict::new(),
    };
    db::set(&mut r, "settings", Py::Dict(settings));
    r
}

pub fn views(st: &Store, cid: i64) -> Result<Vec<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        "SELECT id, name, kind, settings FROM collection_views WHERE collection_id = ? ORDER BY position, id",
        &[int(cid)],
    )?
    .into_iter()
    .map(view_row)
    .collect())
}

fn view_name(v: Option<&Py>) -> Result<Option<String>> {
    let Some(v) = v else { return Ok(None) };
    let n = pycompat::split_words(&crate::py::str_or_empty(v)).join(" ");
    if n.is_empty() {
        return Err(db::value_error("A view needs a name."));
    }
    if n.chars().count() > 60 {
        return Err(db::value_error("Keep the view's name under 60 characters."));
    }
    Ok(Some(n))
}

fn view_kind(v: Option<&Py>) -> Result<Option<String>> {
    let Some(v) = v else { return Ok(None) };
    let k = v.to_str();
    if VIEWS.contains(&k.as_str()) {
        Ok(Some(k))
    } else {
        Err(db::value_error(format!(
            "A view is one of {}, not {k}.",
            VIEWS.join(", ")
        )))
    }
}

fn view_settings(v: Option<&Py>) -> Result<Option<String>> {
    match v {
        None => Ok(None),
        Some(Py::Dict(d)) => {
            let t = db::dumps_u(&Py::Dict(d.clone()));
            if t.len() > 20_000 {
                return Err(db::value_error(
                    "That view's settings are too long to keep.",
                ));
            }
            Ok(Some(t))
        }
        Some(_) => Err(db::value_error(
            "settings: {sort, dir, group, filter, columns}",
        )),
    }
}

/// `{name, kind, settings}` kept as a view: the view.
pub fn add_view(st: &Store, cid: i64, d: &Dict) -> Result<Dict> {
    let name = view_name(Some(at(d, "name")))?.unwrap_or_default();
    let kind = view_kind(d.get_str("kind"))?.unwrap_or_else(|| "table".into());
    let settings = view_settings(d.get_str("settings"))?.unwrap_or_else(|| "{}".into());
    SCHEMA.ensure(st)?;
    let id = db::exec(
        st,
        "INSERT INTO collection_views(collection_id, name, kind, settings, position, created, updated) VALUES \
         (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(position), 0) + 1 FROM collection_views WHERE collection_id = ?1), ?5, ?5)",
        &[int(cid), s(name), s(kind), s(settings), now()],
    )?
    .lastrowid;
    db::commit(st)?;
    view(st, cid, id)
}

fn view(st: &Store, cid: i64, id: i64) -> Result<Dict> {
    views(st, cid)?
        .into_iter()
        .find(|v| i(at(v, "id")) == Some(id))
        .ok_or_else(|| db::lookup_error("This collection has no such view."))
}

pub fn edit_view(st: &Store, cid: i64, id: i64, d: &Dict) -> Result<Dict> {
    view(st, cid, id)?;
    let name = view_name(d.get_str("name"))?;
    let kind = view_kind(d.get_str("kind"))?;
    let settings = view_settings(d.get_str("settings"))?;
    db::exec(
        st,
        "UPDATE collection_views SET name = COALESCE(?, name), kind = COALESCE(?, kind), \
         settings = COALESCE(?, settings), updated = ? WHERE id = ?",
        &[
            crate::py::opt_s(name),
            crate::py::opt_s(kind),
            crate::py::opt_s(settings),
            now(),
            int(id),
        ],
    )?;
    db::commit(st)?;
    view(st, cid, id)
}

pub fn delete_view(st: &Store, cid: i64, id: i64) -> Result<()> {
    view(st, cid, id)?;
    db::exec(st, "DELETE FROM collection_views WHERE id = ?", &[int(id)])?;
    db::commit(st)
}
