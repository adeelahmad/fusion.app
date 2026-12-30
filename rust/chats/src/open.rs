//! The shapes many tools share: OpenAI's messages (`{"messages": [{role, content, …}]}`, as JSON or JSON Lines, which
//! is what Fusion and most datasets write), Open WebUI's export around it, and ShareGPT (`{"conversations": [{from,
//! value}]}`).

use serde_json::{Value, json};

use crate::parts::Parts;
use crate::{App, Attached, Chat, What, aside, dates, result, tool, whole};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// A file that holds conversations under a name: `{"conversations": [{…, "messages": […]}]}`.
pub(crate) fn list_in(v: &Value) -> Option<&Vec<Value>> {
    ["conversations", "chats", "data"]
        .iter()
        .filter_map(|k| v[*k].as_array())
        .find(|a| {
            a.first().is_some_and(|c| {
                [
                    "messages",
                    "mapping",
                    "chat_messages",
                    "chat",
                    "conversations",
                ]
                .iter()
                .any(|k| c.get(*k).is_some())
            })
        })
}

fn words(content: &Value) -> (String, Vec<Attached>) {
    match content {
        Value::String(t) => (t.clone(), Vec::new()),
        Value::Array(a) => {
            let mut files = Vec::new();
            let text = a
                .iter()
                .filter_map(|b| {
                    if let Some(t) = b["text"].as_str() {
                        return Some(t.to_string());
                    }
                    if b["type"].as_str().is_some_and(|t| t.contains("image")) {
                        files.push(Attached {
                            name: format!("picture-{}", files.len() + 1),
                            what: What::Missing,
                        });
                    }
                    b.as_str().map(str::to_string)
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (text, files)
        }
        Value::Object(_) => (s(content, "text").to_string(), Vec::new()),
        _ => (String::new(), Vec::new()),
    }
}

/// Open WebUI keeps every branch by id, and which message was open.
fn webui(chat: &Value) -> Option<Vec<Value>> {
    let h = &chat["history"];
    let all = h["messages"].as_object()?;
    let mut at = h["currentId"].as_str();
    let mut out = Vec::new();
    while let Some(m) = at.and_then(|id| all.get(id)) {
        if out.len() > all.len() {
            break;
        }
        out.push(m.clone());
        at = m["parentId"].as_str();
    }
    out.reverse();
    (!out.is_empty()).then_some(out)
}

fn first_time(v: &Value, keys: &[&str]) -> f64 {
    keys.iter()
        .map(|k| dates::secs(&v[*k]))
        .find(|t| *t > 0.0)
        .unwrap_or(0.0)
}

/// Whose a chat in Fusion's own export is, and its key there, from what the export says about it.
pub(crate) fn whose(meta: &Value, created: f64) -> (App, String) {
    let from = &meta["from"];
    match App::parse(s(from, "app")) {
        Some(app) if !s(from, "id").is_empty() => (app, s(from, "id").to_string()),
        // (its number is another chat's on another computer)
        _ => (
            App::Fusion,
            format!("{}@{:.0}", meta["conversation_id"], created.floor()),
        ),
    }
}

pub fn read(v: &Value) -> Option<Chat> {
    let inner = &v["chat"];
    let (v2, messages) = if inner.is_object() {
        let list = webui(inner).or_else(|| inner["messages"].as_array().cloned())?;
        (inner, list)
    } else {
        let a = v["messages"]
            .as_array()
            .or_else(|| v["conversations"].as_array())?;
        (v, a.clone())
    };
    let meta = &v2["metadata"];
    let turns = meta["turns"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut p = Parts::default();
    let mut name = std::collections::HashMap::new();
    let mut system = String::new();
    let mut known = 0;
    // which of Fusion's own turns this is
    let mut turn = 0;
    for m in &messages {
        let role = m["role"].as_str().unwrap_or(s(m, "from"));
        let (text, mut files) = words(if m.get("content").is_some() {
            &m["content"]
        } else {
            &m["value"]
        });
        let mut at = first_time(
            m,
            &["timestamp", "created_at", "create_time", "createdAt", "at"],
        );
        match role {
            "system" | "developer" if system.is_empty() => {
                system = text;
                known += 1;
            }
            "user" | "human" => {
                known += 1;
                if p.all.last().is_some() {
                    turn += 1;
                }
                let t = &turns.get(turn).unwrap_or(&Value::Null);
                if at == 0.0 {
                    at = dates::secs(&t["asked"]);
                }
                for f in t["attachments"].as_array().into_iter().flatten() {
                    if let Some(n) = f.as_str() {
                        files.push(Attached {
                            name: n.into(),
                            what: What::Missing,
                        });
                    }
                }
                p.user(&text, at, files);
            }
            "assistant" | "gpt" | "model" | "bot" => {
                known += 1;
                let t = turns.get(turn).unwrap_or(&Value::Null);
                if at == 0.0 {
                    at = dates::secs(&t["answered"]);
                }
                let calls = m["tool_calls"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                for (k, kind) in [("reasoning_content", "thinking"), ("reasoning", "thinking")] {
                    if let Some(r) = m[k].as_str().filter(|r| !r.trim().is_empty()) {
                        p.step(aside(kind, r), at);
                    }
                }
                if !calls.is_empty() && !text.trim().is_empty() {
                    p.step(aside("note", &text), at);
                } else {
                    p.says(&text, at);
                }
                for c in calls {
                    let f = &c["function"];
                    let args = match &f["arguments"] {
                        Value::String(a) => {
                            serde_json::from_str(a).unwrap_or_else(|_| json!({"input": a}))
                        }
                        a => a.clone(),
                    };
                    name.insert(s(c, "id").to_string(), s(f, "name").to_string());
                    p.step(tool(s(f, "name"), args), at);
                }
                if !files.is_empty() || !text.trim().is_empty() {
                    let a = p.answer(at);
                    a.files.extend(files);
                    a.model = m["model"]
                        .as_str()
                        .or_else(|| t["model"].as_str())
                        .or_else(|| v2["model"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    a.sources
                        .extend(t["sources"].as_array().into_iter().flatten().cloned());
                }
            }
            "tool" | "function" | "observation" => {
                known += 1;
                let n = name
                    .get(s(m, "tool_call_id"))
                    .cloned()
                    .unwrap_or_else(|| m["name"].as_str().unwrap_or("tool").into());
                p.step(result(&n, &text), at);
            }
            _ => {}
        }
    }
    // a list of something else that happens to be called messages
    if known * 2 < messages.len() {
        return None;
    }
    if !system.trim().is_empty() {
        let first = p.all.iter_mut().find(|m| m.role == crate::Role::Assistant);
        if let Some(m) = first {
            m.steps
                .insert(0, aside("note", &format!("Instructions: {system}")));
        }
    }
    let fusion = s(meta, "source") == "fusion.ask";
    let created = [
        first_time(v, &["created_at", "created", "create_time", "createdAt"]),
        first_time(v2, &["timestamp"]),
        first_time(meta, &["created"]),
    ];
    let updated = [
        first_time(v, &["updated_at", "updated", "update_time", "updatedAt"]),
        first_time(meta, &["updated"]),
    ];
    let pick = |a: &[f64]| a.iter().copied().find(|t| *t > 0.0).unwrap_or(0.0);
    let title = [
        s(v, "title"),
        s(v2, "title"),
        s(v, "name"),
        s(meta, "title"),
    ]
    .into_iter()
    .find(|t| !t.is_empty())
    .unwrap_or_default();
    let created = pick(&created);
    // (brought into that Fusion from another app: still that app's)
    let from = &meta["from"];
    let (app, key) = if fusion {
        whose(meta, created)
    } else {
        let key = [&v["id"], &v["conversation_id"], &v["uuid"]]
            .into_iter()
            .find_map(|k| match k {
                Value::String(t) if !t.is_empty() => Some(t.clone()),
                Value::Number(n) => Some(format!("{n}@{created:.0}")),
                _ => None,
            })
            .unwrap_or_default();
        (App::Other, key)
    };
    whole(Chat {
        app,
        key,
        title: title.into(),
        created,
        updated: pick(&updated),
        url: s(from, "url").to_string(),
        starred: meta["starred"] == true || v["pinned"] == true,
        messages: p.all,
    })
}
