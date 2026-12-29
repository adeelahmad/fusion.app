//! The trash. A file or folder put there is moved to a hidden folder beside the rest (`<root>/.fusion-trash/<id>/`),
//! which copies nothing and which nothing looks in; the library leaves it out until it's put back, and it comes back
//! with its tags, people, notes and transcript. After [`DAYS`] days it's deleted for good ([`sweep`]).
//!
//! What leaves it out: a file's `resources.state` is `trashed`, and a recording's class is ([`CLASS`]), which
//! `fusion_catalogue::MUSIC` and the lists of recordings hold back as they do a hidden duplicate.

use std::path::{Path, PathBuf};

use fusion_catalogue::{Store, TRASHED as CLASS, clock};
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::py::{int, s, str_or_empty};
use pycompat::Py;
use serde_json::{Value, json};

use crate::change::{self, Step, carry, free, hex, moved, not_busy, rows_at, steps};
use crate::roots::{Place, Roots, TRASH, err, name_of, os};
use crate::schema;

pub const DAYS: f64 = 30.0;

pub fn is(st: &Store, which: &str) -> Result<bool> {
    Ok(schema::here(st)?
        && db::one(st, "SELECT 1 FROM files_trash WHERE ref = ?", &[s(which)])?.is_some())
}

/// What a folder holds: its bytes, and how many files.
fn measure(p: &Path) -> (u64, i64) {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return (0, 0);
    };
    if !m.is_dir() {
        return (m.len(), 1);
    }
    std::fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .fold((0, 0), |(size, n), e| {
            let (a, b) = measure(&e.path());
            (size + a, n + b)
        })
}

/// Puts a file or folder in the trash. The id it has there.
pub fn put(st: &Store, roots: &Roots, path: &str) -> Result<String> {
    schema::ensure(st)?;
    let Place { root, path } = roots.movable(path)?;
    let dir = path.is_dir();
    not_busy(st, &path, dir)?;
    let (size, files) = measure(&path);
    let id = hex()?;
    let name = name_of(&path);
    let keep = root.path.join(TRASH).join(&id);
    std::fs::create_dir_all(&keep).map_err(|e| os(&e, &name))?;
    let to = keep.join(&name);
    let at = Py::Float(clock::time());
    let (entry, was, now) = (id.clone(), path.clone(), to.clone());
    let went = carry(st, &steps(&path, &to), move |d| {
        d.execute(
            "INSERT INTO files_trash_entries(id, name, folder, root, was, now, size, files, at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                s(&entry),
                s(&name),
                int(i64::from(dir)),
                s(root.path.to_string_lossy()),
                s(was.to_string_lossy()),
                s(now.to_string_lossy()),
                int(i64::try_from(size).unwrap_or(i64::MAX)),
                int(files),
                at.clone(),
            ],
        )?;
        let back = |p: &str| p.replacen(&*now.to_string_lossy(), &was.to_string_lossy(), 1);
        let kept = |r: String, p: &str, prior: Py, d: &mut fusion_catalogue::store::Db| {
            let row = if p.is_empty() {
                [Py::None, Py::None]
            } else {
                [s(back(p)), s(p)]
            };
            let [a, b] = row;
            d.execute(
                "INSERT OR REPLACE INTO files_trash(ref, entry, was, now, at, prior) VALUES (?, ?, ?, ?, ?, ?)",
                &[s(r), s(&entry), a, b, at.clone(), prior],
            )
            .map(|_| ())
        };
        // (the rows say the new place by now)
        for m in rows_at(
            d,
            "media",
            "id, path, (SELECT chosen FROM media_class c WHERE c.media_id = media.id) AS chosen",
            &now,
            dir,
        )? {
            let mid = db::at(&m, "id").clone();
            kept(
                format!("m{}", mid.to_str()),
                &str_or_empty(db::at(&m, "path")),
                db::at(&m, "chosen").clone(),
                d,
            )?;
            d.execute(
                "INSERT INTO media_class(media_id, chosen, chosen_at) VALUES (?, ?, ?) ON CONFLICT(media_id) DO \
                 UPDATE SET chosen = excluded.chosen, chosen_at = excluded.chosen_at",
                &[mid.clone(), s(CLASS), at.clone()],
            )?;
            for r in d.dicts("SELECT id, state FROM resources WHERE media_id = ?", &[mid])? {
                kept(
                    format!("x{}", db::at(&r, "id").to_str()),
                    "",
                    db::at(&r, "state").clone(),
                    d,
                )?;
            }
        }
        for r in rows_at(d, "resources", "id, path, state", &now, dir)? {
            kept(
                format!("x{}", db::at(&r, "id").to_str()),
                &str_or_empty(db::at(&r, "path")),
                db::at(&r, "state").clone(),
                d,
            )?;
        }
        // and what's inside them: a letter's attachments, a mailbox's letters
        for r in d.dicts(
            "WITH RECURSIVE part(id) AS (SELECT r.id FROM resources r JOIN files_trash t ON t.ref = 'x' || r.id AND \
             t.entry = ? UNION SELECT r.id FROM resources r JOIN part p ON r.parent_id = p.id) \
             SELECT r.id, r.state FROM resources r JOIN part USING (id) WHERE 'x' || r.id NOT IN \
             (SELECT ref FROM files_trash)",
            &[s(&entry)],
        )? {
            kept(format!("x{}", db::at(&r, "id").to_str()), "", db::at(&r, "state").clone(), d)?;
        }
        d.execute(
            "UPDATE resources SET state = 'trashed' WHERE 'x' || id IN (SELECT ref FROM files_trash WHERE entry = ?)",
            &[s(&entry)],
        )?;
        Ok(())
    });
    if let Err(e) = went {
        let _ = std::fs::remove_dir(&keep);
        return Err(e);
    }
    Ok(id)
}

struct Entry {
    id: String,
    name: String,
    root: PathBuf,
    was: PathBuf,
    now: PathBuf,
}

fn entry(st: &Store, id: &str) -> Result<Entry> {
    let gone = || err("That isn't in the trash any more.");
    if !schema::here(st)? {
        return Err(gone());
    }
    let r = db::one(
        st,
        "SELECT * FROM files_trash_entries WHERE id = ?",
        &[s(id)],
    )?
    .ok_or_else(gone)?;
    let p = |k: &str| PathBuf::from(str_or_empty(db::at(&r, k)));
    let e = Entry {
        id: id.to_string(),
        name: str_or_empty(db::at(&r, "name")),
        root: p("root"),
        was: p("was"),
        now: p("now"),
    };
    if !e.root.is_dir() {
        return Err(err(format!(
            "{} is on a disk that isn't connected.",
            e.name
        )));
    }
    Ok(e)
}

impl Entry {
    /// Its own folder in the trash.
    fn keep(&self) -> PathBuf {
        self.root.join(TRASH).join(&self.id)
    }
}

/// The entry a file went to the trash with.
pub fn entry_of(st: &Store, which: &str) -> Result<Option<String>> {
    if !schema::here(st)? {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT entry FROM files_trash WHERE ref = ?",
        &[s(which)],
    )?
    .map(|r| db::at(&r, "entry").to_str()))
}

/// Puts it back where it was (`name (2)` when its name was taken since). Where it is now.
pub fn restore(st: &Store, id: &str) -> Result<PathBuf> {
    let e = entry(st, id)?;
    let folder = e.was.parent().unwrap_or(&e.root).to_path_buf();
    std::fs::create_dir_all(&folder).map_err(|x| os(&x, &e.name))?;
    let to = free(&folder, &e.name);
    let entry = s(&e.id);
    let going: Vec<Step> = steps(&e.now, &to);
    carry(st, &going, move |d| {
        d.execute(
            "UPDATE media_class SET chosen = t.prior, chosen_at = CASE WHEN t.prior IS NULL THEN NULL ELSE ? END \
             FROM files_trash t WHERE t.entry = ? AND t.ref = 'm' || media_class.media_id",
            &[Py::Float(clock::time()), entry.clone()],
        )?;
        d.execute(
            "UPDATE resources SET state = COALESCE(t.prior, 'ok') FROM files_trash t WHERE t.entry = ? AND \
             t.ref = 'x' || resources.id",
            std::slice::from_ref(&entry),
        )?;
        d.execute(
            "DELETE FROM files_trash WHERE entry = ?",
            std::slice::from_ref(&entry),
        )?;
        d.execute("DELETE FROM files_trash_entries WHERE id = ?", &[entry])?;
        Ok(())
    })?;
    let _ = std::fs::remove_dir(e.keep());
    if to != e.was {
        moved(st, &e.was, &to);
    }
    Ok(to)
}

/// Deletes it for good: the files, then what the library knew of them.
pub fn delete(st: &Store, id: &str) -> Result<()> {
    let e = entry(st, id)?;
    let keep = e.keep();
    if keep.exists() {
        std::fs::remove_dir_all(&keep).map_err(|x| os(&x, &e.name))?;
    }
    st.with(|d| {
        let done = (|| {
            for (table, letter) in [("resources", "x"), ("media", "m")] {
                d.execute(
                    &format!("DELETE FROM {table} WHERE '{letter}' || id IN (SELECT ref FROM files_trash WHERE entry = ?)"),
                    &[s(&e.id)],
                )?;
            }
            for table in ["files_star", "files_links"] {
                d.execute(&format!("DELETE FROM {table} WHERE ref IN (SELECT ref FROM files_trash WHERE entry = ?)"), &[s(&e.id)])?;
            }
            let (w, args) = change::under("path", &e.now, true);
            d.execute(&format!("DELETE FROM files_folders WHERE {w} OR path = ?"), &[args, vec![s(e.now.to_string_lossy())]].concat())?;
            d.execute("DELETE FROM files_trash WHERE entry = ?", &[s(&e.id)])?;
            d.execute("DELETE FROM files_trash_entries WHERE id = ?", &[s(&e.id)])?;
            d.commit()
        })();
        if done.is_err() {
            let _ = d.rollback();
        }
        done
    })
}

/// What's in the trash, the newest first.
pub fn list(st: &Store) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(db::all(st, "SELECT * FROM files_trash_entries ORDER BY at DESC, id", &[])?
        .iter()
        .map(|r| {
            let at = fusion_reads::py::py_float(db::at(r, "at")).unwrap_or(0.0);
            let was = PathBuf::from(str_or_empty(db::at(r, "was")));
            let folder = db::i(db::at(r, "folder")) == Some(1);
            let name = str_or_empty(db::at(r, "name"));
            json!({
                "id": db::at(r, "id").to_str(), "folder": folder,
                "kind": if folder { "folder" } else { fusion_reads::sources::kind_of_ext(&fusion_reads::sources::ext_of(&name)) },
                "name": name, "from": was.parent().map(name_of),
                "was": was, "size": db::i(db::at(r, "size")), "files": db::i(db::at(r, "files")),
                "at": at, "until": at + DAYS * 86_400.0,
            })
        })
        .collect())
}

/// Deletes what has been in the trash, or was replaced, more than [`DAYS`] days ago. A disk that isn't connected waits.
pub fn sweep(st: &Store) -> Result<usize> {
    if !schema::here(st)? {
        return Ok(0);
    }
    let before = Py::Float(clock::time() - DAYS * 86_400.0);
    let mut n = 0;
    for r in db::all(
        st,
        "SELECT id FROM files_trash_entries WHERE at < ?",
        std::slice::from_ref(&before),
    )? {
        n += usize::from(delete(st, &db::at(&r, "id").to_str()).is_ok());
    }
    for r in db::all(st, "SELECT id FROM files_versions WHERE at < ?", &[before])? {
        n += usize::from(crate::versions::delete(st, &db::at(&r, "id").to_str()).is_ok());
    }
    Ok(n)
}
