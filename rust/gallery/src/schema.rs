//! The `fusion_gallery` catalogue extension (ADR-025's mechanism, ADR-195), made the first time something writes.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use fusion_reads::db;
use pycompat::Py;

pub const KEY: &str = "fusion_gallery_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS gallery_items (
  ref TEXT PRIMARY KEY,   -- x12 (a picture) or m3 (a video)
  archived REAL,          -- when it was put away: out of the days, still in albums and search
  edit TEXT,              -- JSON (edit.rs): how it's shown; the file itself is never changed
  updated REAL NOT NULL);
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

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_gallery",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// What's kept about one picture or video.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    pub archived: bool,
    pub edit: Option<String>,
    pub updated: f64,
}

fn kept_of(row: &[Py]) -> Kept {
    Kept {
        archived: !matches!(row.first(), None | Some(Py::None)),
        edit: row
            .get(1)
            .filter(|v| !matches!(v, Py::None))
            .map(Py::to_str),
        updated: row
            .get(2)
            .and_then(fusion_reads::py::number)
            .unwrap_or_default(),
    }
}

/// Everything kept, by ref.
pub fn all(st: &Store) -> Result<HashMap<String, Kept>> {
    if !SCHEMA.present(st)? {
        return Ok(HashMap::new());
    }
    Ok(db::rows(
        st,
        "SELECT archived, edit, updated, ref FROM gallery_items",
        &[],
    )?
    .iter()
    .map(|r| (r[3].to_str(), kept_of(r)))
    .collect())
}

/// What's kept about one.
pub fn of(st: &Store, r: &str) -> Result<Kept> {
    if !SCHEMA.present(st)? {
        return Ok(Kept::default());
    }
    Ok(db::rows(
        st,
        "SELECT archived, edit, updated FROM gallery_items WHERE ref = ?",
        &[Py::Str(r.into())],
    )?
    .first()
    .map(|r| kept_of(r))
    .unwrap_or_default())
}

/// Puts these away, or back among the days.
pub fn archive(st: &Store, refs: &[String], on: bool) -> Result<()> {
    SCHEMA.ensure(st)?;
    let now = fusion_catalogue::clock::time();
    let at = if on { Py::Float(now) } else { Py::None };
    let rows: Vec<Vec<Py>> = refs
        .iter()
        .map(|r| vec![Py::Str(r.clone()), at.clone(), Py::Float(now)])
        .collect();
    db::many(
        st,
        "INSERT INTO gallery_items(ref, archived, updated) VALUES (?, ?, ?) ON CONFLICT(ref) DO UPDATE SET \
         archived = excluded.archived, updated = excluded.updated",
        &rows,
    )?;
    db::commit(st)
}

/// Keeps how a picture is shown; None: as it was taken.
pub fn set_edit(st: &Store, r: &str, edit: Option<&str>) -> Result<()> {
    SCHEMA.ensure(st)?;
    db::exec(
        st,
        "INSERT INTO gallery_items(ref, edit, updated) VALUES (?, ?, ?) ON CONFLICT(ref) DO UPDATE SET \
         edit = excluded.edit, updated = excluded.updated",
        &[
            Py::Str(r.into()),
            edit.map_or(Py::None, |e| Py::Str(e.into())),
            Py::Float(fusion_catalogue::clock::time()),
        ],
    )?;
    db::commit(st)
}
