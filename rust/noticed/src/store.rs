//! Small helpers over the catalogue.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Map, Value};

pub type Obj = Map<String, Value>;

pub fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub fn lookup_error(m: impl Into<String>) -> PyError {
    PyError::new("LookupError", m)
}

pub fn i(v: i64) -> Py {
    Py::Int(v.into())
}

pub fn opt_i(v: Option<i64>) -> Py {
    v.map_or(Py::None, i)
}

pub fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub fn opt_t(s: Option<&str>) -> Py {
    s.map_or(Py::None, t)
}

pub fn now() -> f64 {
    fusion_catalogue::clock::time()
}

pub fn objs(db: &Db, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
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

pub fn all(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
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

/// Whether a table is there (other parts of Fusion make theirs the first time they write).
pub fn table(st: &Store, name: &str) -> Result<bool> {
    Ok(!all(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE name = ?",
        &[t(name)],
    )?
    .is_empty())
}

pub fn text<'a>(o: &'a Obj, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn num(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

pub fn real(o: &Obj, k: &str) -> Option<f64> {
    o.get(k).and_then(Value::as_f64)
}
