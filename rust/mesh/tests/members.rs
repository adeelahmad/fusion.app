//! Fusion machines in one mesh (ADR-102): a node joins the hub's mesh (its own key, the hub's signature), its
//! tunnel starts the handshake to the hub's lighthouse, and a TCP connection it opens reaches a server on the hub's
//! loopback through the mesh; a hub with the tunnel's packets for a member it has no tunnel to starts one itself.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use fusion_mesh::api;
use fusion_mesh::mesh;
use fusion_mesh::tunnel::{Config, Node};
use serde_json::{Value, json};

fn home() -> tempfile::TempDir {
    let base =
        std::env::var("TMPDIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

fn call(home: &Path, route: &str, body: Value) -> Value {
    let method = route.split(' ').next().unwrap();
    api::answer(home, route, &api::request(method, None, &body), api::now()).unwrap()
}

fn free_udp() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A TCP server on loopback that echoes what it gets.
fn echo() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            std::thread::spawn(move || {
                let mut b = [0u8; 1024];
                while let Ok(n) = c.read(&mut b) {
                    if n == 0 || c.write_all(&b[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

fn run(node: Node) -> Arc<AtomicBool> {
    let on = Arc::new(AtomicBool::new(true));
    let flag = on.clone();
    std::thread::spawn(move || {
        let mut node = node;
        while flag.load(Ordering::Relaxed) {
            node.turn(Duration::from_millis(10));
        }
    });
    on
}

/// A hub with the mesh on, and a node joined to it: (hub home, node home, hub's UDP port).
fn joined() -> (tempfile::TempDir, tempfile::TempDir, u16) {
    let (hub, node) = (home(), home());
    let (hub_port, node_port) = (free_udp(), free_udp());
    call(
        hub.path(),
        "PUT /api/mesh",
        json!({"enabled": true, "port": hub_port}),
    );
    call(node.path(), "PUT /api/mesh", json!({"port": node_port}));
    let key = mesh::member_key(node.path()).unwrap();
    let m = mesh::sign_member(
        hub.path(),
        "GPU box",
        &key,
        vec![format!("127.0.0.1:{hub_port}")],
        api::now(),
    )
    .unwrap();
    assert_eq!(m.address, "10.73.0.2");
    mesh::join(node.path(), m, api::now()).unwrap();
    (hub, node, hub_port)
}

#[test]
fn a_node_joins_and_its_key_is_signed_once() {
    let (hub, node, _) = joined();
    let s = call(node.path(), "GET /api/mesh", json!({}));
    assert_eq!(s["member"]["address"], "10.73.0.2");
    assert_eq!(s["enabled"], true);
    assert!(s["ca"].is_null(), "a member runs no CA of its own");
    // signing the same key again gives the same device, not a second one
    let key = mesh::member_key(node.path()).unwrap();
    let again = mesh::sign_member(hub.path(), "GPU box", &key, Vec::new(), api::now()).unwrap();
    assert_eq!(again.address, "10.73.0.2");
    let h = call(hub.path(), "GET /api/mesh", json!({}));
    let fusion: Vec<&Value> = h["devices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "fusion")
        .collect();
    assert_eq!(fusion.len(), 2, "this machine and the node");
    assert_eq!(h["auto_nodes"], true);
    // a hub can't join another mesh; a member that leaves turns its tunnel off
    assert!(mesh::member_key(hub.path()).is_err());
    call(node.path(), "PUT /api/mesh", json!({"leave": true}));
    let s = call(node.path(), "GET /api/mesh", json!({}));
    assert!(s["member"].is_null());
    assert_eq!(s["enabled"], false);
}

#[test]
fn a_revoked_node_cannot_rejoin() {
    let (hub, node, _) = joined();
    let h = call(hub.path(), "GET /api/mesh", json!({}));
    let id = h["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["address"] == "10.73.0.2")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    mesh::revoke(hub.path(), &id, true, api::now()).unwrap();
    let key = mesh::member_key(node.path()).unwrap();
    assert!(mesh::sign_member(hub.path(), "GPU box", &key, Vec::new(), api::now()).is_err());
}

#[test]
fn a_member_reaches_the_hub_through_the_mesh() {
    let (hub, node, _) = joined();
    let served = echo();
    let hub_node = Node::bind(Config::load(hub.path()).unwrap().unwrap(), vec![served]).unwrap();
    let on = run(hub_node);
    let cfg = Config::load(node.path()).unwrap().unwrap();
    assert_eq!(cfg.lighthouses.len(), 1);
    let mut member = Node::bind(cfg, Vec::new()).unwrap();
    // a loopback pair: ours to talk on, theirs for the tunnel to carry
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut ours = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (theirs, _) = l.accept().unwrap();
    let (tx, rx) = mpsc::channel();
    member.open(theirs, Ipv4Addr::new(10, 73, 0, 1), served, tx);
    let start = Instant::now();
    let mut up = None;
    while start.elapsed() < Duration::from_secs(10) && up.is_none() {
        member.turn(Duration::from_millis(10));
        up = rx.try_recv().ok();
    }
    assert!(matches!(up, Some(Ok(()))), "the connection came up: {up:?}");
    ours.write_all(b"hello over the mesh").unwrap();
    ours.set_nonblocking(true).unwrap();
    let mut got = Vec::new();
    let mut b = [0u8; 64];
    while start.elapsed() < Duration::from_secs(15) && got.len() < 19 {
        member.turn(Duration::from_millis(10));
        match ours.read(&mut b) {
            Ok(n) => got.extend_from_slice(&b[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(got, b"hello over the mesh");
    on.store(false, Ordering::Relaxed);
}
