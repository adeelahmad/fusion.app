//! offsite.py: the catalogue and its indexes kept in the store too, as snapshots another machine
//! (or this one, after its disk dies) starts from. A snapshot is files cut in 1 MiB chunks, each
//! kept once under its SHA-256 (zlib-compressed) in <place>/<machine>/chunks/ab/abcd..., and a
//! manifest naming them in <place>/<machine>/snapshots/<time>.json; <place> is snapshot_store, by
//! default .pytts in the default store. The catalogue is read with SQLite's backup API, the prints
//! with their writers held off, Sonic's index through the running engine's own backup; rclone does
//! the sending. The web app takes one when something changed (snapshot_minutes) and keeps the
//! newest snapshot_keep; chunks no kept snapshot names go.

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_catalogue::clock;
use fusion_config::settings::Settings;
use fusion_config::{Env, PyError, Result};
use fusion_reads::py::{int, s, str_or_empty};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};
use rusqlite::{Connection, OpenFlags, params};
use sha2::Digest as _;

pub type Log<'a> = &'a (dyn Fn(&str) + Sync);
/// A log kept by a task.
pub type SharedLog = Arc<dyn Fn(&str) + Send + Sync>;
/// Sonic's index into a folder: dest/kv, dest/fst (its backup) and dest/state.db (what it holds).
pub type SonicBackup<'a> = &'a (dyn Fn(&Path) -> Result<()> + Sync);

pub const CHUNK: usize = 1 << 20;
pub const LAYOUT: i64 = 1;
/// In pytts's home: the chunks known to be in each place, the last snapshot.
pub const STATE: &str = "offsite.db";
/// Chunks no snapshot names: looked for this often (and after a prune).
pub const GC_EVERY: f64 = 7.0 * 86400.0;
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

    fn storage(&self) -> ST::Ctx<'_> {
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
    let con = Connection::open(h.home.join(STATE)).map_err(sql)?;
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
    fusion_nodes::peer::hex(&sha.finalize())
}

/// A consistent copy of a database in use (its pages where they are, so unchanged chunks stay so).
fn sqlite_copy(src: &Path, dest: &Path) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| os_err(e, d))?;
    }
    let a = Connection::open_with_flags(
        src,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sql)?;
    a.busy_timeout(Duration::from_secs(60)).map_err(sql)?;
    let mut b = Connection::open(dest).map_err(sql)?;
    let backup = rusqlite::backup::Backup::new(&a, &mut b).map_err(sql)?;
    backup
        .run_to_completion(4096, Duration::from_millis(250), None)
        .map_err(sql)?;
    Ok(())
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
                let con = Connection::open(work.join("prints/index.db")).map_err(sql)?;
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
                    pin(&f, &work.join("rag").join(rel))?;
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

/// A snapshot now (unless nothing changed since the last one, and not force): what it was.
pub fn take(
    h: &Here,
    log: Log,
    sonic: Option<SonicBackup>,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    force: bool,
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
    let went = take_files(
        h, &con, &place, &sig, &root, &work, &stage, t0, log, sonic, progress,
    );
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&stage);
    match went {
        Ok(out) => Ok(out),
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

#[expect(
    clippy::too_many_arguments,
    reason = "the snapshot's state, as the original keeps it in one body"
)]
fn take_files(
    h: &Here,
    con: &Connection,
    place: &str,
    sig: &str,
    root: &Path,
    work: &Path,
    stage: &Path,
    t0: f64,
    log: Log,
    sonic: Option<SonicBackup>,
    progress: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> Result<Dict> {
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
    let mut listed: Vec<Py> = Vec::new();
    for (name, path) in &files {
        let mut hashes: Vec<String> = Vec::new();
        let mut fh = File::open(path).map_err(|e| os_err(e, path))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = read_full(&mut fh, &mut buf).map_err(|e| os_err(e, path))?;
            if n == 0 {
                break;
            }
            hashes.push(sha256(&buf[..n]));
        }
        let mut have: HashSet<String> = known(con, place, &hashes)?;
        have.extend(staged.iter().cloned());
        if hashes.iter().any(|x| !have.contains(x)) {
            // a second pass, for the new ones only
            let mut fh = File::open(path).map_err(|e| os_err(e, path))?;
            for (i, hash) in hashes.iter().enumerate() {
                if have.contains(hash) {
                    continue;
                }
                fh.seek(SeekFrom::Start((i * CHUNK) as u64))
                    .map_err(|e| os_err(e, path))?;
                let n = read_full(&mut fh, &mut buf).map_err(|e| os_err(e, path))?;
                let packed = pack(&buf[..n])?;
                let dest = stage.join(chunk_rel(hash));
                if let Some(dd) = dest.parent() {
                    std::fs::create_dir_all(dd).map_err(|e| os_err(e, dd))?;
                }
                std::fs::write(&dest, &packed).map_err(|e| os_err(e, &dest))?;
                staged.insert(hash.clone());
                have.insert(hash.clone());
                new += n as u64;
                sent += packed.len() as u64;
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
    if !staged.is_empty() {
        let n = staged.len();
        log(&format!(
            "snapshot: sending {n} new chunk{} ({:.1} MB) to {place}",
            if n != 1 { "s" } else { "" },
            sent as f64 / 1e6
        ));
        let stage_text = stage.to_string_lossy().to_string();
        h.rclone(
            &[
                "copy",
                &stage_text,
                &at(place, "chunks"),
                "--no-traverse",
                "--transfers",
                "8",
                "--checkers",
                "16",
            ],
            86400.0,
            true,
        )?;
        let mut sorted: Vec<&String> = staged.iter().collect();
        sorted.sort();
        let tx = con.unchecked_transaction().map_err(sql)?;
        for hash in sorted {
            tx.execute(
                "INSERT OR IGNORE INTO chunks(place, hash) VALUES (?, ?)",
                params![place, hash],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
    }
    let name = format!(
        "{}.json",
        pycompat::datetime::utc_strftime("%Y%m%dT%H%M%SZ", made)
    );
    let seconds = pycompat::round_float(clock::time() - t0, 1);
    let manifest = d(vec![
        ("layout", int(LAYOUT)),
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
    std::fs::write(&mf, text).map_err(|e| os_err(e, &mf))?;
    h.rclone(
        &[
            "copyto",
            &mf.to_string_lossy(),
            &at(place, &format!("snapshots/{name}")),
        ],
        3600.0,
        true,
    )?;
    let _ = std::fs::remove_file(&mf);
    let last = d(vec![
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
    put(con, place, "signature", &s(sig))?;
    put(con, place, "last", &Py::Dict(last.clone()))?;
    put(con, place, "error", &Py::None)?;
    let pruned = match prune(h, con, place, log) {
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

/// The snapshots of one machine's folder (default: this one's), newest first.
pub fn listing(h: &Here, place: Option<&str>) -> Result<Vec<Dict>> {
    let place = match place {
        Some(p) if !p.is_empty() => p.to_string(),
        _ => mine(h),
    };
    if place.is_empty() {
        return Ok(Vec::new());
    }
    let mut out: Vec<Dict> = ls(h, &at(&place, "snapshots"), &["--files-only"])?
        .iter()
        .filter(|r| {
            let n = name_or_path(r);
            (if n.truthy() {
                n.to_str()
            } else {
                String::new()
            })
            .ends_with(".json")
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
    let raw = ST::run(
        &h.storage(),
        &["cat", &at(&place, &format!("snapshots/{name}"))],
        600.0,
        true,
        None,
    )?
    .stdout;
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
    if layout != int(LAYOUT) && layout != Py::Float(LAYOUT as f64) && layout != Py::Bool(true) {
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
pub fn prune(h: &Here, con: &Connection, place: &str, log: Log) -> Result<usize> {
    let keep = match fusion_reads::py::py_int(h.cfg.get("snapshot_keep")) {
        Ok(0) | Err(_) => 14,
        Ok(n) => n,
    }
    .max(1) as usize;
    let snaps = listing(h, Some(place))?;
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
        named.extend(chunks_of(&manifest(h, &name, Some(place))?));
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
            params![place],
            |r| r.get(0),
        )
        .map_err(sql)?;
    out.insert(s("chunks"), int(n));
    Ok(out)
}

/// Time for a snapshot (snapshot_minutes since the last one) and something changed.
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
    Ok(now - field(&last, "at") >= every * 60.0
        && get(&con, &place, "signature")? != Some(s(signature(h))))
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

/// The catalogue and its indexes as they were in a snapshot (the newest of any machine, or of
/// `source`, or the one named), put in place here. What's here already is moved aside: only with
/// force.
pub fn restore(h: &Here, name: &str, source: &str, force: bool, log: Log) -> Result<Dict> {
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
    let pick = if name.is_empty() {
        snaps.first().cloned()
    } else {
        snaps
            .iter()
            .find(|r| name_of(r) == name || name_of(r) == format!("{name}.json"))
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
    let m = manifest(h, &name_of(&pick), Some(&place))?;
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
            &at(&place, "chunks"),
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
                    .and_then(|raw| unpack(&raw));
                let Some(b) = b else {
                    return Err(offsite_error(format!(
                        "chunk {short} of {fname} is missing or damaged in {place}"
                    )));
                };
                if sha256(&b) != hash {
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
            let me = self.clone();
            st.task = Some(tokio::spawn(async move { me.run_loop().await }));
        }
    }

    pub async fn stop(&self) {
        ST::stop_running("snapshot"); // a snapshot being sent ends (it's taken again later)
        let task = self.st().task.take();
        if let Some(t) = task
            && !t.is_finished()
        {
            t.abort();
            let _ = t.await;
        }
    }

    /// A snapshot now (whether or not anything changed, with force).
    pub async fn now(
        self: &Arc<Self>,
        force: bool,
        log: Option<SharedLog>,
        progress: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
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
            take(
                &me.here,
                &note,
                sonic.as_ref().map(|f| f as SonicBackup),
                progress.as_ref().map(|f| f as &(dyn Fn(u64, u64) + Sync)),
                force,
            )
        })
        .await
        .map_err(|e| PyError::new("RuntimeError", e.to_string()));
        self.st().taking = false;
        let got = got??;
        self.st().last = got.clone();
        Ok(got)
    }

    async fn run_loop(self: Arc<Self>) {
        loop {
            let ready = !(self.paused)() && !self.st().taking;
            let went: Result<()> = async {
                if ready {
                    let here = self.here.clone();
                    let is_due = tokio::task::spawn_blocking(move || due(&here))
                        .await
                        .map_err(|e| PyError::new("RuntimeError", e.to_string()))??;
                    if is_due {
                        self.now(false, None, None).await?;
                    }
                }
                Ok(())
            }
            .await;
            if let Err(e) = went {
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

    #[test]
    fn names_and_chunks() {
        assert_eq!(safe("my.host name!"), "my-host-name");
        assert_eq!(safe("..."), "host");
        assert_eq!(chunk_rel("abcdef"), "ab/abcdef");
        let b = vec![7u8; 3000];
        assert_eq!(unpack(&pack(&b).unwrap()).unwrap(), b);
    }
}
