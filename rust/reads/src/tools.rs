//! Finding the programs pytts runs (ffmpeg, ffprobe and the like), however pytts was started
//! (tools.py). A Mac app opened from the Finder, a launchd or systemd service and cron all start
//! with a short PATH, so the usual install folders (Homebrew's and the like) and the login shell's
//! PATH are tried too. Python adds what it finds to its own PATH; the port keeps those folders here
//! and gives them to the programs it starts (`path()`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use fusion_config::env::Env;
use fusion_config::path::{PurePath, which};

const MARK: &str = "__PYTTS_PATH__";

/// Folders found to hold programs, added after PATH (`os.environ["PATH"]` as Python left it).
static ADDED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// PATH as this program was given it (the front door's own, or the one the units run with).
static BASE: Mutex<Option<String>> = Mutex::new(None);

/// The PATH the programs pytts starts begin with (instead of the process's own).
pub fn set_base_path(path: &str) {
    if let Ok(mut b) = BASE.lock() {
        *b = Some(path.to_string());
    }
}
/// The login shell's PATH, once asked (empty when it couldn't say).
static SHELL: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// `os.pathsep`: what PATH's folders are split on (`;` on Windows, whose folders have `:` in them).
const PATHSEP: &str = if cfg!(windows) { ";" } else { ":" };

#[cfg(unix)]
fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Where package managers and installers put programs, in the order to try them.
#[cfg(unix)]
pub fn usual_dirs() -> Vec<String> {
    let h = home();
    [
        "/opt/homebrew/bin".to_string(),
        "/opt/homebrew/sbin".into(),
        "/usr/local/bin".into(),
        "/usr/local/sbin".into(),
        "/opt/local/bin".into(),
        "/home/linuxbrew/.linuxbrew/bin".into(),
        format!("{h}/.linuxbrew/bin"),
        format!("{h}/.local/bin"),
        format!("{h}/bin"),
        "/snap/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
        "/usr/sbin".into(),
        "/sbin".into(),
    ]
    .into_iter()
    .filter(|d| !d.is_empty())
    .collect()
}

/// Windows (tools.py there): winget's links, scoop's shims, Chocolatey's and a hand-made C:\ffmpeg.
#[cfg(not(unix))]
pub fn usual_dirs() -> Vec<String> {
    // (Path.home() there: USERPROFILE, else HOMEDRIVE and HOMEPATH)
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let home = match std::env::var("USERPROFILE") {
        Ok(h) => h,
        Err(_) => format!("{}{}", var("HOMEDRIVE"), var("HOMEPATH")),
    };
    let local = var("LOCALAPPDATA");
    [
        if local.is_empty() {
            String::new()
        } else {
            format!(r"{local}\Microsoft\WinGet\Links")
        },
        format!(r"{home}\scoop\shims"),
        r"C:\ProgramData\chocolatey\bin".into(),
        r"C:\ffmpeg\bin".into(),
    ]
    .into_iter()
    .filter(|d| !d.is_empty())
    .collect()
}

/// PATH as the programs pytts starts get it: the process's, then the folders added since.
pub fn path() -> String {
    let mut dirs = on_path();
    if let Ok(added) = ADDED.lock() {
        dirs.extend(added.iter().cloned());
    }
    dirs.join(PATHSEP)
}

fn on_path() -> Vec<String> {
    let base = BASE
        .lock()
        .ok()
        .and_then(|b| b.clone())
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    base.split(PATHSEP)
        .filter(|d| !d.is_empty())
        .map(String::from)
        .collect()
}

/// The folders that exist and aren't on PATH yet go at its end. Returns those added.
pub fn add_to_path(dirs: &[String]) -> Vec<String> {
    let have: Vec<String> = path().split(PATHSEP).map(String::from).collect();
    let mut added = Vec::new();
    for d in dirs {
        if !d.is_empty()
            && !have.contains(d)
            && !added.contains(d)
            && fusion_config::path::is_dir(d)
        {
            added.push(d.clone());
        }
    }
    if let Ok(mut a) = ADDED.lock() {
        a.extend(added.iter().cloned());
    }
    added
}

/// The login shell's PATH, its profile and rc files read (as a Terminal window has it): asked once.
pub fn shell_path() -> Vec<String> {
    if cfg!(windows) {
        return Vec::new(); // (tools.py: no login shell to ask there)
    }
    let Ok(mut shell) = SHELL.lock() else {
        return Vec::new();
    };
    shell
        .get_or_insert_with(|| ask_shell(Duration::from_secs(4)))
        .clone()
}

/// Ask the login shell again next time (after installing something).
pub fn forget() {
    if let Ok(mut shell) = SHELL.lock() {
        *shell = None;
    }
}

fn ask_shell(timeout: Duration) -> Vec<String> {
    let mut shell = std::env::var("SHELL").unwrap_or_default();
    if !shell.starts_with('/') || !fusion_config::path::executable(&shell) {
        shell = if cfg!(target_os = "macos") && std::path::Path::new("/bin/zsh").exists() {
            "/bin/zsh".into()
        } else {
            "/bin/sh".into()
        };
    }
    let script = format!("printf \"{MARK}%s{MARK}\" \"$PATH\"");
    for flags in [&["-i", "-l", "-c"][..], &["-l", "-c"][..]] {
        let Some(out) = run_for(&shell, flags, &script, timeout) else {
            continue;
        };
        let parts: Vec<&str> = out.split(MARK).collect();
        if parts.len() >= 3 && !pycompat::strip(parts[1]).is_empty() {
            return pycompat::strip(parts[1])
                .split(':')
                .filter(|d| !d.is_empty())
                .map(String::from)
                .collect();
        }
    }
    Vec::new()
}

/// A program's output, or None when it couldn't start or took longer than `timeout`.
fn run_for(program: &str, flags: &[&str], script: &str, timeout: Duration) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(flags)
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn runnable(p: &str) -> bool {
    fusion_config::path::is_file(p) && fusion_config::path::executable(p)
}

/// `shutil.which(name, path=...)`.
fn which_on(name: &str, path: &str) -> Option<String> {
    let mut env = Env::default();
    env.set("PATH", path);
    which(name, &env)
}

/// `_exe(name)`: a program's file name (`ffmpeg.exe` on Windows).
fn exe(name: &str) -> String {
    if cfg!(windows) && !name.to_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// (the program the setting names, "") or (None, why the setting is no good); (None, "") unset.
pub fn from_setting(name: &str, setting: &str) -> (Option<String>, String) {
    let value = pycompat::strip(setting);
    if value.is_empty() {
        return (None, String::new());
    }
    let mut p = PurePath::new(&fusion_config::path::expanduser(value, &Env::process()));
    if fusion_config::path::is_dir(&p.to_string()) {
        p = p.join(&exe(name));
    }
    let p = p.to_string();
    if runnable(&p) {
        return (Some(p), String::new());
    }
    if !value.contains('/')
        && !value.contains(std::path::MAIN_SEPARATOR)
        && let Some(found) = which_on(value, &path())
    {
        return (Some(found), String::new());
    }
    (
        None,
        format!("the setting says {value}, and that isn't a program Fusion can run"),
    )
}

/// (path, how it was found: setting, PATH, usual folder, login shell) or (None, why not).
pub fn locate(name: &str, setting: &str) -> (Option<String>, String) {
    let (found, bad) = from_setting(name, setting);
    if let Some(f) = found {
        return (Some(f), "setting".into());
    }
    if let Some(f) = which_on(name, &path()) {
        return (Some(f), "PATH".into());
    }
    if !add_to_path(&usual_dirs()).is_empty()
        && let Some(f) = which_on(name, &path())
    {
        return (Some(f), "usual folder".into());
    }
    let dirs = shell_path();
    if !dirs.is_empty()
        && let Some(f) = which_on(name, &dirs.join(PATHSEP))
    {
        add_to_path(&dirs);
        return (Some(f), "login shell".into());
    }
    if name == "ffmpeg"
        && let Some(f) = crate::fetch_ffmpeg::fetched()
    {
        return (Some(f), "downloaded".into());
    }
    if bad.is_empty() {
        (
            None,
            "not on PATH, in the usual folders or on the login shell's PATH".into(),
        )
    } else {
        (None, bad)
    }
}

/// The program: where a setting says, else on PATH, in the usual folders or the login shell's.
pub fn find(name: &str, setting: &str) -> Option<String> {
    locate(name, setting).0
}

pub const FFMPEG_MISSING: &str = "Fusion can't find ffmpeg, which it uses to read and convert audio. Install it (macOS: brew install ffmpeg; Debian or Ubuntu: sudo apt install ffmpeg; Windows: winget install ffmpeg), or set where it is in Settings > Audio > ffmpeg. Then try again.";

/// What to say when there's no ffmpeg on the computer: that Fusion downloads one the first time it's needed
/// (when it may and there's a download for this computer), else FFMPEG_MISSING.
pub fn ffmpeg_missing() -> String {
    match crate::fetch_ffmpeg::download_mb() {
        Some(mb) if crate::fetch_ffmpeg::allowed(&Env::process()) => format!(
            "ffmpeg isn't on this computer yet: Fusion downloads it (about {mb} MB) the first time it's needed. To use your own instead, install it or set where it is in Settings > Audio > ffmpeg."
        ),
        _ => FFMPEG_MISSING.to_string(),
    }
}

/// `audio.need_ffmpeg()`: ffmpeg, or ToolMissing with what to do about it.
/// With no ffmpeg on the computer, Fusion downloads its pinned one now (once; `fetch_ffmpeg`), unless
/// downloading is turned off.
pub fn need_ffmpeg(setting: &str) -> fusion_config::Result<String> {
    if let Some(found) = find("ffmpeg", setting) {
        return Ok(found);
    }
    if !crate::fetch_ffmpeg::allowed(&Env::process()) {
        return Err(fusion_config::PyError::new("ToolMissing", FFMPEG_MISSING));
    }
    crate::fetch_ffmpeg::fetch().map_err(|why| {
        fusion_config::PyError::new(
            "ToolMissing",
            format!("Fusion couldn't download ffmpeg: {why}. {FFMPEG_MISSING}"),
        )
    })
}
