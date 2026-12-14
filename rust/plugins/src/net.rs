//! A WebAssembly node's calls out (P6 part 2): it has no sockets; it asks the host, which calls only the
//! hosts its plugin declares in `permissions.network` (shown before it is used).
//!
//! The module imports two functions from `fusion`:
//! - `http(req_ptr: i32, req_len: i32) -> i32`: the request, JSON (`{"method", "url", "headers": {k: v},
//!   "body"` or `"body_base64"}`); answers the length of the reply it keeps (-1 when the request can't be
//!   read from memory).
//! - `http_read(dst_ptr: i32, cap: i32) -> i32`: copies that reply in (at most `cap` bytes), answers the
//!   bytes copied.
//!
//! The reply is JSON: `{"status", "headers", "body"}` (`body_base64` when it isn't text), or `{"status": 0,
//! "error": "...", "refused": true}` for a host it didn't declare. HTTPS only (plain HTTP only to
//! `localhost` or `127.0.0.1`, when declared); redirects are answered, not followed (the next call is
//! checked again); 30 s and 16 MiB per call, at most 1000 calls per job.
//!
//! Large files move without passing through the module (ADR-041): `"body_file": "/work/<path>"` sends a file
//! of its work folder as the body (streamed, with its length), and `"save_to": "/work/<path>"` streams a 2xx
//! answer's body into a file there (the reply then says `"saved": <bytes>` instead of the body). `body_file` may
//! also name the item's own file, `/input/<name>` (read only), so a node can send it without copying it first. A call that
//! moves a file may take up to 6 hours and 64 GiB. `"body_range": [offset, length]` with `body_file` sends only
//! that part of the file (one part of a multipart upload).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Calls one job may make.
pub const MAX_CALLS: u32 = 1000;
const MAX_BODY: u64 = 16 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);
/// A call that moves a file: its time and size.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(6 * 3600);
const MAX_FILE: u64 = 64 << 30;

/// Whether `host` is one of `allowed` (`example.org`, or `*.example.org` for its subdomains).
pub fn host_allowed(allowed: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    allowed.iter().any(|a| {
        let a = a.trim().to_ascii_lowercase();
        match a.strip_prefix("*.") {
            Some(base) => host.ends_with(&format!(".{base}")),
            None => host == a,
        }
    })
}

#[derive(Deserialize)]
struct Req {
    #[serde(default = "get")]
    method: String,
    url: String,
    #[serde(default)]
    headers: Map<String, Value>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    body_base64: Option<String>,
    #[serde(default)]
    body_file: Option<String>,
    #[serde(default)]
    save_to: Option<String>,
    /// `[offset, length]`: only that part of `body_file`.
    #[serde(default)]
    body_range: Option<[u64; 2]>,
}

/// A module's path (`/work/...`, or relative to its work folder) as a path in `work`; None when it leaves it.
pub fn in_work(work: &Path, guest: &str) -> Option<PathBuf> {
    let rel = guest
        .strip_prefix("/work/")
        .or_else(|| guest.strip_prefix("/work"))
        .unwrap_or(guest)
        .trim_start_matches('/');
    let rel = Path::new(rel);
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(work.join(rel))
}

fn get() -> String {
    "GET".into()
}

fn refused(why: String) -> Value {
    json!({"status": 0, "error": why, "refused": true})
}

/// The host part of an allowed URL, or why it isn't one.
pub fn check_url(allowed: &[String], url: &str) -> Result<(), String> {
    let uri: ureq::http::Uri = url.parse().map_err(|_| format!("`{url}` isn't a URL"))?;
    let host = uri.host().ok_or_else(|| format!("`{url}` names no host"))?;
    let local = matches!(host, "localhost" | "127.0.0.1");
    match uri.scheme_str() {
        Some("https") => {}
        Some("http") if local => {}
        _ => return Err(format!("`{url}`: only https is allowed")),
    }
    if !host_allowed(allowed, host) {
        return Err(format!(
            "`{host}` isn't one of the hosts this plugin declares (permissions.network)"
        ));
    }
    Ok(())
}

/// What a call out is after, as the cost layer prices it (ADR-112): `aws:<service>:<operation>` for AWS's APIs
/// (`aws:s3:PutObject`, `aws:sqs:SendMessage`, `aws:lambda:Invoke`), else `http:<host>`.
pub fn service_of(method: &str, url: &str, headers: &Map<String, Value>) -> String {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return format!("http:{url}");
    };
    let host = uri.host().unwrap_or("").to_ascii_lowercase();
    let Some(base) = host.strip_suffix(".amazonaws.com") else {
        return format!("http:{host}");
    };
    // `sqs.eu-west-1`, `bucket.s3.eu-west-1`, `s3`, `lambda.us-east-1`
    let parts: Vec<&str> = base.split('.').collect();
    let svc = if parts.iter().any(|p| *p == "s3" || p.starts_with("s3-")) {
        "s3".to_string()
    } else {
        parts.first().copied().unwrap_or("aws").to_string()
    };
    let header = |k: &str| {
        headers
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(k))
            .and_then(|(_, v)| v.as_str())
    };
    let query = uri.query().unwrap_or("");
    let has = |k: &str| {
        query
            .split('&')
            .any(|q| q == k || q.starts_with(&format!("{k}=")))
    };
    let path = uri.path();
    let m = method.to_ascii_uppercase();
    let op = if let Some(t) = header("x-amz-target") {
        // `AmazonSQS.SendMessage`, `DynamoDB_20120810.PutItem`, `AWSStepFunctions.StartExecution`
        t.rsplit('.').next().unwrap_or(t).to_string()
    } else if svc == "s3" {
        let key_in_path = parts.len() > 1 && !parts[0].starts_with("s3");
        let has_key = if key_in_path {
            !path.trim_matches('/').is_empty()
        } else {
            path.trim_matches('/').contains('/')
        };
        match m.as_str() {
            "PUT" if has("partNumber") => "UploadPart",
            "PUT" if header("x-amz-copy-source").is_some() => "CopyObject",
            "PUT" if has_key => "PutObject",
            "PUT" => "CreateBucket",
            "POST" if has("uploads") => "CreateMultipartUpload",
            "POST" if has("uploadId") => "CompleteMultipartUpload",
            "POST" if has("delete") => "DeleteObjects",
            "GET" if has_key => "GetObject",
            "GET" => "ListObjectsV2",
            "HEAD" => "HeadObject",
            "DELETE" => "DeleteObject",
            _ => "Other",
        }
        .to_string()
    } else if svc == "lambda" && path.ends_with("/invocations") {
        "Invoke".to_string()
    } else if let Some(a) = query.split('&').find_map(|q| q.strip_prefix("Action=")) {
        a.to_string()
    } else {
        m
    };
    format!("aws:{svc}:{op}")
}

/// What the app asks before a call out and writes after it (ADR-112): the cost layer. `before` answers why not
/// (the call is refused with it) or what to do once the answer's status is known.
pub trait Meter: Send + Sync {
    fn before(&self, plugin: &str, service: &str) -> Result<Box<dyn FnOnce(u16) + Send>, String>;
}

static METER: std::sync::RwLock<Option<std::sync::Arc<dyn Meter>>> = std::sync::RwLock::new(None);

/// Puts the cost layer in front of every plugin's call out (the app does it at start).
pub fn set_meter(m: std::sync::Arc<dyn Meter>) {
    *METER.write().unwrap_or_else(|e| e.into_inner()) = Some(m);
}

/// One call, made for a module whose plugin declares `allowed`; `work` is its work folder (for `body_file`
/// and `save_to`; None refuses them), `input` the folder it sees as `/input` (`body_file` only).
pub fn call(
    allowed: &[String],
    work: Option<&Path>,
    input: Option<&Path>,
    request: &[u8],
) -> Value {
    call_for("", allowed, work, input, request)
}

/// [`call`] for the plugin `plugin`: priced calls are asked for and written down by the cost layer ([`Meter`]).
pub fn call_for(
    plugin: &str,
    allowed: &[String],
    work: Option<&Path>,
    input: Option<&Path>,
    request: &[u8],
) -> Value {
    let req: Req = match serde_json::from_slice(request) {
        Ok(r) => r,
        Err(e) => return json!({"status": 0, "error": format!("the request isn't JSON: {e}")}),
    };
    if let Err(why) = check_url(allowed, &req.url) {
        return refused(why);
    }
    let meter = METER.read().unwrap_or_else(|e| e.into_inner()).clone();
    let done = match meter {
        Some(m) => match m.before(plugin, &service_of(&req.method, &req.url, &req.headers)) {
            Ok(d) => Some(d),
            Err(why) => return json!({"status": 0, "error": why, "refused": true, "cost": true}),
        },
        None => None,
    };
    let out = exchange(req, work, input);
    if let Some(d) = done {
        d(out["status"].as_u64().unwrap_or(0) as u16);
    }
    out
}

fn exchange(req: Req, work: Option<&Path>, input: Option<&Path>) -> Value {
    let file_of = |g: &Option<String>, what: &str| -> Result<Option<PathBuf>, Value> {
        match g {
            None => Ok(None),
            Some(g) => match work.and_then(|w| in_work(w, g)) {
                Some(p) => Ok(Some(p)),
                None => Err(
                    json!({"status": 0, "error": format!("{what}: `{g}` isn't a file in the work folder")}),
                ),
            },
        }
    };
    let from_input = |g: &Option<String>| -> Option<PathBuf> {
        let rel = g.as_deref()?.strip_prefix("/input/")?;
        let p = Path::new(rel);
        let plain = !rel.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
        plain.then(|| input.map(|i| i.join(p))).flatten()
    };
    let body_from = match from_input(&req.body_file) {
        Some(p) => Ok(Some(p)),
        None => file_of(&req.body_file, "body_file"),
    };
    let (body_file, save_to) = match (body_from, file_of(&req.save_to, "save_to")) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    let body = match (&req.body, &req.body_base64) {
        (_, Some(b)) => match base64::engine::general_purpose::STANDARD.decode(b) {
            Ok(v) => Some(v),
            Err(e) => return json!({"status": 0, "error": format!("body_base64: {e}")}),
        },
        (Some(t), None) => Some(t.clone().into_bytes()),
        (None, None) => None,
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(if body_file.is_some() || save_to.is_some() {
            TRANSFER_TIMEOUT
        } else {
            TIMEOUT
        }))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let mut builder = ureq::http::Request::builder()
        .method(req.method.to_uppercase().as_str())
        .uri(&req.url);
    for (k, v) in &req.headers {
        let v = v
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string());
        builder = builder.header(k.as_str(), v);
    }
    let sent = match &body_file {
        Some(p) => {
            let mut f = match std::fs::File::open(p) {
                Ok(f) => f,
                Err(e) => return json!({"status": 0, "error": format!("body_file: {e}")}),
            };
            match req.body_range {
                None => match builder.body(f) {
                    Ok(r) => agent.run(r),
                    Err(e) => return json!({"status": 0, "error": format!("the request: {e}")}),
                },
                Some([offset, length]) => {
                    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
                    if offset.checked_add(length).is_none_or(|end| end > size) {
                        return json!({"status": 0, "error": format!(
                            "body_range: {offset}+{length} is past the file's end ({size} bytes)")});
                    }
                    if let Err(e) = f.seek(SeekFrom::Start(offset)) {
                        return json!({"status": 0, "error": format!("body_file: {e}")});
                    }
                    // the length set here, so the part is sent with it (not chunked: S3 refuses that)
                    let part = ureq::SendBody::from_owned_reader(f.take(length));
                    match builder.header("content-length", length).body(part) {
                        Ok(r) => agent.run(r),
                        Err(e) => return json!({"status": 0, "error": format!("the request: {e}")}),
                    }
                }
            }
        }
        None => match builder.body(body.unwrap_or_default()) {
            Ok(r) => agent.run(r),
            Err(e) => return json!({"status": 0, "error": format!("the request: {e}")}),
        },
    };
    let resp = match sent {
        Ok(r) => r,
        Err(e) => return json!({"status": 0, "error": format!("{}: {e}", req.url)}),
    };
    let status = resp.status().as_u16();
    let headers: Map<String, Value> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.to_string(), Value::String(v.to_str().ok()?.to_string()))))
        .collect();
    if let Some(to) = save_to.filter(|_| (200..300).contains(&status)) {
        return save(
            resp.into_body().into_reader(),
            &to,
            status,
            headers,
            &req.url,
        );
    }
    let mut buf = Vec::new();
    if let Err(e) = resp
        .into_body()
        .into_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut buf)
    {
        return json!({"status": 0, "error": format!("{}: the answer was cut off ({e})", req.url)});
    }
    if buf.len() as u64 > MAX_BODY {
        return json!({"status": 0, "error": format!("{}: the answer is over 16 MiB", req.url)});
    }
    match String::from_utf8(buf) {
        Ok(text) => json!({"status": status, "headers": headers, "body": text}),
        Err(e) => json!({"status": status, "headers": headers,
                         "body_base64": base64::engine::general_purpose::STANDARD.encode(e.into_bytes())}),
    }
}

/// An answer's body streamed into `to` (through `<to>.part`, so a cut-off answer leaves nothing behind).
fn save(body: impl Read, to: &Path, status: u16, headers: Map<String, Value>, url: &str) -> Value {
    let part = to.with_extension("part");
    let wrote = (|| -> std::io::Result<u64> {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut f = std::fs::File::create(&part)?;
        let n = std::io::copy(&mut body.take(MAX_FILE + 1), &mut f)?;
        f.sync_all()?;
        Ok(n)
    })();
    let done = match wrote {
        Ok(n) if n > MAX_FILE => Err(format!("{url}: the answer is over 64 GiB")),
        Ok(n) => std::fs::rename(&part, to)
            .map(|()| n)
            .map_err(|e| format!("save_to: {e}")),
        Err(e) => Err(format!("{url}: the answer was cut off ({e})")),
    };
    match done {
        Ok(n) => json!({"status": status, "headers": headers, "saved": n}),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            json!({"status": 0, "error": e})
        }
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
            .collect()
    }

    #[test]
    fn calls_out_are_named_for_the_cost_layer() {
        let none = Map::new();
        assert_eq!(
            service_of("PUT", "https://b.s3.eu-west-1.amazonaws.com/a/b.tar", &none),
            "aws:s3:PutObject"
        );
        assert_eq!(
            service_of(
                "PUT",
                "https://s3.eu-west-1.amazonaws.com/bucket/key?partNumber=2&uploadId=x",
                &none
            ),
            "aws:s3:UploadPart"
        );
        assert_eq!(
            service_of("GET", "https://b.s3.amazonaws.com/?list-type=2", &none),
            "aws:s3:ListObjectsV2"
        );
        assert_eq!(
            service_of(
                "POST",
                "https://sqs.us-east-1.amazonaws.com/",
                &h(&[("X-Amz-Target", "AmazonSQS.SendMessage")])
            ),
            "aws:sqs:SendMessage"
        );
        assert_eq!(
            service_of(
                "POST",
                "https://lambda.us-east-1.amazonaws.com/2015-03-31/functions/f/invocations",
                &none
            ),
            "aws:lambda:Invoke"
        );
        assert_eq!(
            service_of("POST", "https://api.deepgram.com/v1/listen", &none),
            "http:api.deepgram.com"
        );
    }
}
