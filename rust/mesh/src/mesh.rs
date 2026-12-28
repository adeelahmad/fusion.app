//! The mesh's state in a home: its certificate authority, this machine, and the devices it signed for (ADR-080).
//!
//! - `<home>/mesh.json` holds everything that isn't secret: the network, the CA's certificates, each device's address,
//!   groups, public key, certificates and whether it's revoked.
//! - The CA's Ed25519 key (`mesh-ca.key`) and this machine's X25519 key (`mesh-host.key`) are secrets: kept in the OS
//!   store when the home keeps its secrets there (`fusion_config::vault`), else owner-only files.
//! - Nothing is made until the mesh is first used ([`enable`] or [`add_device`]): doing nothing changes nothing.
//! - The CA lasts ten years; this machine's and other Fusion machines' certificates 30 days, renewed once a third of
//!   their life is left ([`renew_due`]); phones' and laptops' a year (they can't renew by themselves).
//! - Every certificate is signed twice, v2 and v1, like `nebula-cert`; both go out together, so old and new Nebula
//!   versions take them.
//! - A revoked device's certificates (every one it was ever given) are on the blocklist that Fusion's own hosts and the
//!   configs it writes carry; restoring the device takes them off again (undo instead of a confirm dialog).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::sync::Mutex;

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};

use crate::cert::{self, CertError, Certificate, Details, Prefix, Version};

/// The file the mesh's state is kept in, under the home.
pub const FILE: &str = "mesh.json";
/// The secrets (see `fusion_config::vault::FILES`).
pub const CA_KEY: &str = "mesh-ca.key";
pub const HOST_KEY: &str = "mesh-host.key";

/// The network the owner approved (ADR-080): Lens's.
pub const DEFAULT_NETWORK: &str = "10.73.0.0/16";
/// Nebula's usual port, where this machine listens as the lighthouse.
pub const DEFAULT_PORT: u16 = 4242;

const DAY: i64 = 86_400;
pub const CA_LIFE: i64 = 3650 * DAY;
pub const FUSION_LIFE: i64 = 30 * DAY;
pub const DEVICE_LIFE: i64 = 365 * DAY;

/// The groups certificates carry, which firewall rules name.
pub const GROUP_FUSION: &str = "fusion-node";
pub const GROUP_LIGHTHOUSE: &str = "fusion-lighthouse";
pub const GROUP_DEVICE: &str = "fusion-device";

/// The kinds of device.
pub const KINDS: [&str; 3] = ["phone", "laptop", "fusion"];

/// The id of this machine's own entry.
pub const THIS: &str = "this";

static LOCK: Mutex<()> = Mutex::new(());

/// What went wrong, as a person reads it, with whether it's their input (400) or Fusion's (500).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub status: u16,
    pub message: String,
}

impl Problem {
    pub fn bad(m: impl Into<String>) -> Problem {
        Problem {
            status: 400,
            message: m.into(),
        }
    }

    pub fn missing(m: impl Into<String>) -> Problem {
        Problem {
            status: 404,
            message: m.into(),
        }
    }

    pub fn server(m: impl Into<String>) -> Problem {
        Problem {
            status: 500,
            message: m.into(),
        }
    }
}

impl From<CertError> for Problem {
    fn from(e: CertError) -> Problem {
        Problem::bad(e.0)
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type Done<T> = std::result::Result<T, Problem>;

/// A certificate in both versions, as PEM, with their fingerprints.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pair {
    pub v2: String,
    pub v1: String,
    pub fingerprints: Vec<String>,
    pub not_before: i64,
    pub not_after: i64,
}

impl Pair {
    /// Both certificates in one PEM text (v2 first), which `nebula` and Mobile Nebula take.
    pub fn pem(&self) -> String {
        format!("{}{}", self.v2, self.v1)
    }

    /// The IPv6 mesh address the certificate holds (ADR-168).
    pub fn address6(&self) -> Option<Ipv6Addr> {
        Certificate::from_pem_all(&self.v2)
            .ok()?
            .iter()
            .flat_map(|c| &c.details.networks)
            .find_map(|n| match n.addr {
                IpAddr::V6(a) => Some(a),
                IpAddr::V4(_) => None,
            })
    }
}

/// The certificate authority.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ca {
    pub name: String,
    pub certs: Pair,
}

/// A machine or device the CA signed for.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// phone, laptop or fusion.
    pub kind: String,
    /// Its mesh address, e.g. 10.73.0.2.
    pub address: String,
    pub groups: Vec<String>,
    /// X25519, hex.
    pub public_key: String,
    pub certs: Pair,
    /// Every certificate it was ever given (what revoking blocks).
    pub fingerprints: Vec<String>,
    pub added: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<i64>,
}

/// The settings a person changes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    /// Whether this machine takes part in the mesh (off until turned on).
    pub enabled: bool,
    /// The UDP port this machine listens on as the lighthouse.
    pub port: u16,
    /// Where devices outside the home reach this machine: `host:port` (a public address, a forwarded port or a
    /// relay). Empty: the address it's reached at on the home network.
    pub public_addresses: Vec<String>,
    /// Fusion manages the mesh by itself (ADR-102): each compute node joins as a Fusion machine when it connects,
    /// and gets renewed certificates. Off: nodes join only when added by hand here.
    pub auto_nodes: bool,
    /// Whether machines also get an IPv6 address inside the mesh (ADR-168). Off until turned on: Nebula doesn't start
    /// on a machine that has IPv6 turned off when its certificate holds an IPv6 address.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ipv6: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            port: DEFAULT_PORT,
            public_addresses: Vec::new(),
            auto_nodes: true,
            ipv6: false,
        }
    }
}

/// A lighthouse a member asks where others are: its mesh address and where it's reached (`host:port`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lighthouse {
    pub address: String,
    pub at: Vec<String>,
}

/// This machine as a member of another Fusion's mesh (a compute node), ADR-102: the hub signed its certificate.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Member {
    /// The hub's name, as shown.
    pub hub: String,
    pub network: String,
    /// The mesh CA's certificates (public), PEM.
    pub ca: String,
    /// This machine's certificates and address.
    pub certs: Pair,
    pub address: String,
    pub lighthouses: Vec<Lighthouse>,
    pub blocklist: Vec<String>,
    pub joined: i64,
    /// The hub's id on the nodes link, kept by this machine when it joins (never taken from the hub's answer):
    /// only that node may renew this machine's membership or tell it to leave. Empty in memberships made before
    /// it was kept.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hub_node: String,
}

/// `mesh.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub network: String,
    /// The mesh's IPv6 network (ADR-168), like fd12:3456:789a::/96: each address in it ends with the machine's IPv4
    /// one. Made with the CA; a mesh whose CA is older has none, as its CA allows only the IPv4 network.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network6: Option<String>,
    pub settings: Settings,
    pub ca: Option<Ca>,
    pub devices: Vec<Device>,
    /// This machine in another Fusion's mesh, when it's a node of one (and runs no CA of its own).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<Member>,
}

impl Default for State {
    fn default() -> State {
        State {
            version: 1,
            network: DEFAULT_NETWORK.into(),
            network6: None,
            settings: Settings::default(),
            ca: None,
            devices: Vec::new(),
            member: None,
        }
    }
}

impl State {
    pub fn network(&self) -> Done<Prefix> {
        let p = Prefix::parse(&self.network)?;
        if !p.addr.is_ipv4() || p.bits > 30 {
            return Err(Problem::bad(
                "the mesh's network must be IPv4 with room for devices, like 10.73.0.0/16",
            ));
        }
        Ok(p.masked())
    }

    /// The mesh's IPv6 network, when it has one.
    pub fn network6(&self) -> Done<Option<Prefix>> {
        let Some(n) = self.network6.as_deref() else {
            return Ok(None);
        };
        let p = Prefix::parse(n)?;
        if !p.addr.is_ipv6() || p.bits != BITS6 {
            return Err(Problem::bad(format!(
                "the mesh's IPv6 network must end in /{BITS6}, like fd12:3456:789a::/{BITS6}"
            )));
        }
        Ok(Some(p.masked()))
    }

    /// The IPv6 address that goes with a mesh address, while the mesh gives them.
    pub fn address6(&self, address: &str) -> Option<Ipv6Addr> {
        if !self.settings.ipv6 {
            return None;
        }
        v6_of(&self.network6().ok()??, address.parse().ok()?)
    }

    /// This machine's IPv6 address in the mesh it's on (its own, or another Fusion's).
    pub fn own_address6(&self) -> Option<Ipv6Addr> {
        match self.device(THIS) {
            Ok(d) => d.certs.address6(),
            Err(_) => self.member.as_ref()?.certs.address6(),
        }
    }

    pub fn device(&self, id: &str) -> Done<&Device> {
        self.devices
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| Problem::missing(format!("no device {id:?} in the mesh")))
    }

    fn device_mut(&mut self, id: &str) -> Done<&mut Device> {
        self.devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| Problem::missing(format!("no device {id:?} in the mesh")))
    }

    /// The fingerprints of every revoked device's certificates.
    pub fn blocklist(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .devices
            .iter()
            .filter(|d| d.revoked.is_some())
            .flat_map(|d| d.fingerprints.iter().cloned())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The first address in the network no device has (the network's first host is this machine's).
    fn next_address(&self) -> Done<Ipv4Addr> {
        let net = self.network()?;
        let IpAddr::V4(base) = net.addr else {
            return Err(Problem::bad("the mesh's network must be IPv4"));
        };
        let base = u32::from(base);
        let size = 1u64 << (32 - u32::from(net.bits));
        let taken: Vec<&str> = self.devices.iter().map(|d| d.address.as_str()).collect();
        for i in 1..size.saturating_sub(1) {
            let a = Ipv4Addr::from(base + i as u32);
            if !taken.contains(&a.to_string().as_str()) {
                return Ok(a);
            }
        }
        Err(Problem::bad("the mesh's network is full"))
    }
}

/// How long the mesh's IPv6 prefix is: the 32 bits left are the IPv4 address.
pub const BITS6: u8 = 96;

/// `v4`'s address in the mesh's IPv6 network.
pub fn v6_of(network6: &Prefix, v4: Ipv4Addr) -> Option<Ipv6Addr> {
    let IpAddr::V6(base) = network6.addr else {
        return None;
    };
    let mut o = base.octets();
    o[12..].copy_from_slice(&v4.octets());
    Some(Ipv6Addr::from(o))
}

/// The mesh address an IPv6 one goes with, when it's in the mesh's IPv6 network.
pub fn v4_of(network6: &Prefix, v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let IpAddr::V6(base) = network6.addr else {
        return None;
    };
    let (o, b) = (v6.octets(), base.octets());
    (o[..12] == b[..12]).then(|| Ipv4Addr::new(o[12], o[13], o[14], o[15]))
}

/// A new mesh's IPv6 network: a private one of its own (RFC 4193), from its CA's public key.
fn network6_from(public: &[u8; 32]) -> Prefix {
    let mut o = [0u8; 16];
    o[0] = 0xfd;
    o[1..6].copy_from_slice(&public[..5]);
    Prefix {
        addr: IpAddr::from(o),
        bits: BITS6,
    }
}

/// The mesh's state; a home that never used the mesh answers the defaults.
pub fn load(home: &Path) -> Done<State> {
    match std::fs::read(home.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| Problem::server(format!("{FILE} can't be read: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(Problem::server(format!("{FILE} can't be read: {e}"))),
    }
}

fn save(home: &Path, s: &State) -> Done<()> {
    let b = serde_json::to_vec_pretty(s).map_err(|e| Problem::server(e.to_string()))?;
    fusion_config::vault::write_disk(&home.join(FILE), &b, true)
        .map_err(|e| Problem::server(format!("can't save {FILE}: {e}")))
}

/// Load, change and save under one lock.
fn change<T>(home: &Path, f: impl FnOnce(&mut State) -> Done<T>) -> Done<T> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = load(home)?;
    let out = f(&mut s)?;
    save(home, &s)?;
    Ok(out)
}

fn secret(home: &Path, rel: &str) -> Done<Option<String>> {
    match fusion_config::vault::read(home, rel) {
        Ok(Some(b)) => String::from_utf8(b)
            .map(Some)
            .map_err(|_| Problem::server(format!("{rel} isn't text"))),
        Ok(None) => Ok(None),
        Err(e) => Err(Problem::server(format!("can't read {rel}: {e}"))),
    }
}

fn keep_secret(home: &Path, rel: &str, text: &str) -> Done<()> {
    fusion_config::vault::write_or_disk(home, rel, text.as_bytes())
        .map_err(|e| Problem::server(format!("can't keep {rel}: {e}")))
}

/// The CA's key, made with the CA the first time.
fn ca_key(home: &Path) -> Done<SigningKey> {
    let text = secret(home, CA_KEY)?.ok_or_else(|| {
        Problem::server(format!(
            "the mesh's CA key ({CA_KEY}) is missing: restore it from a backup, or reset the mesh"
        ))
    })?;
    Ok(cert::ed25519_key_from_pem(&text)?)
}

fn ca_certs(s: &State) -> Done<(Certificate, Certificate)> {
    let ca =
        s.ca.as_ref()
            .ok_or_else(|| Problem::server("the mesh has no CA yet"))?;
    let pick = |pem: &str| -> Done<Certificate> {
        Certificate::from_pem_all(pem)?
            .into_iter()
            .next()
            .ok_or_else(|| Problem::server("the CA's certificate is missing"))
    };
    Ok((pick(&ca.certs.v2)?, pick(&ca.certs.v1)?))
}

/// Make the CA when there's none (and its key isn't kept already).
fn ensure_ca(home: &Path, s: &mut State, now: i64) -> Done<()> {
    if s.ca.is_some() {
        return Ok(());
    }
    let net = s.network()?;
    let key = match secret(home, CA_KEY)? {
        Some(t) => cert::ed25519_key_from_pem(&t)?,
        None => {
            let k = cert::ed25519_key()?;
            keep_secret(home, CA_KEY, &cert::ed25519_key_pem(&k))?;
            k
        }
    };
    let public = key.verifying_key().to_bytes();
    let name = format!("Fusion mesh {}", &hex::encode(public)[..6]);
    let details = Details {
        name: name.clone(),
        networks: vec![net],
        unsafe_networks: Vec::new(),
        groups: Vec::new(),
        is_ca: true,
        not_before: now,
        not_after: now + CA_LIFE,
        issuer: String::new(),
    };
    let six = network6_from(&public);
    let mut both = details.clone();
    both.networks.push(six);
    // (a v1 certificate can't hold IPv6: Nebula before 1.10 sees the IPv4 mesh as before)
    let v2 = Certificate::sign(Version::V2, both, &public, None, &key)?;
    let v1 = Certificate::sign(Version::V1, details, &public, None, &key)?;
    s.network6 = Some(six.to_string());
    s.ca = Some(Ca {
        name,
        certs: pair(&v2, &v1)?,
    });
    Ok(())
}

fn pair(v2: &Certificate, v1: &Certificate) -> Done<Pair> {
    Ok(Pair {
        v2: v2.to_pem()?,
        v1: v1.to_pem()?,
        fingerprints: vec![v2.fingerprint()?, v1.fingerprint()?],
        not_before: v2.details.not_before,
        not_after: v2.details.not_after,
    })
}

/// Sign `d`'s public key for `life` seconds from `now`, inside the CA's life.
fn sign_device(home: &Path, s: &State, d: &mut Device, now: i64, life: i64) -> Done<()> {
    let key = ca_key(home)?;
    let (ca2, ca1) = ca_certs(s)?;
    let bits = s.network()?.bits;
    let addr: IpAddr = d
        .address
        .parse()
        .map_err(|_| Problem::server(format!("{:?} isn't an address", d.address)))?;
    let public = hex::decode(&d.public_key)
        .map_err(|_| Problem::server("the device's public key isn't hex"))?;
    let details = Details {
        name: d.name.clone(),
        networks: vec![Prefix::new(addr, bits)?],
        unsafe_networks: Vec::new(),
        groups: d.groups.clone(),
        is_ca: false,
        not_before: now.max(ca2.details.not_before),
        not_after: (now + life).min(ca2.details.not_after),
        issuer: String::new(),
    };
    let mut both = details.clone();
    if let Some(v6) = s.address6(&d.address) {
        both.networks.push(Prefix::new(IpAddr::V6(v6), BITS6)?);
    }
    let v2 = Certificate::sign(Version::V2, both, &public, Some(&ca2), &key)?;
    let v1 = Certificate::sign(Version::V1, details, &public, Some(&ca1), &key)?;
    d.certs = pair(&v2, &v1)?;
    for f in &d.certs.fingerprints {
        if !d.fingerprints.contains(f) {
            d.fingerprints.push(f.clone());
        }
    }
    Ok(())
}

fn life_of(kind: &str) -> i64 {
    if kind == "fusion" {
        FUSION_LIFE
    } else {
        DEVICE_LIFE
    }
}

fn groups_of(kind: &str) -> Vec<String> {
    match kind {
        "fusion" => vec![GROUP_FUSION.into()],
        k => vec![GROUP_DEVICE.into(), k.into()],
    }
}

/// This machine in the mesh: made (with its key) the first time.
fn ensure_this(home: &Path, s: &mut State, now: i64) -> Done<()> {
    if s.devices.iter().any(|d| d.id == THIS) {
        return Ok(());
    }
    let (private, public) = match secret(home, HOST_KEY)? {
        Some(t) => host_key_from_pem(&t)?,
        None => {
            let (private, public) = cert::x25519_keypair()?;
            keep_secret(
                home,
                HOST_KEY,
                &cert::pem(cert::X25519_PRIVATE_BANNER, &private),
            )?;
            (private, public)
        }
    };
    let _ = private;
    let IpAddr::V4(base) = s.network()?.addr else {
        return Err(Problem::bad("the mesh's network must be IPv4"));
    };
    let first = Ipv4Addr::from(u32::from(base) + 1);
    if s.devices.iter().any(|d| d.address == first.to_string()) {
        return Err(Problem::server(format!(
            "{first} (this machine's address) is taken"
        )));
    }
    let name = "This Fusion".to_string();
    let mut d = Device {
        id: THIS.into(),
        name,
        kind: "fusion".into(),
        address: first.to_string(),
        groups: vec![GROUP_FUSION.into(), GROUP_LIGHTHOUSE.into()],
        public_key: hex::encode(public),
        added: now,
        ..Device::default()
    };
    sign_device(home, s, &mut d, now, FUSION_LIFE)?;
    s.devices.insert(0, d);
    Ok(())
}

/// This machine's X25519 key pair from its PEM.
pub fn host_key_from_pem(text: &str) -> Done<([u8; 32], [u8; 32])> {
    let (banner, b) = cert::pem_blocks(text)?
        .into_iter()
        .next()
        .ok_or_else(|| Problem::server("the mesh key is empty"))?;
    if banner != cert::X25519_PRIVATE_BANNER {
        return Err(Problem::server("the mesh key isn't an X25519 private key"));
    }
    let private = <[u8; 32]>::try_from(b.as_slice())
        .map_err(|_| Problem::server("the mesh key isn't 32 bytes"))?;
    let public =
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(private)).to_bytes();
    Ok((private, public))
}

/// Turn the mesh on or off. On makes the CA and this machine's certificate the first time.
pub fn enable(home: &Path, on: bool, now: i64) -> Done<State> {
    change(home, |s| {
        // a member of another Fusion's mesh turns its tunnel on and off without a CA of its own
        if on && s.member.is_none() {
            ensure_ca(home, s, now)?;
            ensure_this(home, s, now)?;
        }
        s.settings.enabled = on;
        Ok(s.clone())
    })
}

/// IPv6 addresses inside the mesh, on or off (ADR-168). This machine has its new certificate at once, the
/// others when theirs is renewed.
pub fn set_ipv6(home: &Path, on: bool, now: i64) -> Done<State> {
    change(home, |s| {
        if on && s.ca.is_some() && s.network6.is_none() {
            return Err(Problem::bad(
                "this mesh was made before Fusion had IPv6 inside it, and its certificate authority allows IPv4 only. \
                 Reset the mesh to have IPv6: every device then joins again",
            ));
        }
        s.settings.ipv6 = on;
        if let Some(i) = s.devices.iter().position(|d| d.id == THIS) {
            let mut d = s.devices[i].clone();
            sign_device(home, s, &mut d, now, FUSION_LIFE)?;
            s.devices[i] = d;
        }
        Ok(s.clone())
    })
}

/// Change the settings (port, public addresses). The network can change only while nothing was signed.
pub fn set(
    home: &Path,
    port: Option<u16>,
    public: Option<Vec<String>>,
    network: Option<String>,
) -> Done<State> {
    change(home, |s| {
        if let Some(p) = port {
            if p == 0 {
                return Err(Problem::bad("the port must be 1 to 65535"));
            }
            s.settings.port = p;
        }
        if let Some(list) = public {
            let mut clean = Vec::new();
            for a in list {
                let a = a.trim().to_string();
                if a.is_empty() {
                    continue;
                }
                let (host, port) = a.rsplit_once(':').ok_or_else(|| {
                    Problem::bad(format!("{a:?}: give host:port, like home.example.com:4242"))
                })?;
                if host.is_empty() || port.parse::<u16>().map_or(true, |p| p == 0) {
                    return Err(Problem::bad(format!(
                        "{a:?}: give host:port, like home.example.com:4242"
                    )));
                }
                clean.push(a);
            }
            s.settings.public_addresses = clean;
        }
        if let Some(n) = network {
            if s.ca.is_some() {
                return Err(Problem::bad(
                    "the network can't change once certificates are signed: every device would need new ones",
                ));
            }
            let old = std::mem::replace(&mut s.network, n);
            if let Err(e) = s.network() {
                s.network = old;
                return Err(e);
            }
            s.network = s.network()?.to_string();
        }
        Ok(s.clone())
    })
}

/// What [`add_device`] answers: the device, and its private key when Fusion made it (shown once, never kept).
pub struct Added {
    pub device: Device,
    pub private_key_pem: Option<String>,
}

/// Sign a new device. `public_key` is what the device shared (Mobile Nebula: "Share public key"); without it Fusion
/// makes the key pair and hands the private key over once.
pub fn add_device(
    home: &Path,
    name: &str,
    kind: &str,
    public_key: Option<&str>,
    now: i64,
) -> Done<Added> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Problem::bad("give the device a name, like \"My phone\""));
    }
    if !KINDS.contains(&kind) {
        return Err(Problem::bad(format!(
            "the kind is one of {}",
            KINDS.join(", ")
        )));
    }
    let (public, private_pem) = match public_key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => (cert::parse_host_public_key(k)?, None),
        None => {
            let (private, public) = cert::x25519_keypair()?;
            (
                public,
                Some(cert::pem(cert::X25519_PRIVATE_BANNER, &private)),
            )
        }
    };
    let device = change(home, |s| {
        ensure_ca(home, s, now)?;
        ensure_this(home, s, now)?;
        let hex_key = hex::encode(public);
        if let Some(d) = s.devices.iter().find(|d| d.public_key == hex_key) {
            return Err(Problem::bad(format!("that key is already {:?}'s", d.name)));
        }
        let mut d = Device {
            id: new_id(name, &s.devices),
            name: name.into(),
            kind: kind.into(),
            address: s.next_address()?.to_string(),
            groups: groups_of(kind),
            public_key: hex_key,
            added: now,
            ..Device::default()
        };
        sign_device(home, s, &mut d, now, life_of(kind))?;
        s.devices.push(d.clone());
        Ok(d)
    })?;
    Ok(Added {
        device,
        private_key_pem: private_pem,
    })
}

fn new_id(name: &str, have: &[Device]) -> String {
    let mut base: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    base = base
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if base.is_empty() || base == THIS {
        base = "device".into();
    }
    let mut id = base.clone();
    let mut n = 2;
    while have.iter().any(|d| d.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Revoke a device (`on`), or restore it (undo).
pub fn revoke(home: &Path, id: &str, on: bool, now: i64) -> Done<Device> {
    if id == THIS {
        return Err(Problem::bad(
            "this machine can't revoke itself; turn the mesh off instead",
        ));
    }
    change(home, |s| {
        let d = s.device_mut(id)?;
        d.revoked = if on {
            Some(d.revoked.unwrap_or(now))
        } else {
            None
        };
        Ok(d.clone())
    })
}

/// Forget a revoked device once its certificate has expired: its certificates are on the blocklist only while it's
/// listed, so until then it stays.
pub fn remove(home: &Path, id: &str, now: i64) -> Done<()> {
    change(home, |s| {
        let d = s.device(id)?;
        if d.revoked.is_none() {
            return Err(Problem::bad(
                "revoke the device first; then it can be removed",
            ));
        }
        if d.certs.not_after > now {
            return Err(Problem::bad(
                "a revoked device stays listed until its certificate expires, so the blocklist keeps it out",
            ));
        }
        s.devices.retain(|d| d.id != id);
        Ok(())
    })
}

/// Rename a device (the name in its next certificate).
pub fn rename(home: &Path, id: &str, name: &str) -> Done<Device> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Problem::bad("give the device a name"));
    }
    change(home, |s| {
        let d = s.device_mut(id)?;
        d.name = name.into();
        Ok(d.clone())
    })
}

/// Sign a new certificate for a device now (a phone whose year is nearly up scans the new one).
pub fn renew(home: &Path, id: &str, now: i64) -> Done<Device> {
    change(home, |s| {
        let mut d = s.device(id)?.clone();
        if d.revoked.is_some() {
            return Err(Problem::bad("the device is revoked; restore it first"));
        }
        let life = life_of(&d.kind);
        sign_device(home, s, &mut d, now, life)?;
        *s.device_mut(id)? = d.clone();
        Ok(d)
    })
}

/// Renew every Fusion machine's certificate with less than a third of its life left; the ids renewed.
pub fn renew_due(home: &Path, now: i64) -> Done<Vec<String>> {
    let s = load(home)?;
    if s.ca.is_none() {
        return Ok(Vec::new());
    }
    let due: Vec<String> = s
        .devices
        .iter()
        .filter(|d| d.kind == "fusion" && d.revoked.is_none())
        .filter(|d| {
            let life = (d.certs.not_after - d.certs.not_before).max(1);
            d.certs.not_after - now < life / 3
        })
        .map(|d| d.id.clone())
        .collect();
    for id in &due {
        renew(home, id, now)?;
    }
    Ok(due)
}

/// Throw the mesh away: the CA, its key, this machine's key and every device. Only while it's off.
pub fn reset(home: &Path) -> Done<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let s = load(home)?;
    if s.settings.enabled {
        return Err(Problem::bad("turn the mesh off before resetting it"));
    }
    for rel in [CA_KEY, HOST_KEY] {
        fusion_config::vault::remove(home, rel)
            .map_err(|e| Problem::server(format!("can't remove {rel}: {e}")))?;
    }
    match std::fs::remove_file(home.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Problem::server(e.to_string())),
        _ => Ok(()),
    }
}

/// Whether nodes join this machine's mesh by themselves (Settings › Mesh, on by default).
pub fn set_auto_nodes(home: &Path, on: bool) -> Done<()> {
    change(home, |s| {
        s.settings.auto_nodes = on;
        Ok(())
    })
}

/// This machine's public key (hex) to be signed into another Fusion's mesh, made the first time (ADR-102). A machine
/// that runs its own mesh can't join another.
pub fn member_key(home: &Path) -> Done<String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let s = load(home)?;
    if s.ca.is_some() {
        return Err(Problem::bad(
            "this machine runs its own mesh, so it can't join another; reset its mesh first",
        ));
    }
    let public = match secret(home, HOST_KEY)? {
        Some(t) => host_key_from_pem(&t)?.1,
        None => {
            let (private, public) = cert::x25519_keypair()?;
            keep_secret(
                home,
                HOST_KEY,
                &cert::pem(cert::X25519_PRIVATE_BANNER, &private),
            )?;
            public
        }
    };
    Ok(hex::encode(public))
}

/// Joins (or renews this machine in) another Fusion's mesh: checks the certificate is for this machine's key and
/// signed by the CA given, then keeps it and turns the tunnel on.
pub fn join(home: &Path, m: Member, now: i64) -> Done<()> {
    let key = secret(home, HOST_KEY)?
        .ok_or_else(|| Problem::bad("this machine has no mesh key yet; ask for it first"))?;
    let (_, public) = host_key_from_pem(&key)?;
    let mine = Certificate::from_pem_all(&m.certs.pem())?;
    let cas = Certificate::from_pem_all(&m.ca)?;
    if mine.is_empty() || cas.is_empty() {
        return Err(Problem::bad("the hub sent no certificates"));
    }
    for c in &mine {
        if c.public_key != public {
            return Err(Problem::bad("the certificate isn't for this machine's key"));
        }
        let signed = cas.iter().any(|ca| {
            ca.version == c.version
                && ca.fingerprint().is_ok_and(|f| f == c.details.issuer)
                && c.check_signature(&ca.public_key)
        });
        if !signed {
            return Err(Problem::bad(
                "the certificate isn't signed by the mesh's CA",
            ));
        }
        if c.expired(now) {
            return Err(Problem::bad("the certificate has expired"));
        }
    }
    Prefix::parse(&m.network)?;
    change(home, |s| {
        if s.ca.is_some() {
            return Err(Problem::bad(
                "this machine runs its own mesh, so it can't join another",
            ));
        }
        s.network = m.network.clone();
        s.member = Some(m);
        s.settings.enabled = true;
        Ok(())
    })
}

/// Leaves another Fusion's mesh (the hub revoked this machine, or the owner asked).
pub fn leave(home: &Path) -> Done<()> {
    change(home, |s| {
        if s.member.take().is_some() && s.ca.is_none() {
            s.settings.enabled = false;
        }
        Ok(())
    })
}

/// The hub's side of a node joining (ADR-102): signs `public_key` as a Fusion machine named `name` (or renews the
/// one already signed for it) and answers what the node keeps. `at` are where the node reaches this machine's
/// lighthouse; the node adds the address it sees this machine at.
pub fn sign_member(
    home: &Path,
    name: &str,
    public_key: &str,
    at: Vec<String>,
    now: i64,
) -> Done<Member> {
    let s = load(home)?;
    if !s.settings.enabled {
        return Err(Problem::bad("the mesh is off"));
    }
    let key = hex::encode(cert::parse_host_public_key(public_key)?);
    let known = s.devices.iter().find(|d| d.public_key == key).cloned();
    let d = match known {
        Some(d) if d.revoked.is_some() => {
            return Err(Problem::bad(format!(
                "{:?} was revoked from the mesh",
                d.name
            )));
        }
        Some(d) => {
            let life = (d.certs.not_after - d.certs.not_before).max(1);
            if d.certs.not_after - now < life / 3 {
                renew(home, &d.id, now)?
            } else {
                d
            }
        }
        None => add_device(home, name, "fusion", Some(public_key), now)?.device,
    };
    let s = load(home)?;
    let this = s.device(THIS)?;
    let ca =
        s.ca.as_ref()
            .ok_or_else(|| Problem::server("the mesh has no CA yet"))?;
    Ok(Member {
        hub: this.name.clone(),
        network: s.network.clone(),
        ca: ca.certs.pem(),
        certs: d.certs.clone(),
        address: d.address.clone(),
        lighthouses: vec![Lighthouse {
            address: this.address.clone(),
            at: if s.settings.public_addresses.is_empty() {
                at
            } else {
                s.settings.public_addresses.clone()
            },
        }],
        blocklist: s.blocklist(),
        joined: now,
        hub_node: String::new(),
    })
}

/// This machine's private key, for the tunnel and for a config written for it.
pub fn this_private_key(home: &Path) -> Done<Option<String>> {
    secret(home, HOST_KEY)
}

/// Renew this machine's (and other Fusion machines') certificates as they come due: now, then every six hours, on a
/// thread of its own. Nothing happens in a home that never used the mesh.
pub fn keep_renewed(home: std::path::PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("mesh-renew".into())
        .spawn(move || {
            loop {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                match renew_due(&home, now) {
                    Ok(ids) if !ids.is_empty() => {
                        eprintln!("mesh: renewed the certificates of {}", ids.join(", "))
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("mesh: can't renew certificates: {e}"),
                }
                std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
            }
        });
    if let Err(e) = spawned {
        eprintln!("mesh: can't start renewing certificates: {e}");
    }
}
