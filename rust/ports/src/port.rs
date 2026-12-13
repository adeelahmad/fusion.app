//! The Rust port of `rust/tools/ports_probe.py`: the probe's scenes (a port this process listens on,
//! child processes that listen with a pytts command line or another one) over fusion-config's port of
//! pytts/ports.py (rust/config/src/ports.rs). SystemExit crosses as the probe's PortsExit.

#![forbid(unsafe_code)]

use std::process::{Child, Command, Stdio};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use fusion_config::ports as p;
use pycompat::str_repr;
use serde_json::json;
use socket2::{Domain, Socket, Type};

const HOSTS: [&str; 6] = ["", "127.0.0.1", "0.0.0.0", "localhost", "::1", "::"];
const LOW: i64 = 18900;
const HIGH: i64 = 18999;
/// The child's program: listen on 127.0.0.1:<last argument> until the parent is gone.
const CHILD: &str = "import os, socket, sys, time\n\
s = socket.socket()\n\
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\n\
s.bind(('127.0.0.1', int(sys.argv[-1])))\n\
s.listen()\n\
parent = os.getppid()\n\
while os.getppid() == parent:\n    time.sleep(0.2)\n";

static HELD: LazyLock<Mutex<Vec<(i64, Socket)>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static CHILDREN: LazyLock<Mutex<Vec<(String, Child)>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn guard_port(port: i64) -> Result<u16, String> {
    match u16::try_from(port) {
        Ok(p) if (LOW..=HIGH).contains(&port) => Ok(p),
        _ => Err(format!("ValueError: the probe uses ports {LOW}-{HIGH}")),
    }
}

fn guard_host(host: &str) -> Result<&str, String> {
    if HOSTS.contains(&host) {
        return Ok(host);
    }
    let hosts: Vec<String> = HOSTS.iter().map(|h| str_repr(h)).collect();
    Err(format!(
        "ValueError: the probe uses the hosts {}",
        hosts.join(", ")
    ))
}

fn err(e: fusion_config::PyError) -> String {
    let kind = if e.kind == "SystemExit" {
        "ports_probe.PortsExit"
    } else {
        e.kind
    };
    format!("{kind}: {}", e.message)
}

/// The text with each child's pid written as `<its name>`.
fn named(text: &str) -> String {
    let mut out = text.to_string();
    for (name, child) in lock(&CHILDREN).iter() {
        out = out
            .replace(&format!("pid {}", child.id()), &format!("pid <{name}>"))
            .replace(&format!("kill {}", child.id()), &format!("kill <{name}>"));
    }
    out
}

/// Port of `constants` (`rust/tools/ports_probe.py:62`).
pub fn constants() -> Result<Vec<i64>, String> {
    Ok(vec![i64::from(p::IN_USE), i64::from(p::RESTART)])
}

/// Port of `role` (`rust/tools/ports_probe.py:66`).
pub fn role(cmd: Vec<String>) -> Result<String, String> {
    Ok(p::role(&cmd))
}

/// Port of `free` (`rust/tools/ports_probe.py:70`).
pub fn free(host: String, port: i64) -> Result<bool, String> {
    p::free(guard_host(&host)?, port).map_err(err)
}

/// Port of `occupy` (`rust/tools/ports_probe.py:74`): this process listens on 127.0.0.1:port.
pub fn occupy(port: i64) -> Result<bool, String> {
    let number = guard_port(port)?;
    let mut held = lock(&HELD);
    if held.iter().any(|(p, _)| *p == port) {
        return Ok(true);
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], number));
    let listening = Socket::new(Domain::IPV4, Type::STREAM, None).and_then(|s| {
        s.bind(&addr.into())
            .and_then(|()| s.listen(128))
            .map(|()| s)
    });
    match listening {
        Ok(s) => {
            held.push((port, s));
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

/// Port of `release` (`rust/tools/ports_probe.py:91`).
pub fn release(port: i64) -> Result<bool, String> {
    guard_port(port)?;
    let mut held = lock(&HELD);
    match held.iter().position(|(p, _)| *p == port) {
        Some(i) => {
            held.remove(i);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Port of `spawn` (`rust/tools/ports_probe.py:99`): a child listening on 127.0.0.1:port whose command
/// line runs `pytts <pytts_role>` ('' for another program); true once it listens.
pub fn spawn(name: String, pytts_role: String, port: i64) -> Result<bool, String> {
    guard_port(port)?;
    {
        let mut children = lock(&CHILDREN);
        if let Some((_, child)) = children.iter_mut().find(|(n, _)| *n == name)
            && matches!(child.try_wait(), Ok(None))
        {
            return Err(format!("ValueError: child {name} is running"));
        }
        let mut args = vec!["-c".to_string(), CHILD.to_string()];
        if pytts_role.is_empty() {
            args.push("other".into());
        } else {
            args.extend(["-m".to_string(), "pytts".to_string(), pytts_role]);
        }
        args.push(port.to_string());
        let child = Command::new("python3")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| err(fusion_config::path::os_error(&e, "python3")))?;
        match children.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = child,
            None => children.push((name.clone(), child)),
        }
    }
    for _ in 0..200 {
        if !p::free("127.0.0.1", port).map_err(err)? {
            return Ok(true);
        }
        let mut children = lock(&CHILDREN);
        if let Some((_, child)) = children.iter_mut().find(|(n, _)| *n == name)
            && !matches!(child.try_wait(), Ok(None))
        {
            return Ok(false);
        }
        drop(children);
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(false)
}

/// Port of `holder` (`rust/tools/ports_probe.py:116`): the holder, its pid as the child it is.
pub fn holder(port: i64) -> Result<Option<serde_json::Value>, String> {
    let Some(h) = p::holder(guard_port(port)?) else {
        return Ok(None);
    };
    let child = lock(&CHILDREN)
        .iter()
        .find(|(_, c)| c.id() == h.pid)
        .map(|(n, _)| n.clone());
    Ok(Some(
        json!({"child": child, "name": h.name, "cmdline": h.cmdline, "pytts": h.pytts}),
    ))
}

/// Port of `claim` (`rust/tools/ports_probe.py:124`).
pub fn claim(host: String, port: i64, what: String, other_port: String) -> Result<(), String> {
    let host = guard_host(&host)?;
    let port = guard_port(port)?;
    p::claim(host, port, &what, &other_port).map_err(|e| named(&err(e)))
}

/// Port of `stop_child` (`rust/tools/ports_probe.py:131`).
pub fn stop_child(name: String) -> Result<bool, String> {
    let mut children = lock(&CHILDREN);
    let Some(i) = children.iter().position(|(n, _)| *n == name) else {
        return Err(format!("KeyError: {}", str_repr(&name)));
    };
    let (_, child) = children.remove(i);
    drop(children);
    Ok(p::stop(child.id(), Duration::from_secs(8)))
}

/// Port of `stop_missing` (`rust/tools/ports_probe.py:135`): stop() of a process that doesn't exist.
pub fn stop_missing() -> Result<bool, String> {
    Ok(p::stop(i32::MAX.unsigned_abs(), Duration::from_secs(8)))
}

/// Port of `in_use_os` (`rust/tools/ports_probe.py:140`).
pub fn in_use_os(err: i64, text: String) -> Result<bool, String> {
    Ok(p::in_use(Some(err), &text))
}

/// Port of `in_use_other` (`rust/tools/ports_probe.py:144`): not an OSError, so never.
pub fn in_use_other(text: String) -> Result<bool, String> {
    let _ = text;
    Ok(false)
}

/// Port of `eaddrinuse` (`rust/tools/ports_probe.py:148`).
pub fn eaddrinuse() -> Result<i64, String> {
    Ok(i64::from(p::EADDRINUSE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_keeps_to_its_ports_and_hosts() {
        assert!(
            free("example.org".into(), LOW)
                .unwrap_err()
                .starts_with("ValueError")
        );
        assert!(occupy(20000).unwrap_err().starts_with("ValueError"));
        assert_eq!(role(vec!["pytts".into(), "ui".into()]).unwrap(), "ui");
        assert!(
            stop_child("nobody".into())
                .unwrap_err()
                .starts_with("KeyError")
        );
        assert_eq!(constants().unwrap(), vec![3, 75]);
    }
}
