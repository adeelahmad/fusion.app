//! Which addresses a sandbox's traffic may use (ADR-100): a node is reached only at a private address (a LAN, a VPN
//! such as Tailscale's 100.64.0.0/10, link-local, this machine) or on the mesh; never at a public one. A name is
//! looked up and every address it gives must pass, so a name can't quietly point at the internet.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};

/// The mesh's network when none is known (ADR-080).
pub const MESH: (Ipv4Addr, u8) = (Ipv4Addr::new(10, 73, 0, 0), 16);

/// How a node is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Mesh,
    Private,
}

impl Via {
    pub fn says(self, ip: IpAddr) -> String {
        match self {
            Via::Mesh => format!("over the mesh ({ip})"),
            Via::Private => format!("on the private network ({ip})"),
        }
    }
}

fn in_v4(a: Ipv4Addr, net: Ipv4Addr, bits: u8) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(bits.min(32)))
    };
    u32::from(a) & mask == u32::from(net) & mask
}

/// A private address: RFC 1918, carrier-grade NAT (VPNs such as Tailscale use it), link-local, loopback; IPv6
/// unique-local, link-local and loopback.
pub fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || in_v4(a, Ipv4Addr::new(100, 64, 0, 0), 10)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return private(IpAddr::V4(v4));
            }
            let s = a.segments()[0];
            a == Ipv6Addr::LOCALHOST || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

/// On the mesh's network.
pub fn on_mesh(ip: IpAddr, mesh: (Ipv4Addr, u8)) -> bool {
    matches!(ip, IpAddr::V4(a) if in_v4(a, mesh.0, mesh.1))
}

/// How `host` (an address or a name) may be reached, or why it may not.
pub fn check(host: &str, mesh: (Ipv4Addr, u8)) -> Result<(Via, IpAddr), String> {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    let ips: Vec<IpAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => (host, 0u16)
            .to_socket_addrs()
            .map_err(|e| format!("{host} can't be looked up: {e}"))?
            .map(|a| a.ip())
            .collect(),
    };
    let Some(first) = ips.first().copied() else {
        return Err(format!("{host} has no address"));
    };
    if let Some(public) = ips.iter().find(|ip| !private(**ip) && !on_mesh(**ip, mesh)) {
        return Err(format!(
            "{host} is a public address ({public}): sandboxes go to a node only over a private network or the mesh"
        ));
    }
    if ips.iter().all(|ip| on_mesh(*ip, mesh)) {
        return Ok((Via::Mesh, first));
    }
    Ok((Via::Private, first))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
    }

    #[test]
    fn private_and_public_addresses() {
        for p in [
            "10.0.20.11",
            "192.168.1.4",
            "172.16.0.9",
            "100.101.1.2",
            "169.254.1.1",
            "127.0.0.1",
            "fd12::1",
            "fe80::1",
            "::1",
        ] {
            assert!(private(ip(p)), "{p}");
        }
        for p in [
            "8.8.8.8",
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700::1111",
        ] {
            assert!(!private(ip(p)), "{p}");
        }
    }

    #[test]
    fn mesh_first_then_private_never_public() {
        assert_eq!(check("10.73.0.5", MESH).map(|v| v.0), Ok(Via::Mesh));
        assert_eq!(check("10.0.20.11", MESH).map(|v| v.0), Ok(Via::Private));
        assert_eq!(check("[fd00::5]", MESH).map(|v| v.0), Ok(Via::Private));
        assert!(check("8.8.8.8", MESH).is_err_and(|e| e.contains("public")));
        assert_eq!(check("localhost", MESH).map(|v| v.0), Ok(Via::Private));
    }
}
