//! pytts/llm.py: chat-completion clients: any OpenAI-compatible endpoint (OpenAI, Azure OpenAI,
//! Ollama, LM Studio, llama.cpp's server, vLLM, OpenRouter, Groq...) and Anthropic's Messages API.
//! Messages and tools are OpenAI-shaped throughout; the Anthropic adapter converts. Every reply is
//! streamed (a slow local server's long answer never trips a read timeout), and every chat and
//! embeddings call goes through the gate (llmgate). Messages are Python-shaped values ([`Py`]).

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::time::{Duration, Instant};

use fusion_config::{PyError, Settings};
use pycompat::{Dict, Py};

use crate::llmgate::GATE;
use crate::py::{dict, int, s, str_or_empty};

pub const PRESETS: [(&str, &str, &[&str]); 7] = [
    ("openai", "https://api.openai.com/v1", &["OPENAI_API_KEY"]),
    ("azure", "", &["AZURE_OPENAI_API_KEY"]),
    (
        "anthropic",
        "https://api.anthropic.com/v1",
        &["ANTHROPIC_API_KEY"],
    ),
    (
        "openrouter",
        "https://openrouter.ai/api/v1",
        &["OPENROUTER_API_KEY"],
    ),
    ("ollama", "http://localhost:11434/v1", &[]),
    ("lmstudio", "http://localhost:1234/v1", &[]),
    ("custom", "", &[]),
];
pub const LOCAL: [&str; 3] = ["ollama", "lmstudio", BUILTIN];
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
const RETRY_STATUS: [u16; 12] = [408, 409, 425, 429, 500, 502, 503, 504, 520, 522, 524, 529];

/// Fusion's own model (a small chat model it runs itself, on this computer): the provider's name in Settings › AI.
pub const BUILTIN: &str = "fusion";
/// The model it runs (fusion-candle's chat::MODEL).
pub const BUILTIN_MODEL: &str = "qwen2.5-1.5b-instruct";
/// How what its server says ends while a model's files come or it's loaded (503): it answers in a while, by itself.
pub const COMES_BY_ITSELF: &str = "Fusion tries again by itself";
/// The tokens it reads at most, prompt and reply together (fusion-candle's chat::CONTEXT).
pub const BUILTIN_CONTEXT: u64 = 8192;

/// The names of Fusion's own other models (the larger one, those you taught) by their endpoints' ids.
type OwnNamed = fn(&str) -> Option<String>;
static OWN_NAMED: std::sync::OnceLock<OwnNamed> = std::sync::OnceLock::new();

pub fn set_own_named(f: OwnNamed) {
    let _ = OWN_NAMED.set(f);
}

/// The model of Fusion's own an endpoint's id stands for. None: it's none of them.
pub fn own_named(id: &str) -> Option<String> {
    OWN_NAMED.get().and_then(|f| f(id))
}

/// Starts (once) the loopback server that answers for Fusion's own model: its base URL and the key it takes.
pub type BuiltinServer = fn() -> Result<(String, String), String>;
static BUILTIN_SERVER: std::sync::OnceLock<BuiltinServer> = std::sync::OnceLock::new();

/// The binary hands over how its own model is reached; without it, the `fusion` provider isn't there.
pub fn set_builtin(f: BuiltinServer) {
    let _ = BUILTIN_SERVER.set(f);
}

/// Whether Fusion's own model can be used here: the binary has it, and FUSION_BUILTIN_AI isn't 0 (tests, CI).
pub fn builtin_available() -> bool {
    BUILTIN_SERVER.get().is_some()
        && std::env::var("FUSION_BUILTIN_AI").map_or(true, |v| v.trim() != "0")
}

/// Whether these settings mean Fusion's own model: it was picked, or AI isn't set up at all (no provider other
/// than the default OpenAI, no server address and no key anywhere), so AI features work with nothing to set up.
pub fn uses_builtin(provider: &str, base_url: &str, key: &str) -> bool {
    if !builtin_available() {
        return false;
    }
    let p = pycompat::lower(pycompat::strip(provider));
    p == BUILTIN
        || ((p.is_empty() || p == "openai")
            && pycompat::strip(base_url).is_empty()
            && api_key("openai", key).is_empty())
}

/// Fusion's own model's base URL and key, its server started on first use.
pub fn builtin_server() -> Result<(String, String), String> {
    match BUILTIN_SERVER.get() {
        Some(start) if builtin_available() => start(),
        _ => Err("Fusion's own model isn't in this build (or FUSION_BUILTIN_AI is 0)".into()),
    }
}

pub fn provider_names() -> Vec<String> {
    PRESETS.iter().map(|p| p.0.to_string()).collect()
}

fn preset(
    provider: &str,
) -> Option<&'static (&'static str, &'static str, &'static [&'static str])> {
    PRESETS.iter().find(|p| p.0 == provider)
}

/// `LLMError`: retryable when trying again can mend it; retry_after, how long the server asked.
#[derive(Debug, Clone, Default)]
pub struct LlmError {
    pub message: String,
    pub status: u16,
    pub tools_unsupported: bool,
    pub retryable: bool,
    pub retry_after: Option<f64>,
    /// No connection was made at all: refused, no route to the host, its name not found, or no answer to the connect
    /// in time (the server isn't running, or isn't there). Not set for a connection made and then dropped, stalled or
    /// cut off, nor for an HTTP error (Fusion's flows wait for such a server instead of failing: [`never_connected`]).
    pub unreachable: bool,
    /// A paid call held back by an AI budget (ADR-065): Some(true) waits for room, Some(false) fails.
    pub over_budget: Option<bool>,
}

impl LlmError {
    pub fn new(m: impl Into<String>) -> LlmError {
        LlmError {
            message: m.into(),
            ..LlmError::default()
        }
    }

    fn retry(m: impl Into<String>) -> LlmError {
        LlmError {
            message: m.into(),
            retryable: true,
            ..LlmError::default()
        }
    }

    pub fn py(&self) -> PyError {
        PyError::new("LLMError", self.message.clone())
    }
}

impl From<LlmError> for PyError {
    fn from(e: LlmError) -> PyError {
        e.py()
    }
}

/// `retry_after(value)`: a Retry-After header: seconds, or an HTTP date.
pub fn retry_after(value: Option<&str>) -> Option<f64> {
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    if let Ok(x) = pycompat::float_from_str(v) {
        return Some(x.max(0.0));
    }
    crate::fileresponse::parse_http_date(Some(v)).map(|t| (t - crate::graph::now()).max(0.0))
}

/// Whether a request to `url` failed before any connection was made: refused, no route to the host or its network,
/// its name not found, or no answer to the connect in time. By ureq's error kinds, not its words; a name that doesn't
/// resolve comes from the system's resolver as an I/O error of no kind of its own, so an I/O error of another kind
/// than a connection's own troubles is one only when the host's name has no address now.
pub fn never_connected(e: &ureq::Error, url: &str) -> bool {
    use std::io::ErrorKind as K;
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        ureq::Error::Io(io) => match io.kind() {
            K::ConnectionRefused
            | K::HostUnreachable
            | K::NetworkUnreachable
            | K::NetworkDown
            | K::AddrNotAvailable => true,
            // a connection's own troubles: it was made
            K::ConnectionReset
            | K::ConnectionAborted
            | K::NotConnected
            | K::BrokenPipe
            | K::UnexpectedEof
            | K::TimedOut
            | K::WouldBlock
            | K::Interrupted
            | K::WriteZero
            | K::InvalidData => false,
            _ => !resolves(url),
        },
        _ => false,
    }
}

/// Whether `url`'s host has an address (an IP address always has; a URL that can't be read: taken as yes).
fn resolves(url: &str) -> bool {
    use std::net::ToSocketAddrs;
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return true;
    };
    let Some(host) = uri.host() else {
        return true;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("https") {
            443
        } else {
            80
        });
    (host, port)
        .to_socket_addrs()
        .is_ok_and(|mut found| found.next().is_some())
}

/// `api_key(provider, configured)`.
pub fn api_key(provider: &str, configured: &str) -> String {
    if !configured.is_empty() {
        return configured.to_string();
    }
    let mut names = vec!["PYTTS_AI_API_KEY"];
    if let Some(p) = preset(provider) {
        names.extend(p.2.iter().copied());
    }
    for n in names {
        if let Ok(v) = std::env::var(n)
            && !v.is_empty()
        {
            return v;
        }
    }
    String::new()
}

/// `normalize_url(provider, url)`: a bare server address gets the API path the provider serves.
pub fn normalize_url(provider: &str, url: &str) -> String {
    let mut u = pycompat::strip(url).trim_end_matches('/').to_string();
    if !u.is_empty() && !u.contains("://") {
        let local = pycompat::re!(r"^(localhost|127\.|\[::1\]|0\.0\.0\.0)")
            .search(&u)
            .is_some();
        u = format!("{}{u}", if local { "http://" } else { "https://" });
    }
    if !u.is_empty() && provider != "azure" {
        let path = u.split_once("://").map_or("", |(_, rest)| rest);
        let path = path.find('/').map_or("", |k| &path[k..]);
        let path = path.split(['?', '#']).next().unwrap_or("");
        if path.is_empty() || path == "/" {
            u.push_str("/v1");
        }
    }
    u
}

/// `strip_think(text)`: the answer without a leading <think>...</think>.
pub fn strip_think(text: &str) -> String {
    if !text.trim_start().starts_with("<think>") {
        return text.to_string();
    }
    if !text.contains("</think>") {
        return String::new();
    }
    let t = pycompat::re!(r"^\s*<think>.*?(?:</think>\s*|$)", pycompat::re::DOTALL).sub_with(
        text,
        1,
        |_| String::new(),
    );
    pycompat::strip(&t).to_string()
}

/// `ThinkFilter`: streamed text passed on, a leading <think>...</think> block held back.
pub struct ThinkFilter<'a> {
    out: Option<&'a mut dyn FnMut(&str)>,
    buf: String,
    state: &'static str,
}

impl<'a> ThinkFilter<'a> {
    pub fn new(out: Option<&'a mut dyn FnMut(&str)>) -> ThinkFilter<'a> {
        ThinkFilter {
            out,
            buf: String::new(),
            state: "start",
        }
    }

    fn emit(&mut self, text: &str) {
        if !text.is_empty()
            && let Some(f) = self.out.as_mut()
        {
            f(text);
        }
    }

    pub fn feed(&mut self, piece: &str) {
        if self.state == "pass" {
            self.emit(piece);
            return;
        }
        if self.state == "lead" {
            let p = piece.trim_start();
            if !p.is_empty() {
                self.state = "pass";
                let p = p.to_string();
                self.emit(&p);
            }
            return;
        }
        self.buf.push_str(piece);
        if self.state == "start" {
            let head = self.buf.trim_start();
            if head.is_empty() || (head.chars().count() < 7 && "<think>".starts_with(head)) {
                return; // could still turn into <think>
            }
            if !head.starts_with("<think>") {
                self.state = "pass";
                let text = std::mem::take(&mut self.buf);
                self.emit(&text);
                return;
            }
            self.state = "inside";
        }
        if let Some(end) = self.buf.find("</think>") {
            let rest = self.buf[end + "</think>".len()..].trim_start().to_string();
            self.state = if rest.is_empty() { "lead" } else { "pass" };
            self.buf.clear();
            self.emit(&rest);
        }
    }

    pub fn flush(&mut self) {
        if self.state == "start" {
            let b = std::mem::take(&mut self.buf);
            self.emit(&b);
        }
        self.buf.clear();
    }
}

/// `_short(text, n)`: an error's own message, on one line.
pub fn short(text: &str, n: usize) -> String {
    let t = pycompat::split_words(text).join(" ");
    let t = match pycompat::json_loads(&t) {
        Ok(Py::Dict(d)) => {
            let err = d.get_str("error").cloned().unwrap_or(Py::Dict(d.clone()));
            match &err {
                Py::Dict(e) => e.get_str("message").map_or(t.clone(), |m| m.to_str()),
                other => other.to_str(),
            }
        }
        Ok(other) if !matches!(other, Py::Dict(_)) => other.to_str(),
        _ => t,
    };
    t.chars().take(n).collect()
}

fn text_of(content: &Py) -> String {
    match content {
        Py::List(parts) => parts
            .iter()
            .filter(|p| matches!(p, Py::Dict(_)))
            .map(|p| str_or_empty(crate::py::get_or_none(p, "text")))
            .collect(),
        Py::None => String::new(),
        other if !other.truthy() => String::new(),
        other => other.to_str(),
    }
}

/// `_args(raw)`: a tool call's arguments as a dict.
fn args_of(raw: &Py) -> Py {
    if matches!(raw, Py::Dict(_)) {
        return raw.clone();
    }
    let text = if raw.truthy() {
        raw.to_str()
    } else {
        "{}".into()
    };
    match pycompat::json_loads(&text) {
        Ok(Py::Dict(d)) => Py::Dict(d),
        Ok(v) => dict([("value", v)]),
        Err(_) => dict([("_raw", raw.clone())]),
    }
}

/// A tool call the model asked for.
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Py,
}

/// `Reply`.
#[derive(Debug, Clone)]
pub struct Reply {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Py,
    pub model: String,
    pub finish: String,
}

impl Reply {
    /// This reply as an assistant message, to continue the conversation.
    pub fn message(&self) -> Py {
        let mut d = Dict::new();
        crate::db::set(&mut d, "role", s("assistant"));
        crate::db::set(&mut d, "content", s(self.content.clone()));
        if !self.tool_calls.is_empty() {
            let calls: Vec<Py> = self
                .tool_calls
                .iter()
                .map(|c| {
                    dict([
                        ("id", s(c.id.clone())),
                        ("type", s("function")),
                        (
                            "function",
                            dict([
                                ("name", s(c.name.clone())),
                                ("arguments", s(crate::db::dumps(&c.arguments))),
                            ]),
                        ),
                    ])
                })
                .collect();
            crate::db::set(&mut d, "tool_calls", Py::List(calls));
        }
        Py::Dict(d)
    }
}

/// One OpenAI-style content part as an Anthropic block: text as text, an `image_url` data URL as a base64 image;
/// a picture by web address as a URL image; anything else left out.
fn anthropic_part(p: &Py) -> Option<Py> {
    let g = |m: &Py, k: &str| crate::py::get_or_none(m, k).clone();
    match g(p, "type").str_value() {
        Some("text") => Some(dict([("type", s("text")), ("text", g(p, "text"))])),
        Some("image_url") => {
            let url = g(&g(p, "image_url"), "url").to_str();
            let source = match url
                .strip_prefix("data:")
                .and_then(|rest| rest.split_once(";base64,"))
            {
                Some((mime, data)) => dict([
                    ("type", s("base64")),
                    ("media_type", s(mime)),
                    ("data", s(data)),
                ]),
                None if url.starts_with("https://") || url.starts_with("http://") => {
                    dict([("type", s("url")), ("url", s(url))])
                }
                None => return None,
            };
            Some(dict([("type", s("image")), ("source", source)]))
        }
        _ => None,
    }
}

/// `_to_anthropic(messages)`: (system text, Anthropic messages with tool_use / tool_result blocks).
fn to_anthropic(messages: &[Py]) -> (String, Vec<Py>) {
    let g = |m: &Py, k: &str| crate::py::get_or_none(m, k).clone();
    let system: Vec<String> = messages
        .iter()
        .filter(|m| g(m, "role").str_value() == Some("system") && g(m, "content").truthy())
        .map(|m| g(m, "content").to_str())
        .collect();
    let mut out: Vec<(String, Vec<Py>)> = Vec::new();
    let mut push = |role: &str, blocks: Vec<Py>| match out.last_mut() {
        Some((r, b)) if r == role => b.extend(blocks),
        _ => out.push((role.to_string(), blocks)),
    };
    for m in messages {
        let role = g(m, "role").to_str();
        if role == "system" {
            continue;
        }
        if role == "tool" {
            let content = g(m, "content");
            push(
                "user",
                vec![dict([
                    ("type", s("tool_result")),
                    ("tool_use_id", g(m, "tool_call_id")),
                    ("content", if content.truthy() { content } else { s("") }),
                ])],
            );
            continue;
        }
        let mut blocks = Vec::new();
        match g(m, "content") {
            // OpenAI-style parts (text, and pictures as `image_url` data URLs): Anthropic's text and image blocks
            Py::List(parts) => blocks.extend(parts.iter().filter_map(anthropic_part)),
            c if c.truthy() => blocks.push(dict([("type", s("text")), ("text", c)])),
            _ => {}
        }
        if let Py::List(calls) = g(m, "tool_calls") {
            for c in calls {
                let f = g(&c, "function");
                blocks.push(dict([
                    ("type", s("tool_use")),
                    ("id", g(&c, "id")),
                    ("name", g(&f, "name")),
                    ("input", args_of(&g(&f, "arguments"))),
                ]));
            }
        }
        if !blocks.is_empty() {
            push(
                if role == "assistant" {
                    "assistant"
                } else {
                    "user"
                },
                blocks,
            );
        }
    }
    (
        system.join("\n\n"),
        out.into_iter()
            .map(|(r, b)| dict([("role", s(r)), ("content", Py::List(b))]))
            .collect(),
    )
}

/// `estimate_tokens(text)`: about 3.5 characters a token.
pub fn estimate_tokens(text: &str) -> i64 {
    (text.chars().count() as f64 / 3.5) as i64 + 1
}

/// A body read line by line (server-sent events), or whole.
struct Answer {
    ctype: String,
    reader: BufReader<Box<dyn Read + Send>>,
}

/// `Client`.
#[derive(Debug, Clone)]
pub struct Client {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub key: String,
    pub api_version: String,
    pub timeout: f64,
    pub temperature: f64,
    pub max_tokens: i64,
    pub reasoning: String,
    /// Ask for the tokens used in streamed answers too (OpenAI-compatible `stream_options.include_usage`,
    /// dropped when a server refuses it; Anthropic's stream events), so `tokens` counts them. Off unless
    /// set: requests are as they always were.
    pub stream_usage: bool,
    /// Tokens the provider said its answers to this client took (prompt, completion), summed.
    pub tokens: (i64, i64),
    /// The last chat's error as it was (its status and Retry-After), for callers that get it back as a
    /// `PyError` (ai.rs's workflows); None after a chat that went through.
    pub last_error: Option<LlmError>,
    /// A whole answer's body must have come in this many seconds (None: no limit, as always), so a
    /// server that stops sending mid-answer ends the call.
    pub body_timeout: Option<f64>,
    /// Which endpoint this is for the AI spend ledger (ADR-065): `main` (Settings › AI) when empty.
    pub endpoint: String,
    /// The flow context its calls are counted in (ADR-065); None: the task's (`fusion_spend::scoped`), else the
    /// app's own AI work.
    pub spend: Option<fusion_spend::Scope>,
    dropped: HashSet<String>,
    token_field: String,
    context: Option<Option<i64>>,
}

/// Whether a message carries a picture.
fn has_picture(m: &Py) -> bool {
    matches!(crate::py::get_or_none(m, "content"), Py::List(parts)
        if parts.iter().any(|p| crate::py::get_or_none(p, "type").to_str().starts_with("image")))
}

/// Characters of a call's prompt (its messages and tools as JSON), to guess its tokens before it is sent.
fn prompt_chars(messages: &[Py], tools: Option<&[Py]>) -> usize {
    let n = |v: &[Py]| {
        pycompat::to_json(&Py::List(v.to_vec()))
            .to_string()
            .chars()
            .count()
    };
    n(messages) + tools.map_or(0, n)
}

/// What the provider billed for a call, when its `usage` says (OpenRouter's `cost`, in USD; ADR-112).
pub fn usage_cost(usage: &Py) -> Option<f64> {
    match crate::py::get_or_none(usage, "cost") {
        Py::Float(f) if f.is_finite() && *f >= 0.0 => Some(*f),
        v @ Py::Int(_) => crate::db::i(v).filter(|n| *n >= 0).map(|n| n as f64),
        _ => None,
    }
}

/// The tokens an answer's `usage` says it took (prompt, completion): OpenAI's `prompt_tokens` and
/// `completion_tokens`, Anthropic's `input_tokens` (with its cache's) and `output_tokens`. None when it
/// says neither.
pub fn usage_tokens(usage: &Py) -> Option<(i64, i64)> {
    let n = |k: &str| crate::db::i(crate::py::get_or_none(usage, k));
    let input = n("prompt_tokens").or_else(|| {
        let base = n("input_tokens")?;
        Some(
            base + n("cache_creation_input_tokens").unwrap_or(0)
                + n("cache_read_input_tokens").unwrap_or(0),
        )
    });
    let output = n("completion_tokens").or_else(|| n("output_tokens"));
    match (input, output) {
        (None, None) => None,
        (i, o) => Some((i.unwrap_or(0), o.unwrap_or(0))),
    }
}

impl Client {
    #[expect(clippy::too_many_arguments, reason = "the original's constructor")]
    pub fn new(
        provider: &str,
        base_url: &str,
        model: &str,
        key: &str,
        api_version: &str,
        timeout: f64,
        temperature: f64,
        max_tokens: i64,
        reasoning: &str,
    ) -> Result<Client, LlmError> {
        if uses_builtin(provider, base_url, key) {
            let (base, key) = builtin_server().map_err(LlmError::new)?;
            let model = if pycompat::lower(pycompat::strip(provider)) == BUILTIN
                && !model.trim().is_empty()
            {
                model.trim()
            } else {
                BUILTIN_MODEL
            };
            let mut c = Client::new(
                "lmstudio",
                &base,
                model,
                &key,
                api_version,
                timeout,
                temperature,
                max_tokens,
                reasoning,
            )?;
            c.provider = BUILTIN.to_string();
            return Ok(c);
        }
        let given = provider;
        let provider = if provider.is_empty() {
            "openai".to_string()
        } else {
            pycompat::lower(provider)
        };
        let Some(p) = preset(&provider) else {
            return Err(LlmError::new(format!(
                "unknown ai_provider {}: {}",
                pycompat::str_repr(given),
                provider_names().join(", ")
            )));
        };
        let base = if base_url.is_empty() { p.1 } else { base_url };
        Ok(Client {
            base_url: normalize_url(&provider, base),
            key: api_key(&provider, key),
            token_field: if matches!(provider.as_str(), "openai" | "azure") {
                "max_completion_tokens".into()
            } else {
                "max_tokens".into()
            },
            provider,
            model: model.to_string(),
            api_version: api_version.to_string(),
            timeout,
            temperature,
            max_tokens,
            reasoning: pycompat::lower(pycompat::strip(if reasoning.is_empty() {
                "auto"
            } else {
                reasoning
            })),
            stream_usage: false,
            tokens: (0, 0),
            last_error: None,
            body_timeout: None,
            endpoint: String::new(),
            spend: None,
            dropped: HashSet::new(),
            context: None,
        })
    }

    /// `Client.from_settings(cfg)` (the gate set as the settings are now).
    pub fn from_settings(cfg: &Settings) -> Result<Client, LlmError> {
        GATE.configure(cfg);
        let t = |k: &str| str_or_empty(cfg.get(k));
        let f = |k: &str, d: f64| crate::py::number(cfg.get(k)).unwrap_or(d);
        Client::new(
            &t("ai_provider"),
            &t("ai_base_url"),
            &t("ai_model"),
            &t("ai_api_key"),
            &t("ai_api_version"),
            f("ai_timeout", 180.0),
            f("ai_temperature", 0.2),
            f("ai_max_tokens", 2000.0) as i64,
            &t("ai_reasoning"),
        )
    }

    /// `effort()`: reasoning_effort to send.
    pub fn effort(&self) -> Option<String> {
        let r = match self.reasoning.as_str() {
            "off" | "false" | "no" | "0" | "none" => "none",
            "" | "auto" => {
                if LOCAL.contains(&self.provider.as_str()) {
                    "none"
                } else {
                    ""
                }
            }
            other => other,
        };
        (!r.is_empty()).then(|| r.to_string())
    }

    /// `problem()`: why this client can't be used yet ('' when it can).
    pub fn problem(&self) -> String {
        if self.base_url.is_empty() {
            return if self.provider == "azure" {
                "ai_base_url isn't set (Azure: https://<resource>.openai.azure.com/openai/deployments/<deployment>)".into()
            } else {
                "ai_base_url isn't set".into()
            };
        }
        if self.model.is_empty() && self.provider != "azure" {
            return "ai_model isn't set (fusion ai models lists what the provider offers)".into();
        }
        if self.key.is_empty()
            && matches!(
                self.provider.as_str(),
                "openai" | "azure" | "anthropic" | "openrouter"
            )
        {
            let mut env = vec!["PYTTS_AI_API_KEY"];
            env.extend(
                preset(&self.provider)
                    .map_or(&[][..], |p| p.2)
                    .iter()
                    .copied(),
            );
            return format!(
                "no API key: set {}, or ai_api_key (the web UI's settings keep it in secrets.yml)",
                env.join(" or ")
            );
        }
        String::new()
    }

    pub fn describe(&self) -> String {
        let model = if !self.model.is_empty() {
            self.model.clone()
        } else if self.provider == "azure" {
            "(deployment)".into()
        } else {
            "(no model)".into()
        };
        format!("{model} via {} at {}", self.provider, self.base_url)
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("User-Agent".into(), "pytts".into()),
        ];
        match self.provider.as_str() {
            "anthropic" => {
                h.push(("x-api-key".into(), self.key.clone()));
                h.push(("anthropic-version".into(), ANTHROPIC_VERSION.into()));
            }
            "azure" => h.push(("api-key".into(), self.key.clone())),
            _ if !self.key.is_empty() => {
                h.push(("Authorization".into(), format!("Bearer {}", self.key)))
            }
            _ => {}
        }
        if self.provider == "openrouter" {
            h.push(("HTTP-Referer".into(), "https://github.com/pytts".into()));
            h.push(("X-Title".into(), "pytts".into()));
        }
        h
    }

    fn url(&self, path: &str) -> String {
        let mut url = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        if self.provider == "azure" && !self.base_url.contains("/openai/v1") {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&format!(
                "api-version={}",
                crate::storage::quote(&self.api_version)
            ));
        }
        url
    }

    fn agent(&self, quick: bool) -> ureq::Agent {
        let t = if quick {
            self.timeout.min(20.0)
        } else {
            self.timeout
        };
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs_f64(t.max(1.0))))
            .timeout_recv_response(Some(Duration::from_secs_f64(t.max(1.0))))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            );
        let config = match self.body_timeout.filter(|_| !quick) {
            Some(b) => config.timeout_recv_body(Some(Duration::from_secs_f64(b.max(1.0)))),
            None => config,
        };
        config.build().into()
    }

    /// `_request(path, body)`: one request; trouble trying again can mend is a retryable error.
    fn request(&self, path: &str, body: Option<&Py>) -> Result<Answer, LlmError> {
        let url = self.url(path);
        let agent = self.agent(false);
        let sent = match body {
            Some(b) => {
                let mut r = agent.post(&url);
                for (k, v) in self.headers() {
                    r = r.header(&k, &v);
                }
                r.send(crate::db::dumps(b).as_bytes())
            }
            None => {
                let mut r = agent.get(&url);
                for (k, v) in self.headers() {
                    r = r.header(&k, &v);
                }
                r.call()
            }
        };
        let resp = match sent {
            Ok(r) => r,
            Err(e) => {
                let text = e.to_string();
                let settled = text.to_lowercase().contains("certificate");
                return Err(LlmError {
                    message: format!("can't reach {}: {text}", self.base_url),
                    retryable: !settled,
                    unreachable: never_connected(&e, &url),
                    ..LlmError::default()
                });
            }
        };
        let status = resp.status().as_u16();
        let header = |k: &str| {
            resp.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let ctype = header("content-type").unwrap_or_default();
        let after = header("retry-after");
        let reader: Box<dyn Read + Send> = Box::new(resp.into_body().into_reader());
        if status >= 400 {
            let mut buf = Vec::new();
            let _ = reader.take(64 * 1024).read_to_end(&mut buf);
            let text: String = String::from_utf8_lossy(&buf).chars().take(2000).collect();
            if RETRY_STATUS.contains(&status) {
                let what = match status {
                    429 => "is rate-limiting",
                    503 | 529 => "is busy",
                    _ => "had trouble",
                };
                return Err(LlmError {
                    message: format!("{} {what} ({status}): {}", self.provider, short(&text, 160)),
                    status,
                    retryable: true,
                    retry_after: retry_after(after.as_deref()),
                    ..LlmError::default()
                });
            }
            let low = text.to_lowercase();
            let no_tools = matches!(status, 400 | 404 | 422)
                && low.contains("tool")
                && [
                    "support",
                    "not allowed",
                    "unknown",
                    "invalid",
                    "unrecognized",
                    "does not",
                ]
                .iter()
                .any(|w| low.contains(w));
            return Err(LlmError {
                message: format!("{} answered {status}: {}", self.provider, short(&text, 300)),
                status,
                tools_unsupported: no_tools,
                ..LlmError::default()
            });
        }
        Ok(Answer {
            ctype,
            reader: BufReader::new(reader),
        })
    }

    fn read_json(a: Answer) -> Result<Py, LlmError> {
        let mut text = String::new();
        let mut r = a.reader;
        r.read_to_string(&mut text)
            .map_err(|e| LlmError::retry(format!("the answer was cut off ({e})")))?;
        Ok(
            pycompat::json_loads(if text.is_empty() { "{}" } else { &text })
                .unwrap_or(Py::Dict(Dict::new())),
        )
    }

    /// `_json(url, body)`: a quick side request (no retries), e.g. an Ollama server's own API.
    fn side_json(&self, url: &str, body: Option<&Py>) -> Result<Py, LlmError> {
        let agent = self.agent(true);
        let sent = match body {
            Some(b) => {
                let mut r = agent.post(url);
                for (k, v) in self.headers() {
                    r = r.header(&k, &v);
                }
                r.send(crate::db::dumps(b).as_bytes())
            }
            None => {
                let mut r = agent.get(url);
                for (k, v) in self.headers() {
                    r = r.header(&k, &v);
                }
                r.call()
            }
        };
        let resp = sent.map_err(|e| LlmError::new(e.to_string()))?;
        Self::read_json(Answer {
            ctype: String::new(),
            reader: BufReader::new(Box::new(resp.into_body().into_reader())),
        })
    }

    /// `server_context()`: the context an Ollama server runs this model with, when it says.
    pub fn server_context(&mut self) -> Option<i64> {
        if let Some(c) = self.context {
            return c;
        }
        self.context = Some(None);
        if self.provider == BUILTIN {
            self.context = Some(i64::try_from(BUILTIN_CONTEXT).ok());
            return self.context.flatten();
        }
        if self.provider != "ollama" || self.model.is_empty() {
            return None;
        }
        let root = pycompat::re!(r"/v1/?$").sub_with(&self.base_url, 1, |_| String::new());
        let found = (|| -> Option<i64> {
            let doc = self
                .side_json(
                    &format!("{root}/api/show"),
                    Some(&dict([("model", s(self.model.clone()))])),
                )
                .ok()?;
            for line in str_or_empty(crate::py::get_or_none(&doc, "parameters")).lines() {
                let (k, v) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
                if k == "num_ctx" && pycompat::str_is_digit(v.trim()) {
                    return v.trim().parse().ok();
                }
            }
            let ps = self.side_json(&format!("{root}/api/ps"), None).ok()?;
            if let Py::List(models) = crate::py::get_or_none(&ps, "models") {
                for m in models {
                    let names = [
                        crate::py::get_or_none(m, "name").to_str(),
                        crate::py::get_or_none(m, "model").to_str(),
                    ];
                    let ctx = crate::py::get_or_none(m, "context_length");
                    if names.contains(&self.model) && ctx.truthy() {
                        return crate::db::i(ctx);
                    }
                }
            }
            None
        })();
        self.context = Some(found);
        found
    }

    /// `context_tokens(configured)`: the context to plan for.
    pub fn context_tokens(&mut self, configured: i64) -> i64 {
        match self.server_context() {
            Some(sv) if sv != 0 => configured.min(sv),
            _ => configured,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let t = GATE.call_timeout();
        (t > 0.0).then(|| Instant::now() + Duration::from_secs_f64(t))
    }

    fn past(deadline: Option<Instant>) -> Result<(), LlmError> {
        if deadline.is_some_and(|d| Instant::now() > d) {
            return Err(LlmError::retry(format!(
                "no complete answer in {:.0} s (ai_call_timeout): given up",
                GATE.call_timeout()
            )));
        }
        Ok(())
    }

    /// `models()`: what the provider offers.
    pub fn models(&self) -> Result<Vec<String>, LlmError> {
        if self.provider == "azure" {
            return Ok(vec![
                self.base_url
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_string(),
            ]);
        }
        let doc = Self::read_json(self.request("models", None)?)?;
        let mut items = crate::py::get_or_none(&doc, "data").clone();
        if !items.truthy() {
            items = crate::py::get_or_none(&doc, "models").clone();
        }
        let mut out: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        if let Py::List(v) = items {
            for m in v {
                if let Py::Dict(_) = m {
                    let id = crate::py::get_or_none(&m, "id");
                    let name = if id.truthy() {
                        id.clone()
                    } else {
                        crate::py::get_or_none(&m, "name").clone()
                    };
                    if name.truthy() {
                        out.insert(name.to_str());
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    /// `embed(texts, model)`: vectors from the provider's embeddings endpoint.
    pub fn embed(&self, texts: &[String], model: &str) -> Result<Vec<Vec<f64>>, LlmError> {
        if self.provider == "anthropic" {
            return Err(LlmError::new(
                "Anthropic has no embeddings API: set embed_provider to fastembed",
            ));
        }
        // hidden numbers stay here (ADR-148)
        let texts: Vec<String> = if self.is_here() {
            texts.to_vec()
        } else {
            texts
                .iter()
                .map(|t| fusion_config::screen::clean(t.clone()))
                .collect()
        };
        let texts = texts.as_slice();
        let body = dict([("model", s(model)), ("input", crate::py::strs(texts))]);
        let doc = GATE.run(
            || Self::read_json(self.request("embeddings", Some(&body))?),
            &format!(
                "embeddings of {} passage{}",
                texts.len(),
                if texts.len() != 1 { "s" } else { "" }
            ),
            "embed",
            None,
        )?;
        let mut data: Vec<Py> = match crate::py::get_or_none(&doc, "data") {
            Py::List(v) => v.clone(),
            _ => Vec::new(),
        };
        data.sort_by_key(|d| crate::db::i(crate::py::get_or_none(d, "index")).unwrap_or(0));
        let vecs: Vec<Option<Vec<f64>>> = data
            .iter()
            .map(|d| match crate::py::get_or_none(d, "embedding") {
                Py::List(v) if !v.is_empty() => Some(
                    v.iter()
                        .map(|x| crate::py::number(x).unwrap_or(0.0))
                        .collect(),
                ),
                _ => None,
            })
            .collect();
        if vecs.len() != texts.len() || vecs.iter().any(Option::is_none) {
            return Err(LlmError::new(format!(
                "{} gave no embeddings for {model} (is it an embedding model?)",
                self.provider
            )));
        }
        Ok(vecs.into_iter().flatten().collect())
    }

    /// `chat(messages, tools, on_text, max_tokens, temperature, what)`: one completion, through the
    /// gate. on_text hears each piece of the answer as it comes; tried again after some of it came,
    /// the job hears "restart".
    pub fn chat(
        &mut self,
        messages: &[Py],
        tools: Option<&[Py]>,
        mut on_text: Option<&mut dyn FnMut(&str)>,
        max_tokens: Option<i64>,
        temperature: Option<f64>,
        what: &str,
    ) -> Result<Reply, LlmError> {
        let problem = self.problem();
        if !problem.is_empty() {
            return Err(LlmError::new(problem));
        }
        // AI spend (ADR-065): held back when a paid call could cross a budget, written down after
        let target = self.spend_target();
        let scope = self
            .spend
            .clone()
            .or_else(fusion_spend::current)
            .unwrap_or_else(|| fusion_spend::Scope::default().with_source("app"));
        // hidden numbers stay here, and a picture of a document that shows one isn't sent (ADR-148)
        let cleaned: Vec<Py>;
        let messages = if self.is_here() {
            messages
        } else {
            if fusion_config::screen::stays(scope.resource) && messages.iter().any(has_picture) {
                let e = LlmError::new(fusion_config::screen::PICTURE);
                self.last_error = Some(e.clone());
                return Err(e);
            }
            cleaned = messages.iter().map(fusion_config::screen::py).collect();
            cleaned.as_slice()
        };
        let tokens_in = fusion_spend::estimate_tokens(prompt_chars(messages, tools));
        let tokens_out = max_tokens.unwrap_or(self.max_tokens).max(0) as u64;
        let ticket = match fusion_spend::guard(&scope, &target, tokens_in, tokens_out) {
            Ok(t) => t,
            Err(over) => {
                let e = LlmError {
                    message: over.message(),
                    over_budget: Some(over.queue),
                    ..LlmError::default()
                };
                self.last_error = Some(e.clone());
                return Err(e);
            }
        };
        let came = std::cell::Cell::new(false);
        let mut again = || {
            if came.get()
                && let Some(c) = crate::llmgate::caller()
                && let Some(n) = c.note.as_ref()
            {
                n(dict([("type", s("restart"))])); // what was shown of the answer goes
            }
            came.set(false);
        };
        let this = std::cell::RefCell::new(self);
        let out = GATE.run(
            || {
                let deadline = this.borrow().deadline();
                let has_text = on_text.is_some();
                let mut shown = |piece: &str| {
                    came.set(true);
                    if let Some(f) = on_text.as_mut() {
                        f(piece);
                    }
                };
                let mut me = this.borrow_mut();
                me.chat_once(
                    messages,
                    tools,
                    if has_text { Some(&mut shown) } else { None },
                    max_tokens,
                    temperature,
                    deadline,
                )
            },
            what,
            "chat",
            Some(&mut again),
        );
        {
            let mut me = this.borrow_mut();
            match &out {
                Ok(r) => {
                    me.last_error = None;
                    let (i, o) = match usage_tokens(&r.usage) {
                        Some((i, o)) => {
                            me.tokens.0 += i;
                            me.tokens.1 += o;
                            (i.max(0) as u64, o.max(0) as u64)
                        }
                        // the server said nothing: about what was sent and what came back
                        None => (
                            tokens_in,
                            fusion_spend::estimate_tokens(r.content.chars().count()),
                        ),
                    };
                    // a router that bills each call says what it charged (OpenRouter's `usage.cost`, USD):
                    // the bill is written, not the table's estimate (ADR-112)
                    match usage_cost(&r.usage) {
                        Some(billed) => {
                            fusion_spend::record_billed(&scope, &target, i, o, billed, ticket)
                        }
                        None => fusion_spend::record(&scope, &target, i, o, ticket),
                    }
                }
                Err(e) => me.last_error = Some(e.clone()),
            }
        }
        out
    }

    /// Whether its model runs on this computer or the owner's network, so nothing leaves.
    fn is_here(&self) -> bool {
        self.provider == BUILTIN || fusion_spend::prices::is_local(&self.provider, &self.base_url)
    }

    /// What its calls are made to, as the AI spend ledger names it.
    pub fn spend_target(&self) -> fusion_spend::Target {
        fusion_spend::Target::new(
            if self.endpoint.is_empty() {
                "main"
            } else {
                &self.endpoint
            },
            &self.provider,
            &self.base_url,
            &self.model,
        )
    }

    fn chat_once(
        &mut self,
        messages: &[Py],
        tools: Option<&[Py]>,
        on_text: Option<&mut dyn FnMut(&str)>,
        max_tokens: Option<i64>,
        temperature: Option<f64>,
        deadline: Option<Instant>,
    ) -> Result<Reply, LlmError> {
        if self.provider == "anthropic" {
            let ot = if tools.is_some_and(|t| !t.is_empty()) {
                None
            } else {
                on_text
            };
            return self.anthropic(messages, tools, ot, max_tokens, temperature, deadline);
        }
        let mut fields: Vec<(String, Py)> = vec![
            ("messages".into(), Py::List(messages.to_vec())),
            (
                self.token_field.clone(),
                int(max_tokens.unwrap_or(self.max_tokens)),
            ),
            (
                "temperature".into(),
                Py::Float(temperature.unwrap_or(self.temperature)),
            ),
            ("stream".into(), Py::Bool(true)),
        ];
        if self.stream_usage {
            fields.push((
                "stream_options".into(),
                dict([("include_usage", Py::Bool(true))]),
            ));
        }
        if !self.model.is_empty() {
            fields.push(("model".into(), s(self.model.clone())));
        }
        if let Some(e) = self.effort() {
            fields.push(("reasoning_effort".into(), s(e)));
        }
        if let Some(t) = tools.filter(|t| !t.is_empty()) {
            fields.push(("tools".into(), Py::List(t.to_vec())));
            fields.push(("tool_choice".into(), s("auto")));
        }
        let mut on_text = on_text;
        for _ in 0..4 {
            let mut sent = Dict::new();
            for (k, v) in &fields {
                if !self.dropped.contains(k) {
                    sent.insert(s(k.clone()), v.clone());
                }
            }
            let ot: Option<&mut dyn FnMut(&str)> = match on_text.as_mut() {
                Some(f) => Some(&mut **f),
                None => None,
            };
            match self.complete(
                &Py::Dict(sent),
                ot,
                max_tokens.unwrap_or(self.max_tokens),
                deadline,
            ) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if !self.adapt(&e, &mut fields) {
                        return Err(e);
                    }
                }
            }
        }
        Err(LlmError::new(format!(
            "{} kept refusing the request",
            self.provider
        )))
    }

    /// `_adapt(e, body)`: what this server doesn't take, learned from a 400; whether to try again.
    fn adapt(&mut self, e: &LlmError, fields: &mut Vec<(String, Py)>) -> bool {
        if !matches!(e.status, 400 | 404 | 422) {
            return false;
        }
        let text = e.message.to_lowercase();
        let has = |fields: &Vec<(String, Py)>, k: &str| fields.iter().any(|(n, _)| n == k);
        if text.contains("max_tokens")
            && text.contains("max_completion_tokens")
            && has(fields, "max_tokens")
        {
            for f in fields.iter_mut() {
                if f.0 == "max_tokens" {
                    f.0 = "max_completion_tokens".into();
                }
            }
            self.token_field = "max_completion_tokens".into();
            return true;
        }
        if text.contains("max_completion_tokens")
            && has(fields, "max_completion_tokens")
            && !has(fields, "max_tokens")
        {
            for f in fields.iter_mut() {
                if f.0 == "max_completion_tokens" {
                    f.0 = "max_tokens".into();
                }
            }
            self.token_field = "max_tokens".into();
            return true;
        }
        for name in [
            "reasoning_effort",
            "temperature",
            "stream",
            "tool_choice",
            "stream_options",
        ] {
            let pat = format!(r"\b{}\b", name.replace('_', "[_ ]"));
            if has(fields, name)
                && !self.dropped.contains(name)
                && pycompat::re::compile(&pat, 0).is_ok_and(|r| r.is_match(&text))
            {
                self.dropped.insert(name.into());
                return true;
            }
        }
        false
    }

    fn complete(
        &mut self,
        body: &Py,
        on_text: Option<&mut dyn FnMut(&str)>,
        max_tokens: i64,
        deadline: Option<Instant>,
    ) -> Result<Reply, LlmError> {
        let a = self.request("chat/completions", Some(body))?;
        let (reply, thought) = if a.ctype.to_lowercase().contains("event-stream") {
            self.read_stream(a, on_text, deadline)?
        } else {
            let doc = Self::read_json(a)?;
            let (reply, thought) = self.read_doc(&doc)?;
            if let Some(f) = on_text
                && !reply.content.is_empty()
            {
                f(&reply.content);
            }
            (reply, thought)
        };
        if reply.content.is_empty()
            && reply.tool_calls.is_empty()
            && !thought.is_empty()
            && reply.finish == "length"
        {
            return Err(LlmError::new(format!(
                "the model used all {max_tokens} tokens thinking and wrote no answer: set ai_reasoning: none, or raise ai_max_tokens"
            )));
        }
        Ok(reply)
    }

    fn read_doc(&self, doc: &Py) -> Result<(Reply, String), LlmError> {
        let g = |v: &Py, k: &str| crate::py::get_or_none(v, k).clone();
        if g(doc, "error").truthy() {
            return Err(LlmError::new(format!(
                "{}: {}",
                self.provider,
                short(&crate::db::dumps(&g(doc, "error")), 300)
            )));
        }
        let choice = match g(doc, "choices") {
            Py::List(v) if !v.is_empty() => v[0].clone(),
            _ => Py::Dict(Dict::new()),
        };
        let msg = g(&choice, "message");
        let mut calls = Vec::new();
        if let Py::List(tc) = g(&msg, "tool_calls") {
            for c in tc {
                let f = g(&c, "function");
                let id = g(&c, "id");
                calls.push(ToolCall {
                    id: if id.truthy() {
                        id.to_str()
                    } else {
                        format!("call_{}", calls.len())
                    },
                    name: str_or_empty(&g(&f, "name")),
                    arguments: args_of(&g(&f, "arguments")),
                });
            }
        }
        let raw = text_of(&g(&msg, "content"));
        let r1 = g(&msg, "reasoning");
        let r2 = g(&msg, "reasoning_content");
        let thought = if r1.truthy() {
            r1.to_str()
        } else if r2.truthy() {
            r2.to_str()
        } else if raw.chars().take(20).collect::<String>().contains("<think>") {
            raw.clone()
        } else {
            String::new()
        };
        let model = g(doc, "model");
        Ok((
            Reply {
                content: strip_think(&raw),
                tool_calls: calls,
                usage: {
                    let u = g(doc, "usage");
                    if u.truthy() { u } else { Py::Dict(Dict::new()) }
                },
                model: if model.truthy() {
                    model.to_str()
                } else {
                    self.model.clone()
                },
                finish: str_or_empty(&g(&choice, "finish_reason")),
            },
            thought,
        ))
    }

    fn read_stream(
        &self,
        a: Answer,
        on_text: Option<&mut dyn FnMut(&str)>,
        deadline: Option<Instant>,
    ) -> Result<(Reply, String), LlmError> {
        let g = |v: &Py, k: &str| crate::py::get_or_none(v, k).clone();
        let mut parts: Vec<String> = Vec::new();
        let mut thought: Vec<String> = Vec::new();
        let mut calls: BTreeMap<i64, (String, String, Vec<String>)> = BTreeMap::new();
        let (mut finish, mut model, mut usage) =
            (String::new(), self.model.clone(), Py::Dict(Dict::new()));
        let mut shown = ThinkFilter::new(on_text);
        let mut done = false;
        let mut reader = a.reader;
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line).map_err(|e| {
                LlmError::retry(format!("{}: the answer was cut off ({e})", self.provider))
            })?;
            if n == 0 {
                break;
            }
            Self::past(deadline)?;
            let text = String::from_utf8_lossy(&line).trim().to_string();
            let Some(data) = text.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                done = true;
                break;
            }
            let Ok(ev) = pycompat::json_loads(data) else {
                continue;
            };
            if g(&ev, "error").truthy() {
                let err = crate::db::dumps(&g(&ev, "error"));
                let low = err.to_lowercase();
                let busy = [
                    "overloaded",
                    "rate limit",
                    "rate_limit",
                    "timeout",
                    "unavailable",
                ]
                .iter()
                .any(|w| low.contains(w));
                return Err(LlmError {
                    message: format!("{}: {}", self.provider, short(&err, 300)),
                    retryable: busy,
                    ..LlmError::default()
                });
            }
            let m = g(&ev, "model");
            if m.truthy() {
                model = m.to_str();
            }
            let u = g(&ev, "usage");
            if u.truthy() {
                usage = u;
            }
            if let Py::List(choices) = g(&ev, "choices") {
                for ch in choices {
                    let mut d = g(&ch, "delta");
                    if !d.truthy() {
                        d = g(&ch, "message");
                    }
                    let piece = text_of(&g(&d, "content"));
                    if !piece.is_empty() {
                        parts.push(piece.clone());
                        shown.feed(&piece);
                    }
                    let r = g(&d, "reasoning");
                    let r = if r.truthy() {
                        r
                    } else {
                        g(&d, "reasoning_content")
                    };
                    if r.truthy() {
                        thought.push(r.to_str());
                    }
                    if let Py::List(tcs) = g(&d, "tool_calls") {
                        for tc in tcs {
                            let idx = crate::db::i(&g(&tc, "index")).unwrap_or(calls.len() as i64);
                            let slot = calls
                                .entry(idx)
                                .or_insert_with(|| (String::new(), String::new(), Vec::new()));
                            let id = g(&tc, "id");
                            if id.truthy() {
                                slot.0 = id.to_str();
                            }
                            let f = g(&tc, "function");
                            let name = g(&f, "name");
                            if name.truthy() {
                                slot.1 = name.to_str();
                            }
                            match g(&f, "arguments") {
                                Py::Dict(d) => slot.2 = vec![crate::db::dumps(&Py::Dict(d))],
                                a if a.truthy() => slot.2.push(a.to_str()),
                                _ => {}
                            }
                        }
                    }
                    let fr = g(&ch, "finish_reason");
                    if fr.truthy() {
                        finish = fr.to_str();
                    }
                }
            }
        }
        if !done && finish.is_empty() {
            return Err(LlmError::retry(format!(
                "{}: the answer was cut off (the stream ended early)",
                self.provider
            )));
        }
        shown.flush();
        let raw = parts.concat();
        if raw.trim_start().starts_with("<think>") {
            thought.push(raw.clone());
        }
        let tool_calls = calls
            .into_iter()
            .enumerate()
            .map(|(k, (_, (id, name, a)))| ToolCall {
                id: if id.is_empty() {
                    format!("call_{k}")
                } else {
                    id
                },
                name,
                arguments: args_of(&s(a.concat())),
            })
            .collect();
        Ok((
            Reply {
                content: strip_think(&raw),
                tool_calls,
                usage,
                model,
                finish,
            },
            thought.concat(),
        ))
    }

    fn anthropic(
        &self,
        messages: &[Py],
        tools: Option<&[Py]>,
        on_text: Option<&mut dyn FnMut(&str)>,
        max_tokens: Option<i64>,
        temperature: Option<f64>,
        deadline: Option<Instant>,
    ) -> Result<Reply, LlmError> {
        let g = |v: &Py, k: &str| crate::py::get_or_none(v, k).clone();
        let (system, conv) = to_anthropic(messages);
        let mut body = Dict::new();
        crate::db::set(&mut body, "model", s(self.model.clone()));
        crate::db::set(
            &mut body,
            "max_tokens",
            int(max_tokens.unwrap_or(self.max_tokens)),
        );
        crate::db::set(&mut body, "messages", Py::List(conv));
        crate::db::set(
            &mut body,
            "temperature",
            Py::Float(temperature.unwrap_or(self.temperature)),
        );
        if !system.is_empty() {
            crate::db::set(&mut body, "system", s(system));
        }
        if let Some(t) = tools.filter(|t| !t.is_empty()) {
            let spec: Vec<Py> = t
                .iter()
                .map(|t| {
                    let f = g(t, "function");
                    let params = g(&f, "parameters");
                    let desc = g(&f, "description");
                    dict([
                        ("name", g(&f, "name")),
                        (
                            "description",
                            if matches!(desc, Py::None) {
                                s("")
                            } else {
                                desc
                            },
                        ),
                        (
                            "input_schema",
                            if params.truthy() {
                                params
                            } else {
                                dict([("type", s("object")), ("properties", Py::Dict(Dict::new()))])
                            },
                        ),
                    ])
                })
                .collect();
            crate::db::set(&mut body, "tools", Py::List(spec));
        }
        if let Some(f) = on_text {
            crate::db::set(&mut body, "stream", Py::Bool(true));
            let a = self.request("messages", Some(&Py::Dict(body)))?;
            let mut parts = Vec::new();
            let mut stop = String::new();
            // (stream_usage: the input tokens come first, the output tokens with the stop)
            let mut usage = Dict::new();
            let mut reader = a.reader;
            let mut line = Vec::new();
            loop {
                line.clear();
                let n = reader.read_until(b'\n', &mut line).map_err(|e| {
                    LlmError::retry(format!("{}: the answer was cut off ({e})", self.provider))
                })?;
                if n == 0 {
                    break;
                }
                Self::past(deadline)?;
                let text = String::from_utf8_lossy(&line).trim().to_string();
                let Some(data) = text.strip_prefix("data:") else {
                    continue;
                };
                let Ok(ev) = pycompat::json_loads(data.trim()) else {
                    continue;
                };
                let typ = g(&ev, "type").to_str();
                let delta = g(&ev, "delta");
                if typ == "content_block_delta"
                    && g(&delta, "type").str_value() == Some("text_delta")
                {
                    let t = g(&delta, "text").to_str();
                    parts.push(t.clone());
                    f(&t);
                } else if typ == "message_delta" {
                    let sr = g(&delta, "stop_reason");
                    if sr.truthy() {
                        stop = sr.to_str();
                    }
                    if self.stream_usage
                        && let Py::Dict(u) = g(&ev, "usage")
                    {
                        for (k, v) in u.iter() {
                            usage.insert(k.clone(), v.clone());
                        }
                    }
                } else if typ == "message_start" && self.stream_usage {
                    if let Py::Dict(u) = g(&g(&ev, "message"), "usage") {
                        for (k, v) in u.iter() {
                            usage.insert(k.clone(), v.clone());
                        }
                    }
                } else if typ == "error" {
                    let err = g(&ev, "error");
                    let kind = g(&err, "type").to_str();
                    return Err(LlmError {
                        message: format!("anthropic: {}", short(&crate::db::dumps(&err), 300)),
                        retryable: matches!(
                            kind.as_str(),
                            "overloaded_error" | "rate_limit_error" | "api_error"
                        ),
                        ..LlmError::default()
                    });
                }
            }
            return Ok(Reply {
                content: parts.concat(),
                tool_calls: Vec::new(),
                usage: Py::Dict(usage),
                model: self.model.clone(),
                finish: stop,
            });
        }
        let doc = Self::read_json(self.request("messages", Some(&Py::Dict(body)))?)?;
        let mut text = Vec::new();
        let mut calls = Vec::new();
        if let Py::List(blocks) = g(&doc, "content") {
            for b in blocks {
                match g(&b, "type").str_value() {
                    Some("text") => text.push(str_or_empty(&g(&b, "text"))),
                    Some("tool_use") => {
                        let input = g(&b, "input");
                        calls.push(ToolCall {
                            id: g(&b, "id").to_str(),
                            name: g(&b, "name").to_str(),
                            arguments: if input.truthy() {
                                input
                            } else {
                                Py::Dict(Dict::new())
                            },
                        });
                    }
                    _ => {}
                }
            }
        }
        let model = g(&doc, "model");
        let usage = g(&doc, "usage");
        Ok(Reply {
            content: text.concat(),
            tool_calls: calls,
            usage: if usage.truthy() {
                usage
            } else {
                Py::Dict(Dict::new())
            },
            model: if model.truthy() {
                model.to_str()
            } else {
                self.model.clone()
            },
            finish: str_or_empty(&g(&doc, "stop_reason")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parts_as_the_original_has_them() {
        assert_eq!(
            normalize_url("openai", "ai.example.com"),
            "https://ai.example.com/v1"
        );
        assert_eq!(
            normalize_url("ollama", "localhost:11434"),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            normalize_url("azure", "https://r.openai.azure.com/"),
            "https://r.openai.azure.com"
        );
        assert_eq!(normalize_url("openai", "https://x/v1/"), "https://x/v1");
        assert_eq!(strip_think("<think>hmm</think>\n\nAnswer"), "Answer");
        assert_eq!(strip_think("<think>never closed"), "");
        assert_eq!(strip_think("plain"), "plain");
        let mut got = String::new();
        {
            let mut out = |t: &str| got.push_str(t);
            let mut f = ThinkFilter::new(Some(&mut out));
            for p in ["<th", "ink>a", "b</think>", "\n", "Hi", " there"] {
                f.feed(p);
            }
            f.flush();
        }
        assert_eq!(got, "Hi there");
        assert_eq!(
            short(r#"{"error": {"message": "bad key"}}"#, 300),
            "bad key"
        );
        assert_eq!(estimate_tokens("abcdefg"), 3);
        let c = Client::new(
            "openai",
            "",
            "gpt-x",
            "",
            "2024-10-21",
            180.0,
            0.2,
            2000,
            "auto",
        )
        .unwrap();
        assert!(c.problem().starts_with("no API key") || !c.key.is_empty());
        let (sys, conv) = to_anthropic(&[
            dict([("role", s("system")), ("content", s("be brief"))]),
            dict([("role", s("user")), ("content", s("hi"))]),
            dict([
                ("role", s("tool")),
                ("tool_call_id", s("t1")),
                ("content", s("42")),
            ]),
        ]);
        assert_eq!(sys, "be brief");
        assert_eq!(conv.len(), 1);
    }

    #[test]
    fn pictures_go_to_anthropic_as_image_blocks() {
        let part = |k: &str, v: Py| dict([("type", s(k)), (k, v)]);
        let (_, conv) = to_anthropic(&[dict([
            ("role", s("user")),
            (
                "content",
                Py::List(vec![
                    part("text", s("before")),
                    part(
                        "image_url",
                        dict([("url", s("data:image/jpeg;base64,AAEC"))]),
                    ),
                    part("image_url", dict([("url", s("https://example.com/a.png"))])),
                    part("image_url", dict([("url", s("file:///etc/passwd"))])),
                ]),
            ),
        ])]);
        let v = pycompat::to_json(&Py::List(conv));
        assert_eq!(
            v,
            serde_json::json!([{"role": "user", "content": [
                {"type": "text", "text": "before"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "AAEC"}},
                {"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}}
            ]}])
        );
    }

    #[test]
    fn tokens_from_usage() {
        let u = |j: &str| pycompat::json_loads(j).unwrap();
        assert_eq!(
            usage_tokens(&u(
                r#"{"prompt_tokens": 12, "completion_tokens": 5, "total_tokens": 17}"#
            )),
            Some((12, 5))
        );
        assert_eq!(
            usage_tokens(&u(
                r#"{"input_tokens": 10, "cache_read_input_tokens": 4, "output_tokens": 3}"#
            )),
            Some((14, 3))
        );
        assert_eq!(usage_tokens(&u("{}")), None);
        let c = Client::new("ollama", "", "m", "", "", 30.0, 0.2, 100, "auto").unwrap();
        assert!(!c.stream_usage && c.tokens == (0, 0));
        assert!(c.last_error.is_none() && c.body_timeout.is_none());
    }

    /// A server that isn't there (no connection at all) told from one that answered badly or dropped the connection.
    #[test]
    fn a_server_that_isnt_there() {
        use std::io::{Error as Io, ErrorKind as K};
        let at = "http://127.0.0.1:9/v1";
        let io = |k: K| ureq::Error::Io(Io::from(k));
        for k in [
            K::ConnectionRefused,
            K::HostUnreachable,
            K::NetworkUnreachable,
            K::NetworkDown,
            K::AddrNotAvailable,
        ] {
            assert!(never_connected(&io(k), at), "{k:?}");
        }
        for k in [
            K::ConnectionReset,
            K::ConnectionAborted,
            K::BrokenPipe,
            K::UnexpectedEof,
            K::TimedOut,
        ] {
            assert!(!never_connected(&io(k), at), "{k:?}");
        }
        assert!(never_connected(&ureq::Error::HostNotFound, at));
        assert!(never_connected(
            &ureq::Error::Timeout(ureq::Timeout::Connect),
            at
        ));
        assert!(never_connected(
            &ureq::Error::Timeout(ureq::Timeout::Resolve),
            at
        ));
        for t in [ureq::Timeout::RecvResponse, ureq::Timeout::RecvBody] {
            assert!(!never_connected(&ureq::Error::Timeout(t), at), "{t:?}");
        }
        assert!(!never_connected(&ureq::Error::StatusCode(503), at));
        // the resolver's own error: down only when the name has no address now (`.invalid` never has one)
        let lookup = || ureq::Error::Io(Io::other("failed to lookup address information"));
        assert!(!never_connected(&lookup(), at));
        assert!(never_connected(
            &lookup(),
            "http://fusion-test.invalid:9/v1"
        ));
        assert!(resolves("http://[::1]:9/v1") && resolves("not a url"));

        // a real refusal: a port nothing listens on (the side request goes past the gate)
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .unwrap();
        let c = Client::new(
            "custom",
            &format!("http://127.0.0.1:{port}/v1"),
            "m",
            "",
            "",
            5.0,
            0.2,
            100,
            "auto",
        )
        .unwrap();
        let e = c.models().unwrap_err();
        assert!(e.unreachable && e.retryable && e.status == 0, "{e:?}");
        assert!(
            e.message.starts_with("can't reach http://127.0.0.1:"),
            "{}",
            e.message
        );
    }

    /// The client against the test suite's fake server (FAKE_LLM: url,provider; rust/tools/llm_parity.py
    /// runs the Python client on the same server and compares): a streamed answer, an agent's tool
    /// call, the model list. Prints one JSON line per call.
    #[test]
    #[ignore = "needs FAKE_LLM"]
    fn against_the_fake_server() {
        let Ok(spec) = std::env::var("FAKE_LLM") else {
            return;
        };
        let (url, provider) = spec.split_once(',').unwrap_or((spec.as_str(), "custom"));
        let mut c = Client::new(
            provider,
            url,
            "fake-1",
            "k",
            "2024-10-21",
            30.0,
            0.2,
            500,
            "auto",
        )
        .unwrap();
        let ask = vec![dict([
            ("role", s("user")),
            ("content", s("Reply with the single word ready")),
        ])];
        let mut pieces = String::new();
        let r = {
            let mut on = |t: &str| pieces.push_str(t);
            c.chat(&ask, None, Some(&mut on), None, None, "test")
        };
        let out = |r: &Result<Reply, LlmError>, pieces: &str| match r {
            Ok(r) => dict([
                ("content", s(r.content.clone())),
                ("streamed", s(pieces)),
                (
                    "calls",
                    Py::List(
                        r.tool_calls
                            .iter()
                            .map(|c| {
                                dict([
                                    ("name", s(c.name.clone())),
                                    ("arguments", c.arguments.clone()),
                                ])
                            })
                            .collect(),
                    ),
                ),
                ("finish", s(r.finish.clone())),
            ]),
            Err(e) => dict([("error", s(e.message.clone()))]),
        };
        println!("{}", crate::db::dumps(&out(&r, &pieces)));
        let tools = vec![dict([
            ("type", s("function")),
            (
                "function",
                dict([
                    ("name", s("search_transcripts")),
                    ("description", s("search")),
                    (
                        "parameters",
                        dict([("type", s("object")), ("properties", Py::Dict(Dict::new()))]),
                    ),
                ]),
            ),
        ])];
        let ask2 = vec![dict([
            ("role", s("user")),
            ("content", s("When is the launch in Lahore?")),
        ])];
        let r2 = c.chat(&ask2, Some(&tools), None, None, None, "test");
        println!("{}", crate::db::dumps(&out(&r2, "")));
        match c.models() {
            Ok(m) => println!("{}", crate::db::dumps(&crate::py::strs(&m))),
            Err(e) => println!("{}", crate::db::dumps(&dict([("error", s(e.message))]))),
        }
    }
}
