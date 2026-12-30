//! A copy of Fusion's databases and settings, saved before a different Fusion changes anything in them, and going back
//! to one.
//!
//! The first thing a program does on a home that another build of Fusion used last ([`before_anything`], called before
//! any store is opened) is to copy the home's SQLite databases and settings files into
//! `<home>/before-updates/<UTC time>/`, with `copy.json` saying what's there. Only then does it go on. Recordings,
//! pictures, documents, models and search indexes stay out: they are large, and an update never rewrites them.
//! Passwords and keys stay out too, where they are.
//!
//! - **Whole or not there.** A copy is made in `<time>.part` and renamed when every file is written and synced; what a
//!   stopped one left is removed at the next try. `last.json` names the program only after that, so an update stopped
//!   at any point either tries the copy again or finds it made.
//! - **Room first.** The space is checked before; with too little, older copies go (never the newest), and if that's
//!   not enough the program doesn't start, having changed nothing: it says how much to free, and `fusion copies skip`
//!   goes on without one.
//! - **Consistent.** Each database is copied under SQLite's write lock with its write-ahead log. On a disk that clones
//!   files (APFS, Btrfs, XFS) a copy takes no time and no space until something changes.
//! - **Going back** ([`ask_to_go_back`]) is done as a program starts: what's here now is saved as a copy too, every
//!   file is laid beside its place, then renamed in. Stopped halfway, the next start finishes it. A database or
//!   settings file made since the copy stays as it is.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_catalogue::clock;
use fusion_config::{Env, Paths, PyError, Result};
use fusion_reads::api::Api;
use serde_json::{Value, json};

use crate::backup::stamp_name;
use crate::offsite::{self, Here};

/// The folder in a home that holds the copies.
pub const DIR: &str = "before-updates";
/// How many copies are kept.
pub const KEEP: usize = 3;
/// Left free beside the copy itself.
const SPARE: u64 = 200 << 20;
const LAST: &str = "last.json";
const GO_BACK: &str = "go-back.json";
const MANIFEST: &str = "copy.json";
/// Beside a file's place while going back.
const BESIDE: &str = "going-back";
/// The folders of settings, and the databases kept in a folder of their own.
const FOLDERS: [&str; 3] = ["flows", "prompts", "routines"];
const INNER: [&str; 1] = ["clips/clips.db"];
/// The same two programs taking turns on a home don't make a copy each time.
const AGAIN: f64 = 86400.0;

type Free<'a> = &'a dyn Fn(&Path) -> Option<u64>;

fn err(m: impl Into<String>) -> PyError {
    PyError::new("CopyError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    err(format!("{}: {e}", p.display()))
}

/// `1.4 GB`, for a message.
fn size(n: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown to one decimal")]
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else {
        format!("{:.0} MB", (n / 1e6).max(1.0))
    }
}

/// This build of Fusion: its version, and its file's size and time (two builds can say the same version).
pub fn this_program() -> String {
    let file = std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| {
            let made = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            format!(" {} {made}", m.len())
        })
        .unwrap_or_default();
    format!("{}{file}", fusion_config::VERSION)
}

/// One file of a copy.
#[derive(Debug, Clone)]
struct Item {
    /// Its name in the copy (`/` between folders).
    name: String,
    /// Its place, resolved (a link is followed, so going back keeps the link).
    path: PathBuf,
    database: bool,
    bytes: u64,
}

/// A home's copies.
pub struct Copies {
    home: PathBuf,
    here: Here,
}

/// What [`Copies::before_update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Made {
    /// The program that ran here last is this one, or there is nothing to copy yet.
    Nothing,
    /// A copy with this id.
    Copy(String),
}

impl Copies {
    /// For the home `env` names; `config` and `db` as `--config` and `--db` give them.
    pub fn of(env: &Env, config: Option<String>, db: Option<String>) -> Result<Copies> {
        let api = Api::new(env.clone(), config, db);
        let home = PathBuf::from(Paths::from_env(env).home.to_string());
        let here = Here::new((*api.cfg()?).clone(), env.clone(), home.clone());
        Ok(Copies { home, here })
    }

    fn dir(&self) -> PathBuf {
        self.home.join(DIR)
    }

    fn read(&self, name: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.dir().join(name)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write(&self, name: &str, v: &Value) -> Result<()> {
        let p = self.dir().join(name);
        let tmp = p.with_extension("tmp");
        let said = |e: std::io::Error| os(&e, &p);
        std::fs::write(&tmp, format!("{v:#}\n")).map_err(said)?;
        sync(&tmp)?;
        std::fs::rename(&tmp, &p).map_err(said)
    }

    /// The program this home was last used with.
    fn last(&self) -> Option<String> {
        self.read(LAST)?["program"].as_str().map(str::to_string)
    }

    fn remember(&self, program: &str) -> Result<()> {
        self.write(LAST, &json!({"program": program, "at": clock::time()}))
    }

    /// One process at a time copies or goes back; the others wait for it.
    fn lock(&self) -> Result<File> {
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| os(&e, &dir))?;
        private(&dir);
        let p = dir.join("lock");
        let f = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&p)
            .map_err(|e| os(&e, &p))?;
        f.lock().map_err(|e| os(&e, &p))?;
        Ok(f)
    }

    /// The databases and settings files there are now.
    fn items(&self) -> Vec<Item> {
        let mut found: Vec<(String, PathBuf)> = Vec::new();
        for e in std::fs::read_dir(&self.home)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = e.file_name().to_string_lossy().into_owned();
            if wanted(&name) {
                found.push((name, e.path()));
            }
        }
        for n in INNER {
            found.push((n.to_string(), self.home.join(n)));
        }
        for d in FOLDERS {
            walk(&self.home.join(d), d, &mut found);
        }
        // the catalogue and config.yml when they're kept elsewhere
        let config = PathBuf::from(Paths::from_env(&self.here.env).config_file().to_string());
        for (name, p) in [
            ("elsewhere/catalogue.db", offsite::catalogue(&self.here)),
            ("elsewhere/config.yml", Some(config)),
        ] {
            if let Some(p) = p.filter(|p| p.parent() != Some(self.home.as_path())) {
                found.push((name.to_string(), p));
            }
        }
        let mut out: Vec<Item> = found
            .into_iter()
            .filter_map(|(name, p)| {
                // (at the home's address, wherever the home was moved to: ADR-188)
                let path = fusion_config::homeplace::real(&p).ok()?;
                let m = std::fs::metadata(&path)
                    .ok()
                    .filter(std::fs::Metadata::is_file)?;
                let database = is_database(&path);
                let log = sidecar(&path, "-wal");
                let bytes = m.len() + std::fs::metadata(log).map_or(0, |m| m.len());
                Some(Item {
                    name,
                    path,
                    database,
                    bytes,
                })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out.dedup_by(|a, b| a.path == b.path);
        out
    }

    /// The finished copies, newest first.
    pub fn list(&self) -> Vec<Value> {
        let mut ids: Vec<String> = std::fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.ends_with(".part"))
            .collect();
        ids.sort();
        ids.iter()
            .rev()
            .filter_map(|id| {
                let mut v = self.read(&format!("{id}/{MANIFEST}"))?;
                v["id"] = json!(id);
                Some(v)
            })
            .collect()
    }

    fn remove(&self, id: &str) {
        let _ = std::fs::remove_dir_all(self.dir().join(id));
    }

    /// Copies past the newest [`KEEP`], and what stopped ones left. `but` always stays.
    fn prune(&self, but: &str) {
        for v in self.list().iter().skip(KEEP) {
            let id = v["id"].as_str().unwrap_or_default();
            if id != but {
                self.remove(id);
            }
        }
        self.clear_parts();
    }

    fn clear_parts(&self) {
        for e in std::fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".part") {
                self.remove(&n);
            }
        }
    }

    /// Room for `need` bytes on `place`'s disk (the copies' folder may be a link to another disk), older copies removed for it if they must go (never the newest, nor `but`).
    fn room(&self, place: &Path, need: u64, but: &str, free: Free) -> Result<()> {
        let want = need + SPARE;
        let mut older: Vec<String> = self
            .list()
            .iter()
            .skip(1)
            .filter_map(|v| v["id"].as_str().map(str::to_string))
            .filter(|id| id != but)
            .collect();
        loop {
            // (a disk that can't say is tried: a copy that doesn't fit fails and is removed)
            let there = free(place).unwrap_or(u64::MAX);
            if there >= want {
                return Ok(());
            }
            let Some(oldest) = older.pop() else {
                let real = std::fs::canonicalize(place).unwrap_or_else(|_| place.to_path_buf());
                let home = std::fs::canonicalize(&self.home).unwrap_or_else(|_| self.home.clone());
                let disk = if real.starts_with(&home) {
                    "this disk".to_string()
                } else {
                    format!("the disk your copies are kept on ({})", real.display())
                };
                return Err(err(format!(
                    "it needs {} free on {disk} and there is {}. Free {} and open Fusion again",
                    size(want),
                    size(there),
                    size(want - there)
                )));
            };
            self.remove(&oldest);
        }
    }

    /// Copies everything now; the copy's id.
    fn make(&self, why: &str, program: &str, but: &str, free: Free) -> Result<String> {
        self.clear_parts();
        let items = self.items();
        self.room(&self.dir(), items.iter().map(|i| i.bytes).sum(), but, free)?;
        let stamp = stamp_name(clock::time());
        let mut id = stamp.clone();
        let mut n = 2;
        while self.dir().join(&id).exists() {
            id = format!("{stamp}-{n}");
            n += 1;
        }
        let part = self.dir().join(format!("{id}.part"));
        let done = self.fill(&part, &items, why, program).and_then(|()| {
            let whole = self.dir().join(&id);
            std::fs::rename(&part, &whole).map_err(|e| os(&e, &whole))
        });
        if let Err(e) = done {
            let _ = std::fs::remove_dir_all(&part);
            return Err(e);
        }
        Ok(id)
    }

    fn fill(&self, part: &Path, items: &[Item], why: &str, program: &str) -> Result<()> {
        std::fs::create_dir_all(part).map_err(|e| os(&e, part))?;
        private(part);
        let mut files = Vec::new();
        let mut config = false;
        for i in items {
            let to = part.join(&i.name);
            if i.database {
                copy_database(&i.path, &to)?;
            } else {
                copy_file(&i.path, &to)?;
            }
            config |= i.name.ends_with("config.yml");
            files.push(json!({
                "name": i.name, "path": i.path.to_string_lossy(), "database": i.database, "bytes": i.bytes,
            }));
        }
        // settings kept in the system's preferences (a plist, the registry) go in as the config.yml they stand for
        let paths = Paths::from_env(&self.here.env);
        if !config && let Some(values) = fusion_config::prefs::read(&paths) {
            let values = values?;
            // (none, or a system that doesn't answer with them: going back mustn't put emptiness over what's there)
            if !values.is_empty() {
                let text = pycompat::safe_dump(
                    &pycompat::Py::Dict(values),
                    pycompat::DumpOptions::default(),
                );
                let to = part.join("config.yml");
                std::fs::write(&to, &text).map_err(|e| os(&e, &to))?;
                files.push(json!({
                    "name": "config.yml", "path": paths.config_file().to_string(), "database": false,
                    "bytes": text.len(),
                }));
            }
        }
        let p = part.join(MANIFEST);
        let about = json!({
            "format": 1, "at": clock::time(), "why": why, "from": self.last(), "for": program,
            "bytes": items.iter().map(|i| i.bytes).sum::<u64>(), "files": files,
        });
        std::fs::write(&p, format!("{about:#}\n")).map_err(|e| os(&e, &p))?;
        sync(&p)
    }

    /// Before `program` changes anything: a copy, when another build used this home last.
    pub fn before_update(&self, program: &str, free: Free) -> Result<Made> {
        // (a home nothing has run in: left as it is, so it's still seen as new)
        if !self.home.is_dir() || self.last().as_deref() == Some(program) {
            return Ok(Made::Nothing);
        }
        if !self.items().iter().any(|i| i.database) {
            return Ok(Made::Nothing);
        }
        let _one = self.lock()?;
        let last = self.last();
        if last.as_deref() == Some(program) {
            return Ok(Made::Nothing);
        }
        let now = clock::time();
        // made already (stopped before it was noted), or these two programs taking turns
        let made = self.list().into_iter().any(|v| {
            v["for"] == program
                && v["from"].as_str() == last.as_deref()
                && v["at"].as_f64().is_some_and(|t| (now - t).abs() < AGAIN)
        });
        let out = if made {
            Made::Nothing
        } else {
            Made::Copy(self.make("update", program, "", free)?)
        };
        self.prune("");
        self.remember(program)?;
        Ok(out)
    }

    /// On a home's first start (nothing was there for [`Copies::before_update`] to copy): this program made it.
    pub fn first_run(&self, program: &str) -> Result<()> {
        if self.home.is_dir() && self.last().is_none() {
            self.skip(program)?;
        }
        Ok(())
    }

    /// Notes `program` as the one that ran here last, with no copy made: the user's choice.
    pub fn skip(&self, program: &str) -> Result<()> {
        let _one = self.lock()?;
        self.remember(program)
    }

    /// The copy going back is asked for, if it is.
    pub fn waiting(&self) -> Option<String> {
        self.read(GO_BACK)?["id"].as_str().map(str::to_string)
    }

    /// Ask to go back to copy `id`: done as the next program starts.
    pub fn ask_to_go_back(&self, id: &str) -> Result<()> {
        if !self.list().iter().any(|v| v["id"] == id) {
            return Err(err(format!("there's no copy {id}")));
        }
        let _one = self.lock()?;
        self.write(GO_BACK, &json!({"id": id}))
    }

    /// Goes back to the copy asked for; what happened, for the log. An error means nothing was put back.
    pub fn go_back(&self, program: &str, free: Free) -> Result<Option<String>> {
        if self.waiting().is_none() {
            return Ok(None);
        }
        let _one = self.lock()?;
        let Some(asked) = self.read(GO_BACK) else {
            return Ok(None);
        };
        let id = asked["id"].as_str().unwrap_or_default().to_string();
        let started = asked["saved"].as_str().map(str::to_string);
        match self.put_back(&id, started.as_deref(), program, free) {
            Ok(saved) => {
                let _ = std::fs::remove_file(self.dir().join(GO_BACK));
                self.prune(&id);
                Ok(Some(format!(
                    "went back to the databases and settings of {id}; what was here is saved as {saved}"
                )))
            }
            Err(e) => {
                // before the first file moved, forget it, so Fusion starts as it was; after, the next start finishes it
                if self.read(GO_BACK).is_some_and(|v| v["saved"].is_null()) {
                    let _ = std::fs::remove_file(self.dir().join(GO_BACK));
                }
                Err(e)
            }
        }
    }

    fn put_back(
        &self,
        id: &str,
        started: Option<&str>,
        program: &str,
        free: Free,
    ) -> Result<String> {
        let copy = self.dir().join(id);
        let about = self
            .read(&format!("{id}/{MANIFEST}"))
            .ok_or_else(|| err(format!("the copy {id} can't be read")))?;
        let files: Vec<(PathBuf, PathBuf, bool)> = about["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let name = f["name"].as_str()?;
                Some((
                    copy.join(name),
                    PathBuf::from(f["path"].as_str()?),
                    f["database"] == true,
                ))
            })
            .collect();
        let need = about["bytes"].as_u64().unwrap_or(0);
        let saved = match started {
            Some(s) => s.to_string(),
            None => {
                let now: u64 = self.items().iter().map(|i| i.bytes).sum();
                self.room(&self.home, need + now, id, free)?;
                self.make("going back", program, id, free)?
            }
        };
        // every file whole beside its place, before the first one moves
        let lay = || -> Result<()> {
            for (from, to, database) in &files {
                copy_file(from, &beside(to))?;
                let log = sidecar(from, "-wal");
                if *database && log.is_file() {
                    settle(&beside(to), &log)?;
                }
            }
            Ok(())
        };
        if let Err(e) = lay() {
            for (_, to, _) in &files {
                let _ = std::fs::remove_file(beside(to));
            }
            return Err(e);
        }
        self.write(GO_BACK, &json!({"id": id, "saved": saved}))?;
        for (_, to, database) in &files {
            if *database {
                for s in ["-wal", "-shm", "-journal"] {
                    let _ = std::fs::remove_file(sidecar(to, s));
                }
            }
            std::fs::rename(beside(to), to).map_err(|e| os(&e, to))?;
        }
        Ok(saved)
    }
}

/// `<file>-wal` and the like.
fn sidecar(p: &Path, suffix: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(suffix);
    PathBuf::from(n)
}

fn beside(p: &Path) -> PathBuf {
    sidecar(p, &format!(".{BESIDE}"))
}

/// A database or a settings file at the top of the home; never a password, token or key.
pub(crate) fn wanted(name: &str) -> bool {
    let kind = Path::new(name).extension().and_then(|e| e.to_str());
    matches!(kind, Some("db" | "json" | "yml" | "yaml"))
        && !["secret", "token", "key"].iter().any(|w| name.contains(w))
        // (whether the databases are locked shows in the files themselves: fusion_stores::locked)
        && !name.starts_with("databases-")
}

fn walk(dir: &Path, name: &str, out: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = format!("{name}/{}", e.file_name().to_string_lossy());
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path(), &n, out),
            Ok(t) if t.is_file() => out.push((n, e.path())),
            _ => {}
        }
    }
}

/// (a locked one starts like nothing else: its name and its length say it)
fn is_database(p: &Path) -> bool {
    let mut head = [0u8; 16];
    let Ok(()) = File::open(p).and_then(|mut f| f.read_exact(&mut head)) else {
        return false;
    };
    &head == b"SQLite format 3\0"
        || (p.extension().is_some_and(|e| e == "db")
            && std::fs::metadata(p).is_ok_and(|m| m.len() % 512 == 0))
}

/// Only this user reads the folder.
fn private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// On the disk itself (a file only its reader may open is left to the system).
fn sync(p: &Path) -> Result<()> {
    match File::options().write(true).open(p) {
        Ok(f) => f.sync_all().map_err(|e| os(&e, p)),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(()),
        Err(e) => Err(os(&e, p)),
    }
}

/// A file copied (cloned where the disk can) and on the disk, whole.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
    }
    let n = std::fs::copy(from, to).map_err(|e| os(&e, from))?;
    sync(to)?;
    if std::fs::metadata(to).map_err(|e| os(&e, to))?.len() != n {
        return Err(err(format!("{} wasn't copied whole", from.display())));
    }
    Ok(())
}

/// A database copied as it stands, its write-ahead log with it, while SQLite's write lock keeps every writer out.
fn copy_database(from: &Path, to: &Path) -> Result<()> {
    let sql = |e: rusqlite::Error| err(format!("{}: {e}", from.display()));
    let con = fusion_db::open(from).map_err(sql)?;
    con.busy_timeout(Duration::from_secs(30)).map_err(sql)?;
    match con.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); BEGIN IMMEDIATE") {
        Ok(()) => {}
        // a damaged database is copied as it is: that's what there is to keep
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
            ) => {}
        Err(e) => return Err(sql(e)),
    }
    // the log first: closing the database's own file would let go of the lock
    let log = sidecar(from, "-wal");
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 0) {
        copy_file(&log, &sidecar(to, "-wal"))?;
    }
    copy_file(from, to)
}

/// The log of a copied database written into the file laid beside its place, so one rename moves it all.
fn settle(db: &Path, log: &Path) -> Result<()> {
    let sql = |e: rusqlite::Error| err(format!("{}: {e}", db.display()));
    copy_file(log, &sidecar(db, "-wal"))?;
    let con = fusion_db::open(db).map_err(sql)?;
    con.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .map_err(sql)?;
    con.close().map_err(|(_, e)| sql(e))?;
    for s in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(sidecar(db, s));
    }
    Ok(())
}

/// The first thing a program does on a home, before any store opens: a copy, if another build used it last. What
/// happened, for the log; an error says why this program mustn't go on.
pub fn before_anything(
    env: &Env,
    config: Option<String>,
    db: Option<String>,
) -> std::result::Result<Option<String>, String> {
    // (settings that can't be read are reported, and nothing opened, by the command itself)
    let Ok(copies) = Copies::of(env, config, db) else {
        return Ok(None);
    };
    match copies.before_update(&this_program(), &fusion_reads::storage::disk_free) {
        Ok(Made::Copy(id)) => Ok(Some(format!(
            "saved a copy of the databases and settings before this update ({}; recordings and other large files \
             aren't in it)",
            copies.dir().join(id).display()
        ))),
        Ok(Made::Nothing) => Ok(None),
        Err(e) => Err(format!(
            "can't save a copy of your databases and settings before this update, so nothing was changed: {}. To go \
             on without a copy, run: fusion copies skip",
            e.message
        )),
    }
}

/// Going back to the copy asked for, when nothing has the databases open (the API starting, or the command line). What
/// happened; an error says why this program mustn't go on.
pub fn go_back_if_asked(
    env: &Env,
    config: Option<String>,
    db: Option<String>,
) -> std::result::Result<Option<String>, String> {
    let Ok(copies) = Copies::of(env, config, db) else {
        return Ok(None);
    };
    let _alone = copies
        .waiting()
        .map(|_| fusion_db::turn(&copies.here.home, true, std::time::Duration::from_secs(30)));
    match copies.go_back(&this_program(), &fusion_reads::storage::disk_free) {
        Ok(said) => Ok(said),
        Err(e) if copies.waiting().is_some() => Err(format!(
            "going back to a copy isn't finished: {}. Open Fusion again to finish it",
            e.message
        )),
        Err(e) => Ok(Some(format!(
            "couldn't go back to the copy, so everything is as it was: {}",
            e.message
        ))),
    }
}

/// Whether a running Fusion has this home's catalogue open.
pub fn in_use(copies: &Copies) -> bool {
    offsite::catalogue(&copies.here).is_some_and(|db| !offsite::in_use(&db).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLENTY: Free = &|_| Some(1 << 40);

    fn os_(e: std::io::Error) -> PyError {
        err(e.to_string())
    }

    fn sql(e: rusqlite::Error) -> PyError {
        err(e.to_string())
    }

    /// A home with a catalogue holding one row, a second database, settings, a password and a recording.
    fn home(name: &str) -> Result<(PathBuf, Copies)> {
        let home = std::env::temp_dir().join(format!("before-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("flows/.history")).map_err(os_)?;
        for db in ["pytts.db", "ask.db"] {
            let con = fusion_db::open(home.join(db)).map_err(sql)?;
            con.execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE t(x TEXT); INSERT INTO t VALUES ('old')",
            )
            .map_err(sql)?;
        }
        for (f, t) in [
            ("config.yml", "workers: 1\n"),
            ("flows/mine.json", "{\"v\": 1}"),
            ("ask-secrets.json", "s"),
            ("rclone.conf", "s"),
            ("web.token", "t"),
            ("talk.wav", "a recording"),
        ] {
            std::fs::write(home.join(f), t).map_err(os_)?;
        }
        let mut env = Env::default();
        env.set("HOME", &home.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let copies = Copies::of(&env, None, None)?;
        Ok((home, copies))
    }

    fn says(home: &Path) -> Result<String> {
        let con = fusion_db::open(home.join("pytts.db")).map_err(sql)?;
        con.query_row("SELECT group_concat(x) FROM t", [], |r| r.get(0))
            .map_err(sql)
    }

    fn change(home: &Path, to: &str) -> Result<()> {
        let con = fusion_db::open(home.join("pytts.db")).map_err(sql)?;
        con.execute("UPDATE t SET x = ?1", [to]).map_err(sql)?;
        Ok(())
    }

    fn id_of(m: &Made) -> String {
        match m {
            Made::Copy(id) => id.clone(),
            Made::Nothing => String::new(),
        }
    }

    #[test]
    fn a_new_program_copies_once_and_goes_back() -> Result<()> {
        let (home, c) = home("once")?;
        // a writer that never checkpointed: what's only in the log goes along
        let writer = fusion_db::open(home.join("pytts.db")).map_err(sql)?;
        writer
            .execute_batch("PRAGMA wal_autocheckpoint = 0; INSERT INTO t VALUES ('in the log')")
            .map_err(sql)?;
        let id = id_of(&c.before_update("two", PLENTY)?);
        drop(writer);
        assert!(!id.is_empty());
        assert_eq!(c.before_update("two", PLENTY)?, Made::Nothing);
        let copy = home.join(DIR).join(&id);
        assert!(copy.join("ask.db").is_file() && copy.join("flows/mine.json").is_file());
        for left_out in ["ask-secrets.json", "rclone.conf", "web.token", "talk.wav"] {
            assert!(!copy.join(left_out).exists(), "{left_out}");
        }
        change(&home, "new")?;
        std::fs::write(home.join("config.yml"), "workers: 9\n").map_err(os_)?;
        std::fs::write(home.join("dictionary.json"), "{}").map_err(os_)?;
        c.ask_to_go_back(&id)?;
        assert!(c.go_back("two", PLENTY)?.is_some());
        assert_eq!(says(&home)?, "old,in the log");
        let config = std::fs::read_to_string(home.join("config.yml")).map_err(os_)?;
        assert_eq!(config, "workers: 1\n");
        assert!(
            home.join("dictionary.json").is_file(),
            "made since: it stays"
        );
        // and what was there can be gone back to
        let saved = c
            .list()
            .first()
            .map(|v| v["id"].as_str().unwrap_or_default().to_string());
        c.ask_to_go_back(&saved.unwrap_or_default())?;
        c.go_back("two", PLENTY)?;
        assert_eq!(says(&home)?, "new,new");
        std::fs::remove_dir_all(home).map_err(os_)
    }

    #[test]
    fn a_full_disk_changes_nothing() -> Result<()> {
        let (home, c) = home("full")?;
        let said = c.before_update("two", &|_| Some(1000));
        assert!(
            said.is_err_and(|e| e.message.contains("Free 2")),
            "says how much"
        );
        assert!(c.list().is_empty() && c.last().is_none());
        // going back with no room: forgotten, and everything as it was
        let id = id_of(&c.before_update("two", PLENTY)?);
        change(&home, "new")?;
        c.ask_to_go_back(&id)?;
        assert!(c.go_back("two", &|_| Some(1000)).is_err());
        assert!(c.waiting().is_none());
        assert_eq!(says(&home)?, "new");
        // the user's choice to go on without one
        c.skip("three")?;
        assert_eq!(c.before_update("three", &|_| Some(0))?, Made::Nothing);
        std::fs::remove_dir_all(home).map_err(os_)
    }

    #[test]
    fn stopped_halfway_is_finished_next_time() -> Result<()> {
        let (home, c) = home("halfway")?;
        // stopped while copying: a part is left, and nothing was noted
        let part = home.join(DIR).join("20200101T000000Z.part");
        std::fs::create_dir_all(&part).map_err(os_)?;
        std::fs::write(part.join("pytts.db"), "half").map_err(os_)?;
        assert!(c.list().is_empty());
        let id = id_of(&c.before_update("two", PLENTY)?);
        assert!(!part.exists() && !id.is_empty());
        // stopped after the copy, before the program was noted: that copy is the one
        std::fs::remove_file(home.join(DIR).join(LAST)).map_err(os_)?;
        change(&home, "half upgraded")?;
        assert_eq!(c.before_update("two", PLENTY)?, Made::Nothing);
        assert_eq!(c.list().len(), 1);
        // stopped while going back, with the catalogue moved and the rest not
        c.ask_to_go_back(&id)?;
        let saved = c.make("going back", "two", &id, PLENTY)?;
        c.write(GO_BACK, &json!({"id": id, "saved": saved}))?;
        std::fs::remove_file(home.join("ask.db")).map_err(os_)?;
        assert!(c.go_back("two", PLENTY)?.is_some());
        assert_eq!(says(&home)?, "old");
        assert!(home.join("ask.db").is_file() && c.waiting().is_none());
        std::fs::remove_dir_all(home).map_err(os_)
    }

    #[test]
    fn the_last_few_stay() -> Result<()> {
        let (home, c) = home("few")?;
        let first = id_of(&c.before_update("p0", PLENTY)?);
        for n in 1..5 {
            c.before_update(&format!("p{n}"), PLENTY)?;
        }
        let ids: Vec<Value> = c.list().iter().map(|v| v["id"].clone()).collect();
        assert_eq!(ids.len(), KEEP);
        assert!(!ids.contains(&json!(first)));
        // short of room, older copies go first; the newest never
        let room = std::cell::Cell::new(0u64);
        let grows = |_: &Path| {
            room.set(room.get() + (150 << 20));
            Some(room.get())
        };
        c.before_update("p9", &grows)?;
        assert_eq!(c.list().len(), 3, "one went to make room, one was made");
        std::fs::remove_dir_all(home).map_err(os_)
    }

    /// The copies' folder a link to another disk: that disk's room counts, and the message names it.
    #[cfg(unix)]
    #[test]
    fn copies_kept_on_another_disk_need_room_there() -> Result<()> {
        let (home, c) = home("linked")?;
        let other = home.with_extension("other-disk");
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&other).map_err(os_)?;
        std::os::unix::fs::symlink(&other, home.join(DIR)).map_err(os_)?;
        let full = |p: &Path| Some(if p.ends_with(DIR) { 1 << 20 } else { 1 << 40 });
        let said = c.before_update("one", &full).err().map(|e| e.message);
        let real = std::fs::canonicalize(&other).map_err(os_)?;
        assert!(
            said.as_ref()
                .is_some_and(|m| m.contains(&real.display().to_string())),
            "{said:?}"
        );
        // no room on the home's own disk is no matter then
        let fits = |p: &Path| Some(if p.ends_with(DIR) { 1 << 40 } else { 1 << 20 });
        c.before_update("one", &fits)?;
        assert_eq!(c.list().len(), 1);
        std::fs::remove_dir_all(other).map_err(os_)?;
        std::fs::remove_dir_all(home).map_err(os_)
    }

    #[test]
    fn a_home_nothing_ran_in_is_left_alone() -> Result<()> {
        let home = std::env::temp_dir().join(format!("before-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).map_err(os_)?;
        let mut env = Env::default();
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let c = Copies::of(&env, None, None)?;
        assert_eq!(c.before_update("one", PLENTY)?, Made::Nothing);
        assert!(!home.join(DIR).exists());
        std::fs::remove_dir_all(home).map_err(os_)
    }
}
