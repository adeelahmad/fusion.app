//! The dataset steps (plan P8; research/fusion-plan-2026-12-02.md §4 and §12; ADR-028, ADR-030): a recording's lines
//! picked by who said them, kept to topics, cut into passages, masked, made into question-and-answer pairs by a model,
//! scored by a model against a rubric, filtered, split by recording, reviewed by the owner, frozen and exported. The
//! work itself is fusion-datasets'; these are its nodes.
//!
//! | step | in | out | lane | memo |
//! |---|---|---|---|---|
//! | `data.select` | the recording | `selection` | cpu | off (reads the catalogue as it is) |
//! | `data.topics` | `selection` | `selection` (only when on topic) | cpu, or the model's | on |
//! | `data.window` | `selection` | `passages` | cpu | off |
//! | `data.mask` | `passages` | `passages` (masked) | cpu | off (the graph's names and the key change) |
//! | `data.pairs.llm` | `passages` (masked only) | `examples`, `model` | the model's | on |
//! | `data.judge` | `examples` | `examples` (scored), `model` | the model's | on |
//! | `data.filter` | `examples` | `examples`, `dropped` | cpu | on |
//! | `data.split` | `examples` | `examples`, `version` | cpu | off (puts the rows in the dataset's draft) |
//! | `data.review` | `examples` | `examples` (kept), `version` | cpu, a gate | off |
//! | `data.version` | `examples` | `version` (frozen) | cpu | off (waits for the owner to freeze) |
//! | `data.export.jsonl` | `version` | `file` | io | off (writes files) |
//!
//! Where the plan leaves a gap (noted in rust/HANDOFF.md): topics are tagged by `data.topics` (keywords from the
//! ontology, or a model); rows go into the dataset at `data.split` (waiting for review), since the engine's review gate
//! holds an item before it runs and the owner's review queue reads the dataset's rows; `data.version` blocks until the
//! owner freezes the version (the engine has no once-per-run step: the API wakes it when the version is frozen).

use std::collections::BTreeMap;
use std::sync::Arc;

use fusion_datasets::keys;
use fusion_datasets::mask::{How, Masker, PiiType};
use fusion_datasets::rows::{
    Example, Passage, Row, Selection, TopicHit, examples_of, examples_value, passages_of, to_value,
};
use fusion_datasets::{export, shape, source, store};
use fusion_flow::step::{
    Class, Inputs, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, Predicate, ResourceView, StepError};
use fusion_reads::py::{dict, s};
use pycompat::{Dict, Py};
use serde_json::{Map, Value, json};

use crate::llm::{self, Model, extra_for, json_answer, py_failure, server_of, with_model};
use crate::{App, app_of};

/// The dataset steps.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Select::new()),
        Arc::new(Topics::new()),
        Arc::new(Window::new()),
        Arc::new(Mask::new()),
        Arc::new(Pairs::new()),
        Arc::new(Judge::new()),
        Arc::new(Filter::new()),
        Arc::new(Split::new()),
        Arc::new(Review::new()),
        Arc::new(Version::new()),
        Arc::new(ExportJsonl::new()),
    ]
}

fn no_app() -> StepError {
    StepError::blocked("app", "this step runs inside the app").with_kind("no app")
}

pub(crate) fn app<'a>(ctx: &'a StepCtx<'_>) -> Result<&'a App, StepError> {
    app_of(ctx.env).ok_or_else(no_app)
}

pub(crate) fn bad_input(e: String) -> StepError {
    StepError::permanent(e).with_kind("input")
}

pub(crate) fn text_param(params: &Value, k: &str) -> String {
    params
        .get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

pub(crate) fn int_param(params: &Value, k: &str, default: i64) -> i64 {
    params.get(k).and_then(Value::as_i64).unwrap_or(default)
}

fn strings(params: &Value, k: &str) -> Vec<String> {
    params
        .get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// A params schema: the step's own properties, and the model's when it calls one.
pub(crate) fn schema(own: Value, required: &[&str], with_model: bool) -> Value {
    let mut props = own.as_object().cloned().unwrap_or_default();
    if with_model {
        for (k, v) in llm::model_params() {
            props.insert(k, v);
        }
    }
    json!({"type": "object", "required": required, "properties": props})
}

const DATASET_PARAM: &str = "Which dataset (its name in addresses: lower-case letters, digits, - and _). Empty: the one \
the examples coming in name (data.mask names it).";

pub(crate) fn dataset_param() -> Value {
    json!({"type": "string", "default": "", "title": "Dataset", "description": DATASET_PARAM})
}

/// The dataset a step works on: its param, else the one the examples name.
pub(crate) fn dataset_of(params: &Value, examples: &[Example]) -> Result<String, StepError> {
    let given = text_param(params, "dataset");
    let slug = if given.is_empty() {
        examples
            .iter()
            .find_map(|e| e.dataset.clone())
            .unwrap_or_default()
    } else {
        given
    };
    if slug.is_empty() {
        return Err(StepError::permanent(
            "no dataset named: set the step's dataset, or put data.mask (which names it) before it",
        )
        .with_kind("no dataset"));
    }
    if !store::slug_ok(&slug) {
        return Err(StepError::permanent(format!(
            "'{slug}' can't be a dataset's name: use lower-case letters, digits, - and _"
        ))
        .with_kind("dataset name"));
    }
    Ok(slug)
}

fn message(role: &str, content: String) -> Py {
    dict([("role", s(role)), ("content", s(content))])
}

/// The masker for a dataset: the graph's names and the owner's rules as they are now, the dataset's key.
pub(crate) fn masker_for(app: &App, slug: &str) -> Result<Masker, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let cfg = app.api.cfg().map_err(|e| py_failure(&e))?;
    let owner = source::owner_names(&cfg);
    let (names, rules, problems) = source::names(&st, &owner).map_err(|e| py_failure(&e))?;
    for p in problems {
        fusion_reads::logs::warning(&format!("datasets: {p} (left out)"));
    }
    let home = fusion_reads::api::home(&app.api);
    let key = keys::install_key(&home)
        .map_err(|e| StepError::blocked("dataset-key", e).with_kind("dataset key"))?;
    Ok(Masker::new(names, rules, key.dataset(slug)))
}

/// One model call whose answer must be JSON of a shape: one more turn to mend it, then the item fails.
pub(crate) fn ask_json(
    model: &mut Model,
    system: String,
    user: String,
    shape: &Value,
    what: &str,
) -> Result<Value, StepError> {
    let user = format!(
        "{user}\n\nReply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
        serde_json::to_string(shape).unwrap_or_default()
    );
    let mut messages = vec![message("system", system), message("user", user)];
    let answer = model.chat(&messages, what)?;
    match json_answer(&answer, shape) {
        Ok(v) => Ok(v),
        Err(why) => {
            messages.push(message("assistant", answer));
            messages.push(message(
                "user",
                format!("That reply doesn't work: {why}. Reply again with only the JSON value, nothing else."),
            ));
            let again = model.chat(&messages, what)?;
            json_answer(&again, shape).map_err(|why| {
                StepError::permanent(format!(
                    "the model's answer isn't the JSON asked for, twice: {why}"
                ))
                .with_kind("json shape")
                .with_detail(again.chars().take(2000).collect::<String>())
            })
        }
    }
}

fn fill(template: &str, values: &[(&str, String)]) -> Result<String, StepError> {
    let mut d = Dict::new();
    for (k, v) in values {
        d.insert(s(*k), s(v.clone()));
    }
    fusion_reads::ai::fill(template, &d).map_err(|e| py_failure(&e))
}

pub(crate) fn step_name(spec: &StepSpec) -> String {
    format!("{}@{}", spec.kind, spec.version)
}

// ------------------------------------------------------------------------------------------------ data.select

/// `data.select`: a recording's lines with who said each, the owner's marked `me` (their voices: the names in
/// Settings › Graph › Your own names, or the node's own list); recordings where the owner says too little are left out.
pub struct Select {
    spec: StepSpec,
}

impl Select {
    fn new() -> Select {
        Select {
            spec: StepSpec::new("data.select", 1, Class::Cpu)
                .title("Your voice")
                .doc(
                    "A recording's transcript, each line marked with who said it as a role: `me` for your own voices \
                     (the voices named with your names in Settings › Graph › Your own names, or the names listed here), \
                     `other 1`, `other 2`... for the rest, never by name. Until Fusion knows which voice is yours, every \
                     speaker's lines count as yours (the item's trace says so). Recordings where you say fewer lines \
                     than the least asked go no further.",
                )
                .group("datasets/select")
                .role(Role::Dataset)
                .input(Port::new("resource", PortType::Resource).doc("the recording"))
                .output(Port::new("selection", PortType::Selection).doc("its lines, by role"))
                .accepts(Predicate::Kind {
                    any: vec!["audio".into(), "video".into()],
                })
                .memo(false)
                .params(schema(
                    json!({
                        "speaker": {"type": "string", "enum": ["me", "anyone"], "default": "me", "title": "Whose lines",
                                    "description": "me: recordings where your voice speaks, your lines marked; anyone: every recording."},
                        "voices": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Your voices",
                                   "description": "The names of the voices that are you (empty: Settings › Graph › Your own names)."},
                        "min_lines": {"type": "integer", "minimum": 1, "default": 3, "title": "Your lines at least"}
                    }),
                    &[],
                    false,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Select {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let Some(media) = ctx.resource.media_id else {
            return Ok(StepOutputs::default());
        };
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let anyone = text_param(ctx.params, "speaker") == "anyone";
        let mut names = strings(ctx.params, "voices");
        if names.is_empty() {
            names = source::owner_names(&*app.api.cfg().map_err(|e| py_failure(&e))?);
        }
        // Until Fusion knows which voice is yours (no own names, or no voice named with them), every speaker's lines
        // count as yours, so a first run makes rows instead of stopping; the item's trace says so and how to narrow it.
        let mut everyone = None;
        let voices = if anyone {
            Vec::new()
        } else {
            let v = if names.is_empty() {
                Vec::new()
            } else {
                source::owner_voices(&st, &names).map_err(|e| py_failure(&e))?
            };
            if v.is_empty() {
                everyone = Some(if names.is_empty() {
                    "Fusion doesn't know which voice is yours yet, so every speaker's lines were used. To use only \
                     yours, put your name in Settings › Graph › Your own names and name your voice the same on the \
                     People page"
                        .to_string()
                } else {
                    format!(
                        "no voice is named {}, so every speaker's lines were used. To use only yours, name your own \
                         voice so on the People page (or list your voices' names in this step)",
                        names.join(" or ")
                    )
                });
            }
            v
        };
        let mut sel = source::lines(&st, media, &voices).map_err(|e| py_failure(&e))?;
        if let Some(why) = &everyone {
            sel = every_line_mine(sel);
            ctx.log("warn", why, json!({"kind": "no owner voice"}));
        }
        let least = int_param(ctx.params, "min_lines", 3).max(1) as usize;
        let enough = if anyone {
            sel.lines.len() >= least
        } else {
            sel.me_lines >= least
        };
        if !enough {
            return Ok(StepOutputs::default());
        }
        Ok(StepOutputs::default().value("selection", to_value(&sel)))
    }
}

/// A selection with every line marked `me`: used while the owner's voice isn't known.
fn every_line_mine(mut sel: Selection) -> Selection {
    for l in &mut sel.lines {
        l.who = "me".to_string();
    }
    sel.me_lines = sel.lines.len();
    sel.others = 0;
    sel
}

// ------------------------------------------------------------------------------------------------ data.topics

/// The keywords that count for each topic asked for: the ontology's (the owner's), else the step's own (and then the
/// topic is proposed to the ontology, for the owner to accept or change).
fn topic_words(
    app: &App,
    wanted: &[String],
    fallback: &[String],
    by: &str,
) -> Result<Vec<(String, String, Vec<String>)>, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let known = source::topics(&st).map_err(|e| py_failure(&e))?;
    let mut out = Vec::new();
    for w in wanted {
        let found = known.iter().find(|t| {
            t.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(w))
        });
        let (definition, mut words) = match found {
            Some(t) => (
                t.get("definition")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                source::keywords_of(t.get("keywords")),
            ),
            None => {
                source::propose_topic(&st, w, "", fallback, by).map_err(|e| py_failure(&e))?;
                (String::new(), Vec::new())
            }
        };
        if words.is_empty() {
            words = fallback.to_vec();
        }
        out.push((w.clone(), definition, words));
    }
    Ok(out)
}

/// `data.topics`: keeps a selection when it's about one of the topics asked for: by the topics' keywords (the
/// ontology's), or by asking a model; it passes the selection on with the topics found.
pub struct Topics {
    spec: StepSpec,
}

impl Topics {
    fn new() -> Topics {
        Topics {
            spec: StepSpec::new("data.topics", 1, Class::Cpu)
                .title("Keep to topics")
                .doc(
                    "Goes on only with recordings about one of the topics named (the ontology's: Datasets › Topics). \
                     By keywords: the topic's own keywords counted in the lines (a topic the ontology hasn't got is \
                     proposed to it with this step's keywords); or by a model, given the topics' definitions.",
                )
                .group("datasets/topics")
                .role(Role::Dataset)
                .input(Port::new("selection", PortType::Selection))
                .output(Port::new("selection", PortType::Selection).doc("the same lines, with the topics found"))
                .params(schema(
                    json!({
                        "topics": {"type": "array", "items": {"type": "string", "minLength": 1}, "minItems": 1,
                                   "title": "Topics", "description": "Their names in the ontology."},
                        "keywords": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Keywords",
                                     "description": "For a topic the ontology has no keywords for."},
                        "min_hits": {"type": "integer", "minimum": 1, "default": 3, "title": "Keyword hits at least"},
                        "on": {"type": "string", "enum": ["all", "me"], "default": "all", "title": "Count in",
                               "description": "all: every line; me: only yours."},
                        "by": {"type": "string", "enum": ["keywords", "model"], "default": "keywords", "title": "Decided by"},
                        "min_confidence": {"type": "integer", "minimum": 0, "maximum": 100, "default": 60,
                                           "title": "Model's confidence at least"}
                    }),
                    &["topics"],
                    true,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Topics {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        if text_param(params, "by") == "model" {
            format!("remote:{}", server_of(params))
        } else {
            self.spec.lane()
        }
    }

    fn memo_extra(
        &self,
        params: &Value,
        r: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let app = app_of(env)?;
        let st = app.api.store().ok()?;
        let wanted: Vec<String> = strings(params, "topics")
            .iter()
            .map(|t| t.to_lowercase())
            .collect();
        let topics: Vec<Value> = source::topics(&st)
            .ok()?
            .into_iter()
            .filter(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| wanted.contains(&n.to_lowercase()))
            })
            .map(|mut t| {
                t.remove("id");
                Value::Object(t)
            })
            .collect();
        let mut extra = Map::new();
        extra.insert(
            "ontology".into(),
            json!(fusion_flow::memo::sha256_hex(
                fusion_flow::memo::canonical(&json!(topics)).as_bytes()
            )),
        );
        if text_param(params, "by") == "model" {
            extra.insert(
                "model".into(),
                extra_for(params, r, false, env).unwrap_or(Value::Null),
            );
        }
        Some(Value::Object(extra))
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let mut sel: Selection =
            serde_json::from_value(inputs.get("selection").cloned().unwrap_or(Value::Null))
                .map_err(|e| bad_input(format!("not a selection: {e}")))?;
        let wanted = strings(ctx.params, "topics");
        if wanted.is_empty() {
            return Err(
                StepError::permanent("no topics named: list them in the step")
                    .with_kind("no topics"),
            );
        }
        let words = topic_words(
            app,
            &wanted,
            &strings(ctx.params, "keywords"),
            &format!("flow run {}", ctx.run),
        )?;
        let only_me = text_param(ctx.params, "on") == "me";
        let text: String = sel
            .lines
            .iter()
            .filter(|l| !only_me || l.is_me())
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mut hits = Vec::new();
        let mut out = StepOutputs::default();
        if text_param(ctx.params, "by") == "model" {
            let mut model = Model::for_bulk(app, ctx.params, "labels")?;
            let budget = model.budget().max(2000) as usize;
            let sample: String = text.chars().take(budget.saturating_sub(1500)).collect();
            let listed: Vec<String> = words
                .iter()
                .map(|(n, d, k)| {
                    format!(
                        "- {n}: {}{}",
                        if d.is_empty() { "" } else { d },
                        if k.is_empty() {
                            String::new()
                        } else {
                            format!(" (words like {})", k.join(", "))
                        }
                    )
                })
                .collect();
            let shape = json!({"type": "object", "required": ["topics"], "properties": {"topics": {"type": "array",
                "items": {"type": "object", "required": ["name", "fits", "confidence"], "properties": {
                    "name": {"type": "string"}, "fits": {"type": "boolean"},
                    "confidence": {"type": "integer", "minimum": 0, "maximum": 100}}}}}});
            let system = model.system("", false)?;
            let user = format!(
                "Which of these topics is this conversation about?\n{}\n\nConversation:\n{sample}",
                listed.join("\n")
            );
            let what = format!("{} (data.topics)", ctx.node);
            let (answer, back) = with_model(&ctx, model, move |m| {
                ask_json(m, system, user, &shape, &what)
            })
            .await?;
            let least = int_param(ctx.params, "min_confidence", 60);
            for t in answer["topics"].as_array().into_iter().flatten() {
                let name = t["name"].as_str().unwrap_or("");
                let conf = t["confidence"].as_i64().unwrap_or(0);
                if let Some((n, _, _)) = words.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name))
                    && t["fits"].as_bool() == Some(true)
                    && conf >= least
                {
                    hits.push(TopicHit {
                        name: n.clone(),
                        score: conf,
                        by: "model".into(),
                    });
                }
            }
            out.cost = back.cost();
        } else {
            let least = int_param(ctx.params, "min_hits", 3).max(1);
            for (name, _, kw) in &words {
                let n = shape::keyword_hits(&text, kw);
                if n >= least {
                    hits.push(TopicHit {
                        name: name.clone(),
                        score: n,
                        by: "keywords".into(),
                    });
                }
            }
        }
        if hits.is_empty() {
            return Ok(out);
        }
        sel.topics = hits;
        out.values.insert("selection".into(), to_value(&sel));
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.window

/// `data.window`: passages around what the owner said (shape::windows).
pub struct Window {
    spec: StepSpec,
}

impl Window {
    fn new() -> Window {
        Window {
            spec: StepSpec::new("data.window", 1, Class::Cpu)
                .title("Cut into passages")
                .doc(
                    "Passages around what you said: a few of your lines with the others' between them, and the \
                     others' lines just before (what you were answering). A long silence starts a new passage; a \
                     passage where you say too little is left out. Lines are written `Me:` and `Other 1:`, never by name.",
                )
                .group("datasets/window")
                .role(Role::Dataset)
                .input(Port::new("selection", PortType::Selection))
                .output(Port::new("passages", PortType::Passages))
                .memo(false)
                .params(schema(
                    json!({
                        "lines": {"type": "integer", "minimum": 1, "maximum": 50, "default": 6, "title": "Your lines per passage"},
                        "context": {"type": "integer", "minimum": 0, "maximum": 10, "default": 2, "title": "Others' lines before"},
                        "max_chars": {"type": "integer", "minimum": 200, "default": 1600, "title": "Characters at most"},
                        "min_me_chars": {"type": "integer", "minimum": 1, "default": 60, "title": "Your characters at least"},
                        "gap_s": {"type": "number", "minimum": 1, "default": 60, "title": "A silence this long starts a new passage (s)"}
                    }),
                    &[],
                    false,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Window {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let sel: Selection =
            serde_json::from_value(inputs.get("selection").cloned().unwrap_or(Value::Null))
                .map_err(|e| bad_input(format!("not a selection: {e}")))?;
        let p = shape::WindowParams {
            lines: int_param(ctx.params, "lines", 6).max(1) as usize,
            context: int_param(ctx.params, "context", 2).max(0) as usize,
            max_chars: int_param(ctx.params, "max_chars", 1600).max(200) as usize,
            min_me_chars: int_param(ctx.params, "min_me_chars", 60).max(1) as usize,
            gap_s: ctx
                .params
                .get("gap_s")
                .and_then(Value::as_f64)
                .unwrap_or(60.0),
        };
        let mut passages = shape::windows(&sel, &p);
        if passages.is_empty() {
            return Ok(StepOutputs::default());
        }
        let topics: Vec<String> = sel.topics.iter().map(|t| t.name.clone()).collect();
        for ps in &mut passages {
            ps.topics = topics.clone();
            ps.steps.push(step_name(&self.spec));
        }
        Ok(StepOutputs::default().value("passages", to_value(&passages)))
    }
}

// ------------------------------------------------------------------------------------------------ data.mask

/// `data.mask`: PII masked in each passage (fusion-datasets' mask): the dataset's pseudonyms, nothing original kept.
pub struct Mask {
    spec: StepSpec,
}

impl Mask {
    fn new() -> Mask {
        let mut how = Map::new();
        for t in PiiType::BUILT_IN {
            how.insert(
                t.into(),
                json!({"type": "string", "enum": ["pseudonym", "redact", "keep"], "title": t}),
            );
        }
        Mask {
            spec: StepSpec::new("data.mask", 1, Class::Cpu)
                .title("Mask personal details")
                .doc(
                    "Masks what identifies people in each passage: the names the knowledge graph knows (people, places, \
                     organisations, their other names, voices, your own names), e-mail addresses, phone numbers, card \
                     numbers, IBANs, TFNs and ABNs, passwords and tokens in links, street addresses, and your own \
                     rules. Names, e-mail addresses and phone numbers get pseudonyms ([PERSON_3f2a9c]: the same name \
                     always the same one in a dataset, made with a key kept in Fusion's home); the rest is redacted \
                     ([CARD]). Only the masks and where they are are kept, never what they hid.",
                )
                .group("datasets/mask")
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages))
                .output(Port::new("passages", PortType::Passages).doc("masked"))
                .memo(false)
                .params(schema(
                    json!({
                        "dataset": {"type": "string", "minLength": 1, "title": "Dataset",
                                    "description": "The dataset these passages are for (its pseudonyms are its own)."},
                        "how": {"type": "object", "default": {}, "properties": how, "title": "How each kind is masked",
                                "description": "pseudonym, redact or keep, by kind; left out: names, e-mail and phone get pseudonyms, the rest is redacted."}
                    }),
                    &["dataset"],
                    false,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Mask {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let slug = dataset_of(ctx.params, &[])?;
        let mut passages =
            passages_of(inputs.get("passages").unwrap_or(&Value::Null)).map_err(bad_input)?;
        let mut m = masker_for(app, &slug)?;
        if let Some(how) = ctx.params.get("how").and_then(Value::as_object) {
            for (k, v) in how {
                if let Some(h) = v.as_str().and_then(How::parse) {
                    m.set_how(k, h);
                }
            }
        }
        for p in &mut passages {
            let (text, spans) = m.mask("data.context", &p.text);
            p.text = text;
            p.pii = spans;
            p.masked = true;
            p.dataset = Some(slug.clone());
            p.steps.push(step_name(&self.spec));
        }
        Ok(StepOutputs::default().value("passages", to_value(&passages)))
    }
}

// ------------------------------------------------------------------------------------------------ data.pairs.llm

const PAIRS_SYSTEM: &str = "You write training data from conversations. Work only from the passage you're given: \
never add names, numbers, places or facts that aren't in it. Keep every placeholder in square brackets (like \
[PERSON_3f2a9c] or [CARD]) exactly as it is. Write in {output_language}.";

const PAIRS_PROMPT: &str = "Below is part of a conversation. The lines marked \"Me\" are the person this dataset is for; \
the others are marked \"Other 1\", \"Other 2\".\nWrite up to {n} question-and-answer pairs about the work and \
technology in it. Each question is one someone might ask him; each answer is what \"Me\" said, or would say from what's \
here, in his own words as far as possible. Leave out small talk. Write no pairs if there's nothing worth asking.\n\n\
Passage:\n{passage}";

/// `data.pairs.llm`: question-and-answer pairs from each masked passage, by a model; what it writes is masked again
/// (a model can bring a name back), and each pair keeps the passage it came from.
pub struct Pairs {
    spec: StepSpec,
}

impl Pairs {
    fn new() -> Pairs {
        Pairs {
            spec: StepSpec::new("data.pairs.llm", 1, Class::Remote)
                .title("Questions and answers (model)")
                .doc(
                    "A model writes question-and-answer pairs from each passage, the answers in your words. It is only \
                     given masked passages (data.mask first: unmasked ones are refused), and what it writes is masked \
                     again. Each pair keeps its passage (masked) as context, its topics, and what made it.",
                )
                .group("datasets/pairs")
                .role(Role::Dataset)
                .input(Port::new("passages", PortType::Passages).doc("masked passages"))
                .output(Port::new("examples", PortType::Examples))
                .output(Port::new("model", PortType::Json).doc("how they were made: endpoint, model, tokens"))
                .remote("llm:main")
                .params(schema(
                    json!({
                        "per_passage": {"type": "integer", "minimum": 1, "maximum": 10, "default": 3, "title": "Pairs per passage at most"},
                        "prompt": {"type": "string", "default": PAIRS_PROMPT, "title": "Prompt",
                                   "description": "{passage} is the passage, {n} how many pairs at most, {topics} its topics."},
                        "system": {"type": "string", "default": PAIRS_SYSTEM, "title": "System"},
                        "keep_context": {"type": "boolean", "default": true, "title": "Keep the passage with each pair"}
                    }),
                    &[],
                    true,
                )),
        }
    }
}

/// A pair as the model wrote it.
fn pairs_shape(n: i64) -> Value {
    json!({"type": "object", "required": ["pairs"], "properties": {"pairs": {"type": "array", "maxItems": n.max(1) + 2,
        "items": {"type": "object", "required": ["question", "answer"],
                  "properties": {"question": {"type": "string"}, "answer": {"type": "string"}}}}}})
}

#[async_trait::async_trait]
impl Step for Pairs {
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
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, r, false, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let passages =
            passages_of(inputs.get("passages").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if let Some(p) = passages.iter().find(|p| !p.masked || p.dataset.is_none()) {
            return Err(StepError::permanent(format!(
                "passage {} isn't masked: put data.mask before data.pairs.llm (a model is never sent an unmasked passage)",
                p.n + 1
            ))
            .with_kind("not masked"));
        }
        if passages.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = passages
            .iter()
            .find_map(|p| p.dataset.clone())
            .unwrap_or_default();
        let masker = Arc::new(masker_for(app, &slug)?);
        let mut model = Model::for_node(app, ctx.params)?;
        let n = int_param(ctx.params, "per_passage", 3).clamp(1, 10);
        let template = match text_param(ctx.params, "prompt") {
            t if t.is_empty() => PAIRS_PROMPT.to_string(),
            t => t,
        };
        let system_t = match text_param(ctx.params, "system") {
            t if t.is_empty() => PAIRS_SYSTEM.to_string(),
            t => t,
        };
        let system = fill(
            &system_t,
            &[("output_language", model.choice.language.clone())],
        )?;
        let keep_context = ctx
            .params
            .get("keep_context")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let sig = fusion_flow::memo::sha256_hex(
            passages
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("\u{1f}")
                .as_bytes(),
        );
        // the passages done before (a pause, a stop, a retry)
        let mut done: Vec<Vec<(String, String)>> = ctx
            .checkpoint
            .load()
            .filter(|c| c["sig"] == json!(sig))
            .and_then(|c| serde_json::from_value(c["done"].clone()).ok())
            .unwrap_or_default();
        done.truncate(passages.len());
        let shape = pairs_shape(n);
        for (k, p) in passages.iter().enumerate().skip(done.len()) {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let user = fill(
                &template,
                &[
                    ("passage", p.text.clone()),
                    ("n", n.to_string()),
                    ("topics", p.topics.join(", ")),
                ],
            )?;
            let what = format!("{} passage {}/{}", ctx.node, k + 1, passages.len());
            let (sys, shape2) = (system.clone(), shape.clone());
            let (answer, back) =
                with_model(&ctx, model, move |m| ask_json(m, sys, user, &shape2, &what)).await?;
            model = back;
            let pairs: Vec<(String, String)> = answer["pairs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    let q = x["question"].as_str()?.trim().to_string();
                    let a = x["answer"].as_str()?.trim().to_string();
                    (!q.is_empty() && !a.is_empty()).then_some((q, a))
                })
                .take(n as usize)
                .collect();
            done.push(pairs);
            ctx.checkpoint.save(&json!({"sig": sig, "done": done}))?;
            (ctx.progress)((k + 1) as f64 / passages.len() as f64);
        }
        let about = model.about();
        let executor = about["executor"].as_str().unwrap_or("llm").to_string();
        let mut examples = Vec::new();
        for (p, pairs) in passages.iter().zip(&done) {
            for (q, a) in pairs {
                let (input, mut pii) = masker.mask("input", q);
                let (output, more) = masker.mask("output", a);
                pii.extend(more);
                if keep_context {
                    pii.extend(p.pii.iter().cloned());
                }
                let mut row = Row::new("pair", input, output);
                let mut data = Map::new();
                if keep_context {
                    data.insert("context".into(), json!(p.text));
                }
                if !p.topics.is_empty() {
                    data.insert("topics".into(), json!(p.topics));
                }
                row.data = Value::Object(data);
                row.pii = pii;
                let mut trace = fusion_datasets::rows::Trace::default();
                for st in &p.steps {
                    trace.step(st);
                }
                trace.step(&step_name(&self.spec));
                trace.models.insert("pairs".into(), executor.clone());
                examples.push(Example::new(row, p.at(), trace, p.dataset.clone()));
            }
        }
        let mut out = StepOutputs::default().value("model", about);
        out.cost = model.cost();
        if !examples.is_empty() {
            out.values
                .insert("examples".into(), examples_value(&examples));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.judge

const RUBRIC: &str = "Score each question-and-answer pair against the passage it was made from, 0 to 5:\n\
- grounded: the answer says only what the passage supports (5: all of it; 0: made up);\n\
- useful: someone would ask this, and the answer helps (5: very; 0: not at all);\n\
- on_topic: it's about {topics} (5: squarely; 0: not at all).";

/// `data.judge`: a model scores each pair against a rubric (grounded, useful, on topic), from the passage it was made
/// from; the scores go into the row (`data.judge`), the overall one as a percentage.
pub struct Judge {
    spec: StepSpec,
}

impl Judge {
    fn new() -> Judge {
        Judge {
            spec: StepSpec::new("data.judge", 1, Class::Remote)
                .title("Score pairs (model)")
                .doc(
                    "A model scores each pair against the passage it came from, 0 to 5 for grounded, useful and on \
                     topic (the rubric can be changed). The scores and an overall percentage (grounded counted twice) \
                     go into the row, for data.filter.",
                )
                .group("datasets/judge")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .input(Port::new("passages", PortType::Passages).optional().doc("the passages, when the pairs don't carry theirs"))
                .output(Port::new("examples", PortType::Examples).doc("scored"))
                .output(Port::new("model", PortType::Json))
                .remote("llm:main")
                .params(schema(
                    json!({
                        "rubric": {"type": "string", "default": RUBRIC, "title": "Rubric",
                                   "description": "How to score; {topics} is the pairs' topics. The answer's shape stays grounded, useful, on_topic."},
                        "system": {"type": "string", "default": "", "title": "System"}
                    }),
                    &[],
                    true,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Judge {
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
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, r, false, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let mut examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if examples.is_empty() {
            return Ok(StepOutputs::default());
        }
        let passages: Vec<Passage> =
            passages_of(inputs.get("passages").unwrap_or(&Value::Null)).map_err(bad_input)?;
        let mut model = Model::for_bulk(app, ctx.params, "rank")?;
        let rubric = match text_param(ctx.params, "rubric") {
            t if t.is_empty() => RUBRIC.to_string(),
            t => t,
        };
        let system = model.system(&text_param(ctx.params, "system"), false)?;
        // the pairs by the passage they came from, in order
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (k, e) in examples.iter().enumerate() {
            groups
                .entry(e.at.passage.unwrap_or(usize::MAX))
                .or_default()
                .push(k);
        }
        let groups: Vec<Vec<usize>> = groups.into_values().collect();
        let sig = fusion_flow::memo::sha256_hex(
            examples
                .iter()
                .map(|e| e.digest.as_str())
                .collect::<Vec<_>>()
                .join(",")
                .as_bytes(),
        );
        let mut scored: Vec<Vec<[i64; 3]>> = ctx
            .checkpoint
            .load()
            .filter(|c| c["sig"] == json!(sig))
            .and_then(|c| serde_json::from_value(c["done"].clone()).ok())
            .unwrap_or_default();
        scored.truncate(groups.len());
        for (g, members) in groups.iter().enumerate().skip(scored.len()) {
            if ctx.cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            let first = &examples[members[0]];
            let context = first
                .row
                .data
                .get("context")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    passages
                        .iter()
                        .find(|p| Some(p.n) == first.at.passage)
                        .map(|p| p.text.clone())
                });
            let Some(context) = context else {
                return Err(StepError::permanent(
                    "a pair has no passage to be scored against: keep the context in data.pairs.llm, or connect the passages",
                )
                .with_kind("no passage"));
            };
            let topics: Vec<String> = first
                .row
                .data
                .get("topics")
                .and_then(Value::as_array)
                .map(|t| {
                    t.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let topics = if topics.is_empty() {
                "the subject of the passage".to_string()
            } else {
                topics.join(", ")
            };
            let listed: Vec<String> = members
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    format!(
                        "{}. Q: {}\n   A: {}",
                        i + 1,
                        examples[*k].row.input,
                        examples[*k].row.output
                    )
                })
                .collect();
            let rubric = fill(&rubric, &[("topics", topics)])?;
            let user = format!(
                "{rubric}\n\nPassage:\n{context}\n\nPairs:\n{}\n\nScore every pair, by its number n.",
                listed.join("\n")
            );
            let count = members.len();
            let shape = json!({"type": "object", "required": ["scores"], "properties": {"scores": {"type": "array",
                "minItems": count, "maxItems": count, "items": {"type": "object",
                "required": ["n", "grounded", "useful", "on_topic"], "properties": {
                    "n": {"type": "integer", "minimum": 1, "maximum": count},
                    "grounded": {"type": "integer", "minimum": 0, "maximum": 5},
                    "useful": {"type": "integer", "minimum": 0, "maximum": 5},
                    "on_topic": {"type": "integer", "minimum": 0, "maximum": 5}}}}}});
            let what = format!("{} group {}/{}", ctx.node, g + 1, groups.len());
            let sys = system.clone();
            let (answer, back) =
                with_model(&ctx, model, move |m| ask_json(m, sys, user, &shape, &what)).await?;
            model = back;
            let mut these = vec![[0i64; 3]; count];
            for x in answer["scores"].as_array().into_iter().flatten() {
                let n = x["n"].as_i64().unwrap_or(0);
                if (1..=count as i64).contains(&n) {
                    these[(n - 1) as usize] = [
                        x["grounded"].as_i64().unwrap_or(0),
                        x["useful"].as_i64().unwrap_or(0),
                        x["on_topic"].as_i64().unwrap_or(0),
                    ];
                }
            }
            scored.push(these);
            ctx.checkpoint.save(&json!({"sig": sig, "done": scored}))?;
            (ctx.progress)((g + 1) as f64 / groups.len() as f64);
        }
        let about = model.about();
        let executor = about["executor"].as_str().unwrap_or("llm").to_string();
        for (members, scores) in groups.iter().zip(&scored) {
            for (k, [g, u, o]) in members.iter().zip(scores) {
                let e = &mut examples[*k];
                // grounded counts twice: 2g + u + o out of 20, as a percentage
                let score = ((2 * g + u + o) * 100 + 10) / 20;
                if let Some(d) = e.row.data.as_object_mut() {
                    d.insert(
                        "judge".into(),
                        json!({"grounded": g, "useful": u, "on_topic": o, "score": score}),
                    );
                }
                e.trace.step(&step_name(&self.spec));
                e.trace.models.insert("judge".into(), executor.clone());
                e.refresh();
            }
        }
        let mut out = StepOutputs::default()
            .value("examples", examples_value(&examples))
            .value("model", about);
        out.cost = model.cost();
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.filter

fn shingles(text: &str) -> std::collections::BTreeSet<String> {
    let words: Vec<String> = fusion_datasets::mask::name_words(text)
        .split(' ')
        .map(str::to_string)
        .collect();
    if words.len() < 3 {
        return std::iter::once(words.join(" ")).collect();
    }
    words.windows(3).map(|w| w.join(" ")).collect()
}

fn jaccard(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    let inter = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// `data.filter`: pairs kept by their score, their lengths, and not being (nearly) the same as one kept before.
pub struct Filter {
    spec: StepSpec,
}

impl Filter {
    fn new() -> Filter {
        Filter {
            spec: StepSpec::new("data.filter", 1, Class::Cpu)
                .title("Filter pairs")
                .doc(
                    "Keeps pairs whose overall score (data.judge) is high enough, whose question and answer are neither \
                     too short nor too long, and that aren't the same, or nearly (shared three-word runs), as one kept \
                     before. What's left out comes out on `dropped` with why.",
                )
                .group("datasets/filter")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("examples", PortType::Examples).doc("kept"))
                .output(Port::new("dropped", PortType::Json).doc("[{digest, why}]"))
                .params(schema(
                    json!({
                        "min_score": {"type": "integer", "minimum": 0, "maximum": 100, "default": 60, "title": "Score at least (%)",
                                      "description": "0: unscored pairs are kept too."},
                        "min_input_chars": {"type": "integer", "minimum": 0, "default": 10, "title": "Question at least (characters)"},
                        "max_input_chars": {"type": "integer", "minimum": 1, "default": 600, "title": "Question at most"},
                        "min_output_chars": {"type": "integer", "minimum": 0, "default": 20, "title": "Answer at least"},
                        "max_output_chars": {"type": "integer", "minimum": 1, "default": 3000, "title": "Answer at most"},
                        "near_duplicates": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.8, "title": "Nearly the same at",
                                            "description": "Share of three-word runs in common that makes a pair a near duplicate (1: only exact ones)."}
                    }),
                    &[],
                    false,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Filter {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        let p = ctx.params;
        let min_score = int_param(p, "min_score", 60);
        let (min_in, max_in) = (
            int_param(p, "min_input_chars", 10) as usize,
            int_param(p, "max_input_chars", 600) as usize,
        );
        let (min_out, max_out) = (
            int_param(p, "min_output_chars", 20) as usize,
            int_param(p, "max_output_chars", 3000) as usize,
        );
        let near = p
            .get("near_duplicates")
            .and_then(Value::as_f64)
            .unwrap_or(0.8);
        let mut kept: Vec<Example> = Vec::new();
        let mut seen: Vec<std::collections::BTreeSet<String>> = Vec::new();
        let mut dropped = Vec::new();
        for mut e in examples {
            let score = e
                .row
                .data
                .get("judge")
                .and_then(|j| j.get("score"))
                .and_then(Value::as_i64);
            let (lin, lout) = (e.row.input.chars().count(), e.row.output.chars().count());
            let sh = shingles(&format!("{} {}", e.row.input, e.row.output));
            let why = if min_score > 0 && score.is_none() {
                Some(
                    "not scored (put data.judge before it, or set the least score to 0)"
                        .to_string(),
                )
            } else if score.is_some_and(|s| s < min_score) {
                Some(format!(
                    "scored {}%, under {min_score}%",
                    score.unwrap_or(0)
                ))
            } else if lin < min_in || lin > max_in {
                Some(format!("the question has {lin} characters"))
            } else if lout < min_out || lout > max_out {
                Some(format!("the answer has {lout} characters"))
            } else if kept.iter().any(|k| k.digest == e.digest) {
                Some("the same as one kept".to_string())
            } else if near < 1.0 && seen.iter().any(|s| jaccard(s, &sh) >= near) {
                Some("nearly the same as one kept".to_string())
            } else {
                None
            };
            match why {
                Some(w) => dropped.push(json!({"digest": e.digest, "why": w})),
                None => {
                    e.trace.step(&step_name(&self.spec));
                    seen.push(sh);
                    kept.push(e);
                }
            }
        }
        let mut out = StepOutputs::default().value("dropped", json!(dropped));
        if !kept.is_empty() {
            out.values.insert("examples".into(), examples_value(&kept));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.split

/// The run's flow, `<id>@<version>`, for provenance.
fn flow_of(run: &fusion_flow::RunId) -> Option<String> {
    let r = fusion_flow::runner()?;
    let info = r.run_info(run).ok()?;
    Some(format!("{}@{}", info.flow, info.flow_version))
}

fn origin(ctx: &StepCtx<'_>) -> store::Origin {
    store::Origin {
        resource_id: ctx.resource.id,
        media_id: ctx.resource.media_id,
        run: Some(ctx.run.to_string()),
        flow: flow_of(ctx.run),
    }
}

/// `data.split`: each recording's pairs all in one split (by the recording's content and a fixed seed, so copies of a
/// recording land together and a run again lands the same), then put in the dataset's draft, waiting for review.
pub struct Split {
    spec: StepSpec,
}

impl Split {
    fn new() -> Split {
        Split {
            spec: StepSpec::new("data.split", 1, Class::Cpu)
                .title("Split by recording")
                .doc(
                    "Puts every pair from a recording in the same split (train, validation or test), chosen from the \
                     recording's content and a fixed seed: the same recording, or a copy of it, always lands in the \
                     same split, so nothing it says leaks from one split into another. Then the pairs go into the \
                     dataset's draft version, waiting for your review (a row decided before keeps its decision).",
                )
                .group("datasets/split")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("examples", PortType::Examples).doc("with their split, in the draft"))
                .output(Port::new("version", PortType::DatasetVersion).doc("{dataset, version}: the draft"))
                .memo(false)
                .params(schema(
                    json!({
                        "dataset": dataset_param(),
                        "seed": {"type": "string", "minLength": 1, "default": "fusion-1", "title": "Seed",
                                 "description": "Changing it reshuffles which recordings land in which split."},
                        "train": {"type": "integer", "minimum": 0, "maximum": 100, "default": 80, "title": "Train (%)"},
                        "validation": {"type": "integer", "minimum": 0, "maximum": 100, "default": 10, "title": "Validation (%)",
                                       "description": "The rest is test."}
                    }),
                    &[],
                    false,
                )),
        }
    }
}

#[async_trait::async_trait]
impl Step for Split {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let mut examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if examples.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = dataset_of(ctx.params, &examples)?;
        let seed = match text_param(ctx.params, "seed") {
            s if s.is_empty() => "fusion-1".to_string(),
            s => s,
        };
        let train = int_param(ctx.params, "train", 80).clamp(0, 100) as u32;
        let validation =
            int_param(ctx.params, "validation", 10).clamp(0, 100 - i64::from(train)) as u32;
        let group = ctx
            .resource
            .content_digest()
            .unwrap_or_else(|| format!("x{}", ctx.resource.id));
        let split = shape::split_of(&seed, &group, train, validation);
        for e in &mut examples {
            e.split = Some(split.to_string());
            e.dataset = Some(slug.clone());
            e.trace.step(&step_name(&self.spec));
        }
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let staged = store::stage(&st, &slug, &examples, &origin(&ctx), store::REVIEW)
            .map_err(|e| py_failure(&e))?;
        for e in &mut examples {
            e.version = Some(staged.version);
            if let Some((_, s)) = staged.members.get(&e.digest) {
                e.split = Some(s.clone());
            }
        }
        if staged.added > 0 {
            app.api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "dataset", "dataset": slug, "what": "rows", "version": staged.version, "added": staged.added}),
            ));
        }
        Ok(StepOutputs::default()
            .value("examples", examples_value(&examples))
            .value(
                "version",
                json!({"dataset": slug, "version": staged.version}),
            ))
    }
}

// ------------------------------------------------------------------------------------------------ data.review

/// A dataset, one of its versions, and rows' (state, split) there by digest.
type InDataset = (
    store::Dataset,
    store::Version,
    BTreeMap<String, (String, String)>,
);

/// The draft version examples are in (staged when they aren't yet, as `state`), and each one's state there.
fn in_dataset(
    app: &App,
    ctx: &StepCtx<'_>,
    slug: &str,
    examples: &[Example],
    state: &str,
) -> Result<InDataset, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let n = examples.iter().find_map(|e| e.version);
    let n = match n {
        Some(n) => n,
        None => {
            store::stage(&st, slug, examples, &origin(ctx), state)
                .map_err(|e| py_failure(&e))?
                .version
        }
    };
    let d = store::find(&st, slug)
        .map_err(|e| py_failure(&e))?
        .ok_or_else(|| {
            StepError::permanent(format!("the dataset '{slug}' is gone")).with_kind("no dataset")
        })?;
    let v = store::version(&st, d.id, n)
        .map_err(|e| py_failure(&e))?
        .ok_or_else(|| {
            StepError::permanent(format!("version {n} of '{slug}' is gone")).with_kind("no version")
        })?;
    let digests: Vec<String> = examples.iter().map(|e| e.digest.clone()).collect();
    let states = store::member_states(&st, v.id, &digests).map_err(|e| py_failure(&e))?;
    Ok((d, v, states))
}

/// `data.review`: the owner's gate. Its item waits until it's approved (on the Datasets page, where each row can be
/// kept or dropped first, or in the run); then what wasn't dropped is kept and goes on.
pub struct Review {
    spec: StepSpec,
}

impl Review {
    fn new() -> Review {
        Review {
            spec: StepSpec::new("data.review", 1, Class::Cpu)
                .title("Your review")
                .doc(
                    "Waits for you. Look over a recording's rows on the Datasets page (Review): keep or drop each, or \
                     the rest at once; when every row of the recording is decided, this step goes on by itself. \
                     Approving it in the run instead keeps the rows you didn't drop; rejecting it leaves them waiting \
                     on the Datasets page.",
                )
                .group("datasets/review")
                .role(Role::Control)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("examples", PortType::Examples).doc("the kept ones"))
                .output(Port::new("version", PortType::DatasetVersion))
                .memo(false)
                .gate(true)
                .params(schema(json!({"dataset": dataset_param()}), &[], false)),
        }
    }
}

#[async_trait::async_trait]
impl Step for Review {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if examples.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = dataset_of(ctx.params, &examples)?;
        let (_, v, states) = in_dataset(app, &ctx, &slug, &examples, store::REVIEW)?;
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let waiting: Vec<store::Decision> = examples
            .iter()
            .filter(|e| states.get(&e.digest).is_some_and(|s| s.0 == store::REVIEW))
            .map(|e| store::Decision {
                row: e.digest.clone(),
                keep: true,
                note: Some("kept with its recording: the review step was approved".into()),
            })
            .collect();
        if !waiting.is_empty() && !v.frozen() {
            store::decide(&st, &v, &waiting, None, "gate").map_err(|e| py_failure(&e))?;
        }
        let kept: Vec<Example> = examples
            .into_iter()
            .filter(|e| match states.get(&e.digest) {
                Some((s, _)) if s == store::DROPPED => false,
                Some((s, _)) if s == store::REVIEW => !v.frozen(),
                Some(_) => true,
                None => false,
            })
            .map(|mut e| {
                e.trace.step(&step_name(&self.spec));
                e
            })
            .collect();
        let mut out =
            StepOutputs::default().value("version", json!({"dataset": slug, "version": v.version}));
        if !kept.is_empty() {
            out.values.insert("examples".into(), examples_value(&kept));
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ data.version

/// `data.version`: the recording's rows final in the draft; then it waits for the owner to freeze the version (on the
/// Datasets page), and goes on with the frozen version.
pub struct Version {
    spec: StepSpec,
}

impl Version {
    fn new() -> Version {
        Version {
            spec: StepSpec::new("data.version", 1, Class::Cpu)
                .title("Freeze the version")
                .doc(
                    "Makes the recording's rows final in the dataset's draft (rows nobody reviewed are kept: put \
                     data.review before it to look first), then waits until you freeze the version on the Datasets \
                     page: a frozen version never changes, and its digest names exactly its rows. It goes on then by \
                     itself, with the frozen version.",
                )
                .group("datasets/version")
                .role(Role::Dataset)
                .input(Port::new("examples", PortType::Examples))
                .output(Port::new("version", PortType::DatasetVersion).doc("{dataset, version, digest, counts}"))
                .memo(false)
                .params(schema(json!({"dataset": dataset_param()}), &[], false)),
        }
    }
}

#[async_trait::async_trait]
impl Step for Version {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let examples =
            examples_of(inputs.get("examples").unwrap_or(&Value::Null)).map_err(bad_input)?;
        if examples.is_empty() {
            return Ok(StepOutputs::default());
        }
        let slug = dataset_of(ctx.params, &examples)?;
        let (d, v, states) = in_dataset(app, &ctx, &slug, &examples, store::KEPT)?;
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        if !v.frozen() {
            let waiting: Vec<store::Decision> = examples
                .iter()
                .filter(|e| states.get(&e.digest).is_some_and(|s| s.0 == store::REVIEW))
                .map(|e| store::Decision {
                    row: e.digest.clone(),
                    keep: true,
                    note: Some("kept by the flow: no review before it".into()),
                })
                .collect();
            if !waiting.is_empty() {
                store::decide(&st, &v, &waiting, None, "flow").map_err(|e| py_failure(&e))?;
            }
            return Err(StepError::blocked(
                fusion_datasets::frozen_need(&slug, v.version),
                format!(
                    "version {} of '{}' is waiting to be frozen: look over its rows on the Datasets page and freeze it \
                     there; this step goes on then",
                    v.version, d.title
                ),
            )
            .with_kind("waiting to be frozen"));
        }
        let counts = store::counts(&st, v.id).map_err(|e| py_failure(&e))?;
        Ok(StepOutputs::default().value(
            "version",
            json!({"dataset": slug, "version": v.version, "digest": v.digest, "counts": counts}),
        ))
    }
}

// ------------------------------------------------------------------------------------------------ data.export.jsonl

/// `data.export.jsonl`: a frozen version written as JSON Lines, a file per split, read back and checked (export.rs).
pub struct ExportJsonl {
    spec: StepSpec,
}

impl ExportJsonl {
    fn new() -> ExportJsonl {
        ExportJsonl {
            spec: StepSpec::new("data.export.jsonl", 1, Class::Io)
                .title("Export JSON Lines")
                .doc(
                    "Writes a frozen version as JSON Lines in Fusion's home (datasets/<name>/v<N>/): a file per split \
                     and a manifest, each written in full before it's put in place, then read back and checked against \
                     the version's digest. Made once per version: asked again, the same files.",
                )
                .group("datasets/export")
                .role(Role::Dataset)
                .input(Port::new("version", PortType::DatasetVersion))
                .output(Port::new("file", PortType::File).doc("{format, dir, files, dataset, version, digest}"))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for ExportJsonl {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let given = inputs.get("version").cloned().unwrap_or(Value::Null);
        let slug = given["dataset"].as_str().unwrap_or("").to_string();
        let n = given["version"]
            .as_i64()
            .ok_or_else(|| bad_input("the version input names no version".into()))?;
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let d = store::find(&st, &slug)
            .map_err(|e| py_failure(&e))?
            .ok_or_else(|| {
                StepError::permanent(format!("there's no dataset '{slug}'")).with_kind("no dataset")
            })?;
        let v = store::version(&st, d.id, n)
            .map_err(|e| py_failure(&e))?
            .ok_or_else(|| {
                StepError::permanent(format!("'{slug}' has no version {n}")).with_kind("no version")
            })?;
        if !v.frozen() {
            return Err(StepError::blocked(
                fusion_datasets::frozen_need(&slug, n),
                format!(
                    "version {n} of '{}' isn't frozen yet: freeze it on the Datasets page",
                    d.title
                ),
            )
            .with_kind("waiting to be frozen"));
        }
        let home = fusion_reads::api::home(&app.api);
        let e = export::export(&st, &home, &d, &v, "jsonl").map_err(|e| py_failure(&e))?;
        if !e.already {
            app.api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "dataset", "dataset": slug, "what": "exported", "version": n, "format": "jsonl"}),
            ));
        }
        let mut file = e.to_json();
        if let Some(o) = file.as_object_mut() {
            o.insert("dataset".into(), json!(slug));
            o.insert("version".into(), json!(n));
        }
        Ok(StepOutputs::default().value("file", file))
    }
}
