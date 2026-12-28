//! Personal details and secrets as atomic nodes (ADR-129), over the dataset masker (fusion-datasets `mask`, ADR-038)
//! and its secret rules (`secrets`): local rules and the graph's names, no model, nothing leaves the machine.
//!
//! - `text.pii` (extract): where a text has personal details (names the graph knows, emails, phones, card and ID
//!   numbers, addresses, secrets), each span's place, type and rule, and a count per type. Never the details.
//! - `text.secrets` (extract): where a text has secrets (keys, tokens, private keys, passwords in connection strings),
//!   each span's place and kind. Never the secret.
//! - `text.redact` (derive): the text with every personal detail and secret masked (pseudonyms or `[TYPE]`, the way
//!   dataset masking does it), and the masks' spans.

use std::collections::BTreeMap;
use std::sync::Arc;

use fusion_datasets::keys::InstallKey;
use fusion_datasets::mask::{self, How, Masker, Names, PiiType};
use fusion_datasets::secrets;
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use serde_json::{Value, json};

use crate::app_of;
use crate::llm::{extra_for, server_of};
use crate::words::{GROUP, the_text};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Pii::new()),
        Arc::new(Secrets::new()),
        Arc::new(Redact::new()),
    ]
}

/// The masker a text node uses: the graph's names and the owner's rules (the `_text` key), else built-in rules
/// only (no app, as in tests).
pub(crate) fn masker(ctx: &StepCtx<'_>) -> Result<Masker, StepError> {
    match app_of(ctx.env) {
        Some(app) => crate::data::masker_for(app, "_text"),
        None => Ok(plain_masker()),
    }
}

/// Whether the node also asks the model for names (its `model_names` param).
fn wants_model(params: &Value) -> bool {
    params
        .get("model_names")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Names the graph doesn't know, found by the model Settings › AI names (local by default), added to the masker:
/// people, places and organisations. Returns what the call cost.
async fn add_model_names(
    ctx: &StepCtx<'_>,
    text: &str,
    m: &mut Masker,
) -> Result<Option<f64>, StepError> {
    if !wants_model(ctx.params) || text.trim().is_empty() {
        return Ok(None);
    }
    let app = app_of(ctx.env).ok_or_else(crate::llm::no_app)?;
    let cut: String = text.chars().take(12000).collect();
    let (found, cost) = crate::words::ask_entities(ctx, app, cut).await?;
    add_names(m, &found);
    Ok(cost)
}

/// A model's (name, type) pairs as names to mask: people, places and organisations only.
pub fn add_names(m: &mut Masker, found: &[(String, String)]) {
    for (name, kind) in found {
        let kind = match kind.as_str() {
            "person" => PiiType::Person,
            "place" => PiiType::Place,
            "organisation" => PiiType::Org,
            _ => continue,
        };
        let key = format!("model:{}", mask::name_words(name));
        m.names.add(name, kind, &key, "model");
    }
}

const MODEL_NAMES: &str =
    "also ask the AI model (Settings › AI, local by default) for names the graph doesn't know";

/// Built-in rules only, with a fixed key: for a text with no app around it.
pub fn plain_masker() -> Masker {
    Masker::new(
        Names::new(),
        Vec::new(),
        InstallKey::from_bytes([7; 32]).dataset("_text"),
    )
}

fn char_at(text: &str, byte: usize) -> usize {
    text.get(..byte).map_or(0, |t| t.chars().count())
}

/// Where a text has personal details: spans (characters) with type and rule, and a count per type.
pub fn find_pii(text: &str, m: &Masker) -> (Vec<Value>, BTreeMap<String, usize>) {
    let mut spans = Vec::new();
    let mut counts = BTreeMap::new();
    for f in mask::find(text, &m.names, &m.rules) {
        if f.is_carried() {
            continue;
        }
        let kind = f.kind.word().to_string();
        *counts.entry(kind.clone()).or_insert(0) += 1;
        spans.push(json!({
            "start": char_at(text, f.start),
            "end": char_at(text, f.end),
            "type": kind,
            "rule": f.rule,
        }));
    }
    (spans, counts)
}

/// Where a text has secrets: spans (characters) with their kind.
pub fn find_secrets(text: &str) -> Vec<Value> {
    secrets::find(text)
        .into_iter()
        .map(|s| {
            json!({
                "start": char_at(text, s.start),
                "end": char_at(text, s.end),
                "kind": s.kind,
                "rule": s.rule,
            })
        })
        .collect()
}

/// The text masked, the masks' spans; `how` (`pseudonym`, `redact`) applies to every type when given.
pub fn redact(text: &str, m: &mut Masker, how: Option<How>) -> (String, Value) {
    if let Some(h) = how {
        for t in [
            "person", "place", "org", "email", "phone", "card", "iban", "tfn", "abn", "secret",
            "address",
        ] {
            m.set_how(t, h);
        }
    }
    let (masked, spans) = m.mask("text", text);
    (masked, json!(spans))
}

fn text_in() -> Port {
    Port::new("text", PortType::Text)
        .optional()
        .doc("the text (none: the text found in the resource)")
}

// ------------------------------------------------------------------------------------------------ text.pii

pub struct Pii {
    spec: StepSpec,
}

impl Pii {
    pub fn new() -> Pii {
        Pii {
            spec: StepSpec::new("text.pii", 1, Class::Cpu)
                .title("Find personal details")
                .doc(
                    "Finds where a text has personal details: names the graph knows, email addresses, phone numbers, \
                     card, bank and tax numbers, addresses and secrets. Gives each one's place, type and the rule \
                     that found it, and a count per type, never the details themselves. Local rules only.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("spans", PortType::Json).doc("[{start, end, type, rule}] in characters"))
                .output(Port::new("counts", PortType::Json).doc("{type: count}"))
                .params(json!({"type": "object", "properties": {
                    "model_names": {"type": "boolean", "default": false, "description": MODEL_NAMES}
                }})),
        }
    }
}

impl Default for Pii {
    fn default() -> Pii {
        Pii::new()
    }
}

#[async_trait::async_trait]
impl Step for Pii {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        if wants_model(params) {
            format!("remote:{}", server_of(params))
        } else {
            self.spec.lane()
        }
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        wants_model(params)
            .then(|| extra_for(params, resource, true, env))
            .flatten()
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let text = the_text(&ctx, &inputs)?;
        let mut m = masker(&ctx)?;
        let cost = add_model_names(&ctx, &text, &mut m).await?;
        let (spans, counts) = find_pii(&text, &m);
        let out = StepOutputs {
            cost,
            ..StepOutputs::default()
        };
        Ok(out
            .value("spans", json!(spans))
            .value("counts", json!(counts)))
    }
}

// ------------------------------------------------------------------------------------------------ text.secrets

pub struct Secrets {
    spec: StepSpec,
}

impl Secrets {
    pub fn new() -> Secrets {
        Secrets {
            spec: StepSpec::new("text.secrets", 1, Class::Cpu)
                .title("Find secrets")
                .doc(
                    "Finds API keys, access tokens, private keys and passwords in a text (code, logs, notes, chats), \
                     each with its place and kind, never the secret itself. Local rules only.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("spans", PortType::Json).doc("[{start, end, kind, rule}] in characters"))
                .output(Port::new("count", PortType::Json).doc("how many"))
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for Secrets {
    fn default() -> Secrets {
        Secrets::new()
    }
}

#[async_trait::async_trait]
impl Step for Secrets {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let spans = find_secrets(&the_text(&ctx, &inputs)?);
        let n = spans.len();
        Ok(StepOutputs::default()
            .value("spans", json!(spans))
            .value("count", json!(n)))
    }
}

// ------------------------------------------------------------------------------------------------ text.redact

pub struct Redact {
    spec: StepSpec,
}

impl Redact {
    pub fn new() -> Redact {
        Redact {
            spec: StepSpec::new("text.redact", 1, Class::Cpu)
                .title("Remove personal details")
                .doc(
                    "Masks every personal detail and secret in a text the way dataset masking does: names, emails \
                     and phones become steady pseudonyms (the same person reads the same everywhere), the rest \
                     become [TYPE]. Set how to redact to replace everything with [TYPE].",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(text_in())
                .output(Port::new("text", PortType::Text).doc("the text, masked"))
                .output(Port::new("spans", PortType::Json).doc("[{field, start, end, type, rule, how, mask}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "how": {"type": "string", "enum": ["pseudonym", "redact"], "description":
                            "pseudonym (default for names, emails, phones) or redact everything"},
                        "model_names": {"type": "boolean", "default": false, "description": MODEL_NAMES}
                    }
                })),
        }
    }
}

impl Default for Redact {
    fn default() -> Redact {
        Redact::new()
    }
}

#[async_trait::async_trait]
impl Step for Redact {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        if wants_model(params) {
            format!("remote:{}", server_of(params))
        } else {
            self.spec.lane()
        }
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        wants_model(params)
            .then(|| extra_for(params, resource, true, env))
            .flatten()
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let text = the_text(&ctx, &inputs)?;
        let how = ctx
            .params
            .get("how")
            .and_then(Value::as_str)
            .and_then(How::parse);
        let mut m = masker(&ctx)?;
        let cost = add_model_names(&ctx, &text, &mut m).await?;
        let (masked, spans) = redact(&text, &mut m, how);
        let out = StepOutputs {
            cost,
            ..StepOutputs::default()
        };
        Ok(out.value("text", json!(masked)).value("spans", spans))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AKIAABCDEFGHIJKLMNOP";

    #[test]
    fn finds_without_details() {
        let text = format!("Mail ali@example.com or call +61 412 345 678. Key {KEY}.");
        let (spans, counts) = find_pii(&text, &plain_masker());
        assert!(counts.contains_key("email"), "{counts:?}");
        let out = serde_json::to_string(&spans).unwrap_or_default();
        assert!(!out.contains("ali@example.com"));
        assert!(!out.contains(KEY));
        let s = find_secrets(&text);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(!serde_json::to_string(&s).unwrap_or_default().contains(KEY));
    }

    #[test]
    fn redacts() {
        let text = format!("Mail ali@example.com, key {KEY}");
        let (masked, _) = redact(&text, &mut plain_masker(), Some(How::Redact));
        assert!(!masked.contains("ali@example.com"), "{masked}");
        assert!(!masked.contains(KEY), "{masked}");
    }

    #[test]
    fn names_from_a_model_are_masked() {
        let mut m = plain_masker();
        add_names(
            &mut m,
            &[
                ("Zarina Quill".into(), "person".into()),
                ("Fernhollow".into(), "place".into()),
                ("2024".into(), "date".into()),
            ],
        );
        let (spans, counts) = find_pii("Zarina Quill moved to Fernhollow in 2024.", &m);
        assert_eq!(counts.get("person"), Some(&1), "{spans:?}");
        assert_eq!(counts.get("place"), Some(&1), "{spans:?}");
        let (masked, _) = redact("Zarina Quill moved to Fernhollow.", &mut m, None);
        assert!(
            !masked.contains("Zarina") && !masked.contains("Fernhollow"),
            "{masked}"
        );
    }

    #[test]
    fn registered() {
        let names: Vec<String> = steps().iter().map(|s| s.spec().kind.clone()).collect();
        assert_eq!(names, ["text.pii", "text.secrets", "text.redact"]);
    }
}
