//! The mesh managed by Fusion (ADR-102): a compute node joins the hub's mesh by itself when the two talk over the
//! nodes link, gets renewed certificates and the revoked list the same way, and leaves when the hub revokes it. The
//! person can still manage it by hand in Settings › Mesh (turn joining by itself off, leave, revoke). Once both are
//! on the mesh, the nodes link (and sandboxes on nodes) reach the other at its mesh address first.
//!
//! On the wire (requests on the nodes session):
//! - the hello's `info.mesh`: `{hub, auto, network, address, port, key, certs, blocked}`, what this machine is on
//!   the mesh;
//! - `mesh.key` → `{key, name}`: a node's public key to sign (made the first time);
//! - `mesh.join {member}`: the hub's answer for the node to keep (its certificate, the CA, the lighthouse, the
//!   revoked list);
//! - `mesh.enrol {key, name}` → `{member}`: the same asked by the node;
//! - `mesh.leave`: the hub revoked this node.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_mesh::mesh::{self, Member, State};
use fusion_mesh::tunnel;
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};

use crate::peer::{self, Session};
use crate::replicate::blocking;

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn text(d: &Dict, k: &str) -> String {
    match d.get_str(k) {
        Some(Py::Str(t)) => t.to_string(),
        _ => String::new(),
    }
}

/// A whole number in a dict, -1 when it's missing or not one.
fn num(d: &Dict, k: &str) -> i64 {
    d.get_str(k)
        .and_then(|v| fusion_reads::py::py_int(v).ok())
        .unwrap_or(-1)
}

fn problem(e: mesh::Problem) -> PyError {
    PyError::new("ValueError", e.message)
}

/// What this machine is on the mesh, for its hello; `None` when it says nothing (its mesh can't be read).
pub fn hello(home: &Path) -> Option<Py> {
    let st = mesh::load(home).ok()?;
    let mut out = d(vec![("auto", Py::Bool(st.settings.auto_nodes))]);
    if st.ca.is_some() {
        if !st.settings.enabled {
            return Some(Py::Dict(out));
        }
        let this = st.device(mesh::THIS).ok()?;
        out.insert(s("hub"), Py::Bool(true));
        out.insert(s("network"), s(&st.network));
        out.insert(s("address"), s(&this.address));
        out.insert(s("port"), int(i64::from(st.settings.port)));
        out.insert(s("blocked"), int(st.blocklist().len() as i64));
    } else if let Some(m) = st.member.as_ref() {
        out.insert(s("network"), s(&m.network));
        out.insert(s("address"), s(&m.address));
        out.insert(s("port"), int(i64::from(st.settings.port)));
        out.insert(
            s("certs"),
            Py::List(m.certs.fingerprints.iter().map(s).collect()),
        );
        out.insert(s("blocked"), int(m.blocklist.len() as i64));
        out.insert(s("ca"), s(ca_mark(&m.ca)));
    }
    Some(Py::Dict(out))
}

/// The CA's certificates as a short mark, to tell one mesh from another.
fn ca_mark(pem: &str) -> String {
    use sha2::Digest as _;
    let h = sha2::Sha256::digest(pem.trim().as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The address this machine uses toward `to` (no packet is sent): where a node on that network reaches it.
fn local_toward(to: IpAddr) -> Option<IpAddr> {
    let bind: SocketAddr = if to.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let sock = UdpSocket::bind(bind).ok()?;
    sock.connect((to, 9)).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

fn first_ip(host: &str) -> Option<IpAddr> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip);
    }
    (host, 0u16).to_socket_addrs().ok()?.map(|a| a.ip()).next()
}

/// A peer's mesh address and mesh UDP port from its hello.
fn theirs(info: &Py) -> Option<(Dict, Option<Ipv4Addr>, u16)> {
    let Py::Dict(info) = info else { return None };
    let Some(Py::Dict(m)) = info.get_str("mesh") else {
        return None;
    };
    let vpn = text(m, "address").parse::<Ipv4Addr>().ok();
    let port = u16::try_from(num(m, "port")).unwrap_or(mesh::DEFAULT_PORT);
    Some((m.clone(), vpn, port))
}

/// After a hello with a peer at `addr` (the address dialled): tells the tunnel where the peer is, and enrols,
/// renews or revokes it in this machine's mesh (or this machine in the peer's), as the settings allow. Problems are
/// logged; the sync goes on.
pub async fn after_hello(home: PathBuf, my_name: String, session: &Session, addr: &str, info: &Py) {
    if let Err(e) = settle(&home, &my_name, session, addr, info).await {
        fusion_reads::logs::warning(&format!("mesh with the node at {addr}: {}", e.message));
    }
}

async fn settle(
    home: &Path,
    my_name: &str,
    session: &Session,
    addr: &str,
    info: &Py,
) -> Result<()> {
    let Some((m, vpn, port)) = theirs(info) else {
        return Ok(());
    };
    let (host, _) = peer::parse_address(addr, 0);
    let underlay = first_ip(&host);
    // the tunnel learns where the peer is on the private network (the mesh's own address isn't an underlay)
    if let (Some(vpn), Some(ip)) = (vpn, underlay)
        && !tunnel::reaches(ip_v4(ip))
        && tunnel::on().is_some()
    {
        tunnel::hint(vpn, vec![SocketAddr::new(ip, port)]);
    }
    let h = home.to_path_buf();
    let st: State = blocking(move || mesh::load(&h).map_err(problem)).await?;
    let they_hub = m.get_str("hub").is_some_and(Py::truthy);
    let they_auto = !matches!(m.get_str("auto"), Some(Py::Bool(false)));
    if st.ca.is_some() {
        if st.settings.enabled && st.settings.auto_nodes && !they_hub {
            hub_side(home, &st, session, &m, underlay).await?;
        }
        return Ok(());
    }
    if they_hub && they_auto && st.settings.auto_nodes {
        node_side(home, &st, my_name, session, &m, &host, port).await?;
    }
    Ok(())
}

fn ip_v4(ip: IpAddr) -> Ipv4Addr {
    match ip.to_canonical() {
        IpAddr::V4(a) => a,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    }
}

/// This machine runs the mesh: the peer joins it, is renewed, or (revoked) leaves.
async fn hub_side(
    home: &Path,
    st: &State,
    session: &Session,
    m: &Dict,
    underlay: Option<IpAddr>,
) -> Result<()> {
    let certs: Vec<String> = match m.get_str("certs") {
        Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let ca = st
        .ca
        .as_ref()
        .map(|c| ca_mark(&c.certs.pem()))
        .unwrap_or_default();
    let ours = text(m, "ca") == ca && text(m, "network") == st.network;
    let device = st
        .devices
        .iter()
        .find(|d| !certs.is_empty() && d.certs.fingerprints.iter().any(|f| certs.contains(f)));
    if ours && let Some(dev) = device {
        if dev.revoked.is_some() {
            session
                .request(d(vec![("t", s("mesh.leave"))]), 30.0)
                .await?;
            return Ok(());
        }
        let blocked = num(m, "blocked");
        let life = (dev.certs.not_after - dev.certs.not_before).max(1);
        let due = dev.certs.not_after - fusion_mesh::api::now() < life / 3;
        if dev.certs.fingerprints == certs && blocked == st.blocklist().len() as i64 && !due {
            return Ok(());
        }
    } else if !they_auto(m) || !text(m, "network").is_empty() {
        // the node left by hand, joins only when added by hand, or is on another hub's mesh
        return Ok(());
    }
    let reply = session.request(d(vec![("t", s("mesh.key"))]), 30.0).await?;
    let key = text(&reply, "key");
    // a node revoked here stays out (until the person un-revokes it in Settings › Mesh)
    if st
        .devices
        .iter()
        .any(|d| d.revoked.is_some() && d.public_key.eq_ignore_ascii_case(&key))
    {
        return Ok(());
    }
    let name = match text(&reply, "name") {
        n if n.is_empty() => "Fusion node".to_string(),
        n => n,
    };
    let at: Vec<String> = underlay
        .and_then(local_toward)
        .map(|ip| SocketAddr::new(ip, st.settings.port).to_string())
        .into_iter()
        .collect();
    let h = home.to_path_buf();
    let member = blocking(move || {
        mesh::sign_member(&h, &name, &key, at, fusion_mesh::api::now()).map_err(problem)
    })
    .await?;
    let json =
        serde_json::to_string(&member).map_err(|e| PyError::new("ValueError", e.to_string()))?;
    session
        .request(d(vec![("t", s("mesh.join")), ("member", s(json))]), 30.0)
        .await?;
    fusion_reads::logs::info(&format!(
        "mesh: {} is on the mesh as {}",
        member_name(&reply),
        member.address
    ));
    Ok(())
}

fn they_auto(m: &Dict) -> bool {
    !matches!(m.get_str("auto"), Some(Py::Bool(false)))
}

fn member_name(reply: &Dict) -> String {
    match text(reply, "name") {
        n if n.is_empty() => "a node".into(),
        n => n,
    }
}

/// The peer runs the mesh and takes nodes by itself: this machine joins it (or renews) when it isn't on it, its
/// certificate comes due, or the revoked list changed.
async fn node_side(
    home: &Path,
    st: &State,
    my_name: &str,
    session: &Session,
    m: &Dict,
    host: &str,
    port: u16,
) -> Result<()> {
    if let Some(me) = st.member.as_ref() {
        let blocked = num(m, "blocked");
        let life = (me.certs.not_after - me.certs.not_before).max(1);
        let due = me.certs.not_after - fusion_mesh::api::now() < life / 3;
        let same = me.network == text(m, "network");
        if same && !due && blocked == me.blocklist.len() as i64 {
            return Ok(());
        }
    }
    let h = home.to_path_buf();
    let key = blocking(move || mesh::member_key(&h).map_err(problem)).await?;
    let reply = session
        .request(
            d(vec![
                ("t", s("mesh.enrol")),
                ("key", s(key)),
                ("name", s(my_name)),
            ]),
            30.0,
        )
        .await?;
    let mut member: Member = serde_json::from_str(&text(&reply, "member"))
        .map_err(|e| PyError::new("ValueError", format!("the hub's answer can't be read: {e}")))?;
    // where this machine reached the hub is where its lighthouse is
    let hub_at = format!("{}:{port}", bracketed(host));
    if let Some(l) = member.lighthouses.first_mut()
        && !l.at.contains(&hub_at)
    {
        l.at.push(hub_at);
    }
    join(home, member, &session.ch.remote_id()).await
}

fn bracketed(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

async fn join(home: &Path, mut member: Member, from: &str) -> Result<()> {
    let h = home.to_path_buf();
    let (network, address) = (member.network.clone(), member.address.clone());
    // who sent it is kept here, whatever the answer says
    member.hub_node = from.to_string();
    blocking(move || {
        let before = mesh::load(&h).map_err(problem)?;
        if let Some(me) = before.member.as_ref() {
            // a machine on one hub's mesh doesn't move to another's quietly
            if ca_mark(&me.ca) != ca_mark(&member.ca) && !me.ca.trim().is_empty() {
                return Err(PyError::new(
                    "ValueError",
                    format!(
                        "this machine is on {}'s mesh; leave it in Settings › Mesh to join another",
                        me.hub
                    ),
                ));
            }
            // only the hub that signed it in renews it
            if !me.hub_node.is_empty() && me.hub_node != member.hub_node {
                return Err(PyError::new(
                    "ValueError",
                    format!(
                        "only {} (the node that runs this machine's mesh) can renew it",
                        me.hub
                    ),
                ));
            }
        }
        mesh::join(&h, member, fusion_mesh::api::now()).map_err(problem)
    })
    .await?;
    fusion_reads::logs::info(&format!(
        "mesh: this machine is on the mesh {network} as {address}"
    ));
    Ok(())
}

/// A node's side of `mesh.*` requests from the linked node `from` (its id on the nodes link).
pub async fn answer(
    home: PathBuf,
    my_name: String,
    from: &str,
    t: &str,
    msg: &Dict,
) -> Result<Dict> {
    match t {
        "mesh.key" => {
            let h = home.clone();
            let auto = blocking(move || mesh::load(&h).map_err(problem))
                .await?
                .settings
                .auto_nodes;
            if !auto {
                return Err(PyError::new(
                    "ValueError",
                    "this machine joins a mesh only when added by hand (Settings › Mesh)",
                ));
            }
            let key = blocking(move || mesh::member_key(&home).map_err(problem)).await?;
            Ok(d(vec![("key", s(key)), ("name", s(my_name))]))
        }
        "mesh.join" => {
            // the same rule as `mesh.key`: a machine that joins only by hand (or left by hand) isn't put on a mesh
            let h = home.clone();
            let auto = blocking(move || mesh::load(&h).map_err(problem))
                .await?
                .settings
                .auto_nodes;
            if !auto {
                return Err(PyError::new(
                    "ValueError",
                    "this machine joins a mesh only when added by hand (Settings › Mesh)",
                ));
            }
            let member: Member = serde_json::from_str(&text(msg, "member")).map_err(|e| {
                PyError::new("ValueError", format!("the mesh answer can't be read: {e}"))
            })?;
            join(&home, member, from).await?;
            Ok(d(vec![("ok", Py::Bool(true))]))
        }
        "mesh.enrol" => {
            let h = home.clone();
            let st = blocking(move || mesh::load(&h).map_err(problem)).await?;
            if st.ca.is_none() || !st.settings.enabled {
                return Err(PyError::new(
                    "ValueError",
                    "this machine doesn't run a mesh",
                ));
            }
            if !st.settings.auto_nodes {
                return Err(PyError::new(
                    "ValueError",
                    "this mesh takes nodes only when added by hand (Settings › Mesh)",
                ));
            }
            let (key, name) = (text(msg, "key"), text(msg, "name"));
            let name = if name.is_empty() {
                "Fusion node".to_string()
            } else {
                name
            };
            let member = blocking(move || {
                mesh::sign_member(&home, &name, &key, Vec::new(), fusion_mesh::api::now())
                    .map_err(problem)
            })
            .await?;
            let json = serde_json::to_string(&member)
                .map_err(|e| PyError::new("ValueError", e.to_string()))?;
            Ok(d(vec![("member", s(json))]))
        }
        "mesh.leave" => {
            let from = from.to_string();
            blocking(move || {
                let st = mesh::load(&home).map_err(problem)?;
                if let Some(me) = st.member.as_ref() {
                    // only the hub revokes: another linked node can't take this machine off its mesh
                    if !me.hub_node.is_empty() && me.hub_node != from {
                        return Err(PyError::new(
                            "ValueError",
                            format!(
                                "only {} (the node that runs this machine's mesh) can take it off the mesh",
                                me.hub
                            ),
                        ));
                    }
                    mesh::leave(&home).map_err(problem)?;
                    fusion_reads::logs::info(
                        "mesh: the hub revoked this machine, so it left the mesh",
                    );
                }
                Ok(())
            })
            .await?;
            Ok(d(vec![("ok", Py::Bool(true))]))
        }
        _ => Err(PyError::new(
            "ValueError",
            format!("unknown mesh request {t}"),
        )),
    }
}

/// A peer's addresses with its mesh address first, when this machine's tunnel reaches it (the port is the one its
/// other addresses use).
pub fn reach(p: &Dict, default_port: i64) -> Vec<String> {
    let mut out: Vec<String> = match p.get_str("addresses") {
        Some(Py::List(l)) => l.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let info = p.get_str("info").cloned().unwrap_or(Py::None);
    if let Some((_, Some(vpn), _)) = theirs(&info)
        && tunnel::reaches(vpn)
    {
        let port = out
            .first()
            .map_or(default_port, |a| peer::parse_address(a, default_port).1);
        let at = format!("{vpn}:{port}");
        if !out.contains(&at) {
            out.insert(0, at);
        }
    }
    out
}

/// A TCP connection to `ip:port` through this machine's mesh tunnel, as a tokio stream.
pub async fn dial(
    ip: Ipv4Addr,
    port: u16,
    timeout: Duration,
) -> std::io::Result<tokio::net::TcpStream> {
    let std = tokio::task::spawn_blocking(move || tunnel::dial(ip, port, timeout))
        .await
        .map_err(std::io::Error::other)??;
    std.set_nonblocking(true)?;
    tokio::net::TcpStream::from_std(std)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::peer::{Handler, Identity, connect, serve};

    fn dir(name: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("fusion-meshlink-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    /// The handler answering for `home` as the machine `name`, its requests coming from the node `from`.
    fn answering(home: PathBuf, name: &str, from: String) -> Handler {
        let name = name.to_string();
        Arc::new(move |m: Dict| {
            let (home, name, from) = (home.clone(), name.clone(), from.clone());
            Box::pin(async move {
                let t = text(&m, "t");
                answer(home, name, &from, &t, &m).await
            })
        })
    }

    /// A session from `from` to a server whose requests `answer` for `home` as the machine `name`.
    async fn link(at: &Path, home: PathBuf, name: &str) -> (Arc<Session>, crate::peer::Server) {
        let a = Arc::new(Identity::load(&at.join("id-a")).unwrap());
        let b = Arc::new(Identity::load(&at.join("id-b")).unwrap());
        // the server hears from a; the client (answering for the same home in these tests) from b
        let server_side = answering(home.clone(), name, crate::peer::node_id(&a.public));
        let client_side = answering(home, name, crate::peer::node_id(&b.public));
        let pa = a.public;
        let server = serve(
            "127.0.0.1",
            0,
            b,
            Arc::new(move |k| Box::pin(async move { k == pa })),
            Arc::new(move |ch| {
                let s = Session::new(ch, server_side.clone()).start();
                Box::pin(async move { s.closed.wait().await })
            }),
        )
        .await
        .unwrap();
        let ch = Arc::new(
            connect(&format!("127.0.0.1:{}", server.port), &a, 8.0)
                .await
                .unwrap(),
        );
        (Session::new(ch, client_side).start(), server)
    }

    fn info(home: &Path) -> Py {
        Py::Dict(d(vec![("mesh", hello(home).unwrap())]))
    }

    #[tokio::test]
    async fn the_hub_enrols_renews_and_revokes_a_node() {
        let (hub, node) = (dir("hub1"), dir("node1"));
        mesh::enable(&hub, true, fusion_mesh::api::now()).unwrap();
        let (session, server) = link(&dir("link1"), node.clone(), "gpu box").await;
        let at = format!("127.0.0.1:{}", server.port);

        settle(&hub, "mac", &session, &at, &info(&node))
            .await
            .unwrap();
        let st = mesh::load(&node).unwrap();
        let m = st.member.as_ref().expect("the node joined");
        assert!(st.settings.enabled);
        assert_eq!(m.lighthouses[0].address, "10.73.0.1");
        assert_eq!(m.lighthouses[0].at, vec!["127.0.0.1:4242".to_string()]);
        let devices = mesh::load(&hub).unwrap().devices;
        let gpu = devices
            .iter()
            .find(|d| d.name == "gpu box")
            .expect("signed on the hub");
        assert_eq!(gpu.kind, "fusion");
        assert_eq!(gpu.address, m.address);

        // nothing changed: nothing is signed again
        let before = std::fs::read_to_string(node.join("mesh.json")).unwrap();
        settle(&hub, "mac", &session, &at, &info(&node))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(node.join("mesh.json")).unwrap(),
            before
        );
        assert_eq!(mesh::load(&hub).unwrap().devices.len(), devices.len());

        // revoked on the hub: the node leaves, and isn't signed again
        mesh::revoke(&hub, &gpu.id, true, fusion_mesh::api::now()).unwrap();
        settle(&hub, "mac", &session, &at, &info(&node))
            .await
            .unwrap();
        let st = mesh::load(&node).unwrap();
        assert!(st.member.is_none() && !st.settings.enabled);
        settle(&hub, "mac", &session, &at, &info(&node))
            .await
            .unwrap();
        assert!(mesh::load(&node).unwrap().member.is_none());
        session.close().await;
        server.close();
    }

    #[tokio::test]
    async fn a_node_joins_the_hub_it_reaches_unless_told_not_to() {
        let (hub, node) = (dir("hub2"), dir("node2"));
        mesh::enable(&hub, true, fusion_mesh::api::now()).unwrap();
        let (session, server) = link(&dir("link2"), hub.clone(), "mac").await;
        let at = format!("127.0.0.1:{}", server.port);

        // left by hand: joining by itself is off
        mesh::set_auto_nodes(&node, false).unwrap();
        settle(&node, "gpu box", &session, &at, &info(&hub))
            .await
            .unwrap();
        assert!(mesh::load(&node).unwrap().member.is_none());

        mesh::set_auto_nodes(&node, true).unwrap();
        settle(&node, "gpu box", &session, &at, &info(&hub))
            .await
            .unwrap();
        let st = mesh::load(&node).unwrap();
        let m = st.member.as_ref().expect("the node joined");
        // the lighthouse is where the node reached the hub
        assert!(m.lighthouses[0].at.contains(&"127.0.0.1:4242".to_string()));
        assert_eq!(
            m.hub,
            mesh::load(&hub).unwrap().device(mesh::THIS).unwrap().name
        );

        // the hub stops taking nodes by itself: a node not on it yet isn't signed
        let other = dir("node2b");
        mesh::set_auto_nodes(&hub, false).unwrap();
        settle(&other, "laptop", &session, &at, &info(&hub))
            .await
            .unwrap();
        assert!(mesh::load(&other).unwrap().member.is_none());
        session.close().await;
        server.close();
    }

    #[tokio::test]
    async fn only_the_hub_renews_or_removes_a_node_and_joining_by_hand_holds() {
        let (hub, node) = (dir("hub3"), dir("node3"));
        let now = fusion_mesh::api::now();
        mesh::enable(&hub, true, now).unwrap();
        let key = mesh::member_key(&node).unwrap();
        let mut member = mesh::sign_member(&hub, "gpu box", &key, Vec::new(), now).unwrap();
        // what the answer claims about the hub's id is never kept
        member.hub_node = "someone else".into();
        let join = d(vec![
            ("t", s("mesh.join")),
            ("member", s(serde_json::to_string(&member).unwrap())),
        ]);
        let leave = d(vec![("t", s("mesh.leave"))]);
        let ask = |from: &str, t: &str, m: &Dict| {
            let (node, from, t, m) = (node.clone(), from.to_string(), t.to_string(), m.clone());
            async move { answer(node, "gpu box".into(), &from, &t, &m).await }
        };

        // joins only by hand (or left by hand): a linked node can't put it on a mesh
        mesh::set_auto_nodes(&node, false).unwrap();
        let e = ask("hub", "mesh.join", &join).await.unwrap_err();
        assert!(
            e.message.contains("only when added by hand"),
            "{}",
            e.message
        );
        assert!(mesh::load(&node).unwrap().member.is_none());

        mesh::set_auto_nodes(&node, true).unwrap();
        ask("hub", "mesh.join", &join).await.unwrap();
        let me = mesh::load(&node).unwrap().member.expect("joined");
        assert_eq!(me.hub_node, "hub");

        // another linked node can neither renew it nor take it off the mesh
        let e = ask("other", "mesh.join", &join).await.unwrap_err();
        assert!(e.message.contains("can renew it"), "{}", e.message);
        let e = ask("other", "mesh.leave", &leave).await.unwrap_err();
        assert!(e.message.contains("take it off the mesh"), "{}", e.message);
        assert!(mesh::load(&node).unwrap().member.is_some());

        // the hub can
        ask("hub", "mesh.join", &join).await.unwrap();
        ask("hub", "mesh.leave", &leave).await.unwrap();
        assert!(mesh::load(&node).unwrap().member.is_none());
    }

    #[test]
    fn a_peer_is_dialled_at_its_mesh_address_only_while_the_tunnel_reaches_it() {
        let p = d(vec![
            ("addresses", Py::List(vec![s("192.168.1.20:8790")])),
            (
                "info",
                Py::Dict(d(vec![(
                    "mesh",
                    Py::Dict(d(vec![("address", s("10.73.0.2")), ("port", int(4242))])),
                )])),
            ),
        ]);
        // no tunnel in this process
        assert_eq!(reach(&p, 8790), vec!["192.168.1.20:8790".to_string()]);
    }
}
