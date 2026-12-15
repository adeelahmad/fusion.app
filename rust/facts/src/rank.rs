//! Reranking (ADR-119): a question, and the passages search by meaning finds for it stacked one above another (its
//! own passage, the one it was asked about, among them); the owner picks the one that answers it best, or none.
//! Each pick is a row of the owner's `reranking` dataset (query, the passage picked, the passages not picked), and
//! every pick, change and take-back is kept (`facts_rank_log`).

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::rag;
use pycompat::Py;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::schema;
use crate::store::{self, Kind, i, in_txn, lookup_error, now, objs, t, value_error};
use crate::text;

/// The dataset the picks go in.
pub const DATASET: &str = "reranking";
/// How many passages are stacked for one question.
pub const CANDIDATES: usize = 5;
/// The most questions put up at once.
pub const MOST: usize = 200;

/// A passage put up for a question.
#[derive(Debug, Clone, PartialEq)]
pub struct Cand {
    pub r#ref: String,
    pub text: String,
    pub resource: Option<i64>,
    pub recording: Option<i64>,
    pub score: f64,
    /// The passage the question was asked about.
    pub own: bool,
}

impl Cand {
    fn json(&self) -> Value {
        json!({
            "ref": self.r#ref, "text": self.text,
            "resource": self.resource.map(|r| format!("x{r}")),
            "recording": self.recording.map(|m| format!("m{m}")),
            "score": (self.score * 1000.0).round() / 1000.0, "own": self.own,
        })
    }
}

/// What a question is put up with: where to look, and how.
pub trait Finder {
    /// The model, as lineage records it.
    fn model(&self) -> String;
    /// The passages closest in meaning to `query`, best first.
    fn find(&self, query: &str, k: usize) -> Result<Vec<Cand>>;
}

/// Search by meaning as the app has it: recordings' passages and files' passages, through the adapter in use.
pub struct Meaning<'a> {
    pub st: &'a std::sync::Arc<Store>,
    pub emb: &'a rag::Embedder,
}

impl Finder for Meaning<'_> {
    fn model(&self) -> String {
        self.emb.id.clone()
    }

    fn find(&self, query: &str, k: usize) -> Result<Vec<Cand>> {
        let mut out: Vec<Cand> = Vec::new();
        if rag::has_vectors(&self.emb.home, &self.emb.id, None) {
            let hits = rag::search_ids(self.st, None, self.emb, query, k, 2)?;
            if let Py::List(hits) = hits {
                for h in hits {
                    let v = pycompat::to_json(&h);
                    let (Some(m), Some(text)) = (v["media_id"].as_i64(), v["text"].as_str()) else {
                        continue;
                    };
                    out.push(Cand {
                        r#ref: format!(
                            "m{m}:{}-{}",
                            v["first"].as_i64().unwrap_or(0),
                            v["last"].as_i64().unwrap_or(0)
                        ),
                        text: text.to_string(),
                        resource: None,
                        recording: Some(m),
                        score: v["score"].as_f64().unwrap_or(0.0),
                        own: false,
                    });
                }
            }
        }
        for h in fusion_reads::rag_texts::search(self.st, self.emb, query, k, 2)? {
            out.push(Cand {
                r#ref: format!("x{}:{}", h.resource_id, short(&h.text)),
                text: h.text,
                resource: Some(h.resource_id),
                recording: h.media_id,
                score: h.score,
                own: false,
            });
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(out)
    }
}

fn short(text: &str) -> String {
    let d = Sha256::digest(text.as_bytes());
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// Whether two passages are the same place: one recording's overlapping lines, or one file's overlapping words.
fn same_place(own: &Cand, c: &Cand) -> bool {
    let lines = |r: &str| -> Option<(i64, i64, i64)> {
        let (m, span) = r.strip_prefix('m')?.split_once(':')?;
        let (a, b) = span.split_once('-')?;
        Some((m.parse().ok()?, a.parse().ok()?, b.parse().ok()?))
    };
    if let (Some((m1, a1, b1)), Some((m2, a2, b2))) = (lines(&own.r#ref), lines(&c.r#ref)) {
        return m1 == m2 && a1 <= b2 && a2 <= b1;
    }
    own.resource.is_some() && own.resource == c.resource && text::overlap(&own.text, &c.text) >= 0.6
}

/// The passages stacked for a question: its own passage (when it has one) among the nearest others, in an order
/// that doesn't give it away (fixed by the question, so a reload shows the same).
pub fn stack(f: &dyn Finder, query: &str, own: Option<Cand>) -> Result<Vec<Cand>> {
    let mut found = f.find(query, CANDIDATES * 3)?;
    let mut out: Vec<Cand> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(o) = &own {
        found.retain(|c| !same_place(o, c));
    }
    for c in found {
        let key = c.text.trim().to_lowercase();
        if seen.insert(key) {
            out.push(c);
        }
        if out.len() + usize::from(own.is_some()) >= CANDIDATES {
            break;
        }
    }
    if let Some(o) = own {
        let at = Sha256::digest(query.as_bytes())[0] as usize % (out.len() + 1);
        out.insert(at, o);
    }
    Ok(out)
}

/// What to put up: questions by number, every question of resources, or words typed.
#[derive(Debug, Default, Clone)]
pub struct Ask {
    /// Every question found or added that isn't put up yet.
    pub all: bool,
    pub questions: Vec<i64>,
    pub resources: Vec<i64>,
    pub query: Option<String>,
}

fn log(
    db: &mut fusion_catalogue::store::Db,
    rank: i64,
    version: i64,
    action: &str,
    before: Value,
    after: Value,
    who: (&str, &str),
) -> Result<()> {
    db.execute(
        "INSERT INTO facts_rank_log(rank_id, version, action, before, after, by, via, at) VALUES (?, ?, ?, ?, ?, ?, \
         ?, ?)",
        &[
            i(rank),
            i(version),
            t(action),
            t(&before.to_string()),
            t(&after.to_string()),
            t(who.0),
            t(who.1),
            Py::Float(now()),
        ],
    )?;
    Ok(())
}

fn put(
    st: &Store,
    question: Option<i64>,
    query: &str,
    answer: Option<&str>,
    cands: &[Cand],
    model: &str,
    who: (&str, &str),
) -> Result<i64> {
    let list = Value::Array(cands.iter().map(Cand::json).collect());
    in_txn(st, |db| {
        let at = now();
        db.execute(
            "INSERT INTO facts_ranks(question_id, query, answer, candidates, model, created, updated) VALUES (?, ?, \
             ?, ?, ?, ?, ?)",
            &[
                question.map_or(Py::None, i),
                t(query),
                answer.map_or(Py::None, t),
                t(&list.to_string()),
                t(model),
                Py::Float(at),
                Py::Float(at),
            ],
        )?;
        let id = db
            .first("SELECT last_insert_rowid()", &[])?
            .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .ok_or_else(|| value_error("nothing was put in"))?;
        log(
            db,
            id,
            1,
            "asked",
            Value::Null,
            json!({"candidates": cands.len()}),
            who,
        )?;
        Ok(id)
    })
}

/// The questions put up (those already up are left as they are): how many were put up, and how many had no other
/// passage to compare with.
pub fn make(st: &Store, f: &dyn Finder, ask: &Ask, who: (&str, &str)) -> Result<Value> {
    schema::ensure(st)?;
    let mut ids: Vec<i64> = ask.questions.clone();
    for r in &ask.resources {
        for q in store::list(st, *r, Kind::Question, false)? {
            if let Some(id) = q.get("id").and_then(Value::as_i64) {
                ids.push(id);
            }
        }
    }
    if ask.all {
        ids.extend(st.with(|db| {
            Ok(objs(
                db,
                "SELECT id FROM facts_items WHERE kind = 'question' AND state IN ('auto', 'edited', 'added') \
                 ORDER BY id",
                &[],
            )?
            .iter()
            .filter_map(|o| o.get("id").and_then(Value::as_i64))
            .collect::<Vec<i64>>())
        })?);
    }
    let up: HashSet<i64> = st.with(|db| {
        Ok(objs(
            db,
            "SELECT question_id FROM facts_ranks WHERE question_id IS NOT NULL",
            &[],
        )?
        .iter()
        .filter_map(|o| o.get("question_id").and_then(Value::as_i64))
        .collect())
    })?;
    let mut seen = HashSet::new();
    ids.retain(|q| !up.contains(q) && seen.insert(*q));
    if ids.is_empty() && ask.query.as_deref().is_none_or(|q| q.trim().is_empty()) {
        return Err(value_error(
            "nothing new to put up: choose questions or resources with questions not ranked yet, or type one",
        ));
    }
    let model = f.model();
    let (mut made, mut alone) = (0usize, 0usize);
    let mut first: Option<i64> = None;
    for qid in ids.into_iter().take(MOST) {
        let Some(q) = store::item(st, qid)? else {
            return Err(lookup_error(format!("there's no question {qid}")));
        };
        if q.get("kind").and_then(Value::as_str) != Some("question") {
            return Err(value_error(format!("{qid} is a fact, not a question")));
        }
        let text_of = |k: &str| q.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let own = (q.get("source").and_then(Value::as_str) == Some("model")).then(|| Cand {
            r#ref: text_of("passage"),
            text: text_of("context"),
            resource: q.get("resource_id").and_then(Value::as_i64),
            recording: q.get("media_id").and_then(Value::as_i64),
            score: 1.0,
            own: true,
        });
        let cands = stack(f, &text_of("text"), own)?;
        if cands.len() < 2 {
            alone += 1;
            continue;
        }
        let answer = text_of("answer");
        let id = put(
            st,
            Some(qid),
            &text_of("text"),
            (!answer.is_empty()).then_some(answer.as_str()),
            &cands,
            &model,
            who,
        )?;
        first.get_or_insert(id);
        made += 1;
    }
    if let Some(query) = ask
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let cands = stack(f, query, None)?;
        if cands.len() < 2 {
            alone += 1;
        } else {
            let id = put(st, None, query, None, &cands, &model, who)?;
            first.get_or_insert(id);
            made += 1;
        }
    }
    Ok(json!({"made": made, "alone": alone, "first": first}))
}

fn rank_json(o: &Map<String, Value>) -> Value {
    let cands = o
        .get("candidates")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Array(Vec::new()));
    json!({
        "id": o.get("id"), "question": o.get("question_id"), "query": o.get("query"), "answer": o.get("answer"),
        "candidates": cands, "picked": o.get("picked"), "state": o.get("state"), "model": o.get("model"),
        "version": o.get("version"), "updated": o.get("updated"),
    })
}

const COLS: &str =
    "id, question_id, query, answer, candidates, picked, state, model, version, updated";

/// One put up.
pub fn get(st: &Store, id: i64) -> Result<Option<Value>> {
    if !schema::here(st)? || schema::version(st)? < 2 {
        return Ok(None);
    }
    st.with(|db| {
        Ok(objs(
            db,
            &format!("SELECT {COLS} FROM facts_ranks WHERE id = ?"),
            &[i(id)],
        )?
        .first()
        .map(rank_json))
    })
}

/// The next waiting (oldest first), and how many there are of each.
pub fn next(st: &Store, n: usize) -> Result<Value> {
    if !schema::here(st)? || schema::version(st)? < 2 {
        return Ok(
            json!({"ranks": [], "counts": {"waiting": 0, "answered": 0, "none": 0, "skipped": 0}}),
        );
    }
    st.with(|db| {
        let ranks: Vec<Value> = objs(
            db,
            &format!("SELECT {COLS} FROM facts_ranks WHERE state = 'waiting' ORDER BY id LIMIT ?"),
            &[i(n as i64)],
        )?
        .iter()
        .map(rank_json)
        .collect();
        let count = |w: &str| -> Result<i64> {
            Ok(db
                .first(&format!("SELECT COUNT(*) FROM facts_ranks WHERE {w}"), &[])?
                .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
                .unwrap_or(0))
        };
        Ok(json!({"ranks": ranks, "counts": {
            "waiting": count("state = 'waiting'")?,
            "answered": count("state = 'answered' AND picked >= 0")?,
            "none": count("state = 'answered' AND picked = -1")?,
            "skipped": count("state = 'skipped'")?,
        }}))
    })
}

/// What the owner said: the passage picked (its index), -1 none of them, `skip`, or None to take it back.
pub fn pick(
    st: &Store,
    id: i64,
    pick: Option<i64>,
    skip: bool,
    who: (&str, &str),
) -> Result<Value> {
    let Some(r) = get(st, id)? else {
        return Err(lookup_error(format!("there's no ranking {id}")));
    };
    let n = r["candidates"].as_array().map_or(0, Vec::len) as i64;
    if let Some(p) = pick
        && !(p == -1 || (0..n).contains(&p))
    {
        return Err(value_error(format!(
            "pick: 0 to {} (the passage's place), or -1 for none of them",
            n - 1
        )));
    }
    let (state, picked, action) = match (skip, pick) {
        (true, _) => ("skipped", Py::None, "skipped"),
        (false, Some(-1)) => ("answered", i(-1), "none"),
        (false, Some(p)) => ("answered", i(p), "picked"),
        (false, None) => ("waiting", Py::None, "taken back"),
    };
    let before = json!({"picked": r["picked"], "state": r["state"]});
    let after = json!({"picked": pycompat::to_json(&picked), "state": state});
    if before == after {
        return Ok(r);
    }
    let v = r["version"].as_i64().unwrap_or(1) + 1;
    in_txn(st, |db| {
        db.execute(
            "UPDATE facts_ranks SET picked = ?, state = ?, version = ?, updated = ? WHERE id = ?",
            &[picked.clone(), t(state), i(v), Py::Float(now()), i(id)],
        )?;
        log(db, id, v, action, before.clone(), after.clone(), who)
    })?;
    get(st, id)?.ok_or_else(|| lookup_error(format!("there's no ranking {id}")))
}

/// Every pick of one, oldest first.
pub fn history(st: &Store, id: i64) -> Result<Vec<Value>> {
    if get(st, id)?.is_none() {
        return Err(lookup_error(format!("there's no ranking {id}")));
    }
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT version, action, before, after, by, via, at FROM facts_rank_log WHERE rank_id = ? ORDER BY id",
            &[i(id)],
        )?
        .into_iter()
        .map(|o| {
            let parse = |k: &str| {
                o.get(k)
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null)
            };
            json!({"version": o.get("version"), "action": o.get("action"), "before": parse("before"),
                   "after": parse("after"), "by": o.get("by"), "via": o.get("via"), "at": o.get("at")})
        })
        .collect())
    })
}

fn split_of(key: &str) -> &'static str {
    match Sha256::digest(key.as_bytes())[0] % 10 {
        0 => "test",
        1 => "validation",
        _ => "train",
    }
}

/// Every pick as a row of the `reranking` dataset (kind `rerank`): the question, the passage picked (`pos`) and the
/// passages not picked (`neg`), as sentence-transformers and FlagEmbedding read them. "None of them" is left out.
/// A row whose pick changed is dropped from the draft; frozen versions never change.
pub fn to_dataset(st: &Store) -> Result<Value> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    use fusion_datasets::store as ds;
    let ranks: Vec<Value> = if schema::here(st)? && schema::version(st)? >= 2 {
        st.with(|db| {
            Ok(objs(
                db,
                &format!("SELECT {COLS} FROM facts_ranks WHERE state = 'answered' AND picked >= 0 ORDER BY id"),
                &[],
            )?
            .iter()
            .map(rank_json)
            .collect())
        })?
    } else {
        Vec::new()
    };
    if ranks.is_empty() {
        return Ok(json!({"dataset": DATASET, "added": 0, "dropped": 0, "left_out": 0}));
    }
    let mut by_origin: std::collections::BTreeMap<(i64, Option<i64>), Vec<Example>> =
        Default::default();
    let mut digests: HashSet<String> = HashSet::new();
    let mut left_out = 0usize;
    for r in &ranks {
        let cands = r["candidates"].as_array().cloned().unwrap_or_default();
        let p = r["picked"].as_i64().unwrap_or(-1) as usize;
        let Some(pos) = cands.get(p) else {
            left_out += 1;
            continue;
        };
        let negs: Vec<&Value> = cands
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != p)
            .map(|(_, c)| c)
            .collect();
        let num = |v: &Value| v.as_str().and_then(|s| s[1..].parse::<i64>().ok());
        let recording = num(&pos["recording"]);
        let resource = match num(&pos["resource"]) {
            Some(r) => Some(r),
            None => match recording {
                Some(m) => fusion_resources::model::for_media(st, m).ok(),
                None => None,
            },
        };
        let Some(res) = resource else {
            left_out += 1;
            continue;
        };
        let query = r["query"].as_str().unwrap_or("").to_string();
        let pos_text = pos["text"].as_str().unwrap_or("").to_string();
        let mut row = Row::new("rerank", query.clone(), pos_text.clone());
        row.data = json!({
            "query": query, "pos": [pos_text], "neg": negs.iter().map(|c| c["text"].clone()).collect::<Vec<_>>(),
            "pos_ref": pos["ref"], "neg_refs": negs.iter().map(|c| c["ref"].clone()).collect::<Vec<_>>(),
            "own_picked": pos["own"], "question": r["question"], "answer": r["answer"], "rank": r["id"],
            "model": r["model"],
        });
        let mut trace = Trace::default();
        trace.step("rerank.pick@1");
        if let Some(m) = r["model"].as_str() {
            trace.models.insert("embed".into(), m.to_string());
        }
        let mut e = Example::new(row, At::default(), trace, Some(DATASET.to_string()));
        e.split = Some(split_of(&query).to_string());
        digests.insert(e.digest.clone());
        by_origin.entry((res, recording)).or_default().push(e);
    }
    let fresh = ds::find(st, DATASET)?.is_none();
    let (mut added, mut version) = (0usize, None);
    for ((res, media), examples) in &by_origin {
        let origin = ds::Origin {
            resource_id: *res,
            media_id: *media,
            run: None,
            flow: Some("reranking".into()),
        };
        let s = ds::stage(st, DATASET, examples, &origin, ds::KEPT)?;
        added += s.added;
        version = Some((s.version, s.version_id));
    }
    let d = ds::find(st, DATASET)?;
    if fresh && let Some(d) = &d {
        let mut changes = Map::new();
        changes.insert("title".into(), json!("Reranking"));
        changes.insert(
            "description".into(),
            json!(
                "Questions and the passage you picked as answering each best (pos), with the passages you didn't \
                 pick (neg), for training a reranker or an embedding model."
            ),
        );
        changes.insert("task".into(), json!("reranking"));
        ds::update(st, d.id, &changes)?;
    }
    let mut dropped = 0usize;
    if let (Some(d), Some((n, vid))) = (&d, version)
        && let Some(v) = ds::version(st, d.id, n)?
        && !v.frozen()
    {
        let stale: Vec<ds::Decision> = ds::members(st, vid, Some(ds::KEPT), None, 0, 1_000_000)?
            .iter()
            .filter(|m| m.get("kind").and_then(Value::as_str) == Some("rerank"))
            .filter_map(|m| m.get("digest").and_then(Value::as_str))
            .filter(|dg| !digests.contains(*dg))
            .map(|dg| ds::Decision {
                row: dg.to_string(),
                keep: false,
                note: Some("the pick changed".into()),
            })
            .collect();
        if !stale.is_empty() {
            dropped = ds::decide(st, &v, &stale, None, "owner")?.changed;
        }
    }
    Ok(
        json!({"dataset": DATASET, "version": version.map(|v| v.0), "added": added, "dropped": dropped,
              "left_out": left_out}),
    )
}
