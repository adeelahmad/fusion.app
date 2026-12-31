//! Unit 11, pytts/webapp (`pytts ui`): the web app service. It serves the built React app and
//! forwards /api, /media, /iiif and /public to the API (pytts api), streaming both ways (event
//! streams, ranged audio, cookies). It holds no data and no token: signing in and every check stay
//! in the API. Bound to localhost, it only answers to localhost names (no DNS rebinding through it).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub const LOCAL_HOSTS: [&str; 4] = ["127.0.0.1", "localhost", "::1", "[::1]"];
/// What goes to the API (request headers; X-Fusion beside X-Pytts, ADR-026), and what comes back (its
/// answer's).
const FORWARD: [&str; 16] = [
    "accept",
    "accept-encoding",
    "accept-language",
    "authorization",
    "cookie",
    "content-type",
    "if-range",
    "if-modified-since",
    "if-none-match",
    "last-event-id",
    "range",
    "x-pytts",
    "x-fusion",
    "user-agent",
    // (a webhook's own token, and GitHub's way of signing)
    "x-fusion-hook-token",
    "x-hub-signature-256",
];
const BACK: [&str; 12] = [
    "content-type",
    "content-length",
    "content-range",
    "accept-ranges",
    "content-disposition",
    "content-encoding",
    "cache-control",
    "etag",
    "last-modified",
    "set-cookie",
    "x-accel-buffering",
    "access-control-allow-origin",
];
/// The page when the app isn't built here.
const MISSING: &str = "<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\"><title>Fusion</title>
<body style=\"font:16px/1.5 -apple-system,BlinkMacSystemFont,'SF Pro Text','Segoe UI',system-ui,sans-serif;max-width:40em;margin:4em auto;padding:0 1em;background:light-dark(#F8F8F8,#161616);color:light-dark(#131313,#F1F1F1)\">
<svg width=\"43\" height=\"32\" viewBox=\"8 16 84 63\" aria-hidden=\"true\"><path d=\"M14 34v28M28 22v52M42 30v36\" fill=\"none\" stroke=\"#3B63FB\" stroke-width=\"9\" stroke-linecap=\"round\"/><path d=\"M42 48 64 28 82 56 60 72Z\" fill=\"none\" stroke=\"#3B63FB\" stroke-width=\"5\" stroke-linejoin=\"round\"/><circle cx=\"64\" cy=\"28\" r=\"8\" fill=\"#3B63FB\"/><circle cx=\"82\" cy=\"56\" r=\"8\" fill=\"#3B63FB\"/><circle cx=\"60\" cy=\"72\" r=\"7\" fill=\"#3B63FB\"/></svg>
<h1>The Fusion web app isn't built here</h1>
<p>This copy of Fusion has the API but not the web app's files ({dist}).</p>
<p>From a source checkout: <code>fusion ui --build</code> (needs Node.js 20 or newer), then start Fusion again.
Releases come with it built.</p>
<p>The API itself is running: <code>fusion search</code>, <code>fusion ai</code> and the other commands work.</p>";
/// The forwarding prefixes (aiohttp's `* /api/{tail:.*}` and the like).
/// What other programs call is here too: they're given the page's own address (Webhooks, Apps that ask).
pub const FORWARDED: [&str; 7] = [
    "/api/",
    "/media/",
    "/iiif/",
    "/public/",
    "/browser/v1/",
    "/library/v1/",
    "/hooks/",
];

/// The web app's files as they were built when this binary was (web/dist; none when it wasn't
/// built), so a binary copied anywhere still has them.
#[derive(rust_embed::Embed)]
#[folder = "../../web/dist/"]
#[allow_missing = true]
struct Embedded;

/// The built app: PYTTS_WEB_DIST, else web/dist of the checkout this was built from, else the
/// copy built into this binary (unpacked once into pytts's home).
pub fn dist() -> PathBuf {
    match fusion_config::brand::var_os("WEB_DIST") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => {
            let checkout = Path::new(crate::original::ROOT).join("web/dist");
            if built(&checkout) {
                return checkout;
            }
            unpacked().unwrap_or(checkout)
        }
    }
}

/// The built-in files in `<home>/webapp/<hash of them>` (written there the first time this binary runs;
/// another build's copy is left alone).
fn unpacked() -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut names: Vec<_> = Embedded::iter().collect();
    if names.is_empty() {
        return None;
    }
    names.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for n in &names {
        n.hash(&mut h);
        Embedded::get(n)?.metadata.sha256_hash().hash(&mut h);
    }
    let env = fusion_config::Env::process();
    let home = PathBuf::from(
        fusion_config::settings::Paths::from_env(&env)
            .home
            .to_string(),
    );
    unpack_into(&home, &names, h.finish()).ok()
}

fn unpack_into(
    home: &Path,
    names: &[std::borrow::Cow<'static, str>],
    hash: u64,
) -> Result<PathBuf, String> {
    let dir = home.join("webapp").join(format!("{hash:016x}"));
    if built(&dir) {
        return Ok(dir);
    }
    let tmp = home
        .join("webapp")
        .join(format!(".unpacking-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    for n in names {
        let file = Embedded::get(n).ok_or_else(|| format!("{n} is listed but not built in"))?;
        let path = tmp.join(n.as_ref());
        let parent = path.parent().unwrap_or(&tmp);
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not make {}: {e}", parent.display()))?;
        std::fs::write(&path, file.data.as_ref())
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    }
    if let Err(e) = std::fs::rename(&tmp, &dir) {
        // another copy of pytts may have unpacked it first
        let _ = std::fs::remove_dir_all(&tmp);
        if !built(&dir) {
            return Err(format!(
                "could not move {} to {}: {e}",
                tmp.display(),
                dir.display()
            ));
        }
    }
    if built(&dir) {
        Ok(dir)
    } else {
        Err(format!(
            "{} has no index.html; the {} built-in files don't include it",
            dir.display(),
            names.len()
        ))
    }
}

fn home_away(headers: &axum::http::HeaderMap) -> Option<crate::home_place::Away> {
    crate::home_place::away(&fusion_config::homeplace::home(
        &fusion_config::Env::process(),
    ))
    .map(|a| {
        a.for_asker(
            headers
                .iter()
                .filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?))),
        )
    })
}

pub fn built(dist: &Path) -> bool {
    dist.join("index.html").is_file()
}

/// Where the API is: http://host:port, its file socket (unix:/path/api.sock), or its named pipe on
/// Windows (pipe:\\.\pipe\pytts-api-...).
#[derive(Clone, Debug)]
enum Api {
    Http(String),
    Unix(
        #[cfg_attr(
            not(unix),
            expect(dead_code, reason = "a file socket is reached on Unix only")
        )]
        PathBuf,
    ),
    Pipe(
        #[cfg_attr(
            not(windows),
            expect(dead_code, reason = "a named pipe is reached on Windows only")
        )]
        String,
    ),
}

#[derive(Clone)]
pub struct Ui {
    api: Api,
    /// How the API is named in messages (the URL as given).
    shown: String,
    host: String,
    dist: PathBuf,
    client: reqwest::Client,
    /// The home, where the mesh's settings say this machine's mesh address (answered as localhost is).
    pub home: Option<PathBuf>,
}

impl Ui {
    pub fn new(api_url: &str, host: &str, dist: PathBuf) -> Result<Ui, String> {
        let api = if let Some(path) = api_url.strip_prefix("unix:") {
            Api::Unix(PathBuf::from(path))
        } else if let Some(name) = api_url.strip_prefix("pipe:") {
            Api::Pipe(name.to_string())
        } else {
            Api::Http(api_url.trim_end_matches('/').to_string())
        };
        // no total timeout: event streams and long downloads stay open
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Ui {
            api,
            shown: api_url.to_string(),
            host: host.to_string(),
            dist,
            client,
            home: None,
        })
    }

    pub fn router(self) -> axum::Router {
        axum::Router::new()
            .fallback(handle)
            .with_state(Arc::new(self))
    }
}

/// A Response as aiohttp's `web.Response` gets it from the guard middleware (FileResponse and the
/// streamed ones don't).
fn hardened(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.entry("x-content-type-options")
        .or_insert(HeaderValue::from_static("nosniff"));
    h.entry("referrer-policy")
        .or_insert(HeaderValue::from_static("same-origin"));
    r
}

fn text(status: u16, content_type: &'static str, body: String) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// aiohttp's own answer to an HTTPException (`404: Not Found`), without the hardening.
fn http_error(status: u16, reason: &str, allow: Option<&str>) -> Response {
    let mut r = text(
        status,
        "text/plain; charset=utf-8",
        format!("{status}: {reason}"),
    );
    if let Some(a) = allow
        && let Ok(v) = HeaderValue::from_str(a)
    {
        r.headers_mut().insert(header::ALLOW, v);
    }
    r
}

/// The Host header's name without its port (`[::1]:8765` -> `[::1]`).
fn host_name(raw: &str) -> &str {
    if raw.starts_with('[') {
        return raw.split_once(']').map_or(raw, |(h, _)| &raw[..=h.len()]);
    }
    raw.rsplit_once(':').map_or(raw, |(h, _)| h)
}

async fn handle(State(ui): State<Arc<Ui>>, req: Request) -> Response {
    let raw = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if LOCAL_HOSTS.contains(&ui.host.as_str())
        && !LOCAL_HOSTS.contains(&host_name(&raw))
        && !fusion_mesh::tunnel::is_mesh_address(ui.home.as_deref(), host_name(&raw))
    {
        // (answered before the handler: the middleware's hardening isn't added)
        return text(
            403,
            "text/plain; charset=utf-8",
            "fusion: this server only answers to localhost".into(),
        );
    }
    let path = req.uri().path().to_string();
    if FORWARDED.iter().any(|p| path.starts_with(p)) {
        return forward(&ui, req, &raw).await;
    }
    files(&ui.dist, req).await
}

/// What isn't the API's: the built app's files.
pub async fn files(dist: &Path, req: Request) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return http_error(405, "Method Not Allowed", Some("GET,HEAD"));
    }
    page(dist, req).await
}

/// Sends the request on to the API and its answer back, as they come.
async fn forward(ui: &Ui, req: Request, host: &str) -> Response {
    let (parts, body) = req.into_parts();
    let path_qs = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in &parts.headers {
        if FORWARD.contains(&name.as_str())
            && let Ok(v) = value.to_str()
        {
            headers.push((name.as_str().to_string(), v.to_string()));
        }
    }
    headers.push(("x-forwarded-host".into(), host.to_string()));
    headers.push(("x-forwarded-proto".into(), "http".into()));
    if crate::home_place::PASSED_ON
        .iter()
        .any(|h| parts.headers.contains_key(*h))
    {
        headers.push(("forwarded".into(), "for=unknown".into()));
    }
    let body = match axum::body::to_bytes(body, 80 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return http_error(413, "Request Entity Too Large", None),
    };
    let answer = match &ui.api {
        Api::Http(base) => {
            let mut r = ui
                .client
                .request(parts.method.clone(), format!("{base}{path_qs}"));
            for (k, v) in &headers {
                r = r.header(k, v);
            }
            if !body.is_empty() {
                r = r.body(body);
            }
            match r.send().await {
                Ok(a) => {
                    let status = a.status();
                    let hs = a.headers().clone();
                    Ok((status, hs, Body::from_stream(a.bytes_stream())))
                }
                Err(_) => Err(()),
            }
        }
        #[cfg(unix)]
        Api::Unix(path) => match tokio::net::UnixStream::connect(path).await {
            Ok(stream) => socket_request(stream, &parts.method, &path_qs, &headers, body).await,
            Err(_) => Err(()),
        },
        #[cfg(not(unix))]
        Api::Unix(_) => Err(()),
        #[cfg(windows)]
        Api::Pipe(name) => match pipe_client(name).await {
            Some(stream) => socket_request(stream, &parts.method, &path_qs, &headers, body).await,
            None => Err(()),
        },
        #[cfg(not(windows))]
        Api::Pipe(_) => Err(()),
    };
    let Ok((status, upstream, stream)) = answer else {
        // (its drive isn't connected, or the last of a move is being done: ADR-188)
        if let Some(a) = home_away(&parts.headers) {
            let body = a.to_json().to_string();
            return hardened(text(503, "application/json; charset=utf-8", body));
        }
        let msg = format!(
            "the Fusion API isn't answering at {}: start it with `fusion serve` (or `fusion api`)",
            ui.shown
        );
        let mut d = pycompat::Dict::new();
        d.insert(pycompat::Py::Str("error".into()), pycompat::Py::Str(msg));
        let body = pycompat::json_dumps(&pycompat::Py::Dict(d), true).unwrap_or_default();
        return hardened(text(502, "application/json; charset=utf-8", body));
    };
    let mut out = Response::builder().status(status);
    let mut sse = false;
    for (name, value) in &upstream {
        if BACK.contains(&name.as_str()) {
            if name == header::CONTENT_TYPE
                && value
                    .to_str()
                    .is_ok_and(|v| v.starts_with("text/event-stream"))
            {
                sse = true;
            }
            out = out.header(name, value);
        }
    }
    if sse {
        out = out.header("x-accel-buffering", "no");
    }
    out.body(stream)
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// The API's named pipe, opened (waiting a little while every instance is busy, as a pipe's clients do).
#[cfg(windows)]
async fn pipe_client(name: &str) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_PIPE_BUSY: i32 = 231;
    for _ in 0..100 {
        match ClientOptions::new().open(name) {
            Ok(client) => return Some(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(_) => return None,
        }
    }
    None
}

/// One request to the API over its file socket or named pipe (HTTP/1.1, the answer streamed).
#[cfg(any(unix, windows))]
async fn socket_request<S>(
    stream: S,
    method: &Method,
    path_qs: &str,
    headers: &[(String, String)],
    body: axum::body::Bytes,
) -> Result<(StatusCode, axum::http::HeaderMap, Body), ()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use hyper_util::rt::TokioIo;
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| ())?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut b = axum::http::Request::builder()
        .method(method.clone())
        .uri(path_qs)
        .header(header::HOST, "localhost");
    for (k, v) in headers {
        b = b.header(k.as_str(), v.as_str());
    }
    let request = b.body(Body::from(body)).map_err(|_| ())?;
    let answer = send.send_request(request).await.map_err(|_| ())?;
    let (parts, incoming) = answer.into_parts();
    Ok((parts.status, parts.headers, Body::new(incoming)))
}

/// The app's files; every other path (/, /file/12, /people/Ali, ...) is the app's page.
async fn page(dist: &Path, req: Request) -> Response {
    if !built(dist) {
        if let Some(a) = home_away(req.headers()) {
            return hardened(text(503, "text/html; charset=utf-8", a.page()));
        }
        return hardened(text(
            503,
            "text/html; charset=utf-8",
            MISSING.replace("{dist}", &dist.to_string_lossy()),
        ));
    }
    let method = req.method().as_str().to_string();
    let req_headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let raw_tail = req.uri().path().trim_start_matches('/').to_string();
    let tail = percent_decode(&raw_tail);
    if !tail.is_empty() {
        let root = std::fs::canonicalize(dist).unwrap_or_else(|_| dist.to_path_buf());
        if let Ok(path) = std::fs::canonicalize(dist.join(&tail))
            && path.is_file()
            && path.starts_with(&root)
            && path != root
        {
            let cache = if tail.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ctype = fusion_reads::mime::guess_type(&name)
                .unwrap_or_else(|| "application/octet-stream".into());
            let extra = vec![
                ("Cache-Control".to_string(), cache.to_string()),
                ("Content-Type".to_string(), ctype),
            ];
            return send_file(fusion_reads::fileresponse::plan(
                &path,
                &method,
                &req_headers,
                &extra,
            ))
            .await;
        }
        if tail.starts_with("assets/") {
            return http_error(404, "Not Found", None);
        }
    }
    let extra = vec![
        ("Cache-Control".to_string(), "no-store".to_string()),
        (
            "Content-Type".to_string(),
            "text/html; charset=utf-8".to_string(),
        ),
    ];
    send_file(fusion_reads::fileresponse::plan(
        &dist.join("index.html"),
        &method,
        &req_headers,
        &extra,
    ))
    .await
}

/// aiohttp's match_info: the path's percent-escapes decoded (UTF-8, anything else kept as given).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// A planned file, as aiohttp's FileResponse sends it (403 or 404 when it can't be opened).
async fn send_file(plan: fusion_reads::fileresponse::Plan) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let empty = |status: u16| {
        Response::builder()
            .status(status)
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    };
    let body = match plan.body {
        None => Body::empty(),
        Some((path, offset, count)) => {
            let mut f = match tokio::fs::File::open(&path).await {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return empty(403),
                Err(_) => return empty(404),
            };
            if offset > 0 && f.seek(std::io::SeekFrom::Start(offset)).await.is_err() {
                return empty(404);
            }
            let chunks = futures_util::stream::unfold((f, count), |(mut f, left)| async move {
                if left == 0 {
                    return None;
                }
                let mut buf = vec![0u8; left.min(256 * 1024) as usize];
                match f.read(&mut buf).await {
                    Ok(0) => None,
                    Ok(n) => {
                        buf.truncate(n);
                        Some((
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                            (f, left - n as u64),
                        ))
                    }
                    Err(e) => Some((Err(e), (f, 0))),
                }
            });
            Body::from_stream(chunks)
        }
    };
    let mut b = Response::builder().status(plan.status);
    for (k, v) in &plan.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    b.body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_app_unpacks_once_and_is_served_from_there() {
        let names: Vec<_> = Embedded::iter().collect();
        if names.is_empty() {
            return; // built without the web app
        }
        // a name no earlier run used: a self-hosted runner reuses process ids, and a tree another run
        // left behind (and couldn't remove) made this write fail with "Permission denied"
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let home =
            std::env::temp_dir().join(format!("pytts_ui_unpack_{}_{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = unpack_into(&home, &names, 7);
        assert_eq!(
            dir.as_deref().map_err(String::as_str),
            Ok(home.join("webapp").join("0000000000000007").as_path()),
            "{} built-in files; index.html among them: {}",
            names.len(),
            names.iter().any(|n| n == "index.html")
        );
        let index = home.join("webapp/0000000000000007/index.html");
        assert_eq!(
            std::fs::read(&index).ok(),
            Embedded::get("index.html").map(|f| f.data.to_vec())
        );
        // a second run finds it there and leaves it as it is
        let _ = std::fs::write(&index, b"kept");
        assert!(unpack_into(&home, &names, 7).is_ok());
        assert_eq!(std::fs::read(&index).ok().as_deref(), Some(&b"kept"[..]));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn host_names_without_their_port() {
        assert_eq!(host_name("127.0.0.1:8765"), "127.0.0.1");
        assert_eq!(host_name("localhost"), "localhost");
        assert_eq!(host_name("[::1]:8765"), "[::1]");
        assert_eq!(host_name("[::1]"), "[::1]");
        assert_eq!(host_name("evil.example:80"), "evil.example");
        assert_eq!(host_name(""), "");
    }

    #[test]
    fn escapes_decoded() {
        assert_eq!(percent_decode("assets/a%20b.js"), "assets/a b.js");
        assert_eq!(percent_decode("x%2"), "x%2");
        assert_eq!(percent_decode("%e2%9c%93"), "✓");
        assert_eq!(percent_decode("%ff"), "%ff");
    }
}
