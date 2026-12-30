//! The MCP server: rmcp's streamable HTTP service (stateless, JSON answers: they pass through a tunnel's proxy
//! whole) on 127.0.0.1, behind a gate that every request passes first: the Host must be this machine or a
//! tunnel's hostname (anything else is 404, as the named tunnel's ingress says), and the request must carry the
//! MCP token (`Authorization: Bearer ...`, else 401). The endpoint is `/mcp`; every other path is 404, with the
//! token or without it, but for webhooks' calls (`POST /hooks/<id>`, ADR-062): those are handed to the app's
//! handler ([`set_hook_handler`]) as they came, marked `X-Fusion-Via: tunnel`, and the hook's own token is their check;
//! and for paired phones' (`/phone/v1/<call>`, ADR-139), handed over the same way ([`set_phone_handler`]). When the
//! owner opened the whole app to the tunnel (ADR-140), everything else at a tunnel's hostname goes to its sign-in
//! (`signin.rs`).

use std::sync::{Arc, RwLock};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

use crate::tools::Tools;

/// The MCP endpoint's path.
pub const PATH: &str = "/mcp";
/// Webhooks' calls: `POST /hooks/<id>`.
pub const HOOKS: &str = "/hooks/";

/// What answers a webhook's call that came through the tunnel (the app's own `/hooks/{id}` route).
pub type HookHandler = Arc<
    dyn Fn(Request) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>
        + Send
        + Sync,
>;

static HOOK_HANDLER: RwLock<Option<HookHandler>> = RwLock::new(None);

/// The app's handler for webhooks' calls (None: they're 404 here, as any other path).
pub fn set_hook_handler(h: Option<HookHandler>) {
    *HOOK_HANDLER.write().unwrap_or_else(|e| e.into_inner()) = h;
}

fn hook_handler() -> Option<HookHandler> {
    HOOK_HANDLER
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Paired phones' calls: `/phone/v1/<call>` (ADR-139).
pub const PHONE: &str = "/phone/v1/";

static PHONE_HANDLER: RwLock<Option<HookHandler>> = RwLock::new(None);

/// The app's handler for paired phones' calls, which checks each phone's own token (None: they're 404 here).
pub fn set_phone_handler(h: Option<HookHandler>) {
    *PHONE_HANDLER.write().unwrap_or_else(|e| e.into_inner()) = h;
}

/// `/phone/v1/<call>`: one segment after the prefix.
fn is_phone_call(path: &str) -> bool {
    path.strip_prefix(PHONE)
        .is_some_and(|call| !call.is_empty() && !call.contains('/'))
}

/// What was shared by a link (ADR-194): `/s/<link>`, `/s/<link>/file` and `/s/<link>/stream/<part>`.
pub const SHARED: &str = "/s/";

static SHARED_HANDLER: RwLock<Option<HookHandler>> = RwLock::new(None);

/// The app's handler for links someone shared, which knows them (None: they're 404 here).
pub fn set_shared_handler(h: Option<HookHandler>) {
    *SHARED_HANDLER.write().unwrap_or_else(|e| e.into_inner()) = h;
}

/// A link's address or one under it (as `SHARED`), the link 64 hex digits.
fn is_shared(path: &str) -> bool {
    path.strip_prefix(SHARED).is_some_and(|rest| {
        let (link, more) = rest.split_once('/').unwrap_or((rest, "file"));
        link.len() == 64
            && link.bytes().all(|b| b.is_ascii_hexdigit())
            && (more == "file"
                || more
                    .strip_prefix("stream/")
                    .is_some_and(|p| !p.is_empty() && !p.contains('/')))
    })
}

/// `/hooks/<id>`: one segment after the prefix.
fn is_hook_call(path: &str) -> bool {
    path.strip_prefix(HOOKS)
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}
/// The names this machine answers to.
pub const LOCAL_HOSTS: [&str; 4] = ["127.0.0.1", "localhost", "[::1]", "::1"];

/// What the gate checks against: the token now (it can be replaced at any time) and the tunnels' hostnames.
#[derive(Default)]
pub struct Gate {
    token: RwLock<String>,
    hosts: RwLock<Vec<String>>,
    /// OAuth (ADR-077): its tokens pass too, and its paths answer. None: the MCP token only.
    oauth: RwLock<Option<Arc<crate::oauth::OAuth>>>,
    /// The app behind its sign-in (ADR-140); None: never here.
    app: RwLock<Option<Arc<crate::signin::SignIn>>>,
    /// The MCP endpoint is off (the server runs for the app alone).
    mcp_off: std::sync::atomic::AtomicBool,
}

fn read<T: Clone>(l: &RwLock<T>) -> T {
    l.read().unwrap_or_else(|e| e.into_inner()).clone()
}

impl Gate {
    pub fn set_token(&self, token: &str) {
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token.to_string();
    }

    /// The app's sign-in: with it, a tunnel's hostname may answer the whole app.
    pub fn set_app(&self, app: Option<Arc<crate::signin::SignIn>>) {
        *self.app.write().unwrap_or_else(|e| e.into_inner()) = app;
    }

    /// Answer the MCP endpoint and its OAuth, or not.
    pub fn set_mcp(&self, on: bool) {
        self.mcp_off.store(!on, std::sync::atomic::Ordering::SeqCst);
    }

    /// The app's sign-in, when this request came to a tunnel's hostname the app is open at.
    fn app_at(&self, headers: &HeaderMap) -> Option<Arc<crate::signin::SignIn>> {
        let host = headers.get(header::HOST)?.to_str().ok()?;
        let name = host_name(host).to_ascii_lowercase();
        read(&self.app).filter(|a| read(&self.hosts).contains(&name) && a.open_at(&name))
    }

    /// Turn OAuth on (or off with None).
    pub fn set_oauth(&self, oauth: Option<Arc<crate::oauth::OAuth>>) {
        *self.oauth.write().unwrap_or_else(|e| e.into_inner()) = oauth;
    }

    pub fn oauth(&self) -> Option<Arc<crate::oauth::OAuth>> {
        read(&self.oauth)
    }

    /// This is the MCP token (typed on OAuth's page).
    pub fn mcp_token_is(&self, given: &str) -> bool {
        let token = read(&self.token);
        !token.is_empty() && same(given.as_bytes(), token.as_bytes())
    }

    /// A tunnel's hostname, answered from now on.
    pub fn allow_host(&self, host: &str) {
        let host = host.to_ascii_lowercase();
        let mut hosts = self.hosts.write().unwrap_or_else(|e| e.into_inner());
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }

    pub fn forget_host(&self, host: &str) {
        let host = host.to_ascii_lowercase();
        self.hosts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|h| *h != host);
    }

    pub fn hosts(&self) -> Vec<String> {
        read(&self.hosts)
    }

    /// The Host header's name (no port) is this machine's or a tunnel's.
    pub fn host_ok(&self, headers: &HeaderMap) -> bool {
        let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let name = host_name(host).to_ascii_lowercase();
        LOCAL_HOSTS.contains(&name.as_str()) || read(&self.hosts).contains(&name)
    }

    /// The request carries the MCP token (compared in time that doesn't depend on where it differs), or an OAuth
    /// access token for the address it came to.
    pub fn token_ok(&self, headers: &HeaderMap) -> bool {
        self.access(headers).is_some()
    }
}

/// Who a request to the endpoint is from and what it may do, as the gate found it: the tools read it from the
/// request's extensions (ADR-127). None there: only the tools that read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// The app's name (an OAuth connection's), or "MCP token".
    pub who: String,
    /// It may make datasets (fusion.datasets): the MCP token, or a connection the owner allowed it for.
    pub datasets: bool,
    /// It may do Fusion's actions (fusion.actions, ADR-223): the MCP token, or a connection the owner let do things.
    pub actions: bool,
    /// It's the owner's own MCP token: the tools that start work on their recordings (transcribe the rest,
    /// ADR-133) too. No OAuth app gets those.
    pub owner: bool,
}

impl Gate {
    /// What the request's token lets it do (None: no token that passes).
    pub fn access(&self, headers: &HeaderMap) -> Option<Access> {
        let given = bearer(headers);
        if self.mcp_token_is(given) {
            // the owner's own token: every tool (what an app adds to a dataset still waits for their review)
            return Some(Access {
                who: "MCP token".into(),
                datasets: true,
                actions: true,
                owner: true,
            });
        }
        let (who, scopes) = self.oauth()?.access(given, &crate::oauth::base(headers)?)?;
        Some(Access {
            who,
            datasets: crate::oauth::has_scope(&scopes, crate::oauth::DATASETS_SCOPE),
            actions: crate::oauth::has_scope(&scopes, crate::oauth::ACTIONS_SCOPE),
            owner: false,
        })
    }
}

/// The bearer token a request carries ("" when none).
fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
        .unwrap_or("")
}

/// `host[:port]` without the port; an IPv6 address keeps its brackets.
pub fn host_name(h: &str) -> &str {
    if h.starts_with('[') {
        return h.split_once(']').map_or(h, |(a, _)| &h[..=a.len()]);
    }
    h.rsplit_once(':').map_or(h, |(a, _)| a)
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn refuse(status: StatusCode, message: &str) -> Response {
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        serde_json::json!({"error": message}).to_string(),
    )
        .into_response();
    if status == StatusCode::UNAUTHORIZED {
        r.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer realm=\"Fusion\""),
        );
    }
    r
}

async fn gate(State(gate): State<Arc<Gate>>, mut req: Request, next: Next) -> Response {
    if !gate.host_ok(req.headers()) {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    if req.method() == axum::http::Method::POST
        && is_hook_call(req.uri().path())
        && let Some(h) = hook_handler()
    {
        req.headers_mut().insert(
            "x-fusion-via",
            axum::http::HeaderValue::from_static("tunnel"),
        );
        return h(req).await;
    }
    if is_phone_call(req.uri().path()) {
        let h = read(&PHONE_HANDLER);
        if let Some(h) = h {
            req.headers_mut().insert(
                "x-fusion-via",
                axum::http::HeaderValue::from_static("tunnel"),
            );
            return h(req).await;
        }
    }
    if is_shared(req.uri().path())
        && let Some(h) = read(&SHARED_HANDLER)
    {
        req.headers_mut().insert(
            "x-fusion-via",
            axum::http::HeaderValue::from_static("tunnel"),
        );
        return h(req).await;
    }
    let mcp = !gate.mcp_off.load(std::sync::atomic::Ordering::SeqCst);
    let for_mcp = req.uri().path() == PATH || crate::oauth::is_oauth_path(req.uri().path());
    if for_mcp && !mcp {
        return refuse(StatusCode::NOT_FOUND, "the MCP server is off");
    }
    // the whole app, for whoever signed in (ADR-140)
    if !for_mcp && let Some(app) = gate.app_at(req.headers()) {
        return app.answer(req).await;
    }
    // OAuth's metadata, pages and endpoints (ADR-077) need no token
    if gate.oauth().is_some() && crate::oauth::is_oauth_path(req.uri().path()) {
        return next.run(req).await;
    }
    // nothing but the endpoint is here, with the token or without it
    if req.uri().path() != PATH {
        return not_found().await;
    }
    // (an Access never comes from outside: only the gate puts one in)
    req.extensions_mut().remove::<Access>();
    let Some(access) = gate.access(req.headers()) else {
        let mut r = refuse(
            StatusCode::UNAUTHORIZED,
            "send the MCP token: Authorization: Bearer <token> (Fusion: Settings > MCP and remote access), or connect with OAuth",
        );
        if gate.oauth().is_some()
            && let Some(b) = crate::oauth::base(req.headers())
            && let Ok(v) = header::HeaderValue::from_str(&crate::oauth::challenge(&b))
        {
            r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
        return r;
    };
    req.extensions_mut().insert(access);
    next.run(req).await
}

async fn not_found() -> Response {
    refuse(StatusCode::NOT_FOUND, "not found: the MCP endpoint is /mcp")
}

/// The server's routes: the MCP endpoint behind the gate.
pub fn router(gate: Arc<Gate>, tools: Tools, cancel: &CancellationToken) -> Router {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        // the gate checks the Host: the tunnels' hostnames come and go
        .disable_allowed_hosts()
        .with_cancellation_token(cancel.child_token());
    let service = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    Router::new()
        .route_service(PATH, service)
        .merge(crate::oauth::routes(gate.clone()))
        .fallback(not_found)
        .layer(axum::middleware::from_fn_with_state(gate, self::gate))
}

/// A server listening.
pub struct Running {
    pub port: u16,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Running {
    /// Stop taking requests; the open ones finish (for a few seconds at most).
    pub async fn stop(self) {
        self.cancel.cancel();
        let mut task = self.task;
        if tokio::time::timeout(std::time::Duration::from_secs(5), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }
}

/// Listen on 127.0.0.1:`port` (0: a free port, for tests).
pub async fn start(port: u16, gate: Arc<Gate>, tools: Tools) -> Result<Running, String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("port {port} is taken: choose another port for the MCP server")
            } else {
                format!("can't listen on 127.0.0.1:{port}: {e}")
            }
        })?;
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let cancel = CancellationToken::new();
    let app = router(gate, tools, &cancel);
    let stop = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { stop.cancelled_owned().await })
            .await;
    });
    Ok(Running { port, cancel, task })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn the_gate_takes_this_machine_and_the_tunnels_with_the_token() {
        let g = Gate::default();
        assert!(
            !g.token_ok(&headers(&[("authorization", "Bearer ")])),
            "no token set: nothing passes"
        );
        g.set_token("tok");
        assert!(g.token_ok(&headers(&[("authorization", "Bearer tok")])));
        assert!(!g.token_ok(&headers(&[("authorization", "Bearer to")])));
        assert!(!g.token_ok(&headers(&[("authorization", "Basic tok")])));
        assert!(!g.token_ok(&headers(&[])));
        assert!(g.host_ok(&headers(&[("host", "127.0.0.1:8769")])));
        assert!(g.host_ok(&headers(&[("host", "[::1]:8769")])));
        assert!(g.host_ok(&headers(&[("host", "LOCALHOST")])));
        assert!(!g.host_ok(&headers(&[("host", "evil.example")])));
        assert!(!g.host_ok(&headers(&[])));
        assert_eq!(
            g.access(&headers(&[("authorization", "Bearer tok")])),
            Some(Access {
                who: "MCP token".into(),
                datasets: true,
                actions: true,
                owner: true
            })
        );
        assert_eq!(g.access(&headers(&[("authorization", "Bearer x")])), None);
        g.allow_host("MCP.example.com");
        assert!(g.host_ok(&headers(&[("host", "mcp.example.com")])));
        g.forget_host("mcp.example.com");
        assert!(!g.host_ok(&headers(&[("host", "mcp.example.com")])));
        assert_eq!(host_name("[::1]:80"), "[::1]");
        assert_eq!(host_name("a.b:443"), "a.b");
        assert_eq!(host_name("a.b"), "a.b");
    }
}
