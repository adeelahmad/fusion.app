//! Chats from other AI apps (ADR-220). Every reader makes the same [`Chat`] of what an app exports:
//!
//! - [`chatgpt`]: ChatGPT's `conversations.json`, whole or in numbered parts;
//! - [`claude`]: Claude's `conversations.json`;
//! - [`gemini`]: Google Takeout's Gemini activity, as HTML or JSON, and Google AI Studio's prompts;
//! - [`open`]: the OpenAI messages shape (Fusion's own export, Open WebUI and many tools) and ShareGPT.
//!
//! Nobody has to say which app a file came from: each conversation is told by its own shape. A file is read one
//! conversation at a time, so an export of any size takes the memory of its longest conversation. It only reads.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod chatgpt;
pub mod claude;
pub mod dates;
pub mod gemini;
pub mod open;
mod parts;
mod stream;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

pub use fusion_notes::Trouble;
pub use fusion_notes::files::Files;
use serde_json::{Value, json};

/// Where a chat comes from. The names are kept with every chat brought in: they never change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum App {
    ChatGpt,
    Claude,
    Gemini,
    /// Fusion's own export, from this computer or another.
    Fusion,
    /// A standard file that doesn't say which app wrote it.
    Other,
}

impl App {
    pub const ALL: [App; 5] = [
        App::ChatGpt,
        App::Claude,
        App::Gemini,
        App::Fusion,
        App::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            App::ChatGpt => "chatgpt",
            App::Claude => "claude",
            App::Gemini => "gemini",
            App::Fusion => "fusion",
            App::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<App> {
        App::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// What a person calls it.
    pub fn name(self) -> &'static str {
        match self {
            App::ChatGpt => "ChatGPT",
            App::Claude => "Claude",
            App::Gemini => "Gemini",
            App::Fusion => "Fusion",
            App::Other => "another app",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub app: App,
    /// The chat's own id in its app, or a fingerprint when it has none: the same chat has the same key next time.
    pub key: String,
    pub title: String,
    /// Seconds since 1970; 0 when the export doesn't say.
    pub created: f64,
    pub updated: f64,
    /// The chat in its app.
    pub url: String,
    pub starred: bool,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    /// Markdown.
    pub text: String,
    pub at: f64,
    pub model: String,
    /// What the AI did on the way, as Ask keeps its own: `tool`, `result`, `thinking` and `note`.
    pub steps: Vec<Value>,
    /// Pages the answer names: `{kind: "web", url, title}`.
    pub sources: Vec<Value>,
    pub files: Vec<Attached>,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>, at: f64) -> Message {
        Message {
            role,
            text: text.into(),
            at,
            model: String::new(),
            steps: Vec::new(),
            sources: Vec::new(),
            files: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty() && self.steps.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    pub name: String,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// The file at this place in the export ([`Files::all`]).
    In(usize),
    Text(String),
    /// The export names it and doesn't have it.
    Missing,
}

/// The longest step kept, as Ask keeps its own.
const STEP: usize = 4_000;

pub(crate) fn cut(t: &str, most: usize) -> String {
    match t.char_indices().nth(most) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t.to_string(),
    }
}

pub(crate) fn tool(name: &str, args: Value) -> Value {
    let args = match args {
        Value::Object(o) => o
            .into_iter()
            .map(|(k, v)| match v {
                Value::String(s) => (k, Value::String(cut(&s, STEP))),
                v => (k, v),
            })
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::String(s) => json!({"input": cut(&s, STEP)}),
        Value::Null => json!({}),
        v => v,
    };
    json!({"type": "tool", "name": name, "args": args})
}

pub(crate) fn result(name: &str, text: &str) -> Value {
    json!({"type": "result", "name": name, "text": cut(text, STEP)})
}

pub(crate) fn aside(kind: &str, text: &str) -> Value {
    json!({"type": kind, "text": cut(text, STEP)})
}

/// A chat's title when its app gave it none: how its first question starts.
pub(crate) fn title_of(given: &str, messages: &[Message]) -> String {
    let given = given.split_whitespace().collect::<Vec<_>>().join(" ");
    if !given.is_empty() {
        return cut(&given, 199);
    }
    let first = messages
        .iter()
        .map(|m| m.text.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|t| !t.is_empty())
        .unwrap_or_default();
    if first.is_empty() {
        "Untitled chat".into()
    } else {
        cut(&first, 80)
    }
}

/// A fingerprint for a chat with no id of its own.
pub(crate) fn print_of(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Puts a chat's facts in order: no empty messages, times that only go forward, a title. None: nothing was said.
pub(crate) fn whole(mut c: Chat) -> Option<Chat> {
    c.messages.retain(|m| !m.is_empty());
    if c.messages.is_empty() {
        return None;
    }
    let mut last = c.created;
    for m in &mut c.messages {
        if m.at <= 0.0 {
            m.at = last;
        }
        last = last.max(m.at);
    }
    if c.created <= 0.0 {
        c.created = c
            .messages
            .iter()
            .map(|m| m.at)
            .find(|t| *t > 0.0)
            .unwrap_or(0.0);
    }
    c.updated = c.updated.max(last).max(c.created);
    c.title = title_of(&c.title, &c.messages);
    if c.key.is_empty() {
        let first = c.messages.first().map_or("", |m| m.text.as_str());
        c.key = print_of(&[&c.title, &format!("{:.0}", c.created), first]);
    }
    Some(c)
}

/// One conversation as JSON, whichever app's it is.
fn one(v: Value, look: &Look, late: &mut gemini::Activity) -> Vec<Chat> {
    if v.get("mapping").is_some_and(Value::is_object) {
        return chatgpt::read(&v, look).into_iter().collect();
    }
    if v.get("chat_messages").is_some_and(Value::is_array) {
        return claude::read(&v).into_iter().collect();
    }
    if v.get("chunkedPrompt").is_some() {
        return gemini::studio(&v, &look.name).into_iter().collect();
    }
    if late.take(&v, look) {
        return Vec::new();
    }
    if let Some(list) = open::list_in(&v) {
        return list
            .iter()
            .flat_map(|v| one(v.clone(), look, late))
            .collect();
    }
    open::read(&v).into_iter().collect()
}

/// The export's files by what a conversation calls them.
#[derive(Debug, Default)]
pub struct Look {
    /// The file being read, without its ending.
    pub name: String,
    by_id: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `file-Ab12-photo.png` and `file_00ab-sanitized.png` are `file-Ab12` and `file_00ab`.
fn file_id(name: &str) -> Option<&str> {
    let start = ["file-", "file_"].iter().find(|p| name.starts_with(**p))?;
    let rest = &name[start.len()..];
    let n = rest
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(rest.len());
    (n >= 6).then(|| &name[..start.len() + n])
}

impl Look {
    fn of(files: &Files) -> Look {
        let mut l = Look::default();
        for (i, e) in files.all.iter().enumerate() {
            let name = last(&e.path);
            if let Some(id) = file_id(name) {
                l.by_id.entry(id.to_string()).or_insert(i);
            }
            l.by_name.entry(name.to_string()).or_insert(i);
        }
        l
    }

    pub(crate) fn id(&self, id: &str) -> What {
        let id = last(id);
        file_id(id)
            .and_then(|i| self.by_id.get(i))
            .or_else(|| self.by_name.get(id))
            .map_or(What::Missing, |i| What::In(*i))
    }

    pub(crate) fn name(&self, name: &str) -> What {
        self.by_name
            .get(last(name))
            .map_or(What::Missing, |i| What::In(*i))
    }
}

/// Whether a file could hold conversations. Everything else is a picture or an attachment.
fn worth_reading(path: &str) -> Option<bool> {
    let name = last(path).to_lowercase();
    // the same conversations again, as a page
    if name == "chat.html" {
        return None;
    }
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("json" | "jsonl" | "ndjson") => Some(false),
        Some("html" | "htm") => Some(true),
        // AI Studio's prompts have no ending in Drive's export
        None if !name.starts_with("file") => Some(false),
        _ => None,
    }
}

/// Which app a zip or file is an export of chats from, told by its files' names alone: for one that came some other way
/// than being brought in as chats. None: it isn't one, or it has more in it than chats.
pub fn quick(files: &Files) -> Option<App> {
    let is_list = |name: &str| {
        name.strip_prefix("conversations")
            .and_then(|r| r.strip_suffix(".json"))
            .is_some_and(|r| {
                r.is_empty() || r.starts_with('-') && r[1..].chars().all(|c| c.is_ascii_digit())
            })
    };
    let names = || files.all.iter().map(|e| last(&e.path));
    if names().any(is_list) {
        // (both apps call the list the same)
        let claude = names().any(|n| n == "users.json");
        return Some(if claude { App::Claude } else { App::ChatGpt });
    }
    let (gemini, others): (Vec<&str>, Vec<&str>) = files
        .all
        .iter()
        .map(|e| e.path.as_str())
        .filter(|p| last(p) != "archive_browser.html")
        .partition(|p| p.contains("Gemini"));
    (!gemini.is_empty() && others.is_empty()).then_some(App::Gemini)
}

const PAGE: u64 = 1 << 30;

/// Reads every conversation in `files`, newest or oldest first as the export has them. `each` gets a chat and how far
/// along it is (bytes, of how many), and says whether to go on. What couldn't be read is added to `files.left`.
pub fn read(
    files: &mut Files,
    each: &mut dyn FnMut(Chat, (u64, u64)) -> bool,
) -> Result<(), Trouble> {
    let mut look = Look::of(files);
    let mine: Vec<(usize, bool)> = files
        .all
        .iter()
        .enumerate()
        .filter_map(|(i, e)| worth_reading(&e.path).map(|page| (i, page)))
        .collect();
    let total: u64 = mine.iter().map(|(i, _)| files.all[*i].size).sum();
    let mut before = 0;
    let mut late = gemini::Activity::default();
    let mut left = Vec::new();
    for (i, page) in mine {
        let (path, size) = (files.all[i].path.clone(), files.all[i].size);
        let name = last(&path);
        look.name = name
            .rsplit_once('.')
            .map_or(name, |(stem, _)| stem)
            .to_string();
        let done = if page {
            files.text(i, PAGE).map(|t| late.page(&t, &path, &look))
        } else {
            files.read(i, |r| {
                stream::values(r, &mut |v, at| {
                    one(v, &look, &mut late)
                        .into_iter()
                        .all(|c| each(c, (before + at.min(size), total)))
                })
            })
        };
        match done {
            Ok(()) => {}
            Err(Trouble::This(why)) => left.push((path, why)),
            Err(e) => return Err(e),
        }
        before += size;
    }
    files.left.extend(left);
    for c in late.chats() {
        if !each(c, (total, total)) {
            return Err(Trouble::Stopped);
        }
    }
    Ok(())
}
