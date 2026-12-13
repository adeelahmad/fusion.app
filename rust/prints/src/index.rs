//! The index (prints.py's `Prints`): which recordings and runs (index.db), the append-only log, the
//! immutable runs and their merging, and the lookups [`crate::find`] votes with. Shared by every pytts
//! process on the catalogue, Python's and Rust's: the write and merge locks are flock(2) on
//! `write.lock` and `merge.lock`, as prints.py takes them, and index.db is SQLite in WAL mode.
//!
//! Runs are read with positioned reads (prints.py memory-maps them): a run's Bloom filter turns most
//! hashes away, and for the rest a sparse index of every 1024th key narrows the binary search to one
//! block of the keys.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use fusion_catalogue::sql::Conn;
use fusion_config::{PyError, Result};
use num_traits::ToPrimitive;
use pycompat::{Dict, Py};

use crate::bloom::{bloom_add, bloom_words, in_block, locate};
use crate::{CHUNK, FLUSH_AT, LAYOUT, MAX_RUN, MERGE, VACUUM, VACUUM_MIN};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS docs (doc INTEGER PRIMARY KEY AUTOINCREMENT, media_id INTEGER NOT NULL UNIQUE,
  content_key TEXT, seconds REAL, entries INTEGER, made REAL);
CREATE TABLE IF NOT EXISTS runs (name TEXT PRIMARY KEY, level INTEGER NOT NULL, entries INTEGER NOT NULL,
  bytes INTEGER, made REAL);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
";

/// A run's files: sorted hashes, (doc << 32 | frame) beside them, the Bloom filter.
const FILES: [&str; 3] = ["keys.u32", "posts.u64", "bloom.u64"];
/// A log entry's bytes: hash, doc, frame (u32 each, little-endian).
const ENTRY: usize = 12;
/// Keys between two entries of a run's sparse index.
const SPARSE: u64 = 1024;

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

fn as_i64(v: &Py) -> i64 {
    match v {
        Py::Int(n) => n.to_i64().unwrap_or(0),
        Py::Bool(b) => i64::from(*b),
        Py::Float(x) => *x as i64,
        _ => 0,
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

/// `Path.mkdir(exist_ok=True)`.
fn mkdir(p: &Path) -> Result<()> {
    match fs::create_dir(p) {
        Err(e) if !(e.kind() == std::io::ErrorKind::AlreadyExists && p.is_dir()) => Err(os(&e, p)),
        _ => Ok(()),
    }
}

/// `pread`: the whole buffer from `at`.
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(f, buf, at)
    }
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n =
                std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], at + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

fn u32s(b: &[u8]) -> impl Iterator<Item = u32> + '_ {
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
}

fn u64s(b: &[u8]) -> impl Iterator<Item = u64> + '_ {
    b.chunks_exact(8)
        .map(|c| u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
}

/// A merge (or a vacuum) stopped because the index was closed: dropped, nothing lost.
pub fn stopped() -> PyError {
    PyError::new("Stopped", "")
}

/// `_Lock`: a lock file shared by every pytts process on the index ("write": the log and flushing it;
/// "merge"), flock'd as Python's fcntl.flock does.
struct FileLock {
    file: File,
    got: bool,
}

impl FileLock {
    fn take(dir: &Path, name: &str, wait: bool) -> Result<FileLock> {
        let path = dir.join(format!("{name}.lock"));
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|e| os(&e, &path))?;
        let got = if wait {
            file.lock().map_err(|e| os(&e, &path))?;
            true
        } else {
            match file.try_lock() {
                Ok(()) => true,
                Err(fs::TryLockError::WouldBlock) => false,
                Err(fs::TryLockError::Error(e)) => return Err(os(&e, &path)),
            }
        };
        Ok(FileLock { file, got })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        if self.got {
            let _ = self.file.unlock();
        }
    }
}

/// `f"{time.time_ns():x}-{os.getpid():x}-{secrets.token_hex(3)}"`.
fn run_name() -> String {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = std::process::id();
    let token = RandomState::new().hash_one((ns, pid)) & 0xff_ffff;
    format!("{ns:x}-{pid:x}-{token:06x}")
}

/// `_RunWriter`: a new run written a sorted slice at a time, its Bloom filter sized for at most `most`
/// entries; in `runs/<name>.<kind>` until it's finished.
struct RunWriter {
    name: String,
    folder: PathBuf,
    tmp: PathBuf,
    keys: Option<BufWriter<File>>,
    posts: Option<BufWriter<File>>,
    bloom: Vec<u64>,
    n: u64,
}

impl RunWriter {
    fn new(folder: &Path, most: u64, kind: &str) -> Result<RunWriter> {
        let name = run_name();
        let tmp = folder.join("runs").join(format!("{name}.{kind}"));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).map_err(|e| os(&e, &tmp))?;
        let create = |f: &str| {
            let p = tmp.join(f);
            File::create(&p).map(BufWriter::new).map_err(|e| os(&e, &p))
        };
        Ok(RunWriter {
            keys: Some(create(FILES[0])?),
            posts: Some(create(FILES[1])?),
            name,
            folder: folder.to_path_buf(),
            bloom: bloom_words(most),
            tmp,
            n: 0,
        })
    }

    fn add(&mut self, keys: &[u32], posts: &[u64]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let (kp, pp) = (self.tmp.join(FILES[0]), self.tmp.join(FILES[1]));
        let (Some(kf), Some(pf)) = (self.keys.as_mut(), self.posts.as_mut()) else {
            return Err(PyError::new("ValueError", "write to closed file"));
        };
        let kb: Vec<u8> = keys.iter().flat_map(|k| k.to_le_bytes()).collect();
        kf.write_all(&kb).map_err(|e| os(&e, &kp))?;
        let pb: Vec<u8> = posts.iter().flat_map(|p| p.to_le_bytes()).collect();
        pf.write_all(&pb).map_err(|e| os(&e, &pp))?;
        bloom_add(&mut self.bloom, keys);
        self.n += keys.len() as u64;
        Ok(())
    }

    /// Its files in place: (name, entries, bytes), or None (nothing in it: no run).
    fn finish(&mut self) -> Result<Option<(String, u64, u64)>> {
        for (f, name) in [(self.keys.take(), FILES[0]), (self.posts.take(), FILES[1])] {
            let p = self.tmp.join(name);
            if let Some(f) = f {
                let file = f.into_inner().map_err(|e| os(e.error(), &p))?;
                file.sync_all().map_err(|e| os(&e, &p))?;
            }
        }
        if self.n == 0 {
            let _ = fs::remove_dir_all(&self.tmp);
            return Ok(None);
        }
        let bp = self.tmp.join(FILES[2]);
        let bytes: Vec<u8> = self.bloom.iter().flat_map(|w| w.to_le_bytes()).collect();
        fs::write(&bp, bytes).map_err(|e| os(&e, &bp))?;
        let mut size = 0;
        for f in FILES {
            let p = self.tmp.join(f);
            size += fs::metadata(&p).map_err(|e| os(&e, &p))?.len();
        }
        let dest = self.folder.join("runs").join(&self.name);
        fs::rename(&self.tmp, &dest).map_err(|e| os(&e, &self.tmp))?;
        Ok(Some((self.name.clone(), self.n, size)))
    }

    fn drop_files(&mut self) {
        self.keys = None;
        self.posts = None;
        let _ = fs::remove_dir_all(&self.tmp);
    }
}

/// A run's three files, checked as np.memmap checks them (an empty file, or one that isn't whole
/// elements, is a ValueError).
fn run_files(dir: &Path) -> Result<([File; 3], [u64; 3])> {
    let open = |i: usize| -> Result<(File, u64)> {
        let p = dir.join(FILES[i]);
        let f = File::open(&p).map_err(|e| os(&e, &p))?;
        let len = f.metadata().map_err(|e| os(&e, &p))?.len();
        let width = if i == 0 { 4 } else { 8 };
        if len == 0 {
            return Err(PyError::new("ValueError", "cannot mmap an empty file"));
        }
        if len % width != 0 {
            return Err(PyError::new(
                "ValueError",
                "Size of available data is not a multiple of the data-type size.",
            ));
        }
        Ok((f, len / width))
    };
    let (k, kn) = open(0)?;
    let (p, pn) = open(1)?;
    let (b, bn) = open(2)?;
    Ok(([k, p, b], [kn, pn, bn]))
}

/// A run open for lookups.
struct Run {
    keys: File,
    posts: File,
    bloom: File,
    path: PathBuf,
    /// Entries (keys).
    n: u64,
    /// Posts.
    np: u64,
    /// Bloom blocks (`len(words) // 8`).
    nblocks: u64,
    /// Every SPARSE-th key.
    sparse: Vec<u32>,
}

impl Run {
    fn open(dir: &Path) -> Result<Run> {
        let ([keys, posts, bloom], [n, np, nwords]) = run_files(dir)?;
        let kp = dir.join(FILES[0]);
        let mut sparse = Vec::with_capacity(n.div_ceil(SPARSE) as usize);
        let mut b = [0u8; 4];
        for i in 0..n.div_ceil(SPARSE) {
            read_at(&keys, &mut b, i * SPARSE * 4).map_err(|e| os(&e, &kp))?;
            sparse.push(u32::from_le_bytes(b));
        }
        Ok(Run {
            keys,
            posts,
            bloom,
            path: dir.to_path_buf(),
            n,
            np,
            nblocks: nwords / 8,
            sparse,
        })
    }

    fn err(&self, e: &std::io::Error) -> PyError {
        os(e, &self.path)
    }

    /// `np.searchsorted(keys, key, "right" if right else "left")`.
    fn search(&self, key: u32, right: bool) -> Result<u64> {
        let before = |k: u32| if right { k <= key } else { k < key };
        let j = self.sparse.partition_point(|&k| before(k)) as u64;
        if j == 0 {
            return Ok(0);
        }
        let (from, to) = ((j - 1) * SPARSE + 1, (j * SPARSE).min(self.n));
        if from >= to {
            return Ok(from.min(self.n));
        }
        let mut buf = vec![0u8; ((to - from) * 4) as usize];
        read_at(&self.keys, &mut buf, from * 4).map_err(|e| self.err(&e))?;
        Ok(from + u32s(&buf).take_while(|&k| before(k)).count() as u64)
    }

    /// prints.py's `look` on this run: (doc, their frame, our frame, hash) of every entry with one of
    /// the hashes (the Bloom filter first).
    fn look(&self, h: &[u32], t: &[u32], out: &mut Vec<[i64; 4]>) -> Result<()> {
        let mut block = [0u8; 64];
        for (q, &key) in h.iter().enumerate() {
            if self.nblocks == 0 {
                return Err(PyError::new(
                    "IndexError",
                    "index 0 is out of bounds for axis 0 with size 0",
                ));
            }
            let (b, bits) = locate(key, self.nblocks);
            read_at(&self.bloom, &mut block, b * 64).map_err(|e| self.err(&e))?;
            let words: Vec<u64> = u64s(&block).collect();
            if !in_block(&words, &bits) {
                continue; // new sound turned away here
            }
            let (lo, hi) = (self.search(key, false)?, self.search(key, true)?);
            if hi <= lo {
                continue;
            }
            if hi > self.np {
                return Err(PyError::new("IndexError", "index out of bounds"));
            }
            let ours = t
                .get(q)
                .copied()
                .ok_or_else(|| PyError::new("IndexError", "index out of bounds"))?;
            let mut buf = vec![0u8; ((hi - lo) * 8) as usize];
            read_at(&self.posts, &mut buf, lo * 8).map_err(|e| self.err(&e))?;
            out.extend(u64s(&buf).map(|p| {
                [
                    (p >> 32) as i64,
                    (p & 0xffff_ffff) as i64,
                    i64::from(ours),
                    i64::from(key),
                ]
            }));
        }
        Ok(())
    }
}

/// A run read from start to end (merging).
struct RunReader {
    keys: BufReader<File>,
    posts: BufReader<File>,
    path: PathBuf,
    n: u64,
    read: u64,
}

impl RunReader {
    fn open(dir: &Path) -> Result<RunReader> {
        let ([keys, posts, _], [n, _, _]) = run_files(dir)?;
        Ok(RunReader {
            keys: BufReader::with_capacity(1 << 16, keys),
            posts: BufReader::with_capacity(1 << 17, posts),
            path: dir.to_path_buf(),
            n,
            read: 0,
        })
    }

    fn next(&mut self) -> Result<Option<(u32, u64)>> {
        if self.read >= self.n {
            return Ok(None);
        }
        let (mut k, mut p) = ([0u8; 4], [0u8; 8]);
        self.keys
            .read_exact(&mut k)
            .map_err(|e| os(&e, &self.path))?;
        self.posts
            .read_exact(&mut p)
            .map_err(|e| os(&e, &self.path))?;
        self.read += 1;
        Ok(Some((u32::from_le_bytes(k), u64::from_le_bytes(p))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    h: u32,
    d: u32,
    t: u32,
}

fn entries(raw: &[u8]) -> Vec<Entry> {
    raw.chunks_exact(ENTRY)
        .map(|c| {
            let w = |i: usize| u32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
            Entry {
                h: w(0),
                d: w(4),
                t: w(8),
            }
        })
        .collect()
}

/// What the index holds in memory (prints.py's `self.lock` guards the same).
struct Inner {
    con: Option<Conn>,
    /// name -> the run, open.
    runs: HashMap<String, Arc<Run>>,
    /// (log bytes read, its entries sorted by hash).
    log: (i64, Arc<Vec<Entry>>),
}

enum Step {
    Merge(i64, Vec<String>),
    Vacuum(Vec<String>),
}

/// `Prints`: the landmark index of one catalogue, shared by every pytts process on it.
pub struct Prints {
    pub dir: PathBuf,
    inner: Mutex<Inner>,
    /// Set by close(): a merge under way stops at its next slice.
    pub stopping: AtomicBool,
}

/// `_db()` on what the lock guards: the connection, opened (and the folder made, the layout checked)
/// on first use.
fn conn<'a>(con: &'a mut Option<Conn>, p: &Prints) -> Result<&'a Conn> {
    if con.is_none() {
        *con = Some(p.open_db()?);
    }
    con.as_ref().ok_or_else(|| {
        PyError::new(
            "sqlite3.ProgrammingError",
            "Cannot operate on a closed database.",
        )
    })
}

fn forget_in(con: &Conn, ids: &[i64]) -> Result<()> {
    let mut dead = 0i64;
    for part in ids.chunks(500) {
        let q = vec!["?"; part.len()].join(",");
        let params: Vec<Py> = part.iter().map(|&i| int(i)).collect();
        let row = con.first(
            &format!("SELECT COALESCE(SUM(entries), 0) FROM docs WHERE media_id IN ({q})"),
            &params,
        )?;
        dead += row.and_then(|r| r.values.first().map(as_i64)).unwrap_or(0);
        con.execute(
            &format!("DELETE FROM docs WHERE media_id IN ({q})"),
            &params,
        )?;
    }
    if dead != 0 {
        con.execute(
            "INSERT INTO meta(key, value) VALUES ('dead', ?) ON CONFLICT(key) DO UPDATE SET \
             value = CAST(value AS INTEGER) + excluded.value",
            &[int(dead)],
        )?;
    }
    Ok(())
}

/// `int(self._meta(key, "0") or 0)`.
fn meta_int(con: &Conn, key: &str) -> Result<i64> {
    let v = con
        .first("SELECT value FROM meta WHERE key = ?", &[s(key)])?
        .and_then(|r| r.values.into_iter().next())
        .unwrap_or_else(|| s("0"));
    match v {
        Py::Str(t) if !t.is_empty() => pycompat::int_from_str(&t)
            .map(|n| n.to_i64().unwrap_or(0))
            .map_err(|m| PyError::new("ValueError", m)),
        Py::Str(_) | Py::None => Ok(0),
        other => Ok(as_i64(&other)),
    }
}

fn names(rows: &[fusion_catalogue::sql::Row]) -> Vec<String> {
    rows.iter()
        .map(|r| r.values.first().map(Py::to_str).unwrap_or_default())
        .collect()
}

impl Prints {
    /// `Prints(folder)`: nothing is opened until it's used.
    pub fn new(dir: impl Into<PathBuf>) -> Prints {
        Prints {
            dir: dir.into(),
            inner: Mutex::new(Inner {
                con: None,
                runs: HashMap::new(),
                log: (-1, Arc::new(Vec::new())),
            }),
            stopping: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stop_asked(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// The folders, index.db, its tables and its layout: an index printed another way is started over.
    fn open_db(&self) -> Result<Conn> {
        fs::create_dir_all(&self.dir).map_err(|e| os(&e, &self.dir))?;
        mkdir(&self.dir.join("runs"))?;
        // 2.10's prints (another kind): no use now
        let name = self
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let old = self.dir.with_file_name(format!("{name}.db"));
        for p in [
            old.clone(),
            old.with_file_name(format!("{name}.db-wal")),
            old.with_file_name(format!("{name}.db-shm")),
        ] {
            let _ = fs::remove_file(p);
        }
        let con = Conn::open(&self.dir.join("index.db").to_string_lossy(), 60.0, false)?;
        con.execute("PRAGMA journal_mode=WAL", &[])?;
        con.execute(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT)",
            &[],
        )?;
        let row = con.first("SELECT value FROM meta WHERE key = 'layout'", &[])?;
        if row.is_some_and(|r| r.values.first() != Some(&s(LAYOUT))) {
            // printed another way: from scratch
            let _w = FileLock::take(&self.dir, "write", true)?;
            let _m = FileLock::take(&self.dir, "merge", true)?;
            for t in ["docs", "runs"] {
                con.execute(&format!("DROP TABLE IF EXISTS {t}"), &[])?;
            }
            con.execute("DELETE FROM meta", &[])?;
            let _ = fs::remove_dir_all(self.dir.join("runs"));
            mkdir(&self.dir.join("runs"))?;
            let _ = fs::remove_file(self.dir.join("log.bin"));
        }
        con.executescript(SCHEMA)?;
        con.execute(
            "INSERT INTO meta(key, value) VALUES ('layout', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[s(LAYOUT)],
        )?;
        con.commit()?;
        Ok(con)
    }

    fn ensure(&self) -> Result<()> {
        let mut g = self.lock();
        conn(&mut g.con, self).map(|_| ())
    }

    /// `close()`: a merge under way stops at its next slice; the connection and the open runs go.
    pub fn close(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let mut g = self.lock();
        g.con = None;
        g.runs.clear();
        g.log = (-1, Arc::new(Vec::new()));
    }

    // ------------------------------------------------------------------ recordings
    pub fn has(&self, media_id: i64) -> Result<bool> {
        let mut g = self.lock();
        Ok(conn(&mut g.con, self)?
            .first("SELECT 1 FROM docs WHERE media_id = ?", &[int(media_id)])?
            .is_some())
    }

    /// `get(media_id)`: {doc, content_key, seconds, entries, made}, or None.
    pub fn get(&self, media_id: i64) -> Result<Option<Dict>> {
        let mut g = self.lock();
        let row = conn(&mut g.con, self)?.first(
            "SELECT doc, content_key, seconds, entries, made FROM docs WHERE media_id = ?",
            &[int(media_id)],
        )?;
        Ok(row.map(|r| {
            let mut d = Dict::new();
            for (k, v) in ["doc", "content_key", "seconds", "entries", "made"]
                .iter()
                .zip(r.values)
            {
                d.insert(s(k), v);
            }
            d
        }))
    }

    pub fn ids(&self) -> Result<Vec<i64>> {
        let mut g = self.lock();
        let rows = conn(&mut g.con, self)?.all("SELECT media_id FROM docs", &[])?;
        Ok(rows
            .iter()
            .map(|r| r.values.first().map_or(0, as_i64))
            .collect())
    }

    pub fn count(&self) -> Result<i64> {
        let mut g = self.lock();
        let row = conn(&mut g.con, self)?.first("SELECT COUNT(*) FROM docs", &[])?;
        Ok(row.and_then(|r| r.values.first().map(as_i64)).unwrap_or(0))
    }

    /// `forget(media_ids)`: no longer found (their entries go when their runs are next merged).
    pub fn forget(&self, media_ids: &[i64]) -> Result<()> {
        if media_ids.is_empty() {
            return Ok(());
        }
        let mut g = self.lock();
        let con = conn(&mut g.con, self)?;
        forget_in(con, media_ids)?;
        con.commit()
    }

    /// `save(media_id, content_key, made)`: a recording's print in the index (one it had before is
    /// forgotten); its entries. A full log becomes a run here; merging runs is compact()'s.
    pub fn save(&self, media_id: i64, content_key: &Py, made: &crate::Print) -> Result<usize> {
        let doc = {
            let mut g = self.lock();
            let con = conn(&mut g.con, self)?;
            forget_in(con, &[media_id])?;
            let done = con.execute(
                "INSERT INTO docs(media_id, content_key, seconds, entries, made) VALUES (?, ?, ?, ?, ?)",
                &[int(media_id), content_key.clone(), Py::Float(made.seconds), int(made.h.len() as i64), Py::Float(now())],
            )?;
            con.commit()?;
            done.lastrowid
        };
        if !made.h.is_empty() {
            if made.t.len() != made.h.len() {
                return Err(PyError::new(
                    "ValueError",
                    "hashes and frames differ in length",
                ));
            }
            let mut bytes = Vec::with_capacity(made.h.len() * ENTRY);
            for (h, t) in made.h.iter().zip(&made.t) {
                bytes.extend(h.to_le_bytes());
                bytes.extend((doc as u32).to_le_bytes());
                bytes.extend(t.to_le_bytes());
            }
            let _w = FileLock::take(&self.dir, "write", true)?;
            let path = self.dir.join("log.bin");
            let mut f = OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
                .map_err(|e| os(&e, &path))?;
            f.write_all(&bytes)
                .and_then(|()| f.flush())
                .and_then(|()| f.sync_all())
                .map_err(|e| os(&e, &path))?;
            drop(f);
            if fs::metadata(&path).map_err(|e| os(&e, &path))?.len() >= FLUSH_AT * ENTRY as u64 {
                self.flush_log()?;
            }
        }
        Ok(made.h.len())
    }

    // ------------------------------------------------------------------ runs
    /// `_register`: a run written (made) and the ones it replaces (gone) unlisted in one step.
    fn register(
        &self,
        made: Option<(String, u64, u64)>,
        level: i64,
        gone: &[String],
    ) -> Result<()> {
        {
            let mut g = self.lock();
            let Inner { con, runs, .. } = &mut *g;
            let con = conn(con, self)?;
            if let Some((name, n, size)) = &made {
                con.execute(
                    "INSERT INTO runs(name, level, entries, bytes, made) VALUES (?, ?, ?, ?, ?)",
                    &[
                        s(name),
                        int(level),
                        int(*n as i64),
                        int(*size as i64),
                        Py::Float(now()),
                    ],
                )?;
            }
            let rows: Vec<Vec<Py>> = gone.iter().map(|g| vec![s(g)]).collect();
            con.executemany("DELETE FROM runs WHERE name = ?", &rows)?;
            con.commit()?;
            for g in gone {
                runs.remove(g);
            }
        }
        for g in gone {
            let _ = fs::remove_dir_all(self.dir.join("runs").join(g));
        }
        Ok(())
    }

    /// `_flush`: the log as a run (the write lock held).
    fn flush_log(&self) -> Result<()> {
        let runs = self.dir.join("runs");
        if let Ok(rd) = fs::read_dir(&runs) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".flush") {
                    let _ = fs::remove_dir_all(e.path()); // a flush that didn't finish
                }
            }
        }
        let path = self.dir.join("log.bin");
        let Ok(raw) = fs::read(&path) else {
            return Ok(());
        };
        let whole = raw.len() - raw.len() % ENTRY;
        if whole > 0 {
            let mut e = entries(&raw[..whole]);
            e.sort_by_key(|x| x.h);
            let mut w = RunWriter::new(&self.dir, e.len() as u64, "flush")?;
            let keys: Vec<u32> = e.iter().map(|x| x.h).collect();
            let posts: Vec<u64> = e
                .iter()
                .map(|x| (u64::from(x.d) << 32) | u64::from(x.t))
                .collect();
            let done = w
                .add(&keys, &posts)
                .and_then(|()| w.finish())
                .and_then(|made| self.register(made, 0, &[]));
            if let Err(err) = done {
                w.drop_files();
                return Err(err);
            }
        }
        fs::remove_file(&path).map_err(|e| os(&e, &path))?;
        self.lock().log = (-1, Arc::new(Vec::new()));
        Ok(())
    }

    /// `_live`: the docs the index still has.
    fn live(&self) -> Result<HashSet<u32>> {
        let mut g = self.lock();
        let rows = conn(&mut g.con, self)?.all("SELECT doc FROM docs", &[])?;
        Ok(rows
            .iter()
            .map(|r| r.values.first().map_or(0, as_i64) as u32)
            .collect())
    }

    /// `_rewrite(names, level)`: runs merged into one, forgotten recordings' entries left out; equal
    /// hashes keep the order of the runs given, then their order in their run (a stable sort of the
    /// runs one after another, as the original's slices give). Read as streams, so memory stays small
    /// however large the runs.
    fn rewrite(&self, names: &[String], level: i64) -> Result<()> {
        let mut readers = names
            .iter()
            .map(|n| RunReader::open(&self.dir.join("runs").join(n)))
            .collect::<Result<Vec<_>>>()?;
        let total: u64 = readers.iter().map(|r| r.n).sum();
        let live = self.live()?;
        let mut w = RunWriter::new(&self.dir, total, "merge")?;
        let done = self
            .merge(&mut readers, &live, &mut w)
            .and_then(|()| w.finish());
        let made = match done {
            Ok(made) => made,
            Err(e) => {
                w.drop_files();
                return Err(e);
            }
        };
        drop(readers);
        self.register(made, level, names)
    }

    fn merge(
        &self,
        readers: &mut [RunReader],
        live: &HashSet<u32>,
        w: &mut RunWriter,
    ) -> Result<()> {
        const BATCH: usize = 1 << 16;
        if self.stop_asked() {
            return Err(stopped());
        }
        let mut heads = readers
            .iter_mut()
            .map(RunReader::next)
            .collect::<Result<Vec<_>>>()?;
        let (mut keys, mut posts) = (Vec::with_capacity(BATCH), Vec::with_capacity(BATCH));
        let mut since = 0;
        loop {
            let mut best: Option<(usize, u32)> = None;
            for (i, head) in heads.iter().enumerate() {
                if let Some((k, _)) = head
                    && best.is_none_or(|(_, b)| *k < b)
                {
                    best = Some((i, *k));
                }
            }
            let Some((i, _)) = best else {
                break;
            };
            if let Some((k, p)) = heads[i].take()
                && live.contains(&((p >> 32) as u32))
            {
                keys.push(k);
                posts.push(p);
            }
            heads[i] = readers[i].next()?;
            if keys.len() >= BATCH {
                w.add(&keys, &posts)?;
                keys.clear();
                posts.clear();
            }
            since += 1;
            if since >= CHUNK {
                since = 0;
                if self.stop_asked() {
                    return Err(stopped());
                }
            }
        }
        w.add(&keys, &posts)
    }

    /// `due()`: runs waiting to be merged (or forgotten entries to clear).
    pub fn due(&self) -> Result<bool> {
        Ok(self.next_step()?.is_some())
    }

    fn next_step(&self) -> Result<Option<Step>> {
        let (rows, dead) = {
            let mut g = self.lock();
            let con = conn(&mut g.con, self)?;
            let rows = con.all(
                "SELECT name, level, entries FROM runs ORDER BY level, name",
                &[],
            )?;
            (rows, meta_int(con, "dead")?)
        };
        let rows: Vec<(String, i64, i64)> = rows
            .iter()
            .map(|r| {
                let v = |i: usize| r.values.get(i).cloned().unwrap_or(Py::None);
                (v(0).to_str(), as_i64(&v(1)), as_i64(&v(2)))
            })
            .collect();
        let mut by: BTreeMap<i64, Vec<(String, i64)>> = BTreeMap::new();
        for (name, level, n) in &rows {
            by.entry(*level).or_default().push((name.clone(), *n));
        }
        for (level, runs) in &by {
            let group = &runs[..runs.len().min(MERGE)];
            if group.len() >= MERGE && group.iter().map(|g| g.1).sum::<i64>() <= MAX_RUN {
                return Ok(Some(Step::Merge(
                    level + 1,
                    group.iter().map(|g| g.0.clone()).collect(),
                )));
            }
        }
        let held: i64 = rows.iter().map(|r| r.2).sum();
        if dead != 0 && held >= VACUUM_MIN && dead as f64 >= VACUUM * held as f64 {
            return Ok(Some(Step::Vacuum(rows.into_iter().map(|r| r.0).collect())));
        }
        Ok(None)
    }

    /// `compact(wait)`: runs merged as due, one process at a time (another merging already: false,
    /// unless `wait`). Stops between slices when the index is closed (a [`stopped`] error).
    pub fn compact(&self, wait: bool) -> Result<bool> {
        self.ensure()?;
        let lk = FileLock::take(&self.dir, "merge", wait)?;
        if !lk.got {
            return Ok(false);
        }
        let runs = self.dir.join("runs");
        let list = |p: &Path| -> Result<Vec<fs::DirEntry>> {
            fs::read_dir(p)
                .and_then(|rd| rd.collect::<std::io::Result<Vec<_>>>())
                .map_err(|e| os(&e, p))
        };
        for e in list(&runs)? {
            if e.file_name().to_string_lossy().ends_with(".merge") {
                let _ = fs::remove_dir_all(e.path()); // a merge that didn't finish
            }
        }
        let listed: HashSet<String> = {
            let mut g = self.lock();
            names(&conn(&mut g.con, self)?.all("SELECT name FROM runs", &[])?)
                .into_iter()
                .collect()
        };
        for e in list(&runs)? {
            // files no run lists (a run written by a process that stopped before listing it)
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.is_dir() && !name.contains('.') && !listed.contains(&name) {
                let age = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map_or(0.0, |d| now() - d.as_secs_f64());
                if age > 600.0 {
                    let _ = fs::remove_dir_all(&p);
                }
            }
        }
        while !self.stop_asked() {
            match self.next_step()? {
                None => break,
                Some(Step::Merge(level, names)) => self.rewrite(&names, level)?,
                Some(Step::Vacuum(names)) => {
                    let levels: HashMap<String, i64> = {
                        let mut g = self.lock();
                        let rows =
                            conn(&mut g.con, self)?.all("SELECT name, level FROM runs", &[])?;
                        rows.iter()
                            .map(|r| {
                                (
                                    r.values.first().map(Py::to_str).unwrap_or_default(),
                                    r.values.get(1).map_or(0, as_i64),
                                )
                            })
                            .collect()
                    };
                    for name in &names {
                        if self.stop_asked() {
                            return Err(stopped());
                        }
                        self.rewrite(
                            std::slice::from_ref(name),
                            levels.get(name).copied().unwrap_or(0),
                        )?;
                    }
                    let mut g = self.lock();
                    let con = conn(&mut g.con, self)?;
                    con.execute("DELETE FROM meta WHERE key = 'dead'", &[])?;
                    con.commit()?;
                }
            }
        }
        Ok(true)
    }

    /// `flush()`: what's in the log into a run now, and runs merged as due.
    pub fn flush(&self) -> Result<()> {
        self.ensure()?;
        {
            let _w = FileLock::take(&self.dir, "write", true)?;
            self.flush_log()?;
        }
        self.compact(true).map(|_| ())
    }

    fn open_runs(&self) -> Result<Vec<Arc<Run>>> {
        let mut g = self.lock();
        let Inner { con, runs, .. } = &mut *g;
        let listed = names(&conn(con, self)?.all("SELECT name FROM runs ORDER BY name", &[])?);
        let mut out = Vec::new();
        for name in &listed {
            let run = match runs.get(name) {
                Some(r) => r.clone(),
                None => match Run::open(&self.dir.join("runs").join(name)) {
                    Ok(r) => {
                        let r = Arc::new(r);
                        runs.insert(name.clone(), r.clone());
                        r
                    }
                    Err(_) => continue, // merged away just now
                },
            };
            out.push(run);
        }
        runs.retain(|name, _| listed.contains(name));
        Ok(out)
    }

    fn log_entries(&self) -> Result<Option<Arc<Vec<Entry>>>> {
        let path = self.dir.join("log.bin");
        let Ok(meta) = fs::metadata(&path) else {
            return Ok(None);
        };
        let size = meta.len() - meta.len() % ENTRY as u64;
        let mut g = self.lock();
        if g.log.0 != size as i64 {
            let mut raw = Vec::with_capacity(size as usize);
            File::open(&path)
                .and_then(|f| f.take(size).read_to_end(&mut raw))
                .map_err(|e| os(&e, &path))?;
            if raw.len() % ENTRY != 0 {
                return Err(PyError::new(
                    "ValueError",
                    "buffer size must be a multiple of element size",
                ));
            }
            let mut e = entries(&raw);
            e.sort_by_key(|x| x.h);
            g.log = (size as i64, Arc::new(e));
        }
        Ok(Some(g.log.1.clone()))
    }

    // ------------------------------------------------------------------ finding
    /// `hits(h, t)`: every stored entry with one of these hashes, as (doc, their frame, our frame); an
    /// entry seen twice (in the log and in the run it was just flushed to) counts once.
    pub fn hits(&self, h: &[u32], t: &[u32]) -> Result<Vec<(i64, i64, i64)>> {
        self.ensure()?;
        let mut parts: Vec<Vec<[i64; 4]>> = Vec::new();
        for run in self.open_runs()? {
            let mut got = Vec::new();
            run.look(h, t, &mut got)?;
            if !got.is_empty() {
                parts.push(got);
            }
        }
        if let Some(log) = self.log_entries()? {
            let mut got = Vec::new();
            for (q, &key) in h.iter().enumerate() {
                let lo = log.partition_point(|e| e.h < key);
                let hi = log.partition_point(|e| e.h <= key);
                if hi > lo {
                    let ours = t
                        .get(q)
                        .copied()
                        .ok_or_else(|| PyError::new("IndexError", "index out of bounds"))?;
                    got.extend(log[lo..hi].iter().map(|e| {
                        [
                            i64::from(e.d),
                            i64::from(e.t),
                            i64::from(ours),
                            i64::from(key),
                        ]
                    }));
                }
            }
            if !got.is_empty() {
                parts.push(got);
            }
        }
        let several = parts.len() > 1;
        let mut all = parts.concat();
        if several {
            all.sort_unstable();
            all.dedup();
        }
        Ok(all.into_iter().map(|[d, a, b, _]| (d, a, b)).collect())
    }

    /// `{doc: media_id}` of these docs.
    pub(crate) fn media_of(&self, docs: &[i64]) -> Result<HashMap<i64, i64>> {
        let list: Vec<String> = docs.iter().map(i64::to_string).collect();
        let mut g = self.lock();
        let rows = conn(&mut g.con, self)?.all(
            &format!(
                "SELECT doc, media_id FROM docs WHERE doc IN ({})",
                list.join(",")
            ),
            &[],
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r.values.first().map_or(0, as_i64),
                    r.values.get(1).map_or(0, as_i64),
                )
            })
            .collect())
    }

    /// `stats()`: recordings, hours, entries, runs, in_runs, pending, forgotten and bytes.
    pub fn stats(&self) -> Result<Dict> {
        let (docs, runs, dead) = {
            let mut g = self.lock();
            let con = conn(&mut g.con, self)?;
            let docs = con.first(
                "SELECT COUNT(*), COALESCE(SUM(entries), 0), COALESCE(SUM(seconds), 0) FROM docs",
                &[],
            )?;
            let runs = con.first(
                "SELECT COUNT(*), COALESCE(SUM(entries), 0), COALESCE(SUM(bytes), 0) FROM runs",
                &[],
            )?;
            (
                docs.map(|r| r.values).unwrap_or_default(),
                runs.map(|r| r.values).unwrap_or_default(),
                meta_int(con, "dead")?,
            )
        };
        let v = |row: &[Py], i: usize| row.get(i).cloned().unwrap_or(Py::Int(0.into()));
        let pending =
            fs::metadata(self.dir.join("log.bin")).map_or(0, |m| m.len() / ENTRY as u64) as i64;
        let secs = match v(&docs, 2) {
            Py::Float(x) => x,
            other => as_i64(&other) as f64,
        };
        let mut d = Dict::new();
        d.insert(s("recordings"), v(&docs, 0));
        d.insert(
            s("hours"),
            Py::Float(pycompat::round_float(secs / 3600.0, 1)),
        );
        d.insert(s("entries"), v(&docs, 1));
        d.insert(s("runs"), v(&runs, 0));
        d.insert(s("in_runs"), v(&runs, 1));
        d.insert(s("pending"), int(pending));
        d.insert(s("forgotten"), int(dead));
        d.insert(
            s("bytes"),
            int(as_i64(&v(&runs, 2)) + pending * ENTRY as i64),
        );
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Print;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .or_else(|| std::env::var_os("TMPDIR"))
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("prints-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn print_of(seed: u32, n: usize) -> Print {
        let h = (0..n as u32).map(|i| (i + seed) << 4).collect();
        let t = (0..n as u32).map(|i| i * 3).collect();
        Print {
            h,
            t,
            seconds: n as f64 / 6.0,
        }
    }

    #[test]
    fn saved_prints_are_found_in_the_log_and_in_runs() {
        let d = scratch("save");
        let p = Prints::new(d.join("cat.prints"));
        assert_eq!(p.save(7, &s("k7"), &print_of(1, 300)).unwrap(), 300);
        assert!(p.has(7).unwrap() && !p.has(8).unwrap());
        assert_eq!(
            p.get(7).unwrap().unwrap().get_str("content_key"),
            Some(&s("k7"))
        );
        let q = print_of(1, 300);
        let hits = p.hits(&q.h, &q.t).unwrap();
        assert_eq!(hits.len(), 300);
        assert!(hits.iter().all(|(doc, a, b)| *doc == 1 && a == b));
        // the log as a run: the same hits, from the run
        p.flush().unwrap();
        assert!(!d.join("cat.prints/log.bin").exists());
        let mut again = p.hits(&q.h, &q.t).unwrap();
        again.sort_unstable();
        let mut hits = hits;
        hits.sort_unstable();
        assert_eq!(again, hits);
        let st = p.stats().unwrap();
        assert_eq!(st.get_str("runs"), Some(&int(1)));
        assert_eq!(st.get_str("in_runs"), Some(&int(300)));
        // saved again: the old entries are forgotten
        p.save(7, &Py::None, &print_of(5000, 10)).unwrap();
        assert_eq!(p.count().unwrap(), 1);
        assert_eq!(p.stats().unwrap().get_str("forgotten"), Some(&int(300)));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn runs_merge_in_fours_without_what_was_forgotten() {
        let d = scratch("merge");
        let p = Prints::new(d.join("cat.prints"));
        for i in 0..4 {
            p.save(i + 1, &Py::None, &print_of(i as u32 * 1000, 200))
                .unwrap();
            p.flush().unwrap();
        }
        // the fourth flush merged the four level-0 runs into one at level 1
        let st = p.stats().unwrap();
        assert_eq!(st.get_str("runs"), Some(&int(1)));
        assert_eq!(st.get_str("in_runs"), Some(&int(800)));
        p.forget(&[2]).unwrap();
        assert_eq!(p.stats().unwrap().get_str("forgotten"), Some(&int(200)));
        for i in 4..8 {
            p.save(i + 1, &Py::None, &print_of(i as u32 * 1000, 200))
                .unwrap();
            p.flush().unwrap();
        }
        let st = p.stats().unwrap();
        assert_eq!(st.get_str("runs"), Some(&int(2)));
        assert!(!p.due().unwrap());
        // a forgotten recording's entries stay in its run until that's rewritten (find leaves them out)
        let q = print_of(1000, 200);
        assert_eq!(p.hits(&q.h, &q.t).unwrap().len(), 200);
        assert!(p.media_of(&[2]).unwrap().is_empty());
        let first = {
            let mut g = p.lock();
            names(
                &conn(&mut g.con, &p)
                    .unwrap()
                    .all("SELECT name FROM runs ORDER BY name", &[])
                    .unwrap(),
            )
        };
        p.rewrite(&first[..1], 1).unwrap();
        assert!(p.hits(&q.h, &q.t).unwrap().is_empty());
        let q = print_of(3000, 200);
        assert_eq!(p.hits(&q.h, &q.t).unwrap().len(), 200);
        assert_eq!(p.stats().unwrap().get_str("in_runs"), Some(&int(1400)));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_merge_keeps_equal_hashes_in_run_order() {
        let d = scratch("order");
        let p = Prints::new(d.join("cat.prints"));
        p.ensure().unwrap();
        let mut made = Vec::new();
        for r in 0..4u64 {
            let mut w = RunWriter::new(&p.dir, 3, "flush").unwrap();
            w.add(
                &[5, 5, 9],
                &[
                    (1 << 32) | (r * 10),
                    (1 << 32) | (r * 10 + 1),
                    (1 << 32) | r,
                ],
            )
            .unwrap();
            made.push(w.finish().unwrap().unwrap());
            p.register(made.last().cloned(), 0, &[]).unwrap();
        }
        p.save(1, &Py::None, &Print::default()).unwrap();
        // doc 1 must be live for its entries to stay: save gave media 1 doc 1
        assert!(p.compact(true).unwrap());
        let mut g = p.lock();
        let listed = names(
            &conn(&mut g.con, &p)
                .unwrap()
                .all("SELECT name FROM runs", &[])
                .unwrap(),
        );
        drop(g);
        assert_eq!(listed.len(), 1);
        let dir = p.dir.join("runs").join(&listed[0]);
        let keys: Vec<u32> = u32s(&fs::read(dir.join(FILES[0])).unwrap()).collect();
        let posts: Vec<u64> = u64s(&fs::read(dir.join(FILES[1])).unwrap()).collect();
        assert_eq!(keys, vec![5, 5, 5, 5, 5, 5, 5, 5, 9, 9, 9, 9]);
        let low: Vec<u64> = posts.iter().map(|p| p & 0xffff_ffff).collect();
        assert_eq!(low, vec![0, 1, 10, 11, 20, 21, 30, 31, 0, 1, 2, 3]);
        let bloom: Vec<u64> = u64s(&fs::read(dir.join(FILES[2])).unwrap()).collect();
        assert_eq!(bloom, crate::bloom_build(&keys));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_closed_index_stops_merging() {
        let d = scratch("stop");
        let p = Prints::new(d.join("cat.prints"));
        p.ensure().unwrap();
        p.stopping.store(true, Ordering::SeqCst);
        let mut w = RunWriter::new(&p.dir, 1, "merge").unwrap();
        let err = p.merge(&mut [], &HashSet::new(), &mut w).unwrap_err();
        assert_eq!(err.kind, "Stopped");
        w.drop_files();
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn another_layout_is_started_over() {
        let d = scratch("layout");
        let dir = d.join("cat.prints");
        fs::create_dir_all(&dir).unwrap();
        let con = Conn::open(&dir.join("index.db").to_string_lossy(), 5.0, false).unwrap();
        con.execute("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT)", &[])
            .unwrap();
        con.execute("INSERT INTO meta VALUES ('layout', 'landmarks-1')", &[])
            .unwrap();
        con.execute("CREATE TABLE docs (doc INTEGER, media_id INTEGER)", &[])
            .unwrap();
        con.commit().unwrap();
        drop(con);
        fs::write(dir.join("log.bin"), [0u8; 24]).unwrap();
        let p = Prints::new(&dir);
        assert_eq!(p.count().unwrap(), 0);
        assert!(!dir.join("log.bin").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn searching_a_run_is_numpys_searchsorted() {
        let d = scratch("search");
        let p = Prints::new(d.join("cat.prints"));
        p.ensure().unwrap();
        let keys: Vec<u32> = (0..5000u32).map(|i| i / 3 * 2).collect();
        let posts: Vec<u64> = (0..5000u64).collect();
        let mut w = RunWriter::new(&p.dir, keys.len() as u64, "flush").unwrap();
        w.add(&keys, &posts).unwrap();
        let (name, _, _) = w.finish().unwrap().unwrap();
        let run = Run::open(&p.dir.join("runs").join(name)).unwrap();
        for key in [
            0u32, 1, 2, 682, 683, 1364, 1365, 2000, 3332, 3333, 3334, 9999,
        ] {
            let left = keys.partition_point(|&k| k < key) as u64;
            let right = keys.partition_point(|&k| k <= key) as u64;
            assert_eq!(
                (
                    run.search(key, false).unwrap(),
                    run.search(key, true).unwrap()
                ),
                (left, right),
                "{key}"
            );
        }
        let _ = fs::remove_dir_all(&d);
    }
}
