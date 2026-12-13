//! The quick tunnel: https://<random>.trycloudflare.com to the MCP server, started by hand, gone when it's stopped
//! or pytts stops. pytts connects it itself (cloudflare-quick-tunnel, in this process: it can't outlive it), or
//! runs `cloudflared tunnel --no-autoupdate --url http://127.0.0.1:<port>` under the watchdog. Either way the only
//! place it sends requests to is the MCP server's port.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cloudflare_quick_tunnel::QuickTunnelManager;
use tokio_util::sync::CancellationToken;

use crate::cloudflared::{self, Said};
use crate::named::Ended;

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
        let mut manager = QuickTunnelManager::new(port);
        if let Some(s) = &self.service {
            manager = manager.with_service_url(s.clone());
        }
        let handle = tokio::select! {
            () = stop.cancelled() => return Ended::Stopped,
            started = manager.start() => match started {
                Ok(h) => h,
                Err(e) => return Ended::Failed(e.to_string()),
            },
        };
        report(QuickEvent::Url(handle.url.clone()));
        report(QuickEvent::Up(0, handle.location.clone()));
        // its connections reconnect by themselves until it's shut down
        stop.cancelled().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), handle.shutdown()).await;
        Ended::Stopped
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
