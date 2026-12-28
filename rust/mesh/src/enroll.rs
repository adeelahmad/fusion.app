//! What a device needs to join: QR codes Mobile Nebula scans, a Nebula config for a laptop, and the steps.

use qrcode::QrCode;
use qrcode::render::svg;

use crate::mesh::{Device, Done, GROUP_FUSION, Problem, State, THIS};

/// A QR code of `text` as an SVG, for Mobile Nebula's "QR Code" import.
pub fn qr_svg(text: &str) -> Done<String> {
    let code = QrCode::new(text.as_bytes())
        .map_err(|e| Problem::server(format!("can't make the QR code: {e}")))?;
    Ok(code
        .render::<svg::Color<'_>>()
        .min_dimensions(256, 256)
        .quiet_zone(true)
        .build())
}

/// Where devices reach this machine (the lighthouse): the public addresses set in Settings, else the host the web
/// app was opened at (`seen_host`, without its port) on the lighthouse port.
pub fn lighthouse_addresses(s: &State, seen_host: Option<&str>) -> Vec<String> {
    if !s.settings.public_addresses.is_empty() {
        return s.settings.public_addresses.clone();
    }
    let Some(h) = seen_host.map(strip_port).filter(|h| !h.is_empty()) else {
        return Vec::new();
    };
    if h == "localhost" || h.starts_with("127.") || h == "[::1]" {
        return Vec::new();
    }
    vec![format!("{h}:{}", s.settings.port)]
}

fn strip_port(h: &str) -> &str {
    let h = h.trim();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().map_or(h, |x| &h[..x.len() + 2]);
    }
    match h.rsplit_once(':') {
        Some((a, p)) if !a.contains(':') && p.bytes().all(|c| c.is_ascii_digit()) => a,
        _ => h,
    }
}

fn indent(text: &str, by: &str) -> String {
    text.lines().map(|l| format!("{by}{l}\n")).collect()
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A config for `nebula` on a laptop (or another machine), with the device's certificates, the CA, the blocklist,
/// the lighthouse and a firewall that lets Fusion's machines in. `private_key_pem` goes in when Fusion made the key;
/// otherwise the config points at the key the device made (`host.key` beside it).
pub fn nebula_config(
    s: &State,
    d: &Device,
    private_key_pem: Option<&str>,
    seen_host: Option<&str>,
) -> Done<String> {
    nebula_config_reaching(s, d, private_key_pem, &lighthouse_addresses(s, seen_host))
}

/// [`nebula_config`], with the lighthouse reached at `lighthouses` (host:port each).
pub fn nebula_config_reaching(
    s: &State,
    d: &Device,
    private_key_pem: Option<&str>,
    lighthouses: &[String],
) -> Done<String> {
    let ca =
        s.ca.as_ref()
            .ok_or_else(|| Problem::server("the mesh has no CA yet"))?;
    let this = s.device(THIS)?;
    let am_lighthouse = d.id == THIS;
    let mut y = String::new();
    y.push_str(&format!(
        "# Fusion mesh: {} ({}, {})\n",
        d.name, d.kind, d.address
    ));
    y.push_str("# Made by Fusion (Settings › Mesh). Run it with: nebula -config this-file.yml\n");
    y.push_str("pki:\n  ca: |\n");
    y.push_str(&indent(&ca.certs.pem(), "    "));
    y.push_str("  cert: |\n");
    y.push_str(&indent(&d.certs.pem(), "    "));
    match private_key_pem {
        Some(k) => {
            y.push_str("  key: |\n");
            y.push_str(&indent(k, "    "));
        }
        None => {
            y.push_str("  key: host.key # the private key this device made; it never left it\n")
        }
    }
    if s.settings.ipv6 {
        // nebula starts with v1 by itself, and a tunnel made with a v1 certificate carries no IPv6
        y.push_str("  initiating_version: 2\n");
    }
    let block = s.blocklist();
    if block.is_empty() {
        y.push_str("  blocklist: []\n");
    } else {
        y.push_str("  blocklist:\n");
        for f in block {
            y.push_str(&format!("    - {f}\n"));
        }
    }
    y.push_str("  disconnect_invalid: true\n");
    y.push_str("static_host_map:\n");
    if am_lighthouse || lighthouses.is_empty() {
        y.push_str(&format!(
            "  {}: [] # add this machine's public host:port in Settings › Mesh\n",
            quote(&this.address)
        ));
    } else {
        let list: Vec<String> = lighthouses.iter().map(|a| quote(a)).collect();
        y.push_str(&format!(
            "  {}: [{}]\n",
            quote(&this.address),
            list.join(", ")
        ));
    }
    y.push_str("lighthouse:\n");
    if am_lighthouse {
        y.push_str("  am_lighthouse: true\n");
    } else {
        y.push_str(&format!(
            "  am_lighthouse: false\n  interval: 60\n  hosts:\n    - {}\n",
            quote(&this.address)
        ));
    }
    // IPv4, as Fusion's own end listens (a machine with IPv6 turned off can't open "[::]")
    y.push_str("listen:\n  host: 0.0.0.0\n");
    y.push_str(&format!(
        "  port: {}\n",
        if am_lighthouse { s.settings.port } else { 0 }
    ));
    y.push_str("punchy:\n  punch: true\n  respond: true\n");
    if am_lighthouse {
        y.push_str("relay:\n  am_relay: true\n  use_relays: false\n");
    } else {
        y.push_str(&format!(
            "relay:\n  relays:\n    - {}\n  am_relay: false\n  use_relays: true\n",
            quote(&this.address)
        ));
    }
    y.push_str("tun:\n  dev: fusion-mesh\n  mtu: 1300\n");
    y.push_str("firewall:\n  outbound:\n    - port: any\n      proto: any\n      host: any\n");
    // nebula 1.10 refuses a rule without a port, icmp's too ("port was not a number"), and won't start
    y.push_str("  inbound:\n    - port: any\n      proto: icmp\n      host: any\n");
    y.push_str(&format!(
        "    - port: any\n      proto: any\n      group: {GROUP_FUSION}\n"
    ));
    Ok(y)
}

/// The steps for a person, by kind.
pub fn steps(
    d: &Device,
    made_here: bool,
    lighthouses: &[String],
    this_address: &str,
) -> Vec<String> {
    let reach = if lighthouses.is_empty() {
        "this machine's address (set a public host:port in Settings › Mesh to reach it from outside home)".to_string()
    } else {
        lighthouses.join(" or ")
    };
    match d.kind.as_str() {
        "phone" => {
            let mut v = vec!["Open Mobile Nebula and add a site (name it Fusion).".to_string()];
            if made_here {
                v.push("Under Certificate, choose Show/Import Private Key and paste the private key shown here.".into());
            }
            v.extend([
                "Under Certificate, choose QR Code and scan the certificate code.".to_string(),
                "Under CA, choose QR Code and scan the CA code.".to_string(),
                format!("Under Hosts, add {this_address} as a lighthouse, reached at {reach}."),
                "Save the site and turn it on.".to_string(),
            ]);
            v
        }
        _ => vec![
            "Install Nebula on the machine (nebula.defined.net).".to_string(),
            "Save the config below as fusion-mesh.yml.".to_string(),
            if made_here {
                "The config holds the machine's private key: keep the file private.".to_string()
            } else {
                "Put the private key the machine made beside it as host.key.".to_string()
            },
            "Run: sudo nebula -config fusion-mesh.yml".to_string(),
        ],
    }
}
