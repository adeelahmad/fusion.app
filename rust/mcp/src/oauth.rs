//! OAuth 2.1 for the MCP server (ADR-077), so that ChatGPT and other remote MCP clients can connect without the
//! MCP token being pasted into them. The server is its own authorization server, inside the binary: no identity
//! provider, no other service. It follows the MCP authorization spec and OpenAI's notes for apps:
//!
//! - protected resource metadata (RFC 9728) at `/.well-known/oauth-protected-resource` (and `/mcp` after it),
//!   named by the 401's `WWW-Authenticate: Bearer resource_metadata="..."`;
//! - authorization server metadata (RFC 8414) at `/.well-known/oauth-authorization-server`, the issuer being the
//!   address the request came to (`https://<tunnel hostname>`, or `http://127.0.0.1:<port>` on this computer);
//! - clients by Client ID Metadata Document (an `https://` client id whose JSON names its redirect URIs, as
//!   ChatGPT's `https://chatgpt.com/oauth/client.json`) or by dynamic registration (RFC 7591, `/oauth/register`);
//!   public clients only (`token_endpoint_auth_method` `none`), so PKCE with S256 is required;
//! - `/oauth/authorize`: a page that says who asks and waits for the owner to press Allow in Fusion (Settings ›
//!   MCP and remote access), or takes the MCP token typed on it; every answer to the client carries `iss`
//!   (RFC 9207);
//! - `/oauth/token`: the code (with its verifier) for an access token (1 hour) and a refresh token (30 days,
//!   replaced at each use; an old one used again ends the connection), both bound to the resource (RFC 8707);
//! - `/oauth/revoke` (RFC 7009).
//!
//! Tokens are random (32 bytes, prefixed `fmcp_at_` and `fmcp_rt_`); only their SHA-256 is kept, in
//! `<home>/mcp-oauth.json` (owner-only), with the clients and the connections the owner can end.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Form;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::server::{Gate, LOCAL_HOSTS, PATH, host_name};
use crate::settings::{random_b64, write_atomic};

/// The scope every connection has: Fusion's tools that only read.
pub const SCOPE: &str = "fusion.read";
/// The scope an app asks for to make datasets (ADR-127): create them, add and change examples (which wait for the
/// owner's review), start, freeze and export versions. The owner sees it when they press Allow.
pub const DATASETS_SCOPE: &str = "fusion.datasets";
/// The scope that lets an app do what the owner can (ADR-223): Fusion's named actions, where what is hard to undo waits
/// for the owner's yes each time. An app may ask for it, and the owner turns it on or off for each app in Settings.
pub const ACTIONS_SCOPE: &str = "fusion.actions";
/// Every scope Fusion gives.
pub const SCOPES: [&str; 3] = [SCOPE, DATASETS_SCOPE, ACTIONS_SCOPE];

/// The scopes asked for, as Fusion keeps them: fusion.read always, then the others that were asked for. Err: a scope
/// Fusion doesn't give (OpenID scopes a client adds by habit are left out).
pub fn scopes_asked(asked: Option<&str>) -> Result<String, String> {
    let asked: Vec<&str> = asked.unwrap_or("").split_whitespace().collect();
    if let Some(x) = asked.iter().find(|x| {
        !SCOPES.contains(x) && !["openid", "profile", "email", "offline_access"].contains(x)
    }) {
        return Err(format!(
            "{x} isn't a scope Fusion gives: {}",
            SCOPES.join(", ")
        ));
    }
    Ok(with_scopes(|s| s == SCOPE || asked.contains(&s)))
}

/// The scopes of [`SCOPES`] that `has` says yes to, in their own order.
fn with_scopes(has: impl Fn(&str) -> bool) -> String {
    let held: Vec<&str> = SCOPES.into_iter().filter(|s| has(s)).collect();
    held.join(" ")
}

/// A scope string holds `scope`.
pub fn has_scope(scopes: &str, scope: &str) -> bool {
    scopes.split(' ').any(|s| s == scope)
}
/// Where the clients and connections are kept, in Fusion's home.
pub const FILE: &str = "mcp-oauth.json";
pub const ACCESS_PREFIX: &str = "fmcp_at_";
pub const REFRESH_PREFIX: &str = "fmcp_rt_";
const CODE_PREFIX: &str = "fmcp_code_";
const ACCESS_SECS: u64 = 3600;
const REFRESH_SECS: u64 = 30 * 24 * 3600;
const CODE_SECS: u64 = 120;
const REQUEST_SECS: u64 = 600;
const MAX_CLIENTS: usize = 100;
const MAX_REQUESTS: usize = 20;
/// MCP tokens typed wrong on the page before it stops taking them for a while.
const MAX_FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(600);
const METADATA_TTL: Duration = Duration::from_secs(3600);

pub const WELL_KNOWN_RESOURCE: &str = "/.well-known/oauth-protected-resource";
pub const WELL_KNOWN_SERVER: &str = "/.well-known/oauth-authorization-server";

/// The paths OAuth answers (the gate lets them through without a token).
pub fn is_oauth_path(path: &str) -> bool {
    path == WELL_KNOWN_RESOURCE
        || path == format!("{WELL_KNOWN_RESOURCE}{PATH}")
        || path == WELL_KNOWN_SERVER
        || path == format!("{WELL_KNOWN_SERVER}{PATH}")
        || path == "/.well-known/openid-configuration"
        || path.starts_with("/oauth/")
}

pub(crate) fn unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// The address a request came to: `https://<name>` through a tunnel, `http://<host:port>` on this computer.
pub fn base(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty() {
        return None;
    }
    let name = host_name(host).to_ascii_lowercase();
    Some(if LOCAL_HOSTS.contains(&name.as_str()) {
        format!("http://{}", host.to_ascii_lowercase())
    } else {
        format!("https://{name}")
    })
}

/// The MCP endpoint's address there: the resource tokens are for.
pub fn resource(base: &str) -> String {
    format!("{base}{PATH}")
}

/// A resource a client names, for this base: the endpoint, or the base itself (trailing slash or not).
fn resource_ok(given: &str, base: &str) -> bool {
    let given = given.trim_end_matches('/');
    given == resource(base) || given == base
}

/// A client, registered (RFC 7591) or known by its metadata document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// registered, metadata
    pub how: String,
    pub created: u64,
}

/// A connection the owner allowed: one client's tokens, kept as their SHA-256.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Grant {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub scope: String,
    pub resource: String,
    pub created: u64,
    pub used: u64,
    pub access: String,
    pub access_expires: u64,
    pub refresh: String,
    pub refresh_expires: u64,
    /// The refresh token before the last one: used again, it ends the connection (it was copied).
    #[serde(default)]
    pub previous: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    version: u32,
    clients: Vec<Client>,
    grants: Vec<Grant>,
}

#[derive(Debug, Clone, PartialEq)]
enum Answer {
    Waiting,
    /// The code is made when the page picks the answer up: it's good for two minutes from then.
    Allowed,
    Denied,
}

/// An authorization request waiting for the owner.
#[derive(Debug, Clone)]
struct Pending {
    id: String,
    client: Client,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    scope: String,
    resource: String,
    issuer: String,
    created: Instant,
    at: u64,
    answer: Answer,
}

struct Code {
    hash: String,
    client_id: String,
    client_name: String,
    redirect_uri: String,
    challenge: String,
    scope: String,
    resource: String,
    expires: u64,
}

/// Fetches a client's metadata document (an https URL); tests give a stand-in.
pub type Fetch = Arc<
    dyn Fn(
            String,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send>>
        + Send
        + Sync,
>;

/// OAuth's state: the clients and connections (saved), the requests and codes (in memory).
pub struct OAuth {
    path: PathBuf,
    saved: Mutex<Saved>,
    pending: Mutex<Vec<Pending>>,
    codes: Mutex<Vec<Code>>,
    documents: Mutex<HashMap<String, (Instant, Client)>>,
    failures: Mutex<Vec<Instant>>,
    fetch: Fetch,
    /// The app's settings page on this computer (the page links to it).
    app: String,
    log: crate::Log,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A redirect URI a client may register: https, http on this computer, or an app's own scheme (`cursor://`).
pub fn redirect_ok(uri: &str) -> bool {
    let Ok(u) = url::Url::parse(uri) else {
        return false;
    };
    if u.fragment().is_some() {
        return false;
    }
    match u.scheme() {
        "https" => u.host_str().is_some(),
        "http" => u
            .host_str()
            .is_some_and(|h| ["127.0.0.1", "localhost", "[::1]", "::1"].contains(&h)),
        "javascript" | "data" | "file" | "blob" | "about" | "vbscript" | "ftp" | "ws" | "wss" => {
            false
        }
        _ => true,
    }
}

/// A registered redirect URI matches exactly; a loopback one may differ in its port (RFC 8252 §7.3).
fn redirect_matches(registered: &str, given: &str) -> bool {
    if registered == given {
        return true;
    }
    let (Ok(a), Ok(b)) = (url::Url::parse(registered), url::Url::parse(given)) else {
        return false;
    };
    a.scheme() == "http"
        && b.scheme() == "http"
        && a.host_str() == b.host_str()
        && a.host_str()
            .is_some_and(|h| ["127.0.0.1", "localhost", "[::1]", "::1"].contains(&h))
        && a.path() == b.path()
        && a.query() == b.query()
}

/// The real fetch: https only, no redirects, 5 s, 64 KiB, and never an address on this computer or its network.
pub fn https_fetch() -> Fetch {
    Arc::new(|url: String| {
        Box::pin(async move {
            let u = url::Url::parse(&url).map_err(|_| "the client id isn't a URL".to_string())?;
            if u.scheme() != "https" {
                return Err("a client id URL must be https".into());
            }
            let host = u.host_str().ok_or("the client id has no host")?.to_string();
            let port = u.port_or_known_default().unwrap_or(443);
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|e| format!("can't find {host}: {e}"))?
                .collect();
            let Some(addr) = addrs.iter().find(|a| public(a.ip())).copied() else {
                return Err(format!("{host} isn't on the internet"));
            };
            if addrs.iter().any(|a| !public(a.ip())) {
                return Err(format!("{host} points at a private address"));
            }
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .resolve(&host, addr)
                .build()
                .map_err(|e| e.to_string())?;
            let mut r = client
                .get(u)
                .header("accept", "application/json")
                .send()
                .await
                .map_err(|e| format!("can't fetch the client's metadata: {e}"))?;
            if !r.status().is_success() {
                return Err(format!("the client's metadata answered {}", r.status()));
            }
            let mut body = Vec::new();
            while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
                body.extend_from_slice(&chunk);
                if body.len() > 64 * 1024 {
                    return Err("the client's metadata is too big".into());
                }
            }
            serde_json::from_slice(&body)
                .map_err(|_| "the client's metadata isn't JSON".to_string())
        })
    })
}

/// An address on the internet (not this computer, its network, or a reserved range).
fn public(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || o[0] >= 224)
        }
        std::net::IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public(std::net::IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// An OAuth error the client gets as JSON (400 unless said).
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error": error, "error_description": description}).to_string(),
    )
        .into_response();
    no_store(&mut r);
    r
}

fn no_store(r: &mut Response) {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
}

fn json_ok(status: StatusCode, v: Value) -> Response {
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        v.to_string(),
    )
        .into_response();
    no_store(&mut r);
    r
}

/// `uri` with these query parameters added.
fn with_query(uri: &str, pairs: &[(&str, &str)]) -> String {
    match url::Url::parse(uri) {
        Ok(mut u) => {
            {
                let mut q = u.query_pairs_mut();
                for (k, v) in pairs {
                    q.append_pair(k, v);
                }
            }
            u.to_string()
        }
        Err(_) => uri.to_string(),
    }
}

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// What the owner sees about a request or a connection.
fn redirect_host(uri: &str) -> String {
    url::Url::parse(uri)
        .ok()
        .map(|u| match u.host_str() {
            Some(h) => h.to_string(),
            None => format!("{}:", u.scheme()),
        })
        .unwrap_or_default()
}

impl OAuth {
    pub fn new(home: PathBuf, app: String, fetch: Fetch, log: crate::Log) -> Arc<OAuth> {
        let path = home.join(FILE);
        let saved = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
            .unwrap_or_default();
        Arc::new(OAuth {
            path,
            saved: Mutex::new(saved),
            pending: Mutex::default(),
            codes: Mutex::default(),
            documents: Mutex::default(),
            failures: Mutex::default(),
            fetch,
            app,
            log,
        })
    }

    fn save(&self, s: &Saved) {
        let mut s = s.clone();
        s.version = 1;
        let text = serde_json::to_string_pretty(&s).unwrap_or_default();
        if let Err(e) = write_atomic(&self.path, &text, true) {
            (self.log)(&format!("MCP: can't save the OAuth connections: {e}"));
        }
    }

    /// The access token is one of a connection's, unexpired, for this resource, with the scope.
    pub fn access_ok(&self, token: &str, base: &str) -> bool {
        self.access(token, base).is_some()
    }

    /// The connection an access token is for (unexpired, for this resource, with fusion.read): its app's name and
    /// its scopes.
    pub fn access(&self, token: &str, base: &str) -> Option<(String, String)> {
        if !token.starts_with(ACCESS_PREFIX) {
            return None;
        }
        let hash = digest(token);
        let now = unix();
        let mut s = lock(&self.saved);
        let g = s.grants.iter_mut().find(|g| same(&g.access, &hash))?;
        let ok =
            g.access_expires > now && g.resource == resource(base) && has_scope(&g.scope, SCOPE);
        if !ok {
            return None;
        }
        g.used = now;
        Some((g.client_name.clone(), g.scope.clone()))
    }

    /// The client by its id: registered, or its metadata document fetched (kept for an hour).
    async fn client(&self, id: &str) -> Result<Client, String> {
        if id.starts_with("https://") {
            if let Some((at, c)) = lock(&self.documents).get(id)
                && at.elapsed() < METADATA_TTL
            {
                return Ok(c.clone());
            }
            let doc = (self.fetch)(id.to_string()).await?;
            if doc["client_id"].as_str() != Some(id) {
                return Err("the client's metadata names another client id".into());
            }
            let redirect_uris: Vec<String> = doc["redirect_uris"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .filter(|u| redirect_ok(u))
                .collect();
            if redirect_uris.is_empty() {
                return Err("the client's metadata has no redirect URI Fusion takes".into());
            }
            let host = redirect_host(id);
            let name = doc["client_name"]
                .as_str()
                .map(|n| n.chars().take(80).collect::<String>())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| host.clone());
            let c = Client {
                id: id.to_string(),
                name,
                redirect_uris,
                how: "metadata".into(),
                created: unix(),
            };
            lock(&self.documents).insert(id.to_string(), (Instant::now(), c.clone()));
            return Ok(c);
        }
        lock(&self.saved)
            .clients
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| "Fusion doesn't know this client: connect it again".to_string())
    }

    /// Dynamic client registration (RFC 7591): public clients, their redirect URIs checked.
    pub fn register(&self, body: &Value) -> Result<Value, (String, String)> {
        let bad = |e: &str, d: &str| (e.to_string(), d.to_string());
        let uris: Vec<String> = body["redirect_uris"]
            .as_array()
            .ok_or_else(|| bad("invalid_redirect_uri", "redirect_uris is required"))?
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("invalid_redirect_uri", "redirect_uris are text"))?;
        if uris.is_empty() || uris.len() > 10 || uris.iter().any(|u| !redirect_ok(u)) {
            return Err(bad(
                "invalid_redirect_uri",
                "each redirect URI must be https, http on this computer, or an app's own scheme",
            ));
        }
        if let Some(types) = body["grant_types"].as_array()
            && types
                .iter()
                .any(|t| !matches!(t.as_str(), Some("authorization_code" | "refresh_token")))
        {
            return Err(bad(
                "invalid_client_metadata",
                "only authorization_code and refresh_token are supported",
            ));
        }
        let name = body["client_name"]
            .as_str()
            .map(|n| n.trim().chars().take(80).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| redirect_host(&uris[0]));
        let id = random_b64(16, base64::engine::general_purpose::URL_SAFE_NO_PAD)
            .map_err(|e| bad("server_error", &e))?;
        let client = Client {
            id: format!("fmcp_client_{id}"),
            name,
            redirect_uris: uris,
            how: "registered".into(),
            created: unix(),
        };
        let mut s = lock(&self.saved);
        // past the limit, the oldest clients with no connection go
        while s.clients.len() >= MAX_CLIENTS {
            let in_use: Vec<String> = s.grants.iter().map(|g| g.client_id.clone()).collect();
            match s.clients.iter().position(|c| !in_use.contains(&c.id)) {
                Some(i) => {
                    s.clients.remove(i);
                }
                None => {
                    return Err(bad(
                        "invalid_client_metadata",
                        "Fusion has too many connected clients: disconnect some in Settings",
                    ));
                }
            }
        }
        s.clients.push(client.clone());
        self.save(&s);
        drop(s);
        (self.log)(&format!("MCP: OAuth client registered: {}", client.name));
        Ok(json!({
            "client_id": client.id,
            "client_id_issued_at": client.created,
            "client_name": client.name,
            "redirect_uris": client.redirect_uris,
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "scope": SCOPES.join(" "),
        }))
    }

    /// The requests waiting for the owner, and the connections, for the settings page.
    pub fn view(&self) -> Value {
        self.sweep();
        let requests: Vec<Value> = lock(&self.pending)
            .iter()
            .filter(|p| p.answer == Answer::Waiting)
            .map(|p| {
                json!({"id": p.id, "client": p.client.name, "client_id": p.client.id,
                       "redirect": redirect_host(&p.redirect_uri), "scope": p.scope,
                       "resource": p.resource, "at": p.at})
            })
            .collect();
        // allowed here, and the page the app opened hasn't gone on yet
        let finishing: Vec<Value> = lock(&self.pending)
            .iter()
            .filter(|p| p.answer == Answer::Allowed)
            .map(|p| json!({"id": p.id, "client": p.client.name, "at": p.at}))
            .collect();
        let s = lock(&self.saved);
        let mut apps: Vec<Value> = Vec::new();
        for g in &s.grants {
            if g.refresh_expires <= unix() {
                continue;
            }
            apps.push(
                json!({"id": g.id, "client": g.client_name, "client_id": g.client_id,
                             "scope": g.scope, "resource": g.resource, "created": g.created,
                             "used": g.used, "expires": g.refresh_expires}),
            );
        }
        json!({"requests": requests, "finishing": finishing, "apps": apps})
    }

    /// The owner's answer to a request (Allow or Deny, in the app).
    pub fn answer(&self, request: &str, allow: bool) -> Result<(), String> {
        self.sweep();
        let mut pending = lock(&self.pending);
        let p = pending
            .iter_mut()
            .find(|p| p.id == request && p.answer == Answer::Waiting)
            .ok_or("this request has ended or was already answered: connect again from the app")?;
        p.answer = if allow {
            Answer::Allowed
        } else {
            Answer::Denied
        };
        (self.log)(&format!(
            "MCP: OAuth: {} was {}",
            p.client.name,
            if allow { "allowed" } else { "denied" }
        ));
        Ok(())
    }

    /// Where an answered request's page goes, given once: the client's redirect URI with a code, or with the
    /// error. None: there's no such request, or it waits for its answer.
    fn pick_up(&self, request: &str) -> Option<Result<String, String>> {
        let p = {
            let mut pending = lock(&self.pending);
            let i = pending
                .iter()
                .position(|p| same(&p.id, request) && p.answer != Answer::Waiting)?;
            pending.remove(i)
        };
        Some(if p.answer == Answer::Allowed {
            self.code_for(&p)
        } else {
            Ok(Self::error_redirect(
                &p,
                "access_denied",
                "The owner denied the request",
            ))
        })
    }

    /// Let a connection do things in Fusion, or only read again (the owner, in Settings): from its next call on.
    pub fn let_act(&self, id: &str, on: bool) -> Result<(), String> {
        let mut s = lock(&self.saved);
        let g = s
            .grants
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or("there's no such connection")?;
        let was = g.scope.clone();
        g.scope = with_scopes(|s| {
            if s == ACTIONS_SCOPE {
                on
            } else {
                has_scope(&was, s)
            }
        });
        let name = g.client_name.clone();
        self.save(&s);
        drop(s);
        (self.log)(&format!(
            "MCP: OAuth: {name} {}",
            if on {
                "may do things in Fusion"
            } else {
                "may no longer do things in Fusion"
            }
        ));
        Ok(())
    }

    /// End a connection (all of one client's tokens).
    pub fn disconnect(&self, id: &str) -> Result<(), String> {
        let mut s = lock(&self.saved);
        let before = s.grants.len();
        let mut names = Vec::new();
        s.grants.retain(|g| {
            let hit = g.id == id || g.client_id == id;
            if hit {
                names.push(g.client_name.clone());
            }
            !hit
        });
        if s.grants.len() == before {
            return Err("there's no such connection".into());
        }
        self.save(&s);
        drop(s);
        (self.log)(&format!("MCP: OAuth: disconnected {}", names.join(", ")));
        Ok(())
    }

    fn sweep(&self) {
        lock(&self.pending).retain(|p| p.created.elapsed() < Duration::from_secs(REQUEST_SECS));
        let now = unix();
        lock(&self.codes).retain(|c| c.expires > now);
        let mut s = lock(&self.saved);
        let before = s.grants.len();
        s.grants.retain(|g| g.refresh_expires > now);
        if s.grants.len() != before {
            self.save(&s);
        }
    }

    fn error_redirect(p: &Pending, error: &str, description: &str) -> String {
        let mut q = vec![("error", error), ("error_description", description)];
        if let Some(st) = &p.state {
            q.push(("state", st));
        }
        q.push(("iss", &p.issuer));
        with_query(&p.redirect_uri, &q)
    }

    fn code_for(&self, p: &Pending) -> Result<String, String> {
        let code = format!(
            "{CODE_PREFIX}{}",
            random_b64(32, base64::engine::general_purpose::URL_SAFE_NO_PAD)?
        );
        lock(&self.codes).push(Code {
            hash: digest(&code),
            client_id: p.client.id.clone(),
            client_name: p.client.name.clone(),
            redirect_uri: p.redirect_uri.clone(),
            challenge: p.challenge.clone(),
            scope: p.scope.clone(),
            resource: p.resource.clone(),
            expires: unix() + CODE_SECS,
        });
        let mut q = vec![("code", code.as_str())];
        if let Some(st) = &p.state {
            q.push(("state", st));
        }
        q.push(("iss", &p.issuer));
        Ok(with_query(&p.redirect_uri, &q))
    }

    fn tokens(&self) -> Result<(String, String), String> {
        let e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        Ok((
            format!("{ACCESS_PREFIX}{}", random_b64(32, e.clone())?),
            format!("{REFRESH_PREFIX}{}", random_b64(32, e)?),
        ))
    }

    fn token_answer(access: &str, refresh: &str, scope: &str) -> Value {
        json!({"access_token": access, "token_type": "Bearer", "expires_in": ACCESS_SECS,
               "refresh_token": refresh, "scope": scope})
    }

    /// The token endpoint's grants.
    pub fn token(
        &self,
        f: &HashMap<String, String>,
        base: &str,
    ) -> Result<Value, (String, String)> {
        let bad = |e: &str, d: &str| (e.to_string(), d.to_string());
        let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
        if let Some(r) = f.get("resource")
            && !resource_ok(r, base)
        {
            return Err(bad("invalid_target", "this server is the resource"));
        }
        let now = unix();
        match get("grant_type") {
            "authorization_code" => {
                let hash = digest(get("code"));
                let code = {
                    let mut codes = lock(&self.codes);
                    let i = codes
                        .iter()
                        .position(|c| same(&c.hash, &hash) && c.expires > now)
                        .ok_or_else(|| bad("invalid_grant", "the code is wrong, used or old"))?;
                    codes.remove(i)
                };
                if code.client_id != get("client_id") {
                    return Err(bad("invalid_grant", "the code is another client's"));
                }
                if code.redirect_uri != get("redirect_uri") {
                    return Err(bad(
                        "invalid_grant",
                        "redirect_uri differs from the request's",
                    ));
                }
                let verifier = get("code_verifier");
                if !(43..=128).contains(&verifier.len()) {
                    return Err(bad("invalid_grant", "code_verifier is required (PKCE)"));
                }
                let check = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(Sha256::digest(verifier.as_bytes()));
                if !same(&check, &code.challenge) {
                    return Err(bad("invalid_grant", "code_verifier doesn't match"));
                }
                if code.resource != resource(base) {
                    return Err(bad("invalid_grant", "the code is for another address"));
                }
                let (access, refresh) = self.tokens().map_err(|e| bad("server_error", &e))?;
                let id = random_b64(12, base64::engine::general_purpose::URL_SAFE_NO_PAD)
                    .map_err(|e| bad("server_error", &e))?;
                let mut s = lock(&self.saved);
                s.grants.push(Grant {
                    id: format!("fmcp_grant_{id}"),
                    client_id: code.client_id.clone(),
                    client_name: code.client_name.clone(),
                    scope: code.scope.clone(),
                    resource: code.resource.clone(),
                    created: now,
                    used: now,
                    access: digest(&access),
                    access_expires: now + ACCESS_SECS,
                    refresh: digest(&refresh),
                    refresh_expires: now + REFRESH_SECS,
                    previous: String::new(),
                });
                self.save(&s);
                drop(s);
                (self.log)(&format!("MCP: OAuth: {} connected", code.client_name));
                Ok(Self::token_answer(&access, &refresh, &code.scope))
            }
            "refresh_token" => {
                let hash = digest(get("refresh_token"));
                let mut s = lock(&self.saved);
                if let Some(i) = s
                    .grants
                    .iter()
                    .position(|g| !g.previous.is_empty() && same(&g.previous, &hash))
                {
                    // an old refresh token again: someone has a copy, so the connection ends
                    let g = s.grants.remove(i);
                    self.save(&s);
                    drop(s);
                    (self.log)(&format!(
                        "MCP: OAuth: {}'s old refresh token was used again; it's disconnected",
                        g.client_name
                    ));
                    return Err(bad("invalid_grant", "the refresh token was used before"));
                }
                let g = s
                    .grants
                    .iter_mut()
                    .find(|g| same(&g.refresh, &hash) && g.refresh_expires > now)
                    .ok_or_else(|| bad("invalid_grant", "the refresh token is wrong or old"))?;
                if g.client_id != get("client_id") {
                    return Err(bad(
                        "invalid_grant",
                        "the refresh token is another client's",
                    ));
                }
                if g.resource != resource(base) {
                    return Err(bad(
                        "invalid_grant",
                        "the refresh token is for another address",
                    ));
                }
                // a refresh can keep or narrow the scopes the owner allowed, never widen them
                if let Some(asked) = f.get("scope")
                    && asked
                        .split(' ')
                        .any(|x| !x.is_empty() && !has_scope(&g.scope, x))
                {
                    return Err(bad(
                        "invalid_scope",
                        "ask only for the scopes the owner allowed: connect again for more",
                    ));
                }
                let (access, refresh) = self.tokens().map_err(|e| bad("server_error", &e))?;
                g.previous = std::mem::replace(&mut g.refresh, digest(&refresh));
                g.access = digest(&access);
                g.access_expires = now + ACCESS_SECS;
                g.refresh_expires = now + REFRESH_SECS;
                g.used = now;
                let scope = g.scope.clone();
                self.save(&s);
                Ok(Self::token_answer(&access, &refresh, &scope))
            }
            "" => Err(bad("invalid_request", "grant_type is required")),
            _ => Err(bad(
                "unsupported_grant_type",
                "authorization_code and refresh_token only",
            )),
        }
    }

    /// Revoke a token (RFC 7009): its connection ends. Unknown tokens are fine.
    pub fn revoke(&self, token: &str) {
        let hash = digest(token);
        let mut s = lock(&self.saved);
        let before = s.grants.len();
        s.grants
            .retain(|g| !(same(&g.access, &hash) || same(&g.refresh, &hash)));
        if s.grants.len() != before {
            self.save(&s);
        }
    }

    fn failed_recently(&self) -> bool {
        let mut f = lock(&self.failures);
        f.retain(|t| t.elapsed() < FAILURE_WINDOW);
        f.len() >= MAX_FAILURES
    }
}

/// The metadata documents.
pub fn resource_metadata(base: &str) -> Value {
    json!({
        "resource": resource(base),
        "authorization_servers": [base],
        "scopes_supported": SCOPES,
        "bearer_methods_supported": ["header"],
        "resource_name": "Fusion",
        "resource_documentation": "https://github.com/adeelahmad/fusion.app/blob/master/docs/user/mcp-oauth.md",
    })
}

pub fn server_metadata(base: &str) -> Value {
    json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "registration_endpoint": format!("{base}/oauth/register"),
        "revocation_endpoint": format!("{base}/oauth/revoke"),
        "scopes_supported": SCOPES,
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    })
}

/// `WWW-Authenticate` on a 401 when OAuth is on.
pub fn challenge(base: &str) -> String {
    format!(
        "Bearer realm=\"Fusion\", resource_metadata=\"{base}{WELL_KNOWN_RESOURCE}{PATH}\", scope=\"{SCOPE}\""
    )
}

type St = State<Arc<Gate>>;

fn oauth_of(gate: &Gate) -> Option<Arc<OAuth>> {
    gate.oauth()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn get_resource(State(gate): St, headers: HeaderMap) -> Response {
    match (oauth_of(&gate), base(&headers)) {
        (Some(_), Some(b)) => json_ok(StatusCode::OK, resource_metadata(&b)),
        _ => not_found(),
    }
}

async fn get_server(State(gate): St, headers: HeaderMap) -> Response {
    match (oauth_of(&gate), base(&headers)) {
        (Some(_), Some(b)) => json_ok(StatusCode::OK, server_metadata(&b)),
        _ => not_found(),
    }
}

async fn preflight() -> Response {
    let mut r = StatusCode::NO_CONTENT.into_response();
    let h = r.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type, authorization, mcp-protocol-version"),
    );
    r
}

async fn post_register(State(gate): St, body: axum::body::Bytes) -> Response {
    let Some(o) = oauth_of(&gate) else {
        return not_found();
    };
    let Ok(v @ Value::Object(_)) = serde_json::from_slice::<Value>(&body) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "expected a JSON object",
        );
    };
    match o.register(&v) {
        Ok(v) => json_ok(StatusCode::CREATED, v),
        Err((e, d)) => oauth_error(StatusCode::BAD_REQUEST, &e, &d),
    }
}

async fn post_token(
    State(gate): St,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let (Some(o), Some(b)) = (oauth_of(&gate), base(&headers)) else {
        return not_found();
    };
    match o.token(&f, &b) {
        Ok(v) => json_ok(StatusCode::OK, v),
        Err((e, d)) => oauth_error(StatusCode::BAD_REQUEST, &e, &d),
    }
}

async fn post_revoke(State(gate): St, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some(o) = oauth_of(&gate) else {
        return not_found();
    };
    if let Some(t) = f.get("token") {
        o.revoke(t);
    }
    json_ok(StatusCode::OK, json!({}))
}

fn page(status: StatusCode, title: &str, body: &str, nonce: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{t}</title>\
<style>body{{font:16px/1.5 system-ui,sans-serif;max-width:34rem;margin:3rem auto;padding:0 1rem;color:#222}}\
h1{{font-size:1.4rem}}.who{{font-weight:600}}.box{{border:1px solid #ddd;border-radius:8px;padding:1rem;margin:1rem 0}}\
input{{font:inherit;padding:.4rem;width:100%;box-sizing:border-box}}button{{font:inherit;padding:.4rem 1rem;margin:.5rem .5rem 0 0}}\
.note{{color:#666;font-size:.9rem}}@media(prefers-color-scheme:dark){{body{{background:#1d1d1d;color:#eee}}.box{{border-color:#444}}}}</style>\
</head><body>{body}</body></html>",
        t = esc(title),
    );
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response();
    let h = r.headers_mut();
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; connect-src 'self'; \
         frame-ancestors 'none'; base-uri 'none'"
    );
    if let Ok(v) = HeaderValue::from_str(&csp) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn error_page(message: &str) -> Response {
    page(
        StatusCode::BAD_REQUEST,
        "Can't connect to Fusion",
        &format!(
            "<h1>Can't connect to Fusion</h1><p>{}</p><p class=\"note\">Go back to the app you came from and \
             connect again.</p>",
            esc(message)
        ),
        "none",
    )
}

fn redirect(to: &str) -> Response {
    match HeaderValue::from_str(to) {
        Ok(v) => {
            let mut r = StatusCode::SEE_OTHER.into_response();
            r.headers_mut().insert(header::LOCATION, v);
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
        Err(_) => error_page("the redirect address can't be used"),
    }
}

async fn get_authorize(
    State(gate): St,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let (Some(o), Some(b)) = (oauth_of(&gate), base(&headers)) else {
        return not_found();
    };
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    // without a known client and one of its redirect URIs, nothing goes back to it
    let client = match o.client(get("client_id")).await {
        Ok(c) => c,
        Err(e) => return error_page(&e),
    };
    let redirect_uri = match q.get("redirect_uri") {
        Some(r) => r.clone(),
        None if client.redirect_uris.len() == 1 => client.redirect_uris[0].clone(),
        None => return error_page("redirect_uri is required"),
    };
    if !client
        .redirect_uris
        .iter()
        .any(|r| redirect_matches(r, &redirect_uri))
    {
        return error_page("the redirect address isn't one this client registered");
    }
    let mut p = Pending {
        id: String::new(),
        client,
        redirect_uri,
        state: q.get("state").cloned(),
        challenge: get("code_challenge").to_string(),
        scope: SCOPE.into(),
        resource: resource(&b),
        issuer: b.clone(),
        created: Instant::now(),
        at: unix(),
        answer: Answer::Waiting,
    };
    let fail = |p: &Pending, e: &str, d: &str| redirect(&OAuth::error_redirect(p, e, d));
    if get("response_type") != "code" {
        return fail(
            &p,
            "unsupported_response_type",
            "response_type must be code",
        );
    }
    if p.challenge.len() < 43 || get("code_challenge_method") != "S256" {
        return fail(&p, "invalid_request", "PKCE with S256 is required");
    }
    if let Some(r) = q.get("resource")
        && !resource_ok(r, &b)
    {
        return fail(&p, "invalid_target", "this server is the resource");
    }
    match scopes_asked(q.get("scope").map(String::as_str)) {
        Ok(scope) => p.scope = scope,
        Err(e) => return fail(&p, "invalid_scope", &e),
    }
    o.sweep();
    // the same request again (the page reloaded, or loaded twice by the browser): not a second one to answer
    let again = lock(&o.pending)
        .iter()
        .find(|q| {
            p.state.is_some()
                && q.state == p.state
                && q.challenge == p.challenge
                && q.client.id == p.client.id
                && q.redirect_uri == p.redirect_uri
                && q.scope == p.scope
                && q.resource == p.resource
        })
        .cloned();
    if let Some(q) = again {
        return match o.pick_up(&q.id) {
            Some(Ok(to)) => redirect(&to),
            Some(Err(e)) => error_page(&e),
            None => authorize_page(&o, &q, ""),
        };
    }
    let Ok(id) = random_b64(32, base64::engine::general_purpose::URL_SAFE_NO_PAD) else {
        return error_page("no random bytes");
    };
    p.id = id;
    {
        let mut pending = lock(&o.pending);
        while pending.len() >= MAX_REQUESTS {
            pending.remove(0);
        }
        pending.push(p.clone());
    }
    (o.log)(&format!(
        "MCP: OAuth: {} asks to connect; allow it in Settings > MCP and remote access",
        p.client.name
    ));
    authorize_page(&o, &p, "")
}

/// The page a request waits on. Its script is only a convenience, and Continue does the same without it: a proxy in
/// front may stop scripts. Cloudflare's Rocket Loader did (it rewrites them to run from a file of its own, which the
/// page's security policy refuses): `data-cfasync="false"` keeps it off this one.
fn authorize_page(o: &OAuth, p: &Pending, problem: &str) -> Response {
    let nonce = random_b64(16, base64::engine::general_purpose::STANDARD_NO_PAD)
        .unwrap_or_else(|_| "n".into())
        .replace(['+', '/'], "");
    let id = esc(&p.id);
    let problem = if problem.is_empty() {
        String::new()
    } else {
        format!("<p role=\"alert\"><strong>{}</strong></p>", esc(problem))
    };
    let body = format!(
        "<h1>Connect <span class=\"who\">{name}</span> to Fusion?</h1>\
<p><span class=\"who\">{name}</span> (it returns to <code>{host}</code>) asks to use Fusion's tools, which \
read: search and read your recordings, files and people.</p>{datasets}{acts}{problem}\
<div class=\"box\"><p><strong>Allow it in Fusion:</strong> on your computer, open \
<a href=\"{app}\" target=\"_blank\" rel=\"noopener\">Fusion › Settings › MCP and remote access</a> and press \
<em>Allow</em>. This page goes on by itself. If it doesn't, press Continue.</p>\
<p class=\"note\" id=\"wait\" role=\"status\">Waiting for your answer…</p>\
<form method=\"post\" action=\"/oauth/authorize\"><input type=\"hidden\" name=\"request\" value=\"{id}\">\
<button type=\"submit\" name=\"action\" value=\"continue\">Continue</button></form></div>\
<form method=\"post\" action=\"/oauth/authorize\" class=\"box\"><input type=\"hidden\" name=\"request\" \
value=\"{id}\"><label for=\"token\">Or paste your MCP token (Settings › MCP and remote access):</label>\
<input id=\"token\" name=\"token\" type=\"password\" autocomplete=\"off\" autofocus>\
<button type=\"submit\" name=\"action\" value=\"allow\">Allow</button>\
<button type=\"submit\" name=\"action\" value=\"deny\">Deny</button></form>\
<script data-cfasync=\"false\" nonce=\"{nonce}\">(function(){{var id={idj};function poll(){{fetch('/oauth/authorize/wait?request='+\
encodeURIComponent(id),{{cache:'no-store'}}).then(function(r){{return r.json()}}).then(function(v){{\
if(v.redirect){{location.replace(v.redirect);return}}if(v.state==='ended'){{document.getElementById('wait')\
.textContent='This request has ended. Go back to the app you came from and connect again.';return}}\
setTimeout(poll,2000)}}).catch(function(){{setTimeout(poll,4000)}})}}setTimeout(poll,1500)}})();</script>",
        name = esc(&p.client.name),
        host = esc(&redirect_host(&p.redirect_uri)),
        datasets = if has_scope(&p.scope, DATASETS_SCOPE) {
            "<p>It also asks to <strong>make datasets</strong>: create them, add and change examples, and start, \
freeze and export versions. Every example it adds or changes waits for your review on the Datasets page.</p>"
        } else {
            ""
        },
        acts = if has_scope(&p.scope, ACTIONS_SCOPE) {
            "<p>It also asks to <strong>do things in Fusion for you</strong>, such as adding a to-do, sorting email or \
filing a document, and to look things up on every page. Deleting, sharing, reaching files on your computer and \
spending money wait for your yes each time.</p>"
        } else {
            ""
        },
        app = esc(&o.app),
        idj = serde_json::to_string(&p.id).unwrap_or_default(),
    );
    page(StatusCode::OK, "Connect to Fusion", &body, &nonce)
}

async fn get_wait(State(gate): St, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(o) = oauth_of(&gate) else {
        return not_found();
    };
    o.sweep();
    let id = q.get("request").map(String::as_str).unwrap_or("");
    if let Some(to) = o.pick_up(id) {
        return match to {
            Ok(to) => json_ok(StatusCode::OK, json!({"state": "done", "redirect": to})),
            Err(e) => oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", &e),
        };
    }
    let waiting = lock(&o.pending).iter().any(|p| same(&p.id, id));
    json_ok(
        StatusCode::OK,
        json!({"state": if waiting { "waiting" } else { "ended" }}),
    )
}

async fn post_authorize(State(gate): St, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some(o) = oauth_of(&gate) else {
        return not_found();
    };
    o.sweep();
    let id = f.get("request").map(String::as_str).unwrap_or("");
    let action = f.get("action").map(String::as_str).unwrap_or("");
    // answered in the app already: go on with that answer (but Deny here still denies)
    if action == "deny"
        && let Some(p) = lock(&o.pending).iter_mut().find(|p| same(&p.id, id))
    {
        p.answer = Answer::Denied;
        (o.log)(&format!("MCP: OAuth: {} was denied", p.client.name));
    }
    if let Some(to) = o.pick_up(id) {
        return match to {
            Ok(to) => redirect(&to),
            Err(e) => error_page(&e),
        };
    }
    let Some(p) = lock(&o.pending).iter().find(|p| same(&p.id, id)).cloned() else {
        return error_page(
            "this request has ended or was answered: connect again from the app you came from",
        );
    };
    let done = |to: String| {
        lock(&o.pending).retain(|q| q.id != p.id);
        redirect(&to)
    };
    let token = f.get("token").map(|t| t.trim()).unwrap_or("");
    if action == "continue" || token.is_empty() {
        return authorize_page(
            &o,
            &p,
            "Fusion is still waiting for your answer: press Allow in Fusion's settings, or paste your MCP token.",
        );
    }
    if o.failed_recently() {
        return authorize_page(
            &o,
            &p,
            "Too many wrong tokens: allow it in Fusion instead, or try again in ten minutes.",
        );
    }
    if !gate.mcp_token_is(token) {
        lock(&o.failures).push(Instant::now());
        return authorize_page(&o, &p, "That isn't your MCP token.");
    }
    (o.log)(&format!(
        "MCP: OAuth: {} was allowed (MCP token)",
        p.client.name
    ));
    match o.code_for(&p) {
        Ok(to) => done(to),
        Err(e) => error_page(&e),
    }
}

/// OAuth's routes (each answers 404 while OAuth is off).
pub fn routes(gate: Arc<Gate>) -> Router {
    let both = |p: &str| [p.to_string(), format!("{p}{PATH}")];
    let mut r = Router::new();
    for p in both(WELL_KNOWN_RESOURCE) {
        r = r.route(&p, get(get_resource).options(preflight));
    }
    for p in both(WELL_KNOWN_SERVER) {
        r = r.route(&p, get(get_server).options(preflight));
    }
    r.route(
        "/.well-known/openid-configuration",
        get(get_server).options(preflight),
    )
    .route("/oauth/register", post(post_register).options(preflight))
    .route("/oauth/token", post(post_token).options(preflight))
    .route("/oauth/revoke", post(post_revoke).options(preflight))
    .route("/oauth/authorize", get(get_authorize).post(post_authorize))
    .route("/oauth/authorize/wait", get(get_wait))
    .with_state(gate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_and_bases() {
        assert!(redirect_ok(
            "https://chatgpt.com/connector_platform_oauth_redirect"
        ));
        assert!(redirect_ok("http://127.0.0.1:33418/callback"));
        assert!(redirect_ok("cursor://anysphere.cursor-mcp/oauth/callback"));
        assert!(!redirect_ok("http://evil.example/cb"));
        assert!(!redirect_ok("javascript:alert(1)"));
        assert!(!redirect_ok("https://a.example/cb#x"));
        assert!(redirect_matches(
            "http://127.0.0.1:1/callback",
            "http://127.0.0.1:5555/callback"
        ));
        assert!(!redirect_matches(
            "https://a.example/cb",
            "https://a.example/cb2"
        ));
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "MCP.Example.com".parse().unwrap());
        assert_eq!(base(&h).unwrap(), "https://mcp.example.com");
        h.insert(header::HOST, "127.0.0.1:8769".parse().unwrap());
        assert_eq!(base(&h).unwrap(), "http://127.0.0.1:8769");
        assert!(resource_ok(
            "http://127.0.0.1:8769/mcp",
            "http://127.0.0.1:8769"
        ));
        assert!(resource_ok(
            "http://127.0.0.1:8769/",
            "http://127.0.0.1:8769"
        ));
        assert!(!resource_ok(
            "https://other.example/mcp",
            "http://127.0.0.1:8769"
        ));
    }

    #[test]
    fn private_addresses_are_not_fetched() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["104.18.32.47", "2606:4700::6810:202f"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }
}
