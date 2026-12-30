//! The Python original, for checking the port against it (`PYTTS_STANDALONE=0`, and the recording's
//! replay): started on a free loopback port of its own, every route the front door doesn't answer
//! proxied to it (streamed both ways, so its event streams and media keep working). By default there
//! is none: the front door answers everything itself, and every command runs in this binary.

use std::ffi::OsString;
use std::io::Write;
#[cfg(feature = "parity")]
use std::net::TcpListener;
#[cfg(feature = "parity")]
use std::path::Path;
#[cfg(feature = "parity")]
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
#[cfg(feature = "parity")]
use std::time::Instant;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::process::Child;
#[cfg(feature = "parity")]
use tokio::process::Command;
use tokio::sync::Mutex;

pub const ROOT: &str = match option_env!("RUST_ANYTHING_REPO") {
    Some(root) => root,
    None => concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
};
/// What `Original::start` says in a build without the parity feature (unit SB).
#[cfg(not(feature = "parity"))]
pub const NO_ORIGINAL: &str = "This Fusion build doesn't include the Python original, which is only for checking \
     the port (Fusion itself runs no Python). Unset FUSION_STANDALONE, or build with `cargo build --release \
     --features parity` to compare against the original.";
/// How the recording starts the original (rust/app-cases/rust-anything.json).
#[cfg(feature = "parity")]
const RUN: &[&str] = &["rust/tools/original.sh"];
const FALLBACK_LOG: &str = "RUST_ANYTHING_FALLBACK_LOG";
/// How long the original gets to listen, and to stop before it is killed.
#[cfg(feature = "parity")]
const READY: Duration = Duration::from_secs(60);
#[cfg(unix)]
const STOP: Duration = Duration::from_secs(30);

/// Which original to start.
#[derive(Debug, PartialEq)]
pub enum Launch {
    /// The recording's: `rust/tools/original.sh` on the fixture, its port in `PORT`.
    Recording,
    /// The installed Python CLI: `python3 -m pytts api` with the arguments the front door did not
    /// take (`PYTTS_PYTHON` names another interpreter).
    Python { rest: Vec<OsString> },
}

#[cfg(feature = "parity")]
fn python() -> OsString {
    fusion_config::brand::var_os("PYTHON").unwrap_or_else(|| "python3".into())
}

#[cfg(feature = "parity")]
fn resolve(word: &str, port: u16) -> OsString {
    let word = word.replace("{port}", &port.to_string());
    if word.starts_with('-') {
        return word.into();
    }
    let path = Path::new(ROOT).join(&word);
    let looks_like_path = word.contains('/') || word.contains('\\') || path.is_file();
    if looks_like_path && path.exists() {
        return std::path::absolute(&path).unwrap_or(path).into_os_string();
    }
    word.into()
}

fn log() -> Option<std::fs::File> {
    let path = std::env::var_os(FALLBACK_LOG)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Tells `rust-anything app replay` this build counts its fallbacks, even when it makes none.
pub fn report_fallbacks() {
    let _ = log();
}

/// The original server, started on a free port of its own.
#[derive(Clone)]
pub struct Original {
    base: String,
    client: reqwest::Client,
    child: Arc<Mutex<Option<Child>>>,
}

impl Original {
    /// The original, started. The Python original is for parity checks only, in a build with
    /// `--features parity`: the fusion binary runs no Python (the single binary, unit SB).
    pub async fn start(launch: Launch) -> Result<Self, String> {
        #[cfg(feature = "parity")]
        return Self::start_python(launch).await;
        #[cfg(not(feature = "parity"))]
        {
            let _ = launch;
            Err(NO_ORIGINAL.into())
        }
    }

    #[cfg(feature = "parity")]
    async fn start_python(launch: Launch) -> Result<Self, String> {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| format!("no free port for the original: {e}"))?;
        let mut command = match &launch {
            Launch::Recording => {
                let (program, rest) = RUN.split_first().ok_or("the original's command is empty")?;
                let mut c = Command::new(resolve(program, port));
                c.args(rest.iter().map(|w| resolve(w, port)));
                c
            }
            Launch::Python { rest } => {
                let mut c = Command::new(python());
                c.args(["-m", "pytts", "api", "--host", "127.0.0.1", "--port"])
                    .arg(port.to_string())
                    .args(rest);
                c
            }
        };
        let mut child = command
            // the new names' values under the old ones, which are all the original reads (ADR-026)
            .envs(fusion_config::brand::legacy_twins())
            .env("PORT", port.to_string())
            // its parent: it stops when this front door is gone (ports.leave_with_parent), instead of
            // living on with the node port
            .env("PYTTS_PARENT", std::process::id().to_string())
            // what this front door runs itself: the original leaves those parts alone
            .env("PYTTS_RUST_OWNS", rust_owns())
            .env_remove(FALLBACK_LOG)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("starting the original: {e}"))?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("an HTTP client: {e}"))?;
        let deadline = Instant::now() + READY;
        loop {
            let left = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(5));
            let up = left > Duration::ZERO
                && tokio::time::timeout(left, tokio::net::TcpStream::connect(("127.0.0.1", port)))
                    .await
                    .is_ok_and(|r| r.is_ok());
            if up {
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "the original exited ({status}) before listening on port {port}"
                ));
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                return Err(format!(
                    "the original did not listen on port {port} within {}s",
                    READY.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(Original {
            base: format!("http://127.0.0.1:{port}"),
            client,
            child: Arc::new(Mutex::new(Some(child))),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// No original (the front door answers everything itself: `standalone`).
    pub fn none() -> Self {
        Original {
            base: String::new(),
            client: reqwest::Client::new(),
            child: Arc::new(Mutex::new(None)),
        }
    }

    /// Resolves when the original stops on its own (not by `stop`): its exit status (1 when a signal
    /// ended it).
    pub async fn ended(&self) -> i32 {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let mut guard = self.child.lock().await;
            let Some(child) = guard.as_mut() else {
                drop(guard);
                return std::future::pending().await;
            };
            if let Ok(Some(status)) = child.try_wait() {
                guard.take();
                return status.code().unwrap_or(1);
            }
        }
    }

    /// Asks the original to stop (SIGTERM: it closes its catalogue and its own children), and
    /// kills it only if it is still running after `STOP`.
    pub async fn stop(&self) {
        let Some(mut child) = self.child.lock().await.take() else {
            return;
        };
        #[cfg(unix)]
        if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGTERM,
            );
            if tokio::time::timeout(STOP, child.wait()).await.is_ok() {
                return;
            }
        }
        let _ = child.kill().await;
    }
}

/// Headers that belong to one connection, not to the request or the answer.
fn hop_by_hop(name: &HeaderName) -> bool {
    [
        header::CONNECTION,
        header::TRANSFER_ENCODING,
        header::TE,
        header::TRAILER,
        header::UPGRADE,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
    ]
    .contains(name)
        || name.as_str() == "keep-alive"
}

static GLOBAL: std::sync::OnceLock<Original> = std::sync::OnceLock::new();

/// The parts of the original this front door runs itself (`PYTTS_RUST_OWNS`, a comma list): the
/// notifications and the backups; none when the reads unit is sent back to the original.
pub fn rust_owns() -> String {
    if std::env::var("RUST_ANYTHING_UNIT_PYTTS_READS").is_ok_and(|v| v == "original") {
        return String::new();
    }
    "notify,backup".into()
}

/// Whether this front door runs that part of the original (`rust_owns`).
pub fn owns(part: &str) -> bool {
    rust_owns().split(',').any(|p| p == part)
}

/// The original this front door started (for a unit that hands a request back to it).
pub fn set_global(o: &Original) {
    let _ = GLOBAL.set(o.clone());
}

pub fn global() -> Option<Original> {
    GLOBAL.get().cloned()
}

/// Sends the request to the original and passes its answer through as it comes. Each call is one
/// fallback. The client's Host goes along, so the original's localhost-only check sees it.
pub async fn proxy(State(original): State<Original>, req: Request) -> Response {
    if original.base.is_empty() {
        return missing(&req);
    }
    let (parts, body) = req.into_parts();
    let target = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    if let Some(mut file) = log() {
        let _ = writeln!(file, "{} {target}", parts.method);
    }
    let mut request = original
        .client
        .request(parts.method, format!("{}{target}", original.base))
        .body(reqwest::Body::wrap_stream(body.into_data_stream()));
    for (name, value) in &parts.headers {
        if !hop_by_hop(name) {
            request = request.header(name, value);
        }
    }
    match request.send().await {
        Ok(answer) => {
            let mut response = Response::builder().status(answer.status());
            for (name, value) in answer.headers() {
                if !hop_by_hop(name) {
                    response = response.header(name, value);
                }
            }
            response
                .body(Body::from_stream(answer.bytes_stream()))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!("front door: the original did not answer: {e}"),
        )
            .into_response(),
    }
}

/// The front door runs without the original (ADR-019, the lift): the default. `PYTTS_STANDALONE=0` (or
/// FUSION_STANDALONE) starts the
/// original behind it again (the routes it hands on go there), and so does the reads unit's kill switch
/// (`RUST_ANYTHING_UNIT_PYTTS_READS=original`).
///
/// Only a build with `--features parity` can start it: otherwise this is always true (unit SB).
pub fn standalone() -> bool {
    if cfg!(not(feature = "parity")) {
        return true;
    }
    fusion_config::brand::var("STANDALONE").is_none_or(|v| v != "0")
        && std::env::var("RUST_ANYTHING_UNIT_PYTTS_READS").map_or(true, |v| v != "original")
}

/// Every route the API has, as `METHOD /path/{param}` (the units' and Ask's).
fn known_routes() -> &'static [(String, String)] {
    static ROUTES: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    ROUTES.get_or_init(|| {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../rust-anything.json")).unwrap_or_default();
        let mut out: Vec<(String, String)> = Vec::new();
        let mut add = |r: &serde_json::Value| {
            if let Some((m, p)) = r.as_str().and_then(|r| r.split_once(' ')) {
                out.push((m.to_string(), p.to_string()));
            }
        };
        // (not the top-level `routes`: those are the recorded requests, wrong methods and all)
        for u in doc["units"].as_array().into_iter().flatten() {
            u["routes"]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(&mut add);
        }
        for r in crate::ask::ROUTES
            .iter()
            .chain(&crate::search::ROUTES)
            .chain(&crate::write::ROUTES)
            .chain(&crate::mail_answer::ROUTES)
            .chain(&crate::added::ROUTES)
            .chain(&crate::feeds::ROUTES)
            .chain(&crate::calendar::ROUTES)
            .chain(&crate::logins::ROUTES)
            .chain(&crate::dav::ROUTES)
            .chain(&crate::briefing::ROUTES)
            .chain(&crate::agents::ROUTES)
            .chain(&crate::data::ROUTES)
            .chain(&crate::folder_search::ROUTES)
            .chain(&crate::made::ROUTES)
            .chain(&crate::share::ROUTES)
            .chain(&crate::gym::ROUTES)
            .chain(&crate::recorder::ROUTES)
            .chain(&crate::routines::ROUTES)
            .chain(&crate::pilot::ROUTES)
            .chain(&crate::talk::ROUTES)
            .chain(&crate::writing::ROUTES)
            .chain(&fusion_mcp::ROUTES)
            .chain(&fusion_telegram::ROUTES)
            .chain(&fusion_mattermost::ROUTES)
            .chain(&fusion_server::triage::ROUTES)
        {
            add(&serde_json::Value::String(r.to_string()));
        }
        out
    })
}

fn matches(pattern: &str, path: &str) -> bool {
    let (mut p, mut q) = (
        pattern.trim_start_matches('/').split('/'),
        path.trim_start_matches('/').split('/'),
    );
    loop {
        match (p.next(), q.next()) {
            (None, None) => return true,
            (Some(a), _) if a.starts_with("{*") => return true,
            (Some(a), Some(b)) if (a.starts_with('{') && !b.is_empty()) || a == b => {}
            _ => return false,
        }
    }
}

/// aiohttp's answer to a path it has no route for (404), or a method a path doesn't take (405, with
/// the methods it does), after the original's guard (signed in, X-Pytts, localhost).
pub fn missing(req: &Request) -> Response {
    let (method, path) = (req.method().as_str(), req.uri().path());
    let place = crate::place::get();
    let api = fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    let guard = crate::guard::Guard::new(&place.host, &fusion_reads::api::home(&api));
    if let Err(denied) = guard.check_at(req.method(), req.headers(), path) {
        return denied.into_response();
    }
    let mut allowed: Vec<String> = known_routes()
        .iter()
        .filter(|(_, p)| matches(p, path))
        .flat_map(|(m, _)| {
            if m == "GET" {
                vec![m.clone(), "HEAD".into()]
            } else {
                vec![m.clone()]
            }
        })
        .collect();
    allowed.sort();
    allowed.dedup();
    let text = |status: StatusCode, body: &str| {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Body::from(body.to_string()))
    };
    let r = if allowed.is_empty() || allowed.iter().any(|m| m == method) {
        text(StatusCode::NOT_FOUND, "404: Not Found")
    } else {
        text(StatusCode::METHOD_NOT_ALLOWED, "405: Method Not Allowed").map(|mut r| {
            if let Ok(v) = header::HeaderValue::from_str(&allowed.join(",")) {
                r.headers_mut().insert(header::ALLOW, v);
            }
            r
        })
    };
    r.unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
}

/// Ctrl-C or SIGTERM: stop taking requests and finish the open ones.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    // (Windows: Ctrl-C or Ctrl-Break, as the original's server stops on SIGINT and SIGBREAK there)
    #[cfg(not(unix))]
    {
        match tokio::signal::windows::ctrl_break() {
            Ok(mut brk) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = brk.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
}
