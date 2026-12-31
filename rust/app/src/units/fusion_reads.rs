//! Glue from the front door to `fusion-reads` (units 3 and 4): the original's guard first, then the
//! request read as aiohttp hands it to the handlers (path parameters, `request.query`, the body),
//! the handler run off the async threads (it waits on SQLite), and its reply or the status the
//! original's middleware gives its exception.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use fusion_reads::api::{self, Api, Reply};

use crate::guard::Guard;

struct Unit {
    api: Arc<Api>,
    guard: Guard,
    /// What the units publish, to every open `/api/events` stream.
    events: tokio::sync::broadcast::Sender<String>,
}

static UNIT: OnceLock<Unit> = OnceLock::new();

/// Where the catalogue and settings are, and the guard: worked out at the first request.
fn unit() -> &'static Unit {
    UNIT.get_or_init(|| {
        let place = crate::place::get();
        let api = api::shared(place.env.clone(), place.config.clone(), place.db.clone());
        let guard = Guard::new(&place.host, &api::home(&api));
        let (events, _) = tokio::sync::broadcast::channel::<String>(500);
        let tx = events.clone();
        api.set_bus(Box::new(move |text| {
            let _ = tx.send(text);
        }));
        Unit { api, guard, events }
    })
}

fn hop_by_hop(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
    )
}

/// Ends every open `/api/events` stream: the server is stopping (a restart, a switch of namespace), and an open
/// page's stream would otherwise hold the graceful shutdown open for as long as the page stays open.
static STOPPING: std::sync::LazyLock<tokio_util::sync::CancellationToken> =
    std::sync::LazyLock::new(tokio_util::sync::CancellationToken::new);

pub fn stop_streams() {
    STOPPING.cancel();
}

/// Whether a window (or a phone) has Fusion open: its event stream is.
pub fn someone_listens() -> bool {
    UNIT.get().is_some_and(|u| u.events.receiver_count() > 0)
}

/// What the units publish, as `/api/events` sends it; None before the unit runs.
pub fn published() -> Option<tokio::sync::broadcast::Receiver<String>> {
    UNIT.get().map(|u| u.events.subscribe())
}

/// `/api/events` without the original: hello, then what the units publish, a keep-alive every 20 s.
fn own_events(unit: &'static Unit) -> Response {
    let mut published = unit.events.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(64);
    tokio::spawn(async move {
        let hello = format!(
            "data: {{\"type\": \"hello\", \"version\": \"{}\"}}\n\n",
            fusion_config::VERSION
        );
        if tx.send(Ok(hello.into_bytes().into())).await.is_err() {
            return;
        }
        loop {
            let next = tokio::select! {
                () = STOPPING.cancelled() => return,
                n = tokio::time::timeout(std::time::Duration::from_secs(20), published.recv()) => n,
            };
            let frame = match next {
                Ok(Ok(text)) => format!("data: {text}\n\n"),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return,
                Err(_) => ": keep-alive\n\n".to_string(),
            };
            if tx.send(Ok(frame.into_bytes().into())).await.is_err() {
                return;
            }
        }
    });
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(body))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// `/api/events`: the original's stream, with the events the units publish put between its
/// frames (`data: {...}` and a blank line each, as the original writes them).
async fn events(unit: &'static Unit, req: Request) -> Response {
    use futures_util::StreamExt;
    if let Err(r) = unit.guard.check(req.method(), req.headers()) {
        return r.into_response();
    }
    let Some(base) = crate::place::original() else {
        return own_events(unit);
    };
    let client = match reqwest::Client::builder().no_proxy().build() {
        Ok(c) => c,
        Err(e) => return reply(api::fail(&format!("front door: {e}"), 502)),
    };
    let target = req
        .uri()
        .path_and_query()
        .map_or("/api/events", |p| p.as_str())
        .to_string();
    let mut upstream = client.get(format!("{base}{target}"));
    for (name, value) in req.headers() {
        if !hop_by_hop(name.as_str()) {
            upstream = upstream.header(name, value);
        }
    }
    let answer = match upstream.send().await {
        Ok(a) => a,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("front door: the original did not answer: {e}"),
            )
                .into_response();
        }
    };
    let mut response = Response::builder().status(answer.status());
    for (name, value) in answer.headers() {
        if !hop_by_hop(name.as_str()) {
            response = response.header(name, value);
        }
    }
    if !answer.status().is_success() {
        return response
            .body(Body::from_stream(answer.bytes_stream()))
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }
    let mut published = unit.events.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(64);
    tokio::spawn(async move {
        let mut frames = answer.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        loop {
            tokio::select! {
                () = STOPPING.cancelled() => return,
                chunk = frames.next() => {
                    let Some(Ok(chunk)) = chunk else { return };
                    buf.extend_from_slice(&chunk);
                    while let Some(end) = buf.windows(2).position(|w| w == b"\n\n") {
                        let frame: Vec<u8> = buf.drain(..end + 2).collect();
                        if tx.send(Ok(frame.into())).await.is_err() {
                            return;
                        }
                    }
                }
                ev = published.recv() => match ev {
                    Ok(text) => {
                        let frame = format!("data: {text}\n\n");
                        if tx.send(Ok(frame.into_bytes().into())).await.is_err() {
                            return;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    });
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    response
        .body(Body::from_stream(body))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// aiohttp's `client_max_size` (4 MiB): a bigger body is refused.
const MAX_BODY: usize = 4 * 1024 * 1024;

fn reply(r: Reply) -> Response {
    let status = StatusCode::from_u16(r.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = Response::builder().status(status);
    if let Ok(v) = HeaderValue::from_str(&r.content_type()) {
        response = response.header(header::CONTENT_TYPE, v);
    }
    for (k, v) in r.headers() {
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            response = response.header(k, v);
        }
    }
    response
        .body(Body::from(r.bytes()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// A URL path's %XX escapes decoded (aiohttp's `request.path`); bad escapes stay as they are.
fn percent_decode(p: &str) -> String {
    let b = p.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn with_headers(status: u16, headers: &[(String, String)], body: Body) -> Response {
    let mut response = Response::builder().status(status);
    for (k, v) in headers {
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            response = response.header(k, v);
        }
    }
    response
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// An upstream GET streamed through: its status and the `keep` headers, then `extra`.
async fn proxy(
    url: &str,
    forward: &[(String, String)],
    keep: &[String],
    extra: &[(String, String)],
) -> Response {
    let client = reqwest::Client::new();
    let mut req = client.get(url);
    for (k, v) in forward {
        req = req.header(k.as_str(), v.as_str());
    }
    let up = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return reply(api::fail(
                &format!("ClientConnectorError: {e} (the details are in System > Logs > api.log)"),
                500,
            ));
        }
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    for k in keep {
        if let Some(v) = up.headers().get(k.as_str()).and_then(|v| v.to_str().ok()) {
            headers.push((k.clone(), v.to_string()));
        }
    }
    headers.extend(extra.iter().cloned());
    let status = up.status().as_u16();
    with_headers(status, &headers, Body::from_stream(up.bytes_stream()))
}

/// A program's output as the body (started now; stopped when the client goes).
async fn command(
    argv: &[String],
    env: &[(String, String)],
    extra: &[(String, String)],
) -> Response {
    use tokio::io::AsyncReadExt;
    let Some((program, args)) = argv.split_first() else {
        return reply(api::fail("nothing to run", 500));
    };
    let child = tokio::process::Command::new(program)
        .args(args)
        .env("PATH", fusion_reads::tools::path())
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            return reply(api::fail(
                &format!("FileNotFoundError: {e} (the details are in System > Logs > api.log)"),
                500,
            ));
        }
    };
    let Some(out) = child.stdout.take() else {
        return reply(api::fail("no output", 500));
    };
    let chunks = futures_util::stream::unfold((out, child), |(mut out, child)| async move {
        let mut buf = vec![0u8; 256 * 1024];
        match out.read(&mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                    (out, child),
                ))
            }
        }
    });
    with_headers(200, extra, Body::from_stream(chunks))
}

/// A body a unit's thread writes as it goes (server-sent events): each chunk sent when it comes;
/// the response ends when the thread stops (or the browser goes, which stops the thread).
fn stream(
    extra: &[(String, String)],
    rx: &std::sync::Arc<std::sync::Mutex<Option<std::sync::mpsc::Receiver<Vec<u8>>>>>,
) -> Response {
    let Some(rx) = rx.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return reply(api::fail("nothing to send", 500));
    };
    let (tx, out) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    tokio::task::spawn_blocking(move || {
        while let Ok(chunk) = rx.recv() {
            if tx.blocking_send(chunk).is_err() {
                break; // the browser went away: dropping rx tells the writer
            }
        }
    });
    let chunks = futures_util::stream::unfold(out, |mut out| async move {
        out.recv()
            .await
            .map(|b| (Ok::<_, std::io::Error>(axum::body::Bytes::from(b)), out))
    });
    with_headers(200, extra, Body::from_stream(chunks))
}

/// A file as aiohttp's FileResponse sends it: opened first (403 or 404 when it can't be), then
/// the planned bytes in 256 KiB reads.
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
        // (a locked file's blocks are opened as they're sent)
        Some((path, offset, count)) if fusion_crypt::door::has_key() => {
            let open = tokio::task::spawn_blocking(move || {
                use std::io::Seek as _;
                let mut c = fusion_crypt::door::open(&path).or_else(|e| {
                    // (somebody's own locked file is sent as it is)
                    if e.kind() == std::io::ErrorKind::InvalidData {
                        std::fs::File::open(&path).map(fusion_crypt::door::Contents::Plain)
                    } else {
                        Err(e)
                    }
                })?;
                c.seek(std::io::SeekFrom::Start(offset))?;
                Ok::<_, std::io::Error>(c)
            });
            let c = match open.await {
                Ok(Ok(c)) => c,
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    return empty(403);
                }
                _ => return empty(404),
            };
            let chunks = futures_util::stream::unfold((c, count), |(mut c, left)| async move {
                if left == 0 {
                    return None;
                }
                let read = tokio::task::spawn_blocking(move || {
                    use std::io::Read as _;
                    let mut buf = Vec::new();
                    let got = (&mut c).take(left.min(256 * 1024)).read_to_end(&mut buf);
                    (got.map(|_| buf), c)
                });
                match read.await {
                    Ok((Ok(buf), _)) if buf.is_empty() => None,
                    Ok((Ok(buf), c)) => {
                        let left = left - buf.len() as u64;
                        Some((Ok(axum::body::Bytes::from(buf)), (c, left)))
                    }
                    Ok((Err(e), c)) => Some((Err(e), (c, 0))),
                    Err(_) => None,
                }
            });
            Body::from_stream(chunks)
        }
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
    let mut response = Response::builder().status(plan.status);
    for (k, v) in &plan.headers {
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            response = response.header(k, v);
        }
    }
    response
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// `route` is the route as wired (`GET /users/{id}`, or `*`), `params` its path parameters.
pub async fn handle(route: &str, params: HashMap<String, String>, req: Request) -> Response {
    let unit = unit();
    if route == "GET /api/events" {
        return events(unit, req).await;
    }
    if let Err(r) = unit
        .guard
        .check_at(req.method(), req.headers(), req.uri().path())
    {
        return r.into_response();
    }
    // the original's own routes while it runs: passed on as they come (an upload isn't read into memory here)
    if fusion_server::ROUTES.contains(&route)
        && !crate::original::standalone()
        && let Some(o) = crate::original::global()
    {
        return crate::original::proxy(axum::extract::State(o), req).await;
    }
    if route == "POST /api/storage/upload" {
        return upload(unit, req).await; // (the original, while it runs, had it above)
    }
    let (parts, body) = req.into_parts();
    let (saved_method, saved_uri, saved_headers) = (
        parts.method.clone(),
        parts.uri.clone(),
        parts.headers.clone(),
    );
    // pages and attachments are read past aiohttp's limit (meta_api's _read): their handlers say
    // when they're too big
    let limit = match route {
        "PUT /api/pages/{target}" => fusion_reads::pages::MAX_STATE * 2 + 1,
        "PUT /api/page-blobs/{key}" => fusion_reads::pages::MAX_BLOB + 1,
        // an email being written, pictures in it too, and a file that goes with it
        "PUT /api/mail/drafts/{id}" => 9 * 1024 * 1024 + 1,
        "POST /api/mail/drafts/{id}/files" => 32 * 1024 * 1024 + 1,
        // a whole phone's contacts, pictures and all, and one contact's picture
        "POST /api/contacts/import" => fusion_contacts::api::MOST_FILE + 1,
        "PUT /api/contacts/{id}/photo" => fusion_contacts::api::MOST_PHOTO + 1,
        // something copied, for the clipboard history
        "POST /api/clips" => fusion_clips::MAX_BYTES + 1,
        // a spoken question (16 kHz mono WAV, up to 8 minutes)
        "POST /api/voice/transcribe"
        | "POST /api/voice/hear"
        | "POST /api/voice/language"
        | "POST /api/voice/mine/agree"
        | "POST /api/voice/mine" => crate::voice::MAX_BODY + 1,
        // a function's or a layer's .zip (Lambda takes 50 MB zipped; room for more), an invocation's event (6 MB)
        "PUT /api/functions/{name}/code" | "PUT /api/function-layers/{name}/content" => {
            256 * 1024 * 1024 + 1
        }
        "POST /2015-03-31/functions/{name}/invocations" => 6 * 1024 * 1024 + 1,
        _ => MAX_BODY,
    };
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(b) => b,
        Err(_) if limit != MAX_BODY => {
            return reply(api::fail(
                &format!("too big: at most {} MB", (limit - 1) / (1024 * 1024)),
                400,
            ));
        }
        Err(_) => {
            return reply(api::fail(
                &format!("Maximum request body size {MAX_BODY} exceeded"),
                413,
            ));
        }
    };
    let query: Vec<(String, String)> = parts
        .uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default();
    let headers: Vec<(String, String)> = parts
        .headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    let method = parts.method.to_string();
    let path_qs = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_string(), ToString::to_string);
    let path = percent_decode(parts.uri.path());
    let started = std::time::Instant::now();
    let original_body = bytes.clone();
    let request = api::Request {
        method: method.clone(),
        params,
        query,
        headers: headers.clone(),
        body: bytes.to_vec(),
        scheme: "http".into(),
    };
    let api = unit.api.clone();
    let route = route.to_string();
    let who = method.clone();
    let done = tokio::task::spawn_blocking(move || {
        let r = api::handle(&api, &route, &request);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let outcome = r.as_ref().map(Reply::status).map_err(Clone::clone);
        api::log_outcome(&who, &path, &path_qs, &outcome, ms);
        match r {
            Ok(r) => r,
            Err(e) => api::failure(&e, &api.db_path()),
        }
    })
    .await;
    match done {
        Ok(Reply::File {
            path,
            headers: extra,
        }) => {
            send_file(fusion_reads::fileresponse::plan(
                &path, &method, &headers, &extra,
            ))
            .await
        }
        Ok(Reply::Proxy {
            url,
            forward,
            keep,
            headers: extra,
        }) => proxy(&url, &forward, &keep, &extra).await,
        Ok(Reply::Command {
            argv,
            env,
            headers: extra,
        }) => command(&argv, &env, &extra).await,
        Ok(Reply::Stream { headers: extra, rx }) => stream(&extra, &rx),
        Ok(Reply::Original) => {
            let Some(o) = crate::original::global() else {
                return reply(api::fail("the original isn't running", 502));
            };
            let mut back = Request::new(Body::from(original_body));
            *back.method_mut() = saved_method;
            *back.uri_mut() = saved_uri;
            *back.headers_mut() = saved_headers;
            crate::original::proxy(axum::extract::State(o), back).await
        }
        Ok(r) => reply(r),
        Err(e) => reply(api::fail(
            &format!("{e} (the details are in System > Logs > api.log)"),
            500,
        )),
    }
}

/// POST /api/storage/upload without the original: the body handed to the upload a piece at a time as it arrives
/// (never read whole, as aiohttp's multipart reader reads it), each file streamed on to rclone rcat.
async fn upload(unit: &Unit, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let query: Vec<(String, String)> = parts
        .uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default();
    let place = query
        .iter()
        .find(|(k, _)| k == "path")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let ctype = parts
        .headers
        .get(header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let method = parts.method.to_string();
    let path = percent_decode(parts.uri.path());
    let path_qs = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_string(), ToString::to_string);
    let mut reader = Chunks::of(body);
    let api = unit.api.clone();
    let started = std::time::Instant::now();
    let done = tokio::task::spawn_blocking(move || {
        let r = (|| -> fusion_config::Result<Reply> {
            let cfg = api.cfg()?;
            let home = fusion_reads::api::home(&api);
            let c = fusion_reads::storage::Ctx {
                cfg: &cfg,
                env: &api.env,
                home: &home,
            };
            fusion_stores::storage_api::upload_from(&c, &place, ctype.as_deref(), &mut reader)
                .map(|d| Reply::ok(pycompat::Py::Dict(d)))
        })();
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let outcome = r.as_ref().map(Reply::status).map_err(Clone::clone);
        api::log_outcome(&method, &path, &path_qs, &outcome, ms);
        match r {
            Ok(r) => r,
            Err(e) => api::failure(&e, &api.db_path()),
        }
    })
    .await;
    match done {
        Ok(r) => reply(r),
        Err(e) => reply(api::fail(
            &format!("{e} (the details are in System > Logs > api.log)"),
            500,
        )),
    }
}

/// The request's body as a reader for a blocking thread: its pieces as the connection brings them.
pub struct Chunks {
    rx: tokio::sync::mpsc::Receiver<std::io::Result<axum::body::Bytes>>,
    cur: axum::body::Bytes,
}

impl Chunks {
    pub fn of(body: Body) -> Chunks {
        use futures_util::StreamExt;
        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<axum::body::Bytes>>(8);
        tokio::spawn(async move {
            let mut s = body.into_data_stream();
            while let Some(chunk) = s.next().await {
                let item = chunk.map_err(|e| std::io::Error::other(e.to_string()));
                let failed = item.is_err();
                if tx.send(item).await.is_err() || failed {
                    break;
                }
            }
        });
        Chunks {
            rx,
            cur: axum::body::Bytes::new(),
        }
    }
}

impl std::io::Read for Chunks {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.cur.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(b)) => self.cur = b,
                Some(Err(e)) => return Err(e),
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.cur.len());
        out[..n].copy_from_slice(&self.cur[..n]);
        self.cur = self.cur.slice(n..);
        Ok(n)
    }
}
