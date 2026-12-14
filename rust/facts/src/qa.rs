//! Build Q&A (ADR-119): chosen resources read (when they weren't yet) and every question they answer, as it stands
//! now (the owner's changes and additions in, what they took out left out), put in the owner's `grounded-qa`
//! dataset: the question, its answer, the passage it was found in and where the answer starts there, as SQuAD and
//! extractive QA trainers read them. A row whose question changed is dropped from the draft; frozen versions never
//! change.

use std::collections::{BTreeMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::make::Target;
use crate::store::{self, Kind};

/// The dataset the questions go in.
pub const DATASET: &str = "grounded-qa";
/// The most resources one Build Q&A reads.
pub const MOST: usize = 500;

fn split_of(key: &str) -> &'static str {
    match Sha256::digest(key.as_bytes())[0] % 10 {
        0 => "test",
        1 => "validation",
        _ => "train",
    }
}

/// The questions of these resources staged in `grounded-qa`.
pub fn to_dataset(st: &Store, targets: &[Target]) -> Result<Value> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    use fusion_datasets::store as ds;
    let mut by_origin: BTreeMap<(i64, Option<i64>), Vec<Example>> = BTreeMap::new();
    let mut digests: HashSet<String> = HashSet::new();
    let mut questions = 0usize;
    let mut none: Vec<String> = Vec::new();
    for t in targets {
        let items = store::list(st, t.resource_id, Kind::Question, false)?;
        if items.is_empty() {
            none.push(
                t.media_id
                    .map_or_else(|| format!("x{}", t.resource_id), |m| format!("m{m}")),
            );
            continue;
        }
        let facts: BTreeMap<i64, String> = store::list(st, t.resource_id, Kind::Fact, true)?
            .iter()
            .filter_map(|f| Some((f.get("id")?.as_i64()?, f.get("text")?.as_str()?.to_string())))
            .collect();
        for q in &items {
            let s = |k: &str| q.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (question, answer, context) = (s("text"), s("answer"), s("context"));
            if answer.trim().is_empty() {
                continue;
            }
            // where the answer starts in the passage, in characters (SQuAD's answer_start), -1 when it isn't there
            let start = q
                .get("start")
                .and_then(Value::as_u64)
                .filter(|b| {
                    context
                        .get(*b as usize..)
                        .is_some_and(|rest| rest.starts_with(answer.as_str()))
                })
                .map(|b| b as usize)
                .or_else(|| context.find(answer.as_str()));
            let answer_start = start.map_or(-1, |b| context[..b].chars().count() as i64);
            let mut row = Row::new("qa", question.clone(), answer.clone());
            row.data = json!({
                "question": question, "answer": answer, "context": context, "answer_start": answer_start,
                "answers": {"text": [answer], "answer_start": [answer_start]},
                "fact": q.get("fact_id").and_then(Value::as_i64).and_then(|f| facts.get(&f)),
                "passage": s("passage"), "item": q.get("id"), "version": q.get("version"), "state": s("state"),
                "score": q.get("score"), "model": s("model"),
                "resource": format!("x{}", t.resource_id), "recording": t.media_id.map(|m| format!("m{m}")),
            });
            let mut trace = Trace::default();
            trace.step(if s("source") == "owner" {
                "qa.owner@1"
            } else {
                "facts.question@1"
            });
            if !s("model").is_empty() {
                trace.models.insert("qa".into(), s("model"));
            }
            let mut e = Example::new(row, At::default(), trace, Some(DATASET.to_string()));
            e.split = Some(split_of(&s("passage")).to_string());
            digests.insert(e.digest.clone());
            by_origin
                .entry((t.resource_id, t.media_id))
                .or_default()
                .push(e);
            questions += 1;
        }
    }
    let fresh = ds::find(st, DATASET)?.is_none();
    let (mut added, mut version) = (0usize, None);
    for ((res, media), examples) in &by_origin {
        let origin = ds::Origin {
            resource_id: *res,
            media_id: *media,
            run: None,
            flow: Some("build-qa".into()),
        };
        let s = ds::stage(st, DATASET, examples, &origin, ds::KEPT)?;
        added += s.added;
        version = Some((s.version, s.version_id));
    }
    let d = ds::find(st, DATASET)?;
    if fresh && let Some(d) = &d {
        let mut changes = Map::new();
        changes.insert("title".into(), json!("Grounded Q&A"));
        changes.insert(
            "description".into(),
            json!(
                "Questions your recordings and files answer, each with its answer and the passage it is in (context, \
                 answer_start), found by local models and checked against the text, with your changes. For training \
                 extractive question answering, or as grounded questions for evals."
            ),
        );
        changes.insert("task".into(), json!("question-answering"));
        ds::update(st, d.id, &changes)?;
    }
    // rows of these resources whose question changed or was taken out leave the draft
    let mut dropped = 0usize;
    let ours: HashSet<String> = targets
        .iter()
        .map(|t| format!("x{}", t.resource_id))
        .collect();
    if let (Some(d), Some((n, vid))) = (&d, version)
        && let Some(v) = ds::version(st, d.id, n)?
        && !v.frozen()
    {
        let stale: Vec<ds::Decision> = ds::members(st, vid, Some(ds::KEPT), None, 0, 1_000_000)?
            .iter()
            .filter(|m| m.get("kind").and_then(Value::as_str) == Some("qa"))
            .filter(|m| {
                m.get("data")
                    .and_then(|d| d.get("resource"))
                    .and_then(Value::as_str)
                    .is_some_and(|r| ours.contains(r))
            })
            .filter_map(|m| m.get("digest").and_then(Value::as_str))
            .filter(|dg| !digests.contains(*dg))
            .map(|dg| ds::Decision {
                row: dg.to_string(),
                keep: false,
                note: Some("the question changed or was taken out".into()),
            })
            .collect();
        if !stale.is_empty() {
            dropped = ds::decide(st, &v, &stale, None, "owner")?.changed;
        }
    }
    Ok(json!({
        "dataset": DATASET, "version": version.map(|v| v.0), "added": added, "dropped": dropped,
        "questions": questions, "without_questions": none,
    }))
}
