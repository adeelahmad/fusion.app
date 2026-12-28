//! Nodes that need no code (ADR-124): a plugin's manifest says what to call and Fusion calls it.
//!
//! - `http`: an API call the host makes, through [`crate::net`]'s rules (the plugin's declared hosts only, HTTPS,
//!   no redirects, metered by the cost layer). 429 waits and tries again, 5xx tries again, other answers over 399
//!   fail with what the server said.
//! - `cli`: a program with its arguments filled in. It's an outside program: it runs only once the owner allows
//!   the plugin's programs (ADR-036), with an emptied environment plus the `env` the node sets.
//! - `mcp`: one tool of an MCP server, started as a program (`command`, allowed first) or reached at a `url`
//!   (Streamable HTTP, a declared host).
//!
//! Every string in the node's settings is a template: `{{params.x}}`, `{{settings.x}}`, `{{inputs.port}}`,
//! `{{resource.path}}` (and `id`, `name`, `kind`), `{{work}}`, `{{dir}}`, `{{item}}`, `{{run}}`; the filters
//! `| json` (the value as JSON text) and `| url` (percent-encoded). A string that is one template alone keeps the
//! value's own type (a number stays a number, a list a list). What the call answers goes to the node's outputs by
//! `outputs: {<port>: <JSON pointer>}`, or whole to its first output.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use fusion_flow::Readiness;
use fusion_flow::contract::{Exec, ExecFailure, Job, Reply, parse_progress};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

use crate::confine::Kept;
use crate::folder::find_program;
use crate::program::{Allowed, needs};
use crate::wasm::{STDOUT_MAX, tail};

/// The values a node's templates can name, from its job.
pub fn scope(job: &Job) -> Value {
    json!({
        "params": job.params,
        "settings": job.settings,
        "inputs": job.inputs,
        "resource": job.resource,
        "work": job.work,
        "dir": job.dir,
        "item": job.item,
        "run": job.run,
        "node": job.node,
    })
}

fn lookup<'a>(scope: &'a Value, path: &str) -> Option<&'a Value> {
    let mut at = scope;
    for part in path.split('.') {
        let part = part.trim();
        at = match at {
            Value::Object(m) => m.get(part)?,
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// A value as text: a string as it is, null as nothing, anything else as JSON.
pub fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Percent-encoding of everything but the unreserved characters (RFC 3986).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One `{{ ... }}`'s value: its path looked up, then its filters.
fn expr(scope: &Value, inner: &str) -> Value {
    let mut parts = inner.split('|');
    let path = parts.next().unwrap_or("").trim();
    let mut v = lookup(scope, path).cloned().unwrap_or(Value::Null);
    for f in parts {
        v = match f.trim() {
            "json" => Value::String(v.to_string()),
            "url" => Value::String(url_encode(&text_of(&v))),
            _ => v,
        };
    }
    v
}

/// A string's templates filled in. One template alone keeps its value's type.
pub fn fill_str(s: &str, scope: &Value) -> Value {
    let t = s.trim();
    if t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1 {
        return expr(scope, &t[2..t.len() - 2]);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("}}") {
            Some(j) => {
                out.push_str(&text_of(&expr(scope, &rest[i + 2..i + 2 + j])));
                rest = &rest[i + 2 + j + 2..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    Value::String(out)
}

/// Every string in `v` filled in (map keys stay as written).
pub fn fill(v: &Value, scope: &Value) -> Value {
    match v {
        Value::String(s) => fill_str(s, scope),
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, scope)).collect()),
        Value::Object(m) => {
            Value::Object(m.iter().map(|(k, x)| (k.clone(), fill(x, scope))).collect())
        }
        other => other.clone(),
    }
}

/// What a call answered, as the node's outputs: `outputs` pointers, or all of it to the first output.
pub fn outputs_of(answer: &Value, map: Option<&Value>, ports: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    match map.and_then(Value::as_object) {
        Some(m) if !m.is_empty() => {
            for (port, ptr) in m {
                let p = ptr.as_str().unwrap_or("");
                out.insert(
                    port.clone(),
                    answer.pointer(p).cloned().unwrap_or(Value::Null),
                );
            }
        }
        _ => {
            if let Some(first) = ports.first() {
                out.insert(first.clone(), answer.clone());
            }
        }
    }
    out
}

fn reply_with(outputs: Map<String, Value>) -> Reply {
    Reply {
        outputs: outputs.into_iter().collect(),
        ..Reply::default()
    }
}

/// A failed call as a reply: `retry` when trying again may help, after `after` seconds when the server said.
fn failed(why: String, retry: bool, after: Option<u64>) -> Reply {
    Reply {
        error: Some(why),
        retry: Some(retry),
        retry_after_s: after,
        ..Reply::default()
    }
}

/// A body as JSON when it reads as JSON, else as text.
fn parsed(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_string()))
}

fn header<'a>(headers: &'a Value, name: &str) -> Option<&'a str> {
    headers
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| match v {
            Value::String(s) => Some(s.as_str()),
            Value::Array(a) => a.first().and_then(Value::as_str),
            _ => None,
        })
}

/// A URL with `query` added (its values percent-encoded; lists repeat the key).
pub fn with_query(url: &str, query: Option<&Value>) -> String {
    let Some(q) = query.and_then(Value::as_object).filter(|q| !q.is_empty()) else {
        return url.to_string();
    };
    let mut pairs = Vec::new();
    for (k, v) in q {
        let vals: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            Value::Null => continue,
            other => vec![other],
        };
        for v in vals {
            pairs.push(format!("{}={}", url_encode(k), url_encode(&text_of(v))));
        }
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{}", pairs.join("&"))
}

/// The request `fusion.http` takes, from an `http` node's filled-in settings. `input` is the item's file.
pub fn http_request(
    spec: &Value,
    input: Option<&Path>,
) -> Result<(Value, Option<PathBuf>), String> {
    let url = with_query(&text_of(&spec["url"]), spec.get("query"));
    let method = spec
        .get("method")
        .map(text_of)
        .unwrap_or_else(|| {
            if spec.get("json").is_some()
                || spec.get("body").is_some()
                || spec.get("form").is_some()
            {
                "POST".into()
            } else {
                "GET".into()
            }
        })
        .to_ascii_uppercase();
    let mut headers: Map<String, Value> = spec
        .get("headers")
        .and_then(Value::as_object)
        .map(|h| {
            h.iter()
                .map(|(k, v)| (k.clone(), Value::String(text_of(v))))
                .collect()
        })
        .unwrap_or_default();
    let has = |h: &Map<String, Value>, k: &str| h.keys().any(|x| x.eq_ignore_ascii_case(k));
    let mut req = json!({"method": method, "url": url});
    let mut dir = None;
    if let Some(j) = spec.get("json") {
        req["body"] = Value::String(j.to_string());
        if !has(&headers, "content-type") {
            headers.insert("Content-Type".into(), json!("application/json"));
        }
    } else if let Some(b) = spec.get("body") {
        req["body"] = Value::String(text_of(b));
    } else if let Some(f) = spec.get("form").and_then(Value::as_object) {
        let body: Vec<String> = f
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(&text_of(v))))
            .collect();
        req["body"] = Value::String(body.join("&"));
        if !has(&headers, "content-type") {
            headers.insert(
                "Content-Type".into(),
                json!("application/x-www-form-urlencoded"),
            );
        }
    } else if spec.get("body_file").is_some() {
        let p = input.ok_or("this item has no file to send (body_file: input)")?;
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("the item's file has no name")?;
        req["body_file"] = Value::String(format!("/input/{name}"));
        dir = p.parent().map(Path::to_path_buf);
    }
    if !has(&headers, "accept") {
        headers.insert("Accept".into(), json!("application/json, */*"));
    }
    if !has(&headers, "user-agent") {
        headers.insert("User-Agent".into(), json!("Fusion"));
    }
    req["headers"] = Value::Object(headers);
    Ok((req, dir))
}

/// An answer from `fusion.http` as a reply: its body to the outputs, or why it failed.
pub fn http_reply(answer: &Value, map: Option<&Value>, ports: &[String]) -> Reply {
    let status = answer["status"].as_u64().unwrap_or(0);
    let body = answer["body"].as_str().unwrap_or("");
    let said = || {
        let b: String = body.chars().take(500).collect();
        if b.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", b.trim())
        }
    };
    match status {
        0 => {
            let why = text_of(&answer["error"]);
            let refused = answer["refused"].as_bool().unwrap_or(false);
            failed(why, !refused, None)
        }
        200..=299 => reply_with(outputs_of(&parsed(body), map, ports)),
        429 => {
            let after = header(&answer["headers"], "retry-after")
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(10);
            failed(
                format!("the server asked to slow down (HTTP 429){}", said()),
                true,
                Some(after),
            )
        }
        500..=599 => failed(
            format!("the server failed (HTTP {status}){}", said()),
            true,
            None,
        ),
        _ => failed(
            format!("the server said no (HTTP {status}){}", said()),
            false,
            None,
        ),
    }
}

/// The item's own file, when it has one on this computer.
fn input_of(job: &Job) -> Option<PathBuf> {
    job.resource
        .path
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

/// An `http` node.
pub struct HttpExec {
    plugin: String,
    spec: Value,
    network: Vec<String>,
    ports: Vec<String>,
}

impl HttpExec {
    pub fn new(plugin: &str, spec: Value, network: Vec<String>, ports: Vec<String>) -> HttpExec {
        HttpExec {
            plugin: plugin.into(),
            spec,
            network,
            ports,
        }
    }
}

#[async_trait::async_trait]
impl Exec for HttpExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        let spec = fill(&self.spec, &scope(job));
        let (req, dir) = match http_request(&spec, input_of(job).as_deref()) {
            Ok(r) => r,
            Err(why) => return Ok(failed(why, false, None)),
        };
        let body = serde_json::to_vec(&req).map_err(|e| ExecFailure::Io(e.to_string()))?;
        let (plugin, network) = (self.plugin.clone(), self.network.clone());
        let call = tokio::task::spawn_blocking(move || {
            crate::net::call_for(&plugin, &network, None, dir.as_deref(), &body)
        });
        let answer = tokio::select! {
            r = call => r.map_err(|e| ExecFailure::Io(e.to_string()))?,
            () = cancel.cancelled() => return Err(ExecFailure::Cancelled),
        };
        Ok(http_reply(&answer, spec.get("outputs"), &self.ports))
    }

    fn ready(&self) -> Readiness {
        Readiness::Ready
    }
}

/// A program's run: what it printed, its log, whether it ended well (and its exit code).
struct Ran {
    out: Vec<u8>,
    log: String,
    ok: bool,
    code: Option<i32>,
}

/// A program to start: its words, where, with what environment, and what it's kept to.
struct Program<'a> {
    argv: &'a [String],
    cwd: &'a Path,
    env: &'a Map<String, Value>,
    kept: &'a Kept,
    job: &'a Job,
}

/// Starts the program with an emptied environment plus its `env`, feeds it `stdin`, and waits (to `timeout`).
async fn run_program(
    program: Program<'_>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &CancellationToken,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<Ran, ExecFailure> {
    let Program {
        argv,
        cwd,
        env,
        kept,
        job,
    } = program;
    let Some(program) = argv.first() else {
        return Err(ExecFailure::Missing("a program".into()));
    };
    let make = |p: &str| crate::program::command(p, cwd, env, Stdio::piped());
    let mut child = match kept.start(argv, make, job) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ExecFailure::Missing(program.clone()));
        }
        Err(e) => return Err(ExecFailure::Io(format!("`{program}` didn't start: {e}"))),
    };
    let mut sin = child.stdin.take();
    let mut sout = child.stdout.take();
    let serr = child.stderr.take();
    let feed = async move {
        if let (Some(s), Some(body)) = (sin.as_mut(), stdin) {
            let _ = s.write_all(&body).await;
        }
        if let Some(s) = sin.as_mut() {
            let _ = s.shutdown().await;
        }
        drop(sin);
    };
    let read_out = async move {
        let mut buf = Vec::new();
        if let Some(o) = sout.as_mut() {
            let _ = o.take(STDOUT_MAX as u64).read_to_end(&mut buf).await;
        }
        buf
    };
    let read_err = async {
        let mut log = String::new();
        if let Some(e) = serr {
            let mut lines = BufReader::new(e).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(p) = parse_progress(&line) {
                    progress(p);
                }
                if log.len() < 1 << 20 {
                    log.push_str(&line);
                    log.push('\n');
                }
            }
        }
        log
    };
    let all = async {
        let ((), out, log, status) = tokio::join!(feed, read_out, read_err, child.wait());
        (out, log, status)
    };
    let (out, log, status) = tokio::select! {
        r = tokio::time::timeout(timeout, all) => match r {
            Ok(done) => done,
            Err(_) => return Err(ExecFailure::Timeout(timeout.as_secs_f64())),
        },
        () = cancel.cancelled() => return Err(ExecFailure::Cancelled),
    };
    let status = status.map_err(|e| ExecFailure::Io(e.to_string()))?;
    Ok(Ran {
        out,
        log,
        ok: status.success(),
        code: status.code(),
    })
}

fn argv_of(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().map(text_of).collect())
        .unwrap_or_default()
}

fn timeout_of(s: Option<f64>) -> Duration {
    Duration::from_secs_f64(s.unwrap_or(60.0).clamp(0.05, 86_400.0))
}

fn allowed(allowed: &Allowed, plugin: &str) -> bool {
    allowed.read().map(|a| a.contains(plugin)).unwrap_or(false)
}

fn program_ready(allowed_set: &Allowed, plugin: &str, program: Option<&str>) -> Readiness {
    if !allowed(allowed_set, plugin) {
        return Readiness::Blocked(needs(plugin));
    }
    match program {
        // a filled-in program (`{{settings.bin}}`) is only known when it runs
        Some(p) if p.contains("{{") => Readiness::Ready,
        Some(p) if find_program(p).is_some() => Readiness::Ready,
        Some(p) => Readiness::Blocked(p.to_string()),
        None => Readiness::Blocked("a program".into()),
    }
}

/// A `cli` node.
pub struct CliExec {
    plugin: String,
    spec: Value,
    cwd: PathBuf,
    timeout: Duration,
    allowed: Allowed,
    kept: Kept,
    ports: Vec<String>,
}

impl CliExec {
    pub fn new(
        plugin: &str,
        spec: Value,
        cwd: PathBuf,
        timeout_s: Option<f64>,
        allowed: Allowed,
        kept: Kept,
        ports: Vec<String>,
    ) -> CliExec {
        CliExec {
            plugin: plugin.into(),
            spec,
            cwd,
            timeout: timeout_of(timeout_s),
            allowed,
            kept,
            ports,
        }
    }
}

#[async_trait::async_trait]
impl Exec for CliExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        if !allowed(&self.allowed, &self.plugin) {
            return Err(ExecFailure::Missing(needs(&self.plugin)));
        }
        let job = &crate::access::with_server(&self.plugin, job);
        std::fs::create_dir_all(&job.work)
            .map_err(|e| ExecFailure::Io(format!("work folder: {e}")))?;
        let spec = fill(&self.spec, &scope(job));
        let argv = argv_of(spec.get("argv"));
        let mode = spec.get("stdout").and_then(Value::as_str).unwrap_or("text");
        let stdin = match (spec.get("stdin"), mode) {
            (Some(s), _) => Some(text_of(s).into_bytes()),
            // a program that answers Fusion's job format reads the job
            (None, "reply") => {
                Some(serde_json::to_vec(job).map_err(|e| ExecFailure::Io(e.to_string()))?)
            }
            (None, _) => None,
        };
        let env = spec
            .get("env")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let ran = run_program(
            Program {
                argv: &argv,
                cwd: &self.cwd,
                env: &env,
                kept: &self.kept,
                job,
            },
            stdin,
            self.timeout,
            cancel,
            progress,
        )
        .await?;
        if !ran.ok {
            return Err(ExecFailure::Exit {
                code: ran.code,
                stderr: tail(&ran.log),
                reply: serde_json::from_slice::<Reply>(&ran.out).ok().map(Box::new),
            });
        }
        let text = String::from_utf8_lossy(&ran.out).into_owned();
        match mode {
            "reply" => serde_json::from_slice::<Reply>(&ran.out).map_err(|e| {
                ExecFailure::BadReply(format!(
                    "{e} (it printed: {:?})",
                    text.chars().take(200).collect::<String>()
                ))
            }),
            "json" => match serde_json::from_str::<Value>(&text) {
                Ok(v) => Ok(reply_with(outputs_of(&v, spec.get("outputs"), &self.ports))),
                Err(e) => Err(ExecFailure::BadReply(format!(
                    "it didn't print JSON ({e}): {:?}",
                    text.chars().take(200).collect::<String>()
                ))),
            },
            _ => Ok(reply_with(outputs_of(
                &Value::String(text.trim_end().to_string()),
                None,
                &self.ports,
            ))),
        }
    }

    fn ready(&self) -> Readiness {
        let argv = argv_of(self.spec.get("argv"));
        program_ready(
            &self.allowed,
            &self.plugin,
            argv.first().map(String::as_str),
        )
    }
}

/// The MCP protocol version Fusion asks for.
pub const MCP_VERSION: &str = "2025-06-18";

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn initialize() -> Value {
    rpc(
        1,
        "initialize",
        json!({"protocolVersion": MCP_VERSION, "capabilities": {}, "clientInfo": {"name": "fusion", "version": env!("CARGO_PKG_VERSION")}}),
    )
}

fn tool_call(tool: &str, arguments: &Value) -> Value {
    rpc(
        2,
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
    )
}

/// The JSON-RPC answer with this `id` among `messages` (an SSE stream's `data:` lines, or one JSON body).
pub fn answer_in(body: &str, id: u64) -> Option<Value> {
    let one = |v: Value| -> Option<Value> {
        match v {
            Value::Array(a) => a.into_iter().find(|m| m["id"].as_u64() == Some(id)),
            m if m["id"].as_u64() == Some(id) => Some(m),
            _ => None,
        }
    };
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        return one(v);
    }
    let mut data = String::new();
    for line in body.lines().chain(std::iter::once("")) {
        if let Some(d) = line.strip_prefix("data:") {
            data.push_str(d.trim_start());
            data.push('\n');
        } else if line.trim().is_empty() && !data.is_empty() {
            if let Some(m) = serde_json::from_str::<Value>(data.trim())
                .ok()
                .and_then(one)
            {
                return Some(m);
            }
            data.clear();
        }
    }
    None
}

/// A `tools/call` answer as a reply: its structured content or its text to the outputs; an error as a failure.
pub fn mcp_reply(answer: &Value, map: Option<&Value>, ports: &[String]) -> Reply {
    if let Some(e) = answer.get("error") {
        return failed(
            format!("the MCP server said: {}", text_of(&e["message"])),
            false,
            None,
        );
    }
    let result = &answer["result"];
    let text: Vec<String> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "text")
        .map(|c| text_of(&c["text"]))
        .collect();
    let text = text.join("\n");
    if result["isError"].as_bool() == Some(true) {
        return failed(format!("the tool failed: {text}"), false, None);
    }
    let has_map = map
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty());
    let value = if has_map {
        // pointers read the whole result (`/structuredContent/x`, `/content/0/text`)
        result.clone()
    } else if let Some(s) = result.get("structuredContent").filter(|s| !s.is_null()) {
        s.clone()
    } else {
        Value::String(text)
    };
    reply_with(outputs_of(&value, map, ports))
}

type Lines = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

/// Reads a stdio MCP server's lines until the answer with `id` (requests and notifications from it skipped).
async fn wait_for(id: u64, lines: &mut Lines) -> Result<Value, String> {
    loop {
        match lines.next_line().await {
            Ok(Some(l)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&l)
                    && v["id"].as_u64() == Some(id)
                    && v.get("method").is_none()
                {
                    return Ok(v);
                }
            }
            Ok(None) => return Err("the MCP server stopped".to_string()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// An `mcp` node.
pub struct McpExec {
    plugin: String,
    spec: Value,
    cwd: PathBuf,
    timeout: Duration,
    allowed: Allowed,
    kept: Kept,
    network: Vec<String>,
    ports: Vec<String>,
}

impl McpExec {
    pub fn new(
        plugin: &str,
        spec: Value,
        cwd: PathBuf,
        timeout_s: Option<f64>,
        allowed: Allowed,
        kept: Kept,
        ports: Vec<String>,
    ) -> McpExec {
        McpExec {
            plugin: plugin.into(),
            spec,
            cwd,
            timeout: timeout_of(timeout_s),
            allowed,
            kept,
            network: Vec::new(),
            ports,
        }
    }

    /// The hosts it may reach (`permissions.network`).
    pub fn network(mut self, hosts: Vec<String>) -> McpExec {
        self.network = hosts;
        self
    }

    async fn by_program(
        &self,
        spec: &Value,
        job: &Job,
        cancel: &CancellationToken,
    ) -> Result<Value, ExecFailure> {
        let argv = argv_of(spec.get("command"));
        let Some(program) = argv.first() else {
            return Err(ExecFailure::Missing("the MCP server's program".into()));
        };
        let env = spec
            .get("env")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        std::fs::create_dir_all(&job.work)
            .map_err(|e| ExecFailure::Io(format!("work folder: {e}")))?;
        let make = |p: &str| crate::program::command(p, &self.cwd, &env, Stdio::null());
        let mut child = match self.kept.start(&argv, make, job) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ExecFailure::Missing(program.clone()));
            }
            Err(e) => return Err(ExecFailure::Io(format!("`{program}` didn't start: {e}"))),
        };
        let (Some(mut sin), Some(sout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(ExecFailure::Io("the MCP server's pipes".into()));
        };
        let tool = text_of(&spec["tool"]);
        let args = spec.get("arguments").cloned().unwrap_or(json!({}));
        let talk = async move {
            let mut lines = BufReader::new(sout).lines();
            let send = |m: Value| format!("{m}\n").into_bytes();
            sin.write_all(&send(initialize()))
                .await
                .map_err(|e| e.to_string())?;
            let init = wait_for(1, &mut lines).await?;
            if let Some(e) = init.get("error") {
                return Err(format!(
                    "the MCP server didn't start: {}",
                    text_of(&e["message"])
                ));
            }
            let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            sin.write_all(&send(note))
                .await
                .map_err(|e| e.to_string())?;
            sin.write_all(&send(tool_call(&tool, &args)))
                .await
                .map_err(|e| e.to_string())?;
            wait_for(2, &mut lines).await
        };
        let out = tokio::select! {
            r = tokio::time::timeout(self.timeout, talk) => match r {
                Ok(r) => r.map_err(ExecFailure::Io),
                Err(_) => Err(ExecFailure::Timeout(self.timeout.as_secs_f64())),
            },
            () = cancel.cancelled() => Err(ExecFailure::Cancelled),
        };
        let _ = child.kill().await;
        out
    }

    async fn by_url(&self, spec: &Value, cancel: &CancellationToken) -> Result<Value, ExecFailure> {
        let url = text_of(&spec["url"]);
        let extra: Map<String, Value> = spec
            .get("headers")
            .and_then(Value::as_object)
            .map(|h| {
                h.iter()
                    .map(|(k, v)| (k.clone(), Value::String(text_of(v))))
                    .collect()
            })
            .unwrap_or_default();
        let (plugin, network) = (self.plugin.clone(), self.network.clone());
        let tool = text_of(&spec["tool"]);
        let args = spec.get("arguments").cloned().unwrap_or(json!({}));
        let talk = tokio::task::spawn_blocking(move || -> Result<Value, String> {
            let post = |body: &Value, session: Option<&str>| -> Value {
                let mut headers = extra.clone();
                headers.insert("Content-Type".into(), json!("application/json"));
                headers.insert(
                    "Accept".into(),
                    json!("application/json, text/event-stream"),
                );
                headers.insert("MCP-Protocol-Version".into(), json!(MCP_VERSION));
                if let Some(s) = session {
                    headers.insert("Mcp-Session-Id".into(), json!(s));
                }
                let req = json!({"method": "POST", "url": url, "headers": headers, "body": body.to_string()});
                crate::net::call_for(&plugin, &network, None, None, req.to_string().as_bytes())
            };
            let first = post(&initialize(), None);
            let status = first["status"].as_u64().unwrap_or(0);
            if !(200..300).contains(&status) {
                return Err(format!(
                    "the MCP server didn't answer (HTTP {status}): {}",
                    text_of(first.get("error").unwrap_or(&first["body"]))
                ));
            }
            let session = header(&first["headers"], "mcp-session-id").map(str::to_string);
            let _ = post(
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                session.as_deref(),
            );
            let res = post(&tool_call(&tool, &args), session.as_deref());
            let status = res["status"].as_u64().unwrap_or(0);
            if !(200..300).contains(&status) {
                return Err(format!(
                    "the MCP server failed the call (HTTP {status}): {}",
                    text_of(res.get("error").unwrap_or(&res["body"]))
                ));
            }
            answer_in(res["body"].as_str().unwrap_or(""), 2)
                .ok_or_else(|| "the MCP server gave no answer to the call".to_string())
        });
        tokio::select! {
            r = talk => r.map_err(|e| ExecFailure::Io(e.to_string()))?.map_err(ExecFailure::Io),
            () = cancel.cancelled() => Err(ExecFailure::Cancelled),
        }
    }
}

#[async_trait::async_trait]
impl Exec for McpExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        _progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        let spec = fill(&self.spec, &scope(job));
        let answer = if spec.get("command").is_some() {
            if !allowed(&self.allowed, &self.plugin) {
                return Err(ExecFailure::Missing(needs(&self.plugin)));
            }
            self.by_program(&spec, job, cancel).await?
        } else {
            match self.by_url(&spec, cancel).await {
                Ok(a) => a,
                Err(ExecFailure::Io(why)) => return Ok(failed(why, true, None)),
                Err(e) => return Err(e),
            }
        };
        Ok(mcp_reply(&answer, spec.get("outputs"), &self.ports))
    }

    fn ready(&self) -> Readiness {
        if self.spec.get("command").is_some() {
            let argv = argv_of(self.spec.get("command"));
            program_ready(
                &self.allowed,
                &self.plugin,
                argv.first().map(String::as_str),
            )
        } else {
            Readiness::Ready
        }
    }
}

/// The hosts a node's `http` or `mcp` url names, for checking it against `permissions.network`.
pub fn hosts_named(spec: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(u) = spec.get("url").and_then(Value::as_str)
        && !u.contains("{{")
        && let Ok(uri) = u.parse::<ureq::http::Uri>()
        && let Some(h) = uri.host()
    {
        out.insert(h.to_ascii_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc() -> Value {
        json!({
            "params": {"lang": "DE", "n": 3, "tags": ["a", "b"]},
            "settings": {"key": "k-123"},
            "inputs": {"text": "Hello world & more"},
            "resource": {"id": 7, "path": "/x/a.wav"},
        })
    }

    #[test]
    fn templates_fill_and_keep_types() {
        let s = sc();
        assert_eq!(fill_str("{{params.n}}", &s), json!(3));
        assert_eq!(fill_str("{{ params.tags }}", &s), json!(["a", "b"]));
        assert_eq!(fill_str("n={{params.n}}!", &s), json!("n=3!"));
        assert_eq!(
            fill_str("{{inputs.text | url}}", &s),
            json!("Hello%20world%20%26%20more")
        );
        assert_eq!(
            fill_str("{{params.tags | json}}", &s),
            json!("[\"a\",\"b\"]")
        );
        assert_eq!(fill_str("{{params.tags.1}}", &s), json!("b"));
        assert_eq!(fill_str("x{{nothing.here}}y", &s), json!("xy"));
        assert_eq!(fill_str("{{nothing}}", &s), Value::Null);
        assert_eq!(fill_str("open {{ only", &s), json!("open {{ only"));
        let v = fill(
            &json!({"auth": "Bearer {{settings.key}}", "list": ["{{resource.id}}"]}),
            &s,
        );
        assert_eq!(v, json!({"auth": "Bearer k-123", "list": [7]}));
    }

    #[test]
    fn http_requests_are_built() {
        let spec = json!({"url": "https://api.example.com/t", "query": {"q": "a b", "n": [1, 2]},
                          "json": {"text": ["hi"]}, "headers": {"Authorization": "K"}});
        let (r, dir) = http_request(&spec, None).unwrap_or_default();
        assert_eq!(r["method"], "POST");
        assert_eq!(r["url"], "https://api.example.com/t?q=a%20b&n=1&n=2");
        assert_eq!(r["body"], "{\"text\":[\"hi\"]}");
        assert_eq!(r["headers"]["Content-Type"], "application/json");
        assert!(dir.is_none());
        let (r, _) = http_request(&json!({"url": "https://a.b/", "form": {"x": "1 2"}}), None)
            .unwrap_or_default();
        assert_eq!(r["body"], "x=1%202");
        assert!(http_request(&json!({"url": "https://a.b/", "body_file": "input"}), None).is_err());
        let (r, dir) = http_request(
            &json!({"url": "https://a.b/", "method": "put", "body_file": "input"}),
            Some(Path::new("/data/in/song.wav")),
        )
        .unwrap_or_default();
        assert_eq!(r["method"], "PUT");
        assert_eq!(r["body_file"], "/input/song.wav");
        assert_eq!(dir, Some(PathBuf::from("/data/in")));
    }

    #[test]
    fn http_answers_become_replies() {
        let ports = vec!["text".to_string()];
        let ok = json!({"status": 200, "headers": {}, "body": "{\"t\":[{\"x\":\"hallo\"}]}"});
        let r = http_reply(&ok, Some(&json!({"text": "/t/0/x"})), &ports);
        assert_eq!(r.outputs.get("text"), Some(&json!("hallo")));
        let r = http_reply(&json!({"status": 200, "body": "plain"}), None, &ports);
        assert_eq!(r.outputs.get("text"), Some(&json!("plain")));
        let r = http_reply(
            &json!({"status": 429, "headers": {"Retry-After": "7"}, "body": ""}),
            None,
            &ports,
        );
        assert_eq!((r.retry, r.retry_after_s), (Some(true), Some(7)));
        let r = http_reply(&json!({"status": 503, "body": "down"}), None, &ports);
        assert_eq!(r.retry, Some(true));
        let r = http_reply(&json!({"status": 401, "body": "bad key"}), None, &ports);
        assert_eq!(r.retry, Some(false));
        assert!(r.error.unwrap_or_default().contains("bad key"));
        let r = http_reply(
            &json!({"status": 0, "error": "not declared", "refused": true}),
            None,
            &ports,
        );
        assert_eq!(r.retry, Some(false));
    }

    #[test]
    fn mcp_answers_are_read() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n\n";
        let a = answer_in(sse, 2).unwrap_or_default();
        let ports = vec!["text".to_string()];
        let r = mcp_reply(&a, None, &ports);
        assert_eq!(r.outputs.get("text"), Some(&json!("hi")));
        let a = json!({"id": 2, "result": {"content": [], "structuredContent": {"n": 1}}});
        assert_eq!(
            mcp_reply(&a, None, &ports).outputs.get("text"),
            Some(&json!({"n": 1}))
        );
        let a = json!({"id": 2, "result": {"content": [{"type": "text", "text": "no"}], "isError": true}});
        assert!(mcp_reply(&a, None, &ports).error.is_some());
        assert!(answer_in("{\"id\":1}", 2).is_none());
    }

    #[tokio::test]
    async fn cli_runs_a_program_with_its_arguments_filled_in() {
        let allowed: Allowed =
            std::sync::Arc::new(std::sync::RwLock::new(BTreeSet::from(["p".to_string()])));
        let spec = json!({"argv": ["sh", "-c", "printf '%s' \"$0\"", "{{params.word}}"]});
        let work = std::env::current_dir()
            .unwrap_or_default()
            .join("target-wrap-test");
        let e = CliExec::new(
            "p",
            spec,
            std::env::current_dir().unwrap_or_default(),
            Some(10.0),
            allowed.clone(),
            Default::default(),
            vec!["text".into()],
        );
        let job: Job = match serde_json::from_value(json!({
            "node": "n", "kind": "plugin.p.n", "run": "r", "item": 1, "attempt": 1,
            "resource": {"id": 1, "kind": "document"}, "inputs": {}, "params": {"word": "hi there"},
            "settings": {}, "dir": ".", "work": work.to_string_lossy(),
        })) {
            Ok(j) => j,
            Err(e) => panic!("job: {e}"),
        };
        let r = e.call(&job, &CancellationToken::new(), &|_| {}).await;
        let _ = std::fs::remove_dir_all(&work);
        let Ok(r) = r else { panic!("{r:?}") };
        assert_eq!(r.outputs.get("text"), Some(&json!("hi there")));
        let blocked: Allowed = std::sync::Arc::new(std::sync::RwLock::new(BTreeSet::new()));
        let e = CliExec::new(
            "p",
            json!({"argv": ["sh"]}),
            PathBuf::from("."),
            None,
            blocked,
            Default::default(),
            vec![],
        );
        assert!(matches!(e.ready(), Readiness::Blocked(n) if n == "plugin:p:programs"));
    }
}
