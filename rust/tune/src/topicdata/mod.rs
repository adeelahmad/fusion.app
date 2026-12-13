//! Datasets made about topics (ADR-092): the Topics page's word cloud, a topic's own page, and Generate.
//!
//! 1. **Topics** are the graph's ([`crate::sources::weighed`]: its things, the ontology's topics, its groups), in the
//!    namespace that's open (each namespace has its own catalogue), each weighed by how much of the library is about
//!    it.
//! 2. **A run** starts when the owner picks topics and presses Generate: each topic's passages of the library
//!    ([`crate::prefer::passages`]) are put, masked, into a dataset of their own, `topic-sources-<run>` (kind
//!    `passage`, `data.topic` the topic's key). The owner looks them over, and may change them in OpenRefine or Label
//!    Studio, which bring them back as a version of that dataset; the newest version, less the rows dropped, is what
//!    the models are grounded in.
//! 3. **Generate**: each model picked writes `samples` question-and-answer pairs about each topic, from the topic's
//!    passages (grounded) or from what's generally known (general), with the prompt the owner may change. The pairs,
//!    masked, go in `topic-data-<run>` (kind `chat_sft`, waiting for the owner's review), whose rows name their topics
//!    (`data.topics`), so the dataset shows on every chosen topic's page.
//!
//! Every model call goes through `fusion_reads::llm::Client::chat` (AI spend, budgets, ADR-065), counted as `topics`.

pub mod api;

use std::collections::{BTreeMap, HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use fusion_datasets::mask::MaskSpan;
use pycompat::Py;
use serde_json::{Value, json};

use crate::prefer::passages;
use crate::schema;
use crate::store::{Obj, in_txn, lookup_error, now, objs, value_error};

/// The flow name rows carry as their origin.
pub const FLOW: &str = "topic-data";
/// The passages each topic is grounded in, unless asked otherwise.
pub const PASSAGES: usize = 8;
/// The samples each model writes about each topic, unless asked otherwise.
pub const SAMPLES: usize = 5;
/// The most pairs asked of a model in one call.
pub const BATCH: usize = 5;

/// The prompt, as the owner may change it: `{n}` the pairs asked for, `{topic}` the topic, `{grounding}` the passages
/// and how to use them (or, for a general topic, to use what's generally known), `{passages}` the passages alone.
pub const PROMPT: &str = "Write {n} question-and-answer pairs for training a small assistant about this topic: {topic}

{grounding}

Each question should sound like something a person would really ask, and be specific. Each answer should be \
complete and correct, with no preamble. Reply with JSON only: [{\"question\": \"...\", \"answer\": \"...\"}]";

const GROUNDED: &str = "Use only these passages from the owner's own archive: every answer must be supported by them. \
Cite the passages each answer uses as [1], [2].\n\n{passages}";

const GENERAL: &str = "Use what is generally known about the topic.";

const SYSTEM: &str = "You write training data for a small assistant. You follow the instructions exactly and reply \
with JSON only.";

/// How a text is masked before it goes in a dataset (`(field, text)` → masked text and its spans).
pub type Mask<'a> = dyn Fn(&str, &str) -> (String, Vec<MaskSpan>) + 'a;

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(v: &str) -> Py {
    Py::Str(v.to_string())
}

fn q(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
}

fn int(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

fn text(o: &Obj, k: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn parsed(o: &Obj, k: &str) -> Value {
    o.get(k)
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null)
}

/// The dataset holding a run's passages.
pub fn sources_slug(run: i64) -> String {
    format!("topic-sources-{run}")
}

/// The dataset holding what the models wrote in a run.
pub fn data_slug(run: i64) -> String {
    format!("topic-data-{run}")
}

fn kind_of(r: &str) -> &'static str {
    match r.chars().next() {
        Some('e') => "thing",
        Some('t') => "topic",
        Some('g') => "group",
        _ => "words",
    }
}

// ------------------------------------------------------------------------------------------------ topics

/// The datasets made about each topic: topic key → run ids.
fn runs_by_topic(st: &Store) -> Result<HashMap<String, Vec<i64>>> {
    let mut out: HashMap<String, Vec<i64>> = HashMap::new();
    if !schema::here(st)? || schema::version(st)? < 4 {
        return Ok(out);
    }
    for r in q(
        st,
        "SELECT topic_ref, run_id FROM topic_run_topics ORDER BY run_id DESC",
        &[],
    )? {
        out.entry(text(&r, "topic_ref"))
            .or_default()
            .push(int(&r, "run_id").unwrap_or(0));
    }
    Ok(out)
}

/// Every topic of the open namespace for the word cloud and the grid: `{ref, name, text, kind, weight, runs}`, the
/// heaviest first; those with `filter` in their text.
pub fn cloud(st: &Store, filter: &str, limit: usize) -> Result<Vec<Value>> {
    let f = filter.trim().to_lowercase();
    let runs = runs_by_topic(st)?;
    let mut all = crate::sources::weighed(st, 5000)?;
    all.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.key.cmp(&b.key)));
    Ok(all
        .into_iter()
        .filter(|w| f.is_empty() || w.text.to_lowercase().contains(&f))
        .take(limit)
        .map(|w| {
            let n = runs.get(&w.key).map_or(0, Vec::len);
            json!({"ref": w.key, "name": w.name, "text": w.text, "kind": kind_of(&w.key),
                   "weight": w.weight, "runs": n})
        })
        .collect())
}

/// One topic, by its key (or `w:<words>`): `(name, text, weight)`.
pub fn find_topic(st: &Store, r: &str) -> Result<(String, String, i64)> {
    if let Some(words) = r.strip_prefix("w:") {
        let w = words.trim();
        if w.is_empty() {
            return Err(value_error("topic: some words after w:"));
        }
        return Ok((w.to_string(), w.to_string(), 0));
    }
    crate::sources::weighed(st, 100_000)?
        .into_iter()
        .find(|w| w.key == r)
        .map(|w| (w.name, w.text, w.weight))
        .ok_or_else(|| lookup_error(format!("there's no topic {r}")))
}

/// A topic's page: the topic, and every run about it with the datasets it made.
pub fn topic(st: &Store, r: &str) -> Result<Value> {
    let (name, text_, weight) = find_topic(st, r)?;
    let ids = runs_by_topic(st)?.remove(r).unwrap_or_default();
    let mut runs = Vec::new();
    for id in ids {
        runs.push(run_json(st, id)?);
    }
    Ok(
        json!({"ref": r, "name": name, "text": text_, "kind": kind_of(r), "weight": weight, "runs": runs}),
    )
}

// ------------------------------------------------------------------------------------------------ runs

fn run_row(st: &Store, id: i64) -> Result<Obj> {
    if !schema::here(st)? || schema::version(st)? < 4 {
        return Err(lookup_error(format!("there's no run {id}")));
    }
    q(st, "SELECT * FROM topic_runs WHERE id = ?", &[i(id)])?
        .into_iter()
        .next()
        .ok_or_else(|| lookup_error(format!("there's no run {id}")))
}

/// A dataset's summary for a run: its slug, title, newest version and counts (None while it has no rows).
fn dataset_summary(st: &Store, slug: &str) -> Result<Value> {
    use fusion_datasets::store as ds;
    let Some(d) = ds::find(st, slug)? else {
        return Ok(json!({"slug": slug, "title": slug, "version": null, "counts": null}));
    };
    let versions = ds::versions(st, d.id)?;
    let latest = versions.iter().max_by_key(|v| v.version);
    Ok(json!({
        "slug": d.slug, "title": d.title,
        "version": latest.map(|v| v.version),
        "state": latest.map(|v| v.state.clone()),
        "counts": match latest { Some(v) => ds::counts(st, v.id)?, None => Value::Null },
    }))
}

/// A run as the pages show it.
pub fn run_json(st: &Store, id: i64) -> Result<Value> {
    let r = run_row(st, id)?;
    let made = text(&r, "dataset");
    Ok(json!({
        "id": id,
        "topics": parsed(&r, "topics"),
        "state": text(&r, "state"),
        "settings": parsed(&r, "settings"),
        "sources": dataset_summary(st, &text(&r, "sources"))?,
        "dataset": if made.is_empty() { Value::Null } else { dataset_summary(st, &made)? },
        "made": int(&r, "made").unwrap_or(0),
        "error": r.get("error").cloned().unwrap_or(Value::Null),
        "created": r.get("created").cloned().unwrap_or(Value::Null),
        "updated": r.get("updated").cloned().unwrap_or(Value::Null),
    }))
}

/// The runs, newest first.
pub fn runs(st: &Store, limit: usize) -> Result<Vec<Value>> {
    if !schema::here(st)? || schema::version(st)? < 4 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for r in q(
        st,
        "SELECT id FROM topic_runs ORDER BY id DESC LIMIT ?",
        &[i(limit as i64)],
    )? {
        out.push(run_json(st, int(&r, "id").unwrap_or(0))?);
    }
    Ok(out)
}

fn describe(st: &Store, slug: &str, title: &str, about: &str, task: &str) -> Result<()> {
    use fusion_datasets::store as ds;
    if let Some(d) = ds::find(st, slug)? {
        let mut changes = serde_json::Map::new();
        changes.insert("title".into(), json!(title));
        changes.insert("description".into(), json!(about));
        changes.insert("task".into(), json!(task));
        ds::update(st, d.id, &changes)?;
    }
    Ok(())
}

fn names(topics: &[Value]) -> String {
    let all: Vec<&str> = topics.iter().filter_map(|x| x["name"].as_str()).collect();
    match all.len() {
        0 => "topics".into(),
        1..=3 => all.join(", "),
        n => format!("{} and {} more", all[..2].join(", "), n - 2),
    }
}

/// A run started: the topics' passages (`per_topic` each), masked, put in `topic-sources-<run>` for the owner to
/// look over. Its answer: the run.
pub fn begin(st: &Store, refs: &[String], per_topic: usize, mask: &Mask<'_>) -> Result<Value> {
    let mut picked: Vec<String> = Vec::new();
    for r in refs {
        let r = r.trim();
        if !r.is_empty() && !picked.iter().any(|x| x == r) {
            picked.push(r.to_string());
        }
    }
    if picked.is_empty() {
        return Err(value_error("topics: pick one topic or more"));
    }
    // dataset rows point at resources: a home that never had one made yet gets the table first
    fusion_resources::schema::ensure(st)?;
    let mut topics = Vec::new();
    for r in &picked {
        let (name, text_, _) = find_topic(st, r)?;
        topics.push(json!({"ref": r, "name": name, "text": text_}));
    }
    schema::ensure(st)?;
    let at = now();
    let id = in_txn(st, |db| {
        let id = db
            .execute(
                "INSERT INTO topic_runs(topics, sources, state, created, updated) VALUES (?, '', 'review', ?, ?)",
                &[t(&Value::Array(topics.clone()).to_string()), Py::Float(at), Py::Float(at)],
            )?
            .lastrowid;
        db.execute(
            "UPDATE topic_runs SET sources = ? WHERE id = ?",
            &[t(&sources_slug(id)), i(id)],
        )?;
        for r in &picked {
            db.execute(
                "INSERT OR IGNORE INTO topic_run_topics(run_id, topic_ref) VALUES (?, ?)",
                &[i(id), t(r)],
            )?;
        }
        Ok(id)
    })?;
    put_passages(st, id, &topics, per_topic, mask)?;
    run_json(st, id)
}

/// The topics' passages put in the run's sources dataset, masked; how many were new, and the digests of all found.
fn put_passages(
    st: &Store,
    id: i64,
    topics: &[Value],
    per_topic: usize,
    mask: &Mask<'_>,
) -> Result<(usize, HashSet<String>)> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    use fusion_datasets::store as ds;
    let slug = sources_slug(id);
    let mut put = 0usize;
    let mut found_now = HashSet::new();
    for tp in topics {
        let r = tp["ref"].as_str().unwrap_or("");
        let found = passages::for_topic(st, r, tp["text"].as_str().unwrap_or(r), per_topic.max(1))?;
        for p in found {
            let (body, pii) = mask("input", p["text"].as_str().unwrap_or(""));
            let mut row = Row::new("passage", body, String::new());
            row.pii = pii;
            row.data = json!({"topic": r, "topic_name": tp["name"], "ref": p["ref"],
                              "resource": p["resource"]});
            let mut trace = Trace::default();
            trace.step("topics.passages@1");
            // a recording's passage keeps where it is (lines and times), so the page can show and play it
            let at = passages::span(st, p["ref"].as_str().unwrap_or(""))?;
            let mut where_ = At::default();
            if let Some((_, lo, hi, t0, t1)) = at {
                (where_.idx0, where_.idx1, where_.t0, where_.t1) = (Some(lo), Some(hi), t0, t1);
            }
            let e = Example::new(row, where_, trace, Some(slug.clone()));
            found_now.insert(e.digest.clone());
            let origin = ds::Origin {
                resource_id: p["resource"].as_i64().unwrap_or(0),
                media_id: at.map(|a| a.0),
                run: Some(format!("topics:{id}")),
                flow: Some(FLOW.into()),
            };
            put += ds::stage(st, &slug, &[e], &origin, ds::KEPT)?.added;
        }
    }
    if put > 0 {
        describe(
            st,
            &slug,
            &format!("Sources: {}", names(topics)),
            "Passages of your own library about the topics picked on the Topics page: what the models are grounded \
             in when they write samples about them. Change them here, in OpenRefine or in Label Studio before you \
             generate; a row dropped isn't used.",
            "retrieval",
        )?;
    }
    Ok((put, found_now))
}

/// A run's passages found again (after a fix to how they're found, or once the library has more): the new ones are
/// added, kept, and the old ones not found now are dropped, so Generate uses only what's found now. A finished
/// version gets a new draft first. Its answer: `{added, dropped, run}`.
pub fn find_again(st: &Store, id: i64, per_topic: usize, mask: &Mask<'_>) -> Result<Value> {
    use fusion_datasets::store as ds;
    let r = run_row(st, id)?;
    let topics: Vec<Value> = serde_json::from_str::<Value>(&text(&r, "topics"))
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    if topics.is_empty() {
        return Err(value_error("this run has no topics"));
    }
    fusion_resources::schema::ensure(st)?;
    let (added, found_now) = put_passages(st, id, &topics, per_topic, mask)?;
    let mut dropped = 0usize;
    if let Some(d) = ds::find(st, &sources_slug(id))?
        && let Some(v) = ds::versions(st, d.id)?
            .into_iter()
            .max_by_key(|v| v.version)
        && !v.frozen()
    {
        let mut stale = Vec::new();
        let mut after = 0i64;
        loop {
            let page = ds::members(st, v.id, None, None, after, 2000)?;
            for m in &page {
                after = after.max(m["seq"].as_i64().unwrap_or(after));
                let digest = m["digest"].as_str().unwrap_or("");
                if m["state"].as_str() != Some(ds::DROPPED) && !found_now.contains(digest) {
                    stale.push(ds::Decision {
                        row: digest.to_string(),
                        keep: false,
                        note: Some("not found when the passages were found again".into()),
                    });
                }
            }
            if page.len() < 2000 {
                break;
            }
        }
        if !stale.is_empty() {
            dropped = ds::decide(st, &v, &stale, None, "fusion")?.changed;
        }
    }
    Ok(json!({"added": added, "dropped": dropped, "run": run_json(st, id)?}))
}

/// The passages a run is grounded in now: the sources dataset's newest version, less the rows dropped, by topic,
/// numbered from 1 in each.
pub fn grounding(st: &Store, run: i64) -> Result<BTreeMap<String, Vec<Value>>> {
    use fusion_datasets::store as ds;
    let r = run_row(st, run)?;
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let Some(d) = ds::find(st, &text(&r, "sources"))? else {
        return Ok(out);
    };
    let Some(v) = ds::versions(st, d.id)?
        .into_iter()
        .max_by_key(|v| v.version)
    else {
        return Ok(out);
    };
    let mut after = 0i64;
    loop {
        let page = ds::members(st, v.id, None, None, after, 2000)?;
        for m in &page {
            after = after.max(m["seq"].as_i64().unwrap_or(after));
            if m["state"].as_str() == Some(ds::DROPPED) {
                continue;
            }
            let body = m["input"].as_str().unwrap_or("").trim().to_string();
            if body.is_empty() {
                continue;
            }
            let topic = m["data"]["topic"].as_str().unwrap_or("").to_string();
            let list = out.entry(topic).or_default();
            list.push(json!({"n": list.len() + 1, "ref": m["data"]["ref"], "resource": m["data"]["resource"],
                             "text": body, "row": m["digest"], "state": m["state"]}));
        }
        if page.len() < 2000 {
            break;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ generate

/// What Generate asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// Model endpoints (`main`, an Ask endpoint's id).
    pub models: Vec<String>,
    /// Samples each model writes about each topic.
    pub samples: usize,
    /// From the topic's passages (else from what's generally known).
    pub grounded: bool,
    /// The prompt (empty: [`PROMPT`]).
    pub prompt: String,
}

impl Ask {
    pub fn to_json(&self) -> Value {
        json!({"models": self.models, "samples": self.samples, "grounded": self.grounded, "prompt": self.prompt})
    }
}

/// The prompt for one call: `{n}`, `{topic}`, `{grounding}`, `{passages}` filled in. Grounded, a prompt that names
/// neither `{grounding}` nor `{passages}` gets the passages at its end, so the owner's prompt can't drop them by
/// mistake.
pub fn fill(template: &str, n: usize, topic: &str, grounded: bool, numbered: &str) -> String {
    let template = if template.trim().is_empty() {
        PROMPT
    } else {
        template
    };
    let grounding = if grounded {
        GROUNDED.replace("{passages}", numbered)
    } else {
        GENERAL.to_string()
    };
    let mut out = template
        .replace("{n}", &n.to_string())
        .replace("{topic}", topic)
        .replace("{passages}", numbered);
    let had = out.contains("{grounding}");
    out = out.replace("{grounding}", &grounding);
    if grounded && !had && !template.contains("{passages}") {
        out = format!("{out}\n\n{grounding}");
    }
    out
}

/// The pairs in a model's reply: a JSON list of `{question, answer}` (or `{prompt|input|instruction,
/// response|output}`), the first list in it when there's text around it (a fenced block, a preamble).
pub fn parse_pairs(reply: &str) -> Vec<(String, String)> {
    let take = |v: &Value| -> Vec<(String, String)> {
        let list = match v {
            Value::Array(a) => a.clone(),
            Value::Object(o) => o
                .values()
                .find_map(|x| x.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        list.iter()
            .filter_map(|x| {
                let get = |ks: &[&str]| {
                    ks.iter()
                        .find_map(|k| x.get(*k).and_then(Value::as_str))
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                };
                Some((
                    get(&["question", "prompt", "input", "instruction", "q"])?,
                    get(&["answer", "response", "output", "a"])?,
                ))
            })
            .collect()
    };
    let s = reply.trim();
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return take(&v);
    }
    if let (Some(a), Some(b)) = (s.find('['), s.rfind(']'))
        && a < b
        && let Ok(v) = serde_json::from_str::<Value>(&s[a..=b])
    {
        return take(&v);
    }
    if let (Some(a), Some(b)) = (s.find('{'), s.rfind('}'))
        && a < b
        && let Ok(v) = serde_json::from_str::<Value>(&s[a..=b])
    {
        return take(&v);
    }
    Vec::new()
}

/// The passages an answer cites (`[n]`), of those it had.
fn cites(answer: &str, had: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let b = answer.as_bytes();
    let mut k = 0;
    while k < b.len() {
        if b[k] == b'[' {
            let mut e = k + 1;
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            if e > k + 1
                && e < b.len()
                && b[e] == b']'
                && let Ok(n) = answer[k + 1..e].parse::<usize>()
                && (1..=had).contains(&n)
                && !out.contains(&n)
            {
                out.push(n);
            }
            k = e;
        } else {
            k += 1;
        }
    }
    out
}

fn set_state(st: &Store, run: i64, state: &str, error: Option<&str>) -> Result<()> {
    in_txn(st, |db| {
        db.execute(
            "UPDATE topic_runs SET state = ?, error = ?, updated = ? WHERE id = ?",
            &[
                t(state),
                error.map_or(Py::None, t),
                Py::Float(now()),
                i(run),
            ],
        )
    })?;
    Ok(())
}

/// Generate: each model writes `samples` pairs about each of the run's topics (in calls of at most [`BATCH`]), and
/// the pairs, masked, go in `topic-data-<run>` to be looked over. `progress(done, total)` hears each call. Its
/// answer: the run.
pub fn generate(
    st: &Store,
    cfg: &Settings,
    home: &std::path::Path,
    run: i64,
    ask: &Ask,
    mask: &Mask<'_>,
    progress: &dyn Fn(usize, usize),
) -> Result<Value> {
    let r = run_row(st, run)?;
    if ask.models.is_empty() {
        return Err(value_error("models: pick one model or more"));
    }
    fusion_resources::schema::ensure(st)?;
    let samples = ask.samples.clamp(1, 500);
    let topics: Vec<Value> = parsed(&r, "topics").as_array().cloned().unwrap_or_default();
    let ground = if ask.grounded {
        grounding(st, run)?
    } else {
        BTreeMap::new()
    };
    if ask.grounded {
        let none: Vec<&str> = topics
            .iter()
            .filter(|tp| {
                ground
                    .get(tp["ref"].as_str().unwrap_or(""))
                    .is_none_or(Vec::is_empty)
            })
            .filter_map(|tp| tp["name"].as_str())
            .collect();
        if none.len() == topics.len() {
            return Err(value_error(
                "there are no passages to ground the samples in (none found, or all dropped): add some, or pick \
                 General topic",
            ));
        }
    }
    let slug = data_slug(run);
    in_txn(st, |db| {
        db.execute(
            "UPDATE topic_runs SET state = 'making', settings = ?, dataset = ?, error = NULL, updated = ? WHERE id = ?",
            &[t(&ask.to_json().to_string()), t(&slug), Py::Float(now()), i(run)],
        )
    })?;
    let calls_each = samples.div_ceil(BATCH);
    let total = calls_each * ask.models.len() * topics.len();
    let mut done = 0usize;
    let mut made = 0usize;
    let mut problems: Vec<String> = Vec::new();
    let out = (|| -> Result<()> {
        for endpoint in &ask.models {
            let mut chat = match crate::prefer::chat_for(cfg, home, endpoint) {
                Ok(c) => c,
                Err(e) => {
                    problems.push(format!("{endpoint}: {}", e.message));
                    done += calls_each * topics.len();
                    progress(done, total);
                    continue;
                }
            };
            for tp in &topics {
                let r = tp["ref"].as_str().unwrap_or("");
                let empty = Vec::new();
                let ps = if ask.grounded {
                    ground.get(r).unwrap_or(&empty)
                } else {
                    &empty
                };
                if ask.grounded && ps.is_empty() {
                    done += calls_each;
                    progress(done, total);
                    continue;
                }
                let numbered = passages::numbered(ps);
                let mut got = 0usize;
                let mut written: Vec<String> = Vec::new();
                let mut counted = 0usize;
                // a call or two more than needed, for replies that repeat earlier questions
                for call in 0..calls_each + 2 {
                    let n = samples.saturating_sub(got).min(BATCH);
                    if n == 0 {
                        break;
                    }
                    let mut prompt = fill(
                        &ask.prompt,
                        n,
                        tp["text"].as_str().unwrap_or(r),
                        ask.grounded,
                        &numbered,
                    );
                    if !written.is_empty() {
                        prompt.push_str("\n\nAlready written (write different ones):\n");
                        for w in written.iter().rev().take(40) {
                            prompt.push_str(&format!("- {w}\n"));
                        }
                    }
                    let reply = chat.chat(
                        &[("system", SYSTEM.to_string()), ("user", prompt)],
                        None,
                        "topics",
                    );
                    if call < calls_each {
                        counted += 1;
                        done += 1;
                        progress(done, total);
                    }
                    let reply = match reply {
                        Ok(x) => x,
                        Err(e) => {
                            problems.push(format!("{}: {}", chat.name(), e.message));
                            break;
                        }
                    };
                    let pairs: Vec<(String, String)> = parse_pairs(&reply)
                        .into_iter()
                        .filter(|(q, _)| !written.iter().any(|w| w.eq_ignore_ascii_case(q)))
                        .take(n)
                        .collect();
                    if pairs.is_empty() {
                        problems.push(format!(
                            "{}: its reply had no new question-and-answer pairs",
                            chat.name()
                        ));
                        continue;
                    }
                    written.extend(pairs.iter().map(|(q, _)| q.clone()));
                    let added = put_pairs(
                        st,
                        run,
                        &slug,
                        tp,
                        ps,
                        &pairs,
                        &chat.name(),
                        endpoint,
                        ask.grounded,
                        mask,
                    )?;
                    got += added;
                    made += added;
                }
                // calls not needed (or not made after an error) still count for the progress bar
                done += calls_each - counted;
                progress(done, total);
            }
        }
        Ok(())
    })();
    if let Err(e) = out {
        set_state(st, run, "failed", Some(&e.message))?;
        return Err(e);
    }
    let error = (!problems.is_empty()).then(|| {
        let mut p = problems.clone();
        p.dedup();
        p.truncate(5);
        p.join("; ")
    });
    if made == 0 {
        let why = error.unwrap_or_else(|| "the models wrote nothing".into());
        set_state(st, run, "failed", Some(&why))?;
        return Err(value_error(format!("no samples were made: {why}")));
    }
    in_txn(st, |db| {
        db.execute(
            "UPDATE topic_runs SET state = 'made', made = made + ?, error = ?, updated = ? WHERE id = ?",
            &[i(made as i64), error.as_deref().map_or(Py::None, t), Py::Float(now()), i(run)],
        )
    })?;
    describe(
        st,
        &slug,
        &format!("{}: samples by models", names(&topics)),
        &format!(
            "Questions and answers about {} written by models ({}){}. Look them over, then freeze and export \
             them for supervised fine-tuning of a chat model.",
            names(&topics),
            ask.models.join(", "),
            if ask.grounded {
                ", grounded in passages of your own library"
            } else {
                ", from what's generally known"
            }
        ),
        "chat",
    )?;
    run_json(st, run)
}

#[expect(
    clippy::too_many_arguments,
    reason = "each is a different part of one model's pairs"
)]
fn put_pairs(
    st: &Store,
    run: i64,
    slug: &str,
    tp: &Value,
    ps: &[Value],
    pairs: &[(String, String)],
    model: &str,
    endpoint: &str,
    grounded: bool,
    mask: &Mask<'_>,
) -> Result<usize> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    use fusion_datasets::store as ds;
    let r = tp["ref"].as_str().unwrap_or("");
    let split = match crate::store::split_of(&format!("topics:{r}")) {
        "test" => "test",
        "val" => "validation",
        _ => "train",
    };
    let mut put = 0;
    for (question, answer) in pairs {
        let (qm, mut pii) = mask("input", question);
        let (am, more) = mask("output", answer);
        pii.extend(more);
        let cited = if grounded {
            cites(answer, ps.len())
        } else {
            Vec::new()
        };
        let used: Vec<Value> = cited
            .iter()
            .filter_map(|n| ps.get(n - 1))
            .map(|p| json!({"n": p["n"], "ref": p["ref"]}))
            .collect();
        let mut row = Row::new("chat_sft", qm, am);
        row.pii = pii;
        row.data = json!({
            "topics": [r], "topic": {"ref": r, "name": tp["name"]}, "run": run,
            "model": model, "endpoint": endpoint, "grounded": grounded, "cites": used,
        });
        let mut trace = Trace::default();
        trace.step("topics.generate@1");
        trace.models.insert("writer".into(), model.to_string());
        let mut e = Example::new(row, At::default(), trace, Some(slug.to_string()));
        e.split = Some(split.to_string());
        let resource = cited
            .iter()
            .filter_map(|n| ps.get(n - 1))
            .chain(ps.iter())
            .find_map(|p| p["resource"].as_i64())
            .filter(|_| grounded)
            .unwrap_or(0);
        let origin = ds::Origin {
            resource_id: resource,
            media_id: None,
            run: Some(format!("topics:{run}")),
            flow: Some(FLOW.into()),
        };
        put += ds::stage(st, slug, &[e], &origin, ds::REVIEW)?.added;
    }
    Ok(put)
}
