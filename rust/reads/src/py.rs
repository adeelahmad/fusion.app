//! Small helpers for the Python values the port passes around: building dicts and lists, and
//! reading a dict's keys as the original reads them (`key in d`, `d.get(key)`).

use pycompat::{Dict, Py};

pub fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

pub fn int(i: i64) -> Py {
    Py::Int(i.into())
}

pub fn float(x: f64) -> Py {
    Py::Float(x)
}

pub fn opt_s(x: Option<impl Into<String>>) -> Py {
    x.map_or(Py::None, |v| Py::Str(v.into()))
}

/// A dict from pairs, in order.
pub fn dict<const N: usize>(pairs: [(&str, Py); N]) -> Py {
    let mut d = Dict::new();
    for (k, v) in pairs {
        d.insert(s(k), v);
    }
    Py::Dict(d)
}

pub fn list(items: Vec<Py>) -> Py {
    Py::List(items)
}

pub fn strs<S: AsRef<str>>(items: &[S]) -> Py {
    Py::List(items.iter().map(|x| s(x.as_ref())).collect())
}

/// `d.get(key)` of a dict (None for what isn't a dict, or a missing key).
pub fn get<'a>(v: &'a Py, key: &str) -> Option<&'a Py> {
    match v {
        Py::Dict(d) => d.get_str(key),
        _ => None,
    }
}

/// `d.get(key)` with None for a missing key.
pub fn get_or_none<'a>(v: &'a Py, key: &str) -> &'a Py {
    get(v, key).unwrap_or(&Py::None)
}

/// `key in d`.
pub fn has(v: &Py, key: &str) -> bool {
    get(v, key).is_some()
}

/// `d[key] = value` on a Py dict (nothing for what isn't one).
pub fn set(v: &mut Py, key: &str, value: Py) {
    if let Py::Dict(d) = v {
        d.insert(s(key), value);
    }
}

/// `isinstance(v, (int, float)) and not isinstance(v, bool)`: the number.
pub fn number(v: &Py) -> Option<f64> {
    match v {
        Py::Int(i) => Some(pycompat::int_to_f64(i)),
        Py::Float(f) => Some(*f),
        _ => None,
    }
}

/// `int(v)` as Python reads it: ints, floats (truncated), bools and digit text (spaces around).
pub fn py_int(v: &Py) -> Result<i64, String> {
    match v {
        Py::Bool(b) => Ok(i64::from(*b)),
        Py::Int(i) => i.to_string().parse().map_err(|e| format!("{e}")),
        Py::Float(f) if f.is_finite() => Ok(f.trunc() as i64),
        Py::Float(f) if f.is_nan() => Err("ValueError: cannot convert float NaN to integer".into()),
        Py::Float(_) => Err("OverflowError: cannot convert float infinity to integer".into()),
        Py::Str(t) => pycompat::int_from_str(t)
            .map_err(|_| {
                format!(
                    "ValueError: invalid literal for int() with base 10: {}",
                    pycompat::str_repr(t)
                )
            })
            .and_then(|i| i.to_string().parse().map_err(|e| format!("{e}"))),
        other => Err(format!(
            "TypeError: int() argument must be a string, a bytes-like object or a real number, not '{}'",
            other.type_name()
        )),
    }
}

/// `float(v)`: Err(the TypeError or ValueError Python raises).
pub fn py_float(v: &Py) -> Result<f64, String> {
    match v {
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        Py::Int(i) => Ok(pycompat::int_to_f64(i)),
        Py::Float(f) => Ok(*f),
        Py::Str(t) => pycompat::float_from_str(t).map_err(|e| format!("ValueError: {e}")),
        other => Err(format!(
            "TypeError: float() argument must be a string or a real number, not '{}'",
            other.type_name()
        )),
    }
}

/// `v == ""` or `v == []` or None: no value given.
pub fn blank(v: &Py) -> bool {
    match v {
        Py::None => true,
        Py::Str(t) => t.is_empty(),
        Py::List(items) => items.is_empty(),
        _ => false,
    }
}

/// `for x in (v or [])`: what iterating a JSON value gives (a str its characters, a dict its keys);
/// the TypeError Python raises for a number.
pub fn iter_or_empty(v: Option<&Py>) -> fusion_config::Result<Vec<Py>> {
    match v {
        None => Ok(Vec::new()),
        Some(x) if !x.truthy() => Ok(Vec::new()),
        Some(Py::List(items) | Py::Tuple(items)) => Ok(items.clone()),
        Some(Py::Str(t)) => Ok(t.chars().map(|c| Py::Str(c.to_string())).collect()),
        Some(Py::Dict(d)) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        Some(Py::Bytes(b)) => Ok(b.iter().map(|&x| int(i64::from(x))).collect()),
        Some(other) => Err(fusion_config::PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// `(v or {}).get(key)`: None for a missing key or a falsy v; the AttributeError Python raises for
/// what isn't a dict.
pub fn dget<'a>(v: &'a Py, key: &str) -> fusion_config::Result<&'a Py> {
    match v {
        Py::Dict(d) => Ok(d.get_str(key).unwrap_or(&Py::None)),
        x if !x.truthy() => Ok(&Py::None),
        other => Err(fusion_config::PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'get'", other.type_name()),
        )),
    }
}

/// `sep.join(items)`: the TypeError Python raises for an item that isn't text.
pub fn join(sep: &str, items: &[Py]) -> fusion_config::Result<String> {
    let mut parts = Vec::with_capacity(items.len());
    for (i, x) in items.iter().enumerate() {
        match x {
            Py::Str(t) => parts.push(t.as_str()),
            other => {
                return Err(fusion_config::PyError::new(
                    "TypeError",
                    format!(
                        "sequence item {i}: expected str instance, {} found",
                        other.type_name()
                    ),
                ));
            }
        }
    }
    Ok(parts.join(sep))
}

/// `str(v or "")`.
pub fn str_or_empty(v: &Py) -> String {
    if v.truthy() {
        v.to_str()
    } else {
        String::new()
    }
}

/// `v.get(key)`: the AttributeError Python raises for what isn't a dict.
pub fn get_attr<'a>(v: &'a Py, key: &str) -> fusion_config::Result<&'a Py> {
    match v {
        Py::Dict(d) => Ok(d.get_str(key).unwrap_or(&Py::None)),
        other => Err(fusion_config::PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'get'", other.type_name()),
        )),
    }
}
