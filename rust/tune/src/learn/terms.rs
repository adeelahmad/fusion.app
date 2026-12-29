//! What AI providers' terms say about teaching a model with what theirs wrote (ADR-184), read on 29 December 2026.
//!
//! This is a reading of public pages for the person to decide with, not legal advice: an account's own agreement may
//! say something else, and terms change. Nothing here lets a call through by itself: the person agrees to a provider
//! by name first ([`super::night::Night::agreed`]).

use serde::Serialize;

/// When the pages were read.
pub const READ: &str = "2026-12-29";

/// What the examples teach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Teaches {
    /// A model that finds or sorts (search by meaning, reranking): it writes nothing.
    Finding,
    /// A model that writes (the one behind Ask).
    Writing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Says {
    /// The model runs on the person's own computers: only its licence counts.
    Own,
    /// The terms allow it, or have no rule against it.
    Allowed,
    /// Allowed with limits, or not clearly.
    Limits,
    /// The terms weren't read, or leave it to another company's.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Terms {
    pub says: Says,
    pub text: &'static str,
    pub link: &'static str,
    pub read: &'static str,
}

const fn terms(says: Says, text: &'static str, link: &'static str) -> Terms {
    Terms {
        says,
        text,
        link,
        read: READ,
    }
}

/// The company behind an address: its host when it is a known one, else the provider's name in Settings › AI.
fn company(provider: &str, base_url: &str) -> &'static str {
    let host = base_url
        .split("://")
        .nth(1)
        .unwrap_or(base_url)
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let ends = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    let known = [
        ("openrouter.ai", "openrouter"),
        ("openai.com", "openai"),
        ("anthropic.com", "anthropic"),
        ("googleapis.com", "gemini"),
        ("deepseek.com", "deepseek"),
        ("mistral.ai", "mistral"),
    ];
    if let Some((_, c)) = known.iter().find(|(d, _)| ends(d)) {
        return c;
    }
    if !host.is_empty() {
        return "";
    }
    match provider.trim().to_ascii_lowercase().as_str() {
        "openrouter" => "openrouter",
        "openai" => "openai",
        "anthropic" => "anthropic",
        "gemini" | "google" => "gemini",
        "deepseek" => "deepseek",
        "mistral" => "mistral",
        _ => "",
    }
}

/// What the terms of the provider say about teaching this kind of model.
pub fn of(provider: &str, base_url: &str, what: Teaches) -> Terms {
    use Says::{Allowed, Limits, Own, Unknown};
    if fusion_spend::prices::is_local(provider, base_url) {
        return terms(
            Own,
            "This model runs on your own computers, so nothing leaves them. Only the model's own licence counts.",
            "",
        );
    }
    let openai = "https://openai.com/policies/services-agreement/";
    let anthropic = "https://support.claude.com/en/articles/12326764-can-i-use-my";
    let gemini = "https://aistudio.google.com/docs/terms";
    match (company(provider, base_url), what) {
        ("openai", Teaches::Finding) => terms(
            Limits,
            "OpenAI doesn't let its answers train models that compete with it. It makes an exception for models that \
             only sort or find things, as search does, when you don't pass them on commercially.",
            openai,
        ),
        ("openai", Teaches::Writing) => terms(
            Limits,
            "OpenAI doesn't let its answers train models that compete with it. A model that answers questions could \
             count as one.",
            openai,
        ),
        ("anthropic", Teaches::Finding) => terms(
            Limits,
            "Anthropic doesn't let its answers train models that compete with it. Its help page names search by \
             meaning among the uses that are fine, but also asks for written permission to train models.",
            anthropic,
        ),
        ("anthropic", Teaches::Writing) => terms(
            Limits,
            "Anthropic doesn't let its answers train models that compete with it, and its help page rules out models \
             that answer questions freely without written permission.",
            anthropic,
        ),
        ("gemini", _) => terms(
            Limits,
            "Google doesn't let the Gemini API be used to develop models that compete with it, and makes no exception \
             for search.",
            gemini,
        ),
        ("deepseek", _) => terms(
            Allowed,
            "DeepSeek's terms say you may train other models with its answers.",
            "https://cdn.deepseek.com/policies/en-US/deepseek-open-platform-terms-of-service.html",
        ),
        ("mistral", _) => terms(
            Allowed,
            "Mistral's commercial terms have no rule against training on its written answers, only on its pictures.",
            "https://legal.mistral.ai/terms/commercial-terms-of-service",
        ),
        ("openrouter", _) => terms(
            Unknown,
            "OpenRouter leaves this to the terms of whoever made the model you use through it. Look those up first.",
            "https://openrouter.ai/terms",
        ),
        _ => terms(
            Unknown,
            "Fusion hasn't read this provider's terms. Check that they let you train a model with its answers.",
            "",
        ),
    }
}
