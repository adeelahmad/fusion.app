//! Project-level prompt templates (ADR-090): every prompt the dataset-making nodes send (questions, answers with their
//! reasoning, dialogues, genre and audience pairs, the label tree and tagging, topic distillation, eval questions,
//! picture questions, text cleaning) has a built-in default; the owner can change any of them for the whole home (a
//! namespace is a home, so each namespace has its own), in `<home>/prompts.json`, from the Make data page or
//! `/api/prompts`. A node's own `prompt` / `system` params, when set, win over the home's.
//!
//! - `GET /api/prompts`: every template: its key, title, what it's for, its placeholders, the default and the home's.
//! - `PUT /api/prompts/{key}` (`{system, prompt}`): the home's own; an empty field goes back to the default.
//! - `DELETE /api/prompts/{key}`: back to the default.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use fusion_config::PyError;
use fusion_reads::api::{Api, Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One template as built in.
#[derive(Debug, Clone, Copy)]
pub struct Builtin {
    pub key: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub placeholders: &'static [&'static str],
    pub system: &'static str,
    pub prompt: &'static str,
}

pub const QUESTIONS: &str = "questions";
pub const ANSWERS: &str = "answers";
pub const REFINE: &str = "refine";
pub const DIALOGUE: &str = "dialogue";
pub const GA: &str = "ga";
pub const LABELS: &str = "labels";
pub const TAG: &str = "tag";
pub const DISTILL: &str = "distill";
pub const EVAL: &str = "eval";
pub const IMAGE_QA: &str = "image_qa";
pub const CLEAN: &str = "clean";

/// Every template, in the order the page shows them.
pub const BUILTIN: [Builtin; 11] = [
    Builtin {
        key: QUESTIONS,
        title: "Questions from a chunk",
        about: "data.questions: the questions a chunk of text answers.",
        placeholders: &[
            "text", "n", "style", "topics", "heading", "genre", "audience",
        ],
        system: "You write questions for training data. Ask only what the text answers; never add names, numbers or \
facts that aren't in it. Keep every placeholder in square brackets (like [PERSON_3f2a9c] or [CARD]) exactly as it is.",
        prompt: "Write up to {n} questions that the text below answers. {style}\nTopics: {topics}. Section: {heading}.\n\
Write them for this genre: {genre}; and this audience: {audience}.\nEach question stands on its own: someone who \
hasn't seen the text understands it. Write none if there's nothing worth asking.\n\nText:\n{text}",
    },
    Builtin {
        key: ANSWERS,
        title: "Answer with reasoning",
        about: "data.answers: the answer to a question from the chunk it came from, and the reasoning to it.",
        placeholders: &["question", "context", "genre", "audience"],
        system: "You answer questions for training data, from the text you're given only. When the text doesn't say, \
say so. Keep every placeholder in square brackets (like [PERSON_3f2a9c] or [CARD]) exactly as it is.",
        prompt: "Text:\n{context}\n\nQuestion: {question}\n\nFirst think it through step by step from the text \
(reasoning), then give the answer on its own, complete and clear, without mentioning \"the text\". Write it for this \
genre: {genre}; and this audience: {audience}.",
    },
    Builtin {
        key: REFINE,
        title: "Improve an answer",
        about: "data.answers with Improve: a second pass that makes an answer clearer, fuller and better grounded.",
        placeholders: &["question", "answer", "context"],
        system: "You improve answers in training data. Keep what is right, fix what the text contradicts, add what it \
says that the answer missed, and cut what it doesn't support. Keep every placeholder in square brackets exactly as it is.",
        prompt: "Text:\n{context}\n\nQuestion: {question}\n\nAnswer so far:\n{answer}\n\nWrite the improved answer.",
    },
    Builtin {
        key: DIALOGUE,
        title: "A conversation from a chunk",
        about: "data.dialogue: a multi-turn conversation between two roles about a chunk of text.",
        placeholders: &["text", "turns", "user_role", "assistant_role", "scenario"],
        system: "You write realistic conversations for training data, grounded in the text you're given: the \
assistant says only what the text supports. Keep every placeholder in square brackets exactly as it is.",
        prompt: "Write a conversation of {turns} exchanges (the user speaks, then the assistant) about the text below.\n\
The user is {user_role}. The assistant is {assistant_role}. Scenario: {scenario}.\nThe user's questions build on the \
answers before them.\n\nText:\n{text}",
    },
    Builtin {
        key: GA,
        title: "Genre and audience pairs",
        about: "data.ga: kinds of writing and readers to write the same material for, so the data isn't all alike.",
        placeholders: &["text", "n"],
        system: "You plan varied training data. Suggest genres (a FAQ, a tutorial, an exam, a chat with a colleague, a \
children's explainer...) and audiences (a beginner, an expert, a manager, a student...) that suit the text.",
        prompt: "Suggest {n} different genre and audience pairs that this text could be rewritten for, each with a \
line on why it suits.\n\nText:\n{text}",
    },
    Builtin {
        key: LABELS,
        title: "Build the label tree",
        about: "data.labels: a two-level tree of a dataset's domain labels, from its documents' headings and text.",
        placeholders: &["tree", "headings", "text", "max_top", "max_children"],
        system: "You organise knowledge into a tree of domain labels: short noun phrases, top-level labels for broad \
areas, children for the topics within them. No duplicates, nothing vague like \"Other\" or \"Misc\".",
        prompt: "The tree so far (empty: none yet):\n{tree}\n\nHeadings of a document:\n{headings}\n\nSome of its text:\n\
{text}\n\nGive the whole tree again with what this document adds: at most {max_top} top-level labels, at most \
{max_children} children each. Keep the labels already there as they are written.",
    },
    Builtin {
        key: TAG,
        title: "Tag chunks with labels",
        about: "data.tag: the label each chunk is about, picked from the dataset's tree.",
        placeholders: &["labels", "chunks"],
        system: "You tag text with labels from a fixed list. Use only labels from the list, written exactly as there.",
        prompt: "Labels (Top › Child):\n{labels}\n\nFor each numbered chunk below, pick the one label it is most about.\n\n\
{chunks}",
    },
    Builtin {
        key: DISTILL,
        title: "Distil a topic",
        about: "data.distill: a label tree and questions about a topic, from the model's own knowledge (no documents).",
        placeholders: &["topic", "path", "n", "breadth"],
        system: "You plan training data about a field from your own knowledge. Be accurate and specific.",
        prompt: "Field: {topic}. Area: {path}.\nList {breadth} sub-topics of this area, and write {n} questions about \
it that someone learning it would ask, each standing on its own.",
    },
    Builtin {
        key: EVAL,
        title: "Eval questions",
        about: "eval.questions: questions with known answers (true or false, one choice, several choices, short, open).",
        placeholders: &["text", "n", "types"],
        system: "You write exam questions with known answers, from the text you're given only. Wrong choices are \
plausible but clearly wrong by the text. Keep every placeholder in square brackets exactly as it is.",
        prompt: "Write up to {n} questions about the text below, of these kinds: {types}.\n- true_false: a statement; \
the answer is \"true\" or \"false\".\n- single_choice: 4 choices, exactly one right; the answer is its letter.\n- \
multiple_choice: 4 or 5 choices, two or more right; the answer is their letters.\n- short_answer: the answer is a few \
words.\n- open: the answer is a full reference answer.\n\nText:\n{text}",
    },
    Builtin {
        key: IMAGE_QA,
        title: "Questions about a picture",
        about: "data.image_qa: questions and answers about what a picture or a page shows, from a vision model.",
        placeholders: &["n", "focus"],
        system: "You write question-and-answer pairs about pictures for training vision models. Ask only what the \
picture shows; never guess who a person is, or anything about them beyond what they are doing.",
        prompt: "Write up to {n} question-and-answer pairs about this picture: what is in it, the text on it, how \
things relate, what is going on. {focus}",
    },
    Builtin {
        key: CLEAN,
        title: "Clean text",
        about: "text.clean.llm: noise taken out of a text (page numbers, headers, OCR mistakes, broken lines).",
        placeholders: &["text"],
        system: "You clean text for training data. Remove page numbers, running headers and footers, navigation, \
cookie notices, broken hyphenation and OCR mistakes; join broken lines into paragraphs; keep headings, lists, tables \
and every fact as they are. Never summarise or add anything.",
        prompt: "Clean this text and give it back whole:\n\n{text}",
    },
];

/// The built-in template for a key.
pub fn builtin(key: &str) -> Option<&'static Builtin> {
    BUILTIN.iter().find(|b| b.key == key)
}

/// The home's own version of a template (fields left empty use the default).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Own {
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub updated: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    format: u32,
    #[serde(default)]
    templates: BTreeMap<String, Own>,
}

fn path(home: &Path) -> std::path::PathBuf {
    home.join("prompts.json")
}

/// The home's templates (none: every default).
pub fn load(home: &Path) -> BTreeMap<String, Own> {
    std::fs::read(path(home))
        .ok()
        .and_then(|b| serde_json::from_slice::<File>(&b).ok())
        .map(|f| f.templates)
        .unwrap_or_default()
}

fn save(home: &Path, t: &BTreeMap<String, Own>) -> Result<(), String> {
    let f = File {
        format: 1,
        templates: t.clone(),
    };
    let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
    let p = path(home);
    let tmp = p.with_extension("json.new");
    std::fs::write(&tmp, text).map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("can't write {}: {e}", p.display()))
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The system and prompt a node sends for `key`: its own params (`system`, `prompt`) when set, else the home's, else
/// the default.
pub fn resolve(home: &Path, key: &str, params: &Value) -> (String, String) {
    let b = builtin(key);
    let own = load(home).remove(key).unwrap_or_default();
    let pick = |param: &str, home_v: &str, default: &str| -> String {
        let p = params
            .get(param)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !p.is_empty() {
            p.to_string()
        } else if !home_v.trim().is_empty() {
            home_v.trim().to_string()
        } else {
            default.to_string()
        }
    };
    (
        pick("system", &own.system, b.map_or("", |b| b.system)),
        pick("prompt", &own.prompt, b.map_or("", |b| b.prompt)),
    )
}

/// The params every template-using node has: its own system and prompt (empty: the home's, Make data › Prompts).
pub fn params() -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert(
        "prompt".into(),
        json!({"type": "string", "default": "", "title": "Prompt",
               "description": "Empty: the home's template (Make data › Prompts), else the built-in one."}),
    );
    m.insert(
        "system".into(),
        json!({"type": "string", "default": "", "title": "System",
               "description": "Empty: the home's template, else the built-in one."}),
    );
    m
}

/// `{name}` placeholders filled; unknown ones left as they are (a template the owner wrote can't fail a run).
pub fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if after[..close]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && close > 0 =>
            {
                let name = &after[..close];
                match values.iter().find(|(k, _)| *k == name) {
                    Some((_, v)) => out.push_str(v),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

// ------------------------------------------------------------------------------------------------ /api/prompts

pub const ROUTES: [&str; 3] = [
    "GET /api/prompts",
    "PUT /api/prompts/{key}",
    "DELETE /api/prompts/{key}",
];

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

/// Every template as the page shows it.
pub fn list(home: &Path) -> Value {
    let own = load(home);
    let items: Vec<Value> = BUILTIN
        .iter()
        .map(|b| {
            let o = own.get(b.key).cloned().unwrap_or_default();
            json!({
                "key": b.key, "title": b.title, "about": b.about, "placeholders": b.placeholders,
                "default": {"system": b.system, "prompt": b.prompt},
                "own": {"system": o.system, "prompt": o.prompt, "updated": o.updated},
                "changed": !o.system.trim().is_empty() || !o.prompt.trim().is_empty(),
            })
        })
        .collect();
    json!({"templates": items, "file": "prompts.json"})
}

/// A route of these, answered; None for any other.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    Some(answer(&home, route, req))
}

fn answer(home: &Path, route: &str, req: &Request) -> Result<Reply, PyError> {
    let key = req.param("key").to_string();
    if route != "GET /api/prompts" && builtin(&key).is_none() {
        return Err(PyError::new(
            "LookupError",
            format!("there's no prompt template `{key}`"),
        ));
    }
    match route {
        "GET /api/prompts" => Ok(ok(list(home))),
        "PUT /api/prompts/{key}" => {
            let b: Value = if req.body.iter().all(u8::is_ascii_whitespace) {
                json!({})
            } else {
                serde_json::from_slice(&req.body)
                    .map_err(|e| value_error(format!("the body isn't JSON: {e}")))?
            };
            let field = |k: &str| -> Result<String, PyError> {
                match b.get(k) {
                    None | Some(Value::Null) => Ok(String::new()),
                    Some(Value::String(s)) if s.len() <= 20_000 => Ok(s.clone()),
                    Some(Value::String(_)) => {
                        Err(value_error(format!("{k}: at most 20,000 characters")))
                    }
                    Some(_) => Err(value_error(format!("{k}: text"))),
                }
            };
            let own = Own {
                system: field("system")?,
                prompt: field("prompt")?,
                updated: now(),
            };
            let mut all = load(home);
            if own.system.trim().is_empty() && own.prompt.trim().is_empty() {
                all.remove(&key);
            } else {
                all.insert(key, own);
            }
            save(home, &all).map_err(value_error)?;
            Ok(ok(list(home)))
        }
        "DELETE /api/prompts/{key}" => {
            let mut all = load(home);
            all.remove(&key);
            save(home, &all).map_err(value_error)?;
            Ok(ok(list(home)))
        }
        _ => Err(PyError::new("LookupError", route.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_and_unknown_ones_kept() {
        let t = "Ask {n} about {text}; {nope} and {not a name} and {";
        assert_eq!(
            fill(t, &[("n", "3".into()), ("text", "x".into())]),
            "Ask 3 about x; {nope} and {not a name} and {"
        );
    }

    #[test]
    fn node_then_home_then_default() {
        let d = std::env::temp_dir().join(format!("fusion-prompts-{}", fastrand::u32(..)));
        std::fs::create_dir_all(&d).unwrap_or_default();
        let (s, p) = resolve(&d, QUESTIONS, &json!({}));
        assert_eq!(
            (s.as_str(), p.as_str()),
            (BUILTIN[0].system, BUILTIN[0].prompt)
        );
        let mut own = BTreeMap::new();
        own.insert(
            QUESTIONS.to_string(),
            Own {
                prompt: "home {text}".into(),
                ..Own::default()
            },
        );
        save(&d, &own).unwrap_or_default();
        let (s, p) = resolve(&d, QUESTIONS, &json!({}));
        assert_eq!((s.as_str(), p.as_str()), (BUILTIN[0].system, "home {text}"));
        let (_, p) = resolve(&d, QUESTIONS, &json!({"prompt": "node {text}"}));
        assert_eq!(p, "node {text}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
