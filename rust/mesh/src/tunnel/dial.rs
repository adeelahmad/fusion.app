//! Reaching a peer at its mesh address from inside Fusion (ADR-102), with no TUN device or root: [`dial`] gives a
//! loopback TCP stream whose other end the tunnel's userspace stack carries to `vpn:port` through the mesh. The
//! nodes link uses it to reach a node at its mesh address; [`hint`] tells the tunnel where a peer is on the
//! underlay (the nodes link knows a node's private address before the mesh does).

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// A connection asked for, handed to the tunnel's thread.
pub(super) struct Dial {
    pub stream: TcpStream,
    pub to: Ipv4Addr,
    pub port: u16,
    pub opened: Sender<io::Result<()>>,
}

static RUNNING: AtomicBool = AtomicBool::new(false);

fn queue() -> &'static Mutex<(Sender<Dial>, Receiver<Dial>)> {
    static Q: OnceLock<Mutex<(Sender<Dial>, Receiver<Dial>)>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(mpsc::channel()))
}

fn hints() -> &'static Mutex<HashMap<Ipv4Addr, Vec<SocketAddr>>> {
    static H: OnceLock<Mutex<HashMap<Ipv4Addr, Vec<SocketAddr>>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The mesh's network and this machine's address on it while the tunnel runs.
static ON: Mutex<Option<(Ipv4Addr, u8, Ipv4Addr)>> = Mutex::new(None);

pub(super) fn running(on: bool) {
    RUNNING.store(on, Ordering::SeqCst);
    if !on {
        if let Ok(mut n) = ON.lock() {
            *n = None;
        }
        // callers waiting on a tunnel that stopped hear so
        drop(take());
    }
}

pub(super) fn network(net: Ipv4Addr, bits: u8, me: Ipv4Addr) {
    if let Ok(mut n) = ON.lock() {
        *n = Some((net, bits, me));
    }
}

/// The mesh's network (address, prefix length) and this machine's mesh address while the tunnel runs.
pub fn on() -> Option<(Ipv4Addr, u8, Ipv4Addr)> {
    if !is_running() {
        return None;
    }
    ON.lock().ok().and_then(|n| *n)
}

/// Whether `ip` is another machine on the mesh this tunnel is running (so [`dial`] can reach it).
pub fn reaches(ip: Ipv4Addr) -> bool {
    on().is_some_and(|(net, bits, me)| {
        let mask = if bits == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(bits.min(32)))
        };
        ip != me && u32::from(ip) & mask == u32::from(net) & mask
    })
}

/// Whether the tunnel runs in this process (so [`dial`] can work).
pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// The connections asked for since the last turn.
pub(super) fn take() -> Vec<Dial> {
    queue()
        .lock()
        .map(|q| q.1.try_iter().collect())
        .unwrap_or_default()
}

/// Where `vpn` may be reached on the underlay (kept until replaced; an empty list forgets it).
pub fn hint(vpn: Ipv4Addr, at: Vec<SocketAddr>) {
    if let Ok(mut h) = hints().lock() {
        if at.is_empty() {
            h.remove(&vpn);
        } else {
            h.insert(vpn, at);
        }
    }
}

pub(super) fn hints_for(vpn: Ipv4Addr) -> Vec<SocketAddr> {
    hints()
        .lock()
        .ok()
        .and_then(|h| h.get(&vpn).cloned())
        .unwrap_or_default()
}

/// A TCP connection to `vpn:port` through the mesh, as a loopback stream; fails when the tunnel isn't running, the
/// peer can't be reached within `timeout`, or refuses.
pub fn dial(vpn: Ipv4Addr, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    if !is_running() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "the mesh's tunnel isn't running on this machine",
        ));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let ours = TcpStream::connect(listener.local_addr()?)?;
    let (theirs, from) = listener.accept()?;
    // only our own connection is taken
    if from != ours.local_addr()? {
        return Err(io::Error::other(
            "an unexpected connection reached the dial socket",
        ));
    }
    let (opened, heard) = mpsc::channel();
    queue()
        .lock()
        .map_err(|_| io::Error::other("the mesh's dial queue is broken"))?
        .0
        .send(Dial {
            stream: theirs,
            to: vpn,
            port,
            opened,
        })
        .map_err(|_| io::Error::other("the mesh's tunnel stopped"))?;
    match heard.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(ours),
        Ok(Err(e)) => Err(io::Error::new(
            e.kind(),
            format!("{vpn}:{port} over the mesh: {e}"),
        )),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{vpn}:{port} didn't answer over the mesh"),
        )),
    }
}
