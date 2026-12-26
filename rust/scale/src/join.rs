//! How a rented machine becomes one of the owner's nodes (ADR-109).
//!
//! Before it starts, this machine makes the new node's key and trusts it (a nodes-link peer marked `rented`, so
//! nothing of the owner's catalogue is ever synced to it). The machine gets, as its start-up script:
//! the Fusion build to download and its SHA-256 (checked before it runs), that key, and this machine's public key
//! to trust. It runs `fusion serve`; this machine dials it (Noise, both keys pinned), it joins the mesh by itself
//! (ADR-102), and from then on sandboxes reach it over the mesh only (ADR-100).
//!
//! The key in the script is readable by whoever can read the machine's start-up data in the owner's cloud account
//! (and from inside the machine). It's made for this one machine and forgotten when the machine stops.

use crate::cloud::BoxFut;
use crate::pool::Pool;

/// What a new machine needs: its node id (known before it starts) and its start-up script.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ticket {
    pub node: String,
    pub user_data: String,
}

/// The nodes side (`fusion-nodes`), put in by the app.
pub trait Joiner: Send + Sync {
    /// Makes the machine's key, trusts it as a rented node, and writes its start-up script.
    fn prepare<'a>(&'a self, pool: &'a Pool, name: &'a str) -> BoxFut<'a, Result<Ticket, String>>;
    /// Where the machine is at the provider (its public address), so this machine can make the first link.
    fn seen<'a>(&'a self, node: &'a str, address: &'a str) -> BoxFut<'a, ()>;
    /// Whether it has joined: it answered on the nodes link, it's on the mesh, and it can run sandboxes or Fusion's
    /// own steps (ADR-134).
    fn ready<'a>(&'a self, node: &'a str) -> BoxFut<'a, bool>;
    /// It's gone: stop trusting its key, drop it from the mesh.
    fn forget<'a>(&'a self, node: &'a str) -> BoxFut<'a, ()>;
}

/// What goes into a start-up script.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Boot {
    pub pool: String,
    /// The machine's name (`fusion-<pool>-<n>`), its node name too.
    pub name: String,
    pub binary_url: String,
    pub binary_sha256: String,
    /// The machine's node key (32 bytes).
    pub node_key: Vec<u8>,
    /// This machine's nodes-link public key (64 hex digits) and name.
    pub hub_pubkey: String,
    pub hub_name: String,
    pub max_hours: f64,
}

/// A value inside single quotes in `sh`.
fn sq(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

/// Bytes as `printf` octal escapes (POSIX `sh`'s printf has no `\x`).
fn octal(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:03o}")).collect()
}

/// The machine's start-up script (run as root by cloud-init when it first boots). Ubuntu or Amazon Linux 2023,
/// x86_64; needs `curl`, `sha256sum`, `tar` and systemd, which both have.
pub fn user_data(b: &Boot) -> Result<String, String> {
    if b.node_key.len() != 32 {
        return Err("the machine's key must be 32 bytes".into());
    }
    if !b.binary_url.starts_with("https://") {
        return Err(
            "the Fusion build for rented machines needs an https:// address they can download from"
                .into(),
        );
    }
    let sha = b.binary_sha256.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("the Fusion build's SHA-256 is missing (64 hex digits)".into());
    }
    if b.hub_pubkey.len() != 64 || !b.hub_pubkey.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("this machine's node key is missing".into());
    }
    let minutes = (b.max_hours.clamp(0.1, 72.0) * 60.0).ceil() as u64;
    Ok(format!(
        r#"#!/bin/sh
# Fusion: rented machine {name} of the pool {pool}. It joins {hub_name}'s Fusion as a node and runs its sandboxes and steps.
# Made by Fusion (ADR-109). It turns itself off after {minutes} minutes whatever happens.
set -eu
shutdown -h +{minutes} || true
umask 077
FUSION_HOME=/var/lib/fusion
export FUSION_HOME
mkdir -p /opt/fusion "$FUSION_HOME"
cd /opt/fusion
curl -fsSL --retry 5 -H 'Accept: application/octet-stream' -o fusion.tar.gz {url}
echo {sum_line} | sha256sum -c -
tar xzf fusion.tar.gz
BIN=$(find /opt/fusion -type f -name fusion -perm -u+x | head -n 1)
test -n "$BIN"
printf '{key}' > "$FUSION_HOME/node.key"
"$BIN" node init --name {name_q} --port 8790 --device auto --trust-pubkey {hub_pubkey} --trust-name {hub_name_q} --json
printf '{{"serve_nodes": true}}' > "$FUSION_HOME/sandboxes.json"
cat > /etc/systemd/system/fusion.service <<UNIT
[Unit]
Description=Fusion node (rented machine {name})
After=network-online.target
[Service]
Environment=FUSION_HOME=$FUSION_HOME
ExecStart=$BIN serve
Restart=on-failure
RestartSec=5
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now fusion.service
"#,
        name = b.name.replace('\n', " "),
        pool = b.pool.replace('\n', " "),
        hub_name = b.hub_name.replace('\n', " "),
        minutes = minutes,
        url = sq(&b.binary_url),
        sum_line = sq(&format!("{sha}  fusion.tar.gz")),
        key = octal(&b.node_key),
        name_q = sq(&b.name),
        hub_pubkey = b.hub_pubkey.to_ascii_lowercase(),
        hub_name_q = sq(&b.hub_name),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot() -> Boot {
        Boot {
            pool: "gpu".into(),
            name: "fusion-gpu-1".into(),
            binary_url: "https://example.org/fusion-Linux-X64.tar.gz".into(),
            binary_sha256: "ab".repeat(32),
            node_key: (0u8..32).collect(),
            hub_pubkey: "cd".repeat(32),
            hub_name: "Sam's Mac".into(),
            max_hours: 2.0,
        }
    }

    #[test]
    fn the_script_checks_the_build_before_running_it_and_stops_itself() {
        let s = user_data(&boot()).unwrap();
        let fetch = s.find("curl -fsSL").unwrap();
        let check = s.find("sha256sum -c").unwrap();
        let run = s.find("node init").unwrap();
        assert!(fetch < check && check < run);
        assert!(s.contains("shutdown -h +120"));
        assert!(s.contains(&format!("--trust-pubkey {}", "cd".repeat(32))));
        // a quote in a name can't break out of its quotes
        assert!(s.contains(r"--trust-name 'Sam'\''s Mac'"));
        assert!(s.contains(r"printf '\000\001\002"));
        assert!(s.contains("ExecStart=$BIN serve"));
    }

    #[test]
    fn a_script_without_a_checked_build_is_refused() {
        let mut b = boot();
        b.binary_sha256 = String::new();
        assert!(user_data(&b).unwrap_err().contains("SHA-256"));
        let mut b = boot();
        b.binary_url = "http://example.org/x".into();
        assert!(user_data(&b).unwrap_err().contains("https"));
        let mut b = boot();
        b.node_key = vec![1, 2];
        assert!(user_data(&b).is_err());
    }
}
