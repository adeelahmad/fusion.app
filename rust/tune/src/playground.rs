//! The model playground (ADR-090): one prompt sent to up to three models side by side, to compare them before
//! picking one for a node or a dataset. The models are the ones "Better answer?" offers (Settings › AI's, local by
//! default, and Settings › Ask › Models' endpoints); every call is priced and held to the AI budgets (ADR-065), as
//! source `playground`. Nothing is kept: the page holds the conversation.
//!
//! - `GET /api/playground`: the models to pick from, and how many at once.
//! - `POST /api/playground/ask` (`{model, prompt, system, history, temperature, max_tokens}`): one model's answer
//!   (`{text, model, ms, tokens: {in, out}}`); the page sends one per model at once.

use std::sync::Arc;
use std::time::Instant;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, s};
use serde_json::{Value, json};

use crate::api::{body, ok};
use crate::prefer::models;
use crate::store::value_error;

pub const ROUTES: [&str; 2] = ["GET /api/playground", "POST /api/playground/ask"];

/// Models compared at once.
pub const MAX_MODELS: usize = 3;

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    let cfg = api.cfg()?;
    match route {
        "GET /api/playground" => Ok(ok(
            json!({"models": models::list(&cfg, &home), "max": MAX_MODELS}),
        )),
        "POST /api/playground/ask" => {
            let b = body(req)?;
            let text = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let endpoint = text("model");
            let prompt = text("prompt");
            if prompt.trim().is_empty() {
                return Err(value_error("prompt: what to ask"));
            }
            if prompt.len() > 200_000 {
                return Err(value_error("prompt: at most 200,000 characters"));
            }
            let mut c = models::client(&cfg, &home, &endpoint)?;
            c.spend = Some(fusion_spend::Scope::default().with_source("playground"));
            let mut messages = Vec::new();
            let system = text("system");
            if !system.trim().is_empty() {
                messages.push(dict([("role", s("system")), ("content", s(system))]));
            }
            for m in b
                .get("history")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(40)
            {
                let role = m["role"].as_str().unwrap_or("");
                if (role == "user" || role == "assistant")
                    && let Some(t) = m["content"].as_str()
                {
                    messages.push(dict([("role", s(role)), ("content", s(t))]));
                }
            }
            messages.push(dict([("role", s("user")), ("content", s(prompt))]));
            let temperature = b
                .get("temperature")
                .and_then(Value::as_f64)
                .map(|t| t.clamp(0.0, 2.0));
            let max_tokens = b
                .get("max_tokens")
                .and_then(Value::as_i64)
                .map(|t| t.clamp(1, 200_000));
            let started = Instant::now();
            let reply = c
                .chat(&messages, None, None, max_tokens, temperature, "playground")
                .map_err(|e| value_error(e.message))?;
            Ok(ok(json!({
                "text": reply.content.trim(),
                "model": models::name(&c),
                "endpoint": if endpoint.is_empty() { "main".to_string() } else { endpoint },
                "ms": started.elapsed().as_millis() as u64,
                "tokens": {"in": c.tokens.0, "out": c.tokens.1},
            })))
        }
        _ => Err(crate::store::lookup_error(route)),
    }
}
