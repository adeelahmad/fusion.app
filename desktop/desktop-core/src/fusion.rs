//! Fusion itself (pytts before the rename, ADR-026), for the desktop app: where it's installed, whether its
//! web app answers on this computer, `fusion serve` started (and stopped) when it doesn't, and the access
//! token the window signs in with. Plain Rust, no Tauri: the window's side is `src-tauri/src/fusion.rs`.
//!
//! - **The home** is found as the program finds it ([`home`]: rust/config/src/brand.rs's rule, which this
//!   app can't link to: it's another workspace, and that crate would bring its own dependencies).
//! - **The token** is the app's own: `web.token` in its home, made here the way the app makes it (24
//!   random bytes, URL-safe) when it hasn't made one yet, and readable by you only. The window sends it with every request (an
//!   `Authorization` header the web app wrapper's loopback proxy adds), so there's no sign-in page,
//!   and it never leaves this computer: the proxy only talks to `127.0.0.1`.
//! - **Finding it**: `$FUSION_BIN` (or `$PYTTS_BIN`), then the one `make` built beside this app (its path
//!   is kept in the app when it's built: `FUSION_BIN_BUILT`), then `fusion` where `make install` and
//!   Homebrew put programs and on the `PATH` of your login shell (an app opened from the Dock doesn't get
//!   your shell's `PATH`), then `pytts` in the same places (its name before).
//! - **Starting it**: `fusion serve --port <port>` with your login shell's environment (so ffmpeg and
//!   the rest are found), its output in `fusion-serve.log` in the app's log folder. It's stopped with
//!   the app - and when the app ends any other way (killed, crashed), Fusion notices within two
//!   seconds and stops too (`PYTTS_SUPERVISOR` is this app's pid). A Fusion that was running already
//!   (`fusion service install`, or a terminal) is left alone: [`Serve`] only exists for one this app
//!   started.
//!
//! ```
//! use desktop_core::fusion;
//!
//! let home = tempfile::tempdir().unwrap();
//! let token = fusion::token(home.path()).unwrap();
//! assert_eq!(token.len(), 32);
//! assert_eq!(fusion::token(home.path()).unwrap(), token); // the same one next time
//! assert!(!fusion::answers(1)); // nothing listens on port 1
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The web app's port (`fusion serve`'s default, `web_port`): the window's site is
/// `http://127.0.0.1:8765/` (config/settings.json, `wrapper.url`).
pub const PORT: u16 = 8765;
/// The API's port (`api_port`): the web app forwards to it, so the window waits for both.
pub const API_PORT: u16 = 8767;
/// The log of the `fusion serve` this app starts, in the app's log folder.
pub const LOG: &str = "fusion-serve.log";

/// The program's name, and its name before (fusion_config::brand::BIN, LEGACY_BINS).
pub const BIN: &str = "fusion";
/// The program's names before: links to it keep them working.
pub const LEGACY_BINS: &[&str] = &["pytts"];
/// Its environment variables' prefix, and the one before (brand::ENV, LEGACY_ENV).
pub const ENV: &str = "FUSION_";
/// Its variables' prefixes before, read after the new one.
pub const LEGACY_ENV: &[&str] = &["PYTTS_"];
/// Its home's folder in `~/.config`, and the one before (brand::HOME_DIR, LEGACY_HOME_DIRS).
pub const HOME_DIR: &str = "fusion";
/// Its home's folders before, used where they are.
pub const LEGACY_HOME_DIRS: &[&str] = &["pytts"];

/// Marks the key presses the app types for you (Quick Search), so that Fusion's keyboard doesn't take them for yours.
pub const TYPED: i64 = 0x4675_7369;

/// The app's home, by the program's own rule (`fusion_config::brand::home`): `$FUSION_HOME`, else
/// `$PYTTS_HOME`; else `~/.config/fusion` when it's there; else `~/.config/pytts` when it's there (the
/// home before the rename, used where it is: nothing is moved or copied); else `~/.config/fusion`, made
/// now.
pub fn home() -> PathBuf {
    home_for(|k| std::env::var_os(k), &user_home())
}

/// [`home`] for these variables and this user's home folder.
pub fn home_for(var: impl Fn(&str) -> Option<std::ffi::OsString>, user: &Path) -> PathBuf {
    for prefix in std::iter::once(ENV).chain(LEGACY_ENV.iter().copied()) {
        if let Some(h) = var(&format!("{prefix}HOME")).filter(|v| !v.is_empty()) {
            let h = PathBuf::from(h);
            // `~` as the program expands it
            return match h.strip_prefix("~") {
                Ok(rest) => user.join(rest),
                Err(_) => h,
            };
        }
    }
    let config = user.join(".config");
    for dir in std::iter::once(HOME_DIR).chain(LEGACY_HOME_DIRS.iter().copied()) {
        // (one that's a link to a folder that isn't there now is still the home: no new one is made)
        if config.join(dir).is_dir() || held(&config.join(dir)) {
            return config.join(dir);
        }
    }
    let fresh = config.join(HOME_DIR);
    if fresh.is_absolute() {
        // (when it can't be made, whatever writes there first says why)
        let _ = fs::create_dir_all(&fresh);
    }
    fresh
}

/// `<home>.place.json`: where a moved home is (rust/config/src/homeplace.rs, ADR-188).
fn place_file(home: &Path) -> PathBuf {
    let mut name = home.file_name().unwrap_or_default().to_os_string();
    name.push(".place.json");
    home.with_file_name(name)
}

/// A home that was moved: a link to where it is, or the note beside it that says so.
fn held(home: &Path) -> bool {
    fs::symlink_metadata(home).is_ok_and(|m| m.file_type().is_symlink()) || place_file(home).exists()
}

/// The folder a moved home is in, when it isn't there now (its drive isn't connected).
pub fn away(home: &Path) -> Option<PathBuf> {
    if home.is_dir() || !held(home) {
        return None;
    }
    let noted = fs::read(place_file(home))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["to"].as_str().map(PathBuf::from));
    noted.or_else(|| fs::read_link(home).ok()).or_else(|| Some(home.to_path_buf()))
}

fn user_home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// The home of the namespace in use (`<home>/namespaces.json`, ADR-076): the home itself, or one in its `spaces/`.
pub fn space_home(home: &Path) -> PathBuf {
    let active = fs::read(home.join("namespaces.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["active"].as_str().map(str::to_string))
        .unwrap_or_default();
    let named = !active.is_empty() && active.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !named || active == "default" {
        return home.to_path_buf();
    }
    home.join("spaces").join(active)
}

/// Fusion's access token (`<home>/web.token`), made now when there isn't one yet: 24 random
/// bytes, URL-safe base64 (32 characters), the file readable by you only.
pub fn token(home: &Path) -> io::Result<String> {
    let path = home.join("web.token");
    if let Some(t) = read_token(&path) {
        return Ok(t);
    }
    if let Some(to) = away(home) {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("Fusion's folder isn't there: {}", to.display())));
    }
    fs::create_dir_all(home)?;
    let mut bytes = [0u8; 24];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| io::Error::other("no random numbers from the system"))?;
    let t = base64url(&bytes);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    match opts.open(&path) {
        Ok(mut f) => {
            f.write_all(format!("{t}\n").as_bytes())?;
            Ok(t)
        }
        // Fusion made it at the same moment: theirs it is.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => read_token(&path).ok_or(e),
        Err(e) => Err(e),
    }
}

fn read_token(path: &Path) -> Option<String> {
    let t = fs::read_to_string(path).ok()?;
    let t = t.trim();
    (!t.is_empty() && t.len() <= 512).then(|| t.to_string())
}

/// URL-safe base64 without padding (what Python's `secrets.token_urlsafe` gives).
pub fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

/// Something answers on `127.0.0.1:<port>` (within 300 ms).
pub fn answers(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(300)).is_ok()
}

/// Wait until every port answers, or `timeout`, or `give_up()` says so (the process we started
/// ended). Returns whether they all answer.
pub fn wait_until_up(ports: &[u16], timeout: Duration, mut give_up: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    loop {
        if ports.iter().all(|p| answers(*p)) {
            return true;
        }
        if Instant::now() >= end || give_up() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `fusion` beside this program (Fusion.app/Contents/MacOS/fusion in the DMG), when it's there.
pub fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let here = exe.parent()?.join(if cfg!(windows) { "fusion.exe" } else { BIN });
    (here != exe && runnable(&here)).then_some(here)
}

/// The program to run: `$FUSION_BIN` or `$PYTTS_BIN`, then the copy inside the app (`bundled`), the one built with this app (`FUSION_BIN_BUILT`
/// when it was built: the checkout's binary, which `make` builds first), then `fusion` in `~/.local/bin`
/// (`make install`'s), Homebrew's `/opt/homebrew/bin`, `/usr/local/bin`, `~/bin` and each folder of
/// `env`'s `PATH` (pass the login shell's environment), then `pytts` (its name before) in the same.
pub fn find(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let home = env.get("HOME").map(PathBuf::from).unwrap_or_else(user_home);
    let mut cands: Vec<PathBuf> = Vec::new();
    for prefix in std::iter::once(ENV).chain(LEGACY_ENV.iter().copied()) {
        if let Some(b) = env.get(&format!("{prefix}BIN")).filter(|b| !b.is_empty()) {
            cands.push(PathBuf::from(b));
        }
    }
    // the copy inside the app itself (the DMG's Fusion.app carries `fusion` in Contents/MacOS, beside this program)
    cands.extend(bundled());
    for built in [option_env!("FUSION_BIN_BUILT"), option_env!("PYTTS_BIN_BUILT")].into_iter().flatten() {
        if !built.is_empty() {
            cands.push(PathBuf::from(built));
        }
    }
    let mut dirs = vec![home.join(".local/bin"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin"), home.join("bin")];
    if let Some(path) = env.get("PATH") {
        dirs.extend(std::env::split_paths(path));
    }
    for name in std::iter::once(BIN).chain(LEGACY_BINS.iter().copied()) {
        cands.extend(dirs.iter().map(|d| d.join(name)));
    }
    cands.into_iter().find(|p| runnable(p))
}

fn runnable(p: &Path) -> bool {
    let Ok(m) = fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

/// A program to run with no console window of its own (Windows opens one for each otherwise).
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(windows), expect(unused_mut, reason = "only Windows has a flag to set"))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// A `fusion serve` this app started (and stops).
#[derive(Debug)]
pub struct Serve {
    child: Child,
    /// Where its output goes.
    pub log: PathBuf,
}

impl Serve {
    /// `<exe> serve --port <port>` with `env` over this process's environment, its output appended
    /// to `<log_dir>/fusion-serve.log` (the old one kept as `.1` once it's past 5 MB).
    pub fn start(exe: &Path, port: u16, env: &BTreeMap<String, String>, log_dir: &Path) -> io::Result<Serve> {
        fs::create_dir_all(log_dir)?;
        let log = log_dir.join(LOG);
        if fs::metadata(&log).map(|m| m.len() > 5 << 20).unwrap_or(false) {
            let _ = fs::rename(&log, log.with_extension("log.1"));
        }
        let mut out = fs::OpenOptions::new().create(true).append(true).open(&log)?;
        let _ = writeln!(out, "--- {} serve --port {port}", exe.display());
        let err = out.try_clone()?;
        let child = quiet(exe)
            .args(["serve", "--port", &port.to_string()])
            .envs(env)
            // fusion serve stops when this process is gone, however it ends (pytts/ports.py).
            .env("PYTTS_SUPERVISOR", std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()?;
        log::info!("started fusion serve (pid {}) on 127.0.0.1:{port}", child.id());
        Ok(Serve { child, log })
    }

    /// Why it stopped, in its own words: the last `fusion: ...` line since it was started.
    pub fn said(&self) -> Option<String> {
        last_said(&fs::read_to_string(&self.log).ok()?)
    }

    /// Its process id.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Still running.
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Stop it as Ctrl-C would (SIGTERM: it stops the web app and the API it runs), and kill it
    /// if it's still there after `grace`. Windows has no such signal: `fusion serve` is ended, and the services it runs
    /// stop by themselves when they see it's gone (`leave_with_parent` in rust/config/src/ports.rs).
    pub fn stop(&mut self, grace: Duration) {
        if !self.running() {
            return;
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status();
            let end = Instant::now() + grace;
            while Instant::now() < end {
                if !self.running() {
                    log::info!("fusion serve stopped");
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        #[cfg(not(unix))]
        let _ = grace;
        let _ = self.child.kill();
        let _ = self.child.wait();
        if cfg!(windows) {
            log::info!("fusion serve ended");
        } else {
            log::warn!("fusion serve didn't stop when asked: killed");
        }
    }
}

/// The last `fusion: ...` line of a log since the last start (`--- ` begins each).
fn last_said(log: &str) -> Option<String> {
    let since = log.rfind("\n--- ").map_or(log, |i| &log[i + 1..]);
    since.lines().rev().find_map(|l| l.strip_prefix("fusion: ")).map(|l| l.trim_end_matches('.').to_string())
}

impl Drop for Serve {
    fn drop(&mut self) {
        self.stop(Duration::from_secs(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_it_stopped_is_its_last_line_since_the_start() {
        let log = "--- fusion serve\nfusion: an old reason\n--- fusion serve\nstarting\nfusion: no room: free 2 GB\n";
        assert_eq!(last_said(log).as_deref(), Some("no room: free 2 GB"));
        assert_eq!(last_said("fusion: old\n--- fusion serve\n"), None);
    }

    #[test]
    fn base64url_matches_python() {
        // secrets.token_urlsafe's encoding: base64.urlsafe_b64encode(b).rstrip(b"=")
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
        assert_eq!(base64url(&[0u8; 24]).len(), 32);
    }

    #[test]
    fn token_is_made_once_and_kept_private() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("pytts");
        let t = token(&home).unwrap();
        assert_eq!(t.len(), 32);
        assert!(t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_eq!(token(&home).unwrap(), t);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(home.join("web.token")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::write(home.join("web.token"), "pyttsmadethisone\n").unwrap();
        assert_eq!(token(&home).unwrap(), "pyttsmadethisone"); // Fusion's own wins
    }

    #[test]
    fn answers_when_something_listens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(answers(port));
        assert!(wait_until_up(&[port], Duration::from_secs(1), || false));
        drop(l);
        assert!(!wait_until_up(&[port], Duration::from_millis(300), || false));
        assert!(!wait_until_up(&[port], Duration::from_secs(30), || true)); // given up at once
    }

    #[cfg(unix)]
    fn fake_pytts(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("pytts");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn finds_pytts_on_the_login_path_or_where_named() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("somewhere");
        fs::create_dir_all(&bin).unwrap();
        let p = fake_pytts(&bin, "exit 0");
        let mut env = BTreeMap::from([("HOME".to_string(), dir.path().display().to_string())]);
        env.insert("PATH".into(), "/nonexistent".into());
        assert!(find(&env).is_none_or(|f| !f.starts_with(dir.path())));
        env.insert("PATH".into(), format!("/nonexistent:{}", bin.display()));
        assert_eq!(find(&env), Some(p.clone()));
        env.insert("PYTTS_BIN".into(), p.display().to_string());
        env.insert("PATH".into(), String::new());
        assert_eq!(find(&env), Some(p));
    }

    #[cfg(unix)]
    #[test]
    fn finds_fusion_before_pytts() {
        if option_env!("FUSION_BIN_BUILT").or(option_env!("PYTTS_BIN_BUILT")).is_some_and(|b| !b.is_empty()) {
            return; // (a build's own binary comes first: nothing here to tell apart)
        }
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("first"), dir.path().join("second"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let old = fake_pytts(&first, "exit 0");
        let mut env = BTreeMap::from([("HOME".to_string(), dir.path().display().to_string())]);
        env.insert("PATH".into(), format!("{}:{}", first.display(), second.display()));
        assert_eq!(find(&env), Some(old.clone())); // only the old name: that one
        let new = second.join("fusion");
        fs::copy(&old, &new).unwrap();
        assert_eq!(find(&env), Some(new.clone())); // the new name first, wherever it is on the PATH
        env.insert("PYTTS_BIN".into(), old.display().to_string());
        assert_eq!(find(&env), Some(old.clone()));
        env.insert("FUSION_BIN".into(), new.display().to_string());
        assert_eq!(find(&env), Some(new));
    }

    #[test]
    fn the_home_as_the_program_finds_it() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path();
        let none = |_: &str| None::<std::ffi::OsString>;
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| std::ffi::OsString::from(*v))
        };
        // the variables first: the new name's, an empty one as unset, `~` the user's home
        assert_eq!(home_for(vars(&[("PYTTS_HOME", "/srv/old")]), user), PathBuf::from("/srv/old"));
        assert_eq!(home_for(vars(&[("PYTTS_HOME", "/srv/old"), ("FUSION_HOME", "/srv/new")]), user), PathBuf::from("/srv/new"));
        assert_eq!(home_for(vars(&[("PYTTS_HOME", "/srv/old"), ("FUSION_HOME", "")]), user), PathBuf::from("/srv/old"));
        assert_eq!(home_for(vars(&[("FUSION_HOME", "~/x")]), user), user.join("x"));
        // the old home where it is: nothing moved, copied or made beside it
        let old = user.join(".config/pytts");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("web.token"), "tok\n").unwrap();
        assert_eq!(home_for(none, user), old);
        assert!(!user.join(".config/fusion").exists());
        assert_eq!(fs::read_to_string(old.join("web.token")).unwrap(), "tok\n");
        // the new one when it's there
        fs::create_dir_all(user.join(".config/fusion")).unwrap();
        assert_eq!(home_for(none, user), user.join(".config/fusion"));
        // neither: the new one, made
        let fresh = tempfile::tempdir().unwrap();
        assert_eq!(home_for(none, fresh.path()), fresh.path().join(".config/fusion"));
        assert!(fresh.path().join(".config/fusion").is_dir() && !fresh.path().join(".config/pytts").exists());
    }

    /// A home on a drive that isn't connected is waited for: no other is used, and none is made in its place.
    #[cfg(unix)]
    #[test]
    fn a_moved_home_that_isnt_there_is_still_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let none = |_: &str| None::<std::ffi::OsString>;
        let (home, drive) = (dir.path().join(".config/fusion"), dir.path().join("drive/Fusion"));
        fs::create_dir_all(dir.path().join(".config/pytts")).unwrap();
        fs::create_dir_all(&drive).unwrap();
        std::os::unix::fs::symlink(&drive, &home).unwrap();
        assert_eq!((home_for(none, dir.path()), away(&home)), (home.clone(), None));
        let made = token(&home).unwrap();
        fs::rename(dir.path().join("drive"), dir.path().join("gone")).unwrap();
        assert_eq!((home_for(none, dir.path()), away(&home)), (home.clone(), Some(drive.clone())));
        assert!(token(&home).is_err() && !drive.exists());
        // the link itself gone (stopped halfway through a change): the note beside it says so
        fs::remove_file(&home).unwrap();
        fs::write(place_file(&home), serde_json::json!({"to": drive}).to_string()).unwrap();
        assert_eq!((home_for(none, dir.path()), away(&home)), (home.clone(), Some(drive.clone())));
        assert!(token(&home).is_err() && !home.exists());
        fs::rename(dir.path().join("gone"), dir.path().join("drive")).unwrap();
        std::os::unix::fs::symlink(&drive, &home).unwrap();
        assert_eq!(token(&home).unwrap(), made);
    }

    /// The names here are the program's (rust/config/src/brand.rs), when this is built in its checkout.
    #[test]
    fn the_names_are_the_programs() {
        let brand = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rust/config/src/brand.rs");
        let Ok(text) = fs::read_to_string(&brand) else {
            return; // (built away from the checkout)
        };
        let list = |v: &[&str]| v.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
        for line in [
            format!("pub const BIN: &str = \"{BIN}\";"),
            format!("pub const LEGACY_BINS: &[&str] = &[{}];", list(LEGACY_BINS)),
            format!("pub const ENV: &str = \"{ENV}\";"),
            format!("pub const LEGACY_ENV: &[&str] = &[{}];", list(LEGACY_ENV)),
            format!("pub const HOME_DIR: &str = \"{HOME_DIR}\";"),
            format!("pub const LEGACY_HOME_DIRS: &[&str] = &[{}];", list(LEGACY_HOME_DIRS)),
        ] {
            assert!(text.contains(&line), "{} hasn't {line}", brand.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn serve_starts_logs_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        // a Fusion that prints what it was asked and the environment it got, then waits for SIGTERM
        let exe = fake_pytts(
            dir.path(),
            "echo \"args: $*\"\necho \"env: $PYTTS_TEST_VALUE\"\necho \"supervisor: $PYTTS_SUPERVISOR\"\ntrap 'echo bye; exit 0' TERM\nwhile :; do sleep 0.1; done",
        );
        let env = BTreeMap::from([("PYTTS_TEST_VALUE".to_string(), "from the login shell".to_string())]);
        let logs = dir.path().join("logs");
        let mut s = Serve::start(&exe, 18765, &env, &logs).unwrap();
        assert!(s.running());
        std::thread::sleep(Duration::from_millis(400));
        s.stop(Duration::from_secs(5));
        assert!(!s.running());
        let log = fs::read_to_string(logs.join(LOG)).unwrap();
        assert!(log.contains("args: serve --port 18765"), "{log}");
        assert!(log.contains("env: from the login shell"), "{log}");
        assert!(log.contains(&format!("supervisor: {}", std::process::id())), "{log}");
        assert!(log.contains("bye"), "{log}"); // stopped as Ctrl-C would, not killed
    }
}

/// Fusion's API on this machine, as the person using it (the access token): what the menu bar and Quick Search
/// ask of it.
pub struct Api {
    base: String,
    token: String,
    agent: ureq::Agent,
}

impl Api {
    /// The API `fusion serve` runs here, with the token from Fusion's home.
    pub fn local() -> io::Result<Api> {
        Ok(Api::new(&format!("http://127.0.0.1:{API_PORT}"), &token(&home())?))
    }

    /// An API at `base` (`http://127.0.0.1:8767`) with `token`.
    pub fn new(base: &str, token: &str) -> Api {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Api { base: base.trim_end_matches('/').to_string(), token: token.to_string(), agent }
    }

    /// GET `path` (`/api/pause`): its JSON, or the error Fusion gave.
    pub fn get(&self, path: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .agent
            .get(&format!("{}{path}", self.base))
            .header("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(|e| e.to_string())?;
        Self::read(resp)
    }

    /// POST JSON to `path`.
    pub fn post(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        let resp = self
            .agent
            .post(&format!("{}{path}", self.base))
            .header("Authorization", &format!("Bearer {}", self.token))
            // (a change: X-Fusion, and X-Pytts for a server from before the rename)
            .header("X-Fusion", "1")
            .header("X-Pytts", "1")
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| e.to_string())?;
        Self::read(resp)
    }

    /// POST bytes to `path` (something copied, for the clipboard history).
    pub fn post_bytes(&self, path: &str, body: &[u8]) -> Result<serde_json::Value, String> {
        let resp = self
            .agent
            .post(&format!("{}{path}", self.base))
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("X-Fusion", "1")
            .header("Content-Type", "application/octet-stream")
            .send(body)
            .map_err(|e| e.to_string())?;
        Self::read(resp)
    }

    /// A call as Siri and Shortcuts make it (`shortcuts.rs`): the status and the bytes, whatever they are, within
    /// `patience`. Err: Fusion doesn't answer.
    pub fn call(&self, method: &str, path: &str, body: Option<(&[u8], &str)>, patience: Duration) -> Result<(u16, Vec<u8>), String> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("X-Fusion", "1")
            .header("Content-Type", body.map_or("application/json", |(_, kind)| kind))
            .body(body.map_or(&[][..], |(b, _)| b))
            .map_err(|e| e.to_string())?;
        let request = self.agent.configure_request(request).timeout_global(Some(patience)).build();
        let mut resp = self.agent.run(request).map_err(|e| e.to_string())?;
        let body = resp.body_mut().with_config().limit(65 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
        Ok((resp.status().as_u16(), body))
    }

    /// GET `path` as it is: its type and bytes (up to 64 MB: a clip).
    pub fn get_bytes(&self, path: &str) -> Result<(String, Vec<u8>), String> {
        let mut resp = self
            .agent
            .get(&format!("{}{path}", self.base))
            .header("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(Self::read(resp).err().unwrap_or_default());
        }
        let kind = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let body = resp.body_mut().with_config().limit(65 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
        Ok((kind, body))
    }

    fn read(mut resp: ureq::http::Response<ureq::Body>) -> Result<serde_json::Value, String> {
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        if (200..300).contains(&status) {
            return Ok(v);
        }
        Err(v.get("error").and_then(|e| e.as_str()).map(str::to_string).unwrap_or_else(|| format!("HTTP {status}")))
    }
}

/// A web page to keep: where it ended up and its HTML. Https only, up to 20 MB.
pub fn web_page(address: &str, patience: Duration) -> Result<(String, String), String> {
    use ureq::ResponseExt;
    let address = if address.contains("://") { address.to_string() } else { format!("https://{address}") };
    if !address.starts_with("https://") {
        return Err("Only addresses that begin with https:// can be added from here.".into());
    }
    let agent: ureq::Agent =
        ureq::Agent::config_builder().https_only(true).http_status_as_error(false).timeout_global(Some(patience)).build().into();
    let mut resp = agent.get(&address).call().map_err(|e| format!("The site didn't answer: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("The site answered with an error ({}).", resp.status().as_u16()));
    }
    if !resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|k| k.contains("html")) {
        return Err("This address is a file, not a page. Save it, then add the file.".into());
    }
    let at = resp.get_uri().to_string();
    let all = resp.body_mut().with_config().limit(20_000_000).read_to_vec().map_err(|_| "This page is too big.".to_string())?;
    Ok((at, String::from_utf8_lossy(&all).into_owned()))
}

/// A value for a URL's query (`a b&c` -> `a%20b%26c`).
pub fn query(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod api_tests {
    use super::*;

    #[test]
    fn the_namespace_in_use_has_its_own_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(space_home(home), home);
        for (active, want) in [("default", home.to_path_buf()), ("work", home.join("spaces/work")), ("../x", home.to_path_buf())] {
            fs::write(home.join("namespaces.json"), serde_json::json!({ "active": active }).to_string()).unwrap();
            assert_eq!(space_home(home), want);
        }
    }

    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// One whole request, its body too: closing with some of it unread resets the connection, and the client then sees
    /// that instead of the answer.
    fn request(s: &mut impl Read) -> String {
        let (mut all, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            let text = String::from_utf8_lossy(&all).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .map_or(0, |(_, v)| v.trim().parse().unwrap());
                if body.len() >= length {
                    return text;
                }
            }
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "the request ended early: {text}");
            all.extend_from_slice(&buf[..n]);
        }
    }

    #[test]
    fn the_api_sends_the_token_and_reads_json_or_the_error() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in ["{\"limit\": 1}", "{\"error\": \"not watching\"}", "{\"error\": \"no\"}"] {
                let (mut s, _) = l.accept().unwrap();
                seen.push(request(&mut s));
                let status = if answer.contains("error") { "400 Bad Request" } else { "200 OK" };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
            seen
        });
        let api = Api::new(&format!("http://127.0.0.1:{port}"), "tok");
        assert_eq!(api.get("/api/workers").unwrap()["limit"], 1);
        assert_eq!(api.post("/api/watch/add", &serde_json::json!({"files": ["/a b.wav"]})).unwrap_err(), "not watching");
        let said = api.call("POST", "/phone/v1/add?up=1", Some((b"tea", "text/plain")), Duration::from_secs(5)).unwrap();
        assert_eq!(said, (400, b"{\"error\": \"no\"}".to_vec()));
        assert!(web_page("http://example.com", Duration::from_secs(1)).unwrap_err().contains("https://"));
        let seen = server.join().unwrap();
        assert!(seen[2].starts_with("POST /phone/v1/add?up=1 ") && seen[2].contains("Bearer tok") && seen[2].ends_with("tea"));
        assert!(seen[0].starts_with("GET /api/workers ") && seen[0].contains("Bearer tok"));
        assert!(seen[1].starts_with("POST /api/watch/add ") && seen[1].to_ascii_lowercase().contains("x-pytts: 1"));
        assert!(seen[1].to_ascii_lowercase().contains("x-fusion: 1"));
        assert_eq!(query("party ka card&x"), "party%20ka%20card%26x");
    }
}
