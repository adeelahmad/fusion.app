//! ChatGPT's export: a zip with `conversations.json` (or `conversations-000.json` and on), the pictures and files
//! beside it. A conversation is a tree of messages, a branch for every edited question or second answer; the branch
//! that was open is the one read.

use serde_json::{Value, json};

use crate::parts::Parts;
use crate::{App, Attached, Chat, Look, What, aside, dates, result, tool, whole};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// The messages from the first to the one that was open.
fn branch(v: &Value) -> Vec<&Value> {
    let Some(nodes) = v["mapping"].as_object() else {
        return Vec::new();
    };
    let newest = || {
        nodes
            .iter()
            .filter(|(_, n)| n["children"].as_array().is_none_or(Vec::is_empty))
            .max_by(|a, b| {
                let t = |n: &Value| dates::secs(&n["message"]["create_time"]);
                t(a.1).total_cmp(&t(b.1))
            })
            .map(|(id, _)| id.as_str())
    };
    let mut at = v["current_node"]
        .as_str()
        .filter(|id| nodes.contains_key(*id))
        .or_else(newest);
    let mut out = Vec::new();
    while let Some(id) = at {
        let Some(n) = nodes.get(id) else { break };
        // (a tree that goes round in circles)
        if out.len() > nodes.len() {
            break;
        }
        if n["message"].is_object() {
            out.push(&n["message"]);
        }
        at = n["parent"].as_str();
    }
    out.reverse();
    out
}

/// What a message shows, and the pictures in it.
fn shown(content: &Value) -> (String, Vec<(String, &'static str)>) {
    let mut text = Vec::new();
    let mut pictures = Vec::new();
    for p in content["parts"].as_array().into_iter().flatten() {
        match p {
            Value::String(t) if !t.trim().is_empty() => text.push(t.trim().to_string()),
            Value::Object(_) => {
                if let Some(a) = p["asset_pointer"].as_str() {
                    // (a voice chat keeps what was said as a sound beside its words)
                    let sort = if s(p, "content_type").contains("audio") {
                        "sound"
                    } else {
                        "picture"
                    };
                    pictures.push((a.to_string(), sort));
                } else if let Some(t) = p["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    // what was said in a voice chat
                    text.push(t.trim().to_string());
                }
            }
            _ => {}
        }
    }
    if text.is_empty()
        && let Some(t) = content["text"]
            .as_str()
            .or_else(|| content["result"].as_str())
    {
        text.push(t.trim().to_string());
    }
    (text.join("\n\n"), pictures)
}

/// Marks only ChatGPT's own page can show: `【12†source】`, and names between private characters.
fn without_marks(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find(['【', '\u{e200}']) {
        out.push_str(&rest[..i]);
        let from = &rest[i..];
        let (end, short) = if from.starts_with('【') {
            (
                '】',
                from.find('】')
                    .is_some_and(|n| n < 120 && from[..n].contains('†')),
            )
        } else {
            ('\u{e201}', from.contains('\u{e201}'))
        };
        let first = from.chars().next().map_or(1, char::len_utf8);
        match from.find(end).filter(|_| short) {
            Some(n) => {
                rest = &from[n + end.len_utf8()..];
                // ("in 31 minutes 【12†source】.": no gap is left before the full stop)
                if rest.starts_with(['.', ',', ';', ':', '!', '?', ')']) {
                    out.truncate(out.trim_end_matches(' ').len());
                }
            }
            None => {
                if end == '】' {
                    out.push_str(&from[..first]);
                }
                rest = &from[first..];
            }
        }
    }
    out.push_str(rest);
    out.chars()
        .filter(|c| !('\u{e200}'..='\u{e20f}').contains(c))
        .collect()
}

/// The answer's words with its references written out, and the pages they lead to.
fn referenced(text: &str, meta: &Value, parts: &mut Parts) -> String {
    let mut t = text.to_string();
    for r in meta["content_references"].as_array().into_iter().flatten() {
        let mark = s(r, "matched_text");
        // (a reference to the whole answer is a space)
        if !mark.trim().is_empty() {
            t = t.replace(mark, r["alt"].as_str().unwrap_or_default());
        }
        for p in std::iter::once(r)
            .chain(r["items"].as_array().into_iter().flatten())
            .chain(r["sources"].as_array().into_iter().flatten())
        {
            parts.source(s(p, "url"), s(p, "title"));
        }
    }
    for c in meta["citations"].as_array().into_iter().flatten() {
        let m = &c["metadata"];
        parts.source(s(m, "url"), s(m, "title"));
    }
    without_marks(&t)
}

pub fn read(v: &Value, look: &Look) -> Option<Chat> {
    let mut p = Parts::default();
    let mut model = String::new();
    for m in branch(v) {
        let meta = &m["metadata"];
        if meta["is_visually_hidden_from_conversation"] == true || m["weight"] == 0.0 {
            continue;
        }
        let at = dates::secs(&m["create_time"]);
        let content = &m["content"];
        let kind = s(content, "content_type");
        let role = s(&m["author"], "role");
        let to = m["recipient"].as_str().unwrap_or("all");
        let (text, pictures) = shown(content);
        let pictures = pictures.iter().enumerate().map(|(i, (a, sort))| Attached {
            name: format!("{sort}-{}", i + 1),
            what: look.id(a),
        });
        match (role, kind) {
            (_, "user_editable_context" | "model_editable_context") | ("system", _) => {}
            ("user", _) => {
                let mut files: Vec<Attached> = Vec::new();
                for a in meta["attachments"].as_array().into_iter().flatten() {
                    let name = a["name"].as_str().unwrap_or("file").to_string();
                    let what = match look.id(s(a, "id")) {
                        What::Missing => look.name(&name),
                        w => w,
                    };
                    files.push(Attached { name, what });
                }
                // a picture sent is in both lists
                for a in pictures {
                    if a.what == What::Missing && !files.is_empty()
                        || files.iter().any(|f| f.what == a.what)
                    {
                        continue;
                    }
                    files.push(a);
                }
                p.user(&text, at, files);
            }
            ("assistant", "thoughts") => {
                for t in content["thoughts"].as_array().into_iter().flatten() {
                    let said = [s(t, "summary"), s(t, "content")]
                        .into_iter()
                        .filter(|t| !t.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !said.is_empty() {
                        p.step(aside("thinking", &said), at);
                    }
                }
            }
            ("assistant", "reasoning_recap") => {
                let t = s(content, "content");
                if !t.is_empty() {
                    p.step(aside("note", t), at);
                }
            }
            ("assistant", _) if to != "all" => {
                let args = serde_json::from_str::<Value>(&text)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({"input": text}));
                p.step(tool(to, args), at);
            }
            ("assistant", _) => {
                let text = if kind == "code" && !text.is_empty() {
                    fusion_notes::md::fence(&text, s(content, "language"))
                } else {
                    referenced(&text, meta, &mut p)
                };
                p.says(&text, at);
                let named = s(meta, "model_slug");
                if !matches!(named, "" | "auto") && p.all.last().is_some() {
                    model = named.into();
                    p.answer(0.0).model = named.into();
                }
                p.answer(0.0).files.extend(pictures);
            }
            ("tool", _) => {
                let name = m["author"]["name"].as_str().unwrap_or("tool");
                if !text.is_empty() {
                    p.step(result(name, &without_marks(&text)), at);
                }
                // (a picture it made)
                p.answer(0.0).files.extend(pictures);
            }
            _ => {}
        }
    }
    // ("auto" picked a model without saying which)
    let own = Some(s(v, "default_model_slug"))
        .filter(|m| *m != "auto")
        .unwrap_or_default();
    for m in &mut p.all {
        if m.role == crate::Role::Assistant && m.model.is_empty() {
            m.model = if model.is_empty() { own } else { &model }.to_string();
        }
    }
    let id = v["conversation_id"].as_str().unwrap_or(s(v, "id"));
    let mut url = if id.is_empty() {
        String::new()
    } else {
        format!("https://chatgpt.com/c/{id}")
    };
    let (mut app, mut key) = (App::ChatGpt, id.to_string());
    // written by Fusion in this shape: it says whose chat it is
    let ours = &v["fusion"];
    if ours.is_object() {
        (app, key) = crate::open::whose(ours, dates::secs(&v["create_time"]));
        url = s(&ours["from"], "url").to_string();
    }
    whole(Chat {
        app,
        key,
        title: s(v, "title").into(),
        created: dates::secs(&v["create_time"]),
        updated: dates::secs(&v["update_time"]),
        url,
        starred: v["is_starred"] == true,
        messages: p.all,
    })
}
