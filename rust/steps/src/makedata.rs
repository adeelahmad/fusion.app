//! Making datasets from documents, topics and pictures (ADR-090). Atomic nodes that slot into the dataset steps
//! (P8: `data.mask` before, `data.judge` → `data.filter` → `data.split` → `data.review` → `data.version` →
//! `data.export.jsonl` after), each reading its prompt from the home's templates ([`crate::prompts`]) unless the node
//! gives its own:
//!
//! | step | in | out | what |
//! |---|---|---|---|
//! | `data.questions` | masked `passages` | `examples` (`pair`, no answer yet) | the questions a chunk answers, in a style |
//! | `data.answers` | `examples` | `examples` (answered) | each question answered from its chunk, with the reasoning (CoT), improved if asked |
//! | `data.dialogue` | masked `passages` | `examples` (`conversation`) | a multi-turn conversation between two roles in a scenario |
//! | `data.ga` | `passages` | `passages` (one per genre and audience) | genre-audience pairs, so the same material is written for different readers |
//! | `data.labels` | `passages` | `passages`, `labels` | the dataset's domain label tree, grown from each document's headings and text |
//! | `data.tag` | `passages`, `labels` | `passages` (topics = their label) | each chunk tagged with a label of the tree |
//! | `data.distill` | (nothing) | `examples`, `labels` | a label tree and questions about a topic from the model's own knowledge |
//! | `eval.questions` | masked `passages` | `examples` (`eval`) | true/false, single and multiple choice, short and open questions with known answers |
//! | `data.image_qa` | a picture, or a PDF's drawn `pages` | `examples` (`image_text`) | questions and answers about what a picture shows, by a vision model |
//! | `text.clean.llm` | text | text | noise taken out by a model (headers, page numbers, OCR mistakes) |
//!
//! A chunk is only sent to a model masked (`data.mask` first), and what comes back is masked again, as
//! `data.pairs.llm` does. Every call goes through the app's client, its gate and the AI budgets (ADR-065).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use fusion_config::PyError;
use fusion_datasets::mask::{MaskSpan, Masker};
use fusion_datasets::rows::{
    At, Example, Passage, Row, Trace, examples_of, examples_value, passages_of, to_value,
};
use fusion_datasets::store;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, StepError};
use fusion_images::image::{DynamicImage, ImageFormat};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, s};
use serde_json::{Map, Value, json};

use crate::data::{app, ask_json, bad_input, int_param, masker_for, schema, step_name, text_param};
use crate::llm::{self, Model, extra_for, server_of, with_model};
use crate::prompts::{self, fill};
use crate::{App, app_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Questions::new()),
        Arc::new(Answers::new()),
        Arc::new(Dialogue::new()),
        Arc::new(Ga::new()),
        Arc::new(Labels::new()),
        Arc::new(Tag::new()),
        Arc::new(Distill::new()),
        Arc::new(EvalQuestions::new()),
        Arc::new(ImageQa::new()),
        Arc::new(CleanLlm::new()),
    ]
}

const GROUP: &str = "datasets/make";

fn home(app: &App) -> PathBuf {
    fusion_reads::api::home(&app.api)
}

/// Params: the node's own and a model's, plus the template's prompt and system.
fn params_with_prompts(own: Value, required: &[&str]) -> Value {
    let mut v = schema(own, required, true);
    if let Some(props) = v.get_mut("properties").and_then(Value::as_object_mut) {
        for (k, x) in prompts::params() {
            props.insert(k, x);
        }
    }
    v
}

/// Masked passages only: a model is never sent an unmasked one.
fn masked(inputs: &Inputs, kind: &str) -> Result<Vec<Passage>, StepError> {
    let ps = passages_of(inputs.get("passages").unwrap_or(&Value::Null)).map_err(bad_input)?;
    if let Some(p) = ps.iter().find(|p| !p.masked || p.dataset.is_none()) {
        return Err(StepError::permanent(format!(
            "chunk {} isn't masked: put data.mask before {kind} (a model is never sent an unmasked chunk)",
            p.n + 1
        ))
        .with_kind("not masked"));
    }
    Ok(ps)
}

fn slug_of(ps: &[Passage]) -> String {
    ps.iter()
        .find_map(|p| p.dataset.clone())
        .unwrap_or_default()
}

fn ga_of(p: &Passage) -> (String, String) {
    let g = p.ga.as_ref();
    let get = |k: &str, d: &str| {
        g.and_then(|g| g.get(k))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(d)
            .to_string()
    };
    (get("genre", "any"), get("audience", "anyone"))
}

/// The answers to a list of asks (system, user), one call each, with the step's checkpoint (a pause or a retry
/// carries on where it stopped), progress and cancel; each answer JSON of `shape`.
async fn each(
    ctx: &StepCtx<'_>,
    mut model: Model,
    asks: Vec<(String, String)>,
    shape: &Value,
) -> Result<(Vec<Value>, Model), StepError> {
    let sig = fusion_flow::memo::sha256_hex(
        asks.iter()
            .map(|(a, b)| format!("{a}\u{1e}{b}"))
            .collect::<Vec<_>>()
            .join("\u{1f}")
            .as_bytes(),
    );
    let mut done: Vec<Value> = ctx
        .checkpoint
        .load()
        .filter(|c| c["sig"] == json!(sig))
        .and_then(|c| c["done"].as_array().cloned())
        .unwrap_or_default();
    done.truncate(asks.len());
    let total = asks.len();
    for (k, (system, user)) in asks.into_iter().enumerate().skip(done.len()) {
        if ctx.cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let what = format!("{} {}/{}", ctx.node, k + 1, total);
        let shape2 = shape.clone();
        let (v, back) = with_model(ctx, model, move |m| {
            ask_json(m, system, user, &shape2, &what)
        })
        .await?;
        model = back;
        done.push(v);
        ctx.checkpoint.save(&json!({"sig": sig, "done": done}))?;
        (ctx.progress)((k + 1) as f64 / total.max(1) as f64);
    }
    Ok((done, model))
}

fn strings(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::trim).map(str::to_string))
        .filter(|x| !x.is_empty())
        .collect()
}

/// A trace that goes on from the passage's.
fn trace_from(p: &Passage, step: &str, role: &str, executor: &str) -> Trace {
    let mut t = Trace::default();
    for st in &p.steps {
        t.step(st);
    }
    t.step(step);
    t.models.insert(role.into(), executor.into());
    t
}

fn executor(model: &Model) -> String {
    model.about()["executor"]
        .as_str()
        .unwrap_or("llm")
        .to_string()
}

fn context_data(p: &Passage) -> Map<String, Value> {
    let mut d = Map::new();
    d.insert("context".into(), json!(p.text));
    if !p.topics.is_empty() {
        d.insert("topics".into(), json!(p.topics));
    }
    if let Some(h) = &p.heading {
        d.insert("heading".into(), json!(h));
    }
    if let Some(ga) = &p.ga {
        d.insert("ga".into(), ga.clone());
    }
    d
}

fn model_memo(params: &Value, r: &ResourceView, env: &StepEnv) -> Option<Value> {
    extra_for(params, r, false, env)
}

macro_rules! model_step {
    ($t:ty) => {
        impl Default for $t {
            fn default() -> $t {
                <$t>::new()
            }
        }
    };
}

// ------------------------------------------------------------------------------------------------ data.questions

/// The styles of question `data.questions` can ask for.
pub const STYLES: [(&str, &str); 6] = [
    (
        "mixed",
        "Mix the kinds: facts, how and why, comparisons, what-ifs.",
    ),
    (
        "facts",
        "Ask about the facts the text states: who, what, when, where, how many.",
    ),
    ("how_why", "Ask how things work and why they are so."),
    (
        "compare",
        "Ask how the things in the text differ or relate.",
    ),
    (
        "practical",
        "Ask the practical questions someone in a real situation would ask, that the text answers.",
    ),
    ("terms", "Ask what the terms and ideas in the text mean."),
];

fn style_text(k: &str) -> &'static str {
    STYLES
        .iter()
        .find(|(n, _)| *n == k)
        .map_or(STYLES[0].1, |(_, t)| t)
}

/// `data.questions`.
pub struct Questions {
    spec: StepSpec,
}

impl Questions {
    pub fn new() -> Questions {
        let styles: Vec<&str> = STYLES.iter().map(|(k, _)| *k).collect();
        Questions {
            spec: StepSpec::new("data.questions", 1, Class::Remote)
                .title("Questions from chunks")
                .doc(
                    "A model writes the questions each masked chunk answers, in a style you pick (facts, how and \
                     why, comparisons, practical, terms, or mixed), for the genre and audience a chunk carries \
                     (data.ga). Each becomes a row with no answer yet, its chunk kept as context: data.answers \
                     answers them. The prompt is the home's (Make data › Prompts) unless the node has its own.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .output(Port::new("examples", PortType::Examples).doc("questions, not answered yet"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "per_chunk": {"type": "integer", "minimum": 1, "maximum": 30, "default": 5, "title": "Questions per chunk at most"},
                        "style": {"type": "string", "enum": styles, "default": "mixed", "title": "Kind of question"}
                    }),
                    &[],
                )),
        }
    }
}
model_step!(Questions);

#[async_trait::async_trait]
impl Step for Questions {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let ps = masked(&inputs, "data.questions")?;
        if ps.is_empty() {
            return Ok(StepOutputs::default());
        }
        let masker = masker_for(app, &slug_of(&ps))?;
        let model = Model::for_bulk(app, ctx.params, "qa")?;
        let n = int_param(ctx.params, "per_chunk", 5).clamp(1, 30);
        let style_key = text_param(ctx.params, "style");
        let (system, template) = prompts::resolve(&home(app), prompts::QUESTIONS, ctx.params);
        let asks: Vec<(String, String)> = ps
            .iter()
            .map(|p| {
                let (genre, audience) = ga_of(p);
                (
                    system.clone(),
                    fill(
                        &template,
                        &[
                            ("text", p.text.clone()),
                            ("n", n.to_string()),
                            ("style", style_text(&style_key).to_string()),
                            (
                                "topics",
                                if p.topics.is_empty() {
                                    "any".into()
                                } else {
                                    p.topics.join(", ")
                                },
                            ),
                            (
                                "heading",
                                p.heading.clone().unwrap_or_else(|| "none".into()),
                            ),
                            ("genre", genre),
                            ("audience", audience),
                        ],
                    ),
                )
            })
            .collect();
        let shape = json!({"type": "object", "required": ["questions"],
            "properties": {"questions": {"type": "array", "items": {"type": "string"}}}});
        let (answers, model) = each(&ctx, model, asks, &shape).await?;
        let exec = executor(&model);
        let step = step_name(&self.spec);
        let mut examples = Vec::new();
        for (p, a) in ps.iter().zip(&answers) {
            for q in strings(a, "questions").into_iter().take(n as usize) {
                let (input, mut pii) = masker.mask("input", &q);
                pii.extend(p.pii.iter().cloned());
                let mut row = Row::new("pair", input, String::new());
                let mut d = context_data(p);
                d.insert(
                    "style".into(),
                    json!(if style_key.is_empty() {
                        "mixed"
                    } else {
                        &style_key
                    }),
                );
                row.data = Value::Object(d);
                row.pii = pii;
                examples.push(Example::new(
                    row,
                    p.at(),
                    trace_from(p, &step, "questions", &exec),
                    p.dataset.clone(),
                ));
            }
        }
        let mut out = StepOutputs::default().value("model", model.about());
        out.cost = model.cost();
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.answers

/// `data.answers`.
pub struct Answers {
    spec: StepSpec,
}

impl Answers {
    pub fn new() -> Answers {
        Answers {
            spec: StepSpec::new("data.answers", 1, Class::Remote)
                .title("Answers with reasoning")
                .doc(
                    "A model answers each question from the chunk it was made from (its context), thinking it \
                     through first: the answer is the row's output and the reasoning is kept as `cot` (chain of \
                     thought), for training models that reason. Improve sends each answer back once to be made \
                     clearer and better grounded. Questions with no chunk (distilled from a topic) are answered from \
                     the model's own knowledge and marked so. What comes back is masked again.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples).doc("questions (data.questions, data.distill)"))
                .output(Port::new("examples", PortType::Examples).doc("answered"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "reasoning": {"type": "boolean", "default": true, "title": "Keep the reasoning (CoT)"},
                        "improve": {"type": "boolean", "default": false, "title": "Improve each answer",
                                    "description": "One more call per answer that makes it clearer and fixes what the chunk contradicts."},
                        "only_unanswered": {"type": "boolean", "default": true, "title": "Only rows with no answer yet"},
                        "dataset": crate::data::dataset_param()
                    }),
                    &[],
                )),
        }
    }
}
model_step!(Answers);

fn context_of(e: &Example) -> String {
    e.row
        .data
        .get("context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

#[async_trait::async_trait]
impl Step for Answers {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let mut examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if examples.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = crate::data::dataset_of(ctx.params, &examples)?;
        let masker = masker_for(app, &slug)?;
        let reasoning = ctx
            .params
            .get("reasoning")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let improve = ctx
            .params
            .get("improve")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let only = ctx
            .params
            .get("only_unanswered")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let h = home(app);
        let (system, template) = prompts::resolve(&h, prompts::ANSWERS, ctx.params);
        let todo: Vec<usize> = (0..examples.len())
            .filter(|i| !only || examples[*i].row.output.trim().is_empty())
            .collect();
        let asks: Vec<(String, String)> = todo
            .iter()
            .map(|i| {
                let e = &examples[*i];
                let ga = e.row.data.get("ga");
                let gv = |k: &str, d: &str| {
                    ga.and_then(|g| g.get(k)).and_then(Value::as_str).unwrap_or(d).to_string()
                };
                let ctxt = context_of(e);
                (
                    system.clone(),
                    fill(
                        &template,
                        &[
                            ("question", e.row.input.clone()),
                            ("context", if ctxt.trim().is_empty() {
                                "(no text: answer from what you know, and say when you aren't sure)".into()
                            } else {
                                ctxt
                            }),
                            ("genre", gv("genre", "any")),
                            ("audience", gv("audience", "anyone")),
                        ],
                    ),
                )
            })
            .collect();
        let shape = if reasoning {
            json!({"type": "object", "required": ["reasoning", "answer"],
                   "properties": {"reasoning": {"type": "string"}, "answer": {"type": "string"}}})
        } else {
            json!({"type": "object", "required": ["answer"], "properties": {"answer": {"type": "string"}}})
        };
        let model = Model::for_bulk(app, ctx.params, "qa")?;
        let (got, mut model) = each(&ctx, model, asks, &shape).await?;
        let mut answers: Vec<(String, String)> = got
            .iter()
            .map(|v| {
                (
                    v["answer"].as_str().unwrap_or("").trim().to_string(),
                    v["reasoning"].as_str().unwrap_or("").trim().to_string(),
                )
            })
            .collect();
        if improve {
            let (rs, rt) = prompts::resolve(&h, prompts::REFINE, &json!({}));
            let asks: Vec<(String, String)> = todo
                .iter()
                .zip(&answers)
                .map(|(i, (a, _))| {
                    let e = &examples[*i];
                    (
                        rs.clone(),
                        fill(
                            &rt,
                            &[
                                ("question", e.row.input.clone()),
                                ("answer", a.clone()),
                                ("context", context_of(e)),
                            ],
                        ),
                    )
                })
                .collect();
            let shape = json!({"type": "object", "required": ["answer"], "properties": {"answer": {"type": "string"}}});
            // a checkpoint of its own: the first pass's is done
            let (better, back) = each(&ctx, model, asks, &shape).await?;
            model = back;
            for ((a, _), b) in answers.iter_mut().zip(&better) {
                if let Some(t) = b["answer"]
                    .as_str()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    *a = t.to_string();
                }
            }
        }
        let exec = executor(&model);
        let step = step_name(&self.spec);
        let mut kept = Vec::with_capacity(examples.len());
        let todo_set: BTreeMap<usize, usize> =
            todo.iter().enumerate().map(|(k, i)| (*i, k)).collect();
        for (i, mut e) in examples.drain(..).enumerate() {
            if let Some(k) = todo_set.get(&i) {
                let (a, r) = &answers[*k];
                if a.is_empty() {
                    continue; // no answer: the row is left out
                }
                let (output, more) = masker.mask("output", a);
                e.row
                    .pii
                    .retain(|p| p.field != "output" && p.field != "data.cot");
                e.row.pii.extend(more);
                e.row.output = output;
                if let Some(d) = e.row.data.as_object_mut() {
                    if reasoning && !r.is_empty() {
                        let (cot, spans) = masker.mask("data.cot", r);
                        d.insert("cot".into(), json!(cot));
                        e.row.pii.extend(spans);
                    }
                    if context_of_map(d).is_empty() {
                        d.insert("grounded".into(), json!(false));
                    }
                    if improve {
                        d.insert("improved".into(), json!(true));
                    }
                }
                e.trace.step(&step);
                e.trace.models.insert("answers".into(), exec.clone());
                if e.dataset.is_none() {
                    e.dataset = Some(slug.clone());
                }
                e.refresh();
            }
            kept.push(e);
        }
        let mut out = StepOutputs::default().value("model", model.about());
        out.cost = model.cost();
        if !kept.is_empty() {
            out.values.insert("examples".into(), examples_value(&kept));
        }
        Ok(out)
    }
}

fn context_of_map(d: &Map<String, Value>) -> String {
    d.get("context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

// ------------------------------------------------------------------------------------------------ data.dialogue

/// `data.dialogue`.
pub struct Dialogue {
    spec: StepSpec,
}

impl Dialogue {
    pub fn new() -> Dialogue {
        Dialogue {
            spec: StepSpec::new("data.dialogue", 1, Class::Remote)
                .title("Conversations from chunks")
                .doc(
                    "A model writes a multi-turn conversation about each masked chunk between the roles you set (a \
                     curious learner and an expert, a customer and support...) in a scenario, the assistant saying \
                     only what the chunk supports. Each is a `conversation` row: its messages in `data.messages` \
                     (fine-tuning exports them as a whole chat), the first question as input and the last answer as \
                     output.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .output(Port::new("examples", PortType::Examples).doc("conversations"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "turns": {"type": "integer", "minimum": 1, "maximum": 12, "default": 3, "title": "Exchanges",
                                  "description": "Question-and-answer exchanges in each conversation."},
                        "user_role": {"type": "string", "default": "someone curious who is new to the subject", "title": "The user is"},
                        "assistant_role": {"type": "string", "default": "a patient expert", "title": "The assistant is"},
                        "scenario": {"type": "string", "default": "the user is trying to understand and use what the text covers", "title": "Scenario"}
                    }),
                    &[],
                )),
        }
    }
}
model_step!(Dialogue);

/// The messages of a conversation from a model's answer: roles alternating from the user, empty ones dropped, at
/// least one exchange, ending on the assistant.
pub fn conversation(v: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for m in v
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let role = m["role"].as_str().unwrap_or("").to_ascii_lowercase();
        let role = if role == "user" {
            "user"
        } else if role == "assistant" {
            "assistant"
        } else {
            continue;
        };
        let text = m["content"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        let want = if out.len().is_multiple_of(2) {
            "user"
        } else {
            "assistant"
        };
        if role != want {
            continue;
        }
        out.push((role.to_string(), text.to_string()));
    }
    if out.len() % 2 == 1 {
        out.pop();
    }
    out
}

#[async_trait::async_trait]
impl Step for Dialogue {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let ps = masked(&inputs, "data.dialogue")?;
        if ps.is_empty() {
            return Ok(StepOutputs::default());
        }
        let masker = masker_for(app, &slug_of(&ps))?;
        let turns = int_param(ctx.params, "turns", 3).clamp(1, 12);
        let user_role = text_param(ctx.params, "user_role");
        let assistant_role = text_param(ctx.params, "assistant_role");
        let scenario = text_param(ctx.params, "scenario");
        let (system, template) = prompts::resolve(&home(app), prompts::DIALOGUE, ctx.params);
        let asks: Vec<(String, String)> = ps
            .iter()
            .map(|p| {
                (
                    system.clone(),
                    fill(
                        &template,
                        &[
                            ("text", p.text.clone()),
                            ("turns", turns.to_string()),
                            ("user_role", user_role.clone()),
                            ("assistant_role", assistant_role.clone()),
                            ("scenario", scenario.clone()),
                        ],
                    ),
                )
            })
            .collect();
        let shape = json!({"type": "object", "required": ["messages"], "properties": {"messages": {"type": "array",
            "items": {"type": "object", "required": ["role", "content"], "properties": {
                "role": {"type": "string", "enum": ["user", "assistant"]}, "content": {"type": "string"}}}}}});
        let model = Model::for_node(app, ctx.params)?;
        let (got, model) = each(&ctx, model, asks, &shape).await?;
        let exec = executor(&model);
        let step = step_name(&self.spec);
        let mut examples = Vec::new();
        for (p, v) in ps.iter().zip(&got) {
            let conv = conversation(v);
            if conv.is_empty() {
                continue;
            }
            let mut pii: Vec<MaskSpan> = p.pii.clone();
            let mut msgs = Vec::new();
            for (k, (role, text)) in conv.iter().enumerate() {
                let (t, spans) = masker.mask(&format!("data.messages.{k}"), text);
                pii.extend(spans);
                msgs.push(json!({"role": role, "content": t}));
            }
            let first = msgs
                .first()
                .and_then(|m| m["content"].as_str())
                .unwrap_or("")
                .to_string();
            let last = msgs
                .last()
                .and_then(|m| m["content"].as_str())
                .unwrap_or("")
                .to_string();
            let mut row = Row::new("conversation", first, last);
            let mut d = context_data(p);
            d.insert("messages".into(), json!(msgs));
            d.insert(
                "roles".into(),
                json!({"user": user_role, "assistant": assistant_role}),
            );
            d.insert("scenario".into(), json!(scenario));
            row.data = Value::Object(d);
            row.pii = pii;
            examples.push(Example::new(
                row,
                p.at(),
                trace_from(p, &step, "dialogue", &exec),
                p.dataset.clone(),
            ));
        }
        let mut out = StepOutputs::default().value("model", model.about());
        out.cost = model.cost();
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.ga

/// `data.ga`.
pub struct Ga {
    spec: StepSpec,
}

impl Ga {
    pub fn new() -> Ga {
        Ga {
            spec: StepSpec::new("data.ga", 1, Class::Remote)
                .title("Genre and audience pairs")
                .doc(
                    "A model reads a document's chunks and suggests genres (a FAQ, a tutorial, an exam, a chat with \
                     a colleague...) and audiences (a beginner, an expert, a manager...) that suit it; each chunk is \
                     passed on once per pair, carrying it, so the questions, answers and conversations made from it \
                     are written for different readers and the data isn't all alike. One call per document.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .output(Port::new("passages", PortType::Passages).doc("each chunk once per pair"))
                .output(Port::new("pairs", PortType::Json).doc("[{genre, audience, why}]"))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "pairs": {"type": "integer", "minimum": 1, "maximum": 6, "default": 2, "title": "Pairs"},
                        "keep_plain": {"type": "boolean", "default": false, "title": "Also keep each chunk without a pair"}
                    }),
                    &[],
                )),
        }
    }
}
model_step!(Ga);

/// The pairs from an answer: both fields there, each pair once, at most `n`.
pub fn ga_pairs(v: &Value, n: usize) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for p in v
        .get("pairs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let g = p["genre"].as_str().unwrap_or("").trim();
        let a = p["audience"].as_str().unwrap_or("").trim();
        if g.is_empty() || a.is_empty() {
            continue;
        }
        if out.iter().any(|x| {
            x["genre"]
                .as_str()
                .is_some_and(|y| y.eq_ignore_ascii_case(g))
                && x["audience"]
                    .as_str()
                    .is_some_and(|y| y.eq_ignore_ascii_case(a))
        }) {
            continue;
        }
        out.push(json!({"genre": g, "audience": a, "why": p["why"].as_str().unwrap_or("").trim()}));
        if out.len() >= n {
            break;
        }
    }
    out
}

#[async_trait::async_trait]
impl Step for Ga {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let ps = masked(&inputs, "data.ga")?;
        if ps.is_empty() {
            return Ok(StepOutputs::default());
        }
        let n = int_param(ctx.params, "pairs", 2).clamp(1, 6) as usize;
        let keep_plain = ctx
            .params
            .get("keep_plain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let sample: String = ps
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
            .chars()
            .take(4000)
            .collect();
        let (system, template) = prompts::resolve(&home(app), prompts::GA, ctx.params);
        let shape = json!({"type": "object", "required": ["pairs"], "properties": {"pairs": {"type": "array", "items": {
            "type": "object", "required": ["genre", "audience"], "properties": {
                "genre": {"type": "string"}, "audience": {"type": "string"}, "why": {"type": "string"}}}}}});
        let model = Model::for_node(app, ctx.params)?;
        let asks = vec![(
            system,
            fill(&template, &[("text", sample), ("n", n.to_string())]),
        )];
        let (got, model) = each(&ctx, model, asks, &shape).await?;
        let pairs = ga_pairs(got.first().unwrap_or(&Value::Null), n);
        let step = step_name(&self.spec);
        let mut out_ps = Vec::new();
        let per = pairs.len() + usize::from(keep_plain);
        for p in &ps {
            if keep_plain {
                let mut q = p.clone();
                q.n = p.n * per.max(1);
                out_ps.push(q);
            }
            for (j, pair) in pairs.iter().enumerate() {
                let mut q = p.clone();
                q.n = p.n * per.max(1) + j + usize::from(keep_plain);
                q.ga = Some(json!({"genre": pair["genre"], "audience": pair["audience"]}));
                q.steps.push(step.clone());
                out_ps.push(q);
            }
        }
        if pairs.is_empty() {
            out_ps = ps;
        }
        let mut out = StepOutputs::default()
            .value("passages", to_value(&out_ps))
            .value("pairs", json!(pairs));
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ label trees

/// A label and its children.
pub type Tree = Vec<(String, Vec<String>)>;

/// The trees are written by one item at a time (the items of a run grow the same tree).
static TREES: LazyLock<std::sync::Mutex<()>> = LazyLock::new(|| std::sync::Mutex::new(()));

fn tree_path(home: &Path, slug: &str) -> PathBuf {
    home.join("labels").join(format!("{slug}.json"))
}

pub fn tree_json(t: &Tree) -> Value {
    json!(
        t.iter()
            .map(|(l, c)| json!({"label": l, "children": c}))
            .collect::<Vec<_>>()
    )
}

/// A tree from JSON (`[{label, children: [..]}]`): labels trimmed, each once (case aside), empty ones dropped.
pub fn tree_of(v: &Value) -> Tree {
    let mut out: Tree = Vec::new();
    let items = v
        .as_array()
        .or_else(|| v.get("labels").and_then(Value::as_array));
    for x in items.into_iter().flatten() {
        let Some(l) = x["label"].as_str().map(str::trim).filter(|l| !l.is_empty()) else {
            continue;
        };
        let kids = strings(x, "children");
        merge_into(&mut out, l, &kids, usize::MAX, usize::MAX);
    }
    out
}

fn merge_into(t: &mut Tree, label: &str, kids: &[String], max_top: usize, max_children: usize) {
    let at = t.iter().position(|(l, _)| l.eq_ignore_ascii_case(label));
    let i = match at {
        Some(i) => i,
        None => {
            if t.len() >= max_top {
                return;
            }
            t.push((label.to_string(), Vec::new()));
            t.len() - 1
        }
    };
    for k in kids {
        let k = k.trim();
        if k.is_empty()
            || t[i].1.iter().any(|x| x.eq_ignore_ascii_case(k))
            || t[i].1.len() >= max_children
        {
            continue;
        }
        t[i].1.push(k.to_string());
    }
}

/// Two trees together: the old one's labels first, as they are written; the new one's added up to the caps.
pub fn merge(old: &Tree, new: &Tree, max_top: usize, max_children: usize) -> Tree {
    let mut out = old.clone();
    for (l, kids) in new {
        merge_into(&mut out, l, kids, max_top.max(old.len()), max_children);
    }
    out
}

/// The labels as `Top › Child` (and `Top` for a label with no children).
pub fn label_paths(t: &Tree) -> Vec<String> {
    let mut out = Vec::new();
    for (l, kids) in t {
        if kids.is_empty() {
            out.push(l.clone());
        }
        for k in kids {
            out.push(format!("{l} › {k}"));
        }
    }
    out
}

pub fn load_tree(home: &Path, slug: &str) -> Tree {
    fusion_crypt::door::read(tree_path(home, slug))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| tree_of(&v["labels"]))
        .unwrap_or_default()
}

pub fn save_tree(home: &Path, slug: &str, t: &Tree) -> Result<(), String> {
    let p = tree_path(home, slug);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("can't make {}: {e}", d.display()))?;
    }
    let v = json!({"format": 1, "dataset": slug, "labels": tree_json(t),
                   "updated": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)});
    let tmp = p.with_extension("json.new");
    fusion_crypt::door::put(
        &tmp,
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("can't write {}: {e}", p.display()))
}

fn tree_text(t: &Tree) -> String {
    if t.is_empty() {
        return "(empty)".into();
    }
    t.iter()
        .map(|(l, kids)| {
            format!(
                "- {l}{}",
                kids.iter()
                    .map(|k| format!("\n  - {k}"))
                    .collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tree_shape() -> Value {
    json!({"type": "object", "required": ["labels"], "properties": {"labels": {"type": "array", "items": {
        "type": "object", "required": ["label"], "properties": {"label": {"type": "string"},
        "children": {"type": "array", "items": {"type": "string"}}}}}}})
}

fn slug_param(params: &Value, ps: &[Passage]) -> Result<String, StepError> {
    let given = text_param(params, "dataset");
    let slug = if given.is_empty() { slug_of(ps) } else { given };
    if slug.is_empty() || !store::slug_ok(&slug) {
        return Err(StepError::permanent(
            "no dataset named: set the node's dataset, or put data.mask (which names it) before it",
        )
        .with_kind("no dataset"));
    }
    Ok(slug)
}

/// `data.labels`.
pub struct Labels {
    spec: StepSpec,
}

impl Labels {
    pub fn new() -> Labels {
        Labels {
            spec: StepSpec::new("data.labels", 1, Class::Remote)
                .title("Domain label tree")
                .doc(
                    "Builds the dataset's tree of domain labels (broad areas, and the topics within them) from each \
                     document's headings and text, and grows it as more documents come: labels already there stay as \
                     written. The tree is kept with the dataset (Make data › Label trees, where you can change it) \
                     and passed on for data.tag. The chunks go through as they came.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .output(Port::new("passages", PortType::Passages).doc("the same chunks"))
                .output(Port::new("labels", PortType::Json).doc("[{label, children}]"))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "dataset": crate::data::dataset_param(),
                        "grow": {"type": "boolean", "default": true, "title": "Grow the tree",
                                 "description": "Off: the tree as it is (made by hand, or earlier) is passed on and no model is called."},
                        "max_top": {"type": "integer", "minimum": 1, "maximum": 50, "default": 12, "title": "Top-level labels at most"},
                        "max_children": {"type": "integer", "minimum": 0, "maximum": 50, "default": 8, "title": "Children each at most"}
                    }),
                    &[],
                )),
        }
    }
}
model_step!(Labels);

#[async_trait::async_trait]
impl Step for Labels {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let ps = masked(&inputs, "data.labels")?;
        let slug = slug_param(ctx.params, &ps)?;
        let h = home(app);
        let grow = ctx
            .params
            .get("grow")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let max_top = int_param(ctx.params, "max_top", 12).clamp(1, 50) as usize;
        let max_children = int_param(ctx.params, "max_children", 8).clamp(0, 50) as usize;
        let mut cost = None;
        let tree = if grow && !ps.is_empty() {
            let now = load_tree(&h, &slug);
            let mut headings: Vec<String> = Vec::new();
            for p in &ps {
                if let Some(x) = &p.heading
                    && !headings.contains(x)
                {
                    headings.push(x.clone());
                }
            }
            let sample: String = ps
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
                .chars()
                .take(3000)
                .collect();
            let (system, template) = prompts::resolve(&h, prompts::LABELS, ctx.params);
            let user = fill(
                &template,
                &[
                    ("tree", tree_text(&now)),
                    (
                        "headings",
                        if headings.is_empty() {
                            "(none)".into()
                        } else {
                            headings.join("\n")
                        },
                    ),
                    ("text", sample),
                    ("max_top", max_top.to_string()),
                    ("max_children", max_children.to_string()),
                ],
            );
            let model = Model::for_bulk(app, ctx.params, "labels")?;
            let (got, model) = each(&ctx, model, vec![(system, user)], &tree_shape()).await?;
            cost = model.cost();
            let proposed = tree_of(got.first().unwrap_or(&Value::Null));
            // the file as it is now (another item may have grown it meanwhile)
            let _l = TREES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let merged = merge(&load_tree(&h, &slug), &proposed, max_top, max_children);
            save_tree(&h, &slug, &merged)
                .map_err(|e| StepError::permanent(e).with_kind("labels file"))?;
            merged
        } else {
            load_tree(&h, &slug)
        };
        let mut out = StepOutputs::default()
            .value("passages", to_value(&ps))
            .value("labels", tree_json(&tree));
        out.cost = cost;
        Ok(out)
    }
}

/// `data.tag`.
pub struct Tag {
    spec: StepSpec,
}

impl Tag {
    pub fn new() -> Tag {
        Tag {
            spec: StepSpec::new("data.tag", 1, Class::Remote)
                .title("Tag chunks with labels")
                .doc(
                    "A model picks, for each chunk, the label of the dataset's tree it is most about (`Top › \
                     Child`); it becomes the chunk's topic, so every question, answer and conversation made from it \
                     carries it, and datasets can be balanced and filtered by it. Ten chunks per call. The tree comes \
                     from data.labels, or the one kept with the dataset.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .input(Port::new("labels", PortType::Json).optional().doc("the tree (none: the dataset's)"))
                .output(Port::new("passages", PortType::Passages).doc("tagged"))
                .remote("llm:main")
                .params(params_with_prompts(json!({"dataset": crate::data::dataset_param()}), &[])),
        }
    }
}
model_step!(Tag);

/// A label as the model wrote it, matched to the tree's (case and spaces aside; `Child` alone matches when only one
/// top-level label has it).
pub fn match_label(paths: &[String], got: &str) -> Option<String> {
    let norm = |x: &str| {
        x.to_lowercase()
            .replace(['>', '/', '›'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let g = norm(got);
    if g.is_empty() {
        return None;
    }
    if let Some(p) = paths.iter().find(|p| norm(p) == g) {
        return Some(p.clone());
    }
    let ends: Vec<&String> = paths
        .iter()
        .filter(|p| norm(p).ends_with(&format!(" {g}")) || norm(p) == g)
        .collect();
    (ends.len() == 1).then(|| ends[0].clone())
}

#[async_trait::async_trait]
impl Step for Tag {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let mut ps = masked(&inputs, "data.tag")?;
        if ps.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = slug_param(ctx.params, &ps)?;
        let h = home(app);
        let tree = match inputs.get("labels").filter(|v| !v.is_null()) {
            Some(v) => tree_of(v),
            None => load_tree(&h, &slug),
        };
        let paths = label_paths(&tree);
        if paths.is_empty() {
            return Err(StepError::permanent(format!(
                "the dataset '{slug}' has no label tree yet: put data.labels before data.tag, or make one on Make data › Label trees"
            ))
            .with_kind("no labels"));
        }
        let (system, template) = prompts::resolve(&h, prompts::TAG, ctx.params);
        let list = paths
            .iter()
            .map(|p| format!("- {p}"))
            .collect::<Vec<_>>()
            .join("\n");
        let asks: Vec<(String, String)> = ps
            .chunks(10)
            .map(|batch| {
                let chunks = batch
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        format!(
                            "[{}] {}",
                            i + 1,
                            p.text.chars().take(700).collect::<String>()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                (
                    system.clone(),
                    fill(&template, &[("labels", list.clone()), ("chunks", chunks)]),
                )
            })
            .collect();
        let shape = json!({"type": "object", "required": ["tags"], "properties": {"tags": {"type": "array", "items": {
            "type": "object", "required": ["n", "label"], "properties": {"n": {"type": "integer"}, "label": {"type": "string"}}}}}});
        let model = Model::for_bulk(app, ctx.params, "labels")?;
        let (got, model) = each(&ctx, model, asks, &shape).await?;
        let step = step_name(&self.spec);
        let mut tagged = 0;
        for (b, v) in got.iter().enumerate() {
            for t in v["tags"].as_array().into_iter().flatten() {
                let Some(n) = t["n"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
                    continue;
                };
                let Some(label) = t["label"].as_str().and_then(|l| match_label(&paths, l)) else {
                    continue;
                };
                if let Some(p) = ps
                    .get_mut(b * 10 + n.saturating_sub(1))
                    .filter(|_| (1..=10).contains(&n))
                {
                    if !p.topics.contains(&label) {
                        p.topics.push(label);
                    }
                    tagged += 1;
                }
            }
        }
        for p in &mut ps {
            p.steps.push(step.clone());
        }
        ctx.log(
            "info",
            "chunks tagged",
            json!({"tagged": tagged, "chunks": ps.len()}),
        );
        let mut out = StepOutputs::default().value("passages", to_value(&ps));
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.distill

/// `data.distill`.
pub struct Distill {
    spec: StepSpec,
}

impl Distill {
    pub fn new() -> Distill {
        Distill {
            spec: StepSpec::new("data.distill", 1, Class::Remote)
                .title("Distil a topic")
                .doc(
                    "No documents needed: a model lays out a field (your topic) as a tree of areas and sub-areas, \
                     and writes questions about each, from its own knowledge. The tree joins the dataset's label \
                     tree and each question is tagged with its area; data.answers answers them. Run it once, on any \
                     one file (the flow dataset-distill does).",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .output(Port::new("examples", PortType::Examples).doc("questions, not answered yet"))
                .output(Port::new("labels", PortType::Json).doc("the tree"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "topic": {"type": "string", "minLength": 1, "title": "Topic", "description": "The field, such as \"Kubernetes operations\""},
                        "dataset": {"type": "string", "minLength": 1, "title": "Dataset"},
                        "depth": {"type": "integer", "minimum": 1, "maximum": 3, "default": 2, "title": "Levels"},
                        "breadth": {"type": "integer", "minimum": 2, "maximum": 10, "default": 4, "title": "Sub-topics per area"},
                        "per_area": {"type": "integer", "minimum": 1, "maximum": 30, "default": 5, "title": "Questions per area"},
                        "max_questions": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 300, "title": "Questions at most"}
                    }),
                    &["topic", "dataset"],
                )),
        }
    }
}
model_step!(Distill);

#[async_trait::async_trait]
impl Step for Distill {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let topic = text_param(ctx.params, "topic");
        let slug = text_param(ctx.params, "dataset");
        if topic.is_empty() {
            return Err(StepError::permanent("give the node a topic").with_kind("no topic"));
        }
        if !store::slug_ok(&slug) {
            return Err(StepError::permanent(format!(
                "'{slug}' can't be a dataset's name: use lower-case letters, digits, - and _"
            ))
            .with_kind("dataset name"));
        }
        let depth = int_param(ctx.params, "depth", 2).clamp(1, 3) as usize;
        let breadth = int_param(ctx.params, "breadth", 4).clamp(2, 10) as usize;
        let per = int_param(ctx.params, "per_area", 5).clamp(1, 30) as usize;
        let max_q = int_param(ctx.params, "max_questions", 300).clamp(1, 5000) as usize;
        let h = home(app);
        let (system, template) = prompts::resolve(&h, prompts::DISTILL, ctx.params);
        let masker = masker_for(app, &slug)?;
        let shape = json!({"type": "object", "required": ["subtopics", "questions"], "properties": {
            "subtopics": {"type": "array", "items": {"type": "string"}},
            "questions": {"type": "array", "items": {"type": "string"}}}});
        let mut model = Model::for_node(app, ctx.params)?;
        // level by level: each area's sub-topics and questions
        let mut level: Vec<Vec<String>> = vec![vec![topic.clone()]];
        let mut found: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for d in 0..depth {
            let asks: Vec<(String, String)> = level
                .iter()
                .map(|path| {
                    (
                        system.clone(),
                        fill(
                            &template,
                            &[
                                ("topic", topic.clone()),
                                ("path", path.join(" › ")),
                                ("n", per.to_string()),
                                (
                                    "breadth",
                                    if d + 1 < depth {
                                        breadth.to_string()
                                    } else {
                                        "0".into()
                                    },
                                ),
                            ],
                        ),
                    )
                })
                .collect();
            let (got, back) = each(&ctx, model, asks, &shape).await?;
            model = back;
            let mut next = Vec::new();
            for (path, v) in level.iter().zip(&got) {
                found.push((
                    path.clone(),
                    strings(v, "questions").into_iter().take(per).collect(),
                ));
                if d + 1 < depth {
                    for sub in strings(v, "subtopics").into_iter().take(breadth) {
                        let mut p = path.clone();
                        p.push(sub);
                        next.push(p);
                    }
                }
            }
            level = next;
            if level.is_empty() || found.iter().map(|(_, q)| q.len()).sum::<usize>() >= max_q {
                break;
            }
        }
        // the tree: the topic's areas at the top, their sub-areas as children
        let mut tree: Tree = Vec::new();
        for (path, _) in &found {
            match path.len() {
                2 => merge_into(&mut tree, &path[1], &[], usize::MAX, usize::MAX),
                n if n >= 3 => merge_into(
                    &mut tree,
                    &path[1],
                    &[path[2].clone()],
                    usize::MAX,
                    usize::MAX,
                ),
                _ => {}
            }
        }
        {
            let _l = TREES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let merged = merge(&load_tree(&h, &slug), &tree, usize::MAX, usize::MAX);
            save_tree(&h, &slug, &merged)
                .map_err(|e| StepError::permanent(e).with_kind("labels file"))?;
            tree = merged;
        }
        let exec = executor(&model);
        let step = step_name(&self.spec);
        let mut examples = Vec::new();
        'all: for (path, qs) in &found {
            let label = if path.len() > 1 {
                path[1..]
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" › ")
            } else {
                topic.clone()
            };
            for q in qs {
                if examples.len() >= max_q {
                    break 'all;
                }
                let (input, pii) = masker.mask("input", q);
                let mut row = Row::new("pair", input, String::new());
                row.data = json!({"topics": [label], "distilled": {"topic": topic, "path": path}});
                row.pii = pii;
                let mut t = Trace::default();
                t.step(&step);
                t.models.insert("distill".into(), exec.clone());
                examples.push(Example::new(row, At::default(), t, Some(slug.clone())));
            }
        }
        let mut out = StepOutputs::default()
            .value("model", model.about())
            .value("labels", tree_json(&tree));
        out.cost = model.cost();
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ eval.questions

/// The kinds of eval question.
pub const EVAL_TYPES: [&str; 5] = [
    "true_false",
    "single_choice",
    "multiple_choice",
    "short_answer",
    "open",
];

const LETTERS: [char; 6] = ['A', 'B', 'C', 'D', 'E', 'F'];

/// How each kind of question ends when it's asked ([`eval_row`]); an eval set's rows keep only the question, so
/// comparing models reads its kind back from here ([`asked_as`]).
const HOW_TRUE_FALSE: &str = "Answer with true or false.";
const HOW_SINGLE: &str = "Answer with the letter of the right choice.";
const HOW_MULTIPLE: &str = "Answer with the letters of every right choice, like A, C.";
const HOW_SHORT: &str = "Answer in a few words.";

/// The kind of eval question a row's input asks, and its choices in order (none unless it's a choice): `open` for
/// anything [`eval_row`] didn't write as another kind.
pub fn asked_as(input: &str) -> (&'static str, Vec<String>) {
    let input = input.trim_end();
    let kind = if input.ends_with(HOW_TRUE_FALSE) {
        "true_false"
    } else if input.ends_with(HOW_SINGLE) {
        "single_choice"
    } else if input.ends_with(HOW_MULTIPLE) {
        "multiple_choice"
    } else if input.ends_with(HOW_SHORT) {
        "short_answer"
    } else {
        "open"
    };
    if !matches!(kind, "single_choice" | "multiple_choice") {
        return (kind, Vec::new());
    }
    // the choices are the last run of lines "A. …", "B. …" above how to answer (a question may have such lines too)
    let lines: Vec<&str> = input.lines().collect();
    let body = &lines[..lines.len().saturating_sub(1)];
    let choices = body
        .iter()
        .rposition(|l| l.starts_with("A. "))
        .map(|at| {
            body[at..]
                .iter()
                .zip(LETTERS)
                .map_while(|(l, c)| l.strip_prefix(&format!("{c}. ")).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    (kind, choices)
}

/// An eval question as a row: the question as asked (choices and how to answer included), and its reference answer
/// in the form an exact match checks (`true`, `B`, `A, C`); None when the model's question doesn't hold up.
pub fn eval_row(q: &Value, allowed: &[String]) -> Option<(String, String, Value)> {
    let kind = q["type"].as_str()?.trim();
    if !allowed.iter().any(|a| a == kind) {
        return None;
    }
    let question = q["question"].as_str()?.trim().to_string();
    if question.is_empty() {
        return None;
    }
    let answer_text = match &q["answer"] {
        Value::String(s) => s.trim().to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        _ => return None,
    };
    let choices: Vec<String> = strings(q, "choices");
    let letters_in = |s: &str| -> Vec<char> {
        let mut v: Vec<char> = s
            .to_uppercase()
            .split(|c: char| !c.is_ascii_alphabetic())
            .filter(|w| w.len() == 1)
            .filter_map(|w| w.chars().next())
            .filter(|c| LETTERS[..choices.len().min(6)].contains(c))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let render = |how: &str| -> String {
        let list = choices
            .iter()
            .zip(LETTERS)
            .map(|(c, l)| format!("{l}. {c}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{question}\n{list}\n{how}")
    };
    let (input, output) = match kind {
        "true_false" => {
            let a = answer_text.to_lowercase();
            let a = if a.starts_with('t') {
                "true"
            } else if a.starts_with('f') {
                "false"
            } else {
                return None;
            };
            (
                format!("True or false: {question}\n{HOW_TRUE_FALSE}"),
                a.to_string(),
            )
        }
        "single_choice" => {
            if !(3..=6).contains(&choices.len()) {
                return None;
            }
            let l = letters_in(&answer_text);
            if l.len() != 1 {
                return None;
            }
            (render(HOW_SINGLE), l[0].to_string())
        }
        "multiple_choice" => {
            if !(3..=6).contains(&choices.len()) {
                return None;
            }
            let l = letters_in(&answer_text);
            if l.is_empty() {
                return None;
            }
            (
                render(HOW_MULTIPLE),
                l.iter().map(char::to_string).collect::<Vec<_>>().join(", "),
            )
        }
        "short_answer" => {
            if answer_text.is_empty() {
                return None;
            }
            (format!("{question}\n{HOW_SHORT}"), answer_text)
        }
        _ => {
            if answer_text.is_empty() {
                return None;
            }
            (question.clone(), answer_text)
        }
    };
    Some((
        input,
        output,
        json!({"type": kind, "question": question, "choices": choices}),
    ))
}

/// `eval.questions`.
pub struct EvalQuestions {
    spec: StepSpec,
}

impl EvalQuestions {
    pub fn new() -> EvalQuestions {
        EvalQuestions {
            spec: StepSpec::new("eval.questions", 1, Class::Remote)
                .title("Eval questions")
                .doc(
                    "A model writes questions with known answers from each masked chunk: true or false, one right \
                     choice of four, several right choices, a short answer, or an open one with a reference answer. \
                     Each is an `eval` row whose input is the question as a model is asked it (choices and how to \
                     answer included) and whose output is the answer an exact match checks (true, B, A, C); open \
                     ones are for a judge. Freeze them as a dataset, carve an eval set (eval.set) and compare models \
                     on it (eval.compare).",
                )
                .group("datasets/evals")
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked chunks"))
                .output(Port::new("examples", PortType::Examples).doc("eval rows"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "types": {"type": "array", "items": {"type": "string", "enum": EVAL_TYPES}, "default": EVAL_TYPES,
                                  "title": "Kinds of question"},
                        "per_chunk": {"type": "integer", "minimum": 1, "maximum": 30, "default": 5, "title": "Questions per chunk at most"}
                    }),
                    &[],
                )),
        }
    }
}
model_step!(EvalQuestions);

#[async_trait::async_trait]
impl Step for EvalQuestions {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let ps = masked(&inputs, "eval.questions")?;
        if ps.is_empty() {
            return Ok(StepOutputs::default());
        }
        let masker = masker_for(app, &slug_of(&ps))?;
        let mut types = strings(ctx.params, "types");
        types.retain(|t| EVAL_TYPES.contains(&t.as_str()));
        if types.is_empty() {
            types = EVAL_TYPES.iter().map(|t| t.to_string()).collect();
        }
        let n = int_param(ctx.params, "per_chunk", 5).clamp(1, 30);
        let (system, template) = prompts::resolve(&home(app), prompts::EVAL, ctx.params);
        let asks: Vec<(String, String)> = ps
            .iter()
            .map(|p| {
                (
                    system.clone(),
                    fill(
                        &template,
                        &[
                            ("text", p.text.clone()),
                            ("n", n.to_string()),
                            ("types", types.join(", ")),
                        ],
                    ),
                )
            })
            .collect();
        let shape = json!({"type": "object", "required": ["questions"], "properties": {"questions": {"type": "array",
            "items": {"type": "object", "required": ["type", "question", "answer"], "properties": {
                "type": {"type": "string", "enum": types}, "question": {"type": "string"},
                "choices": {"type": "array", "items": {"type": "string"}}, "answer": {}}}}}});
        let model = Model::for_node(app, ctx.params)?;
        let (got, model) = each(&ctx, model, asks, &shape).await?;
        let exec = executor(&model);
        let step = step_name(&self.spec);
        let mut examples = Vec::new();
        for (p, v) in ps.iter().zip(&got) {
            for q in v["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .take(n as usize)
            {
                let Some((input, output, mut d)) = eval_row(q, &types) else {
                    continue;
                };
                let (input, mut pii) = masker.mask("input", &input);
                let (output, more) = masker.mask("output", &output);
                pii.extend(more);
                pii.extend(p.pii.iter().cloned());
                if let (Some(o), Value::Object(c)) =
                    (d.as_object_mut(), Value::Object(context_data(p)))
                {
                    for (k, x) in c {
                        o.insert(k, x);
                    }
                }
                let mut row = Row::new("eval", input, output);
                row.data = d;
                row.pii = pii;
                examples.push(Example::new(
                    row,
                    p.at(),
                    trace_from(p, &step, "eval", &exec),
                    p.dataset.clone(),
                ));
            }
        }
        let mut out = StepOutputs::default().value("model", model.about());
        out.cost = model.cost();
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.image_qa

/// `data.image_qa`.
pub struct ImageQa {
    spec: StepSpec,
}

impl ImageQa {
    pub fn new() -> ImageQa {
        ImageQa {
            spec: StepSpec::new("data.image_qa", 1, Class::Remote)
                .title("Picture questions and answers")
                .doc(
                    "A vision model writes question-and-answer pairs about what a picture shows (or each page of a \
                     PDF, drawn by Draw pages): what is in it, the text on it, how things relate. Each is an \
                     `image_text` row whose picture is kept beside it and copied into the export's images folder. \
                     Uses Settings › AI's model unless the node names another; it must read pictures. It never \
                     guesses who someone is. Pictures come from a watched folder or a run over a folder's files.",
                )
                .group(GROUP)
                .role(Role::Dataset)
                .input(crate::image::image_in())
                .input(Port::new("pages", PortType::List(Box::new(PortType::Image))).optional().doc("a PDF's drawn pages"))
                .output(Port::new("examples", PortType::Examples))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({
                        "dataset": {"type": "string", "minLength": 1, "title": "Dataset"},
                        "per_picture": {"type": "integer", "minimum": 1, "maximum": 20, "default": 4, "title": "Pairs per picture at most"},
                        "focus": {"type": "string", "default": "", "title": "Focus on", "description": "For example, \"the charts and their numbers\""},
                        "max_pictures": {"type": "integer", "minimum": 1, "maximum": 2000, "default": 50, "title": "Pictures (pages) at most"}
                    }),
                    &["dataset"],
                )),
        }
    }
}
model_step!(ImageQa);

fn jpeg(img: &DynamicImage) -> Result<Vec<u8>, StepError> {
    let small = if img.width().max(img.height()) > 1024 {
        img.resize(
            1024,
            1024,
            fusion_images::image::imageops::FilterType::Triangle,
        )
    } else {
        img.clone()
    };
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(small.to_rgb8())
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .map_err(|e| StepError::permanent(format!("the picture couldn't be kept: {e}")))?;
    Ok(bytes)
}

#[async_trait::async_trait]
impl Step for ImageQa {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        model_memo(params, r, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let slug = text_param(ctx.params, "dataset");
        if !store::slug_ok(&slug) {
            return Err(StepError::permanent(format!(
                "'{slug}' can't be a dataset's name: use lower-case letters, digits, - and _"
            ))
            .with_kind("dataset name"));
        }
        let masker: Masker = masker_for(app, &slug)?;
        let n = int_param(ctx.params, "per_picture", 4).clamp(1, 20);
        let max = int_param(ctx.params, "max_pictures", 50).clamp(1, 2000) as usize;
        let focus = text_param(ctx.params, "focus");
        // the pictures: each drawn page, else the picture given, else the resource's file
        let mut each_input: Vec<(Option<i64>, Inputs)> = Vec::new();
        if let Some(pages) = inputs.get("pages").and_then(Value::as_array) {
            for (k, r) in pages.iter().enumerate().take(max) {
                let page = r["derivative"]["key"]
                    .as_str()
                    .and_then(|k| k.strip_prefix("page="))
                    .and_then(|x| x.parse().ok());
                each_input.push((
                    page.or(Some(k as i64 + 1)),
                    Inputs::from([("image".to_string(), r.clone())]),
                ));
            }
        } else {
            each_input.push((None, inputs.clone()));
        }
        let (system, template) = prompts::resolve(&home(app), prompts::IMAGE_QA, ctx.params);
        let ask = fill(
            &template,
            &[
                ("n", n.to_string()),
                (
                    "focus",
                    if focus.is_empty() {
                        String::new()
                    } else {
                        format!("Focus on: {focus}.")
                    },
                ),
            ],
        );
        let shape = json!({"type": "object", "required": ["pairs"], "properties": {"pairs": {"type": "array", "items": {
            "type": "object", "required": ["question", "answer"], "properties": {"question": {"type": "string"}, "answer": {"type": "string"}}}}}});
        let dir = ctx.work_dir.clone();
        std::fs::create_dir_all(&dir)
            .map_err(|e| StepError::transient(format!("can't make the work folder: {e}")))?;
        let mut model = Model::for_node(app, ctx.params)?;
        let mut out = StepOutputs::default();
        let mut examples = Vec::new();
        let total = each_input.len();
        let step = step_name(&self.spec);
        for (k, (page, inp)) in each_input.into_iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let path = crate::image::picture(&ctx, &inp)?;
            let img = crate::image::first_frame(&ctx, path).await?;
            let bytes = crate::meta::blocking(&ctx, move || jpeg(&img)).await?;
            let sha = fusion_flow::memo::sha256_hex(&bytes);
            let file = dir.join(format!("qa-{k}.jpg"));
            std::fs::write(&file, &bytes)
                .map_err(|e| StepError::transient(format!("can't write the picture: {e}")))?;
            let key = match page {
                Some(p) => format!("page={p}"),
                None => "picture".into(),
            };
            out.derivatives.push(NewDerivative {
                kind: "qa_image".into(),
                key,
                page,
                mime: Some("image/jpeg".into()),
                file: Some(file),
                ..NewDerivative::default()
            });
            use base64::Engine as _;
            let url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            );
            let user = format!(
                "{ask}\nReply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
                serde_json::to_string(&shape).unwrap_or_default()
            );
            let msgs = vec![
                dict([("role", s("system")), ("content", s(system.clone()))]),
                dict([
                    ("role", s("user")),
                    (
                        "content",
                        pycompat::Py::List(vec![
                            dict([
                                ("type", s("image_url")),
                                ("image_url", dict([("url", s(url))])),
                            ]),
                            dict([("type", s("text")), ("text", s(user))]),
                        ]),
                    ),
                ]),
            ];
            let what = format!("{} picture {}/{}", ctx.node, k + 1, total);
            let shape2 = shape.clone();
            let (v, back) = with_model(&ctx, model, move |m| {
                let a = m.chat(&msgs, &what)?;
                llm::json_answer(&a, &shape2).map_err(|why| {
                    StepError::transient(format!(
                        "the model's answer isn't the JSON asked for: {why}"
                    ))
                    .with_kind("bad answer")
                })
            })
            .await?;
            model = back;
            let exec = executor(&model);
            for pair in v["pairs"].as_array().into_iter().flatten().take(n as usize) {
                let q = pair["question"].as_str().unwrap_or("").trim();
                let a = pair["answer"].as_str().unwrap_or("").trim();
                if q.is_empty() || a.is_empty() {
                    continue;
                }
                let (input, mut pii) = masker.mask("input", q);
                let (output, more) = masker.mask("output", a);
                pii.extend(more);
                let mut row = Row::new("image_text", input, output);
                row.data = json!({"image": format!("images/{sha}.jpg"), "page": page});
                row.pii = pii;
                let mut t = Trace::default();
                t.step(&step);
                t.models.insert("image_qa".into(), exec.clone());
                examples.push(Example::new(row, At::default(), t, Some(slug.clone())));
            }
            (ctx.progress)((k + 1) as f64 / total.max(1) as f64);
        }
        out.cost = model.cost();
        out = out.value("model", model.about());
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ text.clean.llm

/// `text.clean.llm`.
pub struct CleanLlm {
    spec: StepSpec,
}

impl CleanLlm {
    pub fn new() -> CleanLlm {
        CleanLlm {
            spec: StepSpec::new("text.clean.llm", 1, Class::Remote)
                .title("Clean text (model)")
                .doc(
                    "A model takes the noise out of a text: page numbers, running headers and footers, navigation \
                     and cookie notices, broken hyphenation, OCR mistakes; broken lines are joined into paragraphs. \
                     Headings, lists, tables and every fact stay. Long texts go in pieces. Tidy text (text.clean) \
                     does the simple part with no model; use this when that isn't enough.",
                )
                .group("take-in/text")
                .role(Role::Derive)
                .input(Port::new("text", PortType::Text).optional().doc("the text (none: the text found in the resource)"))
                .output(Port::new("text", PortType::Text).doc("cleaned"))
                .remote("llm:main")
                .params(params_with_prompts(
                    json!({"piece": {"type": "integer", "minimum": 500, "maximum": 50000, "default": 6000, "title": "Characters per call"}}),
                    &[],
                )),
        }
    }
}
model_step!(CleanLlm);

#[async_trait::async_trait]
impl Step for CleanLlm {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }
    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }
    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, r, true, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let text = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => llm::as_text(v),
            None => llm::resource_text(app, ctx.resource)?.text(),
        };
        if text.trim().is_empty() {
            return Ok(StepOutputs::default().value("text", json!("")));
        }
        let size = int_param(ctx.params, "piece", 6000).clamp(500, 50_000) as usize;
        let pieces = crate::chunk::split(
            &text,
            &crate::chunk::How {
                strategy: "recursive".into(),
                size,
                overlap: 0,
                min: 0,
                ..Default::default()
            },
        );
        let (system, template) = prompts::resolve(&home(app), prompts::CLEAN, ctx.params);
        let mut model = Model::for_node(app, ctx.params)?;
        let mut done: Vec<String> = Vec::new();
        let total = pieces.len();
        for (k, p) in pieces.iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let msgs = vec![
                dict([("role", s("system")), ("content", s(system.clone()))]),
                dict([
                    ("role", s("user")),
                    (
                        "content",
                        s(fill(
                            &template,
                            &[("text", crate::chunk::text_of(&text, p))],
                        )),
                    ),
                ]),
            ];
            let what = format!("{} piece {}/{}", ctx.node, k + 1, total);
            let (a, back) = with_model(&ctx, model, move |m| m.chat(&msgs, &what)).await?;
            model = back;
            done.push(a);
            (ctx.progress)((k + 1) as f64 / total.max(1) as f64);
        }
        let mut out = StepOutputs::default().value("text", json!(done.join("\n\n")));
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ /api/labels

pub const ROUTES: [&str; 3] = [
    "GET /api/labels",
    "GET /api/labels/{dataset}",
    "PUT /api/labels/{dataset}",
];

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// A route of these, answered; None for any other.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let h = fusion_reads::api::home(api);
    let ok = |v: Value| Reply::ok(fusion_resources::model::py_of_json(&v));
    Some((|| match route {
        "GET /api/labels" => {
            let mut list = Vec::new();
            if let Ok(rd) = std::fs::read_dir(h.join("labels")) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if let Some(slug) = name.strip_suffix(".json") {
                        let t = load_tree(&h, slug);
                        list.push(json!({"dataset": slug, "labels": t.len(),
                                             "children": t.iter().map(|(_, c)| c.len()).sum::<usize>()}));
                    }
                }
            }
            list.sort_by(|a, b| a["dataset"].as_str().cmp(&b["dataset"].as_str()));
            Ok(ok(json!({"trees": list})))
        }
        "GET /api/labels/{dataset}" => {
            let slug = req.param("dataset");
            Ok(ok(
                json!({"dataset": slug, "labels": tree_json(&load_tree(&h, slug))}),
            ))
        }
        _ => {
            let slug = req.param("dataset").to_string();
            if !store::slug_ok(&slug) {
                return Err(value_error(
                    "a dataset's name: lower-case letters, digits, - and _",
                ));
            }
            let b: Value = serde_json::from_slice(&req.body)
                .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?;
            let t = tree_of(&b["labels"]);
            if t.len() > 500 {
                return Err(value_error("at most 500 top-level labels"));
            }
            let _l = TREES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            save_tree(&h, &slug, &t).map_err(value_error)?;
            Ok(ok(json!({"dataset": slug, "labels": tree_json(&t)})))
        }
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_rows_hold_up() {
        let all: Vec<String> = EVAL_TYPES.iter().map(|t| t.to_string()).collect();
        let tf = eval_row(
            &json!({"type": "true_false", "question": "Rust has a GC.", "answer": "False"}),
            &all,
        );
        assert_eq!(tf.map(|r| r.1), Some("false".into()));
        let sc = eval_row(&json!({"type": "single_choice", "question": "Pick", "choices": ["a", "b", "c", "d"], "answer": "C. c"}), &all)
            .map(|r| (r.0, r.1));
        assert_eq!(sc.as_ref().map(|r| r.1.as_str()), Some("C"));
        assert!(sc.is_some_and(
            |r| r.0.contains("\nA. a\nB. b") && r.0.ends_with("letter of the right choice.")
        ));
        let mc = eval_row(
            &json!({"type": "multiple_choice", "question": "Pick", "choices": ["a", "b", "c", "d"], "answer": ["D", "B"]}),
            &all,
        );
        assert_eq!(mc.map(|r| r.1), Some("B, D".into()));
        // a letter past the choices, too few choices, a kind not asked for: left out
        assert!(eval_row(&json!({"type": "single_choice", "question": "x", "choices": ["a", "b", "c"], "answer": "E"}), &all).is_none());
        assert!(
            eval_row(
                &json!({"type": "single_choice", "question": "x", "choices": ["a"], "answer": "A"}),
                &all
            )
            .is_none()
        );
        assert!(
            eval_row(
                &json!({"type": "open", "question": "x", "answer": "y"}),
                &["short_answer".to_string()]
            )
            .is_none()
        );
    }

    #[test]
    fn trees_merge_and_labels_match() {
        let old = tree_of(&json!([{"label": "Install", "children": ["Linux"]}]));
        let new = tree_of(
            &json!({"labels": [{"label": "install", "children": ["linux", "macOS"]}, {"label": "Use", "children": []}]}),
        );
        let m = merge(&old, &new, 10, 10);
        assert_eq!(
            m,
            vec![
                (
                    "Install".to_string(),
                    vec!["Linux".to_string(), "macOS".to_string()]
                ),
                ("Use".to_string(), vec![])
            ]
        );
        let paths = label_paths(&m);
        assert_eq!(paths, vec!["Install › Linux", "Install › macOS", "Use"]);
        assert_eq!(
            match_label(&paths, "install > macos").as_deref(),
            Some("Install › macOS")
        );
        assert_eq!(
            match_label(&paths, "Linux").as_deref(),
            Some("Install › Linux")
        );
        assert_eq!(match_label(&paths, "Windows"), None);
        // caps hold for new labels, never drop old ones
        let capped = merge(&m, &tree_of(&json!([{"label": "More"}])), 1, 10);
        assert_eq!(capped.len(), 2);
    }

    #[test]
    fn conversations_alternate() {
        let v = json!({"messages": [
            {"role": "assistant", "content": "hi"}, {"role": "user", "content": "q1"}, {"role": "assistant", "content": "a1"},
            {"role": "user", "content": ""}, {"role": "user", "content": "q2"}, {"role": "system", "content": "x"},
            {"role": "assistant", "content": "a2"}, {"role": "user", "content": "dangling"}]});
        let c = conversation(&v);
        assert_eq!(
            c.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["q1", "a1", "q2", "a2"]
        );
        let pairs = ga_pairs(
            &json!({"pairs": [{"genre": "FAQ", "audience": "beginner"}, {"genre": "faq", "audience": "Beginner"}, {"genre": "", "audience": "x"}, {"genre": "Exam", "audience": "student"}]}),
            5,
        );
        assert_eq!(pairs.len(), 2);
    }
}
