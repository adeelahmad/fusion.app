//! The mesh's tunnel (ADR-080, part 2): this machine as a Nebula host inside the binary, so phones and laptops
//! running stock Nebula (Mobile Nebula, `nebula`) reach Fusion at its mesh address with nothing else installed.
//!
//! Ported from slackhq/nebula v1.12 (MIT), as a responder and lighthouse:
//! - **handshakes** (`handshake/machine.go`): a device's Noise IX first message is read, its certificate rebuilt
//!   from the handshake (`cert.Recombine`) and checked against the mesh's CA (the same version), its life and the
//!   blocklist; the answer carries this machine's certificate in the device's version. A retransmitted first
//!   message gets the same answer again.
//! - **packets** (`outside.go`): sealed with the split keys, the header as associated data and the counter as the
//!   nonce, behind an 8192-counter replay window; tests are answered, closes honoured, and an unknown index gets a
//!   `RecvError` so the device handshakes again.
//! - **lighthouse** (`lighthouse.go`): devices' reported addresses are kept with the address each was seen at;
//!   a host query is answered with them, and the queried device is told to punch towards the asker.
//! - **Fusion at its address** (`netstack.rs`): IPv4 from a device (its source must be its certificate's address)
//!   goes to a userspace TCP/IP stack that answers pings and carries TCP on the served ports to loopback.
//!
//! Not yet: this machine starting handshakes (to other Fusion machines), relaying, IPv6 inside the mesh. Devices
//! still reach each other directly, with the lighthouse's help.

pub mod crypto;
pub mod netstack;
pub mod wire;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::cert::{Certificate, Prefix, Version};
use crate::mesh::{self, THIS};
use crypto::{Cipher, Sealer, Window};
use wire::{Header, Meta, Payload};

/// A tunnel left idle this long is forgotten (devices test theirs every few seconds while in use).
const IDLE: Duration = Duration::from_secs(10 * 60);
/// How often `mesh.json` is looked at for changes (devices added, revoked, certificates renewed, turned off).
const RELOAD: Duration = Duration::from_secs(5);
/// Addresses a device may report.
const MAX_REPORTED: usize = 16;

/// What the tunnel works with, read from `mesh.json` and the secret store.
pub struct Config {
    pub private_key: [u8; 32],
    /// This machine's certificates by version.
    pub mine: Vec<Certificate>,
    pub cas: Vec<Certificate>,
    pub blocklist: Vec<String>,
    pub address: Ipv4Addr,
    pub network: Prefix,
    pub port: u16,
    pub cipher: Cipher,
}

impl Config {
    /// `None` while the mesh is off (or has never been on).
    pub fn load(home: &Path) -> mesh::Done<Option<Config>> {
        let s = mesh::load(home)?;
        if !s.settings.enabled {
            return Ok(None);
        }
        let Some(ca) = s.ca.as_ref() else {
            return Ok(None);
        };
        let this = s.device(THIS)?;
        let Some(key) = mesh::this_private_key(home)? else {
            return Err(mesh::Problem::server("this machine's mesh key is missing"));
        };
        let (private_key, public) = mesh::host_key_from_pem(&key)?;
        let mine = Certificate::from_pem_all(&this.certs.pem())?;
        if mine.iter().any(|c| c.public_key != public) {
            return Err(mesh::Problem::server(
                "this machine's mesh certificate doesn't match its key",
            ));
        }
        let address = match this.address.parse::<Ipv4Addr>() {
            Ok(a) => a,
            Err(_) => return Err(mesh::Problem::server("this machine's mesh address is bad")),
        };
        Ok(Some(Config {
            private_key,
            mine,
            cas: Certificate::from_pem_all(&ca.certs.pem())?,
            blocklist: s.blocklist(),
            address,
            network: s.network()?,
            port: s.settings.port,
            cipher: Cipher::Aes,
        }))
    }

    fn mine(&self, v: Version) -> Option<&Certificate> {
        self.mine.iter().find(|c| c.version == v)
    }

    /// `pki.go`'s checks on a peer's certificate: signed by the mesh's CA of its version, alive, not a CA, not
    /// blocked, and holding an IPv4 address inside the mesh that isn't this machine's.
    pub fn verify(&self, c: &Certificate, now: i64) -> Result<Ipv4Addr, String> {
        if c.details.is_ca {
            return Err("a CA certificate can't join".into());
        }
        if c.expired(now) {
            return Err("the certificate has expired or isn't valid yet".into());
        }
        let ca = self
            .cas
            .iter()
            .find(|ca| {
                ca.version == c.version && ca.fingerprint().is_ok_and(|f| f == c.details.issuer)
            })
            .ok_or("the certificate wasn't signed by this mesh's CA")?;
        if ca.expired(now) {
            return Err("the mesh's CA has expired".into());
        }
        if !c.check_signature(&ca.public_key) {
            return Err("the certificate's signature is bad".into());
        }
        let f = c.fingerprint().map_err(|e| e.to_string())?;
        if self.blocklist.contains(&f) {
            return Err("the certificate was revoked".into());
        }
        let IpAddr::V4(a) = c
            .details
            .networks
            .first()
            .ok_or("the certificate has no address")?
            .addr
        else {
            return Err("only IPv4 mesh addresses are served".into());
        };
        let host = Prefix {
            addr: IpAddr::V4(a),
            bits: 32,
        };
        if !self.network.contains(&host) {
            return Err(format!("{a} isn't in the mesh's network"));
        }
        if a == self.address {
            return Err(format!("{a} is this machine's address"));
        }
        Ok(a)
    }
}

/// A device with a tunnel to this machine.
struct Host {
    name: String,
    vpn: Ipv4Addr,
    addr: SocketAddr,
    remote_index: u32,
    version: Version,
    fingerprint: String,
    not_after: i64,
    send: Sealer,
    receive: Sealer,
    counter: u64,
    window: Window,
    last: Instant,
    since: i64,
    /// The device's first message and the answer, to answer a retransmit the same way.
    first: Vec<u8>,
    answer: Vec<u8>,
}

/// What the tunnel is doing, for `GET /api/mesh`.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub state: String,
    pub message: String,
    pub port: u16,
    pub address: String,
    pub served_ports: Vec<u16>,
    pub peers: Vec<Value>,
}

fn status_cell() -> &'static Mutex<Status> {
    static S: OnceLock<Mutex<Status>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Status {
            state: "stopped".into(),
            message: "The tunnel isn't running in this process.".into(),
            ..Status::default()
        })
    })
}

fn set_status(f: impl FnOnce(&mut Status)) {
    if let Ok(mut s) = status_cell().lock() {
        f(&mut s);
    }
}

/// The tunnel's state as JSON.
pub fn status() -> Value {
    let s = status_cell().lock().map(|s| s.clone()).unwrap_or_default();
    json!({
        "state": s.state,
        "message": s.message,
        "port": s.port,
        "address": s.address,
        "served_ports": s.served_ports,
        "peers": s.peers,
    })
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// This machine on the mesh: the UDP socket, the tunnels and Fusion's address.
pub struct Node {
    socket: UdpSocket,
    cfg: Config,
    hosts: HashMap<u32, Host>,
    by_vpn: HashMap<Ipv4Addr, u32>,
    reported: HashMap<Ipv4Addr, Vec<SocketAddr>>,
    stack: netstack::Stack,
}

impl Node {
    /// Binds `cfg.port` (0: any) on every IPv4 address.
    pub fn bind(cfg: Config, served: Vec<u16>) -> std::io::Result<Node> {
        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, cfg.port)))?;
        let stack = netstack::Stack::new(cfg.address, cfg.network.bits, served);
        Ok(Node {
            socket,
            cfg,
            hosts: HashMap::new(),
            by_vpn: HashMap::new(),
            reported: HashMap::new(),
            stack,
        })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// New settings from `mesh.json` (same port): revoked or expired devices lose their tunnels at once.
    pub fn reconfigure(&mut self, cfg: Config) {
        self.cfg = cfg;
        let now = unix_now();
        let gone: Vec<u32> = self
            .hosts
            .iter()
            .filter(|(_, h)| self.cfg.blocklist.contains(&h.fingerprint) || h.not_after < now)
            .map(|(i, _)| *i)
            .collect();
        for i in gone {
            self.send_to_host(i, wire::CLOSE_TUNNEL, 0, &[]);
            self.drop_host(i);
        }
    }

    /// One turn: wait up to `wait` for a packet, handle it, run Fusion's address, forget idle tunnels.
    pub fn turn(&mut self, wait: Duration) {
        let mut buf = vec![0u8; 9001];
        let wait = if self.stack.busy() {
            wait.min(Duration::from_millis(5))
        } else {
            wait
        };
        let _ = self
            .socket
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        // everything waiting, then the stack
        let mut first = true;
        while let Ok((n, from)) = self.socket.recv_from(&mut buf) {
            self.handle(&buf[..n], from);
            if first {
                first = false;
                let _ = self.socket.set_nonblocking(true);
            }
        }
        let _ = self.socket.set_nonblocking(false);
        for packet in self.stack.poll() {
            self.send_out(&packet);
        }
        let idle: Vec<u32> = self
            .hosts
            .iter()
            .filter(|(_, h)| h.last.elapsed() > IDLE)
            .map(|(i, _)| *i)
            .collect();
        for i in idle {
            self.drop_host(i);
        }
        self.publish();
    }

    fn publish(&self) {
        let peers: Vec<Value> = self
            .hosts
            .values()
            .map(|h| {
                json!({
                    "name": h.name,
                    "address": h.vpn.to_string(),
                    "seen_at": h.addr.to_string(),
                    "since": h.since,
                    "version": match h.version { Version::V1 => 1, Version::V2 => 2 },
                })
            })
            .collect();
        set_status(|s| s.peers = peers);
    }

    fn drop_host(&mut self, index: u32) {
        if let Some(h) = self.hosts.remove(&index)
            && self.by_vpn.get(&h.vpn) == Some(&index)
        {
            self.by_vpn.remove(&h.vpn);
            self.reported.remove(&h.vpn);
        }
    }

    /// A UDP datagram from `from`.
    pub fn handle(&mut self, packet: &[u8], from: SocketAddr) {
        // hole punches are 0 or 1 byte
        let Some(h) = Header::parse(packet) else {
            return;
        };
        if h.version != wire::VERSION {
            return;
        }
        match h.kind {
            wire::HANDSHAKE => self.handshake(&h, packet, from),
            wire::RECV_ERROR => {
                // the device lost our tunnel; forget it so its next handshake starts clean
                let found = self
                    .hosts
                    .iter()
                    .find(|(_, x)| x.remote_index == h.remote_index && x.addr == from)
                    .map(|(i, _)| *i);
                if let Some(i) = found {
                    self.drop_host(i);
                }
            }
            _ => self.sealed(&h, packet, from),
        }
    }

    fn handshake(&mut self, h: &Header, packet: &[u8], from: SocketAddr) {
        // only first messages: this machine doesn't start handshakes yet
        if h.subtype != wire::HANDSHAKE_IX || h.counter != 1 || h.remote_index != 0 {
            return;
        }
        // a retransmit of a first message already answered gets the same answer
        if let Some(x) = self.hosts.values().find(|x| x.first == packet) {
            let _ = self.socket.send_to(&x.answer, from);
            return;
        }
        let Some(r) = crypto::respond(
            self.cfg.cipher,
            &self.cfg.private_key,
            &packet[wire::HEADER_LEN..],
        ) else {
            return;
        };
        let Ok(p) = Payload::decode(&r.payload) else {
            return;
        };
        if p.initiator_index == 0 || p.cert.is_empty() {
            return;
        }
        let version = match p.cert_version {
            0 | 1 => Version::V1,
            2 => Version::V2,
            _ => return,
        };
        let Ok(peer) = Certificate::recombine(version, &p.cert, &r.peer_static) else {
            return;
        };
        let now = unix_now();
        let vpn = match self.cfg.verify(&peer, now) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("mesh: refused {:?} from {from}: {e}", peer.details.name);
                return;
            }
        };
        // answer in the device's version when this machine has a certificate of it
        let Some(mine) = self
            .cfg
            .mine(version)
            .or_else(|| self.cfg.mine(Version::V2))
            .or_else(|| self.cfg.mine.first())
        else {
            return;
        };
        let Ok(cert) = mine.marshal_for_handshake() else {
            return;
        };
        let cert_version = match mine.version {
            Version::V1 => 1,
            Version::V2 => 2,
        };
        let index = self.new_index();
        let reply = Payload {
            cert,
            initiator_index: p.initiator_index,
            responder_index: index,
            time: unix_nanos(),
            cert_version,
        };
        let Some(a) = r.answer(self.cfg.cipher, &reply.encode()) else {
            return;
        };
        let mut answer = Header::new(wire::HANDSHAKE, wire::HANDSHAKE_IX, p.initiator_index, 2)
            .encode()
            .to_vec();
        answer.extend_from_slice(&a.msg);
        if self.socket.send_to(&answer, from).is_err() {
            return;
        }
        // a new handshake from a device replaces its old tunnel
        if let Some(old) = self.by_vpn.get(&vpn).copied() {
            self.drop_host(old);
        }
        self.by_vpn.insert(vpn, index);
        self.hosts.insert(
            index,
            Host {
                name: peer.details.name.clone(),
                vpn,
                addr: from,
                remote_index: p.initiator_index,
                version,
                fingerprint: peer.fingerprint().unwrap_or_default(),
                not_after: peer.details.not_after,
                send: a.send,
                receive: a.receive,
                counter: 2,
                window: Window::new(2),
                last: Instant::now(),
                since: now,
                first: packet.to_vec(),
                answer,
            },
        );
    }

    fn new_index(&self) -> u32 {
        loop {
            let mut b = [0u8; 4];
            let _ = getrandom::fill(&mut b);
            let i = u32::from_le_bytes(b);
            if i != 0 && !self.hosts.contains_key(&i) {
                return i;
            }
        }
    }

    fn sealed(&mut self, h: &Header, packet: &[u8], from: SocketAddr) {
        let Some(host) = self.hosts.get_mut(&h.remote_index) else {
            // unknown tunnel: tell the device to handshake again
            if h.kind != wire::CLOSE_TUNNEL {
                let e = Header::new(wire::RECV_ERROR, 0, h.remote_index, 0).encode();
                let _ = self.socket.send_to(&e, from);
            }
            return;
        };
        if !host.window.check(h.counter) {
            return;
        }
        let Some(plain) = host.receive.open(
            h.counter,
            &packet[..wire::HEADER_LEN],
            &packet[wire::HEADER_LEN..],
        ) else {
            return;
        };
        if !host.window.update(h.counter) {
            return;
        }
        // roaming: the device's newest address wins
        host.addr = from;
        host.last = Instant::now();
        let (index, vpn, version) = (h.remote_index, host.vpn, host.version);
        match (h.kind, h.subtype) {
            (wire::MESSAGE, 0) => self.deliver(vpn, plain),
            (wire::LIGHTHOUSE, _) => self.lighthouse(index, vpn, version, &plain),
            (wire::TEST, wire::TEST_REQUEST) => {
                self.send_to_host(index, wire::TEST, wire::TEST_REPLY, &plain)
            }
            (wire::CLOSE_TUNNEL, _) => self.drop_host(index),
            // relays (`Control`) aren't served yet
            _ => {}
        }
    }

    /// Seals and sends to a device.
    fn send_to_host(&mut self, index: u32, kind: u8, subtype: u8, plain: &[u8]) {
        let Some(host) = self.hosts.get_mut(&index) else {
            return;
        };
        host.counter += 1;
        let header = Header::new(kind, subtype, host.remote_index, host.counter).encode();
        let Some(sealed) = host.send.seal(host.counter, &header, plain) else {
            return;
        };
        let mut out = header.to_vec();
        out.extend_from_slice(&sealed);
        let _ = self.socket.send_to(&out, host.addr);
    }

    /// An IPv4 packet from a device: its source must be the device's own address, its destination this machine.
    fn deliver(&mut self, vpn: Ipv4Addr, packet: Vec<u8>) {
        if packet.len() < 20 || packet[0] >> 4 != 4 {
            return;
        }
        let src = Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]);
        let dst = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        if src != vpn || dst != self.cfg.address {
            return;
        }
        self.stack.input(packet);
    }

    fn send_out(&mut self, packet: &[u8]) {
        if packet.len() < 20 {
            return;
        }
        let dst = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        if let Some(&index) = self.by_vpn.get(&dst) {
            self.send_to_host(index, wire::MESSAGE, 0, packet);
        }
    }

    /// The lighthouse (`LightHouseHandler.HandleRequest`).
    fn lighthouse(&mut self, index: u32, vpn: Ipv4Addr, version: Version, plain: &[u8]) {
        let Ok(m) = Meta::decode(plain) else {
            return;
        };
        let _ = version;
        match m.kind {
            wire::HOST_UPDATE_NOTIFICATION => {
                if let Some((a, _)) = m.vpn_addr_and_version()
                    && a != IpAddr::V4(vpn)
                {
                    return;
                }
                let mut list = m.addresses.clone();
                list.truncate(MAX_REPORTED);
                self.reported.insert(vpn, list);
                let mut ack = Meta {
                    kind: wire::HOST_UPDATE_NOTIFICATION_ACK,
                    ..Meta::default()
                };
                if m.old_vpn_addr != 0 {
                    ack.set_vpn_addr(IpAddr::V4(vpn), 1);
                }
                self.send_to_host(index, wire::LIGHTHOUSE, 0, &ack.encode());
            }
            wire::HOST_QUERY => {
                let Some((IpAddr::V4(q), asked_in)) = m.vpn_addr_and_version() else {
                    return;
                };
                if q == self.cfg.address {
                    return;
                }
                let found = self.addresses_of(q);
                if found.is_empty() {
                    return;
                }
                let mut reply = Meta {
                    kind: wire::HOST_QUERY_REPLY,
                    addresses: found,
                    ..Meta::default()
                };
                reply.set_vpn_addr(IpAddr::V4(q), asked_in);
                self.send_to_host(index, wire::LIGHTHOUSE, 0, &reply.encode());
                // and tell the queried device to punch towards the asker
                if let Some(&target) = self.by_vpn.get(&q) {
                    let tv = match self.hosts.get(&target).map(|t| t.version) {
                        Some(Version::V1) => 1,
                        _ => 2,
                    };
                    let mut punch = Meta {
                        kind: wire::HOST_PUNCH_NOTIFICATION,
                        addresses: self.addresses_of(vpn),
                        ..Meta::default()
                    };
                    punch.set_vpn_addr(IpAddr::V4(vpn), tv);
                    self.send_to_host(target, wire::LIGHTHOUSE, 0, &punch.encode());
                }
            }
            _ => {}
        }
    }

    /// Where a device can be reached: where it was last seen, then what it reported.
    fn addresses_of(&self, vpn: Ipv4Addr) -> Vec<SocketAddr> {
        let mut out = Vec::new();
        if let Some(h) = self.by_vpn.get(&vpn).and_then(|i| self.hosts.get(i)) {
            out.push(h.addr);
        }
        for a in self.reported.get(&vpn).into_iter().flatten() {
            if !out.contains(a) {
                out.push(*a);
            }
        }
        out
    }
}

fn mtime(home: &Path) -> Option<SystemTime> {
    std::fs::metadata(home.join(mesh::FILE))
        .and_then(|m| m.modified())
        .ok()
}

/// Runs the tunnel on a thread of its own for as long as Fusion runs: it starts when the mesh is turned on, stops
/// when it's turned off, and picks up revocations and renewed certificates within seconds. `served` are the TCP
/// ports on loopback that devices reach at this machine's mesh address (the web app's and the API's).
pub fn start(home: PathBuf, served: Vec<u16>) {
    set_status(|s| {
        s.state = "off".into();
        s.message = "The mesh is off.".into();
        s.served_ports = served.clone();
    });
    let spawned = std::thread::Builder::new()
        .name("mesh-tunnel".into())
        .spawn(move || run(&home, &served));
    if let Err(e) = spawned {
        set_status(|s| {
            s.state = "failed".into();
            s.message = format!("The tunnel couldn't start: {e}");
        });
    }
}

fn run(home: &Path, served: &[u16]) {
    loop {
        let seen = mtime(home);
        let cfg = match Config::load(home) {
            Ok(Some(c)) => c,
            Ok(None) => {
                set_status(|s| {
                    s.state = "off".into();
                    s.message = "The mesh is off.".into();
                    s.peers.clear();
                });
                std::thread::sleep(RELOAD);
                continue;
            }
            Err(e) => {
                set_status(|s| {
                    s.state = "failed".into();
                    s.message = format!("The tunnel can't start: {e}");
                });
                std::thread::sleep(RELOAD * 6);
                continue;
            }
        };
        let (port, address) = (cfg.port, cfg.address);
        let mut node = match Node::bind(cfg, served.to_vec()) {
            Ok(n) => n,
            Err(e) => {
                set_status(|s| {
                    s.state = "failed".into();
                    s.message = format!(
                        "UDP port {port} can't be used ({e}). Pick another in Settings › Mesh."
                    );
                });
                std::thread::sleep(RELOAD * 6);
                continue;
            }
        };
        set_status(|s| {
            s.state = "running".into();
            s.message =
                format!("Listening on UDP port {port}; this machine is {address} on the mesh.");
            s.port = port;
            s.address = address.to_string();
        });
        eprintln!("mesh: the tunnel is listening on UDP port {port} as {address}");
        let mut seen = seen;
        let mut checked = Instant::now();
        loop {
            node.turn(Duration::from_millis(250));
            if checked.elapsed() < RELOAD {
                continue;
            }
            checked = Instant::now();
            let now = mtime(home);
            if now == seen {
                continue;
            }
            seen = now;
            match Config::load(home) {
                Ok(Some(c)) if c.port == port && c.address == address => node.reconfigure(c),
                // off, moved, or broken: start again from the top
                _ => break,
            }
        }
        drop(node);
        eprintln!("mesh: the tunnel stopped (settings changed)");
    }
}
