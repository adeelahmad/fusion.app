//! `dynamodb_get`, `dynamodb_put`, `dynamodb_query`: items in and out as plain JSON, made into DynamoDB's typed
//! attribute values (`{"S": ..}`, `{"N": ..}`, `{"M": ..}`) on the way in and back on the way out.

use fusion_compute_kit::aws::{Aws, Fault};
use serde_json::{Map, Value, json};

use super::{need, outputs, pass, value};

/// The most items one query node gathers over its pages.
pub const QUERY_MAX: usize = 1000;

const TAGS: [&str; 10] = ["S", "N", "B", "BOOL", "NULL", "M", "L", "SS", "NS", "BS"];

/// Whether `v` is already a typed attribute value (`{"S": "x"}`): one key, one of DynamoDB's tags.
fn typed(v: &Value) -> bool {
    match v.as_object() {
        Some(o) if o.len() == 1 => o.keys().all(|k| TAGS.contains(&k.as_str())),
        _ => false,
    }
}

/// Plain JSON as a DynamoDB attribute value; one that is typed already is kept.
pub fn to_av(v: &Value) -> Value {
    if typed(v) {
        return v.clone();
    }
    match v {
        Value::Null => json!({"NULL": true}),
        Value::Bool(b) => json!({"BOOL": b}),
        Value::Number(n) => json!({"N": n.to_string()}),
        Value::String(s) => json!({"S": s}),
        Value::Array(a) => json!({"L": a.iter().map(to_av).collect::<Vec<_>>()}),
        Value::Object(o) => json!({"M": to_item(o)}),
    }
}

/// A plain object as an item (each value typed).
fn to_item(o: &Map<String, Value>) -> Value {
    Value::Object(o.iter().map(|(k, v)| (k.clone(), to_av(v))).collect())
}

/// A DynamoDB attribute value (as the layer answers it: tags in lower case) as plain JSON. Numbers stay
/// numbers when JSON can hold them, else text; binary stays base64 text.
pub fn from_av(v: &Value) -> Value {
    let Some((tag, inner)) = v.as_object().and_then(|o| o.iter().next()) else {
        return v.clone();
    };
    let number = |s: &str| {
        serde_json::from_str::<serde_json::Number>(s)
            .map(Value::Number)
            .unwrap_or_else(|_| json!(s))
    };
    match tag.to_ascii_lowercase().as_str() {
        "s" | "b" => inner.clone(),
        "n" => number(inner.as_str().unwrap_or("")),
        "bool" => inner.clone(),
        "null" => Value::Null,
        "m" => from_item(inner),
        "l" => Value::Array(
            inner
                .as_array()
                .into_iter()
                .flatten()
                .map(from_av)
                .collect(),
        ),
        "ss" | "bs" => inner.clone(),
        "ns" => Value::Array(
            inner
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| number(n.as_str().unwrap_or("")))
                .collect(),
        ),
        _ => v.clone(),
    }
}

/// An attribute value as the layer answers it (`{"s": "x"}`) back in AWS's own form (`{"S": "x"}`), unchanged
/// otherwise (binary stays binary).
fn upper(v: &Value) -> Value {
    let Some((tag, inner)) = v.as_object().and_then(|o| o.iter().next()) else {
        return v.clone();
    };
    let inner = match tag.as_str() {
        "m" => Value::Object(
            inner
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, x)| (k.clone(), upper(x)))
                .collect(),
        ),
        "l" => Value::Array(inner.as_array().into_iter().flatten().map(upper).collect()),
        _ => inner.clone(),
    };
    let mut out = Map::new();
    out.insert(tag.to_ascii_uppercase(), inner);
    Value::Object(out)
}

/// An item (a map of attribute values) as a plain object.
pub fn from_item(v: &Value) -> Value {
    match v.as_object() {
        Some(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), from_av(v))).collect()),
        None => Value::Null,
    }
}

/// A param that must be a JSON object (an input of the same name wins).
fn object(job: &Value, key: &str, what: &str) -> Result<Map<String, Value>, Fault> {
    match value(job, key) {
        Some(Value::Object(o)) => Ok(o),
        Some(_) => Err(Fault::setup(
            what,
            format!("`{key}` must be a JSON object, like {{\"pk\": \"a\"}}"),
        )),
        None => Err(Fault::setup(
            what,
            format!("the param `{key}` isn't set: set it on the node, or wire a JSON object to it"),
        )),
    }
}

/// Expression values (`{":p": "a"}`) typed, and names passed, when set.
fn expressions(job: &Value, p: &mut Value) {
    if let Some(Value::Object(v)) = value(job, "expression_attribute_values") {
        p["expression_attribute_values"] = to_item(&v);
    }
    pass(job, &["expression_attribute_names"], p);
}

pub fn get(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "DynamoDB get";
    let table = need(job, "table_name", what)?;
    let key = object(job, "key", what)?;
    let mut p = json!({"table_name": table, "key": to_item(&key)});
    pass(job, &["consistent_read", "projection_expression"], &mut p);
    pass(job, &["expression_attribute_names"], &mut p);
    let a = aws.call("dynamodb", "GetItem", &p, json!({}))?;
    let found = a["item"].is_object();
    Ok(outputs(
        json!({"item": from_item(&a["item"]), "found": found}),
    ))
}

pub fn put(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "DynamoDB put";
    let table = need(job, "table_name", what)?;
    let item = object(job, "item", what)?;
    let mut p = json!({"table_name": table, "item": to_item(&item)});
    pass(job, &["condition_expression"], &mut p);
    expressions(job, &mut p);
    aws.call("dynamodb", "PutItem", &p, json!({}))?;
    Ok(outputs(
        json!({"written": {"table_name": table, "item": item}}),
    ))
}

pub fn query(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "DynamoDB query";
    let table = need(job, "table_name", what)?;
    let condition = need(job, "key_condition_expression", what)?;
    let max = job["params"]["limit"]
        .as_u64()
        .map_or(QUERY_MAX, |n| (n as usize).clamp(1, QUERY_MAX));
    let mut items = Vec::new();
    let mut start: Option<Value> = None;
    let more = loop {
        let mut p = json!({"table_name": table, "key_condition_expression": condition,
                           "limit": max - items.len()});
        pass(
            job,
            &[
                "index_name",
                "filter_expression",
                "projection_expression",
                "scan_index_forward",
                "consistent_read",
            ],
            &mut p,
        );
        expressions(job, &mut p);
        if let Some(s) = &start {
            p["exclusive_start_key"] = s.clone();
        }
        let a = aws.call("dynamodb", "Query", &p, json!({}))?;
        items.extend(a["items"].as_array().into_iter().flatten().map(from_item));
        // the layer answers in snake_case, item keys included: send AWS's own form back
        start = a["last_evaluated_key"]
            .as_object()
            .map(|k| Value::Object(k.iter().map(|(n, v)| (n.clone(), upper(v))).collect()));
        if start.is_none() || items.len() >= max {
            break start.is_some();
        }
    };
    Ok(outputs(
        json!({"items": items, "count": items.len(), "more": more}),
    ))
}
