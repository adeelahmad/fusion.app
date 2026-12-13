//! pytts/service.py: looking after pytts itself. Run the web UI and folder watching as a login service
//! (launchd on macOS, systemd --user on Linux), and update the installed copy in place from a zip, a
//! folder, a URL or git (the old copy kept as a zip under ~/.config/pytts/backups).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use fusion_config::{Env, PyError, Result};
use pycompat::Py;

pub const LABEL: &str = "com.pytts.serve";
/// What an update replaces.
pub const UPDATED: [&str; 8] = [
    "pytts",
    "bin",
    "tests",
    "web",
    "pyproject.toml",
    "README.md",
    "CHANGES.md",
    "transcribe_batch.py",
];

fn runtime(m: impl Into<String>) -> PyError {
    PyError::new("RuntimeError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    fusion_config::path::os_error(e, &p.to_string_lossy())
}

/// Where pytts is (ROOT: the checkout with bin/, pytts/, pyproject.toml) and keeps its things.
pub struct Place {
    pub root: PathBuf,
    pub home: PathBuf,
    pub env: Env,
}

impl Place {
    pub fn logs(&self) -> PathBuf {
        self.home.join("logs")
    }

    fn user_home(&self) -> PathBuf {
        PathBuf::from(fusion_config::path::expanduser("~", &self.env))
    }

    /// How a service should start pytts: the launcher when this is a checkout, else this program.
    pub fn launcher(&self) -> Vec<String> {
        let sh = self.root.join("bin").join("pytts");
        if sh.is_file() && cfg!(unix) {
            return vec![sh.to_string_lossy().to_string()];
        }
        let me = std::env::current_exe().map(|p| p.to_string_lossy().to_string());
        vec![me.unwrap_or_else(|_| "pytts".into())]
    }

    fn path_env(&self) -> String {
        let home_bin = self
            .user_home()
            .join(".local")
            .join("bin")
            .to_string_lossy()
            .to_string();
        let mut seen: Vec<String> = Vec::new();
        let given = self.env.get("PATH").unwrap_or_default().to_string();
        for d in given
            .split(':')
            .map(str::to_string)
            .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(String::from))
            .chain([home_bin])
        {
            if !d.is_empty() && !seen.contains(&d) {
                seen.push(d);
            }
        }
        seen.join(":")
    }

    pub fn plist_path(&self) -> PathBuf {
        self.user_home()
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LABEL}.plist"))
    }

    pub fn unit_path(&self) -> PathBuf {
        self.user_home()
            .join(".config")
            .join("systemd")
            .join("user")
            .join("pytts.service")
    }

    /// This node's environment overrides (node.env), for launchd (systemd reads the file itself).
    fn node_env(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        if let Ok(text) = std::fs::read_to_string(self.home.join("node.env")) {
            for line in pycompat::splitlines(&text) {
                if line.contains('=') && !line.trim_start().starts_with('#') {
                    let (k, v) = line.split_once('=').unwrap_or((line, ""));
                    let (k, v) = (
                        pycompat::strip(k).to_string(),
                        pycompat::strip(v).to_string(),
                    );
                    match out.iter_mut().find(|(x, _)| *x == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
            }
        }
        out
    }

    /// The launchd job, as plistlib writes it (keys sorted, tabs).
    pub fn plist(&self, args: &[String]) -> String {
        let mut env = vec![
            ("PATH".to_string(), self.path_env()),
            (
                "PYTTS_HOME".to_string(),
                self.home.to_string_lossy().to_string(),
            ),
        ];
        for (k, v) in self.node_env() {
            match env.iter_mut().find(|(x, _)| *x == k) {
                Some(slot) => slot.1 = v,
                None => env.push((k, v)),
            }
        }
        env.sort();
        let log = self.logs().join("serve.log").to_string_lossy().to_string();
        let esc = |t: &str| {
            t.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let mut x = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
        );
        x += "\t<key>EnvironmentVariables</key>\n\t<dict>\n";
        for (k, v) in &env {
            x += &format!(
                "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
                esc(k),
                esc(v)
            );
        }
        x += "\t</dict>\n\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n";
        x += &format!(
            "\t<key>Label</key>\n\t<string>{LABEL}</string>\n\t<key>ProcessType</key>\n\t<string>Background</string>\n"
        );
        x += "\t<key>ProgramArguments</key>\n\t<array>\n";
        for a in args {
            x += &format!("\t\t<string>{}</string>\n", esc(a));
        }
        x += "\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n";
        x += &format!(
            "\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n",
            esc(&log)
        );
        x += &format!(
            "\t<key>StandardOutPath</key>\n\t<string>{}</string>\n",
            esc(&log)
        );
        x += &format!(
            "\t<key>WorkingDirectory</key>\n\t<string>{}</string>\n</dict>\n</plist>\n",
            esc(&self.home.to_string_lossy())
        );
        x
    }

    /// The systemd --user unit.
    pub fn unit(&self, args: &[String]) -> String {
        let exec_line = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
        let home = self.home.to_string_lossy();
        format!(
            "[Unit]\nDescription=Fusion web UI and folder watching\nAfter=network-online.target\n\n\
             [Service]\nExecStart={exec_line}\nRestart=on-failure\nRestartSec=10\n\
             Environment=PYTTS_HOME={home}\nEnvironment=PATH={}\nWorkingDirectory={home}\n\
             EnvironmentFile=-{}\n\
             KillSignal=SIGINT\nTimeoutStopSec=120\n\n[Install]\nWantedBy=default.target\n",
            self.path_env(),
            self.home.join("node.env").to_string_lossy()
        )
    }

    pub fn install_service(&self, watch: bool, extra: &[String]) -> Result<String> {
        let mut args = self.launcher();
        args.push("serve".into());
        if watch {
            args.push("--watch".into());
        }
        args.extend(extra.iter().cloned());
        let logs = self.logs();
        std::fs::create_dir_all(&logs).map_err(|e| os(&e, &logs))?;
        if cfg!(target_os = "macos") {
            let p = self.plist_path();
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
            }
            let uid = uid();
            let _ = Command::new("launchctl")
                .args(["bootout", &format!("gui/{uid}/{LABEL}")])
                .output();
            std::fs::write(&p, self.plist(&args)).map_err(|e| os(&e, &p))?;
            let shown = p.to_string_lossy().to_string();
            let mut r = run(&["launchctl", "bootstrap", &format!("gui/{uid}"), &shown]);
            if !r.0 {
                r = run(&["launchctl", "load", "-w", &shown]);
            }
            if !r.0 {
                return Err(runtime(format!("launchctl: {}", r.1)));
            }
            return Ok(format!(
                "installed {shown}: `{}` starts at login and restarts if it stops. Logs: {}. Folders under \
                 Desktop/Documents/Downloads or on removable volumes may need Full Disk Access for the \
                 Python it runs (System Settings > Privacy & Security).",
                args.join(" "),
                logs.join("serve.log").to_string_lossy()
            ));
        }
        if cfg!(target_os = "linux") {
            let p = self.unit_path();
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
            }
            std::fs::write(&p, self.unit(&args)).map_err(|e| os(&e, &p))?;
            for cmd in [
                &["systemctl", "--user", "daemon-reload"][..],
                &["systemctl", "--user", "enable", "--now", "pytts.service"][..],
            ] {
                let (ok, said) = run(cmd);
                if !ok {
                    return Err(runtime(format!("{}: {said}", cmd.join(" "))));
                }
            }
            let user = self.env.get("USER").unwrap_or("$USER").to_string();
            return Ok(format!(
                "installed {} (systemctl --user status pytts). To keep it running when you're logged out: \
                 loginctl enable-linger {user}",
                p.to_string_lossy()
            ));
        }
        Err(runtime(
            "no service manager support here: run `fusion serve --watch` from Task Scheduler (Windows) \
             or your own supervisor",
        ))
    }

    pub fn uninstall_service(&self) -> Result<String> {
        if cfg!(target_os = "macos") {
            let p = self.plist_path();
            let uid = uid();
            let _ = Command::new("launchctl")
                .args(["bootout", &format!("gui/{uid}/{LABEL}")])
                .output();
            if p.exists() {
                std::fs::remove_file(&p).map_err(|e| os(&e, &p))?;
                return Ok(format!("removed {}", p.to_string_lossy()));
            }
            return Ok("no fusion service installed".into());
        }
        if cfg!(target_os = "linux") {
            let p = self.unit_path();
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "--now", "pytts.service"])
                .output();
            if p.exists() {
                std::fs::remove_file(&p).map_err(|e| os(&e, &p))?;
                let _ = Command::new("systemctl")
                    .args(["--user", "daemon-reload"])
                    .output();
                return Ok(format!("removed {}", p.to_string_lossy()));
            }
            return Ok("no fusion service installed".into());
        }
        Ok("no service manager support here".into())
    }

    pub fn service_status(&self) -> String {
        if cfg!(target_os = "macos") {
            if !self.plist_path().exists() {
                return "not installed (fusion service install)".into();
            }
            let uid = uid();
            let out = Command::new("launchctl")
                .args(["print", &format!("gui/{uid}/{LABEL}")])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let state = pycompat::splitlines(&out)
                .into_iter()
                .map(pycompat::strip)
                .find(|l| l.starts_with("state ="))
                .unwrap_or("not loaded")
                .to_string();
            return format!(
                "installed ({}); {state}; logs {}",
                self.plist_path().to_string_lossy(),
                self.logs().join("serve.log").to_string_lossy()
            );
        }
        if cfg!(target_os = "linux") {
            if !self.unit_path().exists() {
                return "not installed (fusion service install)".into();
            }
            let (out, err) = Command::new("systemctl")
                .args(["--user", "is-active", "pytts.service"])
                .output()
                .map(|o| {
                    (
                        String::from_utf8_lossy(&o.stdout).to_string(),
                        String::from_utf8_lossy(&o.stderr).to_string(),
                    )
                })
                .unwrap_or_default();
            let said = if pycompat::strip(&out).is_empty() {
                pycompat::strip(&err)
            } else {
                pycompat::strip(&out)
            };
            return format!("installed ({}); {said}", self.unit_path().to_string_lossy());
        }
        "no service manager support here".into()
    }

    // ----------------------------------------------------------------------------- update

    /// A source copy (the zip or a git checkout, with bin/pytts), not a pip-installed package.
    pub fn checkout(&self) -> bool {
        self.root.join("pyproject.toml").is_file()
            && self.root.join("pytts").join("__init__.py").is_file()
    }

    /// The files an update replaces, as a zip that `pytts update --from` takes back.
    pub fn backup(&self) -> Result<PathBuf> {
        let stamp = fusion_catalogue::clock::strftime("%Y%m%d-%H%M%S");
        let dest = self
            .home
            .join("backups")
            .join(format!("pytts-{}-{stamp}.zip", fusion_config::VERSION));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
        }
        let f = std::fs::File::create(&dest).map_err(|e| os(&e, &dest))?;
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let fail = |e: zip::result::ZipError| runtime(e.to_string());
        for name in UPDATED {
            let src = self.root.join(name);
            let files: Vec<PathBuf> = if src.is_file() {
                vec![src.clone()]
            } else if src.is_dir() {
                let mut all = Vec::new();
                walk(&src, &mut all);
                all.sort();
                all
            } else {
                Vec::new()
            };
            for file in files {
                let rel = file.strip_prefix(&self.root).unwrap_or(&file);
                if rel.components().any(|c| c.as_os_str() == "__pycache__")
                    || file.extension().is_some_and(|x| x == "pyc")
                {
                    continue;
                }
                let arc = Path::new("pytts").join(rel).to_string_lossy().to_string();
                z.start_file(arc, opts).map_err(fail)?;
                let mut data = Vec::new();
                std::fs::File::open(&file)
                    .and_then(|mut f| f.read_to_end(&mut data))
                    .map_err(|e| os(&e, &file))?;
                z.write_all(&data).map_err(|e| os(&e, &dest))?;
            }
        }
        z.finish().map_err(fail)?;
        Ok(dest)
    }

    /// The new copy put in place: staged next to the old files (same disk), swapped in by renames,
    /// and put back as it was if anything fails part-way.
    pub fn swap(&self, project: &Path) -> Result<()> {
        let mut n = [0u8; 4];
        getrandom::fill(&mut n).map_err(|e| PyError::new("OSError", e.to_string()))?;
        let stage = self
            .root
            .join(format!(".pytts-update-{}", crate::peer::hex(&n)));
        let (new, old) = (stage.join("new"), stage.join("old"));
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut placed: Vec<PathBuf> = Vec::new();
        let go = |moved: &mut Vec<(PathBuf, PathBuf)>, placed: &mut Vec<PathBuf>| -> Result<()> {
            std::fs::create_dir_all(&new).map_err(|e| os(&e, &new))?;
            std::fs::create_dir_all(&old).map_err(|e| os(&e, &old))?;
            for name in UPDATED {
                let from = project.join(name);
                if from.is_dir() {
                    copy_tree(&from, &new.join(name))?;
                } else if from.is_file() {
                    std::fs::copy(&from, new.join(name)).map_err(|e| os(&e, &from))?;
                }
            }
            for name in UPDATED {
                let (staged, live) = (new.join(name), self.root.join(name));
                if !staged.exists() {
                    continue;
                }
                if live.exists() || live.is_symlink() {
                    std::fs::rename(&live, old.join(name)).map_err(|e| os(&e, &live))?;
                    moved.push((live.clone(), old.join(name)));
                }
                std::fs::rename(&staged, &live).map_err(|e| os(&e, &live))?;
                placed.push(live);
            }
            Ok(())
        };
        let went = go(&mut moved, &mut placed);
        if went.is_err() {
            for live in &placed {
                if live.is_dir() && !live.is_symlink() {
                    let _ = std::fs::remove_dir_all(live);
                } else {
                    let _ = std::fs::remove_file(live);
                }
            }
            for (live, was) in &moved {
                let _ = std::fs::rename(was, live);
            }
        }
        let _ = std::fs::remove_dir_all(&stage);
        went?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sh = self.root.join("bin").join("pytts");
            if sh.exists() {
                std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| os(&e, &sh))?;
            }
        }
        Ok(())
    }

    /// Replace this copy of pytts with a newer one: from a zip / folder / URL, or `git pull` in a
    /// checkout.
    pub fn update(&self, source: &str, log: &dyn Fn(&str)) -> Result<String> {
        if !self.checkout() {
            return Err(runtime(
                "Fusion is installed as a package here: fusion update --from <pytts.zip | folder | https://...zip> \
                 (or upgrade it the way you installed it, e.g. pipx upgrade)",
            ));
        }
        if source.is_empty() {
            if self.root.join(".git").exists() {
                let root = self.root.to_string_lossy().to_string();
                let out = Command::new("git")
                    .args(["-C", &root, "pull", "--ff-only"])
                    .output()
                    .map_err(|e| PyError::new("OSError", e.to_string()))?;
                if !out.status.success() {
                    let err = String::from_utf8_lossy(&out.stderr).to_string();
                    let said = if pycompat::strip(&err).is_empty() {
                        String::from_utf8_lossy(&out.stdout).to_string()
                    } else {
                        err
                    };
                    return Err(runtime(format!("git pull: {}", pycompat::strip(&said))));
                }
                let said = String::from_utf8_lossy(&out.stdout).to_string();
                return Ok(format!(
                    "{}\nnow {}{}",
                    pycompat::strip(&said),
                    version_of(&self.root),
                    self.topup(log)
                ));
            }
            return Err(runtime(
                "this copy isn't a git checkout: fusion update --from <pytts.zip | folder | https://...zip>",
            ));
        }
        let mut n = [0u8; 4];
        getrandom::fill(&mut n).map_err(|e| PyError::new("OSError", e.to_string()))?;
        let tmp = std::env::temp_dir().join(format!("pytts_update_{}", crate::peer::hex(&n)));
        std::fs::create_dir_all(&tmp).map_err(|e| os(&e, &tmp))?;
        let out = self.update_from(source, &tmp, log);
        let _ = std::fs::remove_dir_all(&tmp);
        out
    }

    fn update_from(&self, source: &str, tmp: &Path, log: &dyn Fn(&str)) -> Result<String> {
        let mut src = PathBuf::from(fusion_config::path::expanduser(source, &self.env));
        if source.starts_with("http://") || source.starts_with("https://") {
            src = fetch(source, &tmp.join("download.zip"), log)?;
        }
        let project = if src.is_file() && is_zip(&src) {
            let f = std::fs::File::open(&src).map_err(|e| os(&e, &src))?;
            let mut z = zip::ZipArchive::new(f).map_err(|e| runtime(e.to_string()))?;
            for i in 0..z.len() {
                // refuse anything that would land outside the folder
                let entry = z.by_index_raw(i).map_err(|e| runtime(e.to_string()))?;
                let raw = entry.name().map(|n| n.to_string()).unwrap_or_default();
                let name = raw.replace('\\', "/");
                let nb = name.as_bytes();
                if name.starts_with('/')
                    || name.split('/').any(|p| p == "..")
                    || (nb.len() > 1 && nb[1] == b':')
                {
                    return Err(runtime(format!("unsafe path in the zip: {raw}")));
                }
                if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                    return Err(runtime(format!(
                        "the zip holds a symlink ({raw}); not taking it"
                    )));
                }
            }
            z.extract(tmp.join("new"))
                .map_err(|e| runtime(e.to_string()))?;
            find_project(&tmp.join("new"))
        } else if src.is_dir() {
            find_project(&src)
        } else {
            return Err(runtime(format!("{source}: not a zip or a folder")));
        };
        let Some(project) = project else {
            return Err(runtime(format!(
                "{source}: no Fusion project in it (pyproject.toml + pytts/)"
            )));
        };
        let same = |a: &Path| std::fs::canonicalize(a).ok();
        if same(&project) == same(&self.root) {
            return Ok("that is this copy already".into());
        }
        let new_version = version_of(&project);
        let saved = self.backup()?;
        log(&format!(
            "current copy ({}) saved to {} (fusion update --from that zip goes back)",
            fusion_config::VERSION,
            saved.to_string_lossy()
        ));
        self.swap(&project)?;
        Ok(format!(
            "updated {} -> {new_version} in {}{}",
            fusion_config::VERSION,
            self.root.to_string_lossy(),
            self.topup(log)
        ))
    }

    /// The new version built (`make app` in the checkout: this program is its Rust binary), when make
    /// and cargo are here; otherwise how to build it. (The original installed its Python packages here.)
    fn topup(&self, log: &dyn Fn(&str)) -> String {
        let root = self.root.to_string_lossy().to_string();
        let have = |cmd: &str| fusion_config::path::which(cmd, &self.env).is_some();
        if !self.root.join("Makefile").is_file() || !have("make") || !have("cargo") {
            return format!("\nnow build it: make (in {root}), then start Fusion again");
        }
        log("building the new version (make app)");
        let out = Command::new("make")
            .arg("app")
            .current_dir(&self.root)
            .output();
        match out {
            Ok(o) if o.status.success() => format!(
                "\nbuilt {}; start Fusion again to run it",
                self.root
                    .join("rust/app/target/release/pytts")
                    .to_string_lossy()
            ),
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).to_string();
                let said = if pycompat::strip(&err).is_empty() {
                    String::from_utf8_lossy(&o.stdout).to_string()
                } else {
                    err
                };
                let said = pycompat::strip(&said);
                let tail: String = said
                    .chars()
                    .skip(said.chars().count().saturating_sub(400))
                    .collect();
                format!("\nbuilding it: {tail} (run make in {root})")
            }
            Err(e) => format!("\nbuilding it: {e} (run make in {root})"),
        }
    }
}

/// The user's id, for launchctl's `gui/<uid>` domain (these are macOS's ways: nowhere else are they run).
#[cfg(unix)]
fn uid() -> u32 {
    nix::unistd::getuid().as_raw()
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

fn run(cmd: &[&str]) -> (bool, String) {
    match Command::new(cmd[0]).args(&cmd[1..]).output() {
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).to_string();
            let said = if err.is_empty() {
                String::from_utf8_lossy(&o.stdout).to_string()
            } else {
                err
            };
            (o.status.success(), pycompat::strip(&said).to_string())
        }
        Err(e) => (false, e.to_string()),
    }
}

/// A service argument, quoted when it has to be.
pub fn quote(a: &str) -> String {
    if a.contains([' ', '\t', '"']) {
        format!("\"{a}\"")
    } else {
        a.to_string()
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| os(&e, to))?;
    for e in std::fs::read_dir(from).map_err(|e| os(&e, from))?.flatten() {
        let (p, name) = (e.path(), e.file_name());
        if name == "__pycache__" || p.extension().is_some_and(|x| x == "pyc") {
            continue;
        }
        if p.is_dir() {
            copy_tree(&p, &to.join(&name))?;
        } else {
            std::fs::copy(&p, to.join(&name)).map_err(|e| os(&e, &p))?;
        }
    }
    Ok(())
}

fn is_zip(p: &Path) -> bool {
    std::fs::File::open(p)
        .ok()
        .is_some_and(|f| zip::ZipArchive::new(f).is_ok())
}

/// The version a copy of pytts says it is.
pub fn version_of(project: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(project.join("pytts").join("__init__.py")) else {
        return "?".into();
    };
    for line in pycompat::splitlines(&text) {
        if line.starts_with("__version__") {
            let v = line.split_once('=').map_or("", |(_, v)| v);
            return pycompat::strip(v)
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string();
        }
    }
    "?".into()
}

/// The pytts project in a folder (it, or the first under it with pyproject.toml and pytts/).
pub fn find_project(folder: &Path) -> Option<PathBuf> {
    let ok = |d: &Path| {
        d.join("pyproject.toml").is_file() && d.join("pytts").join("__init__.py").is_file()
    };
    if ok(folder) {
        return Some(folder.to_path_buf());
    }
    let mut all = Vec::new();
    walk(folder, &mut all);
    let mut tomls: Vec<PathBuf> = all
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "pyproject.toml"))
        .collect();
    tomls.sort();
    tomls
        .into_iter()
        .filter_map(|t| t.parent().map(Path::to_path_buf))
        .find(|d| ok(d))
}

/// `provision.fetch`: url downloaded to dest (atomically), progress for big files.
pub fn fetch(url: &str, dest: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| os(&e, parent))?;
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = dest.with_file_name(format!("{name}.partial"));
    let got = (|| -> std::result::Result<(), String> {
        let resp = ureq::get(url)
            .header("User-Agent", "pytts")
            .call()
            .map_err(|e| e.to_string())?;
        let total: u64 = resp
            .headers()
            .get("Content-Length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = resp.into_body();
        let mut reader = body.as_reader();
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let (mut done, mut last) = (0u64, 0.0f64);
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            let now = fusion_catalogue::clock::time();
            if total > 20 << 20 && now - last > 5.0 {
                last = now;
                log(&format!("  {name}: {} / {} MB", done >> 20, total >> 20));
            }
        }
        Ok(())
    })();
    if let Err(e) = got {
        let _ = std::fs::remove_file(&tmp);
        return Err(PyError::new(
            "SetupError",
            format!("download failed: {url}: {e}"),
        ));
    }
    std::fs::rename(&tmp, dest).map_err(|e| os(&e, dest))?;
    Ok(dest.to_path_buf())
}

/// The service text a Python `pytts service install` writes, for the tests.
pub fn describe(p: &Place, watch: bool) -> Py {
    let mut args = p.launcher();
    args.push("serve".into());
    if watch {
        args.push("--watch".into());
    }
    Py::List(vec![Py::Str(p.unit(&args)), Py::Str(p.plist(&args))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_files() {
        let mut env = Env::default();
        env.set("HOME", "/home/u");
        env.set("PATH", "/usr/bin:/x y");
        let p = Place {
            root: "/opt/pytts".into(),
            home: "/home/u/.config/pytts".into(),
            env,
        };
        let unit = p.unit(&[
            "/opt/my pytts/bin/pytts".into(),
            "serve".into(),
            "--watch".into(),
        ]);
        assert!(
            unit.contains("ExecStart=\"/opt/my pytts/bin/pytts\" serve --watch\n"),
            "{unit}"
        );
        assert!(unit.contains("Environment=PATH=/usr/bin:/x y:/opt/homebrew/bin:/usr/local/bin:/bin:/home/u/.local/bin\n"));
        let plist = p.plist(&["a&b".into()]);
        assert!(plist.contains("<string>a&amp;b</string>"));
        assert_eq!(quote("a\"b"), "\"a\"b\"");
    }
}
