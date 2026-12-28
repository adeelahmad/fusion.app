//! Putting back what an action changed: the requests that undo it, worked out when it ran. A new thing is taken away
//! again, a merge comes apart, a filing goes back to where it was; an edit gives each field it changed its old value,
//! read just before ([`look`]). An action not here isn't undone from the changes list, and the list says so.

use serde_json::{Map, Value, json};

use crate::{Call, action, undo_args};

/// The read to make before `tool` runs, whose answer [`calls`] takes the old values from.
pub fn look(tool: &str, args: &Value) -> Option<Call> {
    let path = match tool {
        "recording_meta" => "/api/files/{id}/meta",
        "collection_rename" => "/api/collections/{id}",
        "collection_add" | "collection_remove" => "/api/collections/{cid}",
        "tag_remove" => "/api/resources/{target}/metadata",
        "dictionary_edit" | "dictionary_delete" => "/api/dictionary",
        "catch_up_mark" => "/api/catch-up",
        "flow_enable" => "/api/flows/{id}",
        _ => return None,
    };
    let asked = if path == "/api/dictionary" {
        json!({"limit": 10_000})
    } else {
        json!({"id": args["id"], "cid": args["cid"], "target": args["target"]})
    };
    Call::build("GET", path, &asked, &["id", "cid", "target"]).ok()
}

/// The first object, anywhere in `v`, with a `text` whose `id` is `id` (a list's row: a word, a promise).
fn row_with<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    match v {
        Value::Object(o) => {
            let mine = match o.get("id") {
                Some(Value::String(s)) => s == id,
                Some(Value::Number(n)) => n.to_string() == id,
                _ => false,
            };
            if mine && o.contains_key("text") {
                return Some(v);
            }
            o.values().find_map(|x| row_with(x, id))
        }
        Value::Array(a) => a.iter().find_map(|x| row_with(x, id)),
        _ => None,
    }
}

fn word(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// `keys` of `args` with the values they had in `old` (nothing there: an empty string, which clears a field).
fn old_values(args: &Value, old: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter(|k| args.get(**k).is_some())
        .map(|k| {
            let v = old.get(*k).cloned().unwrap_or(Value::Null);
            (k.to_string(), if v.is_null() { json!("") } else { v })
        })
        .collect()
}

fn send(method: &str, path: String, body: Value) -> Call {
    Call {
        method: method.into(),
        path,
        query: Vec::new(),
        body: (method != "DELETE").then_some(body),
    }
}

/// The requests that put back what `tool` did with `args`, in order: from its answer, and from what [`look`] read
/// before it. Empty: it can't be undone from here.
pub fn calls(tool: &str, args: &Value, before: &Value, answer: &Value) -> Vec<Call> {
    let id = word(&args["id"]);
    let at = |base: &str| format!("{base}/{}", crate::encode(&id));
    let edit = |path: String, body: Map<String, Value>| {
        if body.is_empty() || before.is_null() {
            Vec::new()
        } else {
            vec![send("PATCH", path, Value::Object(body))]
        }
    };
    match tool {
        "recording_meta" => {
            let mut body = old_values(args, before, &["title", "description", "notes"]);
            if let Some(f) = args["fields"].as_object() {
                let was = |name: &str| {
                    before["fields"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|r| {
                            r["name"]
                                .as_str()
                                .is_some_and(|n| n.eq_ignore_ascii_case(name))
                        })
                        .map_or(Value::Null, |r| r["value"].clone())
                };
                let old: Map<String, Value> = f.keys().map(|k| (k.clone(), was(k))).collect();
                body.insert("fields".into(), Value::Object(old));
            }
            edit(format!("{}/meta", at("/api/files")), body)
        }
        "collection_rename" => {
            let mut body = old_values(args, before, &["name", "description"]);
            if args.get("starred").is_some() {
                let on = before["starred"].as_bool().unwrap_or(false)
                    || before["starred"].as_i64().unwrap_or(0) != 0;
                body.insert("starred".into(), json!(on));
            }
            edit(at("/api/collections"), body)
        }
        "todo_done" => vec![send("PATCH", at("/api/todos"), json!({"done": false}))],
        "dictionary_edit" => match row_with(before, &id) {
            Some(old) => edit(
                at("/api/dictionary"),
                old_values(args, old, &["text", "kind", "shortcut", "note", "lang"]),
            ),
            None => Vec::new(),
        },
        "dictionary_delete" => match row_with(before, &id) {
            Some(old) => {
                let body: Map<String, Value> = ["text", "kind", "shortcut", "note", "lang"]
                    .iter()
                    .filter_map(|k| {
                        Some((k.to_string(), old.get(*k).filter(|v| !v.is_null())?.clone()))
                    })
                    .collect();
                vec![send("POST", "/api/dictionary".into(), Value::Object(body))]
            }
            None => Vec::new(),
        },
        "catch_up_mark" => match row_with(before, &id) {
            Some(old) => {
                let mut body = old_values(args, old, &["text", "due"]);
                if args.get("state").is_some() {
                    let was = old["state"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("open");
                    body.insert("state".into(), json!(was));
                }
                edit(at("/api/catch-up/items"), body)
            }
            None => Vec::new(),
        },
        "catch_up_add" => match word(&answer["id"]) {
            n if n.is_empty() => Vec::new(),
            n => vec![send(
                "DELETE",
                format!("/api/catch-up/items/{n}"),
                Value::Null,
            )],
        },
        "dictionary_add" => match (&answer["new"], word(&answer["entry"]["id"])) {
            (Value::Bool(true), n) if !n.is_empty() => vec![send(
                "DELETE",
                format!("/api/dictionary/{}", crate::encode(&n)),
                Value::Null,
            )],
            _ => Vec::new(),
        },
        "flow_enable" => match before["enabled"]
            .as_bool()
            .or(before["flow"]["enabled"].as_bool())
        {
            Some(on) => vec![send("PATCH", at("/api/flows"), json!({"enabled": on}))],
            None => Vec::new(),
        },
        "people_merge" | "graph_merge" => {
            let (key, base) = if tool == "people_merge" {
                ("merges", "/api/merges")
            } else {
                ("merged", "/api/graph/merges")
            };
            // the last one comes apart first
            let ids = answer[key].as_array().into_iter().flatten().rev();
            ids.filter_map(|m| m.as_i64().or(m["id"].as_i64()))
                .map(|m| send("POST", format!("{base}/{m}/undo"), json!({})))
                .collect()
        }
        "home_file" => answer["filed"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                let body = json!({"targets": [f["target"]], "home_id": f["before"]});
                send("PUT", "/api/homes/file".into(), body)
            })
            .collect(),
        "home_delete" if answer["home"].is_object() => {
            vec![send("POST", "/api/homes/restore".into(), answer.clone())]
        }
        // only the tags this step put on come off again, and only those that were there go back
        "tag_add" | "tag_remove" => {
            let (key, tags) = if tool == "tag_add" {
                ("remove", answer["added"].as_array().cloned())
            } else {
                let had = before["tags"].as_array().cloned().unwrap_or_default();
                let same =
                    |a: &Value, b: &Value| word(a).trim().eq_ignore_ascii_case(word(b).trim());
                let gone = args["remove"].as_array().cloned().unwrap_or_default();
                let back = |t: &Value| gone.iter().any(|g| same(g, t));
                ("add", Some(had.into_iter().filter(back).collect()))
            };
            let target = crate::encode(&word(&args["target"]));
            match tags {
                Some(t) if !t.is_empty() => vec![send(
                    "POST",
                    format!("/api/resources/{target}/tags"),
                    json!({key: t}),
                )],
                _ => Vec::new(),
            }
        }
        // what was in the collection already mustn't come out of it: only when the count says each one moved
        "collection_add" | "collection_remove" => {
            let took_out = match args["action"].as_str() {
                Some("remove") => true,
                Some("add") | None => false,
                Some(_) => return Vec::new(),
            };
            let count = |v: &Value| v["count"].as_i64();
            let moved = match (count(before), count(&answer["collection"])) {
                (Some(a), Some(b)) => (b - a).abs(),
                _ => return Vec::new(),
            };
            if args["ids"]
                .as_array()
                .is_none_or(|v| v.len() as i64 != moved)
                || moved == 0
            {
                return Vec::new();
            }
            let cid = crate::encode(&word(&args["cid"]));
            let how = if took_out { "add" } else { "remove" };
            vec![send(
                "POST",
                format!("/api/collections/{cid}/items"),
                json!({"ids": args["ids"], "action": how}),
            )]
        }
        _ => action(tool)
            .and_then(|a| a.undo)
            .and_then(|u| {
                let back = action(u.action)?;
                back.request(&undo_args(&u, args, answer)).ok()
            })
            .into_iter()
            .collect(),
    }
}

/// The named action a raw request makes (a `fusion_api` call), with the arguments it would have had.
pub fn named(method: &str, path: &str, body: &Value) -> Option<(&'static str, Value)> {
    let a = crate::registry::ACTIONS
        .iter()
        .find(|a| a.method.eq_ignore_ascii_case(method) && crate::fits(a.path, path))?;
    let mut args = body.as_object().cloned().unwrap_or_default();
    for (want, got) in a.path.split('/').zip(path.split('/')) {
        if let Some(name) = want.strip_prefix('{').and_then(|w| w.strip_suffix('}')) {
            args.insert(name.to_string(), json!(got));
        }
    }
    Some((a.name, Value::Object(args)))
}
