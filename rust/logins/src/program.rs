//! A password manager's own program (`bw`, `op`), run by its full path. What goes in is written to its input, never an
//! argument, which other programs can list. What comes out is wiped once read. What it says when it fails stays here.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fusion_secret::{Zeroize, Zeroizing};

/// The most a program may say.
const MOST: usize = 128 << 20;

/// How a program ended.
pub struct Said {
    pub ok: bool,
    pub out: Zeroizing<Vec<u8>>,
    /// Only to look for known words in; never shown or logged.
    err: Zeroizing<Vec<u8>>,
}

impl Said {
    /// Whether its complaint has these words (lower case).
    pub fn complains(&self, words: &str) -> bool {
        let text = Zeroizing::new(String::from_utf8_lossy(&self.err).to_ascii_lowercase());
        text.contains(words)
    }

    /// What it said, as text without the line's end.
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.out)
            .ok()
            .map(|t| t.trim_end_matches(['\r', '\n']))
    }
}

/// Where people's programs are, besides PATH: an app opened from the Dock has a short one.
fn folders() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    all.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/snap/bin",
            "/home/linuxbrew/.linuxbrew/bin",
        ]
        .map(PathBuf::from),
    );
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(h) = home.map(PathBuf::from) {
        all.extend([
            h.join(".local/bin"),
            h.join(".npm-global/bin"),
            h.join("bin"),
        ]);
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        all.push(l.join("Microsoft").join("WinGet").join("Links"));
    }
    all.retain(|d| d.is_absolute());
    let mut seen = std::collections::HashSet::new();
    all.retain(|d| seen.insert(d.clone()));
    all
}

/// Where a program called `name` is on this computer, each place once.
pub fn found(name: &str) -> Vec<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    folders()
        .into_iter()
        .map(|d| d.join(&file))
        .filter(|p| p.is_file() && safe(p).is_ok())
        .collect()
}

/// Whether it's a program nobody else on this computer could have put there or changed.
pub fn safe(program: &Path) -> Result<(), String> {
    if !program.is_absolute() {
        return Err("Give the program's full path.".into());
    }
    let real = program
        .canonicalize()
        .map_err(|_| format!("There's no program at {}.", program.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for p in [Some(real.as_path()), real.parent(), program.parent()]
            .into_iter()
            .flatten()
        {
            let m =
                std::fs::metadata(p).map_err(|_| format!("{} can't be looked at.", p.display()))?;
            // (the sticky bit keeps a shared folder's files their owners')
            if m.mode() & 0o002 != 0 && m.mode() & 0o1000 == 0 {
                return Err(format!(
                    "Anybody on this computer can change {}, so Fusion won't give it a password.",
                    p.display()
                ));
            }
        }
    }
    if real.is_file() {
        Ok(())
    } else {
        Err(format!("{} isn't a program.", program.display()))
    }
}

/// What a manager's program needs of the surroundings, and nothing more: not Fusion's own variables.
const KEPT: [&str; 25] = [
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "SHELL",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "NODE_EXTRA_CA_CERTS",
    "BITWARDENCLI_APPDATA_DIR",
    "SYSTEMROOT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
];

/// Runs it to its end, or stops it after `wait`. `env`: for this one run only.
pub fn run(
    program: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    input: Option<&str>,
    wait: Duration,
) -> Result<Said, String> {
    safe(program)?;
    let mut c = Command::new(program);
    c.args(args).env_clear();
    for k in KEPT {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    // (bw from npm is a script, and needs node beside it)
    let mut path = vec![program.parent().unwrap_or(Path::new("/")).to_path_buf()];
    path.extend(folders());
    if let Ok(p) = std::env::join_paths(path) {
        c.env("PATH", p);
    }
    for (k, v) in env {
        c.env(k, v);
    }
    let named = program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut child = c
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{named} didn't start: {}", e.kind()))?;
    drop(c);
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let out = std::thread::spawn(move || out.map(all_of).unwrap_or_default());
    let err = std::thread::spawn(move || err.map(all_of).unwrap_or_default());
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        // (one that ended without reading it says so by how it ended)
        let _ = pipe
            .write_all(text.as_bytes())
            .and_then(|()| pipe.write_all(b"\n"));
    }
    let ok = ended(&mut child, wait).ok_or_else(|| {
        format!(
            "{named} took longer than {} seconds, so Fusion stopped it.",
            wait.as_secs()
        )
    })?;
    let gone = |_| format!("{named} ended without an answer.");
    Ok(Said {
        ok,
        out: out.join().map_err(gone)?,
        err: err.join().map_err(gone)?,
    })
}

/// Whether it ended well; None when it had to be stopped.
fn ended(child: &mut Child, wait: Duration) -> Option<bool> {
    let end = Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Some(s.success()),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Everything a pipe gives. When the room runs out it moves to a larger one and wipes the first.
fn all_of(mut pipe: impl Read) -> Zeroizing<Vec<u8>> {
    let mut all = Zeroizing::new(Vec::with_capacity(1 << 16));
    let mut part = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut part) {
        if n == 0 || all.len() + n > MOST {
            break;
        }
        if all.len() + n > all.capacity() {
            let mut larger = Zeroizing::new(Vec::with_capacity(all.capacity() * 2));
            larger.extend_from_slice(&all);
            all = larger;
        }
        all.extend_from_slice(&part[..n]);
    }
    part.zeroize();
    all
}
