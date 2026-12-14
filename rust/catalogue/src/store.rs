//! pytts/store.py: the catalogue, one SQLite file in WAL mode holding every file's metadata, result,
//! timed transcript (with its full-text index), speakers and voiceprints, runs and vitals.
//!
//! [`Store`] is the original's class, synchronous: each method takes the connection for as long
//! as the Python's awaits ran on it one after another, and runs the same statements in the same
//! order, so transactions, triggers and errors come out the same.

use std::panic::Location;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fusion_config::path::PurePath;
use fusion_config::{Env, PyError, Result};
use pycompat::{Dict, Py};

use crate::clock;
use crate::schema;
use crate::sql::{Conn, Done, Params, Row, dicts};

/// A dict literal: `dict!{"a" => v, ...}`.
#[macro_export]
macro_rules! dict {
    ($($k:expr => $v:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut d = pycompat::Dict::new();
        $(d.insert(pycompat::Py::Str($k.to_string()), $v);)*
        d
    }};
}

pub fn int(i: i64) -> Py {
    Py::Int(i.into())
}

pub fn text(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub fn opt_text(s: Option<&str>) -> Py {
    s.map_or(Py::None, text)
}

pub fn opt_int(i: Option<i64>) -> Py {
    i.map_or(Py::None, int)
}

/// `d[key]` of a row dict (None when the column isn't there, which the original's SQL rules out).
pub fn at<'a>(d: &'a Dict, key: &str) -> &'a Py {
    d.get_str(key).unwrap_or(&Py::None)
}

/// An int column's value.
pub fn as_i64(v: &Py) -> Option<i64> {
    match v {
        Py::Int(i) => num_traits::ToPrimitive::to_i64(i),
        Py::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

/// `_j(v)`: `json.dumps(v, ensure_ascii=False, default=str)`, None for None.
pub fn j(v: &Py) -> Result<Py> {
    if matches!(v, Py::None) {
        return Ok(Py::None);
    }
    pycompat::json_dumps(v, false)
        .map(Py::Str)
        .map_err(|e| PyError::parse(&e, "TypeError"))
}

/// `json.loads(text)`.
pub fn loads(v: &Py) -> Result<Py> {
    match v {
        Py::Str(s) => pycompat::json_loads(s).map_err(|e| {
            let msg = e.split_once(": ").map_or(e.as_str(), |(_, m)| m);
            PyError::new("json.decoder.JSONDecodeError", msg)
        }),
        Py::Bytes(b) => loads(&Py::Str(String::from_utf8_lossy(b).into_owned())),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "the JSON object must be str, bytes or bytearray, not {}",
                other.type_name()
            ),
        )),
    }
}

/// `media_date`: when a recording was made, as best known: its own date tag, else the file's birth
/// or modified time.
pub fn media_date(created: &Py, birthtime: &Py, mtime_ns: &Py) -> Result<Option<f64>> {
    let mut when = fusion_config::filters::parse_media_date(created);
    if when.is_none() && birthtime.truthy() {
        when = match fusion_config::py::float(birthtime)? {
            Py::Float(f) => Some(f),
            _ => None,
        };
    }
    if when.is_none() && mtime_ns.truthy() {
        when = Some(fusion_config::py::true_div_float(mtime_ns, 1e9)?);
    }
    Ok(when)
}

/// `is_busy(e)`: SQLite's "database is locked".
pub fn is_busy(message: &str) -> bool {
    let s = pycompat::lower(message);
    s.contains("database is locked")
        || s.contains("database table is locked")
        || s.contains("sqlite_busy")
}

/// `busy_ms()`: how long a connection waits for another's write (PYTTS_BUSY_MS, at least 50 ms).
pub fn busy_ms() -> i64 {
    let raw = fusion_config::brand::var("BUSY_MS").unwrap_or_default();
    if raw.is_empty() {
        return 60_000;
    }
    match pycompat::int_from_str(&raw) {
        Ok(n) => num_traits::ToPrimitive::to_i64(&n)
            .unwrap_or(i64::MAX)
            .max(50),
        Err(_) => 60_000,
    }
}

/// LONG_WRITE: seconds a write may hold the catalogue unremarked (PYTTS_LONG_WRITE, 20).
fn long_write() -> f64 {
    fusion_config::brand::var("LONG_WRITE")
        .filter(|v| !v.is_empty())
        .and_then(|v| pycompat::float_from_str(&v).ok())
        .unwrap_or(20.0)
}

/// `_fts_query`: plain words as an FTS5 query (each word prefix-matched); FTS syntax kept as it is.
pub fn fts_query(q: &str) -> String {
    let q = pycompat::strip(q);
    if ["\"", " OR ", " AND ", " NOT ", "NEAR("]
        .iter()
        .any(|op| q.contains(op))
    {
        return q.to_string();
    }
    let spaced = q.replace('\'', " ");
    let words: Vec<String> = pycompat::split_words(&spaced)
        .iter()
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if words.is_empty() {
        "\"\"".into()
    } else {
        words.join(" ")
    }
}

/// `_Watched`: the connection, with the start of the write transaction it holds (one held longer
/// than LONG_WRITE is reported), writes tried again when refused at once, and a write refused as
/// "database is locked" let go of at once.
pub struct Db {
    pub conn: Conn,
    name: String,
    since: Option<(Instant, String)>,
    /// `id(self)`: what HOLDING knows this connection by.
    key: u64,
}

/// `_HOLDING`: the write transactions open in this process: (connection, since, where it began,
/// the catalogue file's name).
static HOLDING: Mutex<Vec<(u64, Instant, String, String)>> = Mutex::new(Vec::new());
static DB_KEYS: AtomicU64 = AtomicU64::new(1);

/// `who_writes(path, me)`: who holds the catalogue's write lock, as far as this process can tell:
/// one of its own connections (and where that write began), else another process.
pub fn who_writes(path: Option<&str>, me: Option<u64>) -> String {
    let now = Instant::now();
    let mut held = HOLDING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    held.sort_by_key(|h| h.1);
    for (key, since, from, name) in held {
        if me == Some(key) {
            continue;
        }
        if path.is_none_or(|p| PurePath::new(p).name() == name) {
            let from = from.split(" <- ").next().unwrap_or_default().to_string();
            let held_for = now.duration_since(since).as_secs_f64();
            return format!("this Fusion process ({from}, for {held_for:.0} s)");
        }
    }
    "another process using it (a transcription run, a Fusion command, or the other Fusion server)"
        .into()
}

const DML: [&str; 4] = ["INSERT", "UPDATE", "DELETE", "REPLACE"];

fn head(sql: &str, n: usize) -> String {
    pycompat::strip(sql)
        .chars()
        .take(n)
        .collect::<String>()
        .to_uppercase()
}

impl Db {
    fn note(&mut self, sql: &str, at: &Location<'_>) {
        let w = head(sql, 7);
        if self.since.is_none() && DML.iter().any(|k| w.starts_with(k)) {
            let (now, from) = (Instant::now(), format!("{}:{}", at.file(), at.line()));
            HOLDING.lock().unwrap_or_else(|e| e.into_inner()).push((
                self.key,
                now,
                from.clone(),
                self.name.clone(),
            ));
            self.since = Some((now, from));
        }
    }

    /// What [`who_writes`] knows this connection by.
    pub fn key(&self) -> u64 {
        self.key
    }

    fn end(&mut self) {
        HOLDING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|h| h.0 != self.key);
        if let Some((since, from)) = self.since.take() {
            let held = since.elapsed().as_secs_f64();
            if held > long_write() {
                eprintln!(
                    "fusion: a write held the catalogue ({}) for {held:.0} s, from {from}; other \
                     connections and pytts processes wait to write meanwhile",
                    self.name
                );
            }
        }
    }

    fn writes(sql: &str) -> bool {
        let w = head(sql, 7);
        DML.iter().any(|k| w.starts_with(k)) || head(sql, 4) == "WITH"
    }

    /// One try of a write; a "database is locked" leaves no transaction open behind it.
    fn guarded<T>(&self, f: &dyn Fn(&Conn) -> Result<T>) -> Result<T> {
        let out = f(&self.conn);
        if let Err(e) = &out
            && e.kind == "sqlite3.OperationalError"
            && is_busy(&e.message)
            && self.conn.in_transaction()
        {
            let _ = self.conn.rollback();
        }
        out
    }

    /// `_Again`: a write refused at once as "database is locked" (this connection still reading an
    /// older state) is tried again shortly, up to pytts's wait.
    fn again<T>(&self, sql: &str, f: &dyn Fn(&Conn) -> Result<T>) -> Result<T> {
        if !Self::writes(sql) {
            return self.guarded(f);
        }
        let start = Instant::now();
        let wait = busy_ms() as f64 / 1000.0;
        let quick = (wait / 2.0).min(1.0);
        let mut delay = 0.02;
        loop {
            let t = Instant::now();
            match self.guarded(f) {
                Err(e)
                    if e.kind == "sqlite3.OperationalError"
                        && is_busy(&e.message)
                        && t.elapsed().as_secs_f64() <= quick
                        && start.elapsed().as_secs_f64() <= wait =>
                {
                    std::thread::sleep(Duration::from_secs_f64(delay));
                    delay = (delay * 2.0_f64).min(0.5);
                }
                other => return other,
            }
        }
    }

    #[track_caller]
    pub fn execute(&mut self, sql: &str, params: &[Py]) -> Result<Done> {
        self.note(sql, Location::caller());
        self.again(sql, &|c| c.execute(sql, params))
    }

    #[track_caller]
    pub fn execute_named(&mut self, sql: &str, params: &[(&str, Py)]) -> Result<Done> {
        self.note(sql, Location::caller());
        self.again(sql, &|c| {
            c.run(sql, Params::Named(params), Some(0)).map(|(_, d)| d)
        })
    }

    #[track_caller]
    pub fn executemany(&mut self, sql: &str, rows: &[Vec<Py>]) -> Result<Done> {
        self.note(sql, Location::caller());
        let sql_owned = sql.to_string();
        self.again(sql, &|c| c.executemany(&sql_owned, rows))
    }

    /// `first`: the first row, read in one go.
    pub fn first(&self, sql: &str, params: &[Py]) -> Result<Option<Row>> {
        self.conn.first(sql, params)
    }

    /// `execute_fetchall`.
    pub fn all(&self, sql: &str, params: &[Py]) -> Result<Vec<Row>> {
        self.conn.all(sql, params)
    }

    pub fn executescript(&mut self, script: &str) -> Result<()> {
        let out = self.conn.executescript(script);
        self.end();
        out
    }

    pub fn commit(&mut self) -> Result<()> {
        self.conn.commit()?;
        self.end();
        Ok(())
    }

    pub fn rollback(&mut self) -> Result<()> {
        self.conn.rollback()?;
        self.end();
        Ok(())
    }

    /// `_one`: `dict(row)` of the first row, or None.
    pub fn one(&self, sql: &str, params: &[Py]) -> Result<Option<Dict>> {
        Ok(self.first(sql, params)?.map(|r| r.dict()))
    }

    /// `_all`: `[dict(r) for r in rows]`.
    pub fn dicts(&self, sql: &str, params: &[Py]) -> Result<Vec<Dict>> {
        Ok(dicts(self.all(sql, params)?))
    }
}

static IDS: AtomicU64 = AtomicU64::new(1);

/// The catalogue.
pub struct Store {
    /// `self.path`: the file, `~` expanded.
    pub path: String,
    db: Mutex<Option<Db>>,
    fts: AtomicBool,
    side: Mutex<Option<Arc<Store>>>,
    /// The merge the last `rename_voice` made (to offer undo).
    pub last_merge: Mutex<Option<i64>>,
    /// `id(store)`: what upkeep keys its work by.
    pub id: u64,
}

/// sys.argv as a run records it (the process's own, unless set).
static ARGV: Mutex<Option<Vec<String>>> = Mutex::new(None);

pub fn set_argv(argv: Option<Vec<String>>) {
    *ARGV.lock().unwrap_or_else(|e| e.into_inner()) = argv;
}

fn argv() -> Vec<String> {
    ARGV.lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| std::env::args().collect())
}

fn hostname() -> String {
    #[cfg(unix)]
    {
        nix::unistd::gethostname()
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    // (socket.gethostname() there: the DNS host name, not COMPUTERNAME's NetBIOS one)
    #[cfg(not(unix))]
    {
        fusion_config::win::hostname().unwrap_or_default()
    }
}

impl Store {
    /// `Store(path)`: not open yet.
    pub fn new(path: &str) -> Result<Store> {
        let p = PurePath::new(path).expanduser(&Env::only(&["HOME"]))?;
        Ok(Store {
            path: p.to_string(),
            db: Mutex::new(None),
            fts: AtomicBool::new(true),
            side: Mutex::new(None),
            last_merge: Mutex::new(None),
            id: IDS.fetch_add(1, Ordering::Relaxed),
        })
    }

    pub fn fts(&self) -> bool {
        self.fts.load(Ordering::Relaxed)
    }

    /// The connection, for a method's statements.
    pub fn lock(&self) -> Result<MutexGuard<'_, Option<Db>>> {
        Ok(self.db.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Runs `f` on the open connection: AttributeError when the store is closed.
    pub fn with<T>(&self, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
        let mut g = self.lock()?;
        let db = g.as_mut().ok_or_else(|| {
            PyError::new(
                "AttributeError",
                "'NoneType' object has no attribute 'first'",
            )
        })?;
        f(db)
    }

    /// The connection's key for [`who_writes`] (None when closed).
    pub fn db_key(&self) -> Option<u64> {
        self.lock().ok().and_then(|g| g.as_ref().map(Db::key))
    }

    pub fn is_open(&self) -> bool {
        self.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// `open()`: the file made or brought up to date (tables, the columns newer pytts added, the
    /// full-text index, the revision triggers, `pytts_re`).
    pub fn open(self) -> Result<Store> {
        let p = PurePath::new(&self.path);
        let parent = p.parent().to_string();
        std::fs::create_dir_all(&parent).map_err(|e| fusion_config::path::os_error(&e, &parent))?;
        let wait = busy_ms();
        let conn = Conn::open(&self.path, wait as f64 / 1000.0, false)?;
        let mut db = Db {
            conn,
            name: p.name().to_string(),
            since: None,
            key: DB_KEYS.fetch_add(1, Ordering::Relaxed),
        };
        for pragma in [
            "journal_mode=WAL".to_string(),
            "synchronous=NORMAL".into(),
            "foreign_keys=ON".into(),
            format!("busy_timeout={wait}"),
        ] {
            db.execute(&format!("PRAGMA {pragma}"), &[])?;
        }
        db.executescript(schema::SCHEMA)?;
        for (table, column, decl) in schema::COLUMNS {
            let have = db.all(&format!("PRAGMA table_info({table})"), &[])?;
            if !have.iter().any(|r| r.values.get(1) == Some(&text(column))) {
                db.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"),
                    &[],
                )?;
            }
        }
        fill_dates(&mut db)?;
        db.execute(
            "CREATE INDEX IF NOT EXISTS media_dated ON media(dated)",
            &[],
        )?;
        db.execute(
            "CREATE INDEX IF NOT EXISTS media_audio ON media(audio_key)",
            &[],
        )?;
        if db.executescript(schema::FTS).is_err() {
            self.fts.store(false, Ordering::Relaxed);
        }
        if db
            .one(
                "SELECT 1 FROM sqlite_master WHERE name = 'segments_vocab'",
                &[],
            )?
            .is_some()
        {
            let _ = db.execute("DROP TABLE segments_vocab", &[]);
        }
        if db
            .one("SELECT 1 FROM meta WHERE key = 'revision'", &[])?
            .is_none()
        {
            db.execute(
                "INSERT OR IGNORE INTO meta(key, value) VALUES ('revision', '0')",
                &[],
            )?;
        }
        db.executescript(schema::REVISION)?;
        if db
            .one(&format!("SELECT 1 {} LIMIT 1", schema::CLASS_MISSING), &[])?
            .is_some()
        {
            db.execute(schema::CLASS_FILL, &[])?;
        }
        // failed rows whose failure is the file's own (can't be decoded, 0 bytes) are invalid sources (ADR-104)
        if db.one(&crate::invalid::pending_sql(), &[])?.is_some() {
            db.execute(&crate::invalid::reclassify_sql(), &[])?;
        }
        crate::pyre::register(&db.conn.raw).map_err(crate::sql::error)?;
        if db
            .one("SELECT 1 FROM meta WHERE key = 'schema'", &[])?
            .is_none()
        {
            db.execute(
                "INSERT OR IGNORE INTO meta(key, value) VALUES ('schema', ?)",
                &[text(&schema::SCHEMA_VERSION.to_string())],
            )?;
        }
        db.commit()?;
        *self.lock()? = Some(db);
        Ok(self)
    }

    /// `side()`: a second connection to the same catalogue, for upkeep.
    pub fn side(&self) -> Result<Arc<Store>> {
        let mut g = self.side.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.as_ref() {
            return Ok(s.clone());
        }
        let s = Arc::new(Store::new(&self.path)?.open()?);
        *g = Some(s.clone());
        Ok(s)
    }

    /// `close()`: upkeep let finish (a little while), the second connection closed, then this one.
    pub fn close(&self) -> Result<()> {
        crate::upkeep::settle(self, 5.0);
        let side = self.side.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(s) = side {
            s.close()?;
        }
        let mut g = self.lock()?;
        if let Some(db) = g.as_mut() {
            db.commit()?;
            db.end();
        }
        *g = None;
        Ok(())
    }

    // ------------------------------------------------------------------------------------ runs
    pub fn begin_run(&self, settings: &Py) -> Result<i64> {
        self.with(|db| {
            let started = clock::time();
            let argv = Py::List(argv().iter().map(|a| text(a)).collect());
            let params = [
                Py::Float(started),
                text(&hostname()),
                j(&argv)?,
                j(settings)?,
            ];
            let done = db.execute(
                "INSERT INTO runs(started, host, argv, settings) VALUES (?, ?, ?, ?)",
                &params,
            )?;
            db.commit()?;
            Ok(done.lastrowid)
        })
    }

    pub fn end_run(&self, run_id: &Py, summary: &Py) -> Result<()> {
        self.with(|db| {
            let params = [Py::Float(clock::time()), j(summary)?, run_id.clone()];
            db.execute(
                "UPDATE runs SET finished = ?, summary = ? WHERE id = ?",
                &params,
            )?;
            db.commit()
        })
    }

    pub fn add_vitals(&self, run_id: &Py, data: &Py) -> Result<()> {
        self.with(|db| {
            let params = [run_id.clone(), Py::Float(clock::time()), j(data)?];
            db.execute(
                "INSERT INTO vitals(run_id, t, data) VALUES (?, ?, ?)",
                &params,
            )?;
            db.commit()
        })
    }

    // ---------------------------------------------------------------------------- media, results
    /// `done`: this exact file (path, size, mtime) with a finished result, if any.
    pub fn done(&self, path: &Py, size: &Py, mtime_ns: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT m.id, r.kind, r.status, r.language FROM media m JOIN results r ON r.media_id = m.id \
                 WHERE m.path = ? AND m.size = ? AND m.mtime_ns = ? AND r.kind IN ('ok', 'no speech')",
                &[path.clone(), size.clone(), mtime_ns.clone()],
            )
        })
    }

    /// `voices_only`: this exact file, catalogued with its voices but not transcribed.
    pub fn voices_only(&self, path: &Py, size: &Py, mtime_ns: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT m.id FROM media m JOIN results r ON r.media_id = m.id \
                 WHERE m.path = ? AND m.size = ? AND m.mtime_ns = ? AND r.kind = 'voices'",
                &[path.clone(), size.clone(), mtime_ns.clone()],
            )
        })
    }

    /// `same_audio`: another path holding the same bytes, done.
    pub fn same_audio(&self, key: &Py, path: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT m.id, m.path, m.name, r.kind FROM media m JOIN results r ON r.media_id = m.id \
                 WHERE m.content_key = ? AND m.path != ? AND r.kind IN ('ok', 'no speech') \
                 ORDER BY r.kind = 'ok' DESC, r.reused_from IS NULL DESC, m.id LIMIT 1",
                &[key.clone(), path.clone()],
            )
        })
    }

    /// `same_sound`: another file whose sound decodes to the same samples, done.
    pub fn same_sound(&self, audio_key: &Py, path: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT m.id, m.path, m.name, r.kind FROM media m JOIN results r ON r.media_id = m.id \
                 WHERE m.audio_key = ? AND m.path != ? AND r.kind IN ('ok', 'no speech') \
                 ORDER BY r.kind = 'ok' DESC, r.reused_from IS NULL DESC, m.id LIMIT 1",
                &[audio_key.clone(), path.clone()],
            )
        })
    }

    /// `reuse_transcription`: the same recording done as another file becomes this one's: lines,
    /// speakers (voices and voiceprints), turns, mood tags and scores, AI notes and what you gave
    /// it, in one transaction; what this file has of its own stays. The lines copied.
    pub fn reuse_transcription(&self, src: i64, dst: i64, audio_key: &Py) -> Result<i64> {
        self.with(|db| {
            let r = db
                .one("SELECT * FROM results WHERE media_id = ?", &[int(src)])?
                .ok_or_else(|| PyError::new("LookupError", format!("#{src} has nothing to reuse")))?;
            let none_yet = |db: &Db, table: &str| -> Result<bool> {
                Ok(db
                    .one(&format!("SELECT 1 FROM {table} WHERE media_id = ? LIMIT 1"), &[int(dst)])?
                    .is_none())
            };
            db.execute("DELETE FROM segments WHERE media_id = ?", &[int(dst)])?;
            db.execute(
                "INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) \
                 SELECT ?, idx, t0, t1, speaker, language, text, translation FROM segments \
                 WHERE media_id = ? ORDER BY idx",
                &[int(dst), int(src)],
            )?;
            db.execute("DELETE FROM speakers WHERE media_id = ?", &[int(dst)])?;
            for sp in db.dicts(
                "SELECT id, label, seconds, turns, centroid, model, voice_id, grouped FROM speakers \
                 WHERE media_id = ? ORDER BY id",
                &[int(src)],
            )? {
                let params: Vec<Py> = std::iter::once(int(dst))
                    .chain(
                        ["label", "seconds", "turns", "centroid", "model", "voice_id", "grouped"]
                            .iter()
                            .map(|k| at(&sp, k).clone()),
                    )
                    .collect();
                let done = db.execute(
                    "INSERT INTO speakers(media_id, label, seconds, turns, centroid, model, voice_id, \
                     grouped) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    &params,
                )?;
                db.execute(
                    "INSERT INTO windows(speaker_id, t0, t1, emb) SELECT ?, t0, t1, emb FROM windows \
                     WHERE speaker_id = ? ORDER BY id",
                    &[int(done.lastrowid), at(&sp, "id").clone()],
                )?;
            }
            db.execute("DELETE FROM turns WHERE media_id = ?", &[int(dst)])?;
            db.execute(
                "INSERT INTO turns(media_id, label, t0, t1) SELECT ?, label, t0, t1 FROM turns \
                 WHERE media_id = ? ORDER BY t0",
                &[int(dst), int(src)],
            )?;
            for (table, cols) in [
                ("line_tags", "idx, emotion, events, lang, method, digest"),
                ("line_scores", "idx, sentiment, method, digest"),
            ] {
                db.execute(&format!("DELETE FROM {table} WHERE media_id = ?"), &[int(dst)])?;
                db.execute(
                    &format!(
                        "INSERT INTO {table}(media_id, {cols}) SELECT ?, {cols} FROM {table} WHERE media_id = ?"
                    ),
                    &[int(dst), int(src)],
                )?;
            }
            if none_yet(db, "ai_docs")? {
                db.execute(
                    "INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created, \
                     voice) SELECT ?, kind, title, workflow, prompt, model, content, meta, created, voice \
                     FROM ai_docs WHERE media_id = ? ORDER BY id",
                    &[int(dst), int(src)],
                )?;
            }
            if none_yet(db, "notes")? {
                db.execute(
                    "INSERT INTO notes(media_id, idx, t, text, created, updated) SELECT ?, idx, t, text, \
                     created, updated FROM notes WHERE media_id = ? ORDER BY id",
                    &[int(dst), int(src)],
                )?;
            }
            if none_yet(db, "field_values")? {
                db.execute(
                    "INSERT INTO field_values(media_id, field_id, value, updated) SELECT ?, field_id, value, \
                     updated FROM field_values WHERE media_id = ?",
                    &[int(dst), int(src)],
                )?;
            }
            let theirs = |c: &str| format!("(SELECT {c} FROM media WHERE id = :src)");
            let sets: Vec<String> = ["title", "description", "notes", "chapters", "descriptive", "access", "date_set"]
                .iter()
                .map(|c| format!("{c} = COALESCE({c}, {})", theirs(c)))
                .collect();
            let sql = format!(
                "UPDATE media SET {}, dated = COALESCE(date_set, {}, dated), audio_key = COALESCE(:key, \
                 audio_key, {}), extra_at = NULL WHERE id = :dst",
                sets.join(", "),
                theirs("date_set"),
                theirs("audio_key")
            );
            db.execute_named(
                &sql,
                &[("src", int(src)), ("dst", int(dst)), ("key", audio_key.clone())],
            )?;
            let mut params: Vec<Py> = [
                "kind", "language", "urdu_share", "probe_hits", "model", "quality", "speech", "restore",
                "transcript", "translation", "voice_model", "edited", "names_at",
            ]
            .iter()
            .map(|k| at(&r, k).clone())
            .collect();
            params.extend([int(src), Py::Float(clock::time()), int(dst)]);
            db.execute(
                "UPDATE results SET kind = ?, language = ?, urdu_share = ?, probe_hits = ?, model = ?, \
                 quality = ?, speech = ?, restore = ?, transcript = ?, translation = ?, voice_model = ?, \
                 edited = ?, names_at = ?, reused_from = ?, updated = ? WHERE media_id = ?",
                &params,
            )?;
            db.commit()?;
            let n = db.one(
                "SELECT COUNT(*) AS n FROM segments WHERE media_id = ?",
                &[int(dst)],
            )?;
            Ok(n.and_then(|n| as_i64(at(&n, "n"))).unwrap_or(0))
        })
    }

    pub fn set_audio_key(&self, media_id: &Py, audio_key: &Py) -> Result<()> {
        self.with(|db| {
            db.execute(
                "UPDATE media SET audio_key = ? WHERE id = ?",
                &[audio_key.clone(), media_id.clone()],
            )?;
            db.commit()
        })
    }

    pub fn media_id(&self, path: &Py) -> Result<Option<i64>> {
        self.with(|db| {
            Ok(db
                .one(
                    "SELECT id FROM media WHERE path = ?",
                    std::slice::from_ref(path),
                )?
                .and_then(|r| as_i64(at(&r, "id"))))
        })
    }

    /// `upsert_media(path, fs, info, key, probe, archive, audio_key)`: what's known of a file, new
    /// values over old ones (a date you set wins over the file's). Its id.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_media(
        &self,
        path: &PurePath,
        fs: &Dict,
        info: &Dict,
        key: &Py,
        probe: &Py,
        archive: &Py,
        audio_key: &Py,
    ) -> Result<i64> {
        self.with(|db| {
            let now = clock::time();
            let get = |d: &Dict, k: &str| d.get_str(k).cloned().unwrap_or(Py::None);
            let channels = match get(info, "channels") {
                Py::None => Py::None,
                v => Py::Str(v.to_str()),
            };
            let ext = pycompat::lower(path.suffix());
            let mut vals: Vec<(&str, Py)> = vec![
                ("path", text(&path.to_string())),
                ("name", text(path.name())),
                ("ext", text(ext.trim_start_matches('.'))),
                ("dir", text(&path.parent().to_string())),
                ("size", get(fs, "size")),
                ("mtime_ns", get(fs, "mtime_ns")),
                ("ctime_ns", get(fs, "ctime_ns")),
                ("birthtime", get(fs, "birthtime")),
                ("content_key", key.clone()),
                ("duration", get(info, "duration")),
                ("format_name", get(info, "format_name")),
                ("codec", get(info, "codec")),
                ("sample_rate", get(info, "sample_rate")),
                ("channels", channels),
                ("bit_rate", get(info, "bit_rate")),
                ("has_video", int(i64::from(get(info, "has_video").truthy()))),
                ("created", get(info, "created")),
                ("tags", j(&get(info, "tags"))?),
                ("probe", j(probe)?),
                ("archive", j(archive)?),
            ];
            let dated = media_date(&get(info, "created"), &get(fs, "birthtime"), &get(fs, "mtime_ns"))?;
            vals.push(("dated", dated.map_or(Py::None, Py::Float)));
            vals.push(("updated", Py::Float(now)));
            vals.push(("audio_key", audio_key.clone()));
            let cols: Vec<&str> = vals.iter().map(|(c, _)| *c).collect();
            let sets: Vec<String> = cols
                .iter()
                .filter(|c| **c != "path")
                .map(|c| {
                    if *c == "dated" {
                        format!("{c} = COALESCE(media.date_set, excluded.{c}, media.{c})")
                    } else {
                        format!("{c} = COALESCE(excluded.{c}, media.{c})")
                    }
                })
                .collect();
            let sql = format!(
                "INSERT INTO media({}, first_seen) VALUES ({}, ?) ON CONFLICT(path) DO UPDATE SET {}",
                cols.join(", "),
                vec!["?"; cols.len()].join(", "),
                sets.join(", ")
            );
            let mut params: Vec<Py> = vals.into_iter().map(|(_, v)| v).collect();
            params.push(Py::Float(now));
            db.execute(&sql, &params)?;
            let row = db.one("SELECT id FROM media WHERE path = ?", &[text(&path.to_string())])?;
            db.commit()?;
            row.and_then(|r| as_i64(at(&r, "id")))
                .ok_or_else(|| PyError::new("TypeError", "'NoneType' object is not subscriptable"))
        })
    }

    /// `save_result(media_id, run_id, **fields)`.
    pub fn save_result(&self, media_id: &Py, run_id: &Py, fields: &Dict) -> Result<()> {
        for arg in ["media_id", "run_id"] {
            if fields.get_str(arg).is_some() {
                return Err(PyError::new(
                    "TypeError",
                    format!("Store.save_result() got multiple values for argument '{arg}'"),
                ));
            }
        }
        self.with(|db| {
            let mut data = Dict::new();
            for (k, v) in fields.iter() {
                let name = k.str_value().unwrap_or("");
                let v = if schema::JSON_FIELDS.contains(&name) {
                    j(v)?
                } else {
                    v.clone()
                };
                data.insert(k.clone(), v);
            }
            data.insert(text("media_id"), media_id.clone());
            data.insert(text("run_id"), run_id.clone());
            data.insert(text("updated"), Py::Float(clock::time()));
            let cols: Vec<String> = data.iter().map(|(k, _)| k.to_str()).collect();
            let sets: Vec<String> = cols
                .iter()
                .filter(|c| *c != "media_id")
                .map(|c| format!("{c} = excluded.{c}"))
                .collect();
            let sql = format!(
                "INSERT INTO results({}) VALUES ({}) ON CONFLICT(media_id) DO UPDATE SET {}",
                cols.join(", "),
                vec!["?"; cols.len()].join(", "),
                sets.join(", ")
            );
            let params: Vec<Py> = data.iter().map(|(_, v)| v.clone()).collect();
            db.execute(&sql, &params)?;
            db.commit()
        })
    }

    /// `save_segments(media_id, segs, speakers, languages, translations)`: segs as (t0, t1, text).
    pub fn save_segments(
        &self,
        media_id: &Py,
        segs: &[Py],
        speakers: &[Py],
        languages: &[Py],
        translations: Option<&[Py]>,
    ) -> Result<()> {
        self.with(|db| {
            db.execute(
                "DELETE FROM segments WHERE media_id = ?",
                std::slice::from_ref(media_id),
            )?;
            let mut rows = Vec::with_capacity(segs.len());
            for (i, seg) in segs.iter().enumerate() {
                let parts = fusion_config::py::iterate(seg)?;
                if parts.len() != 3 {
                    return Err(PyError::new(
                        "ValueError",
                        if parts.len() < 3 {
                            format!(
                                "not enough values to unpack (expected 3, got {})",
                                parts.len()
                            )
                        } else {
                            "too many values to unpack (expected 3)".to_string()
                        },
                    ));
                }
                let tr = translations
                    .and_then(|t| t.get(i))
                    .cloned()
                    .unwrap_or(Py::None);
                rows.push(vec![
                    media_id.clone(),
                    int(i as i64),
                    parts[0].clone(),
                    parts[1].clone(),
                    speakers.get(i).cloned().unwrap_or(Py::None),
                    languages.get(i).cloned().unwrap_or(Py::None),
                    parts[2].clone(),
                    tr,
                ]);
            }
            db.executemany(
                "INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &rows,
            )?;
            db.commit()
        })
    }

    /// `set_outputs`: the files written next to the recording, just now.
    pub fn set_outputs(&self, media_id: &Py, outputs: &[Py]) -> Result<()> {
        self.with(|db| {
            let params = [
                j(&Py::List(outputs.to_vec()))?,
                Py::Float(clock::time()),
                media_id.clone(),
            ];
            db.execute(
                "UPDATE results SET outputs = ?, outputs_at = ? WHERE media_id = ?",
                &params,
            )?;
            db.commit()
        })
    }

    pub fn save_translation(&self, media_id: &Py, lines: &[String]) -> Result<()> {
        self.with(|db| {
            let rows: Vec<Vec<Py>> = lines
                .iter()
                .enumerate()
                .map(|(i, t)| vec![text(t), media_id.clone(), int(i as i64)])
                .collect();
            db.executemany(
                "UPDATE segments SET translation = ? WHERE media_id = ? AND idx = ?",
                &rows,
            )?;
            let params = [
                text(&lines.join("\n")),
                Py::Float(clock::time()),
                media_id.clone(),
            ];
            db.execute(
                "UPDATE results SET translation = ?, updated = ? WHERE media_id = ?",
                &params,
            )?;
            db.commit()
        })
    }

    pub fn has_voice(&self, media_id: &Py) -> Result<bool> {
        self.with(|db| {
            Ok(db
                .one(
                    "SELECT 1 AS x FROM speakers WHERE media_id = ? LIMIT 1",
                    std::slice::from_ref(media_id),
                )?
                .is_some())
        })
    }

    /// `save_voice(media_id, model, speakers, windows, turns)`: speakers label -> {seconds, turns,
    /// centroid}; windows (t0, t1, label, emb); turns (t0, t1, label).
    pub fn save_voice(
        &self,
        media_id: &Py,
        model: &Py,
        speakers: &Dict,
        windows: &[Py],
        turns: &[Py],
    ) -> Result<()> {
        self.with(|db| {
            db.execute("DELETE FROM speakers WHERE media_id = ?", std::slice::from_ref(media_id))?;
            db.execute("DELETE FROM turns WHERE media_id = ?", std::slice::from_ref(media_id))?;
            let mut ids = Dict::new();
            for (label, sp) in speakers.iter() {
                let Py::Dict(sp) = sp else {
                    return Err(fusion_config::py::attribute_error(sp, "get"));
                };
                let centroid = sp.get_str("centroid").ok_or_else(|| {
                    PyError::new("KeyError", "'centroid'")
                })?;
                let blob = crate::vec::blob_of(centroid)?;
                let get = |k: &str| sp.get_str(k).cloned().unwrap_or(Py::None);
                let done = db.execute(
                    "INSERT INTO speakers(media_id, label, seconds, turns, centroid, model) VALUES (?, ?, ?, ?, ?, ?)",
                    &[media_id.clone(), label.clone(), get("seconds"), get("turns"), Py::Bytes(blob), model.clone()],
                )?;
                ids.insert(label.clone(), int(done.lastrowid));
            }
            let unpack = |v: &Py, n: usize| -> Result<Vec<Py>> {
                let parts = fusion_config::py::iterate(v)?;
                if parts.len() != n {
                    return Err(PyError::new(
                        "ValueError",
                        if parts.len() < n {
                            format!("not enough values to unpack (expected {n}, got {})", parts.len())
                        } else {
                            format!("too many values to unpack (expected {n})")
                        },
                    ));
                }
                Ok(parts)
            };
            let mut rows = Vec::new();
            for w in windows {
                let p = unpack(w, 4)?;
                fusion_config::py::hashable(&p[2])?;
                if let Some(id) = ids.get(&p[2]) {
                    rows.push(vec![id.clone(), p[0].clone(), p[1].clone(), Py::Bytes(crate::vec::blob_of(&p[3])?)]);
                }
            }
            db.executemany("INSERT INTO windows(speaker_id, t0, t1, emb) VALUES (?, ?, ?, ?)", &rows)?;
            // (the turns are read after the windows are written, as the original's list is made)
            let mut turn_rows = Vec::new();
            for t in turns {
                let p = unpack(t, 3)?;
                turn_rows.push(vec![media_id.clone(), p[2].clone(), p[0].clone(), p[1].clone()]);
            }
            db.executemany("INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)", &turn_rows)?;
            db.commit()
        })
    }

    // ------------------------------------------------------------------------------- queries
    pub fn media(&self, path: &Py) -> Result<Option<Dict>> {
        self.with(|db| {
            db.one(
                "SELECT m.*, r.kind, r.status, r.language, r.quality, r.speech, r.restore, r.timings, \
                 r.outputs, r.source, r.voice_model, r.reused_from FROM media m \
                 LEFT JOIN results r ON r.media_id = m.id WHERE m.path = ?",
                std::slice::from_ref(path),
            )
        })
    }

    /// `media_many`: media() for many files in one query each 900: path -> row.
    pub fn media_many(&self, paths: &[Py]) -> Result<Dict> {
        self.with(|db| {
            let mut out = Dict::new();
            for part in paths.chunks(900) {
                let sql = format!(
                    "SELECT m.id, m.path, m.size, m.duration, r.kind, r.voice_model, r.reused_from \
                     FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.path IN ({})",
                    vec!["?"; part.len()].join(",")
                );
                for r in db.dicts(&sql, part)? {
                    out.insert(at(&r, "path").clone(), Py::Dict(r));
                }
            }
            Ok(out)
        })
    }

    pub fn set_voice_model(&self, media_id: &Py, model: &Py) -> Result<()> {
        self.with(|db| {
            let params = [model.clone(), Py::Float(clock::time()), media_id.clone()];
            db.execute(
                "UPDATE results SET voice_model = ?, updated = ? WHERE media_id = ?",
                &params,
            )?;
            db.commit()
        })
    }

    pub fn set_speakers(&self, media_id: &Py, speakers: &[Py]) -> Result<()> {
        self.with(|db| {
            let rows: Vec<Vec<Py>> = speakers
                .iter()
                .enumerate()
                .map(|(i, s)| vec![s.clone(), media_id.clone(), int(i as i64)])
                .collect();
            db.executemany(
                "UPDATE segments SET speaker = ? WHERE media_id = ? AND idx = ?",
                &rows,
            )?;
            db.commit()
        })
    }

    pub fn segments(&self, media_id: &Py) -> Result<Vec<Dict>> {
        self.with(|db| {
            db.dicts(
                "SELECT idx, t0, t1, speaker, language, text, translation FROM segments \
                 WHERE media_id = ? ORDER BY idx",
                std::slice::from_ref(media_id),
            )
        })
    }

    pub fn turns(&self, media_id: &Py, label: &Py) -> Result<Vec<Dict>> {
        self.with(|db| {
            if label.truthy() {
                db.dicts(
                    "SELECT label, t0, t1 FROM turns WHERE media_id = ? AND label = ? ORDER BY t0",
                    &[media_id.clone(), label.clone()],
                )
            } else {
                db.dicts(
                    "SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0",
                    std::slice::from_ref(media_id),
                )
            }
        })
    }

    /// `search(query, language, speaker, path_like, limit)`: lines matching, best first.
    pub fn search(
        &self,
        query: &str,
        language: &Py,
        speaker: &Py,
        path_like: &Py,
        limit: &Py,
    ) -> Result<Vec<Dict>> {
        let fts = self.fts();
        self.with(|db| {
            let mut args: Vec<Py> = Vec::new();
            let base = if fts {
                args.push(text(&fts_query(query)));
                "SELECT m.path, s.idx, s.t0, s.t1, s.speaker, s.language, s.text, s.translation, \
                 v.name AS voice, snippet(segments_fts, -1, '[', ']', '…', 12) AS snippet, bm25(segments_fts) AS score \
                 FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN media m ON m.id = s.media_id \
                 LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                 LEFT JOIN voices v ON v.id = sp.voice_id WHERE segments_fts MATCH ?"
            } else {
                args.push(text(&format!("%{query}%")));
                args.push(text(&format!("%{query}%")));
                "SELECT m.path, s.idx, s.t0, s.t1, s.speaker, s.language, s.text, s.translation, v.name AS voice, \
                 s.text AS snippet, 0 AS score FROM segments s JOIN media m ON m.id = s.media_id \
                 LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                 LEFT JOIN voices v ON v.id = sp.voice_id WHERE (s.text LIKE ? OR s.translation LIKE ?)"
            };
            let mut sql = base.to_string();
            if language.truthy() {
                sql.push_str(" AND s.language = ?");
                args.push(language.clone());
            }
            if speaker.truthy() {
                sql.push_str(" AND (v.name = ? OR s.speaker = ?)");
                args.push(speaker.clone());
                args.push(speaker.clone());
            }
            if path_like.truthy() {
                sql.push_str(" AND m.path LIKE ?");
                args.push(text(&format!("%{}%", path_like.to_str())));
            }
            sql.push_str(" ORDER BY score LIMIT ?");
            args.push(limit.clone());
            db.dicts(&sql, &args)
        })
    }

    pub fn stats(&self) -> Result<Dict> {
        let path = self.path.clone();
        self.with(|db| {
            let mut out = dict! {"db" => text(&path)};
            let mut files: Option<Dict> = None;
            for r in db.all(
                "SELECT COALESCE(r.kind, 'unprocessed'), COUNT(*), SUM(m.duration) FROM media m \
                 LEFT JOIN results r ON r.media_id = m.id GROUP BY 1",
                &[],
            )? {
                let secs = fusion_config::py::or(&r.values[2], &int(0)).clone();
                let hours =
                    pycompat::round_float(fusion_config::py::true_div_float(&secs, 3600.0)?, 2);
                files.get_or_insert_with(Dict::new).insert(
                    r.values[0].clone(),
                    Py::Dict(dict! {"count" => r.values[1].clone(), "hours" => Py::Float(hours)}),
                );
            }
            if let Some(files) = files {
                out.insert(text("files"), Py::Dict(files));
            }
            for (key, sql) in [
                ("segments", "SELECT COUNT(*) FROM segments"),
                ("speakers", "SELECT COUNT(*) FROM speakers"),
                ("voiceprints", "SELECT COUNT(*) FROM windows"),
                ("named voices", "SELECT COUNT(*) FROM voices"),
                ("runs", "SELECT COUNT(*) FROM runs"),
            ] {
                let rows = db.all(sql, &[])?;
                out.insert(text(key), rows[0].values[0].clone());
            }
            let mut langs = Dict::new();
            for r in db.all(
                "SELECT language, COUNT(*) FROM results WHERE language IS NOT NULL GROUP BY 1",
                &[],
            )? {
                langs.insert(r.values[0].clone(), r.values[1].clone());
            }
            out.insert(text("languages"), Py::Dict(langs));
            let size = match std::fs::metadata(&path) {
                Ok(m) => Py::Float(pycompat::round_float(m.len() as f64 / 1e6, 1)),
                Err(_) => int(0),
            };
            out.insert(text("size_mb"), size);
            Ok(out)
        })
    }

    /// `timings(runs)`: seconds per stage summed over transcribed files, their audio hours, and the
    /// last few runs' speed.
    pub fn timings(&self, runs: &Py) -> Result<Dict> {
        self.with(|db| {
            let mut totals: Vec<(String, f64)> = Vec::new();
            let (mut hours, mut files) = (0.0f64, 0i64);
            for r in db.all(
                "SELECT r.timings, m.duration FROM results r JOIN media m ON m.id = r.media_id \
                 WHERE r.kind = 'ok' AND r.timings IS NOT NULL AND m.duration > 0",
                &[],
            )? {
                let t = match loads(&r.values[0]) {
                    Ok(t) => t,
                    Err(e) if e.kind == "json.decoder.JSONDecodeError" => continue,
                    Err(e) => return Err(e),
                };
                let t = if t.truthy() { t } else { Py::Dict(Dict::new()) };
                files += 1;
                hours += fusion_config::py::true_div_float(&r.values[1], 3600.0)?;
                let Py::Dict(t) = t else {
                    return Err(fusion_config::py::attribute_error(&t, "items"));
                };
                for (k, v) in t.iter() {
                    let k = k.to_str();
                    let n = match v {
                        Py::Bool(b) => f64::from(u8::from(*b)),
                        Py::Int(i) => num_traits::ToPrimitive::to_f64(i).unwrap_or(f64::INFINITY),
                        Py::Float(f) => *f,
                        _ => continue,
                    };
                    if k.ends_with("_pieces") {
                        continue;
                    }
                    let key = if k.starts_with("whisper") { "whisper".to_string() } else { k };
                    match totals.iter_mut().find(|(name, _)| *name == key) {
                        Some((_, total)) => *total += n,
                        None => totals.push((key, n)),
                    }
                }
            }
            let mut recent = Vec::new();
            for r in db.all(
                "SELECT started, finished, summary FROM runs WHERE summary IS NOT NULL ORDER BY id DESC LIMIT ?",
                std::slice::from_ref(runs),
            )? {
                let sm = match loads(&r.values[2]) {
                    Ok(t) => t,
                    Err(e) if e.kind == "json.decoder.JSONDecodeError" => continue,
                    Err(e) => return Err(e),
                };
                let sm = if sm.truthy() { sm } else { Py::Dict(Dict::new()) };
                let Py::Dict(sm) = sm else {
                    return Err(fusion_config::py::attribute_error(&sm, "get"));
                };
                let get = |k: &str| sm.get_str(k).cloned().unwrap_or(Py::None);
                recent.push(Py::Dict(dict! {
                    "started" => r.values[0].clone(), "seconds" => get("seconds"),
                    "audio_hours" => get("audio_hours"), "x_realtime" => get("x_realtime"),
                    "gpu_busy_pct" => get("gpu_busy_pct"), "files" => get("files"),
                }));
            }
            let mut stages = Dict::new();
            for (k, v) in totals {
                stages.insert(text(&k), Py::Float(pycompat::round_float(v, 1)));
            }
            Ok(dict! {
                "files" => int(files), "audio_hours" => Py::Float(pycompat::round_float(hours, 3)),
                "stage_seconds" => Py::Dict(stages), "runs" => Py::List(recent),
            })
        })
    }
}

/// `_fill_dates`: media.dated for rows from before it existed (only those a date is found for).
fn fill_dates(db: &mut Db) -> Result<()> {
    let rows = db.all(
        "SELECT id, created, birthtime, mtime_ns FROM media WHERE dated IS NULL LIMIT 200000",
        &[],
    )?;
    let mut found = Vec::new();
    for r in rows {
        if let Some(d) = media_date(&r.values[1], &r.values[2], &r.values[3])? {
            found.push(vec![Py::Float(d), r.values[0].clone()]);
        }
    }
    if !found.is_empty() {
        db.executemany("UPDATE media SET dated = ? WHERE id = ?", &found)?;
    }
    Ok(())
}
