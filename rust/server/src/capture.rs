//! Screen capture (unit SC; plan §12 `source.screen`, P11): Fusion records the screen (and, when asked, the
//! microphone) as short video files in its own folder, and hands each finished one to the watcher like any recording:
//! its sound is transcribed, and the built-in flow `video-frames` keeps its keyframes beside the transcript.
//!
//! Recording goes through ffmpeg's own screen grabbers (macOS avfoundation, Windows gdigrab, Linux x11grab), with the
//! ffmpeg Fusion already uses (on PATH, set, or downloaded on first use: ADR-032), so nothing new is installed. The
//! grabber arguments are ported from anytopdf (`crates/anytopdf-builtin/src/capture.rs`, MIT).
//!
//! On a Mac with macOS 15 or later the recording goes through ScreenCaptureKit instead (ADR-115, `capture/mac.rs`):
//! the windows the owner keeps private are cut out of the picture while everything else goes on being recorded, and
//! the computer's own sound (a call, a video) can be recorded with the microphone. `engine: "ffmpeg"` keeps ffmpeg.
//!
//! The owner decides (ADR-045): off until turned on; pause for a while or until resumed; apps and window titles
//! that stop recording while they're in front (password managers and private browser windows by default); files
//! older than `keep_days` deleted from the capture folder (only files this module made there). Settings are
//! `<home>/capture.json`; the routes are `/api/capture…`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

#[cfg(target_os = "macos")]
mod mac;

pub const ROUTES: [&str; 6] = [
    "GET /api/capture",
    "PUT /api/capture",
    "POST /api/capture/start",
    "POST /api/capture/stop",
    "POST /api/capture/pause",
    "POST /api/capture/resume",
];

/// Apps that stop recording while they're in front, unless the owner changes the list.
pub const DEFAULT_EXCLUDE_APPS: [&str; 9] = [
    "1Password",
    "Bitwarden",
    "KeePassXC",
    "Keychain Access",
    "Passwords",
    "LastPass",
    "Dashlane",
    "Enpass",
    "Proton Pass",
];

/// Window titles (any part, any case) that stop recording while they're in front.
pub const DEFAULT_EXCLUDE_TITLES: [&str; 4] = [
    "Private Browsing",
    "Incognito",
    "InPrivate",
    "Private Window",
];

/// What the owner set (`<home>/capture.json`).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Recording: off until the owner turns it on.
    pub on: bool,
    /// Frames a second (screens change slowly; 1 keeps files small).
    pub fps: f64,
    /// Minutes in one file.
    pub segment_min: f64,
    /// The microphone too (a meeting); off by default.
    pub audio: bool,
    /// The computer's own sound too (the other side of a call, a video); Macs through ScreenCaptureKit only; off by
    /// default.
    pub system_audio: bool,
    /// `auto` (ScreenCaptureKit on a Mac that has it, else ffmpeg) or `ffmpeg`.
    pub engine: String,
    /// Which screen (macOS screen index, Windows output, X11 display number); None: the main one.
    pub display: Option<u32>,
    pub exclude_apps: Vec<String>,
    pub exclude_titles: Vec<String>,
    /// Files older than this many days are deleted from the capture folder (0: kept).
    pub keep_days: u32,
    /// Where files go; None: `<home>/capture/screen`.
    pub folder: Option<String>,
    /// An ffmpeg input of the owner's own instead of the screen grabber (`lavfi:testsrc2=size=640x360`,
    /// `kmsgrab:-`): format before the first colon, input after.
    pub source: Option<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            on: false,
            fps: 1.0,
            segment_min: 5.0,
            audio: false,
            system_audio: false,
            engine: "auto".into(),
            display: None,
            exclude_apps: DEFAULT_EXCLUDE_APPS.iter().map(|s| s.to_string()).collect(),
            exclude_titles: DEFAULT_EXCLUDE_TITLES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            keep_days: 30,
            folder: None,
            source: None,
        }
    }
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    })
}

impl Settings {
    /// These settings with what `patch` changes (only the keys it has), checked.
    pub fn patched(&self, patch: &Value) -> Result<Settings> {
        let mut s = self.clone();
        let Some(p) = patch.as_object() else {
            return Err(value_error("capture settings: a JSON object"));
        };
        for (k, v) in p {
            match k.as_str() {
                "on" => {
                    s.on = v
                        .as_bool()
                        .ok_or_else(|| value_error("on: true or false"))?
                }
                "audio" => {
                    s.audio = v
                        .as_bool()
                        .ok_or_else(|| value_error("audio: true or false"))?
                }
                "system_audio" => {
                    s.system_audio = v
                        .as_bool()
                        .ok_or_else(|| value_error("system_audio: true or false"))?
                }
                "engine" => {
                    s.engine = match v.as_str().map(str::trim) {
                        Some(e @ ("auto" | "ffmpeg")) => e.to_string(),
                        _ => return Err(value_error("engine: \"auto\" or \"ffmpeg\"")),
                    };
                }
                "fps" => s.fps = v.as_f64().ok_or_else(|| value_error("fps: a number"))?,
                "segment_min" => {
                    s.segment_min = v
                        .as_f64()
                        .ok_or_else(|| value_error("segment_min: minutes"))?;
                }
                "display" => {
                    s.display = match v {
                        Value::Null => None,
                        _ => Some(
                            v.as_u64()
                                .and_then(|n| u32::try_from(n).ok())
                                .ok_or_else(|| value_error("display: a screen number, or null"))?,
                        ),
                    };
                }
                "exclude_apps" => {
                    s.exclude_apps = strings(v)
                        .ok_or_else(|| value_error("exclude_apps: a list of app names"))?;
                }
                "exclude_titles" => {
                    s.exclude_titles = strings(v).ok_or_else(|| {
                        value_error("exclude_titles: a list of words in window titles")
                    })?;
                }
                "keep_days" => {
                    s.keep_days = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| value_error("keep_days: whole days (0 keeps them)"))?;
                }
                "folder" | "source" => {
                    let text = match v {
                        Value::Null => None,
                        Value::String(t) if t.trim().is_empty() => None,
                        Value::String(t) => Some(t.trim().to_string()),
                        _ => return Err(value_error(format!("{k}: text, or null"))),
                    };
                    if k == "folder" {
                        s.folder = text;
                    } else {
                        s.source = text;
                    }
                }
                _ => return Err(value_error(format!("capture settings have no {k:?}"))),
            }
        }
        if !s.fps.is_finite() || !(0.2..=30.0).contains(&s.fps) {
            return Err(value_error("fps: 0.2 to 30 frames a second"));
        }
        if !s.segment_min.is_finite() || !(0.1..=120.0).contains(&s.segment_min) {
            return Err(value_error("segment_min: 0.1 to 120 minutes a file"));
        }
        if let Some(src) = &s.source
            && !src.contains(':')
        {
            return Err(value_error(
                "source: <ffmpeg format>:<input>, like lavfi:testsrc2",
            ));
        }
        Ok(s)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "on": self.on, "fps": self.fps, "segment_min": self.segment_min, "audio": self.audio,
            "system_audio": self.system_audio, "engine": self.engine,
            "display": self.display, "exclude_apps": self.exclude_apps, "exclude_titles": self.exclude_titles,
            "keep_days": self.keep_days, "folder": self.folder, "source": self.source,
        })
    }

    /// From `<home>/capture.json` (the defaults when it's missing or unreadable).
    pub fn load(home: &Path) -> Settings {
        std::fs::read(home.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| Settings::default().patched(&v).ok())
            .unwrap_or_default()
    }

    /// Written to `<home>/capture.json` (a whole file, renamed into place).
    pub fn save(&self, home: &Path) -> Result<()> {
        let path = home.join(FILE);
        let tmp = home.join(format!(".{FILE}.{}", std::process::id()));
        let text = serde_json::to_string_pretty(&self.to_json())
            .map_err(|e| value_error(e.to_string()))?;
        std::fs::write(&tmp, text + "\n")
            .and_then(|()| std::fs::rename(&tmp, &path))
            .map_err(|e| fusion_config::path::os_error(&e, &path.to_string_lossy()))
    }

    /// The folder recordings go to.
    pub fn folder_in(&self, home: &Path) -> PathBuf {
        match &self.folder {
            Some(f) => {
                let p = PathBuf::from(fusion_config::path::expanduser(
                    f,
                    &fusion_config::Env::process(),
                ));
                if p.is_absolute() { p } else { home.join(p) }
            }
            None => home.join("capture").join("screen"),
        }
    }

    /// Whether this app and window title stop recording: an app named in the list (any case), or a title holding one
    /// of the words.
    pub fn excludes(&self, front: &Front) -> Option<String> {
        if let Some(app) = self
            .exclude_apps
            .iter()
            .find(|a| a.eq_ignore_ascii_case(front.app.trim()))
        {
            return Some(app.clone());
        }
        let title = front.title.to_lowercase();
        self.exclude_titles
            .iter()
            .find(|t| !t.is_empty() && title.contains(&t.to_lowercase()))
            .map(|t| format!("a window titled with \"{t}\""))
    }
}

const FILE: &str = "capture.json";

// ------------------------------------------------------------------------------------------------ the grabber

/// The app in front and its window's title (empty when it can't be told).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Front {
    pub app: String,
    pub title: String,
}

/// A window the system lists (ScreenCaptureKit): its number, its app and its title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub id: u32,
    pub app: String,
    pub title: String,
}

/// The windows these settings cut out of the picture (their numbers, sorted) and what they are (each said once):
/// an excluded app's windows, and windows whose titles hold an excluded word.
pub fn left_out(s: &Settings, windows: &[Window]) -> (Vec<u32>, Vec<String>) {
    let mut ids = Vec::new();
    let mut why: Vec<String> = Vec::new();
    for w in windows {
        let front = Front {
            app: w.app.clone(),
            title: w.title.clone(),
        };
        if let Some(because) = s.excludes(&front) {
            ids.push(w.id);
            if !why.contains(&because) {
                why.push(because);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    (ids, why)
}

/// Whether these settings record through ScreenCaptureKit here (`sck`: this Mac has it).
pub fn uses_sck(s: &Settings, os: &str, sck: bool) -> bool {
    os == "macos" && sck && s.source.is_none() && s.engine != "ffmpeg"
}

/// Whether this Mac records through ScreenCaptureKit (macOS 15 and later); false elsewhere.
pub fn sck_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The ffmpeg input for this computer's screen (and microphone).
pub fn input_args(s: &Settings, os: &str) -> Vec<String> {
    let rate = fmt(s.fps);
    let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    if let Some(src) = &s.source
        && let Some((format, input)) = src.split_once(':')
    {
        let mut a = v(&["-f", format]);
        if format == "lavfi" {
            a.insert(0, "-re".into()); // made, not grabbed: paced like a live screen
        } else {
            a.extend(v(&["-framerate", &rate]));
        }
        a.extend(v(&["-i", input]));
        return a;
    }
    match os {
        "macos" => {
            // avfoundation takes the screen and the microphone in one input: "Capture screen N:<audio>"
            let audio = if s.audio { "default" } else { "none" };
            v(&[
                "-f",
                "avfoundation",
                "-framerate",
                &rate,
                "-capture_cursor",
                "1",
                "-i",
                &format!("Capture screen {}:{audio}", s.display.unwrap_or(0)),
            ])
        }
        // the microphone on Windows needs dshow's device name: not yet (the screen only)
        "windows" => v(&[
            "-f",
            "gdigrab",
            "-framerate",
            &rate,
            "-draw_mouse",
            "1",
            "-i",
            "desktop",
        ]),
        _ => {
            let display = match (s.display, std::env::var("DISPLAY").ok()) {
                (Some(n), _) => format!(":{n}"),
                (None, Some(d)) if !d.is_empty() => d,
                _ => ":0".into(),
            };
            let mut a = v(&[
                "-f",
                "x11grab",
                "-framerate",
                &rate,
                "-draw_mouse",
                "1",
                "-i",
                &display,
            ]);
            if s.audio {
                a.extend(v(&["-f", "pulse", "-i", "default"]));
            }
            a
        }
    }
}

/// ffmpeg's whole command line for one file of `seconds` into `out` (Matroska: readable when cut short; H.264 when
/// this ffmpeg has it, else MJPEG; AAC sound when there is a microphone).
pub fn ffmpeg_args(s: &Settings, os: &str, x264: bool, seconds: f64, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostats", "-loglevel", "error", "-y"]
        .iter()
        .map(|x| x.to_string())
        .collect();
    a.extend(input_args(s, os));
    a.extend(["-t".to_string(), fmt(seconds)]);
    let pix = if x264 { "yuv420p" } else { "yuvj420p" };
    a.extend([
        "-vf".to_string(),
        format!("scale=trunc(iw/2)*2:trunc(ih/2)*2,format={pix}"),
    ]);
    if x264 {
        a.extend(
            [
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-tune",
                "stillimage",
                "-crf",
                "23",
            ]
            .iter()
            .map(|x| x.to_string()),
        );
    } else {
        a.extend(["-c:v", "mjpeg", "-q:v", "4"].iter().map(|x| x.to_string()));
    }
    if has_sound(s, os, false) {
        a.extend(["-c:a", "aac", "-b:a", "64k"].iter().map(|x| x.to_string()));
    } else {
        a.push("-an".into());
    }
    a.push(out.to_string_lossy().into_owned());
    a
}

fn fmt(x: f64) -> String {
    let t = format!("{x:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Whether this ffmpeg has libx264.
fn has_x264(ffmpeg: &str) -> bool {
    Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .any(|w| w == "libx264")
        })
        .unwrap_or(false)
}

/// Runs a small OS program and gives its output, or None (missing, failed, over 2 s).
fn quick(program: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if started.elapsed() > Duration::from_secs(2) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// The value of `"key"="value"` in lsappinfo's output.
pub fn lsappinfo_value(text: &str) -> Option<String> {
    let (_, v) = text.split_once('=')?;
    let v = v.trim().trim_matches('"').trim();
    (!v.is_empty() && v != "[ NULL ]").then(|| v.to_string())
}

/// The app in front now, by the OS's own tools: macOS `lsappinfo` (no permission needed; app only), X11 `xprop`
/// (app class and window title); None where it can't be told (Windows, Wayland, a missing tool).
pub fn frontmost() -> Option<Front> {
    match std::env::consts::OS {
        "macos" => {
            let asn = quick("lsappinfo", &["front"])?;
            let asn = asn.trim();
            if asn.is_empty() {
                return None;
            }
            let name = quick("lsappinfo", &["info", "-only", "name", asn])?;
            Some(Front {
                app: lsappinfo_value(&name)?,
                title: String::new(),
            })
        }
        "linux" => {
            let root = quick("xprop", &["-root", "_NET_ACTIVE_WINDOW"])?;
            let id = root.split_whitespace().last()?.to_string();
            let props = quick("xprop", &["-id", &id, "WM_CLASS", "_NET_WM_NAME"])?;
            Some(xprop_front(&props))
        }
        _ => None,
    }
}

/// The app (WM_CLASS's class, its second name) and the title (_NET_WM_NAME) from xprop's output.
pub fn xprop_front(text: &str) -> Front {
    let mut f = Front::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let names: Vec<&str> = v.split(',').map(|x| x.trim().trim_matches('"')).collect();
        if k.starts_with("WM_CLASS") {
            f.app = names.last().copied().unwrap_or("").to_string();
        } else if k.starts_with("_NET_WM_NAME") {
            f.title = v.trim().trim_matches('"').to_string();
        }
    }
    f
}

// ------------------------------------------------------------------------------------------------ the recorder

/// Where recording is now, as the API says it.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    Paused {
        until: Option<f64>,
    },
    /// An excluded app or window is in front (its name or the title's word).
    Excluded(String),
    Recording {
        file: String,
        since: f64,
        /// What's cut out of the picture now (ScreenCaptureKit only).
        left_out: Vec<String>,
    },
    /// It couldn't record; tries again after a while.
    Failed(String),
}

impl State {
    fn to_json(&self) -> Value {
        match self {
            State::Off => json!({"state": "off"}),
            State::Paused { until } => json!({"state": "paused", "until": until}),
            State::Excluded(why) => json!({"state": "excluded", "because": why}),
            State::Recording {
                file,
                since,
                left_out,
            } => {
                json!({"state": "recording", "file": file, "since": since, "left_out": left_out})
            }
            State::Failed(why) => json!({"state": "failed", "error": why}),
        }
    }
}

pub type Frontmost = Arc<dyn Fn() -> Option<Front> + Send + Sync>;
/// A finished file, handed on, and whether it has sound (the microphone was recorded): with sound, to the watcher to
/// be transcribed; without, catalogued as a video at once.
pub type OnFile = Arc<dyn Fn(&Path, bool) + Send + Sync>;

/// Whether files recorded with these settings here have sound (`sck`: through ScreenCaptureKit).
pub fn has_sound(s: &Settings, os: &str, sck: bool) -> bool {
    if sck {
        return s.audio || s.system_audio;
    }
    s.audio && s.source.is_none() && os != "windows"
}

/// The recorder: a thread of its own that records while it's on, not paused and nothing excluded is in front.
pub struct Recorder {
    pub home: PathBuf,
    pub ffmpeg_setting: String,
    settings: Mutex<Settings>,
    state: Mutex<State>,
    paused_until: Mutex<Option<Option<f64>>>,
    frontmost: Frontmost,
    on_file: OnFile,
    /// Files handed on since the start.
    pub made: Mutex<Vec<PathBuf>>,
    stop: AtomicBool,
    swept: Mutex<Option<Instant>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// A file's name for a recording started at `t`, ending in `ext` (local time is the OS's; UTC here keeps names
/// sortable).
pub fn file_name(t: SystemTime, ext: &str) -> (String, String) {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (y, m, d) = civil(secs / 86400);
    let s = secs % 86400;
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!(
            "screen-{y:04}{m:02}{d:02}-{:02}{:02}{:02}.{ext}",
            s / 3600,
            s % 3600 / 60,
            s % 60
        ),
    )
}

/// Days since 1970-01-01 as (year, month, day) (Howard Hinnant's civil_from_days).
fn civil(days: u64) -> (i64, u32, u32) {
    let z = i64::try_from(days).unwrap_or(0) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Recorder {
    pub fn new(
        home: &Path,
        ffmpeg_setting: &str,
        frontmost: Frontmost,
        on_file: OnFile,
    ) -> Arc<Recorder> {
        Arc::new(Recorder {
            home: home.to_path_buf(),
            ffmpeg_setting: ffmpeg_setting.to_string(),
            settings: Mutex::new(Settings::load(home)),
            state: Mutex::new(State::Off),
            paused_until: Mutex::new(None),
            frontmost,
            on_file,
            made: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            swept: Mutex::new(None),
        })
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// New settings, saved.
    pub fn set(&self, s: Settings) -> Result<()> {
        s.save(&self.home)?;
        *lock(&self.settings) = s;
        Ok(())
    }

    pub fn state(&self) -> State {
        lock(&self.state).clone()
    }

    /// Paused for `minutes` (None: until resumed).
    pub fn pause(&self, minutes: Option<f64>) {
        *lock(&self.paused_until) = Some(minutes.map(|m| now() + m * 60.0));
    }

    pub fn resume(&self) {
        *lock(&self.paused_until) = None;
    }

    /// Why it shouldn't record now (None: it should). `sck`: excluded windows are cut out, so they don't hold it.
    fn hold(&self, sck: bool) -> Option<State> {
        let s = self.settings();
        if !s.on {
            return Some(State::Off);
        }
        {
            let mut p = lock(&self.paused_until);
            match *p {
                Some(Some(until)) if until <= now() => *p = None,
                Some(until) => return Some(State::Paused { until }),
                None => {}
            }
        }
        if !sck
            && let Some(front) = (self.frontmost)()
            && let Some(why) = s.excludes(&front)
        {
            return Some(State::Excluded(why));
        }
        None
    }

    /// Deletes this module's files older than `keep_days` from the capture folder (at most once an hour): only
    /// `screen-*.mkv` and `screen-*.mp4` files, and day folders left empty.
    pub fn sweep(&self, force: bool) -> usize {
        {
            let mut last = lock(&self.swept);
            if !force && last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
                return 0;
            }
            *last = Some(Instant::now());
        }
        let s = self.settings();
        if s.keep_days == 0 {
            return 0;
        }
        let cutoff = SystemTime::now() - Duration::from_secs(u64::from(s.keep_days) * 86400);
        let root = s.folder_in(&self.home);
        let mut gone = 0;
        let Ok(days) = std::fs::read_dir(&root) else {
            return 0;
        };
        for day in days.filter_map(std::result::Result::ok) {
            let dir = day.path();
            if !dir.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(&dir) else {
                continue;
            };
            for f in files.filter_map(std::result::Result::ok) {
                let p = f.path();
                let name = f.file_name().to_string_lossy().into_owned();
                let ours = name.starts_with("screen-")
                    && (name.ends_with(".mkv") || name.ends_with(".mp4"));
                let old = f
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t < cutoff);
                if ours && old && std::fs::remove_file(&p).is_ok() {
                    gone += 1;
                }
            }
            let _ = std::fs::remove_dir(&dir); // only when empty
        }
        gone
    }

    /// Records until stopped: one file at a time while nothing holds it.
    pub fn run(self: &Arc<Self>) {
        let mut x264: Option<bool> = None;
        let mut backoff_until: Option<Instant> = None;
        while !self.stop.load(Ordering::SeqCst) {
            self.sweep(false);
            let sck = uses_sck(&self.settings(), std::env::consts::OS, sck_available());
            if let Some(held) = self.hold(sck) {
                *lock(&self.state) = held;
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            if backoff_until.is_some_and(|t| Instant::now() < t) {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            if sck {
                match self.one_file_sck() {
                    Ok(()) => backoff_until = None,
                    Err(why) => {
                        *lock(&self.state) = State::Failed(why);
                        backoff_until = Some(Instant::now() + Duration::from_secs(30));
                    }
                }
                continue;
            }
            let exe = match fusion_reads::tools::need_ffmpeg(&self.ffmpeg_setting) {
                Ok(e) => e,
                Err(e) => {
                    *lock(&self.state) = State::Failed(e.message);
                    backoff_until = Some(Instant::now() + Duration::from_secs(60));
                    continue;
                }
            };
            let x = *x264.get_or_insert_with(|| has_x264(&exe));
            match self.one_file(&exe, x) {
                Ok(()) => backoff_until = None,
                Err(why) => {
                    *lock(&self.state) = State::Failed(why);
                    backoff_until = Some(Instant::now() + Duration::from_secs(30));
                }
            }
        }
        *lock(&self.state) = State::Off;
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// One file: recorded until its length, a hold, or ffmpeg stops; handed on when it has something in it.
    fn one_file(&self, exe: &str, x264: bool) -> std::result::Result<(), String> {
        let s = self.settings();
        let started = SystemTime::now();
        let (day, name) = file_name(started, "mkv");
        let dir = s.folder_in(&self.home).join(day);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("the capture folder {}: {e}", dir.display()))?;
        let out = dir.join(name);
        let seconds = s.segment_min * 60.0;
        let mut child = Command::new(exe)
            .args(ffmpeg_args(&s, std::env::consts::OS, x264, seconds, &out))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg can't be started: {e}"))?;
        let mut err = child.stderr.take();
        let said = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(e) = err.as_mut() {
                let _ = e.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        });
        *lock(&self.state) = State::Recording {
            file: out.to_string_lossy().into_owned(),
            since: now(),
            left_out: Vec::new(),
        };
        let t0 = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {}
                Err(e) => return Err(format!("ffmpeg: {e}")),
            }
            let over = t0.elapsed().as_secs_f64() > seconds + 30.0;
            if over || self.stop.load(Ordering::SeqCst) || self.hold(false).is_some() {
                break finish(&mut child);
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let said = said.join().unwrap_or_default();
        let size = std::fs::metadata(&out).map_or(0, |m| m.len());
        let quick_fail =
            t0.elapsed() < Duration::from_secs(3) && !status.is_some_and(|s| s.success());
        if size == 0 || quick_fail {
            let _ = std::fs::remove_file(&out);
            let last = said
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            return Err(explain(&last));
        }
        lock(&self.made).push(out.clone());
        (self.on_file)(&out, has_sound(&s, std::env::consts::OS, false));
        Ok(())
    }

    /// One file through ScreenCaptureKit: the windows the settings keep private are cut out (checked twice a
    /// second, so a private window that opens is gone within half a second), until its length, a hold or a failure.
    #[cfg(target_os = "macos")]
    fn one_file_sck(&self) -> std::result::Result<(), String> {
        let s = self.settings();
        let (day, name) = file_name(SystemTime::now(), "mp4");
        let dir = s.folder_in(&self.home).join(day);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("the capture folder {}: {e}", dir.display()))?;
        let out = dir.join(name);
        let seconds = s.segment_min * 60.0;
        let (mut hidden, mut why) = left_out(&s, &mac::windows().map_err(|e| explain(&e))?);
        let mut session = mac::Session::start(&s, &out, &hidden).map_err(|e| explain(&e))?;
        let since = now();
        let file = out.to_string_lossy().into_owned();
        *lock(&self.state) = State::Recording {
            file: file.clone(),
            since,
            left_out: why.clone(),
        };
        let t0 = Instant::now();
        let mut failed = None;
        while t0.elapsed().as_secs_f64() < seconds
            && !self.stop.load(Ordering::SeqCst)
            && self.hold(true).is_none()
        {
            if let Some(e) = session.failed() {
                failed = Some(e);
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            let Ok(windows) = mac::windows() else {
                continue;
            };
            let (ids, now_why) = left_out(&self.settings(), &windows);
            if ids != hidden {
                if let Err(e) = session.hide(&ids) {
                    failed = Some(e);
                    break;
                }
                hidden = ids;
            }
            if now_why != why {
                why = now_why;
                *lock(&self.state) = State::Recording {
                    file: file.clone(),
                    since,
                    left_out: why.clone(),
                };
            }
        }
        let finished = session.finish();
        let size = std::fs::metadata(&out).map_or(0, |m| m.len());
        if let Some(e) = failed.or(finished.err())
            && size == 0
        {
            let _ = std::fs::remove_file(&out);
            return Err(explain(&e));
        }
        if size == 0 {
            let _ = std::fs::remove_file(&out);
            return Err("ScreenCaptureKit stopped before it recorded anything.".to_string());
        }
        lock(&self.made).push(out.clone());
        (self.on_file)(&out, has_sound(&s, std::env::consts::OS, true));
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn one_file_sck(&self) -> std::result::Result<(), String> {
        Err("ScreenCaptureKit is on Macs only.".to_string())
    }
}

/// Asks ffmpeg to finish its file (`q`), then stops it if it doesn't within 10 s.
fn finish(child: &mut Child) -> Option<std::process::ExitStatus> {
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(b"q");
        let _ = i.flush();
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if let Ok(Some(st)) = child.try_wait() {
            return Some(st);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    child.wait().ok()
}

/// ffmpeg's last word, said so the owner knows what to do.
pub fn explain(said: &str) -> String {
    let l = said.to_lowercase();
    if l.contains("not authorized")
        || l.contains("declined")
        || l.contains("permission")
        || l.contains("operation not permitted")
    {
        return "The screen can't be recorded: give Fusion (or the Terminal running it) Screen Recording permission \
                in System Settings > Privacy & Security > Screen & System Audio Recording, then turn capture on \
                again."
            .to_string();
    }
    if l.contains("cannot open display") || l.contains("can't open display") {
        return "The screen can't be recorded: no X11 display here (Wayland isn't supported yet)."
            .to_string();
    }
    if l.contains("unknown input format") {
        return format!(
            "This ffmpeg can't record the screen ({said}). Set an ffmpeg that can in Settings > Audio > ffmpeg."
        );
    }
    if said.is_empty() {
        "ffmpeg stopped before it recorded anything.".to_string()
    } else {
        format!("ffmpeg couldn't record: {said}")
    }
}

/// A recorded file without sound, catalogued as a video resource of its own (origin `found`, by its path): its id.
pub fn catalogue(api: &Api, p: &Path) -> Result<i64> {
    use fusion_resources::model::{self, Kind, NewResource, Origin};
    let st = api.store()?;
    let meta = std::fs::metadata(p)
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
    let mut r = NewResource::new(Kind::Video, Origin::Found);
    r.path = Some(p.to_string_lossy().into_owned());
    r.name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    let mp4 = p.extension().is_some_and(|e| e == "mp4");
    r.ext = Some(if mp4 { "mp4" } else { "mkv" }.into());
    r.mime = Some(if mp4 { "video/mp4" } else { "video/x-matroska" }.into());
    r.size = i64::try_from(meta.len()).ok();
    r.mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    Ok(model::add(&st, &r)?.0)
}

// ------------------------------------------------------------------------------------------------ the service

static RECORDER: OnceLock<Arc<Recorder>> = OnceLock::new();

/// The recorder for this process, started (once) with its thread.
pub fn start(home: &Path, ffmpeg_setting: &str, on_file: OnFile) -> Arc<Recorder> {
    RECORDER
        .get_or_init(|| {
            let r = Recorder::new(home, ffmpeg_setting, Arc::new(frontmost), on_file);
            let me = r.clone();
            let _ = std::thread::Builder::new()
                .name("fusion-capture".into())
                .spawn(move || me.run());
            r
        })
        .clone()
}

fn reply(r: &Recorder) -> Reply {
    let s = r.settings();
    let sck = uses_sck(&s, std::env::consts::OS, sck_available());
    let mut out = Map::new();
    out.insert("settings".into(), s.to_json());
    out.insert("status".into(), r.state().to_json());
    out.insert(
        "folder".into(),
        Value::String(s.folder_in(&r.home).to_string_lossy().into_owned()),
    );
    out.insert(
        "platform".into(),
        json!({
            "os": std::env::consts::OS,
            "excludes_by_title": std::env::consts::OS == "linux" || sck,
            "can_tell_front_app": matches!(std::env::consts::OS, "macos" | "linux"),
            // ScreenCaptureKit: private windows cut out instead of a pause, and the computer's own sound
            "screencapturekit": sck,
            "screencapturekit_here": sck_available(),
            "leaves_windows_out": sck,
            "system_audio": sck,
        }),
    );
    out.insert("files".into(), json!(lock(&r.made).len()));
    Reply::ok(pycompat::from_json(&Value::Object(out)))
}

fn body(req: &Request) -> Result<Value> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| value_error(format!("the body isn't JSON: {e}")))
}

/// `/api/capture…` for this process's recorder; None for other routes.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let r = match RECORDER.get() {
        Some(r) => r.clone(),
        None => {
            // no services in this process (a test, a command): settings only, never recording
            let home = fusion_reads::api::home(api);
            Recorder::new(&home, "", Arc::new(|| None), Arc::new(|_: &Path, _| {}))
        }
    };
    Some(answer(&r, route, req))
}

pub fn answer(r: &Recorder, route: &str, req: &Request) -> Result<Reply> {
    match route {
        "GET /api/capture" => {}
        "PUT /api/capture" => {
            let s = r.settings().patched(&body(req)?)?;
            r.set(s)?;
        }
        "POST /api/capture/start" => {
            let s = r
                .settings()
                .patched(&body(req)?)?
                .patched(&json!({"on": true}))?;
            r.set(s)?;
            r.resume();
        }
        "POST /api/capture/stop" => {
            let s = r.settings().patched(&json!({"on": false}))?;
            r.set(s)?;
        }
        "POST /api/capture/pause" => {
            let b = body(req)?;
            let minutes = match b.get("minutes") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_f64()
                        .filter(|m| m.is_finite() && *m > 0.0)
                        .ok_or_else(|| {
                            value_error(
                                "minutes: how long to pause (or leave it out: until resumed)",
                            )
                        })?,
                ),
            };
            r.pause(minutes);
        }
        "POST /api/capture/resume" => r.resume(),
        _ => return Err(PyError::new("LookupError", format!("no route {route}"))),
    }
    Ok(reply(r))
}

#[cfg(test)]
mod tests;
