//! `agent.run` ("AI agent"): an objective given to a model that works on the resource with tools until it has a
//! structured answer (tags, metadata, labelled items with confidences, predictions), which later nodes use. The loop is
//! the chat's (fusion-ask's `agent`, over `research::Run`): the same tools, the same sandboxed shell (a microVM with the
//! resource's folder read-only at `/work/in`, ADR-031), the same model client and endpoints (Settings › AI's `main`,
//! local by default, or one of Settings › Ask › Models', a remote frontier model among them). The node picks the tools
//! (one, several or all) and its limits: turns, minutes, tokens, the model's context, when the conversation compacts and
//! how much it keeps, and how often a reply cut by the output limit is carried on. The engine's own limits (steps per
//! resource, retries, runs at once) and the memory limit (the shell's VM takes its memory from it) hold as for any node.
//!
//! The main use: a fallback. An `if` sends a resource here only when the local models failed or weren't sure, so the
//! frontier model is paid for only where it adds something.
//!
//! What it writes: its answer's items (`items`, or `tags`, each a `label` with a `confidence`) as an `agent` derivative,
//! so search and the analysis view show them with no UI code (ADR-044), and its tags as searchable text; with `facts` on,
//! its `metadata` object as model facts.

use std::sync::{Arc, Mutex};

use fusion_ask::agent::{self, Stop, Task};
use fusion_ask::research::{Limits, State};
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Role, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec, Values,
};
use fusion_flow::{FactSource, Port, PortType, ResourceView, StepError};
use serde_json::{Map, Value, json};

use crate::llm::{self, as_text, data_fields, json_answer, placeholders};
use crate::meta::file_of;
use crate::{App, app_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Agent::new())]
}

/// The tools picked when a node doesn't say: the archive, its meaning and graph, the file's folder and the shell.
/// Web search, earlier conversations and fixes to the archive are off until picked.
pub const DEFAULT_TOOLS: [&str; 5] = ["recordings", "meaning", "graph", "files", "shell"];

/// The answer's shape when a node gives none.
pub fn default_schema() -> Value {
    json!({
        "type": "object",
        "required": ["confidence"],
        "properties": {
            "summary": {"type": "string"},
            "tags": {"type": "array", "items": {"type": "string"}},
            "items": {"type": "array", "items": {"type": "object", "required": ["label"], "properties": {
                "label": {"type": "string"},
                "type": {"type": "string"},
                "confidence": {"type": "number", "minimum": 0, "maximum": 1},
                "note": {"type": "string"}}}},
            "metadata": {"type": "object"},
            "confidence": {"type": "number", "minimum": 0, "maximum": 1}
        }
    })
}

const FINISH_JSON: &str = "You have used {cut}. Reply now with the result from what you found, as only the JSON value \
asked for: lower the confidences for what you couldn't check.";

/// `agent.run`.
pub struct Agent {
    spec: StepSpec,
}

fn tools_param() -> Value {
    let mut choices: Vec<Value> = vec![json!("all")];
    choices.extend(agent::GROUPS.iter().map(|g| json!(g)));
    json!({"type": "array", "items": {"type": "string"}, "default": DEFAULT_TOOLS,
           "title": "Tools",
           "x-choices": choices,
           "x-tools": agent::catalogue(),
           "description": format!(
               "What it may use: all, or groups ({}), or single tools by name (search_words, graph_walk, bash, ...). \
                web sends its searches out; fixes lets it change transcripts and the graph.",
               agent::GROUPS.join(", "))})
}

impl Agent {
    fn new() -> Agent {
        Agent {
            spec: StepSpec::new("agent.run", 1, Class::Remote)
                .title("AI agent")
                .doc(
                    "Gives a model an objective and lets it work on the resource with tools (the archive's searches, \
                     the knowledge graph, the file's folder, a sandboxed shell with the file read-only at /work/in, \
                     the web when picked) until it has an answer of the shape asked for: tags, metadata, items with \
                     confidences, predictions. The objective is filled like a prompt's: {text}, {data}, {data_<field>}, \
                     {title}, {name}, {kind}, {path}, {ref}, {date}. Its limits: turns, minutes, tokens, the model's \
                     context, when the conversation compacts. Put it behind an if so it runs only where the local \
                     models failed or weren't sure.",
                )
                .group("external/llm")
                .role(Role::Extract)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("{text}; left unconnected: the resource's transcript or text"),
                )
                .input(
                    Port::new("data", PortType::Json)
                        .optional()
                        .doc("{data}: what earlier nodes found (say, the entities a judge wasn't sure of)"),
                )
                .input(Port::new("resource", PortType::Resource).optional())
                .output(Port::new("json", PortType::Json).doc("the answer, checked against the schema"))
                .output(Port::new("text", PortType::Text).doc("the answer as the model wrote it"))
                .output(Port::new("tags", PortType::Json).doc("the answer's tags (a list of words)"))
                .output(Port::new("items", PortType::Json).doc(
                    "the answer's items, each a label with a confidence (its tags as items when it has none)",
                ))
                .output(Port::new("confidence", PortType::Json).doc("the answer's own confidence, 0 to 1"))
                .output(Port::new("run", PortType::Json).doc(
                    "how it went: endpoint, model, turns, tokens, compactions, what ran out, the tools it had, its steps",
                ))
                .remote("llm:main")
                .params(json!({
                    "type": "object",
                    "required": ["objective"],
                    "properties": {
                        "objective": {"type": "string", "minLength": 1, "title": "Objective",
                                      "description": "What the agent should do; {placeholders} are filled (see the step's doc)."},
                        "instructions": {"type": "string", "default": "", "title": "Instructions",
                                         "description": "How it should work (empty: look at the evidence, say how sure it is, never invent)."},
                        "tools": tools_param(),
                        "run_on": {"type": "string", "default": "", "title": "Shell runs on", "format": "sandbox-place",
                                   "description": "Where the shell's VM runs: empty for Settings › Sandboxes' choice, `here`, or `node:<id>` (only the resource's file goes there, over a private network or the mesh)."},
                        "endpoint": {"type": "string", "default": "", "title": "Model endpoint",
                                     "description": "Empty or main: Settings › AI (local by default); else one of Settings › Ask › Models' endpoints, such as a frontier model."},
                        "model": {"type": "string", "default": "", "title": "Model",
                                  "description": "The model (empty: the endpoint's)."},
                        "fallback": {"type": "boolean", "default": false, "title": "Use the fallback model",
                                     "description": "Hand over to Settings › Ask's fallback model when this one can't be reached."},
                        "output": {"type": "string", "enum": ["json", "text"], "default": "json", "title": "Answer"},
                        "schema": {"type": "object", "default": default_schema(), "title": "JSON Schema",
                                   "description": "The shape of the answer (the default: summary, tags, items with confidences, metadata, confidence)."},
                        "scope": {"type": "string", "enum": ["resource", "archive"], "default": "resource", "title": "Archive tools see",
                                  "description": "resource: a recording's own transcript only; archive: every recording."},
                        "text_chars": {"type": "integer", "minimum": 0, "maximum": 200000, "default": 6000, "title": "Text given up front",
                                       "description": "How much of the resource's text goes in the first message (the rest it reads with tools)."},
                        "max_turns": {"type": "integer", "minimum": 1, "maximum": 200, "default": 12, "title": "Most turns",
                                      "description": "Tool calls before it must answer."},
                        "minutes": {"type": "integer", "minimum": 1, "maximum": 240, "default": 10, "title": "Most minutes"},
                        "max_tokens": {"type": "integer", "minimum": 0, "default": 200000, "title": "Most tokens",
                                       "description": "Prompt and answer tokens over the whole run before it must answer (0: no limit)."},
                        "context_tokens": {"type": "integer", "minimum": 0, "default": 0, "title": "Context size",
                                           "description": "The model's context in tokens (0: Settings › AI's ai_context_tokens)."},
                        "answer_tokens": {"type": "integer", "minimum": 0, "default": 0, "title": "Answer tokens",
                                          "description": "The most one reply may take (0: ai_max_tokens)."},
                        "compact_at": {"type": "integer", "minimum": 0, "maximum": 100, "default": 85, "title": "Compact at (%)",
                                       "description": "Summarise the older part of the conversation when it fills this much of the context (0: never)."},
                        "compact_keep": {"type": "integer", "minimum": 5, "maximum": 90, "default": 35, "title": "Keep after compacting (%)",
                                         "description": "How much of the context the recent part kept beside the summary may take."},
                        "continuations": {"type": "integer", "minimum": 0, "maximum": 32, "default": 8, "title": "Carry on cut replies",
                                          "description": "Times a reply cut by the output limit is carried on."},
                        "pages": {"type": "integer", "minimum": 0, "maximum": 100, "default": 5, "title": "Web pages"},
                        "results": {"type": "boolean", "default": true, "title": "Keep its items as results",
                                    "description": "Its items and tags go into search and the resource's page."},
                        "facts": {"type": "boolean", "default": false, "title": "Keep its metadata as facts",
                                  "description": "Its metadata object becomes the resource's facts (as a model's, below what you set)."}
                    }
                })),
        }
    }
}

fn text(params: &Value, k: &str) -> String {
    params
        .get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn num(params: &Value, k: &str, default: u64) -> u64 {
    params.get(k).and_then(Value::as_u64).unwrap_or(default)
}

/// The task's limits from the node's params.
pub fn limits(params: &Value) -> Limits {
    Limits {
        tokens: num(params, "max_tokens", 200_000),
        compact_at: num(params, "compact_at", 85).min(100) as u32,
        compact_keep: num(params, "compact_keep", 35).clamp(5, 90) as u32,
        continuations: num(params, "continuations", 8).min(32) as u32,
    }
}

/// The tools the node picked (the default when it says nothing).
pub fn picked(params: &Value) -> Vec<String> {
    match params.get("tools").and_then(Value::as_array) {
        Some(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => DEFAULT_TOOLS.iter().map(|s| s.to_string()).collect(),
    }
}

fn language(app: &App) -> String {
    app.api
        .cfg()
        .ok()
        .map(|c| {
            fusion_reads::py::str_or_empty(c.get("ai_output_language"))
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "English".into())
}

/// What the first message tells about the resource: its names, facts and the start of its text.
fn about(r: &ResourceView, file: Option<&str>, text: &str, chars: usize) -> String {
    let mut out = format!(
        "The resource: {} \"{}\" ({}{})",
        llm::reference(r),
        r.name.clone().unwrap_or_default(),
        r.kind,
        r.mime
            .as_deref()
            .map(|m| format!(", {m}"))
            .unwrap_or_default()
    );
    if let Some(p) = r.path.as_deref().filter(|p| !p.is_empty()) {
        out.push_str(&format!(", file {p}"));
    }
    if let Some(f) = file {
        out.push_str(&format!(" (in the shell: /work/in/{f})"));
    }
    out.push('.');
    let facts: Vec<String> = r
        .facts
        .iter()
        .take(40)
        .map(|(k, f)| {
            let v: String = as_text(&f.value).chars().take(200).collect();
            format!("- {k}: {v}")
        })
        .collect();
    if !facts.is_empty() {
        out.push_str(&format!(
            "\nWhat Fusion knows about it:\n{}",
            facts.join("\n")
        ));
    }
    if chars > 0 && !text.trim().is_empty() {
        let n = text.chars().count();
        let part: String = text.chars().take(chars).collect();
        out.push_str(&format!(
            "\nIts text{}:\n<text>\n{part}\n</text>",
            if n > chars {
                format!(" (the first {chars} of {n} characters; read the rest with the tools)")
            } else {
                String::new()
            }
        ));
    }
    out
}

/// The answer's tags and items: `tags` (words), `items` (labels with confidences; the tags as items when it has none).
pub fn tags_and_items(v: &Value) -> (Vec<String>, Vec<Value>) {
    let tags: Vec<String> = v
        .get("tags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|t| match t {
                    Value::String(s) => Some(s.trim().to_string()),
                    Value::Object(o) => o.get("label").and_then(Value::as_str).map(str::to_string),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let overall = v.get("confidence").and_then(Value::as_f64);
    let mut items: Vec<Value> = v
        .get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| match i {
                    Value::Object(o) if o.get("label").is_some_and(Value::is_string) => {
                        Some(Value::Object(o.clone()))
                    }
                    Value::String(s) => Some(json!({"label": s})),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        items = tags
            .iter()
            .map(|t| match overall {
                Some(c) => json!({"label": t, "confidence": c}),
                None => json!({"label": t}),
            })
            .collect();
    }
    (tags, items)
}

/// A JSON answer the model wrapped as the chat's JSON mode does (`{"answer": ...}`), unwrapped.
fn unwrapped(text: &str, schema: &Value) -> Result<Value, String> {
    match json_answer(text, schema) {
        Ok(v) => Ok(v),
        Err(why) => {
            let inner = json_answer(text, &json!({}))
                .ok()
                .and_then(|v| v.get("answer").cloned());
            match inner {
                Some(Value::String(s)) => json_answer(&s, schema),
                Some(v) => json_answer(&v.to_string(), schema),
                None => Err(why),
            }
        }
    }
}

#[async_trait::async_trait]
impl Step for Agent {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", llm::server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let reads = !inputs.get("text").is_some_and(|v| !v.is_null());
        llm::extra_for(params, resource, reads, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::blocked("app", "this step runs inside the app").with_kind("no app")
        })?;
        let template = text(ctx.params, "objective");
        if template.is_empty() {
            return Err(StepError::permanent("the agent needs an objective").with_kind("params"));
        }
        let found = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => as_text(v),
            None => llm::resource_text(app, ctx.resource)?.text(),
        };
        let data = inputs.get("data").map(as_text).unwrap_or_default();
        let fields = data_fields(inputs.get("data"));
        let mut given: Vec<(&str, String)> = vec![
            ("text", found.clone()),
            ("transcript", found.clone()),
            ("data", data.clone()),
        ];
        given.extend(fields.iter().map(|(k, v)| (k.as_str(), v.clone())));
        let lang = language(app);
        let objective = llm::fill(&template, &placeholders(ctx.resource, &lang, given))?;
        let json_mode = ctx.params.get("output").and_then(Value::as_str) != Some("text");
        let schema = ctx
            .params
            .get("schema")
            .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
            .cloned()
            .unwrap_or_else(default_schema);
        let file = file_of(&ctx);
        let name = file
            .as_deref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().to_string());
        let mut message = objective.clone();
        let chars = num(ctx.params, "text_chars", 6000) as usize;
        let shown_text = if llm::uses_text(&template) {
            ""
        } else {
            found.as_str()
        };
        message.push_str("\n\n");
        message.push_str(&about(ctx.resource, name.as_deref(), shown_text, chars));
        if !data.trim().is_empty() && !template.contains("{data") {
            let d: String = data.chars().take(20_000).collect();
            message.push_str(&format!(
                "\n\nWhat earlier steps found (to check, correct or complete):\n{d}"
            ));
        }
        if json_mode {
            message.push_str(&format!(
                "\n\nWhen you're done, reply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
                serde_json::to_string(&schema).unwrap_or_default()
            ));
        }
        let home = fusion_reads::api::home(&app.api);
        let digest = fusion_flow::memo::value_digest(&json!({"run": ctx.run.0, "node": ctx.node}));
        let work = home
            .join("agent")
            .join(ctx.resource.id.to_string())
            .join(crate::cli::folder_name(&digest));
        let task = Task {
            objective: message,
            instructions: text(ctx.params, "instructions"),
            finish: if json_mode {
                FINISH_JSON.into()
            } else {
                String::new()
            },
            endpoint: text(ctx.params, "endpoint"),
            model: text(ctx.params, "model"),
            tools: picked(ctx.params),
            steps: num(ctx.params, "max_turns", 12) as u32,
            minutes: num(ctx.params, "minutes", 10) as u32,
            pages: num(ctx.params, "pages", 5) as u32,
            limits: limits(ctx.params),
            context_tokens: num(ctx.params, "context_tokens", 0),
            answer_tokens: num(ctx.params, "answer_tokens", 0),
            folder: file.as_deref().and_then(agent::folder_of),
            media_id: ctx.resource.media_id,
            only_this: text(ctx.params, "scope") != "archive",
            fallback: ctx
                .params
                .get("fallback")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            vm_id: ctx.resource.id,
            vm_labels: vec![
                ("fusion.by".to_string(), "flow".to_string()),
                (
                    "fusion.what".to_string(),
                    format!("agent.run's shell ({})", ctx.node),
                ),
                ("fusion.run".to_string(), ctx.run.to_string()),
                ("fusion.node".to_string(), ctx.node.to_string()),
                ("fusion.resource".to_string(), ctx.resource.id.to_string()),
            ],
            work,
            exec: None,
            place: fusion_sandbox::Place::parse(&text(ctx.params, "run_on")),
            only: file
                .as_deref()
                .and_then(std::path::Path::file_name)
                .map(|n| vec![n.to_string_lossy().into_owned()])
                .unwrap_or_default(),
        };
        let state: State = ctx
            .checkpoint
            .load()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let trail: Mutex<Vec<Value>> = Mutex::new(Vec::new());
        let progress = ctx.progress;
        let emit = |ev: Value| {
            let kind = ev.get("type").and_then(Value::as_str).unwrap_or_default();
            if kind == "step"
                && let (Some(n), Some(of)) = (ev["n"].as_f64(), ev["of"].as_f64())
                && of > 0.0
            {
                progress((n / of).min(0.99));
            }
            if matches!(kind, "tool" | "note" | "phase") {
                let mut t = trail
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if t.len() < 200 {
                    let mut e = ev.clone();
                    if let Some(Value::String(s)) = e.get_mut("text") {
                        *s = s.chars().take(500).collect();
                    }
                    t.push(e);
                }
            }
        };
        let checkpoint = ctx.checkpoint;
        let save = |st: &State| {
            if let Ok(v) = serde_json::to_value(st) {
                let _ = checkpoint.save(&v);
            }
        };
        let check = |answer: &str| -> Result<Value, String> {
            if json_mode {
                unwrapped(answer, &schema)
            } else if answer.trim().is_empty() {
                Err("the answer is empty".into())
            } else {
                Ok(Value::String(answer.trim().to_string()))
            }
        };
        let env = app.api.env.clone();
        // its model calls count against the run's, the item's and the workflow's AI budgets (ADR-065)
        let scope = crate::budget::scope_of(&ctx).with_source("agent");
        let done = fusion_spend::scoped(
            scope,
            agent::run(&env, &task, state, &check, ctx.cancel.clone(), &emit, &save),
        )
        .await;
        let outcome = match done {
            Ok(o) => o,
            Err(Stop::Cancelled) => return Err(StepError::cancelled()),
            Err(Stop::OverBudget { message, wait }) => {
                return Err(if wait {
                    StepError::blocked("budget", message)
                } else {
                    StepError::permanent(message)
                }
                .with_kind("budget"));
            }
            Err(Stop::Failed(m)) => {
                let low = m.to_lowercase();
                return Err(
                    if low.contains("api key")
                        || low.contains("no model endpoint")
                        || low.contains("settings ›")
                    {
                        StepError::blocked(llm::server_of(ctx.params), m).with_kind("model")
                    } else {
                        StepError::transient(m).with_kind("agent")
                    },
                );
            }
        };
        let st = &outcome.state;
        let steps = trail
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let run = json!({
            "endpoint": st.endpoint, "model": st.model, "fell_back": st.fell_back,
            "executor": format!("agent:{}/{}", st.endpoint, st.model),
            "turns": st.calls, "tokens": st.tokens, "compactions": st.compactions,
            "ran_out": if st.cut.is_empty() { Value::Null } else { json!(st.cut) },
            "tools": outcome.tools, "not_available": outcome.missing, "steps": steps
        });
        let Some(value) = outcome.value else {
            let why = outcome.problem.unwrap_or_default();
            return Err(StepError::permanent(format!(
                "the agent's answer isn't the JSON asked for, twice: {why}"
            ))
            .with_kind("json shape")
            .with_detail(st.answer.chars().take(2000).collect::<String>()));
        };
        let (tags, items) = tags_and_items(&value);
        let confidence = value.get("confidence").cloned().unwrap_or(Value::Null);
        let mut out = StepOutputs::default()
            .value(
                "json",
                if json_mode {
                    value.clone()
                } else {
                    Value::Null
                },
            )
            .value("text", Value::String(st.answer.clone()))
            .value("tags", json!(tags))
            .value("items", json!(items))
            .value("confidence", confidence.clone())
            .value("run", run);
        let keep_results = ctx
            .params
            .get("results")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if keep_results && !items.is_empty() {
            let key = format!("node={}", ctx.node);
            out.derivatives.push(NewDerivative {
                kind: "agent".into(),
                key: key.clone(),
                data: Some(
                    json!({"items": items, "model": format!("{}/{}", st.endpoint, st.model),
                                  "summary": value.get("summary").cloned().unwrap_or(Value::Null)}),
                ),
                ..NewDerivative::default()
            });
            let words: Vec<String> = items
                .iter()
                .filter_map(|i| i["label"].as_str().map(str::to_string))
                .collect();
            out.texts.push(NewText {
                kind: "agent".into(),
                text: words.join(", "),
                derivative: Some(format!("agent:{key}")),
                ..NewText::default()
            });
        }
        let keep_facts = ctx
            .params
            .get("facts")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if keep_facts
            && let Some(Value::Object(m)) = value.get("metadata")
            && !m.is_empty()
        {
            let data: Map<String, Value> = m.clone();
            out.facts.push(NewFacts {
                source: FactSource::Model,
                data: Value::Object(data),
                confidence: confidence.as_f64(),
            });
        }
        out.cost = (st.tokens > 0).then_some(st.tokens as f64);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_from_tags_and_limits_from_params() {
        let (tags, items) =
            tags_and_items(&json!({"tags": ["invoice", "2024"], "confidence": 0.7}));
        assert_eq!(tags, vec!["invoice", "2024"]);
        assert_eq!(items[0], json!({"label": "invoice", "confidence": 0.7}));
        let (_, items) =
            tags_and_items(&json!({"items": [{"label": "Ali", "confidence": 0.9}, "Lahore"]}));
        assert_eq!(items.len(), 2);
        let l = limits(
            &json!({"max_tokens": 5000, "compact_at": 0, "compact_keep": 1, "continuations": 99}),
        );
        assert_eq!(
            (l.tokens, l.compact_at, l.compact_keep, l.continuations),
            (5000, 0, 5, 32)
        );
        assert_eq!(picked(&json!({})), DEFAULT_TOOLS.to_vec());
        let wrapped = r#"{"answer": "{\"confidence\": 0.5}"}"#;
        assert_eq!(
            unwrapped(wrapped, &default_schema()),
            Ok(json!({"confidence": 0.5}))
        );
    }
}
