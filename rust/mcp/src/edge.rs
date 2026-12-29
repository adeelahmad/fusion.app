//! pytts's own connection to Cloudflare's edge for the named tunnel, with no cloudflared: the pieces of
//! cloudflare-quick-tunnel (edge discovery, the QUIC dial, `RegisterConnection` over Cap'n Proto) and `proxy.rs`,
//! which hands each request to the MCP server, given the named tunnel's credentials. A quick tunnel is a named
//! tunnel in Cloudflare's own account, so the edge protocol is the same; only the crate's manager can't take
//! credentials (it asks api.trycloudflare.com for its own), so this file is the small adapter in its place:
//! a task per connection, each connecting again on its own after the edge drops it.
//!
//! What the crate doesn't do, cloudflared would: take the ingress Cloudflare pushes (every request goes to the
//! MCP server here, and the MCP server's gate answers 404 for any other hostname), and serve UDP or private
//! network routes (not used).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use cloudflare_quick_tunnel::TunnelError;
use cloudflare_quick_tunnel::edge::{EdgeAddr, IpVersionFilter, discover};
use cloudflare_quick_tunnel::manager::CLIENT_VERSION;
use cloudflare_quick_tunnel::quic_dial::{build_endpoint, dial_any};
use cloudflare_quick_tunnel::rpc::{
    ConnectionOptions, ControlSession, TunnelAuth, register_connection,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::named::{Connector, Ended, Leg, Report};
use crate::settings::TunnelCredentials;

/// How many connections to the edge (cloudflared keeps 4; 2 rides out one location going away).
pub const CONNECTIONS: u8 = 2;
/// Registrations the edge refuses in a row before the tunnel is set up again (its secret may have changed).
const REFUSALS: u32 = 3;

/// The edge connection.
pub struct Builtin {
    pub connections: u8,
}

/// 1 s, 2 s, 4 s ... up to 30 s.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(
        1u64.checked_shl(attempt.saturating_sub(1).min(5))
            .unwrap_or(30)
            .min(30),
    )
}

/// The most addresses one try goes through.
const TRIES: usize = 5;

/// Which of Cloudflare's servers each connection is on. A server takes one connection of a tunnel and refuses a
/// second as a duplicate, so no two go to the same one, and a refused one tries another address (as cloudflared does).
#[derive(Default)]
struct Servers {
    /// The one each connection has, or is trying.
    on: HashMap<u8, SocketAddr>,
    /// Those that refused each connection as a duplicate, since it was last up.
    refused: HashMap<u8, Vec<SocketAddr>>,
}

impl Servers {
    /// The next address for a connection, kept for it; `tried` are the ones that didn't answer this time.
    fn take(&mut self, index: u8, edges: &[EdgeAddr], tried: &[SocketAddr]) -> Option<EdgeAddr> {
        let free = |e: &&EdgeAddr| {
            let at = e.socket();
            !tried.contains(&at) && !self.on.iter().any(|(i, a)| *i != index && *a == at)
        };
        let refused = self.refused.get(&index).map_or(&[][..], Vec::as_slice);
        let fresh = edges
            .iter()
            .filter(free)
            .find(|e| !refused.contains(&e.socket()));
        // (all of them refused it: from the start again)
        let next = fresh.or_else(|| edges.iter().find(free)).copied();
        match next {
            Some(e) => self.on.insert(index, e.socket()),
            None => self.on.remove(&index),
        };
        next
    }

    /// It's up: what refused it before may have room again.
    fn up(&mut self, index: u8) {
        self.refused.remove(&index);
    }

    /// The server it's on says the tunnel is connected there already.
    fn duplicate(&mut self, index: u8) {
        if let Some(at) = self.on.remove(&index) {
            self.refused.entry(index).or_default().push(at);
        }
    }
}

/// The server has a connection of this tunnel already: another address is the answer, not another set-up.
fn is_duplicate(e: &TunnelError) -> bool {
    matches!(e, TunnelError::Register(why) if why.contains("EDUPCONN") || why.contains("duplicate connection"))
}

/// One try: the nearest edges, a QUIC connection to one of them, the tunnel registered on it.
async fn connect(
    endpoint: &quinn::Endpoint,
    auth: &TunnelAuth,
    tunnel_id: Uuid,
    index: u8,
    options: &ConnectionOptions,
    servers: &Mutex<Servers>,
) -> Result<(quinn::Connection, ControlSession, String), TunnelError> {
    let edges = discover(IpVersionFilter::Auto).await?;
    let mut tried = Vec::new();
    let conn = loop {
        let next = lock(servers).take(index, &edges, &tried);
        let Some(edge) = next else {
            return Err(TunnelError::QuicDial {
                attempts: tried.len(),
                last: "no other of Cloudflare's servers to try".into(),
            });
        };
        match dial_any(endpoint, &[edge]).await {
            Ok(c) => break c,
            Err(e) => {
                tried.push(edge.socket());
                if tried.len() >= TRIES {
                    return Err(e);
                }
            }
        }
    };
    let (details, control) = register_connection(&conn, auth, tunnel_id, index, options).await?;
    Ok((conn, control, details.location))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct Leg1 {
    index: u8,
    endpoint: quinn::Endpoint,
    auth: TunnelAuth,
    tunnel_id: Uuid,
    port: u16,
    client: reqwest::Client,
    options: ConnectionOptions,
    all: CancellationToken,
    refused: Arc<Mutex<Option<String>>>,
    servers: Arc<Mutex<Servers>>,
    report: Report,
}

impl Leg1 {
    /// Connected, then connected again whenever the edge lets go, until `all` is cancelled.
    async fn run(self) {
        let mut attempt = 0u32;
        let mut refusals = 0u32;
        let mut replace = false;
        loop {
            let mut options = self.options.clone();
            options.replace_existing = replace;
            options.num_previous_attempts = u8::try_from(attempt).unwrap_or(u8::MAX);
            let tried = tokio::select! {
                () = self.all.cancelled() => return,
                r = connect(&self.endpoint, &self.auth, self.tunnel_id, self.index, &options, &self.servers) => r,
            };
            match tried {
                Ok((conn, control, location)) => {
                    attempt = 0;
                    refusals = 0;
                    replace = true;
                    lock(&self.servers).up(self.index);
                    (self.report)(Leg::Up(self.index, location));
                    let stopped = tokio::select! {
                        biased;
                        () = self.all.cancelled() => true,
                        () = crate::proxy::serve(conn.clone(), self.port, self.client.clone()) => false,
                    };
                    if stopped {
                        control.shutdown_graceful(Duration::from_secs(5)).await;
                        conn.close(0u32.into(), b"client shutdown");
                        return;
                    }
                    drop(control);
                    (self.report)(Leg::Down(
                        self.index,
                        "the edge closed the connection".into(),
                    ));
                }
                Err(e) => {
                    let why = e.to_string();
                    if is_duplicate(&e) {
                        // (nothing's wrong with the tunnel, and the other connection stays up)
                        lock(&self.servers).duplicate(self.index);
                    } else if matches!(e, TunnelError::Register(_)) {
                        refusals += 1;
                        if refusals >= REFUSALS {
                            *self.refused.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(why.clone());
                            (self.report)(Leg::Down(self.index, why));
                            self.all.cancel();
                            return;
                        }
                    }
                    (self.report)(Leg::Down(self.index, why));
                }
            }
            attempt += 1;
            tokio::select! {
                () = self.all.cancelled() => return,
                () = tokio::time::sleep(backoff(attempt)) => {}
            }
        }
    }
}

#[async_trait]
impl Connector for Builtin {
    async fn run(
        &self,
        creds: &TunnelCredentials,
        port: u16,
        stop: CancellationToken,
        report: Report,
    ) -> Ended {
        let Ok(secret) = base64::engine::general_purpose::STANDARD.decode(creds.secret.trim())
        else {
            return Ended::Refused("the tunnel's secret isn't base64".into());
        };
        let Ok(tunnel_id) = Uuid::parse_str(&creds.tunnel_id) else {
            return Ended::Refused(format!("the tunnel id {} isn't a UUID", creds.tunnel_id));
        };
        let endpoint = match build_endpoint() {
            Ok(e) => e,
            Err(e) => return Ended::Failed(e.to_string()),
        };
        let all = stop.child_token();
        let refused = Arc::new(Mutex::new(None));
        let servers = Arc::new(Mutex::new(Servers::default()));
        // one client id for every connection of this run, as cloudflared has one
        let options = ConnectionOptions::default_for_quick_tunnel(CLIENT_VERSION);
        let client = match crate::proxy::client() {
            Ok(c) => c,
            Err(e) => return Ended::Failed(e),
        };
        let legs: Vec<_> = (0..self.connections.max(1))
            .map(|index| {
                tokio::spawn(
                    Leg1 {
                        index,
                        endpoint: endpoint.clone(),
                        auth: TunnelAuth {
                            account_tag: creds.account_tag.clone(),
                            tunnel_secret: secret.clone(),
                        },
                        tunnel_id,
                        port,
                        client: client.clone(),
                        options: options.clone(),
                        all: all.clone(),
                        refused: refused.clone(),
                        servers: servers.clone(),
                        report: report.clone(),
                    }
                    .run(),
                )
            })
            .collect();
        all.cancelled().await;
        for leg in legs {
            let _ = leg.await;
        }
        endpoint.wait_idle().await;
        if stop.is_cancelled() {
            return Ended::Stopped;
        }
        let why = refused.lock().unwrap_or_else(|p| p.into_inner()).take();
        Ended::Refused(why.unwrap_or_else(|| "the edge refused the tunnel".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_to_half_a_minute() {
        let secs: Vec<u64> = (1..=8).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    fn edges(n: u8) -> Vec<EdgeAddr> {
        (0..n)
            .map(|i| EdgeAddr {
                ip: std::net::Ipv4Addr::new(192, 0, 2, i).into(),
                port: 7844,
                version: cloudflare_quick_tunnel::edge::EdgeIpVersion::V4,
            })
            .collect()
    }

    #[test]
    fn no_two_connections_go_to_the_same_server() {
        let (all, mut s) = (edges(3), Servers::default());
        let at = |e: Option<EdgeAddr>| e.map(|e| e.socket());
        // (both looked at the same list, in the same order)
        assert_eq!(at(s.take(0, &all, &[])), Some(all[0].socket()));
        assert_eq!(at(s.take(1, &all, &[])), Some(all[1].socket()));
        // the second is refused (one from before is still there): the only other one, never the first's
        s.duplicate(1);
        assert_eq!(at(s.take(1, &all, &[])), Some(all[2].socket()));
        // that one too: back to the one that refused it first
        s.duplicate(1);
        assert_eq!(at(s.take(1, &all, &[])), Some(all[1].socket()));
        // one that doesn't answer is passed over
        let tried = [all[1].socket(), all[2].socket()];
        assert_eq!(at(s.take(1, &all, &tried)), None);
        // a connection made again may go where it was
        assert_eq!(at(s.take(0, &all, &[])), Some(all[0].socket()));
    }

    #[test]
    fn a_duplicate_isnt_a_refused_tunnel() {
        let e = |why: &str| TunnelError::Register(why.into());
        assert!(is_duplicate(&e(
            "duplicate connection (edge already has connIndex registered): EDUPCONN"
        )));
        assert!(!is_duplicate(&e("Unauthorized: Invalid tunnel secret")));
    }

    #[tokio::test]
    async fn bad_credentials_are_refused_before_any_connection() {
        let report: Report = Arc::new(|_| {});
        let c = TunnelCredentials {
            account_tag: "a".into(),
            tunnel_id: "not-a-uuid".into(),
            secret: "c2VjcmV0".into(),
        };
        let ended = Builtin { connections: 1 }
            .run(&c, 1, CancellationToken::new(), report.clone())
            .await;
        assert!(
            matches!(ended, Ended::Refused(ref w) if w.contains("isn't a UUID")),
            "{ended:?}"
        );
        let c = TunnelCredentials {
            secret: "%%%".into(),
            tunnel_id: Uuid::nil().to_string(),
            ..c
        };
        let ended = Builtin { connections: 1 }
            .run(&c, 1, CancellationToken::new(), report)
            .await;
        assert!(
            matches!(ended, Ended::Refused(ref w) if w.contains("base64")),
            "{ended:?}"
        );
    }
}
