//! Nebula certificates, both versions, byte for byte as slackhq/nebula v1.12 (MIT) writes them (`cert/cert_v1.go`,
//! `cert/cert_v2.go`, `cert/sign.go`, `cert/pem.go`), so the real `nebula`, `nebula-cert` and Mobile Nebula accept
//! what Fusion signs and Fusion reads what they wrote (`tests/interop.rs` checks both ways against nebula built from
//! its source).
//!
//! - **v2** (the default since nebula 1.10): ASN.1 DER. The signature covers the raw `Details` element, one byte for
//!   the curve and the public key; the fingerprint is SHA-256 over those and the signature.
//! - **v1** (deprecated upstream, kept for older peers): protobuf. The signature covers the encoded details; the
//!   fingerprint is SHA-256 over the whole encoded certificate.
//!
//! Only Curve25519 is made or read (Ed25519 signatures, X25519 host keys); P-256 certificates are refused.

use std::cmp::Ordering;
use std::fmt;
use std::net::IpAddr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

/// The PEM banners (`cert/pem.go`).
pub const CERT_V1_BANNER: &str = "NEBULA CERTIFICATE";
pub const CERT_V2_BANNER: &str = "NEBULA CERTIFICATE V2";
pub const X25519_PRIVATE_BANNER: &str = "NEBULA X25519 PRIVATE KEY";
pub const X25519_PUBLIC_BANNER: &str = "NEBULA X25519 PUBLIC KEY";
pub const ED25519_PRIVATE_BANNER: &str = "NEBULA ED25519 PRIVATE KEY";
pub const ED25519_PUBLIC_BANNER: &str = "NEBULA ED25519 PUBLIC KEY";

const MAX_CERT_SIZE: usize = 65536;
const MAX_NAME: usize = 253;

/// What went wrong reading or making a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertError(pub String);

impl fmt::Display for CertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CertError {}

fn bad(m: impl Into<String>) -> CertError {
    CertError(m.into())
}

pub type Result<T> = std::result::Result<T, CertError>;

/// The certificate format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    V1 = 1,
    V2 = 2,
}

/// An address and its prefix length (Go's `netip.Prefix`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Prefix {
    pub addr: IpAddr,
    pub bits: u8,
}

impl Prefix {
    pub fn new(addr: IpAddr, bits: u8) -> Result<Prefix> {
        let max = if addr.is_ipv4() { 32 } else { 128 };
        if bits > max {
            return Err(bad(format!(
                "{addr}/{bits}: the prefix is longer than the address"
            )));
        }
        Ok(Prefix { addr, bits })
    }

    /// `10.73.0.1/16`.
    pub fn parse(s: &str) -> Result<Prefix> {
        let (a, b) = s.trim().split_once('/').ok_or_else(|| {
            bad(format!(
                "{s:?} isn't an address with a prefix, like 10.73.0.1/16"
            ))
        })?;
        let addr: IpAddr = a
            .parse()
            .map_err(|_| bad(format!("{a:?} isn't an IP address")))?;
        let bits: u8 = b
            .parse()
            .map_err(|_| bad(format!("{b:?} isn't a prefix length")))?;
        Prefix::new(addr, bits)
    }

    fn octets(&self) -> Vec<u8> {
        match self.addr {
            IpAddr::V4(a) => a.octets().to_vec(),
            IpAddr::V6(a) => a.octets().to_vec(),
        }
    }

    /// `netip.Prefix.MarshalBinary`: the address, then one byte of prefix length.
    fn binary(&self) -> Vec<u8> {
        let mut v = self.octets();
        v.push(self.bits);
        v
    }

    fn from_binary(b: &[u8]) -> Result<Prefix> {
        let (addr, bits) = match b.len() {
            5 => (
                IpAddr::from(<[u8; 4]>::try_from(&b[..4]).map_err(|_| bad("network"))?),
                b[4],
            ),
            17 => (
                IpAddr::from(<[u8; 16]>::try_from(&b[..16]).map_err(|_| bad("network"))?),
                b[16],
            ),
            _ => return Err(bad("a network is 5 or 17 bytes")),
        };
        Prefix::new(addr, bits)
    }

    /// The network this address is in (`10.73.0.0/16` for `10.73.0.1/16`).
    pub fn masked(&self) -> Prefix {
        let mut o = self.octets();
        let keep = self.bits as usize;
        for (i, byte) in o.iter_mut().enumerate() {
            let start = i * 8;
            if start >= keep {
                *byte = 0;
            } else if start + 8 > keep {
                *byte &= 0xffu8 << (8 - (keep - start));
            }
        }
        let addr = if o.len() == 4 {
            IpAddr::from(<[u8; 4]>::try_from(o.as_slice()).unwrap_or([0; 4]))
        } else {
            IpAddr::from(<[u8; 16]>::try_from(o.as_slice()).unwrap_or([0; 16]))
        };
        Prefix {
            addr,
            bits: self.bits,
        }
    }

    /// Whether `other`'s address is inside this network.
    pub fn contains(&self, other: &Prefix) -> bool {
        if self.addr.is_ipv4() != other.addr.is_ipv4() {
            return false;
        }
        Prefix {
            addr: other.addr,
            bits: self.bits,
        }
        .masked()
        .addr
            == self.masked().addr
    }
}

impl fmt::Display for Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.bits)
    }
}

/// Go's `comparePrefix`: v4 before v6, then by address, then by length.
fn compare_prefix(a: &Prefix, b: &Prefix) -> Ordering {
    let fam = |p: &Prefix| u8::from(p.addr.is_ipv6());
    fam(a)
        .cmp(&fam(b))
        .then_with(|| a.octets().cmp(&b.octets()))
        .then_with(|| a.bits.cmp(&b.bits))
}

/// What a certificate says, before it's signed (`TBSCertificate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub name: String,
    pub networks: Vec<Prefix>,
    pub unsafe_networks: Vec<Prefix>,
    pub groups: Vec<String>,
    pub is_ca: bool,
    /// Unix seconds.
    pub not_before: i64,
    pub not_after: i64,
    /// The signing CA's fingerprint, hex; empty for a CA.
    pub issuer: String,
}

/// A signed certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    pub version: Version,
    pub details: Details,
    /// 32 bytes: Ed25519 for a CA, X25519 for a host.
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
    /// v2: the `Details` element exactly as signed.
    raw_details: Vec<u8>,
}

impl Certificate {
    /// Signs `details` for `public_key`. With `ca` (the CA's certificate, of the same version, and its key) the
    /// certificate is a host's, inside the CA's limits; without it, `details` must be a CA's and is self-signed.
    pub fn sign(
        version: Version,
        mut details: Details,
        public_key: &[u8],
        ca: Option<&Certificate>,
        key: &SigningKey,
    ) -> Result<Certificate> {
        match ca {
            Some(ca) => {
                if details.is_ca {
                    return Err(bad("a CA can't sign another CA"));
                }
                if ca.version != version {
                    return Err(bad("the CA's certificate is another version"));
                }
                if ca.public_key != key.verifying_key().to_bytes() {
                    return Err(bad("the key isn't the CA's"));
                }
                ca.check_limits(&details)?;
                details.issuer = ca.fingerprint()?;
            }
            None => {
                if !details.is_ca {
                    return Err(bad("a self-signed certificate must be a CA's"));
                }
                details.issuer.clear();
            }
        }
        let mut c = Certificate {
            version,
            details,
            public_key: public_key.to_vec(),
            signature: Vec::new(),
            raw_details: Vec::new(),
        };
        c.validate()?;
        let signed = c.signed_bytes()?;
        c.signature = key.sign(&signed).to_bytes().to_vec();
        Ok(c)
    }

    /// `checkCAConstraints`: a host's certificate stays inside its CA's time, groups and networks.
    fn check_limits(&self, d: &Details) -> Result<()> {
        let ca = &self.details;
        if d.not_before < ca.not_before {
            return Err(bad("the certificate would start before its CA"));
        }
        if d.not_after > ca.not_after {
            return Err(bad("the certificate would outlive its CA"));
        }
        if !ca.groups.is_empty()
            && let Some(g) = d.groups.iter().find(|g| !ca.groups.contains(g))
        {
            return Err(bad(format!("the CA doesn't allow the group {g:?}")));
        }
        for (have, list, what) in [
            (&ca.networks, &d.networks, "network"),
            (&ca.unsafe_networks, &d.unsafe_networks, "unsafe network"),
        ] {
            if have.is_empty() {
                continue;
            }
            for n in list {
                if !have.iter().any(|c| c.bits <= n.bits && c.contains(n)) {
                    return Err(bad(format!("the CA doesn't allow the {what} {n}")));
                }
            }
        }
        Ok(())
    }

    /// `validate` (both versions): keys, addresses, order and duplicates.
    fn validate(&mut self) -> Result<()> {
        if self.public_key.len() != 32 {
            return Err(bad("the public key isn't 32 bytes"));
        }
        let d = &mut self.details;
        if d.name.is_empty() || d.name.len() > MAX_NAME {
            return Err(bad("the name must be 1 to 253 bytes"));
        }
        if !d.is_ca && d.networks.is_empty() {
            return Err(bad("a host's certificate needs an address"));
        }
        for n in d.networks.iter().chain(&d.unsafe_networks) {
            if self.version == Version::V1 && n.addr.is_ipv6() {
                return Err(bad(format!(
                    "a v1 certificate can't hold the IPv6 network {n}"
                )));
            }
            if let IpAddr::V6(a) = n.addr
                && a.to_ipv4_mapped().is_some()
            {
                return Err(bad(format!("4in6 networks aren't allowed: {n}")));
            }
        }
        if !d.is_ca && d.networks.iter().any(|n| n.addr.is_unspecified()) {
            return Err(bad("a host's address can't be the zero address"));
        }
        if self.version == Version::V2 {
            for list in [&mut d.networks, &mut d.unsafe_networks] {
                list.sort_by(compare_prefix);
                if list
                    .windows(2)
                    .any(|w| compare_prefix(&w[0], &w[1]) == Ordering::Equal)
                {
                    return Err(bad("a network is listed twice"));
                }
            }
        }
        Ok(())
    }

    /// The bytes the signature covers (`marshalForSigning`).
    fn signed_bytes(&mut self) -> Result<Vec<u8>> {
        match self.version {
            Version::V1 => Ok(v1_details(&self.details, &self.public_key)),
            Version::V2 => {
                self.raw_details = v2_details(&self.details)?;
                let mut b = self.raw_details.clone();
                b.push(0); // Curve25519
                b.extend_from_slice(&self.public_key);
                Ok(b)
            }
        }
    }

    /// Whether `ca_key` (an Ed25519 public key) signed this.
    pub fn check_signature(&self, ca_key: &[u8]) -> bool {
        let Ok(k) = <[u8; 32]>::try_from(ca_key) else {
            return false;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&k) else {
            return false;
        };
        let Ok(sig) = Signature::from_slice(&self.signature) else {
            return false;
        };
        let msg = match self.version {
            Version::V1 => v1_details(&self.details, &self.public_key),
            Version::V2 => {
                let mut b = self.raw_details.clone();
                b.push(0);
                b.extend_from_slice(&self.public_key);
                b
            }
        };
        vk.verify(&msg, &sig).is_ok()
    }

    /// Whether `t` (Unix seconds) is outside the certificate's life.
    pub fn expired(&self, t: i64) -> bool {
        self.details.not_before > t || self.details.not_after < t
    }

    /// The certificate as it's sent and kept.
    pub fn marshal(&self) -> Result<Vec<u8>> {
        match self.version {
            Version::V1 => {
                let mut out = Vec::new();
                pb_bytes(&mut out, 1, &v1_details(&self.details, &self.public_key));
                pb_bytes(&mut out, 2, &self.signature);
                Ok(out)
            }
            Version::V2 => {
                if self.raw_details.is_empty() {
                    return Err(bad("the certificate has no details"));
                }
                let mut inner = self.raw_details.clone();
                // the curve is left out when it's Curve25519 (the default)
                der(&mut inner, 0x82, &self.public_key);
                der(&mut inner, 0x83, &self.signature);
                let mut out = Vec::new();
                der(&mut out, 0x30, &inner);
                Ok(out)
            }
        }
    }

    /// PEM, as `nebula-cert` writes it.
    pub fn to_pem(&self) -> Result<String> {
        let banner = match self.version {
            Version::V1 => CERT_V1_BANNER,
            Version::V2 => CERT_V2_BANNER,
        };
        Ok(pem(banner, &self.marshal()?))
    }

    /// The fingerprint (hex SHA-256), which issuers and blocklists name.
    pub fn fingerprint(&self) -> Result<String> {
        let b = match self.version {
            Version::V1 => self.marshal()?,
            Version::V2 => {
                if self.raw_details.is_empty() {
                    return Err(bad("the certificate has no details"));
                }
                let mut b = self.raw_details.clone();
                b.push(0);
                b.extend_from_slice(&self.public_key);
                b.extend_from_slice(&self.signature);
                b
            }
        };
        Ok(hex::encode(Sha256::digest(&b)))
    }

    /// Reads one certificate, either version.
    pub fn unmarshal(version: Version, b: &[u8]) -> Result<Certificate> {
        if b.is_empty() || b.len() > MAX_CERT_SIZE {
            return Err(bad("the certificate is empty or too big"));
        }
        let mut c = match version {
            Version::V1 => v1_parse(b)?,
            Version::V2 => v2_parse(b)?,
        };
        c.validate()?;
        Ok(c)
    }

    /// The certificate as a handshake carries it (`MarshalForHandshakes`): without the public key, which the peer
    /// learns from the Noise handshake itself.
    pub fn marshal_for_handshake(&self) -> Result<Vec<u8>> {
        match self.version {
            Version::V1 => {
                let mut out = Vec::new();
                pb_bytes(&mut out, 1, &v1_details(&self.details, &[]));
                pb_bytes(&mut out, 2, &self.signature);
                Ok(out)
            }
            Version::V2 => {
                if self.raw_details.is_empty() {
                    return Err(bad("the certificate has no details"));
                }
                let mut inner = self.raw_details.clone();
                der(&mut inner, 0x83, &self.signature);
                let mut out = Vec::new();
                der(&mut out, 0x30, &inner);
                Ok(out)
            }
        }
    }

    /// A peer's certificate from its handshake (`Recombine`): the handshake form plus the peer's Noise static key.
    /// A handshake certificate that carries a public key of its own is refused.
    pub fn recombine(version: Version, b: &[u8], public_key: &[u8]) -> Result<Certificate> {
        if b.is_empty() || b.len() > MAX_CERT_SIZE {
            return Err(bad("the certificate is empty or too big"));
        }
        let mut c = match version {
            Version::V1 => v1_parse(b)?,
            Version::V2 => v2_parse(b)?,
        };
        if !c.public_key.is_empty() {
            return Err(bad("a handshake certificate must not carry a public key"));
        }
        c.public_key = public_key.to_vec();
        c.validate()?;
        Ok(c)
    }

    /// Every certificate in PEM text (both banners), in order.
    pub fn from_pem_all(text: &str) -> Result<Vec<Certificate>> {
        let mut out = Vec::new();
        for (banner, bytes) in pem_blocks(text)? {
            let v = match banner.as_str() {
                CERT_V1_BANNER => Version::V1,
                CERT_V2_BANNER => Version::V2,
                other => return Err(bad(format!("{other:?} isn't a Nebula certificate"))),
            };
            out.push(Certificate::unmarshal(v, &bytes)?);
        }
        Ok(out)
    }
}

// ---- v1: protobuf (cert_v1.proto) ----

pub(crate) fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn pb_bytes(out: &mut Vec<u8>, field: u64, b: &[u8]) {
    varint(out, field << 3 | 2);
    varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

fn v4_int(p: &Prefix) -> (u32, u32) {
    let ip = match p.addr {
        IpAddr::V4(a) => u32::from(a),
        IpAddr::V6(_) => 0,
    };
    let mask = if p.bits == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(p.bits))
    };
    (ip, mask)
}

/// `RawNebulaCertificateDetails`, proto3: fields at their defaults are left out, in field order.
fn v1_details(d: &Details, public_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if !d.name.is_empty() {
        pb_bytes(&mut out, 1, d.name.as_bytes());
    }
    for (field, list) in [(2, &d.networks), (3, &d.unsafe_networks)] {
        if list.is_empty() {
            continue;
        }
        let mut packed = Vec::new();
        for p in list {
            let (ip, mask) = v4_int(p);
            varint(&mut packed, u64::from(ip));
            varint(&mut packed, u64::from(mask));
        }
        pb_bytes(&mut out, field, &packed);
    }
    for g in &d.groups {
        pb_bytes(&mut out, 4, g.as_bytes());
    }
    for (field, t) in [(5u64, d.not_before), (6, d.not_after)] {
        if t != 0 {
            varint(&mut out, field << 3);
            varint(&mut out, t as u64);
        }
    }
    if !public_key.is_empty() {
        pb_bytes(&mut out, 7, public_key);
    }
    if d.is_ca {
        varint(&mut out, 8 << 3);
        out.push(1);
    }
    if !d.issuer.is_empty() {
        pb_bytes(&mut out, 9, &hex::decode(&d.issuer).unwrap_or_default());
    }
    out
}

pub(crate) struct Pb<'a> {
    pub(crate) b: &'a [u8],
}

impl<'a> Pb<'a> {
    pub(crate) fn varint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&byte, rest) = self
                .b
                .split_first()
                .ok_or_else(|| bad("protobuf: cut short"))?;
            self.b = rest;
            v |= u64::from(byte & 0x7f) << (7 * i);
            if byte < 0x80 {
                return Ok(v);
            }
        }
        Err(bad("protobuf: a varint is too long"))
    }

    pub(crate) fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = usize::try_from(self.varint()?).map_err(|_| bad("protobuf: length"))?;
        if n > self.b.len() {
            return Err(bad("protobuf: cut short"));
        }
        let (x, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(x)
    }

    /// The next field: number, wire type.
    pub(crate) fn field(&mut self) -> Result<Option<(u64, u8)>> {
        if self.b.is_empty() {
            return Ok(None);
        }
        let k = self.varint()?;
        Ok(Some((k >> 3, (k & 7) as u8)))
    }

    pub(crate) fn skip(&mut self, wire: u8) -> Result<()> {
        match wire {
            0 => self.varint().map(|_| ()),
            1 => self.take(8),
            2 => self.bytes().map(|_| ()),
            5 => self.take(4),
            _ => Err(bad("protobuf: unknown wire type")),
        }
    }

    fn take(&mut self, n: usize) -> Result<()> {
        if n > self.b.len() {
            return Err(bad("protobuf: cut short"));
        }
        self.b = &self.b[n..];
        Ok(())
    }
}

fn v1_ints(pb: &mut Pb<'_>, wire: u8, out: &mut Vec<u32>) -> Result<()> {
    if wire == 2 {
        let mut inner = Pb { b: pb.bytes()? };
        while !inner.b.is_empty() {
            out.push(inner.varint()? as u32);
        }
    } else {
        out.push(pb.varint()? as u32);
    }
    Ok(())
}

fn v1_prefixes(ints: &[u32]) -> Result<Vec<Prefix>> {
    if !ints.len().is_multiple_of(2) {
        return Err(bad("v1: addresses come in pairs"));
    }
    ints.as_chunks::<2>()
        .0
        .iter()
        .map(|[ip, mask]| {
            Prefix::new(
                IpAddr::from(std::net::Ipv4Addr::from(*ip)),
                mask.leading_ones() as u8,
            )
        })
        .collect()
}

fn v1_parse(b: &[u8]) -> Result<Certificate> {
    let mut pb = Pb { b };
    let (mut raw, mut signature) = (None, Vec::new());
    while let Some((f, w)) = pb.field()? {
        match (f, w) {
            (1, 2) => raw = Some(pb.bytes()?),
            (2, 2) => signature = pb.bytes()?.to_vec(),
            _ => pb.skip(w)?,
        }
    }
    let raw = raw.ok_or_else(|| bad("v1: the certificate has no details"))?;
    let mut d = Details {
        name: String::new(),
        networks: Vec::new(),
        unsafe_networks: Vec::new(),
        groups: Vec::new(),
        is_ca: false,
        not_before: 0,
        not_after: 0,
        issuer: String::new(),
    };
    let (mut ips, mut subnets, mut public_key, mut curve) =
        (Vec::new(), Vec::new(), Vec::new(), 0u64);
    let mut pb = Pb { b: raw };
    while let Some((f, w)) = pb.field()? {
        match (f, w) {
            (1, 2) => {
                d.name = String::from_utf8(pb.bytes()?.to_vec())
                    .map_err(|_| bad("v1: the name isn't UTF-8"))?
            }
            (2, _) => v1_ints(&mut pb, w, &mut ips)?,
            (3, _) => v1_ints(&mut pb, w, &mut subnets)?,
            (4, 2) => d.groups.push(
                String::from_utf8(pb.bytes()?.to_vec())
                    .map_err(|_| bad("v1: a group isn't UTF-8"))?,
            ),
            (5, 0) => d.not_before = pb.varint()? as i64,
            (6, 0) => d.not_after = pb.varint()? as i64,
            (7, 2) => public_key = pb.bytes()?.to_vec(),
            (8, 0) => d.is_ca = pb.varint()? != 0,
            (9, 2) => d.issuer = hex::encode(pb.bytes()?),
            (100, 0) => curve = pb.varint()?,
            _ => pb.skip(w)?,
        }
    }
    if curve != 0 {
        return Err(bad("only Curve25519 certificates are supported"));
    }
    d.networks = v1_prefixes(&ips)?;
    d.unsafe_networks = v1_prefixes(&subnets)?;
    Ok(Certificate {
        version: Version::V1,
        details: d,
        public_key,
        signature,
        raw_details: Vec::new(),
    })
}

// ---- v2: ASN.1 DER (cert_v2.asn1) ----

fn der_len(out: &mut Vec<u8>, n: usize) {
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let bytes = n.to_be_bytes();
        let skip = bytes.iter().take_while(|&&b| b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
}

fn der(out: &mut Vec<u8>, tag: u8, content: &[u8]) {
    out.push(tag);
    der_len(out, content.len());
    out.extend_from_slice(content);
}

/// An INTEGER's content: the shortest two's complement (cryptobyte's `AddASN1Int64`).
fn der_int(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut start = 0;
    while start < 7 {
        let (x, next) = (b[start], b[start + 1]);
        if (x == 0 && next & 0x80 == 0) || (x == 0xff && next & 0x80 != 0) {
            start += 1;
        } else {
            break;
        }
    }
    b[start..].to_vec()
}

fn v2_details(d: &Details) -> Result<Vec<u8>> {
    let mut c = Vec::new();
    der(&mut c, 0x80, d.name.as_bytes());
    for (tag, list) in [(0xa1, &d.networks), (0xa2, &d.unsafe_networks)] {
        if list.is_empty() {
            continue;
        }
        let mut inner = Vec::new();
        for n in list {
            der(&mut inner, 0x04, &n.binary());
        }
        der(&mut c, tag, &inner);
    }
    if !d.groups.is_empty() {
        let mut inner = Vec::new();
        for g in &d.groups {
            der(&mut inner, 0x0c, g.as_bytes());
        }
        der(&mut c, 0xa3, &inner);
    }
    if d.is_ca {
        der(&mut c, 0x84, &[0xff]);
    }
    der(&mut c, 0x85, &der_int(d.not_before));
    der(&mut c, 0x86, &der_int(d.not_after));
    if !d.issuer.is_empty() {
        let issuer = hex::decode(&d.issuer).map_err(|_| bad("the issuer isn't hex"))?;
        der(&mut c, 0x87, &issuer);
    }
    let mut out = Vec::new();
    der(&mut out, 0xa0, &c);
    Ok(out)
}

struct Der<'a> {
    b: &'a [u8],
}

impl<'a> Der<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.first().copied()
    }

    /// The next element: its whole bytes and its content.
    fn element(&mut self, tag: u8) -> Result<(&'a [u8], &'a [u8])> {
        let all = self.b;
        if self.peek() != Some(tag) {
            return Err(bad(format!("ASN.1: expected tag {tag:#04x}")));
        }
        let first = *all.get(1).ok_or_else(|| bad("ASN.1: cut short"))?;
        let (len, head) = if first < 0x80 {
            (first as usize, 2)
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 4 || all.len() < 2 + n {
                return Err(bad("ASN.1: bad length"));
            }
            let mut len = 0usize;
            for &x in &all[2..2 + n] {
                len = len << 8 | x as usize;
            }
            if len < 0x80 || (n > 1 && all[2] == 0) {
                return Err(bad("ASN.1: length isn't minimal"));
            }
            (len, 2 + n)
        };
        if all.len() < head + len {
            return Err(bad("ASN.1: cut short"));
        }
        self.b = &all[head + len..];
        Ok((&all[..head + len], &all[head..head + len]))
    }

    fn content(&mut self, tag: u8) -> Result<&'a [u8]> {
        self.element(tag).map(|(_, c)| c)
    }

    fn optional(&mut self, tag: u8) -> Result<Option<&'a [u8]>> {
        if self.peek() == Some(tag) {
            self.content(tag).map(Some)
        } else {
            Ok(None)
        }
    }
}

fn int_of(c: &[u8]) -> Result<i64> {
    if c.is_empty() || c.len() > 8 {
        return Err(bad("ASN.1: bad integer"));
    }
    let mut v: i64 = if c[0] & 0x80 != 0 { -1 } else { 0 };
    for &x in c {
        v = v << 8 | i64::from(x);
    }
    Ok(v)
}

fn v2_parse(b: &[u8]) -> Result<Certificate> {
    let mut outer = Der { b };
    let seq = outer.content(0x30)?;
    let mut s = Der { b: seq };
    let (raw_details, details) = s.element(0xa0)?;
    let curve = s.optional(0x81)?;
    if let Some(c) = curve
        && c != [0]
    {
        return Err(bad("only Curve25519 certificates are supported"));
    }
    let public_key = s.optional(0x82)?.unwrap_or_default().to_vec();
    let signature = s.content(0x83)?.to_vec();
    if signature.is_empty() {
        return Err(bad("the certificate has no signature"));
    }

    let mut d = Der { b: details };
    let name = d.content(0x80)?;
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(bad("the name must be 1 to 253 bytes"));
    }
    let mut nets = |tag| -> Result<Vec<Prefix>> {
        let mut out = Vec::new();
        if let Some(inner) = d.optional(tag)? {
            let mut i = Der { b: inner };
            while !i.b.is_empty() {
                out.push(Prefix::from_binary(i.content(0x04)?)?);
            }
        }
        Ok(out)
    };
    let networks = nets(0xa1)?;
    let unsafe_networks = nets(0xa2)?;
    let mut groups = Vec::new();
    if let Some(inner) = d.optional(0xa3)? {
        let mut i = Der { b: inner };
        while !i.b.is_empty() {
            let g = i.content(0x0c)?;
            if g.is_empty() {
                return Err(bad("an empty group"));
            }
            groups.push(String::from_utf8(g.to_vec()).map_err(|_| bad("a group isn't UTF-8"))?);
        }
    }
    let is_ca = match d.optional(0x84)? {
        None => false,
        Some([x]) => *x > 0,
        Some(_) => return Err(bad("ASN.1: bad boolean")),
    };
    let not_before = int_of(d.content(0x85)?)?;
    let not_after = int_of(d.content(0x86)?)?;
    let issuer = d.optional(0x87)?.map(hex::encode).unwrap_or_default();
    Ok(Certificate {
        version: Version::V2,
        details: Details {
            name: String::from_utf8(name.to_vec()).map_err(|_| bad("the name isn't UTF-8"))?,
            networks,
            unsafe_networks,
            groups,
            is_ca,
            not_before,
            not_after,
            issuer,
        },
        public_key,
        signature,
        raw_details: raw_details.to_vec(),
    })
}

// ---- PEM and keys ----

/// One PEM block, 64 columns, as Go's `pem.EncodeToMemory`.
pub fn pem(banner: &str, bytes: &[u8]) -> String {
    let b = B64.encode(bytes);
    let mut out = format!("-----BEGIN {banner}-----\n");
    for chunk in b.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str(&format!("-----END {banner}-----\n"));
    out
}

/// Every PEM block in `text`: banner and bytes.
pub fn pem_blocks(text: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(banner) = line
            .strip_prefix("-----BEGIN ")
            .and_then(|l| l.strip_suffix("-----"))
        else {
            continue;
        };
        let end = format!("-----END {banner}-----");
        let mut body = String::new();
        let mut closed = false;
        for l in lines.by_ref() {
            if l == end {
                closed = true;
                break;
            }
            body.push_str(l);
        }
        if !closed {
            return Err(bad(format!("the PEM block {banner:?} isn't closed")));
        }
        let bytes = B64
            .decode(body.as_bytes())
            .map_err(|_| bad(format!("the PEM block {banner:?} isn't base64")))?;
        out.push((banner.to_string(), bytes));
    }
    Ok(out)
}

/// A host's X25519 public key from what a person pastes: Nebula's PEM (Mobile Nebula's "Share public key"), or the
/// 32 bytes as hex or base64.
pub fn parse_host_public_key(text: &str) -> Result<[u8; 32]> {
    let t = text.trim();
    let bytes = if t.contains("-----BEGIN") {
        let blocks = pem_blocks(t)?;
        let (banner, b) = blocks
            .into_iter()
            .next()
            .ok_or_else(|| bad("no PEM block"))?;
        if banner != X25519_PUBLIC_BANNER {
            return Err(bad(format!(
                "that's a {banner:?}; paste the device's public key (\"{X25519_PUBLIC_BANNER}\"), never its private key"
            )));
        }
        b
    } else if t.len() == 64 && t.bytes().all(|c| c.is_ascii_hexdigit()) {
        hex::decode(t).map_err(|_| bad("not hex"))?
    } else {
        B64.decode(t.as_bytes())
            .map_err(|_| bad("paste the device's Nebula public key (PEM, hex or base64)"))?
    };
    <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| bad("a Nebula public key is 32 bytes"))
}

/// A new X25519 key pair: (private, public).
pub fn x25519_keypair() -> Result<([u8; 32], [u8; 32])> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| bad(format!("no randomness: {e}")))?;
    let secret = x25519_dalek::StaticSecret::from(seed);
    let public = x25519_dalek::PublicKey::from(&secret);
    Ok((secret.to_bytes(), public.to_bytes()))
}

/// A new Ed25519 signing key.
pub fn ed25519_key() -> Result<SigningKey> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| bad(format!("no randomness: {e}")))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The CA key as `nebula-cert` keeps it: 64 bytes (seed, then public key) under "NEBULA ED25519 PRIVATE KEY".
pub fn ed25519_key_pem(key: &SigningKey) -> String {
    pem(ED25519_PRIVATE_BANNER, &key.to_keypair_bytes())
}

pub fn ed25519_key_from_pem(text: &str) -> Result<SigningKey> {
    let blocks = pem_blocks(text)?;
    let (banner, b) = blocks
        .into_iter()
        .next()
        .ok_or_else(|| bad("no PEM block"))?;
    if banner != ED25519_PRIVATE_BANNER {
        return Err(bad(format!("{banner:?} isn't an Ed25519 private key")));
    }
    let k = <[u8; 64]>::try_from(b.as_slice())
        .map_err(|_| bad("an Ed25519 private key is 64 bytes"))?;
    SigningKey::from_keypair_bytes(&k).map_err(|_| bad("the Ed25519 key's halves don't match"))
}
