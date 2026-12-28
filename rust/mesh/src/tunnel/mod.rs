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
//! - **handshakes this machine starts** (ADR-102): to a peer it has a packet for, or that [`dial`] asks for, at the
//!   addresses it knows (seen, reported, hinted by the nodes link, or answered by a lighthouse).
//! - **relays** (`relay_manager.go`): the hub relays between two hosts that can't reach each other directly (devices'
//!   configs name it in `relay.relays`); its lighthouse answers carry it as their relay.
//! - **members**: a compute node in another Fusion's mesh keeps a tunnel to the hub's lighthouse and serves the
//!   nodes link at its own mesh address.
//! - **IPv6 underlay**: one dual-stack UDP socket where the system has IPv6, so peers reach it over either.
//!
//! - **IPv6 inside the mesh** (ADR-168): each machine also has an IPv6 address that ends with its IPv4 one, in its v2
//!   certificate; machines are still known here by the IPv4 one, and IPv6 packets are matched to it.
//!
//! Not yet: this machine as a relay's end (members reach the hub directly).

mod dial;
pub use dial::{dial, hint, on, reaches};

pub mod crypto;
pub mod netstack;
pub mod wire;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::cert::{Certificate, Prefix, Version};
use crate::mesh::{self, THIS};
use crypto::{Cipher, Initiating, Sealer, Window};
use wire::{Control, Header, Meta, Payload};

/// A tunnel left idle this long is forgotten (devices test theirs every few seconds while in use).
const IDLE: Duration = Duration::from_secs(10 * 60);
/// How often `mesh.json` is looked at for changes (devices added, revoked, certificates renewed, turned off).
const RELOAD: Duration = Duration::from_secs(5);
/// Addresses a device may report.
const MAX_REPORTED: usize = 16;
/// A handshake this machine started is sent again this often, this many times.
const RETRY: Duration = Duration::from_millis(800);
const TRIES: u32 = 12;
/// Packets held for a peer while its tunnel is being made.
const HELD: usize = 64;
/// How often a member checks in with its lighthouses.
const CHECK_IN: Duration = Duration::from_secs(25);

/// What the tunnel works with, read from `mesh.json` and the secret store.
pub struct Config {
    pub private_key: [u8; 32],
    /// This machine's certificates by version.
    pub mine: Vec<Certificate>,
    pub cas: Vec<Certificate>,
    pub blocklist: Vec<String>,
    pub address: Ipv4Addr,
    /// The mesh's IPv6 network, when it has one (as this machine's own certificate says).
    pub network6: Option<Prefix>,
    pub network: Prefix,
    pub port: u16,
    pub cipher: Cipher,
    /// Lighthouses this machine reports to and asks (a member of another Fusion's mesh, ADR-102): their mesh
    /// addresses and where they're reached.
    pub lighthouses: Vec<(Ipv4Addr, Vec<SocketAddr>)>,
    /// Whether this machine relays for others (the hub does; members don't).
    pub relay: bool,
}

/// `host:port` texts as socket addresses (names resolved; ones that don't resolve are left out).
fn resolve_all(at: &[String]) -> Vec<SocketAddr> {
    use std::net::ToSocketAddrs;
    let mut out = Vec::new();
    for a in at {
        for x in a.to_socket_addrs().into_iter().flatten() {
            if !out.contains(&x) {
                out.push(x);
            }
        }
    }
    out
}

/// The mesh's IPv6 network, as a machine's own certificates name it.
fn six_in(mine: &[Certificate]) -> Option<Prefix> {
    mine.iter()
        .flat_map(|c| &c.details.networks)
        .find(|n| n.addr.is_ipv6() && n.bits == mesh::BITS6)
        .map(Prefix::masked)
}

impl Config {
    /// `None` while the mesh is off (or has never been on).
    pub fn load(home: &Path) -> mesh::Done<Option<Config>> {
        let s = mesh::load(home)?;
        if !s.settings.enabled {
            return Ok(None);
        }
        if s.ca.is_none()
            && let Some(m) = s.member.as_ref()
        {
            return Self::member(home, &s, m).map(Some);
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
            network6: six_in(&mine),
            mine,
            cas: Certificate::from_pem_all(&ca.certs.pem())?,
            blocklist: s.blocklist(),
            address,
            network: s.network()?,
            port: s.settings.port,
            cipher: Cipher::Aes,
            lighthouses: Vec::new(),
            relay: true,
        }))
    }

    /// A member's config: the hub's CA and this machine's certificate from `member`.
    fn member(home: &Path, s: &mesh::State, m: &mesh::Member) -> mesh::Done<Config> {
        let Some(key) = mesh::this_private_key(home)? else {
            return Err(mesh::Problem::server("this machine's mesh key is missing"));
        };
        let (private_key, public) = mesh::host_key_from_pem(&key)?;
        let mine = Certificate::from_pem_all(&m.certs.pem())?;
        if mine.iter().any(|c| c.public_key != public) {
            return Err(mesh::Problem::server(
                "this machine's mesh certificate doesn't match its key",
            ));
        }
        let address = m
            .address
            .parse::<Ipv4Addr>()
            .map_err(|_| mesh::Problem::server("this machine's mesh address is bad"))?;
        let lighthouses = m
            .lighthouses
            .iter()
            .filter_map(|l| Some((l.address.parse::<Ipv4Addr>().ok()?, resolve_all(&l.at))))
            .collect();
        Ok(Config {
            private_key,
            network6: six_in(&mine),
            mine,
            cas: Certificate::from_pem_all(&m.ca)?,
            blocklist: m.blocklist.clone(),
            address,
            network: s.network()?,
            port: s.settings.port,
            cipher: Cipher::Aes,
            lighthouses,
            relay: false,
        })
    }

    /// This machine's IPv6 mesh address and how long its prefix is.
    fn own_six(&self) -> Option<(Ipv6Addr, u8)> {
        let n = self.network6?;
        Some((mesh::v6_of(&n, self.address)?, n.bits))
    }

    /// The IPv4 mesh address `a` stands for: itself, or the one its IPv6 address goes with.
    fn known_as(&self, a: IpAddr) -> Option<Ipv4Addr> {
        match a {
            IpAddr::V4(a) => Some(a),
            IpAddr::V6(a) => mesh::v4_of(self.network6.as_ref()?, a),
        }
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
    /// Its certificate holds an IPv6 address.
    six: bool,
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
    /// The relays this machine carries between two peers that can't reach each other directly (ADR-102).
    pub relays: Vec<Value>,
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

/// Whether `host` (a Host header's name, without its port) is this machine's own mesh address while the tunnel
/// runs in this process. The web app and the API, bound to loopback, answer to it as they do to 127.0.0.1: a browser
/// sends that literal only when it opened the address itself (a DNS-rebinding name never matches), and only mesh
/// devices reach it.
/// A process without the tunnel (the web app's own, `fusion ui`) reads it from the mesh's settings in `home`.
pub fn is_mesh_address(home: Option<&Path>, host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    // an IPv6 address comes in brackets, written in one of several ways
    if let Some(six) = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .and_then(|h| h.parse::<Ipv6Addr>().ok())
    {
        return home
            .and_then(|h| mesh::load(h).ok())
            .is_some_and(|s| s.settings.enabled && s.own_address6() == Some(six));
    }
    if status_cell()
        .lock()
        .is_ok_and(|s| s.state == "running" && s.address == host)
    {
        return true;
    }
    home.and_then(|h| mesh::load(h).ok()).is_some_and(|s| {
        s.settings.enabled
            && (s.device(mesh::THIS).is_ok_and(|d| d.address == host)
                || s.member.as_ref().is_some_and(|m| m.address == host))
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
        "relays": s.relays,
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
    /// The socket is IPv6 (dual-stack): IPv4 peers are sent to as mapped addresses.
    v6: bool,
    cfg: Config,
    hosts: HashMap<u32, Host>,
    by_vpn: HashMap<Ipv4Addr, u32>,
    reported: HashMap<Ipv4Addr, Vec<SocketAddr>>,
    stack: netstack::Stack,
    /// Handshakes this machine started, by its own index.
    pending: HashMap<u32, Pending>,
    /// Packets waiting for a peer's tunnel.
    held: HashMap<Ipv4Addr, Vec<Vec<u8>>>,
    /// Relays this machine carries, by its own index.
    relays: HashMap<u32, Relay>,
    checked_in: Option<Instant>,
}

/// A handshake this machine started.
struct Pending {
    vpn: Ipv4Addr,
    state: Option<Initiating>,
    packet: Vec<u8>,
    tries: u32,
    sent: Option<Instant>,
}

/// One side of a relay this machine carries: the tunnel to `on`, for packets to and from `peer`.
struct Relay {
    on: Ipv4Addr,
    peer: Ipv4Addr,
    /// `on`'s index for this relay (0 until it said).
    remote_index: u32,
    established: bool,
}

/// An address as one family: IPv4-mapped IPv6 back to IPv4.
fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// One UDP socket on `port` for both IPv4 and IPv6 where the system has IPv6, else IPv4 only.
fn bind_udp(port: u16) -> std::io::Result<(UdpSocket, bool)> {
    use socket2::{Domain, Protocol, Socket, Type};
    let six = || -> std::io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_only_v6(false)?;
        s.bind(&SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)).into())?;
        Ok(s.into())
    };
    match six() {
        Ok(s) => Ok((s, true)),
        Err(_) => Ok((
            UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?,
            false,
        )),
    }
}

impl Node {
    /// Binds `cfg.port` (0: any) on every IPv4 address.
    pub fn bind(cfg: Config, served: Vec<u16>) -> std::io::Result<Node> {
        let (socket, v6) = bind_udp(cfg.port)?;
        let mut stack = netstack::Stack::new(cfg.address, cfg.network.bits, served);
        stack.set_six(cfg.own_six());
        Ok(Node {
            socket,
            v6,
            cfg,
            hosts: HashMap::new(),
            by_vpn: HashMap::new(),
            reported: HashMap::new(),
            stack,
            pending: HashMap::new(),
            held: HashMap::new(),
            relays: HashMap::new(),
            checked_in: None,
        })
    }

    /// Opens a TCP connection from this machine's mesh address to `to:port`, carried to `local` (what [`dial`]
    /// does on the tunnel's thread); `opened` hears whether it came up.
    pub fn open(
        &mut self,
        local: std::net::TcpStream,
        to: Ipv4Addr,
        port: u16,
        opened: std::sync::mpsc::Sender<std::io::Result<()>>,
    ) {
        self.stack.open(local, to, port, opened);
    }

    /// Sends a datagram, as the socket's family needs.
    fn send_raw(&self, b: &[u8], to: SocketAddr) -> bool {
        let to = match (self.v6, to) {
            (true, SocketAddr::V4(a)) => {
                SocketAddr::new(IpAddr::V6(a.ip().to_ipv6_mapped()), a.port())
            }
            (false, SocketAddr::V6(_)) if to.ip().to_canonical().is_ipv6() => return false,
            (false, a) => canonical(a),
            (true, a) => a,
        };
        self.socket.send_to(b, to).is_ok()
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// New settings from `mesh.json` (same port): revoked or expired devices lose their tunnels at once.
    pub fn reconfigure(&mut self, cfg: Config) {
        // (turned on or off: the address this machine answers at, and tunnels made with the certificate it had)
        let six = cfg.network6 != self.cfg.network6;
        self.cfg = cfg;
        if six {
            self.stack.set_six(self.cfg.own_six());
            for i in self.hosts.keys().copied().collect::<Vec<_>>() {
                self.send_to_host(i, wire::CLOSE_TUNNEL, 0, &[]);
                self.drop_host(i);
            }
        }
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
        for d in dial::take() {
            self.open(d.stream, d.to, d.port, d.opened);
        }
        self.retry();
        self.check_in();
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
        // the relays this machine carries, one row per pair of peers
        let mut pairs: Vec<(Ipv4Addr, Ipv4Addr, bool)> = Vec::new();
        for r in self.relays.values() {
            let (a, b) = if r.on < r.peer {
                (r.on, r.peer)
            } else {
                (r.peer, r.on)
            };
            match pairs.iter_mut().find(|p| p.0 == a && p.1 == b) {
                Some(p) => p.2 &= r.established,
                None => pairs.push((a, b, r.established)),
            }
        }
        let relays: Vec<Value> = pairs
            .into_iter()
            .map(|(a, b, up)| json!({"between": [a.to_string(), b.to_string()], "established": up}))
            .collect();
        set_status(|s| {
            s.peers = peers;
            s.relays = relays;
        });
    }

    fn drop_host(&mut self, index: u32) {
        if let Some(h) = self.hosts.remove(&index)
            && self.by_vpn.get(&h.vpn) == Some(&index)
        {
            self.by_vpn.remove(&h.vpn);
            self.reported.remove(&h.vpn);
            // relays on its tunnel, or towards it, are gone too
            self.relays.retain(|_, r| r.on != h.vpn && r.peer != h.vpn);
        }
    }

    /// A UDP datagram from `from`.
    pub fn handle(&mut self, packet: &[u8], from: SocketAddr) {
        let from = canonical(from);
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
        if h.subtype != wire::HANDSHAKE_IX {
            return;
        }
        // the answer to one this machine started
        if h.counter == 2 && self.pending.contains_key(&h.remote_index) {
            self.answered(h.remote_index, packet, from);
            return;
        }
        if h.counter != 1 || h.remote_index != 0 {
            return;
        }
        // a retransmit of a first message already answered gets the same answer
        if let Some(x) = self.hosts.values().find(|x| x.first == packet) {
            self.send_raw(&x.answer, from);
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
        // both started at once: the lower address's handshake wins, as both sides decide the same way
        if vpn > self.cfg.address && self.pending.values().any(|x| x.vpn == vpn) {
            return;
        }
        if !self.send_raw(&answer, from) {
            return;
        }
        let started: Vec<u32> = self
            .pending
            .iter()
            .filter(|(_, x)| x.vpn == vpn)
            .map(|(i, _)| *i)
            .collect();
        for i in started {
            self.pending.remove(&i);
        }
        self.add_host(
            index,
            Host {
                name: peer.details.name.clone(),
                vpn,
                addr: from,
                remote_index: p.initiator_index,
                version,
                fingerprint: peer.fingerprint().unwrap_or_default(),
                six: peer.details.networks.iter().any(|n| n.addr.is_ipv6()),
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

    /// A tunnel made: it replaces the peer's old one, and what was held for the peer goes out.
    fn add_host(&mut self, index: u32, host: Host) {
        let vpn = host.vpn;
        if let Some(old) = self.by_vpn.get(&vpn).copied() {
            self.drop_host(old);
        }
        self.by_vpn.insert(vpn, index);
        self.hosts.insert(index, host);
        for packet in self.held.remove(&vpn).unwrap_or_default() {
            self.send_to_host(index, wire::MESSAGE, 0, &packet);
        }
    }

    /// Where a peer may be: where it was seen, what it reported, what the nodes link hinted, its lighthouse entry.
    fn candidates(&self, vpn: Ipv4Addr) -> Vec<SocketAddr> {
        let mut out = self.addresses_of(vpn);
        let more = dial::hints_for(vpn).into_iter().chain(
            self.cfg
                .lighthouses
                .iter()
                .filter(|(a, _)| *a == vpn)
                .flat_map(|(_, at)| at.iter().copied()),
        );
        for a in more {
            let a = canonical(a);
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }

    /// Starts a handshake to `vpn` unless one is under way or a tunnel is up.
    fn initiate(&mut self, vpn: Ipv4Addr) {
        if vpn == self.cfg.address
            || self.by_vpn.contains_key(&vpn)
            || self.pending.values().any(|p| p.vpn == vpn)
            || !self.cfg.network.contains(&Prefix {
                addr: IpAddr::V4(vpn),
                bits: 32,
            })
        {
            return;
        }
        let Some(mine) = self.cfg.mine(Version::V2).or_else(|| self.cfg.mine.first()) else {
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
        let payload = Payload {
            cert,
            initiator_index: index,
            responder_index: 0,
            time: unix_nanos(),
            cert_version,
        };
        let Some(state) =
            crypto::initiate(self.cfg.cipher, &self.cfg.private_key, &payload.encode())
        else {
            return;
        };
        let mut packet = Header::new(wire::HANDSHAKE, wire::HANDSHAKE_IX, 0, 1)
            .encode()
            .to_vec();
        packet.extend_from_slice(&state.msg);
        self.pending.insert(
            index,
            Pending {
                vpn,
                state: Some(state),
                packet,
                tries: 0,
                sent: None,
            },
        );
        // a member asks its lighthouses where the peer is
        if self.candidates(vpn).is_empty() {
            self.query(vpn);
        }
        self.retry();
    }

    /// Asks the lighthouses where `vpn` is.
    fn query(&mut self, vpn: Ipv4Addr) {
        let lighthouses: Vec<Ipv4Addr> = self.cfg.lighthouses.iter().map(|(a, _)| *a).collect();
        for lh in lighthouses {
            let Some(&i) = self.by_vpn.get(&lh) else {
                continue;
            };
            let v = match self.hosts.get(&i).map(|h| h.version) {
                Some(Version::V1) => 1,
                _ => 2,
            };
            let mut q = Meta {
                kind: wire::HOST_QUERY,
                ..Meta::default()
            };
            q.set_vpn_addr(IpAddr::V4(vpn), v);
            self.send_to_host(i, wire::LIGHTHOUSE, 0, &q.encode());
        }
    }

    /// Sends the handshakes that are due again, and gives up on those tried enough.
    fn retry(&mut self) {
        let due: Vec<u32> = self
            .pending
            .iter()
            .filter(|(_, p)| p.sent.is_none_or(|t| t.elapsed() >= RETRY))
            .map(|(i, _)| *i)
            .collect();
        for i in due {
            let Some(p) = self.pending.get(&i) else {
                continue;
            };
            let vpn = p.vpn;
            if p.tries >= TRIES {
                self.pending.remove(&i);
                self.held.remove(&vpn);
                continue;
            }
            let packet = p.packet.clone();
            let to = self.candidates(vpn);
            for a in &to {
                self.send_raw(&packet, *a);
            }
            if let Some(p) = self.pending.get_mut(&i) {
                p.tries += 1;
                p.sent = Some(Instant::now());
            }
            if to.is_empty() && self.pending.get(&i).is_some_and(|p| p.tries % 4 == 1) {
                self.query(vpn);
            }
        }
    }

    /// The answer to a handshake this machine started.
    fn answered(&mut self, index: u32, packet: &[u8], from: SocketAddr) {
        let Some(mut p) = self.pending.remove(&index) else {
            return;
        };
        let Some(state) = p.state.take() else {
            return;
        };
        let Some(f) = state.finish(self.cfg.cipher, &packet[wire::HEADER_LEN..]) else {
            return;
        };
        let Ok(reply) = Payload::decode(&f.payload) else {
            return;
        };
        let version = match reply.cert_version {
            0 | 1 => Version::V1,
            2 => Version::V2,
            _ => return,
        };
        let Ok(peer) = Certificate::recombine(version, &reply.cert, &f.peer_static) else {
            return;
        };
        let now = unix_now();
        match self.cfg.verify(&peer, now) {
            Ok(a) if a == p.vpn => {}
            Ok(a) => {
                eprintln!("mesh: {from} answered as {a}, not {}", p.vpn);
                return;
            }
            Err(e) => {
                eprintln!("mesh: refused {:?} at {from}: {e}", peer.details.name);
                return;
            }
        }
        if reply.responder_index == 0 {
            return;
        }
        self.add_host(
            index,
            Host {
                name: peer.details.name.clone(),
                vpn: p.vpn,
                addr: from,
                remote_index: reply.responder_index,
                version,
                fingerprint: peer.fingerprint().unwrap_or_default(),
                six: peer.details.networks.iter().any(|n| n.addr.is_ipv6()),
                not_after: peer.details.not_after,
                send: f.send,
                receive: f.receive,
                counter: 2,
                window: Window::new(2),
                last: Instant::now(),
                since: now,
                first: Vec::new(),
                answer: Vec::new(),
            },
        );
    }

    /// A member keeps a tunnel to each lighthouse and tells it where it is.
    fn check_in(&mut self) {
        if self.cfg.lighthouses.is_empty()
            || self.checked_in.is_some_and(|t| t.elapsed() < CHECK_IN)
        {
            return;
        }
        self.checked_in = Some(Instant::now());
        let lighthouses: Vec<Ipv4Addr> = self.cfg.lighthouses.iter().map(|(a, _)| *a).collect();
        for lh in lighthouses {
            match self.by_vpn.get(&lh).copied() {
                None => self.initiate(lh),
                Some(i) => {
                    let v = match self.hosts.get(&i).map(|h| h.version) {
                        Some(Version::V1) => 1,
                        _ => 2,
                    };
                    let mut u = Meta {
                        kind: wire::HOST_UPDATE_NOTIFICATION,
                        ..Meta::default()
                    };
                    u.set_vpn_addr(IpAddr::V4(self.cfg.address), v);
                    self.send_to_host(i, wire::LIGHTHOUSE, 0, &u.encode());
                }
            }
        }
    }

    fn new_index(&self) -> u32 {
        loop {
            let mut b = [0u8; 4];
            let _ = getrandom::fill(&mut b);
            let i = u32::from_le_bytes(b);
            if i != 0
                && !self.hosts.contains_key(&i)
                && !self.pending.contains_key(&i)
                && !self.relays.contains_key(&i)
            {
                return i;
            }
        }
    }

    fn sealed(&mut self, h: &Header, packet: &[u8], from: SocketAddr) {
        if h.kind == wire::MESSAGE && h.subtype == wire::MESSAGE_RELAY {
            self.relayed(h, packet, from);
            return;
        }
        let Some(host) = self.hosts.get_mut(&h.remote_index) else {
            // unknown tunnel: tell the device to handshake again
            if h.kind != wire::CLOSE_TUNNEL {
                let e = Header::new(wire::RECV_ERROR, 0, h.remote_index, 0).encode();
                self.send_raw(&e, from);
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
            (wire::CONTROL, _) => self.control(vpn, &plain),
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
        let to = host.addr;
        self.send_raw(&out, to);
    }

    /// A packet through a relay this machine carries (`outside.go`, `MessageRelay`): the sender's tunnel
    /// authenticates the header and the inner packet (not encrypted), which goes on through the other side's tunnel.
    fn relayed(&mut self, h: &Header, packet: &[u8], from: SocketAddr) {
        const TAG: usize = 16;
        let Some(r) = self.relays.get(&h.remote_index) else {
            return;
        };
        let (on, peer) = (r.on, r.peer);
        let Some(&hi) = self.by_vpn.get(&on) else {
            return;
        };
        if packet.len() < wire::HEADER_LEN + TAG {
            return;
        }
        let Some(host) = self.hosts.get_mut(&hi) else {
            return;
        };
        if !host.window.check(h.counter) {
            return;
        }
        let (signed, tag) = packet.split_at(packet.len() - TAG);
        if host.receive.open(h.counter, signed, tag).is_none() || !host.window.update(h.counter) {
            return;
        }
        host.addr = from;
        host.last = Instant::now();
        // the other side: its tunnel, and its relay for `on`
        let Some(&ti) = self.by_vpn.get(&peer) else {
            return;
        };
        let Some(remote) = self
            .relays
            .values()
            .find(|x| x.on == peer && x.peer == on && x.established)
            .map(|x| x.remote_index)
        else {
            return;
        };
        let inner = signed[wire::HEADER_LEN..].to_vec();
        self.send_via(ti, remote, &inner);
    }

    /// Sends `inner` through a relay on tunnel `index` (`SendVia`): authenticated, not encrypted.
    fn send_via(&mut self, index: u32, relay_index: u32, inner: &[u8]) {
        let Some(host) = self.hosts.get_mut(&index) else {
            return;
        };
        host.counter += 1;
        let mut out = Header::new(
            wire::MESSAGE,
            wire::MESSAGE_RELAY,
            relay_index,
            host.counter,
        )
        .encode()
        .to_vec();
        out.extend_from_slice(inner);
        let Some(tag) = host.send.seal(host.counter, &out, &[]) else {
            return;
        };
        out.extend_from_slice(&tag);
        let to = host.addr;
        self.send_raw(&out, to);
    }

    /// A relay asked for or answered (`relay_manager.go`). This machine relays between two of its tunnels when
    /// it's the hub; it's never a relay's end (its peers reach it directly).
    fn control(&mut self, from_vpn: Ipv4Addr, plain: &[u8]) {
        let Ok(m) = Control::decode(plain) else {
            return;
        };
        let known = |a: Option<IpAddr>| a.and_then(|a| self.cfg.known_as(a));
        let (Some(rfrom), Some(rto)) = (known(m.relay_from), known(m.relay_to)) else {
            return;
        };
        match m.kind {
            wire::CREATE_RELAY_REQUEST => {
                if !self.cfg.relay
                    || rfrom != from_vpn
                    || rto == self.cfg.address
                    || rfrom == self.cfg.address
                {
                    return;
                }
                if !self.by_vpn.contains_key(&rto) {
                    // try to reach the target; the asker asks again
                    self.initiate(rto);
                    return;
                }
                // the asker's side: remember its index
                let mine = self.relay_index(from_vpn, rto);
                if let Some(r) = self.relays.get_mut(&mine) {
                    r.remote_index = m.initiator_relay_index;
                }
                // the target's side, then ask the target
                let theirs = self.relay_index(rto, from_vpn);
                let established = self.relays.get(&theirs).is_some_and(|r| r.established);
                let Some(&ti) = self.by_vpn.get(&rto) else {
                    return;
                };
                if established {
                    // already up: answer the asker now
                    self.answer_relay(from_vpn, rto, m.v1);
                    return;
                }
                let req = Control {
                    kind: wire::CREATE_RELAY_REQUEST,
                    initiator_relay_index: theirs,
                    responder_relay_index: 0,
                    relay_from: Some(IpAddr::V4(from_vpn)),
                    relay_to: Some(IpAddr::V4(rto)),
                    v1: m.v1,
                };
                self.send_to_host(ti, wire::CONTROL, 0, &req.encode());
            }
            wire::CREATE_RELAY_RESPONSE => {
                // the target answered our request: its side is up, and so is the asker's
                let Some(r) = self.relays.get_mut(&m.initiator_relay_index) else {
                    return;
                };
                if r.on != from_vpn {
                    return;
                }
                r.remote_index = m.responder_relay_index;
                r.established = true;
                let asker = r.peer;
                self.answer_relay(asker, from_vpn, m.v1);
            }
            _ => {}
        }
    }

    /// This machine's index for the relay on `on`'s tunnel towards `peer`, made the first time.
    fn relay_index(&mut self, on: Ipv4Addr, peer: Ipv4Addr) -> u32 {
        if let Some((i, _)) = self
            .relays
            .iter()
            .find(|(_, r)| r.on == on && r.peer == peer)
        {
            return *i;
        }
        let i = self.new_index();
        self.relays.insert(
            i,
            Relay {
                on,
                peer,
                remote_index: 0,
                established: false,
            },
        );
        i
    }

    /// Tells the asker its relay to `target` is up.
    fn answer_relay(&mut self, asker: Ipv4Addr, target: Ipv4Addr, v1: bool) {
        let Some(&ai) = self.by_vpn.get(&asker) else {
            return;
        };
        let Some((&mine, r)) = self
            .relays
            .iter_mut()
            .find(|(_, r)| r.on == asker && r.peer == target)
        else {
            return;
        };
        if r.remote_index == 0 {
            return;
        }
        r.established = true;
        let resp = Control {
            kind: wire::CREATE_RELAY_RESPONSE,
            initiator_relay_index: r.remote_index,
            responder_relay_index: mine,
            relay_from: Some(IpAddr::V4(asker)),
            relay_to: Some(IpAddr::V4(target)),
            v1,
        };
        self.send_to_host(ai, wire::CONTROL, 0, &resp.encode());
    }

    /// A packet from a device: its source must be the device's own address, its destination this machine. An IPv6 one
    /// comes only from a device whose certificate (v2) holds its IPv6 address.
    fn deliver(&mut self, vpn: Ipv4Addr, packet: Vec<u8>) {
        let Some((src, dst)) = ends(&packet) else {
            return;
        };
        if src.is_ipv6() && !self.has_six(vpn) {
            return;
        }
        if self.cfg.known_as(src) != Some(vpn) || self.cfg.known_as(dst) != Some(self.cfg.address) {
            return;
        }
        self.stack.input(packet);
    }

    /// Whether the tunnel to `vpn` was made with a certificate that holds an IPv6 address.
    fn has_six(&self, vpn: Ipv4Addr) -> bool {
        self.by_vpn
            .get(&vpn)
            .and_then(|i| self.hosts.get(i))
            .is_some_and(|h| h.six)
    }

    fn send_out(&mut self, packet: &[u8]) {
        // (what the stack says to a whole link, as IPv6 does, is for nobody here)
        let Some(dst) = ends(packet).and_then(|(_, dst)| self.cfg.known_as(dst)) else {
            return;
        };
        if let Some(&index) = self.by_vpn.get(&dst) {
            self.send_to_host(index, wire::MESSAGE, 0, packet);
            return;
        }
        // no tunnel yet: hold the packet and make one
        let held = self.held.entry(dst).or_default();
        if held.len() < HELD {
            held.push(packet.to_vec());
        }
        self.initiate(dst);
    }

    /// The lighthouse (`LightHouseHandler.HandleRequest`).
    fn lighthouse(&mut self, index: u32, vpn: Ipv4Addr, version: Version, plain: &[u8]) {
        // the hub is the lighthouse; a member only hears from its own
        let hub = self.cfg.lighthouses.is_empty();
        let Ok(m) = Meta::decode(plain) else {
            return;
        };
        let _ = version;
        match m.kind {
            wire::HOST_UPDATE_NOTIFICATION if hub => {
                if let Some((a, _)) = m.vpn_addr_and_version()
                    && self.cfg.known_as(a) != Some(vpn)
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
            wire::HOST_QUERY if hub => {
                let Some((asked, asked_in)) = m.vpn_addr_and_version() else {
                    return;
                };
                let Some(q) = self.cfg.known_as(asked) else {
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
                    // this machine relays for every host in its mesh
                    relays: if self.cfg.relay {
                        vec![IpAddr::V4(self.cfg.address)]
                    } else {
                        Vec::new()
                    },
                    relays_v1: asked_in == 1,
                    ..Meta::default()
                };
                reply.set_vpn_addr(asked, asked_in);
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
            // a member's lighthouse answered where a peer is: try it there
            wire::HOST_QUERY_REPLY if self.cfg.lighthouses.iter().any(|(a, _)| *a == vpn) => {
                if let Some(q) = m
                    .vpn_addr_and_version()
                    .and_then(|(a, _)| self.cfg.known_as(a))
                {
                    let list: Vec<SocketAddr> = m
                        .addresses
                        .iter()
                        .copied()
                        .map(canonical)
                        .take(MAX_REPORTED)
                        .collect();
                    self.reported.insert(q, list);
                    self.retry_now(q);
                }
            }
            // a peer is trying to reach this member: punch towards it
            wire::HOST_PUNCH_NOTIFICATION
                if self.cfg.lighthouses.iter().any(|(a, _)| *a == vpn) =>
            {
                for a in m
                    .addresses
                    .iter()
                    .copied()
                    .map(canonical)
                    .take(MAX_REPORTED)
                {
                    self.send_raw(&[0], a);
                }
            }
            _ => {}
        }
    }

    /// Sends a waiting handshake to `vpn` now (its addresses just came).
    fn retry_now(&mut self, vpn: Ipv4Addr) {
        for p in self.pending.values_mut().filter(|p| p.vpn == vpn) {
            p.sent = None;
        }
        self.retry();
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

/// A packet's source and destination; None when it isn't a whole IP header.
fn ends(p: &[u8]) -> Option<(IpAddr, IpAddr)> {
    let four = |at: usize| Some(<[u8; 4]>::try_from(p.get(at..at + 4)?).ok()?.into());
    let six = |at: usize| Some(<[u8; 16]>::try_from(p.get(at..at + 16)?).ok()?.into());
    match p.first()? >> 4 {
        4 if p.len() >= 20 => Some((four(12)?, four(16)?)),
        6 if p.len() >= 40 => Some((six(8)?, six(24)?)),
        _ => None,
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
                    s.relays.clear();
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
        let (port, address, network) =
            (cfg.port, cfg.address, (cfg.network.addr, cfg.network.bits));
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
        if let (IpAddr::V4(net), bits) = network {
            dial::network(net, bits, address);
        }
        dial::running(true);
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
        dial::running(false);
        eprintln!("mesh: the tunnel stopped (settings changed)");
    }
}
