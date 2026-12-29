//! Logs (logs.py): what pytts did, in files under ~/.config/pytts/logs - one per service (api, ui,
//! serve, watch, run, cli), rotated at 5 MB, three kept - besides the terminal (warnings and
//! errors). The lines are Python logging's: `2026-11-30 07:46:12,345 INFO    1234 pytts: ...`.
//! Reading them back (entries at a level, grep), the zip to send when asking for help, and the
//! secrets hidden in what's written.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use fusion_config::{PyError, Result};
use fusion_crypt::door;
use pycompat::{Dict, Py};

use crate::py::{dict, float, int, s};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug = 10,
    Info = 20,
    Warning = 30,
    Error = 40,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }

    fn upper(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        }
    }

    pub fn parse(name: &str) -> Option<Level> {
        Some(match pycompat::strip(name).to_lowercase().as_str() {
            "debug" => Level::Debug,
            "info" => Level::Info,
            "warning" => Level::Warning,
            "error" => Level::Error,
            _ => return None,
        })
    }
}

pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const KEEP: usize = 3;
pub const ROLES: [&str; 7] = ["api", "ui", "serve", "watch", "run", "cli", "crash"];

struct State {
    role: Option<String>,
    dir: Option<PathBuf>,
    file: Option<PathBuf>,
}

static STATE: Mutex<State> = Mutex::new(State {
    role: None,
    dir: None,
    file: None,
});
/// The level of the log file (records under it aren't written).
static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

fn truthy(v: Option<&str>) -> bool {
    !matches!(
        v.map(|x| pycompat::strip(x).to_lowercase()).as_deref(),
        None | Some("" | "0" | "no" | "false" | "off")
    )
}

/// `wanted_level(cfg)`: PYTTS_DEBUG=1 > PYTTS_LOG_LEVEL > log_level in the settings > info.
pub fn wanted_level(env: &fusion_config::env::Env, setting: &str) -> Level {
    if truthy(env.get("PYTTS_DEBUG")) {
        return Level::Debug;
    }
    let name = env.non_empty("PYTTS_LOG_LEVEL").unwrap_or(setting);
    Level::parse(if name.is_empty() { "info" } else { name }).unwrap_or(Level::Info)
}

pub fn level() -> Level {
    match LEVEL.load(Ordering::Relaxed) {
        10 => Level::Debug,
        30 => Level::Warning,
        40 => Level::Error,
        _ => Level::Info,
    }
}

/// `logs.DEBUG`: debug logging on.
pub fn debug_on() -> bool {
    level() == Level::Debug
}

/// `folder(cfg)`: log_dir, else the home's logs.
pub fn folder_for(log_dir: &str, home: &str, env: &fusion_config::env::Env) -> PathBuf {
    if log_dir.is_empty() {
        PathBuf::from(home).join("logs")
    } else {
        PathBuf::from(fusion_config::path::expanduser(log_dir, env))
    }
}

/// The folder this process logs to.
pub fn folder() -> Option<PathBuf> {
    STATE.lock().ok().and_then(|s| s.dir.clone())
}

/// `setup(role, cfg)`: this process writes `<dir>/<role>.log` at `level`.
pub fn setup(role: &str, dir: &Path, lvl: Level) {
    if let Ok(mut st) = STATE.lock() {
        st.role = Some(role.into());
        st.dir = Some(dir.to_path_buf());
        st.file = Some(dir.join(format!("{role}.log")));
    }
    LEVEL.store(lvl as u8, Ordering::Relaxed);
}

/// `set_level(name)`: the level changed live (Settings > Logs).
pub fn set_level(name: &str) -> Result<String> {
    let Some(l) =
        Level::parse(name).filter(|_| ["debug", "info", "warning", "error"].contains(&name))
    else {
        return Err(PyError::new(
            "ValueError",
            "log level is one of debug, info, warning, error",
        ));
    };
    LEVEL.store(l as u8, Ordering::Relaxed);
    Ok(l.name().into())
}

/// `logging.Formatter`'s asctime: local "YYYY-MM-DD HH:MM:SS,mmm".
fn asctime(t: f64) -> String {
    let ms = ((t - t.trunc()) * 1000.0) as i64;
    format!(
        "{},{ms:03}",
        pycompat::datetime::local_strftime("%Y-%m-%d %H:%M:%S", t)
    )
}

/// RotatingFileHandler's roll: name.log -> name.log.1 -> ... -> name.log.3 (the oldest goes).
fn rollover(path: &Path) {
    let base = path.to_string_lossy().to_string();
    for i in (1..KEEP).rev() {
        let (src, dst) = (format!("{base}.{i}"), format!("{base}.{}", i + 1));
        if Path::new(&src).exists() {
            let _ = std::fs::remove_file(&dst);
            let _ = std::fs::rename(&src, &dst);
        }
    }
    let first = format!("{base}.1");
    let _ = std::fs::remove_file(&first);
    let _ = std::fs::rename(path, &first);
    // (one that can't be locked now is at the next start)
    let _ = door::keep(Path::new(&first));
}

/// A log that Fusion locked as it closed is made readable again to be written on. One whose key isn't here is kept
/// beside a new one.
pub fn to_write_on(path: &Path) {
    if door::looks_locked(path) && !matches!(door::change(path, false), Ok(true)) {
        rollover(path);
    }
}

/// The logs that nothing writes on, locked, when Fusion's files are: the ones that were rolled over, those of runs that
/// ended, and with `all` (as Fusion closes) the ones it was writing.
pub fn lock_up(dir: &Path, all: bool) {
    if !door::locking() {
        return;
    }
    for sub in ["", "runs"] {
        let folder = if sub.is_empty() {
            dir.to_path_buf()
        } else {
            dir.join(sub)
        };
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            let quiet = e.metadata().is_ok_and(|m| {
                m.modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|d| d.as_secs() > 86_400)
            });
            let done = all || quiet && !sub.is_empty() || sub.is_empty() && !name.ends_with(".log");
            if log_name(&name) && done {
                let _ = door::keep(&p); // (tried again next time)
            }
        }
    }
}

/// One record: into the role's file at its level, and the terminal for warnings and errors.
pub fn log(lvl: Level, message: &str) {
    if lvl >= Level::Warning {
        eprintln!("fusion: {message}");
    }
    if lvl < level() {
        return;
    }
    let Ok(st) = STATE.lock() else {
        return;
    };
    let Some(path) = st.file.clone() else {
        return;
    };
    let line = format!(
        "{} {:<7} {} fusion: {message}\n",
        asctime(fusion_catalogue::clock::time()),
        lvl.upper(),
        std::process::id()
    );
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    to_write_on(&path);
    if let Ok(m) = std::fs::metadata(&path)
        && m.is_file()
        && m.len() + line.chars().count() as u64 >= MAX_BYTES
    {
        rollover(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn debug(m: &str) {
    if debug_on() {
        log(Level::Debug, m);
    }
}

pub fn info(m: &str) {
    log(Level::Info, m);
}

pub fn warning(m: &str) {
    log(Level::Warning, m);
}

pub fn error(m: &str) {
    log(Level::Error, m);
}

/// `masked(text)`: tokens / keys / passwords in a line of text, hidden.
pub fn masked(text: &str) -> String {
    let re =
        pycompat::re!(r#"(?i)(token=|bearer\s+|api[_-]?key[=:]\s*|password[=:]\s*)([^\s&"']+)"#);
    re.sub_with(text, 0, |m| {
        format!("{}***", m.group(1).unwrap_or_default())
    })
}

/// logs.py SECRET_WORDS: names (of flags, of settings) whose values stay out of logs and bundles.
pub fn secret_word(s: &str) -> bool {
    pycompat::re!(r"(?i)(pass(word)?|token|secret|api[_-]?key|key|auth|bearer|cookie|session)")
        .search(s)
        .is_some()
}

/// `shlex.quote(s)`.
pub fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// `command_line(cmd)`: a command for the log, the values after --password / --token style flags
/// hidden, paths kept.
pub fn command_line(cmd: &[String]) -> String {
    let mut out = Vec::new();
    let mut hide = false;
    for a in cmd {
        if hide {
            out.push("***".to_string());
            hide = false;
            continue;
        }
        if a.starts_with('-') && secret_word(a.split('=').next().unwrap_or_default()) {
            if let Some((k, _)) = a.split_once('=') {
                out.push(format!("{k}=***"));
            } else {
                out.push(a.clone());
                hide = true;
            }
            continue;
        }
        out.push(masked(a));
    }
    out.iter()
        .map(|x| shlex_quote(x))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `ran(cmd, seconds, code, err)`: one line per command pytts ran (debug), with the end of its
/// stderr when it failed.
pub fn ran(cmd: &[String], seconds: f64, code: Option<i32>, err: &str) {
    if !debug_on() {
        return;
    }
    let code_text = code.map_or_else(|| "None".to_string(), |c| c.to_string());
    let line = format!(
        "ran ({seconds:.2} s, exit {code_text}): {}",
        command_line(cmd)
    );
    if code.is_some_and(|c| c != 0) {
        let lines: Vec<&str> = err
            .lines()
            .filter(|l| !pycompat::strip(l).is_empty())
            .collect();
        let tail = &lines[lines.len().saturating_sub(6)..];
        if tail.is_empty() {
            debug(&line);
        } else {
            debug(&format!("{line}\n    {}", tail.join("\n    ")));
        }
    } else {
        debug(&line);
    }
}

fn log_name(name: &str) -> bool {
    name.ends_with(".log") || pycompat::re!(r"\.log\.\d+$").search(name).is_some()
}

/// `files(cfg, sub)`: the logs (sub "runs": one per watched run, newest first).
pub fn files(dir: &Path, sub: &str) -> Vec<Dict> {
    let where_ = if sub.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(sub)
    };
    let mut out: Vec<(String, u64, f64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&where_) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Ok(m) = e.metadata()
                && m.is_file()
                && log_name(&name)
            {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0.0, |d| d.as_secs_f64());
                out.push((name, m.len(), mtime));
            }
        }
    }
    if sub.is_empty() {
        let rank = |n: &str| {
            let head = n.split('.').next().unwrap_or_default();
            ROLES.iter().position(|r| *r == head).unwrap_or(99)
        };
        out.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.0.cmp(&b.0)));
    } else {
        out.sort_by(|a, b| {
            (-a.2)
                .partial_cmp(&-b.2)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    out.into_iter()
        .map(|(n, size, m)| {
            let mut d = Dict::new();
            d.insert(s("name"), s(n));
            d.insert(s("size"), int(size as i64));
            d.insert(s("modified"), float(m));
            d
        })
        .collect()
}

/// `_safe_name(name, sub)` within `dir`: a log's file, or ValueError("no such log").
pub fn path_of(dir: &Path, name: &str, sub: &str) -> Result<PathBuf> {
    let ok_sub = sub.is_empty() || sub == "runs";
    let ok_name = !name.is_empty()
        && name
            .chars()
            .all(|c| pycompat::is_word(c) || c == '.' || c == '-')
        && !name.contains("..");
    if !ok_sub || !ok_name {
        return Err(PyError::new("ValueError", "no such log"));
    }
    let file = if log_name(name) {
        name.to_string()
    } else {
        format!("{name}.log")
    };
    Ok(if sub.is_empty() {
        dir.join(file)
    } else {
        dir.join(sub).join(file)
    })
}

/// `_tail_bytes(p, limit)`: the last `limit` bytes as text, from a line's start.
pub fn tail_bytes(p: &Path, limit: u64) -> std::io::Result<String> {
    let mut f = door::open(p)?;
    let size = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(size.saturating_sub(limit)))?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;
    let text = String::from_utf8_lossy(&data).into_owned();
    if size > limit {
        return Ok(text
            .split_once('\n')
            .map_or(text.clone(), |(_, rest)| rest.to_string()));
    }
    Ok(text)
}

fn rank(level: &str) -> i64 {
    match level {
        "DEBUG" => 10,
        "INFO" => 20,
        "WARNING" => 30,
        "ERROR" => 40,
        "CRITICAL" => 50,
        _ => 20,
    }
}

/// `read(name, lines, level, grep)`: the last `lines` entries of one log (an entry: its first line
/// and any traceback under it), at `level` or above, containing `grep` (case ignored).
pub fn read(dir: &Path, name: &str, lines: i64, level: &str, grep: &str, sub: &str) -> Result<Py> {
    let p = path_of(dir, name, sub)?;
    let shown = p
        .file_name()
        .map_or(String::new(), |n| n.to_string_lossy().to_string());
    if !p.is_file() {
        return Ok(dict([
            ("name", s(shown)),
            ("entries", Py::List(Vec::new())),
            ("size", int(0)),
            ("matched", int(0)),
        ]));
    }
    let text = tail_bytes(&p, 4 * 1024 * 1024)
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
    let start = pycompat::re!(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2},\d{3} (\w+)\s");
    let mut entries: Vec<(String, String)> = Vec::new();
    for raw in pycompat::splitlines(&text) {
        let m = start.search(raw);
        if m.is_some() || entries.is_empty() {
            let lvl = m
                .as_ref()
                .and_then(|m| m.group(1).map(String::from))
                .unwrap_or_else(|| "INFO".into());
            entries.push((lvl, raw.to_string()));
        } else if let Some(last) = entries.last_mut() {
            last.1.push('\n');
            last.1.push_str(raw);
        }
    }
    let floor = if level.is_empty() {
        0
    } else {
        match level.to_uppercase().as_str() {
            "DEBUG" => 10,
            "INFO" => 20,
            "WARNING" => 30,
            "ERROR" => 40,
            "CRITICAL" => 50,
            _ => 0,
        }
    };
    let g = pycompat::strip(&grep.to_lowercase()).to_string();
    let picked: Vec<&(String, String)> = entries
        .iter()
        .filter(|(l, t)| rank(l) >= floor && (g.is_empty() || t.to_lowercase().contains(&g)))
        .collect();
    let keep = lines.clamp(1, 5000) as usize;
    let tail = &picked[picked.len().saturating_sub(keep)..];
    let size = std::fs::metadata(&p).map_or(0, |m| m.len());
    Ok(dict([
        ("name", s(shown)),
        (
            "entries",
            Py::List(
                tail.iter()
                    .map(|(l, t)| dict([("level", s(l.clone())), ("text", s(t.clone()))]))
                    .collect(),
            ),
        ),
        ("size", int(size as i64)),
        ("matched", int(picked.len() as i64)),
    ]))
}

/// `platform.platform()`, near enough: the system, its release, the machine.
pub fn platform_name() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    };
    let release = if cfg!(windows) {
        String::new()
    } else {
        std::process::Command::new("uname")
            .arg("-r")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    [os.to_string(), release, std::env::consts::ARCH.to_string()]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// `about(cfg)`: what this program is and where it runs, for a bundle (`python` stays None: the
/// original named its own Python there, and Fusion runs none).
pub fn about(dir: &Path) -> Dict {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = Dict::new();
    for (k, v) in [
        ("version", s(fusion_config::VERSION)),
        ("engine", s("rust")),
        ("python", Py::None),
        ("executable", s(exe)),
        ("platform", s(platform_name())),
        ("machine", s(std::env::consts::ARCH)),
        ("pid", int(i64::from(std::process::id()))),
        ("log_level", s(level().name())),
        ("logs", s(dir.to_string_lossy())),
        (
            "time",
            s(fusion_catalogue::clock::strftime("%Y-%m-%d %H:%M:%S %z")),
        ),
        ("sqlite", s(rusqlite::version())),
    ] {
        out.insert(s(k), v);
    }
    out
}

/// `bundle(cfg, settings, extra)`: one zip - every log (its last 2 MB), the last ten runs' logs, and
/// about.json (`about`, the settings with keys, tokens and passwords left out, then `extra`) - to send
/// when asking for help.
pub fn bundle(dir: &Path, about: Dict, settings: &Dict, extra: Dict) -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let os = |e: std::io::Error| PyError::new("OSError", e.to_string());
    let zerr = |e: zip::result::ZipError| PyError::new("OSError", e.to_string());
    let mut z = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (sub, found) in [
        ("", files(dir, "")),
        ("runs", files(dir, "runs").into_iter().take(10).collect()),
    ] {
        for f in found {
            let name = f.get_str("name").map(Py::to_str).unwrap_or_default();
            let Ok(p) = path_of(dir, &name, sub) else {
                continue;
            };
            let Ok(text) = tail_bytes(&p, 2 * 1024 * 1024) else {
                continue;
            };
            let entry = if sub.is_empty() {
                format!("logs/{name}")
            } else {
                format!("logs/{sub}/{name}")
            };
            z.start_file(entry, opts).map_err(zerr)?;
            z.write_all(masked(&text).as_bytes()).map_err(os)?;
        }
    }
    let mut doc = about;
    let mut safe = Dict::new();
    for (k, v) in settings.iter() {
        let hide = secret_word(&k.to_str())
            && !matches!(v, Py::None | Py::Bool(false))
            && *v != s("")
            && *v != int(0)
            && *v != Py::Float(0.0);
        safe.insert(k.clone(), if hide { s("***") } else { v.clone() });
    }
    doc.insert(s("settings"), Py::Dict(safe));
    for (k, v) in extra.iter() {
        doc.insert(k.clone(), v.clone());
    }
    let text = pycompat::json_dumps_opts(
        &Py::Dict(doc),
        &pycompat::JsonOpts {
            indent: Some(2),
            ..Default::default()
        },
    )
    .map_err(|e| PyError::parse(&e, "TypeError"))?;
    z.start_file("about.json", opts).map_err(zerr)?;
    z.write_all(text.as_bytes()).map_err(os)?;
    z.finish().map_err(zerr)?;
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_hidden_as_python_hides_them() {
        assert_eq!(masked("GET /x?token=abc&y=1"), "GET /x?token=***&y=1");
        assert_eq!(
            masked("Authorization: Bearer xyz"),
            "Authorization: Bearer ***"
        );
        let cmd: Vec<String> = ["rclone", "--password", "hunter2", "--api-key=k", "a b"]
            .iter()
            .map(|x| (*x).to_string())
            .collect();
        assert_eq!(
            command_line(&cmd),
            "rclone --password '***' '--api-key=***' 'a b'"
        );
        assert_eq!(shlex_quote("it's"), "'it'\"'\"'s'");
    }
}
