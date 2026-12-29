//! Stars, on a recording (`m12`), any other file (`x34`) or a folder (`folder:5`); and folders' ids.

use std::path::{Path, PathBuf};

use fusion_catalogue::{Store, clock};
use fusion_config::{PyError, Result};
use fusion_reads::db;
use fusion_reads::py::{int, s};
use pycompat::Py;

use crate::schema;

pub fn is(st: &Store, which: &str) -> Result<bool> {
    Ok(schema::here(st)?
        && db::one(st, "SELECT 1 FROM files_star WHERE ref = ?", &[s(which)])?.is_some())
}

pub fn set(st: &Store, which: &str, on: bool) -> Result<()> {
    schema::ensure(st)?;
    if on {
        db::exec(
            st,
            "INSERT OR IGNORE INTO files_star(ref, at) VALUES (?, ?)",
            &[s(which), Py::Float(clock::time())],
        )?;
    } else {
        db::exec(st, "DELETE FROM files_star WHERE ref = ?", &[s(which)])?;
    }
    db::commit(st)
}

/// Every star, the newest first.
pub fn all(st: &Store) -> Result<Vec<String>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(
        db::all(st, "SELECT ref FROM files_star ORDER BY at DESC, ref", &[])?
            .iter()
            .map(|r| db::at(r, "ref").to_str())
            .collect(),
    )
}

/// The lasting id of a folder, given the first time something points to it. It stays when the folder moves.
pub fn folder_id(st: &Store, path: &Path) -> Result<i64> {
    schema::ensure(st)?;
    let p = s(path.to_string_lossy());
    db::exec(
        st,
        "INSERT OR IGNORE INTO files_folders(path, at) VALUES (?, ?)",
        &[p.clone(), Py::Float(clock::time())],
    )?;
    db::commit(st)?;
    db::one(st, "SELECT id FROM files_folders WHERE path = ?", &[p])?
        .and_then(|r| db::i(db::at(&r, "id")))
        .ok_or_else(|| PyError::new("RuntimeError", "no folder kept"))
}

/// Where the folder with this id is.
pub fn folder_path(st: &Store, id: i64) -> Result<Option<PathBuf>> {
    if !schema::here(st)? {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT path FROM files_folders WHERE id = ?",
        &[int(id)],
    )?
    .map(|r| PathBuf::from(db::at(&r, "path").to_str())))
}
