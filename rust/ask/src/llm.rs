//! Model clients: OpenAI-compatible chat completions (OpenAI, Azure, OpenRouter, Ollama, LM Studio,
//! custom servers) and Anthropic's Messages API, streamed, with tool calls; a provider's model list; and
//! the provider's own web search (OpenAI's Responses `web_search`, Anthropic's `web_search` tool, Gemini's
//! `google_search`). Messages and tools are OpenAI-shaped throughout; the Anthropic adapter converts, as
//! llm.py's does. Every chat goes through the gate and is tried again when trying again can mend it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::gate::Gate;
use crate::retry::{Failure, Policy, retry_after, short, with_retries};
use crate::web::WebHit;

pub const ANTHROPIC_VERSION: &str = "2023-06-01";
const LOCAL: [&str; 3] = ["ollama", "lmstudio", fusion_reads::llm::BUILTIN];

/// Where a model is reached, with its key and the AI settings that shape each call.
#[derive(Debug, Clone, Serialize)]
pub struct Endpoint {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub base_url: String,
    /// The model it uses when a question names none.
    pub model: String,
    #[serde(skip)]
    pub key: String,
    #[serde(skip)]
    pub api_version: String,
    #[serde(skip)]
    pub reasoning: String,
    #[serde(skip)]
    pub context_tokens: u64,
    #[serde(skip)]
    pub max_tokens: u64,
    #[serde(skip)]
    pub temperature: f64,
    /// How long a reply may go quiet (ai_timeout).
    #[serde(skip)]
    pub idle: Duration,
}

fn preset(provider: &str) -> &'static str {
    match provider {
        "openai" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com/v1",
        "openrouter" => "https://openrouter.ai/api/v1",
        "ollama" => "http://localhost:11434/v1",
        "lmstudio" => "http://localhost:1234/v1",
        _ => "",
    }
}

/// llm.py's normalize_url: no trailing slash or /chat/completions; a local server's /v1 added.
pub fn normalize_url(provider: &str, url: &str) -> String {
    let mut u = url.trim().trim_end_matches('/').to_string();
    for tail in ["/chat/completions", "/messages"] {
        if let Some(rest) = u.strip_suffix(tail) {
            u = rest.trim_end_matches('/').to_string();
        }
    }
    if LOCAL.contains(&provider) && !u.is_empty() && !u.ends_with("/v1") && !u.contains("/v1/") {
        u.push_str("/v1");
    }
    u
}

impl Endpoint {
    /// Whether its model runs on this computer or the owner's network, so nothing leaves.
    fn is_here(&self) -> bool {
        self.provider == fusion_reads::llm::BUILTIN
            || fusion_spend::prices::is_local(&self.provider, &self.base_url)
    }

    pub fn new(
        id: &str,
        label: &str,
        provider: &str,
        base_url: &str,
        model: &str,
        key: &str,
    ) -> Endpoint {
        let provider = provider.trim().to_lowercase();
        // Fusion's own model: its server, on this computer, started on first use
        let (own_base, own_key) =
            if provider == fusion_reads::llm::BUILTIN && base_url.trim().is_empty() {
                fusion_reads::llm::builtin_server().unwrap_or_default()
            } else {
                (String::new(), String::new())
            };
        let base = if !own_base.is_empty() {
            own_base.as_str()
        } else if base_url.trim().is_empty() {
            preset(&provider)
        } else {
            base_url
        };
        let key = if own_key.is_empty() {
            key
        } else {
            own_key.as_str()
        };
        let model = if provider == fusion_reads::llm::BUILTIN && model.trim().is_empty() {
            fusion_reads::llm::BUILTIN_MODEL
        } else {
            model
        };
        Endpoint {
            id: id.into(),
            label: label.into(),
            base_url: normalize_url(&provider, base),
            provider,
            model: model.trim().into(),
            key: key.trim().into(),
            api_version: "2024-10-21".into(),
            reasoning: "auto".into(),
            context_tokens: 32_000,
            max_tokens: 2000,
            temperature: 0.2,
            idle: Duration::from_secs(180),
        }
    }

    pub fn with_options(
        mut self,
        api_version: &str,
        reasoning: &str,
        context_tokens: u64,
        max_tokens: u64,
        temperature: f64,
        idle: Duration,
    ) -> Endpoint {
        if !api_version.trim().is_empty() {
            self.api_version = api_version.trim().into();
        }
        self.reasoning = reasoning.trim().to_lowercase();
        self.context_tokens = context_tokens.max(1000);
        self.max_tokens = max_tokens.max(100);
        self.temperature = temperature;
        self.idle = idle;
        // Fusion's own model reads less than the settings' default says
        if self.provider == fusion_reads::llm::BUILTIN {
            let most = fusion_reads::llm::BUILTIN_CONTEXT;
            self.context_tokens = self.context_tokens.min(most);
            self.max_tokens = self.max_tokens.min(most / 4);
        }
        self
    }

    /// Why this endpoint can't be used yet ('' when it can): llm.py's Client.problem.
    pub fn problem(&self) -> String {
        if self.base_url.is_empty() {
            return if self.provider == "azure" {
                "no server address (Azure: https://<resource>.openai.azure.com/openai/deployments/<deployment>)".into()
            } else {
                "no server address".into()
            };
        }
        if self.model.is_empty() && self.provider != "azure" {
            return "no model chosen".into();
        }
        if self.key.is_empty()
            && ["openai", "azure", "anthropic", "openrouter"].contains(&self.provider.as_str())
        {
            return "no API key".into();
        }
        String::new()
    }

    /// reasoning_effort to send: thinking off for local models unless asked for; the provider's own
    /// default elsewhere.
    fn effort(&self) -> Option<String> {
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

    fn headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        let mut put = |k: &'static str, v: &str| {
            if let Ok(v) = HeaderValue::from_str(v) {
                h.insert(HeaderName::from_static(k), v);
            }
        };
        put("content-type", "application/json");
        put("user-agent", "pytts");
        match self.provider.as_str() {
            "anthropic" => {
                put("x-api-key", &self.key);
                put("anthropic-version", ANTHROPIC_VERSION);
            }
            "azure" => put("api-key", &self.key),
            _ if !self.key.is_empty() => put("authorization", &format!("Bearer {}", self.key)),
            _ => {}
        }
        if self.provider == "openrouter" {
            put("http-referer", "https://github.com/pytts");
            put("x-title", "pytts");
        }
        h
    }

    fn url(&self, path: &str) -> String {
        let mut url = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        if self.provider == "azure" && !self.base_url.contains("/openai/v1") {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str("api-version=");
            url.push_str(
                &url::form_urlencoded::byte_serialize(self.api_version.as_bytes())
                    .collect::<String>(),
            );
        }
        url
    }

    fn who(&self) -> String {
        if self.provider == "custom" {
            url::Url::parse(&self.base_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| "the AI server".into())
        } else {
            self.provider.clone()
        }
    }

    fn is_gemini(&self) -> bool {
        self.base_url.contains("generativelanguage.googleapis.com")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// What the provider billed for it, when it says (OpenRouter's `usage.cost`, USD; ADR-112).
    pub billed_usd: Option<f64>,
    pub model: String,
    pub finish: String,
    pub thought: String,
}

impl Reply {
    /// This reply as an assistant message (OpenAI's shape), to go on with the conversation.
    pub fn message(&self) -> Value {
        let mut m = json!({"role": "assistant", "content": self.content});
        if !self.tool_calls.is_empty() {
            m["tool_calls"] = Value::Array(
                self.tool_calls
                    .iter()
                    .map(|c| {
                        json!({"id": c.id, "type": "function", "function": {
                            "name": c.name, "arguments": c.arguments.to_string()}})
                    })
                    .collect(),
            );
        }
        m
    }
}

/// One chat request.
/// Whether a message carries a picture.
fn has_picture(m: &Value) -> bool {
    m.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts
                .iter()
                .any(|p| p["type"].as_str().is_some_and(|t| t.starts_with("image")))
        })
}

pub struct Call<'a> {
    pub messages: &'a [Value],
    pub tools: Option<&'a [Value]>,
    pub max_tokens: Option<u64>,
    /// Pieces of the answer as they come (thinking shown inline is held back).
    pub on_text: Option<&'a (dyn Fn(&str) + Send + Sync)>,
    /// What the call is for, in the run's events.
    pub label: &'a str,
}

pub struct Client {
    http: reqwest::Client,
    pub gate: Arc<Gate>,
    pub policy: Policy,
    pub call_timeout: Option<Duration>,
    /// What each server turned out not to take (learned from its 400s, kept for the client's life).
    dropped: Mutex<HashMap<String, HashSet<String>>>,
    token_field: Mutex<HashMap<String, String>>,
}

pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("can't make an HTTP client: {e}"))
}

impl Client {
    pub fn new(
        gate: Arc<Gate>,
        policy: Policy,
        call_timeout: Option<Duration>,
    ) -> Result<Client, String> {
        Ok(Client {
            http: http_client()?,
            gate,
            policy,
            call_timeout,
            dropped: Mutex::new(HashMap::new()),
            token_field: Mutex::new(HashMap::new()),
        })
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// A chat: its turn at the gate, then tries until it works, can't, or the run is stopped. A try
    /// that had written some of its answer and is tried again says so first ("restart").
    pub async fn chat(
        &self,
        ep: &Endpoint,
        model: &str,
        call: Call<'_>,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<Reply, Failure> {
        note(json!({"type": "call", "label": call.label, "model": model, "endpoint": ep.label}));
        // AI spend (ADR-065): held back when a paid call could cross a budget, written down after; an agent node
        // runs it inside its flow item's scope (`fusion_spend::scoped`), else it's the chat's
        let target = fusion_spend::Target::new(&ep.id, &ep.provider, &ep.base_url, model);
        let scope = fusion_spend::current().unwrap_or_else(fusion_spend::Scope::chat);
        // hidden numbers stay here, and a picture of a document that shows one isn't sent (ADR-148)
        let mut cleaned: Vec<Value>;
        let call = if ep.is_here() {
            call
        } else {
            if fusion_config::screen::stays(scope.resource) && call.messages.iter().any(has_picture)
            {
                return Err(Failure::fatal(fusion_config::screen::PICTURE));
            }
            cleaned = call.messages.to_vec();
            for m in &mut cleaned {
                fusion_config::screen::json(m);
            }
            Call {
                messages: &cleaned,
                ..call
            }
        };
        let sent = serde_json::to_string(call.messages).map_or(0, |t| t.chars().count())
            + call
                .tools
                .and_then(|t| serde_json::to_string(t).ok())
                .map_or(0, |t| t.chars().count());
        let ticket = match fusion_spend::guard(
            &scope,
            &target,
            fusion_spend::estimate_tokens(sent),
            call.max_tokens.unwrap_or(ep.max_tokens),
        ) {
            Ok(t) => t,
            Err(over) => {
                return Err(Failure {
                    message: over.message(),
                    over_budget: Some(over.queue),
                    ..Failure::default()
                });
            }
        };
        let out = self.chat_tries(ep, model, call, cancel, note).await;
        if let Ok(r) = &out {
            let (i, o) = if r.input_tokens + r.output_tokens > 0 {
                (r.input_tokens, r.output_tokens)
            } else {
                (
                    fusion_spend::estimate_tokens(sent),
                    fusion_spend::estimate_tokens(r.content.chars().count()),
                )
            };
            match r.billed_usd {
                Some(b) => fusion_spend::record_billed(&scope, &target, i, o, b, ticket),
                None => fusion_spend::record(&scope, &target, i, o, ticket),
            }
        }
        out
    }

    async fn chat_tries(
        &self,
        ep: &Endpoint,
        model: &str,
        call: Call<'_>,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<Reply, Failure> {
        let wrote = std::sync::atomic::AtomicBool::new(false);
        let on_text = |piece: &str| {
            wrote.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(f) = call.on_text {
                f(piece);
            }
        };
        let streamed: Option<&(dyn Fn(&str) + Send + Sync)> = if call.on_text.is_some() {
            Some(&on_text)
        } else {
            None
        };
        with_retries(&self.policy, cancel, note, |_try| {
            let wrote = &wrote;
            let call = Call {
                messages: call.messages,
                tools: call.tools,
                max_tokens: call.max_tokens,
                on_text: streamed,
                label: call.label,
            };
            async move {
                if wrote.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    note(json!({"type": "restart"}));
                }
                let Some(_turn) = self.gate.enter(cancel, note).await else {
                    return Err(Failure::cancelled());
                };
                let one = self.once(ep, model, &call);
                match self.call_timeout {
                    None => one.await,
                    Some(limit) => tokio::time::timeout(limit, one).await.unwrap_or_else(|_| {
                        Err(Failure::transient(format!(
                            "no complete answer in {:.0} s (ai_call_timeout): given up",
                            limit.as_secs_f64()
                        )))
                    }),
                }
            }
        })
        .await
    }

    fn learned(&self, key: &str) -> (HashSet<String>, Option<String>) {
        let dropped = self
            .dropped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fields = self
            .token_field
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            dropped.get(key).cloned().unwrap_or_default(),
            fields.get(key).cloned(),
        )
    }

    /// One try, adapting to what the server refuses (an OpenAI reasoning model's fixed temperature,
    /// max_tokens renamed, a server without reasoning_effort or streaming): llm.py's _adapt.
    async fn once(&self, ep: &Endpoint, model: &str, call: &Call<'_>) -> Result<Reply, Failure> {
        if ep.provider == "anthropic" {
            return self.anthropic(ep, model, call).await;
        }
        let key = format!("{}|{model}", ep.id);
        let max = call.max_tokens.unwrap_or(ep.max_tokens);
        for _ in 0..5 {
            let (dropped, field) = self.learned(&key);
            let field = field.unwrap_or_else(|| {
                if ["openai", "azure"].contains(&ep.provider.as_str()) {
                    "max_completion_tokens"
                } else {
                    "max_tokens"
                }
                .into()
            });
            let mut body = Map::new();
            body.insert("messages".into(), Value::Array(call.messages.to_vec()));
            body.insert(field.clone(), json!(max));
            body.insert("temperature".into(), json!(ep.temperature));
            body.insert("stream".into(), json!(true));
            if ["openai", "openrouter"].contains(&ep.provider.as_str()) {
                body.insert("stream_options".into(), json!({"include_usage": true}));
            }
            if !model.is_empty() {
                body.insert("model".into(), json!(model));
            }
            if let Some(e) = ep.effort() {
                body.insert("reasoning_effort".into(), json!(e));
            }
            if let Some(tools) = call.tools {
                body.insert("tools".into(), Value::Array(tools.to_vec()));
                body.insert("tool_choice".into(), json!("auto"));
            }
            for d in &dropped {
                body.remove(d);
            }
            match self
                .openai(ep, &Value::Object(body.clone()), max, call.on_text)
                .await
            {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if !self.adapt(&key, &e, &body) {
                        return Err(e);
                    }
                }
            }
        }
        Err(Failure::fatal(format!(
            "{} kept refusing the request",
            ep.who()
        )))
    }

    fn adapt(&self, key: &str, e: &Failure, body: &Map<String, Value>) -> bool {
        if !matches!(e.status, 400 | 404 | 422) || e.tools_unsupported {
            return false;
        }
        let text = e.message.to_lowercase();
        let mut fields = self
            .token_field
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if text.contains("max_tokens")
            && text.contains("max_completion_tokens")
            && body.contains_key("max_tokens")
        {
            fields.insert(key.into(), "max_completion_tokens".into());
            return true;
        }
        if text.contains("max_completion_tokens") && body.contains_key("max_completion_tokens") {
            fields.insert(key.into(), "max_tokens".into());
            return true;
        }
        drop(fields);
        let mut dropped = self
            .dropped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let set = dropped.entry(key.into()).or_default();
        for name in [
            "reasoning_effort",
            "temperature",
            "stream_options",
            "stream",
            "tool_choice",
        ] {
            let spaced = name.replace('_', " ");
            if body.contains_key(name)
                && !set.contains(name)
                && (word_in(&text, name) || word_in(&text, &spaced))
            {
                set.insert(name.into());
                return true;
            }
        }
        false
    }

    async fn send(
        &self,
        ep: &Endpoint,
        url: &str,
        body: &Value,
    ) -> Result<reqwest::Response, Failure> {
        let who = ep.who();
        let r = self
            .http
            .post(url)
            .headers(ep.headers())
            .json(body)
            .send()
            .await
            .map_err(|e| Failure::network(&who, &e))?;
        if r.status().is_success() {
            return Ok(r);
        }
        let status = r.status().as_u16();
        let after = retry_after(r.headers().get("retry-after").and_then(|v| v.to_str().ok()));
        let text = r.text().await.unwrap_or_default();
        let mut f = Failure::http(&who, status, &text, after);
        let low = text.to_lowercase();
        f.tools_unsupported = matches!(status, 400 | 404 | 422)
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
        Err(f)
    }

    async fn openai(
        &self,
        ep: &Endpoint,
        body: &Value,
        max: u64,
        on_text: Option<&(dyn Fn(&str) + Send + Sync)>,
    ) -> Result<Reply, Failure> {
        let r = self.send(ep, &ep.url("chat/completions"), body).await?;
        let streamed = r
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.to_lowercase().contains("event-stream"));
        let (reply, thought) = if streamed {
            read_openai_stream(ep, r, on_text).await?
        } else {
            let text = r
                .text()
                .await
                .map_err(|e| Failure::network(&ep.who(), &e))?;
            let doc: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let out = read_openai_doc(ep, &doc)?;
            if let Some(f) = on_text
                && !out.0.content.is_empty()
            {
                f(&out.0.content);
            }
            out
        };
        if reply.content.is_empty()
            && reply.tool_calls.is_empty()
            && !thought.is_empty()
            && reply.finish == "length"
        {
            return Err(Failure::fatal(format!(
                "the model used all {max} tokens thinking and wrote no answer: set ai_reasoning: none, or raise ai_max_tokens"
            )));
        }
        Ok(Reply { thought, ..reply })
    }

    async fn anthropic(
        &self,
        ep: &Endpoint,
        model: &str,
        call: &Call<'_>,
    ) -> Result<Reply, Failure> {
        let (system, messages) = to_anthropic(call.messages);
        let mut body = json!({
            "model": model,
            "max_tokens": call.max_tokens.unwrap_or(ep.max_tokens),
            "messages": messages,
            "temperature": ep.temperature,
            "stream": true,
        });
        if !system.is_empty() {
            body["system"] = json!(system);
        }
        if let Some(tools) = call.tools {
            body["tools"] = Value::Array(
                tools
                    .iter()
                    .map(|t| {
                        let f = &t["function"];
                        json!({"name": f["name"], "description": f["description"], "input_schema": f["parameters"]})
                    })
                    .collect(),
            );
        }
        let r = self.send(ep, &ep.url("messages"), &body).await?;
        read_anthropic_stream(ep, r, call.on_text).await
    }

    /// The models a provider offers (sorted); Azure's is the deployment in its address.
    pub async fn models(&self, ep: &Endpoint) -> Result<Vec<String>, Failure> {
        if ep.provider == "azure" {
            return Ok(ep
                .base_url
                .rsplit('/')
                .next()
                .map(|s| vec![s.to_string()])
                .unwrap_or_default());
        }
        let who = ep.who();
        let r = self
            .http
            .get(ep.url("models"))
            .headers(ep.headers())
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| Failure::network(&who, &e))?;
        let status = r.status().as_u16();
        let text = r.text().await.map_err(|e| Failure::network(&who, &e))?;
        if !(200..300).contains(&status) {
            return Err(Failure::http(&who, status, &text, None));
        }
        let doc: Value = serde_json::from_str(&text)
            .map_err(|_| Failure::fatal(format!("{who}: the model list isn't JSON")))?;
        let items = doc
            .get("data")
            .or_else(|| doc.get("models"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut names: Vec<String> = items
            .iter()
            .filter_map(|m| {
                m.get("id")
                    .or_else(|| m.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// The provider's own web search: what it found (titles, addresses, the passages it used) and its
    /// summary. A provider without one says so (not tried again).
    pub async fn web_search(
        &self,
        ep: &Endpoint,
        model: &str,
        query: &str,
        limit: usize,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<(Vec<WebHit>, String), Failure> {
        let kind = if ep.provider == "anthropic" {
            "anthropic"
        } else if ep.is_gemini() {
            "gemini"
        } else if ep.provider == "openai"
            || (ep.provider == "azure" && ep.base_url.contains("/openai/v1"))
        {
            "openai"
        } else {
            return Err(Failure::fatal(format!(
                "{} has no web search of its own",
                ep.label
            )));
        };
        let query = &fusion_config::screen::clean(query.to_string());
        let policy = Policy {
            retries: 2,
            ..self.policy.clone()
        };
        with_retries(&policy, cancel, note, |_| async move {
            let Some(_turn) = self.gate.enter(cancel, note).await else {
                return Err(Failure::cancelled());
            };
            let who = ep.who();
            let doc = match kind {
                "anthropic" => {
                    let body = json!({
                        "model": model, "max_tokens": 1024,
                        "messages": [{"role": "user", "content": format!("Search the web for: {query}\nThen say briefly what the results say.")}],
                        "tools": [{"type": "web_search_20250305", "name": "web_search", "max_uses": 2}],
                    });
                    self.send(ep, &ep.url("messages"), &body).await?
                }
                "gemini" => {
                    let name = model.trim_start_matches("models/");
                    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{name}:generateContent");
                    let body = json!({"contents": [{"parts": [{"text": query}]}], "tools": [{"google_search": {}}]});
                    let r = self
                        .http
                        .post(url)
                        .header("x-goog-api-key", &ep.key)
                        .json(&body)
                        .send()
                        .await
                        .map_err(|e| Failure::network(&who, &e))?;
                    if !r.status().is_success() {
                        let status = r.status().as_u16();
                        let after = retry_after(r.headers().get("retry-after").and_then(|v| v.to_str().ok()));
                        return Err(Failure::http(&who, status, &r.text().await.unwrap_or_default(), after));
                    }
                    r
                }
                _ => {
                    let body = json!({"model": model, "input": query, "tools": [{"type": "web_search"}]});
                    self.send(ep, &ep.url("responses"), &body).await?
                }
            };
            let text = doc.text().await.map_err(|e| Failure::network(&who, &e))?;
            let doc: Value = serde_json::from_str(&text).map_err(|_| Failure::transient(format!("{who}: not JSON")))?;
            let (hits, summary) = match kind {
                "anthropic" => anthropic_search_results(&doc)?,
                "gemini" => gemini_search_results(&doc),
                _ => openai_search_results(&doc),
            };
            Ok((hits.into_iter().take(limit).collect(), summary))
        })
        .await
    }
}

fn word_in(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let start = from + i;
        let end = start + word.len();
        let before =
            start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let after =
            end >= bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if before && after {
            return true;
        }
        from = end;
    }
    false
}

/// Text of a message's content (a string, or a list of parts with text).
pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str).or_else(|| p.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn args_of(raw: &Value) -> Value {
    match raw {
        Value::Object(_) => raw.clone(),
        Value::String(s) if s.trim().is_empty() => json!({}),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => v,
            _ => json!({}),
        },
        _ => json!({}),
    }
}

/// A model that thinks inline, before its answer (`<think>...</think>`): held back from what's shown.
#[derive(Default)]
pub struct ThinkFilter {
    state: u8, // 0: start, 1: inside, 2: out
    pending: String,
}

impl ThinkFilter {
    pub fn feed(&mut self, piece: &str) -> String {
        match self.state {
            2 => piece.to_string(),
            1 => {
                self.pending.push_str(piece);
                match self.pending.find("</think>") {
                    Some(i) => {
                        self.state = 2;
                        let rest = self.pending[i + 8..].trim_start().to_string();
                        self.pending.clear();
                        rest
                    }
                    None => {
                        if self.pending.len() > 16 {
                            let keep = self.pending.len() - 8;
                            let cut = (0..=keep)
                                .rev()
                                .find(|i| self.pending.is_char_boundary(*i))
                                .unwrap_or(0);
                            self.pending.drain(..cut);
                        }
                        String::new()
                    }
                }
            }
            _ => {
                self.pending.push_str(piece);
                let t = self.pending.trim_start();
                if t.len() < 7 && "<think>".starts_with(t) {
                    return String::new();
                }
                if let Some(rest) = t.strip_prefix("<think>") {
                    self.state = 1;
                    let rest = rest.to_string();
                    self.pending.clear();
                    return self.feed(&rest);
                }
                self.state = 2;
                std::mem::take(&mut self.pending)
            }
        }
    }
}

/// The answer without an inline `<think>...</think>` at its start.
pub fn strip_think(text: &str) -> String {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("<think>") {
        return match rest.find("</think>") {
            Some(i) => rest[i + 8..].trim_start().to_string(),
            None => String::new(),
        };
    }
    text.to_string()
}

fn read_openai_doc(ep: &Endpoint, doc: &Value) -> Result<(Reply, String), Failure> {
    if let Some(err) = doc.get("error") {
        return Err(Failure::fatal(format!(
            "{}: {}",
            ep.who(),
            short(&err.to_string(), 300)
        )));
    }
    let choice = doc
        .get("choices")
        .and_then(|c| c.get(0))
        .cloned()
        .unwrap_or(Value::Null);
    let msg = choice.get("message").cloned().unwrap_or(Value::Null);
    let mut calls = Vec::new();
    for (i, c) in msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let f = c.get("function").cloned().unwrap_or(Value::Null);
        calls.push(ToolCall {
            id: c
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| format!("call_{i}"), str::to_string),
            name: f
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            arguments: args_of(f.get("arguments").unwrap_or(&Value::Null)),
        });
    }
    let raw = text_of(msg.get("content").unwrap_or(&Value::Null));
    let thought = msg
        .get("reasoning")
        .or_else(|| msg.get("reasoning_content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            if raw.trim_start().starts_with("<think>") {
                raw.clone()
            } else {
                String::new()
            }
        });
    let usage = doc.get("usage").cloned().unwrap_or(Value::Null);
    Ok((
        Reply {
            content: strip_think(&raw),
            tool_calls: calls,
            input_tokens: usage
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output_tokens: usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            billed_usd: usage
                .get("cost")
                .and_then(Value::as_f64)
                .filter(|c| c.is_finite() && *c >= 0.0),
            model: doc
                .get("model")
                .and_then(Value::as_str)
                .map_or_else(|| ep.model.clone(), str::to_string),
            finish: choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            thought: String::new(),
        },
        thought,
    ))
}

/// Server-sent events, line by line, with the idle limit between pieces.
struct Lines {
    stream: futures_util::stream::BoxStream<'static, reqwest::Result<bytes::Bytes>>,
    buf: Vec<u8>,
    idle: Duration,
    who: String,
}

impl Lines {
    fn new(r: reqwest::Response, idle: Duration, who: String) -> Lines {
        Lines {
            stream: r.bytes_stream().boxed(),
            buf: Vec::new(),
            idle,
            who,
        }
    }

    async fn next(&mut self) -> Result<Option<String>, Failure> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Ok(Some(
                    String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string(),
                ));
            }
            let next = tokio::time::timeout(self.idle, self.stream.next())
                .await
                .map_err(|_| {
                    Failure::transient(format!(
                        "{} went quiet for {:.0} s (ai_timeout)",
                        self.who,
                        self.idle.as_secs_f64()
                    ))
                })?;
            match next {
                Some(Ok(chunk)) => self.buf.extend_from_slice(&chunk),
                Some(Err(e)) => {
                    return Err(Failure::transient(format!(
                        "{}: the answer was cut off ({e})",
                        self.who
                    )));
                }
                None => {
                    if self.buf.is_empty() {
                        return Ok(None);
                    }
                    let line: Vec<u8> = std::mem::take(&mut self.buf);
                    return Ok(Some(String::from_utf8_lossy(&line).trim_end().to_string()));
                }
            }
        }
    }
}

async fn read_openai_stream(
    ep: &Endpoint,
    r: reqwest::Response,
    on_text: Option<&(dyn Fn(&str) + Send + Sync)>,
) -> Result<(Reply, String), Failure> {
    let who = ep.who();
    let mut lines = Lines::new(r, ep.idle, who.clone());
    let mut parts = String::new();
    let mut thought = String::new();
    let mut calls: Vec<(u64, String, String, String)> = Vec::new(); // index, id, name, args
    let (mut finish, mut model, mut input, mut output) = (String::new(), ep.model.clone(), 0, 0);
    let mut billed: Option<f64> = None;
    let mut shown = ThinkFilter::default();
    let mut done = false;
    while let Some(line) = lines.next().await? {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            done = true;
            break;
        }
        let Ok(ev) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(err) = ev.get("error") {
            let e = err.to_string().to_lowercase();
            let busy = [
                "overloaded",
                "rate limit",
                "rate_limit",
                "timeout",
                "unavailable",
            ]
            .iter()
            .any(|w| e.contains(w));
            let mut f = Failure::fatal(format!("{who}: {}", short(&err.to_string(), 300)));
            f.retryable = busy;
            return Err(f);
        }
        if let Some(m) = ev.get("model").and_then(Value::as_str) {
            model = m.to_string();
        }
        if let Some(u) = ev.get("usage").filter(|u| u.is_object()) {
            billed = u
                .get("cost")
                .and_then(Value::as_f64)
                .filter(|c| c.is_finite() && *c >= 0.0)
                .or(billed);
            input = u
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(input);
            output = u
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(output);
        }
        for ch in ev
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let d = ch
                .get("delta")
                .or_else(|| ch.get("message"))
                .cloned()
                .unwrap_or(Value::Null);
            let piece = text_of(d.get("content").unwrap_or(&Value::Null));
            if !piece.is_empty() {
                parts.push_str(&piece);
                let show = shown.feed(&piece);
                if let Some(f) = on_text
                    && !show.is_empty()
                {
                    f(&show);
                }
            }
            if let Some(t) = d
                .get("reasoning")
                .or_else(|| d.get("reasoning_content"))
                .and_then(Value::as_str)
            {
                thought.push_str(t);
            }
            for tc in d
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let idx = tc
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(calls.len() as u64);
                let slot = match calls.iter().position(|c| c.0 == idx) {
                    Some(i) => i,
                    None => {
                        calls.push((idx, String::new(), String::new(), String::new()));
                        calls.len() - 1
                    }
                };
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    calls[slot].1 = id.to_string();
                }
                let f = tc.get("function").cloned().unwrap_or(Value::Null);
                if let Some(n) = f.get("name").and_then(Value::as_str) {
                    calls[slot].2.push_str(n);
                }
                match f.get("arguments") {
                    Some(Value::String(a)) => calls[slot].3.push_str(a),
                    Some(v @ Value::Object(_)) => calls[slot].3 = v.to_string(),
                    _ => {}
                }
            }
            if let Some(fr) = ch.get("finish_reason").and_then(Value::as_str) {
                finish = fr.to_string();
            }
        }
    }
    if !done && finish.is_empty() && parts.is_empty() && calls.is_empty() {
        return Err(Failure::transient(format!("{who}: the answer was cut off")));
    }
    if parts.trim_start().starts_with("<think>") && thought.is_empty() {
        thought = parts.clone();
    }
    Ok((
        Reply {
            billed_usd: billed,
            content: strip_think(&parts),
            tool_calls: calls
                .into_iter()
                .enumerate()
                .map(|(i, (_, id, name, args))| ToolCall {
                    id: if id.is_empty() {
                        format!("call_{i}")
                    } else {
                        id
                    },
                    name,
                    arguments: args_of(&Value::String(args)),
                })
                .collect(),
            input_tokens: input,
            output_tokens: output,
            model,
            finish,
            thought: String::new(),
        },
        thought,
    ))
}

/// OpenAI-shaped messages as Anthropic's: the system prompt apart, tool calls and results as blocks,
/// turns of one role merged, a user turn first.
pub fn to_anthropic(messages: &[Value]) -> (String, Vec<Value>) {
    let mut system = Vec::new();
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = text_of(m.get("content").unwrap_or(&Value::Null));
        let (role, blocks) = match role {
            "system" => {
                if !content.is_empty() {
                    system.push(content);
                }
                continue;
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if !content.trim().is_empty() {
                    blocks.push(json!({"type": "text", "text": content}));
                }
                for c in m
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    let f = c.get("function").cloned().unwrap_or(Value::Null);
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": c.get("id").and_then(Value::as_str).unwrap_or("call"),
                        "name": f.get("name").and_then(Value::as_str).unwrap_or_default(),
                        "input": args_of(f.get("arguments").unwrap_or(&Value::Null)),
                    }));
                }
                ("assistant", blocks)
            }
            "tool" => (
                "user",
                vec![json!({"type": "tool_result",
                    "tool_use_id": m.get("tool_call_id").and_then(Value::as_str).unwrap_or("call"),
                    "content": if content.is_empty() { "(nothing)".to_string() } else { content }})],
            ),
            _ => (
                "user",
                if content.is_empty() {
                    vec![]
                } else {
                    vec![json!({"type": "text", "text": content})]
                },
            ),
        };
        if blocks.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, b)) if r == role => b.extend(blocks),
            _ => out.push((role.to_string(), blocks)),
        }
    }
    if out.first().is_some_and(|(r, _)| r == "assistant") {
        out.insert(
            0,
            (
                "user".into(),
                vec![json!({"type": "text", "text": "(go on)"})],
            ),
        );
    }
    (
        system.join("\n\n"),
        out.into_iter()
            .map(|(role, content)| json!({"role": role, "content": content}))
            .collect(),
    )
}

async fn read_anthropic_stream(
    ep: &Endpoint,
    r: reqwest::Response,
    on_text: Option<&(dyn Fn(&str) + Send + Sync)>,
) -> Result<Reply, Failure> {
    let who = ep.who();
    let streamed = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.contains("event-stream"));
    if !streamed {
        let text = r.text().await.map_err(|e| Failure::network(&who, &e))?;
        let doc: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut reply = Reply {
            model: ep.model.clone(),
            ..Reply::default()
        };
        for b in doc
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            match b.get("type").and_then(Value::as_str) {
                Some("text") => reply
                    .content
                    .push_str(b.get("text").and_then(Value::as_str).unwrap_or_default()),
                Some("tool_use") => reply.tool_calls.push(ToolCall {
                    id: b.get("id").and_then(Value::as_str).unwrap_or("call").into(),
                    name: b
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    arguments: args_of(b.get("input").unwrap_or(&Value::Null)),
                }),
                _ => {}
            }
        }
        reply.finish = doc
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into();
        if let Some(f) = on_text
            && !reply.content.is_empty()
        {
            f(&reply.content);
        }
        return Ok(reply);
    }
    let mut lines = Lines::new(r, ep.idle, who.clone());
    let mut reply = Reply {
        model: ep.model.clone(),
        ..Reply::default()
    };
    // index -> (kind, id, name, json)
    let mut blocks: HashMap<u64, (String, String, String, String)> = HashMap::new();
    let mut order: Vec<u64> = Vec::new();
    let mut stopped = false;
    while let Some(line) = lines.next().await? {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(ev) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        let idx = ev.get("index").and_then(Value::as_u64).unwrap_or(0);
        match ev.get("type").and_then(Value::as_str).unwrap_or_default() {
            "message_start" => {
                let m = ev.get("message").cloned().unwrap_or(Value::Null);
                if let Some(name) = m.get("model").and_then(Value::as_str) {
                    reply.model = name.into();
                }
                reply.input_tokens = m
                    .pointer("/usage/input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
            }
            "content_block_start" => {
                let b = ev.get("content_block").cloned().unwrap_or(Value::Null);
                let kind = b
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let input = b
                    .get("input")
                    .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()));
                blocks.insert(
                    idx,
                    (
                        kind.clone(),
                        b.get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        b.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        input.map(Value::to_string).unwrap_or_default(),
                    ),
                );
                order.push(idx);
                if kind == "text"
                    && let Some(t) = b
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|t| !t.is_empty())
                {
                    reply.content.push_str(t);
                    if let Some(f) = on_text {
                        f(t);
                    }
                }
            }
            "content_block_delta" => {
                let d = ev.get("delta").cloned().unwrap_or(Value::Null);
                match d.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "text_delta" => {
                        let t = d.get("text").and_then(Value::as_str).unwrap_or_default();
                        reply.content.push_str(t);
                        if let Some(f) = on_text
                            && !t.is_empty()
                        {
                            f(t);
                        }
                    }
                    "input_json_delta" => {
                        if let Some(b) = blocks.get_mut(&idx) {
                            b.3.push_str(
                                d.get("partial_json")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default(),
                            );
                        }
                    }
                    "thinking_delta" => {
                        reply.thought.push_str(
                            d.get("thinking")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        );
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(s) = ev.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    reply.finish = s.into();
                }
                reply.output_tokens = ev
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(reply.output_tokens);
            }
            "message_stop" => {
                stopped = true;
                break;
            }
            "error" => {
                let kind = ev
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let msg = ev
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or(kind);
                let mut f = Failure::fatal(format!("{who}: {msg}"));
                f.retryable = matches!(
                    kind,
                    "overloaded_error" | "api_error" | "rate_limit_error" | "timeout_error"
                );
                return Err(f);
            }
            _ => {}
        }
    }
    if !stopped && reply.finish.is_empty() {
        return Err(Failure::transient(format!("{who}: the answer was cut off")));
    }
    for idx in order {
        if let Some((kind, id, name, args)) = blocks.remove(&idx)
            && kind == "tool_use"
        {
            reply.tool_calls.push(ToolCall {
                id,
                name,
                arguments: args_of(&Value::String(args)),
            });
        }
    }
    Ok(reply)
}

fn chars_between(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

fn hit(title: &str, url: &str, snippet: &str) -> WebHit {
    WebHit {
        title: title.trim().into(),
        url: url.trim().into(),
        snippet: short(snippet, 400),
        backend: "model".into(),
    }
}

fn add_hit(hits: &mut Vec<WebHit>, h: WebHit) {
    if h.url.is_empty() {
        return;
    }
    match hits.iter_mut().find(|x| x.url == h.url) {
        Some(x) => {
            if x.snippet.is_empty() {
                x.snippet = h.snippet;
            }
        }
        None => hits.push(h),
    }
}

pub fn openai_search_results(doc: &Value) -> (Vec<WebHit>, String) {
    let mut hits = Vec::new();
    let mut summary = String::new();
    for item in doc
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        for c in item
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let text = c
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            for a in c
                .get("annotations")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                if a.get("type").and_then(Value::as_str) == Some("url_citation") {
                    let s = a.get("start_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let e = a.get("end_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    add_hit(
                        &mut hits,
                        hit(
                            a.get("title").and_then(Value::as_str).unwrap_or_default(),
                            a.get("url").and_then(Value::as_str).unwrap_or_default(),
                            &chars_between(&text, s, e),
                        ),
                    );
                }
            }
            summary.push_str(&text);
        }
    }
    (hits, summary)
}

pub fn anthropic_search_results(doc: &Value) -> Result<(Vec<WebHit>, String), Failure> {
    let mut hits = Vec::new();
    let mut summary = String::new();
    for b in doc
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        match b.get("type").and_then(Value::as_str).unwrap_or_default() {
            "web_search_tool_result" => match b.get("content") {
                Some(Value::Array(items)) => {
                    for r in items {
                        add_hit(
                            &mut hits,
                            hit(
                                r.get("title").and_then(Value::as_str).unwrap_or_default(),
                                r.get("url").and_then(Value::as_str).unwrap_or_default(),
                                "",
                            ),
                        );
                    }
                }
                Some(err) => {
                    let code = err
                        .get("error_code")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let mut f = Failure::fatal(format!("Anthropic's web search failed: {code}"));
                    f.retryable = matches!(code, "too_many_requests" | "unavailable");
                    return Err(f);
                }
                None => {}
            },
            "text" => {
                summary.push_str(b.get("text").and_then(Value::as_str).unwrap_or_default());
                for c in b
                    .get("citations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    add_hit(
                        &mut hits,
                        hit(
                            c.get("title").and_then(Value::as_str).unwrap_or_default(),
                            c.get("url").and_then(Value::as_str).unwrap_or_default(),
                            c.get("cited_text")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        ),
                    );
                }
            }
            _ => {}
        }
    }
    Ok((hits, summary))
}

pub fn gemini_search_results(doc: &Value) -> (Vec<WebHit>, String) {
    let cand = doc.pointer("/candidates/0").cloned().unwrap_or(Value::Null);
    let summary: String = cand
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .map(|ps| {
            ps.iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let meta = cand
        .get("groundingMetadata")
        .cloned()
        .unwrap_or(Value::Null);
    let chunks = meta
        .get("groundingChunks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut snippets: HashMap<usize, String> = HashMap::new();
    for s in meta
        .get("groundingSupports")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let text = s
            .pointer("/segment/text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for i in s
            .get("groundingChunkIndices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(i) = i.as_u64() {
                snippets
                    .entry(i as usize)
                    .or_insert_with(|| text.to_string());
            }
        }
    }
    let mut hits = Vec::new();
    for (i, c) in chunks.iter().enumerate() {
        add_hit(
            &mut hits,
            hit(
                c.pointer("/web/title")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                c.pointer("/web/uri")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                snippets.get(&i).map(String::as_str).unwrap_or_default(),
            ),
        );
    }
    (hits, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_inline_is_held_back() {
        let mut f = ThinkFilter::default();
        let out: String = [
            "<thi",
            "nk>plan ",
            "things</th",
            "ink>  The answer",
            " is 4.",
        ]
        .iter()
        .map(|p| f.feed(p))
        .collect();
        assert_eq!(out, "The answer is 4.");
        let mut g = ThinkFilter::default();
        let out: String = ["Hel", "lo"].iter().map(|p| g.feed(p)).collect();
        assert_eq!(out, "Hello");
        assert_eq!(strip_think("<think>x</think>\nYes"), "Yes");
        assert_eq!(strip_think("Yes <think>"), "Yes <think>");
    }

    #[test]
    fn messages_become_anthropic_blocks() {
        let msgs = vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "q"}),
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c1", "type": "function",
                "function": {"name": "search_recordings", "arguments": "{\"query\": \"party\"}"}}]}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "2 recordings"}),
            json!({"role": "user", "content": "and?"}),
        ];
        let (system, out) = to_anthropic(&msgs);
        assert_eq!(system, "be brief");
        assert_eq!(out.len(), 3);
        assert_eq!(out[1]["content"][0]["input"]["query"], "party");
        assert_eq!(out[2]["role"], "user");
        assert_eq!(out[2]["content"][0]["type"], "tool_result");
        assert_eq!(out[2]["content"][1]["text"], "and?");
    }

    #[test]
    fn addresses_and_keys_as_llm_py_has_them() {
        assert_eq!(
            normalize_url("ollama", "http://box:11434/"),
            "http://box:11434/v1"
        );
        assert_eq!(
            normalize_url("custom", "https://x/v1/chat/completions"),
            "https://x/v1"
        );
        let e = Endpoint::new("main", "", "openai", "", "gpt-x", "");
        assert_eq!(e.base_url, "https://api.openai.com/v1");
        assert_eq!(e.problem(), "no API key");
        let az = Endpoint::new(
            "a",
            "",
            "azure",
            "https://r.openai.azure.com/openai/deployments/d",
            "",
            "k",
        );
        assert!(
            az.url("chat/completions")
                .ends_with("chat/completions?api-version=2024-10-21")
        );
        assert_eq!(
            Endpoint::new("o", "", "ollama", "", "m", "")
                .effort()
                .as_deref(),
            Some("none")
        );
        assert!(word_in(
            "unsupported parameter: 'temperature' is",
            "temperature"
        ));
        assert!(!word_in("temperatures", "temperature"));
    }

    #[test]
    fn search_results_of_each_provider() {
        let doc = json!({"output": [{"type": "web_search_call"}, {"type": "message", "content": [{"type": "output_text",
            "text": "Lahore is big [1].", "annotations": [{"type": "url_citation", "start_index": 0, "end_index": 15,
            "url": "https://en.wikipedia.org/wiki/Lahore", "title": "Lahore"}]}]}]});
        let (hits, summary) = openai_search_results(&doc);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "Lahore is big [");
        assert!(summary.starts_with("Lahore"));
        let doc = json!({"content": [{"type": "server_tool_use"}, {"type": "web_search_tool_result", "content": [
            {"type": "web_search_result", "url": "https://a.example/", "title": "A"}]},
            {"type": "text", "text": "A says x.", "citations": [{"type": "web_search_result_location",
             "url": "https://a.example/", "title": "A", "cited_text": "x"}]}]});
        let (hits, _) = anthropic_search_results(&doc).unwrap();
        assert_eq!((hits.len(), hits[0].snippet.as_str()), (1, "x"));
        let err = json!({"content": [{"type": "web_search_tool_result", "content": {"type": "web_search_tool_result_error", "error_code": "too_many_requests"}}]});
        assert!(anthropic_search_results(&err).unwrap_err().retryable);
        let doc = json!({"candidates": [{"content": {"parts": [{"text": "Spain won."}]}, "groundingMetadata": {
            "groundingChunks": [{"web": {"uri": "https://vertexaisearch.cloud.google.com/x", "title": "uefa.com"}}],
            "groundingSupports": [{"segment": {"text": "Spain won."}, "groundingChunkIndices": [0]}]}}]});
        let (hits, summary) = gemini_search_results(&doc);
        assert_eq!(
            (
                hits[0].title.as_str(),
                hits[0].snippet.as_str(),
                summary.as_str()
            ),
            ("uefa.com", "Spain won.", "Spain won.")
        );
    }
}
