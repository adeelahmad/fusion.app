//! Python values to JSON and back, as the bindings and the recordings carry them: floats stay floats,
//! big ints are `{"$int": digits}`, NaN and the infinities `{"$num": ...}`, tuples `{"$tuple": [...]}`,
//! dicts with keys that aren't strings `{"$dict": [[k, v], ...]}`, dates `{"$repr": "date"}`.

use num_bigint::BigInt;
use num_traits::ToPrimitive;
use serde_json::{Map, Number, Value, json};

use crate::value::{Dict, Py};

pub fn to_json(v: &Py) -> Value {
    match v {
        Py::None => Value::Null,
        Py::Bool(b) => Value::Bool(*b),
        Py::Int(i) => match i.to_i64() {
            Some(n) => json!(n),
            None => json!({"$int": i.to_string()}),
        },
        Py::Float(f) => {
            if f.is_nan() {
                json!({"$num": "NaN"})
            } else if f.is_infinite() {
                json!({"$num": if *f > 0.0 { "Infinity" } else { "-Infinity" }})
            } else if *f == 0.0 && f.is_sign_negative() {
                json!({"$num": "-0"})
            } else {
                Number::from_f64(*f).map_or(Value::Null, Value::Number)
            }
        }
        Py::Str(s) => Value::String(s.clone()),
        Py::Bytes(b) => json!({"$bytes": b}),
        Py::List(items) => Value::Array(items.iter().map(to_json).collect()),
        Py::Tuple(items) => json!({"$tuple": items.iter().map(to_json).collect::<Vec<_>>()}),
        Py::Dict(d) => {
            if d.iter().all(|(k, _)| matches!(k, Py::Str(_))) {
                let mut map = Map::new();
                for (k, v) in d.iter() {
                    if let Py::Str(k) = k {
                        map.insert(k.clone(), to_json(v));
                    }
                }
                Value::Object(map)
            } else {
                json!({"$dict": d.iter().map(|(k, v)| json!([to_json(k), to_json(v)])).collect::<Vec<_>>()})
            }
        }
        Py::Date(_) => json!({"$repr": "date"}),
        Py::DateTime(_) => json!({"$repr": "datetime"}),
    }
}

pub fn from_json(v: &Value) -> Py {
    match v {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Number(n) => {
            if n.is_f64() {
                Py::Float(n.as_f64().unwrap_or(f64::NAN))
            } else if let Some(i) = n.as_i64() {
                Py::Int(BigInt::from(i))
            } else if let Some(u) = n.as_u64() {
                Py::Int(BigInt::from(u))
            } else {
                Py::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::String(s) => Py::Str(s.clone()),
        Value::Array(items) => Py::List(items.iter().map(from_json).collect()),
        Value::Object(o) => {
            if o.len() == 1 {
                let (key, inner) = o
                    .iter()
                    .next()
                    .map(|(k, v)| (k.as_str(), v))
                    .unwrap_or(("", v));
                let items = || inner.as_array().cloned().unwrap_or_default();
                match key {
                    "$tuple" => return Py::Tuple(items().iter().map(from_json).collect()),
                    "$set" => return Py::List(items().iter().map(from_json).collect()),
                    "$bytes" => {
                        let bytes: Option<Vec<u8>> = items()
                            .iter()
                            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
                            .collect();
                        if let Some(bytes) = bytes {
                            return Py::Bytes(bytes);
                        }
                    }
                    "$int" => {
                        if let Some(i) = inner.as_str().and_then(|s| s.parse::<BigInt>().ok()) {
                            return Py::Int(i);
                        }
                    }
                    "$float" => {
                        if let Some(f) = inner.as_str().and_then(|s| s.parse::<f64>().ok()) {
                            return Py::Float(f);
                        }
                    }
                    "$num" => {
                        return Py::Float(match inner.as_str() {
                            Some("Infinity") => f64::INFINITY,
                            Some("-Infinity") => f64::NEG_INFINITY,
                            Some("-0") => -0.0,
                            _ => f64::NAN,
                        });
                    }
                    "$dict" => {
                        let mut d = Dict::new();
                        for pair in items() {
                            if let Some([k, v]) = pair.as_array().map(Vec::as_slice) {
                                d.insert(from_json(k), from_json(v));
                            }
                        }
                        return Py::Dict(d);
                    }
                    _ => {}
                }
            }
            let mut d = Dict::new();
            for (k, x) in o {
                d.insert(Py::Str(k.clone()), from_json(x));
            }
            Py::Dict(d)
        }
    }
}
