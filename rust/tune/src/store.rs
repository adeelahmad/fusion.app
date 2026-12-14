//! The pairs, the answers and the adapters in the catalogue (`fusion_tune`, [`crate::schema`]).

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::pick::{Picked, pair_key};
use crate::schema;

pub type Obj = Map<String, Value>;

pub fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub fn lookup_error(m: impl Into<String>) -> PyError {
    PyError::new("LookupError", m)
}

pub fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub fn blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn unblob(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

pub(crate) fn objs(db: &Db, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    Ok(db
        .all(sql, args)?
        .into_iter()
        .map(|r| {
            r.names
                .iter()
                .zip(r.values.iter())
                .map(|(n, v)| (n.clone(), pycompat::to_json(v)))
                .collect()
        })
        .collect())
}

/// `f` in one transaction: committed when it returns Ok, rolled back otherwise.
pub fn in_txn<T>(st: &Store, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
    st.with(|db| match f(db) {
        Ok(out) => {
            db.commit()?;
            Ok(out)
        }
        Err(e) => {
            let _ = db.rollback();
            Err(e)
        }
    })
}

/// An answer: similar, not similar, or skipped (asked, not counted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Similar,
    NotSimilar,
    Skipped,
}

impl Label {
    pub fn parse(s: &str) -> Option<Label> {
        match s
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-'], "_")
            .as_str()
        {
            "similar" | "yes" | "1" | "true" => Some(Label::Similar),
            "not_similar" | "no" | "0" | "false" => Some(Label::NotSimilar),
            "skip" | "skipped" => Some(Label::Skipped),
            _ => None,
        }
    }

    pub fn code(self) -> i64 {
        match self {
            Label::Similar => 1,
            Label::NotSimilar => 0,
            Label::Skipped => -1,
        }
    }

    pub fn name_of(code: i64) -> &'static str {
        match code {
            1 => "similar",
            0 => "not_similar",
            _ => "skipped",
        }
    }
}

/// Every pair key asked about (either way round is one).
pub fn seen(st: &Store) -> Result<HashSet<String>> {
    if !schema::here(st)? {
        return Ok(HashSet::new());
    }
    st.with(|db| {
        Ok(db
            .all("SELECT pair_key FROM tune_pairs", &[])?
            .into_iter()
            .filter_map(|r| match r.values.into_iter().next() {
                Some(Py::Str(s)) => Some(s),
                _ => None,
            })
            .collect())
    })
}

/// The pairs picked, put in (one already there is left as it is): their ids, in order.
pub fn put_picked(st: &Store, picked: &[Picked], model: &str, adapter: &str) -> Result<Vec<i64>> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        let mut ids = Vec::new();
        for p in picked {
            let key = pair_key(&p.a.key, &p.b.key, p.topic);
            db.execute(
                "INSERT INTO tune_pairs(pair_key, a_ref, a_text, b_ref, b_text, b_kind, why, model, a_vec, b_vec, \
                 score, adapter, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(pair_key) DO NOTHING",
                &[
                    t(&key),
                    t(&p.a.key),
                    t(&p.a.text),
                    t(&p.b.key),
                    t(&p.b.text),
                    t(if p.topic { "topic" } else { "passage" }),
                    t(p.why.name()),
                    t(model),
                    Py::Bytes(blob(&p.a.vec)),
                    Py::Bytes(blob(&p.b.vec)),
                    Py::Float(f64::from(p.score)),
                    t(adapter),
                    Py::Float(now()),
                ],
            )?;
            if let Some(r) = db.first("SELECT id FROM tune_pairs WHERE pair_key = ?", &[t(&key)])?
                && let Some(id) = r.values.first().and_then(fusion_catalogue::store::as_i64)
            {
                ids.push(id);
            }
        }
        Ok(ids)
    })
}

/// A pair as the API shows it (no vectors).
pub fn pair_json(o: &Obj) -> Value {
    let g = |k: &str| o.get(k).cloned().unwrap_or(Value::Null);
    let label = o.get("label").and_then(Value::as_i64);
    json!({
        "id": g("id"),
        "a": {"ref": g("a_ref"), "text": g("a_text")},
        "b": {"ref": g("b_ref"), "text": g("b_text"), "kind": g("b_kind")},
        "why": g("why"),
        "score": g("score"),
        "adapter": g("adapter"),
        "task": g("task_id"),
        "label": label.map(Label::name_of),
        "by": g("by"),
        "via": g("via"),
        "created": g("created"),
    })
}

const PAIR_COLS: &str = "p.id, p.a_ref, p.a_text, p.b_ref, p.b_text, p.b_kind, p.why, p.score, p.adapter, p.task_id, \
                         p.created, l.label, l.by, l.via, l.at";

/// Pairs by state (`waiting`: no answer yet; `answered`; anything else: all), newest first, after id `before`.
pub fn pairs(st: &Store, state: &str, limit: i64, before: Option<i64>) -> Result<Vec<Obj>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let cond = match state {
        "waiting" => " AND l.pair_id IS NULL",
        "answered" => " AND l.pair_id IS NOT NULL",
        _ => "",
    };
    st.with(|db| {
        objs(
            db,
            &format!(
                "SELECT {PAIR_COLS} FROM tune_pairs p LEFT JOIN tune_labels l ON l.pair_id = p.id WHERE p.id < ?{cond} \
                 ORDER BY p.id DESC LIMIT ?"
            ),
            &[i(before.unwrap_or(i64::MAX)), i(limit.clamp(1, 1000))],
        )
    })
}

pub fn pair(st: &Store, id: i64) -> Result<Option<Obj>> {
    if !schema::here(st)? {
        return Ok(None);
    }
    st.with(|db| {
        Ok(objs(
            db,
            &format!(
                "SELECT {PAIR_COLS} FROM tune_pairs p LEFT JOIN tune_labels l ON l.pair_id = p.id WHERE p.id = ?"
            ),
            &[i(id)],
        )?
        .into_iter()
        .next())
    })
}

/// An answer recorded (a newer one replaces it).
pub fn label(st: &Store, pair_id: i64, label: Label, by: &str, via: &str) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        if db
            .first("SELECT 1 FROM tune_pairs WHERE id = ?", &[i(pair_id)])?
            .is_none()
        {
            return Err(lookup_error(format!("there's no pair {pair_id}")));
        }
        db.execute(
            "INSERT INTO tune_labels(pair_id, label, by, via, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(pair_id) DO \
             UPDATE SET label = excluded.label, by = excluded.by, via = excluded.via, at = excluded.at",
            &[i(pair_id), i(label.code()), t(by), t(via), Py::Float(now())],
        )?;
        log(db, pair_id, Some(label), by, via)?;
        Ok(())
    })
}

/// An answer taken back (the owner's undo): the pair waits again.
pub fn unlabel(st: &Store, pair_id: i64) -> Result<()> {
    unlabel_by(st, pair_id, "owner", "api")
}

/// [`unlabel`], saying who took it back and how (the audit trail keeps it).
pub fn unlabel_by(st: &Store, pair_id: i64, by: &str, via: &str) -> Result<()> {
    if !schema::here(st)? {
        return Err(lookup_error(format!("there's no pair {pair_id}")));
    }
    schema::ensure(st)?;
    in_txn(st, |db| {
        let had = db
            .first("SELECT 1 FROM tune_labels WHERE pair_id = ?", &[i(pair_id)])?
            .is_some();
        db.execute("DELETE FROM tune_labels WHERE pair_id = ?", &[i(pair_id)])?;
        if had {
            log(db, pair_id, None, by, via)?;
        }
        Ok(())
    })
}

/// One line of the audit trail (ADR-117): an answer given, or taken back (`None`), in the order they came.
fn log(db: &mut Db, pair_id: i64, label: Option<Label>, by: &str, via: &str) -> Result<()> {
    db.execute(
        "INSERT INTO tune_label_log(pair_id, label, by, via, at) VALUES (?, ?, ?, ?, ?)",
        &[
            i(pair_id),
            label.map_or(Py::None, |l| i(l.code())),
            t(by),
            t(via),
            Py::Float(now()),
        ],
    )?;
    Ok(())
}

/// Every answer given about a pair and taken back, oldest first (the audit trail).
pub fn history(st: &Store, pair_id: i64) -> Result<Vec<Value>> {
    if schema::version(st)? < 6 {
        return Ok(Vec::new());
    }
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT label, by, via, at FROM tune_label_log WHERE pair_id = ? ORDER BY id",
            &[i(pair_id)],
        )?
        .into_iter()
        .map(|o| {
            let label = o.get("label").and_then(Value::as_i64);
            json!({
                "answer": label.map_or("taken back", Label::name_of),
                "by": o.get("by"),
                "via": o.get("via"),
                "at": o.get("at"),
            })
        })
        .collect())
    })
}

/// How many pairs and answers there are.
pub fn counts(st: &Store) -> Result<Value> {
    if !schema::here(st)? {
        return Ok(
            json!({"pairs": 0, "waiting": 0, "similar": 0, "not_similar": 0, "skipped": 0, "graph": 0}),
        );
    }
    st.with(|db| {
        let n = |sql: &str| -> Result<i64> {
            Ok(db
                .first(sql, &[])?
                .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
                .unwrap_or(0))
        };
        Ok(json!({
            "pairs": n("SELECT count(*) FROM tune_pairs")?,
            "waiting": n("SELECT count(*) FROM tune_pairs p WHERE NOT EXISTS (SELECT 1 FROM tune_labels l WHERE l.pair_id = p.id)")?,
            "similar": n("SELECT count(*) FROM tune_labels WHERE label = 1 AND by = 'owner'")?,
            "not_similar": n("SELECT count(*) FROM tune_labels WHERE label = 0 AND by = 'owner'")?,
            "skipped": n("SELECT count(*) FROM tune_labels WHERE label = -1")?,
            "graph": n("SELECT count(*) FROM tune_labels WHERE by = 'graph'")?,
        }))
    })
}

/// An answered pair, for training.
#[derive(Debug, Clone)]
pub struct Answered {
    pub id: i64,
    pub a_ref: String,
    pub a_text: String,
    pub b_ref: String,
    pub b_text: String,
    pub model: String,
    pub a_vec: Vec<f32>,
    pub b_vec: Vec<f32>,
    pub similar: bool,
    pub owner: bool,
}

/// Every pair answered similar or not similar (skips left out).
pub fn answered(st: &Store) -> Result<Vec<Answered>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    st.with(|db| {
        let rows = db.all(
            "SELECT p.id, p.a_ref, p.a_text, p.b_ref, p.b_text, p.model, p.a_vec, p.b_vec, l.label, l.by FROM \
             tune_pairs p JOIN tune_labels l ON l.pair_id = p.id WHERE l.label IN (0, 1) ORDER BY p.id",
            &[],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let v = &r.values;
                let s = |k: usize| match v.get(k) {
                    Some(Py::Str(x)) => x.clone(),
                    _ => String::new(),
                };
                let b = |k: usize| match v.get(k) {
                    Some(Py::Bytes(x)) => unblob(x),
                    _ => Vec::new(),
                };
                let n = |k: usize| v.get(k).and_then(fusion_catalogue::store::as_i64);
                Answered {
                    id: n(0).unwrap_or(0),
                    a_ref: s(1),
                    a_text: s(2),
                    b_ref: s(3),
                    b_text: s(4),
                    model: s(5),
                    a_vec: b(6),
                    b_vec: b(7),
                    similar: n(8) == Some(1),
                    owner: s(9) == "owner",
                }
            })
            .collect())
    })
}

/// Which part of the answers a pair's anchor falls in, by the SHA-256 of `fusion-tune/1\n<anchor>`: `test` (20%,
/// held out to judge the adapter), `val` (10%, to pick the training step), else `train`. A recording's passage is
/// its own anchor, so one anchor's answers never land on both sides.
pub fn split_of(anchor: &str) -> &'static str {
    let h = Sha256::digest(format!("fusion-tune/1\n{anchor}").as_bytes());
    let n = u64::from_be_bytes([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]]) % 100;
    match n {
        0..20 => "test",
        20..30 => "val",
        _ => "train",
    }
}

/// The adapters trained, newest first.
pub fn adapters(st: &Store) -> Result<Vec<Obj>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    st.with(|db| {
        objs(
            db,
            "SELECT id, name, base, dim, path, answers, report, created FROM tune_adapters ORDER BY id DESC",
            &[],
        )
    })
}

pub fn adapter(st: &Store, name: &str) -> Result<Option<Obj>> {
    Ok(adapters(st)?
        .into_iter()
        .find(|o| o.get("name").and_then(Value::as_str) == Some(name)))
}

pub fn put_adapter(
    st: &Store,
    name: &str,
    base: &str,
    dim: usize,
    path: &str,
    answers: &Value,
    report: &Value,
) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT INTO tune_adapters(name, base, dim, path, answers, report, created) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &[
                t(name),
                t(base),
                i(dim as i64),
                t(path),
                t(&answers.to_string()),
                t(&report.to_string()),
                Py::Float(now()),
            ],
        )?;
        Ok(())
    })
}

pub fn forget_adapter(st: &Store, name: &str) -> Result<bool> {
    if !schema::here(st)? {
        return Ok(false);
    }
    in_txn(st, |db| {
        Ok(db
            .execute("DELETE FROM tune_adapters WHERE name = ?", &[t(name)])?
            .rowcount
            > 0)
    })
}

/// The next free default name: `similar-<n>`.
pub fn next_name(st: &Store) -> Result<String> {
    let have: HashSet<String> = adapters(st)?
        .iter()
        .filter_map(|o| o.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    Ok((1..)
        .map(|n| format!("similar-{n}"))
        .find(|n| !have.contains(n))
        .unwrap_or_else(|| "similar".into()))
}

/// A name an adapter may have: 1 to 40 of a-z, 0-9 and dashes, starting with a letter or digit ("none" is taken:
/// it means the model as it is).
pub fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 40
        && name != "none"
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-');
    if ok {
        Ok(())
    } else {
        Err(value_error(
            "an adapter's name is 1 to 40 lower-case letters, digits and dashes (not \"none\")",
        ))
    }
}

/// Label Studio's task for a pair.
pub fn set_task(st: &Store, pair_id: i64, task: i64) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE tune_pairs SET task_id = ? WHERE id = ?",
            &[i(task), i(pair_id)],
        )?;
        Ok(())
    })
}

/// Pairs waiting for an answer and not in Label Studio yet, oldest first: (id, first side, second side, a topic).
pub fn unpushed(st: &Store, limit: i64) -> Result<Vec<(i64, String, String, bool)>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT p.id, p.a_text, p.b_text, p.b_kind FROM tune_pairs p WHERE p.task_id IS NULL AND NOT EXISTS \
             (SELECT 1 FROM tune_labels l WHERE l.pair_id = p.id) ORDER BY p.id LIMIT ?",
            &[i(limit)],
        )?
        .into_iter()
        .filter_map(|o| {
            Some((
                o.get("id")?.as_i64()?,
                o.get("a_text")?.as_str()?.to_string(),
                o.get("b_text")?.as_str()?.to_string(),
                o.get("b_kind").and_then(Value::as_str) == Some("topic"),
            ))
        })
        .collect())
    })
}
