//! Ask's conversations exported (ADR-116): one, several or all of them, each as its own file or all together,
//! as JSON in the OpenAI chat messages shape (system, user, assistant with `tool_calls`, tool results; a
//! dataset row as it is), JSON Lines (one `{"messages": [...]}` row per conversation), Markdown, HTML or PDF; and as
//! other apps write theirs (ADR-220): ChatGPT's `conversations.json`, which many can bring in, and ShareGPT.
//! And what the AI read in them (the recordings, documents and pictures it opened through its tools), for
//! making a collection of them.
//!
//! The steps come from each question's checkpoint (the conversation the model was sent, with the tool calls
//! and their results in full); a question with no checkpoint left falls back to the steps kept with its answer
//! (their results cut to 1500 characters).

use std::collections::HashSet;
use std::io::Write as _;

use serde_json::{Value, json};

/// A conversation as the catalogue keeps it.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    pub id: i64,
    pub title: String,
    pub created: f64,
    pub updated: f64,
    pub media_id: Option<i64>,
    pub collection_id: Option<i64>,
    pub messages: Vec<KeptMessage>,
}

#[derive(Debug, Clone, Default)]
pub struct KeptMessage {
    pub role: String,
    pub content: String,
    pub meta: Value,
    pub at: f64,
}

/// One question and what came of it.
#[derive(Debug, Clone, Default)]
pub struct Turn {
    pub question: String,
    pub asked: f64,
    pub answer: String,
    pub answered: f64,
    /// complete | budget | stopped | failed ("" while it ran or before Ask kept it).
    pub status: String,
    pub model: String,
    /// What the model did on the way, in the OpenAI shape: assistant messages with `tool_calls`, then a
    /// `tool` message for each call.
    pub trace: Vec<Value>,
    pub sources: Vec<Value>,
    pub report: Option<String>,
    pub attachments: Vec<String>,
}

/// A conversation ready to export.
#[derive(Debug, Clone, Default)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub created: f64,
    pub updated: f64,
    pub media_id: Option<i64>,
    pub collection_id: Option<i64>,
    /// The instructions the model was given (the first question's), when its checkpoint is still there.
    pub system: Option<String>,
    pub turns: Vec<Turn>,
    pub starred: bool,
    /// Where it was brought from (`kept`); null for Fusion's own.
    pub from: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Jsonl,
    Markdown,
    Html,
    Pdf,
    /// ChatGPT's export file.
    ChatGpt,
    ShareGpt,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "json" | "openai" | "messages" => Format::Json,
            "jsonl" | "ndjson" => Format::Jsonl,
            "md" | "markdown" => Format::Markdown,
            "html" | "htm" => Format::Html,
            "pdf" => Format::Pdf,
            "chatgpt" => Format::ChatGpt,
            "sharegpt" => Format::ShareGpt,
            _ => return None,
        })
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Json | Format::ChatGpt | Format::ShareGpt => "json",
            Format::Jsonl => "jsonl",
            Format::Markdown => "md",
            Format::Html => "html",
            Format::Pdf => "pdf",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Json | Format::ChatGpt | Format::ShareGpt => "application/json",
            Format::Jsonl => "application/x-ndjson",
            Format::Markdown => "text/markdown; charset=utf-8",
            Format::Html => "text/html; charset=utf-8",
            Format::Pdf => "application/pdf",
        }
    }
}

/// What to put in an export.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub format: Format,
    /// All the conversations in one file (else one file each, in a zip when there are several).
    pub combine: bool,
    /// The instructions the model was given, as the first `system` message (JSON) or a section.
    pub system: bool,
    /// The steps (tool calls and their results) in Markdown, HTML and PDF. JSON always has them.
    pub steps: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            format: Format::Markdown,
            combine: false,
            system: true,
            steps: true,
        }
    }
}

/// A yes or no given as JSON or as a query's text ("1", "true", "yes", "on").
pub fn flag(v: &Value, default: bool) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().is_some_and(|n| n != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => default,
        },
        _ => default,
    }
}

impl Options {
    /// The options from a request: format (json, jsonl, md, html, pdf), combine, system, steps.
    pub fn from_json(v: &Value) -> Result<Options, String> {
        let d = Options::default();
        let format = match v["format"].as_str() {
            None => d.format,
            Some(f) => Format::parse(f).ok_or_else(|| {
                format!("{f:?} isn't a format Fusion exports: json, jsonl, md, html, pdf, chatgpt or sharegpt")
            })?,
        };
        Ok(Options {
            format,
            combine: flag(&v["combine"], d.combine),
            system: flag(&v["system"], d.system),
            steps: flag(&v["steps"], d.steps),
        })
    }
}

/// A file to hand over.
#[derive(Debug, Clone)]
pub struct Exported {
    pub name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// The conversation from what's kept: `checkpoint(run_id)` gives a question's checkpoint (its `messages`),
/// `report(id)` a saved report's Markdown.
pub fn build(
    kept: &Kept,
    checkpoint: &dyn Fn(&str) -> Option<Value>,
    report: &dyn Fn(i64) -> Option<String>,
) -> Chat {
    let mut chat = Chat {
        id: kept.id,
        title: kept.title.clone(),
        created: kept.created,
        updated: kept.updated,
        media_id: kept.media_id,
        collection_id: kept.collection_id,
        system: None,
        turns: Vec::new(),
        starred: false,
        from: Value::Null,
    };
    if let Some(m) = kept.messages.first() {
        chat.starred = m.meta["chat"]["star"] == true;
        chat.from = m.meta["chat"]["from"].clone();
    }
    for m in &kept.messages {
        match m.role.as_str() {
            "user" => chat.turns.push(Turn {
                question: m.content.clone(),
                asked: m.at,
                attachments: m.meta["attachments"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x["name"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                ..Turn::default()
            }),
            "assistant" => {
                if chat.turns.last().is_none_or(|t| t.answered > 0.0) {
                    chat.turns.push(Turn::default());
                }
                let number = chat.turns.len();
                let Some(turn) = chat.turns.last_mut() else {
                    continue;
                };
                turn.answer = m.content.clone();
                turn.answered = m.at.max(f64::MIN_POSITIVE);
                turn.status = m.meta["status"].as_str().unwrap_or_default().into();
                turn.model = m.meta["model"].as_str().unwrap_or_default().into();
                turn.sources = m.meta["sources"].as_array().cloned().unwrap_or_default();
                turn.report = m.meta["report_id"].as_i64().and_then(report);
                let state = m.meta["run_id"].as_str().and_then(checkpoint);
                let sent = state
                    .as_ref()
                    .and_then(|s| s["messages"].as_array().cloned())
                    .unwrap_or_default();
                if chat.system.is_none() {
                    chat.system = sent
                        .first()
                        .filter(|s| s["role"] == "system")
                        .and_then(|s| s["content"].as_str().map(str::to_string));
                }
                turn.trace = trace_of(&sent, &turn.question);
                if turn.trace.is_empty() {
                    turn.trace = trace_from_steps(
                        m.meta["steps"].as_array().map(Vec::as_slice).unwrap_or(&[]),
                        number,
                    );
                }
            }
            _ => {}
        }
    }
    chat
}

/// The tool calls and results of one question, from the messages its model was sent: what follows the
/// question itself (the last user message starting with it), keeping only assistant messages with tool calls
/// and the tool results answering them.
fn trace_of(sent: &[Value], question: &str) -> Vec<Value> {
    let q = question.trim();
    let start = sent
        .iter()
        .rposition(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_str()
                    .is_some_and(|c| !q.is_empty() && c.trim_start().starts_with(q))
        })
        .map(|i| i + 1)
        .unwrap_or(1);
    let mut asked: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for m in sent.iter().skip(start) {
        match m["role"].as_str() {
            Some("assistant") if m["tool_calls"].as_array().is_some_and(|c| !c.is_empty()) => {
                for c in m["tool_calls"].as_array().into_iter().flatten() {
                    if let Some(id) = c["id"].as_str() {
                        asked.insert(id.to_string());
                    }
                }
                let content = m["content"].as_str().unwrap_or_default();
                out.push(json!({
                    "role": "assistant",
                    "content": if content.trim().is_empty() { Value::Null } else { json!(content) },
                    "tool_calls": m["tool_calls"],
                }));
            }
            Some("tool")
                if m["tool_call_id"]
                    .as_str()
                    .is_some_and(|id| asked.contains(id)) =>
            {
                out.push(json!({"role": "tool", "tool_call_id": m["tool_call_id"], "content": m["content"]}));
            }
            _ => {}
        }
    }
    out
}

/// The trace from the steps kept with an answer (`tool` and `result` events), when its checkpoint is gone.
fn trace_from_steps(steps: &[Value], turn: usize) -> Vec<Value> {
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    let mut n = 0;
    for s in steps {
        match s["type"].as_str() {
            Some("tool") => {
                n += 1;
                let id = format!("call_{turn}_{n}");
                let args = match &s["args"] {
                    Value::String(t) => t.clone(),
                    Value::Null => "{}".into(),
                    v => v.to_string(),
                };
                out.push(json!({"role": "assistant", "content": Value::Null, "tool_calls": [
                    {"id": id, "type": "function", "function": {"name": s["name"], "arguments": args}}]}));
                open = Some(id);
            }
            Some("result") => {
                if let Some(id) = open.take() {
                    out.push(json!({"role": "tool", "tool_call_id": id, "content": s["text"].as_str().unwrap_or_default()}));
                }
            }
            _ => {}
        }
    }
    if let Some(id) = open {
        out.push(json!({"role": "tool", "tool_call_id": id, "content": "(no result was kept)"}));
    }
    out
}

/// The conversation in the OpenAI chat messages shape.
pub fn messages(chat: &Chat, system: bool) -> Vec<Value> {
    let mut out = Vec::new();
    if system && let Some(s) = &chat.system {
        out.push(json!({"role": "system", "content": s}));
    }
    for t in &chat.turns {
        if !t.question.is_empty() {
            out.push(json!({"role": "user", "content": t.question}));
        }
        out.extend(t.trace.iter().cloned());
        if t.answered > 0.0 {
            out.push(json!({"role": "assistant", "content": t.answer}));
        }
    }
    out
}

/// The app a chat was brought in from, with its id and address there.
fn from(chat: &Chat) -> Value {
    if chat.from.is_null() {
        return Value::Null;
    }
    json!({"app": chat.from["app"], "id": chat.from["key"], "url": chat.from["url"]})
}

/// One conversation as a JSON object: `messages` (OpenAI's shape) and `metadata` (Fusion's facts about it).
pub fn json_object(chat: &Chat, system: bool) -> Value {
    json!({
        "messages": messages(chat, system),
        "metadata": {
            "source": "fusion.ask",
            "conversation_id": chat.id,
            "title": chat.title,
            "created": iso(chat.created),
            "updated": iso(chat.updated),
            "recording_id": chat.media_id,
            "collection_id": chat.collection_id,
            "starred": chat.starred,
            "from": from(chat),
            "turns": chat.turns.iter().map(|t| json!({
                "asked": iso(t.asked), "answered": if t.answered > 0.0 { json!(iso(t.answered)) } else { Value::Null },
                "status": t.status, "model": t.model, "sources": t.sources, "report": t.report,
                "attachments": t.attachments,
            })).collect::<Vec<_>>(),
        },
    })
}

/// One conversation as ChatGPT's export has it: a tree of messages, here with one branch.
fn chatgpt(chat: &Chat, system: bool) -> Value {
    let id = |n: usize| format!("fusion-{}-{n}", chat.id);
    let mut said: Vec<(&str, &str, f64, &str)> = Vec::new();
    if system && let Some(s) = &chat.system {
        said.push(("system", s, chat.created, ""));
    }
    for t in &chat.turns {
        if !t.question.is_empty() {
            said.push(("user", &t.question, t.asked, ""));
        }
        if t.answered > 0.0 {
            said.push(("assistant", &t.answer, t.answered, &t.model));
        }
    }
    let mut map = serde_json::Map::new();
    let kids = |n: usize| {
        if n < said.len() {
            json!([id(n + 1)])
        } else {
            json!([])
        }
    };
    map.insert(
        id(0),
        json!({"id": id(0), "message": null, "parent": null, "children": kids(0)}),
    );
    for (i, (role, text, at, model)) in said.iter().enumerate() {
        let n = i + 1;
        map.insert(
            id(n),
            json!({"id": id(n), "parent": id(i), "children": kids(n), "message": {
                "id": id(n), "author": {"role": role, "name": null, "metadata": {}}, "create_time": at, "update_time": null,
                "content": {"content_type": "text", "parts": [text]}, "status": "finished_successfully", "end_turn": true,
                "weight": 1.0, "metadata": if model.is_empty() { json!({}) } else { json!({"model_slug": model}) },
                "recipient": "all"}}),
        );
    }
    let model = chat
        .turns
        .iter()
        .map(|t| t.model.as_str())
        .rfind(|m| !m.is_empty());
    json!({"title": title_of(chat), "create_time": chat.created, "update_time": chat.updated, "mapping": map,
           "current_node": id(said.len()), "conversation_id": id(0), "id": id(0), "is_archived": false,
           "is_starred": chat.starred, "default_model_slug": model,
           // (so it's known when it comes back: ChatGPT and others pass over a name they don't know)
           "fusion": {"conversation_id": chat.id, "from": from(chat)}})
}

/// One conversation in ShareGPT's shape, which trainers read: the words, without the steps.
fn sharegpt(chat: &Chat, system: bool) -> Value {
    let mut said = Vec::new();
    if system && let Some(s) = &chat.system {
        said.push(json!({"from": "system", "value": s}));
    }
    for t in &chat.turns {
        if !t.question.is_empty() {
            said.push(json!({"from": "human", "value": t.question}));
        }
        if t.answered > 0.0 {
            said.push(json!({"from": "gpt", "value": t.answer}));
        }
    }
    json!({"id": format!("fusion-{}", chat.id), "title": title_of(chat), "conversations": said})
}

/// A tool call in a trace: (id, name, arguments as JSON).
fn calls(trace: &[Value]) -> Vec<(String, String, Value)> {
    trace
        .iter()
        .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
        .map(|c| {
            let args = c["function"]["arguments"].as_str().unwrap_or("{}");
            (
                c["id"].as_str().unwrap_or_default().to_string(),
                c["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                serde_json::from_str(args).unwrap_or_else(|_| json!(args)),
            )
        })
        .collect()
}

fn result_of<'a>(trace: &'a [Value], id: &str) -> &'a str {
    trace
        .iter()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
}

/// What the AI opened in a conversation: the library files it read through its tools (`read_recording`,
/// `recording_info`, a folder file it read that's also in the library), in the order it read them; with
/// `cited`, also the recordings its answers cite. `in_library(path)` finds a folder file in the catalogue.
pub fn read_ids(chat: &Chat, cited: bool, in_library: &dyn Fn(&str) -> Option<i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |id: i64| {
        if id > 0 && seen.insert(id) {
            out.push(id);
        }
    };
    for t in &chat.turns {
        for (_, name, args) in calls(&t.trace) {
            match name.as_str() {
                "read_recording" | "recording_info" => {
                    let id = match &args["file_id"] {
                        Value::Number(n) => n.as_i64(),
                        Value::String(s) => s.trim().trim_start_matches('#').parse().ok(),
                        _ => None,
                    };
                    if let Some(id) = id {
                        add(id);
                    }
                }
                "read_file" => {
                    if let Some(id) = args["path"].as_str().and_then(in_library) {
                        add(id);
                    }
                }
                _ => {}
            }
        }
        for s in &t.sources {
            match s["kind"].as_str() {
                Some("file") if s["read"] == true => {
                    if let Some(id) = s["path"].as_str().and_then(in_library) {
                        add(id);
                    }
                }
                Some("recording") if cited => {
                    if let Some(id) = s["id"].as_i64() {
                        add(id);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Seconds since 1970 as an ISO time in UTC.
pub fn iso(t: f64) -> String {
    let (d, h, m, s) = civil(t);
    format!("{d}T{h:02}:{m:02}:{s:02}Z")
}

/// Seconds since 1970 as "2026-12-14 09:05 UTC" (24-hour, as the content guide asks).
pub fn when(t: f64) -> String {
    if !t.is_finite() || t <= 0.0 {
        return String::new();
    }
    let (d, h, m, _) = civil(t);
    format!("{d} {h:02}:{m:02} UTC")
}

fn civil(t: f64) -> (String, i64, i64, i64) {
    let secs = if t.is_finite() { t.floor() as i64 } else { 0 };
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // days to a civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        rest / 3600,
        (rest / 60) % 60,
        rest % 60,
    )
}

fn title_of(chat: &Chat) -> String {
    let t = chat.title.trim();
    if t.is_empty() {
        format!("Conversation {}", chat.id)
    } else {
        t.to_string()
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Markdown headings in an answer or a report moved so the highest of them is at `to` (and the rest keep their
/// places under it), so they sit under the question's own heading.
fn demote(md: &str, to: usize) -> String {
    let level = |l: &str| {
        let n = l.chars().take_while(|c| *c == '#').count();
        (n > 0 && n <= 6 && l[n..].starts_with(' ')).then_some(n)
    };
    let mut fence = false;
    let mut top = 7;
    for l in md.lines() {
        if l.trim_start().starts_with("```") {
            fence = !fence;
        }
        if !fence && let Some(n) = level(l) {
            top = top.min(n);
        }
    }
    if top > 6 {
        return md.to_string();
    }
    let mut fence = false;
    md.lines()
        .map(|l| {
            if l.trim_start().starts_with("```") {
                fence = !fence;
            }
            match level(l) {
                Some(n) if !fence => format!("{}{}", "#".repeat((n + to - top).min(6)), &l[n..]),
                _ => l.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One source of an answer in a line, as it's cited: `#12 The call`, `W1 Tides <https://…>`.
pub fn source_line(s: &Value) -> Option<String> {
    Some(match s["kind"].as_str()? {
        "recording" => format!("#{} {}", s["id"], s["name"].as_str().unwrap_or_default()),
        "document" => format!("x{} {}", s["id"], s["name"].as_str().unwrap_or_default()),
        "web" => format!(
            "W{} {} <{}>",
            s["n"],
            s["title"].as_str().unwrap_or_default(),
            s["url"].as_str().unwrap_or_default()
        ),
        "file" => format!("F{} {}", s["n"], s["path"].as_str().unwrap_or_default()),
        "conversation" => format!(
            "C{} conversation {}: {}",
            s["n"],
            s["id"],
            s["title"].as_str().unwrap_or_default()
        ),
        _ => return None,
    })
}

fn args_line(args: &Value) -> String {
    match args {
        Value::Object(o) if o.is_empty() => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// One conversation in Markdown: each question, its steps, the answer, its sources and its report.
pub fn markdown(chat: &Chat, o: &Options) -> String {
    let mut out = format!("# {}\n\n", title_of(chat));
    let questions = chat.turns.iter().filter(|t| !t.question.is_empty()).count();
    out.push_str(&format!(
        "Conversation {} · started {} · {} question{}\n\n",
        chat.id,
        when(chat.created),
        questions,
        if questions == 1 { "" } else { "s" }
    ));
    if o.system
        && let Some(s) = &chat.system
    {
        out.push_str("<details><summary>Instructions the AI was given</summary>\n\n```text\n");
        out.push_str(&s.replace("```", "'''"));
        out.push_str("\n```\n\n</details>\n\n");
    }
    for (i, t) in chat.turns.iter().enumerate() {
        out.push_str(&format!("## Question {}\n\n", i + 1));
        if !t.question.is_empty() {
            for l in t.question.lines() {
                out.push_str(&format!("> {l}\n"));
            }
            out.push('\n');
        }
        let mut facts = vec![when(t.asked)];
        if !t.model.is_empty() {
            facts.push(t.model.clone());
        }
        if !t.attachments.is_empty() {
            facts.push(format!("attached: {}", t.attachments.join(", ")));
        }
        facts.retain(|f| !f.is_empty());
        if !facts.is_empty() {
            out.push_str(&format!("_{}_\n\n", facts.join(" · ")));
        }
        let cs = calls(&t.trace);
        if o.steps && !cs.is_empty() {
            out.push_str(&format!("### Steps ({})\n\n", cs.len()));
            for (n, (id, name, args)) in cs.iter().enumerate() {
                out.push_str(&format!(
                    "{}. `{name}` {}\n",
                    n + 1,
                    cut(&args_line(args), 300).replace('\n', " ")
                ));
                let r = result_of(&t.trace, id);
                if !r.trim().is_empty() {
                    out.push_str("\n   ```text\n");
                    for l in cut(r, 1200).replace("```", "'''").lines() {
                        out.push_str(&format!("   {l}\n"));
                    }
                    out.push_str("   ```\n\n");
                }
            }
            out.push('\n');
        }
        if t.answered > 0.0 {
            out.push_str("### Answer\n\n");
            out.push_str(demote(t.answer.trim(), 4).trim());
            out.push_str("\n\n");
            let sources: Vec<String> = t.sources.iter().filter_map(source_line).collect();
            if !sources.is_empty() {
                out.push_str("**Sources**\n\n");
                for s in sources {
                    out.push_str(&format!("- {s}\n"));
                }
                out.push('\n');
            }
        }
        if let Some(r) = &t.report {
            out.push_str("### Report\n\n");
            out.push_str(demote(r.trim(), 4).trim());
            out.push_str("\n\n");
        }
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Markdown as HTML, with any HTML the text itself holds shown as text (an export never runs what an answer
/// or a web page brought in).
fn md_html(md: &str) -> String {
    use pulldown_cmark::{Event, Options as Md, Parser};
    let parser =
        Parser::new_ext(md, Md::ENABLE_TABLES | Md::ENABLE_STRIKETHROUGH).map(|e| match e {
            Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
            e => e,
        });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, parser);
    safe_links(&out)
}

/// Links that would run something when clicked (javascript:, data:, vbscript:) made harmless.
fn safe_links(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find("href=\"") {
        let (head, tail) = rest.split_at(i + 6);
        out.push_str(head);
        let end = tail.find('"').unwrap_or(tail.len());
        let target = &tail[..end];
        let low: String = target
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control())
            .collect::<String>()
            .to_ascii_lowercase();
        if ["javascript:", "data:", "vbscript:"]
            .iter()
            .any(|p| low.starts_with(p))
        {
            out.push('#');
        } else {
            out.push_str(target);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

const CSS: &str = "body{font:16px/1.55 system-ui,-apple-system,'Segoe UI',sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem;color:#1a1a1a;background:#fff}\
h1{font-size:1.6rem}h2{font-size:1.25rem;margin-top:2.2rem;border-top:1px solid #ddd;padding-top:1rem}h3{font-size:1.05rem}\
.meta{color:#595959;font-size:.9rem}blockquote{margin:0;padding:.6rem 1rem;background:#f3f3f3;border-radius:8px;white-space:pre-wrap}\
pre{white-space:pre-wrap;word-break:break-word;background:#f6f6f6;padding:.6rem;border-radius:6px;font-size:.85rem}\
code{font-size:.9em}details{margin:.4rem 0}summary{cursor:pointer}a{color:#0b57d0}a:focus-visible,summary:focus-visible{outline:2px solid #0b57d0;outline-offset:2px}\
table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:.25rem .5rem}\
@media (prefers-color-scheme:dark){body{background:#131313;color:#ececec}.meta{color:#9a9a9a}blockquote,pre{background:#222}h2{border-color:#333}a{color:#8ab4f8}a:focus-visible,summary:focus-visible{outline-color:#8ab4f8}td,th{border-color:#444}}\
@media print{details{display:block}details>*{display:block}}";

fn html_body(chat: &Chat, o: &Options, level: usize) -> String {
    let h = |n: usize| (level + n).min(6);
    let mut out = format!(
        "<article aria-labelledby=\"c{id}\"><h{l} id=\"c{id}\">{t}</h{l}>\n",
        id = chat.id,
        l = h(0),
        t = esc(&title_of(chat))
    );
    let questions = chat.turns.iter().filter(|t| !t.question.is_empty()).count();
    out.push_str(&format!(
        "<p class=\"meta\">Conversation {} · started {} · {} question{}</p>\n",
        chat.id,
        esc(&when(chat.created)),
        questions,
        if questions == 1 { "" } else { "s" }
    ));
    if o.system
        && let Some(s) = &chat.system
    {
        out.push_str(&format!(
            "<details><summary>Instructions the AI was given</summary><pre>{}</pre></details>\n",
            esc(s)
        ));
    }
    for (i, t) in chat.turns.iter().enumerate() {
        out.push_str(&format!(
            "<section><h{l}>Question {}</h{l}>\n",
            i + 1,
            l = h(1)
        ));
        if !t.question.is_empty() {
            out.push_str(&format!("<blockquote>{}</blockquote>\n", esc(&t.question)));
        }
        let mut facts = vec![when(t.asked)];
        if !t.model.is_empty() {
            facts.push(t.model.clone());
        }
        if !t.attachments.is_empty() {
            facts.push(format!("attached: {}", t.attachments.join(", ")));
        }
        facts.retain(|f| !f.is_empty());
        if !facts.is_empty() {
            out.push_str(&format!(
                "<p class=\"meta\">{}</p>\n",
                esc(&facts.join(" · "))
            ));
        }
        let cs = calls(&t.trace);
        if o.steps && !cs.is_empty() {
            out.push_str(&format!(
                "<details><summary>Steps ({})</summary><ol>\n",
                cs.len()
            ));
            for (id, name, args) in &cs {
                out.push_str(&format!(
                    "<li><code>{}</code> {}",
                    esc(name),
                    esc(&cut(&args_line(args), 300))
                ));
                let r = result_of(&t.trace, id);
                if !r.trim().is_empty() {
                    out.push_str(&format!("<pre>{}</pre>", esc(&cut(r, 2000))));
                }
                out.push_str("</li>\n");
            }
            out.push_str("</ol></details>\n");
        }
        if t.answered > 0.0 {
            out.push_str(&format!("<h{l}>Answer</h{l}>\n", l = h(2)));
            out.push_str(&md_html(&demote(t.answer.trim(), h(3))));
            let sources: Vec<String> = t.sources.iter().filter_map(source_line).collect();
            if !sources.is_empty() {
                out.push_str(&format!("<h{l}>Sources</h{l}><ul>\n", l = h(3)));
                for s in sources {
                    out.push_str(&format!("<li>{}</li>\n", esc(&s)));
                }
                out.push_str("</ul>\n");
            }
        }
        if let Some(r) = &t.report {
            out.push_str(&format!("<h{l}>Report</h{l}>\n", l = h(2)));
            out.push_str(&md_html(&demote(r.trim(), h(3))));
        }
        out.push_str("</section>\n");
    }
    out.push_str("</article>\n");
    out
}

fn html_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"generator\" content=\"Fusion\"><title>{}</title><style>{CSS}</style></head>\n<body><main>\n{body}</main></body></html>\n",
        esc(title)
    )
}

/// Text in the PDF's core font: typographic quotes and dashes as ASCII, the rest as Latin-1 ('?').
fn latin1(text: &str) -> String {
    text.replace(['\u{2019}', '\u{2018}'], "'")
        .replace(['\u{201c}', '\u{201d}'], "\"")
        .replace(['\u{2014}', '\u{2013}'], "-")
        .replace('\u{2026}', "...")
        .replace('\u{b7}', "-")
        .chars()
        .map(|c| if u32::from(c) < 256 { c } else { '?' })
        .collect()
}

/// Markdown as plain lines for the PDF: headings, bold and code marks dropped, list marks kept.
fn plain(md: &str) -> String {
    md.lines()
        .map(|l| {
            let t = l.trim_start_matches('#').trim_start();
            let t = if l.starts_with('#') { t } else { l };
            t.replace("**", "").replace('`', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Conversations as one PDF, each from a new page. `font`: a TrueType/OpenType font for any script (none:
/// the core font, Latin-1).
pub fn pdf(chats: &[Chat], o: &Options, font: Option<&str>) -> Vec<u8> {
    use fusion_reads::pdf::{Pdf, Style};
    let mut pdf = Pdf::new(font);
    pdf.set_margins(18.0, 16.0, 18.0);
    pdf.set_auto_page_break(true, 16.0);
    let core = pdf.is_core();
    let txt = |t: &str| if core { latin1(t) } else { t.to_string() };
    let title = match chats {
        [one] => title_of(one),
        _ => format!("{} chats", chats.len()),
    };
    pdf.set_title(&txt(&title));
    pdf.set_creator("Fusion");
    for chat in chats {
        pdf.add_page();
        pdf.set_text_color(26, 33, 36);
        pdf.set_font(Style::Bold, 16.0);
        pdf.multi_cell(0.0, 8.0, &txt(&title_of(chat)));
        pdf.set_font(Style::Regular, 9.5);
        pdf.set_text_color(90, 101, 106);
        let questions = chat.turns.iter().filter(|t| !t.question.is_empty()).count();
        pdf.multi_cell(
            0.0,
            5.0,
            &txt(&format!(
                "Conversation {} - started {} - {} question{}",
                chat.id,
                when(chat.created),
                questions,
                if questions == 1 { "" } else { "s" }
            )),
        );
        pdf.ln(3.0);
        for (i, t) in chat.turns.iter().enumerate() {
            if pdf.will_page_break(24.0) {
                pdf.add_page();
            }
            pdf.set_text_color(26, 33, 36);
            pdf.set_font(Style::Bold, 13.0);
            pdf.multi_cell(0.0, 7.0, &txt(&format!("Question {}", i + 1)));
            pdf.set_font(Style::Italic, 10.5);
            pdf.multi_cell(0.0, 5.6, &txt(&t.question));
            pdf.set_font(Style::Regular, 8.5);
            pdf.set_text_color(90, 101, 106);
            let mut facts = vec![when(t.asked)];
            if !t.model.is_empty() {
                facts.push(t.model.clone());
            }
            facts.retain(|f| !f.is_empty());
            pdf.multi_cell(0.0, 4.6, &txt(&facts.join(" - ")));
            pdf.ln(1.5);
            let cs = calls(&t.trace);
            if o.steps && !cs.is_empty() {
                pdf.set_font(Style::Bold, 10.0);
                pdf.set_text_color(26, 33, 36);
                pdf.multi_cell(0.0, 5.4, &txt(&format!("Steps ({})", cs.len())));
                for (n, (id, name, args)) in cs.iter().enumerate() {
                    pdf.set_font(Style::Regular, 8.5);
                    pdf.set_text_color(26, 33, 36);
                    pdf.multi_cell(
                        0.0,
                        4.4,
                        &txt(&format!("{}. {name} {}", n + 1, cut(&args_line(args), 200))),
                    );
                    let r = result_of(&t.trace, id);
                    if !r.trim().is_empty() {
                        pdf.set_text_color(90, 101, 106);
                        pdf.set_x(24.0);
                        pdf.multi_cell(0.0, 4.2, &txt(&cut(r.trim(), 400)));
                    }
                }
                pdf.ln(1.5);
            }
            if t.answered > 0.0 {
                pdf.set_text_color(26, 33, 36);
                pdf.set_font(Style::Bold, 10.5);
                pdf.multi_cell(0.0, 5.6, "Answer");
                pdf.set_font(Style::Regular, 10.5);
                pdf.multi_cell(0.0, 5.6, &txt(&plain(t.answer.trim())));
                let sources: Vec<String> = t.sources.iter().filter_map(source_line).collect();
                if !sources.is_empty() {
                    pdf.set_font(Style::Regular, 8.5);
                    pdf.set_text_color(90, 101, 106);
                    pdf.multi_cell(0.0, 4.6, &txt(&format!("Sources: {}", sources.join("; "))));
                }
            }
            if let Some(r) = &t.report {
                pdf.ln(2.0);
                pdf.set_text_color(26, 33, 36);
                pdf.set_font(Style::Bold, 10.5);
                pdf.multi_cell(0.0, 5.6, "Report");
                pdf.set_font(Style::Regular, 10.0);
                pdf.multi_cell(0.0, 5.4, &txt(&plain(r.trim())));
            }
            pdf.ln(4.0);
        }
    }
    pdf.output()
}

/// A short, safe file name for a conversation.
pub fn file_stem(chat: &Chat) -> String {
    let slug: String = title_of(chat)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(48).collect();
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        format!("ask-{}", chat.id)
    } else {
        format!("ask-{}-{slug}", chat.id)
    }
}

fn one(chats: &[Chat], o: &Options, font: Option<&str>) -> Result<Vec<u8>, String> {
    Ok(match o.format {
        Format::Json => {
            let v = match chats {
                [c] => json_object(c, o.system),
                _ => Value::Array(chats.iter().map(|c| json_object(c, o.system)).collect()),
            };
            serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?
        }
        Format::Jsonl => {
            let mut out = String::new();
            for c in chats {
                out.push_str(&json!({"messages": messages(c, o.system)}).to_string());
                out.push('\n');
            }
            out.into_bytes()
        }
        Format::Markdown => chats
            .iter()
            .map(|c| markdown(c, o))
            .collect::<Vec<_>>()
            .join("\n---\n\n")
            .into_bytes(),
        Format::Html => {
            let title = match chats {
                [c] => title_of(c),
                _ => format!("{} chats", chats.len()),
            };
            let level = if chats.len() > 1 { 2 } else { 1 };
            let mut body = String::new();
            if chats.len() > 1 {
                body.push_str(&format!("<h1>{}</h1>\n", esc(&title)));
            }
            for c in chats {
                body.push_str(&html_body(c, o, level));
            }
            html_page(&title, &body).into_bytes()
        }
        Format::Pdf => pdf(chats, o, font),
        // (always a list, which is what reads them expects)
        Format::ChatGpt => serde_json::to_vec(
            &chats
                .iter()
                .map(|c| chatgpt(c, o.system))
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string())?,
        Format::ShareGpt => serde_json::to_vec_pretty(
            &chats
                .iter()
                .map(|c| sharegpt(c, o.system))
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string())?,
    })
}

/// The export: one file for one conversation or for several put together, else a zip with a file each.
pub fn export(chats: &[Chat], o: &Options, font: Option<&str>) -> Result<Exported, String> {
    if chats.is_empty() {
        return Err("no conversation to export".into());
    }
    let ext = o.format.ext();
    // (these two are one file by definition)
    let whole = matches!(o.format, Format::ChatGpt | Format::ShareGpt);
    if chats.len() == 1 || o.combine || whole {
        let name = match chats {
            // the name other apps look for
            _ if o.format == Format::ChatGpt => "conversations.json".to_string(),
            [c] => format!("{}.{ext}", file_stem(c)),
            _ => format!("chats-{}.{ext}", chats.len()),
        };
        return Ok(Exported {
            name,
            mime: o.format.mime(),
            bytes: one(chats, o, font)?,
        });
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut used = HashSet::new();
        for c in chats {
            let mut name = format!("{}.{ext}", file_stem(c));
            let mut n = 2;
            while !used.insert(name.clone()) {
                name = format!("{}-{n}.{ext}", file_stem(c));
                n += 1;
            }
            zip.start_file(name, opts).map_err(|e| e.to_string())?;
            zip.write_all(&one(std::slice::from_ref(c), o, font)?)
                .map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    Ok(Exported {
        name: format!("chats-{}-{ext}.zip", chats.len()),
        mime: "application/zip",
        bytes: buf.into_inner(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept() -> Kept {
        Kept {
            id: 7,
            title: "Budget for the launch".into(),
            created: 1_765_700_000.0,
            updated: 1_765_700_100.0,
            media_id: None,
            collection_id: None,
            messages: vec![
                KeptMessage {
                    role: "user".into(),
                    content: "What did we decide about the budget?".into(),
                    meta: json!({}),
                    at: 1_765_700_000.0,
                },
                KeptMessage {
                    role: "assistant".into(),
                    content: "## Decision\nThe budget is 40k [#12]. <script>alert(1)</script>"
                        .into(),
                    meta: json!({"run_id": "r1", "status": "complete", "model": "local-model", "report_id": 5,
                        "sources": [{"kind": "recording", "id": 12, "name": "Launch call"},
                                    {"kind": "file", "n": 1, "path": "/notes/plan.md", "read": true}]}),
                    at: 1_765_700_050.0,
                },
                KeptMessage {
                    role: "user".into(),
                    content: "And who agreed?".into(),
                    meta: json!({}),
                    at: 1_765_700_060.0,
                },
                KeptMessage {
                    role: "assistant".into(),
                    content: "Sara and Ali [#12].".into(),
                    meta: json!({"run_id": "gone", "status": "complete", "steps": [
                        {"type": "tool", "name": "recording_info", "args": {"file_id": "#30"}},
                        {"type": "result", "name": "recording_info", "text": "#30 Planning"},
                        {"type": "note", "text": "x"},
                        {"type": "tool", "name": "search_words", "args": {"query": "agreed"}}]}),
                    at: 1_765_700_090.0,
                },
            ],
        }
    }

    fn checkpoint(run: &str) -> Option<Value> {
        (run == "r1").then(|| json!({"messages": [
            {"role": "system", "content": "You answer from the recordings."},
            {"role": "user", "content": "What did we decide about the budget?"},
            {"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "search_words", "arguments": "{\"query\":\"budget\"}"}},
                {"id": "c2", "type": "function", "function": {"name": "read_recording", "arguments": "{\"file_id\":12}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "#12 Launch call: budget 40k"},
            {"role": "tool", "tool_call_id": "c2", "content": "[00:01:00] Sara: 40k it is"},
            {"role": "user", "content": "You have used all 2 steps. Write your final answer now."},
            {"role": "assistant", "content": "", "tool_calls": [
                {"id": "c3", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"/notes/plan.md\"}"}}]},
            {"role": "tool", "tool_call_id": "c3", "content": "plan"}
        ]}))
    }

    fn chat() -> Chat {
        build(&kept(), &checkpoint, &|id| {
            (id == 5).then(|| "# Budget report\nAll of it.".to_string())
        })
    }

    #[test]
    fn json_is_openai_messages() {
        let c = chat();
        let m = messages(&c, true);
        let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap_or("")).collect();
        assert_eq!(
            roles,
            [
                "system",
                "user",
                "assistant",
                "tool",
                "tool",
                "assistant",
                "tool",
                "assistant",
                "user",
                "assistant",
                "tool",
                "assistant",
                "tool",
                "assistant"
            ]
        );
        assert_eq!(m[2]["tool_calls"][1]["function"]["name"], "read_recording");
        assert_eq!(m[2]["tool_calls"][1]["type"], "function");
        assert!(m[2]["tool_calls"][0]["function"]["arguments"].is_string());
        assert!(m[2]["content"].is_null());
        assert_eq!(m[3]["tool_call_id"], "c1");
        // the second question had no checkpoint: its steps, with ids and a result for every call
        assert_eq!(m[9]["tool_calls"][0]["id"], "call_2_1");
        assert_eq!(m[10]["content"], "#30 Planning");
        assert_eq!(m[12]["content"], "(no result was kept)");
        assert_eq!(messages(&c, false)[0]["role"], "user");
        let o = json_object(&c, true);
        assert_eq!(o["metadata"]["conversation_id"], 7);
        assert_eq!(
            o["metadata"]["turns"][0]["report"],
            "# Budget report\nAll of it."
        );
        assert_eq!(o["metadata"]["created"], "2025-12-14T08:13:20Z");
    }

    #[test]
    fn reads_what_the_ai_opened() {
        let c = chat();
        let lib = |p: &str| (p == "/notes/plan.md").then_some(44);
        assert_eq!(read_ids(&c, false, &lib), [12, 44, 30]);
        assert_eq!(read_ids(&c, true, &|_| None), [12, 30]);
    }

    #[test]
    fn markdown_html_and_pdf() {
        let c = chat();
        let md = markdown(&c, &Options::default());
        assert!(md.starts_with("# Budget for the launch\n"), "{md}");
        assert!(md.contains("> What did we decide about the budget?"));
        assert!(md.contains("#### Decision"), "{md}");
        assert!(
            md.contains("1. `search_words` {\"query\":\"budget\"}"),
            "{md}"
        );
        assert!(md.contains("### Report\n\n#### Budget report"), "{md}");
        assert!(md.contains("- #12 Launch call"));
        assert!(md.contains("2025-12-14 08:13 UTC"));
        let html = String::from_utf8(
            one(
                std::slice::from_ref(&c),
                &Options {
                    format: Format::Html,
                    ..Options::default()
                },
                None,
            )
            .unwrap_or_default(),
        )
        .unwrap_or_default();
        assert!(html.starts_with("<!doctype html>") && html.contains("lang=\"en\""));
        assert!(
            !html.contains("<script>") && html.contains("&lt;script&gt;"),
            "{html}"
        );
        let pdf = pdf(&[c], &Options::default(), None);
        assert!(pdf.starts_with(b"%PDF"));
    }

    #[test]
    fn several_as_a_zip_or_together() {
        let a = chat();
        let mut b = chat();
        b.id = 8;
        let both = [a, b];
        let o = Options {
            format: Format::Jsonl,
            ..Options::default()
        };
        let z = export(&both, &o, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(z.mime, "application/zip");
        assert!(z.bytes.starts_with(b"PK"));
        let mut zr =
            zip::ZipArchive::new(std::io::Cursor::new(z.bytes)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(zr.len(), 2);
        assert!(zr.by_index(0).is_ok());
        let joined =
            export(&both, &Options { combine: true, ..o }, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(joined.name, "chats-2.jsonl");
        let text = String::from_utf8(joined.bytes).unwrap_or_default();
        assert_eq!(text.lines().count(), 2);
        for l in text.lines() {
            let v: Value = serde_json::from_str(l).unwrap_or(Value::Null);
            assert!(v["messages"].is_array() && v.get("metadata").is_none());
        }
        let one = export(&both[..1], &Options::default(), None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(one.name, "ask-7-budget-for-the-launch.md");
        assert!(export(&[], &Options::default(), None).is_err());
    }

    #[test]
    fn links_cannot_run_code() {
        let h = md_html("[a](javascript:alert(1)) [b](https://example.com) <b>x</b>");
        assert!(
            h.contains("href=\"#\"") && h.contains("https://example.com"),
            "{h}"
        );
        assert!(h.contains("&lt;b&gt;"), "{h}");
    }

    #[test]
    fn options_from_a_request() {
        let o = Options::from_json(&json!({"format": "JSONL", "combine": "1", "system": false}))
            .unwrap_or_default();
        assert!(o.format == Format::Jsonl && o.combine && !o.system && o.steps);
        assert!(Options::from_json(&json!({"format": "docx"})).is_err());
        assert_eq!(
            Options::from_json(&json!({})).map(|o| o.format),
            Ok(Format::Markdown)
        );
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(iso(0.0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400.0), "2000-02-29T00:00:00Z");
        assert_eq!(when(0.0), "");
    }
}
