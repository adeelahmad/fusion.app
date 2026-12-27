//! The quick tunnel: https://<random>.trycloudflare.com to the MCP server, started by hand, gone when it's stopped
//! or pytts stops. pytts connects it itself (`edge.rs`, in this process: it can't outlive it), or
//! runs `cloudflared tunnel --no-autoupdate --url http://127.0.0.1:<port>` under the watchdog. Either way the only
//! place it sends requests to is the MCP server's port.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use cloudflare_quick_tunnel::api::{DEFAULT_SERVICE_URL, DEFAULT_USER_AGENT, request_tunnel};
use tokio_util::sync::CancellationToken;

use crate::cloudflared::{self, Said};
use crate::edge::{Builtin, CONNECTIONS};
use crate::named::{Connector, Ended, Leg, Report};
use crate::settings::TunnelCredentials;

/// How long the address, and then the first connection, may take.
const FIRST: Duration = Duration::from_secs(30);

/// What a quick tunnel says as it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickEvent {
    /// Its address (https://<words>.trycloudflare.com).
    Url(String),
    /// Connection n is registered, at this edge location.
    Up(u8, String),
    /// Connection n is down, for this reason.
    Down(u8, String),
}

pub type QuickReport = Arc<dyn Fn(QuickEvent) + Send + Sync>;

/// Runs a quick tunnel to 127.0.0.1:`port` until `stop`, saying its address as soon as it's known.
#[async_trait]
pub trait QuickConnector: Send + Sync {
    async fn run(&self, port: u16, stop: CancellationToken, report: QuickReport) -> Ended;
}

/// pytts itself.
pub struct BuiltinQuick {
    /// Another address for api.trycloudflare.com (a stand-in, for tests).
    pub service: Option<String>,
}

#[async_trait]
impl QuickConnector for BuiltinQuick {
    async fn run(&self, port: u16, stop: CancellationToken, report: QuickReport) -> Ended {
        let service = self.service.as_deref().unwrap_or(DEFAULT_SERVICE_URL);
        let made = tokio::select! {
            () = stop.cancelled() => return Ended::Stopped,
            made = tokio::time::timeout(FIRST, request_tunnel(service, DEFAULT_USER_AGENT)) => made,
        };
        let tunnel = match made {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => return Ended::Failed(e.to_string()),
            Err(_) => return Ended::Failed("Cloudflare didn't give an address in time".into()),
        };
        report(QuickEvent::Url(
            if tunnel.hostname.starts_with("https://") {
                tunnel.hostname.clone()
            } else {
                format!("https://{}", tunnel.hostname)
            },
        ));
        // a quick tunnel is a tunnel in Cloudflare's own account: connected as the named one is
        let creds = TunnelCredentials {
            account_tag: tunnel.account_tag,
            tunnel_id: tunnel.id,
            secret: base64::engine::general_purpose::STANDARD.encode(&tunnel.secret),
        };
        let up = Arc::new(tokio::sync::Notify::new());
        let why = Arc::new(std::sync::Mutex::new(String::new()));
        let legs: Report = {
            let (up, why) = (up.clone(), why.clone());
            Arc::new(move |leg| match leg {
                Leg::Up(n, at) => {
                    up.notify_one();
                    report(QuickEvent::Up(n, at));
                }
                Leg::Down(n, reason) => {
                    *why.lock().unwrap_or_else(|e| e.into_inner()) = reason.clone();
                    report(QuickEvent::Down(n, reason));
                }
            })
        };
        let edge = Builtin {
            connections: CONNECTIONS,
        };
        let mine = stop.child_token();
        let running = edge.run(&creds, port, mine.clone(), legs);
        tokio::pin!(running);
        // the first connection has a while to come up; after it they connect again by themselves
        tokio::select! {
            ended = &mut running => return ended,
            () = up.notified() => {}
            () = tokio::time::sleep(FIRST) => {
                mine.cancel();
                let _ = running.await;
                let why = why.lock().unwrap_or_else(|e| e.into_inner()).clone();
                return Ended::Failed(format!(
                    "couldn't connect to Cloudflare (is UDP port 7844 open to the internet?) {why}"
                ).trim().to_string());
            }
        }
        running.await
    }
}

/// cloudflared's arguments for a quick tunnel to this port.
pub fn quick_args(port: u16) -> Vec<String> {
    [
        "tunnel",
        "--no-autoupdate",
        "--url",
        &format!("http://127.0.0.1:{port}"),
    ]
    .map(str::to_string)
    .to_vec()
}

/// The cloudflared program.
pub struct CloudflaredQuick {
    pub program: PathBuf,
    /// The process whose end ends cloudflared (pytts's own).
    pub watch: u32,
}

#[async_trait]
impl QuickConnector for CloudflaredQuick {
    async fn run(&self, port: u16, stop: CancellationToken, report: QuickReport) -> Ended {
        let cf = match cloudflared::start(&self.program, &quick_args(port), &[], self.watch) {
            Ok(cf) => cf,
            Err(e) => return Ended::Failed(e),
        };
        let mut told = false;
        cloudflared::follow(cf, &stop, |line, said| {
            if !told && let Some(url) = cloudflared::quick_url(line) {
                told = true;
                report(QuickEvent::Url(url));
            }
            match said {
                Said::Up(n, at) => report(QuickEvent::Up(n, at)),
                Said::Down(n, why) => report(QuickEvent::Down(n, why)),
                Said::Error(_) | Said::Other => {}
            }
        })
        .await
    }
}
