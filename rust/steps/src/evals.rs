//! Evals: `eval.set` ("Carve an eval set") takes a frozen dataset version's held-out rows (its test split, or
//! validation) as a fixed set, and `eval.compare` ("Compare base and fine-tuned") asks a base model and a fine-tuned
//! one every question of the set and scores both against the set's answers (exact match and word overlap), with a
//! model as judge if asked. The set is frozen with the version and digested; a comparison is made once per set and
//! models (kept under `<home>/evals/runs/`), so every item of a run gets the same report and a run again costs
//! nothing. Model calls go through the app's client, gate and AI budgets, as every model step's.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use fusion_config::PyError;
use fusion_datasets::evalset::{self, Options};
use fusion_datasets::store;
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::data::{app, bad_input, dataset_param, int_param, schema, text_param};
use crate::llm::{self, Model, json_answer, message, py_failure, server_of, with_model};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(SetStep::new()), Arc::new(Compare::new())]
}

/// Rows asked of the models in one go (between them, the run can be stopped).
const BATCH: usize = 8;

/// One comparison at a time: the items of a run wait for the first, then read its report.
static COMPARING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn blocked_not_frozen(slug: &str, n: i64, title: &str) -> StepError {
    StepError::blocked(
        fusion_datasets::frozen_need(slug, n),
        format!("version {n} of '{title}' isn't frozen yet: freeze it on the Datasets page"),
    )
    .with_kind("waiting to be frozen")
}

// ------------------------------------------------------------------------------------------------ eval.set

/// `eval.set`.
pub struct SetStep {
    spec: StepSpec,
}

impl SetStep {
    fn new() -> SetStep {
        SetStep {
            spec: StepSpec::new("eval.set", 1, Class::Io)
                .title("Carve an eval set")
                .doc(
                    "Takes a frozen dataset version's held-out rows (its test split, or validation) as a fixed eval \
                     set: rows whose question is also in the training split are left out, then up to `size` rows \
                     are picked by the seed. Written once to Fusion's home (evals/sets/) with a manifest and a \
                     digest; asked again, the same set. Waits while the version isn't frozen.",
                )
                .group("datasets/evals")
                .role(Role::Dataset)
                .input(
                    Port::new("version", PortType::DatasetVersion)
                        .optional()
                        .doc("the version; left unconnected: the params' dataset and version"),
                )
                .output(Port::new("set", PortType::Json).doc(
                    "{id, file, dataset, version, version_digest, split, size, rows, left_out, digest}",
                ))
                .params(schema(
                    json!({
                        "dataset": dataset_param(),
                        "version": {"type": "integer", "minimum": 0, "default": 0, "title": "Version",
                                    "description": "Which version (0: the newest frozen one)."},
                        "split": {"type": "string", "enum": ["test", "validation"], "default": "test",
                                  "title": "Held-out split", "description": "The rows the set is taken from."},
                        "size": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 100, "title": "Size",
                                 "description": "At most this many rows."},
                        "seed": {"type": "string", "default": "fusion", "title": "Seed",
                                 "description": "Which rows are picked when there are more than the size."}
                    }),
                    &[],
                    false,
                ))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for SetStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let given = inputs.get("version").cloned().unwrap_or(Value::Null);
        let mut slug = given["dataset"].as_str().unwrap_or("").to_string();
        if slug.is_empty() {
            slug = text_param(ctx.params, "dataset");
        }
        if slug.is_empty() {
            return Err(bad_input(
                "say which dataset: connect a version, or set the dataset".into(),
            ));
        }
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let d = store::find(&st, &slug)
            .map_err(|e| py_failure(&e))?
            .ok_or_else(|| {
                StepError::permanent(format!("there's no dataset '{slug}'")).with_kind("no dataset")
            })?;
        let n = given["version"]
            .as_i64()
            .unwrap_or_else(|| int_param(ctx.params, "version", 0));
        let v = if n > 0 {
            let v = store::version(&st, d.id, n)
                .map_err(|e| py_failure(&e))?
                .ok_or_else(|| {
                    StepError::permanent(format!("'{slug}' has no version {n}"))
                        .with_kind("no version")
                })?;
            if !v.frozen() {
                return Err(blocked_not_frozen(&slug, n, &d.title));
            }
            v
        } else {
            match evalset::latest_frozen(&st, &d).map_err(|e| py_failure(&e))? {
                Some(v) => v,
                None => {
                    let newest = store::versions(&st, d.id)
                        .map_err(|e| py_failure(&e))?
                        .iter()
                        .map(|v| v.version)
                        .max()
                        .unwrap_or(1);
                    return Err(blocked_not_frozen(&slug, newest, &d.title));
                }
            }
        };
        let mut o = Options::default();
        let split = text_param(ctx.params, "split");
        if !split.is_empty() {
            o.split = split;
        }
        o.size = int_param(ctx.params, "size", 100).clamp(1, 5000) as usize;
        let seed = text_param(ctx.params, "seed");
        if !seed.is_empty() {
            o.seed = seed;
        }
        let home = fusion_reads::api::home(&app.api);
        let set = evalset::build(&st, &home, &d, &v, &o).map_err(|e| py_failure(&e))?;
        if set.rows == 0 {
            return Err(StepError::permanent(format!(
                "version {} of '{}' has no {} rows to hold out: split it with a {} share first",
                v.version, d.title, o.split, o.split
            ))
            .with_kind("empty set"));
        }
        Ok(StepOutputs::default().value("set", set.to_json()))
    }
}

// ------------------------------------------------------------------------------------------------ scoring

/// The words of a text, lower-cased, without punctuation.
pub fn words(s: &str) -> Vec<String> {
    evalset::normalized(s)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Word-overlap F1 between an answer and the reference (SQuAD's measure), 0 to 1.
pub fn f1(answer: &str, reference: &str) -> f64 {
    let a = words(answer);
    let r = words(reference);
    if a.is_empty() || r.is_empty() {
        return if a.is_empty() && r.is_empty() {
            1.0
        } else {
            0.0
        };
    }
    let mut left = r.clone();
    let mut common = 0usize;
    for w in &a {
        if let Some(i) = left.iter().position(|x| x == w) {
            left.swap_remove(i);
            common += 1;
        }
    }
    if common == 0 {
        return 0.0;
    }
    let p = common as f64 / a.len() as f64;
    let rec = common as f64 / r.len() as f64;
    2.0 * p * rec / (p + rec)
}

/// Whether an answer says the reference exactly (case, spaces and punctuation aside).
pub fn exact(answer: &str, reference: &str) -> bool {
    evalset::normalized(answer) == evalset::normalized(reference)
}

/// The letters an answer picks out of `n` choices, in order; None when it doesn't say. `B`, `B.`, `(B) Paris`,
/// `The answer is B`, `A and C`; or, with no letter, the text of exactly one of the `choices`.
pub fn letters(answer: &str, choices: &[String]) -> Option<Vec<char>> {
    let n = choices.len();
    let choice = |w: &str| -> Option<char> {
        let mut cs = w.chars();
        let (c, more) = (cs.next()?.to_ascii_uppercase(), cs.next());
        (more.is_none() && c.is_ascii_uppercase() && (c as usize - 'A' as usize) < n).then_some(c)
    };
    // a list of letters and nothing else ("a, c", "A and C", "(B)")
    let tokens = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let list = |s: &str| -> Option<Vec<char>> {
        let ws = tokens(s);
        let ls: Vec<char> = ws
            .iter()
            .filter(|w| !w.eq_ignore_ascii_case("and"))
            .map(|w| choice(w))
            .collect::<Option<_>>()?;
        (!ls.is_empty()).then_some(ls)
    };
    let tidy = |mut ls: Vec<char>| {
        ls.sort_unstable();
        ls.dedup();
        ls
    };
    let answer = answer.trim();
    // what comes after the last "answer is" / "answers are" / "answer:" is what it settled on (ASCII lower-casing
    // keeps the places the same)
    let low = answer.to_ascii_lowercase();
    let settled = ["answer is", "answers are", "answer:", "answers:"]
        .iter()
        .filter_map(|m| low.rfind(m).map(|i| i + m.len()))
        .max()
        .map_or(answer, |i| &answer[i..]);
    let first = settled
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .lines()
        .next()
        .unwrap_or("");
    if let Some(ls) = list(first) {
        return Some(tidy(ls));
    }
    // each choice picked on a line of its own, or first in the line with its text after it: "B. Paris", "C) …"
    let led = |line: &str| -> Option<char> {
        let line = line.trim_start_matches(|c: char| !c.is_alphanumeric());
        let end = line.find(|c: char| !c.is_alphanumeric())?;
        let mark = line[end..].chars().next()?;
        matches!(mark, '.' | ')' | ':' | ',' | '*').then(|| choice(&line[..end]))?
    };
    let from: Vec<char> = settled.lines().filter_map(led).collect();
    if !from.is_empty() {
        return Some(tidy(from));
    }
    // capital letters standing alone in a sentence; "A" before a word is the article
    let ws = tokens(settled);
    let alone: Vec<char> = ws
        .iter()
        .enumerate()
        .filter(|(i, w)| {
            w.as_str() != "A"
                || ws
                    .get(i + 1)
                    .is_none_or(|next| next.len() == 1 || matches!(next.as_str(), "and" | "or"))
        })
        .filter(|(_, w)| w.chars().all(|c| c.is_ascii_uppercase()))
        .filter_map(|(_, w)| choice(w))
        .collect();
    if !alone.is_empty() {
        return Some(tidy(alone));
    }
    let said = evalset::normalized(answer);
    let mut by_text = choices.iter().zip('A'..).filter(|(c, _)| {
        let c = evalset::normalized(c);
        !c.is_empty() && format!(" {said} ").contains(&format!(" {c} "))
    });
    match (by_text.next(), by_text.next()) {
        (Some((_, l)), None) => Some(vec![l]),
        _ => None,
    }
}

/// `true` or `false`, whichever an answer says: its first word, else the one word of the two it has ("not true" is
/// false). None when it says neither, or both.
pub fn verdict(answer: &str) -> Option<bool> {
    let ws = words(answer);
    let of = |w: &str| match w {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    if let Some(v) = ws.first().and_then(|w| of(w)) {
        return Some(v);
    }
    let mut said: Vec<bool> = ws
        .iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let not = i > 0 && ws[i - 1] == "not";
            of(w).map(|v| v != not)
        })
        .collect();
    said.dedup();
    match said[..] {
        [v] => Some(v),
        _ => None,
    }
}

/// An answer scored by its question's kind: whether it's right, and how close (0 to 1). True or false and one choice
/// are right or wrong whatever words are around the answer; several choices are right when every right one and no
/// other is picked, and as close as those sets overlap (F1); a short or open answer is right when it says the
/// reference, and as close as its words overlap.
pub fn score(question: &str, answer: &str, reference: &str) -> (bool, f64) {
    let whole = |right: bool| (right, if right { 1.0 } else { 0.0 });
    let (kind, choices) = crate::makedata::asked_as(question);
    match kind {
        "true_false" => match verdict(reference) {
            Some(r) => whole(verdict(answer) == Some(r)),
            None => (exact(answer, reference), f1(answer, reference)),
        },
        "single_choice" | "multiple_choice" => {
            let Some(right) = letters(reference, &choices) else {
                return (exact(answer, reference), f1(answer, reference));
            };
            let got = letters(answer, &choices).unwrap_or_default();
            if kind == "single_choice" {
                return whole(got == right);
            }
            let common = got.iter().filter(|c| right.contains(c)).count() as f64;
            let close = 2.0 * common / (got.len() + right.len()).max(1) as f64;
            (got == right, close)
        }
        _ => (exact(answer, reference), f1(answer, reference)),
    }
}

/// Each kind of question on its own, in [`crate::makedata::EVAL_TYPES`]' order: `[{type, rows, base, tuned}]`; empty
/// when the set has open questions only (there's nothing to tell apart).
fn by_type(kinds: &[&'static str], base: &[(bool, f64)], tuned: &[(bool, f64)]) -> Vec<Value> {
    if kinds.iter().all(|k| *k == "open") {
        return Vec::new();
    }
    crate::makedata::EVAL_TYPES
        .iter()
        .filter_map(|t| {
            let of = |s: &[(bool, f64)]| -> Vec<(bool, f64)> {
                kinds
                    .iter()
                    .zip(s)
                    .filter(|(k, _)| *k == t)
                    .map(|(_, s)| *s)
                    .collect()
            };
            let (b, f) = (of(base), of(tuned));
            (!b.is_empty())
                .then(|| json!({"type": t, "rows": b.len(), "base": means(&b), "tuned": means(&f)}))
        })
        .collect()
}

/// Means over the scored rows: `{exact, f1}`, 0 to 1, three decimals.
fn means(scores: &[(bool, f64)]) -> Value {
    let n = scores.len().max(1) as f64;
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    json!({"exact": r3(scores.iter().filter(|s| s.0).count() as f64 / n),
           "f1": r3(scores.iter().map(|s| s.1).sum::<f64>() / n)})
}

/// Which is better: the judge's wins when it judged, else the word overlap (a tie under 0.01 apart).
pub fn better(base: &Value, tuned: &Value, judge: &Value) -> &'static str {
    if let (Some(t), Some(b)) = (judge["tuned_wins"].as_u64(), judge["base_wins"].as_u64()) {
        return match t.cmp(&b) {
            std::cmp::Ordering::Greater => "tuned",
            std::cmp::Ordering::Less => "base",
            std::cmp::Ordering::Equal => "tie",
        };
    }
    let d = tuned["f1"].as_f64().unwrap_or(0.0) - base["f1"].as_f64().unwrap_or(0.0);
    if d > 0.01 {
        "tuned"
    } else if d < -0.01 {
        "base"
    } else {
        "tie"
    }
}

// ------------------------------------------------------------------------------------------------ eval.compare

/// `eval.compare`.
pub struct Compare {
    spec: StepSpec,
}

const SYSTEM: &str = "Answer the question directly and briefly.";

impl Compare {
    fn new() -> Compare {
        let mut own = json!({
            "tuned_endpoint": {"type": "string", "default": "", "title": "Fine-tuned: endpoint",
                               "description": "The fine-tuned model's endpoint (empty: the same as the base's)."},
            "tuned_provider": {"type": "string", "default": "", "title": "Fine-tuned: provider",
                               "description": "Its provider (empty: the same as the base's)."},
            "tuned_base_url": {"type": "string", "default": "", "title": "Fine-tuned: server",
                               "description": "Its server (empty: the same as the base's)."},
            "tuned_model": {"type": "string", "default": "", "title": "Fine-tuned: model",
                            "description": "The fine-tuned model (empty: the `model` input's, else the newest one \
                                            fine-tuned from the set's dataset on Datasets › Fine-tune)."},
            "system": {"type": "string", "default": SYSTEM, "title": "System prompt",
                       "description": "What both models are told before each question (the same as fine-tuning's)."},
            "max_rows": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 50, "title": "Rows",
                         "description": "At most this many of the set's rows are asked."},
            "judge": {"type": "boolean", "default": false, "title": "Judge with a model",
                      "description": "The base's endpoint (its `judge_model`) also says which answer is better, \
                                      shown in a random order. Costs a third call per row."},
            "judge_model": {"type": "string", "default": "", "title": "Judge model",
                            "description": "The judge (empty: the base model)."}
        });
        if let Some(o) = own.as_object_mut() {
            for (k, v) in llm::model_params() {
                o.insert(k, v);
            }
            if let Some(m) = o.get_mut("model") {
                m["title"] = json!("Base: model");
            }
        }
        Compare {
            spec: StepSpec::new("eval.compare", 1, Class::Remote)
                .title("Compare base and fine-tuned")
                .doc(
                    "Asks a base model and a fine-tuned one every question of an eval set and scores both against \
                     the set's answers: right or not and word overlap (F1), each kind of eval question by its own \
                     rule and on its own line, and a model as judge if asked. Made once per set \
                     and models: every item of a run gets the same report, and asked again, it costs nothing.",
                )
                .group("datasets/evals")
                .role(Role::Dataset)
                .input(Port::new("set", PortType::Json).doc("an eval set (eval.set's)"))
                .input(
                    Port::new("model", PortType::Json)
                        .optional()
                        .doc("the fine-tuned model ({model}, as a fine-tune's model.json)"),
                )
                .output(Port::new("report", PortType::Json).doc(
                    "{set, dataset, version, rows, base: {model, exact, f1}, tuned: {...}, judge, by_type: [{type, rows, base, tuned}], better, examples, file}",
                ))
                .output(Port::new("better", PortType::Json).doc(
                    "`tuned`, `base` or `tie`: for an if",
                ))
                .output(Port::new("f1", PortType::Json).doc(
                    "the fine-tuned model's word overlap, 0 to 1: keep it as the node's score to compare workflows",
                ))
                .output(Port::new("gain", PortType::Json).doc("how much higher that is than the base model's"))
                .remote("llm:main")
                .params(json!({"type": "object", "required": [], "properties": own}))
                .memo(false),
        }
    }
}

/// The fine-tuned model's params: the base's, with what the node says of the fine-tuned one instead.
fn tuned_params(params: &Value, model: &str) -> Value {
    let mut p = params.clone();
    for k in ["endpoint", "provider", "base_url"] {
        let mine = text_param(params, &format!("tuned_{k}"));
        if !mine.is_empty() {
            p[k] = json!(mine);
        }
    }
    p["model"] = json!(model);
    p
}

/// The newest model fine-tuned from a dataset (Datasets › Fine-tune's runs, `<home>/tune/chat/*/run.json`).
pub fn latest_tuned(home: &Path, dataset: &str) -> Option<String> {
    let mut runs: Vec<Value> = std::fs::read_dir(home.join("tune").join("chat"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fusion_crypt::door::read(e.path().join("run.json")).ok())
        .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|r| r["dataset"] == dataset && r["state"] == "done")
        .collect();
    runs.sort_by(|a, b| {
        b["created"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["created"].as_f64().unwrap_or(0.0))
    });
    runs.into_iter()
        .find_map(|r| r["model"].as_str().map(str::to_string))
}

fn runs_dir(home: &Path) -> PathBuf {
    home.join("evals").join("runs")
}

/// What decides a comparison: the set, both models, the prompt, the rows and the judge.
fn key_of(set: &Value, base: &Value, tuned: &Value, params: &Value, rows: &[Value]) -> String {
    let pick = |p: &Value| {
        json!([
            p["endpoint"],
            p["provider"],
            p["base_url"],
            p["model"],
            p["temperature"],
            p["max_tokens"]
        ])
    };
    let judge = params["judge"].as_bool().unwrap_or(false);
    let mut k = json!([
        set["digest"],
        set["id"],
        pick(base),
        pick(tuned),
        text_param(params, "system"),
        rows.len(),
        judge,
        judge.then(|| text_param(params, "judge_model"))
    ]);
    // a set of typed questions is scored by kind: a report made before that isn't this one
    let typed = rows
        .iter()
        .any(|r| crate::makedata::asked_as(r["input"].as_str().unwrap_or("")).0 != "open");
    if let (true, Some(a)) = (typed, k.as_array_mut()) {
        a.push(json!("by type"));
    }
    let mut h = Sha256::new();
    h.update(k.to_string().as_bytes());
    let d = h.finalize();
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// One answer per question.
fn answer_all(
    m: &mut Model,
    system: &str,
    questions: &[String],
    what: &str,
) -> Result<Vec<String>, StepError> {
    let mut out = Vec::with_capacity(questions.len());
    for q in questions {
        let mut messages = Vec::new();
        if !system.trim().is_empty() {
            messages.push(message("system", system.to_string()));
        }
        messages.push(message("user", q.clone()));
        out.push(m.chat(&messages, what)?);
    }
    Ok(out)
}

/// Whether the tuned answer is shown first to the judge: from the row, so the order is fixed but mixed.
fn tuned_first(id: &str) -> bool {
    let mut h = Sha256::new();
    h.update(id.as_bytes());
    h.finalize()[0] & 1 == 1
}

const JUDGE_SCHEMA: &str = r#"{"type": "object", "required": ["better"], "properties": {"better": {"type": "string", "enum": ["A", "B", "tie"]}, "reason": {"type": "string"}}}"#;

/// A comparison as asked: the set's rows, both models' params, the judge's, the prompt, where its report goes.
pub struct Plan {
    pub key: String,
    pub set: Value,
    pub dataset: String,
    pub rows: Vec<Value>,
    pub base: Value,
    pub tuned: Value,
    pub judge: Option<Value>,
    pub system: String,
    pub report_file: PathBuf,
}

impl Plan {
    /// The report already made for it, if any.
    pub fn done(&self) -> Option<Value> {
        fusion_crypt::door::read(&self.report_file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    }
}

/// The comparison `params` ask for on `set` (eval.set's output): the fine-tuned model is `tuned_model`, else the
/// `model` given, else the newest fine-tuned from the set's dataset.
pub fn plan(
    home: &Path,
    params: &Value,
    set: &Value,
    model_in: Option<&Value>,
) -> Result<Plan, StepError> {
    let file = set["file"]
        .as_str()
        .filter(|f| !f.is_empty())
        .ok_or_else(|| bad_input("the set input isn't an eval set (eval.set's)".into()))?
        .to_string();
    let dataset = set["dataset"].as_str().unwrap_or("").to_string();
    let mut tuned_model = text_param(params, "tuned_model");
    if tuned_model.is_empty() {
        tuned_model = model_in
            .and_then(|m| m["model"].as_str().or_else(|| m.as_str()))
            .unwrap_or("")
            .trim()
            .to_string();
    }
    if tuned_model.is_empty() {
        tuned_model = latest_tuned(home, &dataset).unwrap_or_default();
    }
    if tuned_model.is_empty() {
        return Err(StepError::permanent(format!(
            "there's no fine-tuned model to compare: fine-tune one from '{dataset}' on Datasets › Fine-tune, \
             or set the fine-tuned model"
        ))
        .with_kind("no tuned model"));
    }
    let rows = evalset::read_rows(Path::new(&file)).map_err(|e| py_failure(&e))?;
    let max = int_param(params, "max_rows", 50).clamp(1, 5000) as usize;
    let rows: Vec<Value> = rows.into_iter().take(max).collect();
    if rows.is_empty() {
        return Err(StepError::permanent("the eval set has no rows").with_kind("empty set"));
    }
    let base = params.clone();
    let tuned = tuned_params(params, &tuned_model);
    let judge = params["judge"].as_bool().unwrap_or(false).then(|| {
        let mut jp = base.clone();
        let jm = text_param(params, "judge_model");
        if !jm.is_empty() {
            jp["model"] = json!(jm);
        }
        jp
    });
    let key = key_of(set, &base, &tuned, params, &rows);
    let system = match params.get("system") {
        None | Some(Value::Null) => SYSTEM.to_string(),
        Some(_) => text_param(params, "system"),
    };
    Ok(Plan {
        report_file: runs_dir(home).join(format!("{key}.json")),
        key,
        set: set.clone(),
        dataset,
        rows,
        base,
        tuned,
        judge,
        system,
    })
}

/// The comparison made, on this thread (each call blocks): `base` is the base model, `make` makes the others (with
/// the same spend scope), `stop` says when to give up, `said` hears progress. The report is written and returned,
/// with the tokens the calls took.
pub fn execute(
    p: &Plan,
    base: &mut Model,
    make: &dyn Fn(&Value) -> Result<Model, StepError>,
    stop: &dyn Fn() -> bool,
    said: &dyn Fn(&str),
    what: &str,
) -> Result<(Value, f64), StepError> {
    let n = p.rows.len();
    let questions: Vec<String> = p
        .rows
        .iter()
        .map(|r| r["input"].as_str().unwrap_or("").to_string())
        .collect();
    let reference: Vec<String> = p
        .rows
        .iter()
        .map(|r| r["output"].as_str().unwrap_or("").to_string())
        .collect();
    let mut tokens = 0f64;
    let mut answers: Vec<Vec<String>> = Vec::new();
    let mut abouts: Vec<Value> = Vec::new();
    let mut tuned_model = make(&p.tuned)?;
    for (who, model) in [("base", &mut *base), ("fine-tuned", &mut tuned_model)] {
        let mut got = Vec::with_capacity(n);
        for (b, chunk) in questions.chunks(BATCH).enumerate() {
            if stop() {
                return Err(StepError::cancelled());
            }
            said(&format!(
                "asking the {who} model: {} of {n}",
                (b * BATCH).min(n)
            ));
            let w = format!("{what} (eval {who} {}/{})", b + 1, n.div_ceil(BATCH));
            got.extend(answer_all(model, &p.system, chunk, &w)?);
        }
        tokens += model.cost().unwrap_or(0.0);
        abouts.push(model.about());
        answers.push(got);
    }
    let scored = |a: &[String]| -> Vec<(bool, f64)> {
        a.iter()
            .zip(&reference)
            .zip(&questions)
            .map(|((x, r), q)| score(q, x, r))
            .collect()
    };
    let base_s = scored(&answers[0]);
    let tuned_s = scored(&answers[1]);
    let kinds: Vec<&'static str> = questions
        .iter()
        .map(|q| crate::makedata::asked_as(q).0)
        .collect();
    let mut verdicts: Vec<Value> = vec![Value::Null; n];
    let mut judge = Value::Null;
    if let Some(jp) = &p.judge {
        let schema: Value =
            serde_json::from_str(JUDGE_SCHEMA).map_err(|e| StepError::permanent(e.to_string()))?;
        let mut model = make(jp)?;
        let (mut tw, mut bw, mut ties) = (0u64, 0u64, 0u64);
        for i in 0..n {
            if stop() {
                return Err(StepError::cancelled());
            }
            if i % BATCH == 0 {
                said(&format!("judging: {i} of {n}"));
            }
            let id = p.rows[i]["id"].as_str().unwrap_or("");
            let first = tuned_first(id);
            let (a, b) = if first {
                (&answers[1][i], &answers[0][i])
            } else {
                (&answers[0][i], &answers[1][i])
            };
            let user = format!(
                "Which answer to the question is better: closer to the reference answer in meaning, correct \
                 and complete?\n\nQuestion:\n{}\n\nReference answer:\n{}\n\nAnswer A:\n{a}\n\nAnswer B:\n{b}\n\n\
                 Reply with only JSON: {{\"better\": \"A\" | \"B\" | \"tie\", \"reason\": \"<a few words>\"}}.",
                questions[i], reference[i]
            );
            let messages = vec![
                message("system", "You are a careful, fair judge.".into()),
                message("user", user),
            ];
            let answer = model.chat(&messages, &format!("{what} (eval judge {}/{n})", i + 1))?;
            let v = json_answer(&answer, &schema).unwrap_or(
                json!({"better": "tie", "reason": "the judge's answer wasn't the JSON asked for"}),
            );
            let winner = match (v["better"].as_str().unwrap_or("tie"), first) {
                ("A", true) | ("B", false) => {
                    tw += 1;
                    "tuned"
                }
                ("A", false) | ("B", true) => {
                    bw += 1;
                    "base"
                }
                _ => {
                    ties += 1;
                    "tie"
                }
            };
            verdicts[i] = json!({"better": winner, "reason": v["reason"]});
        }
        tokens += model.cost().unwrap_or(0.0);
        judge = json!({"model": model.about()["model"], "tuned_wins": tw, "base_wins": bw, "ties": ties});
    }
    let mut base_m = means(&base_s);
    base_m["model"] = abouts[0]["model"].clone();
    base_m["endpoint"] = abouts[0]["endpoint"].clone();
    let mut tuned_m = means(&tuned_s);
    tuned_m["model"] = abouts[1]["model"].clone();
    tuned_m["endpoint"] = abouts[1]["endpoint"].clone();
    let better = better(&base_m, &tuned_m, &judge);
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    let examples: Vec<Value> = (0..n)
        .map(|i| {
            json!({"id": p.rows[i]["id"], "type": kinds[i], "input": questions[i], "reference": reference[i],
                   "base": answers[0][i], "tuned": answers[1][i],
                   "base_f1": r3(base_s[i].1), "tuned_f1": r3(tuned_s[i].1),
                   "base_right": base_s[i].0, "tuned_right": tuned_s[i].0, "judge": verdicts[i]})
        })
        .collect();
    let mut report = Map::new();
    report.insert("format".into(), json!("fusion-eval-report/1"));
    report.insert("key".into(), json!(p.key));
    report.insert("set".into(), p.set["id"].clone());
    report.insert("set_digest".into(), p.set["digest"].clone());
    report.insert("dataset".into(), json!(p.dataset));
    report.insert("version".into(), p.set["version"].clone());
    report.insert("split".into(), p.set["split"].clone());
    report.insert("rows".into(), json!(n));
    report.insert("base".into(), base_m);
    report.insert("tuned".into(), tuned_m);
    report.insert("judge".into(), judge);
    report.insert("by_type".into(), json!(by_type(&kinds, &base_s, &tuned_s)));
    report.insert("better".into(), json!(better));
    report.insert("tokens".into(), json!(tokens));
    report.insert("made".into(), json!(now()));
    report.insert("file".into(), json!(p.report_file.to_string_lossy()));
    report.insert("examples".into(), json!(examples));
    let report = Value::Object(report);
    let dir = p
        .report_file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    std::fs::create_dir_all(&dir)
        .map_err(|e| StepError::transient(format!("can't make {}: {e}", dir.display())))?;
    let part = dir.join(format!("{}.json.part", p.key));
    fusion_crypt::door::put(
        &part,
        serde_json::to_vec_pretty(&report).unwrap_or_default(),
    )
    .and_then(|()| std::fs::rename(&part, &p.report_file))
    .map_err(|e| StepError::transient(format!("can't write {}: {e}", p.report_file.display())))?;
    Ok((report, tokens))
}

/// A report as the node's outputs.
fn told(report: Value) -> StepOutputs {
    let f1 = |who: &str| report[who]["f1"].as_f64().unwrap_or(0.0);
    let (tuned, base) = (f1("tuned"), f1("base"));
    let better = report["better"].clone();
    StepOutputs::default()
        .value("f1", json!(tuned))
        .value("gain", json!(((tuned - base) * 1000.0).round() / 1000.0))
        .value("report", report)
        .value("better", better)
}

#[async_trait::async_trait]
impl Step for Compare {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let home = fusion_reads::api::home(&app.api);
        let set = inputs.get("set").cloned().unwrap_or(Value::Null);
        let p = plan(&home, ctx.params, &set, inputs.get("model"))?;
        let _one = COMPARING.lock().await;
        if let Some(r) = p.done() {
            return Ok(told(r));
        }
        let base = Model::for_node(app, &p.base)?;
        let api = app.api.clone();
        let cancel = ctx.cancel.clone();
        let what = ctx.node.to_string();
        let ((report, tokens), _) = with_model(&ctx, base, move |m| {
            let spend = m.runner.client.spend.clone();
            let bare = crate::App::bare(api);
            let make = |params: &Value| {
                let mut x = Model::for_node(&bare, params)?;
                x.runner.client.spend = spend.clone();
                Ok(x)
            };
            execute(&p, m, &make, &|| cancel.is_cancelled(), &|_| {}, &what)
        })
        .await?;
        let mut out = told(report);
        out.cost = (tokens > 0.0).then_some(tokens);
        Ok(out)
    }
}

// ------------------------------------------------------------------------------------------------ the API

/// `/api/evals…`: the eval sets and comparisons, for the Datasets page and agents (ADR-081).
pub const ROUTES: [&str; 4] = [
    "GET /api/evals",
    "POST /api/evals/sets",
    "POST /api/evals/compare",
    "GET /api/evals/reports/{key}",
];

/// Comparisons running here, by key: their progress.
static RUNNING: LazyLock<std::sync::Mutex<std::collections::BTreeMap<String, Value>>> =
    LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

fn running() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<String, Value>> {
    RUNNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn of_step(e: StepError) -> PyError {
    let kind = if e.kind == "no dataset" || e.kind == "no version" {
        "LookupError"
    } else {
        "ValueError"
    };
    PyError::new(kind, e.message)
}

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

fn body_of(req: &Request) -> Result<Value, PyError> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(&req.body)
        .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err(value_error("the body isn't a JSON object"))
    }
}

/// The sets made so far (their manifests), newest first.
pub fn sets(home: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(evalset::dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let mut m: Value =
                serde_json::from_slice(&fusion_crypt::door::read(dir.join("manifest.json")).ok()?)
                    .ok()?;
            m["id"] = json!(e.file_name().to_string_lossy());
            m["file"] = json!(dir.join("set.jsonl").to_string_lossy());
            m["made"] = json!(
                std::fs::metadata(dir.join("manifest.json"))
                    .and_then(|x| x.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0.0, |d| d.as_secs_f64())
            );
            Some(m)
        })
        .collect();
    out.sort_by(|a, b| {
        b["made"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["made"].as_f64().unwrap_or(0.0))
    });
    out
}

/// The reports made so far, without their rows, newest first.
pub fn reports(home: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(runs_dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| fusion_crypt::door::read(e.path()).ok())
        .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|mut r| {
            if let Some(o) = r.as_object_mut() {
                o.remove("examples");
            }
            r
        })
        .collect();
    out.sort_by(|a, b| {
        b["made"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["made"].as_f64().unwrap_or(0.0))
    });
    out
}

/// The fine-tuned chat models (done runs of Datasets › Fine-tune), newest first: `{model, dataset, version, name}`.
fn tuned_models(home: &Path) -> Vec<Value> {
    let mut runs: Vec<Value> = std::fs::read_dir(home.join("tune").join("chat"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fusion_crypt::door::read(e.path().join("run.json")).ok())
        .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|r| r["state"] == "done" && r["model"].is_string())
        .collect();
    runs.sort_by(|a, b| {
        b["created"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["created"].as_f64().unwrap_or(0.0))
    });
    runs.iter()
        .map(|r| json!({"model": r["model"], "dataset": r["dataset"], "version": r["version"], "name": r["name"]}))
        .collect()
}

/// Each dataset's newest frozen version: `{dataset, title, version}` (what can be carved and fine-tuned).
fn frozen(api: &Arc<Api>) -> Result<Vec<Value>, PyError> {
    let st = api.store()?;
    let mut out = Vec::new();
    for d in store::list(&st)? {
        let slug = d["slug"].as_str().unwrap_or("");
        let Some(ds) = store::find(&st, slug)? else {
            continue;
        };
        if let Some(v) = evalset::latest_frozen(&st, &ds)? {
            let at = v.row.get("frozen").and_then(Value::as_f64).unwrap_or(0.0);
            out.push(
                json!({"dataset": slug, "title": d["title"], "version": v.version, "frozen": at}),
            );
        }
    }
    newest_first(&mut out);
    Ok(out)
}

/// The most recently frozen first, so the Fine-tune page's first pick (its default) is the newest frozen dataset.
fn newest_first(list: &mut [Value]) {
    list.sort_by(|a, b| {
        let t = |v: &Value| v["frozen"].as_f64().unwrap_or(0.0);
        t(b).total_cmp(&t(a))
    });
}

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply, PyError> {
    let home = fusion_reads::api::home(api);
    match route {
        "GET /api/evals" => {
            let running: Vec<Value> = running().values().cloned().collect();
            Ok(ok(
                json!({"sets": sets(&home), "reports": reports(&home), "running": running,
                         "tuned": tuned_models(&home), "frozen": frozen(api)?}),
            ))
        }
        "GET /api/evals/reports/{key}" => {
            let key = req.param("key");
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(PyError::new(
                    "LookupError",
                    format!("there's no eval report {key}"),
                ));
            }
            fusion_crypt::door::read(runs_dir(&home).join(format!("{key}.json")))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .map(ok)
                .ok_or_else(|| PyError::new("LookupError", format!("there's no eval report {key}")))
        }
        "POST /api/evals/sets" => {
            let b = body_of(req)?;
            let slug = text_param(&b, "dataset");
            if slug.is_empty() {
                return Err(value_error(
                    "dataset: which dataset (its name in addresses)",
                ));
            }
            let st = api.store()?;
            let d = store::find(&st, &slug)?.ok_or_else(|| {
                PyError::new("LookupError", format!("there's no dataset '{slug}'"))
            })?;
            let n = int_param(&b, "version", 0);
            let v = if n > 0 {
                store::version(&st, d.id, n)?.ok_or_else(|| {
                    PyError::new("LookupError", format!("'{slug}' has no version {n}"))
                })?
            } else {
                evalset::latest_frozen(&st, &d)?.ok_or_else(|| {
                    value_error(format!(
                        "'{}' has no frozen version yet: freeze one on its page first",
                        d.title
                    ))
                })?
            };
            if !v.frozen() {
                return Err(value_error(format!(
                    "version {} of '{}' isn't frozen yet: freeze it first",
                    v.version, d.title
                )));
            }
            let mut o = Options::default();
            let split = text_param(&b, "split");
            if !split.is_empty() {
                if split != "test" && split != "validation" {
                    return Err(value_error("split: test or validation"));
                }
                o.split = split;
            }
            o.size = int_param(&b, "size", 100).clamp(1, 5000) as usize;
            let seed = text_param(&b, "seed");
            if !seed.is_empty() {
                o.seed = seed;
            }
            let set = evalset::build(&st, &home, &d, &v, &o)?;
            if set.rows == 0 {
                return Err(value_error(format!(
                    "version {} of '{}' has no {} rows to hold out",
                    v.version, d.title, o.split
                )));
            }
            Ok(ok(set.to_json()))
        }
        "POST /api/evals/compare" => {
            let b = body_of(req)?;
            let id = text_param(&b, "set");
            let set = sets(&home)
                .into_iter()
                .find(|s| s["id"] == id.as_str())
                .ok_or_else(|| {
                    PyError::new("LookupError", format!("there's no eval set '{id}'"))
                })?;
            let p = plan(&home, &b, &set, None).map_err(of_step)?;
            if let Some(r) = p.done() {
                return Ok(ok(json!({"key": p.key, "state": "done", "report": r})));
            }
            {
                let mut r = running();
                if r.get(&p.key).is_some_and(|x| x["state"] == "running") {
                    return Ok(ok(json!({"key": p.key, "state": "running"})));
                }
                r.insert(
                    p.key.clone(),
                    json!({"key": p.key, "set": id, "state": "running",
                                               "message": "starting", "started": now()}),
                );
            }
            let bare = crate::App::bare(api.clone());
            let mut base = match Model::for_node(&bare, &p.base) {
                Ok(m) => m,
                Err(e) => {
                    running().remove(&p.key);
                    return Err(of_step(e));
                }
            };
            let scope = fusion_spend::Scope::chat().with_source("eval");
            base.runner.client.spend = Some(scope.clone());
            let key = p.key.clone();
            let api2 = api.clone();
            std::thread::spawn(move || {
                let bare = crate::App::bare(api2);
                let make = |params: &Value| {
                    let mut x = Model::for_node(&bare, params)?;
                    x.runner.client.spend = Some(scope.clone());
                    Ok(x)
                };
                let said = |m: &str| {
                    if let Some(r) = running().get_mut(&p.key) {
                        r["message"] = json!(m);
                    }
                };
                let got = execute(&p, &mut base, &make, &|| false, &said, "Datasets › Evals");
                let mut r = running();
                match got {
                    Ok(_) => {
                        r.remove(&p.key);
                    }
                    Err(e) => {
                        if let Some(x) = r.get_mut(&p.key) {
                            x["state"] = json!("failed");
                            x["message"] = json!(e.message);
                        }
                    }
                }
            });
            Ok(ok(json!({"key": key, "state": "running"})))
        }
        _ => Err(PyError::new("LookupError", format!("no route {route}"))),
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_frozen_dataset_comes_first() {
        let mut l = vec![
            json!({"dataset": "old", "frozen": 100.0}),
            json!({"dataset": "never-said", "frozen": 0.0}),
            json!({"dataset": "new", "frozen": 300.0}),
        ];
        newest_first(&mut l);
        let order: Vec<&str> = l.iter().filter_map(|v| v["dataset"].as_str()).collect();
        assert_eq!(order, ["new", "old", "never-said"]);
    }
}
