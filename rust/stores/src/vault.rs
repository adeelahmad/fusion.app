//! The private vault (ADR-150 item 11): files the person moves out of their own folders into `<home>/vault`, where each
//! is locked in rclone's crypt format with the key of the files Fusion makes. Fusion still finds, shows and plays them;
//! nothing else on the computer opens them.
//!
//! Each file has a folder with a name that says nothing, `<home>/vault/<16 hex>/`: `file.<ending>`, the transcripts that
//! lay beside it (`1.txt`, …) and `about.json`, all locked. `about.json` says what each was called and where it was, so
//! the folder can be opened without the catalogue ([`folders`], [`take_out_folder`]).
//!
//! Moving in: the locked file is written, read back and compared with the original; then the catalogue points to it; then
//! the original is deleted. A stop before the catalogue changed leaves the original as it was; one after it is finished at
//! the next start ([`finish`]).
//!
//! The vault may have a lock of its own ([`crate::vault_lock`]): its files then have its key instead.

use std::io::Read;
use std::path::{Path, PathBuf};

use fusion_catalogue::extend::{Schema, Step};
use fusion_catalogue::{Store, clock};
use fusion_config::{PyError, Result};
use fusion_crypt::door;
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s, str_or_empty};
use fusion_resources::memo::sha256_of;
use pycompat::Py;
use serde_json::{Value, json};

use crate::offsite::Here;

pub const DIR: &str = "vault";
pub(crate) const ABOUT: &str = "about.json";
/// Left free beside the locked copy.
const SPARE: u64 = 200 << 20;

pub const SCHEMA: Schema = Schema {
    key: "fusion_vault",
    steps: &[
        Step {
        version: 1,
        sql: "CREATE TABLE IF NOT EXISTS vault (
  folder TEXT PRIMARY KEY,             -- below <home>/vault
  media_id INTEGER UNIQUE,             -- the recording,
  resource_id INTEGER UNIQUE,          -- or the file of another kind
  was TEXT NOT NULL,                   -- where it was
  size INTEGER, sha256 TEXT,           -- of its contents
  moving INTEGER NOT NULL DEFAULT 1,   -- 1: the original is still to be deleted
  edited INTEGER NOT NULL DEFAULT 0,   -- 1: its lines changed since, so its transcript files are old
  at REAL);",
        tolerate: false,
        },
        // 1: the vault is locked, and what Fusion found in this one is out of the databases (ADR-226)
        Step {
            version: 2,
            sql: "ALTER TABLE vault ADD COLUMN sealed INTEGER NOT NULL DEFAULT 0;",
            tolerate: true,
        },
    ],
    columns: &[],
};

fn err(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

/// What a file is in the catalogue: a recording (`m12`, or a plain number) or another file (`x7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Recording(i64),
    File(i64),
}

impl What {
    pub fn parse(t: &str) -> Result<What> {
        let id = |n: &str| n.parse::<i64>().ok().filter(|n| *n > 0);
        match t.strip_prefix('x') {
            Some(n) => id(n).map(What::File),
            None => id(t.strip_prefix('m').unwrap_or(t)).map(What::Recording),
        }
        .ok_or_else(|| err(format!("not a file's id: {t:?}")))
    }

    fn name(self) -> String {
        match self {
            What::Recording(n) => format!("m{n}"),
            What::File(n) => format!("x{n}"),
        }
    }

    /// Its table, its column in `vault`, and its id.
    fn place(self) -> (&'static str, &'static str, i64) {
        match self {
            What::Recording(n) => ("media", "media_id", n),
            What::File(n) => ("resources", "resource_id", n),
        }
    }
}

pub fn root(home: &Path) -> PathBuf {
    home.join(DIR)
}

/// Whether the vault can take files: the databases are locked, since a readable catalogue would tell what's in it.
pub fn ready(h: &Here) -> bool {
    door::locking() && h.home.join(crate::locked::MARKER).is_file()
}

/// The words of a WHERE that leave out what's in the vault: it isn't copied to a default store, where it could be read.
pub fn left_out(st: &Store, id: &str, column: &str) -> Result<String> {
    Ok(if crate::archive::has_table(st, "vault")? {
        format!("AND {id} NOT IN (SELECT {column} FROM vault WHERE {column} IS NOT NULL)")
    } else {
        String::new()
    })
}

/// What `about.json` says.
pub(crate) struct About {
    folder: String,
    json: Value,
}

impl About {
    /// `(the locked file's name, where it was, its SHA-256)`: the file first, then what lay beside it.
    pub(crate) fn files(&self) -> Vec<(String, PathBuf, String)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        self.json["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                (
                    text(&f["file"]),
                    PathBuf::from(text(&f["was"])),
                    text(&f["sha256"]),
                )
            })
            .filter(|(f, was, _)| !f.is_empty() && !f.contains(['/', '\\']) && was.is_absolute())
            .collect()
    }
}

pub(crate) fn about(h: &Here, folder: &str) -> Result<About> {
    let p = root(&h.home).join(folder).join(ABOUT);
    let bytes = door::read(&p).map_err(|e| os(&e, &p))?;
    let json = serde_json::from_slice(&bytes).map_err(|e| err(format!("{}: {e}", p.display())))?;
    Ok(About {
        folder: folder.to_string(),
        json,
    })
}

/// Reads through, keeping count and a checksum of what went by.
struct Counted<R> {
    from: R,
    sum: sha2::Sha256,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest as _;
        let n = self.from.read(buf)?;
        self.sum.update(&buf[..n]);
        Ok(n)
    }
}

/// Writes one of the vault's files, with its own key when it has one.
fn write(h: &Here, to: &Path, from: impl Read) -> std::io::Result<u64> {
    if crate::vault_lock::on(h) {
        door::write_in_vault(to, from)
    } else {
        door::write(to, from)
    }
}

/// A person's file locked as `to`, and read back. Its size and checksum.
fn lock_file(h: &Here, from: &Path, to: &Path) -> std::io::Result<(u64, String)> {
    use sha2::Digest as _;
    let was = std::fs::metadata(from)?;
    let mut c = Counted {
        from: std::fs::File::open(from)?,
        sum: sha2::Sha256::new(),
    };
    let size = write(h, to, &mut c)?;
    let sum: String = c
        .sum
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let back = door::open(to)?;
    if !back.is_locked() || sha256_of(back)? != sum {
        return Err(std::io::Error::other("the locked copy isn't the same"));
    }
    let now = std::fs::metadata(from)?;
    if now.len() != size || now.modified()? != was.modified()? {
        return Err(std::io::Error::other("it changed while it was read"));
    }
    let f = std::fs::File::options().write(true).open(to)?;
    f.set_modified(was.modified()?)?;
    f.sync_all()?;
    Ok((size, sum))
}

/// The recording's or the file's row: where it is, its name, and the transcripts beside it.
fn row_of(st: &Store, what: What) -> Result<(PathBuf, String, Vec<PathBuf>)> {
    let (_, _, id) = what.place();
    let sql = match what {
        What::Recording(_) => {
            "SELECT m.path, m.name, r.outputs, r.kind AS done FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?"
        }
        What::File(_) => {
            "SELECT path, name, NULL AS outputs, 1 AS done FROM resources WHERE id = ? AND media_id IS NULL"
        }
    };
    let row = db::one(st, sql, &[int(id)])?.ok_or_else(|| db::key_error("no such file"))?;
    if !at(&row, "done").truthy() {
        return Err(err(
            "it isn't transcribed yet. Move it to the vault once it is",
        ));
    }
    let path = PathBuf::from(str_or_empty(at(&row, "path")));
    let beside = match what {
        What::Recording(_) => crate::copies::outputs(&row, &path),
        What::File(_) => Vec::new(),
    };
    Ok((path, str_or_empty(at(&row, "name")), beside))
}

/// Points the catalogue to where the file is now, with the vault's own row in the same step.
fn point(st: &Store, what: What, to: &Path, dir: &Path, more: (&str, &[Py])) -> Result<()> {
    let (table, _, id) = what.place();
    st.with(|d| {
        let done = (|| {
            let to = s(to.to_string_lossy());
            if table == "media" {
                d.execute(
                    "UPDATE media SET path = ?, dir = ? WHERE id = ?",
                    &[to, s(dir.to_string_lossy()), int(id)],
                )?;
            } else {
                d.execute("UPDATE resources SET path = ? WHERE id = ?", &[to, int(id)])?;
            }
            d.execute(more.0, more.1)?;
            d.commit()
        })();
        if done.is_err() {
            let _ = d.rollback();
        }
        done
    })
}

/// Moves a file into the vault, and the transcripts beside it.
pub fn put_in(h: &Here, st: &Store, what: What) -> Result<()> {
    if !ready(h) {
        return Err(err(
            "lock the databases first (System › Backups): they say what's in the vault",
        ));
    }
    let _turn = crate::vault_lock::turn();
    crate::vault_lock::needs_open(h)?;
    SCHEMA.ensure(st)?;
    let (path, name, beside) = row_of(st, what)?;
    if path.starts_with(root(&h.home)) {
        return Ok(()); // (it's there already)
    }
    let meta = std::fs::symlink_metadata(&path).map_err(|_| {
        err(format!(
            "{name} isn't on this computer, so it can't be moved"
        ))
    })?;
    if !meta.is_file() {
        return Err(err(format!("{name} is a link to a file somewhere else")));
    }
    if fusion_reads::storage::disk_free(&h.home).is_some_and(|f| f < meta.len() + SPARE) {
        return Err(err(format!(
            "moving {name} needs {} MB free on this disk",
            (meta.len() + SPARE) >> 20
        )));
    }
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|e| err(e.to_string()))?;
    let folder: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let dir = root(&h.home).join(&folder);
    std::fs::create_dir_all(&dir).map_err(|e| os(&e, &dir))?;
    let made = (|| {
        let mut files = Vec::new();
        let mut first = None;
        for (n, p) in std::iter::once(&path).chain(&beside).enumerate() {
            let end = p
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_default();
            let to = if n == 0 {
                format!("file{end}")
            } else {
                format!("{n}{end}")
            };
            let (size, sum) = lock_file(h, p, &dir.join(&to)).map_err(|e| os(&e, p))?;
            files
                .push(json!({"file": to, "was": p.to_string_lossy(), "size": size, "sha256": sum}));
            first.get_or_insert((to, size, sum));
        }
        let (file, size, sum) = first.ok_or_else(|| err("nothing to move"))?;
        let about = json!({"format": 1, "id": what.name(), "name": name, "at": clock::time(), "files": files});
        let p = dir.join(ABOUT);
        write(h, &p, about.to_string().as_bytes()).map_err(|e| os(&e, &p))?;
        let (_, col, id) = what.place();
        point(
            st,
            what,
            &dir.join(file),
            &root(&h.home),
            (
                &format!(
                    "INSERT INTO vault(folder, {col}, was, size, sha256, at) VALUES (?, ?, ?, ?, ?, ?)"
                ),
                &[
                    s(&folder),
                    int(id),
                    s(path.to_string_lossy()),
                    int(size as i64),
                    s(sum),
                    Py::Float(clock::time()),
                ],
            ),
        )
    })();
    if let Err(e) = made {
        // (the originals are all there still)
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    crate::vault_lock::moved_in();
    clear_originals(h, st, &folder)
}

/// Deletes the originals of a folder in the vault, each compared once more, and what Fusion kept of them for the browser.
fn clear_originals(h: &Here, st: &Store, folder: &str) -> Result<()> {
    let a = about(h, folder)?;
    for (file, was, sum) in a.files() {
        let locked = root(&h.home).join(folder).join(&file);
        if !was.is_file() || was == locked {
            continue;
        }
        let same = std::fs::File::open(&was)
            .and_then(sha256_of)
            .is_ok_and(|now| now == sum);
        // (another file has its place now: not ours to delete)
        if same && door::is_ours(&locked) {
            std::fs::remove_file(&was).map_err(|e| {
                err(format!(
                    "it's in the vault, but the readable original couldn't be deleted: {}: {e}",
                    was.display()
                ))
            })?;
        }
    }
    if let Some(mid) = a.json["id"].as_str().and_then(|i| i.strip_prefix('m')) {
        for sub in ["media", "video"] {
            let d = h.cache.join("web").join(sub);
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with(&format!("{mid}-")) && !door::is_ours(&e.path()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    db::exec(
        st,
        "UPDATE vault SET moving = 0 WHERE folder = ?",
        &[s(&a.folder)],
    )?;
    db::commit(st)
}

/// The catalogue came out of another computer's backup, whose home was somewhere else: its files are in this one's.
fn moved_home(h: &Here, st: &Store) -> Result<()> {
    for r in db::all(
        st,
        "SELECT v.folder, COALESCE(m.path, r.path) AS path FROM vault v LEFT JOIN media m ON m.id = v.media_id \
         LEFT JOIN resources r ON r.id = v.resource_id",
        &[],
    )? {
        let (folder, was) = (
            str_or_empty(at(&r, "folder")),
            PathBuf::from(str_or_empty(at(&r, "path"))),
        );
        let dir = root(&h.home).join(&folder);
        let (false, Some(file)) = (was.starts_with(&dir), was.file_name()) else {
            continue;
        };
        let now = dir.join(file);
        if !door::is_ours(&now) {
            continue;
        }
        for (table, col) in [("media", "media_id"), ("resources", "resource_id")] {
            db::exec(
                st,
                &format!(
                    "UPDATE {table} SET path = ? WHERE id = (SELECT {col} FROM vault WHERE folder = ?)"
                ),
                &[s(now.to_string_lossy()), s(&folder)],
            )?;
        }
        db::exec(
            st,
            "UPDATE media SET dir = ? WHERE id = (SELECT media_id FROM vault WHERE folder = ?)",
            &[s(root(&h.home).to_string_lossy()), s(&folder)],
        )?;
    }
    db::commit(st)
}

/// What a stop left half done: originals of files that are in the vault are deleted. How many.
pub fn finish(h: &Here, st: &Store) -> Result<usize> {
    if !door::has_key() || !crate::archive::has_table(st, "vault")? {
        return Ok(0);
    }
    moved_home(h, st)?;
    let left = db::all(st, "SELECT folder FROM vault WHERE moving = 1", &[])?;
    for r in &left {
        clear_originals(h, st, &str_or_empty(at(r, "folder")))?;
    }
    Ok(left.len())
}

/// Puts a folder's files back, readable: where they were, or into `to`. Where the file itself went.
fn put_back(h: &Here, a: &About, to: Option<&Path>) -> Result<PathBuf> {
    let files = a.files();
    let dests: Vec<PathBuf> = files
        .iter()
        .map(|(_, was, _)| match (to, was.file_name()) {
            (Some(d), Some(n)) => d.join(n),
            _ => was.clone(),
        })
        .collect();
    for d in &dests {
        if d.exists() {
            return Err(err(format!(
                "there's another file at {} now. Choose another folder",
                d.display()
            )));
        }
        if !d.parent().is_some_and(Path::is_dir) {
            return Err(err(format!(
                "the folder it came from isn't there any more: {}. Choose another folder",
                d.parent().unwrap_or(d).display()
            )));
        }
    }
    let mut done: Vec<&PathBuf> = Vec::new();
    let all = (|| {
        for ((file, _, sum), d) in files.iter().zip(&dests) {
            let from = root(&h.home).join(&a.folder).join(file);
            let mut write = || -> std::io::Result<()> {
                let mut c = door::open(&from)?;
                let mut out = std::fs::File::options()
                    .write(true)
                    .create_new(true)
                    .open(d)?;
                // (only a file made here is taken away again)
                done.push(d);
                std::io::copy(&mut c, &mut out)?;
                out.set_modified(std::fs::metadata(&from)?.modified()?)?;
                out.sync_all()
            };
            write().map_err(|e| os(&e, d))?;
            let back = std::fs::File::open(d)
                .and_then(sha256_of)
                .map_err(|e| os(&e, d))?;
            if back != *sum {
                return Err(err(format!(
                    "{} didn't come out as it went in",
                    d.display()
                )));
            }
        }
        Ok(())
    })();
    if let Err(e) = all {
        for d in done {
            let _ = std::fs::remove_file(d);
        }
        return Err(e);
    }
    dests
        .into_iter()
        .next()
        .ok_or_else(|| err("the folder says it holds nothing"))
}

/// Takes a file out of the vault: readable again, where it was or in the folder `to`. Where it is.
pub fn take_out(h: &Here, st: &Store, what: What, to: Option<&Path>) -> Result<PathBuf> {
    let _turn = crate::vault_lock::turn();
    crate::vault_lock::needs_open(h)?;
    SCHEMA.ensure(st)?;
    crate::vault_lock::made_readable(h, st, what)?;
    let (_, col, id) = what.place();
    let row = db::one(
        st,
        &format!("SELECT folder, edited FROM vault WHERE {col} = ?"),
        &[int(id)],
    )?
    .ok_or_else(|| err("that file isn't in the vault"))?;
    let folder = str_or_empty(at(&row, "folder"));
    let a = about(h, &folder)?;
    let out = put_back(h, &a, to)?;
    let dir = out.parent().unwrap_or(&out).to_path_buf();
    point(
        st,
        what,
        &out,
        &dir,
        ("DELETE FROM vault WHERE folder = ?", &[s(&folder)]),
    )?;
    let d = root(&h.home).join(&folder);
    std::fs::remove_dir_all(&d).map_err(|e| os(&e, &d))?;
    if db::i(at(&row, "edited")) == Some(1) && a.files().len() > 1 {
        fusion_reads::catalog::write_sidecars(st, id)?;
    }
    Ok(out)
}

/// The folders on the disk with what each holds, whether or not the catalogue knows them: `(folder, name, where it was)`.
pub fn folders(h: &Here) -> Vec<(String, String, String)> {
    let mut out: Vec<_> = std::fs::read_dir(root(&h.home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let a = about(h, &e.file_name().to_string_lossy()).ok()?;
            let was = a.files().first()?.1.to_string_lossy().into_owned();
            let name = a.json["name"].as_str().unwrap_or_default().to_string();
            Some((a.folder, name, was))
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// A folder's files copied out readable into `to`, for a catalogue that doesn't know them. The folder stays.
pub fn take_out_folder(h: &Here, folder: &str, to: &Path) -> Result<PathBuf> {
    if folder.contains(['/', '\\', '.']) {
        return Err(err("not a folder of the vault"));
    }
    put_back(h, &about(h, folder)?, Some(to))
}

fn id_of(r: &pycompat::Dict) -> What {
    match db::i(at(r, "media_id")) {
        Some(n) => What::Recording(n),
        None => What::File(db::i(at(r, "resource_id")).unwrap_or(0)),
    }
}

/// What's in the vault, newest first, and where readable copies of it may still be.
pub fn list(h: &Here, st: &Store) -> Result<Value> {
    let mut items = Vec::new();
    let mut hidden = Vec::new();
    if crate::archive::has_table(st, "vault")? {
        SCHEMA.ensure(st)?;
        for r in db::all(
            st,
            "SELECT media_id, resource_id FROM vault WHERE sealed = 1",
            &[],
        )? {
            hidden.push(id_of(&r).name());
        }
        fusion_resources::schema::SCHEMA.ensure(st)?;
        for r in db::all(
            st,
            "SELECT v.folder, v.media_id, v.resource_id, v.was, v.size, v.at, v.moving, COALESCE(m.title, m.name, \
             r.title, r.name) AS name, (SELECT COUNT(*) FROM copies c WHERE c.media_id = v.media_id AND c.path IS NOT \
             NULL) AS copies FROM vault v LEFT JOIN media m ON m.id = v.media_id LEFT JOIN resources r ON r.id = \
             v.resource_id WHERE v.sealed = 0 ORDER BY v.at DESC",
            &[],
        )? {
            items.push(json!({
                "id": id_of(&r).name(),
                "name": str_or_empty(at(&r, "name")),
                "was": str_or_empty(at(&r, "was")),
                "size": db::i(at(&r, "size")),
                "at": fusion_reads::py::number(at(&r, "at")),
                "left": db::i(at(&r, "moving")) == Some(1),
                "copies": db::i(at(&r, "copies")).unwrap_or(0),
            }));
        }
    }
    Ok(
        json!({"ready": ready(h), "items": items, "hidden": hidden, "lock": crate::vault_lock::status(h)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locked::tests::{a_home, alone};

    const SOUND: &[u8] = b"an invented recording of a doctor's visit";

    fn io(e: std::io::Error) -> PyError {
        err(e.to_string())
    }

    #[test]
    fn files_move_into_the_vault_and_out_again() -> Result<()> {
        if alone("vault::tests::files_move_into_the_vault_and_out_again")? {
            return Ok(());
        }
        let root_dir = std::env::temp_dir().join(format!("fusion-vault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root_dir);
        let h = a_home(&root_dir, "home");
        let own = root_dir.join("my files");
        for d in [&h.home, &own] {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        let (call, scan) = (own.join("call.m4a"), own.join("x.pdf"));
        let words = fusion_reads::sidecars::outputs(&call).transcript;
        std::fs::write(&call, SOUND).map_err(io)?;
        std::fs::write(&words, "her words").map_err(io)?;
        std::fs::write(&scan, "a scanned passport").map_err(io)?;
        let st = Store::new(&h.home.join("pytts.db").to_string_lossy())?.open()?;
        fusion_resources::schema::SCHEMA.ensure(&st)?;
        let p = |x: &Path| s(x.to_string_lossy());
        for (id, path) in [(1, &call), (2, &own.join("new.m4a"))] {
            db::exec(
                &st,
                "INSERT INTO media(id, path, name, dir) VALUES (?, ?, 'call.m4a', ?)",
                &[int(id), p(path), p(&own)],
            )?;
        }
        db::exec(
            &st,
            "INSERT INTO results(media_id, kind, outputs) VALUES (1, 'ok', ?)",
            &[s(json!([words]).to_string())],
        )?;
        db::exec(
            &st,
            "INSERT INTO resources(id, uid, kind, path, name, first_seen, updated) VALUES (7, 'u7', 'document', ?, \
             'x.pdf', 0, 0)",
            &[p(&scan)],
        )?;
        db::commit(&st)?;
        let path_of = |sql: &str| -> Result<PathBuf> {
            Ok(db::one(&st, sql, &[])?
                .map(|r| PathBuf::from(str_or_empty(at(&r, "path"))))
                .unwrap_or_default())
        };
        const CALL: &str = "SELECT path FROM media WHERE id = 1";
        const SCAN: &str = "SELECT path FROM resources WHERE id = 7";

        // not while the databases are readable
        assert!(put_in(&h, &st, What::Recording(1)).is_err());
        door::use_key(&[7; 32], true);
        std::fs::write(h.home.join(crate::locked::MARKER), "{}").map_err(io)?;
        assert!(ready(&h));
        assert!(
            put_in(&h, &st, What::parse("m2")?).is_err(),
            "not transcribed"
        );

        // in: locked, and the originals are gone
        put_in(&h, &st, What::parse("m1")?)?;
        put_in(&h, &st, What::parse("x7")?)?;
        put_in(&h, &st, What::parse("x7")?)?; // (there already)
        for f in [&call, &words, &scan] {
            assert!(!f.exists(), "{}", f.display());
        }
        let inside = path_of(CALL)?;
        assert!(inside.starts_with(root(&h.home)) && door::is_ours(&inside));
        assert_eq!(door::read(&inside).map_err(io)?, SOUND);
        assert!(left_out(&st, "m.id", "media_id")?.contains("NOT IN"));
        let v = list(&h, &st)?;
        assert_eq!(v["items"].as_array().map(Vec::len), Some(2));
        assert_eq!(folders(&h).len(), 2);

        // an original that a stop left behind goes at the next start; another file in its place stays
        std::fs::write(&call, SOUND).map_err(io)?;
        std::fs::write(&words, "someone else's").map_err(io)?;
        db::exec(&st, "UPDATE vault SET moving = 1", &[])?;
        db::commit(&st)?;
        // (and a catalogue from another computer finds them in this home)
        db::exec(
            &st,
            "UPDATE media SET path = REPLACE(path, 'home', 'elsewhere') WHERE id = 1",
            &[],
        )?;
        assert_eq!(finish(&h, &st)?, 2);
        assert_eq!(path_of(CALL)?, inside);
        assert!(!call.exists() && words.exists());

        // a line changed while it's in there: nothing readable is written
        assert_eq!(fusion_reads::catalog::write_sidecars(&st, 1)?.len(), 0);
        let beside = inside.parent().map_or(0, |d| {
            std::fs::read_dir(d).map_or(0, |all| {
                all.flatten().filter(|e| !door::is_ours(&e.path())).count()
            })
        });
        assert_eq!(beside, 0);

        // out: never over another file
        assert!(take_out(&h, &st, What::Recording(1), None).is_err());
        assert!(!call.exists() && door::is_ours(&path_of(CALL)?));
        std::fs::remove_file(&words).map_err(io)?;
        // (with the databases readable again, too)
        door::use_key(&[7; 32], false);
        assert_eq!(take_out(&h, &st, What::Recording(1), None)?, call);
        assert_eq!(std::fs::read(&call).map_err(io)?, SOUND);
        assert_eq!(path_of(CALL)?, call);
        // (its transcript as it is now: it has no lines)
        assert_eq!(std::fs::read(&words).map_err(io)?, b"\n");
        // by its folder, without the catalogue
        let (folder, name, was) = folders(&h).remove(0);
        assert_eq!(
            (name.as_str(), was),
            ("x.pdf", scan.to_string_lossy().into_owned())
        );
        let other = root_dir.join("other");
        std::fs::create_dir_all(&other).map_err(io)?;
        let there = take_out_folder(&h, &folder, &other)?;
        assert_eq!(std::fs::read(there).map_err(io)?, b"a scanned passport");
        assert!(take_out_folder(&h, "../x", &other).is_err());
        assert!(door::is_ours(&path_of(SCAN)?));
        door::forget_key();
        let _ = std::fs::remove_dir_all(&root_dir);
        Ok(())
    }
}
