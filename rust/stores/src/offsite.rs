//! offsite.py: the catalogue and its indexes kept in the store too, as snapshots another machine
//! (or this one, after its disk dies) starts from. A snapshot is files cut in 1 MiB chunks, each
//! kept once under its SHA-256 (zlib-compressed) in <place>/<machine>/chunks/ab/abcd..., and a
//! manifest naming them in <place>/<machine>/snapshots/<time>.json; <place> is snapshot_store, by
//! default .pytts in the default store. The catalogue is read with SQLite's backup API, the prints
//! with their writers held off, Sonic's index through the running engine's own backup; rclone does
//! the sending. The web app takes one when something changed (snapshot_minutes) and keeps the
//! newest snapshot_keep; chunks no kept snapshot names go.
//!
//! Locked (ADR-150): once this computer has a key (the backups' passphrase is set), a snapshot is locked with it before
//! it leaves. Those are kept apart, in <place>/<machine>/locked/<key id>/: keys.json (the key, locked by the passphrase
//! and the recovery key), chunks/ (named by HMAC-SHA256, compressed, sealed with AES-256-GCM) and snapshots/<time>.bin
//! (the manifest, sealed the same way). An older Fusion doesn't see them and never clears them away. The readable ones
//! from before stay until the person has them deleted ([`forget_readable`]).

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_catalogue::clock;
use fusion_config::settings::Settings;
use fusion_config::{Env, PyError, Result};
use fusion_reads::py::{get_or_none, int, s, str_or_empty};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};
use rusqlite::{Connection, params};
use sha2::Digest as _;

use crate::backup::{self, Keys};

pub type Log<'a> = &'a (dyn Fn(&str) + Sync);
/// A log kept by a task.
pub type SharedLog = Arc<dyn Fn(&str) + Send + Sync>;
/// Sonic's index into a folder: dest/kv, dest/fst (its backup) and dest/state.db (what it holds).
pub type SonicBackup<'a> = &'a (dyn Fn(&Path) -> Result<()> + Sync);

pub const CHUNK: usize = 1 << 20;
/// New chunks wait on this computer until they come to this much, then they're sent: a long snapshot takes little room, and
/// one cut short keeps what it sent.
const BATCH: u64 = if cfg!(test) { 2 << 20 } else { 256 << 20 };
/// Room a snapshot leaves on this computer's disk.
const SPARE: u64 = 1 << 30;
pub const LAYOUT: i64 = 1;
/// A locked snapshot's layout.
pub const LOCKED_LAYOUT: i64 = 2;
const LOCKED: &str = "locked";
/// What the key is used for here ([`Keys::of`]).
const PURPOSE: &str = "snapshot";
/// In pytts's home: the chunks known to be in each place, the last snapshot.
pub const STATE: &str = "offsite.db";
/// Chunks no snapshot names: looked for this often (and after a prune).
pub const GC_EVERY: f64 = 7.0 * 86400.0;
/// One that takes long rests this many times as long before the next, a day at most: with a large catalogue and a slow
/// place, one every hour would never stop copying and sending.
const REST: f64 = 20.0;
const DAY: f64 = 86400.0;
/// The prints' run files.
const PRINT_FILES: [&str; 3] = ["keys.u32", "posts.u64", "bloom.u64"];

fn offsite_error(m: impl Into<String>) -> PyError {
    PyError::new("OffsiteError", m.into())
}

fn os_err(e: std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(&e, &p.to_string_lossy())
}

fn sql(e: rusqlite::Error) -> PyError {
    fusion_catalogue::sql::error(e)
}

/// What the original takes from its settings module: the settings, the environment, its home and
/// its cache folder.
#[derive(Clone)]
pub struct Here {
    pub cfg: Settings,
    pub env: Env,
    pub home: PathBuf,
    pub cache: PathBuf,
}

impl Here {
    pub fn new(cfg: Settings, env: Env, home: PathBuf) -> Here {
        let cache = match env.non_empty("PYTTS_CACHE") {
            Some(c) => PathBuf::from(fusion_config::path::expanduser(c, &env)),
            None => home.join("cache"),
        };
        Here {
            cfg,
            env,
            home,
            cache,
        }
    }

    pub(crate) fn storage(&self) -> ST::Ctx<'_> {
        ST::Ctx {
            cfg: &self.cfg,
            env: &self.env,
            home: &self.home,
        }
    }

    fn text(&self, k: &str) -> String {
        pycompat::strip(&str_or_empty(self.cfg.get(k))).to_string()
    }

    fn rclone(&self, args: &[&str], timeout: f64, check: bool) -> Result<ST::Ran> {
        ST::run(&self.storage(), args, timeout, check, Some("snapshot"))
    }
}

// ------------------------------------------------------------------------------------- where

/// remote:folder snapshots go to: snapshot_store, else .pytts in the default store; '' for neither.
pub fn place(h: &Here) -> String {
    let own = h.text("snapshot_store");
    if !own.is_empty() {
        return own.trim_end_matches('/').to_string();
    }
    let base = h.text("archive_store");
    if base.is_empty() {
        return String::new();
    }
    if base.ends_with(':') {
        format!("{base}.pytts")
    } else {
        format!("{}/.pytts", base.trim_end_matches('/'))
    }
}

fn at(place: &str, rel: &str) -> String {
    if place.ends_with(':') {
        format!("{place}{rel}")
    } else {
        format!("{place}/{rel}")
    }
}

/// Where a set of snapshots is, and the key they are locked with (None: readable ones).
struct Set {
    base: String,
    keys: Option<Keys>,
}

impl Set {
    fn readable(place: &str) -> Set {
        Set {
            base: place.to_string(),
            keys: None,
        }
    }

    fn locked(place: &str, keys: Keys) -> Set {
        Set {
            base: at(place, &format!("{LOCKED}/{}", keys.key_id)),
            keys: Some(keys),
        }
    }

    /// Those this computer makes now, in a machine's folder.
    fn now(h: &Here, place: &str) -> Set {
        match backup::local_keys_of(h, PURPOSE) {
            Some(keys) => Set::locked(place, keys),
            None => Set::readable(place),
        }
    }

    fn name(&self, chunk: &[u8]) -> String {
        self.keys
            .as_ref()
            .map_or_else(|| sha256(chunk), |k| k.name(chunk))
    }

    fn pack(&self, name: &str, chunk: &[u8]) -> Result<Vec<u8>> {
        match &self.keys {
            Some(k) => k.seal(chunk, name),
            None => pack(chunk),
        }
    }

    fn unpack(&self, name: &str, packed: &[u8]) -> Option<Vec<u8>> {
        match &self.keys {
            Some(k) => k.open(packed, name).ok(),
            None => unpack(packed),
        }
    }

    fn ending(&self) -> &'static str {
        if self.keys.is_some() { ".bin" } else { ".json" }
    }
}

fn safe(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| {
            if pycompat::is_alnum(c) || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let out: String = kept.trim_matches('-').chars().take(40).collect();
    if out.is_empty() { "host".into() } else { out }
}

#[cfg(unix)]
fn hostname() -> String {
    nix::unistd::gethostname()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// `socket.gethostname()` (Windows: the DNS host name, as CPython asks for it).
#[cfg(not(unix))]
fn hostname() -> String {
    fusion_config::win::hostname().unwrap_or_default()
}

/// This computer in the place: its name and node id (another machine's snapshots are beside it).
pub fn machine(h: &Here) -> String {
    let host = safe(hostname().split('.').next().unwrap_or(""));
    match fusion_nodes::peer::Identity::load(&h.home) {
        Ok(me) => format!(
            "{host}-{}",
            me.id.chars().take(7).collect::<String>().to_lowercase()
        ),
        Err(_) => host,
    }
}

pub fn mine(h: &Here) -> String {
    let p = place(h);
    if p.is_empty() { p } else { at(&p, &machine(h)) }
}

pub fn catalogue(h: &Here) -> Option<PathBuf> {
    let db = str_or_empty(h.cfg.get("db"));
    if db.is_empty() {
        None
    } else {
        Some(PathBuf::from(fusion_config::path::expanduser(&db, &h.env)))
    }
}

/// `p.with_name(p.stem + suffix)`.
fn beside(db: &Path, suffix: &str) -> PathBuf {
    let stem = db
        .file_stem()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_default();
    db.with_file_name(format!("{stem}{suffix}"))
}

/// prints.path_for(db): <catalogue>.prints beside it.
pub fn prints_folder(db: &Path) -> PathBuf {
    beside(db, ".prints")
}

/// sonic.folder(cfg): <catalogue>.sonic beside it (the default catalogue's when none is set).
pub fn sonic_folder(h: &Here) -> PathBuf {
    let db = match str_or_empty(h.cfg.get("db")) {
        d if d.is_empty() => h.home.join("pytts.db"),
        d => PathBuf::from(fusion_config::path::expanduser(&d, &h.env)),
    };
    beside(&db, ".sonic")
}

fn state(h: &Here) -> Result<Connection> {
    std::fs::create_dir_all(&h.home).map_err(|e| os_err(e, &h.home))?;
    let con = fusion_db::open(h.home.join(STATE)).map_err(sql)?;
    con.busy_timeout(Duration::from_secs(30)).map_err(sql)?;
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS chunks (place TEXT NOT NULL, hash TEXT NOT NULL, PRIMARY KEY (place, hash)) \
         WITHOUT ROWID;CREATE TABLE IF NOT EXISTS meta (place TEXT NOT NULL, key TEXT NOT NULL, value TEXT, \
         PRIMARY KEY (place, key));",
    )
    .map_err(sql)?;
    Ok(con)
}

fn get(con: &Connection, place: &str, key: &str) -> Result<Option<Py>> {
    let row: Option<Option<String>> = con
        .query_row(
            "SELECT value FROM meta WHERE place = ? AND key = ?",
            params![place, key],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| {
            if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                Ok(None)
            } else {
                Err(e)
            }
        })
        .map_err(sql)?;
    match row.flatten() {
        Some(text) => pycompat::json_loads(&text)
            .map(Some)
            .map_err(|e| PyError::parse(&e, "ValueError")),
        None => Ok(None),
    }
}

fn put(con: &Connection, place: &str, key: &str, value: &Py) -> Result<()> {
    let text = pycompat::json_dumps(value, true).map_err(|e| PyError::parse(&e, "TypeError"))?;
    con.execute(
        "INSERT INTO meta(place, key, value) VALUES (?, ?, ?) ON CONFLICT(place, key) DO UPDATE SET value = \
         excluded.value",
        params![place, key, text],
    )
    .map_err(sql)?;
    Ok(())
}

// ------------------------------------------------------------------------------------- what's in one

/// (name in the snapshot, where it is here) for what exists: catalog.db, prints/, sonic/, rag/.
pub fn parts(h: &Here) -> Vec<(String, PathBuf)> {
    let Some(db) = catalogue(h).filter(|d| d.is_file()) else {
        return Vec::new();
    };
    let mut out = vec![("catalog.db".to_string(), db.clone())];
    for (name, path) in [
        ("prints", prints_folder(&db)),
        ("sonic", sonic_folder(h)),
        ("rag", h.home.join("lancedb")),
    ] {
        if path.is_dir() {
            out.push((name.to_string(), path));
        }
    }
    out
}

/// The passphrase and the recovery key, asked for when they're needed.
pub type Secret<'a> = &'a dyn Fn() -> Result<(String, String)>;

/// Every file under a folder (`rglob("*")`, files only), in Path order.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let is_link_dir = e.file_type().is_ok_and(|t| t.is_symlink());
            if p.is_dir() && !is_link_dir {
                todo.push(p);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[cfg(unix)]
fn mtime_ns(m: &std::fs::Metadata) -> i128 {
    use std::os::unix::fs::MetadataExt;
    i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec())
}

#[cfg(not(unix))]
fn mtime_ns(m: &std::fs::Metadata) -> i128 {
    fusion_config::win::mtime_ns(m)
}

/// What the parts look like now (sizes and times): unchanged since the last snapshot, nothing to take.
pub fn signature(h: &Here) -> String {
    let mut sha = sha1::Sha1::new();
    for (name, path) in parts(h) {
        let files: Vec<PathBuf> = if path.is_file() {
            let wal = path.with_file_name(format!(
                "{}-wal",
                path.file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            ));
            vec![path.clone(), wal]
        } else {
            files_under(&path)
                .into_iter()
                .filter(|p| {
                    let n = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    !(n.ends_with(".lock") || n.ends_with(".log") || n.ends_with("-shm"))
                })
                .collect()
        };
        for f in files {
            let Ok(st) = std::fs::metadata(&f) else {
                continue;
            };
            if st.len() == 0 && f.to_string_lossy().ends_with("-wal") {
                continue; // (opening a database, even to read it, leaves an empty journal: no change)
            }
            sha.update(
                format!("{}|{}|{}\n", f.to_string_lossy(), st.len(), mtime_ns(&st)).as_bytes(),
            );
        }
        sha.update(name.as_bytes());
    }
    // (a key set since the last snapshot is a change: the next one is locked)
    if let Some(keys) = backup::local_keys(h) {
        sha.update(keys.key_id.as_bytes());
    }
    fusion_nodes::peer::hex(&sha.finalize())
}

/// A consistent copy of a database in use (its pages where they are, so unchanged chunks stay so).
pub(crate) fn sqlite_copy(src: &Path, dest: &Path) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| os_err(e, d))?;
    }
    fusion_db::copy(src, dest).map_err(sql)
}

/// A file as it is now, for the snapshot: a hard link (no space, and it stays though the original
/// goes), or a copy across volumes.
fn pin(src: &Path, dest: &Path) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| os_err(e, d))?;
    }
    if std::fs::hard_link(src, dest).is_err() {
        std::fs::copy(src, dest).map_err(|e| os_err(e, src))?;
    }
    Ok(())
}

/// prints._Lock(folder, name): the lock file every pytts process on the index shares.
fn print_lock(folder: &Path, name: &str) -> Result<File> {
    let p = folder.join(format!("{name}.lock"));
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
        .map_err(|e| os_err(e, &p))?;
    f.lock().map_err(|e| os_err(e, &p))?;
    Ok(f)
}

/// SQLite's files beside a database in use (offsite.SIDECARS): never part of a snapshot.
fn is_sidecar(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| ["-shm", "-wal", "-journal"].iter().any(|s| n.ends_with(s)))
}

/// The files of a snapshot in work/, consistent. [(name, path)]
pub fn freeze(
    h: &Here,
    work: &Path,
    sonic: Option<SonicBackup>,
    log: Log,
) -> Result<Vec<(String, PathBuf)>> {
    for (name, path) in parts(h) {
        match name.as_str() {
            "catalog.db" => sqlite_copy(&path, &work.join(&name))?,
            "prints" => {
                if !path.join("index.db").is_file() {
                    continue;
                }
                let _write = print_lock(&path, "write")?;
                let _merge = print_lock(&path, "merge")?;
                sqlite_copy(&path.join("index.db"), &work.join("prints/index.db"))?;
                if path.join("log.bin").is_file() {
                    std::fs::copy(path.join("log.bin"), work.join("prints/log.bin"))
                        .map_err(|e| os_err(e, &path.join("log.bin")))?;
                }
                let con = fusion_db::open(work.join("prints/index.db")).map_err(sql)?;
                let listed: Vec<String> = {
                    let mut q = con.prepare("SELECT name FROM runs").map_err(sql)?;
                    let rows = q.query_map([], |r| r.get::<_, String>(0)).map_err(sql)?;
                    rows.collect::<std::result::Result<_, _>>().map_err(sql)?
                };
                drop(con);
                for run in listed {
                    for f in PRINT_FILES {
                        let from = path.join("runs").join(&run).join(f);
                        if from.is_file() {
                            pin(&from, &work.join("prints/runs").join(&run).join(f))?;
                        }
                    }
                }
            }
            "sonic" => {
                let Some(backup) = sonic else { continue };
                let dest = work.join("sonic");
                if let Err(e) = backup(&dest) {
                    // Sonic's index can be rebuilt from the catalogue: the snapshot goes on
                    let _ = std::fs::remove_dir_all(&dest);
                    log(&format!(
                        "snapshot: Sonic's index left out ({}); it's rebuilt after a restore",
                        fusion_nodes::peer::described(&e)
                    ));
                }
            }
            "rag" => {
                for f in files_under(&path) {
                    let rel = f.strip_prefix(&path).unwrap_or(&f).to_path_buf();
                    let to = work.join("rag").join(rel);
                    if crate::repository::is_database(&f) {
                        // (search by meaning writes to it: a link to it wouldn't stay as it is now)
                        if let Some(d) = to.parent() {
                            std::fs::create_dir_all(d).map_err(|e| os_err(e, d))?;
                        }
                        sqlite_copy(&f, &to)?;
                    } else if !is_sidecar(&f) {
                        pin(&f, &to)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(files_under(work)
        .into_iter()
        .filter(|f| !is_sidecar(f))
        .map(|f| {
            (
                f.strip_prefix(work)
                    .unwrap_or(&f)
                    .to_string_lossy()
                    .to_string(),
                f,
            )
        })
        .collect())
}

// ------------------------------------------------------------------------------------- taking one

fn chunk_rel(hash: &str) -> String {
    format!("{}/{hash}", &hash[..2.min(hash.len())])
}

fn known(con: &Connection, place: &str, hashes: &[String]) -> Result<HashSet<String>> {
    let mut have = HashSet::new();
    let uniq: Vec<&String> = hashes.iter().collect::<BTreeSet<_>>().into_iter().collect();
    for part in uniq.chunks(900) {
        let marks = vec!["?"; part.len()].join(",");
        let mut q = con
            .prepare(&format!(
                "SELECT hash FROM chunks WHERE place = ? AND hash IN ({marks})"
            ))
            .map_err(sql)?;
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&place];
        args.extend(part.iter().map(|x| *x as &dyn rusqlite::ToSql));
        let rows = q
            .query_map(args.as_slice(), |r| r.get::<_, String>(0))
            .map_err(sql)?;
        for r in rows {
            have.insert(r.map_err(sql)?);
        }
    }
    Ok(have)
}

/// One snapshot or restore at a time on this machine.
struct Busy {
    _f: File,
}

impl Busy {
    fn hold(h: &Here) -> Result<Busy> {
        std::fs::create_dir_all(&h.home).map_err(|e| os_err(e, &h.home))?;
        let p = h.home.join("offsite.lock");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            // (Windows: LockFileEx wants a handle that may read or write, not one that may only append)
            .read(cfg!(windows))
            .open(&p)
            .map_err(|e| os_err(e, &p))?;
        match f.try_lock() {
            Ok(()) => Ok(Busy { _f: f }),
            Err(std::fs::TryLockError::WouldBlock) => Err(offsite_error(
                "a snapshot (or a restore) is under way already",
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(os_err(e, &p)),
        }
    }
}

/// `zlib.compress(b, 6)`: one deflate of the whole chunk, as CPython's zlib makes it.
fn pack(b: &[u8]) -> Result<Vec<u8>> {
    let mut z = flate2::Compress::new(flate2::Compression::new(6), true);
    let mut out = Vec::with_capacity(b.len() + b.len() / 1000 + 64);
    loop {
        let before = z.total_in() as usize;
        let status = z
            .compress_vec(&b[before..], &mut out, flate2::FlushCompress::Finish)
            .map_err(|e| PyError::new("zlib.error", e.to_string()))?;
        match status {
            flate2::Status::StreamEnd => return Ok(out),
            _ => out.reserve(out.capacity().max(64 * 1024)),
        }
    }
}

fn unpack(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(b)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

fn sha256(b: &[u8]) -> String {
    fusion_nodes::peer::hex(&sha2::Sha256::digest(b))
}

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

/// How a snapshot taken by itself gives way: it stands still while Fusion is paused, and ends when a person asks for one
/// meanwhile. On a busy computer it goes on slowly (ADR-185). One a person asked for goes ahead, paused or not.
struct ByItself<'a> {
    work: fusion_reads::rest::Work,
    wanted: &'a AtomicBool,
}

impl ByItself<'_> {
    fn hold(&self) -> Result<()> {
        let asked = || self.wanted.load(Ordering::SeqCst);
        let waits = self.work.held();
        if self.work.hold_unless(&asked) || !waits {
            return Ok(());
        }
        Err(PyError::new(
            "Cancelled",
            "a snapshot was asked for: this one makes way",
        ))
    }
}

/// Stand still here if it's paused.
fn hold(own: Option<&ByItself<'_>>) -> Result<()> {
    own.map_or(Ok(()), ByItself::hold)
}

/// rclone's part of a snapshot. Stopped by a pause, it goes again after it (rclone skips what's there already).
fn send(h: &Here, args: &[&str], timeout: f64, own: Option<&ByItself<'_>>) -> Result<()> {
    loop {
        hold(own)?;
        match h.rclone(args, timeout, true) {
            Err(_) if own.is_some() && fusion_reads::rest::state().is_some() => {}
            went => return went.map(|_| ()),
        }
    }
}

/// New chunks packed and not sent yet.
#[derive(Default)]
struct Batch {
    names: Vec<String>,
    bytes: u64,
}

/// Sends the chunks waiting, notes that they're there, and frees their room.
fn ship(
    h: &Here,
    con: &Connection,
    set: &Set,
    stage: &Path,
    batch: &mut Batch,
    log: Log,
    own: Option<&ByItself<'_>>,
) -> Result<()> {
    if batch.names.is_empty() {
        return Ok(());
    }
    let n = batch.names.len();
    log(&format!(
        "snapshot: sending {n} new chunk{} ({:.1} MB) to {}",
        if n != 1 { "s" } else { "" },
        batch.bytes as f64 / 1e6,
        mine(h)
    ));
    send(
        h,
        &[
            "copy",
            &stage.to_string_lossy(),
            &at(&set.base, "chunks"),
            "--no-traverse",
            "--transfers",
            "8",
            "--checkers",
            "16",
        ],
        86400.0,
        own,
    )?;
    batch.names.sort();
    let tx = con.unchecked_transaction().map_err(sql)?;
    for hash in &batch.names {
        tx.execute(
            "INSERT OR IGNORE INTO chunks(place, hash) VALUES (?, ?)",
            params![set.base, hash],
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    *batch = Batch::default();
    std::fs::remove_dir_all(stage)
        .and_then(|()| std::fs::create_dir_all(stage))
        .map_err(|e| os_err(e, stage))
}

/// Whether the databases' copies and a batch fit on this computer's disk with room to spare.
fn room(h: &Here, root: &Path) -> Result<()> {
    let mut need = BATCH + SPARE;
    for (_, p) in parts(h) {
        let files = if p.is_file() {
            vec![p]
        } else {
            files_under(&p)
                .into_iter()
                .filter(|f| crate::repository::is_database(f))
                .collect()
        };
        need += files
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok())
            .map(|m| m.len())
            .sum::<u64>();
    }
    match ST::disk_free(root) {
        Some(free) if free < need => Err(offsite_error(format!(
            "this computer's disk has {:.1} GB free and a snapshot needs {:.1} GB for a while: free some space, and \
             Fusion tries again by itself",
            free as f64 / 1e9,
            need as f64 / 1e9
        ))),
        _ => Ok(()),
    }
}

/// A snapshot now (unless nothing changed since the last one, and not force): what it was.
pub fn take(
    h: &Here,
    log: Log,
    sonic: Option<SonicBackup>,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    force: bool,
) -> Result<Dict> {
    take_as(h, log, sonic, progress, force, None)
}

fn take_as(
    h: &Here,
    log: Log,
    sonic: Option<SonicBackup>,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    force: bool,
    own: Option<&ByItself<'_>>,
) -> Result<Dict> {
    let place = mine(h);
    if place.is_empty() {
        return Err(offsite_error(
            "no place for snapshots: set the default store (archive_store) or snapshot_store",
        ));
    }
    if parts(h).is_empty() {
        return Err(offsite_error(
            "there's no catalogue here to take a snapshot of",
        ));
    }
    let _busy = Busy::hold(h)?;
    let con = state(h)?;
    let sig = signature(h);
    if !force && get(&con, &place, "signature")? == Some(s(&sig)) {
        return Ok(d(vec![
            ("taken", Py::Bool(false)),
            ("why", s("nothing changed since the last snapshot")),
            ("place", s(&place)),
        ]));
    }
    let root = h.cache.join("offsite");
    let (work, stage) = (root.join("work"), root.join("stage"));
    for dir in [&work, &stage] {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).map_err(|e| os_err(e, dir))?;
    }
    let t0 = clock::time();
    let set = Set::now(h, &place);
    let went = take_files(
        h, &con, &place, &set, &sig, &root, &work, &stage, t0, log, sonic, progress, own,
    );
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&stage);
    match went {
        Ok(out) => Ok(out),
        Err(e) if e.kind == "Cancelled" => Err(e),
        Err(e) => {
            let text: String = fusion_nodes::peer::described(&e)
                .chars()
                .take(500)
                .collect();
            put(
                &con,
                &place,
                "error",
                &Py::Dict(d(vec![
                    ("at", Py::Float(clock::time())),
                    ("error", s(text)),
                ])),
            )?;
            Err(e)
        }
    }
}

/// What a snapshot cut short (Fusion quit, the computer restarted) left on this computer's disk goes: copies of the
/// databases, and chunks not sent.
fn clear_leftovers(h: &Here) {
    let root = h.cache.join("offsite");
    if (root.join("work").exists() || root.join("stage").exists())
        && let Ok(_busy) = Busy::hold(h)
    {
        let _ = std::fs::remove_dir_all(root.join("work"));
        let _ = std::fs::remove_dir_all(root.join("stage"));
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the snapshot's state, as the original keeps it in one body"
)]
fn take_files(
    h: &Here,
    con: &Connection,
    place: &str,
    set: &Set,
    sig: &str,
    root: &Path,
    work: &Path,
    stage: &Path,
    t0: f64,
    log: Log,
    sonic: Option<SonicBackup>,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    own: Option<&ByItself<'_>>,
) -> Result<Dict> {
    if set.keys.is_some() {
        put_keys(h, set)?;
    }
    room(h, root)?;
    let files = freeze(h, work, sonic, log)?;
    let made = clock::time();
    let size_of = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.len())
            .map_err(|e| os_err(e, p))
    };
    let mut sizes = 0;
    for (_, f) in &files {
        sizes += size_of(f)?;
    }
    let (mut total, mut new, mut sent) = (0u64, 0u64, 0u64);
    let mut staged: HashSet<String> = HashSet::new();
    let mut batch = Batch::default();
    let mut listed: Vec<Py> = Vec::new();
    for (name, path) in &files {
        let mut hashes: Vec<String> = Vec::new();
        let mut fh = File::open(path).map_err(|e| os_err(e, path))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            hold(own)?;
            let n = read_full(&mut fh, &mut buf).map_err(|e| os_err(e, path))?;
            if n == 0 {
                break;
            }
            hashes.push(set.name(&buf[..n]));
        }
        let mut have: HashSet<String> = known(con, &set.base, &hashes)?;
        have.extend(staged.iter().cloned());
        if hashes.iter().any(|x| !have.contains(x)) {
            // a second pass, for the new ones only
            let mut fh = File::open(path).map_err(|e| os_err(e, path))?;
            for (i, hash) in hashes.iter().enumerate() {
                if have.contains(hash) {
                    continue;
                }
                hold(own)?;
                fh.seek(SeekFrom::Start((i * CHUNK) as u64))
                    .map_err(|e| os_err(e, path))?;
                let n = read_full(&mut fh, &mut buf).map_err(|e| os_err(e, path))?;
                let packed = set.pack(hash, &buf[..n])?;
                let dest = stage.join(chunk_rel(hash));
                if let Some(dd) = dest.parent() {
                    std::fs::create_dir_all(dd).map_err(|e| os_err(e, dd))?;
                }
                std::fs::write(&dest, &packed).map_err(|e| os_err(e, &dest))?;
                staged.insert(hash.clone());
                have.insert(hash.clone());
                new += n as u64;
                sent += packed.len() as u64;
                batch.names.push(hash.clone());
                batch.bytes += packed.len() as u64;
                if batch.bytes >= BATCH {
                    ship(h, con, set, stage, &mut batch, log, own)?;
                }
            }
        }
        let size = size_of(path)?;
        total += size;
        if let Some(p) = progress {
            p(total, sizes);
        }
        listed.push(Py::Dict(d(vec![
            ("name", s(name)),
            ("size", int(size as i64)),
            ("chunks", Py::List(hashes.iter().map(s).collect())),
        ])));
    }
    ship(h, con, set, stage, &mut batch, log, own)?;
    let name = format!(
        "{}{}",
        pycompat::datetime::utc_strftime("%Y%m%dT%H%M%SZ", made),
        set.ending()
    );
    let seconds = pycompat::round_float(clock::time() - t0, 1);
    let manifest = d(vec![
        (
            "layout",
            int(if set.keys.is_some() {
                LOCKED_LAYOUT
            } else {
                LAYOUT
            }),
        ),
        ("pytts", s(fusion_config::VERSION)),
        ("host", s(hostname())),
        ("machine", s(machine(h))),
        ("made", Py::Float(made)),
        ("chunk", int(CHUNK as i64)),
        ("files", Py::List(listed)),
        ("bytes", int(total as i64)),
        ("new", int(new as i64)),
        ("sent", int(sent as i64)),
        ("seconds", Py::Float(seconds)),
    ]);
    let mf = root.join(&name);
    let text = pycompat::json_dumps(&Py::Dict(manifest), true)
        .map_err(|e| PyError::parse(&e, "TypeError"))?;
    let said = match &set.keys {
        Some(k) => k.seal(text.as_bytes(), &format!("manifest {name}"))?,
        None => text.into_bytes(),
    };
    std::fs::write(&mf, said).map_err(|e| os_err(e, &mf))?;
    send(
        h,
        &[
            "copyto",
            &mf.to_string_lossy(),
            &at(&set.base, &format!("snapshots/{name}")),
        ],
        3600.0,
        own,
    )?;
    let _ = std::fs::remove_file(&mf);
    let mut last = d(vec![
        ("name", s(&name)),
        ("at", Py::Float(made)),
        ("bytes", int(total as i64)),
        ("sent", int(sent as i64)),
        ("files", int(files.len() as i64)),
        ("seconds", Py::Float(seconds)),
        (
            "sonic",
            Py::Bool(files.iter().any(|(n, _)| n.starts_with("sonic/"))),
        ),
    ]);
    if set.keys.is_some() {
        last.insert(s("locked"), Py::Bool(true));
    }
    put(con, place, "signature", &s(sig))?;
    put(con, place, "last", &Py::Dict(last.clone()))?;
    put(con, place, "error", &Py::None)?;
    let pruned = match prune(h, con, set, log) {
        Ok(n) => n,
        Err(e) => {
            // the snapshot is there: old ones go next time
            log(&format!(
                "snapshot: couldn't remove old snapshots ({})",
                fusion_nodes::peer::described(&e)
            ));
            0
        }
    };
    let mut out = d(vec![("taken", Py::Bool(true)), ("place", s(place))]);
    for (k, v) in last.iter() {
        out.insert(k.clone(), v.clone());
    }
    out.insert(s("pruned"), int(pruned as i64));
    Ok(out)
}

/// The key beside what it locks, for another computer: written when it's missing there or the passphrase changed.
fn put_keys(h: &Here, set: &Set) -> Result<()> {
    let Some(have) = backup::local(h) else {
        return Err(offsite_error("the key that locks snapshots is gone"));
    };
    let doc = fusion_reads::py::get_or_none(&have, "doc");
    let text = pycompat::json_dumps(doc, true).map_err(|e| PyError::parse(&e, "TypeError"))?;
    let t = backup::Target::new(h, &set.base);
    let there = || {
        t.read("keys.json")
            .map(|b| b.as_deref() == Some(text.as_bytes()))
    };
    if there()? {
        return Ok(());
    }
    t.write("keys.json", text.as_bytes())?;
    if !there()? {
        return Err(offsite_error(format!(
            "the key didn't arrive whole in {}, so no snapshot was sent",
            set.base
        )));
    }
    Ok(())
}

/// Why no snapshot is sent by itself: it would arrive readable at a place that has none yet. (Where readable ones go
/// already, they go on until there is a key: no snapshot at all is worse.)
pub fn held_back(h: &Here) -> Result<Option<String>> {
    let place = mine(h);
    if place.is_empty() || backup::local(h).is_some() {
        return Ok(None);
    }
    if get(&state(h)?, &place, "last")?.is_some() || store_is_locked(h, &place)? {
        return Ok(None);
    }
    Ok(Some(
        "a snapshot holds everything Fusion knows, and nothing would lock it on its way there. Set up backups first \
         (Settings › Backups): that makes the key"
            .to_string(),
    ))
}

/// Whether a remote locks what is put in it (a secure store, or a crypt remote of the person's own).
pub fn store_is_locked(h: &Here, place: &str) -> Result<bool> {
    let name = place.split(':').next().unwrap_or("");
    Ok(ST::remotes(&h.storage())?.iter().any(|r| {
        fusion_reads::py::get_or_none(r, "name").to_str() == name
            && fusion_reads::py::get_or_none(r, "type").to_str() == "crypt"
    }))
}

/// `fh.read(CHUNK)`: as much as there is, up to the buffer.
fn read_full(fh: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match fh.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

// ------------------------------------------------------------------------------------- the snapshots there

fn ls(h: &Here, target: &str, flags: &[&str]) -> Result<Vec<Dict>> {
    let mut args = vec!["lsjson", target];
    args.extend_from_slice(flags);
    match ST::run_json(&h.storage(), &args, 3600.0, None) {
        Ok(Py::List(items)) => Ok(items
            .into_iter()
            .filter_map(|x| match x {
                Py::Dict(d) => Some(d),
                _ => None,
            })
            .collect()),
        Ok(_) => Ok(Vec::new()),
        Err(e) if e.kind == "RcloneError" && e.message.to_lowercase().contains("not found") => {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

fn name_or_path(r: &Dict) -> Py {
    match r.get_str("Name") {
        Some(v) if v.truthy() => v.clone(),
        _ => r.get_str("Path").cloned().unwrap_or(Py::None),
    }
}

/// Newest first: `sorted(..., key=name, reverse=True)` (ties kept in order).
fn newest_first(rows: &mut [Dict]) {
    rows.sort_by(|a, b| {
        b.get_str("name")
            .map(Py::to_str)
            .cmp(&a.get_str("name").map(Py::to_str))
    });
}

/// The snapshots of one machine's folder (default: this one's), newest first; the locked ones say so, and where they are.
pub fn listing(h: &Here, place: Option<&str>) -> Result<Vec<Dict>> {
    let place = match place {
        Some(p) if !p.is_empty() => p.to_string(),
        _ => mine(h),
    };
    if place.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = in_set(h, &place, ".json")?;
    for r in ls(h, &at(&place, LOCKED), &["--dirs-only"])? {
        let folder = format!("{LOCKED}/{}", name_or_path(&r).to_str());
        for mut one in in_set(h, &at(&place, &folder), ".bin")? {
            one.insert(s("locked"), Py::Bool(true));
            one.insert(s("folder"), s(&folder));
            out.push(one);
        }
    }
    newest_first(&mut out);
    Ok(out)
}

/// The snapshots of one kind right under `base`, newest first.
fn in_set(h: &Here, base: &str, ending: &str) -> Result<Vec<Dict>> {
    let mut out: Vec<Dict> = ls(h, &at(base, "snapshots"), &["--files-only"])?
        .iter()
        .filter(|r| {
            let n = name_or_path(r);
            n.truthy() && n.to_str().ends_with(ending)
        })
        .map(|r| {
            d(vec![
                ("name", name_or_path(r)),
                ("size", r.get_str("Size").cloned().unwrap_or(Py::None)),
            ])
        })
        .collect();
    newest_first(&mut out);
    Ok(out)
}

/// Every machine's snapshots in the place, newest first: {machine, name, size}.
pub fn everywhere(h: &Here) -> Result<Vec<Dict>> {
    let place = place(h);
    if place.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for r in ls(h, &place, &["--dirs-only"])? {
        let m = name_or_path(&r);
        if !m.truthy() {
            continue;
        }
        for one in listing(h, Some(&at(&place, &m.to_str())))? {
            let mut row = d(vec![("machine", m.clone())]);
            for (k, v) in one.iter() {
                row.insert(k.clone(), v.clone());
            }
            out.push(row);
        }
    }
    newest_first(&mut out);
    Ok(out)
}

pub fn manifest(h: &Here, name: &str, place: Option<&str>) -> Result<Dict> {
    let place = match place {
        Some(p) if !p.is_empty() => p.to_string(),
        _ => mine(h),
    };
    manifest_of(h, &Set::readable(&place), name)
}

fn manifest_of(h: &Here, set: &Set, name: &str) -> Result<Dict> {
    let raw = match &set.keys {
        None => {
            ST::run(
                &h.storage(),
                &["cat", &at(&set.base, &format!("snapshots/{name}"))],
                600.0,
                true,
                None,
            )?
            .stdout
        }
        Some(k) => {
            let sealed = backup::Target::new(h, &set.base)
                .read(&format!("snapshots/{name}"))?
                .ok_or_else(|| offsite_error(format!("no snapshot {name} in {}", set.base)))?;
            String::from_utf8(k.open(&sealed, &format!("manifest {name}"))?)
                .map_err(|_| offsite_error(format!("snapshot {name} can't be read")))?
        }
    };
    let m = match pycompat::json_loads(&raw) {
        Ok(Py::Dict(m)) => m,
        Ok(_) => {
            return Err(PyError::new(
                "AttributeError",
                "object has no attribute 'get'",
            ));
        }
        Err(_) => return Err(offsite_error(format!("snapshot {name} can't be read"))),
    };
    let layout = m.get_str("layout").cloned().unwrap_or(Py::None);
    if layout != int(LOCKED_LAYOUT)
        && layout != int(LAYOUT)
        && layout != Py::Float(LAYOUT as f64)
        && layout != Py::Bool(true)
    {
        return Err(offsite_error(format!(
            "snapshot {name} was made by a newer Fusion (layout {})",
            layout.to_str()
        )));
    }
    Ok(m)
}

fn chunks_of(m: &Dict) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(Py::List(files)) = m.get_str("files") {
        for f in files {
            if let Py::Dict(f) = f
                && let Some(Py::List(hs)) = f.get_str("chunks")
            {
                out.extend(hs.iter().map(Py::to_str));
            }
        }
    }
    out
}

/// Keep the newest snapshot_keep snapshots; chunks none of them names go (after a prune, and weekly).
fn prune(h: &Here, con: &Connection, set: &Set, log: Log) -> Result<usize> {
    let place = set.base.as_str();
    let keep = match fusion_reads::py::py_int(h.cfg.get("snapshot_keep")) {
        Ok(0) | Err(_) => 14,
        Ok(n) => n,
    }
    .max(1) as usize;
    let snaps = in_set(h, place, set.ending())?;
    let gone: Vec<&Dict> = snaps.iter().skip(keep).collect();
    for one in &gone {
        let name = one.get_str("name").map(Py::to_str).unwrap_or_default();
        h.rclone(
            &["deletefile", &at(place, &format!("snapshots/{name}"))],
            600.0,
            false,
        )?;
    }
    let gc_at =
        get(con, place, "gc_at")?.map_or(0.0, |v| fusion_reads::py::number(&v).unwrap_or(0.0));
    if !(!gone.is_empty() || clock::time() - gc_at > GC_EVERY) {
        return Ok(gone.len());
    }
    let mut named: HashSet<String> = HashSet::new();
    for one in snaps.iter().take(keep) {
        let name = one.get_str("name").map(Py::to_str).unwrap_or_default();
        named.extend(chunks_of(&manifest_of(h, set, &name)?));
    }
    // {name: path} of what's there, in listing order (a later entry of the same name wins)
    let mut there: Vec<(String, Py)> = Vec::new();
    for r in ls(h, &at(place, "chunks"), &["-R", "--files-only"])? {
        let p = r.get_str("Path").cloned().unwrap_or(Py::None);
        let base = Path::new(&p.to_str())
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match there.iter_mut().find(|(k, _)| *k == base) {
            Some(slot) => slot.1 = p,
            None => there.push((base, p)),
        }
    }
    let extra: Vec<String> = there
        .iter()
        .filter(|(k, _)| !named.contains(k))
        .map(|(_, p)| p.to_str())
        .collect();
    if !extra.is_empty() && !named.is_empty() {
        let lst = h.cache.join("offsite/unused.txt");
        if let Some(dd) = lst.parent() {
            std::fs::create_dir_all(dd).map_err(|e| os_err(e, dd))?;
        }
        std::fs::write(&lst, format!("{}\n", extra.join("\n"))).map_err(|e| os_err(e, &lst))?;
        h.rclone(
            &[
                "delete",
                &at(place, "chunks"),
                "--files-from",
                &lst.to_string_lossy(),
            ],
            86400.0,
            true,
        )?;
        let _ = std::fs::remove_file(&lst);
        let n = extra.len();
        log(&format!(
            "snapshot: {n} chunk{} no kept snapshot uses removed",
            if n != 1 { "s" } else { "" }
        ));
    }
    // what's known to be there is what's there now (a chunk deleted by hand is sent again when needed)
    let tx = con.unchecked_transaction().map_err(sql)?;
    tx.execute("DELETE FROM chunks WHERE place = ?", params![place])
        .map_err(sql)?;
    for (hash, _) in there.iter().filter(|(k, _)| named.contains(k)) {
        tx.execute(
            "INSERT OR IGNORE INTO chunks(place, hash) VALUES (?, ?)",
            params![place, hash],
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    put(con, place, "gc_at", &Py::Float(clock::time()))?;
    Ok(gone.len())
}

pub fn status(h: &Here) -> Result<Dict> {
    let place = mine(h);
    let mut out = d(vec![
        ("place", s(self::place(h))),
        ("folder", s(&place)),
        ("machine", s(machine(h))),
        ("every_minutes", h.cfg.get("snapshot_minutes").clone()),
        ("keep", h.cfg.get("snapshot_keep").clone()),
        ("last", Py::None),
        ("error", Py::None),
        ("changed", Py::None),
    ]);
    if place.is_empty() {
        return Ok(out);
    }
    let con = state(h)?;
    out.insert(s("last"), get(&con, &place, "last")?.unwrap_or(Py::None));
    out.insert(s("error"), get(&con, &place, "error")?.unwrap_or(Py::None));
    out.insert(
        s("changed"),
        Py::Bool(get(&con, &place, "signature")? != Some(s(signature(h)))),
    );
    let n: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM chunks WHERE place = ?",
            params![Set::now(h, &place).base],
            |r| r.get(0),
        )
        .map_err(sql)?;
    out.insert(s("chunks"), int(n));
    Ok(out)
}

/// When the catalogue last went to a remote in a backup, or a backup taking it there began (0: never).
fn backed_up(h: &Here) -> f64 {
    let Ok(con) = backup::state(h) else {
        return 0.0;
    };
    let number = |v: &Py| fusion_reads::py::number(v).unwrap_or(0.0);
    backup::destinations(h)
        .iter()
        .filter(|x| {
            backup::is_remote(&backup::text_of(x, "target"))
                && get_or_none(x, "enabled").truthy()
                && matches!(get_or_none(x, "contents"), Py::List(v) if v.contains(&s("catalogue")))
        })
        .flat_map(|x| {
            let id = backup::text_of(x, "id");
            let of = |k: &str| backup::meta_get(&con, &id, k);
            [
                number(get_or_none(&of("last"), "at")),
                number(get_or_none(&of("partial"), "at")),
                number(&of("going")),
            ]
        })
        .fold(0.0, f64::max)
}

/// Time for a snapshot (snapshot_minutes since the last one, longer when they take long) and something changed.
pub fn due(h: &Here) -> Result<bool> {
    let every = match h.cfg.get("snapshot_minutes") {
        v if v.truthy() => fusion_reads::py::number(v).unwrap_or(0.0),
        _ => 0.0,
    };
    let place = mine(h);
    if every <= 0.0 || place.is_empty() || parts(h).is_empty() {
        return Ok(false);
    }
    let con = state(h)?;
    let field = |v: &Option<Py>, k: &str| -> f64 {
        match v {
            Some(Py::Dict(x)) => x
                .get_str(k)
                .and_then(fusion_reads::py::number)
                .unwrap_or(0.0),
            _ => 0.0,
        }
    };
    let last = get(&con, &place, "last")?;
    let err = get(&con, &place, "error")?;
    let now = clock::time();
    if now - field(&err, "at") < (every * 60.0).min(3600.0) {
        return Ok(false); // failed lately: not again at once
    }
    let every = every * 60.0;
    let rest = (field(&last, "seconds") * REST).min(DAY).max(every);
    let mut since = field(&last, "at");
    if rest > every {
        // (one that costs much isn't taken as well as a backup that has the catalogue too)
        since = since.max(backed_up(h));
    }
    Ok(now - since >= rest && get(&con, &place, "signature")? != Some(s(signature(h))))
}

/// Whether one may go; when not, why is noted in the status, once an hour.
fn not_held(h: &Here) -> Result<bool> {
    let Some(why) = held_back(h)? else {
        return Ok(true);
    };
    let note = d(vec![
        ("at", Py::Float(clock::time())),
        ("error", s(why)),
        ("held", Py::Bool(true)),
    ]);
    put(&state(h)?, &mine(h), "error", &Py::Dict(note))?;
    Ok(false)
}

// ------------------------------------------------------------------------------------- restoring

/// Other processes with the catalogue open (the web app, a run): what they are. The catalogue's own
/// check, which reads /proc on Linux and asks lsof and ps on macOS.
pub fn in_use(db: &Path) -> Vec<String> {
    fusion_catalogue::dbcare::in_use(&db.to_string_lossy())
}

/// What a restore put back.
fn away(target: &Path, stamp: &str) -> Result<PathBuf> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut moved = target.with_file_name(format!("{name}.before-restore-{stamp}"));
    let mut n = 2;
    while moved.exists() || moved.is_symlink() {
        moved = target.with_file_name(format!("{name}.before-restore-{stamp}-{n}"));
        n += 1;
    }
    std::fs::rename(target, &moved).map_err(|e| os_err(e, target))?;
    Ok(moved)
}

/// The key of a locked set: this computer's own when it's the same, else the one its keys.json gives for the passphrase
/// or the recovery key.
fn unlocked(h: &Here, place: &str, base: &str, secret: Secret, log: Log) -> Result<Set> {
    if let Some(mine) = backup::local_keys_of(h, PURPOSE) {
        let set = Set::locked(place, mine);
        if set.base == base {
            return Ok(set);
        }
    }
    let doc = backup::Target::new(h, base)
        .read("keys.json")?
        .and_then(|raw| String::from_utf8(raw).ok())
        .and_then(|t| pycompat::json_loads(&t).ok())
        .ok_or_else(|| offsite_error(format!("{base}/keys.json is missing or can't be read")))?;
    let (passphrase, recovery) = secret()?;
    let theirs = backup::unlock(&doc, &passphrase, &recovery)?;
    let keys = theirs
        .for_use(PURPOSE)
        .ok_or_else(|| offsite_error("its key can't be used"))?;
    let set = Set::locked(place, keys);
    if set.base != base {
        return Err(offsite_error(format!(
            "{base}/keys.json belongs to another folder"
        )));
    }
    if theirs.keep_here(h)? {
        log("this computer now uses the same passphrase and recovery key");
    }
    Ok(set)
}

/// The newest locked snapshot of this computer, checked: its manifest opens, every piece it names is there, and a few of
/// them open and are what their names say.
fn check(h: &Here, set: &Set) -> Result<()> {
    let newest = in_set(h, &set.base, set.ending())?;
    let Some(name) = newest
        .first()
        .and_then(|r| r.get_str("name"))
        .map(Py::to_str)
    else {
        return Err(offsite_error("there is no locked snapshot yet"));
    };
    let needed = chunks_of(&manifest_of(h, set, &name)?);
    let there: HashSet<String> = ls(h, &at(&set.base, "chunks"), &["-R", "--files-only"])?
        .iter()
        .map(|r| name_or_path(r).to_str())
        .collect();
    let missing = needed.iter().filter(|x| !there.contains(*x)).count();
    if missing > 0 || needed.is_empty() {
        return Err(offsite_error(format!(
            "the newest locked snapshot isn't whole ({missing} of its pieces are missing): take one now first"
        )));
    }
    let t = backup::Target::new(h, &set.base);
    for hash in needed.iter().step_by(needed.len().div_ceil(5)) {
        let good = t
            .read(&format!("chunks/{}", chunk_rel(hash)))?
            .and_then(|b| set.unpack(hash, &b))
            .is_some_and(|b| set.name(&b) == *hash);
        if !good {
            return Err(offsite_error(
                "a piece of the newest locked snapshot doesn't open: take one now first",
            ));
        }
    }
    Ok(())
}

/// The readable snapshots this computer sent before it had a key, deleted: only when a locked one is there and opens.
/// How many there were.
pub fn forget_readable(h: &Here) -> Result<usize> {
    let place = mine(h);
    let Some(keys) = backup::local_keys_of(h, PURPOSE).filter(|_| !place.is_empty()) else {
        return Err(offsite_error(
            "set up backups first (Settings › Backups): then snapshots are locked",
        ));
    };
    let _busy = Busy::hold(h)?;
    check(h, &Set::locked(&place, keys))?;
    let gone = in_set(h, &place, ".json")?.len();
    // (the manifests first: stopped between the two, what's left is pieces nothing names)
    for part in ["snapshots", "chunks"] {
        let there = at(&place, part);
        if !ls(h, &there, &[])?.is_empty() {
            h.rclone(&["purge", &there], 86400.0, true)?;
        }
    }
    state(h)?
        .execute("DELETE FROM chunks WHERE place = ?", params![place])
        .map_err(sql)?;
    Ok(gone)
}

/// The catalogue and its indexes as they were in a snapshot (the newest of any machine, or of
/// `source`, or the one named), put in place here. What's here already is moved aside: only with
/// force.
///
/// `secret` is asked for a passphrase and a recovery key (either may be empty) when the snapshot is locked with a key
/// this computer doesn't have. A computer without a key of its own then keeps that one.
pub fn restore(
    h: &Here,
    name: &str,
    source: &str,
    force: bool,
    secret: Secret,
    log: Log,
) -> Result<Dict> {
    let place0 = place(h);
    let db = catalogue(h);
    if place0.is_empty() {
        return Err(offsite_error(
            "no place for snapshots: set the default store (archive_store) or snapshot_store",
        ));
    }
    let Some(db) = db else {
        return Err(offsite_error("no catalogue path (db) is set"));
    };
    if db.exists() && !force {
        return Err(offsite_error(format!(
            "there's a catalogue here already ({}): --force moves it aside and restores over it",
            db.to_string_lossy()
        )));
    }
    let users = in_use(&db);
    if let Some(first) = users.first() {
        return Err(offsite_error(format!(
            "the catalogue is open in {first}: stop it first (fusion serve, a run)"
        )));
    }
    let snaps: Vec<Dict> = if source.is_empty() {
        everywhere(h)?
    } else {
        listing(h, Some(&at(&place0, source)))?
            .into_iter()
            .map(|one| {
                let mut row = d(vec![("machine", s(source))]);
                for (k, v) in one.iter() {
                    row.insert(k.clone(), v.clone());
                }
                row
            })
            .collect()
    };
    if snaps.is_empty() {
        return Err(offsite_error(format!(
            "no snapshots in {place0}{}",
            if source.is_empty() {
                String::new()
            } else {
                format!("/{source}")
            }
        )));
    }
    let name_of = |r: &Dict| r.get_str("name").map(Py::to_str).unwrap_or_default();
    let is_locked = |r: &Dict| r.get_str("locked").is_some_and(Py::truthy);
    let pick = if name.is_empty() {
        // the newest; but where a computer locks its snapshots, a readable one isn't taken for its newest (anyone who can
        // write there could have put it there)
        snaps.first().map(|newest| {
            let its = newest.get_str("machine");
            snaps
                .iter()
                .find(|r| is_locked(r) && r.get_str("machine") == its)
                .unwrap_or(newest)
                .clone()
        })
    } else {
        let stem = name.trim_end_matches(".json").trim_end_matches(".bin");
        snaps
            .iter()
            .find(|r| name_of(r) == name)
            .or_else(|| {
                snaps
                    .iter()
                    .find(|r| name_of(r).split('.').next() == Some(stem))
            })
            .cloned()
    };
    let Some(pick) = pick else {
        return Err(offsite_error(format!(
            "no snapshot {name} in {place0} (fusion store snapshots lists them)"
        )));
    };
    let machine = pick.get_str("machine").map(Py::to_str).unwrap_or_default();
    let place = at(&place0, &machine);
    let _busy = Busy::hold(h)?;
    let set = if is_locked(&pick) {
        let folder = pick.get_str("folder").map(Py::to_str).unwrap_or_default();
        unlocked(h, &place, &at(&place, &folder), secret, log)?
    } else {
        Set::readable(&place)
    };
    let m = manifest_of(h, &set, &name_of(&pick))?;
    let tmp = h.cache.join("offsite/restore");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("chunks")).map_err(|e| os_err(e, &tmp.join("chunks")))?;
    let needed: Vec<String> = chunks_of(&m)
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let lst = tmp.join("chunks.txt");
    let listing_text: Vec<String> = needed.iter().map(|x| chunk_rel(x)).collect();
    std::fs::write(&lst, format!("{}\n", listing_text.join("\n"))).map_err(|e| os_err(e, &lst))?;
    log(&format!(
        "restore: fetching {} chunks of {machine}/{} from {place0}",
        needed.len(),
        name_of(&pick)
    ));
    let into = tmp.join("chunks").to_string_lossy().to_string();
    h.rclone(
        &[
            "copy",
            &at(&set.base, "chunks"),
            &into,
            "--files-from",
            &lst.to_string_lossy(),
            "--no-traverse",
            "--transfers",
            "8",
        ],
        86400.0,
        true,
    )?;
    let files = tmp.join("files");
    let listed: Vec<Dict> = match m.get_str("files") {
        Some(Py::List(x)) => x
            .iter()
            .filter_map(|f| {
                if let Py::Dict(f) = f {
                    Some(f.clone())
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    for f in &listed {
        let fname = f.get_str("name").map(Py::to_str).unwrap_or_default();
        let dest = files.join(&fname);
        if let Some(dd) = dest.parent() {
            std::fs::create_dir_all(dd).map_err(|e| os_err(e, dd))?;
        }
        let mut out: Vec<u8> = Vec::new();
        if let Some(Py::List(hs)) = f.get_str("chunks") {
            for hv in hs {
                let hash = hv.to_str();
                let short: String = hash.chars().take(12).collect();
                let b = std::fs::read(tmp.join("chunks").join(chunk_rel(&hash)))
                    .ok()
                    .and_then(|raw| set.unpack(&hash, &raw));
                let Some(b) = b else {
                    return Err(offsite_error(format!(
                        "chunk {short} of {fname} is missing or damaged in {place}"
                    )));
                };
                if set.name(&b) != hash {
                    return Err(offsite_error(format!(
                        "chunk {short} of {fname} doesn't match its hash"
                    )));
                }
                out.extend_from_slice(&b);
            }
        }
        std::fs::write(&dest, &out).map_err(|e| os_err(e, &dest))?;
        let want = f.get_str("size").cloned().unwrap_or(Py::None);
        if int(out.len() as i64) != want {
            return Err(offsite_error(format!(
                "{fname} came back {} bytes, not {}",
                out.len(),
                want.to_str()
            )));
        }
    }
    if let Some(keys) = &set.keys {
        for f in ["catalog.db", "prints/index.db", "rag/vectors.db"] {
            let p = files.join(f);
            if p.is_file() {
                crate::locked::settle(h, &p, keys)?;
            }
        }
    }
    let stamp = clock::strftime("%Y%m%d-%H%M%S");
    let mut aside: Vec<String> = Vec::new();
    let put_back = |src: &Path, target: &Path, aside: &mut Vec<String>| -> Result<()> {
        if !src.exists() {
            return Ok(());
        }
        if target.exists() || target.is_symlink() {
            aside.push(away(target, &stamp)?.to_string_lossy().to_string());
        }
        if let Some(dd) = target.parent() {
            std::fs::create_dir_all(dd).map_err(|e| os_err(e, dd))?;
        }
        std::fs::rename(src, target).map_err(|e| os_err(e, src))?;
        Ok(())
    };
    for suffix in ["-wal", "-shm"] {
        // the old catalogue's journal must not be applied to the restored one
        let j = db.with_file_name(format!(
            "{}{suffix}",
            db.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        ));
        if j.exists() {
            away(&j, &stamp)?;
        }
    }
    put_back(&files.join("catalog.db"), &db, &mut aside)?;
    put_back(&files.join("prints"), &prints_folder(&db), &mut aside)?;
    let so = sonic_folder(h);
    if files.join("sonic/state.db").exists() {
        put_back(
            &files.join("sonic/state.db"),
            &so.join("state.db"),
            &mut aside,
        )?;
        let rest = std::fs::read_dir(files.join("sonic"))
            .map(|mut x| x.next().is_some())
            .unwrap_or(false);
        if files.join("sonic").exists() && rest {
            put_back(&files.join("sonic"), &so.join("restore"), &mut aside)?; // Sonic takes it in when it next starts
        }
    } else if so.join("state.db").exists() {
        // no Sonic index in the snapshot: built again from the catalogue
        aside.push(
            away(&so.join("state.db"), &stamp)?
                .to_string_lossy()
                .to_string(),
        );
    }
    if files.join("rag").exists() {
        put_back(&files.join("rag"), &h.home.join("lancedb"), &mut aside)?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    let field = |k: &str| m.get_str(k).cloned().unwrap_or(Py::None);
    Ok(d(vec![
        (
            "restored",
            pick.get_str("name").cloned().unwrap_or(Py::None),
        ),
        ("machine", s(&machine)),
        ("place", s(&place0)),
        ("files", int(listed.len() as i64)),
        ("bytes", field("bytes")),
        ("made", field("made")),
        ("host", field("host")),
        ("moved_aside", Py::List(aside.into_iter().map(s).collect())),
    ]))
}

// ------------------------------------------------------------------------------------- in the web app

/// The running Sonic engine's backup, when there is one.
pub type Engine =
    Arc<dyn Fn() -> Option<Arc<dyn Fn(&Path) -> Result<()> + Send + Sync>> + Send + Sync>;

/// In the web app: a snapshot when one is due, and one on demand.
pub struct Snapshotter {
    here: Here,
    log: SharedLog,
    engine: Engine,
    paused: Arc<dyn Fn() -> bool + Send + Sync>,
    every: f64,
    state: Mutex<SnapState>,
    /// One taken by itself is under way.
    by_itself: AtomicBool,
    /// A person asked for one: one standing still in a pause makes way for it.
    wanted: AtomicBool,
}

#[derive(Default)]
struct SnapState {
    task: Option<tokio::task::JoinHandle<()>>,
    taking: bool,
    last: Dict,
}

impl Snapshotter {
    pub fn new(
        here: Here,
        log: SharedLog,
        engine: Option<Engine>,
        paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
        every: f64,
    ) -> Arc<Snapshotter> {
        Arc::new(Snapshotter {
            here,
            log,
            engine: engine.unwrap_or_else(|| Arc::new(|| None)),
            paused: paused.unwrap_or_else(|| Arc::new(|| false)),
            every,
            state: Mutex::default(),
            by_itself: AtomicBool::new(false),
            wanted: AtomicBool::new(false),
        })
    }

    fn st(&self) -> std::sync::MutexGuard<'_, SnapState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn taking(&self) -> bool {
        self.st().taking
    }

    pub fn last(&self) -> Dict {
        self.st().last.clone()
    }

    pub fn start(self: &Arc<Self>) {
        let mut st = self.st();
        if st.task.as_ref().is_none_or(|t| t.is_finished()) {
            self.wanted.store(false, Ordering::SeqCst);
            let me = self.clone();
            st.task = Some(tokio::spawn(async move { me.run_loop().await }));
        }
    }

    pub async fn stop(&self) {
        self.wanted.store(true, Ordering::SeqCst); // (one standing still in a pause ends too)
        ST::stop_running("snapshot"); // a snapshot being sent ends (it's taken again later)
        let task = self.st().task.take();
        if let Some(t) = task
            && !t.is_finished()
        {
            t.abort();
            let _ = t.await;
        }
    }

    /// A pause that stops it all now: what one taken by itself is sending stops, and is sent after Resume.
    pub fn put_down(&self) {
        if self.by_itself.load(Ordering::SeqCst) {
            ST::stop_running("snapshot");
        }
    }

    /// A snapshot a person asked for (whether or not anything changed, with force).
    pub async fn now(
        self: &Arc<Self>,
        force: bool,
        log: Option<SharedLog>,
        progress: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
    ) -> Result<Dict> {
        self.wanted.store(true, Ordering::SeqCst);
        let waits = || fusion_reads::rest::ease() == fusion_reads::rest::Ease::Stop;
        while self.by_itself.load(Ordering::SeqCst)
            && (fusion_reads::rest::state().is_some() || waits())
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.wanted.store(false, Ordering::SeqCst);
        self.one(force, log, progress, false).await
    }

    async fn one(
        self: &Arc<Self>,
        force: bool,
        log: Option<SharedLog>,
        progress: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
        by_itself: bool,
    ) -> Result<Dict> {
        let say = log.unwrap_or_else(|| self.log.clone());
        self.st().taking = true;
        let me = self.clone();
        let backup = (self.engine)();
        let got = tokio::task::spawn_blocking(move || {
            let note = |m: &str| say(m);
            let sonic = backup.as_ref().map(|b| {
                let b = b.clone();
                move |p: &Path| b(p)
            });
            let progress = progress.as_ref().map(|p| {
                let p = p.clone();
                move |a: u64, b: u64| p(a, b)
            });
            let own = by_itself.then(|| {
                me.by_itself.store(true, Ordering::SeqCst);
                ByItself {
                    work: fusion_reads::rest::steady("a snapshot of the catalogue"),
                    wanted: &me.wanted,
                }
            });
            let got = take_as(
                &me.here,
                &note,
                sonic.as_ref().map(|f| f as SonicBackup),
                progress.as_ref().map(|f| f as &(dyn Fn(u64, u64) + Sync)),
                force,
                own.as_ref(),
            );
            if by_itself {
                me.by_itself.store(false, Ordering::SeqCst);
            }
            got
        })
        .await
        .map_err(|e| PyError::new("RuntimeError", e.to_string()));
        self.st().taking = false;
        let got = got??;
        self.st().last = got.clone();
        Ok(got)
    }

    async fn run_loop(self: Arc<Self>) {
        let here = self.here.clone();
        let _ = tokio::task::spawn_blocking(move || clear_leftovers(&here)).await;
        loop {
            let ready = !(self.paused)() && !self.st().taking;
            let went: Result<()> = async {
                if ready {
                    let here = self.here.clone();
                    let is_due = tokio::task::spawn_blocking(move || -> Result<bool> {
                        Ok(due(&here)? && not_held(&here)?)
                    })
                    .await
                    .map_err(|e| PyError::new("RuntimeError", e.to_string()))??;
                    if is_due {
                        self.one(false, None, None, true).await?;
                    }
                }
                Ok(())
            }
            .await;
            if let Err(e) = went
                && e.kind != "Cancelled"
            {
                // noted in the status (offsite.db), tried again after a while
                (self.log)(&format!("snapshot: {}", fusion_nodes::peer::described(&e)));
            }
            tokio::time::sleep(Duration::from_secs_f64(self.every.max(0.0))).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A catalogue written to all the time is copied all the same, whole and as it was at one moment.
    #[test]
    fn a_busy_catalogue_is_copied() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-busy-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| os_err(e, &dir))?;
        let db = dir.join("catalog.db");
        let con = fusion_db::open(&db).map_err(sql)?;
        con.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE big(x BLOB); CREATE TABLE w(n INTEGER);
             WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<20000)
             INSERT INTO big SELECT randomblob(3900) FROM c;",
        )
        .map_err(sql)?;
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut n = 0;
                while !stop.load(Ordering::Relaxed) {
                    if con.execute("INSERT INTO w VALUES (1)", []).is_ok() {
                        n += 1;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                n
            })
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (from, to) = (db.clone(), dir.join("copy.db"));
        std::thread::spawn(move || tx.send(sqlite_copy(&from, &to)));
        let got = rx.recv_timeout(Duration::from_secs(60));
        stop.store(true, Ordering::Relaxed);
        let written = writer.join().unwrap_or(0);
        assert!(got.is_ok(), "the copy never finished");
        got.unwrap_or(Ok(()))?;
        assert!(written > 0);
        let copy = fusion_db::open(dir.join("copy.db")).map_err(sql)?;
        let whole: String = copy
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(sql)?;
        let rows: i64 = copy
            .query_row("SELECT count(*) FROM big", [], |r| r.get(0))
            .map_err(sql)?;
        assert_eq!((whole.as_str(), rows), ("ok", 20000));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn names_and_chunks() {
        assert_eq!(safe("my.host name!"), "my-host-name");
        assert_eq!(safe("..."), "host");
        assert_eq!(chunk_rel("abcdef"), "ab/abcdef");
        let b = vec![7u8; 3000];
        assert_eq!(unpack(&pack(&b).unwrap()).unwrap(), b);
    }

    /// A home with a small catalogue, sending to a folder (rclone copies to a path as to a remote).
    fn home(root: &Path, name: &str, store: &str, rclone: &str) -> Result<Here> {
        let home = root.join(name);
        std::fs::create_dir_all(&home).map_err(|e| os_err(e, &home))?;
        let mut env = Env::default();
        env.set("HOME", &root.to_string_lossy());
        env.set("PATH", &std::env::var("PATH").unwrap_or_default());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let conf = home.join("rclone.conf");
        std::fs::write(&conf, "").map_err(|e| os_err(e, &conf))?;
        let overrides = d(vec![
            ("db", s(home.join("pytts.db").to_string_lossy())),
            ("snapshot_store", s(store)),
            ("rclone_path", s(rclone)),
            ("rclone_config", s(conf.to_string_lossy())),
        ]);
        let paths = fusion_config::Paths::from_env(&env);
        let (cfg, _) = fusion_config::settings::load(&Py::Dict(overrides), None, &paths, &env)?;
        Ok(Here::new(cfg, env, home))
    }

    fn write(h: &Here, text: &str) -> Result<()> {
        let con = Connection::open(h.home.join("pytts.db")).map_err(sql)?;
        con.execute_batch("CREATE TABLE IF NOT EXISTS t(x)")
            .map_err(sql)?;
        con.execute("INSERT INTO t VALUES (?)", [text])
            .map_err(sql)?;
        Ok(())
    }

    fn holds(h: &Here, text: &str) -> bool {
        Connection::open(h.home.join("pytts.db")).is_ok_and(|c| {
            c.query_row("SELECT COUNT(*) FROM t WHERE x = ?", [text], |r| {
                r.get::<_, i64>(0)
            })
            .is_ok_and(|n| n == 1)
        })
    }

    /// Whether any file under a folder, unpacked if it is packed, holds the words.
    fn readable_there(root: &Path, words: &str) -> bool {
        files_under(root).iter().any(|f| {
            let raw = std::fs::read(f).unwrap_or_default();
            let has = |b: &[u8]| b.windows(words.len()).any(|w| w == words.as_bytes());
            has(&raw) || unpack(&raw).is_some_and(|b| has(&b))
        })
    }

    /// A quick one is taken every hour. One that takes hours rests a day, and isn't taken while backups have the catalogue.
    #[test]
    fn one_that_takes_long_is_taken_less_often() -> Result<()> {
        let root = std::env::temp_dir().join(format!("snapshots-rest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store").to_string_lossy().to_string();
        let a = home(&root, "a", &store, "no-such-rclone")?;
        write(&a, "blue heron on the roof")?;
        let con = state(&a)?;
        let hours = |n: f64| clock::time() - n * 3600.0;
        let took = |ago: f64, seconds: f64| {
            let last = d(vec![
                ("at", Py::Float(hours(ago))),
                ("seconds", Py::Float(seconds)),
            ]);
            put(&con, &mine(&a), "last", &Py::Dict(last))
        };
        assert!(due(&a)?, "the first");
        took(1.1, 30.0)?;
        assert!(due(&a)?, "a quick one, an hour later");
        took(1.1, 1800.0)?;
        assert!(!due(&a)?, "one that took half an hour");
        took(10.1, 1800.0)?;
        assert!(due(&a)?);
        took(23.0, 75_000.0)?;
        assert!(!due(&a)?, "one that took most of a day");
        took(50.0, 75_000.0)?;
        assert!(due(&a)?);
        // a backup that has the catalogue, at a remote
        let place = |target: &str, contents: &str| {
            backup::save_destinations(
                &a,
                vec![Py::Dict(d(vec![
                    ("id", s("b1")),
                    ("name", s("Drive")),
                    ("target", s(target)),
                    ("contents", Py::List(vec![s(contents)])),
                ]))],
            )
        };
        let backups = backup::state(&a)?;
        let note = |k: &str, v: Py| backup::meta_put(&backups, "b1", k, &v);
        let at = |n: f64| Py::Dict(d(vec![("at", Py::Float(hours(n)))]));
        place("drive:Backups", "catalogue")?;
        assert_eq!(backup::destinations(&a).len(), 1);
        assert!(due(&a)?, "none made yet");
        note("last", at(20.0))?;
        assert!(!due(&a)?, "a backup had it");
        note("last", at(30.0))?;
        assert!(due(&a)?, "backups stopped: snapshots go on");
        for k in ["partial", "going"] {
            let v = if k == "going" {
                Py::Float(hours(2.0))
            } else {
                at(2.0)
            };
            note(k, v)?;
            assert!(!due(&a)?, "{k}");
            note(k, Py::None)?;
        }
        note("last", at(2.0))?;
        for (target, contents) in [("drive:Backups", "recordings"), ("/backups", "catalogue")] {
            place(target, contents)?;
            assert!(due(&a)?, "{target} {contents}");
        }
        // a quick one goes every hour all the same
        place("drive:Backups", "catalogue")?;
        took(1.1, 30.0)?;
        assert!(due(&a)?);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    /// One taken by itself stands still in a pause, before it reads anything, and makes way for one that's asked for.
    #[test]
    fn a_pause_holds_the_one_taken_by_itself() -> Result<()> {
        use fusion_reads::rest;
        let root = std::env::temp_dir().join(format!("snapshots-paused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store").to_string_lossy().to_string();
        let a = home(&root, "a", &store, "no-such-rclone")?;
        write(&a, "blue heron on the roof")?;
        let name = "a snapshot, tested";
        let run = |wanted: &AtomicBool| {
            let own = ByItself {
                work: rest::steady(name),
                wanted,
            };
            take_as(&a, &|_| {}, None, None, true, Some(&own))
        };
        let noted = || -> Result<bool> {
            Ok(get(&state(&a)?, &mine(&a), "error")?.is_some_and(|e| e.truthy()))
        };
        let wanted = AtomicBool::new(false);
        rest::set(Some(rest::How::Now));
        std::thread::scope(|sc| -> Result<()> {
            let t = sc.spawn(|| run(&wanted));
            std::thread::sleep(Duration::from_millis(1200));
            let still = !t.is_finished() && !rest::going().iter().any(|w| w == name);
            wanted.store(true, Ordering::SeqCst);
            let went = t.join();
            rest::set(None);
            assert!(still, "it went on while paused");
            assert!(matches!(went, Ok(Err(e)) if e.kind == "Cancelled"));
            Ok(())
        })?;
        assert!(!noted()?, "making way isn't a failure");
        // what one cut short left behind goes, but not while another is at it
        let left = a.cache.join("offsite/work");
        std::fs::create_dir_all(&left).map_err(|e| os_err(e, &left))?;
        let busy = Busy::hold(&a)?;
        clear_leftovers(&a);
        assert!(left.exists());
        drop(busy);
        clear_leftovers(&a);
        assert!(!left.exists());
        // not paused: it gets as far as rclone, which isn't there
        assert!(run(&wanted).is_err_and(|e| e.kind != "Cancelled"));
        assert!(noted()?);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    /// A snapshot larger than a batch goes in several, is whole there, and sends nothing twice (with a stand-in for rclone
    /// that copies to a folder).
    #[cfg(unix)]
    #[test]
    fn a_large_one_goes_in_batches() -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("snapshots-batches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|e| os_err(e, &root))?;
        let fake = root.join("rclone");
        std::fs::write(
            &fake,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in\n\
             copy) echo batch >> \"$(dirname \"$0\")/batches\"; mkdir -p \"$3\"; cp -R \"$2/.\" \"$3\"; exit;;\n\
             copyto) mkdir -p \"$(dirname \"$3\")\"; cp \"$2\" \"$3\"; exit;;\n\
             lsjson) exit 1;;\nesac; shift; done\n",
        )
        .and_then(|()| std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)))
        .map_err(|e| os_err(e, &fake))?;
        let there = root.join("store");
        let a = home(
            &root,
            "a",
            &there.to_string_lossy(),
            &fake.to_string_lossy(),
        )?;
        write(&a, "blue heron on the roof")?;
        Connection::open(a.home.join("pytts.db"))
            .and_then(|c| {
                c.execute_batch(
                    "CREATE TABLE big(x); INSERT INTO big VALUES (randomblob(7000000));",
                )
            })
            .map_err(sql)?;
        let took = take(&a, &|_| {}, None, None, true)?;
        let base = PathBuf::from(mine(&a));
        let batches = std::fs::read_to_string(root.join("batches")).unwrap_or_default();
        assert!(batches.lines().count() >= 3, "{batches}");
        let snaps = files_under(&base.join("snapshots"));
        assert_eq!(snaps.len(), 1);
        let text = std::fs::read_to_string(&snaps[0]).map_err(|e| os_err(e, &snaps[0]))?;
        let Ok(Py::Dict(m)) = pycompat::json_loads(&text) else {
            return Err(offsite_error("the manifest can't be read"));
        };
        let named = chunks_of(&m);
        assert!(named.len() >= 7, "{}", named.len());
        for hash in &named {
            let f = base.join("chunks").join(chunk_rel(hash));
            let whole = unpack(&std::fs::read(&f).map_err(|e| os_err(e, &f))?);
            assert!(whole.is_some_and(|b| sha256(&b) == *hash), "{hash}");
        }
        assert!(took.get_str("sent").and_then(fusion_reads::py::number) > Some(6e6));
        let again = take(&a, &|_| {}, None, None, true)?;
        assert_eq!(again.get_str("sent"), Some(&int(0)));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    /// Readable, then locked, then the readable ones deleted, then another computer with the recovery key: with rclone
    /// itself, when FUSION_TEST_RCLONE names one.
    #[test]
    fn locked_ones_open_with_the_key_alone() -> Result<()> {
        let Ok(rclone) = std::env::var("FUSION_TEST_RCLONE") else {
            return Ok(());
        };
        let root = std::env::temp_dir().join(format!("snapshots-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let there = root.join("store");
        let store = there.to_string_lossy().to_string();
        let quiet: Log = &|_| {};
        let none: Secret = &|| Ok(Default::default());
        let a = home(&root, "a", &store, &rclone)?;
        write(&a, "blue heron on the roof")?;

        // no key and nothing there yet: nothing goes by itself
        assert!(held_back(&a)?.is_some());
        assert!(!not_held(&a)?);
        // an archive that already sends readable ones goes on
        take(&a, quiet, None, None, true)?;
        assert!(held_back(&a)?.is_none());
        assert!(readable_there(&there, "blue heron on the roof"));
        assert!(forget_readable(&a).is_err(), "no key, nothing deleted");

        // with a key, the next is due though nothing else changed, and is locked
        let before = signature(&a);
        let made = backup::set_passphrase(&a, "correct horse battery", "", "")?;
        let recovery = backup::text_of(&made, "recovery_key");
        assert_eq!(recovery.len(), 39);
        assert_ne!(before, signature(&a));
        assert!(
            forget_readable(&a).is_err(),
            "no locked one yet, nothing deleted"
        );
        assert!(readable_there(&there, "blue heron on the roof"));
        write(&a, "second thought")?;
        let took = take(&a, quiet, None, None, false)?;
        assert_eq!(took.get_str("locked"), Some(&Py::Bool(true)));
        assert!(!readable_there(&there, "second thought"));
        let listed = everywhere(&a)?;
        assert_eq!(listed.len(), 2);
        // the same again sends nothing new
        let again = take(&a, quiet, None, None, true)?;
        assert_eq!(again.get_str("sent"), Some(&int(0)));

        // a missing piece: the readable ones stay
        let set = Set::now(&a, &mine(&a));
        let pieces = files_under(&PathBuf::from(at(&set.base, "chunks")));
        let whole = std::fs::read(&pieces[0]).map_err(|e| os_err(e, &pieces[0]))?;
        std::fs::remove_file(&pieces[0]).map_err(|e| os_err(e, &pieces[0]))?;
        assert!(forget_readable(&a).is_err());
        std::fs::write(&pieces[0], &whole).map_err(|e| os_err(e, &pieces[0]))?;
        assert_eq!(forget_readable(&a)?, 1);
        assert!(!readable_there(&there, "blue heron on the roof"));

        // another computer: not without the key, then with the recovery key, which it keeps
        let b = home(&root, "b", &store, &rclone)?;
        assert!(restore(&b, "", "", false, none, quiet).is_err());
        assert!(
            restore(
                &b,
                "",
                "",
                false,
                &|| Ok(("wrong words".into(), String::new())),
                quiet
            )
            .is_err()
        );
        assert!(!b.home.join("pytts.db").exists() && backup::local(&b).is_none());
        restore(
            &b,
            "",
            "",
            false,
            &|| Ok((String::new(), recovery.clone())),
            quiet,
        )?;
        assert!(holds(&b, "blue heron on the roof") && holds(&b, "second thought"));
        assert!(backup::local(&b).is_some());

        // and with the passphrase
        let c = home(&root, "c", &store, &rclone)?;
        restore(
            &c,
            "",
            "",
            false,
            &|| Ok(("correct horse battery".into(), String::new())),
            quiet,
        )?;
        assert!(holds(&c, "second thought"));

        // a damaged piece is said, and nothing is put in place
        for p in &pieces {
            let mut raw = std::fs::read(p).map_err(|e| os_err(e, p))?;
            if let Some(last) = raw.last_mut() {
                *last ^= 1;
            }
            std::fs::write(p, raw).map_err(|e| os_err(e, p))?;
        }
        let e = home(&root, "e", &store, &rclone)?;
        assert!(
            restore(
                &e,
                "",
                "",
                false,
                &|| Ok((String::new(), recovery.clone())),
                quiet
            )
            .is_err()
        );
        assert!(!e.home.join("pytts.db").exists());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
