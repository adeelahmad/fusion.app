//! The invoke address (ADR-128): Lambda's own Invoke API, `POST /2015-03-31/functions/{name}/invocations`, so a
//! program elsewhere calls a function here as it calls one on AWS: an AWS SDK or `aws lambda invoke` with
//! `--endpoint-url` pointed at Fusion, or plain HTTP.
//!
//! - **Private routes only** (ADR-100): the request must name this machine at a loopback, private (RFC 1918,
//!   100.64/10, link-local, ULA) or mesh address, and must not have come through a tunnel or proxy (no
//!   `X-Forwarded-For`, `Forwarded`, `X-Real-IP`, `CF-Connecting-IP`, `CF-Ray`). A public name or address is refused.
//! - **Its own keys**, never the web app's sign-in: an invoke key is an access key id (`FKIA…`) and a secret, kept
//!   in `<home>/functions/.keys.json` (readable by the owner only). A request is signed with them as AWS signs one
//!   (Signature Version 4, service `lambda`, any region), so the SDKs work unchanged; or it carries
//!   `Authorization: Bearer <secret>`. A key may be limited to some functions. With no keys the address is off.
//! - **Lambda's answers:** the handler's result with 200; a handler's error with 200 and `X-Amz-Function-Error:
//!   Unhandled` (Lambda's error body); `X-Amz-Log-Type: Tail` gives the last 4 KB of its output in
//!   `X-Amz-Log-Result`; `X-Amz-Invocation-Type: Event` answers 202 and runs it in the background (a failure up to
//!   twice more, as Lambda does), `DryRun` 204.
//!   Refusals carry `x-amzn-ErrorType` (`ResourceNotFoundException`, `AccessDeniedException`, …).

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::{FnError, Invoked, NOT_FOUND, SERVICE};

/// The path's prefix and suffix around the function's name.
pub const PREFIX: &str = "/2015-03-31/functions/";
pub const SUFFIX: &str = "/invocations";
/// How far a signed request's time may be from this machine's (AWS's own window).
pub const SKEW_S: i64 = 15 * 60;
/// The most of a function's output sent back in `X-Amz-Log-Result` (Lambda's).
pub const LOG_TAIL: usize = 4096;
/// Headers a tunnel or proxy adds: a request with any of them didn't come straight over a private route.
pub const PROXIED: [&str; 5] = [
    "x-forwarded-for",
    "forwarded",
    "x-real-ip",
    "cf-connecting-ip",
    "cf-ray",
];

/// Whether `path` is the invoke address's.
pub fn is_invoke_path(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .and_then(|r| r.strip_suffix(SUFFIX))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// One invoke key.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    /// The access key id (`FKIA` and 16 more letters and digits).
    pub id: String,
    /// The secret access key (40 characters). Shown once, when it's made.
    pub secret: String,
    /// For people: who or what uses it.
    pub label: String,
    /// The functions it may call; empty: every one.
    pub functions: Vec<String>,
    /// When it was made (seconds since 1970).
    pub created: u64,
}

impl Key {
    /// Whether it may call `function`.
    pub fn allows(&self, function: &str) -> bool {
        self.functions.is_empty() || self.functions.iter().any(|f| f == function)
    }

    /// The key without its secret (for lists).
    pub fn shown(&self) -> Value {
        json!({"id": self.id, "label": self.label, "functions": self.functions, "created": self.created})
    }
}

/// `<home>/functions/.keys.json`.
pub fn keys_file(home: &Path) -> PathBuf {
    crate::store::root(home).join(".keys.json")
}

/// The invoke keys.
pub fn keys(home: &Path) -> Vec<Key> {
    std::fs::read(keys_file(home))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_keys(home: &Path, keys: &[Key]) -> Result<(), String> {
    let p = keys_file(home);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = p.with_extension("json.new");
    let body = serde_json::to_string_pretty(keys).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body + "\n").map_err(|e| format!("{}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))
}

const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const SECRET_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn random_text(len: usize, from: &[u8]) -> Result<String, String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| format!("no random numbers on this machine: {e}"))?;
    // (both alphabets divide 256 evenly enough: 36 is used for ids, where bias doesn't matter; 64 is exact)
    Ok(buf
        .iter()
        .map(|b| char::from(from[usize::from(*b) % from.len()]))
        .collect())
}

/// Makes a key (its secret is in the answer; lists never show it again).
pub fn add_key(home: &Path, label: &str, functions: &[String], now: u64) -> Result<Key, String> {
    for f in functions {
        crate::store::check_name(f)?;
    }
    let key = Key {
        id: format!("FKIA{}", random_text(16, ALNUM)?),
        secret: random_text(40, SECRET_CHARS)?,
        label: label.trim().to_string(),
        functions: functions.to_vec(),
        created: now,
    };
    let mut all = keys(home);
    all.push(key.clone());
    write_keys(home, &all)?;
    Ok(key)
}

/// Removes a key; calls signed with it are refused from now on.
pub fn remove_key(home: &Path, id: &str) -> Result<(), String> {
    let mut all = keys(home);
    let before = all.len();
    all.retain(|k| k.id != id);
    if all.len() == before {
        return Err(format!("there's no invoke key {id}"));
    }
    write_keys(home, &all)
}

/// An answer as Lambda's API gives it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    /// A refusal: `x-amzn-ErrorType` and `{"Type": "User", "message": …}`.
    pub fn refuse(status: u16, error_type: &str, message: &str) -> Answer {
        let kind = if status >= 500 { "Service" } else { "User" };
        Answer {
            status,
            headers: vec![
                ("x-amzn-ErrorType".into(), error_type.into()),
                ("Content-Type".into(), "application/json".into()),
            ],
            body: serde_json::to_vec(&json!({"Type": kind, "message": message}))
                .unwrap_or_default(),
        }
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The Host header's name without its port (an IPv6 address without its brackets).
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    host.rsplit_once(':').map_or(host, |(h, _)| h)
}

/// Whether the request came over a private route (ADR-100): this machine named at a loopback, private or mesh
/// address, and no tunnel or proxy in between. `on_mesh` says whether a host is this machine's mesh address.
pub fn private_route(
    headers: &[(String, String)],
    on_mesh: impl Fn(&str) -> bool,
) -> Result<(), String> {
    if let Some(h) = PROXIED.iter().find(|h| header(headers, h).is_some()) {
        return Err(format!(
            "the invoke address answers only on private routes, and this request came through a proxy or tunnel ({h})"
        ));
    }
    let host = host_name(header(headers, "host").unwrap_or_default().trim());
    if host.eq_ignore_ascii_case("localhost") || on_mesh(host) {
        return Ok(());
    }
    match host.parse::<IpAddr>() {
        Ok(ip) if fusion_sandbox::route::private(ip) => Ok(()),
        _ => Err(format!(
            "the invoke address answers only at this machine's loopback, private or mesh address, not \"{host}\""
        )),
    }
}

// ---- Signature Version 4, checked ----

fn sha256_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// AWS's URI encoding: everything but `A-Za-z0-9-_.~` as `%XX`.
fn uri_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `20261215T044257Z` as seconds since 1970.
fn amz_time(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() != 16 || b[8] != b'T' || b[15] != b'Z' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(4..6)?, n(6..8)?);
    Some(days * 86_400 + n(9..11)? * 3600 + n(11..13)? * 60 + n(13..15)?)
}

/// What a request is, for its signature.
pub struct Signed<'a> {
    pub method: &'a str,
    /// The path as it was sent (still percent-encoded).
    pub raw_path: &'a str,
    /// The query's pairs, decoded.
    pub query: &'a [(String, String)],
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

/// The key a request is signed (or carries a Bearer secret) with, or why it's refused: `(status, errorType,
/// message)`.
pub fn authenticate(
    home: &Path,
    req: &Signed<'_>,
    now: i64,
) -> Result<Key, (u16, &'static str, String)> {
    let all = keys(home);
    if all.is_empty() {
        return Err((
            403,
            "AccessDeniedException",
            "the invoke address is off: make an invoke key under Workflows › Functions (or `fusion functions keys add`)"
                .into(),
        ));
    }
    let auth = header(req.headers, "authorization")
        .unwrap_or_default()
        .trim();
    if let Some(secret) = auth.strip_prefix("Bearer ") {
        let secret = secret.trim();
        return all
            .into_iter()
            .find(|k| same(k.secret.as_bytes(), secret.as_bytes()))
            .ok_or((
                403,
                "UnrecognizedClientException",
                "the invoke key's secret isn't one Fusion knows".into(),
            ));
    }
    let Some(fields) = auth.strip_prefix("AWS4-HMAC-SHA256") else {
        return Err((
            403,
            "MissingAuthenticationTokenException",
            "sign the request with an invoke key (Signature Version 4), or send Authorization: Bearer <secret>"
                .into(),
        ));
    };
    let field = |name: &str| {
        fields
            .split(',')
            .map(str::trim)
            .find_map(|f| f.strip_prefix(name).and_then(|v| v.strip_prefix('=')))
            .unwrap_or_default()
    };
    let (credential, signed_names, signature) = (
        field("Credential"),
        field("SignedHeaders"),
        field("Signature"),
    );
    let mut cred = credential.split('/');
    let (id, date, region, service, term) = (
        cred.next().unwrap_or_default(),
        cred.next().unwrap_or_default(),
        cred.next().unwrap_or_default(),
        cred.next().unwrap_or_default(),
        cred.next().unwrap_or_default(),
    );
    let bad = |m: &str| (403, "InvalidSignatureException", m.to_string());
    if service != "lambda" || term != "aws4_request" || date.len() != 8 {
        return Err(bad(
            "the request's credential isn't for Lambda (…/<date>/<region>/lambda/aws4_request)",
        ));
    }
    let Some(key) = all.into_iter().find(|k| k.id == id) else {
        return Err((
            403,
            "UnrecognizedClientException",
            format!("the invoke key {id} isn't one Fusion knows"),
        ));
    };
    let amz_date = header(req.headers, "x-amz-date").unwrap_or_default();
    let Some(t) = amz_time(amz_date) else {
        return Err(bad("the request has no X-Amz-Date"));
    };
    if (t - now).abs() > SKEW_S || !amz_date.starts_with(date) {
        return Err(bad(
            "the request's time is more than 15 minutes from this machine's: check both clocks",
        ));
    }
    let names: Vec<&str> = signed_names.split(';').filter(|n| !n.is_empty()).collect();
    if !names.contains(&"host") {
        return Err(bad("the signature must cover the Host header"));
    }
    let mut canonical_headers = String::new();
    for n in &names {
        let v = header(req.headers, n).unwrap_or_default();
        let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
        canonical_headers.push_str(&format!("{n}:{v}\n"));
    }
    let mut q: Vec<(String, String)> = req
        .query
        .iter()
        .map(|(k, v)| (uri_encode(k), uri_encode(v)))
        .collect();
    q.sort();
    let query = q
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let payload = sha256_hex(req.body);
    let sent_hash = header(req.headers, "x-amz-content-sha256");
    if let Some(h) = sent_hash
        && h != payload
        && h != "UNSIGNED-PAYLOAD"
    {
        return Err(bad("the body isn't the one that was signed"));
    }
    let payload = sent_hash
        .filter(|h| *h == "UNSIGNED-PAYLOAD")
        .unwrap_or(&payload);
    let k_date = hmac(format!("AWS4{}", key.secret).as_bytes(), date.as_bytes());
    let k_region = hmac(&k_date, region.as_bytes());
    let k_service = hmac(&k_region, service.as_bytes());
    let k_signing = hmac(&k_service, b"aws4_request");
    // AWS's SDKs encode the path's segments once more for every service but S3; accept either
    let segments: Vec<String> = req.raw_path.split('/').map(percent_decode).collect();
    let twice = segments
        .iter()
        .map(|s| uri_encode(&uri_encode(s)))
        .collect::<Vec<_>>()
        .join("/");
    let once = segments
        .iter()
        .map(|s| uri_encode(s))
        .collect::<Vec<_>>()
        .join("/");
    for path in [twice, once] {
        let canonical = format!(
            "{}\n{path}\n{query}\n{canonical_headers}\n{signed_names}\n{payload}",
            req.method
        );
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{date}/{region}/{service}/aws4_request\n{}",
            sha256_hex(canonical.as_bytes())
        );
        if same(
            hex(&hmac(&k_signing, to_sign.as_bytes())).as_bytes(),
            signature.as_bytes(),
        ) {
            return Ok(key);
        }
    }
    Err(bad(
        "the request's signature doesn't match: check the invoke key's secret",
    ))
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn base64(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(T[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The last `LOG_TAIL` bytes of `logs`, on a character boundary.
fn tail(logs: &str) -> &str {
    let mut i = logs.len().saturating_sub(LOG_TAIL);
    while !logs.is_char_boundary(i) {
        i += 1;
    }
    &logs[i..]
}

/// How to run the function once the request is let in.
pub enum Run {
    /// Wait for it (`RequestResponse`).
    Now,
    /// Start it and answer 202 (`Event`).
    Later,
    /// Only check it could be called (`DryRun`): 204.
    DryRun,
}

/// The invocation type from `X-Amz-Invocation-Type`.
pub fn run_of(headers: &[(String, String)]) -> Result<Run, String> {
    match header(headers, "x-amz-invocation-type").map(str::trim) {
        None | Some("" | "RequestResponse") => Ok(Run::Now),
        Some("Event") => Ok(Run::Later),
        Some("DryRun") => Ok(Run::DryRun),
        Some(other) => Err(format!(
            "X-Amz-Invocation-Type is RequestResponse, Event or DryRun, not {other}"
        )),
    }
}

/// Lambda's answer for a finished invocation.
pub fn finished(r: Result<Invoked, FnError>, want_tail: bool) -> Answer {
    let mut headers = vec![
        ("X-Amz-Executed-Version".into(), "$LATEST".into()),
        ("Content-Type".into(), "application/json".into()),
    ];
    let logs = match &r {
        Ok(d) => d.logs.clone(),
        Err(e) => e.logs.clone(),
    };
    if want_tail {
        headers.push(("X-Amz-Log-Result".into(), base64(tail(&logs).as_bytes())));
    }
    match r {
        Ok(d) => Answer {
            status: 200,
            headers,
            body: serde_json::to_vec(&d.result).unwrap_or_default(),
        },
        Err(e) if e.error_type == NOT_FOUND => {
            Answer::refuse(404, "ResourceNotFoundException", &e.error_message)
        }
        Err(e) if e.error_type == SERVICE => {
            let mut a = Answer::refuse(500, "ServiceException", &e.error_message);
            a.headers
                .extend(headers.into_iter().filter(|(k, _)| k == "X-Amz-Log-Result"));
            a
        }
        Err(e) => {
            headers.push(("X-Amz-Function-Error".into(), "Unhandled".into()));
            Answer {
                status: 200,
                headers,
                body: serde_json::to_vec(&e.to_lambda()).unwrap_or_default(),
            }
        }
    }
}

/// Answers one call of the invoke address: the route checked, the key checked, then the function run (on the
/// functions' own runtime; this thread waits). `on_mesh` says whether a host is this machine's mesh address.
pub fn answer(
    home: &Path,
    given_name: &str,
    req: &Signed<'_>,
    now: i64,
    on_mesh: impl Fn(&str) -> bool,
) -> Answer {
    if let Err(why) = private_route(req.headers, on_mesh) {
        return Answer::refuse(403, "AccessDeniedException", &why);
    }
    let key = match authenticate(home, req, now) {
        Ok(k) => k,
        Err((status, kind, message)) => return Answer::refuse(status, kind, &message),
    };
    let name = crate::bare_name(given_name);
    if !crate::store::exists(home, name) {
        return Answer::refuse(
            404,
            "ResourceNotFoundException",
            &format!("Function not found: {name}"),
        );
    }
    if !key.allows(name) {
        return Answer::refuse(
            403,
            "AccessDeniedException",
            &format!("the invoke key {} may not call {name}", key.id),
        );
    }
    let run = match run_of(req.headers) {
        Ok(r) => r,
        Err(e) => return Answer::refuse(400, "InvalidParameterValueException", &e),
    };
    let payload = if req.body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(req.body) {
            Ok(v) => v,
            Err(e) => {
                return Answer::refuse(
                    400,
                    "InvalidRequestContentException",
                    &format!("Could not parse request body into json: {e}"),
                );
            }
        }
    };
    match run {
        Run::DryRun => Answer {
            status: 204,
            headers: vec![("X-Amz-Executed-Version".into(), "$LATEST".into())],
            body: Vec::new(),
        },
        Run::Later => {
            crate::invoke_later(home, name, &payload);
            Answer {
                status: 202,
                headers: vec![("X-Amz-Executed-Version".into(), "$LATEST".into())],
                body: Vec::new(),
            }
        }
        Run::Now => {
            let want_tail = header(req.headers, "x-amz-log-type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("Tail"));
            finished(crate::invoke_blocking(home, name, &payload), want_tail)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("ffn-outside-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    /// Signs as AWS's SDKs do (the path's segments encoded twice), with the key's secret.
    fn sign(
        key: &Key,
        method: &str,
        raw_path: &str,
        host: &str,
        amz_date: &str,
        body: &[u8],
    ) -> Vec<(String, String)> {
        let date = &amz_date[..8];
        let path = raw_path
            .split('/')
            .map(|s| uri_encode(&uri_encode(&percent_decode(s))))
            .collect::<Vec<_>>()
            .join("/");
        let ch = format!("host:{host}\nx-amz-date:{amz_date}\n");
        let canonical = format!(
            "{method}\n{path}\n\n{ch}\nhost;x-amz-date\n{}",
            sha256_hex(body)
        );
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{date}/eu-west-1/lambda/aws4_request\n{}",
            sha256_hex(canonical.as_bytes())
        );
        let k = hmac(format!("AWS4{}", key.secret).as_bytes(), date.as_bytes());
        let k = hmac(&k, b"eu-west-1");
        let k = hmac(&k, b"lambda");
        let k = hmac(&k, b"aws4_request");
        let sig = hex(&hmac(&k, to_sign.as_bytes()));
        h(&[
            ("host", host),
            ("x-amz-date", amz_date),
            (
                "authorization",
                &format!(
                    "AWS4-HMAC-SHA256 Credential={}/{date}/eu-west-1/lambda/aws4_request, SignedHeaders=host;x-amz-date, Signature={sig}",
                    key.id
                ),
            ),
        ])
    }

    #[test]
    fn hmac_and_base64_are_the_standard_ones() {
        // RFC 4231 test case 2
        assert_eq!(
            hex(&hmac(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(amz_time("19700102T000001Z"), Some(86_401));
        assert_eq!(amz_time("20261215T044257Z"), Some(1_797_309_777));
    }

    #[test]
    fn only_private_routes_get_in() {
        let mesh = |h: &str| h == "10.73.0.1";
        assert!(private_route(&h(&[("host", "127.0.0.1:8767")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "localhost:8767")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "[::1]:8767")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "192.168.1.20:8767")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "100.101.1.2")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "10.73.0.1:8767")]), mesh).is_ok());
        assert!(private_route(&h(&[("host", "fusion.example.com")]), mesh).is_err());
        assert!(private_route(&h(&[("host", "8.8.8.8:8767")]), mesh).is_err());
        assert!(private_route(&h(&[]), mesh).is_err());
        // a tunnel connects from this machine: its headers give it away
        let tunnelled = h(&[
            ("host", "127.0.0.1:8767"),
            ("cf-connecting-ip", "203.0.113.9"),
        ]);
        assert!(private_route(&tunnelled, mesh).is_err_and(|e| e.contains("tunnel")));
        assert!(is_invoke_path("/2015-03-31/functions/orders/invocations"));
        assert!(is_invoke_path(
            "/2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A1%3Afunction%3Aorders/invocations"
        ));
        assert!(!is_invoke_path("/2015-03-31/functions//invocations"));
        assert!(!is_invoke_path("/2015-03-31/functions/a/b/invocations"));
    }

    #[test]
    fn keys_sign_as_aws_does() {
        let home = home("sig");
        let body = br#"{"id": 7}"#;
        let path = "/2015-03-31/functions/orders/invocations";
        let now = amz_time("20261215T044257Z").unwrap_or_default();
        let req = |headers: &'static [(String, String)]| Signed {
            method: "POST",
            raw_path: path,
            query: &[],
            headers,
            body,
        };
        // no keys: off
        let none: &'static [(String, String)] = Box::leak(Box::new(h(&[("host", "127.0.0.1")])));
        assert!(authenticate(&home, &req(none), now).is_err_and(|e| e.2.contains("is off")));
        let key = add_key(&home, "billing app", &["orders".into()], 1).unwrap_or_default();
        assert!(key.id.starts_with("FKIA") && key.id.len() == 20 && key.secret.len() == 40);
        assert!(key.allows("orders") && !key.allows("payroll"));
        let good: &'static [(String, String)] = Box::leak(Box::new(sign(
            &key,
            "POST",
            path,
            "127.0.0.1:8767",
            "20261215T044257Z",
            body,
        )));
        assert_eq!(
            authenticate(&home, &req(good), now).map(|k| k.id),
            Ok(key.id.clone())
        );
        // an ARN in the path: the SDKs encode its colons, then sign it encoded again
        let arn_path = "/2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A123456789012%3Afunction%3Aorders/invocations";
        let arn_signed = sign(
            &key,
            "POST",
            arn_path,
            "127.0.0.1:8767",
            "20261215T044257Z",
            body,
        );
        let r = Signed {
            method: "POST",
            raw_path: arn_path,
            query: &[],
            headers: &arn_signed,
            body,
        };
        assert!(authenticate(&home, &r, now).is_ok());
        // another body, another time, another secret: refused
        let tampered = Signed {
            body: br#"{"id": 8}"#,
            ..req(good)
        };
        assert!(
            authenticate(&home, &tampered, now).is_err_and(|e| e.1 == "InvalidSignatureException")
        );
        assert!(
            authenticate(&home, &req(good), now + 3600).is_err_and(|e| e.2.contains("15 minutes"))
        );
        let other = Key {
            secret: "x".repeat(40),
            ..key.clone()
        };
        let forged: &'static [(String, String)] = Box::leak(Box::new(sign(
            &other,
            "POST",
            path,
            "127.0.0.1:8767",
            "20261215T044257Z",
            body,
        )));
        assert!(authenticate(&home, &req(forged), now).is_err());
        // Bearer secret, for curl
        let bearer: &'static [(String, String)] = Box::leak(Box::new(h(&[(
            "authorization",
            &format!("Bearer {}", key.secret),
        )])));
        assert!(authenticate(&home, &req(bearer), now).is_ok());
        // the file is the owner's only, and lists don't show secrets
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(keys_file(&home)).map(|m| m.permissions().mode() & 0o777);
            assert_eq!(mode.ok(), Some(0o600));
        }
        assert!(key.shown().get("secret").is_none());
        assert!(remove_key(&home, &key.id).is_ok());
        assert!(authenticate(&home, &req(good), now).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn answers_are_lambdas() {
        let home = home("answer");
        let key = add_key(&home, "", &[], 1).unwrap_or_default();
        let bearer = h(&[
            ("host", "127.0.0.1:8767"),
            ("authorization", &format!("Bearer {}", key.secret)),
        ]);
        let req = Signed {
            method: "POST",
            raw_path: "/2015-03-31/functions/missing/invocations",
            query: &[],
            headers: &bearer,
            body: b"{}",
        };
        let a = answer(&home, "missing", &req, 0, |_| false);
        assert_eq!(a.status, 404);
        assert!(a.headers.contains(&(
            "x-amzn-ErrorType".into(),
            "ResourceNotFoundException".into()
        )));
        // a handler's error: 200, X-Amz-Function-Error, Lambda's body, the log's tail
        let mut e = FnError::new("ValueError", "bad input");
        e.logs = "START\nboom\nEND".into();
        let a = finished(Err(e), true);
        assert_eq!(a.status, 200);
        assert!(
            a.headers
                .contains(&("X-Amz-Function-Error".into(), "Unhandled".into()))
        );
        assert!(
            a.headers
                .contains(&("X-Amz-Log-Result".into(), base64(b"START\nboom\nEND")))
        );
        let body: Value = serde_json::from_slice(&a.body).unwrap_or_default();
        assert_eq!(body["errorType"], "ValueError");
        let ok = finished(
            Ok(Invoked {
                result: json!({"total": 3}),
                ..Invoked::default()
            }),
            false,
        );
        assert_eq!(
            (ok.status, ok.body.as_slice()),
            (200, br#"{"total":3}"#.as_slice())
        );
        let svc = finished(Err(FnError::service("no sandbox")), false);
        assert_eq!(svc.status, 500);
        assert!(matches!(
            run_of(&h(&[("x-amz-invocation-type", "Event")])),
            Ok(Run::Later)
        ));
        assert!(run_of(&h(&[("x-amz-invocation-type", "Sometimes")])).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
