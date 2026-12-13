//! The catalogue as the unit's Python reads it: `store._all` (rows as dicts), `store._one`,
//! `db.execute_fetchall` (rows as tuples), `db.execute`, `db.commit`; and the json and dict helpers
//! the code around them uses.

use fusion_catalogue::Store;
use fusion_catalogue::sql::Done;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

/// `store._all(sql, args)`.
pub fn all(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Dict>> {
    st.with(|db| db.dicts(sql, args))
}

/// `store._one(sql, args)`.
pub fn one(st: &Store, sql: &str, args: &[Py]) -> Result<Option<Dict>> {
    st.with(|db| db.one(sql, args))
}

/// `db.execute_fetchall(sql, args)`: the values of each row.
pub fn rows(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Vec<Py>>> {
    Ok(st
        .with(|db| db.all(sql, args))?
        .into_iter()
        .map(|r| r.values)
        .collect())
}

/// The first value of the first row (`(await db.execute_fetchall(...))[0][0]`).
pub fn scalar(st: &Store, sql: &str, args: &[Py]) -> Result<Py> {
    Ok(rows(st, sql, args)?
        .into_iter()
        .next()
        .and_then(|r| r.into_iter().next())
        .unwrap_or(Py::None))
}

#[track_caller]
pub fn exec(st: &Store, sql: &str, args: &[Py]) -> Result<Done> {
    st.with(|db| db.execute(sql, args))
}

pub fn many(st: &Store, sql: &str, rows: &[Vec<Py>]) -> Result<Done> {
    st.with(|db| db.executemany(sql, rows))
}

pub fn commit(st: &Store) -> Result<()> {
    st.with(|db| db.commit())
}

/// `d[key]` (None when it's not there).
pub fn at<'a>(d: &'a Dict, key: &str) -> &'a Py {
    d.get_str(key).unwrap_or(&Py::None)
}

pub fn set(d: &mut Dict, key: &str, value: Py) {
    d.insert(Py::Str(key.into()), value);
}

/// An int from a row (ints come back as Py::Int).
pub fn i(v: &Py) -> Option<i64> {
    fusion_catalogue::store::as_i64(v)
}

/// `json.loads(text)` of a stored text; None on a ValueError.
pub fn loads(v: &Py) -> Option<Py> {
    match v {
        Py::Str(t) => pycompat::json_loads(t).ok(),
        _ => None,
    }
}

/// `json.loads(v) if v else default`: the stored JSON, else the default (and the default for text
/// that isn't JSON too, where the original would raise).
pub fn loads_or(v: &Py, default: Py) -> Result<Py> {
    if !v.truthy() {
        return Ok(default);
    }
    match v {
        Py::Str(t) => pycompat::json_loads(t).map_err(|e| {
            let m = e
                .split_once(": ")
                .map_or(e.as_str(), |(_, m)| m)
                .to_string();
            PyError::new("json.decoder.JSONDecodeError", m)
        }),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "the JSON object must be str, bytes or bytearray, not {}",
                other.type_name()
            ),
        )),
    }
}

/// `json.dumps(v)` (ASCII).
pub fn dumps(v: &Py) -> String {
    pycompat::json_dumps(v, true).unwrap_or_default()
}

/// `json.dumps(v, ensure_ascii=False)`.
pub fn dumps_u(v: &Py) -> String {
    pycompat::json_dumps(v, false).unwrap_or_default()
}

/// `json.dumps(ids)` of a list of ints.
pub fn ids_json(ids: &[i64]) -> String {
    format!(
        "[{}]",
        ids.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

pub fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

pub fn ints(ids: &[i64]) -> Vec<Py> {
    ids.iter().map(|&x| Py::Int(x.into())).collect()
}

/// `urllib.parse.quote(s, safe="")`.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `d.get(k) not in (None, "", [])`.
pub fn given(v: Option<&Py>) -> bool {
    match v {
        None | Some(Py::None) => false,
        Some(Py::Str(t)) => !t.is_empty(),
        Some(Py::List(l)) => !l.is_empty(),
        Some(_) => true,
    }
}

pub fn key_error(message: impl Into<String>) -> PyError {
    PyError::new("KeyError", message)
}

pub fn lookup_error(message: impl Into<String>) -> PyError {
    PyError::new("LookupError", message)
}

pub fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}
