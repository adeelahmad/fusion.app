//! The cloudflared program, for either tunnel. It runs under a watchdog that ends it when pytts ends, however
//! pytts ends (Unix: a shell beside it checks on pytts every second; the two are one process group, stopped
//! together. Windows: a job object that ends what's in it when pytts's handle to it closes, as it does when pytts
//! ends, even when it's killed), and its log (stderr) says what happens: a quick tunnel's address, connections
//! registered and lost, errors. Its stdin and stdout are closed: it needs neither.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStderr, Command};
use tokio_util::sync::CancellationToken;

use crate::named::Ended;

/// The watchdog, `sh -c WATCH sh <pid to watch> <program> <arguments>...`: the program in the background, asked
/// to end once the watched process is gone or the watchdog is asked to (SIGTERM, passed on once); the shell ends
/// with it.
pub const WATCH: &str = r#"p=$1; shift; "$@" & c=$!; trap 'kill "$c" 2>/dev/null; wait "$c"; exit' TERM; while kill -0 "$p" 2>/dev/null && kill -0 "$c" 2>/dev/null; do sleep 1; done; kill "$c" 2>/dev/null; wait "$c""#;

/// How long cloudflared has to end after it's asked to (it closes its connections to the edge first).
const GRACE: Duration = Duration::from_secs(5);

/// A cloudflared running.
pub struct Running {
    child: Child,
    lines: Lines<BufReader<ChildStderr>>,
    /// The process group (the watchdog's pid): ended with it when this is dropped while it still runs.
    group: Option<i32>,
}

/// Start `program args` (with these environment variables), to end when the process `watch` ends.
pub fn start(
    program: &Path,
    args: &[String],
    vars: &[(&str, String)],
    watch: u32,
) -> Result<Running, String> {
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("/bin/sh");
        c.arg("-c")
            .arg(WATCH)
            .arg("sh")
            .arg(watch.to_string())
            .arg(program)
            .args(args);
        c.process_group(0);
        c
    };
    #[cfg(not(unix))]
    let mut cmd = {
        let _ = watch;
        let mut c = Command::new(program);
        c.args(args);
        c
    };
    for (k, v) in vars {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cloudflared didn't start: {e}"))?;
    #[cfg(windows)]
    ends_with_this_process(&child);
    let Some(stderr) = child.stderr.take() else {
        return Err("cloudflared's log can't be read".into());
    };
    let group = if cfg!(unix) {
        child.id().and_then(|id| i32::try_from(id).ok())
    } else {
        None
    };
    Ok(Running {
        child,
        lines: BufReader::new(stderr).lines(),
        group,
    })
}

/// The whole group killed (whatever is left of it).
#[cfg(unix)]
fn kill_group(group: i32) {
    use nix::sys::signal::{Signal, killpg};
    let _ = killpg(nix::unistd::Pid::from_raw(group), Signal::SIGKILL);
}

/// The watchdog asked to end (it asks cloudflared once and waits for it).
#[cfg(unix)]
fn ask_to_end(pid: i32) {
    use nix::sys::signal::{Signal, kill};
    let _ = kill(nix::unistd::Pid::from_raw(pid), Signal::SIGTERM);
}

/// cloudflared put in this process's job object (made once, its handle never closed: Windows closes it when
/// this process ends, however, and ends everything in it then).
#[cfg(windows)]
#[expect(unsafe_code, reason = "job objects are only in kernel32's C API")]
fn ends_with_this_process(child: &Child) {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    // (the handle as a number: a raw pointer can't be kept in a static)
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        // SAFETY: CreateJobObjectW with no security attributes and no name makes a new, unnamed job object;
        // a null result (failure) is checked before use.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return 0;
        }
        // SAFETY: an all-zero JOBOBJECT_EXTENDED_LIMIT_INFORMATION is a valid value (no limits); only its
        // flags are set, and the call reads exactly size_of of it from a pointer to a live local.
        let set = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .unwrap_or(0),
            )
        };
        if set == 0 { 0 } else { job as usize }
    });
    if job == 0 {
        return;
    }
    if let Some(process) = child.raw_handle() {
        // SAFETY: `job` is the job object made above (never closed while this process runs) and `process` is the
        // live child's own handle, owned by `child`, which outlives this call.
        unsafe {
            AssignProcessToJobObject(
                job as windows_sys::Win32::Foundation::HANDLE,
                process.cast(),
            );
        }
    }
}

#[cfg(not(unix))]
fn kill_group(_group: i32) {}

#[cfg(not(unix))]
fn ask_to_end(_pid: i32) {}

impl Running {
    /// The watchdog's pid (Unix; it leads the group), else cloudflared's.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The next line of its log; None once it has closed its log (it has ended).
    pub async fn line(&mut self) -> Option<String> {
        self.lines.next_line().await.ok().flatten()
    }

    /// How it ended (after its log closed).
    pub async fn ended(&mut self) -> String {
        let status = match tokio::time::timeout(GRACE, self.child.wait()).await {
            Ok(Ok(s)) => s.to_string(),
            Ok(Err(e)) => e.to_string(),
            Err(_) => {
                self.stop_now().await;
                "it stopped answering".into()
            }
        };
        self.group = None;
        status
    }

    async fn stop_now(&mut self) {
        match self.group {
            Some(g) => kill_group(g),
            None => {
                let _ = self.child.start_kill();
            }
        }
        let _ = self.child.wait().await;
    }

    /// Stop it: asked to end (it tells the edge it's going), made to after a few seconds.
    pub async fn stop(mut self) {
        match self.group {
            Some(g) => ask_to_end(g),
            None => {
                let _ = self.child.start_kill();
            }
        }
        if tokio::time::timeout(GRACE, self.child.wait())
            .await
            .is_err()
        {
            self.stop_now().await;
        } else if let Some(g) = self.group {
            // the watchdog has ended after cloudflared; anything left in its group goes too
            kill_group(g);
        }
        self.group = None;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // dropped while it runs (its task ended with the program): the whole group goes
        if let Some(g) = self.group
            && matches!(self.child.try_wait(), Ok(None))
        {
            kill_group(g);
        }
    }
}

/// The `key=value` of a log line (a quoted value without its quotes).
pub fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = line[from..].find(key) {
        let at = from + i;
        let after = &line[at + key.len()..];
        let starts = at == 0 || line[..at].ends_with(' ');
        if starts && let Some(v) = after.strip_prefix('=') {
            if let Some(q) = v.strip_prefix('"') {
                return Some(q.find('"').map_or(q, |e| &q[..e]));
            }
            return Some(v.split_whitespace().next().unwrap_or(""));
        }
        from = at + key.len();
    }
    None
}

/// A quick tunnel's address in a log line (`https://<words>.trycloudflare.com`).
pub fn quick_url(line: &str) -> Option<String> {
    let i = line.find("https://")?;
    let rest = &line[i..];
    let end = rest[8..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        .map_or(rest.len(), |e| e + 8);
    let url = &rest[..end];
    (url.len() > "https://.trycloudflare.com".len() && url.ends_with(".trycloudflare.com"))
        .then(|| url.to_string())
}

/// What a log line says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// Connection n is registered, at this edge location.
    Up(u8, String),
    /// Connection n is down, for this reason.
    Down(u8, String),
    /// An error (the last one is why it stopped, when it stops).
    Error(String),
    Other,
}

/// What a cloudflared log line says.
pub fn read(line: &str) -> Said {
    let index = field(line, "connIndex")
        .and_then(|n| n.parse::<u8>().ok())
        .unwrap_or(0);
    if line.contains("Registered tunnel connection") {
        return Said::Up(index, field(line, "location").unwrap_or("").to_string());
    }
    if line.contains("Unregistered tunnel connection")
        || line.contains("Connection terminated")
        || line.contains("Serve tunnel error")
    {
        return Said::Down(
            index,
            field(line, "error")
                .unwrap_or("the connection closed")
                .to_string(),
        );
    }
    if let Some((_, after)) = line.split_once(" ERR ") {
        return Said::Error(match field(line, "error") {
            Some(e) => format!(
                "{}: {e}",
                after.split(" error=").next().unwrap_or(after).trim()
            ),
            None => after.trim().to_string(),
        });
    }
    Said::Other
}

/// Its last error says the edge won't take the tunnel's token (set the tunnel up again).
pub fn refused(why: &str) -> bool {
    [
        "Unauthorized",
        "Invalid tunnel secret",
        "not found",
        "token is not valid",
    ]
    .iter()
    .any(|w| why.contains(w))
}

/// Follow a cloudflared until `stop` (then stopped) or until it ends by itself (why, from its last error).
pub async fn follow(
    mut cf: Running,
    stop: &CancellationToken,
    mut on: impl FnMut(&str, Said),
) -> Ended {
    let mut last_error = String::new();
    loop {
        tokio::select! {
            () = stop.cancelled() => {
                cf.stop().await;
                return Ended::Stopped;
            }
            line = cf.line() => match line {
                Some(line) => {
                    let said = read(&line);
                    if let Said::Error(e) = &said {
                        last_error.clone_from(e);
                    }
                    on(&line, said);
                }
                None => break,
            }
        }
    }
    let status = cf.ended().await;
    if stop.is_cancelled() {
        return Ended::Stopped;
    }
    let why = if last_error.is_empty() {
        format!("cloudflared stopped ({status})")
    } else {
        last_error
    };
    if refused(&why) {
        Ended::Refused(why)
    } else {
        Ended::Failed(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_log_is_read() {
        let up = "2026-12-02T01:00:00Z INF Registered tunnel connection connIndex=1 connection=5c1e event=0 \
                  ip=198.41.192.7 location=mel01 protocol=quic";
        assert_eq!(read(up), Said::Up(1, "mel01".into()));
        let down = r#"2026-12-02T01:00:00Z ERR Serve tunnel error error="timeout: no recent network activity" connIndex=0 event=0"#;
        assert_eq!(
            read(down),
            Said::Down(0, "timeout: no recent network activity".into())
        );
        let fatal = r#"2026-12-02T01:00:00Z ERR Couldn't start tunnel error="Unauthorized: Invalid tunnel secret""#;
        assert_eq!(
            read(fatal),
            Said::Error("Couldn't start tunnel: Unauthorized: Invalid tunnel secret".into())
        );
        assert!(refused(
            "Couldn't start tunnel: Unauthorized: Invalid tunnel secret"
        ));
        assert!(!refused("connection lost"));
        assert_eq!(
            read("2026-12-02T01:00:00Z INF Starting tunnel tunnelID=abc"),
            Said::Other
        );
        assert_eq!(field("a=1 xa=2 b=\"x y\"", "a"), Some("1"));
        assert_eq!(field("xa=2 b=\"x y\"", "a"), None);
        assert_eq!(field("b=\"x y\" c=3", "b"), Some("x y"));
        let banner = "2026-12-02T01:00:00Z INF |  https://seven-blue-words-here.trycloudflare.com                 |";
        assert_eq!(
            quick_url(banner).as_deref(),
            Some("https://seven-blue-words-here.trycloudflare.com")
        );
        assert_eq!(
            quick_url("see https://www.cloudflare.com/website-terms/"),
            None
        );
        assert_eq!(quick_url("https://.trycloudflare.com"), None);
    }
}
