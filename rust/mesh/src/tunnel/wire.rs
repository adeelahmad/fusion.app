//! What travels between Nebula hosts, byte for byte as slackhq/nebula v1.12 (MIT): the 16-byte header
//! (`header/header.go`), the handshake payload (`handshake/payload.go`) and the lighthouse's `NebulaMeta`
//! (`nebula.proto`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::cert::{CertError, Pb, pb_bytes, varint};

type Result<T> = std::result::Result<T, CertError>;

fn bad(m: &str) -> CertError {
    CertError(m.to_string())
}

/// The header's length.
pub const HEADER_LEN: usize = 16;
/// The only header version there is.
pub const VERSION: u8 = 1;

/// Message types (`header.MessageType`).
pub const HANDSHAKE: u8 = 0;
pub const MESSAGE: u8 = 1;
pub const RECV_ERROR: u8 = 2;
pub const LIGHTHOUSE: u8 = 3;
pub const TEST: u8 = 4;
pub const CLOSE_TUNNEL: u8 = 5;
pub const CONTROL: u8 = 6;

/// Subtypes: a handshake's pattern (IX is 0), a test's request and reply.
pub const HANDSHAKE_IX: u8 = 0;
pub const TEST_REQUEST: u8 = 0;
pub const TEST_REPLY: u8 = 1;

/// `| version:4 type:4 | subtype:8 | reserved:16 | remote index:32 | message counter:64 |`, big-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    pub kind: u8,
    pub subtype: u8,
    pub remote_index: u32,
    pub counter: u64,
}

impl Header {
    pub fn new(kind: u8, subtype: u8, remote_index: u32, counter: u64) -> Header {
        Header {
            version: VERSION,
            kind,
            subtype,
            remote_index,
            counter,
        }
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0] = (self.version << 4) | (self.kind & 0x0f);
        b[1] = self.subtype;
        b[4..8].copy_from_slice(&self.remote_index.to_be_bytes());
        b[8..16].copy_from_slice(&self.counter.to_be_bytes());
        b
    }

    pub fn parse(b: &[u8]) -> Option<Header> {
        let h = b.get(..HEADER_LEN)?;
        Some(Header {
            version: h[0] >> 4,
            kind: h[0] & 0x0f,
            subtype: h[1],
            remote_index: u32::from_be_bytes([h[4], h[5], h[6], h[7]]),
            counter: u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]),
        })
    }
}

/// `NebulaHandshakeDetails` inside `NebulaHandshake` (field 1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Payload {
    pub cert: Vec<u8>,
    pub initiator_index: u32,
    pub responder_index: u32,
    /// Unix nanoseconds.
    pub time: u64,
    pub cert_version: u32,
}

fn pb_varint(out: &mut Vec<u8>, field: u64, v: u64) {
    if v != 0 {
        varint(out, field << 3);
        varint(out, v);
    }
}

fn u32_of(v: u64) -> Result<u32> {
    u32::try_from(v).map_err(|_| bad("protobuf: a number is too big"))
}

impl Payload {
    pub fn encode(&self) -> Vec<u8> {
        let mut d = Vec::new();
        if !self.cert.is_empty() {
            pb_bytes(&mut d, 1, &self.cert);
        }
        pb_varint(&mut d, 2, u64::from(self.initiator_index));
        pb_varint(&mut d, 3, u64::from(self.responder_index));
        pb_varint(&mut d, 5, self.time);
        pb_varint(&mut d, 8, u64::from(self.cert_version));
        let mut out = Vec::new();
        pb_bytes(&mut out, 1, &d);
        out
    }

    pub fn decode(b: &[u8]) -> Result<Payload> {
        let mut p = Payload::default();
        let mut outer = Pb { b };
        while let Some((f, w)) = outer.field()? {
            if (f, w) != (1, 2) {
                outer.skip(w)?;
                continue;
            }
            let mut d = Pb { b: outer.bytes()? };
            while let Some((f, w)) = d.field()? {
                match (f, w) {
                    (1, 2) => p.cert = d.bytes()?.to_vec(),
                    (2, 0) => p.initiator_index = u32_of(d.varint()?)?,
                    (3, 0) => p.responder_index = u32_of(d.varint()?)?,
                    (5, 0) => p.time = d.varint()?,
                    (8, 0) => p.cert_version = u32_of(d.varint()?)?,
                    (1 | 2 | 3 | 5 | 8, _) => {
                        return Err(bad("handshake: a field has the wrong type"));
                    }
                    _ => d.skip(w)?,
                }
            }
        }
        Ok(p)
    }
}

/// `NebulaMeta.MessageType`.
pub const HOST_QUERY: u64 = 1;
pub const HOST_QUERY_REPLY: u64 = 2;
pub const HOST_UPDATE_NOTIFICATION: u64 = 3;
pub const HOST_PUNCH_NOTIFICATION: u64 = 5;
pub const HOST_UPDATE_NOTIFICATION_ACK: u64 = 10;

/// `NebulaMeta` with its `NebulaMetaDetails`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub kind: u64,
    /// v1 hosts name an address in this (`OldVpnAddr`, big-endian IPv4).
    pub old_vpn_addr: u32,
    /// v2 hosts in this (`VpnAddr`).
    pub vpn_addr: Option<IpAddr>,
    pub addresses: Vec<SocketAddr>,
    pub counter: u32,
    /// Hosts that relay for the one named (`OldRelayVpnAddrs` for v1 hosts, `RelayVpnAddrs` for v2).
    pub relays: Vec<IpAddr>,
    /// Which of the two the relays go in.
    pub relays_v1: bool,
}

fn hi_lo(a: &Ipv6Addr) -> (u64, u64) {
    let o = a.octets();
    let mut hi = [0u8; 8];
    let mut lo = [0u8; 8];
    hi.copy_from_slice(&o[..8]);
    lo.copy_from_slice(&o[8..]);
    (u64::from_be_bytes(hi), u64::from_be_bytes(lo))
}

fn from_hi_lo(hi: u64, lo: u64) -> IpAddr {
    let mut o = [0u8; 16];
    o[..8].copy_from_slice(&hi.to_be_bytes());
    o[8..].copy_from_slice(&lo.to_be_bytes());
    let a = Ipv6Addr::from(o);
    match a.to_ipv4_mapped() {
        Some(v4) => IpAddr::V4(v4),
        None => IpAddr::V6(a),
    }
}

fn addr_message(a: &IpAddr) -> Vec<u8> {
    let six = match a {
        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
        IpAddr::V6(v6) => *v6,
    };
    let (hi, lo) = hi_lo(&six);
    let mut out = Vec::new();
    pb_varint(&mut out, 1, hi);
    pb_varint(&mut out, 2, lo);
    out
}

impl Meta {
    /// The address the message names and the certificate version its sender speaks
    /// (`GetVpnAddrAndVersion`): `OldVpnAddr` is v1, `VpnAddr` v2.
    pub fn vpn_addr_and_version(&self) -> Option<(IpAddr, u32)> {
        if self.old_vpn_addr != 0 {
            Some((IpAddr::V4(Ipv4Addr::from(self.old_vpn_addr)), 1))
        } else {
            self.vpn_addr.map(|a| (a, 2))
        }
    }

    /// Names `addr` the way a host of `version` reads it.
    pub fn set_vpn_addr(&mut self, addr: IpAddr, version: u32) {
        match (version, addr) {
            (1, IpAddr::V4(a)) => self.old_vpn_addr = u32::from(a),
            _ => self.vpn_addr = Some(addr),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut d = Vec::new();
        pb_varint(&mut d, 1, u64::from(self.old_vpn_addr));
        for a in &self.addresses {
            if let IpAddr::V4(v4) = a.ip() {
                let mut m = Vec::new();
                pb_varint(&mut m, 1, u64::from(u32::from(v4)));
                pb_varint(&mut m, 2, u64::from(a.port()));
                pb_bytes(&mut d, 2, &m);
            }
        }
        pb_varint(&mut d, 3, u64::from(self.counter));
        for a in &self.addresses {
            if let IpAddr::V6(v6) = a.ip() {
                let (hi, lo) = hi_lo(&v6);
                let mut m = Vec::new();
                pb_varint(&mut m, 1, hi);
                pb_varint(&mut m, 2, lo);
                pb_varint(&mut m, 3, u64::from(a.port()));
                pb_bytes(&mut d, 4, &m);
            }
        }
        for r in &self.relays {
            match r {
                IpAddr::V4(v4) if self.relays_v1 => pb_varint(&mut d, 5, u64::from(u32::from(*v4))),
                _ => {}
            }
        }
        if let Some(a) = &self.vpn_addr {
            pb_bytes(&mut d, 6, &addr_message(a));
        }
        if !self.relays_v1 {
            for r in &self.relays {
                pb_bytes(&mut d, 7, &addr_message(r));
            }
        }
        let mut out = Vec::new();
        pb_varint(&mut out, 1, self.kind);
        // the details are always there, even empty: nebula drops a message without them
        pb_bytes(&mut out, 2, &d);
        out
    }

    /// `None` details (a message nebula would drop) is an error too.
    pub fn decode(b: &[u8]) -> Result<Meta> {
        let mut m = Meta::default();
        let mut details = None;
        let mut outer = Pb { b };
        while let Some((f, w)) = outer.field()? {
            match (f, w) {
                (1, 0) => m.kind = outer.varint()?,
                (2, 2) => details = Some(outer.bytes()?),
                _ => outer.skip(w)?,
            }
        }
        let details = details.ok_or_else(|| bad("lighthouse: the message has no details"))?;
        let mut d = Pb { b: details };
        while let Some((f, w)) = d.field()? {
            match (f, w) {
                (1, 0) => m.old_vpn_addr = u32_of(d.varint()?)?,
                (3, 0) => m.counter = u32_of(d.varint()?)?,
                (2, 2) => {
                    let (mut ip, mut port) = (0u32, 0u32);
                    let mut x = Pb { b: d.bytes()? };
                    while let Some((f, w)) = x.field()? {
                        match (f, w) {
                            (1, 0) => ip = u32_of(x.varint()?)?,
                            (2, 0) => port = u32_of(x.varint()?)?,
                            _ => x.skip(w)?,
                        }
                    }
                    if let Ok(port) = u16::try_from(port) {
                        m.addresses
                            .push(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port));
                    }
                }
                (4, 2) => {
                    let (mut hi, mut lo, mut port) = (0u64, 0u64, 0u32);
                    let mut x = Pb { b: d.bytes()? };
                    while let Some((f, w)) = x.field()? {
                        match (f, w) {
                            (1, 0) => hi = x.varint()?,
                            (2, 0) => lo = x.varint()?,
                            (3, 0) => port = u32_of(x.varint()?)?,
                            _ => x.skip(w)?,
                        }
                    }
                    if let Ok(port) = u16::try_from(port) {
                        m.addresses.push(SocketAddr::new(from_hi_lo(hi, lo), port));
                    }
                }
                (6 | 7, 2) => {
                    let (mut hi, mut lo) = (0u64, 0u64);
                    let mut x = Pb { b: d.bytes()? };
                    while let Some((f, w)) = x.field()? {
                        match (f, w) {
                            (1, 0) => hi = x.varint()?,
                            (2, 0) => lo = x.varint()?,
                            _ => x.skip(w)?,
                        }
                    }
                    if f == 6 {
                        m.vpn_addr = Some(from_hi_lo(hi, lo));
                    } else {
                        m.relays.push(from_hi_lo(hi, lo));
                    }
                }
                (5, 0) => {
                    m.relays
                        .push(IpAddr::V4(Ipv4Addr::from(u32_of(d.varint()?)?)));
                    m.relays_v1 = true;
                }
                (5, 2) => {
                    // packed
                    let mut x = Pb { b: d.bytes()? };
                    while !x.b.is_empty() {
                        m.relays
                            .push(IpAddr::V4(Ipv4Addr::from(u32_of(x.varint()?)?)));
                    }
                    m.relays_v1 = true;
                }
                _ => d.skip(w)?,
            }
        }
        Ok(m)
    }
}

/// `NebulaControl.MessageType`: relays.
pub const CREATE_RELAY_REQUEST: u64 = 1;
pub const CREATE_RELAY_RESPONSE: u64 = 2;
/// The `Message` subtype of a packet carried through a relay.
pub const MESSAGE_RELAY: u8 = 1;

/// `NebulaControl`: asking a host to relay, and its answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Control {
    pub kind: u64,
    pub initiator_relay_index: u32,
    pub responder_relay_index: u32,
    /// The two ends: v1 hosts name them in the old fields, v2 hosts in the new ones.
    pub relay_to: Option<IpAddr>,
    pub relay_from: Option<IpAddr>,
    pub v1: bool,
}

impl Control {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        pb_varint(&mut out, 1, self.kind);
        pb_varint(&mut out, 2, u64::from(self.initiator_relay_index));
        pb_varint(&mut out, 3, u64::from(self.responder_relay_index));
        let v4 = |a: &Option<IpAddr>| match a {
            Some(IpAddr::V4(x)) => u64::from(u32::from(*x)),
            _ => 0,
        };
        if self.v1 {
            pb_varint(&mut out, 4, v4(&self.relay_to));
            pb_varint(&mut out, 5, v4(&self.relay_from));
        } else {
            if let Some(a) = &self.relay_to {
                pb_bytes(&mut out, 6, &addr_message(a));
            }
            if let Some(a) = &self.relay_from {
                pb_bytes(&mut out, 7, &addr_message(a));
            }
        }
        out
    }

    pub fn decode(b: &[u8]) -> Result<Control> {
        let mut c = Control::default();
        let mut p = Pb { b };
        while let Some((f, w)) = p.field()? {
            match (f, w) {
                (1, 0) => c.kind = p.varint()?,
                (2, 0) => c.initiator_relay_index = u32_of(p.varint()?)?,
                (3, 0) => c.responder_relay_index = u32_of(p.varint()?)?,
                (4 | 5, 0) => {
                    let a = u32_of(p.varint()?)?;
                    if a != 0 {
                        c.v1 = true;
                        let a = Some(IpAddr::V4(Ipv4Addr::from(a)));
                        if f == 4 {
                            c.relay_to = a;
                        } else {
                            c.relay_from = a;
                        }
                    }
                }
                (6 | 7, 2) => {
                    let (mut hi, mut lo) = (0u64, 0u64);
                    let mut x = Pb { b: p.bytes()? };
                    while let Some((g, w)) = x.field()? {
                        match (g, w) {
                            (1, 0) => hi = x.varint()?,
                            (2, 0) => lo = x.varint()?,
                            _ => x.skip(w)?,
                        }
                    }
                    let a = Some(from_hi_lo(hi, lo));
                    if f == 6 {
                        c.relay_to = a;
                    } else {
                        c.relay_from = a;
                    }
                }
                _ => p.skip(w)?,
            }
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        let h = Header::new(TEST, TEST_REPLY, 0xdead_beef, 0x0102_0304_0506_0708);
        let b = h.encode();
        assert_eq!(b[0], 0x14);
        assert_eq!(b[1], 1);
        assert_eq!(Header::parse(&b), Some(h));
        assert_eq!(Header::parse(&b[..15]), None);
    }

    #[test]
    fn controls_round_trip_both_versions() {
        let a = Some(IpAddr::V4(Ipv4Addr::new(10, 73, 0, 2)));
        let b = Some(IpAddr::V4(Ipv4Addr::new(10, 73, 0, 3)));
        for v1 in [true, false] {
            let c = Control {
                kind: CREATE_RELAY_REQUEST,
                initiator_relay_index: 77,
                responder_relay_index: 0,
                relay_to: a,
                relay_from: b,
                v1,
            };
            assert_eq!(Control::decode(&c.encode()).ok(), Some(c));
        }
    }

    #[test]
    fn relays_in_lighthouse_replies_round_trip() {
        for v1 in [true, false] {
            let mut m = Meta {
                kind: HOST_QUERY_REPLY,
                relays: vec![IpAddr::V4(Ipv4Addr::new(10, 73, 0, 1))],
                relays_v1: v1,
                ..Meta::default()
            };
            m.set_vpn_addr(
                IpAddr::V4(Ipv4Addr::new(10, 73, 0, 2)),
                if v1 { 1 } else { 2 },
            );
            assert_eq!(Meta::decode(&m.encode()).ok(), Some(m));
        }
    }

    #[test]
    fn payload_round_trips() {
        let p = Payload {
            cert: vec![1, 2, 3],
            initiator_index: 7,
            responder_index: 9,
            time: 1_700_000_000_000_000_000,
            cert_version: 2,
        };
        assert_eq!(Payload::decode(&p.encode()).ok(), Some(p));
    }

    #[test]
    fn meta_round_trips_both_versions() {
        let mut m = Meta {
            kind: HOST_QUERY_REPLY,
            addresses: vec![
                "192.0.2.4:4242".parse().unwrap_or_else(|_| unreachable!()),
                "[2001:db8::1]:4243"
                    .parse()
                    .unwrap_or_else(|_| unreachable!()),
            ],
            ..Meta::default()
        };
        m.set_vpn_addr(IpAddr::V4(Ipv4Addr::new(10, 73, 0, 2)), 2);
        let back = Meta::decode(&m.encode()).ok();
        assert_eq!(back.as_ref(), Some(&m));
        assert_eq!(
            back.and_then(|b| b.vpn_addr_and_version()),
            Some((IpAddr::V4(Ipv4Addr::new(10, 73, 0, 2)), 2))
        );
        let mut v1 = Meta {
            kind: HOST_UPDATE_NOTIFICATION_ACK,
            ..Meta::default()
        };
        v1.set_vpn_addr(IpAddr::V4(Ipv4Addr::new(10, 73, 0, 3)), 1);
        assert_eq!(
            Meta::decode(&v1.encode())
                .ok()
                .and_then(|b| b.vpn_addr_and_version()),
            Some((IpAddr::V4(Ipv4Addr::new(10, 73, 0, 3)), 1))
        );
        // an empty v2 ack still carries (empty) details
        let ack = Meta {
            kind: HOST_UPDATE_NOTIFICATION_ACK,
            ..Meta::default()
        };
        assert_eq!(ack.encode(), vec![0x08, 10, 0x12, 0]);
        assert!(Meta::decode(&[0x08, 10]).is_err());
    }
}
