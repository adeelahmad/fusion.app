//! pytts/dbcare.py: the catalogue's health, checked and mended.
//!
//! "database disk image is malformed" is most often a full-text index out of step (rebuilt from what
//! it indexes, losing nothing, while pytts runs), rarely the file itself (`salvage`: everything
//! readable copied row by row into a new file, the damaged one kept aside, pytts stopped).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use fancy_regex::Regex;
use fusion_config::path::{PurePath, os_error, resolve};
use fusion_config::{Env, PyError, Result};
use pycompat::{Dict, Py};

use crate::clock;
use crate::sql::{Conn, Row};
use crate::store::{Store, at, int, text};

/// What a step logs (`log(...)` in the original).
pub type Log<'a> = &'a dyn Fn(&str);

/// `re.search(pattern, s)` of one of the original's own patterns (Python's syntax).
fn found(pattern: &'static str, s: &str) -> bool {
    compiled(pattern).is_some_and(|re| re.is_match(s).unwrap_or(false))
}

/// One of the original's own patterns, compiled once (as Python's `re` caches them).
fn compiled(pattern: &'static str) -> Option<Regex> {
    static CACHE: LazyLock<Mutex<HashMap<&'static str, Option<Regex>>>> =
        LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache
        .entry(pattern)
        .or_insert_with(|| Regex::new(&crate::pyre::translate(pattern)).ok())
        .clone()
}

// "checksum mismatch": FTS5 since 3.46 names an index that fails its integrity-check so (3.45 said "malformed").
const CORRUPT: &str = "(?i)malformed|corrupt|file is not a database|disk image|checksum mismatch";
const SYNCED: &str = "(?i)/(Library/Mobile Documents|Library/CloudStorage|iCloud Drive|Dropbox|Google Drive|\
                      GoogleDrive|OneDrive|SynologyDrive|\\.Qsync|Qsync|Nextcloud|ownCloud|pCloud Drive|Box)(/|$)";

fn os_error_kind(kind: &str) -> bool {
    matches!(
        kind,
        "OSError"
            | "FileNotFoundError"
            | "PermissionError"
            | "NotADirectoryError"
            | "IsADirectoryError"
            | "FileExistsError"
    )
}

const INDEXES: [(&str, bool); 2] = [("segments_fts", true), ("extra_fts", false)];

const NETWORK_FS: [&str; 19] = [
    "nfs",
    "smbfs",
    "cifs",
    "afpfs",
    "webdav",
    "fuse",
    "fuseblk",
    "osxfuse",
    "macfuse",
    "juicefs",
    "sshfs",
    "fuse.juicefs",
    "fuse.rclone",
    "fuse.sshfs",
    "9p",
    "ceph",
    "glusterfs",
    "smb",
    "smb2",
];

/// `is_corrupt(e)`: SQLite's "database disk image is malformed" (or a file that isn't a database).
pub fn is_corrupt(e: &PyError) -> bool {
    let database = matches!(
        e.kind,
        "sqlite3.DatabaseError"
            | "sqlite3.OperationalError"
            | "sqlite3.IntegrityError"
            | "sqlite3.ProgrammingError"
            | "sqlite3.DataError"
            | "sqlite3.InternalError"
            | "sqlite3.NotSupportedError"
    ) || e.kind.rsplit('.').next() == Some("DatabaseError");
    database && found(CORRUPT, &e.message)
}

/// `_fs_type(path)`: the file system's kind as `stat -f -c %T` (GNU) prints it, else what BSD's
/// `stat -f %T` prints, lower case; '' when stat can't be run, fails or takes over 5 seconds.
pub fn fs_type(path: &str) -> Result<String> {
    if path.contains('\0') {
        return Err(PyError::new("ValueError", "embedded null byte"));
    }
    let Some((ok, out)) = stat_out(&["-f", "-c", "%T", path]) else {
        return Ok(String::new());
    };
    let first = pycompat::strip(&out);
    if ok && !first.is_empty() {
        return Ok(pycompat::lower(first));
    }
    Ok(match stat_out(&["-f", "%T", path]) {
        Some((true, out)) => pycompat::lower(pycompat::strip(&out)),
        _ => String::new(),
    })
}

/// `subprocess.run(["stat", *args], capture_output=True, text=True, timeout=5)`: whether it exited
/// with 0, and its output; None where Python raises (no stat, or the timeout: the child is killed).
fn stat_out(args: &[&str]) -> Option<(bool, String)> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new("stat")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut pause = std::time::Duration::from_micros(50);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = Vec::new();
    child.stdout.take()?.read_to_end(&mut out).ok()?;
    Some((status.success(), String::from_utf8_lossy(&out).into_owned()))
}

/// `risky_place(db)`: why the catalogue's folder is a bad place for it, or None.
pub fn risky_place(db: &str) -> Result<Option<String>> {
    let p = PurePath::new(db).expanduser(&Env::only(&["HOME"]))?;
    let resolved = match resolve(&p.to_string()) {
        Ok(r) => r,
        Err(e) if os_error_kind(e.kind) => p.to_string(),
        Err(e) => return Err(e),
    };
    let synced =
        compiled(SYNCED).ok_or_else(|| PyError::new("re.error", "the synced-folder pattern"))?;
    let slashed = if cfg!(windows) {
        resolved.replace('\\', "/")
    } else {
        resolved.clone()
    };
    if let Ok(Some(c)) = synced.captures(&slashed)
        && let Some(m) = c.get(1)
    {
        return Ok(Some(format!(
            "the catalogue is in a synced folder ({}): a program that copies it while Fusion writes damages it. \
             Keep it in a local folder (the default is ~/.config/pytts) and let Fusion's own snapshots copy it \
             (fusion store snapshot).",
            m.as_str()
        )));
    }
    let rp = PurePath::new(&resolved);
    let place = if fusion_config::path::is_dir(&resolved) {
        rp
    } else {
        rp.parent()
    };
    let kind = fs_type(&place.to_string())?;
    if !kind.is_empty()
        && (NETWORK_FS.contains(&kind.as_str())
            || kind.starts_with("fuse")
            || kind.contains("nfs")
            || kind.contains("smb"))
    {
        return Ok(Some(format!(
            "the catalogue is on a network or FUSE file system ({kind}), where SQLite's locking doesn't hold. \
             Keep it on a local disk."
        )));
    }
    Ok(None)
}

/// `_open(db, timeout)`.
fn open(db: &str, timeout: f64) -> Result<Conn> {
    let con = Conn::open(db, timeout, false)?;
    con.execute(
        &format!("PRAGMA busy_timeout={}", (timeout * 1000.0) as i64),
        &[],
    )?;
    Ok(con)
}

/// sqlite3.DatabaseError and its subclasses (what the original's `except sqlite3.DatabaseError` takes).
fn database_error(e: &PyError) -> bool {
    matches!(
        e.kind,
        "sqlite3.DatabaseError"
            | "sqlite3.OperationalError"
            | "sqlite3.IntegrityError"
            | "sqlite3.ProgrammingError"
            | "sqlite3.DataError"
            | "sqlite3.InternalError"
            | "sqlite3.NotSupportedError"
    )
}

fn indexes_here(con: &Conn) -> Result<Vec<&'static str>> {
    let names: Vec<Py> = con
        .all("SELECT name FROM sqlite_master WHERE type = 'table'", &[])?
        .into_iter()
        .map(|r| r.values.into_iter().next().unwrap_or(Py::None))
        .collect();
    Ok(INDEXES
        .iter()
        .filter(|(n, _)| names.contains(&text(n)))
        .map(|(n, _)| *n)
        .collect())
}

/// `_index_check`: None when the index is sound, else what SQLite said (an external content index is
/// checked against its table).
fn index_check(con: &Conn, name: &str) -> Result<Option<String>> {
    let external = INDEXES.iter().any(|(n, e)| *n == name && *e);
    let mut forms = Vec::new();
    if external {
        forms.push(format!(
            "INSERT INTO {name}({name}, rank) VALUES ('integrity-check', 1)"
        ));
    }
    forms.push(format!(
        "INSERT INTO {name}({name}) VALUES ('integrity-check')"
    ));
    let last = forms.len() - 1;
    for (k, sql) in forms.iter().enumerate() {
        match con.execute(sql, &[]).and_then(|_| con.commit()) {
            Ok(()) => return Ok(None),
            Err(e) if database_error(&e) => {
                let _ = con.rollback();
                if k < last && !found(CORRUPT, &e.message) {
                    continue;
                }
                return Ok(Some(e.message));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn list(items: Vec<String>) -> Py {
    Py::List(items.into_iter().map(Py::Str).collect())
}

/// `check(db, thorough)`: {db, bytes, place, file: 'ok' or [problems], indexes: {name: 'ok' or
/// problem}, checked, ok, only_indexes}.
pub fn check(db: &str, thorough: bool) -> Result<Dict> {
    let db = PurePath::new(db)
        .expanduser(&Env::only(&["HOME"]))?
        .to_string();
    let meta = std::fs::metadata(&db);
    let exists = meta.is_ok();
    let mut out = crate::dict! {
        "db" => text(&db),
        "bytes" => int(meta.as_ref().map_or(0, |m| m.len() as i64)),
        "place" => risky_place(&db)?.map_or(Py::None, Py::Str),
        "file" => text("ok"),
        "indexes" => Py::Dict(Dict::new()),
        "checked" => Py::Float(clock::time()),
    };
    if !exists {
        out.insert(text("ok"), Py::Bool(false));
        out.insert(text("file"), list(vec!["there's no catalogue here".into()]));
        return Ok(out);
    }
    let con = open(&db, 30.0)?;
    let pragma = if thorough {
        "integrity_check"
    } else {
        "quick_check"
    };
    let file = match con.all(&format!("PRAGMA {pragma}(50)"), &[]) {
        Ok(rows) => {
            let lines: Vec<Py> = rows
                .into_iter()
                .map(|r: Row| r.values.into_iter().next().unwrap_or(Py::None))
                .collect();
            if lines == vec![text("ok")] {
                text("ok")
            } else {
                Py::List(lines)
            }
        }
        Err(e) if database_error(&e) => list(vec![e.message]),
        Err(e) => return Err(e),
    };
    out.insert(text("file"), file.clone());
    let mut indexes = Dict::new();
    if file == text("ok") || !thorough {
        for name in indexes_here(&con)? {
            let problem = index_check(&con, name)?;
            indexes.insert(text(name), text(problem.as_deref().unwrap_or("ok")));
        }
    }
    drop(con);
    let all_ok = indexes.iter().all(|(_, v)| *v == text("ok"));
    let ok = file == text("ok") && all_ok;
    let only = !ok
        && !all_ok
        && (file == text("ok")
            || match &file {
                Py::List(items) => items.iter().all(|x| found("_fts|fts5", &x.to_str())),
                other => found("_fts|fts5", &other.to_str()),
            });
    out.insert(text("indexes"), Py::Dict(indexes));
    out.insert(text("ok"), Py::Bool(ok));
    out.insert(text("only_indexes"), Py::Bool(only));
    Ok(out)
}

/// `rebuild_indexes(db, names)`: each full-text index built again from what it indexes: {name:
/// 'rebuilt' or what went wrong}.
pub fn rebuild_indexes(db: &str, names: Option<&[String]>, log: Log<'_>) -> Result<Dict> {
    let db = PurePath::new(db)
        .expanduser(&Env::only(&["HOME"]))?
        .to_string();
    let con = open(&db, 120.0)?;
    let mut done = Dict::new();
    let wanted: Vec<String> = match names {
        Some(n) if !n.is_empty() => n.to_vec(),
        _ => indexes_here(&con)?.iter().map(|s| s.to_string()).collect(),
    };
    for name in &wanted {
        let t = std::time::Instant::now();
        let step = con
            .execute(
                &format!("INSERT INTO {name}({name}) VALUES ('rebuild')"),
                &[],
            )
            .and_then(|_| con.commit());
        match step {
            Ok(()) => {
                let problem = index_check(&con, name)?;
                let v = match problem {
                    None => "rebuilt".to_string(),
                    Some(p) => format!("rebuilt, but still: {p}"),
                };
                done.insert(text(name), Py::Str(v));
                log(&format!(
                    "catalogue: rebuilt the {name} index in {:.1} s",
                    t.elapsed().as_secs_f64()
                ));
            }
            Err(e) if database_error(&e) => {
                con.rollback()?;
                log(&format!(
                    "catalogue: couldn't rebuild {name}: {}",
                    e.message
                ));
                done.insert(text(name), Py::Str(e.message));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// `side_dbs(db)`: the other databases beside the catalogue, each made again when it's gone.
pub fn side_dbs(db: &str) -> Result<Vec<(String, String)>> {
    let p = PurePath::new(db).expanduser(&Env::only(&["HOME"]))?;
    let stem = p.stem().to_string();
    Ok(vec![
        (
            "The DBpedia cache".into(),
            p.with_name(&format!("{stem}.dbpedia.db"))?.to_string(),
        ),
        (
            "The audio fingerprints' index".into(),
            p.with_name(&format!("{stem}.prints"))?
                .join("index.db")
                .to_string(),
        ),
        (
            "Sonic's search state".into(),
            p.with_name(&format!("{stem}.sonic"))?
                .join("state.db")
                .to_string(),
        ),
    ])
}

/// `check_side(db)`: each side database that's there: {what, path, ok, problem}.
pub fn check_side(db: &str) -> Result<Vec<Dict>> {
    let mut out = Vec::new();
    for (what, path) in side_dbs(db)? {
        if std::fs::metadata(&path).is_err() {
            continue;
        }
        let uri = format!("{}?mode=ro", PurePath::new(&resolve(&path)?).as_uri());
        let res =
            Conn::open(&uri, 10.0, true).and_then(|con| con.all("PRAGMA quick_check(10)", &[]));
        match res {
            Ok(rows) => {
                let lines: Vec<String> = rows.into_iter().map(|r| r.values[0].to_str()).collect();
                let ok = lines == ["ok"];
                let problem = if ok {
                    Py::None
                } else {
                    Py::Str(lines.join("; ").chars().take(300).collect())
                };
                out.push(crate::dict! {"what" => text(&what), "path" => text(&path), "ok" => Py::Bool(ok), "problem" => problem});
            }
            Err(e) if database_error(&e) => {
                out.push(crate::dict! {"what" => text(&what), "path" => text(&path), "ok" => Py::Bool(false), "problem" => Py::Str(e.message)});
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------- healing
struct Heal {
    running: bool,
    last: Option<Dict>,
    at: f64,
}

static HEAL: Mutex<Heal> = Mutex::new(Heal {
    running: false,
    last: None,
    at: 0.0,
});

fn heal_state() -> std::sync::MutexGuard<'static, Heal> {
    HEAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// `last_heal()`.
pub fn last_heal() -> Option<Dict> {
    heal_state().last.clone()
}

/// The probe's reset of `_HEAL` (no look running, none for a while).
pub fn forget_heal_timing() {
    let mut h = heal_state();
    h.running = false;
    h.at = 0.0;
}

/// `heal_soon(db)`: after a request met "malformed", a look at the indexes and a rebuild of the
/// damaged ones in the background (once at a time, at most every five minutes). True when started.
pub fn heal_soon(db: &str) -> bool {
    {
        let mut h = heal_state();
        if h.running {
            return false;
        }
        if clock::time() - h.at < 300.0 {
            return false;
        }
        h.at = clock::time();
        h.running = true;
    }
    let db = db.to_string();
    std::thread::spawn(move || heal(&db));
    true
}

/// `_heal(db)`: the look and the rebuild, its outcome kept for `last_heal`/`explain`.
pub fn heal(db: &str) {
    let work = || -> Result<Dict> {
        let found = check(db, false)?;
        let broken: Vec<String> = match found.get_str("indexes") {
            Some(Py::Dict(ix)) => ix
                .iter()
                .filter(|(_, v)| *v != text("ok"))
                .map(|(k, _)| k.to_str())
                .collect(),
            _ => Vec::new(),
        };
        let mut out = crate::dict! {
            "at" => Py::Float(clock::time()), "before" => Py::Dict(found.clone()),
            "rebuilt" => Py::Dict(Dict::new()),
        };
        out.insert(
            text("side"),
            Py::List(check_side(db)?.into_iter().map(Py::Dict).collect()),
        );
        if broken.is_empty() {
            out.insert(text("after"), Py::Dict(found));
        } else {
            out.insert(
                text("rebuilt"),
                Py::Dict(rebuild_indexes(db, Some(&broken), &|_| {})?),
            );
            out.insert(text("after"), Py::Dict(check(db, false)?));
        }
        Ok(out)
    };
    let res = work();
    let mut h = heal_state();
    h.last = Some(match res {
        Ok(out) => {
            if let Some(Py::Dict(after)) = out.get_str("after")
                && let Some(file) = after.get_str("file")
                && *file != text("ok")
            {
                eprintln!(
                    "fusion: catalogue: the file itself is damaged: stop Fusion and run `fusion db repair --salvage`"
                );
            }
            out
        }
        Err(e) => crate::dict! {"at" => Py::Float(clock::time()), "error" => Py::Str(e.message)},
    });
    h.running = false;
}

/// `explain(db)`: what to tell someone whose request met "malformed".
pub fn explain(_db: &str) -> String {
    let last = last_heal();
    let get = |d: &Option<Dict>, k: &str| {
        d.as_ref()
            .and_then(|d| d.get_str(k))
            .cloned()
            .unwrap_or(Py::None)
    };
    let after = match get(&last, "after") {
        Py::Dict(a) => Some(a),
        _ => None,
    };
    let after_get = |k: &str| {
        after
            .as_ref()
            .and_then(|a| a.get_str(k))
            .cloned()
            .unwrap_or(Py::None)
    };
    let bad_side: Vec<Dict> = match get(&last, "side") {
        Py::List(items) => items
            .into_iter()
            .filter_map(|s| match s {
                Py::Dict(d) if !at(&d, "ok").truthy() => Some(d),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if let Some(s) = bad_side.first()
        && after_get("ok").truthy()
    {
        return format!(
            "{} is damaged; the catalogue itself is sound. Stop Fusion, delete {} and start it again: Fusion makes it again.",
            at(s, "what").to_str(),
            at(s, "path").to_str()
        );
    }
    if last.is_some() && get(&last, "rebuilt").truthy() && after_get("ok").truthy() {
        return "The catalogue's search index was damaged and has been rebuilt from the transcripts, with nothing lost. \
                Try again."
            .into();
    }
    if last.is_some() && !matches!(after_get("file"), Py::None) && after_get("file") != text("ok") {
        return "The catalogue file itself is damaged. Stop Fusion, then run `fusion db repair --salvage`: it copies \
                everything readable into a new catalogue and keeps the damaged one aside (System › Catalogue says more)."
            .into();
    }
    "The catalogue reported damage (database disk image is malformed). Fusion is checking it now and rebuilds \
     the search index if that's where it is, which loses nothing: try again in a minute. System › Catalogue \
     shows what it found."
        .into()
}

// ----------------------------------------------------------------------------- salvage
/// psutil's Linux `cmdline()`: /proc's text split on NUL, or on spaces for a process that rewrote
/// it (setproctitle); one trailing separator dropped, empty arguments kept.
#[cfg(not(windows))]
fn cmdline(data: &str) -> Vec<String> {
    if data.is_empty() {
        return Vec::new();
    }
    let sep = if data.ends_with('\0') { '\0' } else { ' ' };
    let data = data.strip_suffix(sep).unwrap_or(data);
    let parts: Vec<String> = data.split(sep).map(str::to_owned).collect();
    if sep == '\0' && parts.len() == 1 && data.contains(' ') {
        return data.split(' ').map(str::to_owned).collect();
    }
    parts
}

/// `offsite.in_use(db)`: other processes with the catalogue (or its WAL) open: what they are (the
/// first four words of each one's command line). psutil reads /proc on Linux; elsewhere (macOS, the
/// BSDs) the systems' own `lsof` and `ps` tell the same.
#[cfg(not(windows))]
pub fn in_use(db: &str) -> Vec<String> {
    any_in_use(&[db.to_string()])
}

/// [`in_use`], for several databases at once.
#[cfg(not(windows))]
pub fn any_in_use(dbs: &[String]) -> Vec<String> {
    // (as the system has them: a home that was moved is behind a link)
    let files: Vec<String> = dbs
        .iter()
        .map(|db| {
            std::fs::canonicalize(db).map_or_else(|_| db.clone(), |p| p.to_string_lossy().into())
        })
        .flat_map(|db| [format!("{db}-wal"), db])
        .collect();
    if files.is_empty() {
        Vec::new()
    } else if cfg!(any(target_os = "linux", target_os = "android")) {
        in_use_proc(&files)
    } else {
        in_use_lsof(&files)
    }
}

/// Windows has neither /proc nor lsof (psutil reads the system's handle table there): a file that
/// can't be opened alone (a sharing violation) is open elsewhere, by a program this can't name.
#[cfg(windows)]
pub fn any_in_use(dbs: &[String]) -> Vec<String> {
    dbs.iter().flat_map(|db| in_use(db)).collect()
}

/// Windows has neither /proc nor lsof (psutil reads the system's handle table there): a file that
/// can't be opened alone (a sharing violation) is open elsewhere, by a program this can't name.
#[cfg(windows)]
pub fn in_use(db: &str) -> Vec<String> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let busy = |p: &str| {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(p)
            .is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
    };
    if busy(db) || busy(&format!("{db}-wal")) {
        vec!["another program".to_string()]
    } else {
        Vec::new()
    }
}

/// `lsof -t` lists the processes with either file open, `ps -o args=` gives each command line.
#[cfg(not(windows))]
fn in_use_lsof(files: &[String]) -> Vec<String> {
    use std::process::{Command, Stdio};
    let me = std::process::id();
    // lsof exits 1 when a file is open nowhere (or missing): the others it lists still count
    let Ok(found) = Command::new("lsof")
        .args(["-t", "--"])
        .args(files)
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let mut pids: Vec<u32> = String::from_utf8_lossy(&found.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .filter(|p| *p != me)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids.into_iter()
        .map(|pid| {
            let args = Command::new("ps")
                .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
                .stderr(Stdio::null())
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let words: Vec<&str> = args.split_whitespace().take(4).collect();
            if words.is_empty() {
                pid.to_string()
            } else {
                words.join(" ")
            }
        })
        .collect()
}

/// psutil's Linux way: every process's open files in /proc/<pid>/fd.
#[cfg(not(windows))]
fn in_use_proc(names: &[String]) -> Vec<String> {
    let me = std::process::id();
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in procs.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let open = fds.flatten().any(|fd| {
            std::fs::read_link(fd.path())
                .map(|t| names.iter().any(|n| t.to_string_lossy() == *n))
                .unwrap_or(false)
        });
        if !open {
            continue;
        }
        let cmd = std::fs::read(entry.path().join("cmdline"))
            .map(|b| cmdline(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        let cmd = if cmd.is_empty() {
            let comm = std::fs::read_to_string(entry.path().join("comm"))
                .unwrap_or_else(|_| pid.to_string());
            vec![comm.trim_end().to_string()]
        } else {
            cmd
        };
        out.push(cmd.into_iter().take(4).collect::<Vec<_>>().join(" "));
    }
    out
}

/// `_cli_recover`: SQLite's own .recover (the sqlite3 program) into dest; false when it isn't there
/// or fails.
fn cli_recover(src: &str, dest: &str, log: Log<'_>) -> bool {
    use std::process::{Command, Stdio};
    let Some(exe) = fusion_config::path::which("sqlite3", &Env::only(&["PATH"])) else {
        return false;
    };
    let run = || -> std::io::Result<bool> {
        let mut dump = Command::new(&exe)
            .args([src, ".recover"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = dump
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no pipe"))?;
        let load = Command::new(&exe).arg(dest).stdin(stdout).output()?;
        let dumped = dump.wait()?;
        if !load.status.success() || !dumped.success() || std::fs::metadata(dest).is_err() {
            log(&format!(
                "sqlite3 .recover didn't finish ({}): copying row by row instead",
                String::from_utf8_lossy(&load.stderr)
                    .chars()
                    .take(200)
                    .collect::<String>()
            ));
            let _ = std::fs::remove_file(dest);
            return Ok(false);
        }
        Ok(true)
    };
    match run() {
        Ok(ok) => ok,
        Err(e) => {
            log(&format!(
                "sqlite3 .recover: {e}: copying row by row instead"
            ));
            let _ = std::fs::remove_file(dest);
            false
        }
    }
}

/// `_copy_rows`: every readable row of every table into dest (made with pytts's schema first); a
/// table that fails whole is taken in runs of rowids, halving a run that fails down to single rows.
/// A registered extension the damaged file carries gets its tables made in dest too (`extend`), its
/// version as made here and its AUTOINCREMENT counters kept; with none registered, as before.
fn copy_rows(src: &str, dest: &str, log: Log<'_>) -> Result<Dict> {
    let extensions = crate::extend::marked_in(src);
    let made = Store::new(dest)?.open()?;
    for e in &extensions {
        (e.ensure)(&made)?;
        log(&format!("  {}: its tables made in the copy", e.name));
    }
    made.close()?;
    let con = Conn::open(dest, 5.0, false)?;
    con.execute("PRAGMA foreign_keys=OFF", &[])?;
    con.attach(src, "old")?;
    let versions = crate::extend::markers(&con, "main", &extensions);
    let shadow = "_fts(_data|_idx|_docsize|_config|_content)?$";
    let (mut tables, mut rows, mut lost) = (0i64, 0i64, 0i64);
    let mut skipped: Vec<Py> = Vec::new();
    let old_tables: Vec<String> = match con.all(
        "SELECT name FROM old.sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        &[],
    ) {
        Ok(r) => r.into_iter().map(|r| r.values[0].to_str()).collect(),
        Err(e) if database_error(&e) => {
            return Err(PyError::new(
                "RuntimeError",
                format!(
                    "its table list can't be read ({}): only sqlite3's .recover can get anything back",
                    e.message
                ),
            ));
        }
        Err(e) => return Err(e),
    };
    let new_tables: Vec<String> = con
        .all(
            "SELECT name FROM main.sqlite_master WHERE type = 'table'",
            &[],
        )?
        .into_iter()
        .map(|r| r.values[0].to_str())
        .collect();
    for t in &old_tables {
        let is_shadow = found(shadow, t);
        if is_shadow || !new_tables.contains(t) {
            if !is_shadow {
                skipped.push(text(t));
            }
            continue;
        }
        let cols_new: Vec<String> = con
            .all(&format!("PRAGMA main.table_info(\"{t}\")"), &[])?
            .into_iter()
            .map(|r| r.values[1].to_str())
            .collect();
        let cols_old: Vec<String> = match con.all(&format!("PRAGMA old.table_info(\"{t}\")"), &[]) {
            Ok(r) => r.into_iter().map(|r| r.values[1].to_str()).collect(),
            Err(e) if database_error(&e) => {
                skipped.push(text(t));
                continue;
            }
            Err(e) => return Err(e),
        };
        let cols: Vec<&String> = cols_new.iter().filter(|c| cols_old.contains(c)).collect();
        if cols.is_empty() {
            continue;
        }
        let names = cols
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ");
        con.execute(&format!("DELETE FROM main.\"{t}\""), &[])?;
        tables += 1;
        let whole = con
            .execute(
                &format!(
                    "INSERT OR IGNORE INTO main.\"{t}\" ({names}) SELECT {names} FROM old.\"{t}\""
                ),
                &[],
            )
            .and_then(|d| con.commit().map(|_| d));
        match whole {
            Ok(d) => {
                rows += d.rowcount.max(0);
                continue;
            }
            Err(e) if database_error(&e) => con.rollback()?,
            Err(e) => return Err(e),
        }
        let span = con.first(
            &format!("SELECT MIN(rowid), MAX(rowid) FROM old.\"{t}\""),
            &[],
        );
        let (lo, hi) = match span {
            Ok(Some(r)) => (
                crate::store::as_i64(&r.values[0]),
                crate::store::as_i64(&r.values[1]),
            ),
            Ok(None) => (None, None),
            Err(e) if database_error(&e) => (None, None),
            Err(e) => return Err(e),
        };
        let (lo, hi) = match (lo, hi) {
            (Some(lo), Some(hi)) => (lo, hi),
            (None, _) => (1, 50_000_000),
            (Some(lo), None) => (lo, lo),
        };
        let (mut got, mut gone) = (0i64, 0i64);
        fn take(
            con: &Conn,
            t: &str,
            names: &str,
            a: i64,
            b: i64,
            got: &mut i64,
            gone: &mut i64,
        ) -> Result<()> {
            let r = con
                .execute(
                    &format!("INSERT OR IGNORE INTO main.\"{t}\" ({names}) SELECT {names} FROM old.\"{t}\" WHERE rowid BETWEEN ? AND ?"),
                    &[int(a), int(b)],
                )
                .and_then(|d| con.commit().map(|_| d));
            match r {
                Ok(d) => *got += d.rowcount.max(0),
                Err(e) if database_error(&e) => {
                    con.rollback()?;
                    if a == b {
                        *gone += 1;
                        return Ok(());
                    }
                    let mid = (a + b).div_euclid(2);
                    take(con, t, names, a, mid, got, gone)?;
                    take(con, t, names, mid + 1, b, got, gone)?;
                }
                Err(e) => return Err(e),
            }
            Ok(())
        }
        let mut a = lo;
        while a <= hi {
            take(&con, t, &names, a, hi.min(a + 1999), &mut got, &mut gone)?;
            a += 2000;
        }
        rows += got;
        lost += gone;
        log(&format!("  {t}: {got} rows kept, {gone} unreadable"));
    }
    if !extensions.is_empty() {
        // (the old meta's versions came with its rows: the copy has what this binary made)
        for (key, value) in &versions {
            crate::extend::put_meta(&con, "main", key, value)?;
        }
        crate::extend::carry_sequences(&con, &new_tables)?;
    }
    con.commit()?;
    con.execute("DETACH DATABASE old", &[])?;
    drop(con);
    Ok(
        crate::dict! {"tables" => int(tables), "rows" => int(rows), "lost" => int(lost), "skipped_tables" => Py::List(skipped)},
    )
}

fn replace(from: &str, to: &str) -> Result<()> {
    std::fs::rename(from, to).map_err(|e| os_error(&e, from))
}

/// `salvage(db, force)`: everything readable into a new catalogue, which takes the damaged one's
/// place; the damaged one is kept as `<name>.damaged-<time>` (with its journal). pytts must not be
/// using it.
pub fn salvage(db: &str, force: bool, log: Log<'_>) -> Result<Dict> {
    let p = PurePath::new(db).expanduser(&Env::only(&["HOME"]))?;
    let db = p.to_string();
    if std::fs::metadata(&db).is_err() {
        return Err(PyError::new(
            "RuntimeError",
            format!("there's no catalogue at {db}"),
        ));
    }
    let users = in_use(&db);
    if let Some(user) = users.first()
        && !force
    {
        return Err(PyError::new(
            "RuntimeError",
            format!(
                "the catalogue is open in {user}: stop it first (fusion serve, a run, the service: launchctl bootout \
                 gui/$(id -u)/com.pytts.serve on a Mac)"
            ),
        ));
    }
    let stamp = clock::strftime("%Y%m%d-%H%M%S");
    let work = p
        .with_name(&format!("{}.salvage-{stamp}", p.name()))?
        .to_string();
    log(&format!("fusion: copying what can be read from {db} …"));
    // (the sqlite3 program can't read a locked one, and would write a readable copy if it could)
    let locked =
        matches!(fusion_db::kind(&db), Ok(fusion_db::Kind::Locked)) && fusion_db::has_key();
    let mut used = if !locked && cli_recover(&db, &work, log) {
        "sqlite3 .recover"
    } else {
        ""
    };
    let mut stats = Dict::new();
    if used.is_empty() {
        stats = copy_rows(&db, &work, log)?;
        used = "row by row";
    }
    let rebuilt = rebuild_indexes(&work, None, log)?;
    let after = check(&work, false)?;
    let file = after.get_str("file").cloned().unwrap_or(Py::None);
    if file != text("ok") {
        return Err(PyError::new(
            "RuntimeError",
            format!(
                "the copy isn't sound either ({}): kept as {work}; the damaged one is untouched",
                file.repr()
            ),
        ));
    }
    let aside = p.with_name(&format!("{}.damaged-{stamp}", p.name()))?;
    replace(&db, &aside.to_string())?;
    for suffix in ["-wal", "-shm"] {
        let j = p.with_name(&format!("{}{suffix}", p.name()))?.to_string();
        if std::fs::metadata(&j).is_ok() {
            replace(
                &j,
                &aside
                    .with_name(&format!("{}{suffix}", aside.name()))?
                    .to_string(),
            )?;
        }
    }
    replace(&work, &db)?;
    log(&format!(
        "fusion: the catalogue is mended ({used}); the damaged one is kept as {}",
        aside.name()
    ));
    let mut out = crate::dict! {
        "db" => text(&db), "how" => text(used), "damaged_kept_as" => text(&aside.to_string()),
        "indexes" => Py::Dict(rebuilt),
    };
    for (k, v) in stats.iter() {
        out.insert(k.clone(), v.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_as_psutil_reads_them() {
        let v = |xs: &[&str]| xs.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(cmdline(""), Vec::<String>::new());
        assert_eq!(cmdline("a\0\0b\0"), v(&["a", "", "b"]));
        assert_eq!(
            cmdline("chrome --type=renderer "),
            v(&["chrome", "--type=renderer"])
        );
        assert_eq!(cmdline("fusion serve\0"), v(&["fusion", "serve"]));
    }

    #[test]
    fn who_has_the_catalogue_open() {
        let dir = std::env::temp_dir().join(format!("pytts-in-use-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("pytts.db");
        std::fs::write(&db, b"x").unwrap();
        let db = db.to_string_lossy().into_owned();
        assert_eq!(in_use_proc(std::slice::from_ref(&db)), Vec::<String>::new());
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .stdin(std::fs::File::open(&db).unwrap())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let proc_way = in_use_proc(std::slice::from_ref(&db));
        let lsof_way = in_use_lsof(std::slice::from_ref(&db));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(proc_way, vec!["sleep 30".to_string()]);
        if std::path::Path::new("/usr/bin/lsof").exists() {
            assert_eq!(lsof_way, proc_way);
        }
    }

    /// An extension of the tests' own: an AUTOINCREMENT table hanging from media, a view over it.
    const SALVAGE_STEPS: &[crate::extend::Step] = &[
        crate::extend::Step {
            version: 1,
            sql: "CREATE TABLE IF NOT EXISTS kept_things (id INTEGER PRIMARY KEY AUTOINCREMENT, \
                  media_id INTEGER REFERENCES media(id) ON DELETE CASCADE, what TEXT NOT NULL);
                  DROP VIEW IF EXISTS kept_things_all; CREATE VIEW kept_things_all AS SELECT id, what FROM kept_things;",
            tolerate: false,
        },
        crate::extend::Step {
            version: 2,
            sql: "CREATE INDEX IF NOT EXISTS kept_things_media ON kept_things(media_id);",
            tolerate: false,
        },
    ];
    const SALVAGE_SCHEMA: crate::extend::Schema = crate::extend::Schema {
        key: "test_salvage_schema",
        steps: SALVAGE_STEPS,
        columns: &[],
    };

    fn salvage_ensure(st: &Store) -> Result<()> {
        SALVAGE_SCHEMA.ensure(st).map(|_| ())
    }

    fn scalar(db: &str, sql: &str) -> Result<Py> {
        let con = Conn::open(db, 5.0, false)?;
        Ok(con
            .first(sql, &[])?
            .and_then(|r| r.values.into_iter().next())
            .unwrap_or(Py::None))
    }

    #[test]
    fn salvage_keeps_a_registered_extensions_tables() -> Result<()> {
        crate::extend::register(crate::extend::Extension {
            name: "test-salvage",
            marker: SALVAGE_SCHEMA.key,
            ensure: salvage_ensure,
        });
        let dir = std::env::temp_dir().join(format!("pytts-salvage-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| os_error(&e, &dir.to_string_lossy()))?;
        let with_ext = dir.join("with.db").to_string_lossy().into_owned();
        let without = dir.join("without.db").to_string_lossy().into_owned();
        // a catalogue with the extension: three things, the newest deleted (its id must not come back)
        let st = Store::new(&with_ext)?.open()?;
        SALVAGE_SCHEMA.ensure(&st)?;
        st.with(|db| {
            db.execute(
                "INSERT INTO media(id, path, name, first_seen, updated) VALUES (7, '/r/a.wav', 'a.wav', 1, 1)",
                &[],
            )?;
            for what in ["one", "two", "three"] {
                db.execute("INSERT INTO kept_things(media_id, what) VALUES (7, ?)", &[text(what)])?;
            }
            db.execute("DELETE FROM kept_things WHERE what = 'three'", &[])?;
            db.commit()
        })?;
        st.close()?;
        // one without it: salvage makes nothing of the extension there
        Store::new(&without)?.open()?.close()?;
        let said = Mutex::new(Vec::<String>::new());
        let log = |m: &str| {
            said.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(m.to_string())
        };
        let out = salvage(&with_ext, true, &log)?;
        let n = scalar(
            &with_ext,
            "SELECT COUNT(*) FROM kept_things WHERE media_id = 7",
        )?;
        assert_eq!(n, int(2));
        assert_eq!(
            scalar(&with_ext, "SELECT COUNT(*) FROM kept_things_all")?,
            int(2)
        );
        assert_eq!(
            scalar(
                &with_ext,
                "SELECT value FROM meta WHERE key = 'test_salvage_schema'"
            )?,
            text("2")
        );
        assert_eq!(
            scalar(
                &with_ext,
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kept_things_media'"
            )?,
            int(1)
        );
        // (where the sqlite3 program is there, its .recover copies everything itself)
        if out.get_str("how") == Some(&text("row by row")) {
            assert_eq!(
                scalar(
                    &with_ext,
                    "SELECT seq FROM sqlite_sequence WHERE name = 'kept_things'"
                )?,
                int(3)
            );
            assert!(
                said.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .any(|l| l.contains("test-salvage: its tables made in the copy")),
                "{said:?}"
            );
        }
        salvage(&without, true, &|_| {})?;
        assert_eq!(
            scalar(
                &without,
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'kept_things%'"
            )?,
            int(0)
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn file_system_kind_from_stat() {
        let e = fs_type("/tmp\0x").unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ValueError", "embedded null byte")
        );
        assert_eq!(fs_type("/nonexistent/pytts-test").unwrap(), "");
        assert!(!fs_type("/").unwrap().is_empty());
    }
}
