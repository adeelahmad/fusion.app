//! The facts and questions in the catalogue: listed, made (a resource read again replaces what the models made
//! before, never what the owner changed), edited, added, removed and restored, every change kept in `facts_log`
//! with the fields before and after (the audit trail; each item's `version` counts its changes).

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Map, Value, json};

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

pub(crate) fn i(v: i64) -> Py {
    Py::Int(v.into())
}

pub(crate) fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

fn f(v: Option<f64>) -> Py {
    v.map_or(Py::None, Py::Float)
}

fn opt_t(s: Option<&str>) -> Py {
    s.map_or(Py::None, t)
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

/// What an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fact,
    Question,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fact" | "facts" => Some(Kind::Fact),
            "question" | "questions" => Some(Kind::Question),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Fact => "fact",
            Kind::Question => "question",
        }
    }
}

/// A fact or question the models made, before it's put in.
#[derive(Debug, Clone, PartialEq)]
pub struct New {
    pub kind: Kind,
    pub text: String,
    pub answer: Option<String>,
    pub passage: String,
    pub context: String,
    pub start: usize,
    pub end: usize,
    /// Seconds into the recording, or the page.
    pub at: Option<f64>,
    /// A question's fact: its index in the list put in.
    pub fact: Option<usize>,
    pub score: Option<f64>,
    /// The models that made it, when not the read's (a read with both English and many-languages models).
    pub model: Option<String>,
}

const COLS: &str = "id, resource_id, media_id, kind, text, answer, passage, context, start, end, at, fact_id, score, \
                    source, model, run, state, version, created, updated";

/// An item as the API shows it: what it says, where it came from (resource, recording, passage, the words quoted),
/// who made it and with what, and its version.
pub fn item_json(o: &Obj) -> Value {
    let g = |k: &str| o.get(k).cloned().unwrap_or(Value::Null);
    let context = o.get("context").and_then(Value::as_str).unwrap_or("");
    let quote = match (
        o.get("start").and_then(Value::as_u64),
        o.get("end").and_then(Value::as_u64),
    ) {
        (Some(s), Some(e)) => context.get(s as usize..e as usize).map(str::to_string),
        _ => None,
    };
    json!({
        "id": g("id"),
        "kind": g("kind"),
        "text": g("text"),
        "answer": g("answer"),
        "resource": o.get("resource_id").and_then(Value::as_i64).map(|r| format!("x{r}")),
        "recording": o.get("media_id").and_then(Value::as_i64).map(|m| format!("m{m}")),
        "passage": g("passage"),
        "context": g("context"),
        "quote": quote,
        "start": g("start"),
        "end": g("end"),
        "at": g("at"),
        "fact": g("fact_id"),
        "score": g("score"),
        "source": g("source"),
        "model": g("model"),
        "run": g("run"),
        "state": g("state"),
        "version": g("version"),
        "created": g("created"),
        "updated": g("updated"),
    })
}

/// One item.
pub fn item(st: &Store, id: i64) -> Result<Option<Obj>> {
    if !schema::here(st)? {
        return Ok(None);
    }
    st.with(|db| {
        Ok(objs(
            db,
            &format!("SELECT {COLS} FROM facts_items WHERE id = ?"),
            &[i(id)],
        )?
        .into_iter()
        .next())
    })
}

/// A resource's items of a kind, in the order they were found (the owner's own last); removed ones only when asked.
pub fn list(st: &Store, resource_id: i64, kind: Kind, removed: bool) -> Result<Vec<Obj>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let states = if removed {
        "('auto', 'edited', 'added', 'removed')"
    } else {
        "('auto', 'edited', 'added')"
    };
    st.with(|db| {
        objs(
            db,
            &format!(
                "SELECT {COLS} FROM facts_items WHERE resource_id = ? AND kind = ? AND state IN {states} \
                 ORDER BY source = 'owner', id"
            ),
            &[i(resource_id), t(kind.name())],
        )
    })
}

/// When a resource was last read, and what was found.
pub fn run(st: &Store, resource_id: i64) -> Result<Option<Obj>> {
    if !schema::here(st)? {
        return Ok(None);
    }
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT digest, model, facts, questions, passages, note, at FROM facts_runs WHERE resource_id = ?",
            &[i(resource_id)],
        )?
        .into_iter()
        .next())
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "one row of the audit trail, each column given"
)]
fn log(
    db: &mut Db,
    item: i64,
    version: i64,
    action: &str,
    before: Option<&Value>,
    after: Option<&Value>,
    by: &str,
    via: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO facts_log(item_id, version, action, before, after, by, via, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            i(item),
            i(version),
            t(action),
            before.map_or(Py::None, |v| t(&v.to_string())),
            after.map_or(Py::None, |v| t(&v.to_string())),
            t(by),
            t(via),
            Py::Float(now()),
        ],
    )?;
    Ok(())
}

fn last_id(db: &Db) -> Result<i64> {
    db.first("SELECT last_insert_rowid()", &[])?
        .and_then(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
        .ok_or_else(|| value_error("nothing was put in"))
}

/// Who made a run, and with what.
pub struct Made<'a> {
    pub resource_id: i64,
    pub media_id: Option<i64>,
    pub model: &'a str,
    pub run: &'a str,
    pub digest: &'a str,
    pub passages: usize,
    pub note: &'a str,
    pub by: &'a str,
    pub via: &'a str,
}

/// What the models found in a resource put in, in place of what they found before: the items the models made and
/// nobody changed are marked replaced (kept, with the log saying so); what the owner edited, added or removed stays,
/// and a new item saying what the owner removed is left out. Returns (facts, questions) put in.
pub fn put_made(st: &Store, m: &Made, items: &[New]) -> Result<(usize, usize)> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        let old = objs(
            db,
            "SELECT id, kind, text, state, version FROM facts_items WHERE resource_id = ?",
            &[i(m.resource_id)],
        )?;
        let mut gone: HashSet<(String, String)> = HashSet::new();
        let mut kept: HashSet<(String, String)> = HashSet::new();
        for o in &old {
            let key = (
                o.get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                o.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_lowercase(),
            );
            match o.get("state").and_then(Value::as_str) {
                Some("removed") => {
                    gone.insert(key);
                }
                Some("edited" | "added") => {
                    kept.insert(key.clone());
                    // what the models first said, before the owner changed it, isn't said again either
                    let id = o.get("id").and_then(Value::as_i64).unwrap_or(0);
                    let first = objs(
                        db,
                        "SELECT after FROM facts_log WHERE item_id = ? AND action = 'made' ORDER BY id LIMIT 1",
                        &[i(id)],
                    )?;
                    if let Some(text) = first
                        .first()
                        .and_then(|r| r.get("after").and_then(Value::as_str))
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string))
                    {
                        kept.insert((key.0, text.trim().to_lowercase()));
                    }
                }
                Some("auto") => {
                    let id = o.get("id").and_then(Value::as_i64).unwrap_or(0);
                    let v = o.get("version").and_then(Value::as_i64).unwrap_or(1) + 1;
                    db.execute(
                        "UPDATE facts_items SET state = 'replaced', version = ?, updated = ? WHERE id = ?",
                        &[i(v), Py::Float(now()), i(id)],
                    )?;
                    log(
                        db,
                        id,
                        v,
                        "replaced",
                        Some(&json!({"state": "auto"})),
                        Some(&json!({"state": "replaced", "run": m.run})),
                        m.by,
                        m.via,
                    )?;
                }
                _ => {}
            }
        }
        let mut ids: HashMap<usize, i64> = HashMap::new();
        let (mut facts, mut questions) = (0usize, 0usize);
        let at = now();
        for (n, x) in items.iter().enumerate() {
            let key = (x.kind.name().to_string(), x.text.trim().to_lowercase());
            if gone.contains(&key) || kept.contains(&key) {
                continue;
            }
            let fact = x.fact.and_then(|k| ids.get(&k).copied());
            db.execute(
                "INSERT INTO facts_items(resource_id, media_id, kind, text, answer, passage, context, start, end, at, \
                 fact_id, score, source, model, run, state, version, created, updated) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'model', ?, ?, 'auto', 1, ?, ?)",
                &[
                    i(m.resource_id),
                    m.media_id.map_or(Py::None, i),
                    t(x.kind.name()),
                    t(x.text.trim()),
                    opt_t(x.answer.as_deref()),
                    t(&x.passage),
                    t(&x.context),
                    i(x.start as i64),
                    i(x.end as i64),
                    f(x.at),
                    fact.map_or(Py::None, i),
                    f(x.score),
                    t(x.model.as_deref().unwrap_or(m.model)),
                    t(m.run),
                    Py::Float(at),
                    Py::Float(at),
                ],
            )?;
            let id = last_id(db)?;
            ids.insert(n, id);
            log(
                db,
                id,
                1,
                "made",
                None,
                Some(
                    &json!({"text": x.text.trim(), "answer": x.answer, "passage": x.passage,
                            "model": x.model.as_deref().unwrap_or(m.model)}),
                ),
                m.by,
                m.via,
            )?;
            match x.kind {
                Kind::Fact => facts += 1,
                Kind::Question => questions += 1,
            }
        }
        db.execute(
            "INSERT INTO facts_runs(resource_id, digest, model, facts, questions, passages, note, at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(resource_id) DO UPDATE SET digest = excluded.digest, \
             model = excluded.model, facts = excluded.facts, questions = excluded.questions, \
             passages = excluded.passages, note = excluded.note, at = excluded.at",
            &[
                i(m.resource_id),
                t(m.digest),
                t(m.model),
                i(facts as i64),
                i(questions as i64),
                i(m.passages as i64),
                t(m.note),
                Py::Float(at),
            ],
        )?;
        Ok((facts, questions))
    })
}

fn must(st: &Store, id: i64) -> Result<Obj> {
    item(st, id)?.ok_or_else(|| lookup_error(format!("there's no fact or question {id}")))
}

/// An item changed by the owner (its words, a question's answer): a new version, the change logged.
pub fn edit(
    st: &Store,
    id: i64,
    text: Option<&str>,
    answer: Option<&str>,
    by: &str,
    via: &str,
) -> Result<Obj> {
    let o = must(st, id)?;
    let state = o.get("state").and_then(Value::as_str).unwrap_or("");
    if !matches!(state, "auto" | "edited" | "added") {
        return Err(value_error(format!(
            "{id} was {state}: restore it before you change it"
        )));
    }
    let mut before = Map::new();
    let mut after = Map::new();
    if let Some(x) = text {
        let x = x.trim();
        if x.is_empty() {
            return Err(value_error("a fact or question needs its words"));
        }
        if o.get("text").and_then(Value::as_str) != Some(x) {
            before.insert("text".into(), o.get("text").cloned().unwrap_or(Value::Null));
            after.insert("text".into(), json!(x));
        }
    }
    if let Some(x) = answer
        && o.get("answer").and_then(Value::as_str) != Some(x.trim())
    {
        before.insert(
            "answer".into(),
            o.get("answer").cloned().unwrap_or(Value::Null),
        );
        after.insert("answer".into(), json!(x.trim()));
    }
    if after.is_empty() {
        return Ok(o);
    }
    let v = o.get("version").and_then(Value::as_i64).unwrap_or(1) + 1;
    let new_state = if state == "added" { "added" } else { "edited" };
    in_txn(st, |db| {
        db.execute(
            "UPDATE facts_items SET text = COALESCE(?, text), answer = COALESCE(?, answer), state = ?, version = ?, \
             updated = ? WHERE id = ?",
            &[
                opt_t(after.get("text").and_then(Value::as_str)),
                opt_t(after.get("answer").and_then(Value::as_str)),
                t(new_state),
                i(v),
                Py::Float(now()),
                i(id),
            ],
        )?;
        log(
            db,
            id,
            v,
            "edited",
            Some(&Value::Object(before)),
            Some(&Value::Object(after)),
            by,
            via,
        )
    })?;
    must(st, id)
}

/// A fact or question the owner adds to a resource themselves.
#[expect(
    clippy::too_many_arguments,
    reason = "what the owner adds, and who added it how"
)]
pub fn add(
    st: &Store,
    resource_id: i64,
    media_id: Option<i64>,
    kind: Kind,
    text: &str,
    answer: Option<&str>,
    by: &str,
    via: &str,
) -> Result<Obj> {
    let text = text.trim();
    if text.is_empty() {
        return Err(value_error("a fact or question needs its words"));
    }
    schema::ensure(st)?;
    let id = in_txn(st, |db| {
        let at = now();
        db.execute(
            "INSERT INTO facts_items(resource_id, media_id, kind, text, answer, passage, context, source, model, \
             run, state, version, created, updated) VALUES (?, ?, ?, ?, ?, 'owner', '', 'owner', '', '', 'added', 1, \
             ?, ?)",
            &[
                i(resource_id),
                media_id.map_or(Py::None, i),
                t(kind.name()),
                t(text),
                opt_t(answer.map(str::trim)),
                Py::Float(at),
                Py::Float(at),
            ],
        )?;
        let id = last_id(db)?;
        log(
            db,
            id,
            1,
            "added",
            None,
            Some(&json!({"text": text, "answer": answer})),
            by,
            via,
        )?;
        Ok(id)
    })?;
    must(st, id)
}

/// An item taken out (kept, hidden; a later read leaves its words out) or put back as it was.
pub fn set_removed(st: &Store, id: i64, removed: bool, by: &str, via: &str) -> Result<Obj> {
    let o = must(st, id)?;
    let state = o
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if removed == (state == "removed") {
        return Ok(o);
    }
    if !removed && state != "removed" {
        return Ok(o);
    }
    // put back as it was before it was removed
    let back = if removed {
        "removed".to_string()
    } else {
        st.with(|db| {
            Ok(objs(
                db,
                "SELECT before FROM facts_log WHERE item_id = ? AND action = 'removed' ORDER BY id DESC LIMIT 1",
                &[i(id)],
            )?
            .into_iter()
            .next()
            .and_then(|r| r.get("before").and_then(Value::as_str).map(str::to_string))
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("state").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "edited".into()))
        })?
    };
    let v = o.get("version").and_then(Value::as_i64).unwrap_or(1) + 1;
    in_txn(st, |db| {
        db.execute(
            "UPDATE facts_items SET state = ?, version = ?, updated = ? WHERE id = ?",
            &[t(&back), i(v), Py::Float(now()), i(id)],
        )?;
        log(
            db,
            id,
            v,
            if removed { "removed" } else { "restored" },
            Some(&json!({"state": state})),
            Some(&json!({"state": back})),
            by,
            via,
        )
    })?;
    must(st, id)
}

/// Every change to an item, oldest first: what it was before and after, who, how, when.
pub fn history(st: &Store, id: i64) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    st.with(|db| {
        Ok(objs(
            db,
            "SELECT version, action, before, after, by, via, at FROM facts_log WHERE item_id = ? ORDER BY id",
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
            json!({
                "version": o.get("version"), "action": o.get("action"), "before": parse("before"),
                "after": parse("after"), "by": o.get("by"), "via": o.get("via"), "at": o.get("at"),
            })
        })
        .collect())
    })
}
