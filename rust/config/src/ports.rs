//! pytts/ports.py: whether a port is free, who has it (a pytts web app, API or serve, or another
//! program), making room for a service (an earlier pytts web app is stopped; anything else is a clear
//! message), and services that stop when their supervisor is gone.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use socket2::{Domain, Socket, Type};

use crate::path::os_error;
use crate::{Env, PyError, Result};

/// Exit code of a service that couldn't listen (its port is taken): not worth restarting.
pub const IN_USE: i32 = 3;
/// Exit code of a service asked to restart (System > Restart): pytts serve starts it again at once.
pub const RESTART: i32 = 75;

/// The errno of "address already in use" here.
#[cfg(unix)]
pub const EADDRINUSE: i32 = nix::libc::EADDRINUSE;
#[cfg(not(unix))]
pub const EADDRINUSE: i32 = 10048;
#[cfg(unix)]
const EACCES: i32 = nix::libc::EACCES;
#[cfg(not(unix))]
const EACCES: i32 = 10013;

/// `free(host, port)`: could a server listen on host:port now (as aiohttp does: SO_REUSEADDR, so a
/// closing socket doesn't count)? OSError for anything but "taken" or "not allowed".
pub fn free(host: &str, port: i64) -> Result<bool> {
    let v6 = host.contains(':');
    let socket = Socket::new(
        if v6 { Domain::IPV6 } else { Domain::IPV4 },
        Type::STREAM,
        None,
    )
    .map_err(|e| os_error(&e, ""))
    .map_err(|e| PyError::new(e.kind, e.message.trim_end_matches(": ''").to_string()))?;
    let Ok(port) = u16::try_from(port) else {
        return Err(PyError::new(
            "OverflowError",
            "bind(): port must be 0-65535.",
        ));
    };
    socket
        .set_reuse_address(true)
        .map_err(|e| os_error(&e, ""))?;
    let addr = address(if host.is_empty() { "0.0.0.0" } else { host }, port, v6)?;
    match socket.bind(&addr.into()) {
        Ok(()) => Ok(true),
        Err(e) if matches!(e.raw_os_error(), Some(EADDRINUSE | EACCES)) => Ok(false),
        Err(e) => Err(plain_os_error(&e)),
    }
}

/// An OSError with no file name in it (`[Errno 99] Cannot assign requested address`).
fn plain_os_error(e: &std::io::Error) -> PyError {
    let mut err = os_error(e, "");
    err.message = err.message.trim_end_matches(": ''").to_string();
    err
}

/// The address `bind((host, port))` binds: an IP as it is, else the name's first address of the
/// socket's family (socket.gaierror when there is none).
fn address(host: &str, port: u16, v6: bool) -> Result<SocketAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    let not_found = || PyError::new("socket.gaierror", "[Errno -2] Name or service not known");
    let found = (host, port).to_socket_addrs().map_err(|_| not_found())?;
    found
        .into_iter()
        .find(|a| a.is_ipv6() == v6)
        .ok_or_else(not_found)
}

/// `_role(cmd)`: which part of pytts a command line runs (`ui`, `api`, `serve`, `watch`, `pytts` for
/// another command, '' when it isn't pytts). The program is found by its name now (`fusion`) or
/// before (`pytts`: brand::LEGACY_BINS).
pub fn role(cmd: &[String]) -> String {
    let basename = |a: &str| a.rsplit('/').next().unwrap_or(a).to_string();
    let ours = |a: &str| {
        let name = basename(a);
        name == crate::brand::BIN || crate::brand::LEGACY_BINS.contains(&name.as_str())
    };
    for (i, a) in cmd.iter().enumerate() {
        if (a == "pytts" && i > 0 && cmd[i - 1] == "-m") || (ours(a) && i <= 1) {
            let rest = cmd[i + 1..].iter().find(|x| !x.starts_with('-'));
            return match rest.map(String::as_str) {
                Some(r @ ("ui" | "api" | "serve" | "watch")) => r.to_string(),
                _ => "pytts".to_string(),
            };
        }
    }
    String::new()
}

/// The process listening on a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
    pub cmdline: String,
    /// Its pytts role ('' when it isn't pytts).
    pub pytts: String,
}

/// `holder(port)`: the process listening on this port, when this user can see it (pytts ones first).
pub fn holder(port: u16) -> Option<Holder> {
    let me = std::process::id();
    let all = listeners::get_all().ok()?;
    let mut pids: Vec<u32> = all
        .iter()
        .filter(|l| {
            l.protocol == listeners::Protocol::TCP
                && l.state == listeners::SocketState::Listen
                && l.socket.port() == port
                && l.process.pid != me
        })
        .map(|l| l.process.pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    if pids.is_empty() {
        return None;
    }
    let mut system = sysinfo::System::new().ok()?;
    let wanted: Vec<sysinfo::Pid> = pids.iter().map(|&p| sysinfo::Pid::from_u32(p)).collect();
    let refresh = sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always);
    system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&wanted), true, refresh);
    let mut found: Vec<(bool, u32, String, Vec<String>)> = pids
        .iter()
        .map(|&pid| {
            let p = system.process(sysinfo::Pid::from_u32(pid));
            let cmd: Vec<String> = p
                .map(|p| {
                    p.cmd()
                        .iter()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            let name = p
                .map(|p| p.name().to_string_lossy().into_owned())
                .unwrap_or_default();
            let ours = cmd
                .iter()
                .any(|c| c.contains("pytts") || c.contains(crate::brand::BIN));
            (!ours, pid, name, cmd)
        })
        .collect();
    found.sort_by_key(|(not_pytts, pid, _, _)| (*not_pytts, *pid));
    let (_, pid, name, cmd) = found.into_iter().next()?;
    Some(Holder {
        pid,
        name: psutil_name(name, &cmd),
        cmdline: cmd.join(" "),
        pytts: role(&cmd),
    })
}

/// `stuck_holder(port)`: the pytts API holding this port when it is stuck: none of its other ports
/// answers an HTTP request (a stop that never finished, left behind by an earlier pytts). None when the
/// port is free, held by something else, or held by a pytts that still works (that one is left alone).
pub fn stuck_holder(port: u16) -> Option<Holder> {
    let h = holder(port)?;
    if h.pytts != "api" {
        return None;
    }
    let all = listeners::get_all().ok()?;
    let mut others: Vec<u16> = all
        .iter()
        .filter(|l| {
            l.process.pid == h.pid
                && l.protocol == listeners::Protocol::TCP
                && l.state == listeners::SocketState::Listen
                && l.socket.port() != port
        })
        .map(|l| l.socket.port())
        .collect();
    others.sort_unstable();
    others.dedup();
    if others.iter().any(|&o| answers(o, Duration::from_secs(3))) {
        return None;
    }
    Some(h)
}

/// `answers(port)`: something on this local port answers an HTTP request (a stuck process may still
/// accept the connection).
pub fn answers(port: u16, timeout: Duration) -> bool {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    if s.write_all(b"GET /api/info HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut one = [0u8; 1];
    matches!(s.read(&mut one), Ok(n) if n > 0)
}

/// psutil's name: the kernel keeps 15 characters, so a longer program name comes from the command line.
fn psutil_name(name: String, cmd: &[String]) -> String {
    if name.chars().count() >= 15
        && let Some(first) = cmd.first()
    {
        let extended = first.rsplit('/').next().unwrap_or(first);
        if extended.starts_with(&name) {
            return extended.to_string();
        }
    }
    name
}

/// Whether the process is gone, reaping it when it is our child.
#[cfg(unix)]
fn gone(pid: nix::unistd::Pid) -> bool {
    use nix::errno::Errno;
    use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
    match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
        Ok(WaitStatus::StillAlive) => false,
        Ok(_) => true,
        Err(Errno::ECHILD) => matches!(nix::sys::signal::kill(pid, None), Err(Errno::ESRCH)),
        Err(_) => false,
    }
}

#[cfg(unix)]
fn wait_gone(pid: nix::unistd::Pid, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_micros(100);
    loop {
        if gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(40));
    }
}

/// `stop(pid)`: SIGTERM, then SIGKILL when it hasn't gone within `timeout`. True when it is gone (or was
/// already), false when it isn't ours to stop.
#[cfg(unix)]
pub fn stop(pid: u32, timeout: Duration) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::{Signal, kill};
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false; // psutil refuses pid 0: a signal there would reach the whole process group
    }
    let pid = nix::unistd::Pid::from_raw(raw);
    match kill(pid, Signal::SIGTERM) {
        Err(Errno::ESRCH) => return true,
        Err(_) => return false,
        Ok(()) => {}
    }
    if wait_gone(pid, timeout) {
        return true;
    }
    match kill(pid, Signal::SIGKILL) {
        Err(Errno::ESRCH) => true,
        Err(_) => false,
        Ok(()) => wait_gone(pid, Duration::from_secs(3)),
    }
}

/// Windows: psutil's terminate() there is TerminateProcess, which ends it at once (no wait needed).
#[cfg(not(unix))]
pub fn stop(pid: u32, _timeout: Duration) -> bool {
    crate::win::kill(pid)
}

/// `claim(host, port, what, other_port)`: make sure `what` can listen on host:port. An earlier pytts web
/// app there is stopped; anything else ends with SystemExit saying who has the port and what to do.
pub fn claim(host: &str, port: u16, what: &str, other_port: &str) -> Result<()> {
    if free(host, i64::from(port))? {
        return Ok(());
    }
    let h = holder(port);
    if let Some(h) = h.as_ref().filter(|h| h.pytts == "ui") {
        eprintln!(
            "fusion: an earlier Fusion web app (pid {}) still had port {port}: stopping it",
            h.pid
        );
        if stop(h.pid, Duration::from_secs(8)) {
            for _ in 0..40 {
                if free(host, i64::from(port))? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    if let Some(h) = h.as_ref().filter(|h| !h.pytts.is_empty()) {
        return Err(PyError::exit(format!(
            "fusion: port {port} ({what}) is taken by another Fusion (pid {}: Fusion {}). Stop that one first - \
             Ctrl-C where it runs, or kill {}; if it's the background service: fusion service uninstall - or use \
             another port ({other_port})",
            h.pid, h.pytts, h.pid
        )));
    }
    let who = match &h {
        Some(h) => format!(
            "{} (pid {})",
            if h.name.is_empty() {
                "a program"
            } else {
                &h.name
            },
            h.pid
        ),
        None => "another program".to_string(),
    };
    Err(PyError::exit(format!(
        "fusion: port {port} ({what}) is taken by {who}. Free it, or use another port ({other_port}); to see who \
         has it: lsof -nP -iTCP:{port} -sTCP:LISTEN"
    )))
}

/// `in_use(e)` for an OSError with this errno and text: the address was taken.
pub fn in_use(errno: Option<i64>, text: &str) -> bool {
    errno == Some(i64::from(EADDRINUSE)) || text.to_lowercase().contains("address already in use")
}

/// `in_use(e)` for an I/O error.
pub fn io_in_use(e: &std::io::Error) -> bool {
    in_use(e.raw_os_error().map(i64::from), &e.to_string())
}

/// `leave_with_parent(on_gone)`: started by a supervisor (PYTTS_SUPERVISOR is its pid: `pytts serve`
/// for its services, the desktop app for `pytts serve`), run `on_gone` when it is gone instead of
/// living on with the port. Nothing when there is no supervisor, or it isn't the parent.
#[cfg(unix)]
pub fn leave_with_parent(env: &Env, on_gone: impl FnOnce() + Send + 'static) {
    let Some(parent) = env
        .get("PYTTS_SUPERVISOR")
        .and_then(|p| p.trim().parse::<i32>().ok())
    else {
        return;
    };
    if parent == 0 || nix::unistd::getppid().as_raw() != parent {
        return;
    }
    let started = std::thread::Builder::new()
        .name("pytts-parent".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                if nix::unistd::getppid().as_raw() != parent {
                    on_gone();
                    return;
                }
            }
        });
    drop(started);
}

/// The same on Windows, where a process that ends leaves its children as they are: the supervisor is looked for
/// every 2 seconds, by its id and when it started (an id is given again to another process).
#[cfg(not(unix))]
pub fn leave_with_parent(env: &Env, on_gone: impl FnOnce() + Send + 'static) {
    let Some(parent) = env
        .get("PYTTS_SUPERVISOR")
        .and_then(|p| p.trim().parse::<u32>().ok())
        .filter(|p| *p > 1)
    else {
        return;
    };
    let Some(since) = started_at(parent) else {
        return;
    };
    let watching = std::thread::Builder::new()
        .name("pytts-parent".into())
        .spawn(move || {
            while started_at(parent) == Some(since) {
                std::thread::sleep(Duration::from_secs(2));
            }
            on_gone();
        });
    drop(watching);
}

/// When a process started, in seconds since 1970; None when there's no such process.
#[cfg(any(not(unix), test))]
fn started_at(pid: u32) -> Option<u64> {
    let mut system = sysinfo::System::new().ok()?;
    let pid = sysinfo::Pid::from_u32(pid);
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    system.process(pid).map(sysinfo::Process::start_time)
}

/// A process's resident set in bytes, as psutil's `Process(pid).memory_info().rss` (Linux's VmRSS,
/// macOS's resident size, Windows's working set); None when it is gone.
pub fn rss(pid: u32) -> Option<u64> {
    let mut system = sysinfo::System::new().ok()?;
    let pid = sysinfo::Pid::from_u32(pid);
    let refresh = sysinfo::ProcessRefreshKind::nothing().with_memory();
    system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&[pid]), true, refresh);
    system.process(pid).map(sysinfo::Process::memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_known_by_when_it_started() {
        let me = started_at(std::process::id());
        assert!(me.is_some_and(|t| t > 1_600_000_000));
        assert_eq!(started_at(std::process::id()), me);
        assert_eq!(started_at(u32::MAX - 1), None);
    }

    #[test]
    fn this_process_has_a_resident_set() {
        assert!(rss(std::process::id()).is_some_and(|bytes| bytes > 1_000_000));
    }

    fn cmd(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn roles_and_ports() {
        assert_eq!(
            role(&cmd(&["python3", "-m", "pytts", "--debug", "watch"])),
            "watch"
        );
        assert_eq!(role(&cmd(&["/usr/local/bin/pytts", "api"])), "api");
        assert_eq!(
            role(&cmd(&["rust/app/target/release/fusion", "serve"])),
            "serve"
        );
        assert_eq!(role(&cmd(&["fusion", "--debug", "ui"])), "ui");
        assert_eq!(role(&cmd(&["fusion", "search", "x"])), "pytts");
        assert_eq!(role(&cmd(&["x", "y", "pytts", "ui"])), "");
        assert_eq!(role(&cmd(&["pytts", "UI"])), "pytts");
        assert!(
            in_use(Some(i64::from(EADDRINUSE)), "") && in_use(Some(2), "Address already in use")
        );
        assert!(!in_use(Some(13), "Permission denied"));
        assert_eq!(free("127.0.0.1", 70_000).unwrap_err().kind, "OverflowError");
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        assert!(!free("127.0.0.1", i64::from(port)).unwrap());
        assert_eq!(holder(port), None); // this process: never its own holder
        assert!(stop(i32::MAX as u32, Duration::from_secs(1)));
    }
}
