//! Reading and writing the items: small helpers over the catalogue, and what the owner does with an item.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Map, Value};

use crate::schema;
use crate::when::Day;

pub type Obj = Map<String, Value>;

pub fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub fn lookup_error(m: impl Into<String>) -> PyError {
    PyError::new("LookupError", m)
}

pub(crate) fn i(v: i64) -> Py {
    Py::Int(v.into())
}

pub(crate) fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub(crate) fn opt_t(s: Option<&str>) -> Py {
    s.map_or(Py::None, t)
}

pub(crate) fn f(v: Option<f64>) -> Py {
    v.map_or(Py::None, Py::Float)
}

pub(crate) fn now() -> f64 {
    fusion_catalogue::clock::time()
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

pub(crate) fn all(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
}

/// `f` in one transaction: committed when it returns Ok, rolled back otherwise.
pub(crate) fn in_txn<T>(st: &Store, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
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

pub(crate) fn text<'a>(o: &'a Obj, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn num(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

pub(crate) fn real(o: &Obj, k: &str) -> Option<f64> {
    o.get(k).and_then(Value::as_f64)
}

/// Today where this computer is.
pub fn today(st: &Store) -> Result<Day> {
    day_of(st, now())?
        .ok_or_else(|| PyError::new("RuntimeError", "this computer's clock has no date"))
}

/// The day an instant fell on, where this computer is.
pub(crate) fn day_of(st: &Store, at: f64) -> Result<Option<Day>> {
    let r = all(
        st,
        "SELECT date(?, 'unixepoch', 'localtime') AS d",
        &[Py::Float(at)],
    )?;
    Ok(r.first().and_then(|r| Day::parse(text(r, "d"))))
}

/// A person by name: their voice's id and their name as it's written.
pub fn person(st: &Store, name: &str) -> Result<(i64, String)> {
    let r = all(
        st,
        "SELECT id, name FROM voices WHERE name = ? COLLATE NOCASE",
        &[t(name.trim())],
    )?;
    r.first()
        .and_then(|r| Some((num(r, "id")?, text(r, "name").to_string())))
        .ok_or_else(|| lookup_error(format!("there's no one called {} in People", name.trim())))
}

/// What the owner writes down about someone themselves.
#[derive(Debug, Clone, Default)]
pub struct Own {
    /// promise|note
    pub kind: String,
    /// mine|theirs, for a promise.
    pub side: Option<String>,
    pub text: String,
    pub due: Option<String>,
}

const LONGEST: usize = 500;

fn checked_text(s: &str) -> Result<String> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        return Err(value_error("write something first"));
    }
    // (as it's read: a mention's address isn't words)
    if fusion_reads::pages::plain(&s).chars().count() > LONGEST {
        return Err(value_error(format!("keep it under {LONGEST} characters")));
    }
    Ok(s)
}

fn checked_day(d: Option<&str>) -> Result<Option<String>> {
    match d.map(str::trim).filter(|d| !d.is_empty()) {
        None => Ok(None),
        Some(d) => Day::parse(d)
            .map(|d| Some(d.text()))
            .ok_or_else(|| value_error(format!("{d} isn't a day: write it as 2026-12-31"))),
    }
}

pub fn add(st: &Store, name: &str, own: &Own) -> Result<i64> {
    let (vid, _) = person(st, name)?;
    let what = checked_text(&own.text)?;
    let due = checked_day(own.due.as_deref())?;
    let side = match (own.kind.as_str(), own.side.as_deref()) {
        ("note", _) => None,
        ("promise", Some(s @ ("mine" | "theirs"))) => Some(s),
        ("promise", _) => {
            return Err(value_error(
                "side: mine (you will do it) or theirs (they will)",
            ));
        }
        _ => return Err(value_error("kind: promise or note")),
    };
    schema::ensure(st)?;
    in_txn(st, |db| {
        let at = now();
        db.execute(
            "INSERT INTO catchup_items(kind, voice_id, side, text, shape, due, source, created, updated) \
             VALUES (?, ?, ?, ?, 'plain', ?, 'owner', ?, ?)",
            &[t(&own.kind), i(vid), opt_t(side), t(&what), opt_t(due.as_deref()), Py::Float(at), Py::Float(at)],
        )?;
        let r = objs(db, "SELECT last_insert_rowid() AS id", &[])?;
        r.first()
            .and_then(|r| num(r, "id"))
            .ok_or_else(|| PyError::new("RuntimeError", "it wasn't saved: try again"))
    })
}

/// What changes in an item: its state (open, done, no), its words, its day (`Some(None)`: no day), and whether the
/// owner keeps it on their to-do list (it stays, whatever its conversation is read as later).
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub state: Option<String>,
    pub text: Option<String>,
    pub due: Option<Option<String>>,
    pub keep: Option<bool>,
}

pub fn change(st: &Store, id: i64, c: &Change) -> Result<()> {
    if !schema::here(st)?
        || all(st, "SELECT id FROM catchup_items WHERE id = ?", &[i(id)])?.is_empty()
    {
        return Err(lookup_error(
            "that isn't here any more: its conversation was read again or deleted",
        ));
    }
    let mut sets = vec!["updated = ?"];
    let mut args = vec![Py::Float(now())];
    if let Some(s) = &c.state {
        if !["open", "done", "no"].contains(&s.as_str()) {
            return Err(value_error("state: open, done or no"));
        }
        sets.push("state = ?");
        args.push(t(s));
    }
    if let Some(x) = &c.text {
        // the owner's words from here on: kept as they are when the conversation is read again
        sets.push("text = ?, shape = 'plain', source = 'owner'");
        args.push(t(&checked_text(x)?));
    }
    if let Some(d) = &c.due {
        sets.push("due = ?, source = 'owner'");
        args.push(opt_t(checked_day(d.as_deref())?.as_deref()));
    }
    match c.keep {
        Some(true) => sets.push("source = 'owner'"),
        // (what the owner wrote, or put in their own words, stays theirs)
        Some(false) => sets.push(
            "source = CASE WHEN media_id IS NULL OR (shape = 'plain' AND INSTR(COALESCE(quote, ''), text) = 0) \
             THEN source WHEN model IS NULL THEN 'rule' ELSE 'model' END",
        ),
        None => {}
    }
    args.push(i(id));
    in_txn(st, |db| {
        db.execute(
            &format!("UPDATE catchup_items SET {} WHERE id = ?", sets.join(", ")),
            &args,
        )?;
        Ok(())
    })
}

/// Something the owner wrote themselves, gone for good; what was found in a conversation is only ever set aside.
pub fn delete(st: &Store, id: i64) -> Result<()> {
    let n = if schema::here(st)? {
        in_txn(st, |db| {
            Ok(db
                .execute(
                    "DELETE FROM catchup_items WHERE id = ? AND media_id IS NULL",
                    &[i(id)],
                )?
                .rowcount)
        })?
    } else {
        0
    };
    if n == 0 {
        return Err(lookup_error(
            "only what you wrote yourself can be deleted; mark the rest as not a promise",
        ));
    }
    Ok(())
}

/// How often to be in touch with someone, in days: 0 never brings them up, None leaves it to how often you usually are.
pub fn set_every(st: &Store, name: &str, every: Option<i64>) -> Result<()> {
    let (vid, _) = person(st, name)?;
    if every.is_some_and(|d| !(0..=3650).contains(&d)) {
        return Err(value_error(
            "every: a number of days, 0 to never bring them up",
        ));
    }
    schema::ensure(st)?;
    in_txn(st, |db| {
        match every {
            None => db.execute("DELETE FROM catchup_people WHERE voice_id = ?", &[i(vid)])?,
            Some(d) => db.execute(
                "INSERT INTO catchup_people(voice_id, every, updated) VALUES (?, ?, ?) \
                 ON CONFLICT(voice_id) DO UPDATE SET every = excluded.every, updated = excluded.updated",
                &[i(vid), i(d), Py::Float(now())],
            )?,
        };
        Ok(())
    })
}
