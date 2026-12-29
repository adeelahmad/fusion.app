//! What a file was before it was replaced: kept for [`crate::trash::DAYS`] days in `<root>/.fusion-versions/<id>/`. The
//! file keeps its id, so its tags, people and links stay; its words are read again.

use std::path::{Path, PathBuf};

use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::py::{int, s, str_or_empty};
use pycompat::Py;
use serde_json::Value;

use crate::change::{Step, beside, carry, hex, not_busy};
use crate::roots::{Place, Roots, VERSIONS, err, name_of, os};
use crate::schema;

fn plain(from: PathBuf, to: PathBuf) -> Step {
    Step {
        from,
        to,
        dir: false,
        rows: false,
    }
}

/// Keeps the file at `p` as a version and puts `new` (a finished file on the same disk or another) in its place.
fn swap(st: &Store, p: &Place, new: &Path, without: Option<&str>) -> Result<()> {
    schema::ensure(st)?;
    let name = name_of(&p.path);
    let meta = std::fs::metadata(&p.path).map_err(|e| os(&e, &name))?;
    if !meta.is_file() {
        return Err(err(format!("{name} isn't a file.")));
    }
    not_busy(st, &p.path, false)?;
    let id = hex()?;
    let dir = p.root.path.join(VERSIONS).join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| os(&e, &name))?;
    let kept = dir.join(&name);
    let mut steps = vec![plain(p.path.clone(), kept.clone())];
    // the old transcript goes with the old recording: the new one is transcribed
    steps.extend(beside(&p.path).into_iter().map(|o| {
        let to = dir.join(name_of(&o));
        plain(o, to)
    }));
    steps.push(plain(new.to_path_buf(), p.path.clone()));
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(Py::None, |d| Py::Float(d.as_secs_f64()));
    let row = [
        s(&id),
        s(p.path.to_string_lossy()),
        s(p.root.path.to_string_lossy()),
        s(kept.to_string_lossy()),
        int(i64::try_from(meta.len()).unwrap_or(i64::MAX)),
        modified,
        Py::Float(clock::time()),
    ];
    let went = carry(st, &steps, |d| {
        d.execute(
            "INSERT INTO files_versions(id, path, root, kept, size, modified, at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &row,
        )?;
        if let Some(v) = without {
            d.execute("DELETE FROM files_versions WHERE id = ?", &[s(v)])?;
        }
        Ok(())
    });
    if went.is_err() {
        let _ = std::fs::remove_dir(&dir);
    }
    went
}

/// Replaces the file at `path` with the finished file `new`, which goes.
pub fn replace(st: &Store, roots: &Roots, path: &str, new: &Path) -> Result<()> {
    swap(st, &roots.place(path)?, new, None)
}

fn row(st: &Store, id: &str) -> Result<pycompat::Dict> {
    let gone = || err("That version isn't kept any more.");
    if !schema::here(st)? {
        return Err(gone());
    }
    db::one(st, "SELECT * FROM files_versions WHERE id = ?", &[s(id)])?.ok_or_else(gone)
}

/// Where a version's own bytes are, and its name.
pub fn file_of(st: &Store, id: &str) -> Result<(PathBuf, String)> {
    let p = PathBuf::from(str_or_empty(db::at(&row(st, id)?, "kept")));
    let name = name_of(&p);
    Ok((p, name))
}

/// Makes a version the file again; what the file was till now is kept as a version. The file.
pub fn restore(st: &Store, roots: &Roots, id: &str) -> Result<PathBuf> {
    let r = row(st, id)?;
    let (path, kept) = (
        str_or_empty(db::at(&r, "path")),
        PathBuf::from(str_or_empty(db::at(&r, "kept"))),
    );
    let place = roots.place(&path)?;
    swap(st, &place, &kept, Some(id))?;
    if let Some(d) = kept.parent() {
        let _ = std::fs::remove_dir_all(d); // (only its old transcript is left: the file is transcribed again)
    }
    Ok(place.path)
}

/// Deletes a version for good.
pub fn delete(st: &Store, id: &str) -> Result<()> {
    let r = row(st, id)?;
    let root = PathBuf::from(str_or_empty(db::at(&r, "root")));
    if !root.is_dir() {
        return Err(err("Its disk isn't connected."));
    }
    let dir = root.join(VERSIONS).join(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| os(&e, "That version"))?;
    }
    db::exec(st, "DELETE FROM files_versions WHERE id = ?", &[s(id)])?;
    db::commit(st)
}

/// A file's earlier versions, the newest first.
pub fn list(st: &Store, path: &Path) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(
        st,
        "SELECT id, size, modified, at FROM files_versions WHERE path = ? ORDER BY at DESC, id",
        &[s(path.to_string_lossy())],
    )?
    .iter()
    .map(|r| pycompat::to_json(&Py::Dict(r.clone())))
    .collect())
}
