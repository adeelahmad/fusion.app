//! A node's params against its step's JSON Schema: the subset the canvas's forms use (type, enum,
//! const, minimum/maximum and their exclusive forms, min/max length and items, properties, required,
//! additionalProperties, items). Unknown keywords are left alone.
//!
//! Defaults are the top-level properties' `default`s: a step gets its params with them filled in, and
//! the memo key leaves out every param equal to its default, so writing a default out, or leaving it
//! out, is the same work (and a param added later with a default doesn't change existing keys).

use serde_json::{Map, Value};

use crate::error::Problem;

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn join(at: &str, key: &str) -> String {
    if at.is_empty() {
        key.to_string()
    } else {
        format!("{at}.{key}")
    }
}

/// Checks `value` against `schema`, adding what's wrong to `out` (paths start at `at`).
pub fn check(schema: &Value, value: &Value, at: &str, out: &mut Vec<Problem>) {
    let Some(s) = schema.as_object() else { return };
    let mut bad = |message: String| out.push(Problem::new(at, "params", message));
    match s.get("type") {
        Some(Value::String(t)) if !type_ok(t, value) => {
            bad(format!("must be {t}, not {}", kind(value)));
            return;
        }
        Some(Value::Array(ts))
            if !ts
                .iter()
                .filter_map(Value::as_str)
                .any(|t| type_ok(t, value)) =>
        {
            let names: Vec<&str> = ts.iter().filter_map(Value::as_str).collect();
            bad(format!(
                "must be one of {}, not {}",
                names.join(", "),
                kind(value)
            ));
            return;
        }
        _ => {}
    }
    if let Some(Value::Array(choices)) = s.get("enum")
        && !choices.contains(value)
    {
        let shown: Vec<String> = choices.iter().map(Value::to_string).collect();
        bad(format!("must be one of {}", shown.join(", ")));
    }
    if let Some(c) = s.get("const")
        && c != value
    {
        bad(format!("must be {c}"));
    }
    if let Some(x) = value.as_f64() {
        let limit = |k: &str| s.get(k).and_then(Value::as_f64);
        if let Some(m) = limit("minimum").filter(|m| x < *m) {
            bad(format!("must be at least {m}"));
        }
        if let Some(m) = limit("maximum").filter(|m| x > *m) {
            bad(format!("must be at most {m}"));
        }
        if let Some(m) = limit("exclusiveMinimum").filter(|m| x <= *m) {
            bad(format!("must be more than {m}"));
        }
        if let Some(m) = limit("exclusiveMaximum").filter(|m| x >= *m) {
            bad(format!("must be less than {m}"));
        }
    }
    if let Some(text) = value.as_str() {
        let n = text.chars().count() as u64;
        if let Some(m) = s
            .get("minLength")
            .and_then(Value::as_u64)
            .filter(|m| n < *m)
        {
            bad(format!("must be at least {m} characters"));
        }
        if let Some(m) = s
            .get("maxLength")
            .and_then(Value::as_u64)
            .filter(|m| n > *m)
        {
            bad(format!("must be at most {m} characters"));
        }
    }
    if let Some(items) = value.as_array() {
        let n = items.len() as u64;
        if let Some(m) = s.get("minItems").and_then(Value::as_u64).filter(|m| n < *m) {
            bad(format!("must have at least {m} items"));
        }
        if let Some(m) = s.get("maxItems").and_then(Value::as_u64).filter(|m| n > *m) {
            bad(format!("must have at most {m} items"));
        }
        if let Some(item_schema) = s.get("items").filter(|i| i.is_object()) {
            for (i, item) in items.iter().enumerate() {
                check(item_schema, item, &format!("{at}[{i}]"), out);
            }
        }
    }
    if let Some(obj) = value.as_object() {
        let props = s.get("properties").and_then(Value::as_object);
        if let Some(Value::Array(required)) = s.get("required") {
            for r in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(r) {
                    out.push(Problem::new(join(at, r), "params", "is required"));
                }
            }
        }
        for (k, v) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(sub) => check(sub, v, &join(at, k), out),
                None => match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        out.push(Problem::new(
                            join(at, k),
                            "params",
                            "isn't a parameter of this step",
                        ));
                    }
                    Some(sub @ Value::Object(_)) => check(sub, v, &join(at, k), out),
                    _ => {}
                },
            }
        }
    }
}

fn defaults(schema: &Value) -> Map<String, Value> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| {
            props
                .iter()
                .filter_map(|(k, p)| p.get("default").map(|d| (k.clone(), d.clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// The params a step gets: the node's, with the schema's top-level defaults for what they leave out.
pub fn with_defaults(schema: &Value, params: &Value) -> Value {
    let mut out = defaults(schema);
    if let Some(given) = params.as_object() {
        for (k, v) in given {
            out.insert(k.clone(), v.clone());
        }
        return Value::Object(out);
    }
    if params.is_null() {
        Value::Object(out)
    } else {
        params.clone()
    }
}

/// The params as the memo key counts them: the node's, without those equal to their default.
pub fn without_defaults(schema: &Value, params: &Value) -> Value {
    let d = defaults(schema);
    match params.as_object() {
        Some(given) => Value::Object(
            given
                .iter()
                .filter(|(k, v)| d.get(*k) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        None if params.is_null() => Value::Object(Map::new()),
        None => params.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["model"],
            "properties": {
                "model": {"type": "string", "enum": ["small", "large"]},
                "threshold": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.3},
                "every_s": {"type": "integer", "exclusiveMinimum": 0, "default": 60},
                "langs": {"type": "array", "items": {"type": "string", "minLength": 2}, "maxItems": 3}
            }
        })
    }

    fn problems(v: Value) -> Vec<String> {
        let mut out = Vec::new();
        check(&schema(), &v, "nodes.ocr.params", &mut out);
        out.into_iter()
            .map(|p| format!("{}: {}", p.at, p.message))
            .collect()
    }

    #[test]
    fn checks() {
        assert!(
            problems(json!({"model": "small", "threshold": 0.5, "langs": ["en", "ur"]})).is_empty()
        );
        assert_eq!(problems(json!({})), ["nodes.ocr.params.model: is required"]);
        assert_eq!(
            problems(
                json!({"model": "huge", "threshold": 2, "every_s": 0, "langs": ["e"], "x": 1})
            ),
            [
                "nodes.ocr.params.model: must be one of \"small\", \"large\"",
                "nodes.ocr.params.threshold: must be at most 1",
                "nodes.ocr.params.every_s: must be more than 0",
                "nodes.ocr.params.langs[0]: must be at least 2 characters",
                "nodes.ocr.params.x: isn't a parameter of this step",
            ]
        );
        assert_eq!(
            problems(json!([1])),
            ["nodes.ocr.params: must be object, not a list"]
        );
    }

    #[test]
    fn defaults_in_and_out() {
        let s = schema();
        assert_eq!(
            with_defaults(&s, &json!({"model": "small", "threshold": 0.9})),
            json!({"threshold": 0.9, "every_s": 60, "model": "small"})
        );
        assert_eq!(
            without_defaults(
                &s,
                &json!({"model": "small", "threshold": 0.3, "every_s": 30})
            ),
            json!({"model": "small", "every_s": 30})
        );
        assert_eq!(without_defaults(&s, &Value::Null), json!({}));
    }
}
