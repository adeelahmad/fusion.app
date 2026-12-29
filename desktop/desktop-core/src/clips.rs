//! What the Mac app's two watchers of the clipboard share (ADR-138): Fusion.app while it's open, and its background part
//! (`Fusion --clipboard`, started at login) for while it's closed. Plain Rust, no Tauri and no AppKit: reading the
//! clipboard is `src-tauri/src/clipboard.rs`.
//!
//! - **The rules** ([`Rules`]) are read from the history's own settings (`clips.json` in the open namespace's home), so
//!   Pause and the switch count at the next look, whether or not Fusion runs. What's kept is Fusion's decision again.
//! - **One watcher at a time** ([`Turn`]): a file locked by whoever watches. The other one waits for it.
//! - **Handing over** ([`hand_over`]): to the running Fusion, or, when none answers, to `fusion clips take`, which opens
//!   the history (a locked one with the key from the Keychain), saves the one thing and ends. Nothing copied is written
//!   anywhere else: what can't be saved is let go.
//! - **Starting at login**: a LaunchAgent ([`plist`]), there only while the history is on and may go on.
//!
//! ```
//! use desktop_core::clips::Rules;
//!
//! let home = tempfile::tempdir().unwrap();
//! assert!(!Rules::read(home.path()).on); // off until it's turned on
//! ```

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::fusion as P;

/// Locked by the program that watches the clipboard, in Fusion's home.
const WATCHING: &str = "clips.watching";
/// Locked while the background part runs (rust/app/src/clips.rs looks at it to say so).
pub const HELPER: &str = "clips.helper";
/// The background part's name for launchd.
const LABEL: &str = "local.fusion.clipboard";
/// The argument that makes this app its background part.
pub const ARG: &str = "--clipboard";
/// The longest saving one thing may take.
const PATIENCE: Duration = Duration::from_secs(40);
/// How long to leave a locked history alone after its key wasn't to be had: macOS may ask you for it each time.
const LEAVE: Duration = Duration::from_secs(600);

/// Milliseconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The history's settings, as far as watching goes (`fusion_clips::Settings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// A history is kept.
    pub on: bool,
    /// Goes on while Fusion is closed.
    pub closed: bool,
    /// Pictures too, not only text.
    pub pictures: bool,
    /// Bundle ids nothing is read from.
    pub forbidden: Vec<String>,
    /// Paused until then (ms since 1970; 0: no, -1: until resumed).
    pub until: i64,
}

impl Rules {
    /// Those of the namespace open in `home`. None, or a file that can't be read: off.
    pub fn read(home: &Path) -> Rules {
        let v: Value =
            fs::read(P::space_home(home).join("clips.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Rules {
            on: v["on"].as_bool().unwrap_or(false),
            closed: v["closed"].as_bool().unwrap_or(true),
            pictures: v["pictures"].as_bool().unwrap_or(true),
            forbidden: v["forbidden"].as_array().into_iter().flatten().filter_map(|a| a["id"].as_str()).map(str::to_string).collect(),
            until: v["until"].as_i64().unwrap_or(0),
        }
    }

    /// Whether it's paused at `now`.
    pub fn paused(&self, now: i64) -> bool {
        self.until < 0 || self.until > now
    }

    /// Whether the clipboard may be looked at.
    pub fn watches(&self, now: i64) -> bool {
        self.on && !self.paused(now)
    }

    /// Whether nothing may be read from this app (its bundle id).
    pub fn forbids(&self, app: &str) -> bool {
        self.forbidden.iter().any(|f| f.eq_ignore_ascii_case(app))
    }
}

/// [`Rules`], read again only when their file, or which namespace is open, changed.
pub struct Followed {
    home: PathBuf,
    stamp: Vec<Option<(SystemTime, u64)>>,
    /// As they were at the last look.
    pub rules: Rules,
}

impl Followed {
    /// The rules of the history in `home`, not read yet.
    pub fn new(home: &Path) -> Followed {
        Followed { home: home.to_path_buf(), stamp: Vec::new(), rules: Rules::default() }
    }

    /// The rules as they are now.
    pub fn look(&mut self) -> &Rules {
        let of = |p: PathBuf| fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let stamp = vec![of(self.home.join("namespaces.json")), of(P::space_home(&self.home).join("clips.json"))];
        if stamp != self.stamp {
            self.rules = Rules::read(&self.home);
            self.stamp = stamp;
        }
        &self.rules
    }
}

/// A file this process holds locked, given back when it's dropped or the process ends, however it ends.
pub struct Turn(#[expect(dead_code, reason = "held, not read: the lock goes with it")] File);

impl Turn {
    /// To watch the clipboard; none: the other program does.
    pub fn to_watch(home: &Path) -> Option<Turn> {
        Turn::take(&home.join(WATCHING))
    }

    /// To be the background part; none: there's one.
    pub fn as_helper(home: &Path) -> Option<Turn> {
        Turn::take(&home.join(HELPER))
    }

    fn take(p: &Path) -> Option<Turn> {
        let f = File::options().create(true).truncate(false).write(true).open(p).ok()?;
        f.try_lock().ok().map(|()| Turn(f))
    }
}

/// Whether the background part of `home` runs.
pub fn helper_runs(home: &Path) -> bool {
    File::open(home.join(HELPER)).is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Something copied.
pub struct Copied<'a> {
    /// `text`, `picture` or `files`.
    pub kind: &'a str,
    /// A picture's type; text's is `text/plain`.
    pub mime: &'a str,
    /// The bundle id of the app in front.
    pub app: &'a str,
    /// That app's name.
    pub app_name: &'a str,
    /// When the clipboard was last seen without it: a pause since then, or the switch, keeps it out.
    pub looked: i64,
    /// The text or the picture itself.
    pub body: &'a [u8],
}

/// Hands what's copied to Fusion, and leaves a history whose key isn't to be had alone for a while.
pub struct Keeper {
    home: PathBuf,
    quiet: Option<Instant>,
}

impl Keeper {
    /// For the Fusion of `home`.
    pub fn new(home: &Path) -> Keeper {
        Keeper { home: home.to_path_buf(), quiet: None }
    }

    /// Hands one thing over, to be kept or left out. An error never says what was copied.
    pub fn keep(&mut self, c: &Copied<'_>) -> Result<(), String> {
        if P::answers(P::API_PORT) {
            let api = P::Api::local().map_err(|e| e.to_string())?;
            let q = P::query;
            let path =
                format!("/api/clips?kind={}&mime={}&app={}&app_name={}&looked={}", q(c.kind), q(c.mime), q(c.app), q(c.app_name), c.looked);
            return api.post_bytes(&path, c.body).map(|_| ());
        }
        if self.quiet.is_some_and(|t| t.elapsed() < LEAVE) {
            return Ok(());
        }
        let env: BTreeMap<String, String> = std::env::vars().collect();
        let exe = P::find(&env).ok_or("the fusion program isn't here")?;
        let done = hand_over(&exe, c, PATIENCE);
        let locked = P::space_home(&self.home).join("databases-locked.json").is_file();
        self.quiet = (locked && done.is_err()).then(Instant::now);
        done
    }
}

/// One thing copied, to `fusion clips take`: no Fusion runs.
pub fn hand_over(exe: &Path, c: &Copied<'_>, patience: Duration) -> Result<(), String> {
    let mut child = P::quiet(exe)
        .args(["clips", "take", c.kind, c.mime, &c.looked.to_string(), c.app, c.app_name])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    let said = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut t = String::new();
            let _ = e.read_to_string(&mut t);
            t
        })
    });
    if let Some(mut to) = child.stdin.take() {
        // (it may end before it has read everything; its answer says why)
        let _ = to.write_all(c.body);
    }
    let until = Instant::now() + patience;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break Some(s),
            None if Instant::now() >= until => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(30)),
        }
    };
    let Some(status) = status else {
        return Err("saving it took too long, so it isn't kept".into());
    };
    if status.success() {
        return Ok(());
    }
    let said = said.and_then(|t| t.join().ok()).unwrap_or_default();
    Err(said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("fusion clips ended without a word").trim().to_string())
}

// ------------------------------------------------------------------------------------------------ at login

/// The variables that say where Fusion's home and program are, passed on to the background part. No secrets.
const PASSED: [&str; 7] =
    ["FUSION_HOME", "PYTTS_HOME", "PYTTS_CACHE", "FUSION_BIN", "PYTTS_BIN", "FUSION_SETTINGS_STORE", "FUSION_SECRET_STORE"];

/// The variables of this process that go along.
pub fn passed() -> Vec<(String, String)> {
    PASSED.iter().filter_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).map(|v| (k.to_string(), v))).collect()
}

/// The background part's name for launchd: one for each home that was named by hand, so that trying Fusion with another
/// home leaves yours alone.
pub fn label(env: &[(String, String)]) -> String {
    use sha2::{Digest, Sha256};
    match env.iter().find(|(k, _)| k.ends_with("_HOME")) {
        None => LABEL.to_string(),
        Some((_, home)) => {
            let h = Sha256::digest(home.as_bytes());
            format!("{LABEL}.{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
        }
    }
}

/// Where launchd finds it at login.
pub fn plist_path(user: &Path, label: &str) -> PathBuf {
    user.join("Library").join("LaunchAgents").join(format!("{label}.plist"))
}

/// The LaunchAgent: this app's own program with [`ARG`], started at login and again when it ends other than well (it
/// does that to become the newer version after an update). `bundle`: the app it's shown under in Login Items.
pub fn plist(exe: &Path, label: &str, bundle: &str, env: &[(String, String)], log: &Path) -> String {
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let text = |t: &str| format!("<string>{}</string>", esc(t));
    let path = |p: &Path| text(&p.to_string_lossy());
    let env: String = env.iter().map(|(k, v)| format!("\t\t<key>{}</key>\n\t\t{}\n", esc(k), text(v))).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t{}\n\
         \t<key>AssociatedBundleIdentifiers</key>\n\t{}\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t{}\n\t\t{}\n\t</array>\n\
         \t<key>EnvironmentVariables</key>\n\t<dict>\n{env}\t</dict>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         \t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\
         \t<key>ThrottleInterval</key>\n\t<integer>10</integer>\n\
         \t<key>StandardErrorPath</key>\n\t{}\n</dict>\n</plist>\n",
        text(label),
        text(bundle),
        path(exe),
        text(ARG),
        path(log),
    )
}

/// Whether a program at `exe` can be started again at each login: one inside an app that stays where it is, so not on a
/// disk image, nor where macOS runs an app it was just downloaded.
pub fn stays(exe: &Path) -> bool {
    let p = exe.to_string_lossy();
    p.contains(".app/Contents/MacOS/") && !p.starts_with("/Volumes/") && !p.contains("/AppTranslocation/")
}

/// Which program a file is: another one after an update.
pub fn version_of(exe: &Path) -> io::Result<(SystemTime, u64)> {
    let m = fs::metadata(exe)?;
    Ok((m.modified()?, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_are_read_when_they_change() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path();
        let mut f = Followed::new(home);
        assert!(!f.look().on);
        fs::write(home.join("clips.json"), r#"{"on": true, "forbidden": [{"id": "com.example.Bank", "name": "Bank"}]}"#).unwrap();
        let r = f.look().clone();
        assert!(r.on && r.closed && r.pictures && r.watches(5) && r.forbids("com.example.bank") && !r.forbids("com.example.other"));
        fs::write(home.join("clips.json"), r#"{"on": true, "closed": false, "until": 9000}"#).unwrap();
        let r = f.look().clone();
        assert!(!r.closed && !r.watches(8999) && r.watches(9000));
        fs::write(home.join("clips.json"), r#"{"on": true, "until": -1}"#).unwrap();
        assert!(!f.look().watches(i64::MAX));
        // the open namespace's own history
        fs::create_dir_all(home.join("spaces/work")).unwrap();
        fs::write(home.join("namespaces.json"), r#"{"active": "work"}"#).unwrap();
        assert!(!f.look().on);
        fs::write(home.join("spaces/work/clips.json"), "not settings").unwrap();
        assert!(!f.look().on, "a broken file is off");
    }

    #[test]
    fn one_watcher_at_a_time() {
        let d = tempfile::tempdir().unwrap();
        let first = Turn::to_watch(d.path()).unwrap();
        assert!(Turn::to_watch(d.path()).is_none());
        drop(first);
        assert!(Turn::to_watch(d.path()).is_some());
        assert!(!helper_runs(d.path()));
        let helper = Turn::as_helper(d.path()).unwrap();
        assert!(helper_runs(d.path()));
        drop(helper);
        assert!(!helper_runs(d.path()));
    }

    #[test]
    fn it_starts_at_login_from_an_app_that_stays() {
        assert!(stays(Path::new("/Applications/Fusion.app/Contents/MacOS/fusion-desktop")));
        assert!(!stays(Path::new("/Volumes/Fusion/Fusion.app/Contents/MacOS/fusion-desktop")));
        assert!(!stays(Path::new("/private/var/folders/x/AppTranslocation/y/d/Fusion.app/Contents/MacOS/fusion-desktop")));
        assert!(!stays(Path::new("/Users/alex/fusion/target/debug/fusion-desktop")));
        assert_eq!(label(&[]), "local.fusion.clipboard");
        let env = vec![("FUSION_HOME".to_string(), "/Users/alex/a <test> & home".to_string())];
        let name = label(&env);
        assert!(name.starts_with("local.fusion.clipboard.") && name.len() == LABEL.len() + 9);
        let text = plist(Path::new("/A.app/Contents/MacOS/a"), &name, "com.example.app", &env, Path::new("/logs/clipboard.log"));
        assert!(text.contains("<string>/Users/alex/a &lt;test&gt; &amp; home</string>"), "{text}");
        assert!(text.contains("<string>/A.app/Contents/MacOS/a</string>\n\t\t<string>--clipboard</string>"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn whats_copied_is_handed_over_whole_and_a_failure_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("fusion");
        let got = d.path().join("got");
        let script = |body: &str| {
            fs::write(&exe, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let body = "copied ".repeat(100_000);
        let c =
            Copied { kind: "text", mime: "text/plain", app: "com.example.notes", app_name: "My Notes", looked: 42, body: body.as_bytes() };
        script(&format!("printf '%s|' \"$@\" > '{0}.args'; cat > '{0}'", got.display()));
        hand_over(&exe, &c, Duration::from_secs(20)).unwrap();
        assert_eq!(fs::read_to_string(&got).unwrap(), body);
        assert_eq!(fs::read_to_string(d.path().join("got.args")).unwrap(), "clips|take|text|text/plain|42|com.example.notes|My Notes|");
        script("cat > /dev/null; echo 'fusion clips: no key' >&2; exit 1");
        assert_eq!(hand_over(&exe, &c, Duration::from_secs(20)).unwrap_err(), "fusion clips: no key");
        script("exec sleep 30");
        let small = Copied { body: b"x", ..c };
        assert!(hand_over(&exe, &small, Duration::from_millis(200)).unwrap_err().contains("too long"));
    }
}
