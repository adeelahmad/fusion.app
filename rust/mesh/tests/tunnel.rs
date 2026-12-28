//! The tunnel in a scratch home: a device handshakes with this machine (both certificate versions), its packets are
//! answered, a revoked device is refused, and (when `FUSION_NEBULA_BIN` names a folder holding `nebula` built from
//! nebula's source, and this runs as root with /dev/net/tun) the real nebula reaches a TCP server on loopback at
//! this machine's mesh address and pings it.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_mesh::api;
use fusion_mesh::cert::{Certificate, Version};
use fusion_mesh::mesh;
use fusion_mesh::tunnel::crypto::{Cipher, Sealer};
use fusion_mesh::tunnel::wire::{self, Header, Meta, Payload};
use fusion_mesh::tunnel::{Config, Node};
use serde_json::{Value, json};

/// The real-nebula tests share the tun device's address range, so they take turns.
static REAL: Mutex<()> = Mutex::new(());

fn home() -> tempfile::TempDir {
    let base =
        std::env::var("TMPDIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

fn call(home: &Path, route: &str, id: Option<&str>, body: Value) -> Value {
    let method = route.split(' ').next().unwrap();
    api::answer(home, route, &api::request(method, id, &body), api::now()).unwrap()
}

/// The mesh on, on `port`, reached at 127.0.0.1, and one laptop whose key Fusion made: (its certificates, key).
fn mesh_with_laptop(h: &Path, port: u16) -> (Value, [u8; 32]) {
    call(
        h,
        "PUT /api/mesh",
        None,
        json!({"enabled": true, "port": port, "public_addresses": [format!("127.0.0.1:{port}")]}),
    );
    let j = call(
        h,
        "POST /api/mesh/devices",
        None,
        json!({"name": "Test laptop", "kind": "laptop"}),
    );
    let (private, _) = mesh::host_key_from_pem(j["private_key_pem"].as_str().unwrap()).unwrap();
    (j, private)
}

/// The tunnel on a thread until the flag drops.
fn run(node: Node) -> Arc<AtomicBool> {
    let on = Arc::new(AtomicBool::new(true));
    let flag = on.clone();
    std::thread::spawn(move || {
        let mut node = node;
        while flag.load(Ordering::Relaxed) {
            node.turn(Duration::from_millis(20));
        }
    });
    on
}

struct Device {
    socket: UdpSocket,
    send: Sealer,
    receive: Sealer,
    remote_index: u32,
    counter: u64,
    peer: Certificate,
}

/// A device's side of the handshake, as nebula's `handshake.Machine` does it.
fn handshake(to: SocketAddr, cert: &Certificate, private: &[u8; 32]) -> Option<Device> {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let params = Cipher::Aes.noise_params().parse().unwrap();
    let mut hs = snow::Builder::new(params)
        .local_private_key(private)
        .unwrap()
        .build_initiator()
        .unwrap();
    let p = Payload {
        cert: cert.marshal_for_handshake().unwrap(),
        initiator_index: 4242,
        responder_index: 0,
        time: 1,
        cert_version: cert.version as u32,
    };
    let mut msg = Header::new(wire::HANDSHAKE, wire::HANDSHAKE_IX, 0, 1)
        .encode()
        .to_vec();
    let mut body = vec![0u8; 2048];
    let n = hs.write_message(&p.encode(), &mut body).unwrap();
    msg.extend_from_slice(&body[..n]);
    socket.send_to(&msg, to).unwrap();
    let mut buf = vec![0u8; 4096];
    let (n, _) = socket.recv_from(&mut buf).ok()?;
    let h = Header::parse(&buf[..n]).unwrap();
    assert_eq!(
        (h.kind, h.subtype, h.remote_index, h.counter),
        (wire::HANDSHAKE, 0, 4242, 2)
    );
    let mut out = vec![0u8; 4096];
    let m = match hs.read_message(&buf[wire::HEADER_LEN..n], &mut out) {
        Ok(m) => m,
        Err(e) => panic!("{e:?} reading {n} bytes: {:02x?}", &buf[..n.min(48)]),
    };
    let reply = Payload::decode(&out[..m]).unwrap();
    assert_eq!(reply.initiator_index, 4242);
    assert_ne!(reply.responder_index, 0);
    let version = if reply.cert_version == 2 {
        Version::V2
    } else {
        Version::V1
    };
    let peer =
        Certificate::recombine(version, &reply.cert, hs.get_remote_static().unwrap()).unwrap();
    // a retransmitted first message gets the same answer
    socket.send_to(&msg, to).unwrap();
    let (n2, _) = socket.recv_from(&mut out).unwrap();
    assert_eq!(&out[..n2], &buf[..n]);
    let (k1, k2) = hs.dangerously_get_raw_split();
    Some(Device {
        socket,
        send: Sealer::new(Cipher::Aes, &k1).unwrap(),
        receive: Sealer::new(Cipher::Aes, &k2).unwrap(),
        remote_index: reply.responder_index,
        counter: 2,
        peer,
    })
}

impl Device {
    fn send(&mut self, to: SocketAddr, kind: u8, subtype: u8, plain: &[u8]) {
        self.counter += 1;
        let h = Header::new(kind, subtype, self.remote_index, self.counter).encode();
        let mut out = h.to_vec();
        out.extend_from_slice(&self.send.seal(self.counter, &h, plain).unwrap());
        self.socket.send_to(&out, to).unwrap();
    }

    fn receive(&mut self) -> (Header, Vec<u8>) {
        let mut buf = vec![0u8; 4096];
        let (n, _) = self.socket.recv_from(&mut buf).unwrap();
        let h = Header::parse(&buf[..n]).unwrap();
        let plain = self
            .receive
            .open(
                h.counter,
                &buf[..wire::HEADER_LEN],
                &buf[wire::HEADER_LEN..n],
            )
            .unwrap();
        (h, plain)
    }
}

#[test]
fn a_device_handshakes_in_either_version_and_is_answered() {
    let h = home();
    let (j, private) = mesh_with_laptop(h.path(), 4242);
    let mut cfg = Config::load(h.path()).unwrap().unwrap();
    cfg.port = 0;
    let node = Node::bind(cfg, vec![]).unwrap();
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, node.local_addr().unwrap().port()));
    let on = run(node);
    let certs = Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap();
    for cert in &certs {
        let mut d = handshake(to, cert, &private).expect("an answer");
        // this machine answers in the device's version, with its own certificate
        assert_eq!(d.peer.version, cert.version);
        assert_eq!(d.peer.details.networks[0].to_string(), "10.73.0.1/16");
        // a test is echoed
        d.send(to, wire::TEST, wire::TEST_REQUEST, b"ping");
        let (hd, plain) = d.receive();
        assert_eq!(
            (hd.kind, hd.subtype, hd.remote_index),
            (wire::TEST, wire::TEST_REPLY, 4242)
        );
        assert_eq!(plain, b"ping");
        // the lighthouse takes the device's addresses and acks
        let update = Meta {
            kind: wire::HOST_UPDATE_NOTIFICATION,
            addresses: vec!["192.0.2.7:4242".parse().unwrap()],
            ..Meta::default()
        };
        d.send(to, wire::LIGHTHOUSE, 0, &update.encode());
        let (hd, plain) = d.receive();
        assert_eq!(hd.kind, wire::LIGHTHOUSE);
        assert_eq!(
            Meta::decode(&plain).unwrap().kind,
            wire::HOST_UPDATE_NOTIFICATION_ACK
        );
        // a replayed packet is dropped, an unknown index gets RecvError
        let bogus = Header::new(wire::TEST, wire::TEST_REQUEST, 99, 5).encode();
        let mut pkt = bogus.to_vec();
        pkt.extend_from_slice(&[0u8; 32]);
        d.socket.send_to(&pkt, to).unwrap();
        let mut buf = [0u8; 64];
        let (n, _) = d.socket.recv_from(&mut buf).unwrap();
        let e = Header::parse(&buf[..n]).unwrap();
        assert_eq!((e.kind, e.remote_index), (wire::RECV_ERROR, 99));
    }
    on.store(false, Ordering::Relaxed);
}

/// The Internet checksum of an ICMPv6 message between `a` and `b` (RFC 4443).
fn sum6(a: &[u8; 16], b: &[u8; 16], body: &[u8]) -> u16 {
    let mut all = [a.as_slice(), b.as_slice()].concat();
    all.extend_from_slice(&(body.len() as u32).to_be_bytes());
    all.extend_from_slice(&58u32.to_be_bytes());
    all.extend_from_slice(body);
    let mut n: u32 = all
        .chunks(2)
        .map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0)))
        .sum();
    while n > 0xffff {
        n = (n & 0xffff) + (n >> 16);
    }
    !(n as u16)
}

/// An ICMPv6 echo request.
fn ping6(from: Ipv6Addr, to: Ipv6Addr) -> Vec<u8> {
    let (a, b) = (from.octets(), to.octets());
    let mut body = vec![128, 0, 0, 0, 0, 7, 0, 1];
    body.extend_from_slice(b"hello six");
    let sum = sum6(&a, &b, &body);
    body[2..4].copy_from_slice(&sum.to_be_bytes());
    let mut p = vec![0x60, 0, 0, 0];
    p.extend_from_slice(&(body.len() as u16).to_be_bytes());
    p.extend_from_slice(&[58, 64]);
    p.extend_from_slice(&a);
    p.extend_from_slice(&b);
    p.extend_from_slice(&body);
    p
}

#[test]
fn ipv6_inside_the_mesh() {
    let h = home();
    let (before, _) = mesh_with_laptop(h.path(), 4244);
    // off until it's turned on: Nebula won't start with an IPv6 address on a machine that has none
    assert!(before["device"]["address6"].is_null());
    assert!(!before["config"].as_str().unwrap().contains("initiating"));
    call(h.path(), "PUT /api/mesh", None, json!({"ipv6": true}));
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "Second", "kind": "laptop"}),
    );
    assert!(
        j["config"]
            .as_str()
            .unwrap()
            .contains("  initiating_version: 2\n")
    );
    let (private, _) = mesh::host_key_from_pem(j["private_key_pem"].as_str().unwrap()).unwrap();
    let s = mesh::load(h.path()).unwrap();
    let (hub, laptop) = (
        s.address6("10.73.0.1").unwrap(),
        s.address6("10.73.0.3").unwrap(),
    );
    assert_eq!(j["device"]["address6"], json!(laptop));
    assert_eq!(
        (hub.octets()[0], &hub.octets()[12..]),
        (0xfd, &[10, 73, 0, 1][..])
    );
    // the web app is opened there too, however the address is written
    use fusion_mesh::tunnel::is_mesh_address;
    assert!(is_mesh_address(Some(h.path()), &format!("[{hub}]")));
    assert!(!is_mesh_address(Some(h.path()), &format!("[{laptop}]")));
    let mut cfg = Config::load(h.path()).unwrap().unwrap();
    cfg.port = 0;
    let node = Node::bind(cfg, vec![]).unwrap();
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, node.local_addr().unwrap().port()));
    let on = run(node);
    let certs = Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap();
    let of = |v| certs.iter().find(|c| c.version == v).unwrap();
    // the v2 certificate holds both addresses, the IPv4 one first; the v1 one can't
    let named: Vec<String> = of(Version::V2)
        .details
        .networks
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(named, ["10.73.0.3/16".to_string(), format!("{laptop}/96")]);
    assert_eq!(of(Version::V1).details.networks.len(), 1);
    let mut d = handshake(to, of(Version::V2), &private).unwrap();
    // someone else's address isn't taken: the first answer is to the right one
    let other = s.address6("10.73.0.9").unwrap();
    d.send(to, wire::MESSAGE, 0, &ping6(other, hub));
    d.send(to, wire::MESSAGE, 0, &ping6(laptop, hub));
    let (hd, p) = d.receive();
    assert_eq!(hd.kind, wire::MESSAGE);
    assert_eq!((p[0] >> 4, p[6], p[40]), (6, 58, 129), "an echo reply");
    assert_eq!(
        (&p[8..24], &p[24..40]),
        (&hub.octets()[..], &laptop.octets()[..])
    );
    assert!(p.ends_with(b"hello six"));
    // the lighthouse answers for an IPv6 address, as it was asked
    let mut q = Meta {
        kind: wire::HOST_UPDATE_NOTIFICATION,
        addresses: vec!["192.0.2.7:4242".parse().unwrap()],
        ..Meta::default()
    };
    q.set_vpn_addr(laptop.into(), 2);
    d.send(to, wire::LIGHTHOUSE, 0, &q.encode());
    assert_eq!(
        Meta::decode(&d.receive().1).unwrap().kind,
        wire::HOST_UPDATE_NOTIFICATION_ACK
    );
    q.kind = wire::HOST_QUERY;
    d.send(to, wire::LIGHTHOUSE, 0, &q.encode());
    let a = Meta::decode(&d.receive().1).unwrap();
    assert_eq!(
        (a.kind, a.vpn_addr),
        (wire::HOST_QUERY_REPLY, Some(laptop.into()))
    );
    // a tunnel made with the v1 certificate has no IPv6: only the test after it is answered
    let mut old = handshake(to, of(Version::V1), &private).unwrap();
    old.send(to, wire::MESSAGE, 0, &ping6(laptop, hub));
    old.send(to, wire::TEST, wire::TEST_REQUEST, b"after");
    assert_eq!(old.receive().0.kind, wire::TEST);
    on.store(false, Ordering::Relaxed);
}

/// The real Nebula, with a network of its own (rust/tools/mesh_six), opens a server at this machine's IPv6 address.
#[test]
fn real_nebula_has_ipv6_inside_the_mesh() {
    let Some(bin) = std::env::var("FUSION_NEBULA_BIN")
        .ok()
        .map(|b| Path::new(&b).join("nebula-six"))
        .filter(|b| b.exists())
    else {
        eprintln!("no nebula-six in FUSION_NEBULA_BIN: IPv6 against the real nebula is skipped");
        return;
    };
    let h = home();
    let port = {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.local_addr().unwrap().port()
    };
    mesh_with_laptop(h.path(), port);
    call(h.path(), "PUT /api/mesh", None, json!({"ipv6": true}));
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "Six", "kind": "laptop"}),
    );
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let served = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            let mut buf = [0u8; 4096];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 || s.write_all(&buf[..n].to_ascii_uppercase()).is_err() {
                    break;
                }
            }
        }
    });
    let node = Node::bind(Config::load(h.path()).unwrap().unwrap(), vec![served]).unwrap();
    let on = run(node);
    let f = h.path().join("six.yml");
    let config = j["config"].as_str().unwrap();
    std::fs::write(&f, config.replace("dev: fusion-mesh", "user: true")).unwrap();
    let six = mesh::load(h.path()).unwrap().own_address6().unwrap();
    let mut c = std::process::Command::new(bin)
        .arg(&f)
        .arg(format!("[{six}]:{served}"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all("hello six ".repeat(2000).as_bytes())
        .unwrap();
    let out = c.wait_with_output().unwrap();
    on.store(false, Ordering::Relaxed);
    assert!(
        out.stdout == "HELLO SIX ".repeat(2000).as_bytes(),
        "{} bytes came back from {six}; nebula said:\n{}",
        out.stdout.len(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A mesh made before IPv6 (its CA allows only the IPv4 network) goes on as it was.
#[test]
fn an_older_mesh_stays_ipv4() {
    let h = home();
    mesh_with_laptop(h.path(), 4245);
    let file = h.path().join(mesh::FILE);
    let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("network6");
    std::fs::write(&file, v.to_string()).unwrap();
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "Later", "kind": "laptop"}),
    );
    for c in Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap() {
        assert_eq!(c.details.networks.len(), 1);
    }
    // and says why it can't have it
    let e = mesh::set_ipv6(h.path(), true, api::now()).unwrap_err();
    assert!(e.message.contains("Reset the mesh"), "{e}");
    let s = mesh::load(h.path()).unwrap();
    assert_eq!((s.network6.clone(), s.own_address6()), (None, None));
}

#[test]
fn a_revoked_device_is_refused() {
    let h = home();
    let (j, private) = mesh_with_laptop(h.path(), 4243);
    call(
        h.path(),
        "PUT /api/mesh/devices/{id}",
        Some("test-laptop"),
        json!({"revoked": true}),
    );
    let mut cfg = Config::load(h.path()).unwrap().unwrap();
    cfg.port = 0;
    let node = Node::bind(cfg, vec![]).unwrap();
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, node.local_addr().unwrap().port()));
    let on = run(node);
    let certs = Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap();
    assert!(handshake(to, &certs[0], &private).is_none());
    on.store(false, Ordering::Relaxed);
}

/// The real nebula, in a TUN device of its own, reaches a TCP server on loopback through this machine.
#[test]
fn real_nebula_reaches_fusion_through_the_tunnel() {
    let _turn = REAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(bin) = std::env::var("FUSION_NEBULA_BIN") else {
        eprintln!("FUSION_NEBULA_BIN isn't set: the tunnel against the real nebula is skipped");
        return;
    };
    if std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
        .is_err()
    {
        eprintln!(
            "no usable /dev/net/tun (run as root): the tunnel against the real nebula is skipped"
        );
        return;
    }
    let h = home();
    let port = {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.local_addr().unwrap().port()
    };
    let (j, _) = mesh_with_laptop(h.path(), port);
    // a server on loopback, as Fusion's web app: it answers each line in capitals
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let served = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let _ = s.write_all(&buf[..n].to_ascii_uppercase());
                }
            });
        }
    });
    let cfg = Config::load(h.path()).unwrap().unwrap();
    let node = Node::bind(cfg, vec![served]).unwrap();
    let on = run(node);
    // the laptop's config as Fusion wrote it, in a TUN device of its own
    let config = j["config"]
        .as_str()
        .unwrap()
        .replace("dev: fusion-mesh", "dev: fmtest0");
    let f = h.path().join("laptop.yml");
    std::fs::write(&f, config).unwrap();
    let log = std::fs::File::create(h.path().join("nebula.log")).unwrap();
    let mut nebula = std::process::Command::new(Path::new(&bin).join("nebula"))
        .arg("-config")
        .arg(&f)
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let said = |at: SocketAddr| {
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(200));
            let Ok(mut c) = std::net::TcpStream::connect_timeout(&at, Duration::from_secs(2))
            else {
                continue;
            };
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let big = "hello fusion ".repeat(2000);
            c.write_all(big.as_bytes()).unwrap();
            let mut got = vec![0u8; big.len()];
            return c
                .read_exact(&mut got)
                .map(|()| String::from_utf8_lossy(&got).into_owned())
                .unwrap_or_default();
        }
        String::new()
    };
    let answer = said(SocketAddr::from(([10, 73, 0, 1], served)));
    let ping = std::process::Command::new("ping")
        .args(["-c", "1", "-W", "3", "10.73.0.1"])
        .output()
        .map(|o| o.status.success());
    let _ = nebula.kill();
    let _ = nebula.wait();
    on.store(false, Ordering::Relaxed);
    let log = std::fs::read_to_string(h.path().join("nebula.log")).unwrap_or_default();
    assert!(
        answer == "HELLO FUSION ".repeat(2000),
        "{} bytes came back; nebula's log:\n{log}",
        answer.len()
    );
    if let Ok(ok) = ping {
        assert!(
            ok,
            "ping 10.73.0.1 through the tunnel failed; nebula's log:\n{log}"
        );
    }
}

/// One ICMP echo to `to` over a raw socket (needs root), answered within two seconds.
fn icmp_echo(to: Ipv4Addr) -> std::io::Result<()> {
    use socket2::{Domain, Protocol, Socket, Type};
    // SOCK_RAW (3 on Linux, the only system this test runs on)
    let s = Socket::new(Domain::IPV4, Type::from(3), Some(Protocol::ICMPV4))?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut p = vec![8u8, 0, 0, 0, 0x12, 0x34, 0, 1];
    p.extend_from_slice(b"fusion relay");
    let sum = |b: &[u8]| {
        let mut x: u32 = 0;
        for c in b.chunks(2) {
            x += u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]));
        }
        while x > 0xffff {
            x = (x & 0xffff) + (x >> 16);
        }
        !(x as u16)
    };
    let c = sum(&p).to_be_bytes();
    p[2] = c[0];
    p[3] = c[1];
    s.send_to(&p, &SocketAddr::from((to, 0)).into())?;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 1500];
        let (n, from) = s.recv_from(&mut buf)?;
        // SAFETY: recv_from initialised the first n bytes
        let b: Vec<u8> = buf[..n]
            .iter()
            .map(|x| unsafe { x.assume_init() })
            .collect();
        let ihl = usize::from(b[0] & 0x0f) * 4;
        if from.as_socket_ipv4().map(|a| *a.ip()) == Some(to)
            && b.len() > ihl + 6
            && b[ihl] == 0
            && b[ihl + 4..ihl + 6] == [0x12, 0x34]
        {
            return Ok(());
        }
    }
    Err(std::io::ErrorKind::TimedOut.into())
}

/// An iptables rule, removed when dropped.
struct Rule(Vec<String>);

impl Rule {
    fn add(args: &[String]) -> Option<Rule> {
        let mut a = vec!["-I".to_string()];
        a.extend_from_slice(args);
        let ok = std::process::Command::new("iptables")
            .args(&a)
            .status()
            .is_ok_and(|s| s.success());
        ok.then(|| Rule(args.to_vec()))
    }
}

impl Drop for Rule {
    fn drop(&mut self) {
        let mut a = vec!["-D".to_string()];
        a.extend_from_slice(&self.0);
        let _ = std::process::Command::new("iptables").args(&a).status();
    }
}

/// Two real nebulas that can't reach each other directly (their UDP between each other is dropped) reach each
/// other through Fusion as their relay (ADR-102): a ping from one to the other's mesh address is answered.
#[test]
fn real_nebulas_reach_each_other_through_fusion_as_relay() {
    let _turn = REAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(bin) = std::env::var("FUSION_NEBULA_BIN") else {
        eprintln!("FUSION_NEBULA_BIN isn't set: relaying for the real nebula is skipped");
        return;
    };
    if std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
        .is_err()
    {
        eprintln!("no usable /dev/net/tun (run as root): relaying for the real nebula is skipped");
        return;
    }
    let free = || {
        UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let h = home();
    let (hub, pa, pb) = (free(), free(), free());
    call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"enabled": true, "port": hub, "public_addresses": [format!("127.0.0.1:{hub}")]}),
    );
    let add = |name: &str| {
        call(
            h.path(),
            "POST /api/mesh/devices",
            None,
            json!({"name": name, "kind": "laptop"}),
        )
    };
    let (a, b) = (add("Laptop A"), add("Laptop B"));
    assert_eq!(b["device"]["address"], "10.73.0.3");
    // no direct path between the two
    let drop_ab = |from: u16, to: u16| {
        Rule::add(&[
            "INPUT".into(),
            "-p".into(),
            "udp".into(),
            "--sport".into(),
            from.to_string(),
            "--dport".into(),
            to.to_string(),
            "-j".into(),
            "DROP".into(),
        ])
    };
    let (Some(_r1), Some(_r2)) = (drop_ab(pa, pb), drop_ab(pb, pa)) else {
        eprintln!("iptables can't be used here: relaying for the real nebula is skipped");
        return;
    };
    let cfg = Config::load(h.path()).unwrap().unwrap();
    let on = run(Node::bind(cfg, Vec::new()).unwrap());
    // A in a TUN device of its own; B with no TUN (nebula answers pings itself then)
    let write = |j: &Value, port: u16, tun: &str, file: &str| {
        let c = j["config"]
            .as_str()
            .unwrap()
            .replace("  port: 0\n", &format!("  port: {port}\n"))
            .replace("tun:\n  dev: fusion-mesh\n", tun)
            + "logging:\n  level: debug\n";
        let f = h.path().join(file);
        std::fs::write(&f, c).unwrap();
        f
    };
    let fa = write(&a, pa, "tun:\n  dev: fmrelay0\n", "a.yml");
    let fb = write(&b, pb, "tun:\n  disabled: true\n  dev: fmrelay1\n", "b.yml");
    let start = |f: &Path, log: &str| {
        let log = std::fs::File::create(h.path().join(log)).unwrap();
        std::process::Command::new(Path::new(&bin).join("nebula"))
            .arg("-config")
            .arg(f)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap()
    };
    let mut nb = start(&fb, "b.log");
    let mut na = start(&fa, "a.log");
    let mut ok = false;
    let mut tried = String::new();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(500));
        match icmp_echo(Ipv4Addr::new(10, 73, 0, 3)) {
            Ok(()) => {
                ok = true;
                break;
            }
            Err(e) => tried = e.to_string(),
        }
    }
    let _ = na.kill();
    let _ = nb.kill();
    let _ = na.wait();
    let _ = nb.wait();
    on.store(false, Ordering::Relaxed);
    let la = std::fs::read_to_string(h.path().join("a.log")).unwrap_or_default();
    let lb = std::fs::read_to_string(h.path().join("b.log")).unwrap_or_default();
    assert!(
        ok,
        "B didn't answer through the relay ({tried}).\nA's log:\n{la}\nB's log:\n{lb}"
    );
    assert!(
        la.contains("via relay") && la.contains("(relayed)"),
        "A reached B without the relay (was the direct path dropped?)\n{la}"
    );
}
