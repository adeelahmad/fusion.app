//! Locking the archive's databases (ADR-150): the key a process opens them with, the change-over of an existing archive,
//! and going back.
//!
//! `<home>/databases-locked.json` says that a home's databases are locked. It holds the key as `keys.json` does beside a
//! backup, locked by the passphrase and by the recovery key: with the system's secret store lost, either still opens the
//! archive ([`open_with`]). Nothing in it is secret.
//!
//! The change-over ([`do_what_was_asked`]) runs as Fusion starts, before anything opens a database. Each one is copied,
//! locked, compared row by row and swapped in with one rename (`fusion_db::change`); the readable one stays beside it as
//! `<file>.readable` until the person deletes them ([`forget_readable`]). A plain and a locked database work side by
//! side, so a stop halfway leaves an archive that opens, and the next start goes on.
//!
//! The files Fusion makes ([`follows`]) go through `fusion_crypt::door` with a key of their own. New ones are locked
//! as soon as the databases are; the ones from before when the person deletes the readable copies, and all are made
//! readable again after the databases are ([`settle_files`]), while Fusion runs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fusion_catalogue::clock;
use fusion_config::{Env, Paths, PyError, Result};
use fusion_crypt::door;
use fusion_reads::api::Api;
use pycompat::Py;
use serde_json::{Value, json};

use crate::backup::{self, Keys, text_of};
use crate::offsite::{self, Here};

/// Says that the databases of this home are locked.
pub const MARKER: &str = "databases-locked.json";
/// What the person asked for, done as Fusion starts next.
const ASKED: &str = "databases-asked.json";
/// Ends the name of the readable one kept beside a locked database.
const READABLE: &str = ".readable";
/// What the databases' key is made for (`Keys::of`). Never change it.
const PURPOSE: &str = "databases";
/// What the key of the files Fusion makes is made for. Never change it.
pub(crate) const FILES: &str = "files";
/// How long the readable ones are kept before Fusion suggests deleting them.
pub const DAYS: u32 = 14;
/// A check of a backup older than this doesn't count.
const CHECKED_WITHIN: f64 = 30.0 * 86400.0;
/// Left free beside the copies.
const SPARE: u64 = 200 << 20;

fn err(m: impl Into<String>) -> PyError {
    PyError::new("LockError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    err(format!("{}: {e}", p.display()))
}

fn sql(p: &Path) -> impl Fn(rusqlite::Error) -> PyError + '_ {
    move |e| err(format!("{}: {e}", p.display()))
}

fn read(h: &Here, name: &str) -> Option<Value> {
    let text = std::fs::read_to_string(h.home.join(name)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write(h: &Here, name: &str, v: &Value) -> Result<()> {
    let p = h.home.join(name);
    let tmp = p.with_extension("json.tmp");
    let put = || {
        std::fs::write(&tmp, format!("{v:#}\n"))?;
        std::fs::File::options()
            .write(true)
            .open(&tmp)?
            .sync_all()?;
        std::fs::rename(&tmp, &p)
    };
    put().map_err(|e| os(&e, &p))
}

fn gone(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(os(&e, p)),
        _ => Ok(()),
    }
}

/// `keys.json`'s contents as serde has them, and back.
pub(crate) fn plain(doc: &Py) -> Value {
    pycompat::json_dumps(doc, true)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

fn doc_of(marker: &Value) -> Option<Py> {
    pycompat::json_loads(&marker["keys"].to_string()).ok()
}

/// The databases there are: the home's own, the clipboard's, the passages', the catalogue wherever it is, and its
/// fingerprints'.
pub fn databases(h: &Here) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(&h.home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "db"))
        .collect();
    all.push(h.home.join("clips").join("clips.db"));
    let vectors = fusion_reads::rag::vectors_path(&h.home);
    // (the words of the folders searched where they are)
    all.push(vectors.with_file_name("folders.db"));
    all.push(vectors);
    // (what your other devices sent)
    all.push(h.home.join("sync").join("theirs.db"));
    let catalogue = offsite::catalogue(h).unwrap_or_else(|| h.home.join("pytts.db"));
    all.push(offsite::prints_folder(&catalogue).join("index.db"));
    all.push(catalogue);
    let mut out: Vec<PathBuf> = all
        .into_iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What each database is.
fn kinds(h: &Here) -> Result<Vec<(PathBuf, fusion_db::Kind)>> {
    databases(h)
        .into_iter()
        .map(|p| {
            let k = fusion_db::kind(&p).map_err(sql(&p))?;
            Ok((p, k))
        })
        .collect()
}

/// Every readable copy of the databases that Fusion made: the ones kept from locking them, and those saved before
/// updates and restores.
fn readable(h: &Here) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut look = |dir: &Path, deep: bool| {
        let mut dirs = vec![dir.to_path_buf()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                let n = e.file_name().to_string_lossy().into_owned();
                match e.file_type() {
                    Ok(t) if t.is_dir() && deep => dirs.push(p),
                    Ok(t) if t.is_file() => {
                        let ours = n.ends_with(READABLE)
                            || n.contains(".before-restore-")
                            || (deep && n.ends_with(".db"));
                        if ours && matches!(fusion_db::kind(&p), Ok(fusion_db::Kind::Plain)) {
                            out.push(p);
                        }
                    }
                    _ => {}
                }
            }
        }
    };
    // (the databases come by their real paths: the home too, or what's in it counts twice where it's a link, and always
    // on Windows)
    let home = std::fs::canonicalize(&h.home).unwrap_or_else(|_| h.home.clone());
    look(&home.join(crate::before_update::DIR), true);
    let mut dirs: Vec<PathBuf> = databases(h)
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    dirs.push(home);
    dirs.sort();
    dirs.dedup();
    for d in dirs {
        look(&d, false);
    }
    out.sort();
    out.dedup();
    out
}

fn here(env: &Env, config: Option<String>, db: Option<String>) -> Option<Here> {
    let api = Api::new(env.clone(), config, db);
    let home = PathBuf::from(Paths::from_env(env).home.to_string());
    Some(Here::new((*api.cfg().ok()?).clone(), env.clone(), home))
}

/// The key of the files Fusion makes; `lock`: new ones are locked.
fn use_files_key(h: &Here, lock: bool) {
    if let Some(k) = backup::local_keys_of(h, FILES) {
        door::use_key(k.secret(), lock);
    }
}

/// The first thing a program does: takes the databases' key, when this home's are locked. Without it, every locked
/// database says why it can't be opened, and nothing touches them.
pub fn take_key(env: &Env, config: Option<String>, db: Option<String>) {
    // (settings that can't be read are reported by the command itself)
    let Some(h) = here(env, config, db) else {
        return;
    };
    let marker = read(&h, MARKER);
    let mine = || backup::local_keys_of(&h, PURPOSE);
    match &marker {
        Some(m) => match mine() {
            Some(k) if m["keys"]["key_id"] == k.key_id.as_str() => {
                fusion_db::use_key(k.secret(), m["off"] != true);
                use_files_key(&h, m["off"] != true);
            }
            _ => fusion_db::no_key(
                "this archive is locked and its key isn't on this computer any more. Open it with your passphrase or \
                 your recovery key: fusion encryption open",
            ),
        },
        // (a catalogue put back from a backup of a locked one)
        None => {
            let locked = offsite::catalogue(&h)
                .filter(|p| p.is_file())
                .is_some_and(|p| matches!(fusion_db::kind(p), Ok(fusion_db::Kind::Locked)));
            if locked && let Some(k) = mine() {
                fusion_db::use_key(k.secret(), true);
                use_files_key(&h, true);
                let _ = mark(&h, false); // (tried again at the next start)
            } else if read(&h, ASKED).is_some_and(|a| a["files"].is_string())
                || crate::vault::root(&h.home).is_dir()
            {
                // (the databases are readable again; some file may still be locked, here, in the vault or in the
                // default store)
                use_files_key(&h, false);
            }
        }
    }
}

/// The archive's key back on this computer, from the passphrase or the recovery key.
pub fn open_with(h: &Here, passphrase: &str, recovery: &str) -> Result<()> {
    let marker = read(h, MARKER).ok_or_else(|| err("this computer's databases aren't locked"))?;
    let doc = doc_of(&marker).ok_or_else(|| err(format!("{MARKER} can't be read")))?;
    let master = backup::unlock_master(&doc, passphrase, recovery)?;
    if let Some(k) = backup::local_keys_of(h, PURPOSE) {
        if k.key_id == text_of(&doc, "key_id") {
            return Ok(());
        }
        return Err(err(
            "this computer has another archive's key, so this one's can't be put in its place",
        ));
    }
    backup::adopt(h, &master, &doc)?;
    Ok(())
}

/// The recovery key, typed back: proof that the person has it. Remembered for this key.
pub fn recovery_typed(h: &Here, recovery: &str) -> Result<()> {
    let have = backup::local(h).ok_or_else(|| err("set up backups first (Settings › Backups)"))?;
    let doc = fusion_reads::py::get_or_none(&have, "doc").clone();
    backup::unlock_master(&doc, "", recovery)
        .map_err(|_| err("that isn't this archive's recovery key"))?;
    let mut asked = read(h, ASKED).unwrap_or_else(|| json!({}));
    asked["recovery"] = json!({"key_id": text_of(&doc, "key_id"), "at": clock::time()});
    write(h, ASKED, &asked)?;
    backup::recovery_kept(h)
}

/// A new recovery key took the old one's place: it's to be typed back before anything more is locked.
pub(crate) fn recovery_changed(h: &Here) -> Result<()> {
    let Some(mut asked) = read(h, ASKED) else {
        return Ok(());
    };
    asked["recovery"] = Value::Null;
    write(h, ASKED, &asked)
}

/// When a backup was last checked and found whole.
fn backup_checked(h: &Here) -> Option<f64> {
    let st = plain(&backup::status(h).ok()?);
    st["destinations"]
        .as_array()?
        .iter()
        .filter(|d| d["verify"]["ok"] == true)
        .filter_map(|d| d["verify"]["at"].as_f64())
        .max_by(f64::total_cmp)
}

/// What's still to do before the databases can be locked: `passphrase`, `recovery`, `backup`.
pub(crate) fn missing(h: &Here) -> Vec<&'static str> {
    let Some(keys) = backup::local_keys(h) else {
        return vec!["passphrase", "recovery", "backup"];
    };
    let mut out = Vec::new();
    let asked = read(h, ASKED).unwrap_or(Value::Null);
    if asked["recovery"]["key_id"] != keys.key_id.as_str() {
        out.push("recovery");
    }
    if backup_checked(h).is_none_or(|t| clock::time() - t > CHECKED_WITHIN) {
        out.push("backup");
    }
    out
}

/// Asks for the databases to be locked, or readable again, as Fusion starts next. Locking waits for [`missing`].
pub fn ask(h: &Here, lock: bool) -> Result<()> {
    if lock && let Some(first) = missing(h).first() {
        return Err(err(match *first {
            "passphrase" => "set up backups first (Settings › Backups)",
            "recovery" => "type your recovery key first, so it's sure you have it",
            _ => "make a backup and check it first (Settings › Backups)",
        }));
    }
    // (said now, not after a restart)
    room(
        &to_change(h, lock)?,
        lock,
        &fusion_reads::storage::disk_free,
    )?;
    let mut asked = read(h, ASKED).unwrap_or_else(|| json!({}));
    asked["want"] = json!(if lock { "lock" } else { "open" });
    write(h, ASKED, &asked)
}

/// Not after all.
pub fn never_mind(h: &Here) -> Result<()> {
    let mut asked = read(h, ASKED).unwrap_or_else(|| json!({}));
    asked["want"] = Value::Null;
    write(h, ASKED, &asked)
}

/// How things are, for Settings and the command line.
pub fn status(h: &Here) -> Result<Value> {
    let marker = read(h, MARKER);
    let asked = read(h, ASKED).unwrap_or(Value::Null);
    let (mut locked, mut open) = (0, Vec::new());
    for (p, k) in kinds(h)? {
        match k {
            fusion_db::Kind::Locked => locked += 1,
            fusion_db::Kind::Plain => open.push(p.to_string_lossy().into_owned()),
            fusion_db::Kind::New => {}
        }
    }
    let left = deletable(h, locked > 0);
    let size: u64 = left
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    let since = marker.as_ref().and_then(|m| m["since"].as_f64());
    Ok(json!({
        "databases": {
            "on": marker.as_ref().is_some_and(|m| m["off"] != true),
            "since": since,
            "locked": locked,
            "readable": open,
            "waiting": asked["want"],
            "error": asked["error"],
            "missing": missing(h),
            // (the key in a file of the home, beside what it opens: whoever has the disk has both)
            "key_beside": !fusion_config::vault::active(&h.home),
            "old_passphrase": backup::old_passphrase(h),
        },
        "files": {
            "state": asked["files"],
            "looked": LOOKED.load(Ordering::Relaxed),
            "of": OF.load(Ordering::Relaxed),
            "error": asked["files_error"],
        },
        "readable_copies": {
            "count": left.len(),
            "bytes": size,
            "suggested": locked > 0 && open.is_empty() && !left.is_empty()
                && since.is_some_and(|t| clock::time() - t > f64::from(DAYS) * 86400.0),
        },
    }))
}

/// Does what was asked for ([`ask`]). Called as the API starts, when nothing has a database open; what happened, for the
/// log. What fails is remembered and shown, and Fusion goes on with the databases as they are.
pub fn do_what_was_asked(
    env: &Env,
    config: Option<String>,
    db: Option<String>,
    log: &dyn Fn(&str),
) {
    let Some(h) = here(env, config, db) else {
        return;
    };
    let Some(mut asked) = read(&h, ASKED) else {
        return;
    };
    let lock = match asked["want"].as_str() {
        Some("lock") => true,
        Some("open") => false,
        _ => return,
    };
    // (nothing copied while Fusion was closed is written meanwhile)
    let _alone = fusion_db::turn(&h.home, true, std::time::Duration::from_secs(30));
    let done = change_over(&h, lock, &fusion_reads::storage::disk_free, log);
    asked["error"] = Value::Null;
    match done {
        Ok(()) => {
            asked["want"] = Value::Null;
            asked["files"] = json!(if lock { "new" } else { "open" });
        }
        Err(e) => {
            log(&e.message);
            asked["error"] = json!(e.message);
        }
    }
    if let Err(e) = write(&h, ASKED, &asked) {
        log(&e.message);
    }
}

/// The messages the GPG keys of this archive open, and whose each is: from its key, or, when that's gone, from what the
/// locked databases have beside them.
pub fn gpg_keys(h: &Here) -> Vec<(String, String)> {
    let mut all = crate::gpg::keys(h);
    if all.is_empty()
        && let Some(m) = read(h, MARKER)
    {
        let doc = pycompat::json_loads(&m["keys"].to_string());
        all = doc.map_or_else(|_| Vec::new(), |d| crate::gpg::keys_in(&d));
    }
    all.iter()
        .map(|k| (text_of(k, "who"), text_of(k, "message")))
        .collect()
}

/// Writes [`MARKER`]; `off`: they're being made readable again.
fn mark(h: &Here, off: bool) -> Result<()> {
    let have = backup::local(h).ok_or_else(|| err("the archive's key isn't on this computer"))?;
    let since = read(h, MARKER)
        .map(|m| m["since"].clone())
        .filter(Value::is_number)
        .unwrap_or_else(|| json!(clock::time()));
    let doc = plain(fusion_reads::py::get_or_none(&have, "doc"));
    write(
        h,
        MARKER,
        &json!({"format": 1, "since": since, "off": off, "keys": doc}),
    )
}

/// The databases that aren't as they're wanted yet.
fn to_change(h: &Here, lock: bool) -> Result<Vec<PathBuf>> {
    let want = if lock {
        fusion_db::Kind::Locked
    } else {
        fusion_db::Kind::Plain
    };
    Ok(kinds(h)?
        .into_iter()
        .filter(|(_, k)| *k != want && *k != fusion_db::Kind::New)
        .map(|(p, _)| p)
        .collect())
}

/// Room for all of it before the first one is changed: a locked database's readable one stays beside it, so on each disk
/// that's every one's size again, and the largest's once more for what SQLite writes while it changes it.
fn room(todo: &[PathBuf], lock: bool, free: &dyn Fn(&Path) -> Option<u64>) -> Result<()> {
    // (a disk, one of its databases, all their sizes and the largest)
    let mut disks: Vec<(Option<u64>, &Path, u64, u64)> = Vec::new();
    for p in todo {
        let n = std::fs::metadata(p).map_or(0, |m| m.len());
        let disk = crate::home_move::device(p);
        match disks.iter_mut().find(|d| d.0 == disk) {
            Some(d) => {
                d.2 += n;
                d.3 = d.3.max(n);
            }
            None => disks.push((disk, p, n, n)),
        }
    }
    for (_, p, all, largest) in disks {
        let stays = if lock { all } else { largest };
        let need = stays + largest + SPARE;
        let Some(there) = free(p).filter(|there| *there < need) else {
            continue;
        };
        let size = crate::repository::size_text;
        return Err(err(format!(
            "{} the databases needs {} free on the disk of {} and there is {}. Free {} first",
            if lock { "locking" } else { "opening" },
            size(need),
            p.parent().unwrap_or(p).display(),
            size(there),
            size(need - there)
        )));
    }
    Ok(())
}

fn change_over(
    h: &Here,
    lock: bool,
    free: &dyn Fn(&Path) -> Option<u64>,
    log: &dyn Fn(&str),
) -> Result<()> {
    let keys = backup::local_keys_of(h, PURPOSE)
        .ok_or_else(|| err("the archive's key isn't on this computer"))?;
    let key = keys.secret();
    let todo = to_change(h, lock)?;
    for p in &todo {
        let users = offsite::in_use(p);
        if !users.is_empty() {
            return Err(err(format!(
                "{} is open in something else ({}). Quit it and open Fusion again",
                p.display(),
                users.join(", ")
            )));
        }
    }
    room(&todo, lock, free)?;
    // before the first one is locked, and until the last one is readable: from here every program needs the key
    mark(h, !lock)?;
    fusion_db::use_key(key, lock);
    use_files_key(h, lock);
    for (n, p) in todo.iter().enumerate() {
        log(&format!(
            "{} {} ({} of {})…",
            if lock { "locking" } else { "opening" },
            p.display(),
            n + 1,
            todo.len()
        ));
        let keep = lock.then(|| fusion_db::beside(p, READABLE));
        fusion_db::change(p, key, lock, keep.as_deref()).map_err(sql(p))?;
    }
    if !lock {
        gone(&h.home.join(MARKER))?;
        fusion_db::forget_key();
    }
    log(if lock {
        "the databases are locked. The readable ones are kept beside them until you delete them in Settings"
    } else {
        "the databases are readable again"
    });
    Ok(())
}

/// Of [`readable`], what the person can have deleted: all of it once databases are locked. While they're all readable, only
/// what locking them left, which nothing uses any more.
fn deletable(h: &Here, locked: bool) -> Vec<PathBuf> {
    let mut all = readable(h);
    all.retain(|p| locked || p.to_string_lossy().ends_with(READABLE));
    all
}

/// Deletes the readable copies, once every database is locked and opens; how many went. With every database readable
/// again, those from when they were locked.
pub fn forget_readable(h: &Here) -> Result<usize> {
    let now = kinds(h)?;
    let mut any = false;
    if now.iter().all(|(_, k)| *k != fusion_db::Kind::Locked) {
        let left = deletable(h, false);
        if !left.is_empty() {
            for p in &left {
                gone(p)?;
            }
            return Ok(left.len());
        }
    }
    for (p, k) in now {
        match k {
            fusion_db::Kind::Plain => {
                return Err(err(format!(
                    "{} isn't locked yet, so nothing was deleted",
                    p.display()
                )));
            }
            fusion_db::Kind::Locked => {
                fusion_db::open(&p)
                    .and_then(|c| c.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())))
                    .map_err(sql(&p))?;
                any = true;
            }
            fusion_db::Kind::New => {}
        }
    }
    if !any {
        return Err(err("the databases aren't locked, so nothing was deleted"));
    }
    let all = readable(h);
    for p in &all {
        for end in ["", "-wal", "-shm", "-journal"] {
            gone(&fusion_db::beside(p, end))?;
        }
    }
    let mut asked = read(h, ASKED).unwrap_or_else(|| json!({}));
    asked["files"] = json!("lock");
    write(h, ASKED, &asked)?;
    Ok(all.len())
}

/// Where the files Fusion makes are, below the home (what people had it make, and what it read, have settings of their
/// own for where they go).
const OURS: [&str; 13] = [
    "mail",
    "shared",
    "datasets",
    "evals",
    "tune",
    "calendars",
    "agents",
    "labels",
    "hooks/payloads",
    "routines",
    // (channels read in, and tables sent to be looked through)
    CHANNELS,
    TABLES,
    // (of a conversation's folder, what the person attached: the rest is its shell's own)
    CHATS,
];
const CHATS: &str = "ask-chats";
const CHANNELS: &str = "mattermost";
const TABLES: &str = "data";
/// The largest locked SQLite file opened: it's held in memory, so a larger one sent to be looked through isn't locked.
pub const IN_MEMORY: u64 = 1 << 30;
/// Grows when [`OURS`] does: an archive that was locked before is looked through again, whatever its files' times.
const ALL: u32 = 2;
/// Files at the top of the home that hold the person's own words, or say what they read, look for and care about.
const OURS_AT_TOP: [&str; 5] = [
    "dictionary.json",
    "feeds.json",
    "feeds-seen.json",
    "data.json",
    "mail-important.json",
];
/// Below those: other people's programs and models, and their data. They're worked on by programs that know nothing of
/// Fusion's lock, and hold nothing of the person's, but Label Studio's own.
const NOT_OURS: [&str; 6] = [
    "tune/speech/venv",
    "tune/speech/cache",
    "tune/speech/base",
    "tune/speech/trial",
    "tune/speech/check",
    "tune/label-studio",
];

/// Whether a file's name says it's a recording: transcribing works on the file itself, so one somebody sent in a channel
/// stays an ordinary file, as every recording does.
pub fn a_recording(name: &str) -> bool {
    use fusion_reads::sources::{AUDIO_EXTS, VIDEO_EXTS};
    Path::new(name).extension().is_some_and(|x| {
        AUDIO_EXTS
            .iter()
            .chain(&VIDEO_EXTS)
            .any(|e| x.eq_ignore_ascii_case(e))
    })
}

/// A database sent to be looked through that's too large to be opened from memory.
fn too_large(h: &Here, rel: &Path) -> bool {
    let p = h.home.join(rel);
    rel.extension().is_some_and(|e| {
        ["db", "sqlite", "sqlite3", "db3"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    }) && std::fs::metadata(&p).is_ok_and(|m| m.len() > IN_MEMORY)
        && !door::looks_locked(&p)
}

/// Whether a file below [`OURS`] stays as it is: someone else's, or keys, which the vault keeps and reads itself.
fn left(h: &Here, rel: &Path) -> bool {
    if rel.starts_with(CHANNELS) {
        return a_recording(&rel.to_string_lossy());
    }
    if rel.starts_with(TABLES) {
        return too_large(h, rel);
    }
    NOT_OURS.iter().any(|d| rel.starts_with(d))
        || fusion_config::vault::FILES
            .iter()
            .any(|f| rel == Path::new(f))
}

fn stores(h: &Here) -> [fusion_resources::DerivedStore; 2] {
    use fusion_resources::DerivedStore as D;
    [D::for_home(&h.home, &h.env), D::made(&h.home, &h.env)]
}

/// Whether a file is one that Fusion makes, and so locked when the databases are.
pub(crate) fn follows(h: &Here, p: &Path) -> bool {
    stores(h).iter().any(|s| p.starts_with(&s.root))
        || p.strip_prefix(&h.home).is_ok_and(|rel| {
            OURS_AT_TOP.iter().any(|f| rel == Path::new(f))
                || OURS.iter().any(|d| rel.starts_with(d)) && !left(h, rel)
            && (!rel.starts_with(CHATS) || rel.components().nth(2).is_some_and(|c| c.as_os_str() == "files"))
            // (of an account's folder, the messages: where its watcher is, it reads and writes itself)
            && (!rel.starts_with("mail") || p.extension().is_some_and(|e| e == "eml"))
        })
}

/// Where each conversation keeps what was attached to it.
fn attached(h: &Here) -> Vec<PathBuf> {
    std::fs::read_dir(h.home.join(CHATS))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("files"))
        .filter(|p| p.is_dir())
        .collect()
}

/// The files Fusion made, but for what it read (its own store): few enough to look through at each start.
fn made(h: &Here) -> Vec<PathBuf> {
    let [_, made] = stores(h);
    let mut out = door::below(&made.root);
    out.extend(
        crate::mail_archive::messages(&h.home)
            .into_iter()
            .map(|m| m.1),
    );
    out.extend(
        OURS_AT_TOP
            .iter()
            .map(|f| h.home.join(f))
            .filter(|p| p.is_file()),
    );
    let kept = OURS.iter().filter(|d| **d != "mail" && **d != CHATS);
    let mut dirs: Vec<PathBuf> = kept.map(|d| h.home.join(d)).collect();
    dirs.extend(attached(h));
    // (posters, copies of videos made for the browser, tracks taken out of recordings, and small copies of photos)
    dirs.extend(["web", "tracks", "gallery"].map(|d| h.cache.join(d)));
    for d in dirs {
        out.extend(
            door::below(&d)
                .into_iter()
                .filter(|p| p.strip_prefix(&h.home).map_or(true, |rel| !left(h, rel))),
        );
    }
    out
}

/// Whether a file is whole: one half written is for whoever writes it.
fn finished(p: &Path) -> bool {
    let n = p.file_name().unwrap_or_default().to_string_lossy();
    !n.ends_with(".tmp") && !n.ends_with(".part") && !n.contains(".part.")
}

/// Whether a file was put or changed there after `then` (a restore gives it the time it had, so that alone won't do).
fn since(p: &Path, then: f64) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        m.ctime() as f64 >= then - 2.0
    }
    #[cfg(not(unix))]
    {
        [m.created(), m.modified()]
            .into_iter()
            .flatten()
            .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .any(|t| t.as_secs_f64() >= then - 2.0)
    }
}

/// How far [`settle_files`] is: files looked at, and how many there are (0: it isn't running).
static LOOKED: AtomicUsize = AtomicUsize::new(0);
static OF: AtomicUsize = AtomicUsize::new(0);

/// The files Fusion made, all locked or all readable again, as was asked ([`forget_readable`], or the databases made
/// readable). One after the other, each read back before it takes the old one's place, so it can stop anywhere and go
/// on later. How many were changed.
pub fn settle_files(h: &Here) -> Result<usize> {
    let asked = read(h, ASKED).unwrap_or(Value::Null);
    let whole = asked["all"] == ALL;
    let (lock, all) = match asked["files"].as_str() {
        Some("lock") => (true, true),
        Some("open") => (false, true),
        // (locked by a Fusion that left out some of them; or only what came since: put back from a backup, or left
        // readable by a Fusion that was stopped)
        Some("locked") => (true, false),
        // (a locked archive put back on a computer that had none)
        None if asked.is_null()
            && door::locking()
            && read(h, MARKER).is_some_and(|m| m["off"] != true) =>
        {
            (true, true)
        }
        _ => return Ok(0),
    };
    let began = clock::time();
    if !door::has_key() || lock != door::locking() {
        return Err(err("the key for Fusion's files isn't on this computer"));
    }
    let mut all = match all {
        true => door::below(&stores(h)[0].root),
        false => vec![],
    };
    // (the clipboard history's pictures and long texts)
    all.extend(fusion_clips::files(&h.home));
    all.extend(made(h));
    all.retain(|p| finished(p));
    if !lock {
        all.extend(door::below(&logs(h)));
    }
    if lock && whole {
        let then = asked["swept"].as_f64().unwrap_or(0.0);
        all.retain(|p| since(p, then));
    }
    if lock {
        // (what rclone kept of recordings that were played from a cloud drive: nothing is kept there any more)
        let _ = std::fs::remove_dir_all(fusion_reads::storage::vfs_dir(&h.home));
    }
    LOOKED.store(0, Ordering::Relaxed);
    OF.store(all.len(), Ordering::Relaxed);
    let (mut changed, mut failed) = (0, None);
    for p in &all {
        let size = std::fs::metadata(p).map_or(0, |m| m.len());
        if fusion_reads::storage::disk_free(p).is_some_and(|there| there < size + SPARE) {
            failed = Some("the disk is almost full. Free some space".to_string());
            break;
        }
        match door::change(p, lock) {
            Ok(true) => changed += 1,
            Ok(false) => {}
            // (cleared away meanwhile)
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failed = Some(format!("{}: {e}", p.display())),
        }
        LOOKED.fetch_add(1, Ordering::Relaxed);
    }
    OF.store(0, Ordering::Relaxed);
    // (read again: something else may have been asked for meanwhile)
    let mut asked = read(h, ASKED).unwrap_or_else(|| json!({}));
    asked["files_error"] = json!(failed);
    let now = asked["files"].as_str().unwrap_or_default();
    if failed.is_none() && (lock && matches!(now, "" | "lock" | "locked") || !lock && now == "open")
    {
        asked["files"] = json!(if lock { "locked" } else { "opened" });
        asked["clips"] = json!(lock);
        asked["all"] = if lock { json!(ALL) } else { Value::Null };
        asked["swept"] = json!(began);
    }
    write(h, ASKED, &asked)?;
    failed.map_or(Ok(changed), |e| Err(err(e)))
}

/// [`settle_files`] while Fusion runs, one at a time; what fails is shown in Settings and tried again at the next start.
pub fn settle_files_in_background(h: Here, log: impl Fn(&str) + Send + 'static) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        match settle_files(&h) {
            Ok(0) => {}
            Ok(n) => log(&format!("{n} of the files Fusion made were changed")),
            Err(e) => log(&e.message),
        }
        BUSY.store(false, Ordering::SeqCst);
    });
}

/// The API has started and its databases are settled: readable copies that a stopped Fusion left are cleared away, and
/// the files Fusion made follow the databases.
pub fn started(
    env: &Env,
    config: Option<String>,
    db: Option<String>,
    log: impl Fn(&str) + Send + 'static,
) {
    let Some(h) = here(env, config, db) else {
        return;
    };
    for e in std::fs::read_dir(h.home.join("cache"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(".copy.") && n.ends_with(".tmp") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    // (a move into the vault that was stopped after the locked copy was in place)
    let went = offsite::catalogue(&h)
        .filter(|p| p.is_file())
        .map(|p| fusion_catalogue::Store::new(&p.to_string_lossy()).and_then(|s| s.open()))
        .transpose()
        .and_then(|st| {
            // (and a vault with a lock of its own that was open)
            crate::vault_lock::started(&h, || {
                st.map_or(Ok(0), |st| crate::vault::finish(&h, &st))
                    .map(|_| ())
            })
        });
    if let Err(e) = went {
        log(&format!("the vault: {}", e.message));
    }
    // (attachments a shell worked on when Fusion was stopped)
    if door::locking() {
        for d in attached(&h) {
            if let Err(e) = door::lock_up(&d) {
                log(&format!("{}: {e}", d.display()));
            }
        }
    }
    lock_logs(&h, false);
    settle_files_in_background(h, log);
}

fn logs(h: &Here) -> PathBuf {
    let dir = fusion_reads::py::str_or_empty(h.cfg.get("log_dir"));
    fusion_reads::logs::folder_for(&dir, &h.home.to_string_lossy(), &h.env)
}

/// The logs nothing writes on any more, locked; `all`: Fusion is closing, so that's every one.
pub fn lock_logs(h: &Here, all: bool) {
    fusion_reads::logs::lock_up(&logs(h), all);
}

/// Fusion is closing, and what it started has ended.
pub fn closing(env: &Env, config: Option<String>, db: Option<String>) {
    if door::locking()
        && let Some(h) = here(env, config, db)
    {
        lock_logs(&h, true);
        if door::vault_is_open()
            && let Err(e) = crate::vault_lock::close(&h)
        {
            eprintln!(
                "fusion: the vault couldn't be locked: {}. It is as Fusion starts next",
                e.message
            );
        }
    }
}

/// The passphrase changed: the copy of the key beside the databases changes with it.
pub fn passphrase_changed(h: &Here) -> Result<()> {
    let (Some(mut m), Some(have)) = (read(h, MARKER), backup::local(h)) else {
        return Ok(());
    };
    m["keys"] = plain(fusion_reads::py::get_or_none(&have, "doc"));
    write(h, MARKER, &m)
}

/// A database that came out of a backup or a snapshot, opened with `from`: locked with this computer's key when that's
/// another one. A computer with no key yet takes the backup's.
pub fn settle(h: &Here, p: &Path, from: &Keys) -> Result<()> {
    if !matches!(fusion_db::kind(p).map_err(sql(p))?, fusion_db::Kind::Locked) {
        return Ok(());
    }
    let Some(theirs) = from.for_use(PURPOSE) else {
        return Err(err(format!(
            "{} is locked with a key that isn't here",
            p.display()
        )));
    };
    if let Some(mine) = backup::local_keys_of(h, PURPOSE) {
        if mine.key_id != theirs.key_id {
            fusion_db::rekey(p, theirs.secret(), mine.secret()).map_err(sql(p))?;
        }
        return Ok(());
    }
    from.keep_here(h).map(|_| ())
}

/// [`settle`] for a file of the vault that came out of a backup.
pub fn settle_file(h: &Here, p: &Path, from: &Keys) -> Result<()> {
    let Some(theirs) = from.for_use(FILES) else {
        return Ok(()); // (a backup from before there was a vault)
    };
    match backup::local_keys_of(h, FILES) {
        Some(mine) if mine.key_id != theirs.key_id => {
            door::change_key(p, theirs.secret(), mine.secret()).map_err(|e| os(&e, p))?;
            Ok(())
        }
        Some(_) => Ok(()),
        None => from.keep_here(h).map(|_| ()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use fusion_db::Kind;

    use super::*;

    const WORDS: &str = "PASSPORT-ZX0000001";
    const PLENTY: &dyn Fn(&Path) -> Option<u64> = &|_| Some(1 << 40);
    fn fill(p: &Path) -> Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
        }
        let c = fusion_db::open(p).map_err(sql(p))?;
        c.execute_batch(&format!(
            "PRAGMA journal_mode = WAL; CREATE TABLE IF NOT EXISTS t(x TEXT); INSERT INTO t VALUES ('{WORDS}')"
        ))
        .map_err(sql(p))
    }

    fn rows(p: &Path) -> Result<i64> {
        fusion_db::open(p)
            .and_then(|c| c.query_row("SELECT count(*) FROM t", [], |r| r.get(0)))
            .map_err(sql(p))
    }

    /// The files under `dir` that hold the words.
    fn telling(dir: &Path) -> Vec<String> {
        let (mut out, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if std::fs::read(&p)
                    .is_ok_and(|b| b.windows(WORDS.len()).any(|w| w == WORDS.as_bytes()))
                {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    }

    pub(crate) fn a_home(root: &Path, name: &str) -> Here {
        let home = root.join(name);
        let env = env_of(&home);
        let api = Api::new(env.clone(), None, None);
        let cfg = api
            .cfg()
            .map(|c| (*c).clone())
            .unwrap_or_else(|e| panic!("{}", e.message));
        Here::new(cfg, env, home)
    }

    fn env_of(home: &Path) -> Env {
        let mut env = Env::only(&["PATH"]);
        for (k, v) in [("HOME", home), ("PYTTS_HOME", home)] {
            env.set(k, &v.to_string_lossy());
        }
        env
    }

    /// Runs the test `name` in a process of its own: the key is the whole process's, and the other tests here open
    /// databases too. False in that process, where the test goes on.
    pub(crate) fn alone(name: &str) -> Result<bool> {
        const ALONE: &str = "FUSION_TEST_LOCKED_ALONE";
        if std::env::var_os(ALONE).is_some() {
            return Ok(false);
        }
        let me = std::env::current_exe().map_err(|e| err(e.to_string()))?;
        let ran = std::process::Command::new(me)
            .args(["--exact", name])
            .env(ALONE, "1")
            .output()
            .map_err(|e| err(e.to_string()))?;
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
        Ok(true)
    }

    #[cfg(unix)]
    #[test]
    fn a_home_that_is_a_link_counts_its_readable_copies_once() -> Result<()> {
        let root = std::env::temp_dir().join(format!("fusion-linked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        std::fs::create_dir_all(&real).map_err(|e| os(&e, &real))?;
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).map_err(|e| os(&e, &link))?;
        fill(&real.join("pytts.db"))?;
        fill(&fusion_db::beside(&real.join("pytts.db"), READABLE))?;
        let left = readable(&a_home(&root, "link"));
        assert_eq!(left.len(), 1, "{left:?}");
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn an_archive_is_locked_and_opened_again() -> Result<()> {
        if alone("locked::tests::an_archive_is_locked_and_opened_again")? {
            return Ok(());
        }
        fusion_db::forget_key();
        let root = std::env::temp_dir().join(format!("fusion-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let h = a_home(&root, "home");
        let all: Vec<PathBuf> = [
            "pytts.db",
            "ask.db",
            "clips/clips.db",
            "lancedb/vectors.db",
            "pytts.prints/index.db",
            "before-updates/2026/ask.db",
        ]
        .iter()
        .map(|n| h.home.join(n))
        .collect();
        for p in &all {
            fill(p)?;
        }
        let derived = fusion_resources::DerivedStore::for_home(&h.home, &h.env);
        let memo = fusion_resources::memo::parse(&"ab".repeat(32))?;
        let page = derived.put(&memo, "page.txt", WORDS.as_bytes())?;
        // nothing before the passphrase, the recovery key typed back and a checked backup
        assert_eq!(missing(&h), ["passphrase", "recovery", "backup"]);
        assert!(ask(&h, true).is_err());
        let made = plain(&backup::set_passphrase(
            &h,
            "correct horse battery",
            "",
            "",
        )?);
        let recovery = made["recovery_key"].as_str().unwrap_or_default();
        assert_eq!(missing(&h), ["recovery", "backup"]);
        assert!(recovery_typed(&h, "AAAA-AAAA").is_err());
        recovery_typed(&h, recovery)?;
        assert_eq!(missing(&h), ["backup"]);
        assert!(ask(&h, true).is_err());
        // too little room, or one in use: nothing changes
        let quiet = |_: &str| {};
        assert!(change_over(&h, true, &|_| Some(1000), &quiet).is_err());
        assert_eq!(fusion_db::kind(&all[0]).map_err(sql(&all[0]))?, Kind::Plain);
        assert!(!h.home.join(MARKER).exists());
        // room for the largest one twice isn't enough: every readable one stays beside its locked one
        let sizes: Vec<u64> = to_change(&h, true)?
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .collect();
        let largest = sizes.iter().max().copied().unwrap_or(0);
        let short = |_: &Path| Some(2 * largest + SPARE);
        assert!(change_over(&h, true, &short, &quiet).is_err());
        assert!(!h.home.join(MARKER).exists());
        // locked
        change_over(&h, true, PLENTY, &quiet)?;
        write(&h, ASKED, &json!({"files": "new"}))?;
        for p in &all[..5] {
            assert_eq!(fusion_db::kind(p).map_err(sql(p))?, Kind::Locked);
            assert_eq!(rows(p)?, 1);
        }
        let st = status(&h)?;
        // (one more: where the backups keep what they did)
        assert_eq!(st["databases"]["locked"], 6);
        assert_eq!(st["databases"]["readable"], json!([]));
        assert_eq!(st["readable_copies"]["count"], 7);
        // files made from now on are locked, a step's too; what a row says of them is what's in them
        let work = root.join("work");
        std::fs::create_dir_all(&work).map_err(|e| os(&e, &work))?;
        let made = work.join("sound.txt");
        std::fs::write(&made, WORDS).map_err(|e| os(&e, &made))?;
        let sound = derived.adopt(&memo, "sound.txt", &made)?;
        assert_eq!((sound.size, &sound.digest), (page.size, &page.digest));
        assert!(!made.exists());
        assert_eq!(derived.adopt_again(&memo, "sound.txt", &made)?, sound);
        assert!(door::is_ours(&sound.path) && !door::is_ours(&page.path));
        let shown = derived.readable(&sound.file, &work)?;
        assert_eq!(std::fs::read(&shown).ok(), Some(WORDS.into()));
        assert_eq!(settle_files(&h)?, 0, "the ones from before wait");
        // the next program: the key by itself; and once the store lost it, by the passphrase or the recovery key
        let env = env_of(&h.home);
        fusion_db::forget_key();
        take_key(&env, None, None);
        assert_eq!(rows(&all[1])?, 1);
        std::fs::remove_file(backup::key_file(&h)).map_err(|e| os(&e, &h.home))?;
        take_key(&env, None, None);
        let said = rows(&all[1]).err().map(|e| e.message).unwrap_or_default();
        assert!(said.contains("recovery key"), "{said}");
        assert!(open_with(&h, "wrong one", "").is_err());
        open_with(&h, "", recovery)?;
        take_key(&env, None, None);
        assert_eq!(rows(&all[1])?, 1);
        // a new passphrase opens it too
        backup::set_passphrase(&h, "another passphrase", "correct horse battery", "")?;
        std::fs::remove_file(backup::key_file(&h)).map_err(|e| os(&e, &h.home))?;
        assert!(open_with(&h, "correct horse battery", "").is_err());
        open_with(&h, "another passphrase", "")?;
        // the readable ones go when they're told to, and nothing readable is left
        assert_eq!(forget_readable(&h)?, 7);
        assert_eq!(settle_files(&h)?, 1);
        assert_eq!(settle_files(&h)?, 0);
        assert_eq!(status(&h)?["files"]["state"], "locked");
        // a Fusion from before left the clipboard history's files readable: they're locked too, once
        let clip = h
            .home
            .join("clips")
            .join("ab")
            .join(format!("{}.txt", "ab".repeat(32)));
        std::fs::create_dir_all(clip.parent().unwrap_or(&root)).map_err(|e| os(&e, &clip))?;
        std::fs::write(&clip, WORDS).map_err(|e| os(&e, &clip))?;
        // (as if it had been there before the last look)
        let mut asked = read(&h, ASKED).unwrap_or_default();
        asked["swept"] = json!(clock::time() + 100.0);
        write(&h, ASKED, &asked)?;
        assert_eq!(settle_files(&h)?, 0, "it looked already");
        asked["all"] = Value::Null;
        write(&h, ASKED, &asked)?;
        assert_eq!(settle_files(&h)?, 1);
        // whatever comes later (out of a backup, with the time it had) is locked at the next start
        let late = h.home.join("datasets/a/v1/train.jsonl");
        std::fs::create_dir_all(late.parent().unwrap_or(&root)).map_err(|e| os(&e, &late))?;
        std::fs::write(&late, WORDS).map_err(|e| os(&e, &late))?;
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&late)
            .and_then(|f| f.set_modified(long_ago))
            .map_err(|e| os(&e, &late))?;
        // (but not what other people's programs work on)
        let base = h.home.join("tune/speech/base/m.bin");
        std::fs::create_dir_all(base.parent().unwrap_or(&root)).map_err(|e| os(&e, &base))?;
        std::fs::write(&base, WORDS).map_err(|e| os(&e, &base))?;
        // (what the person attached to a conversation is theirs; the shell's own things beside it aren't)
        for (f, ours) in [
            ("ask-chats/7/files/letter.txt", true),
            ("ask-chats/7/sandbox/bin/fusion", false),
            ("hooks/payloads/4.json", true),
            ("routines/weekly-note.json", true),
            ("dictionary.json", true),
            ("ask.json", false),
            ("mattermost/a.example/Garden/2026-05-04 Garden.json", true),
            (
                "mattermost/a.example/Garden/2026-05-04 hum (a1b2c3).M4A",
                false,
            ),
            ("mattermost.json", false),
            ("data/tides.csv", true),
            ("data/tides.db", true),
        ] {
            assert_eq!(follows(&h, &h.home.join(f)), ours, "{f}");
        }
        // (nor keys, where the computer has no store for them)
        let keys = h.home.join("tune/hub.json");
        std::fs::write(&keys, "{}").map_err(|e| os(&e, &keys))?;
        assert_eq!(settle_files(&h)?, 1);
        assert!(door::is_ours(&late) && !door::is_ours(&base) && !door::is_ours(&keys));
        assert!(door::is_ours(&clip));
        assert_eq!(status(&h)?["files"]["state"], "locked");
        assert_eq!(telling(&h.home), ["m.bin"]);
        // one from this archive on a computer with another key, and on one with none
        for (name, passphrase) in [("second", "a third passphrase"), ("third", "")] {
            let other = a_home(&root, name);
            std::fs::create_dir_all(&other.home).map_err(|e| os(&e, &other.home))?;
            if !passphrase.is_empty() {
                backup::set_passphrase(&other, passphrase, "", "")?;
            }
            let there = other.home.join("pytts.db");
            std::fs::copy(&all[0], &there).map_err(|e| os(&e, &there))?;
            let keys = backup::local_keys(&h).ok_or_else(|| err("no key"))?;
            settle(&other, &there, &keys)?;
            fusion_db::forget_key();
            let env = env_of(&other.home);
            take_key(&env, None, None);
            assert_eq!(rows(&there)?, 1, "{name}");
            assert!(other.home.join(MARKER).exists());
        }
        // and back
        take_key(&env, None, None);
        ask(&h, false)?;
        do_what_was_asked(&env, None, None, &quiet);
        assert!(!h.home.join(MARKER).exists());
        // (the files Fusion made open until each is readable again, in the next program too)
        fusion_db::forget_key();
        door::forget_key();
        take_key(&env, None, None);
        assert_eq!(door::read(&page.path).ok(), Some(WORDS.into()));
        assert_eq!(settle_files(&h)?, 4);
        for p in [&page.path, &sound.path, &clip, &late] {
            assert_eq!(std::fs::read(p).ok(), Some(WORDS.into()));
        }
        for p in &all[..5] {
            assert_eq!(fusion_db::kind(p).map_err(sql(p))?, Kind::Plain);
            assert_eq!(rows(p)?, 1);
        }
        // what locking them left can still be deleted, and nothing else is
        let _ = forget_readable(&h);
        let kept = fusion_db::beside(&all[0], READABLE);
        let update = h.home.join(crate::before_update::DIR).join("1/pytts.db");
        std::fs::create_dir_all(update.parent().unwrap_or(&root)).map_err(|e| os(&e, &update))?;
        for to in [&kept, &update] {
            std::fs::copy(&all[0], to).map_err(|e| os(&e, to))?;
        }
        assert_eq!(status(&h)?["readable_copies"]["count"], json!(1));
        assert_eq!(forget_readable(&h)?, 1);
        assert!(!kept.exists() && update.exists() && all[0].exists());
        fusion_db::forget_key();
        door::forget_key();
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
