//! The named tunnel: set up in the user's Cloudflare account (the tunnel `fusion-mcp` made, or found again: by
//! that name, else by its name before, `pytts-mcp`, kept as it is; its
//! ingress: the hostname to the MCP server, everything else 404; the hostname's CNAME to the tunnel), then kept
//! connected while pytts runs, connecting again after a failure. What connects is a `Connector`: pytts itself
//! (`edge.rs`) or the cloudflared program.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::cloudflare_api::Cloudflare;
use crate::settings::{
    LEGACY_TUNNEL_NAMES, McpSettings, Secrets, TUNNEL_NAME, TunnelCredentials, random_b64,
};

/// The ingress the tunnel's configuration holds: the hostname to the MCP server, every other request 404.
pub fn ingress(hostname: &str, port: u16) -> Value {
    json!([
        {"hostname": hostname, "service": format!("http://127.0.0.1:{port}")},
        {"service": "http_status:404"},
    ])
}

/// Where a tunnel's hostnames point.
pub fn cname_target(tunnel_id: &str) -> String {
    format!("{tunnel_id}.cfargotunnel.com")
}

#[derive(Serialize, Deserialize)]
struct TokenParts {
    a: String,
    t: String,
    s: String,
}

/// A tunnel token's parts (base64 of `{"a": account, "t": tunnel, "s": secret}`).
pub fn parse_token(token: &str) -> Result<TunnelCredentials, String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let token = token.trim();
    let bytes = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|e| e.decode(token).ok())
        .ok_or("the tunnel's token isn't base64")?;
    let p: TokenParts = serde_json::from_slice(&bytes)
        .map_err(|_| "the tunnel's token isn't one Cloudflare makes")?;
    Ok(TunnelCredentials {
        account_tag: p.a,
        tunnel_id: p.t,
        secret: p.s,
    })
}

/// The token for these credentials (what `cloudflared tunnel run` takes).
pub fn make_token(c: &TunnelCredentials) -> Result<String, String> {
    let json = serde_json::to_vec(&TokenParts {
        a: c.account_tag.clone(),
        t: c.tunnel_id.clone(),
        s: c.secret.clone(),
    })
    .map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(json))
}

/// Set the tunnel up (or check it's still as it should be): the credentials a connection needs.
pub async fn provision(
    cf: &dyn Cloudflare,
    settings: &McpSettings,
    secrets: &Secrets,
) -> Result<TunnelCredentials, String> {
    let missing = settings.named_missing(secrets);
    if !missing.is_empty() {
        return Err(format!(
            "the named tunnel needs {} (Settings > MCP and remote access)",
            missing.join(", ")
        ));
    }
    let n = &settings.named;
    let zone_id = cf.zone_id(&n.zone).await?;
    let mut found = Vec::new();
    for name in std::iter::once(TUNNEL_NAME).chain(LEGACY_TUNNEL_NAMES.iter().copied()) {
        found = cf.tunnels(&n.account_id, name).await?;
        if !found.is_empty() {
            break;
        }
    }
    let creds = match found.first() {
        // the one made before, its secret kept here
        Some(t) => match &secrets.tunnel {
            Some(c) if c.tunnel_id == t.id && c.account_tag == n.account_id => c.clone(),
            _ => parse_token(&cf.tunnel_token(&n.account_id, &t.id).await?)?,
        },
        None => {
            use base64::engine::general_purpose::STANDARD;
            let secret_b64 = random_b64(32, STANDARD)?;
            let secret = STANDARD.decode(&secret_b64).map_err(|e| e.to_string())?;
            let t = cf
                .create_tunnel(&n.account_id, TUNNEL_NAME, &secret)
                .await?;
            TunnelCredentials {
                account_tag: n.account_id.clone(),
                tunnel_id: t.id,
                secret: secret_b64,
            }
        }
    };
    cf.put_ingress(
        &n.account_id,
        &creds.tunnel_id,
        &ingress(&n.hostname, settings.port),
    )
    .await?;
    let target = cname_target(&creds.tunnel_id);
    let records = cf.dns_records(&zone_id, &n.hostname).await?;
    match records
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&n.hostname))
    {
        None => cf.create_cname(&zone_id, &n.hostname, &target).await?,
        Some(r) if r.kind == "CNAME" && r.content.eq_ignore_ascii_case(&target) && r.proxied => {}
        // pointing at a tunnel (this one unproxied, or one made before): pointed at this one
        Some(r)
            if r.kind == "CNAME"
                && r.content
                    .to_ascii_lowercase()
                    .ends_with(".cfargotunnel.com") =>
        {
            cf.update_cname(&zone_id, &r.id, &n.hostname, &target)
                .await?;
        }
        // anything else is the user's: left alone
        Some(r) => {
            return Err(format!(
                "{} already has a DNS record ({} {}): remove it in Cloudflare or choose another hostname",
                n.hostname, r.kind, r.content
            ));
        }
    }
    Ok(creds)
}

/// What a connector says about its connections to the edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leg {
    /// Connection `n` is registered, at this edge location.
    Up(u8, String),
    /// Connection `n` is down, for this reason.
    Down(u8, String),
}

pub type Report = Arc<dyn Fn(Leg) + Send + Sync>;

/// Why a connector stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Asked to stop.
    Stopped,
    /// The edge refused the tunnel's credentials: set it up again.
    Refused(String),
    /// Something else (the connector itself stopped).
    Failed(String),
}

/// Keeps a tunnel connected to Cloudflare's edge until asked to stop, reconnecting its connections itself.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn run(
        &self,
        creds: &TunnelCredentials,
        port: u16,
        stop: CancellationToken,
        report: Report,
    ) -> Ended;
}

/// The cloudflared program: `cloudflared tunnel --no-autoupdate run`, its token in TUNNEL_TOKEN (not on the
/// command line, where any user of the computer could read it), under the watchdog. Its log tells when
/// connections come and go; where requests go is the ingress Cloudflare keeps (`provision`).
pub struct Cloudflared {
    pub program: std::path::PathBuf,
    /// The process whose end ends cloudflared (pytts's own).
    pub watch: u32,
}

/// cloudflared's arguments for the named tunnel (its token goes in TUNNEL_TOKEN).
pub const RUN_ARGS: [&str; 3] = ["tunnel", "--no-autoupdate", "run"];

#[async_trait]
impl Connector for Cloudflared {
    async fn run(
        &self,
        creds: &TunnelCredentials,
        _port: u16,
        stop: CancellationToken,
        report: Report,
    ) -> Ended {
        let token = match make_token(creds) {
            Ok(t) => t,
            Err(e) => return Ended::Failed(e),
        };
        let args = RUN_ARGS.map(str::to_string);
        let cf = match crate::cloudflared::start(
            &self.program,
            &args,
            &[("TUNNEL_TOKEN", token)],
            self.watch,
        ) {
            Ok(cf) => cf,
            Err(e) => return Ended::Failed(e),
        };
        crate::cloudflared::follow(cf, &stop, |_, said| match said {
            crate::cloudflared::Said::Up(n, at) => report(Leg::Up(n, at)),
            crate::cloudflared::Said::Down(n, why) => report(Leg::Down(n, why)),
            _ => {}
        })
        .await
    }
}

/// The named tunnel's state, as the settings page shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NamedStatus {
    /// off, setting up, connecting, connected, reconnecting, error
    pub state: String,
    pub reason: String,
    pub tunnel_id: String,
    /// The edge locations connected now.
    pub locations: Vec<String>,
    /// When it came to this state (epoch seconds).
    pub since: f64,
}

impl Default for NamedStatus {
    fn default() -> Self {
        NamedStatus {
            state: "off".into(),
            reason: String::new(),
            tunnel_id: String::new(),
            locations: Vec::new(),
            since: 0.0,
        }
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub type SecretsNow = Arc<dyn Fn() -> Result<Secrets, String> + Send + Sync>;
pub type SaveCredentials = Arc<dyn Fn(&TunnelCredentials) -> Result<(), String> + Send + Sync>;
pub type CloudflareFor = Arc<dyn Fn(&str) -> Result<Arc<dyn Cloudflare>, String> + Send + Sync>;

/// What the runner works with.
pub struct Runner {
    pub settings: McpSettings,
    /// The secrets now, and saving the tunnel's credentials once known.
    pub secrets: SecretsNow,
    pub save_credentials: SaveCredentials,
    /// A Cloudflare API client for an API token.
    pub cloudflare: CloudflareFor,
    pub connector: Arc<dyn Connector>,
    pub status: Arc<Mutex<NamedStatus>>,
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
    /// Retry now (the settings page's button).
    pub poke: Arc<tokio::sync::Notify>,
    /// Longest wait between tries.
    pub max_wait: Duration,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Runner {
    fn set(&self, state: &str, reason: &str) {
        let mut s = lock(&self.status);
        if s.state != state || s.reason != reason {
            s.state = state.to_string();
            s.reason = reason.to_string();
            s.since = now();
        }
    }

    /// Wait before trying again (1, 2, 4 ... seconds up to `max_wait`), unless asked to stop or to try now.
    async fn pause(&self, attempt: u32, stop: &CancellationToken) {
        let secs = 1u64
            .checked_shl(attempt.saturating_sub(1).min(16))
            .unwrap_or(u64::MAX);
        let wait = Duration::from_secs(secs).min(self.max_wait);
        tokio::select! {
            () = stop.cancelled() => {}
            () = self.poke.notified() => {}
            () = tokio::time::sleep(wait) => {}
        }
    }

    /// Set up, connect, and connect again after every failure, until `stop`.
    pub async fn run(self, stop: CancellationToken) {
        let mut attempt = 0u32;
        let mut creds: Option<TunnelCredentials> = None;
        while !stop.is_cancelled() {
            let c = match creds.clone() {
                Some(c) => c,
                None => {
                    self.set("setting up", "");
                    match self.set_up().await {
                        Ok(c) => {
                            lock(&self.status).tunnel_id = c.tunnel_id.clone();
                            (self.log)(&format!(
                                "MCP: the named tunnel {} is set up for https://{}",
                                c.tunnel_id, self.settings.named.hostname
                            ));
                            creds = Some(c.clone());
                            c
                        }
                        Err(e) => {
                            self.set("error", &e);
                            attempt += 1;
                            self.pause(attempt, &stop).await;
                            continue;
                        }
                    }
                }
            };
            self.set("connecting", "");
            let came_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let report: Report = {
                let legs: Mutex<Vec<(u8, String)>> = Mutex::new(Vec::new());
                let (status, log, came_up) =
                    (self.status.clone(), self.log.clone(), came_up.clone());
                Arc::new(move |leg: Leg| {
                    let said = {
                        let mut legs = lock(&legs);
                        let mut s = lock(&status);
                        let mut said = None;
                        match leg {
                            Leg::Up(n, loc) => {
                                came_up.store(true, std::sync::atomic::Ordering::SeqCst);
                                legs.retain(|(i, _)| *i != n);
                                legs.push((n, loc));
                                if s.state != "connected" {
                                    said = Some("MCP: the named tunnel is connected".to_string());
                                    s.state = "connected".into();
                                    s.reason.clear();
                                    s.since = now();
                                }
                            }
                            Leg::Down(n, why) => {
                                legs.retain(|(i, _)| *i != n);
                                if legs.is_empty() && s.state != "reconnecting" {
                                    said = Some(format!(
                                        "MCP: the named tunnel is reconnecting: {why}"
                                    ));
                                    s.state = "reconnecting".into();
                                    s.reason = why;
                                    s.since = now();
                                }
                            }
                        }
                        s.locations = legs
                            .iter()
                            .map(|(_, l)| l.clone())
                            .filter(|l| !l.is_empty())
                            .collect();
                        said
                    };
                    if let Some(m) = said {
                        log(&m);
                    }
                })
            };
            let ended = self
                .connector
                .run(&c, self.settings.port, stop.child_token(), report)
                .await;
            lock(&self.status).locations.clear();
            match ended {
                Ended::Stopped => break,
                Ended::Refused(why) => {
                    // the tunnel was deleted or its secret changed: set it up again
                    creds = None;
                    self.set("reconnecting", &why);
                }
                Ended::Failed(why) => self.set("reconnecting", &why),
            }
            if stop.is_cancelled() {
                break;
            }
            // a connection that held starts the waits again from the shortest
            attempt = if came_up.load(std::sync::atomic::Ordering::SeqCst) {
                1
            } else {
                attempt + 1
            };
            self.pause(attempt, &stop).await;
        }
        self.set("off", "");
    }

    async fn set_up(&self) -> Result<TunnelCredentials, String> {
        let secrets = (self.secrets)()?;
        let missing = self.settings.named_missing(&secrets);
        if !missing.is_empty() {
            return Err(format!(
                "the named tunnel needs {} (Settings > MCP and remote access)",
                missing.join(", ")
            ));
        }
        let cf = (self.cloudflare)(&secrets.cloudflare_api_token)?;
        let c = provision(cf.as_ref(), &self.settings, &secrets).await?;
        if secrets.tunnel.as_ref() != Some(&c) {
            (self.save_credentials)(&c)?;
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloudflare_api::{DnsRecord, TunnelInfo};
    use crate::settings::{NamedSettings, TunnelMode};

    /// Cloudflare as a fake: what it holds, and every call made.
    #[derive(Default)]
    pub struct Fake {
        pub tunnels: Mutex<Vec<TunnelInfo>>,
        pub records: Mutex<Vec<DnsRecord>>,
        pub ingress: Mutex<Option<Value>>,
        pub calls: Mutex<Vec<String>>,
        pub token_secret: String,
        pub zone_missing: bool,
    }

    impl Fake {
        fn note(&self, call: String) {
            lock(&self.calls).push(call);
        }
    }

    #[async_trait]
    impl Cloudflare for Fake {
        async fn zone_id(&self, zone: &str) -> Result<String, String> {
            self.note(format!("zone {zone}"));
            if self.zone_missing {
                Err(format!("Cloudflare has no domain {zone}"))
            } else {
                Ok("zone1".into())
            }
        }
        async fn tunnels(&self, account: &str, name: &str) -> Result<Vec<TunnelInfo>, String> {
            self.note(format!("tunnels {account} {name}"));
            Ok(lock(&self.tunnels)
                .iter()
                .filter(|t| t.name == name)
                .cloned()
                .collect())
        }
        async fn create_tunnel(
            &self,
            account: &str,
            name: &str,
            secret: &[u8],
        ) -> Result<TunnelInfo, String> {
            self.note(format!("create {account} {name} {}", secret.len()));
            let t = TunnelInfo {
                id: "11111111-2222-3333-4444-555555555555".into(),
                name: name.into(),
            };
            lock(&self.tunnels).push(t.clone());
            Ok(t)
        }
        async fn tunnel_token(&self, account: &str, tunnel_id: &str) -> Result<String, String> {
            self.note(format!("token {tunnel_id}"));
            make_token(&TunnelCredentials {
                account_tag: account.into(),
                tunnel_id: tunnel_id.into(),
                secret: self.token_secret.clone(),
            })
        }
        async fn put_ingress(
            &self,
            _account: &str,
            tunnel_id: &str,
            ingress: &Value,
        ) -> Result<(), String> {
            self.note(format!("ingress {tunnel_id}"));
            *lock(&self.ingress) = Some(ingress.clone());
            Ok(())
        }
        async fn dns_records(&self, _zone_id: &str, name: &str) -> Result<Vec<DnsRecord>, String> {
            Ok(lock(&self.records)
                .iter()
                .filter(|r| r.name == name)
                .cloned()
                .collect())
        }
        async fn create_cname(
            &self,
            _zone_id: &str,
            name: &str,
            target: &str,
        ) -> Result<(), String> {
            self.note(format!("create cname {name} {target}"));
            lock(&self.records).push(DnsRecord {
                id: "r1".into(),
                kind: "CNAME".into(),
                name: name.into(),
                content: target.into(),
                proxied: true,
            });
            Ok(())
        }
        async fn update_cname(
            &self,
            _zone_id: &str,
            record_id: &str,
            name: &str,
            target: &str,
        ) -> Result<(), String> {
            self.note(format!("update cname {record_id} {name} {target}"));
            for r in lock(&self.records).iter_mut().filter(|r| r.id == record_id) {
                r.content = target.into();
                r.proxied = true;
            }
            Ok(())
        }
    }

    pub fn named_settings() -> McpSettings {
        McpSettings {
            enabled: true,
            port: 18920,
            tunnel: TunnelMode::Named,
            named: NamedSettings {
                account_id: "0123456789abcdef0123456789abcdef".into(),
                zone: "example.com".into(),
                hostname: "mcp.example.com".into(),
            },
            ..McpSettings::default()
        }
    }

    pub fn with_token() -> Secrets {
        Secrets {
            cloudflare_api_token: "cf-token".into(),
            ..Secrets::default()
        }
    }

    #[tokio::test]
    async fn a_new_tunnel_is_made_routed_and_pointed_at() {
        let cf = Fake::default();
        let s = named_settings();
        let c = provision(&cf, &s, &with_token()).await.unwrap();
        assert_eq!(c.tunnel_id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(c.account_tag, s.named.account_id);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&c.secret)
                .unwrap()
                .len(),
            32
        );
        assert_eq!(
            lock(&cf.ingress).clone().unwrap(),
            json!([{"hostname": "mcp.example.com", "service": "http://127.0.0.1:18920"}, {"service": "http_status:404"}])
        );
        let calls = lock(&cf.calls).clone();
        assert_eq!(
            calls,
            [
                "zone example.com",
                "tunnels 0123456789abcdef0123456789abcdef fusion-mcp",
                "tunnels 0123456789abcdef0123456789abcdef pytts-mcp",
                "create 0123456789abcdef0123456789abcdef fusion-mcp 32",
                "ingress 11111111-2222-3333-4444-555555555555",
                "create cname mcp.example.com 11111111-2222-3333-4444-555555555555.cfargotunnel.com",
            ]
        );
        // again, with the credentials kept: nothing made twice
        lock(&cf.calls).clear();
        let secrets = Secrets {
            tunnel: Some(c.clone()),
            ..with_token()
        };
        assert_eq!(provision(&cf, &s, &secrets).await.unwrap(), c);
        let calls = lock(&cf.calls).clone();
        assert!(
            !calls.iter().any(|c| c.starts_with("create")
                || c.starts_with("update")
                || c.starts_with("token")),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn a_tunnel_found_without_its_secret_is_taken_from_its_token() {
        let cf = Fake {
            token_secret: "c2VjcmV0".into(),
            ..Fake::default()
        };
        lock(&cf.tunnels).push(TunnelInfo {
            id: "abc".into(),
            name: TUNNEL_NAME.into(),
        });
        lock(&cf.records).push(DnsRecord {
            id: "old".into(),
            kind: "CNAME".into(),
            name: "mcp.example.com".into(),
            content: "zzz.cfargotunnel.com".into(),
            proxied: false,
        });
        let c = provision(&cf, &named_settings(), &with_token())
            .await
            .unwrap();
        assert_eq!(c.tunnel_id, "abc");
        assert_eq!(c.secret, "c2VjcmV0");
        let calls = lock(&cf.calls).clone();
        assert!(calls.contains(&"token abc".to_string()));
        assert!(
            calls.contains(&"update cname old mcp.example.com abc.cfargotunnel.com".to_string()),
            "{calls:?}"
        );
        assert!(!calls.iter().any(|c| c.starts_with("create")));
    }

    #[tokio::test]
    async fn a_tunnel_from_before_the_rename_is_kept() -> Result<(), String> {
        let cf = Fake {
            token_secret: "c2VjcmV0".into(),
            ..Fake::default()
        };
        let old = TunnelInfo {
            id: "old-tunnel".into(),
            name: "pytts-mcp".into(),
        };
        lock(&cf.tunnels).push(old.clone());
        let creds = TunnelCredentials {
            account_tag: named_settings().named.account_id,
            tunnel_id: old.id,
            secret: "c2VjcmV0".into(),
        };
        let secrets = Secrets {
            tunnel: Some(creds.clone()),
            ..with_token()
        };
        assert_eq!(provision(&cf, &named_settings(), &secrets).await?, creds);
        let calls = lock(&cf.calls).clone();
        // looked for by the new name, found by the old one: nothing made, renamed or taken again
        assert!(
            calls.contains(&"tunnels 0123456789abcdef0123456789abcdef fusion-mcp".to_string()),
            "{calls:?}"
        );
        assert!(
            calls.contains(&"tunnels 0123456789abcdef0123456789abcdef pytts-mcp".to_string()),
            "{calls:?}"
        );
        let account = named_settings().named.account_id;
        assert!(
            !calls
                .iter()
                .any(|c| c.starts_with(&format!("create {account}")) || c.starts_with("token")),
            "{calls:?}"
        );
        assert!(
            calls.contains(&"ingress old-tunnel".to_string()),
            "{calls:?}"
        );
        // one with the new name is the one, when there's one
        lock(&cf.tunnels).insert(
            0,
            TunnelInfo {
                id: "new-tunnel".into(),
                name: TUNNEL_NAME.into(),
            },
        );
        lock(&cf.calls).clear();
        let c = provision(&cf, &named_settings(), &with_token()).await?;
        assert_eq!(c.tunnel_id, "new-tunnel");
        assert!(!lock(&cf.calls).iter().any(|c| c.ends_with(" pytts-mcp")));
        Ok(())
    }

    #[tokio::test]
    async fn the_users_own_records_and_missing_settings_stop_the_set_up() {
        let cf = Fake::default();
        lock(&cf.records).push(DnsRecord {
            id: "web".into(),
            kind: "A".into(),
            name: "mcp.example.com".into(),
            content: "203.0.113.9".into(),
            proxied: true,
        });
        let e = provision(&cf, &named_settings(), &with_token())
            .await
            .unwrap_err();
        assert!(
            e.contains("already has a DNS record (A 203.0.113.9)"),
            "{e}"
        );
        assert!(
            !lock(&cf.calls).iter().any(|c| c.contains("cname")),
            "the user's record is left alone"
        );

        let e = provision(&cf, &named_settings(), &Secrets::default())
            .await
            .unwrap_err();
        assert!(e.contains("a Cloudflare API token"), "{e}");
        let cf = Fake {
            zone_missing: true,
            ..Fake::default()
        };
        let e = provision(&cf, &named_settings(), &with_token())
            .await
            .unwrap_err();
        assert!(e.contains("no domain example.com"), "{e}");
    }

    #[test]
    fn tokens_read_back() {
        let c = TunnelCredentials {
            account_tag: "acc".into(),
            tunnel_id: "tid".into(),
            secret: "c2VjcmV0".into(),
        };
        assert_eq!(parse_token(&make_token(&c).unwrap()).unwrap(), c);
        assert!(parse_token("not a token").is_err());
    }

    /// A connector that comes up, goes down with a reason, and is then refused once.
    struct Scripted {
        runs: Mutex<u32>,
    }

    #[async_trait]
    impl Connector for Scripted {
        async fn run(
            &self,
            _c: &TunnelCredentials,
            _port: u16,
            stop: CancellationToken,
            report: Report,
        ) -> Ended {
            let n = {
                let mut r = lock(&self.runs);
                *r += 1;
                *r
            };
            match n {
                1 => {
                    report(Leg::Up(0, "lax07".into()));
                    report(Leg::Up(1, "sjc01".into()));
                    report(Leg::Down(1, "edge went away".into()));
                    report(Leg::Down(0, "edge went away".into()));
                    Ended::Failed("both connections closed".into())
                }
                2 => Ended::Refused("Unauthorized: Invalid tunnel secret".into()),
                _ => {
                    report(Leg::Up(0, "lax07".into()));
                    stop.cancelled().await;
                    Ended::Stopped
                }
            }
        }
    }

    #[tokio::test]
    async fn the_runner_reconnects_sets_up_again_when_refused_and_stops() {
        let cf = Arc::new(Fake::default());
        let saved: Arc<Mutex<Vec<TunnelCredentials>>> = Arc::default();
        let status = Arc::new(Mutex::new(NamedStatus::default()));
        let logged: Arc<Mutex<Vec<String>>> = Arc::default();
        let runner = Runner {
            settings: named_settings(),
            secrets: Arc::new(with_token_ok),
            save_credentials: {
                let saved = saved.clone();
                Arc::new(move |c| {
                    lock(&saved).push(c.clone());
                    Ok(())
                })
            },
            cloudflare: {
                let cf = cf.clone();
                Arc::new(move |token| {
                    assert_eq!(token, "cf-token");
                    Ok(cf.clone() as Arc<dyn Cloudflare>)
                })
            },
            connector: Arc::new(Scripted {
                runs: Mutex::new(0),
            }),
            status: status.clone(),
            log: {
                let logged = logged.clone();
                Arc::new(move |m: &str| lock(&logged).push(m.to_string()))
            },
            poke: Arc::new(tokio::sync::Notify::new()),
            max_wait: Duration::from_millis(20),
        };
        let stop = CancellationToken::new();
        let task = tokio::spawn(runner.run(stop.clone()));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while lock(&status).state != "connected" || lock(&saved).len() < 2 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{:?}",
                lock(&status)
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(lock(&status).locations, ["lax07"]);
        // set up twice: at first, and after the edge refused the credentials
        assert_eq!(
            lock(&cf.calls)
                .iter()
                .filter(|c| c.starts_with("ingress"))
                .count(),
            2
        );
        let said = lock(&logged).clone();
        assert!(
            said.iter()
                .any(|m| m.contains("reconnecting: edge went away")),
            "{said:?}"
        );
        stop.cancel();
        task.await.unwrap();
        assert_eq!(lock(&status).state, "off");
    }

    fn with_token_ok() -> Result<Secrets, String> {
        Ok(with_token())
    }
}
