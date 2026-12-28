//! The whole app through the tunnel, behind a sign-in (ADR-140). Off until the owner turns it on, and it can't be
//! turned on until there's a way to sign in. Two ways, either or both:
//!
//! - **An account the owner has already** (OAuth): Google or any OpenID Connect provider (`openidconnect`: discovery,
//!   PKCE, state, nonce, the ID token checked against the provider's keys), or GitHub (`oauth2`, then the account's
//!   verified e-mail addresses). The owner lists who may come in. It needs the owner's own hostname: a provider only
//!   returns to an address it was told, and a quick tunnel's changes each time.
//! - **A username and a password**, kept as Argon2id. It works on any tunnel.
//!
//! Either ends in a session: a random token in a `__Host-` cookie, its SHA-256 in `<home>/remote-app-sessions.json`,
//! ended after 30 days, 7 days unused, a sign-out, or any change to who may sign in. The app's own token
//! (`web.token`) never goes out: [`SignIn::answer`] hands a signed-in request to the app, which adds it here.
//!
//! Everything but the sign-in page needs the session, the web app's own files included. What the tunnel's other
//! callers use (`/mcp`, `/oauth/…`, webhooks, paired phones) is answered before this, with their own checks. The
//! sign-in itself can only be changed from this computer.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreProviderMetadata, CoreUserInfoClaims,
};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce,
    OAuth2TokenResponse as _, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    TokenResponse as _,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::oauth::{digest, esc, same, unix};
use crate::server::{HookHandler, host_name};
use crate::settings::{SecretStore, random_b64, write_atomic};

/// The settings, in Fusion's home.
pub const FILE: &str = "remote-app.json";
/// Who's signed in, in Fusion's home.
pub const SESSIONS_FILE: &str = "remote-app-sessions.json";
/// The secrets' names in secrets.yml: the password's Argon2id hash, and the provider's client secret.
pub const PASSWORD_HASH: &str = "remote_app_password_hash";
pub const CLIENT_SECRET: &str = "remote_app_client_secret";
/// The sign-in page. Under it: `/password`, `/start`, `/callback` (the address given to the provider), `/out`.
pub const PATH: &str = "/signin";
/// The session's cookie, and the one that ties a trip to the provider to the browser that started it.
const COOKIE: &str = "__Host-fusion_session";
const TRIP_COOKIE: &str = "__Host-fusion_signin";
const LONGEST: u64 = 30 * 24 * 3600;
const UNUSED: u64 = 7 * 24 * 3600;
const TRIP: Duration = Duration::from_secs(600);
const MAX_TRIPS: usize = 500;
const MAX_SESSIONS: usize = 50;
/// Passwords tried: by one address, and by everyone, in ten minutes.
const TRIES: usize = 10;
const TRIES_ALL: usize = 100;
const TRIES_IN: Duration = Duration::from_secs(600);
pub const SHORTEST_PASSWORD: usize = 12;
const METADATA_FOR: Duration = Duration::from_secs(600);

const GOOGLE: &str = "https://accounts.google.com";
const GITHUB: &str = "https://github.com";
const GITHUB_API: &str = "https://api.github.com";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Google,
    Github,
    /// Any other OpenID Connect provider, by its issuer's address.
    Oidc,
}

impl Provider {
    fn id(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Github => "github",
            Provider::Oidc => "oidc",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct PasswordSettings {
    pub enabled: bool,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct AccountSettings {
    pub enabled: bool,
    pub provider: Provider,
    /// The provider's address (`oidc` only).
    pub issuer: String,
    pub client_id: String,
    /// Who may come in: e-mail addresses the provider has verified, or an account's id as the refusal page shows it
    /// (`google:…`, `github:…`, `oidc:…`).
    pub allowed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct AppSettings {
    /// The app is reachable through the tunnel (when there's a way to sign in, and not otherwise).
    pub enabled: bool,
    pub password: PasswordSettings,
    pub account: AccountSettings,
}

/// An issuer's address: https, or this computer's own (a provider under test).
fn issuer_ok(issuer: &str) -> bool {
    url::Url::parse(issuer).is_ok_and(|u| {
        u.query().is_none()
            && u.fragment().is_none()
            && u.username().is_empty()
            && u.password().is_none()
            && (u.scheme() == "https"
                || (u.scheme() == "http"
                    && matches!(u.host_str(), Some("127.0.0.1" | "localhost"))))
    })
}

impl AppSettings {
    /// The settings made tidy, or what's wrong with them.
    pub fn checked(mut self) -> Result<AppSettings, String> {
        self.password.username = self.password.username.trim().to_string();
        if self.password.username.chars().count() > 100 {
            return Err("the username: 100 characters at most".into());
        }
        let a = &mut self.account;
        a.issuer = a.issuer.trim().to_string();
        a.client_id = a.client_id.trim().to_string();
        if !a.issuer.is_empty() && !issuer_ok(&a.issuer) {
            return Err(
                "the provider's address: its issuer, like https://accounts.example.com".into(),
            );
        }
        let mut allowed: Vec<String> = Vec::new();
        for one in &a.allowed {
            let one = one.trim();
            if one.is_empty() {
                continue;
            }
            let id = ["google:", "github:", "oidc:"]
                .iter()
                .any(|p| one.strip_prefix(p).is_some_and(|r| !r.is_empty()));
            let email = one.split_once('@').is_some_and(|(name, at)| {
                !name.is_empty() && !name.contains('*') && at.contains('.')
            });
            if one.contains(char::is_whitespace) || !(id || email) {
                return Err(format!(
                    "{one} isn't an e-mail address, or an account id as the sign-in page shows it"
                ));
            }
            // (an id is the provider's, kept as written)
            let one = if id {
                one.to_string()
            } else {
                one.to_lowercase()
            };
            if !allowed.contains(&one) {
                allowed.push(one);
            }
        }
        a.allowed = allowed;
        Ok(self)
    }
}

/// What a sign-in is checked against: the settings and their secrets.
#[derive(Clone, Default)]
struct Now {
    settings: AppSettings,
    password_hash: String,
    client_secret: String,
}

impl Now {
    fn password_ready(&self) -> bool {
        let p = &self.settings.password;
        p.enabled && !p.username.is_empty() && !self.password_hash.is_empty()
    }

    fn account_ready(&self) -> bool {
        let a = &self.settings.account;
        a.enabled
            && !a.client_id.is_empty()
            && !self.client_secret.is_empty()
            && !a.allowed.is_empty()
            && (a.provider != Provider::Oidc || !a.issuer.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    id: String,
    /// The token's SHA-256.
    token: String,
    who: String,
    /// password, google, github, oidc
    how: String,
    created: u64,
    used: u64,
    from: String,
    browser: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedSessions {
    version: u32,
    sessions: Vec<Session>,
}

/// A trip to the provider under way.
struct Trip {
    state: String,
    /// The SHA-256 of the cookie of the browser that started it.
    browser: String,
    verifier: PkceCodeVerifier,
    nonce: Nonce,
    metadata: Option<CoreProviderMetadata>,
    host: String,
    next: String,
    at: Instant,
}

/// Whom the provider says it is.
#[derive(Debug, Default, PartialEq)]
struct Person {
    /// `google:…`, `github:…`, `oidc:…`
    id: String,
    /// Verified by the provider.
    emails: Vec<String>,
}

/// The sign-in and the door behind it.
pub struct SignIn {
    home: PathBuf,
    secrets: Arc<dyn SecretStore>,
    log: crate::Log,
    now: RwLock<Now>,
    problem: Mutex<String>,
    sessions: Mutex<Vec<Session>>,
    trips: Mutex<Vec<Trip>>,
    tries: Mutex<Vec<(Instant, String)>>,
    /// One password worked out at a time: each takes 19 MiB and some of the processor.
    hashing: tokio::sync::Semaphore,
    metadata: Mutex<Option<(Instant, String, CoreProviderMetadata)>>,
    http: reqwest::Client,
    /// github.com and its API (stand-ins, for tests).
    github: (String, String),
    app: RwLock<Option<HookHandler>>,
    /// Told when sessions end, so the event streams they had open end too.
    ended: tokio::sync::watch::Sender<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn random() -> Result<String, String> {
    random_b64(32, base64::engine::general_purpose::URL_SAFE_NO_PAD)
}

/// A name a provider can't be told beforehand: a quick tunnel's.
fn changes(host: &str) -> bool {
    host.ends_with(".trycloudflare.com")
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// Whose tries are counted together: an IPv4 address, or an IPv6 network (one home or server has a whole /64).
/// Cloudflare sets the header itself, over anything the visitor sent.
fn from(headers: &HeaderMap) -> String {
    match text(headers, "cf-connecting-ip").parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(ip)) => {
            let s = ip.segments();
            format!("{:x}:{:x}:{:x}:{:x}::", s[0], s[1], s[2], s[3])
        }
        Ok(ip) => ip.to_string(),
        Err(_) => "unknown".into(),
    }
}

/// Where to go after signing in: a page of this app, never another site's.
fn next_of(asked: Option<&str>) -> String {
    asked
        .filter(|n| {
            n.starts_with('/')
                && !n.starts_with("//")
                && !n.contains('\\')
                && !n.chars().any(char::is_control)
                && !n.starts_with(PATH)
        })
        .unwrap_or("/")
        .to_string()
}

/// The browser, in a few words.
fn browser(headers: &HeaderMap) -> String {
    let ua = text(headers, "user-agent");
    let has = |w: &str| ua.contains(w);
    let what = if has("Edg/") {
        "Edge"
    } else if has("Firefox/") || has("FxiOS/") {
        "Firefox"
    } else if has("Chrome/") || has("CriOS/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else {
        "A browser"
    };
    let on = if has("iPhone") {
        " on iPhone"
    } else if has("iPad") {
        " on iPad"
    } else if has("Android") {
        " on Android"
    } else if has("Mac OS X") {
        " on Mac"
    } else if has("Windows") {
        " on Windows"
    } else if has("Linux") {
        " on Linux"
    } else {
        ""
    };
    format!("{what}{on}")
}

fn set_cookie(r: &mut Response, name: &str, value: &str, seconds: u64) {
    // Lax: the browser comes back from the provider with it; a change needs X-Fusion besides
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite=Lax"
    )) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
}

fn go(to: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(to) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        json!({"error": message}).to_string(),
    )
        .into_response()
}

fn encoded(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// Nothing that comes through the tunnel may be kept by Cloudflare: its cache would give a picture or a document,
/// by its address alone, to someone who isn't signed in. The browser may keep what it did before.
fn closed_to_others(r: &mut Response) {
    let h = r.headers_mut();
    let kept = h
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("no-cache")
        .to_string();
    let mut parts: Vec<&str> = kept
        .split(',')
        .map(str::trim)
        .filter(|p| {
            !p.is_empty() && *p != "public" && *p != "private" && !p.starts_with("s-maxage")
        })
        .collect();
    parts.insert(0, "private");
    if let Ok(v) = HeaderValue::from_str(&parts.join(", ")) {
        h.insert(header::CACHE_CONTROL, v);
    }
    for (name, value) in [
        ("cdn-cache-control", "no-store"),
        ("cloudflare-cdn-cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("x-frame-options", "SAMEORIGIN"),
        ("strict-transport-security", "max-age=31536000"),
        ("x-robots-tag", "noindex, nofollow"),
    ] {
        h.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
}

/// A request to the app that only this computer may make: who may sign in, and what the tunnel exposes.
fn only_here(method: &Method, path: &str) -> bool {
    let changes = *method != Method::GET && *method != Method::HEAD;
    (changes && (path.starts_with("/api/remote-app") || path.starts_with("/api/mcp")))
        || path == "/api/mcp/token"
}

impl SignIn {
    pub fn new(
        home: PathBuf,
        secrets: Arc<dyn SecretStore>,
        log: crate::Log,
        github: Option<(String, String)>,
    ) -> Result<Arc<SignIn>, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .user_agent("Fusion")
            .build()
            .map_err(|e| e.to_string())?;
        let sessions = std::fs::read_to_string(home.join(SESSIONS_FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<SavedSessions>(&t).ok())
            .unwrap_or_default()
            .sessions;
        let me = SignIn {
            home,
            secrets,
            log,
            now: RwLock::default(),
            problem: Mutex::default(),
            sessions: Mutex::new(sessions),
            trips: Mutex::default(),
            tries: Mutex::default(),
            hashing: tokio::sync::Semaphore::new(1),
            metadata: Mutex::default(),
            http,
            github: github.unwrap_or_else(|| (GITHUB.into(), GITHUB_API.into())),
            app: RwLock::default(),
            ended: tokio::sync::watch::Sender::new(()),
        };
        me.load();
        Ok(Arc::new(me))
    }

    /// The settings and secrets as saved. What can't be read leaves the app closed, and says so.
    fn load(&self) {
        let read = || -> Result<Now, String> {
            let path = self.home.join(FILE);
            let settings = match std::fs::read_to_string(&path) {
                Ok(t) => serde_json::from_str::<AppSettings>(&t)
                    .map_err(|e| format!("{} isn't valid: {e}", path.display()))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => AppSettings::default(),
                Err(e) => return Err(format!("can't read {}: {e}", path.display())),
            };
            Ok(Now {
                settings,
                password_hash: self.secrets.get(PASSWORD_HASH)?,
                client_secret: self.secrets.get(CLIENT_SECRET)?,
            })
        };
        let (now, problem) = match read() {
            Ok(n) => (n, String::new()),
            Err(e) => (Now::default(), e),
        };
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = now;
        *lock(&self.problem) = problem;
    }

    fn now(&self) -> Now {
        self.now.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The app itself: what a signed-in request is handed to.
    pub fn set_app(&self, app: HookHandler) {
        *self.app.write().unwrap_or_else(|e| e.into_inner()) = Some(app);
    }

    /// The owner opened the app to the tunnel, and there's a way to sign in.
    pub fn on(&self) -> bool {
        let n = self.now();
        n.settings.enabled && (n.password_ready() || n.account_ready())
    }

    /// The app answers at this tunnel's name: there's a way to sign in that works there.
    pub fn open_at(&self, host: &str) -> bool {
        let n = self.now();
        n.settings.enabled && (n.password_ready() || (n.account_ready() && !changes(host)))
    }

    /// What the settings page shows. Secrets only as whether they're set.
    pub fn view(&self) -> Value {
        let n = self.now();
        let at = unix();
        let sessions: Vec<Value> = lock(&self.sessions)
            .iter()
            .filter(|s| alive(s, at))
            .map(|s| {
                json!({"id": s.id, "who": s.who, "how": s.how, "created": s.created, "used": s.used,
                       "from": s.from, "browser": s.browser})
            })
            .collect();
        json!({
            "settings": n.settings,
            "password_set": !n.password_hash.is_empty(),
            "client_secret_set": !n.client_secret.is_empty(),
            "password_ready": n.password_ready(),
            "account_ready": n.account_ready(),
            "shortest_password": SHORTEST_PASSWORD,
            "callback": format!("{PATH}/callback"),
            "problem": lock(&self.problem).clone(),
            "sessions": sessions,
        })
    }

    /// Save `{"settings", "password"?, "client_secret"?}` (a secret only when it's sent; "" removes it). A change to
    /// who may sign in signs everyone out. Turned on with no way to sign in: refused, and nothing is saved.
    pub async fn put(&self, body: &Value) -> Result<(), String> {
        let settings: AppSettings = serde_json::from_value(body["settings"].clone())
            .map_err(|e| format!("the settings aren't right: {e}"))?;
        let settings = settings.checked()?;
        let before = self.now();
        let mut new = Now {
            settings,
            ..before.clone()
        };
        if let Some(s) = given(body, "client_secret")? {
            new.client_secret = s.trim().to_string();
        }
        if let Some(p) = given(body, "password")? {
            new.password_hash = if p.is_empty() {
                String::new()
            } else {
                if p.chars().count() < SHORTEST_PASSWORD || p.len() > 1024 {
                    return Err(format!(
                        "the password: at least {SHORTEST_PASSWORD} characters"
                    ));
                }
                let p = p.to_string();
                tokio::task::spawn_blocking(move || {
                    Argon2::default()
                        .hash_password(p.as_bytes())
                        .map(|h| h.to_string())
                        .map_err(|e| format!("the password can't be kept: {e}"))
                })
                .await
                .map_err(|e| e.to_string())??
            };
        }
        if new.settings.enabled && !new.password_ready() && !new.account_ready() {
            return Err("Fusion can't be opened without a sign-in. Set a username and password, or fill in Google, \
                        GitHub or another provider and who may come in."
                .into());
        }
        self.secrets.set(&[
            (PASSWORD_HASH, new.password_hash.as_str()),
            (CLIENT_SECRET, new.client_secret.as_str()),
        ])?;
        let kept = serde_json::to_string_pretty(&new.settings).map_err(|e| e.to_string())?;
        write_atomic(&self.home.join(FILE), &kept, true)?;
        let same_people = before.settings == new.settings
            && before.password_hash == new.password_hash
            && before.client_secret == new.client_secret;
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = new;
        lock(&self.problem).clear();
        if !same_people {
            lock(&self.trips).clear();
            *lock(&self.metadata) = None;
            self.sign_out(None)?;
        }
        Ok(())
    }

    /// End one session, or every one.
    pub fn sign_out(&self, id: Option<&str>) -> Result<(), String> {
        let mut s = lock(&self.sessions);
        s.retain(|s| id.is_some_and(|id| s.id != id));
        let saved = self.save(&s);
        drop(s);
        self.ended.send_replace(());
        saved
    }

    fn save(&self, sessions: &[Session]) -> Result<(), String> {
        let t = serde_json::to_string_pretty(&SavedSessions {
            version: 1,
            sessions: sessions.to_vec(),
        })
        .map_err(|e| e.to_string())?;
        write_atomic(&self.home.join(SESSIONS_FILE), &t, true)
    }

    /// The session a request carries, noted as used (on disk at most every five minutes).
    fn session(&self, headers: &HeaderMap) -> Option<String> {
        let d = digest(&cookie(headers, COOKIE)?);
        let at = unix();
        let mut all = lock(&self.sessions);
        let s = all.iter_mut().find(|s| same(&s.token, &d))?;
        if !alive(s, at) {
            return None;
        }
        let id = s.id.clone();
        if at.saturating_sub(s.used) >= 300 {
            s.used = at;
            // (a full disk doesn't sign anyone out)
            let _ = self.save(&all);
        }
        Some(id)
    }

    fn signed_in(&self, headers: &HeaderMap, who: &str, how: &str, next: &str) -> Response {
        let made = || -> Result<String, String> {
            let token = random()?;
            let at = unix();
            let session = Session {
                id: random_b64(9, base64::engine::general_purpose::URL_SAFE_NO_PAD)?,
                token: digest(&token),
                who: who.to_string(),
                how: how.to_string(),
                created: at,
                used: at,
                from: from(headers),
                browser: browser(headers),
            };
            let mut all = lock(&self.sessions);
            all.retain(|s| alive(s, at));
            while all.len() >= MAX_SESSIONS {
                all.remove(0);
            }
            all.push(session);
            self.save(&all)?;
            Ok(token)
        };
        match made() {
            Ok(token) => {
                (self.log)(&format!(
                    "Remote access: {who} signed in from {} ({})",
                    from(headers),
                    browser(headers)
                ));
                let mut r = go(next);
                set_cookie(&mut r, COOKIE, &token, LONGEST);
                set_cookie(&mut r, TRIP_COOKIE, "", 0);
                r
            }
            Err(e) => {
                (self.log)(&format!("Remote access: a sign-in couldn't be kept: {e}"));
                message(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Fusion couldn't keep the sign-in",
                    "Check that the computer Fusion runs on has free disk space, then try again.",
                )
            }
        }
    }

    /// A request that came through the tunnel for the app.
    pub async fn answer(self: &Arc<Self>, req: Request) -> Response {
        let mut r = self.route(req).await;
        closed_to_others(&mut r);
        r
    }

    async fn route(self: &Arc<Self>, req: Request) -> Response {
        let (method, path) = (req.method().clone(), req.uri().path().to_string());
        let reads = method == Method::GET || method == Method::HEAD;
        let host = host_name(text(req.headers(), "host")).to_ascii_lowercase();
        // a password must never cross the internet in the clear, and Cloudflare may answer http too
        if text(req.headers(), "x-forwarded-proto").eq_ignore_ascii_case("http") {
            if !reads {
                return refuse(StatusCode::FORBIDDEN, "use https");
            }
            let at = req.uri().path_and_query().map_or("/", |p| p.as_str());
            return go(&format!("https://{host}{at}"));
        }
        let query: HashMap<String, String> =
            form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        match (method.as_str(), path.strip_prefix(PATH)) {
            ("GET" | "HEAD", Some("")) => {
                let next = next_of(query.get("next").map(String::as_str));
                if self.session(req.headers()).is_some() {
                    return go(&next);
                }
                return self.page(&host, &next, "");
            }
            ("POST", Some("/password")) => return self.password(req, &host).await,
            ("GET", Some("/start")) => {
                let next = next_of(query.get("next").map(String::as_str));
                return self.start(&host, &next).await;
            }
            ("GET", Some("/callback")) => return self.back(req.headers(), &host, &query).await,
            (_, Some(rest)) if rest.is_empty() || rest.starts_with('/') => {
                return refuse(StatusCode::NOT_FOUND, "not found");
            }
            _ => {}
        }
        let mut ended = self.ended.subscribe();
        let Some(session) = self.session(req.headers()) else {
            let page = reads
                && !path.starts_with("/api/")
                && text(req.headers(), "accept").contains("text/html");
            if page {
                let at = req.uri().path_and_query().map_or("/", |p| p.as_str());
                return go(&format!("{PATH}?{}", encoded(&[("next", at)])));
            }
            let mut r = refuse(StatusCode::UNAUTHORIZED, "you're signed out: sign in again");
            *r.body_mut() = Body::from(
                json!({"error": "you're signed out: sign in again", "signin": PATH}).to_string(),
            );
            return r;
        };
        if path == "/api/logout" && method == Method::POST {
            if text(req.headers(), "x-fusion") != "1" {
                return refuse(StatusCode::FORBIDDEN, "missing X-Fusion header");
            }
            let _ = self.sign_out(Some(&session));
            let mut r = refuse(StatusCode::OK, "");
            *r.body_mut() = Body::from(r#"{"ok": true}"#);
            set_cookie(&mut r, COOKIE, "", 0);
            return r;
        }
        // (the app's own token isn't a way in from outside)
        if path == "/api/login" {
            return refuse(StatusCode::NOT_FOUND, "not found");
        }
        if only_here(&method, &path) {
            return refuse(
                StatusCode::FORBIDDEN,
                "Remote access can only be changed on the computer Fusion runs on.",
            );
        }
        let Some(app) = self.app.read().unwrap_or_else(|e| e.into_inner()).clone() else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "Fusion is starting");
        };
        let who = lock(&self.sessions)
            .iter()
            .find(|s| s.id == session)
            .map(|s| s.who.clone())
            .unwrap_or_default();
        let mut r = app(inward(req, &host, &who)).await;
        let h = r.headers_mut();
        h.remove(header::SET_COOKIE);
        h.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
        if text(h, "content-type").starts_with("text/event-stream") {
            // it would stay open past a sign-out
            let me = self.clone();
            let out = async move {
                while ended.changed().await.is_ok() {
                    if !lock(&me.sessions).iter().any(|s| s.id == session) {
                        return;
                    }
                }
            };
            let (parts, body) = r.into_parts();
            r = Response::from_parts(
                parts,
                Body::from_stream(body.into_data_stream().take_until(Box::pin(out))),
            );
        }
        r
    }

    /// The sign-in page, with the ways in that work at this name.
    fn page(&self, host: &str, next: &str, wrong: &str) -> Response {
        let n = self.now();
        let status = if wrong.is_empty() {
            StatusCode::OK
        } else {
            StatusCode::UNAUTHORIZED
        };
        let mut body = String::from("<h1>Sign in to Fusion</h1>");
        if !wrong.is_empty() {
            body.push_str(&format!(
                "<p class=\"bad\" role=\"alert\">{}</p>",
                esc(wrong)
            ));
        }
        let account = n.account_ready() && !changes(host);
        if account {
            let name = match n.settings.account.provider {
                Provider::Google => "Google".to_string(),
                Provider::Github => "GitHub".to_string(),
                Provider::Oidc => url::Url::parse(&n.settings.account.issuer)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_else(|| "your account".into()),
            };
            body.push_str(&format!(
                "<a class=\"button\" href=\"{PATH}/start?{}\">Continue with {}</a>",
                esc(&encoded(&[("next", next)])),
                esc(&name)
            ));
        }
        if n.password_ready() {
            if account {
                body.push_str("<p class=\"or\">or</p>");
            }
            body.push_str(&format!(
                "<form method=\"post\" action=\"{PATH}/password\">\
                 <input type=\"hidden\" name=\"next\" value=\"{}\">\
                 <label for=\"u\">Username</label>\
                 <input id=\"u\" name=\"username\" autocomplete=\"username\" autocapitalize=\"none\" \
                 spellcheck=\"false\" required>\
                 <label for=\"p\">Password</label>\
                 <input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required>\
                 <button class=\"button\">Sign in</button></form>",
                esc(next)
            ));
        }
        html(status, "Sign in to Fusion", &body)
    }

    /// A password's try, counted before it's checked (many at once count as many). Err: too many.
    fn try_from(&self, who: &str) -> Result<Instant, ()> {
        let mut t = lock(&self.tries);
        t.retain(|(at, _)| at.elapsed() < TRIES_IN);
        if t.len() >= TRIES_ALL || t.iter().filter(|(_, w)| w == who).count() >= TRIES {
            return Err(());
        }
        let at = Instant::now();
        t.push((at, who.to_string()));
        Ok(at)
    }

    async fn password(&self, req: Request, host: &str) -> Response {
        let (parts, body) = req.into_parts();
        let origin = text(&parts.headers, "origin");
        if !origin.is_empty() && origin != format!("https://{host}") {
            return refuse(StatusCode::FORBIDDEN, "sign in on Fusion's own page");
        }
        let Ok(b) = axum::body::to_bytes(body, 16 * 1024).await else {
            return refuse(StatusCode::PAYLOAD_TOO_LARGE, "too big");
        };
        let mut f: HashMap<String, String> = form_urlencoded::parse(&b).into_owned().collect();
        let next = next_of(f.get("next").map(String::as_str));
        let n = self.now();
        if !n.password_ready() {
            return refuse(StatusCode::NOT_FOUND, "not found");
        }
        let visitor = from(&parts.headers);
        let Ok(tried) = self.try_from(&visitor) else {
            let mut r = self.page(
                host,
                &next,
                "Too many tries. Wait ten minutes, then try again.",
            );
            *r.status_mut() = StatusCode::TOO_MANY_REQUESTS;
            return r;
        };
        let username = f.remove("username").unwrap_or_default();
        let given = f.remove("password").unwrap_or_default();
        let right = {
            let Ok(_one) = self.hashing.acquire().await else {
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "Fusion is stopping");
            };
            let hash = n.password_hash.clone();
            tokio::task::spawn_blocking(move || {
                PasswordHash::new(&hash).is_ok_and(|h| {
                    Argon2::default()
                        .verify_password(given.as_bytes(), &h)
                        .is_ok()
                })
            })
            .await
            .unwrap_or(false)
        };
        // (both are looked at, and the answer doesn't say which was wrong)
        let named = same(username.trim(), &n.settings.password.username);
        if !(right && named) {
            (self.log)(&format!("Remote access: a wrong password from {visitor}"));
            return self.page(host, &next, "That username and password don't match.");
        }
        lock(&self.tries).retain(|(at, w)| !(*at == tried && *w == visitor));
        // the owner may have changed the sign-in while this was worked out
        if self.now().password_hash != n.password_hash || !self.open_at(host) {
            return self.page(host, &next, "The sign-in has changed. Try again.");
        }
        self.signed_in(
            &parts.headers,
            &n.settings.password.username,
            "password",
            &next,
        )
    }

    async fn discovered(&self, issuer: &str) -> Result<CoreProviderMetadata, String> {
        if let Some((at, of, m)) = lock(&self.metadata).as_ref()
            && of == issuer
            && at.elapsed() < METADATA_FOR
        {
            return Ok(m.clone());
        }
        let url = IssuerUrl::new(issuer.to_string()).map_err(|e| e.to_string())?;
        let m = CoreProviderMetadata::discover_async(url, &self.http)
            .await
            .map_err(|e| format!("{issuer} didn't answer as an OpenID provider: {e}"))?;
        *lock(&self.metadata) = Some((Instant::now(), issuer.to_string(), m.clone()));
        Ok(m)
    }

    fn issuer(a: &AccountSettings) -> &str {
        match a.provider {
            Provider::Google => GOOGLE,
            _ => &a.issuer,
        }
    }

    /// The GitHub client: its two addresses aren't found by discovery.
    fn github_client(
        &self,
        n: &Now,
        host: &str,
    ) -> Result<
        oauth2::basic::BasicClient<
            oauth2::EndpointSet,
            oauth2::EndpointNotSet,
            oauth2::EndpointNotSet,
            oauth2::EndpointNotSet,
            oauth2::EndpointSet,
        >,
        String,
    > {
        let at = &self.github.0;
        Ok(
            oauth2::basic::BasicClient::new(ClientId::new(n.settings.account.client_id.clone()))
                .set_client_secret(ClientSecret::new(n.client_secret.clone()))
                .set_auth_type(oauth2::AuthType::RequestBody)
                .set_auth_uri(
                    oauth2::AuthUrl::new(format!("{at}/login/oauth/authorize"))
                        .map_err(|e| e.to_string())?,
                )
                .set_token_uri(
                    oauth2::TokenUrl::new(format!("{at}/login/oauth/access_token"))
                        .map_err(|e| e.to_string())?,
                )
                .set_redirect_uri(callback(host)?),
        )
    }

    /// Off to the provider.
    async fn start(&self, host: &str, next: &str) -> Response {
        let n = self.now();
        if !n.account_ready() || changes(host) {
            return refuse(StatusCode::NOT_FOUND, "not found");
        }
        let a = &n.settings.account;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let made = async {
            Ok::<_, String>(if a.provider == Provider::Github {
                let (url, state) = self
                    .github_client(&n, host)?
                    .authorize_url(CsrfToken::new_random)
                    .add_scope(Scope::new("user:email".into()))
                    .set_pkce_challenge(challenge)
                    .url();
                (url, state, Nonce::new(String::new()), None)
            } else {
                let m = self.discovered(Self::issuer(a)).await?;
                let (url, state, nonce) = CoreClient::from_provider_metadata(
                    m.clone(),
                    ClientId::new(a.client_id.clone()),
                    Some(ClientSecret::new(n.client_secret.clone())),
                )
                .set_redirect_uri(callback(host)?)
                .authorize_url(
                    CoreAuthenticationFlow::AuthorizationCode,
                    CsrfToken::new_random,
                    Nonce::new_random,
                )
                .add_scope(Scope::new("email".into()))
                .set_pkce_challenge(challenge)
                .url();
                (url, state, nonce, Some(m))
            })
        };
        let (made, browser) = match (made.await, random()) {
            (Ok(m), Ok(b)) => (m, b),
            (Err(e), _) | (_, Err(e)) => {
                (self.log)(&format!("Remote access: sign-in can't start: {e}"));
                return message(
                    StatusCode::BAD_GATEWAY,
                    "The sign-in provider didn't answer",
                    "Try again in a minute. If it keeps happening, check the provider in Fusion's settings on your \
                     computer.",
                );
            }
        };
        let (url, state, nonce, metadata) = made;
        {
            let mut trips = lock(&self.trips);
            trips.retain(|t| t.at.elapsed() < TRIP);
            while trips.len() >= MAX_TRIPS {
                trips.remove(0);
            }
            trips.push(Trip {
                state: state.secret().clone(),
                browser: digest(&browser),
                verifier,
                nonce,
                metadata,
                host: host.to_string(),
                next: next.to_string(),
                at: Instant::now(),
            });
        }
        let mut r = go(url.as_str());
        set_cookie(&mut r, TRIP_COOKIE, &browser, TRIP.as_secs());
        r
    }

    /// Back from the provider, with a code or with why not.
    async fn back(
        &self,
        headers: &HeaderMap,
        host: &str,
        query: &HashMap<String, String>,
    ) -> Response {
        let get = |k: &str| query.get(k).map(String::as_str).unwrap_or_default();
        let old = || {
            message(
                StatusCode::BAD_REQUEST,
                "This sign-in is too old",
                "It was started in another browser, or more than ten minutes ago. Start again.",
            )
        };
        let mine = digest(&cookie(headers, TRIP_COOKIE).unwrap_or_default());
        let trip = {
            let mut trips = lock(&self.trips);
            trips.retain(|t| t.at.elapsed() < TRIP);
            let Some(i) = trips.iter().position(|t| {
                same(&t.state, get("state")) && same(&t.browser, &mine) && t.host == host
            }) else {
                return old();
            };
            trips.remove(i)
        };
        if get("code").is_empty() {
            return message(
                StatusCode::UNAUTHORIZED,
                "Not signed in",
                "The provider didn't sign you in, or you stopped it. Try again when you're ready.",
            );
        }
        let n = self.now();
        if !n.account_ready() || !self.open_at(host) {
            return old();
        }
        let next = trip.next.clone();
        let person = match self.person(&n, trip, get("code"), host).await {
            Ok(p) => p,
            Err(e) => {
                (self.log)(&format!("Remote access: a sign-in failed: {e}"));
                return message(
                    StatusCode::BAD_GATEWAY,
                    "The sign-in didn't finish",
                    "Fusion couldn't confirm it with the provider. Try again. The reason is in Fusion's log on your \
                     computer.",
                );
            }
        };
        // whoever may come in now: the owner may have changed it meanwhile
        let now = self.now();
        let how = now.settings.account.provider.id();
        if now.settings != n.settings || !now.account_ready() {
            return old();
        }
        match allowed(&now.settings.account.allowed, &person) {
            Some(who) => self.signed_in(headers, &who, how, &next),
            None => {
                let shown = person.emails.first().unwrap_or(&person.id);
                (self.log)(&format!(
                    "Remote access: {shown} signed in with the provider but isn't allowed in"
                ));
                html(
                    StatusCode::FORBIDDEN,
                    "Not allowed in",
                    &format!(
                        "<h1>This account isn't allowed in</h1><p>Fusion doesn't know this account. If it's yours, \
                         open Settings › MCP and remote access on the computer Fusion runs on, and add this under Who \
                         may come in:</p><p><code>{}</code></p><a class=\"button\" href=\"{PATH}\">Use another \
                         account</a>",
                        esc(shown)
                    ),
                )
            }
        }
    }

    async fn person(&self, n: &Now, trip: Trip, code: &str, host: &str) -> Result<Person, String> {
        let a = &n.settings.account;
        let code = AuthorizationCode::new(code.to_string());
        let Some(metadata) = trip.metadata else {
            return self.github_person(n, trip.verifier, code, host).await;
        };
        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(a.client_id.clone()),
            Some(ClientSecret::new(n.client_secret.clone())),
        )
        .set_redirect_uri(callback(host)?);
        let tokens = client
            .exchange_code(code)
            .map_err(|e| e.to_string())?
            .set_pkce_verifier(trip.verifier)
            .request_async(&self.http)
            .await
            .map_err(|e| format!("the code wasn't taken: {e}"))?;
        let claims = tokens
            .id_token()
            .ok_or("the provider gave no ID token")?
            .claims(&client.id_token_verifier(), &trip.nonce)
            .map_err(|e| format!("the ID token isn't right: {e}"))?;
        let mut email = claims
            .email()
            .map(|e| (e.to_string(), claims.email_verified() == Some(true)));
        if email.is_none()
            && let Ok(ask) = client.user_info(
                tokens.access_token().clone(),
                Some(claims.subject().clone()),
            )
        {
            // some providers keep the address out of the ID token
            let info: Option<CoreUserInfoClaims> = ask.request_async(&self.http).await.ok();
            email = info.and_then(|i| {
                i.email()
                    .map(|e| (e.to_string(), i.email_verified() == Some(true)))
            });
        }
        Ok(Person {
            id: format!("{}:{}", a.provider.id(), claims.subject().as_str()),
            emails: email
                .filter(|(_, v)| *v)
                .map(|(e, _)| e)
                .into_iter()
                .collect(),
        })
    }

    async fn github_person(
        &self,
        n: &Now,
        verifier: PkceCodeVerifier,
        code: AuthorizationCode,
        host: &str,
    ) -> Result<Person, String> {
        let tokens = self
            .github_client(n, host)?
            .exchange_code(code)
            .set_pkce_verifier(verifier)
            .request_async(&self.http)
            .await
            .map_err(|e| format!("GitHub didn't take the code: {e}"))?;
        let token = tokens.access_token().secret();
        let ask = async |path: &str| -> Result<Value, String> {
            let r = self
                .http
                .get(format!("{}{path}", self.github.1))
                .bearer_auth(token)
                .header("accept", "application/vnd.github+json")
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !r.status().is_success() {
                return Err(format!("GitHub answered {} for {path}", r.status()));
            }
            r.json().await.map_err(|e| e.to_string())
        };
        let id = ask("/user").await?["id"]
            .as_u64()
            .ok_or("GitHub didn't say whose account it is")?;
        let emails = ask("/user/emails").await?;
        let mut verified: Vec<&Value> = emails
            .as_array()
            .map(|l| l.iter().filter(|e| e["verified"] == true).collect())
            .unwrap_or_default();
        verified.sort_by_key(|e| e["primary"] != true);
        Ok(Person {
            id: format!("github:{id}"),
            emails: verified
                .iter()
                .filter_map(|e| e["email"].as_str().map(str::to_string))
                .collect(),
        })
    }
}

fn alive(s: &Session, at: u64) -> bool {
    at < s.created + LONGEST && at < s.used + UNUSED
}

fn given<'a>(body: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match &body[name] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err(format!("{name}: text")),
    }
}

fn callback(host: &str) -> Result<RedirectUrl, String> {
    RedirectUrl::new(format!("https://{host}{PATH}/callback")).map_err(|e| e.to_string())
}

/// Whom of the list this person is: by a verified address, or by the account's id.
fn allowed(list: &[String], p: &Person) -> Option<String> {
    list.iter()
        .find(|a| **a == p.id || p.emails.iter().any(|e| e.to_lowercase() == **a))
        .cloned()
}

/// Who signed in, on the request the app gets (what a caller sends under this name is dropped).
pub const WHO: &str = "x-fusion-who";

/// The request as the app gets it: without the sign-in's cookie, the caller's own credentials, or anything that
/// says where it came from but what's true.
fn inward(mut req: Request, host: &str, who: &str) -> Request {
    let h = req.headers_mut();
    let theirs: Vec<HeaderName> = h
        .keys()
        .filter(|k| {
            let k = k.as_str();
            [
                "authorization",
                "cookie",
                "forwarded",
                "x-real-ip",
                "true-client-ip",
                "x-fusion-via",
                WHO,
            ]
            .contains(&k)
                || k.starts_with("x-forwarded-")
                || k.starts_with("cf-")
        })
        .cloned()
        .collect();
    for k in theirs {
        h.remove(k);
    }
    if let Ok(v) = HeaderValue::from_str(host) {
        h.insert("x-forwarded-host", v);
    }
    h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    h.insert("x-fusion-via", HeaderValue::from_static("tunnel"));
    // (a name with letters a header can't carry: the app says "someone signed in from elsewhere")
    if let Ok(v) = HeaderValue::from_str(who) {
        h.insert(WHO, v);
    }
    req
}

fn message(status: StatusCode, title: &str, what: &str) -> Response {
    html(
        status,
        title,
        &format!(
            "<h1>{}</h1><p>{}</p><a class=\"button\" href=\"{PATH}\">Sign in</a>",
            esc(title),
            esc(what)
        ),
    )
}

fn html(status: StatusCode, title: &str, body: &str) -> Response {
    let mut r = (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\">\
<title>{}</title><style>\
:root{{--ink:light-dark(#131313,#f1f1f1);--soft:light-dark(#505050,#b8b8b8);--line:light-dark(#8f8f8f,#8a8a8a);--blue:#3b63fb}}\
body{{font:16px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif;margin:0;min-height:100vh;display:grid;\
place-items:center;background:light-dark(#f8f8f8,#161616);color:var(--ink)}}\
main{{box-sizing:border-box;width:min(26rem,100vw);padding:2rem}}svg{{display:block;margin-bottom:1rem}}\
h1{{font-size:1.5rem;line-height:1.25;margin:0 0 1.25rem}}\
label{{display:block;margin:1rem 0 .25rem;font-weight:600}}\
input{{font:inherit;box-sizing:border-box;width:100%;padding:.6rem .75rem;border:1px solid var(--line);border-radius:.5rem;\
background:light-dark(#fff,#222);color:inherit}}\
.button{{font:inherit;font-weight:600;display:block;box-sizing:border-box;width:100%;margin-top:1.5rem;padding:.7rem 1rem;\
border:0;border-radius:2rem;background:var(--blue);color:#fff;text-align:center;text-decoration:none;cursor:pointer}}\
:focus-visible{{outline:2px solid light-dark(#3b63fb,#8fa8ff);outline-offset:2px}}\
.or{{text-align:center;color:var(--soft);margin:1.25rem 0 0}}code{{overflow-wrap:anywhere}}\
.bad{{border-left:4px solid light-dark(#d73220,#ff7b6b);padding:.25rem .75rem;margin:0 0 1rem}}</style></head><body><main>\
<svg width=\"43\" height=\"32\" viewBox=\"8 16 84 63\" aria-hidden=\"true\"><g fill=\"none\" stroke=\"#3B63FB\">\
<path d=\"M14 34v28M28 22v52M42 30v36\" stroke-width=\"9\" stroke-linecap=\"round\"/>\
<path d=\"M42 48 64 28 82 56 60 72Z\" stroke-width=\"5\" stroke-linejoin=\"round\"/></g><g fill=\"#3B63FB\">\
<circle cx=\"64\" cy=\"28\" r=\"8\"/><circle cx=\"82\" cy=\"56\" r=\"8\"/><circle cx=\"60\" cy=\"72\" r=\"7\"/></g></svg>\
{body}</main></body></html>",
            esc(title)
        ),
    )
        .into_response();
    r.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}
