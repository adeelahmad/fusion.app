//! The HTTP executor (plan P7; research/fusion-plan-2026-12-02.md §12): `http.request`, one request to an address
//! flows.json allows (`http_allow`), with its method, URL, headers and body filled from the node's inputs, and the
//! answer as data (its JSON, else its text) and as text.
//!
//! **Where it may go.** Nowhere until flows.json's `http_allow` says (see [`Allow`]); a flow can't widen it, and a
//! redirect is followed only to an address it allows (five at most). A refused address fails the item.
//!
//! **Failures.** 429: after the server's Retry-After; 5xx, 408, a lost or refused connection and a timeout: transient;
//! any other 4xx, a bad certificate, a body over `max_bytes`, an answer that isn't the JSON asked for: permanent.
//!
//! **Lanes.** Each server a lane of its own: `remote:http:<host[:port]>` when the URL's server is written out,
//! `remote:http` when it comes from the inputs. Not memoized: a request acts, and its answer changes.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use serde_json::{Map, Value, json};
use ureq::http::Uri;

use crate::app_of;
use crate::llm::{as_text, reference};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Request::new())]
}

/// Methods that send a body.
const WITH_BODY: [&str; 3] = ["POST", "PUT", "PATCH"];

/// Redirects followed at most.
const MAX_REDIRECTS: usize = 5;

// ------------------------------------------------------------------------------------------------ addresses

/// An address a request goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub scheme: String,
    /// Lower case; an IPv6 address without its brackets.
    pub host: String,
    /// The port (the scheme's own when the URL gives none).
    pub port: u16,
    /// Path and query.
    pub path: String,
}

impl Target {
    /// `host[:port]`, the port left out when it's the scheme's own.
    pub fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == default_port(&self.scheme) {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    pub fn url(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), self.path)
    }
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

/// An http or https URL's parts (user info is never the host: `http://a.com@b.com/` goes to b.com).
pub fn target(url: &str) -> Result<Target, String> {
    let uri: Uri = url
        .trim()
        .parse()
        .map_err(|e| format!("`{url}` isn't a URL ({e})"))?;
    let scheme = uri
        .scheme_str()
        .map(str::to_lowercase)
        .ok_or_else(|| format!("`{url}` has no http:// or https://"))?;
    if scheme != "http" && scheme != "https" {
        return Err(format!("`{url}`: only http and https"));
    }
    let auth = uri
        .authority()
        .ok_or_else(|| format!("`{url}` has no server"))?;
    let host = auth
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_lowercase();
    if host.is_empty() {
        return Err(format!("`{url}` has no server"));
    }
    let port = auth.port_u16().unwrap_or_else(|| default_port(&scheme));
    let path = uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/".to_string());
    Ok(Target {
        scheme,
        host,
        port,
        path,
    })
}

/// A redirect's Location, from the address that answered.
pub fn resolve(base: &Target, location: &str) -> String {
    let loc = location.trim();
    if loc.contains("://") {
        return loc.to_string();
    }
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme);
    }
    if loc.starts_with('/') {
        return format!("{}://{}{loc}", base.scheme, base.authority());
    }
    let path = base.path.split(['?', '#']).next().unwrap_or("/");
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let dir = if dir.is_empty() { "/" } else { dir };
    format!("{}://{}{dir}{loc}", base.scheme, base.authority())
}

#[derive(Clone, Debug, PartialEq)]
enum Rule {
    Any,
    Host {
        host: String,
        port: Option<u16>,
        subdomains: bool,
    },
    Prefix {
        scheme: String,
        host: String,
        port: u16,
        path: String,
    },
}

/// Where `http.request` may go: flows.json's `http_allow`, a list of
/// - `*`: anywhere;
/// - a host (`api.example.com`, `192.168.1.20`, `localhost`): that host, on any port, http or https;
/// - `host:port`: that host on that port;
/// - `*.example.com`: the hosts under it (not example.com itself);
/// - a URL (`https://api.example.com/v1/`): that scheme, host and port, at that path or under it.
///
/// Empty (the default): nowhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Allow {
    rules: Vec<Rule>,
}

fn rule(text: &str) -> Result<Rule, String> {
    let t = text.trim();
    if t == "*" {
        return Ok(Rule::Any);
    }
    if t.is_empty() {
        return Err("an empty entry".into());
    }
    if t.contains("://") {
        let tg = target(t)?;
        let path = tg.path.split(['?', '#']).next().unwrap_or("/").to_string();
        return Ok(Rule::Prefix {
            scheme: tg.scheme,
            host: tg.host,
            port: tg.port,
            path,
        });
    }
    let (subdomains, rest) = match t.strip_prefix("*.") {
        Some(r) => (true, r),
        None => (false, t),
    };
    if rest.contains(['/', '*', '?', '#', '@', ' ']) {
        return Err(format!("`{t}` isn't a host, host:port, *.domain or URL"));
    }
    let uri: Uri = format!("http://{rest}/")
        .parse()
        .map_err(|_| format!("`{t}` isn't a host, host:port, *.domain or URL"))?;
    let auth = uri
        .authority()
        .ok_or_else(|| format!("`{t}` has no host"))?;
    Ok(Rule::Host {
        host: auth
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_lowercase(),
        port: auth.port_u16(),
        subdomains,
    })
}

impl Allow {
    /// The rules, and the entries that aren't rules (left out).
    pub fn parse(list: &[String]) -> (Allow, Vec<String>) {
        let mut rules = Vec::new();
        let mut bad = Vec::new();
        for entry in list {
            match rule(entry) {
                Ok(r) => rules.push(r),
                Err(e) => bad.push(e),
            }
        }
        (Allow { rules }, bad)
    }

    pub fn allows(&self, t: &Target) -> bool {
        self.rules.iter().any(|r| match r {
            Rule::Any => true,
            Rule::Host {
                host,
                port,
                subdomains,
            } => {
                let named = if *subdomains {
                    t.host.ends_with(&format!(".{host}"))
                } else {
                    t.host == *host
                };
                named && port.is_none_or(|p| p == t.port)
            }
            Rule::Prefix {
                scheme,
                host,
                port,
                path,
            } => {
                let at = t.path.split(['?', '#']).next().unwrap_or("/");
                t.scheme == *scheme
                    && t.host == *host
                    && t.port == *port
                    && (path == "/"
                        || at == path
                        || (path.ends_with('/') && at.starts_with(path.as_str()))
                        || at.starts_with(&format!("{path}/")))
            }
        })
    }
}

// ------------------------------------------------------------------------------------------------ templates

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn lookup<'v>(values: &'v Value, path: &str) -> Option<&'v Value> {
    let mut at = values;
    for key in path.split('.') {
        at = match at {
            Value::Object(m) => m.get(key)?,
            Value::Array(xs) => xs.get(key.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Null => String::new(),
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        other => other.to_string(),
    }
}

/// A template filled from `values`: `{name}` and `{name.key.0}` (a path into the values; one with no value is an
/// error), `{{` and `}}` for braces. With `url`, values are percent-encoded, unless one placeholder is the whole
/// template (a URL that comes in whole).
pub fn fill(template: &str, values: &Value, url: bool) -> Result<String, String> {
    let whole = template.trim();
    if url
        && whole.starts_with('{')
        && whole.ends_with('}')
        && !whole[1..].contains('{')
        && whole.find('}') == Some(whole.len() - 1)
    {
        let path = whole[1..whole.len() - 1].trim();
        return lookup(values, path)
            .map(scalar)
            .ok_or_else(|| format!("{{{path}}} has no value"));
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let c = &rest[i..];
        if let Some(r) = c.strip_prefix("{{") {
            out.push('{');
            rest = r;
            continue;
        }
        if let Some(r) = c.strip_prefix("}}") {
            out.push('}');
            rest = r;
            continue;
        }
        if let Some(r) = c.strip_prefix('}') {
            out.push('}');
            rest = r;
            continue;
        }
        let Some(end) = c.find('}') else {
            out.push_str(c);
            rest = "";
            break;
        };
        let path = c[1..end].trim();
        let v = lookup(values, path).ok_or_else(|| format!("{{{path}}} has no value"))?;
        let text = scalar(v);
        out.push_str(&if url { encode(&text) } else { text });
        rest = &c[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A JSON body's template filled: a string that is one placeholder becomes its value (of any type); other strings are
/// filled as text; keys stay as written.
fn fill_json(template: &Value, values: &Value) -> Result<Value, String> {
    Ok(match template {
        Value::String(t) => {
            let w = t.trim();
            if w.starts_with('{')
                && w.ends_with('}')
                && !w.starts_with("{{")
                && w.matches('{').count() == 1
            {
                let path = w[1..w.len() - 1].trim();
                lookup(values, path)
                    .cloned()
                    .ok_or_else(|| format!("{{{path}}} has no value"))?
            } else {
                Value::String(fill(t, values, false)?)
            }
        }
        Value::Array(xs) => Value::Array(
            xs.iter()
                .map(|x| fill_json(x, values))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                out.insert(k.clone(), fill_json(v, values)?);
            }
            Value::Object(out)
        }
        other => other.clone(),
    })
}

/// The resource as templates see it: `{resource.id}`, `.ref`, `.kind`, `.name`, `.path`, `.mime`, `.ext`, `.size`,
/// and each fact's value by its key (`{resource.title}`).
pub fn resource_values(r: &ResourceView) -> Value {
    let mut m = Map::new();
    for (k, f) in &r.facts {
        m.insert(k.clone(), f.value.clone());
    }
    let own = json!({"id": r.id, "ref": reference(r), "kind": r.kind, "name": r.name, "path": r.path, "mime": r.mime,
                     "ext": r.ext, "size": r.size, "media_id": r.media_id});
    if let Value::Object(o) = own {
        for (k, v) in o {
            m.insert(k, v);
        }
    }
    Value::Object(m)
}

/// The server a node's requests go to, as its lane names it (without `remote:`).
pub fn server_of(params: &Value) -> String {
    let url = params.get("url").and_then(Value::as_str).unwrap_or("");
    let rest = url.split_once("://").map(|(_, r)| r);
    let authority = rest.map(|r| r.split(['/', '?', '#']).next().unwrap_or(""));
    match authority {
        Some(a)
            if !a.is_empty()
                && !a.contains(['{', '}'])
                && !url.split("://").next().unwrap_or("").contains('{') =>
        {
            format!("http:{}", a.rsplit('@').next().unwrap_or(a).to_lowercase())
        }
        _ => "http".to_string(),
    }
}

// ------------------------------------------------------------------------------------------------ the request

/// What came back.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub url: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

fn refused(t: &Target) -> StepError {
    StepError::permanent(format!(
        "{} isn't an address flows can call: add it to flows.json's http_allow (a host, host:port, *.domain or URL)",
        t.url()
    ))
    .with_kind("not allowed")
}

/// What a request that got no answer means: a timeout, a lost or refused connection, a server not found are
/// transient; a bad certificate or address is permanent.
pub fn transport_failure(e: &ureq::Error, url: &str) -> StepError {
    let text = e.to_string();
    let low = text.to_lowercase();
    match e {
        ureq::Error::Timeout(_) => {
            StepError::transient(format!("{url}: no answer in time ({text})")).with_kind("timeout")
        }
        ureq::Error::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            StepError::transient(format!("{url}: no answer in time ({text})")).with_kind("timeout")
        }
        ureq::Error::BadUri(_) | ureq::Error::Http(_) | ureq::Error::InvalidProxyUrl => {
            StepError::permanent(format!("{url}: {text}")).with_kind("bad request")
        }
        ureq::Error::BodyExceedsLimit(_)
        | ureq::Error::TooManyRedirects
        | ureq::Error::RedirectFailed => {
            StepError::permanent(format!("{url}: {text}")).with_kind("bad request")
        }
        _ if low.contains("certificate") || low.contains("tls") => {
            StepError::permanent(format!("{url}: {text}")).with_kind("tls")
        }
        _ => StepError::transient(format!("{url}: {text}")).with_kind("connection"),
    }
}

/// What an answer's status means: 2xx is an answer; 429 waits for its Retry-After; 5xx and 408 are transient; any other
/// 4xx (or 3xx left over) fails.
pub fn status_failure(
    status: u16,
    retry_after: Option<f64>,
    url: &str,
    body: &[u8],
) -> Option<StepError> {
    if (200..300).contains(&status) {
        return None;
    }
    let said: String = String::from_utf8_lossy(&body[..body.len().min(4096)])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect();
    let message = if said.is_empty() {
        format!("{url} answered {status}")
    } else {
        format!("{url} answered {status}: {said}")
    };
    let kind = format!("http {status}");
    Some(match status {
        429 => {
            StepError::rate_limited(retry_after.map_or(0, |w| w.max(0.0).ceil() as u64), message)
                .with_kind(kind)
        }
        408 | 500..=599 => StepError::transient(message).with_kind(kind),
        _ => StepError::permanent(message).with_kind(kind),
    })
}

/// A request as `http.request` makes it.
pub struct Call {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Bytes and their content type.
    pub body: Option<(Vec<u8>, String)>,
    pub timeout: Duration,
    pub max_bytes: u64,
    pub allow: Allow,
}

fn with_headers<B>(
    mut rb: ureq::RequestBuilder<B>,
    headers: &[(String, String)],
) -> ureq::RequestBuilder<B> {
    for (k, v) in headers {
        rb = rb.header(k.as_str(), v.as_str());
    }
    rb
}

impl Call {
    /// Sends it (blocking), following redirects to allowed addresses; the answer, whatever its status, or why there is
    /// none.
    pub fn send(self) -> Result<Answer, StepError> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(self.timeout))
            .timeout_connect(Some(self.timeout.min(Duration::from_secs(15))))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        let mut url = self.url.clone();
        let mut method = self.method.to_uppercase();
        let mut body = self.body;
        let mut headers = self.headers;
        for _ in 0..=MAX_REDIRECTS {
            let t = target(&url).map_err(|e| StepError::permanent(e).with_kind("bad url"))?;
            if !self.allow.allows(&t) {
                return Err(refused(&t));
            }
            let sent = match method.as_str() {
                "GET" => with_headers(agent.get(&url), &headers).call(),
                "HEAD" => with_headers(agent.head(&url), &headers).call(),
                "DELETE" => with_headers(agent.delete(&url), &headers).call(),
                m => {
                    let rb = match m {
                        "PUT" => agent.put(&url),
                        "PATCH" => agent.patch(&url),
                        _ => agent.post(&url),
                    };
                    let rb = with_headers(rb, &headers);
                    match &body {
                        Some((bytes, ctype)) => {
                            let rb = if headers
                                .iter()
                                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                            {
                                rb
                            } else {
                                rb.header("content-type", ctype.as_str())
                            };
                            rb.send(&bytes[..])
                        }
                        None => rb.send_empty(),
                    }
                }
            };
            let resp = sent.map_err(|e| transport_failure(&e, &url))?;
            let status = resp.status().as_u16();
            let header = |k: &str| {
                resp.headers()
                    .get(k)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let location = header("location");
            let content_type = header("content-type").unwrap_or_default();
            let after = fusion_reads::llm::retry_after(header("retry-after").as_deref());
            if (300..400).contains(&status)
                && status != 304
                && let Some(loc) = location
            {
                url = resolve(&t, &loc);
                if status == 303 || (matches!(status, 301 | 302) && method == "POST") {
                    method = "GET".into();
                    body = None;
                    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
                }
                continue;
            }
            let mut buf = Vec::new();
            if method != "HEAD" {
                resp.into_body()
                    .into_reader()
                    .take(self.max_bytes + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| {
                        if e.kind() == std::io::ErrorKind::TimedOut {
                            StepError::transient(format!("{url}: the answer took too long ({e})"))
                                .with_kind("timeout")
                        } else {
                            StepError::transient(format!("{url}: the answer was cut off ({e})"))
                                .with_kind("cut off")
                        }
                    })?;
            }
            if buf.len() as u64 > self.max_bytes {
                return Err(StepError::permanent(format!(
                    "{url}: the answer is over {} bytes (max_bytes)",
                    self.max_bytes
                ))
                .with_kind("too big"));
            }
            if let Some(e) = status_failure(status, after, &url, &buf) {
                return Err(e);
            }
            return Ok(Answer {
                status,
                url,
                content_type,
                body: buf,
            });
        }
        Err(
            StepError::permanent(format!("{url}: more than {MAX_REDIRECTS} redirects"))
                .with_kind("redirects"),
        )
    }
}

// ------------------------------------------------------------------------------------------------ http.request

/// `http.request`: one request to an allowed address, its parts filled from the inputs; the answer as data and text.
pub struct Request {
    spec: StepSpec,
}

impl Request {
    fn new() -> Request {
        Request {
            spec: StepSpec::new("http.request", 1, Class::Remote)
                .title("HTTP request")
                .doc(
                    "One request to an address flows.json's http_allow lets flows call. The URL, the headers and the \
                     body are templates: {input} and {input.key} (what the input brings), {resource.title}, \
                     {resource.name}, {resource.path}, {resource.ref} and the resource's other facts; in the URL they're \
                     percent-encoded. Without a body param, a POST, PUT or PATCH sends the input (text as it is, \
                     anything else as JSON). The answer: its JSON (or its text) as data, its text, and its status.",
                )
                .group("external/http")
                .role(Role::Output)
                .input(
                    Port::new("input", PortType::Any)
                        .optional()
                        .doc("{input} in the templates; the body when there's no body param"),
                )
                .input(
                    Port::new("resource", PortType::Resource)
                        .optional()
                        .doc("{resource.…} in the templates"),
                )
                .output(Port::new("data", PortType::Any).doc("the answer's JSON, else its text"))
                .output(Port::new("text", PortType::Text).doc("the answer's text"))
                .output(Port::new("status", PortType::Json).doc("{status, url, content_type, bytes}"))
                .remote("http")
                .memo(false)
                .params(json!({
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "method": {"type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"],
                                   "default": "GET", "title": "Method"},
                        "url": {"type": "string", "minLength": 1, "title": "URL",
                                "description": "http:// or https://, with {placeholders}; only to addresses flows.json's http_allow lets flows call."},
                        "headers": {"type": "object", "default": {}, "additionalProperties": {"type": "string"},
                                    "title": "Headers", "description": "Name to value (a template)."},
                        "body": {"title": "Body",
                                 "description": "Text (a template), or JSON whose strings are templates (one that is a single {placeholder} takes its value as it is). Left out: the input."},
                        "parse": {"type": "string", "enum": ["auto", "json", "text"], "default": "auto",
                                  "title": "Answer", "description": "auto: JSON when the server says so, else text."},
                        "idempotency_header": {"type": "string", "default": "Idempotency-Key", "title": "Idempotency header",
                                               "description": "A POST, PUT, PATCH or DELETE carries the item's key in this header, the same on every try, so a server that knows it does the work once. Empty: no key sent. A header of that name in Headers wins."},
                        "timeout_s": {"type": "number", "exclusiveMinimum": 0, "maximum": 3600, "default": 60,
                                      "title": "Timeout (s)"},
                        "max_bytes": {"type": "integer", "minimum": 1, "maximum": 268435456, "default": 10485760,
                                      "title": "Largest answer (bytes)"}
                    }
                })),
        }
    }
}

/// The request a node's params and inputs make.
pub fn call_for(
    params: &Value,
    inputs: &Inputs,
    resource: &ResourceView,
    allow: Allow,
) -> Result<Call, StepError> {
    let bad = |e: String| StepError::permanent(e).with_kind("template");
    let input = inputs.get("input").cloned().unwrap_or(Value::Null);
    let values = json!({"input": input, "resource": resource_values(resource)});
    let method = params
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_uppercase();
    let url = fill(
        params.get("url").and_then(Value::as_str).unwrap_or(""),
        &values,
        true,
    )
    .map_err(bad)?;
    let mut headers = Vec::new();
    if let Some(Value::Object(h)) = params.get("headers") {
        for (k, v) in h {
            let v = fill(&as_text(v), &values, false).map_err(bad)?;
            if v.contains(['\r', '\n']) || k.contains(['\r', '\n', ':']) {
                return Err(StepError::permanent(format!(
                    "header {k}: a line break isn't allowed"
                ))
                .with_kind("template"));
            }
            headers.push((k.clone(), v));
        }
    }
    let sends = WITH_BODY.contains(&method.as_str());
    let body = match params.get("body") {
        None | Some(Value::Null) => match (&input, sends) {
            (Value::Null, _) | (_, false) => None,
            (Value::String(t), true) => Some((
                t.clone().into_bytes(),
                "text/plain; charset=utf-8".to_string(),
            )),
            (v, true) => Some((v.to_string().into_bytes(), "application/json".to_string())),
        },
        Some(_) if !sends => {
            return Err(StepError::permanent(format!(
                "{method} sends no body: use POST, PUT or PATCH, or leave the body out"
            ))
            .with_kind("template"));
        }
        Some(Value::String(t)) => {
            let text = fill(t, &values, false).map_err(bad)?;
            let ctype = match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(_) | Value::Array(_)) => "application/json",
                _ => "text/plain; charset=utf-8",
            };
            Some((text.into_bytes(), ctype.to_string()))
        }
        Some(t) => {
            let v = fill_json(t, &values).map_err(bad)?;
            Some((v.to_string().into_bytes(), "application/json".to_string()))
        }
    };
    let timeout = params
        .get("timeout_s")
        .and_then(Value::as_f64)
        .filter(|t| *t > 0.0 && t.is_finite())
        .unwrap_or(60.0)
        .min(3600.0);
    let max_bytes = params
        .get("max_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(10 * 1024 * 1024)
        .max(1);
    Ok(Call {
        method,
        url,
        headers,
        body,
        timeout: Duration::from_secs_f64(timeout),
        max_bytes,
        allow,
    })
}

/// Methods that change something on the server: they carry the item's idempotency key.
const CHANGES: [&str; 4] = ["POST", "PUT", "PATCH", "DELETE"];

/// Adds the item's idempotency key (`StepCtx::idempotency_key`, the same on every try of the item) as the header
/// `idempotency_header` names (default `Idempotency-Key`, as the IETF draft and most payment APIs spell it), when the
/// method changes something, the name isn't empty and the node's own headers don't already set it.
pub fn with_idempotency_key(call: &mut Call, params: &Value, key: &str) {
    let name = params
        .get("idempotency_header")
        .and_then(Value::as_str)
        .unwrap_or("Idempotency-Key")
        .trim();
    if name.is_empty()
        || name.contains(['\r', '\n', ':'])
        || !CHANGES.contains(&call.method.as_str())
        || call
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
    {
        return;
    }
    call.headers.push((name.to_string(), key.to_string()));
}

/// The answer as the node puts it out: data (JSON when it is, as `parse` says), text, and its status.
pub fn outputs_of(a: &Answer, parse: &str) -> Result<StepOutputs, StepError> {
    let text = String::from_utf8_lossy(&a.body).into_owned();
    let jsonish = a.content_type.to_lowercase().contains("json");
    let data = match parse {
        "text" => Value::String(text.clone()),
        "json" if a.body.is_empty() => Value::Null,
        "json" => serde_json::from_slice(&a.body).map_err(|e| {
            StepError::permanent(format!("{}: the answer isn't JSON ({e})", a.url))
                .with_kind("not json")
        })?,
        _ if jsonish && !a.body.is_empty() => {
            serde_json::from_slice(&a.body).unwrap_or_else(|_| Value::String(text.clone()))
        }
        _ => Value::String(text.clone()),
    };
    Ok(StepOutputs::default()
        .value("data", data)
        .value("text", Value::String(text))
        .value(
            "status",
            json!({"status": a.status, "url": a.url, "content_type": a.content_type, "bytes": a.body.len()}),
        ))
}

#[async_trait::async_trait]
impl Step for Request {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let allow = match app_of(ctx.env) {
            Some(app) => {
                let home = fusion_reads::api::home(&app.api);
                Allow::parse(&crate::settings::load(&home).http_allow).0
            }
            None => Allow::default(),
        };
        let mut call = call_for(ctx.params, &inputs, ctx.resource, allow)?;
        with_idempotency_key(&mut call, ctx.params, &ctx.idempotency_key());
        let parse = ctx
            .params
            .get("parse")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        let task = tokio::task::spawn_blocking(move || call.send());
        let answer = tokio::select! {
            () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
            done = task => match done {
                Ok(r) => r?,
                Err(e) => return Err(StepError::crash(format!("the request stopped: {e}"))),
            },
        };
        outputs_of(&answer, &parse)
    }
}
