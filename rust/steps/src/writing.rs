//! Writing helped by two small local models from Google (ADR-137), with no AI provider and no language model set up:
//!
//! - `text.proofread` (derive): English spelling and grammar put right, with every change listed.
//! - `text.summarise` (extract): an English text in a sentence or two, or as key points.
//!
//! Both read the text that comes in, or else the text found in the file. They were trained on English only, so a
//! text in another language is left alone, and the node says so.

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use fusion_ml::slm::{self, Job};
use serde_json::{Value, json};

use crate::meta::blocking;
use crate::words::{GROUP, sentences, the_text};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Proofread::new()), Arc::new(Summarise::new())]
}

/// The longest piece of text proofread at once, in the model's word pieces: it was trained on short texts, and a
/// short one keeps a mistake of its own from spreading.
const PROOFREAD_AT_ONCE: usize = 256;
/// The longest piece of text summarised at once.
const SUMMARISE_AT_ONCE: usize = 3000;

fn text_in() -> Port {
    Port::new("text", PortType::Text)
        .optional()
        .doc("the text (none: the text found in the file)")
}

/// What the answer depends on when the text comes from the file: that text.
pub(crate) fn file_text(r: &ResourceView, inputs: &Values, env: &StepEnv) -> Option<Value> {
    if inputs.get("text").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let found = crate::llm::resource_text(crate::app_of(env)?, r).ok()?;
    Some(json!({"text": fusion_flow::memo::sha256_hex(found.text().as_bytes())}))
}

/// Why a text isn't read: it is in another language, as far as can be told.
fn not_english(text: &str) -> Option<String> {
    let l = fusion_reads::lang::detect(text)?;
    let sure = l.by != "whatlang" || l.confidence >= 0.8;
    (sure && l.tag != "en" && !l.tag.starts_with("en-")).then(|| {
        format!(
            "This text looks like {}, and this model reads English only, so it was left as it is.",
            fusion_reads::lang::name(&l.tag)
        )
    })
}

fn failed(e: &fusion_ml::MlError) -> StepError {
    StepError::transient(e.0.clone()).with_kind("model")
}

// ------------------------------------------------------------------------------------------------ text.proofread

/// A run of words in the old and the new text: kept, taken out or put in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// `same`, `out` or `in`.
    pub kind: &'static str,
    pub text: String,
}

/// Words with the spaces after them, so the pieces joined give the text back.
fn cut(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut space = false;
    for (i, c) in text.char_indices() {
        if space && !c.is_whitespace() {
            out.push(&text[from..i]);
            from = i;
        }
        space = c.is_whitespace();
    }
    if from < text.len() {
        out.push(&text[from..]);
    }
    out
}

/// The changes from `old` to `new`, word by word (the longest run of words they share stays).
pub fn changes(old: &str, new: &str) -> Vec<Piece> {
    let (a, b) = (cut(old), cut(new));
    let same = |i: usize, j: usize| a[i].trim_end() == b[j].trim_end();
    let mut long = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            long[i][j] = if same(i, j) {
                long[i + 1][j + 1] + 1
            } else {
                long[i + 1][j].max(long[i][j + 1])
            };
        }
    }
    let mut out: Vec<Piece> = Vec::new();
    let mut put = |kind: &'static str, text: &str| match out.last_mut() {
        Some(p) if p.kind == kind => p.text.push_str(text),
        _ => out.push(Piece {
            kind,
            text: text.to_string(),
        }),
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && same(i, j) {
            put("same", b[j]);
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || long[i + 1][j] >= long[i][j + 1]) {
            put("out", a[i]);
            i += 1;
        } else {
            put("in", b[j]);
            j += 1;
        }
    }
    out
}

/// The changes as {was, now} pairs, for a list to read.
fn pairs(pieces: &[Piece]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut open = false;
    for p in pieces {
        if p.kind == "same" {
            open = false;
            continue;
        }
        if !open {
            out.push(Default::default());
            open = true;
        }
        if let Some(last) = out.last_mut() {
            let side = if p.kind == "out" {
                &mut last.0
            } else {
                &mut last.1
            };
            side.push_str(p.text.trim());
        }
    }
    out
}

/// Sentences of one line put together up to `most` of the model's pieces a part.
fn parts(
    text: &str,
    most: usize,
    length: &dyn Fn(&str) -> Result<usize, StepError>,
) -> Result<Vec<String>, StepError> {
    if length(text)? <= most {
        return Ok(vec![text.to_string()]);
    }
    let mut out: Vec<String> = Vec::new();
    let mut size = 0;
    for s in sentences(text) {
        let n = length(&s)?;
        // a "sentence" longer than a part (a list with no stops): cut at words
        let bits: Vec<String> = if n > most {
            let words: Vec<&str> = s.split_whitespace().collect();
            let each = (words.len() * most / n / 2).max(1);
            words.chunks(each).map(|w| w.join(" ")).collect()
        } else {
            vec![s]
        };
        for bit in bits {
            let n = length(&bit)?;
            match out.last_mut() {
                Some(last) if size + n <= most => {
                    last.push(' ');
                    last.push_str(&bit);
                    size += n;
                }
                _ => {
                    out.push(bit);
                    size = n;
                }
            }
        }
    }
    Ok(out)
}

/// Whether an answer is still the same text put right: not cut short, not run on.
fn sound(old: &str, new: &str) -> bool {
    let (a, b) = (
        old.split_whitespace().count() as f64,
        new.split_whitespace().count() as f64,
    );
    b >= (a * 0.6).floor() && b <= (a * 1.6).ceil() + 2.0
}

/// `text.proofread`.
pub struct Proofread {
    spec: StepSpec,
}

impl Proofread {
    pub fn new() -> Proofread {
        Proofread {
            spec: StepSpec::new("text.proofread", 1, Class::Cpu)
                .title("Proofread")
                .doc(
                    "Puts English spelling and grammar right with a small model on this computer (Google's, 118 MB, \
                     downloaded once), and lists every change. The file itself isn't touched: the corrected text \
                     comes out for the next node. English only; text in another language comes out as it was, and \
                     Note says so.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(text_in())
                .output(Port::new("text", PortType::Text).doc("the text put right"))
                .output(Port::new("changes", PortType::Json).doc("each change: {line, was, now}"))
                .output(Port::new("pieces", PortType::Json).doc(
                    "the whole text in runs of words, to show what changed: {kind: same, out or in; text}",
                ))
                .output(Port::new("note", PortType::Text).doc("why nothing was read, or empty"))
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for Proofread {
    fn default() -> Proofread {
        Proofread::new()
    }
}

#[async_trait::async_trait]
impl Step for Proofread {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn memo_extra(
        &self,
        _params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        file_text(resource, inputs, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let text = the_text(&ctx, &inputs)?;
        let note = not_english(&text);
        if text.trim().is_empty() || note.is_some() {
            return Ok(StepOutputs::default()
                .value("text", json!(text))
                .value("changes", json!([]))
                .value("pieces", json!([]))
                .value("note", json!(note.unwrap_or_default())));
        }
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let total = lines.len().max(1);
        let mut done = Vec::with_capacity(total);
        let (mut list, mut pieces): (Vec<Value>, Vec<Value>) = Default::default();
        for (i, line) in lines.into_iter().enumerate() {
            let cancel = ctx.cancel.clone();
            let old = line.clone();
            let new = blocking(&ctx, move || {
                put_right(&line, &|| cancel.is_cancelled(), &mut |_| {})
            })
            .await?;
            let mut diff = changes(&old, &new);
            for (was, now) in pairs(&diff) {
                list.push(json!({"line": i + 1, "was": was, "now": now}));
            }
            if i + 1 < total {
                match diff.last_mut() {
                    Some(p) if p.kind == "same" => p.text.push('\n'),
                    _ => diff.push(Piece {
                        kind: "same",
                        text: "\n".into(),
                    }),
                }
            }
            pieces.extend(diff.iter().map(|p| json!({"kind": p.kind, "text": p.text})));
            done.push(new);
            (ctx.progress)((i + 1) as f64 / total as f64);
        }
        Ok(StepOutputs::default()
            .value("text", json!(done.join("\n")))
            .value("changes", Value::Array(list))
            .value("pieces", Value::Array(pieces))
            .value("note", json!("")))
    }
}

/// One line put right; its spaces at either end stay. `say` is given the words as they are written.
fn put_right(
    line: &str,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<String, StepError> {
    let inside = line.trim();
    if !inside.chars().any(char::is_alphabetic) {
        say(line);
        return Ok(line.to_string());
    }
    let length = |t: &str| slm::length(Job::Proofread, t).map_err(|e| failed(&e));
    let mut out = Vec::new();
    for part in parts(inside, PROOFREAD_AT_ONCE, &length)? {
        let most = length(&part)? * 2 + 32;
        if !out.is_empty() {
            say(" ");
        }
        let new = slm::write(Job::Proofread, &part, most, stop, say).map_err(|e| failed(&e))?;
        out.push(if sound(&part, &new) { new } else { part });
    }
    Ok(line.replacen(inside, &out.join(" "), 1))
}

/// The language of `text` when it is one these models don't read (they were trained on English only): its name.
pub fn other_language(text: &str) -> Option<String> {
    let l = fusion_reads::lang::detect(text)?;
    not_english(text).map(|_| fusion_reads::lang::name(&l.tag).to_string())
}

/// A text the person typed, proofread or summarised at once, outside a workflow (`POST /api/write`, the app's
/// `write.rs`); `say` is given the words as they come. The text returned is the one to keep: a line the model lost
/// its way in stays as it was.
pub fn write(
    job: Job,
    text: &str,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<String, String> {
    if job != Job::Proofread {
        return summary(text.trim(), job, stop, say).map_err(|e| e.message);
    }
    let mut lines = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            say("\n");
        }
        if stop() {
            break;
        }
        lines.push(put_right(line, stop, say).map_err(|e| e.message)?);
    }
    Ok(lines.join("\n"))
}

// ------------------------------------------------------------------------------------------------ text.summarise

/// `text.summarise`.
pub struct Summarise {
    spec: StepSpec,
}

impl Summarise {
    pub fn new() -> Summarise {
        Summarise {
            spec: StepSpec::new("text.summarise", 1, Class::Cpu)
                .title("Summarise")
                .doc(
                    "Says what an English text is about, in a sentence or two or as key points, with a small model on \
                     this computer (Google's, 118 MB, downloaded once): no AI provider needed. The summary shows on \
                     the file's page and is found by search. A long text is read in parts and their summaries \
                     summarised. For other languages or your own instructions, use Prompt with a model from \
                     Settings › AI. A small model can get a detail wrong: check names and numbers against the text.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("summary", PortType::Text).doc("the summary (key points one a line)"))
                .output(Port::new("points", PortType::Json).doc("the key points, as a list"))
                .output(Port::new("note", PortType::Text).doc("why there is no summary, or empty"))
                .params(json!({"type": "object", "properties": {
                    "as": {"type": "string", "enum": ["short", "points"], "x-names": {"short": "A sentence or two",
                           "points": "Key points"}, "default": "short", "title": "Write it as"}
                }})),
        }
    }
}

impl Default for Summarise {
    fn default() -> Summarise {
        Summarise::new()
    }
}

/// The model's key points: one a line, their bullets off.
fn points(said: &str) -> Vec<String> {
    said.lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `say` is given the summary as it is written (not those of a long text's parts, which come before it).
fn summary(
    text: &str,
    job: Job,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<String, StepError> {
    let length = |t: &str| slm::length(job, t).map_err(|e| failed(&e));
    let mut text = text.to_string();
    loop {
        let some = parts(&text, SUMMARISE_AT_ONCE, &length)?;
        if let [one] = &some[..] {
            return slm::write(job, one, 512, stop, say).map_err(|e| failed(&e));
        }
        let each: Vec<String> = some
            .iter()
            .map(|p| slm::run(Job::Short, p, 512, stop).map_err(|e| failed(&e)))
            .collect::<Result<_, _>>()?;
        let next = each.join("\n");
        // (a summary is far shorter than its part, so this ends; if one ever isn't, stop here)
        if next.len() >= text.len() {
            return Ok(next);
        }
        text = next;
    }
}

#[async_trait::async_trait]
impl Step for Summarise {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn memo_extra(
        &self,
        _params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        file_text(resource, inputs, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let text = the_text(&ctx, &inputs)?.trim().to_string();
        let job = if ctx.params["as"].as_str() == Some("points") {
            Job::Points
        } else {
            Job::Short
        };
        let note = if text.is_empty() {
            Some("There is no text to summarise.".to_string())
        } else {
            not_english(&text)
        };
        if let Some(note) = note {
            return Ok(StepOutputs::default()
                .value("summary", json!(""))
                .value("points", json!([]))
                .value("note", json!(note)));
        }
        let cancel = ctx.cancel.clone();
        let said = blocking(&ctx, move || {
            summary(&text, job, &|| cancel.is_cancelled(), &mut |_| {})
        })
        .await?;
        let list = if job == Job::Points {
            points(&said)
        } else {
            Vec::new()
        };
        let said = if list.is_empty() {
            said
        } else {
            list.join("\n")
        };
        let mut out = StepOutputs::default();
        if !said.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "summary".into(),
                key: ctx.node.to_string(),
                data: Some(json!({"text": said, "points": list, "model": job.model_name()})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "summary".into(),
                text: said.clone(),
                derivative: Some(format!("summary:{}", ctx.node)),
                ..NewText::default()
            });
        }
        Ok(out
            .value("summary", json!(said))
            .value("points", json!(list))
            .value("note", json!("")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed_word_by_word() {
        let d = changes(
            "Their are severel typos in this sentance.",
            "There are several typos in this sentence.",
        );
        assert_eq!(
            pairs(&d),
            [
                ("Their".to_string(), "There".to_string()),
                ("severel".into(), "several".into()),
                ("sentance.".into(), "sentence.".into())
            ]
        );
        let kept = |skip: &str| {
            d.iter()
                .filter(|p| p.kind != skip)
                .map(|p| p.text.as_str())
                .collect::<String>()
        };
        assert_eq!(kept("out"), "There are several typos in this sentence.");
        assert_eq!(kept("in"), "Their are severel typos in this sentance.");
        assert!(pairs(&changes("the same", "the same")).is_empty());
    }

    #[test]
    fn long_text_in_parts() {
        let length = |t: &str| Ok(t.split_whitespace().count());
        let text = "One two three. Four five six. Seven eight nine ten.";
        assert_eq!(parts(text, 100, &length).unwrap(), [text]);
        assert_eq!(
            parts(text, 6, &length).unwrap(),
            ["One two three. Four five six.", "Seven eight nine ten."]
        );
        let list = "a ".repeat(50);
        assert!(
            parts(&list, 10, &length)
                .unwrap()
                .iter()
                .all(|p| p.split_whitespace().count() <= 10)
        );
    }

    #[test]
    fn an_answer_that_isnt_the_text_is_refused() {
        assert!(sound("She go to school.", "She goes to school."));
        assert!(!sound(
            "one two three four five six seven eight nine ten",
            "one"
        ));
        assert!(!sound("Hello there", &"again ".repeat(30)));
    }

    #[test]
    fn other_languages_are_left_alone() {
        assert!(
            not_english("Their are severel typos in this sentance, dont you think so to?")
                .is_none()
        );
        assert!(
            not_english(
                "Der Stadtrat hat am Dienstag beschlossen, eine neue Bibliothek im Zentrum der Stadt zu bauen."
            )
            .is_some()
        );
    }

    #[test]
    fn key_points_without_bullets() {
        assert_eq!(points("- One\n* Two\n\n• Three"), ["One", "Two", "Three"]);
    }
}
