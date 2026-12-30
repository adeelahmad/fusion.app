//! The groups' limits, the person's own answers about single finds, and the log Undo reads.
//!
//! A find's state follows from them: what the person said about that very find; else the group's limits (as sure as
//! one they said yes to: `yes`; no surer than one they said no to: `no`); else it waits.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_reads::db::i as int_of;
use pycompat::Py;
use serde_json::{Value, json};

use crate::kinds::Settled;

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

pub(crate) fn f(v: Option<f64>) -> Py {
    v.map_or(Py::None, Py::Float)
}

pub(crate) fn number(v: &Py) -> Option<f64> {
    fusion_reads::py::number(v)
}

pub(crate) fn list(ids: &[i64]) -> String {
    ids.iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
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

pub(crate) fn count(db: &Db, sql: &str, args: &[Py]) -> Result<i64> {
    Ok(db
        .first(sql, args)?
        .and_then(|r| r.values.first().and_then(int_of))
        .unwrap_or(0))
}

/// The group's number, made when it's new.
pub fn group(db: &mut Db, topic: &str, concept: &str, who: &str) -> Result<i64> {
    let args = [t(topic), t(concept), t(who)];
    let find = "SELECT id FROM confirm_groups WHERE topic = ? AND concept = ? AND who = ?";
    let got = count(db, find, &args)?;
    if got > 0 {
        return Ok(got);
    }
    db.execute(
        "INSERT INTO confirm_groups(topic, concept, who) VALUES (?, ?, ?)",
        &args,
    )?;
    count(db, find, &args)
}

pub fn own(
    db: &Db,
    resource: i64,
    topic: &str,
    concept: &str,
    src: &str,
) -> Result<Option<String>> {
    Ok(db
        .first(
            "SELECT state FROM confirm_own WHERE resource_id = ? AND topic = ? AND concept = ? AND src = ?",
            &[i(resource), t(topic), t(concept), t(src)],
        )?
        .and_then(|r| r.values.first().map(Py::to_str)))
}

const STATE: &str = "UPDATE confirm_finds SET state = (SELECT COALESCE(o.state, CASE \
    WHEN g.yes_at IS NOT NULL AND confirm_finds.sure >= g.yes_at THEN 'yes' \
    WHEN g.no_at IS NOT NULL AND confirm_finds.sure <= g.no_at THEN 'no' ELSE 'waiting' END) \
    FROM confirm_groups g LEFT JOIN confirm_own o ON o.resource_id = confirm_finds.resource_id AND o.topic = g.topic \
    AND o.concept = g.concept AND o.src = confirm_finds.src WHERE g.id = confirm_finds.group_id)";

/// The states of a group's finds, worked out again.
pub fn settle(db: &mut Db, group: i64) -> Result<()> {
    db.execute(&format!("{STATE} WHERE group_id = ?"), &[i(group)])?;
    Ok(())
}

/// One find's.
pub fn settle_one(db: &mut Db, find: i64) -> Result<()> {
    db.execute(&format!("{STATE} WHERE id = ?"), &[i(find)])?;
    Ok(())
}

/// What an answer is about to change, as it was: what Undo puts back.
#[derive(Debug, Default)]
pub struct Before {
    groups: Vec<Value>,
    own: Vec<Value>,
    made: Vec<i64>,
}

impl Before {
    /// The group as it is, kept before it's changed.
    pub fn group(&mut self, db: &Db, id: i64) -> Result<()> {
        if self.groups.iter().any(|g| g["id"] == json!(id)) {
            return Ok(());
        }
        if let Some(r) = db.first(
            "SELECT yes_at, no_at, later FROM confirm_groups WHERE id = ?",
            &[i(id)],
        )? {
            let n = |k: usize| r.values.get(k).and_then(number);
            self.groups
                .push(json!({"id": id, "yes": n(0), "no": n(1), "later": n(2)}));
        }
        Ok(())
    }

    /// The person's word on one find: `yes`, `no`, or nothing any more.
    pub fn say(&mut self, db: &mut Db, find: i64, state: Option<&str>) -> Result<()> {
        let Some(r) = db.first(
            "SELECT f.resource_id, g.topic, g.concept, f.src FROM confirm_finds f JOIN confirm_groups g ON g.id = f.group_id \
             WHERE f.id = ?",
            &[i(find)],
        )?
        else {
            return Err(lookup_error(format!("there's no find {find}")));
        };
        let resource = r.values.first().and_then(int_of).unwrap_or(0);
        let word = |k: usize| r.values.get(k).map(Py::to_str).unwrap_or_default();
        let (topic, concept, src) = (word(1), word(2), word(3));
        let was = own(db, resource, &topic, &concept, &src)?;
        self.own.push(json!([resource, topic, concept, src, was]));
        put_own(db, resource, &topic, &concept, &src, state)?;
        settle_one(db, find)
    }

    /// Finds the person added.
    pub fn made(&mut self, find: i64) {
        self.made.push(find);
    }

    pub fn json(&self) -> Value {
        json!({"groups": self.groups, "own": self.own, "made": self.made})
    }
}

fn put_own(
    db: &mut Db,
    resource: i64,
    topic: &str,
    concept: &str,
    src: &str,
    state: Option<&str>,
) -> Result<()> {
    let key = [i(resource), t(topic), t(concept), t(src)];
    let Some(state) = state else {
        db.execute(
            "DELETE FROM confirm_own WHERE resource_id = ? AND topic = ? AND concept = ? AND src = ?",
            &key,
        )?;
        return Ok(());
    };
    let mut args = key.to_vec();
    args.extend([t(state), Py::Float(now())]);
    db.execute(
        "INSERT INTO confirm_own(resource_id, topic, concept, src, state, at) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(resource_id, topic, concept, src) DO UPDATE SET state = excluded.state, at = excluded.at",
        &args,
    )?;
    Ok(())
}

/// What [`Before::json`] kept, put back: the groups it touched.
pub fn put_back(db: &mut Db, before: &Value) -> Result<Vec<i64>> {
    let mut touched = Vec::new();
    let all = |k: &str| before[k].as_array().cloned().unwrap_or_default();
    for g in all("groups") {
        let id = g["id"].as_i64().unwrap_or(0);
        db.execute(
            "UPDATE confirm_groups SET yes_at = ?, no_at = ?, later = ? WHERE id = ?",
            &[
                f(g["yes"].as_f64()),
                f(g["no"].as_f64()),
                f(g["later"].as_f64()),
                i(id),
            ],
        )?;
        touched.push(id);
    }
    // (the newest first: a find said twice in one answer goes back to what it was before both)
    for o in all("own").iter().rev() {
        let word = |k: usize| o[k].as_str().unwrap_or("").to_string();
        let resource = o[0].as_i64().unwrap_or(0);
        put_own(db, resource, &word(1), &word(2), &word(3), o[4].as_str())?;
        for r in db.all(
            "SELECT DISTINCT f.group_id FROM confirm_finds f JOIN confirm_groups g ON g.id = f.group_id \
             WHERE f.resource_id = ? AND f.src = ? AND g.topic = ? AND g.concept = ?",
            &[i(resource), t(&word(3)), t(&word(1)), t(&word(2))],
        )? {
            touched.extend(r.values.first().and_then(int_of));
        }
    }
    for m in all("made") {
        db.execute(
            "DELETE FROM confirm_finds WHERE id = ?",
            &[i(m.as_i64().unwrap_or(0))],
        )?;
    }
    touched.sort_unstable();
    touched.dedup();
    for g in &touched {
        settle(db, *g)?;
    }
    Ok(touched)
}

/// An answer in the log.
pub struct Entry<'a> {
    pub ask: &'a str,
    pub question: &'a str,
    pub topic: &'a str,
    pub answer: &'a str,
    pub value: Option<&'a str>,
    /// What Fusion thought, as it stood: how often it's right is counted from these.
    pub guess: Value,
    pub settled: i64,
    pub files: i64,
    pub before: Value,
    pub via: &'a str,
}

/// The answer kept: what it settled, with its number.
pub fn log(db: &mut Db, e: &Entry) -> Result<Settled> {
    db.execute(
        "INSERT INTO confirm_answers(ask, question, topic, answer, value, guess, settled, files, before, via, at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            t(e.ask),
            t(e.question),
            t(e.topic),
            t(e.answer),
            e.value.map_or(Py::None, t),
            t(&e.guess.to_string()),
            i(e.settled),
            i(e.files),
            t(&e.before.to_string()),
            t(e.via),
            Py::Float(now()),
        ],
    )?;
    Ok(Settled {
        settled: e.settled,
        files: e.files,
        undo: count(db, "SELECT last_insert_rowid()", &[])?,
    })
}

/// An answer taken back. The ones after it stay as they are.
pub fn undo(st: &Store, id: i64) -> Result<()> {
    crate::schema::ensure(st)?;
    let (ask, before) = st.with(|db| {
        let r = db.first(
            "SELECT ask, before, undone FROM confirm_answers WHERE id = ?",
            &[i(id)],
        )?;
        let Some(r) = r else {
            return Err(lookup_error(format!("there's no answer {id}")));
        };
        if r.values.get(2).is_some_and(|v| *v != Py::None) {
            return Err(value_error("that answer was taken back already"));
        }
        let word = |k: usize| r.values.get(k).map(Py::to_str).unwrap_or_default();
        Ok((word(0), word(1)))
    })?;
    let kind = crate::kinds::named(&ask)
        .ok_or_else(|| value_error(format!("{ask} answers can't be taken back here")))?;
    let before = serde_json::from_str(&before)
        .map_err(|e| value_error(format!("what answer {id} changed can't be read: {e}")))?;
    kind.undo(st, &before)?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE confirm_answers SET undone = ? WHERE id = ?",
            &[Py::Float(now()), i(id)],
        )?;
        Ok(())
    })
}

/// The last answer given (`via`: from there) that wasn't taken back.
pub fn last(st: &Store, via: Option<&str>) -> Result<i64> {
    crate::schema::ensure(st)?;
    let via = via.unwrap_or("");
    let id = st.with(|db| {
        count(
            db,
            "SELECT COALESCE(MAX(id), 0) FROM confirm_answers WHERE undone IS NULL AND (? = '' OR via = ?)",
            &[Py::Str(via.into()), Py::Str(via.into())],
        )
    })?;
    if id == 0 {
        return Err(lookup_error("there's no answer to take back"));
    }
    Ok(id)
}

/// The answers given, the newest first.
pub fn answers(st: &Store, limit: i64) -> Result<Vec<Value>> {
    st.with(|db| {
        Ok(db
            .dicts(
                "SELECT id, ask, question, topic, answer, value, guess, settled, files, via, at, undone FROM confirm_answers \
                 ORDER BY id DESC LIMIT ?",
                &[i(limit)],
            )?
            .iter()
            .map(|r| {
                r.iter()
                    .map(|(k, v)| (k.to_str(), pycompat::to_json(v)))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            })
            .collect())
    })
}
