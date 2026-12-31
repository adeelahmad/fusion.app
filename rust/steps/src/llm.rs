//! The LLM executors (plan P7; research/fusion-plan-2026-12-02.md §11, §12): one model call with a fixed output shape
//! (`llm.prompt`), the app's AI workflows' map and reduce (`llm.map`, `llm.reduce`: fusion-reads' ai.rs cuts the text
//! and merges the parts, in rounds when they don't fit one call), and an answer with citations over passages of the
//! resources (`llm.ask`).
//!
//! **Which model.** A node uses Settings › AI (the endpoint `main`) unless its params name another: `endpoint`, one of
//! Settings › Ask › Models' endpoints by its id (its key stays in ask-secrets.json), or `provider` (with `base_url` and
//! `model`) of its own, whose key comes from `PYTTS_AI_API_KEY` or the provider's variable (or `ai_api_key` when it is
//! Settings › AI's provider). No key is ever kept in a flow.
//!
//! **Lanes.** Each server is a lane of its own, `remote:llm:<server>` (sized in flows.json `classes.remote`, one call
//! at a time when not): `llm:main`, `llm:<Ask endpoint id>`, `llm:<provider>` or `llm:<provider>@<host[:port]>`. A local
//! Ollama is a remote server like any other.
//!
//! **The gate.** Every call goes through fusion-reads' client and its gate (llmgate: `ai_concurrent`, `ai_per_minute`)
//! with the app's own AI work, in the background's turn and without the gate's own tries again: the engine tries again
//! by the failure's class ([`llm_failure`]): a rate limit (429, or the provider's word in a stream) after the server's
//! Retry-After; 5xx, a lost connection, a timeout or an answer cut off after the engine's waits; a missing API key, a
//! refused one or a model the server doesn't have blocks the node on it; a server that can't be reached at all (not
//! running) blocks it on `<server>:down`, and the engine tries again by itself until it answers; any other 4xx fails.
//!
//! **Memo.** On: the same prompt and inputs give the same answer, and what else a node's answer depends on is part of
//! its key ([`Step::memo_extra`]): the provider, model and settings in force when the node leaves them to the app, and
//! the text it reads off its resource (a transcript edited, or a voice named, is new work).
//!
//! **Cost.** The tokens the provider says a node's calls took (prompt and completion) are its cost, counted against the
//! run's budget (`budget.max_cost`, in tokens); streamed answers ask for them (`stream_options.include_usage`). Each call
//! is also written to the AI spend ledger in USD and guarded by the AI budgets (month, workflow, run, item; ADR-065,
//! `fusion_spend`): one that would cross a budget waits blocked on `budget` (or fails, with `on_over: stop`).

use fusion_reads::cheap;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use fusion_config::{PyError, Settings};
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use fusion_reads::ai;
use fusion_reads::db;
use fusion_reads::llm::{Client, LlmError};
use fusion_reads::llmgate::{self, Caller, GATE};
use fusion_reads::py::{dict, s};
use pycompat::{Dict, Py};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{App, app_of};

/// The LLM steps.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Prompt::new()),
        Arc::new(MapStep::new()),
        Arc::new(Reduce::new()),
        Arc::new(AskStep::new()),
    ]
}

/// The providers a node may name (fusion-reads' llm.rs presets).
pub const PROVIDERS: [&str; 8] = [
    "fusion",
    "openai",
    "azure",
    "anthropic",
    "openrouter",
    "ollama",
    "lmstudio",
    "custom",
];

/// What a node says when it leaves the system prompt to the step and its text isn't a transcript.
const GENERIC_SYSTEM: &str = "Work only from what you're given, and don't invent what isn't there. Write in \
{output_language}.";

const MAP_PROMPT: &str = "Take notes on this part ({part} of {parts}) of a longer text: every point it makes, in \
order, with its timestamps when it has them.\n\n{chunk}";

const REDUCE_PROMPT: &str = "Below are results of the same task, each done on one consecutive part of a longer text. \
Merge them into one result, in the same format: keep every distinct point and its timestamps, drop repeats, keep the \
order of events.\n\n{parts}";

const ASK_SYSTEM: &str = "Answer the question only from the numbered passages. Cite every claim with the numbers of \
the passages it comes from, in square brackets, like [2] or [1][3]. If the passages don't hold the answer, say so \
plainly. Write in {output_language}.";

// ------------------------------------------------------------------------------------------------ the model

/// The params every LLM step takes to pick its model (a JSON Schema's properties).
pub fn model_params() -> Map<String, Value> {
    let mut providers = vec![json!("")];
    providers.extend(PROVIDERS.iter().map(|p| json!(p)));
    let mut m = Map::new();
    m.insert(
        "endpoint".into(),
        json!({"type": "string", "default": "", "title": "Endpoint",
               "description": "Which model endpoint: empty or `main` for Settings › AI; else the id of one of Settings › \
                               Ask › Models' endpoints (its key stays there)."}),
    );
    m.insert(
        "provider".into(),
        json!({"type": "string", "enum": providers, "default": "", "title": "Provider",
               "description": "A provider of the node's own instead (its key from PYTTS_AI_API_KEY or the provider's \
                               variable, or Settings › AI's key when it's that provider)."}),
    );
    m.insert(
        "base_url".into(),
        json!({"type": "string", "default": "", "title": "Server",
               "description": "The provider's server (empty: its usual one; Ollama: http://localhost:11434)."}),
    );
    m.insert(
        "model".into(),
        json!({"type": "string", "default": "", "title": "Model",
               "description": "The model (empty: the endpoint's)."}),
    );
    m.insert(
        "temperature".into(),
        json!({"type": "number", "minimum": 0, "maximum": 2, "title": "Temperature",
               "description": "Left out: ai_temperature."}),
    );
    m.insert(
        "max_tokens".into(),
        json!({"type": "integer", "minimum": 1, "title": "Answer tokens",
               "description": "The most an answer may take; left out: ai_max_tokens."}),
    );
    m
}

/// A step's params schema: its own properties, then the model's.
pub fn schema_with(own: Value, required: &[&str]) -> Value {
    let mut props = own.as_object().cloned().unwrap_or_default();
    for (k, v) in model_params() {
        props.insert(k, v);
    }
    json!({"type": "object", "required": required, "properties": props})
}

pub fn text_param(params: &Value, k: &str) -> String {
    params
        .get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

/// `host[:port]` of a URL (lower case), or None when it has none.
pub fn host_of(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    (!authority.is_empty()).then(|| authority.to_lowercase())
}

/// The server a node's calls go to, as its lane names it (without `remote:`): `llm:main`, `llm:<Ask endpoint id>`,
/// `llm:<provider>` or `llm:<provider>@<host[:port]>`.
pub fn server_of(params: &Value) -> String {
    let provider = text_param(params, "provider").to_lowercase();
    if !provider.is_empty() {
        return match host_of(&text_param(params, "base_url")) {
            Some(h) => format!("llm:{provider}@{h}"),
            None => format!("llm:{provider}"),
        };
    }
    match text_param(params, "endpoint").as_str() {
        "" | "main" => "llm:main".into(),
        e => format!("llm:{e}"),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskFile {
    models: AskModels,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskModels {
    endpoints: Vec<AskEndpoint>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct AskEndpoint {
    id: String,
    provider: String,
    base_url: String,
    model: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskSecrets {
    endpoint_keys: BTreeMap<String, String>,
}

/// One of Settings › Ask › Models' endpoints (ask.json) with its key (ask-secrets.json), by its id.
fn ask_endpoint(home: &Path, id: &str) -> Option<(AskEndpoint, String)> {
    let text = std::fs::read_to_string(home.join("ask.json")).ok()?;
    let file: AskFile = serde_json::from_str(&text).ok()?;
    let found = file.models.endpoints.into_iter().find(|e| e.id == id)?;
    let key = fusion_config::vault::read_to_string(home, "ask-secrets.json")
        .ok()
        .and_then(|t| serde_json::from_str::<AskSecrets>(&t).ok())
        .and_then(|s| s.endpoint_keys.get(id).cloned())
        .unwrap_or_default();
    Some((found, key))
}

/// What a node's params pick, with the settings in force: the endpoint, its server and model, and how calls go.
#[derive(Clone)]
pub struct Choice {
    /// Its lane's server (without `remote:`).
    pub server: String,
    /// `main`, an Ask endpoint's id, or the node's own provider.
    pub endpoint: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    key: String,
    pub api_version: String,
    pub reasoning: String,
    pub temperature: f64,
    pub max_tokens: i64,
    /// ai_timeout: how long a server may take to start answering.
    pub timeout: f64,
    /// ai_call_timeout: how long a whole answer may take.
    pub call_timeout: f64,
    pub context_tokens: i64,
    pub language: String,
}

fn cfg_text(cfg: &Settings, k: &str) -> String {
    fusion_reads::py::str_or_empty(cfg.get(k))
        .trim()
        .to_string()
}

fn cfg_num(cfg: &Settings, k: &str, default: f64) -> f64 {
    fusion_reads::py::number(cfg.get(k)).unwrap_or(default)
}

/// A failure of the ported Python-shaped code (the catalogue, a template), as the jobs' rule classes it.
pub fn py_failure(e: &PyError) -> StepError {
    StepError::from_python(e.kind, &e.message, fusion_reads::jobs::passing(e))
}

/// The model a node's params pick, with the settings as they are now.
pub fn choose(cfg: &Settings, home: &Path, params: &Value) -> Result<Choice, StepError> {
    choose_for(cfg, home, params, None)
}

/// How many characters a prompt may have for the model these params pick. None: it can't be said now.
pub fn room(app: &App, params: &Value) -> Option<usize> {
    let mut m = Model::for_node(app, params).ok()?;
    usize::try_from(m.budget()).ok()
}

/// The model a bulk node's params pick (ADR-123): `endpoint: "cheap"` is the cheap model; a node that names no
/// model of its own takes it too when it is on for the node's `task` (`names`, `labels`, `qa`, `rank`) and ready.
pub fn choose_for(
    cfg: &Settings,
    home: &Path,
    params: &Value,
    task: Option<&str>,
) -> Result<Choice, StepError> {
    let main_provider = match cfg_text(cfg, "ai_provider").to_lowercase() {
        p if p.is_empty() => "openai".to_string(),
        p => p,
    };
    let own = text_param(params, "provider").to_lowercase();
    let mut named = text_param(params, "endpoint");
    let server = server_of(params);
    if named == cheap::ENDPOINT {
        if let Ok(c) = cheap::client_in(home, cfg) {
            let problem = cheap::problem(home, &c);
            if !problem.is_empty() {
                return Err(StepError::blocked(format!("{server}:cheap"), problem)
                    .with_kind("no cheap model"));
            }
        }
        let _ = cheap::ensure_local_price(home);
    } else if named.is_empty()
        && own.is_empty()
        && text_param(params, "model").is_empty()
        && task.is_some_and(|t| cheap::ready_for(home, cfg, t))
    {
        named = cheap::ENDPOINT.to_string();
    }
    let (endpoint, provider, base_url, model, key) = if !own.is_empty() {
        let same = own == main_provider;
        (
            own.clone(),
            own,
            text_param(params, "base_url"),
            if same {
                cfg_text(cfg, "ai_model")
            } else {
                String::new()
            },
            if same {
                cfg_text(cfg, "ai_api_key")
            } else {
                String::new()
            },
        )
    } else if named == cheap::ENDPOINT {
        let (provider, base, model, key) = cheap::for_node(home);
        (named, provider, base, model, key)
    } else if !named.is_empty() && named != "main" {
        if let Some((e, key)) = ask_endpoint(home, &named) {
            (
                named,
                e.provider.trim().to_lowercase(),
                e.base_url,
                e.model,
                key,
            )
        } else if let Some(model) = fusion_reads::llm::own_named(&named) {
            let own = fusion_reads::llm::BUILTIN.to_string();
            (named, own, String::new(), model, String::new())
        } else {
            return Err(StepError::blocked(
                server,
                format!("there's no model endpoint `{named}` in Settings › Models"),
            )
            .with_kind("no endpoint"));
        }
    } else {
        (
            "main".to_string(),
            main_provider,
            cfg_text(cfg, "ai_base_url"),
            cfg_text(cfg, "ai_model"),
            cfg_text(cfg, "ai_api_key"),
        )
    };
    let given = text_param(params, "model");
    Ok(Choice {
        server,
        endpoint,
        provider,
        base_url,
        model: if given.is_empty() { model } else { given },
        key,
        api_version: cfg_text(cfg, "ai_api_version"),
        reasoning: cfg_text(cfg, "ai_reasoning"),
        temperature: params
            .get("temperature")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| cfg_num(cfg, "ai_temperature", 0.2)),
        max_tokens: params
            .get("max_tokens")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| cfg_num(cfg, "ai_max_tokens", 2000.0) as i64),
        timeout: cfg_num(cfg, "ai_timeout", 180.0),
        call_timeout: cfg_num(cfg, "ai_call_timeout", 900.0),
        context_tokens: cfg_num(cfg, "ai_context_tokens", 32000.0) as i64,
        language: match cfg_text(cfg, "ai_output_language") {
            l if l.is_empty() => "English".to_string(),
            l => l,
        },
    })
}

impl Choice {
    /// What the answer depends on beside the prompt (part of the memo key).
    pub fn shapes(&self) -> Value {
        json!({"provider": self.provider, "model": self.model, "temperature": self.temperature,
               "max_tokens": self.max_tokens, "reasoning": self.reasoning, "language": self.language,
               "context_tokens": self.context_tokens})
    }

    /// The client for it, or why it can't be used yet (blocked on it).
    pub fn client(&self) -> Result<Client, StepError> {
        let mut c = Client::new(
            &self.provider,
            &self.base_url,
            &self.model,
            &self.key,
            &self.api_version,
            self.timeout,
            self.temperature,
            self.max_tokens,
            &self.reasoning,
        )
        .map_err(|e| StepError::permanent(e.message).with_kind("provider"))?;
        let problem = c.problem();
        if !problem.is_empty() {
            let what = if problem.contains("API key") {
                "key"
            } else if problem.contains("ai_model") {
                "model"
            } else {
                "base_url"
            };
            let whose = match self.endpoint.as_str() {
                "main" => "Settings › AI".to_string(),
                cheap::ENDPOINT => "Settings › AI › Cheap model".to_string(),
                e if e == self.provider => {
                    "the node's own provider: set its model and server, and its key in the environment".to_string()
                }
                e => format!("Settings › Ask › Models, endpoint {e}"),
            };
            return Err(StepError::blocked(
                format!("{}:{what}", self.server),
                format!("{problem} ({whose})"),
            )
            .with_kind(format!("no {what}")));
        }
        if self.endpoint == cheap::ENDPOINT && c.provider != fusion_reads::llm::BUILTIN {
            // the cheap model's own key only, never the main model's from the environment
            c.key = self.key.clone();
        }
        c.stream_usage = true;
        c.endpoint = self.endpoint.clone();
        c.body_timeout = (self.call_timeout > 0.0).then_some(self.call_timeout);
        Ok(c)
    }
}

/// A model to call: the endpoint's client inside ai.rs's workflow runner (its budget, its system prompt, its map's
/// calls and reduce's rounds), moved to a blocking thread for each call and back.
pub struct Model {
    pub runner: ai::Runner,
    pub choice: Choice,
}

impl Model {
    /// The model a node's params pick (the gate set as the settings are now), or why it can't be used.
    pub fn for_node(app: &App, params: &Value) -> Result<Model, StepError> {
        Model::for_task(app, params, None)
    }

    /// The model a bulk node's params pick: the cheap model when it is on for `task` and the node names no model
    /// of its own (ADR-123), else as [`Model::for_node`].
    pub fn for_bulk(app: &App, params: &Value, task: &str) -> Result<Model, StepError> {
        Model::for_task(app, params, Some(task))
    }

    fn for_task(app: &App, params: &Value, task: Option<&str>) -> Result<Model, StepError> {
        let cfg = app.api.cfg().map_err(|e| py_failure(&e))?;
        GATE.configure(&cfg);
        let home = fusion_reads::api::home(&app.api);
        let choice = choose_for(&cfg, &home, params, task)?;
        let client = choice.client()?;
        Ok(Model {
            runner: ai::Runner::new(client, cfg, None),
            choice,
        })
    }

    pub fn client(&mut self) -> &mut Client {
        &mut self.runner.client
    }

    /// How it was made: the endpoint, provider and model, its executor (`llm:<endpoint>/<model>`, as `generations`
    /// writes it) and the tokens the provider said the calls took.
    pub fn about(&self) -> Value {
        let c = &self.runner.client;
        json!({"endpoint": self.choice.endpoint, "server": self.choice.server, "provider": c.provider,
               "model": c.model, "executor": format!("llm:{}/{}", self.choice.endpoint, c.model),
               "tokens": {"prompt": c.tokens.0, "completion": c.tokens.1}})
    }

    /// The tokens the provider reported, as the run's cost (None: it reported none).
    pub fn cost(&self) -> Option<f64> {
        let (i, o) = self.runner.client.tokens;
        (i + o > 0).then_some((i + o) as f64)
    }

    /// The system prompt: the node's own (filled), else the workflows' for a transcript, else a short one.
    pub fn system(&self, given: &str, transcript: bool) -> Result<String, StepError> {
        let mut values = Dict::new();
        values.insert(s("output_language"), s(self.choice.language.clone()));
        let template = if !given.trim().is_empty() {
            given
        } else if transcript {
            ai::SYSTEM
        } else {
            GENERIC_SYSTEM
        };
        ai::fill(template, &values).map_err(|e| py_failure(&e))
    }

    /// One chat: the messages, an answer's text (without a leading <think> block), or the failure as the engine
    /// takes it.
    pub fn chat(&mut self, messages: &[Py], what: &str) -> Result<String, StepError> {
        let server = self.choice.server.clone();
        let reply = self
            .runner
            .client
            .chat(messages, None, None, None, None, what)
            .map_err(|e| llm_failure(&e, &server))?;
        Ok(reply.content.trim().to_string())
    }

    /// One chat that may write this much at most, and whether it was cut off there.
    pub fn chat_up_to(
        &mut self,
        messages: &[Py],
        tokens: i64,
        what: &str,
    ) -> Result<(String, bool), StepError> {
        let server = self.choice.server.clone();
        let reply = self
            .runner
            .client
            .chat(messages, None, None, Some(tokens), None, what)
            .map_err(|e| llm_failure(&e, &server))?;
        Ok((reply.content.trim().to_string(), reply.finish == "length"))
    }

    /// Characters of text that fit in one call (ai_context_tokens, or the server's own smaller context).
    pub fn budget(&mut self) -> i64 {
        self.runner.budget()
    }
}

/// What a failed model call means for the item:
/// - no connection at all (refused, no route, the name not found, the connect unanswered: the client's
///   `unreachable`): blocked on `<server>:down`, which the engine tries again by itself, one item at a time, until the
///   server answers (ADR-029);
/// - a rate limit (429, or the provider saying so in a stream): after the server's Retry-After (the engine's waits
///   when it gives none);
/// - Fusion's own model still being fetched or loaded: looked at again in a while, however long that takes;
/// - 5xx, a connection lost after it was made, a timeout, an answer cut off or too slow: transient;
/// - an API key refused (401), or a model the server doesn't have (404): blocked on it;
/// - any other 4xx, and what trying again can't mend: permanent.
pub fn llm_failure(e: &LlmError, server: &str) -> StepError {
    let m = e.message.clone();
    let low = m.to_lowercase();
    if e.status == 0 && m == "cancelled" {
        return StepError::cancelled();
    }
    if let Some(queue) = e.over_budget {
        // an AI budget would be crossed (ADR-065): wait for room (a budget raised, a new month), or fail
        return if queue {
            StepError::blocked("budget", m).with_kind("budget")
        } else {
            StepError::permanent(m).with_kind("budget")
        };
    }
    if e.unreachable {
        return StepError::blocked(
            format!("{server}:down"),
            format!(
                "{server} isn't answering. These items wait and go on by themselves once it answers."
            ),
        )
        .with_kind("down")
        .with_detail(m);
    }
    if e.status == 429
        || (e.status == 0
            && e.retryable
            && (low.contains("rate limit") || low.contains("rate_limit")))
    {
        let after = e.retry_after.map_or(0, |w| w.max(0.0).ceil() as u64);
        return StepError::rate_limited(after, m).with_kind("rate limited");
    }
    if e.status == 401 {
        return StepError::blocked(
            format!("{server}:key"),
            format!("the server refused the API key: {m}"),
        )
        .with_kind("http 401");
    }
    if e.status == 404 && low.contains("model") {
        return StepError::blocked(format!("{server}:model"), m).with_kind("no model");
    }
    if e.status == 503 && m.contains(fusion_reads::llm::COMES_BY_ITSELF) {
        // (loaded in seconds; the engine's waits after a failure are minutes, and there are three)
        return StepError::pending(5, m).with_kind("getting ready");
    }
    if e.retryable || e.status >= 500 {
        let kind = if e.status >= 500 {
            format!("http {}", e.status)
        } else if low.contains("timed out")
            || low.contains("timeout")
            || low.contains("no complete answer")
        {
            "timeout".to_string()
        } else if low.contains("cut off") {
            "cut off".to_string()
        } else if e.status > 0 {
            format!("http {}", e.status)
        } else {
            "connection".to_string()
        };
        return StepError::transient(m).with_kind(kind);
    }
    StepError::permanent(m).with_kind(if e.status > 0 {
        format!("http {}", e.status)
    } else {
        "llm".to_string()
    })
}

/// A failure of ai.rs's workflow code: the model's own (its status kept by the client), or the code's.
fn runner_failure(e: &PyError, model: &mut Model) -> StepError {
    match model.runner.client.last_error.take() {
        Some(le) if e.kind == "LLMError" => llm_failure(&le, &model.choice.server),
        _ => py_failure(e),
    }
}

/// Puts the gate's caller back when its work ends (or unwinds), so the thread's next job isn't taken for this one.
struct Calling;

impl Calling {
    fn set(c: Arc<Caller>) -> Calling {
        llmgate::set_caller(Some(c));
        Calling
    }
}

impl Drop for Calling {
    fn drop(&mut self) {
        llmgate::set_caller(None);
    }
}

/// Runs `work` with the model on a blocking thread, as the gate's caller for this item: in the background's turn,
/// without the gate's own tries again (the engine tries again, by the failure's class), its wait in the gate given up
/// when the item is cancelled. The model comes back for the next call.
pub async fn with_model<T: Send + 'static>(
    ctx: &StepCtx<'_>,
    model: Model,
    work: impl FnOnce(&mut Model) -> Result<T, StepError> + Send + 'static,
) -> Result<(T, Model), StepError> {
    let caller = Arc::new(Caller {
        what: Mutex::new(format!(
            "flow run {}: {} on {}",
            ctx.run,
            ctx.node,
            reference(ctx.resource)
        )),
        priority: "background".into(),
        retries: Some(0),
        ..Caller::default()
    });
    let mine = caller.clone();
    // its calls count against the run's, the item's and the workflow's AI budgets (ADR-065)
    let mut model = model;
    model.runner.client.spend = Some(crate::budget::scope_of(ctx));
    let task = tokio::task::spawn_blocking(move || {
        let _calling = Calling::set(mine);
        let mut model = model;
        work(&mut model).map(|t| (t, model))
    });
    tokio::select! {
        () = ctx.cancel.cancelled() => {
            caller.cancelled.store(true, Ordering::Relaxed);
            Err(StepError::cancelled())
        }
        done = task => match done {
            Ok(r) => r,
            Err(e) => Err(StepError::crash(format!("the model call stopped: {e}"))),
        },
    }
}

/// A resource as the app names it: `m<id>` for a recording, `x<id>` for any other.
pub fn reference(r: &ResourceView) -> String {
    match r.media_id {
        Some(m) => format!("m{m}"),
        None => format!("x{}", r.id),
    }
}

// ------------------------------------------------------------------------------------------------ the text

/// The text a step reads off its resource: a recording's transcript as the app's AI work reads it (`[hh:mm:ss]
/// Speaker: text`), else the text found in it (`resource_text`, page by page).
pub struct Found {
    pub lines: Vec<String>,
    pub transcript: bool,
}

impl Found {
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

/// Reads a resource's text (empty when it has none).
pub fn resource_text(app: &App, r: &ResourceView) -> Result<Found, StepError> {
    text_of_ids(app, r.media_id, Some(r.id))
}

/// [`resource_text`] of a recording's and a resource's numbers.
pub fn text_of_ids(
    app: &App,
    media: Option<i64>,
    resource: Option<i64>,
) -> Result<Found, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    if let Some(mid) = media {
        let lines = fusion_reads::catalog::transcript_lines(&st, mid, None, None, true)
            .map_err(|e| py_failure(&e))?;
        if !lines.is_empty() {
            return Ok(Found {
                lines,
                transcript: true,
            });
        }
    }
    // what the file says, without the key phrases, names and labels Fusion's own workflows wrote about it; those are
    // all there is for a picture with no words in it
    let list = fusion_reads::rag_texts::IS_LIST;
    let sql = format!(
        "SELECT t.text FROM resource_text t WHERE t.resource_id = ?1 AND (NOT {list} OR NOT EXISTS (SELECT 1 FROM \
         resource_text t WHERE t.resource_id = ?1 AND NOT {list})) \
         ORDER BY COALESCE(t.page, 0), COALESCE(t.t0, 0), t.id"
    );
    let rows = match db::all(&st, &sql, &[Py::Int(resource.unwrap_or(0).into())]) {
        Ok(rows) => rows,
        Err(e) if e.message.contains("no such table") => Vec::new(),
        Err(e) => return Err(py_failure(&e)),
    };
    let lines = rows
        .iter()
        .flat_map(|row| {
            db::at(row, "text")
                .to_str()
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|l| !l.trim().is_empty())
        .collect();
    Ok(Found {
        lines,
        transcript: false,
    })
}

/// A text value as text: a string as it is, anything else as JSON.
/// A data object's fields as `data_<field>` placeholders (fields named with letters, digits and _).
pub fn data_fields(v: Option<&Value>) -> Vec<(String, String)> {
    let Some(Value::Object(m)) = v else {
        return Vec::new();
    };
    m.iter()
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(|(k, v)| (format!("data_{k}"), as_text(v)))
        .collect()
}

pub fn as_text(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// The text a step works on: its `text` input when an edge brought one, else its resource's.
fn text_of(app: &App, r: &ResourceView, inputs: &Inputs) -> Result<Found, StepError> {
    match inputs.get("text").filter(|v| !v.is_null()) {
        Some(v) => Ok(Found {
            lines: as_text(v).lines().map(str::to_string).collect(),
            transcript: false,
        }),
        None => resource_text(app, r),
    }
}

/// What the answer depends on beside the params and inputs (the memo key's `@extra`): the model and settings as the
/// node's params pick them now, and, when it reads its resource's text, that text's digest.
pub fn extra_for(
    params: &Value,
    r: &ResourceView,
    reads_resource: bool,
    env: &StepEnv,
) -> Option<Value> {
    let app = app_of(env)?;
    let mut extra = Map::new();
    let model = app.api.cfg().ok().and_then(|cfg| {
        choose(&cfg, &fusion_reads::api::home(&app.api), params)
            .ok()
            .map(|c| c.shapes())
    });
    extra.insert("model".into(), model.unwrap_or(Value::Null));
    if reads_resource {
        let text = resource_text(app, r).ok().map(|f| {
            Value::String(format!(
                "sha256:{}",
                fusion_flow::memo::sha256_hex(f.text().as_bytes())
            ))
        });
        extra.insert("text".into(), text.unwrap_or(Value::Null));
    }
    Some(Value::Object(extra))
}

pub fn no_app() -> StepError {
    StepError::blocked("app", "this step runs inside the app").with_kind("no app")
}

/// The values a prompt's {placeholders} are filled from: the resource's names and facts, the output language, and
/// what the step adds.
pub fn placeholders(r: &ResourceView, language: &str, extra: Vec<(&str, String)>) -> Dict {
    let mut d = Dict::new();
    let fact = |k: &str| {
        r.facts
            .get(k)
            .map(|f| as_text(&f.value))
            .filter(|t| !t.is_empty())
    };
    let name = r.name.clone().unwrap_or_default();
    let mut put = |k: &str, v: String| d.insert(s(k), s(v));
    put("title", fact("title").unwrap_or_else(|| name.clone()));
    put("name", name);
    put("kind", r.kind.clone());
    put("path", r.path.clone().unwrap_or_default());
    put("mime", r.mime.clone().unwrap_or_default());
    put("ext", r.ext.clone().unwrap_or_default());
    put("ref", reference(r));
    put(
        "date",
        fact("dated")
            .or_else(|| fact("created"))
            .unwrap_or_default(),
    );
    put("output_language", language.to_string());
    for (k, v) in extra {
        put(k, v);
    }
    d
}

pub fn fill(template: &str, values: &Dict) -> Result<String, StepError> {
    ai::fill(template, values).map_err(|e| py_failure(&e))
}

pub fn uses_text(template: &str) -> bool {
    template.contains("{text}") || template.contains("{transcript}")
}

pub fn message(role: &str, content: String) -> Py {
    dict([("role", s(role)), ("content", s(content))])
}

// ------------------------------------------------------------------------------------------------ JSON answers

/// A value nearly in a schema's shape, put in it where only one reading is likely: text asked for and an object with
/// one name in it given, a number asked for and its digits as text given, a list asked for and a
/// single value given, and an object around a list left out or put in. Anything else stays as it is.
fn mended(schema: &Value, v: Value) -> Value {
    let want = schema["type"].as_str().unwrap_or_default();
    match (want, v) {
        ("string", Value::Object(o)) => {
            let named = ["label", "name", "title", "text", "value"]
                .iter()
                .find_map(|k| o.get(*k).and_then(Value::as_str));
            let texts: Vec<&str> = o.values().filter_map(Value::as_str).collect();
            match named.or(match texts[..] {
                [one] => Some(one),
                _ => None,
            }) {
                Some(t) => json!(t),
                None => Value::Object(o),
            }
        }
        ("integer", Value::String(t)) => match t.trim().parse::<i64>() {
            Ok(n) => json!(n),
            Err(_) => Value::String(t),
        },
        ("number", Value::String(t)) => match t.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => json!(n),
            _ => Value::String(t),
        },
        ("array", Value::Array(items)) => Value::Array(
            items
                .into_iter()
                .map(|x| mended(&schema["items"], x))
                .collect(),
        ),
        ("array", Value::Object(mut o)) => {
            let key = match o.iter().filter(|(_, x)| x.is_array()).collect::<Vec<_>>()[..] {
                [(k, _)] if o.len() == 1 => Some(k.clone()),
                _ => None,
            };
            match key.and_then(|k| o.remove(&k)) {
                Some(list) => mended(schema, list),
                None => json!([mended(&schema["items"], Value::Object(o))]),
            }
        }
        ("array", x) if !x.is_null() => json!([mended(&schema["items"], x)]),
        ("object", Value::Object(o)) => Value::Object(
            o.into_iter()
                .map(|(k, x)| {
                    let of = &schema["properties"][k.as_str()];
                    let x = if of.is_null() { x } else { mended(of, x) };
                    (k, x)
                })
                .collect(),
        ),
        ("object", Value::Array(items)) => {
            let only = match schema["required"].as_array().map(Vec::as_slice) {
                Some([Value::String(k)]) if schema["properties"][k.as_str()]["type"] == "array" => {
                    Some(k.clone())
                }
                _ => None,
            };
            match only {
                Some(k) => {
                    let list = mended(&schema["properties"][k.as_str()], Value::Array(items));
                    json!({ k: list })
                }
                None => Value::Array(items),
            }
        }
        (_, x) => x,
    }
}

/// A JSON answer, as the model wrote it (a fence around it, or a word before it, taken off), checked against the
/// schema (the params' subset: type, enum, const, ranges, lengths, items, properties, required); or what's wrong.
pub fn json_answer(text: &str, schema: &Value) -> Result<Value, String> {
    let t = text.trim();
    let t = match t.strip_prefix("```") {
        Some(rest) => {
            let body = rest.split_once('\n').map_or("", |(_, b)| b);
            body.trim_end().strip_suffix("```").unwrap_or(body).trim()
        }
        None => t,
    };
    let v: Value = match serde_json::from_str(t) {
        Ok(v) => v,
        Err(e) => {
            let start = t.find(['{', '[']);
            let end = t.rfind(['}', ']']);
            match (start, end) {
                (Some(a), Some(b)) if b > a => {
                    serde_json::from_str(&t[a..=b]).map_err(|_| format!("it isn't JSON ({e})"))?
                }
                _ => return Err(format!("it isn't JSON ({e})")),
            }
        }
    };
    let mut problems = Vec::new();
    fusion_flow::params::check(schema, &v, "", &mut problems);
    if problems.is_empty() {
        return Ok(v);
    }
    // a small model's near misses, mended when that makes it meet the schema
    let near = mended(schema, v);
    let mut left = Vec::new();
    fusion_flow::params::check(schema, &near, "", &mut left);
    if left.is_empty() {
        return Ok(near);
    }
    Err(problems
        .iter()
        .map(|p| {
            if p.at.is_empty() {
                format!("the value {}", p.message)
            } else {
                format!("{} {}", p.at, p.message)
            }
        })
        .collect::<Vec<_>>()
        .join("; "))
}

// ------------------------------------------------------------------------------------------------ llm.prompt

/// `llm.prompt`: one model call with a fixed output shape: text, or JSON checked against the schema in its params
/// (a reply that doesn't meet it gets one turn to mend it, then the item fails).
pub struct Prompt {
    spec: StepSpec,
}

impl Prompt {
    fn new() -> Prompt {
        Prompt {
            spec: StepSpec::new("llm.prompt", 1, Class::Remote)
                .title("Prompt a model")
                .doc(
                    "One call to a model (Settings › AI's, or one the node names) with a prompt filled from its \
                     inputs and resource: {text} (the text input, else the resource's transcript or text), {data} \
                     (the data input; each field of an object also as {data_<field>}), {title}, {name}, {kind}, {path}, {ref}, {date}, {output_language}. The answer \
                     is text, or JSON checked against a schema.",
                )
                .group("external/llm")
                .role(Role::Make)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("{text}; left unconnected: the resource's transcript or text"),
                )
                .input(
                    Port::new("data", PortType::Json)
                        .optional()
                        .doc("{data}, as JSON"),
                )
                .input(
                    Port::new("resource", PortType::Resource)
                        .optional()
                        .doc("the resource (its names and facts fill the prompt)"),
                )
                .output(Port::new("text", PortType::Text).doc("the answer"))
                .output(
                    Port::new("json", PortType::Json)
                        .doc("the answer as JSON (output json), checked against the schema"),
                )
                .output(Port::new("model", PortType::Json).doc(
                    "how it was made: endpoint, provider, model, executor, tokens",
                ))
                .remote("llm:main")
                .params(schema_with(
                    json!({
                        "prompt": {"type": "string", "minLength": 1, "title": "Prompt",
                                   "description": "What to ask; {placeholders} are filled (see the step's doc)."},
                        "system": {"type": "string", "default": "", "title": "System",
                                   "description": "Instructions before it (empty: the workflows' for a transcript, else a short one)."},
                        "output": {"type": "string", "enum": ["text", "json"], "default": "text", "title": "Answer"},
                        "schema": {"type": "object", "default": {}, "title": "JSON Schema",
                                   "description": "output json: what the answer must be (type, enum, required, properties, items, ranges)."}
                    }),
                    &["prompt"],
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Prompt {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let reads = !inputs.get("text").is_some_and(|v| !v.is_null());
        extra_for(params, resource, reads, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(no_app)?;
        let model = Model::for_node(app, ctx.params)?;
        let template = text_param(ctx.params, "prompt");
        let found = if uses_text(&template) || inputs.get("text").is_some_and(|v| !v.is_null()) {
            text_of(app, ctx.resource, &inputs)?
        } else {
            Found {
                lines: Vec::new(),
                transcript: false,
            }
        };
        if uses_text(&template) && found.lines.is_empty() {
            return Err(StepError::permanent(
                "the prompt reads {text}, and this resource has none (no transcript, no text found in it)",
            )
            .with_kind("no text"));
        }
        let text = found.text();
        let data = inputs.get("data").map(as_text).unwrap_or_default();
        // (and each field of a data object as {data_<field>}, as a Rivet prompt template takes its inputs)
        let fields: Vec<(String, String)> = data_fields(inputs.get("data"));
        let mut given: Vec<(&str, String)> =
            vec![("text", text.clone()), ("transcript", text), ("data", data)];
        given.extend(fields.iter().map(|(k, v)| (k.as_str(), v.clone())));
        let values = placeholders(ctx.resource, &model.choice.language, given);
        let json_mode = ctx.params.get("output").and_then(Value::as_str) == Some("json");
        let schema = ctx
            .params
            .get("schema")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut user = fill(&template, &values)?;
        if json_mode {
            user.push_str(&format!(
                "\n\nReply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
                serde_json::to_string(&schema).unwrap_or_default()
            ));
        }
        let system = model.system(&text_param(ctx.params, "system"), found.transcript)?;
        let what = format!("{} (llm.prompt)", ctx.node);
        let ((answer, parsed), model) = with_model(&ctx, model, move |m| {
            let size = user.chars().count() as i64;
            if size > 8000 {
                let budget = m.budget();
                if size > budget {
                    return Err(StepError::permanent(format!(
                        "the prompt is too long for one call ({size} characters; the model's context fits about \
                         {budget}): split it with llm.map and llm.reduce"
                    ))
                    .with_kind("too long"));
                }
            }
            let mut messages = vec![message("system", system), message("user", user)];
            let answer = m.chat(&messages, &what)?;
            if !json_mode {
                return Ok((answer, None));
            }
            match json_answer(&answer, &schema) {
                Ok(v) => Ok((answer, Some(v))),
                Err(why) => {
                    messages.push(message("assistant", answer));
                    messages.push(message(
                        "user",
                        format!(
                            "That reply doesn't work: {why}. Reply again with only the JSON value, nothing else."
                        ),
                    ));
                    let again = m.chat(&messages, &what)?;
                    match json_answer(&again, &schema) {
                        Ok(v) => Ok((again, Some(v))),
                        Err(why) => Err(StepError::permanent(format!(
                            "the model's answer isn't the JSON asked for, twice: {why}"
                        ))
                        .with_kind("json shape")
                        .with_detail(again.chars().take(2000).collect::<String>())),
                    }
                }
            }
        })
        .await?;
        let mut out = StepOutputs::default()
            .value("text", Value::String(answer))
            .value("model", model.about());
        if let Some(v) = parsed {
            out = out.value("json", v);
        }
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ llm.map

/// `llm.map`: the app's workflows' map: the text cut into parts that fit the model's context (whole lines, a little
/// overlap; ai.rs's `chunk_lines`), the prompt run on each, in order; each part kept as it's done, so a pause, a stop
/// or a retry goes on from the next.
pub struct MapStep {
    spec: StepSpec,
}

impl MapStep {
    fn new() -> MapStep {
        MapStep {
            spec: StepSpec::new("llm.map", 1, Class::Remote)
                .title("Map a prompt over parts")
                .doc(
                    "As the AI workflows' map: the text (the input, else the resource's transcript or text) cut into \
                     parts that fit the model's context, and the prompt run on each ({chunk}, {part}, {parts}, and the \
                     prompt's other placeholders). Each part's answer is kept as it comes, so a stopped run goes on \
                     where it was.",
                )
                .group("external/llm")
                .role(Role::Make)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text; left unconnected: the resource's transcript or text"),
                )
                .input(Port::new("resource", PortType::Resource).optional())
                .output(Port::new("parts", PortType::Text.list()).doc("each part's answer, in order"))
                .output(Port::new("text", PortType::Text).doc("the answers together"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(schema_with(
                    json!({
                        "prompt": {"type": "string", "minLength": 1, "default": MAP_PROMPT, "title": "Prompt",
                                   "description": "Run on each part: {chunk} is the part, {part} its number, {parts} how many."},
                        "system": {"type": "string", "default": "", "title": "System"},
                        "join": {"type": "string", "enum": ["parts", "plain"], "default": "parts", "title": "Together",
                                 "description": "parts: each under \"Part i of n:\"; plain: one after another."},
                        "chunk_chars": {"type": "integer", "minimum": 0, "default": 0, "title": "Part size",
                                        "description": "Characters a part may have (0: what fits the model's context)."}
                    }),
                    &[],
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for MapStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let reads = !inputs.get("text").is_some_and(|v| !v.is_null());
        extra_for(params, resource, reads, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(no_app)?;
        let mut model = Model::for_node(app, ctx.params)?;
        let found = text_of(app, ctx.resource, &inputs)?;
        if found.lines.is_empty() {
            return Err(StepError::permanent(
                "nothing to map over: no text came, and the resource has none (no transcript, no text found in it)",
            )
            .with_kind("no text"));
        }
        let mut template = text_param(ctx.params, "prompt");
        if template.is_empty() {
            template = MAP_PROMPT.to_string();
        }
        if !template.contains("{chunk}") {
            template = format!("{}\n\n{{chunk}}", template.trim_end());
        }
        let system = model.system(&text_param(ctx.params, "system"), found.transcript)?;
        let size = ctx
            .params
            .get("chunk_chars")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let lines = found.lines;
        let (chunks, back) = with_model(&ctx, model, move |m| {
            let max = if size > 0 { size } else { m.budget() };
            Ok(ai::chunk_lines(&lines, max.max(200), 2))
        })
        .await?;
        model = back;
        let n = chunks.len();
        let sig = fusion_flow::memo::sha256_hex(chunks.join("\u{1f}").as_bytes());
        // the parts done before (a pause, a stop, a retry): kept when the parts are the same
        let mut parts: Vec<String> = ctx
            .checkpoint
            .load()
            .filter(|c| c["sig"] == json!(sig))
            .and_then(|c| c["parts"].as_array().cloned())
            .map(|p| p.iter().map(as_text).collect())
            .unwrap_or_default();
        parts.truncate(n);
        let base = placeholders(ctx.resource, &model.choice.language, Vec::new());
        for (i, chunk) in chunks.iter().enumerate().skip(parts.len()) {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let mut values = base.clone();
            values.insert(s("chunk"), s(chunk.clone()));
            values.insert(s("part"), Py::Int((i as i64 + 1).into()));
            values.insert(s("parts"), Py::Int((n as i64).into()));
            let user = fill(&template, &values)?;
            let messages = vec![message("system", system.clone()), message("user", user)];
            let what = format!("{} part {}/{n}", ctx.node, i + 1);
            let (answer, back) = with_model(&ctx, model, move |m| m.chat(&messages, &what)).await?;
            model = back;
            parts.push(answer);
            ctx.checkpoint.save(&json!({"sig": sig, "parts": parts}))?;
            (ctx.progress)((i + 1) as f64 / n as f64);
        }
        let plain = ctx.params.get("join").and_then(Value::as_str) == Some("plain");
        let joined = if plain {
            parts.join("\n\n")
        } else {
            parts
                .iter()
                .enumerate()
                .map(|(i, p)| format!("Part {} of {}:\n{p}", i + 1, parts.len()))
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let mut out = StepOutputs::default()
            .value("parts", json!(parts))
            .value("text", Value::String(joined))
            .value("model", model.about());
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ llm.reduce

/// `llm.reduce`: the app's workflows' reduce: the parts merged with the prompt (its {parts}), in rounds when they
/// don't fit one call (ai.rs's `Runner::reduce`).
pub struct Reduce {
    spec: StepSpec,
}

impl Reduce {
    fn new() -> Reduce {
        Reduce {
            spec: StepSpec::new("llm.reduce", 1, Class::Remote)
                .title("Reduce parts to one")
                .doc(
                    "As the AI workflows' reduce: the parts merged into one answer with the prompt ({parts}), in \
                     rounds when they don't fit one call.",
                )
                .group("external/llm")
                .role(Role::Make)
                .input(Port::new("parts", PortType::Text.list()).doc("what to merge, in order"))
                .output(Port::new("text", PortType::Text).doc("the merged answer"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(schema_with(
                    json!({
                        "prompt": {"type": "string", "minLength": 1, "default": REDUCE_PROMPT, "title": "Prompt",
                                   "description": "How to merge them: {parts} is where they go."},
                        "system": {"type": "string", "default": "", "title": "System"}
                    }),
                    &[],
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Reduce {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, resource, false, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(no_app)?;
        let model = Model::for_node(app, ctx.params)?;
        let items: Vec<Py> = match inputs.get("parts") {
            Some(Value::Array(xs)) => xs.iter().map(|x| s(as_text(x))).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(one) => vec![s(as_text(one))],
        };
        let items: Vec<Py> = items
            .into_iter()
            .filter(|p| !p.to_str().trim().is_empty())
            .collect();
        if items.is_empty() {
            return Err(
                StepError::permanent("nothing to merge: no parts came").with_kind("no parts")
            );
        }
        let mut template = text_param(ctx.params, "prompt");
        if template.is_empty() {
            template = REDUCE_PROMPT.to_string();
        }
        if !template.contains("{parts}") {
            template = format!("{}\n\n{{parts}}", template.trim_end());
        }
        // ({parts} isn't a value here: it stays as written for the rounds to fill)
        let values = placeholders(ctx.resource, &model.choice.language, Vec::new());
        let filled = fill(&template, &values)?;
        let system = model.system(
            &text_param(ctx.params, "system"),
            ctx.resource.media_id.is_some(),
        )?;
        let sid = s(ctx.node.to_string());
        let (text, model) = with_model(&ctx, model, move |m| {
            match m.runner.reduce(items, &filled, &system, &sid, false) {
                Ok((text, _)) => Ok(text),
                Err(e) => Err(runner_failure(&e, m)),
            }
        })
        .await?;
        let mut out = StepOutputs::default()
            .value("text", Value::String(text))
            .value("model", model.about());
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ llm.ask

/// A passage an answer may cite.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Passage {
    pub text: String,
    pub resource: Option<i64>,
    pub reference: Option<String>,
    pub title: Option<String>,
    pub page: Option<i64>,
    pub t0: Option<f64>,
}

impl Passage {
    fn head(&self) -> String {
        let mut bits = Vec::new();
        if let Some(t) = self.title.as_deref().filter(|t| !t.is_empty()) {
            bits.push(t.to_string());
        }
        if let Some(p) = self.page {
            bits.push(format!("page {p}"));
        }
        if let Some(t) = self.t0 {
            bits.push(fusion_reads::text::hms(Some(t), false));
        }
        if bits.is_empty() {
            String::new()
        } else {
            format!(" ({})", bits.join(" · "))
        }
    }

    fn cited(&self, n: usize) -> Value {
        let mut m = Map::new();
        m.insert("n".into(), json!(n));
        if let Some(r) = self.resource {
            m.insert("resource".into(), json!(r));
        }
        if let Some(r) = &self.reference {
            m.insert("ref".into(), json!(r));
        }
        if let Some(t) = &self.title {
            m.insert("title".into(), json!(t));
        }
        if let Some(p) = self.page {
            m.insert("page".into(), json!(p));
        }
        if let Some(t) = self.t0 {
            m.insert("t0".into(), json!(t));
        }
        m.insert(
            "quote".into(),
            json!(self.text.chars().take(200).collect::<String>()),
        );
        Value::Object(m)
    }
}

/// Passages as a `Passages` value brings them: a list (or `{"passages": [...]}`) of texts, or of objects with `text`
/// (or `content`) and, when known, `resource`, `ref`, `title`, `page` and `t0`.
pub fn passages_of(v: &Value) -> Vec<Passage> {
    let list = match v {
        Value::Array(xs) => xs.clone(),
        Value::Object(o) => match o.get("passages") {
            Some(Value::Array(xs)) => xs.clone(),
            _ => vec![v.clone()],
        },
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    list.iter()
        .filter_map(|x| {
            let p = match x {
                Value::Object(o) => Passage {
                    text: o
                        .get("text")
                        .or_else(|| o.get("content"))
                        .map(as_text)
                        .unwrap_or_default(),
                    resource: o.get("resource").and_then(Value::as_i64),
                    reference: o.get("ref").and_then(Value::as_str).map(str::to_string),
                    title: o.get("title").and_then(Value::as_str).map(str::to_string),
                    page: o.get("page").and_then(Value::as_i64),
                    t0: o.get("t0").and_then(Value::as_f64),
                },
                other => Passage {
                    text: as_text(other),
                    ..Passage::default()
                },
            };
            (!p.text.trim().is_empty()).then_some(p)
        })
        .collect()
}

/// `[hh:mm:ss]` at a line's start, in seconds.
fn line_time(line: &str) -> Option<f64> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    let parts: Vec<f64> = inner
        .split(':')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .ok()?;
    match parts.as_slice() {
        [h, m, s] => Some(h * 3600.0 + m * 60.0 + s),
        [m, s] => Some(m * 60.0 + s),
        _ => None,
    }
}

/// A resource's own text as passages of about `size` characters (a transcript's at its lines' times).
pub fn resource_passages(r: &ResourceView, found: &Found, size: usize) -> Vec<Passage> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut len = 0usize;
    let title = r
        .facts
        .get("title")
        .map(|f| as_text(&f.value))
        .filter(|t| !t.is_empty())
        .or_else(|| r.name.clone());
    let flush = |cur: &mut Vec<&str>, out: &mut Vec<Passage>| {
        if cur.is_empty() {
            return;
        }
        out.push(Passage {
            text: cur.join("\n"),
            resource: Some(r.id),
            reference: Some(reference(r)),
            title: title.clone(),
            page: None,
            t0: if found.transcript {
                cur.first().and_then(|l| line_time(l))
            } else {
                None
            },
        });
        cur.clear();
    };
    for line in &found.lines {
        let n = line.chars().count() + 1;
        if !cur.is_empty() && len + n > size {
            flush(&mut cur, &mut out);
            len = 0;
        }
        cur.push(line);
        len += n;
    }
    flush(&mut cur, &mut out);
    out
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(str::to_string)
        .collect()
}

/// The passages that fit `max_chars` and `max_n`: all of them when they do, else those sharing most words with the
/// question, kept in their own order.
pub fn pick(passages: &[Passage], question: &str, max_chars: usize, max_n: usize) -> Vec<usize> {
    let total: usize = passages.iter().map(|p| p.text.chars().count() + 16).sum();
    if total <= max_chars && passages.len() <= max_n {
        return (0..passages.len()).collect();
    }
    let q: std::collections::BTreeSet<String> = words(question).into_iter().collect();
    let mut scored: Vec<(usize, usize)> = passages
        .iter()
        .enumerate()
        .map(|(i, p)| (words(&p.text).iter().filter(|w| q.contains(*w)).count(), i))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut keep = Vec::new();
    let mut used = 0usize;
    for (_, i) in scored {
        let n = passages[i].text.chars().count() + 16;
        if keep.len() >= max_n || (used + n > max_chars && !keep.is_empty()) {
            continue;
        }
        keep.push(i);
        used += n;
    }
    keep.sort_unstable();
    keep
}

/// The passage numbers an answer cites (`[2]`, `[1][3]`, `[1, 3]`), in the order first cited.
pub fn citations(answer: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut rest = answer;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        let inside = &after[..close];
        let nums: Option<Vec<usize>> = inside
            .split([',', ';'])
            .map(|x| x.trim().parse::<usize>().ok())
            .collect();
        if let Some(nums) = nums.filter(|n| !n.is_empty()) {
            for n in nums {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        rest = &after[close..];
    }
    out
}

/// `llm.ask`: an answer with citations over passages: those its input brings, else its resource's own text as
/// passages; the model answers only from them and cites them by number.
pub struct AskStep {
    spec: StepSpec,
}

impl AskStep {
    fn new() -> AskStep {
        AskStep {
            spec: StepSpec::new("llm.ask", 1, Class::Remote)
                .title("Ask, with citations")
                .doc(
                    "A question answered only from numbered passages, each claim cited by number: the passages its \
                     input brings, else the resource's transcript or text cut into passages. When they don't all fit \
                     the model's context, those sharing most words with the question are kept. The answer lists what \
                     each citation points at (resource, page, time, a quote) and any number cited that isn't a \
                     passage.",
                )
                .group("external/llm")
                .role(Role::Query)
                .input(
                    Port::new("question", PortType::Text)
                        .optional()
                        .doc("the question (else the param)"),
                )
                .input(
                    Port::new("passages", PortType::Passages)
                        .optional()
                        .doc("what to answer from: texts, or {text, resource, ref, title, page, t0}"),
                )
                .input(Port::new("resource", PortType::Resource).optional())
                .output(Port::new("answer", PortType::Answer).doc(
                    "{text, citations: [{n, resource, ref, title, page, t0, quote}], unknown, passages}",
                ))
                .output(Port::new("text", PortType::Text).doc("the answer's text"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(schema_with(
                    json!({
                        "question": {"type": "string", "default": "", "title": "Question",
                                     "description": "Asked when no question comes in."},
                        "system": {"type": "string", "default": "", "title": "System"},
                        "passage_chars": {"type": "integer", "minimum": 200, "default": 1200, "title": "Passage size",
                                          "description": "The resource's own text is cut into passages of about this many characters."},
                        "max_passages": {"type": "integer", "minimum": 1, "default": 40, "title": "Passages at most"}
                    }),
                    &[],
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for AskStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let reads = !inputs.get("passages").is_some_and(|v| !v.is_null());
        extra_for(params, resource, reads, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(no_app)?;
        let model = Model::for_node(app, ctx.params)?;
        let question = match inputs.get("question").map(as_text) {
            Some(q) if !q.trim().is_empty() => q.trim().to_string(),
            _ => text_param(ctx.params, "question"),
        };
        if question.is_empty() {
            return Err(StepError::permanent(
                "no question: none came in, and the node's param is empty",
            )
            .with_kind("no question"));
        }
        let size = ctx
            .params
            .get("passage_chars")
            .and_then(Value::as_u64)
            .unwrap_or(1200)
            .max(200) as usize;
        let max_n = ctx
            .params
            .get("max_passages")
            .and_then(Value::as_u64)
            .unwrap_or(40)
            .max(1) as usize;
        let passages = match inputs.get("passages").filter(|v| !v.is_null()) {
            Some(v) => passages_of(v),
            None => {
                let found = resource_text(app, ctx.resource)?;
                resource_passages(ctx.resource, &found, size)
            }
        };
        if passages.is_empty() {
            return Err(StepError::permanent(
                "nothing to answer from: no passages came, and the resource has no text",
            )
            .with_kind("no text"));
        }
        let lang = model.choice.language.clone();
        let mut system = text_param(ctx.params, "system");
        if system.is_empty() {
            system = ASK_SYSTEM.to_string();
        }
        let system = fill(&system, &placeholders(ctx.resource, &lang, Vec::new()))?;
        let what = format!("{} (llm.ask)", ctx.node);
        let q = question.clone();
        let ((answer, kept), model) = with_model(&ctx, model, move |m| {
            let budget = (m.budget() - q.chars().count() as i64 - 400).max(1000) as usize;
            let keep = pick(&passages, &q, budget, max_n);
            let kept: Vec<Passage> = keep.iter().map(|i| passages[*i].clone()).collect();
            let listed: Vec<String> = kept
                .iter()
                .enumerate()
                .map(|(i, p)| format!("[{}]{}\n{}", i + 1, p.head(), p.text))
                .collect();
            let user = format!("Passages:\n\n{}\n\nQuestion: {q}", listed.join("\n\n"));
            let answer = m.chat(&[message("system", system), message("user", user)], &what)?;
            Ok((answer, kept))
        })
        .await?;
        let cited = citations(&answer);
        let found: Vec<Value> = cited
            .iter()
            .filter(|n| **n >= 1 && **n <= kept.len())
            .map(|n| kept[n - 1].cited(*n))
            .collect();
        let unknown: Vec<usize> = cited
            .iter()
            .copied()
            .filter(|n| *n == 0 || *n > kept.len())
            .collect();
        let mut out = StepOutputs::default()
            .value(
                "answer",
                json!({"text": answer, "question": question, "citations": found, "unknown": unknown,
                       "passages": kept.len()}),
            )
            .value("text", Value::String(answer))
            .value("model", model.about());
        out.cost = model.cost();
        Ok(out)
    }
}
