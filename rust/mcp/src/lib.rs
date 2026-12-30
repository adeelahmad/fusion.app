//! pytts's MCP server and the tunnels that make it reachable from elsewhere (pytts-mcp).
//!
//! The server (`server.rs`) listens on 127.0.0.1 on a port of its own, takes only requests that carry the MCP
//! token, and offers read-only tools (`tools.rs`): Ask's tools for the recordings, given by the app, and a few that
//! ask the app's own API (`app_api.rs`). A tunnel exposes this
//! server's port and nothing else: a quick tunnel (https://<random>.trycloudflare.com, started and stopped by hand,
//! `quick.rs`), or the user's named tunnel (`named.rs`: set up through the Cloudflare API, `cloudflare_api.rs`;
//! kept connected while pytts runs). Either one is connected by pytts itself (`edge.rs`, cloudflare-quick-tunnel)
//! or by cloudflared under a watchdog that ends it with pytts (`cloudflared.rs`). The app's API and web app are
//! behind it only when the owner opens them, and only behind a sign-in (`signin.rs`, ADR-140).
//!
//! `Mcp` holds it together: the settings (mcp.json in pytts's home) and secrets (the app's store: secrets.yml),
//! the server and the tunnels started and stopped as the settings say, and what the settings page shows.

#![deny(unsafe_code)] // (but cloudflared's job object on Windows: kernel32's C API only)

pub mod actions;
pub mod app_api;
pub mod cloudflare_api;
pub mod cloudflared;
pub mod datasets;
pub mod edge;
pub mod named;
pub mod oauth;
pub mod proxy;
pub mod quick;
pub mod server;
pub mod settings;
pub mod signin;
pub mod tools;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::cloudflare_api::{Cloudflare, CloudflareClient};
use crate::named::{Connector, Ended, NamedStatus, Runner, now};
use crate::quick::{QuickConnector, QuickEvent, QuickReport};
use crate::settings::{Connector as ConnectorKind, Files, McpSettings, SecretStore, TunnelMode};

/// The API's routes for the settings page, behind the app's own sign-in.
pub const ROUTES: [&str; 13] = [
    "GET /api/remote-app",
    "PUT /api/remote-app",
    "POST /api/remote-app/signout",
    "GET /api/mcp",
    "PUT /api/mcp/settings",
    "GET /api/mcp/token",
    "POST /api/mcp/token",
    "POST /api/mcp/quick/start",
    "POST /api/mcp/quick/stop",
    "POST /api/mcp/named/retry",
    "POST /api/mcp/oauth/answer",
    "POST /api/mcp/oauth/act",
    "POST /api/mcp/oauth/disconnect",
];

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;
/// Finds a program (cloudflared) the way the app finds its tools.
pub type Finder = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;
pub type CloudflareFactory = named::CloudflareFor;

/// What the app gives the MCP service.
pub struct Setup {
    /// pytts's home (mcp.json, web.token).
    pub home: PathBuf,
    /// Where the secrets are kept (the app: secrets.yml).
    pub secrets: Arc<dyn SecretStore>,
    /// Where the app's API answers on this machine (`app_api::base_for`).
    pub api_base: String,
    /// The recordings' tools (Ask's, from the app); None: only the tools that ask the app's API.
    pub recordings: Option<Arc<dyn tools::RecordingTools>>,
    /// Fusion's named actions, done under the owner's permissions (the app's, ADR-223); None: no action tools.
    pub actions: Option<Arc<dyn actions::AppActions>>,
    pub version: String,
    pub log: Log,
    pub find: Finder,
    /// Another address for Cloudflare's API (a stand-in, for tests); None: api.cloudflare.com.
    pub cloudflare_api: Option<String>,
    /// Another address for the quick tunnel's service (a stand-in, for tests); None: api.trycloudflare.com.
    pub quick_service: Option<String>,
    /// Cloudflare's API made otherwise (tests); None: the real client.
    pub cloudflare: Option<CloudflareFactory>,
    /// What keeps the named tunnel connected, in place of the settings' choice (tests).
    pub connector: Option<Arc<dyn Connector>>,
    /// What runs the quick tunnel, in place of the settings' choice (tests).
    pub quick: Option<Arc<dyn QuickConnector>>,
    /// The process whose end ends cloudflared; None: this one.
    pub watch: Option<u32>,
    /// How OAuth fetches a client's metadata document (tests); None: over https.
    pub oauth_fetch: Option<oauth::Fetch>,
    /// Other addresses for github.com and its API (stand-ins, for tests).
    pub github: Option<(String, String)>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ServerStatus {
    /// off, running, error
    pub state: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct QuickStatus {
    /// off, starting, running, reconnecting, error
    pub state: String,
    pub url: String,
    pub error: String,
    pub since: f64,
    /// Its connections up now (index, edge location).
    #[serde(skip)]
    pub legs: Vec<(u8, String)>,
}

struct Control {
    settings: McpSettings,
    server: Option<server::Running>,
    quick: Option<(CancellationToken, tokio::task::JoinHandle<()>)>,
    named: Option<(CancellationToken, tokio::task::JoinHandle<()>, String)>,
}

/// The MCP service.
pub struct Mcp {
    files: Files,
    tools: tools::Tools,
    gate: Arc<server::Gate>,
    /// The whole app through the tunnel, behind its sign-in (ADR-140).
    app: Arc<signin::SignIn>,
    /// Something is shared by a link (ADR-194): the server and its tunnel run for that too.
    links: std::sync::atomic::AtomicBool,
    log: Log,
    find: Finder,
    cloudflare: CloudflareFactory,
    quick_service: Option<String>,
    connector: Option<Arc<dyn Connector>>,
    quick_connector: Option<Arc<dyn QuickConnector>>,
    watch: u32,
    control: tokio::sync::Mutex<Control>,
    server_status: Mutex<ServerStatus>,
    quick_status: Mutex<QuickStatus>,
    named_status: Arc<Mutex<NamedStatus>>,
    poke: Arc<tokio::sync::Notify>,
    /// Where cloudflared is, looked for at most every half minute (the page asks often).
    cloudflared: Mutex<Option<(Instant, Option<PathBuf>)>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A URL's host name (`https://abc.trycloudflare.com` -> `abc.trycloudflare.com`).
fn url_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

impl Mcp {
    pub fn new(setup: Setup) -> Result<Arc<Mcp>, String> {
        let files = Files {
            home: setup.home.clone(),
            secrets: setup.secrets,
        };
        let api = app_api::AppApi::new(&setup.api_base, setup.home.join("web.token"))?;
        let base = setup.cloudflare_api.clone();
        let cloudflare: CloudflareFactory = setup.cloudflare.unwrap_or_else(|| {
            Arc::new(move |token: &str| {
                Ok(Arc::new(CloudflareClient::new(token, base.as_deref())?) as Arc<dyn Cloudflare>)
            })
        });
        let (settings, _) = files.load();
        let gate = Arc::new(server::Gate::default());
        // OAuth for remote clients (ADR-077): the owner allows each one, in the app or with the MCP token
        gate.set_oauth(Some(oauth::OAuth::new(
            setup.home.clone(),
            format!("{}/settings", setup.api_base.trim_end_matches('/')),
            setup.oauth_fetch.unwrap_or_else(oauth::https_fetch),
            setup.log.clone(),
        )));
        let app = signin::SignIn::new(
            setup.home.clone(),
            files.secrets.clone(),
            setup.log.clone(),
            setup.github,
        )?;
        gate.set_app(Some(app.clone()));
        Ok(Arc::new(Mcp {
            app,
            links: std::sync::atomic::AtomicBool::new(false),
            files,
            tools: tools::Tools::new(api, &setup.version, setup.recordings)
                .with_actions(setup.actions),
            gate,
            log: setup.log,
            find: setup.find,
            cloudflare,
            quick_service: setup.quick_service,
            connector: setup.connector,
            quick_connector: setup.quick,
            watch: setup.watch.unwrap_or_else(std::process::id),
            control: tokio::sync::Mutex::new(Control {
                settings,
                server: None,
                quick: None,
                named: None,
            }),
            server_status: Mutex::new(ServerStatus {
                state: "off".into(),
                error: String::new(),
            }),
            quick_status: Mutex::new(QuickStatus {
                state: "off".into(),
                ..QuickStatus::default()
            }),
            named_status: Arc::new(Mutex::new(NamedStatus::default())),
            poke: Arc::new(tokio::sync::Notify::new()),
            cloudflared: Mutex::new(None),
        }))
    }

    /// As the app starts: the server (and the named tunnel) as the saved settings say. A quick tunnel is only
    /// ever started by hand.
    pub async fn start(self: &Arc<Self>) {
        let (settings, problem) = self.files.load();
        if let Some(p) = problem {
            (self.log)(&format!("MCP: {p}"));
        }
        let mut c = self.control.lock().await;
        self.apply(&mut c, settings, false).await;
    }

    /// As the app stops: the tunnels closed (each told to the edge), the server stopped.
    pub async fn stop(&self) {
        let mut c = self.control.lock().await;
        self.stop_quick(&mut c).await;
        self.stop_named(&mut c).await;
        if let Some(s) = c.server.take() {
            s.stop().await;
        }
    }

    /// The server's port while it runs.
    pub async fn port(&self) -> Option<u16> {
        self.control.lock().await.server.as_ref().map(|s| s.port)
    }

    /// Where cloudflared is (None: not installed).
    fn cloudflared_path(&self) -> Option<PathBuf> {
        let mut found = lock(&self.cloudflared);
        if let Some((at, path)) = found.as_ref()
            && at.elapsed() < Duration::from_secs(30)
        {
            return path.clone();
        }
        let path = (self.find)("cloudflared");
        *found = Some((Instant::now(), path.clone()));
        path
    }

    /// Whether anything needs the server: AI apps, the app itself behind its sign-in, or links someone shared.
    fn wanted(&self, s: &McpSettings) -> bool {
        s.enabled || self.app.on() || self.links.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Links are shared, so they can be opened from outside: the person's own tunnel when it's set up, else a quick
    /// one. `begin`: the person asked now (as the app starts, a quick tunnel isn't started by itself).
    pub async fn open_for_links(self: &Arc<Self>, begin: bool) -> Result<Value, String> {
        self.links.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut c = self.control.lock().await;
        let mut new = c.settings.clone();
        if begin && new.tunnel == TunnelMode::Off {
            new.tunnel = TunnelMode::Quick;
            self.files.save(&new)?;
        }
        let quick = new.tunnel == TunnelMode::Quick;
        self.apply(&mut c, new, false).await;
        drop(c);
        if begin && quick {
            return self.quick_start().await;
        }
        Ok(self.view().await)
    }

    /// Start, stop and restart the parts to match `new` (`named_again`: set the named tunnel up again even if its
    /// settings didn't change, as after a new Cloudflare token).
    async fn apply(self: &Arc<Self>, c: &mut Control, new: McpSettings, named_again: bool) {
        let old = std::mem::replace(&mut c.settings, new.clone());
        // the server runs for the app alone too, its MCP endpoint off
        self.gate.set_mcp(new.enabled);
        if !self.wanted(&new) {
            self.stop_quick(c).await;
            self.stop_named(c).await;
            if let Some(s) = c.server.take() {
                s.stop().await;
                (self.log)("MCP: the server is stopped");
            }
            *lock(&self.server_status) = ServerStatus {
                state: "off".into(),
                error: String::new(),
            };
            return;
        }
        let moved = c.server.as_ref().is_some_and(|s| s.port != new.port);
        if moved {
            self.stop_quick(c).await; // it points at the old port
            if let Some(s) = c.server.take() {
                s.stop().await;
            }
        }
        if c.server.is_none() {
            let started = match self.files.token() {
                Ok(token) => {
                    self.gate.set_token(&token);
                    server::start(new.port, self.gate.clone(), self.tools.clone()).await
                }
                Err(e) => Err(e),
            };
            match started {
                Ok(s) => {
                    (self.log)(&format!(
                        "MCP: the server is on http://127.0.0.1:{}{}",
                        s.port,
                        server::PATH
                    ));
                    *lock(&self.server_status) = ServerStatus {
                        state: "running".into(),
                        error: String::new(),
                    };
                    c.server = Some(s);
                }
                Err(e) => {
                    (self.log)(&format!("MCP: the server can't start: {e}"));
                    *lock(&self.server_status) = ServerStatus {
                        state: "error".into(),
                        error: e,
                    };
                }
            }
        }
        if new.tunnel != TunnelMode::Quick || c.server.is_none() || old.connector != new.connector {
            self.stop_quick(c).await;
        }
        let named_changed = old.named != new.named
            || old.port != new.port
            || old.connector != new.connector
            || moved
            || named_again;
        if new.tunnel != TunnelMode::Named {
            self.stop_named(c).await;
        } else if c.server.is_none() {
            self.stop_named(c).await;
            let why = lock(&self.server_status).error.clone();
            self.set_named("error", &format!("the MCP server isn't running: {why}"));
        } else if c.named.is_none() || named_changed {
            self.stop_named(c).await;
            self.start_named(c);
        }
    }

    fn set_named(&self, state: &str, reason: &str) {
        let mut s = lock(&self.named_status);
        s.state = state.into();
        s.reason = reason.into();
        s.since = now();
    }

    const NO_CLOUDFLARED: &str =
        "cloudflared isn't installed (or not on PATH): install it, or let Fusion connect by itself";

    fn start_named(&self, c: &mut Control) {
        let connector: Arc<dyn Connector> = match (&self.connector, c.settings.connector) {
            (Some(k), _) => k.clone(),
            (None, ConnectorKind::Builtin) => Arc::new(edge::Builtin {
                connections: edge::CONNECTIONS,
            }),
            (None, ConnectorKind::Cloudflared) => match self.cloudflared_path() {
                Some(program) => Arc::new(named::Cloudflared {
                    program,
                    watch: self.watch,
                }),
                None => {
                    self.set_named("error", Self::NO_CLOUDFLARED);
                    return;
                }
            },
        };
        let files = self.files.clone();
        let saving = self.files.clone();
        let runner = Runner {
            settings: c.settings.clone(),
            secrets: Arc::new(move || files.secrets_now()),
            save_credentials: Arc::new(move |creds| saving.save_tunnel(creds)),
            cloudflare: self.cloudflare.clone(),
            connector,
            status: self.named_status.clone(),
            log: self.log.clone(),
            poke: self.poke.clone(),
            max_wait: Duration::from_secs(300),
        };
        let host = c.settings.named.hostname.clone();
        if !host.is_empty() {
            self.gate.allow_host(&host);
        }
        let stop = CancellationToken::new();
        let task = tokio::spawn(runner.run(stop.clone()));
        c.named = Some((stop, task, host));
    }

    async fn stop_named(&self, c: &mut Control) {
        if let Some((stop, mut task, host)) = c.named.take() {
            stop.cancel();
            if !host.is_empty() {
                self.gate.forget_host(&host);
            }
            // each connection says goodbye to the edge (a few seconds at most)
            if tokio::time::timeout(Duration::from_secs(8), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        *lock(&self.named_status) = NamedStatus::default();
    }

    async fn stop_quick(&self, c: &mut Control) {
        if let Some((stop, mut task)) = c.quick.take() {
            stop.cancel();
            // its connections are closed (the edge is told; a few seconds at most)
            if tokio::time::timeout(Duration::from_secs(8), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        let was = std::mem::replace(
            &mut *lock(&self.quick_status),
            QuickStatus {
                state: "off".into(),
                ..QuickStatus::default()
            },
        );
        if !was.url.is_empty() {
            self.gate.forget_host(&url_host(&was.url));
            if was.state != "error" {
                (self.log)(&format!("MCP: the quick tunnel {} is stopped", was.url));
            }
        }
    }

    /// What the quick tunnel says, while it's the one running (`stop` not cancelled).
    fn quick_event(&self, event: QuickEvent) {
        let said = {
            let mut q = lock(&self.quick_status);
            match event {
                QuickEvent::Url(url) => {
                    self.gate.allow_host(&url_host(&url));
                    q.url = url;
                    (!q.legs.is_empty() && q.state != "running").then(|| {
                        q.state = "running".into();
                        q.since = now();
                        format!("MCP: the quick tunnel is {}{}", q.url, server::PATH)
                    })
                }
                QuickEvent::Up(n, at) => {
                    q.legs.retain(|(i, _)| *i != n);
                    q.legs.push((n, at));
                    (q.state != "running" && !q.url.is_empty()).then(|| {
                        q.state = "running".into();
                        q.error.clear();
                        q.since = now();
                        format!("MCP: the quick tunnel is {}{}", q.url, server::PATH)
                    })
                }
                QuickEvent::Down(n, why) => {
                    q.legs.retain(|(i, _)| *i != n);
                    (q.legs.is_empty() && q.state == "running").then(|| {
                        q.state = "reconnecting".into();
                        q.since = now();
                        format!("MCP: the quick tunnel is reconnecting: {why}")
                    })
                }
            }
        };
        if let Some(m) = said {
            (self.log)(&m);
        }
    }

    /// The quick tunnel ended by itself (asked to stop: nothing to say).
    fn quick_ended(&self, ended: Ended) {
        let why = match ended {
            Ended::Stopped => return,
            Ended::Refused(why) | Ended::Failed(why) => why,
        };
        let url = {
            let mut q = lock(&self.quick_status);
            let url = std::mem::take(&mut q.url);
            *q = QuickStatus {
                state: "error".into(),
                error: why.clone(),
                since: now(),
                ..QuickStatus::default()
            };
            url
        };
        if !url.is_empty() {
            self.gate.forget_host(&url_host(&url));
        }
        (self.log)(&format!("MCP: the quick tunnel stopped: {why}"));
    }

    /// Start a quick tunnel to the server (by hand; it lives until stopped or the app stops). It starts in the
    /// background: the page sees "starting", then the URL or why it couldn't.
    pub async fn quick_start(self: &Arc<Self>) -> Result<Value, String> {
        let mut c = self.control.lock().await;
        if !self.wanted(&c.settings) {
            return Err(
                "turn the MCP server on first, or open Fusion itself with a sign-in".into(),
            );
        }
        if c.settings.tunnel != TunnelMode::Quick {
            return Err("choose the quick tunnel first (and save)".into());
        }
        let Some(port) = c.server.as_ref().map(|s| s.port) else {
            return Err(format!(
                "the MCP server isn't running: {}",
                lock(&self.server_status).error
            ));
        };
        // one that ended by itself is gone
        if c.quick.as_ref().is_some_and(|(_, task)| task.is_finished()) {
            c.quick = None;
        }
        if c.quick.is_none() {
            let connector: Arc<dyn QuickConnector> =
                match (&self.quick_connector, c.settings.connector) {
                    (Some(q), _) => q.clone(),
                    (None, ConnectorKind::Builtin) => Arc::new(quick::BuiltinQuick {
                        service: self.quick_service.clone(),
                    }),
                    (None, ConnectorKind::Cloudflared) => match self.cloudflared_path() {
                        Some(program) => Arc::new(quick::CloudflaredQuick {
                            program,
                            watch: self.watch,
                        }),
                        None => return Err(Self::NO_CLOUDFLARED.into()),
                    },
                };
            *lock(&self.quick_status) = QuickStatus {
                state: "starting".into(),
                since: now(),
                ..QuickStatus::default()
            };
            let stop = CancellationToken::new();
            let report: QuickReport = {
                let (me, stop) = (Arc::downgrade(self), stop.clone());
                Arc::new(move |event| {
                    if let Some(me) = me.upgrade()
                        && !stop.is_cancelled()
                    {
                        me.quick_event(event);
                    }
                })
            };
            let (me, until) = (Arc::downgrade(self), stop.clone());
            let task = tokio::spawn(async move {
                let ended = connector.run(port, until.clone(), report).await;
                if let Some(me) = me.upgrade()
                    && !until.is_cancelled()
                {
                    me.quick_ended(ended);
                }
            });
            c.quick = Some((stop, task));
        }
        drop(c);
        Ok(self.view().await)
    }

    pub async fn quick_stop(&self) -> Result<Value, String> {
        let mut c = self.control.lock().await;
        self.stop_quick(&mut c).await;
        drop(c);
        Ok(self.view().await)
    }

    /// Try the named tunnel again now (set up again first when it isn't set up).
    pub async fn named_retry(self: &Arc<Self>) -> Result<Value, String> {
        let mut c = self.control.lock().await;
        if !self.wanted(&c.settings) || c.settings.tunnel != TunnelMode::Named {
            return Err("choose the named tunnel first (and save)".into());
        }
        if c.named.is_none() || lock(&self.named_status).state == "error" {
            let s = c.settings.clone();
            self.apply(&mut c, s, true).await;
        } else {
            self.poke.notify_one();
        }
        drop(c);
        Ok(self.view().await)
    }

    /// The MCP token (made now if there's none yet).
    pub fn token(&self) -> Result<Value, String> {
        let t = self.files.token()?;
        self.gate.set_token(&t);
        Ok(json!({"token": t}))
    }

    /// A new MCP token: the old one stops working at once.
    pub fn new_token(&self) -> Result<Value, String> {
        let t = self.files.new_token()?;
        self.gate.set_token(&t);
        (self.log)("MCP: a new token was made; the old one no longer works");
        Ok(json!({"token": t}))
    }

    /// Save the settings (`{"settings": {...}, "cloudflare_api_token": "..."}`: the token only when it's sent;
    /// "" removes it) and start, stop or restart what they change.
    pub async fn put_settings(self: &Arc<Self>, body: &Value) -> Result<Value, String> {
        let given = body
            .get("settings")
            .cloned()
            .unwrap_or_else(|| body.clone());
        let new: McpSettings =
            serde_json::from_value(given).map_err(|e| format!("the settings aren't right: {e}"))?;
        let new = new.checked()?;
        let mut named_again = false;
        if let Some(t) = body.get("cloudflare_api_token").filter(|t| !t.is_null()) {
            let t = t.as_str().ok_or("cloudflare_api_token: text")?.trim();
            named_again = self.files.set_cloudflare_token(t)?;
        }
        self.files.save(&new)?;
        let mut c = self.control.lock().await;
        self.apply(&mut c, new, named_again).await;
        drop(c);
        Ok(self.view().await)
    }

    /// What the settings page shows: the settings, the endpoints, each part's state and why.
    pub async fn view(&self) -> Value {
        let (settings, port) = {
            let c = self.control.lock().await;
            (c.settings.clone(), c.server.as_ref().map(|s| s.port))
        };
        let (_, problem) = self.files.load();
        let secrets = self.files.secrets_now();
        let quick = lock(&self.quick_status).clone();
        let named = lock(&self.named_status).clone();
        let endpoint = |base: &str| {
            if base.is_empty() {
                String::new()
            } else {
                format!("{base}{}", server::PATH)
            }
        };
        let host = &settings.named.hostname;
        json!({
            "settings": settings,
            "cloudflare_token": secrets.as_ref().is_ok_and(|s| !s.cloudflare_api_token.is_empty()),
            "problem": problem.or(secrets.err()).unwrap_or_default(),
            "local": format!("http://127.0.0.1:{}{}", port.unwrap_or(settings.port), server::PATH),
            "server": lock(&self.server_status).clone(),
            "quick": {
                "state": quick.state, "url": quick.url, "endpoint": endpoint(&quick.url),
                "error": quick.error, "since": quick.since,
                "locations": quick.legs.iter().map(|(_, l)| l.clone()).filter(|l| !l.is_empty()).collect::<Vec<_>>(),
            },
            "named": {
                "state": named.state, "reason": named.reason, "tunnel_id": named.tunnel_id,
                "locations": named.locations, "since": named.since, "hostname": host,
                "endpoint": if host.is_empty() { String::new() } else { format!("https://{host}{}", server::PATH) },
            },
            "cloudflared": self.cloudflared_path().map(|p| p.display().to_string()).unwrap_or_default(),
            "tools": self.tools.names().await,
            "oauth": self.gate.oauth().map(|o| o.view()).unwrap_or(Value::Null),
        })
    }

    /// The app itself: what a signed-in request from the tunnel is handed to.
    pub fn set_app(&self, app: server::HookHandler) {
        self.app.set_app(app);
    }

    /// The app's part of the settings page: who may sign in, who is, and the addresses it's open at now.
    pub async fn app_view(&self) -> Value {
        let settings = self.control.lock().await.settings.clone();
        let quick = lock(&self.quick_status).clone();
        let named = lock(&self.named_status).clone();
        let host = &settings.named.hostname;
        let mut v = self.app.view();
        let at = match settings.tunnel {
            TunnelMode::Quick if quick.state == "running" => quick.url,
            TunnelMode::Named if named.state == "connected" => format!("https://{host}"),
            _ => String::new(),
        };
        let open = !at.is_empty() && self.app.open_at(&url_host(&at));
        v["tunnel"] = json!(settings.tunnel);
        v["on"] = json!(self.app.on());
        v["address"] = json!(if open { at } else { String::new() });
        v["callback"] = json!(if host.is_empty() {
            String::new()
        } else {
            format!("https://{host}{}/callback", signin::PATH)
        });
        v
    }

    /// Save who may sign in, then start or stop what that changes.
    pub async fn put_app(self: &Arc<Self>, body: &Value) -> Result<Value, String> {
        let mut c = self.control.lock().await;
        self.app.put(body).await?;
        let s = c.settings.clone();
        self.apply(&mut c, s, false).await;
        drop(c);
        Ok(self.app_view().await)
    }

    /// End a session (`{"id"}`), or every one (`{}`).
    pub async fn app_sign_out(&self, body: &Value) -> Result<Value, String> {
        self.app.sign_out(body["id"].as_str())?;
        Ok(self.app_view().await)
    }

    /// Allow or deny a client waiting on OAuth's page (`{"request": id, "allow": bool}`).
    pub async fn oauth_answer(&self, body: &Value) -> Result<Value, String> {
        let o = self.gate.oauth().ok_or("OAuth is off")?;
        let request = body["request"].as_str().ok_or("request: text")?;
        let allow = body["allow"].as_bool().ok_or("allow: true or false")?;
        o.answer(request, allow)?;
        Ok(self.view().await)
    }

    /// Let an OAuth connection do things in Fusion, or only read (`{"id": grant id, "on": bool}`).
    pub async fn oauth_act(&self, body: &Value) -> Result<Value, String> {
        let o = self.gate.oauth().ok_or("OAuth is off")?;
        o.let_act(
            body["id"].as_str().ok_or("id: text")?,
            body["on"].as_bool().ok_or("on: true or false")?,
        )?;
        Ok(self.view().await)
    }

    /// End an OAuth connection (`{"id": grant or client id}`): its tokens stop working at once.
    pub async fn oauth_disconnect(&self, body: &Value) -> Result<Value, String> {
        let o = self.gate.oauth().ok_or("OAuth is off")?;
        o.disconnect(body["id"].as_str().ok_or("id: text")?)?;
        Ok(self.view().await)
    }
}
