//! Small helpers over the catalogue's connection: rows as JSON objects, parameters, one transaction.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Map, Value};

pub type Obj = Map<String, Value>;

pub fn i(v: i64) -> Py {
    Py::Int(v.into())
}

pub fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub fn f(x: f64) -> Py {
    Py::Float(x)
}

pub fn opt_i(v: Option<i64>) -> Py {
    v.map_or(Py::None, i)
}

pub fn opt_f(v: Option<f64>) -> Py {
    v.map_or(Py::None, f)
}

pub fn opt_t(v: Option<&str>) -> Py {
    v.map_or(Py::None, t)
}

/// JSON text, as a parameter.
pub fn j(v: &Value) -> Py {
    Py::Str(v.to_string())
}

/// Every row of a query, each as an object (column name to value).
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

pub fn obj(db: &Db, sql: &str, args: &[Py]) -> Result<Option<Obj>> {
    Ok(objs(db, sql, args)?.into_iter().next())
}

/// The first column of the first row, as a whole number.
pub fn int(db: &Db, sql: &str, args: &[Py]) -> Result<Option<i64>> {
    Ok(db
        .first(sql, args)?
        .and_then(|r| r.values.into_iter().next())
        .and_then(|v| fusion_catalogue::store::as_i64(&v)))
}

pub fn get_i(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

pub fn get_f(o: &Obj, k: &str) -> Option<f64> {
    o.get(k).and_then(Value::as_f64)
}

pub fn get_s(o: &Obj, k: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// A JSON column read back (text that isn't JSON, or NULL: `fallback`).
pub fn get_json(o: &Obj, k: &str, fallback: Value) -> Value {
    o.get(k)
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(fallback)
}

/// `f` in one transaction on the store's connection: committed when it returns Ok, rolled back otherwise.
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

/// Seconds since the epoch.
pub fn now() -> f64 {
    fusion_catalogue::clock::time()
}
