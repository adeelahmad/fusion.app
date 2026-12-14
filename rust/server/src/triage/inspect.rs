//! What a failed recording is now: its file (there, empty, only in iCloud, can it be opened), the watched folder it
//! belongs to, whether it reads as audio (ffprobe, or what ffmpeg -i says), the run's last error and how far it got,
//! and its transcript files. A file's look at the file system is cheap and done for every listing; probing the audio
//! and asking a remote are slower, so they're kept here (until the file changes) from the check, the archive or the
//! detail view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use fusion_config::{PyError, Result, Settings};
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::{iter_or_empty, number, str_or_empty};
use pycompat::Py;
use serde_json::{Value, json};

/// Why a recording's run failed, as far as can be told from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    Empty,
    ICloud,
    Gone,
    Permission,
    Unreadable,
    Transcript,
    Other,
}

impl Reason {
    pub const ALL: [Reason; 7] = [
        Reason::Empty,
        Reason::ICloud,
        Reason::Gone,
        Reason::Permission,
        Reason::Unreadable,
        Reason::Transcript,
        Reason::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Reason::Empty => "empty",
            Reason::ICloud => "icloud",
            Reason::Gone => "gone",
            Reason::Permission => "permission",
            Reason::Unreadable => "unreadable",
            Reason::Transcript => "transcript",
            Reason::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reason::Empty => "0 bytes",
            Reason::ICloud => "iCloud placeholder",
            Reason::Gone => "Gone",
            Reason::Permission => "No permission",
            Reason::Unreadable => "Unreadable",
            Reason::Transcript => "Transcript failed",
            Reason::Other => "Other",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Reason::Empty => "The file is there but holds nothing.",
            Reason::ICloud => {
                "The sound isn't on this computer: an iCloud placeholder (.icloud), or a file macOS keeps in iCloud only."
            }
            Reason::Gone => {
                "The file isn't where the catalogue has it any more: moved, renamed or deleted (or on a disk that isn't connected)."
            }
            Reason::Permission => "Fusion isn't allowed to open the file.",
            Reason::Unreadable => {
                "It can't be read: no sound could be decoded from it (damaged, cut short, or not audio), or the disk gave an error."
            }
            Reason::Transcript => {
                "The sound was read; a later step (transcribing, speakers, translating) failed."
            }
            Reason::Other => "Something else went wrong: see the error.",
        }
    }

    pub fn from_id(id: &str) -> Option<Reason> {
        Reason::ALL.into_iter().find(|r| r.id() == id)
    }
}

/// A failed recording as the catalogue has it.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub id: i64,
    pub path: String,
    pub name: String,
    /// Where it came from on a remote (remote:path); empty for a file here.
    pub remote: String,
    /// Size and time when it was catalogued.
    pub size: Option<i64>,
    pub mtime_ns: Option<i64>,
    /// The run's message ("FAILED: ...") and when.
    pub status: String,
    pub at: Option<f64>,
    /// The steps the run timed, in order (the last is where it was when it stopped).
    pub stages: Vec<String>,
    pub has_trace: bool,
    /// `failed` (the run went wrong) or `invalid` (an invalid source file: it can't be decoded or holds 0 bytes,
    /// ADR-104).
    pub kind: String,
}

impl Row {
    /// The run got past decoding the sound.
    pub fn past_decode(&self) -> bool {
        self.stages.iter().any(|s| s != "decode" && s != "metadata")
    }
}

/// A watched folder: one in the catalogue, in the settings (watch_dirs), or an inbox other nodes send to.
#[derive(Debug, Clone)]
pub struct Folder {
    pub path: String,
    pub remote: bool,
    pub inbox: bool,
    /// "catalogue", "config" or "inbox".
    pub from: &'static str,
    pub id: Option<i64>,
    /// Its real path (a folder here that exists).
    pub real: Option<PathBuf>,
}

impl Folder {
    pub fn view(&self) -> Value {
        json!({"path": self.path, "kind": if self.remote { "remote" } else if self.inbox { "inbox" } else { "local" },
               "from": self.from, "id": self.id})
    }
}

/// The watched folders, as the watcher has them (the catalogue's, the settings' and the inboxes).
pub fn folders(api: &Api, st: &fusion_catalogue::Store) -> Result<Vec<Folder>> {
    let cfg = api.cfg()?;
    let env = &api.env;
    let mut out: Vec<Folder> = Vec::new();
    let mut add = |path: String, from: &'static str, id: Option<i64>, inbox: bool| {
        if path.is_empty() || out.iter().any(|f| f.path == path) {
            return;
        }
        let remote = !inbox && fusion_reads::storage::looks_remote(&path, env);
        let real = if remote {
            None
        } else {
            std::fs::canonicalize(&path).ok()
        };
        out.push(Folder {
            path,
            remote,
            inbox,
            from,
            id,
            real,
        });
    };
    for w in fusion_reads::catalog::watches(st)? {
        add(
            str_or_empty(db::at(&w, "path")),
            "catalogue",
            db::i(db::at(&w, "id")),
            false,
        );
    }
    for d in iter_or_empty(Some(cfg.get("watch_dirs")))? {
        let e = fusion_config::path::expanduser(&d.to_str(), env);
        let p = fusion_config::path::resolve(&e).unwrap_or(e);
        add(p, "config", None, false);
    }
    for f in fusion_nodes::sends::inbox_folders(&cfg, env) {
        add(str_or_empty(db::at(&f, "path")), "inbox", None, true);
    }
    Ok(out)
}

/// `uri` is in the remote folder `folder` (not the folder itself).
pub fn under_remote(uri: &str, folder: &str) -> bool {
    let prefix = if folder.ends_with(':') || folder.ends_with('/') {
        folder.to_string()
    } else {
        format!("{folder}/")
    };
    uri.len() > prefix.len() && uri.starts_with(&prefix)
}

/// The real path of a file without following the file itself: its folder's real path, then its name.
pub fn real_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty())?;
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

/// The watched folder a recording belongs to (the deepest one): by where it came from for a remote's, else by its path
/// (as catalogued, then by real paths).
pub fn folder_of<'a>(folders: &'a [Folder], path: &str, remote: &str) -> Option<&'a Folder> {
    let deepest = |it: Vec<&'a Folder>| it.into_iter().max_by_key(|f| f.path.len());
    if !remote.is_empty() {
        return deepest(
            folders
                .iter()
                .filter(|f| f.remote && under_remote(remote, &f.path))
                .collect(),
        );
    }
    let p = Path::new(path);
    let found = deepest(
        folders
            .iter()
            .filter(|f| !f.remote && p != Path::new(&f.path) && p.starts_with(&f.path))
            .collect(),
    );
    if found.is_some() {
        return found;
    }
    let real = real_of(p)?;
    deepest(
        folders
            .iter()
            .filter(|f| {
                f.real
                    .as_ref()
                    .is_some_and(|r| real != *r && real.starts_with(r))
            })
            .collect(),
    )
}

/// What is on disk now.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// None: not known (it couldn't be looked at).
    pub exists: Option<bool>,
    pub is_file: bool,
    pub size: Option<u64>,
    pub mtime_ns: Option<i64>,
    /// An iCloud placeholder next to it (`.name.icloud`) while the file itself isn't there: its path and size.
    pub placeholder: Option<(PathBuf, u64)>,
    /// macOS keeps the file's data in iCloud only (SF_DATALESS): reading it downloads it.
    pub dataless: bool,
    /// It could be opened for reading (not tried on a dataless file: that would download it; never so for what isn't
    /// a file).
    pub readable: Option<bool>,
    pub error: Option<String>,
    /// The error was the system refusing access (EACCES, EPERM), not the disk or the file failing.
    pub denied: bool,
}

/// The placeholder iCloud leaves for a file it took off this computer: `.name.icloud` beside it.
pub fn placeholder_of(p: &Path) -> Option<PathBuf> {
    let name = p.file_name()?;
    let mut ph = std::ffi::OsString::from(".");
    ph.push(name);
    ph.push(".icloud");
    Some(p.with_file_name(ph))
}

#[cfg(target_os = "macos")]
fn dataless(m: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    const SF_DATALESS: u32 = 0x4000_0000;
    m.st_flags() & SF_DATALESS != 0
}

#[cfg(not(target_os = "macos"))]
fn dataless(_m: &std::fs::Metadata) -> bool {
    false
}

pub fn mtime_ns(m: &std::fs::Metadata) -> Option<i64> {
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    i64::try_from(t.as_nanos()).ok()
}

fn refused(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied
}

/// A look at a file (it isn't read). Only a regular file is opened (a pipe or a device could hang the open), and a
/// dataless one isn't (reading it would download it).
pub fn look(path: &Path) -> Found {
    match std::fs::metadata(path) {
        Ok(m) => {
            let dataless = dataless(&m);
            let (readable, error, denied) = if dataless {
                (None, None, false)
            } else if !m.is_file() {
                let what = if m.is_dir() {
                    "a folder, not a file"
                } else {
                    "not a regular file"
                };
                (Some(false), Some(what.to_string()), false)
            } else {
                match std::fs::File::open(path) {
                    Ok(_) => (Some(true), None, false),
                    Err(e) => (Some(false), Some(e.to_string()), refused(&e)),
                }
            };
            Found {
                exists: Some(true),
                is_file: m.is_file(),
                size: Some(m.len()),
                mtime_ns: mtime_ns(&m),
                placeholder: None,
                dataless,
                readable,
                error,
                denied,
            }
        }
        // (a part of its path that's now a file, not a folder: it isn't there either)
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            let placeholder = placeholder_of(path).and_then(|ph| {
                std::fs::metadata(&ph)
                    .ok()
                    .filter(std::fs::Metadata::is_file)
                    .map(|m| (ph, m.len()))
            });
            Found {
                exists: Some(false),
                placeholder,
                ..Found::default()
            }
        }
        Err(e) => Found {
            exists: None,
            readable: Some(false),
            error: Some(e.to_string()),
            denied: refused(&e),
            ..Found::default()
        },
    }
}

/// What a probe of the file found.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    /// Sound was found in it.
    pub ok: bool,
    pub duration: Option<f64>,
    pub codec: Option<String>,
    pub format: Option<String>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub video: bool,
    pub error: Option<String>,
    /// "ffprobe", or "ffmpeg" (what `ffmpeg -i` says, when there's no ffprobe).
    pub tool: String,
    /// The file as it was probed.
    pub size: Option<u64>,
    pub mtime_ns: Option<i64>,
    pub at: f64,
}

impl Probe {
    pub fn view(&self) -> Value {
        json!({"ok": self.ok, "duration": self.duration, "codec": self.codec, "format": self.format,
               "sample_rate": self.sample_rate, "channels": self.channels, "video": self.video, "error": self.error,
               "tool": self.tool, "at": self.at})
    }
}

/// ffprobe and ffmpeg, found as the System page finds them.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub ffprobe: Option<String>,
    pub ffmpeg: Option<String>,
}

pub fn tools(cfg: &Settings) -> Tools {
    let report = crate::system::tool_report(cfg);
    let path = |k: &str| {
        let p = fusion_reads::py::get_or_none(fusion_reads::py::get_or_none(&report, k), "path");
        p.truthy().then(|| p.to_str())
    };
    Tools {
        ffprobe: path("ffprobe"),
        ffmpeg: path("ffmpeg"),
    }
}

/// How long a probe may take (a file on a slow disk, or one that hangs a tool).
pub const PROBE_SECONDS: u64 = 30;

/// What a program said, run to its end within `limit` (stopped after it).
pub struct Ran {
    pub code: Option<i64>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

pub fn run_limited(
    program: &str,
    args: &[&str],
    limit: Duration,
) -> std::result::Result<Ran, String> {
    use process_control::{ChildExt as _, Control as _};
    let child = std::process::Command::new(program)
        .args(args)
        .env("PATH", fusion_reads::tools::path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let name = Path::new(program)
        .file_name()
        .map_or_else(|| program.to_string(), |n| n.to_string_lossy().into_owned());
    match child
        .controlled_with_output()
        .time_limit(limit)
        .terminate_for_timeout()
        .wait()
    {
        Ok(Some(out)) => Ok(Ran {
            code: out.status.code(),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }),
        Ok(None) => Err(format!(
            "{name} took longer than {} s, stopped",
            limit.as_secs()
        )),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

/// The last lines a tool wrote (its own words for what went wrong).
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(n)..].join(" | ")
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => t.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

/// ffprobe's JSON read as audio.py `media_info` reads it.
pub fn from_ffprobe(doc: &Value) -> Probe {
    let format = &doc["format"];
    let streams: &[Value] = doc["streams"].as_array().map_or(&[], Vec::as_slice);
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    let video = streams.iter().any(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64() != Some(1)
    });
    let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
    Probe {
        ok: audio.is_some(),
        duration: num(&format["duration"]).or_else(|| audio.and_then(|a| num(&a["duration"]))),
        codec: audio.and_then(|a| text(&a["codec_name"])),
        format: text(&format["format_name"]),
        sample_rate: audio.and_then(|a| num(&a["sample_rate"])).map(|x| x as i64),
        channels: audio.and_then(|a| num(&a["channels"])).map(|x| x as i64),
        video,
        error: audio.is_none().then(|| "no audio stream in it".to_string()),
        tool: "ffprobe".into(),
        ..Probe::default()
    }
}

/// What `ffmpeg -i` prints, read as audio.py `media_info_from_ffmpeg` reads it (no ffprobe).
pub fn from_ffmpeg(stderr: &str) -> Probe {
    let duration = pycompat::re!(r"Duration: (\d+):(\d+):([\d.]+)")
        .search(stderr)
        .and_then(|m| {
            let part = |i: usize| m.group(i).and_then(|t| t.parse::<f64>().ok());
            Some(part(1)? * 3600.0 + part(2)? * 60.0 + part(3)?)
        });
    let audio = pycompat::re!(r"Audio: (\w+)[^,\n]*, (\d+) Hz, ([^,\n]+)").search(stderr);
    let unreadable = UNREADABLE.iter().any(|n| stderr.to_lowercase().contains(n));
    Probe {
        ok: audio.is_some() && !unreadable,
        duration,
        codec: audio.as_ref().and_then(|m| m.group(1).map(str::to_string)),
        sample_rate: audio
            .as_ref()
            .and_then(|m| m.group(2))
            .and_then(|t| t.parse().ok()),
        channels: None,
        video: pycompat::re!(r"Stream #\S+.*: Video:")
            .search(stderr)
            .is_some(),
        error: (audio.is_none() || unreadable).then(|| {
            let said = tail(stderr, 2);
            if audio.is_none() && !unreadable {
                "no audio stream in it".to_string()
            } else {
                said
            }
        }),
        tool: "ffmpeg".into(),
        ..Probe::default()
    }
}

/// A probe of the file now: None when there's neither ffprobe nor ffmpeg.
pub fn probe_now(path: &Path, tools: &Tools) -> Option<Probe> {
    let p = path.to_string_lossy();
    let mut found = if let Some(ffprobe) = &tools.ffprobe {
        let args = [
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            &p,
        ];
        match run_limited(ffprobe, &args, Duration::from_secs(PROBE_SECONDS)) {
            Ok(r) if r.code == Some(0) => match serde_json::from_slice::<Value>(&r.stdout) {
                Ok(doc) => from_ffprobe(&doc),
                Err(e) => Probe {
                    error: Some(format!("ffprobe's answer didn't read: {e}")),
                    tool: "ffprobe".into(),
                    ..Probe::default()
                },
            },
            Ok(r) => Probe {
                error: Some(match tail(&r.stderr, 2) {
                    t if t.is_empty() => format!("ffprobe exit {}", r.code.unwrap_or(-1)),
                    t => t,
                }),
                tool: "ffprobe".into(),
                ..Probe::default()
            },
            Err(e) => Probe {
                error: Some(e),
                tool: "ffprobe".into(),
                ..Probe::default()
            },
        }
    } else {
        let ffmpeg = tools.ffmpeg.as_ref()?;
        match run_limited(
            ffmpeg,
            &["-hide_banner", "-nostdin", "-i", &p],
            Duration::from_secs(PROBE_SECONDS),
        ) {
            Ok(r) => from_ffmpeg(&r.stderr),
            Err(e) => Probe {
                error: Some(e),
                tool: "ffmpeg".into(),
                ..Probe::default()
            },
        }
    };
    let m = std::fs::metadata(path).ok();
    found.size = m.as_ref().map(std::fs::Metadata::len);
    found.mtime_ns = m.as_ref().and_then(mtime_ns);
    found.at = fusion_catalogue::clock::time();
    Some(found)
}

/// The first seconds decoded (`ffmpeg -xerror ... -f null`): sound that only looks right in its header fails here.
pub fn decode_check(path: &Path, tools: &Tools, seconds: u32) -> Option<Value> {
    let ffmpeg = tools.ffmpeg.as_ref()?;
    let p = path.to_string_lossy();
    let t = seconds.to_string();
    let args = [
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-xerror",
        "-i",
        &p,
        "-t",
        &t,
        "-vn",
        "-f",
        "null",
        "-",
    ];
    Some(
        match run_limited(ffmpeg, &args, Duration::from_secs(PROBE_SECONDS * 2)) {
            Ok(r) => {
                let said = tail(&r.stderr, 3);
                json!({"ok": r.code == Some(0), "seconds": seconds, "error": (r.code != Some(0) || !said.is_empty()).then_some(said)})
            }
            Err(e) => json!({"ok": false, "seconds": seconds, "error": e}),
        },
    )
}

/// What a remote says of a file (`rclone lsjson --stat`).
#[derive(Debug, Clone, Default)]
pub struct RemoteStat {
    /// None: it couldn't be asked.
    pub exists: Option<bool>,
    pub size: Option<i64>,
    pub mtime: Option<String>,
    pub error: Option<String>,
    pub at: f64,
}

impl RemoteStat {
    pub fn view(&self) -> Value {
        json!({"exists": self.exists, "size": self.size, "modified": self.mtime, "error": self.error, "at": self.at})
    }
}

pub fn rclone_ctx<'a>(
    cfg: &'a Settings,
    api: &'a Api,
    home: &'a Path,
) -> fusion_reads::storage::Ctx<'a> {
    fusion_reads::storage::Ctx {
        cfg,
        env: &api.env,
        home,
    }
}

pub fn remote_stat_now(c: &fusion_reads::storage::Ctx, uri: &str) -> RemoteStat {
    let at = fusion_catalogue::clock::time();
    match fusion_reads::storage::run(c, &["lsjson", "--stat", uri], 60.0, false, None) {
        Ok(r) if r.code == Some(0) => match serde_json::from_str::<Value>(&r.stdout) {
            Ok(v) if v["IsDir"] == true => RemoteStat {
                exists: Some(false),
                error: Some("a folder, not a file".into()),
                at,
                ..RemoteStat::default()
            },
            Ok(v) => RemoteStat {
                exists: Some(true),
                size: v["Size"].as_i64().filter(|n| *n >= 0),
                mtime: v["ModTime"].as_str().map(str::to_string),
                error: None,
                at,
            },
            Err(e) => RemoteStat {
                error: Some(format!("rclone's answer didn't read: {e}")),
                at,
                ..RemoteStat::default()
            },
        },
        Ok(r) if r.code == Some(3) || r.stderr.contains("not found") => RemoteStat {
            exists: Some(false),
            at,
            ..RemoteStat::default()
        },
        Ok(r) => RemoteStat {
            error: Some(match tail(&r.stderr, 1) {
                t if t.is_empty() => format!("rclone exit {}", r.code.unwrap_or(-1)),
                t => t,
            }),
            at,
            ..RemoteStat::default()
        },
        Err(e) => RemoteStat {
            error: Some(e.message),
            at,
            ..RemoteStat::default()
        },
    }
}

/// Probes and remote answers kept until the file changes (a probe) or for a while (a remote's).
fn probes() -> &'static Mutex<HashMap<String, Probe>> {
    static P: OnceLock<Mutex<HashMap<String, Probe>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remotes() -> &'static Mutex<HashMap<String, RemoteStat>> {
    static R: OnceLock<Mutex<HashMap<String, RemoteStat>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long what a remote said is taken as so.
pub const REMOTE_KEPT: f64 = 15.0 * 60.0;

pub fn keep_probe(path: &str, p: &Probe) {
    probes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_string(), p.clone());
}

/// The kept probe of this file, if it hasn't changed since.
pub fn kept_probe(path: &str, found: &Found) -> Option<Probe> {
    let all = probes().lock().unwrap_or_else(|e| e.into_inner());
    all.get(path)
        .filter(|p| p.size == found.size && p.mtime_ns == found.mtime_ns)
        .cloned()
}

pub fn keep_remote(uri: &str, r: &RemoteStat) {
    if r.exists.is_some() {
        remotes()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uri.to_string(), r.clone());
    }
}

pub fn kept_remote(uri: &str) -> Option<RemoteStat> {
    let now = fusion_catalogue::clock::time();
    remotes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(uri)
        .filter(|r| now - r.at < REMOTE_KEPT)
        .cloned()
}

/// The run's words that say the sound couldn't be read (audio.py UNREADABLE and NO_AUDIO, the pipeline's own): the
/// catalogue's own list, which also decides what an invalid source file is (ADR-104).
pub const UNREADABLE: [&str; 13] = fusion_catalogue::invalid::WORDS;

/// The run's words that point at a step after the sound was read.
pub const LATER: [&str; 7] = [
    "whisper",
    "transcri",
    "diariz",
    "pyannote",
    "translat",
    "sensevoice",
    "speaker",
];

/// Why it failed, from what's on disk (or on the remote), the probe and the run's message.
pub fn classify(
    row: &Row,
    found: &Found,
    audio: Option<&Probe>,
    remote: Option<&RemoteStat>,
) -> Reason {
    // what the system refused is a permission; any other error reading it (the disk, not a file) makes it unreadable
    let cant = if found.denied {
        Reason::Permission
    } else {
        Reason::Unreadable
    };
    if row.remote.is_empty() {
        match found.exists {
            Some(false) => {
                return if found.placeholder.is_some() {
                    Reason::ICloud
                } else {
                    Reason::Gone
                };
            }
            None => return cant,
            Some(true) => {}
        }
        if found.dataless {
            return Reason::ICloud;
        }
        if found.readable == Some(false) {
            return cant;
        }
        if found.size == Some(0) {
            return Reason::Empty;
        }
    } else {
        // the recording is on a remote: what's here is pytts's copy of it, while it's kept
        if let Some(r) = remote {
            if r.exists == Some(false) {
                return Reason::Gone;
            }
            if r.size == Some(0) {
                return Reason::Empty;
            }
        } else if found.exists == Some(true) && found.size == Some(0) {
            return Reason::Empty;
        }
    }
    if audio.is_some_and(|p| !p.ok) {
        return Reason::Unreadable;
    }
    let said = row.status.to_lowercase();
    if UNREADABLE.iter().any(|n| said.contains(n)) {
        return Reason::Unreadable;
    }
    if row.past_decode() || LATER.iter().any(|n| said.contains(n)) {
        return Reason::Transcript;
    }
    Reason::Other
}

/// A failed recording, looked at.
#[derive(Debug, Clone)]
pub struct Item {
    pub row: Row,
    pub folder: Option<Folder>,
    /// The file here (for a remote's recording: pytts's copy of it).
    pub found: Found,
    pub audio: Option<Probe>,
    pub remote: Option<RemoteStat>,
    pub reason: Reason,
    /// queued or running: being transcribed now.
    pub busy: Option<String>,
}

impl Item {
    /// The size that counts: the remote's for a remote's recording (when known), else the file's here.
    pub fn bytes(&self) -> u64 {
        if !self.row.remote.is_empty()
            && let Some(r) = &self.remote
        {
            return r.size.and_then(|n| u64::try_from(n).ok()).unwrap_or(0);
        }
        self.found
            .size
            .or_else(|| self.found.placeholder.as_ref().map(|p| p.1))
            .unwrap_or(0)
    }

    pub fn icloud(&self) -> Option<&'static str> {
        if self.found.dataless {
            Some("dataless")
        } else if self.found.exists == Some(false) && self.found.placeholder.is_some() {
            Some("placeholder")
        } else {
            None
        }
    }

    /// What lists show.
    pub fn view(&self) -> Value {
        let r = &self.row;
        let dir = Path::new(&r.path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        json!({
            "id": r.id, "name": r.name, "path": r.path, "dir": dir,
            "remote": (!r.remote.is_empty()).then_some(&r.remote),
            "folder": self.folder.as_ref().map(|f| &f.path),
            "folder_kind": self.folder.as_ref().map(|f| if f.remote { "remote" } else if f.inbox { "inbox" } else { "local" }),
            "reason": self.reason.id(),
            "kind": r.kind,
            "exists": self.found.exists, "size": self.found.size, "bytes": self.bytes(),
            "catalogued_size": r.size,
            "icloud": self.icloud(),
            "placeholder": self.found.placeholder.as_ref().map(|p| p.0.to_string_lossy().into_owned()),
            "readable": self.found.readable, "fs_error": self.found.error,
            "audio": self.audio.as_ref().map(Probe::view),
            "on_remote": self.remote.as_ref().map(RemoteStat::view),
            "status": r.status, "at": r.at, "stage": r.stages.last(), "has_trace": r.has_trace,
            "busy": self.busy,
        })
    }
}

/// The failed recordings and invalid source files in the catalogue (these ids only, when given; those whose path or name has `q`).
pub fn failed_rows(
    st: &fusion_catalogue::Store,
    ids: Option<&[i64]>,
    q: Option<&str>,
) -> Result<Vec<Row>> {
    let mut sql = "SELECT m.id, m.path, m.name, m.remote, m.size, m.mtime_ns, r.status, r.updated AS at, r.timings, \
                   r.error IS NOT NULL AS has_trace, r.kind FROM results r JOIN media m ON m.id = r.media_id \
                   WHERE r.kind IN ('failed', 'invalid')"
        .to_string();
    let mut args: Vec<Py> = Vec::new();
    if let Some(ids) = ids {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(&format!(" AND m.id IN ({})", db::marks(ids.len())));
        args.extend(db::ints(ids));
    }
    if let Some(q) = q.map(str::trim).filter(|q| !q.is_empty()) {
        let like = format!(
            "%{}%",
            q.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        sql.push_str(" AND (m.path LIKE ? ESCAPE '\\' OR m.name LIKE ? ESCAPE '\\' OR m.remote LIKE ? ESCAPE '\\')");
        args.extend([Py::Str(like.clone()), Py::Str(like.clone()), Py::Str(like)]);
    }
    sql.push_str(" ORDER BY r.updated DESC, m.id DESC");
    Ok(db::all(st, &sql, &args)?
        .into_iter()
        .map(|d| {
            let stages = match db::loads(db::at(&d, "timings")) {
                Some(Py::Dict(t)) => t.iter().map(|(k, _)| k.to_str()).collect(),
                _ => Vec::new(),
            };
            Row {
                id: db::i(db::at(&d, "id")).unwrap_or(0),
                path: str_or_empty(db::at(&d, "path")),
                name: str_or_empty(db::at(&d, "name")),
                remote: str_or_empty(db::at(&d, "remote")),
                size: db::i(db::at(&d, "size")),
                mtime_ns: db::i(db::at(&d, "mtime_ns")),
                status: str_or_empty(db::at(&d, "status")),
                at: number(db::at(&d, "at")),
                stages,
                has_trace: db::at(&d, "has_trace").truthy(),
                kind: str_or_empty(db::at(&d, "kind")),
            }
        })
        .collect())
}

/// Recordings being transcribed now or waiting their turn (the processing table): path -> queued | running.
pub fn busy(st: &fusion_catalogue::Store) -> HashMap<String, String> {
    db::all(st, "SELECT path, state FROM processing", &[])
        .unwrap_or_default()
        .into_iter()
        .map(|d| {
            (
                str_or_empty(db::at(&d, "path")),
                str_or_empty(db::at(&d, "state")),
            )
        })
        .collect()
}

/// A recording looked at now (what was kept of its probe and its remote taken as they are).
pub fn inspect(row: Row, folders: &[Folder], busy: &HashMap<String, String>) -> Item {
    let found = look(Path::new(&row.path));
    let audio = kept_probe(&row.path, &found);
    let remote = (!row.remote.is_empty())
        .then(|| kept_remote(&row.remote))
        .flatten();
    let reason = classify(&row, &found, audio.as_ref(), remote.as_ref());
    let folder = folder_of(folders, &row.path, &row.remote).cloned();
    let busy = busy.get(&row.path).cloned();
    Item {
        row,
        folder,
        found,
        audio,
        remote,
        reason,
        busy,
    }
}

/// Worth probing: a file here with something in it that can be read without downloading it.
pub fn probeable(found: &Found) -> bool {
    found.exists == Some(true)
        && found.is_file
        && !found.dataless
        && found.readable == Some(true)
        && found.size.unwrap_or(0) > 0
}

/// Probe it (and ask its remote) now, keep the answers and look at it again.
pub fn deepen(item: &mut Item, tools: &Tools, rc: Option<&fusion_reads::storage::Ctx>) {
    if probeable(&item.found)
        && let Some(p) = probe_now(Path::new(&item.row.path), tools)
    {
        keep_probe(&item.row.path, &p);
        item.audio = Some(p);
    }
    if !item.row.remote.is_empty()
        && let Some(c) = rc
    {
        let r = remote_stat_now(c, &item.row.remote);
        keep_remote(&item.row.remote, &r);
        item.remote = Some(r);
    }
    item.reason = classify(
        &item.row,
        &item.found,
        item.audio.as_ref(),
        item.remote.as_ref(),
    );
}

/// The files a run leaves next to a recording: each one's path and size (None: not there).
pub fn outputs(path: &Path) -> Vec<(&'static str, PathBuf, Option<u64>)> {
    let o = fusion_reads::sidecars::outputs(path);
    [
        ("transcript", o.transcript),
        ("json", o.json),
        ("srt", o.srt),
        ("dialog", o.dialog),
        ("translation", o.translation),
        ("translation_srt", o.translation_srt),
        ("partial", o.partial),
        ("skipped", o.skipped),
        ("deferred", o.deferred),
        ("restored", o.restored),
    ]
    .into_iter()
    .map(|(k, p)| {
        let size = std::fs::metadata(&p)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|m| m.len());
        (k, p, size)
    })
    .collect()
}

/// How far its transcript got: "partial" (pieces of a long one were kept), "empty" (a transcript of 0 bytes),
/// "there" (one from before, or written before a later step failed) or "none".
pub fn transcript_state(outs: &[(&'static str, PathBuf, Option<u64>)]) -> &'static str {
    let size = |k: &str| outs.iter().find(|o| o.0 == k).and_then(|o| o.2);
    if size("partial").is_some() {
        "partial"
    } else {
        match size("transcript") {
            Some(0) => "empty",
            Some(_) => "there",
            None => "none",
        }
    }
}

pub fn outputs_view(outs: &[(&'static str, PathBuf, Option<u64>)]) -> Value {
    Value::Array(
        outs.iter()
            .map(|(k, p, size)| json!({"kind": k, "path": p.to_string_lossy(), "exists": size.is_some(), "size": size}))
            .collect(),
    )
}

/// The run's whole error (its traceback and what the tool said).
pub fn trace(st: &fusion_catalogue::Store, id: i64) -> Result<Option<String>> {
    Ok(db::one(
        st,
        "SELECT error FROM results WHERE media_id = ?",
        &[Py::Int(id.into())],
    )?
    .map(|d| str_or_empty(db::at(&d, "error")))
    .filter(|t| !t.is_empty()))
}

/// One failed recording, looked into now: probed (and its first seconds decoded), its remote asked, its error in full,
/// its transcript files.
pub fn detail(api: &Api, id: i64) -> Result<Value> {
    let st = api.store()?;
    let cfg = api.cfg()?;
    let Some(row) = failed_rows(&st, Some(&[id]), None)?.into_iter().next() else {
        return Err(PyError::new(
            "LookupError",
            "that recording didn't fail (or isn't in the catalogue)",
        ));
    };
    let folders = folders(api, &st)?;
    let busy = busy(&st);
    let mut item = inspect(row, &folders, &busy);
    let tools = tools(&cfg);
    let home = fusion_reads::api::home(api);
    let c = rclone_ctx(&cfg, api, &home);
    deepen(&mut item, &tools, Some(&c));
    let path = PathBuf::from(&item.row.path);
    let decode = if probeable(&item.found) && item.audio.as_ref().is_some_and(|p| p.ok) {
        decode_check(&path, &tools, 30)
    } else {
        None
    };
    let outs = outputs(&path);
    let mut v = item.view();
    v["error"] = json!(trace(&st, id)?);
    v["outputs"] = outputs_view(&outs);
    v["transcript"] = json!(transcript_state(&outs));
    v["decode"] = decode.unwrap_or(Value::Null);
    v["tools"] = json!({"ffprobe": tools.ffprobe, "ffmpeg": tools.ffmpeg});
    v["reason_label"] = json!(item.reason.label());
    v["reason_help"] = json!(item.reason.help());
    v["mtime_ns"] = json!(item.found.mtime_ns);
    v["catalogued_mtime_ns"] = json!(item.row.mtime_ns);
    v["changed"] =
        json!(
            item.found.exists == Some(true)
                && (item.row.size.is_some_and(
                    |n| Some(n) != item.found.size.and_then(|x| i64::try_from(x).ok())
                ) || item
                    .row
                    .mtime_ns
                    .is_some_and(|t| Some(t) != item.found.mtime_ns))
        );
    v["stages"] = json!(item.row.stages);
    let (can, why) = crate::triage::delete::deletable(api, &item, &folders);
    v["deletable"] = json!(can);
    v["why_not"] = json!(why);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str, stages: &[&str]) -> Row {
        Row {
            id: 1,
            path: "/x/a.m4a".into(),
            status: status.into(),
            stages: stages.iter().map(|s| s.to_string()).collect(),
            ..Row::default()
        }
    }

    fn there(size: u64) -> Found {
        Found {
            exists: Some(true),
            is_file: true,
            size: Some(size),
            readable: Some(true),
            ..Found::default()
        }
    }

    #[test]
    fn reasons_from_the_file_first_then_the_probe_then_the_run() {
        let r = row("FAILED: whisper-cli exit 1: boom", &["decode", "whisper"]);
        assert_eq!(classify(&r, &there(10), None, None), Reason::Transcript);
        assert_eq!(classify(&r, &there(0), None, None), Reason::Empty);
        let gone = Found {
            exists: Some(false),
            ..Found::default()
        };
        assert_eq!(classify(&r, &gone, None, None), Reason::Gone);
        let ph = Found {
            exists: Some(false),
            placeholder: Some((PathBuf::from("/x/.a.m4a.icloud"), 160)),
            ..Found::default()
        };
        assert_eq!(classify(&r, &ph, None, None), Reason::ICloud);
        let dl = Found {
            dataless: true,
            readable: None,
            ..there(5_000_000)
        };
        assert_eq!(classify(&r, &dl, None, None), Reason::ICloud);
        let locked = Found {
            readable: Some(false),
            denied: true,
            ..there(10)
        };
        assert_eq!(classify(&r, &locked, None, None), Reason::Permission);
        let hidden = Found {
            exists: None,
            readable: Some(false),
            denied: true,
            ..Found::default()
        };
        assert_eq!(classify(&r, &hidden, None, None), Reason::Permission);
        // the disk failing (EIO), or what isn't a file: unreadable, not a permission
        let broken = Found {
            readable: Some(false),
            error: Some("Input/output error (os error 5)".into()),
            ..there(10)
        };
        assert_eq!(classify(&r, &broken, None, None), Reason::Unreadable);
        let looped = Found {
            exists: None,
            readable: Some(false),
            ..Found::default()
        };
        assert_eq!(classify(&r, &looped, None, None), Reason::Unreadable);
        let bad = Probe {
            ok: false,
            error: Some("moov atom not found".into()),
            ..Probe::default()
        };
        assert_eq!(
            classify(&r, &there(10), Some(&bad), None),
            Reason::Unreadable
        );
        let r2 = row(
            "FAILED: ffmpeg exit 1: x.m4a: Invalid data found when processing input",
            &["decode"],
        );
        assert_eq!(classify(&r2, &there(10), None, None), Reason::Unreadable);
        let r3 = row("FAILED: worker process died (out of memory?)", &[]);
        assert_eq!(classify(&r3, &there(10), None, None), Reason::Other);
        let r4 = row(
            "FAILED: worker process died (out of memory?)",
            &["decode", "quality"],
        );
        assert_eq!(classify(&r4, &there(10), None, None), Reason::Transcript);
    }

    #[test]
    fn a_remotes_recording_by_what_the_remote_says() {
        let mut r = row("FAILED: whisper-cli exit 1", &[]);
        r.remote = "box:rec/a.m4a".into();
        let gone_here = Found {
            exists: Some(false),
            ..Found::default()
        };
        assert_eq!(classify(&r, &gone_here, None, None), Reason::Transcript);
        let none = RemoteStat {
            exists: Some(false),
            ..RemoteStat::default()
        };
        assert_eq!(classify(&r, &gone_here, None, Some(&none)), Reason::Gone);
        let empty = RemoteStat {
            exists: Some(true),
            size: Some(0),
            ..RemoteStat::default()
        };
        assert_eq!(classify(&r, &gone_here, None, Some(&empty)), Reason::Empty);
    }

    #[test]
    fn placeholders_folders_and_remote_folders() {
        assert_eq!(
            placeholder_of(Path::new("/a/b c.m4a")),
            Some(PathBuf::from("/a/.b c.m4a.icloud"))
        );
        assert!(under_remote("box:rec/a.m4a", "box:rec"));
        assert!(under_remote("box:rec/a.m4a", "box:"));
        assert!(!under_remote("box:recordings/a.m4a", "box:rec"));
        assert!(!under_remote("box:rec", "box:rec"));
        let f = |p: &str, remote: bool| Folder {
            path: p.into(),
            remote,
            inbox: false,
            from: "catalogue",
            id: None,
            real: None,
        };
        let all = [f("/r", false), f("/r/deep", false), f("box:rec", true)];
        assert_eq!(
            folder_of(&all, "/r/deep/a.m4a", "").map(|x| x.path.as_str()),
            Some("/r/deep")
        );
        assert_eq!(
            folder_of(&all, "/r/a.m4a", "").map(|x| x.path.as_str()),
            Some("/r")
        );
        assert_eq!(
            folder_of(&all, "/rx/a.m4a", "").map(|x| x.path.as_str()),
            None
        );
        assert_eq!(
            folder_of(&all, "/cache/a.m4a", "box:rec/a.m4a").map(|x| x.path.as_str()),
            Some("box:rec")
        );
    }

    #[test]
    fn a_file_looked_at() {
        let dir = std::env::temp_dir().join(format!("pytts-triage-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let full = dir.join("full.m4a");
        std::fs::write(&full, b"abc").unwrap();
        let f = look(&full);
        assert_eq!(
            (f.exists, f.size, f.readable),
            (Some(true), Some(3), Some(true))
        );
        std::fs::write(dir.join(".evicted.m4a.icloud"), b"bplist00").unwrap();
        let ph = look(&dir.join("evicted.m4a"));
        assert_eq!(ph.exists, Some(false));
        assert_eq!(ph.placeholder.as_ref().map(|p| p.1), Some(8));
        assert!(look(&dir.join("nothing.m4a")).placeholder.is_none());
        // a folder where the recording was: there, but not a file to read
        std::fs::create_dir_all(dir.join("folder.m4a")).unwrap();
        let folder = look(&dir.join("folder.m4a"));
        assert_eq!(
            (
                folder.exists,
                folder.is_file,
                folder.readable,
                folder.denied
            ),
            (Some(true), false, Some(false), false)
        );
        let r = Row {
            path: "x".into(),
            ..Row::default()
        };
        assert_eq!(classify(&r, &folder, None, None), Reason::Unreadable);
        // a part of the path that's a file now (ENOTDIR): not there
        let through = look(&full.join("a.m4a"));
        assert_eq!(
            (through.exists, classify(&r, &through, None, None)),
            (Some(false), Reason::Gone)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ffprobe_and_ffmpeg_read() {
        let doc: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video","disposition":{"attached_pic":1}},{"codec_type":"audio","codec_name":"aac",
                "sample_rate":"44100","channels":2}],"format":{"format_name":"mov,mp4,m4a","duration":"12.5"}}"#,
        )
        .unwrap();
        let p = from_ffprobe(&doc);
        assert!(p.ok && !p.video);
        assert_eq!(
            (p.duration, p.codec.as_deref(), p.sample_rate),
            (Some(12.5), Some("aac"), Some(44100))
        );
        let none = from_ffprobe(&serde_json::json!({"streams": [], "format": {}}));
        assert!(!none.ok && none.error.is_some());
        let said = "Input #0, wav, from 'a.wav':\n  Duration: 00:01:02.50, bitrate: 256 kb/s\n  Stream #0:0: Audio: pcm_s16le, 16000 Hz, mono, s16\n";
        let m = from_ffmpeg(said);
        assert!(m.ok);
        assert_eq!((m.duration, m.sample_rate), (Some(62.5), Some(16000)));
        let broken = from_ffmpeg(
            "[mov,mp4,m4a,3gp,3g2,mj2 @ 0x1] moov atom not found\na.m4a: Invalid data found when processing input\n",
        );
        assert!(!broken.ok && broken.error.is_some_and(|e| e.contains("Invalid data")));
    }

    #[test]
    fn transcript_states() {
        let o = |t: Option<u64>, partial: Option<u64>| {
            vec![
                ("transcript", PathBuf::new(), t),
                ("partial", PathBuf::new(), partial),
            ]
        };
        assert_eq!(transcript_state(&o(None, None)), "none");
        assert_eq!(transcript_state(&o(Some(0), None)), "empty");
        assert_eq!(transcript_state(&o(Some(9), None)), "there");
        assert_eq!(transcript_state(&o(None, Some(9))), "partial");
    }
}
