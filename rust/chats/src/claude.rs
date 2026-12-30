//! Claude's export: a zip with `conversations.json`, `projects.json` and `users.json`. It has the words of the files
//! that were attached, not the files; pages and programs Claude wrote become files of the chat.

use std::collections::HashMap;

use serde_json::Value;

use crate::parts::Parts;
use crate::{App, Attached, Chat, What, aside, dates, result, tool, whole};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// What stands in the words where Claude's app shows something else.
const CANNOT: &str = "This block is not supported on your current device yet.";

fn words(t: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut fence = false;
    for l in t.lines() {
        let l2 = l.trim();
        if l2 == CANNOT {
            // (with the fence it stands in)
            if fence && out.last().is_some_and(|l| l.trim() == "```") {
                out.pop();
                fence = false;
                out.push("\u{0}");
            }
            continue;
        }
        if l2 == "```" && out.last() == Some(&"\u{0}") {
            out.pop();
            continue;
        }
        if l2.starts_with("```") {
            fence = !fence;
        }
        out.push(l);
    }
    out.retain(|l| *l != "\u{0}");
    out.join("\n").trim().to_string()
}

/// The branch that was open: from the last message back to the first, where the export says what follows what.
fn branch(all: &[Value]) -> Vec<&Value> {
    let by: HashMap<&str, &Value> = all.iter().map(|m| (s(m, "uuid"), m)).collect();
    let mut kids: HashMap<&str, usize> = HashMap::new();
    for m in all {
        if let Some(p) = m["parent_message_uuid"].as_str() {
            *kids.entry(p).or_default() += 1;
        }
    }
    if kids.values().all(|n| *n < 2) {
        return all.iter().collect();
    }
    let mut out = Vec::new();
    let mut at = all.last();
    while let Some(m) = at {
        if out.len() > all.len() {
            break;
        }
        out.push(m);
        at = m["parent_message_uuid"]
            .as_str()
            .and_then(|p| by.get(p).copied());
    }
    out.reverse();
    out
}

fn ending(kind: &str, language: &str) -> &'static str {
    match kind {
        "text/markdown" => "md",
        "text/html" => "html",
        "image/svg+xml" => "svg",
        "application/vnd.ant.react" => "jsx",
        "application/vnd.ant.mermaid" => "mmd",
        "application/vnd.ant.code" => match language.to_lowercase().as_str() {
            "python" => "py",
            "javascript" => "js",
            "typescript" => "ts",
            "rust" => "rs",
            "bash" | "sh" | "shell" => "sh",
            "json" => "json",
            "css" => "css",
            "html" => "html",
            "sql" => "sql",
            "java" => "java",
            "go" => "go",
            "c" => "c",
            "cpp" | "c++" => "cpp",
            "swift" => "swift",
            "yaml" => "yaml",
            _ => "txt",
        },
        _ => "txt",
    }
}

/// Pages and programs Claude wrote, as they are after each change.
#[derive(Default)]
struct Made(HashMap<String, (String, String)>);

impl Made {
    fn take(&mut self, name: &str, i: &Value) -> Option<Attached> {
        if name == "create_file" {
            let text = i["file_text"].as_str()?;
            let file = i["path"].as_str()?.rsplit('/').next()?;
            return Some(Attached {
                name: file.into(),
                what: What::Text(text.into()),
            });
        }
        if name != "artifacts" {
            return None;
        }
        let id = s(i, "id").to_string();
        let (file, text) = match s(i, "command") {
            "update" => {
                let (file, text) = self.0.get(&id)?;
                let (old, new) = (s(i, "old_str"), s(i, "new_str"));
                if old.is_empty() || !text.contains(old) {
                    return None;
                }
                (file.clone(), text.replacen(old, new, 1))
            }
            _ => {
                let text = i["content"].as_str()?.to_string();
                let title = i["title"].as_str().filter(|t| !t.trim().is_empty());
                let file = match (title, self.0.get(&id)) {
                    (None, Some((f, _))) => f.clone(),
                    (t, _) => {
                        let t = t.unwrap_or(if id.is_empty() { "page" } else { &id });
                        let e = ending(s(i, "type"), s(i, "language"));
                        if t.to_lowercase().ends_with(&format!(".{e}")) {
                            t.to_string()
                        } else {
                            format!("{t}.{e}")
                        }
                    }
                };
                (file, text)
            }
        };
        self.0.insert(id, (file.clone(), text.clone()));
        Some(Attached {
            name: file,
            what: What::Text(text),
        })
    }
}

/// The words of a tool's result.
fn said(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(a) => a
            .iter()
            .map(|b| match b["text"].as_str() {
                Some(t) => t.to_string(),
                None => [s(b, "title"), s(b, "url")]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(": "),
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn read(v: &Value) -> Option<Chat> {
    let mut p = Parts::default();
    let mut made = Made::default();
    let all = v["chat_messages"].as_array()?;
    for m in branch(all) {
        let at = dates::secs(&m["created_at"]);
        let blocks = m["content"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let text_of = |b: &Value| (b["type"] == "text").then(|| words(s(b, "text")));
        let spoken: Vec<String> = blocks
            .iter()
            .filter_map(text_of)
            .filter(|t| !t.is_empty())
            .collect();
        if m["sender"] == "human" {
            let mut files: Vec<Attached> = m["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Attached {
                    name: match s(a, "file_name") {
                        "" => "pasted.txt".into(),
                        n => n.to_string(),
                    },
                    what: match s(a, "extracted_content") {
                        "" => What::Missing,
                        t => What::Text(t.into()),
                    },
                })
                .collect();
            for f in ["files", "files_v2"]
                .iter()
                .flat_map(|k| m[*k].as_array().into_iter().flatten())
            {
                let name = s(f, "file_name");
                if !name.is_empty() && files.iter().all(|x| x.name != name) {
                    files.push(Attached {
                        name: name.into(),
                        what: What::Missing,
                    });
                }
            }
            let text = if spoken.is_empty() {
                words(s(m, "text"))
            } else {
                spoken.join("\n\n")
            };
            p.user(&text, at, files);
            continue;
        }
        if m["sender"] != "assistant" {
            continue;
        }
        if spoken.is_empty() {
            p.says(&words(s(m, "text")), at);
        }
        for b in blocks {
            match s(b, "type") {
                "text" => {
                    p.says(&words(s(b, "text")), at);
                    for c in b["citations"].as_array().into_iter().flatten() {
                        let d = if c["details"].is_object() {
                            &c["details"]
                        } else {
                            c
                        };
                        p.source(s(d, "url"), s(c, "title"));
                    }
                }
                "thinking" => {
                    let t = s(b, "thinking");
                    if !t.trim().is_empty() {
                        p.step(aside("thinking", t), at);
                    }
                }
                "tool_use" => {
                    let name = s(b, "name");
                    p.step(tool(name, b["input"].clone()), at);
                    if let Some(f) = made.take(name, &b["input"]) {
                        let files = &mut p.answer(at).files;
                        // only the last of its versions in one answer
                        files.retain(|x| x.name != f.name);
                        files.push(f);
                    }
                }
                "tool_result" => {
                    let name = s(b, "name");
                    p.step(result(name, &said(&b["content"])), at);
                    if name == "web_search" || name == "web_fetch" {
                        for r in b["content"].as_array().into_iter().flatten() {
                            p.source(s(r, "url"), s(r, "title"));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let model = s(v, "model");
    for m in &mut p.all {
        if m.role == crate::Role::Assistant {
            m.model = model.into();
        }
    }
    let id = s(v, "uuid");
    whole(Chat {
        app: App::Claude,
        key: id.into(),
        title: s(v, "name").into(),
        created: dates::secs(&v["created_at"]),
        updated: dates::secs(&v["updated_at"]),
        url: if id.is_empty() {
            String::new()
        } else {
            format!("https://claude.ai/chat/{id}")
        },
        starred: v["is_starred"] == true,
        messages: p.all,
    })
}
