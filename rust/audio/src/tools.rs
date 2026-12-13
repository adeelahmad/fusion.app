//! audio.py's tools: where ffmpeg, ffprobe and untrunc are, and running a program as `run` does. Finding a
//! program is fusion-reads' `tools` (tools.py); the ffmpeg_path setting is passed in, as the reads crate
//! takes it (the original keeps it in `tools.configure`).

use std::path::Path;
use std::time::{Duration, Instant};

use fusion_config::path::PurePath;
use fusion_config::{PyError, Result};
use fusion_reads::py::{dict, s};
use pycompat::{Dict, Py};

pub use fusion_reads::tools::FFMPEG_MISSING;

/// `ffmpeg_exe()`: where the ffmpeg_path setting says, else on PATH, in the usual install folders
/// (Homebrew, MacPorts, ~/.local/bin), on the login shell's PATH, or the one Fusion downloaded. The
/// original's last resort, the static ffmpeg inside the imageio-ffmpeg wheel, is Fusion's pinned download
/// (fusion-reads `fetch_ffmpeg`, ADR-032), which `need_ffmpeg` fetches the first time it's needed.
pub fn ffmpeg_exe(setting: &str) -> Option<String> {
    fusion_reads::tools::find("ffmpeg", setting)
}

/// `need_ffmpeg()`: ffmpeg, or ToolMissing with what to do about it.
pub fn need_ffmpeg(setting: &str) -> Result<String> {
    fusion_reads::tools::need_ffmpeg(setting)
}

/// `Path(exe).with_name("ffprobe" + Path(exe).suffix)` when that's a file.
fn ffprobe_beside(exe: &str) -> Option<String> {
    let p = PurePath::new(exe);
    let sibling = p
        .with_name(&format!("ffprobe{}", p.suffix()))
        .ok()?
        .to_string();
    fusion_config::path::is_file(&sibling).then_some(sibling)
}

/// `ffprobe_exe()`: the ffprobe next to a set ffmpeg, else one found like ffmpeg, else the one next to
/// the ffmpeg in use.
pub fn ffprobe_exe(setting: &str) -> Option<String> {
    let (set_to, _) = fusion_reads::tools::from_setting("ffmpeg", setting);
    if let Some(found) = set_to.as_deref().and_then(ffprobe_beside) {
        return Some(found);
    }
    if let Some(found) = fusion_reads::tools::find("ffprobe", "") {
        return Some(found);
    }
    ffmpeg_exe(setting).as_deref().and_then(ffprobe_beside)
}

/// `tool_report()`: ffmpeg and ffprobe, where they are and how they were found (for System and
/// `pytts doctor`).
pub fn tool_report(setting: &str) -> Dict {
    let (path, how) = fusion_reads::tools::locate("ffmpeg", setting);
    let (_, bad) = fusion_reads::tools::from_setting("ffmpeg", setting);
    let found = path.is_some();
    let ffmpeg = dict([
        ("path", path.map_or(Py::None, s)),
        ("how", s(if found { how } else { String::new() })),
        (
            "missing",
            if found {
                Py::None
            } else {
                s(fusion_reads::tools::ffmpeg_missing())
            },
        ),
        ("setting", if bad.is_empty() { Py::None } else { s(bad) }),
    ]);
    let probe = ffprobe_exe(setting);
    let missing = if probe.is_some() {
        Py::None
    } else {
        s(
            "ffprobe wasn't found (Fusion reads what ffmpeg -i prints instead, which knows less about a file)",
        )
    };
    let ffprobe = dict([("path", probe.map_or(Py::None, s)), ("missing", missing)]);
    crate::media::dict_of([("ffmpeg", ffmpeg), ("ffprobe", ffprobe)])
}

/// `untrunc_exe()`: PYTTS_UNTRUNC (or FUSION_UNTRUNC), else untrunc wherever programs are found.
pub fn untrunc_exe() -> Option<String> {
    fusion_config::brand::var("UNTRUNC")
        .filter(|v| !v.is_empty())
        .or_else(|| fusion_reads::tools::find("untrunc", ""))
}

/// What a program said, as `subprocess.run(..., capture_output=True, text=True)` gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completed {
    /// Python's returncode: the exit status, or minus the signal that ended it.
    pub returncode: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Text mode's decoding: UTF-8 with bad bytes replaced, `\r\n` and `\r` read as `\n`.
pub(crate) fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn returncode(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -sig;
        }
    }
    status.code().unwrap_or(-1)
}

fn program_name(cmd: &[String]) -> String {
    cmd.first()
        .map(|c| PurePath::new(c).name().to_string())
        .unwrap_or_default()
}

fn command(cmd: &[String]) -> Result<std::process::Command> {
    let Some(program) = cmd.first() else {
        return Err(PyError::new("IndexError", "list index out of range"));
    };
    let mut c = std::process::Command::new(program);
    c.args(&cmd[1..])
        .env("PATH", fusion_reads::tools::path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    Ok(c)
}

/// `run(cmd, check)`: the program run to its end, its output kept; logged (logs.ran); with `check`,
/// RuntimeError("<program> exit <n>: <its last two lines>") when it failed.
pub fn run(cmd: &[String], check: bool) -> Result<Completed> {
    let t = Instant::now();
    let out = command(cmd)?
        .output()
        .map_err(|e| fusion_config::path::os_error(&e, cmd.first().map_or("", String::as_str)))?;
    let p = Completed {
        returncode: returncode(out.status),
        stdout: text_of(&out.stdout),
        stderr: text_of(&out.stderr),
    };
    fusion_reads::logs::ran(
        cmd,
        t.elapsed().as_secs_f64(),
        Some(p.returncode),
        &p.stderr,
    );
    if check && p.returncode != 0 {
        let lines: Vec<&str> = pycompat::splitlines(&p.stderr)
            .into_iter()
            .filter(|l| !pycompat::strip(l).is_empty())
            .collect();
        let tail = lines[lines.len().saturating_sub(2)..].join(" | ");
        return Err(PyError::new(
            "RuntimeError",
            format!("{} exit {}: {tail}", program_name(cmd), p.returncode),
        ));
    }
    Ok(p)
}

/// `subprocess.run(cmd, capture_output=True, text=True, timeout=..., cwd=...)`: Err(what Python's
/// OSError or TimeoutExpired says) when it couldn't start or ran past the limit (then it's killed).
pub(crate) fn run_limited(
    cmd: &[String],
    cwd: Option<&Path>,
    limit: Duration,
) -> std::result::Result<Completed, String> {
    use process_control::{ChildExt as _, Control as _};
    let mut c = command(cmd).map_err(|e| e.message)?;
    if let Some(dir) = cwd {
        c.current_dir(dir);
    }
    let child = c.spawn().map_err(|e| {
        let program = cmd.first().map_or("", String::as_str);
        fusion_config::path::os_error(&e, program).message
    })?;
    match child
        .controlled_with_output()
        .time_limit(limit)
        .terminate_for_timeout()
        .wait()
    {
        Ok(Some(out)) => Ok(Completed {
            returncode: returncode(out.status.into_std_lossy()),
            stdout: text_of(&out.stdout),
            stderr: text_of(&out.stderr),
        }),
        Ok(None) => {
            let shown: Vec<String> = cmd.iter().map(|a| pycompat::str_repr(a)).collect();
            Err(format!(
                "Command '[{}]' timed out after {} seconds",
                shown.join(", "),
                limit.as_secs()
            ))
        }
        Err(e) => Err(e.to_string()),
    }
}
