//! Storage through rclone (storage.py): any of its backends as places recordings live and folders
//! to watch, set up from the app; a secure store (crypt over chunker over any of them); a mirror
//! that fetches remote recordings when needed (least recently used out); and streaming from
//! `rclone serve http` with its VFS cache. rclone stays a program (ADR-006).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use fusion_config::env::Env;
use fusion_config::settings::Settings;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::py::{dict, float, int, s};

pub const KEYS_FILE: &str = "storage-keys.json";
pub const KEEP: &str = "__pytts_keep__";

fn remote_rx() -> &'static pycompat::re::Re {
    pycompat::re!(r"^([A-Za-z0-9_][A-Za-z0-9_. -]*):(.*)$")
}

fn sensitive(name: &str) -> bool {
    pycompat::re!(
        r"(pass|secret|token|key|credential|auth|cookie|session)",
        pycompat::re::IGNORECASE
    )
    .search(name)
    .is_some()
}

/// `RcloneError(text)`.
pub fn rclone_error(m: impl Into<String>) -> PyError {
    PyError::new("RcloneError", m.into())
}

/// Where pytts keeps its own things (settings.HOME) and what the process was started with.
pub struct Ctx<'a> {
    pub cfg: &'a Settings,
    pub env: &'a Env,
    pub home: &'a Path,
}

impl Ctx<'_> {
    fn text(&self, k: &str) -> String {
        crate::py::str_or_empty(self.cfg.get(k))
    }

    fn number(&self, k: &str, default: f64) -> f64 {
        let v = self.cfg.get(k);
        if v.truthy() {
            crate::py::number(v).unwrap_or(default)
        } else {
            default
        }
    }
}

fn runnable(p: &str) -> bool {
    fusion_config::path::is_file(p) && fusion_config::path::executable(p)
}

/// `exe(cfg)`: rclone_path, PYTTS_RCLONE, the one on PATH, else the one pytts fetched; "" for none.
pub fn exe(c: &Ctx) -> String {
    let mut env = Env::default();
    env.set("PATH", &crate::tools::path());
    let fetched = c
        .home
        .join("bin")
        .join(if cfg!(windows) {
            "rclone.exe"
        } else {
            "rclone"
        })
        .to_string_lossy()
        .to_string();
    [
        c.text("rclone_path"),
        c.env.get("PYTTS_RCLONE").unwrap_or_default().to_string(),
        fusion_config::path::which("rclone", &env).unwrap_or_default(),
        fetched,
    ]
    .into_iter()
    .find(|cand| !cand.is_empty() && runnable(cand))
    .unwrap_or_default()
}

/// `conf(cfg)`: rclone_config, else pytts' own (~/.config/pytts/rclone.conf).
pub fn conf(c: &Ctx) -> PathBuf {
    let p = c.text("rclone_config");
    if p.is_empty() {
        c.home.join("rclone.conf")
    } else {
        PathBuf::from(fusion_config::path::expanduser(&p, c.env))
    }
}

/// Where the password of Fusion's own rclone config is kept: an item in the OS secret store (ADR-039).
pub const CONF_PASS: &str = "rclone-pass";
/// The first line rclone writes in a config it has encrypted.
const ENCRYPTED: &[u8] = b"# Encrypted rclone configuration File";
static SEALING: Mutex<()> = Mutex::new(());

/// Whether rclone's config is Fusion's own (not one the user pointed rclone_config at).
fn own_conf(c: &Ctx) -> bool {
    conf(c) == c.home.join("rclone.conf")
}

/// Whether rclone encrypted this config; None when there is nothing to read.
pub fn encrypted(p: &Path) -> Option<bool> {
    let mut head = [0u8; ENCRYPTED.len()];
    let mut f = std::fs::File::open(p).ok()?;
    let n = f.read(&mut head).ok()?;
    (n > 0).then(|| head[..n] == *ENCRYPTED)
}

/// The variables every rclone run on Fusion's config gets. When the home keeps its secrets in the OS
/// store, Fusion's own config is encrypted (its remotes' passwords and tokens with it) and its password,
/// kept in the store, goes to rclone in RCLONE_CONFIG_PASS; rclone never asks for it.
pub fn env(c: &Ctx) -> Vec<(String, String)> {
    if !own_conf(c) {
        return Vec::new();
    }
    match seal_conf(c) {
        Ok(Some(p)) => vec![
            ("RCLONE_CONFIG_PASS".into(), p),
            ("RCLONE_ASK_PASSWORD".into(), "false".into()),
        ],
        Ok(None) => Vec::new(),
        Err(e) => {
            crate::logs::warning(&format!("rclone's config: {e}"));
            Vec::new()
        }
    }
}

/// The config's password, encrypting a plain config first when the home keeps its secrets in the store.
fn seal_conf(c: &Ctx) -> Result<Option<String>> {
    let _one = SEALING.lock().unwrap_or_else(|e| e.into_inner());
    let os = |e: std::io::Error| fusion_config::path::os_error(&e, CONF_PASS);
    let have = fusion_config::vault::read(c.home, CONF_PASS)
        .map_err(os)?
        .map(|b| String::from_utf8_lossy(&b).trim().to_string());
    let cf = conf(c);
    match encrypted(&cf) {
        Some(true) if have.is_none() => Err(rclone_error(
            "Fusion's rclone config is encrypted and its password isn't in the secret store: \
             add the remotes again in Storage",
        )),
        Some(false) if fusion_config::vault::active(c.home) => {
            let made = token_urlsafe(24)?;
            let Some(pass) = fusion_config::vault::create(c.home, CONF_PASS, made.as_bytes())
                .map_err(os)?
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            else {
                return Ok(have);
            };
            encrypt(c, &cf, &pass)?;
            Ok(Some(pass))
        }
        // (one made by 0.1.0 to 0.5.0 could be guessed: locked again)
        Some(true) => match crate::rclone_conf::settle(c.home) {
            Ok(pass) => Ok(pass),
            Err(e) => {
                crate::logs::warning(&format!("couldn't lock rclone.conf again: {e}"));
                crate::rclone_conf::opener(c.home).map_err(os)
            }
        },
        _ => Ok(have),
    }
}

/// `rclone config encryption set`, the new password typed in twice (rclone reads it from stdin when
/// that isn't a terminal). The config stays as it was when rclone doesn't encrypt it.
fn encrypt(c: &Ctx, cf: &Path, pass: &str) -> Result<()> {
    use std::io::Write;
    let rc = exe(c);
    if rc.is_empty() {
        return Ok(()); // (encrypted at the first run once rclone is installed)
    }
    let mut child = Command::new(&rc)
        .arg("--config")
        .arg(cf)
        .args(["config", "encryption", "set"])
        .env("PATH", crate::tools::path())
        .env_remove("RCLONE_CONFIG_PASS")
        .env_remove("RCLONE_PASSWORD_COMMAND")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
    if let Some(mut i) = child.stdin.take() {
        let _ = write!(i, "{pass}\n{pass}\n"); // (dropped here: rclone sees the end)
    }
    let out = child
        .wait_with_output()
        .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
    if encrypted(cf) == Some(true) {
        crate::logs::info("rclone's config is now encrypted; its password is in the secret store");
        return Ok(());
    }
    Err(rclone_error(format!(
        "couldn't encrypt rclone's config, so it stays as it was: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )))
}

fn platform() -> Result<String> {
    let os = match std::env::consts::OS {
        "macos" => "osx",
        "linux" => "linux",
        "windows" => "windows",
        "freebsd" => "freebsd",
        _ => "",
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "arm" => "arm-v7",
        _ => "",
    };
    if os.is_empty() || arch.is_empty() {
        return Err(rclone_error(format!(
            "no rclone build for {} {}: install it yourself (https://rclone.org/install/) and set rclone_path",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
    }
    Ok(format!("{os}-{arch}"))
}

fn get(url: &str) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| PyError::new("URLError", format!("<urlopen error {e}>")))?;
    resp.body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| PyError::new("URLError", format!("<urlopen error {e}>")))
}

/// `install(log)`: the official rclone build for this machine into ~/.config/pytts/bin, checked
/// against the release's SHA256SUMS.
pub fn install(home: &Path, log: &dyn Fn(&str)) -> Result<String> {
    use sha2::Digest;
    let version_txt =
        String::from_utf8_lossy(&get("https://downloads.rclone.org/version.txt")?).into_owned();
    let version = pycompat::strip(&version_txt)
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .to_string();
    let name = format!("rclone-{version}-{}.zip", platform()?);
    log(&format!("fusion: fetching {name}"));
    let blob = get(&format!("https://downloads.rclone.org/{version}/{name}"))?;
    let sums = String::from_utf8_lossy(&get(&format!(
        "https://downloads.rclone.org/{version}/SHA256SUMS"
    ))?)
    .into_owned();
    let want = sums
        .lines()
        .find(|l| pycompat::strip(l).ends_with(&name))
        .and_then(|l| l.split_whitespace().next())
        .map(String::from);
    let got = sha2::Sha256::digest(&blob)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if want.as_deref() != Some(got.as_str()) {
        return Err(rclone_error(format!(
            "{name}: its checksum doesn't match the release's SHA256SUMS; not installed"
        )));
    }
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(blob))
        .map_err(|e| PyError::new("BadZipFile", e.to_string()))?;
    let member = z
        .file_names()
        .filter_map(|n| n.ok().map(std::borrow::Cow::into_owned))
        .find(|n| matches!(n.rsplit('/').next(), Some("rclone" | "rclone.exe")))
        .ok_or_else(|| PyError::new("StopIteration", ""))?;
    let file = member.rsplit('/').next().unwrap_or("rclone").to_string();
    let dest = home.join("bin").join(file);
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let mut data = Vec::new();
    z.by_name(&member)
        .map_err(|e| PyError::new("BadZipFile", e.to_string()))?
        .read_to_end(&mut data)
        .map_err(|e| fusion_config::path::os_error(&e, &member))?;
    std::fs::write(&dest, data)
        .map_err(|e| fusion_config::path::os_error(&e, &dest.to_string_lossy()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
    }
    Ok(dest.to_string_lossy().to_string())
}

/// rclone processes going, by what started them (tag): a pause stops the copies to the default store.
static RUNNING: LazyLock<Mutex<HashMap<String, HashSet<u32>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// `stop_running(tag)`: the rclone processes started with this tag stopped (they end as if they
/// failed); how many there were.
pub fn stop_running(tag: &str) -> usize {
    let pids: Vec<u32> = RUNNING
        .lock()
        .map(|r| {
            r.get(tag)
                .map(|p| p.iter().copied().collect())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    for pid in &pids {
        terminate(*pid);
    }
    pids.len()
}

fn terminate(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(p) = i32::try_from(pid) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(p),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
    }
    // (Popen.terminate() there: TerminateProcess)
    #[cfg(not(unix))]
    fusion_config::win::kill(pid);
}

/// What a command printed and how it ended.
pub struct Ran {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn exit_code(st: std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = st.signal() {
            return Some(-sig);
        }
    }
    st.code()
}

/// A program run to its end (`timeout` seconds at most), its output read as it comes.
fn run_program(
    argv: &[String],
    env: &[(String, String)],
    timeout: f64,
    tag: Option<&str>,
) -> Result<(Ran, bool)> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .env("PATH", crate::tools::path())
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, &argv[0]))?;
    let pid = child.id();
    if let Some(t) = tag
        && let Ok(mut r) = RUNNING.lock()
    {
        r.entry(t.to_string()).or_default().insert(pid);
    }
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if start.elapsed().as_secs_f64() < timeout => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                timed_out = true;
                break child.wait().ok();
            }
            Err(_) => break None,
        }
    };
    if let Some(t) = tag
        && let Ok(mut r) = RUNNING.lock()
        && let Some(set) = r.get_mut(t)
    {
        set.remove(&pid);
    }
    let ran = Ran {
        code: status.and_then(exit_code),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    };
    Ok((ran, timed_out))
}

/// `run(cfg, *args, timeout, check)`: rclone with pytts' config; RcloneError when it fails.
pub fn run(c: &Ctx, args: &[&str], timeout: f64, check: bool, tag: Option<&str>) -> Result<Ran> {
    let rc = exe(c);
    if rc.is_empty() {
        return Err(rclone_error(
            "rclone isn't installed: Storage > Install rclone, or install it yourself and set rclone_path",
        ));
    }
    let cf = conf(c);
    if let Some(d) = cf.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let mut argv = vec![
        rc.clone(),
        "--config".into(),
        cf.to_string_lossy().to_string(),
    ];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let t = Instant::now();
    let (p, timed_out) = run_program(&argv, &env(c), timeout, tag)?;
    if timed_out {
        let head: Vec<String> = args.iter().take(3).map(|a| (*a).to_string()).collect();
        crate::logs::warning(&format!(
            "rclone {}: still running after {timeout:.0} s, stopped",
            crate::logs::command_line(&head)
        ));
        return Err(rclone_error(format!(
            "rclone {} took longer than {timeout:.0}s",
            args.first().copied().unwrap_or_default()
        )));
    }
    let mut logged = vec![rc];
    logged.extend(args.iter().map(|a| (*a).to_string()));
    crate::logs::ran(&logged, t.elapsed().as_secs_f64(), p.code, &p.stderr);
    if check && p.code != Some(0) {
        return Err(rclone_error(failure(args, &p)));
    }
    Ok(p)
}

/// rclone's own log prefix ("2026/11/30 09:03:44 NOTICE: "): left out of what pytts says, so the
/// same failure reads the same each time (and is said once).
fn stamp() -> &'static pycompat::re::Re {
    pycompat::re!(r"^\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)? (?:[A-Z]+\s*: )?")
}

/// `_failure(args, p)`: what a failed rclone says, its last line.
fn failure(args: &[&str], p: &Ran) -> String {
    let text = if p.stderr.is_empty() {
        &p.stdout
    } else {
        &p.stderr
    };
    let lines: Vec<&str> = pycompat::splitlines(pycompat::strip(text));
    let last = lines.last().map_or_else(
        || format!("exit {}", p.code.map_or("None".into(), |c| c.to_string())),
        |l| stamp().sub_with(l, 1, |_| String::new()),
    );
    let first2 = args.iter().take(2).copied().collect::<Vec<_>>().join(" ");
    format!("rclone {first2}: {last}")
}

/// `_partial(out)`: what `rclone lsjson` wrote before it failed (it stops before the closing
/// bracket): the entries, or none.
fn partial(out: &str) -> Vec<Py> {
    let text = pycompat::strip(out);
    if !text.starts_with('[') {
        return Vec::new();
    }
    for attempt in [
        text.to_string(),
        format!("{}\n]", text.trim_end_matches(',')),
    ] {
        if let Ok(v) = pycompat::json_loads(&attempt) {
            return match v {
                Py::List(items) => items
                    .into_iter()
                    .filter(|x| matches!(x, Py::Dict(_)))
                    .collect(),
                _ => Vec::new(),
            };
        }
    }
    Vec::new()
}

/// `listing(cfg, *args)`: `rclone lsjson ...` as (entries, a note). Where some folders can't be
/// read (a NAS's system folders: permission denied), rclone still writes what it could list and
/// then fails: that listing stands, and the note says which folders it couldn't read. Nothing
/// listed at all (the folder isn't there, the remote can't be reached): the error.
pub fn listing(
    c: &Ctx,
    args: &[&str],
    timeout: f64,
    tag: Option<&str>,
) -> Result<(Vec<Py>, String)> {
    let p = run(c, args, timeout, false, tag)?;
    if p.code == Some(0) {
        let text = if p.stdout.is_empty() {
            "null"
        } else {
            &p.stdout
        };
        let v = pycompat::json_loads(text).map_err(|_| {
            let head: String = p.stdout.chars().take(200).collect();
            rclone_error(format!(
                "rclone {}: unexpected output {}",
                args.first().copied().unwrap_or_default(),
                pycompat::str_repr(&head)
            ))
        })?;
        return Ok((crate::py::iter_or_empty(Some(&v))?, String::new()));
    }
    let items = partial(&p.stdout);
    if items.is_empty() {
        return Err(rclone_error(failure(args, &p)));
    }
    let mut bad: Vec<(String, String)> = Vec::new();
    for line in p.stderr.lines() {
        if let Some(m) = pycompat::re!(r"ERROR : (.*?): error listing: (.*)$").search(line) {
            let (d, why) = (
                m.group(1).unwrap_or("").to_string(),
                m.group(2).unwrap_or("").trim().to_string(),
            );
            if !bad.iter().any(|b| b.0 == d) {
                bad.push((d, why));
            }
        }
    }
    let counted = pycompat::re!(r"Failed to \w+ with (\d+) errors")
        .search(&p.stderr)
        .and_then(|m| m.group(1).and_then(|x| x.parse::<usize>().ok()))
        .unwrap_or(0);
    let n = bad.len().max(counted).max(1);
    let why = match bad.last() {
        Some((_, w)) => w.rsplit(": ").next().unwrap_or("").to_string(),
        None => failure(args, &p)
            .rsplit(": ")
            .next()
            .unwrap_or("")
            .to_string(),
    };
    let names: Vec<&str> = bad.iter().map(|b| b.0.as_str()).collect();
    let shown = if names.is_empty() {
        String::new()
    } else {
        format!(
            ": {}{}",
            names[..names.len().min(3)].join(", "),
            if names.len() > 3 { ", …" } else { "" }
        )
    };
    Ok((
        items,
        format!(
            "{n} folder{} couldn't be read ({why}){shown}; the rest was listed",
            if n != 1 { "s" } else { "" }
        ),
    ))
}

/// `run(..., json_out=True)`.
pub fn run_json(c: &Ctx, args: &[&str], timeout: f64, tag: Option<&str>) -> Result<Py> {
    let p = run(c, args, timeout, true, tag)?;
    let text = if p.stdout.is_empty() {
        "null"
    } else {
        &p.stdout
    };
    pycompat::json_loads(text).map_err(|_| {
        let head: String = p.stdout.chars().take(200).collect();
        rclone_error(format!(
            "rclone {}: unexpected output {}",
            args.first().copied().unwrap_or_default(),
            pycompat::str_repr(&head)
        ))
    })
}

/// `user_config(cfg)`: your own rclone config, when it isn't the one pytts uses and has remotes.
pub fn user_config(c: &Ctx) -> Option<Py> {
    let rc = exe(c);
    if rc.is_empty() {
        return None;
    }
    let (p, _) = run_program(
        &[rc.clone(), "config".into(), "file".into()],
        &[],
        20.0,
        None,
    )
    .ok()?;
    let lines: Vec<&str> = p
        .stdout
        .lines()
        .map(pycompat::strip)
        .filter(|l| !l.is_empty())
        .collect();
    let path = PathBuf::from(fusion_config::path::expanduser(lines.last()?, c.env));
    let ours = conf(c);
    let same = std::fs::canonicalize(&path).ok() == std::fs::canonicalize(&ours).ok()
        && std::fs::canonicalize(&path).is_ok();
    if !path.is_file() || same {
        return None;
    }
    let (q, _) = run_program(
        &[
            rc,
            "--config".into(),
            path.to_string_lossy().to_string(),
            "listremotes".into(),
        ],
        &[],
        20.0,
        None,
    )
    .ok()?;
    let names: Vec<String> = q
        .stdout
        .lines()
        .map(pycompat::strip)
        .filter(|l| !l.is_empty())
        .map(|l| l.trim_end_matches(':').to_string())
        .collect();
    if names.is_empty() {
        return None;
    }
    Some(dict([
        ("path", s(path.to_string_lossy())),
        ("remotes", crate::py::strs(&names)),
    ]))
}

/// `version(cfg)`: rclone's first line ("rclone v1.71.2"), "" when it can't say.
pub fn version(c: &Ctx) -> String {
    match run(c, &["version"], 20.0, true, None) {
        Ok(p) => p
            .stdout
            .lines()
            .next()
            .map(|l| pycompat::strip(l).to_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    }
}

/// The backends most people want, first in the app's list.
pub const POPULAR: [&str; 20] = [
    "drive",
    "s3",
    "onedrive",
    "dropbox",
    "sftp",
    "smb",
    "webdav",
    "b2",
    "box",
    "pcloud",
    "mega",
    "ftp",
    "azureblob",
    "google cloud storage",
    "protondrive",
    "koofr",
    "jottacloud",
    "seafile",
    "http",
    "local",
];

const KINDS: [(&str, &[&str]); 4] = [
    (
        "Cloud drives",
        &[
            "drive",
            "onedrive",
            "dropbox",
            "box",
            "pcloud",
            "mega",
            "protondrive",
            "koofr",
            "jottacloud",
            "yandex",
            "mailru",
            "putio",
            "pikpak",
            "premiumizeme",
            "seafile",
            "sharefile",
            "sugarsync",
            "zoho",
            "hidrive",
            "iclouddrive",
            "filefabric",
            "opendrive",
            "quatrix",
            "linkbox",
            "gofile",
            "pixeldrain",
            "ulozto",
            "uptobox",
            "internetarchive",
            "google photos",
            "fichier",
            "filescom",
            "imagekit",
            "cloudinary",
        ],
    ),
    (
        "Object storage (buckets)",
        &[
            "s3",
            "b2",
            "google cloud storage",
            "azureblob",
            "azurefiles",
            "swift",
            "oracleobjectstorage",
            "qingstor",
            "storj",
            "sia",
            "netstorage",
        ],
    ),
    (
        "Servers and NAS",
        &["sftp", "smb", "ftp", "webdav", "http", "hdfs", "local"],
    ),
    (
        "Built on another remote",
        &[
            "crypt", "chunker", "compress", "hasher", "union", "combine", "alias", "cache",
        ],
    ),
];

pub fn kind_of(name: &str) -> &'static str {
    KINDS
        .iter()
        .find(|(_, names)| names.contains(&name))
        .map_or("More", |(k, _)| k)
}

static PROVIDERS: LazyLock<Mutex<HashMap<String, Vec<Py>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn g<'a>(v: &'a Py, k: &str) -> &'a Py {
    crate::py::get_or_none(v, k)
}

/// `providers(cfg)`: rclone's backends and their options (which are needed, which are secrets,
/// which only some providers of a backend have).
pub fn providers(c: &Ctx) -> Result<Vec<Py>> {
    let key = exe(c);
    if let Ok(cache) = PROVIDERS.lock()
        && let Some(got) = cache.get(&key)
    {
        return Ok(got.clone());
    }
    let raw = run_json(c, &["config", "providers"], 300.0, None)?;
    let raw = crate::py::iter_or_empty(Some(&raw))?;
    let mut out = Vec::new();
    for p in &raw {
        let name = crate::py::get_attr(p, "Name")?.clone();
        let mut options = Vec::new();
        for o in crate::py::iter_or_empty(Some(g(p, "Options")))? {
            if g(&o, "Hide").truthy() {
                continue;
            }
            let examples: Vec<Py> = crate::py::iter_or_empty(Some(g(&o, "Examples")))?
                .iter()
                .map(|e| {
                    dict([
                        ("value", g(e, "Value").clone()),
                        ("help", or_default(e, "Help", s(""))),
                        ("provider", or_empty(g(e, "Provider"))),
                    ])
                })
                .collect();
            options.push(dict([
                ("name", crate::py::get_attr(&o, "Name")?.clone()),
                (
                    "help",
                    s(pycompat::strip(&crate::py::str_or_empty(g(&o, "Help")))),
                ),
                ("default", g(&o, "Default").clone()),
                ("required", Py::Bool(g(&o, "Required").truthy())),
                ("password", Py::Bool(g(&o, "IsPassword").truthy())),
                (
                    "sensitive",
                    Py::Bool(g(&o, "Sensitive").truthy() || g(&o, "IsPassword").truthy()),
                ),
                ("advanced", Py::Bool(g(&o, "Advanced").truthy())),
                ("exclusive", Py::Bool(g(&o, "Exclusive").truthy())),
                ("type", or_default(&o, "Type", s("string"))),
                ("provider", or_empty(g(&o, "Provider"))),
                ("examples", Py::List(examples)),
            ]));
        }
        let popular = POPULAR
            .iter()
            .position(|x| Py::Str((*x).to_string()) == name)
            .map_or(Py::None, |i| int(i as i64));
        out.push(dict([
            ("name", name.clone()),
            ("description", or_default(p, "Description", s(""))),
            ("prefix", or_default(p, "Prefix", name.clone())),
            ("kind", s(kind_of(&name.to_str()))),
            ("popular", popular),
            ("options", Py::List(options)),
        ]));
    }
    out.sort_by(|a, b| {
        let key = |p: &Py| {
            let pop = g(p, "popular");
            (
                matches!(pop, Py::None),
                db_int(pop),
                pycompat::lower(&g(p, "description").to_str()),
            )
        };
        key(a).cmp(&key(b))
    });
    if let Ok(mut cache) = PROVIDERS.lock() {
        cache.insert(key, out.clone());
    }
    Ok(out)
}

fn db_int(v: &Py) -> i64 {
    crate::db::i(v).unwrap_or(0)
}

/// `d.get(k, default)`.
fn or_default(d: &Py, k: &str, default: Py) -> Py {
    crate::py::get(d, k).cloned().unwrap_or(default)
}

/// `v or ""`.
fn or_empty(v: &Py) -> Py {
    if v.truthy() { v.clone() } else { s("") }
}

fn redact(name: &str, value: &Py, secret: &HashSet<String>) -> Py {
    let empty = matches!(value, Py::None) || *value == s("");
    if (secret.contains(name) || sensitive(name)) && !empty {
        s("***")
    } else {
        value.clone()
    }
}

fn dump(c: &Ctx) -> Result<Dict> {
    match run_json(c, &["config", "dump"], 300.0, None)? {
        Py::Dict(d) => Ok(d),
        x if !x.truthy() => Ok(Dict::new()),
        other => Err(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'items'", other.type_name()),
        )),
    }
}

fn sensitive_names(c: &Ctx, kind: Option<&str>) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    for p in providers(c)? {
        if kind.is_some_and(|k| g(&p, "name").to_str() != k) {
            continue;
        }
        for o in crate::py::iter_or_empty(Some(g(&p, "options")))? {
            if g(&o, "sensitive").truthy() {
                out.insert(g(&o, "name").to_str());
            }
        }
    }
    Ok(out)
}

/// `remotes(cfg)`: the remotes in pytts' rclone config, secrets hidden.
pub fn remotes(c: &Ctx) -> Result<Vec<Py>> {
    if exe(c).is_empty() || !conf(c).is_file() {
        return Ok(Vec::new());
    }
    let d = dump(c)?;
    let secret = if d.is_empty() {
        HashSet::new()
    } else {
        sensitive_names(c, None)?
    };
    let keys = keys(c.home);
    let mut names: Vec<(String, Py)> = d.iter().map(|(k, v)| (k.to_str(), v.clone())).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (name, opts) in names {
        let mut opts = match opts {
            Py::Dict(o) => o,
            _ => Dict::new(),
        };
        let kind = opts.remove_str("type").unwrap_or_else(|| s(""));
        let mut shown = Dict::new();
        for (k, v) in opts.iter() {
            shown.insert(k.clone(), redact(&k.to_str(), v, &secret));
        }
        let part_of = keys
            .iter()
            .find(|(st, _)| name == format!("{st}-chunks"))
            .map_or(Py::None, |(st, _)| s(st.clone()));
        out.push(dict([
            ("name", s(name.clone())),
            ("type", kind),
            ("options", Py::Dict(shown)),
            ("store", Py::Bool(keys.iter().any(|(k, _)| *k == name))),
            ("part_of", part_of),
        ]));
    }
    Ok(out)
}

fn option_name(k: &str) -> bool {
    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `_params(params)`: name=value arguments (booleans as true / false; empty ones left out).
fn params(p: &Dict) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for (k, v) in p.iter() {
        let ks = k.to_str();
        if !option_name(&ks) {
            return Err(PyError::new(
                "ValueError",
                format!("{} isn't an rclone option name", k.repr()),
            ));
        }
        if matches!(v, Py::None) || *v == s("") {
            continue;
        }
        let text = match v {
            Py::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            other => other.to_str(),
        };
        out.push(format!("{ks}={text}"));
    }
    Ok(out)
}

/// `_state(raw)`: rclone's answer to a non-interactive config step: done, or the next question.
fn state(raw: &Py) -> Result<Py> {
    let empty = Py::Dict(Dict::new());
    let raw = if raw.truthy() { raw } else { &empty };
    let get = |k: &str| crate::py::get_attr(raw, k).cloned();
    if !get("State")?.truthy() {
        return Ok(dict([
            ("done", Py::Bool(true)),
            ("error", or_empty(&get("Error")?)),
        ]));
    }
    let o = get("Option")?;
    let o = if o.truthy() { o } else { Py::Dict(Dict::new()) };
    let examples: Vec<Py> = crate::py::iter_or_empty(Some(g(&o, "Examples")))?
        .iter()
        .map(|e| {
            dict([
                ("value", g(e, "Value").clone()),
                ("help", or_default(e, "Help", s(""))),
            ])
        })
        .collect();
    Ok(dict([
        ("done", Py::Bool(false)),
        ("state", get("State")?),
        ("error", or_empty(&get("Error")?)),
        (
            "question",
            dict([
                ("name", or_default(&o, "Name", s(""))),
                (
                    "help",
                    s(pycompat::strip(&crate::py::str_or_empty(g(&o, "Help")))),
                ),
                ("default", g(&o, "Default").clone()),
                ("type", or_default(&o, "Type", s("string"))),
                ("password", Py::Bool(g(&o, "IsPassword").truthy())),
                ("required", Py::Bool(g(&o, "Required").truthy())),
                ("exclusive", Py::Bool(g(&o, "Exclusive").truthy())),
                ("examples", Py::List(examples)),
            ]),
        ),
    ]))
}

/// `check_name(name)`: a remote's name, or ValueError.
pub fn check_name(name: &str) -> Result<String> {
    let name = pycompat::strip(name).to_string();
    let ok = pycompat::re!(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,62}")
        .fullmatch(&name)
        .is_some();
    if !ok {
        return Err(PyError::new(
            "ValueError",
            "a remote's name: letters, digits, _ . - (no spaces or colons)",
        ));
    }
    Ok(name)
}

pub fn create(c: &Ctx, name: &str, kind: &str, p: &Dict) -> Result<Py> {
    let name = check_name(name)?;
    if remotes(c)?.iter().any(|r| g(r, "name").to_str() == name) {
        return Err(PyError::new(
            "ValueError",
            format!("there's already a remote called {name}"),
        ));
    }
    let ps = params(p)?;
    let mut args: Vec<&str> = vec!["config", "create", &name, kind];
    args.extend(ps.iter().map(String::as_str));
    args.extend(["--non-interactive", "--obscure"]);
    state(&run_json(c, &args, 600.0, None)?)
}

/// `answer(cfg, name, state, result)`: a remote's set-up continued with the answer to its question.
pub fn answer(c: &Ctx, name: &str, st: &str, result: &Py) -> Result<Py> {
    let name = check_name(name)?;
    let res = match result {
        Py::None => String::new(),
        Py::Bool(b) => if *b { "true" } else { "false" }.into(),
        other => other.to_str(),
    };
    state(&run_json(
        c,
        &[
            "config",
            "update",
            &name,
            "--continue",
            "--state",
            st,
            "--result",
            &res,
            "--non-interactive",
        ],
        900.0,
        None,
    )?)
}

/// `detail(cfg, name)`: one remote as set, secrets left out (`secret_set` names those with a value).
pub fn detail(c: &Ctx, name: &str) -> Result<Py> {
    let name = check_name(name)?;
    let d = dump(c)?;
    let Some(Py::Dict(opts)) = d.get_str(&name).cloned() else {
        return Err(PyError::new("KeyError", format!("no remote called {name}")));
    };
    let mut opts = opts;
    let kind = opts.remove_str("type").unwrap_or_else(|| s(""));
    let secret = sensitive_names(c, Some(&kind.to_str()))?;
    let hidden: Vec<String> = opts
        .iter()
        .filter(|(k, v)| {
            let k = k.to_str();
            (secret.contains(&k) || sensitive(&k)) && !(matches!(v, Py::None) || *v == s(""))
        })
        .map(|(k, _)| k.to_str())
        .collect();
    let mut shown = Dict::new();
    for (k, v) in opts.iter() {
        if !hidden.contains(&k.to_str()) {
            shown.insert(k.clone(), v.clone());
        }
    }
    let mut sorted = hidden.clone();
    sorted.sort();
    Ok(dict([
        ("name", s(name.clone())),
        ("type", kind),
        ("options", Py::Dict(shown)),
        ("secret_set", crate::py::strs(&sorted)),
        (
            "store",
            Py::Bool(keys(c.home).iter().any(|(k, _)| *k == name)),
        ),
    ]))
}

/// `update(cfg, name, params, clear)`: a secret given as KEEP (or empty) stays as it is.
pub fn update(c: &Ctx, name: &str, p: &Dict, clear: &[String]) -> Result<Py> {
    let mut kept = Dict::new();
    for (k, v) in p.iter() {
        if *v != s(KEEP) {
            kept.insert(k.clone(), v.clone());
        }
    }
    let mut args = params(&kept)?;
    for k in clear {
        if option_name(k) && kept.get(&s(k.clone())).is_none() {
            args.push(format!("{k}="));
        }
    }
    if args.is_empty() {
        return Ok(dict([("done", Py::Bool(true)), ("error", s(""))]));
    }
    let name = check_name(name)?;
    let mut all: Vec<&str> = vec!["config", "update", &name];
    all.extend(args.iter().map(String::as_str));
    all.extend(["--non-interactive", "--obscure"]);
    state(&run_json(c, &all, 600.0, None)?)
}

const BUILT_ON: [&str; 2] = ["remote", "upstreams"];

/// The part of a combine/union entry naming a remote (`dir=remote:path` -> `remote:path`).
fn base_part(part: &str) -> &str {
    let head = part.split(':').next().unwrap_or_default();
    if head.contains('=') {
        part.split_once('=').map_or(part, |(_, r)| r)
    } else {
        part
    }
}

fn bases(opts: &Dict) -> Vec<String> {
    let mut out = Vec::new();
    for k in BUILT_ON {
        let v = opts
            .get_str(k)
            .map(crate::py::str_or_empty)
            .unwrap_or_default();
        for part in v.split_whitespace() {
            if let Some(m) = remote_rx().search(base_part(part)) {
                out.push(m.group(1).unwrap_or_default().to_string());
            }
        }
    }
    out
}

/// `export_remote(cfg, name)`: a remote and the ones it's built on, as rclone keeps them, to set
/// up on another node (a local folder isn't: its paths mean nothing there).
pub fn export_remote(c: &Ctx, name: &str) -> Result<Vec<Py>> {
    let d = dump(c)?;
    let mut out = Vec::new();
    let mut todo = vec![check_name(name)?];
    let mut seen = HashSet::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(n.clone()) {
            continue;
        }
        let Some(Py::Dict(opts)) = d.get_str(&n).cloned() else {
            return Err(PyError::new("KeyError", format!("no remote called {n}")));
        };
        let mut opts = opts;
        let kind = opts.remove_str("type").unwrap_or_else(|| s(""));
        if kind == s("local") {
            return Err(PyError::new(
                "ValueError",
                format!(
                    "{n} is a folder on this computer: set it up on each node itself (its paths are this computer's)"
                ),
            ));
        }
        todo.extend(bases(&opts));
        out.push(dict([
            ("name", s(n)),
            ("type", kind),
            ("options", Py::Dict(opts)),
        ]));
    }
    Ok(out)
}

/// `import_remotes(cfg, sections, replace)`: remotes another node shares, each made here as it is
/// there: made, same, or different (another of that name here: kept, unless replace).
pub fn import_remotes(c: &Ctx, sections: &[Py], replace: bool) -> Result<Dict> {
    let kinds: HashSet<String> = providers(c)?
        .iter()
        .map(|p| g(p, "name").to_str())
        .collect();
    let d = if conf(c).is_file() {
        dump(c)?
    } else {
        Dict::new()
    };
    let mut out = Dict::new();
    for sec in sections.iter().rev() {
        let name = check_name(&crate::py::str_or_empty(g(sec, "name")))?;
        let kind = crate::py::str_or_empty(g(sec, "type"));
        let mut opts = Dict::new();
        if let Py::Dict(o) = g(sec, "options") {
            for (k, v) in o.iter() {
                opts.insert(s(k.to_str()), s(v.to_str()));
            }
        }
        if !kinds.contains(&kind) || kind == "local" {
            let shown = if kind.is_empty() { "?" } else { &kind };
            return Err(PyError::new(
                "ValueError",
                format!("{name}: a {shown} remote can't be shared"),
            ));
        }
        for k in BUILT_ON {
            let v = opts.get_str(k).map(Py::to_str).unwrap_or_default();
            for part in v.split_whitespace() {
                if remote_rx().search(base_part(part)).is_none() {
                    return Err(PyError::new(
                        "ValueError",
                        format!(
                            "{name}: built on {}, not on another remote",
                            pycompat::str_repr(part)
                        ),
                    ));
                }
            }
        }
        if let Some(have) = d.get_str(&name) {
            let mut mine = Dict::new();
            mine.insert(s("type"), s(kind.clone()));
            for (k, v) in opts.iter() {
                mine.insert(k.clone(), v.clone());
            }
            let mut theirs = Dict::new();
            if let Py::Dict(h) = have {
                for (k, v) in h.iter() {
                    theirs.insert(k.clone(), s(v.to_str()));
                }
            }
            let same =
                mine.len() == theirs.len() && mine.iter().all(|(k, v)| theirs.get(k) == Some(v));
            if same {
                out.insert(s(name.clone()), s("same"));
                continue;
            }
            if !replace {
                out.insert(s(name.clone()), s("different"));
                continue;
            }
            run(c, &["config", "delete", &name], 300.0, true, None)?;
        }
        let ps = params(&opts)?;
        let mut args: Vec<&str> = vec!["config", "create", &name, &kind];
        args.extend(ps.iter().map(String::as_str));
        args.extend(["--non-interactive", "--no-obscure"]);
        run_json(c, &args, 120.0, None)?;
        out.insert(s(name.clone()), s("made"));
    }
    Ok(out)
}

/// `about(cfg, remote)`: how much room a remote has, when its backend says.
pub fn about(c: &Ctx, remote: &str) -> Result<Option<Py>> {
    let target = if remote.contains(':') {
        remote.to_string()
    } else {
        format!("{}:", check_name(remote)?)
    };
    let Ok(got) = run_json(c, &["about", &target, "--json"], 45.0, None) else {
        return Ok(None);
    };
    let mut out = Dict::new();
    for k in ["total", "used", "free", "trashed", "other", "objects"] {
        let v = g(&got, k);
        if !matches!(v, Py::None) {
            out.insert(s(k), v.clone());
        }
    }
    Ok((!out.is_empty()).then_some(Py::Dict(out)))
}

pub fn delete(c: &Ctx, name: &str) -> Result<()> {
    run(
        c,
        &["config", "delete", &check_name(name)?],
        300.0,
        true,
        None,
    )?;
    let mut k = keys(c.home);
    if k.iter().any(|(n, _)| n == name) {
        k.retain(|(n, _)| n != name);
        write_keys(c.home, &k)?;
    }
    Ok(())
}

/// `test(cfg, remote, room)`: can it be reached (what's at its top; with room, how much space).
pub fn test(c: &Ctx, remote: &str, room: bool) -> Result<Py> {
    let target = if remote.contains(':') {
        remote.to_string()
    } else {
        format!("{}:", check_name(remote)?)
    };
    let t = fusion_catalogue::clock::time();
    let secs = || {
        float(pycompat::round_float(
            fusion_catalogue::clock::time() - t,
            2,
        ))
    };
    let items = match run_json(
        c,
        &["lsjson", &target, "--max-depth", "1", "--no-mimetype"],
        60.0,
        None,
    ) {
        Ok(v) => crate::py::iter_or_empty(Some(&v))?,
        Err(e) if e.kind == "RcloneError" => {
            return Ok(dict([
                ("ok", Py::Bool(false)),
                ("error", s(e.message)),
                ("seconds", secs()),
            ]));
        }
        Err(e) => return Err(e),
    };
    let folders = items.iter().filter(|i| g(i, "IsDir").truthy()).count();
    let mut out = Dict::new();
    out.insert(s("ok"), Py::Bool(true));
    out.insert(s("entries"), int(items.len() as i64));
    out.insert(s("folders"), int(folders as i64));
    out.insert(s("seconds"), secs());
    if room {
        let top = format!("{}:", target.split(':').next().unwrap_or_default());
        out.insert(s("about"), about(c, &top)?.unwrap_or(Py::None));
    }
    Ok(Py::Dict(out))
}

/// `browse(cfg, path, dirs_only)`: one level of a remote path, folders first.
pub fn browse(c: &Ctx, path: &str, dirs_only: bool) -> Result<Vec<Py>> {
    if remote_rx().search(path).is_none() {
        return Err(PyError::new(
            "ValueError",
            "a remote path, like gdrive:Recordings",
        ));
    }
    let mut args = vec!["lsjson", path, "--max-depth", "1", "--no-mimetype"];
    if dirs_only {
        args.push("--dirs-only");
    }
    let (rows, _note) = listing(c, &args, 120.0, None)?;
    let base = if path.ends_with(':') || path.ends_with('/') {
        path.to_string()
    } else {
        format!("{path}/")
    };
    let mut out: Vec<Py> = Vec::new();
    for r in rows {
        let name = crate::py::get_attr(&r, "Name")?.to_str();
        out.push(dict([
            ("name", s(name.clone())),
            ("path", s(format!("{base}{name}"))),
            ("dir", Py::Bool(g(&r, "IsDir").truthy())),
            ("size", g(&r, "Size").clone()),
            ("modified", g(&r, "ModTime").clone()),
        ]));
    }
    out.sort_by(|a, b| {
        let key = |r: &Py| {
            (
                !g(r, "dir").truthy(),
                pycompat::lower(&g(r, "name").to_str()),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(out)
}

// --------------------------------------------------------------------------- the secure store

/// `_keys()`: the stores' passwords (storage-keys.json), in order.
pub fn keys(home: &Path) -> Vec<(String, Py)> {
    let Ok(text) = fusion_config::vault::read_to_string(home, KEYS_FILE) else {
        return Vec::new();
    };
    match pycompat::json_loads(&text) {
        Ok(Py::Dict(d)) => d.iter().map(|(k, v)| (k.to_str(), v.clone())).collect(),
        _ => Vec::new(),
    }
}

fn write_keys(home: &Path, k: &[(String, Py)]) -> Result<()> {
    let p = home.join(KEYS_FILE);
    std::fs::create_dir_all(home)
        .map_err(|e| fusion_config::path::os_error(&e, &home.to_string_lossy()))?;
    let tmp = home.join("storage-keys.tmp");
    let mut d = Dict::new();
    for (n, v) in k {
        d.insert(s(n.clone()), v.clone());
    }
    let text = pycompat::json_dumps_opts(
        &Py::Dict(d),
        &pycompat::JsonOpts {
            ensure_ascii: true,
            indent: Some(1),
            separators: None,
            sort_keys: false,
        },
    )
    .map_err(|e| PyError::new("TypeError", e))?;
    // the OS's secret store when the home keeps its secrets there
    if fusion_config::vault::write(home, KEYS_FILE, text.as_bytes())
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?
    {
        return Ok(());
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o
        .open(&tmp)
        .map_err(|e| fusion_config::path::os_error(&e, &tmp.to_string_lossy()))?;
    std::io::Write::write_all(&mut f, text.as_bytes())
        .map_err(|e| fusion_config::path::os_error(&e, &tmp.to_string_lossy()))?;
    drop(f);
    std::fs::rename(&tmp, &p)
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// `secrets.token_urlsafe(n)`.
pub fn token_urlsafe(n: usize) -> Result<String> {
    use base64::Engine;
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| PyError::new("OSError", e.to_string()))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

/// `make_store(cfg, name, base, chunk_size)`: NAME (crypt) over NAME-chunks (chunker) over BASE.
/// Returns the two passwords (keep them).
pub fn make_store(c: &Ctx, name: &str, base: &str, chunk_size: &str) -> Result<Py> {
    let made = (token_urlsafe(24)?, token_urlsafe(24)?);
    make_store_with(c, name, base, chunk_size, made)
}

/// The same with passwords of the caller's: the password and the salt.
pub fn make_store_with(
    c: &Ctx,
    name: &str,
    base: &str,
    chunk_size: &str,
    (password, salt): (String, String),
) -> Result<Py> {
    let name = check_name(name)?;
    if remote_rx().search(base).is_none() {
        return Err(PyError::new(
            "ValueError",
            "where the store's chunks go: a remote path, like gdrive:pytts-store",
        ));
    }
    if pycompat::re!(r"\d+(\.\d+)?[KMG]?")
        .fullmatch(chunk_size)
        .is_none()
    {
        return Err(PyError::new("ValueError", "chunk size: like 64M or 1G"));
    }
    let have: HashSet<String> = remotes(c)?.iter().map(|r| g(r, "name").to_str()).collect();
    let chunks = format!("{name}-chunks");
    if have.contains(&name) || have.contains(&chunks) {
        return Err(PyError::new(
            "ValueError",
            format!("{name} (or {chunks}) is already a remote"),
        ));
    }
    run(
        c,
        &[
            "config",
            "create",
            &chunks,
            "chunker",
            &format!("remote={base}"),
            &format!("chunk_size={chunk_size}"),
            "hash_type=md5",
            "--non-interactive",
        ],
        300.0,
        true,
        None,
    )?;
    let made = run(
        c,
        &[
            "config",
            "create",
            &name,
            "crypt",
            &format!("remote={chunks}:"),
            &format!("password={password}"),
            &format!("password2={salt}"),
            "filename_encryption=standard",
            "directory_name_encryption=true",
            "--non-interactive",
            "--obscure",
        ],
        300.0,
        true,
        None,
    );
    if let Err(e) = made {
        let _ = run(c, &["config", "delete", &chunks], 300.0, false, None);
        return Err(e);
    }
    let mut k = keys(c.home);
    k.retain(|(n, _)| *n != name);
    k.push((
        name.clone(),
        dict([
            ("password", s(password.clone())),
            ("salt", s(salt.clone())),
            ("base", s(base)),
            ("chunk_size", s(chunk_size)),
            ("made", float(fusion_catalogue::clock::time())),
        ]),
    ));
    write_keys(c.home, &k)?;
    Ok(dict([
        ("name", s(name)),
        ("base", s(base)),
        ("chunk_size", s(chunk_size)),
        ("password", s(password)),
        ("salt", s(salt)),
    ]))
}

pub fn store_keys(home: &Path, name: &str) -> Result<Py> {
    let Some((_, k)) = keys(home)
        .into_iter()
        .find(|(n, v)| n == name && v.truthy())
    else {
        return Err(PyError::new(
            "KeyError",
            format!("{name} isn't a store made here"),
        ));
    };
    let mut d = Dict::new();
    d.insert(s("name"), s(name));
    for x in ["password", "salt", "base", "chunk_size"] {
        d.insert(s(x), crate::py::get_attr(&k, x)?.clone());
    }
    Ok(Py::Dict(d))
}

// --------------------------------------------------------------------------- remote recordings

/// `is_remote(path, names)`: remote:path (of one of `names`, when given).
pub fn is_remote(path: &str, names: Option<&[String]>) -> bool {
    let Some(m) = remote_rx().search(path) else {
        return false;
    };
    let r = m.group(1).unwrap_or_default();
    if r.chars().count() == 1 && cfg!(windows) {
        return false;
    }
    names.is_none_or(|n| n.iter().any(|x| x == r))
}

/// `looks_remote(path)`: remote:path, not a folder here.
pub fn looks_remote(path: &str, env: &Env) -> bool {
    if !is_remote(path, None)
        || path.starts_with('/')
        || path.starts_with('~')
        || pycompat::re!(r"^[A-Za-z]:[\\/]").search(path).is_some()
    {
        return false;
    }
    !fusion_config::path::is_dir(&fusion_config::path::expanduser(path, env))
}

/// `split(uri)`: (remote, path without leading slashes).
pub fn split(uri: &str) -> Result<(String, String)> {
    let Some(m) = remote_rx().search(uri) else {
        return Err(PyError::new(
            "ValueError",
            format!("{} isn't remote:path", pycompat::str_repr(uri)),
        ));
    };
    Ok((
        m.group(1).unwrap_or_default().to_string(),
        m.group(2)
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_string(),
    ))
}

/// `_epoch(text)`: rclone's ModTime as seconds (its nanoseconds cut to microseconds); 0 for none.
pub fn epoch(text: &Py) -> f64 {
    let mut t = crate::py::str_or_empty(text);
    if let Some(m) = pycompat::re!(r"(.*T\d\d:\d\d:\d\d)(\.\d+)?(.*)$").search(&t)
        && let Some(frac) = m.group(2)
    {
        let cut: String = frac.chars().take(7).collect();
        t = format!(
            "{}{cut}{}",
            m.group(1).unwrap_or_default(),
            m.group(3).unwrap_or_default()
        );
    }
    pycompat::datetime::fromisoformat(&t.replace('Z', "+00:00"))
        .and_then(|m| m.timestamp())
        .unwrap_or(0.0)
}

/// A watched folder's rules, for `list_folder` (watchfilter.FolderFilter).
pub trait FolderFilter {
    /// What rclone can leave out itself (None: it can't, the rules need each file).
    fn rclone_excludes(&self) -> Option<Vec<String>>;
    fn include_hidden(&self) -> bool;
    fn ignore(&self) -> Vec<String>;
    /// Why a file is left out ("" when it's taken).
    fn check(&self, rel: &str, size: i64) -> String;
}

fn extensions(cfg: &Settings) -> HashSet<String> {
    crate::py::iter_or_empty(Some(cfg.get("extensions")))
        .unwrap_or_default()
        .iter()
        .map(|e| {
            pycompat::lower(&e.to_str())
                .trim_start_matches('.')
                .to_string()
        })
        .collect()
}

/// Folders a watched remote's listing leaves out: code and build trees, never recordings.
const JUNK_FOLDERS: [&str; 6] = [
    "__pycache__/**",
    "site-packages/**",
    "*venv/**",
    ".tox/**",
    ".mypy_cache/**",
    ".gradle/**",
];

/// `list_folder(cfg, root, filt, tag)`: the recordings under a remote folder its rules take:
/// {files: [{uri, size, modified}], skipped: {reason: count}, listed}.
pub fn list_folder(
    c: &Ctx,
    root: &str,
    filt: Option<&dyn FolderFilter>,
    tag: Option<&str>,
    max_depth: Option<i64>,
) -> Result<Py> {
    let mut args: Vec<String> = [
        "lsjson",
        root,
        "-R",
        "--files-only",
        "--no-mimetype",
        "--fast-list",
    ]
    .iter()
    .map(|x| (*x).to_string())
    .collect();
    if let Some(d) = max_depth {
        // a whole drive or bucket: only this many folders down, a few listings at once (so a NAS isn't run
        // out of connections), and code and build folders left out
        args.extend([
            "--max-depth".into(),
            d.to_string(),
            "--checkers".into(),
            "4".into(),
        ]);
        for e in JUNK_FOLDERS {
            args.extend(["--exclude".into(), (*e).to_string()]);
        }
    }
    if let Some(f) = filt {
        let mut excludes = f.rclone_excludes();
        if !f.include_hidden()
            && let Some(ex) = &mut excludes
            && !f
                .ignore()
                .iter()
                .any(|p| pycompat::strip(p).starts_with('!'))
        {
            ex.push(".*/**".into());
        }
        let ex = excludes.unwrap_or_default();
        for e in &ex {
            args.push("--exclude".into());
            args.push(e.clone());
        }
        if !ex.is_empty() {
            args.push("--ignore-case".into());
        }
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (rows, note) = listing(c, &refs, 1800.0, tag)?;
    let base = if root.ends_with(':') || root.ends_with('/') {
        root.to_string()
    } else {
        format!("{root}/")
    };
    let exts = extensions(c.cfg);
    let mut files = Vec::new();
    let mut skipped = Dict::new();
    for r in &rows {
        let rel = {
            let p = g(r, "Path");
            if p.truthy() {
                p.to_str()
            } else {
                crate::py::str_or_empty(g(r, "Name"))
            }
        };
        let size = if g(r, "Size").truthy() {
            crate::py::py_int(g(r, "Size")).map_err(|e| PyError::new("ValueError", e))?
        } else {
            0
        };
        let why = match filt {
            Some(f) => f.check(&rel, size),
            None => {
                let ext = pycompat::lower(rel.rsplit('.').next().unwrap_or_default());
                let name = rel.rsplit('/').next().unwrap_or_default();
                if exts.contains(&ext) && !name.starts_with("._") {
                    String::new()
                } else {
                    "type".into()
                }
            }
        };
        if !why.is_empty() {
            let n = skipped.get_str(&why).and_then(crate::db::i).unwrap_or(0);
            skipped.insert(s(why), int(n + 1));
            continue;
        }
        files.push(dict([
            ("uri", s(format!("{base}{rel}"))),
            ("size", int(size)),
            ("modified", float(epoch(g(r, "ModTime")))),
        ]));
    }
    Ok(dict([
        ("files", Py::List(files)),
        ("skipped", Py::Dict(skipped)),
        ("listed", int(rows.len() as i64)),
        ("note", s(note)),
    ]))
}

/// `mirror_dir(cfg)`: where remote recordings are fetched to.
pub fn mirror_dir(c: &Ctx) -> PathBuf {
    let d = c.text("remote_cache_dir");
    if d.is_empty() {
        c.home.join("remote_cache")
    } else {
        PathBuf::from(fusion_config::path::expanduser(&d, c.env))
    }
}

/// `mirror_path(cfg, uri)`: a remote recording's place in the mirror.
pub fn mirror_path(c: &Ctx, uri: &str) -> Result<PathBuf> {
    let (remote, path) = split(uri)?;
    let mut p = mirror_dir(c).join(remote);
    for part in path.split('/').filter(|x| !matches!(*x, "" | "." | "..")) {
        p.push(part);
    }
    Ok(p)
}

/// `fetch(cfg, uri, size)`: the recording in the mirror (copied when it isn't there or changed),
/// marked as just used.
pub fn fetch(c: &Ctx, uri: &str, size: Option<u64>, tag: Option<&str>) -> Result<PathBuf> {
    let dest = mirror_path(c, uri)?;
    let fresh =
        std::fs::metadata(&dest).is_ok_and(|m| m.is_file() && size.is_none_or(|s0| m.len() == s0));
    if !fresh {
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)
                .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
        }
        run(
            c,
            &["copyto", uri, &dest.to_string_lossy()],
            24.0 * 3600.0,
            true,
            tag,
        )?;
    }
    let m = std::fs::metadata(&dest)
        .map_err(|e| fusion_config::path::os_error(&e, &dest.to_string_lossy()))?;
    if let (Ok(f), Ok(mtime)) = (
        std::fs::File::options().write(true).open(&dest),
        m.modified(),
    ) {
        let _ = f.set_times(
            std::fs::FileTimes::new()
                .set_accessed(std::time::SystemTime::now())
                .set_modified(mtime),
        );
    }
    Ok(dest)
}

/// `arrived(cfg, uri)`: how much of a recording being fetched is in the mirror so far.
pub fn arrived(c: &Ctx, uri: &str) -> u64 {
    let Ok(dest) = mirror_path(c, uri) else {
        return 0;
    };
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut best = 0;
    if let Some(dir) = dest.parent()
        && let Ok(rd) = std::fs::read_dir(dir)
    {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if (n == name || (n.starts_with(&name) && n.ends_with(".partial")))
                && let Ok(m) = e.metadata()
            {
                best = best.max(m.len());
            }
        }
    }
    best
}

/// `drop_partial(cfg, uri)`: what a stopped or failed fetch left in the mirror.
pub fn drop_partial(c: &Ctx, uri: &str) {
    let Ok(dest) = mirror_path(c, uri) else {
        return;
    };
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if let Some(dir) = dest.parent()
        && let Ok(rd) = std::fs::read_dir(dir)
    {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with(&name) && n.ends_with(".partial") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// `shutil.disk_usage(d).free`.
pub fn disk_free(d: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let st = nix::sys::statvfs::statvfs(d).ok()?;
        Some(st.blocks_available() as u64 * st.fragment_size() as u64)
    }
    #[cfg(not(unix))]
    {
        fusion_config::win::disk_free(d)
    }
}

/// `shutil.disk_usage(d).total`.
pub fn disk_total(d: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let st = nix::sys::statvfs::statvfs(d).ok()?;
        Some(st.blocks() as u64 * st.fragment_size() as u64)
    }
    #[cfg(not(unix))]
    {
        fusion_config::win::disk_total(d)
    }
}

/// `mirror_free(cfg)`: free space on the mirror's disk.
pub fn mirror_free(c: &Ctx) -> u64 {
    let d = mirror_dir(c);
    let _ = std::fs::create_dir_all(&d);
    disk_free(&d).unwrap_or(1 << 62)
}

/// `upload_outputs(cfg, local, uri, outputs)`: the files written next to a mirrored recording,
/// copied back next to the remote one.
pub fn upload_outputs(c: &Ctx, local: &Path, uri: &str, outputs: &[String]) -> Result<Vec<String>> {
    let (remote, path) = split(uri)?;
    let folder = match path.rsplit_once('/') {
        Some((dir, _)) => format!("{remote}:{dir}"),
        None => format!("{remote}:"),
    };
    let mut sent = Vec::new();
    for o in outputs {
        let p = Path::new(o);
        if p.is_file() && p.parent() == local.parent() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let dest = if folder.ends_with(':') {
                format!("{folder}{name}")
            } else {
                format!("{}/{name}", folder.trim_end_matches('/'))
            };
            run(c, &["copyto", o, &dest], 3600.0, true, None)?;
            sent.push(name);
        }
    }
    Ok(sent)
}

fn walk(dir: &Path, out: &mut Vec<(PathBuf, std::fs::Metadata)>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&p, out),
                Ok(t) if t.is_file() => {
                    if let Ok(m) = e.metadata() {
                        out.push((p, m));
                    }
                }
                Ok(t) if t.is_symlink() => {
                    if let Ok(m) = std::fs::metadata(&p) {
                        if m.is_dir() {
                            walk(&p, out);
                        } else if m.is_file() {
                            out.push((p, m));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> f64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `evict(cfg, keep, need)`: the mirror within remote_cache_gb and remote_cache_days (room for
/// `need` more bytes): the least recently used recordings go first.
pub fn evict(c: &Ctx, keep: &[String], need: u64) -> Py {
    let root = mirror_dir(c);
    if !root.is_dir() {
        return dict([("removed", int(0)), ("freed", int(0)), ("size", int(0))]);
    }
    let exts: HashSet<String> = extensions(c.cfg).iter().map(|e| format!(".{e}")).collect();
    let keep: HashSet<String> = keep
        .iter()
        .map(|k| fusion_config::path::PurePath::new(k).to_string())
        .collect();
    let mut all = Vec::new();
    walk(&root, &mut all);
    let mut files: Vec<(f64, u64, PathBuf)> = all
        .into_iter()
        .filter(|(p, _)| {
            let suffix = fusion_config::path::PurePath::new(&p.to_string_lossy())
                .suffix()
                .to_lowercase();
            exts.contains(&suffix)
        })
        .map(|(p, m)| (secs(m.accessed()).max(secs(m.modified())), m.len(), p))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    let cap = c.number("remote_cache_gb", 20.0) * 1024f64.powi(3);
    let max_age = c.number("remote_cache_days", 30.0) * 86400.0;
    let now = fusion_catalogue::clock::time();
    let (mut removed, mut freed) = (0i64, 0u64);
    files.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    for (used, size, p) in files {
        if keep.contains(&p.to_string_lossy().to_string()) {
            continue;
        }
        if (total + need) as f64 <= cap && now - used <= max_age {
            break;
        }
        let _ = std::fs::remove_file(&p);
        total -= size;
        freed += size;
        removed += 1;
    }
    dict([
        ("removed", int(removed)),
        ("freed", int(freed as i64)),
        ("size", int(total as i64)),
    ])
}

fn du(d: &Path) -> u64 {
    let mut all = Vec::new();
    walk(d, &mut all);
    all.iter().map(|(_, m)| m.len()).sum()
}

/// `vfs_dir()`: rclone's VFS cache for streaming.
pub fn vfs_dir(home: &Path) -> PathBuf {
    home.join("vfs-cache")
}

/// `usage(cfg)`: the mirror's and the streaming cache's size and limits.
pub fn usage(c: &Ctx) -> Py {
    let m = mirror_dir(c);
    let v = vfs_dir(c.home);
    let setting = |k: &str, d: f64| {
        let x = c.cfg.get(k);
        if matches!(x, Py::None) {
            float(d)
        } else {
            x.clone()
        }
    };
    dict([
        (
            "mirror",
            dict([
                ("dir", s(m.to_string_lossy())),
                ("bytes", int(du(&m) as i64)),
                ("limit_gb", setting("remote_cache_gb", 20.0)),
                ("days", setting("remote_cache_days", 30.0)),
            ]),
        ),
        (
            "vfs",
            dict([
                ("dir", s(v.to_string_lossy())),
                ("bytes", int(du(&v) as i64)),
                ("limit_gb", setting("vfs_cache_gb", 10.0)),
                ("hours", setting("vfs_cache_hours", 72.0)),
            ]),
        ),
    ])
}

/// `clear_cache(cfg)`: the mirror and the streaming cache emptied; how many files went.
pub fn clear_cache(c: &Ctx) -> i64 {
    let mut n = 0;
    for d in [mirror_dir(c), vfs_dir(c.home)] {
        if d.is_dir() {
            let mut all = Vec::new();
            walk(&d, &mut all);
            n += all.len() as i64;
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    n
}

// --------------------------------------------------------------------------- streaming

/// `rclone serve http` per remote, started when first needed (SERVED).
static SERVED: LazyLock<Mutex<HashMap<String, (Child, u16)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// `urllib.parse.quote(path)`: all but letters, digits, `_.-~` and `/` as %XX.
pub fn quote(p: &str) -> String {
    let mut out = String::new();
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `SERVED.url(cfg, uri)`: where a remote recording streams from.
pub fn served_url(c: &Ctx, uri: &str) -> Result<String> {
    let (remote, path) = split(uri)?;
    let port = serve(c, &remote)?;
    Ok(format!("http://127.0.0.1:{port}/{}", quote(&path)))
}

fn serve(c: &Ctx, remote: &str) -> Result<u16> {
    let mut procs = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((child, port)) = procs.get_mut(remote)
        && matches!(child.try_wait(), Ok(None))
    {
        return Ok(*port);
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| fusion_config::path::os_error(&e, "127.0.0.1"))?
        .port();
    let rc = exe(c);
    if rc.is_empty() {
        return Err(rclone_error("rclone isn't installed"));
    }
    let vfs = vfs_dir(c.home);
    std::fs::create_dir_all(&vfs)
        .map_err(|e| fusion_config::path::os_error(&e, &vfs.to_string_lossy()))?;
    // (with a local storage limit: what the limit leaves, kept until it's reached)
    let gb = pycompat::format_g(crate::budget::stream_cap_gb(
        c,
        c.number("vfs_cache_gb", 10.0),
    ));
    let hours = pycompat::format_g(crate::budget::stream_hours(
        c,
        c.number("vfs_cache_hours", 72.0),
    ));
    let mut child = Command::new(&rc)
        .envs(env(c))
        .args([
            "--config",
            &conf(c).to_string_lossy(),
            "serve",
            "http",
            &format!("{remote}:"),
        ])
        .args([
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--read-only",
            "--vfs-cache-mode",
            // (rclone keeps what it reads as it is: nothing is kept while Fusion's files are locked)
            if fusion_crypt::door::locking() {
                "off"
            } else {
                "full"
            },
        ])
        .args([
            "--vfs-cache-max-size",
            &format!("{gb}G"),
            "--vfs-cache-max-age",
            &format!("{hours}h"),
        ])
        .args([
            "--cache-dir",
            &vfs.to_string_lossy(),
            "--dir-cache-time",
            "1m",
            "--vfs-read-chunk-size",
            "16M",
        ])
        .env("PATH", crate::tools::path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(Some(st)) = child.try_wait() {
            let code = exit_code(st).map_or("None".into(), |c| c.to_string());
            return Err(rclone_error(format!(
                "rclone serve {remote}: stopped (exit {code})"
            )));
        }
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    procs.insert(remote.to_string(), (child, port));
    Ok(port)
}

/// A folder of a remote answering restic's REST protocol on this computer only, behind a name and password made for
/// it: what backups write through. It stops when this goes.
pub struct ServedRestic {
    child: Child,
    tag: String,
    said: Arc<Mutex<std::collections::VecDeque<String>>>,
    /// The address to use, its name and password in it (never to be logged).
    pub url: String,
}

impl ServedRestic {
    /// The last errors rclone gave, without its log's times: why something failed at the place.
    pub fn errors(&self) -> Vec<String> {
        self.said
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

impl Drop for ServedRestic {
    fn drop(&mut self) {
        let pid = self.child.id();
        if matches!(self.child.try_wait(), Ok(None)) {
            terminate(pid);
            let end = Instant::now() + Duration::from_secs(5);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Ok(mut r) = RUNNING.lock()
            && let Some(set) = r.get_mut(&self.tag)
        {
            set.remove(&pid);
        }
    }
}

/// `rclone serve restic` for a remote folder. A paused or stopped `tag` stops it ([`stop_running`]).
pub fn serve_restic(c: &Ctx, uri: &str, tag: &str) -> Result<ServedRestic> {
    let rc = exe(c);
    if rc.is_empty() {
        return Err(rclone_error(
            "rclone isn't installed: Storage > Install rclone, or install it yourself and set rclone_path",
        ));
    }
    let (user, pass) = (token_urlsafe(12)?, token_urlsafe(24)?);
    let mut child = Command::new(&rc)
        .envs(env(c))
        .env("PATH", crate::tools::path())
        .env("RCLONE_USER", &user)
        .env("RCLONE_PASS", &pass)
        .args(["--config", &conf(c).to_string_lossy()])
        .args(["serve", "restic", uri, "--addr", "127.0.0.1:0"])
        // (Google Drive's daily limit is an error at once, not hours of trying again)
        .args(["--drive-stop-on-upload-limit", "--fast-list"])
        // (what asks here tries again itself: with ten tries each, a dropped connection took minutes to be said)
        .args(["--low-level-retries", "3"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, &rc))?;
    if let Ok(mut r) = RUNNING.lock() {
        r.entry(tag.to_string()).or_default().insert(child.id());
    }
    let said = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    if let Some(pipe) = child.stderr.take() {
        let said = said.clone();
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for line in std::io::BufReader::new(pipe).lines() {
                let Ok(line) = line else { break };
                if let Some((_, rest)) = line.split_once("http://") {
                    let _ = tx.send(rest.trim_end_matches(['/', ']']).to_string());
                }
                let low = line.to_lowercase();
                if low.contains("error") || low.contains("failed") || low.contains("critical") {
                    let text = stamp().sub_with(&line, 1, |_| String::new());
                    let mut s = said.lock().unwrap_or_else(|e| e.into_inner());
                    if s.back() != Some(&text) {
                        s.push_back(text);
                    }
                    if s.len() > 20 {
                        s.pop_front();
                    }
                }
            }
        });
    }
    let mut served = ServedRestic {
        child,
        tag: tag.to_string(),
        said,
        url: String::new(),
    };
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(addr) => {
            served.url = format!("http://{user}:{pass}@{addr}/");
            Ok(served)
        }
        Err(_) => {
            let why = served
                .errors()
                .pop()
                .unwrap_or_else(|| "it didn't start".into());
            Err(rclone_error(format!("rclone serve restic: {why}")))
        }
    }
}

/// `SERVED.stop()`: every `rclone serve` stopped.
/// Whether an `rclone serve http` started here is running (its VFS cache is in use).
pub fn serving() -> bool {
    let mut procs = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    procs
        .values_mut()
        .any(|(child, _)| matches!(child.try_wait(), Ok(None)))
}

pub fn stop_serving() {
    let mut procs = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    for (child, _) in procs.values_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            terminate(child.id());
            let _ = child.wait();
        }
    }
    procs.clear();
}

/// One stand-in secret store for every test of the process.
#[cfg(test)]
pub(crate) fn stand_in_store() {
    static ONE: std::sync::Once = std::sync::Once::new();
    ONE.call_once(|| {
        if let Ok(s) = keyring_core::mock::Store::new() {
            fusion_config::vault::set_store(s);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fusion's own rclone config, encrypted once the home keeps its secrets in the OS store (a stand-in
    /// store and a stand-in rclone that prints the password it was given).
    #[cfg(unix)]
    #[test]
    fn fusions_own_rclone_config_is_encrypted_with_a_password_from_the_secret_store() -> Result<()>
    {
        use std::os::unix::fs::PermissionsExt;
        let io = |e: std::io::Error| fusion_config::path::os_error(&e, "test");
        super::stand_in_store();
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let home = base.join(format!(
            "rclone-pass-{}-{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&home).map_err(io)?;
        let rc = home.join("fake-rclone");
        std::fs::write(
            &rc,
            "#!/bin/sh\ncf=$2\nshift 2\nif [ \"$1 $2 $3\" = \"config encryption set\" ]; then\n\
             read a; read b; [ \"$a\" = \"$b\" ] || exit 1\n\
             printf '# Encrypted rclone configuration File\\n\\nRCLONE_ENCRYPT_V0:\\n%s\\n' \"$a\" > \"$cf\"\n\
             exit 0\nfi\nprintf '%s\\n' \"$RCLONE_CONFIG_PASS\"\n",
        )
        .map_err(io)?;
        std::fs::set_permissions(&rc, std::fs::Permissions::from_mode(0o755)).map_err(io)?;
        let plain = "[nas]\ntype = sftp\npass = invented-obscured\n";
        std::fs::write(home.join("rclone.conf"), plain).map_err(io)?;
        let mut cfg = Settings::defaults(&fusion_config::settings::PATHS);
        cfg.set("rclone_path", Py::Str(rc.to_string_lossy().into()));
        let env_ = Env::default();
        let given = |cfg: &Settings| -> Result<String> {
            let c = Ctx {
                cfg,
                env: &env_,
                home: &home,
            };
            Ok(run(&c, &["listremotes"], 10.0, true, None)?
                .stdout
                .trim()
                .to_string())
        };

        // a home that keeps its secrets in files: the config stays plain, no password
        assert_eq!(given(&cfg)?, "");
        assert_eq!(
            std::fs::read_to_string(home.join("rclone.conf")).map_err(io)?,
            plain
        );

        // in the secret store: encrypted, the password kept there (not on disk) and handed to rclone
        fusion_config::vault::enable(&home).map_err(io)?;
        let pass = given(&cfg)?;
        assert_eq!(pass.len(), 32);
        let now = std::fs::read_to_string(home.join("rclone.conf")).map_err(io)?;
        assert!(
            now.starts_with("# Encrypted rclone configuration File"),
            "{now}"
        );
        assert!(!now.contains("invented-obscured"));
        assert!(!home.join(CONF_PASS).exists());
        assert_eq!(
            fusion_config::vault::read_to_string(&home, CONF_PASS).map_err(io)?,
            pass
        );
        assert_eq!(given(&cfg)?, pass, "the same password each run");

        // a config the user pointed rclone_config at stays theirs: never encrypted, no password
        let theirs = home.join("theirs.conf");
        std::fs::write(&theirs, plain).map_err(io)?;
        cfg.set("rclone_config", Py::Str(theirs.to_string_lossy().into()));
        assert_eq!(given(&cfg)?, "");
        assert_eq!(std::fs::read_to_string(&theirs).map_err(io)?, plain);

        // back to files: the password comes back to the disk and still opens the config
        fusion_config::vault::disable(&home).map_err(io)?;
        cfg.set("rclone_config", Py::Str(String::new()));
        assert!(home.join(CONF_PASS).is_file());
        assert_eq!(given(&cfg)?, pass);
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    #[test]
    fn a_listing_that_failed_part_way_stands() {
        let out = "[\n{\"Path\":\"a/x.m4a\",\"Name\":\"x.m4a\",\"IsDir\":false},\n{\"Path\":\"b.mp3\",\"Name\":\"b.mp3\",\"IsDir\":false}";
        assert_eq!(partial(out).len(), 2);
        assert!(partial("[\n").is_empty());
        assert!(partial("").is_empty());
        let p = Ran {
            code: Some(3),
            stdout: "[\n".into(),
            stderr: "2026/11/30 09:09:08 NOTICE: Failed to lsjson with 2 errors: last error was: error in ListJSON: directory not found\n".into(),
        };
        assert_eq!(
            failure(&["lsjson", "qNasd:homes(3)/adeelahmad", "-R"], &p),
            "rclone lsjson qNasd:homes(3)/adeelahmad: Failed to lsjson with 2 errors: last error was: error in ListJSON: directory not found"
        );
        let fake = Ran {
            code: Some(1),
            stdout: String::new(),
            stderr: "ERROR : directory not found: gd:x\n".into(),
        };
        assert_eq!(
            failure(&["lsjson", "gd:x"], &fake),
            "rclone lsjson gd:x: ERROR : directory not found: gd:x"
        );
    }

    #[test]
    fn paths_as_storage_reads_them() {
        assert_eq!(
            split("gd:/a/b.m4a").unwrap(),
            ("gd".into(), "a/b.m4a".into())
        );
        assert!(split("/local/file").is_err());
        assert!(is_remote("my drive:x", None));
        assert!(!is_remote("x:y", Some(&["gd".to_string()])));
        assert_eq!(quote("a b/ü.m4a"), "a%20b/%C3%BC.m4a");
        assert_eq!(base_part("dir=gd:path"), "gd:path");
        assert_eq!(base_part("gd:a=b"), "gd:a=b");
        assert!(check_name("good_name-1").is_ok());
        assert!(check_name("bad name").is_err());
        assert_eq!(kind_of("drive"), "Cloud drives");
        assert_eq!(token_urlsafe(24).unwrap().len(), 32);
    }
}
