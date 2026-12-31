//! The tools a question's model may use, by the sources it was given, and what each one does. Results
//! are text for the model, with the places to cite: [#id @ hh:mm:ss], W<n>, F<n>, C<n>.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::conversations::{Conv, Conversations};
use crate::finding::{self, Scope};
use crate::folders::Folders;
use crate::llm::{Client, Endpoint};
use crate::meaning::Meaning;
use crate::recordings::{Recordings, time_of};
use crate::retry::{Breakers, short};
use crate::settings::{SearchKinds, Secrets, WebSettings};
use crate::web::{Searcher, read_page};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct WebSource {
    pub n: u32,
    pub url: String,
    pub title: String,
    pub read: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FileSource {
    pub n: u32,
    pub path: String,
    pub lines: Vec<u64>,
    pub read: bool,
}

/// An earlier conversation a run found or read.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatSource {
    pub n: u32,
    pub id: i64,
    pub title: String,
    pub about: String,
    pub media_id: Option<i64>,
    pub collection_id: Option<i64>,
    pub read: bool,
}

/// What a run has cited or read so far (kept in its checkpoint).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cited {
    pub recordings: Vec<(i64, String)>,
    pub web: Vec<WebSource>,
    pub files: Vec<FileSource>,
    #[serde(default)]
    pub chats: Vec<ChatSource>,
    /// Files that aren't recordings (documents, emails, pictures), by the number in `x12`.
    #[serde(default)]
    pub things: Vec<(i64, String)>,
}

impl Cited {
    pub fn thing(&mut self, id: i64, name: &str) {
        if !self.things.iter().any(|(i, _)| *i == id) {
            self.things.push((id, name.to_string()));
        }
    }

    pub fn recording(&mut self, id: i64, name: &str) {
        if !self.recordings.iter().any(|(i, _)| *i == id) {
            self.recordings.push((id, name.to_string()));
        }
    }

    pub fn web(&mut self, url: &str, title: &str) -> u32 {
        if let Some(w) = self.web.iter_mut().find(|w| w.url == url) {
            if w.title.is_empty() {
                w.title = title.to_string();
            }
            return w.n;
        }
        let n = self.web.len() as u32 + 1;
        self.web.push(WebSource {
            n,
            url: url.into(),
            title: title.into(),
            read: false,
        });
        n
    }

    /// An earlier conversation's number (C<n>), the same each time it comes up.
    pub fn chat(&mut self, c: &Conv) -> u32 {
        if let Some(x) = self.chats.iter().find(|x| x.id == c.id) {
            return x.n;
        }
        let n = self.chats.len() as u32 + 1;
        self.chats.push(ChatSource {
            n,
            id: c.id,
            title: c.title.clone(),
            about: c.about.clone(),
            media_id: c.media_id,
            collection_id: c.collection_id,
            read: false,
        });
        n
    }

    pub fn file(&mut self, path: &str, line: Option<u64>) -> u32 {
        let i = match self.files.iter().position(|f| f.path == path) {
            Some(i) => i,
            None => {
                let n = self.files.len() as u32 + 1;
                self.files.push(FileSource {
                    n,
                    path: path.into(),
                    lines: Vec::new(),
                    read: false,
                });
                self.files.len() - 1
            }
        };
        let f = &mut self.files[i];
        if let Some(l) = line
            && !f.lines.contains(&l)
            && f.lines.len() < 20
        {
            f.lines.push(l);
        }
        f.n
    }
}

/// The sources a question was given, ready to use.
pub struct Sources {
    pub recordings: Option<Arc<Recordings>>,
    pub web: Option<WebSources>,
    pub folders: Option<Folders>,
    /// The ways the recordings may be searched (with the recordings).
    pub kinds: SearchKinds,
    /// The index of meanings: when it may be used and something in reach is indexed.
    pub meaning: Option<Arc<Meaning>>,
    /// The knowledge graph: when it may be used and has something in reach.
    pub graph: bool,
    /// Earlier conversations, when allowed.
    pub conversations: Option<Conversations>,
    /// Only these recordings (a collection's or a recording's conversation).
    pub scope: Option<Arc<Scope>>,
    /// The person allowed this conversation to fix transcripts and the graph (with the recordings).
    pub fixes: bool,
    /// A real shell in a microVM, bound to the conversation's folders, with these tools as commands.
    pub sandbox: Option<crate::sandbox::Sandbox>,
    /// Only these tools, by name, whatever else the sources would give (an agent node's pick); None: all of them.
    pub only: Option<Vec<String>>,
    /// The assistant's actions and permissions (ADR-129): an assistant conversation's; None for the others.
    pub assist: Option<Arc<dyn crate::assist::Assist>>,
    /// The conversation the run is part of.
    pub chat: Option<i64>,
}

impl Sources {
    /// Nothing but what's given here (the rest off).
    pub fn only(recordings: Option<Arc<Recordings>>) -> Sources {
        Sources {
            recordings,
            web: None,
            folders: None,
            kinds: SearchKinds::default(),
            meaning: None,
            graph: false,
            conversations: None,
            scope: None,
            fixes: false,
            sandbox: None,
            only: None,
            assist: None,
            chat: None,
        }
    }
}

pub struct WebSources {
    pub settings: WebSettings,
    pub secrets: Secrets,
    pub breakers: Arc<Breakers>,
    pub http: reqwest::Client,
}

pub(crate) fn function(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({"type": "function", "function": {"name": name, "description": description,
        "parameters": {"type": "object", "properties": props, "required": required}}})
}

/// The tools for these sources (OpenAI's function shape).
pub fn specs(s: &Sources) -> Vec<Value> {
    let mut out = Vec::new();
    if s.recordings.is_some() {
        if s.kinds.words {
            out.push(function("search_words", "Search the recordings by their words: the catalogue's full-text search (transcripts and translations, titles, notes, fields, AI notes). Words are prefix-matched and all must appear; \"quoted phrase\", OR, NOT / -word and ( ) work, e.g. 'budget (lahore OR karachi) -draft', and filters like speaker:Ali year:2024 lang:english path:Lahore duration>10m. Spelling variants are tried too. Use several searches with synonyms and Roman Urdu spellings ('theek OR thik'). Returns recordings with their best matching lines and times.", json!({"query": {"type": "string"}, "limit": {"type": "integer", "description": "recordings, max 20 (50 when building a collection)"}}), &["query"]));
        }
        out.push(function("read_recording", "Read a recording's transcript from a time on ('hh:mm:ss' or seconds); long ones come in pages: call again with the start it gives you.", json!({"file_id": {"type": "integer"}, "start": {"type": "string"}, "max_chars": {"type": "integer"}}), &["file_id"]));
        out.push(function("recording_info", "Facts about one recording: date, length, speakers, and the AI notes (summaries) saved for it.", json!({"file_id": {"type": "integer"}}), &["file_id"]));
        out.push(function("list_recordings", "List recordings by their facts (no words needed): newest, oldest, longest or shortest, in a language, a year, a folder.", json!({"sort": {"type": "string", "enum": ["newest", "oldest", "longest", "shortest"]}, "limit": {"type": "integer", "description": "max 50"}, "language": {"type": "string"}, "year": {"type": "string"}, "folder": {"type": "string"}}), &[]));
        out.push(function("read_document", "Read a document, an email or a web page Fusion took in (a file x12 that search_meaning or search_files found): its kind, language, the names it says, then its text page by page from a page on; cite it as [x12 p.3].", json!({"file": {"type": "string", "description": "the file, like x12"}, "page": {"type": "integer", "description": "the page to start at (default the first)"}, "max_chars": {"type": "integer"}}), &["file"]));
        if s.scope.as_ref().is_some_and(|x| x.collection_id.is_some()) {
            out.push(function("list_things", "What's in this collection beside its recordings: its documents, emails, web pages and pictures (x12: read one with read_document), and the people, topics and other things put in it.", json!({"limit": {"type": "integer", "description": "files, max 200 (default 60)"}}), &[]));
        }
        out.push(function(
            "list_speakers",
            "The named voices (people) in the recordings, with how much each speaks.",
            json!({}),
            &[],
        ));
        if s.meaning.is_some() {
            out.push(function("search_meaning", "Search by meaning: the passages closest to what you describe, whatever words or language they use, from the recordings (about 45 seconds each) and from files: documents' pages, emails, and text read from scans, pictures and video frames. For topics, situations and feelings, or when the exact words aren't known: describe what you're looking for in a sentence. Returns passages with their recording and times, or their file (x12) and page, then pictures, moments of videos and sounds that show or sound like it, when those have been read.", json!({"query": {"type": "string", "description": "what you're looking for, in a sentence"}, "limit": {"type": "integer", "description": "passages, max 20"}, "index": {"type": "string", "description": "the index of meanings to search, by its embedding model (like fastembed:google/embeddinggemma-2 or fastembed:sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2); leave it out for the one in use, EmbeddingGemma 2 unless the owner picked another"}}), &["query"]));
        }
        if s.graph {
            out.push(function("graph_find", "Find people, places, organisations, events, dates and other things in the knowledge graph built from the recordings: by name (or part of one, or another name of it), or by type (Person, Location, Organization, Event, Date, Product, Concept), the most heard first; also the graph's groups (its layers) by their titles. Returns ids like e12, v3 (a person who speaks) or g5 (a group) to walk from.", json!({"name": {"type": "string"}, "type": {"type": "string"}, "limit": {"type": "integer", "description": "max 30"}}), &[]));
            out.push(function("graph_walk", "Walk the knowledge graph from a node (an id from graph_find, or a name): where it's said, then its relations followed out (1 to 3 hops), each with the lines that say so, ending at the source recordings and the moments [#id @ hh:mm:ss]; a group: its summary, the groups in it and its members with their lines. With `to`: the chain of relations that joins the two.", json!({"from": {"type": "string", "description": "e12, v3, g5 or a name"}, "to": {"type": "string", "description": "another node: how the two are connected"}, "hops": {"type": "integer", "description": "1 to 3 (default 1)"}}), &["from"]));
        }
    }
    if s.recordings.is_some() && s.fixes {
        out.extend(crate::fixing::specs());
    }
    if s.conversations.is_some() {
        out.push(function("search_conversations", "Earlier conversations (in Ask, and the recordings' and collections' chats): the ones that hold these words, newest first, with the parts that hold them; with no words, the most recent. They're numbered C1, C2, ...: cite one as [C1].", json!({"query": {"type": "string"}, "days": {"type": "integer", "description": "only the last this many days"}, "limit": {"type": "integer", "description": "max 20"}}), &[]));
        out.push(function("read_conversation", "Read an earlier conversation: its questions and answers in order (long ones are cut).", json!({"conversation": {"type": "string", "description": "its C number (C2), or its id"}}), &["conversation"]));
    }
    if s.web.is_some() {
        out.push(function("web_search", "Search the web. Returns results numbered W1, W2, ... with their address and a snippet: cite them as [W1]. Read a result with read_web_page before relying on it.", json!({"query": {"type": "string"}}), &["query"]));
        out.push(function("read_web_page", "Read a web page as text (public pages only). Counts against the question's page budget.", json!({"url": {"type": "string"}}), &["url"]));
    }
    if s.folders.is_some() {
        out.push(function("search_files", "Search the text of files in the folders this question may read (ripgrep: a regular expression, or plain words with literal=true; smart case). Returns matching lines numbered F1, F2, ... per file: cite them as [F1].", json!({"pattern": {"type": "string"}, "literal": {"type": "boolean"}, "glob": {"type": "string", "description": "only files like this, e.g. *.md"}, "folder": {"type": "string", "description": "a folder's name, or a subfolder inside one"}}), &["pattern"]));
        out.push(function("read_file", "Read lines of a file in those folders (from start_line, 1-based).", json!({"path": {"type": "string"}, "start_line": {"type": "integer"}, "lines": {"type": "integer"}}), &["path"]));
        out.push(function(
            "list_folder",
            "What's in a folder (two levels down).",
            json!({"path": {"type": "string"}}),
            &[],
        ));
        out.push(function(
            "run_command",
            &format!("Run a read-only command line in those folders, like a shell, to explore and read them: {} (joined with |; quotes work). Paths are relative to a folder (its name first when there are several), or absolute inside one; nothing outside the folders can be reached. Cite what you use from a file as that file's path.", crate::shell::COMMANDS),
            json!({"command": {"type": "string", "description": "e.g. grep -rn 'invoice' . | head -50"}}),
            &["command"],
        ));
    }
    if let Some(sb) = &s.sandbox
        && s.allows("bash")
    {
        out.push(function(
            "bash",
            &format!("Run a shell command line in this conversation's sandbox: {}, isolated from this computer, with no network. Its folders: {}. Pipes, loops, redirects, awk, sed, find and the rest work; files you write outside read-write folders are kept for the next command but never reach this computer. Fusion's tools are commands in it too, their options are the tools' parameters (the first words go to the main one): e.g. `search_words budget lahore --limit 5 | grep -i invoice`, `graph_walk e12 --hops 2`, `read_recording 42 --start 00:10:00`; `fusion help` lists them, `fusion search <words>` finds one by what it does, `/fusion/tools/<tool>.json` holds each one's description and parameters, and `<tool> --help` shows its options. Their results and citations are the same as the tools'. Each command may run up to {} seconds.", sb.exec.about(), sb.describe(), crate::sandbox::TIMEOUT.as_secs()),
            json!({"command": {"type": "string", "description": "a shell command line, run in /work"}}),
            &["command"],
        ));
    }
    if let Some(a) = &s.assist {
        let mut own = a.specs();
        // Ask's own tool keeps its name when both have it
        own.retain(|t| {
            let n = t["function"]["name"].as_str().unwrap_or_default();
            !out.iter().any(|o| o["function"]["name"] == n)
        });
        out.extend(own);
    }
    if let Some(only) = &s.only {
        out.retain(|t| {
            t["function"]["name"]
                .as_str()
                .is_some_and(|n| only.iter().any(|o| o == n))
        });
    }
    out
}

impl Sources {
    /// Whether a tool may be used (the agent node's pick; `search_recordings` is `search_words`).
    pub fn allows(&self, name: &str) -> bool {
        let name = if name == "search_recordings" {
            "search_words"
        } else {
            name
        };
        self.only
            .as_ref()
            .is_none_or(|o| o.iter().any(|x| x == name))
    }
}

/// Tools for a model without tool calling: described in its prompt (the original's JSON fallback).
pub fn described(specs: &[Value]) -> String {
    specs
        .iter()
        .map(|t| {
            let f = &t["function"];
            let req: Vec<&str> = f["parameters"]["required"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let args = f["parameters"]["properties"]
                .as_object()
                .map(|o| {
                    o.keys()
                        .map(|k| {
                            if req.contains(&k.as_str()) {
                                format!("{k}*")
                            } else {
                                k.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            format!(
                "- {}({args}): {}",
                f["name"].as_str().unwrap_or_default(),
                f["description"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn s<'a>(a: &'a Value, k: &str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn n(a: &Value, k: &str) -> Option<i64> {
    match a.get(k) {
        Some(Value::Number(x)) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)),
        Some(Value::String(t)) => t.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

/// Everything a tool call may need from its run.
pub struct ToolCtx<'a> {
    pub sources: &'a Sources,
    pub model: Option<(&'a Client, &'a Endpoint, &'a str)>,
    pub cancel: &'a CancellationToken,
    pub note: &'a (dyn Fn(Value) + Send + Sync),
    pub pages_left: u32,
    /// Building a collection: searches may list more recordings.
    pub wide: bool,
    /// Something read gives orders to an AI, or this call has an address nobody gave: a change asks first.
    pub wary: bool,
}

/// Run a tool; its text (an error becomes "error: ..." for the model to work around) and whether it
/// read a web page.
pub async fn run(cx: &ToolCtx<'_>, cited: &mut Cited, name: &str, a: &Value) -> (String, bool) {
    match call(cx, cited, name, a).await {
        Ok(out) => out,
        Err(e) => (format!("error: {e}"), false),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("the tool failed: {e}"))?
}

async fn call(
    cx: &ToolCtx<'_>,
    cited: &mut Cited,
    name: &str,
    a: &Value,
) -> Result<(String, bool), String> {
    let src = cx.sources;
    if !src.allows(name) {
        return Err(format!("{name} isn't one of the tools this run may use"));
    }
    if let Some(assist) = &src.assist {
        let turn = crate::assist::Turn {
            chat: src.chat,
            note: cx.note,
            cancel: cx.cancel,
            wary: cx.wary,
            small: cx
                .model
                .is_some_and(|(_, ep, _)| ep.provider == fusion_reads::llm::BUILTIN),
        };
        assist.permit(&turn, name, a).await?;
        if assist.owns(name) {
            return assist.call(&turn, name, a).await.map(|t| (t, false));
        }
    }
    match name {
        "search_words" | "search_recordings" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            if !src.kinds.words {
                return Err(
                    "this question may not search the recordings' words: try the other ways it has"
                        .into(),
                );
            }
            let scope = src.scope.clone();
            let most = if cx.wide { 50 } else { 20 };
            let limit = n(a, "limit").unwrap_or(8).clamp(1, most) as usize;
            let q = s(a, "query").to_string();
            let text = blocking(move || finding::words(&rec, scope.as_deref(), &q, limit)).await?;
            Ok((text, false))
        }
        "search_meaning" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            let m = src
                .meaning
                .clone()
                .ok_or("this question may not search by meaning (or nothing in reach is indexed by meaning)")?;
            // another index than the one in use, kept beside it (ADR-125)
            let index = s(a, "index").trim().to_string();
            let m = if index.is_empty() {
                m
            } else {
                Arc::new(m.on_index(&index))
            };
            let scope = src.scope.clone();
            let limit = n(a, "limit").unwrap_or(8).clamp(1, 20) as usize;
            let q = s(a, "query").to_string();
            let text =
                blocking(move || finding::meaning(&rec, &m, scope.as_deref(), &q, limit)).await?;
            Ok((text, false))
        }
        "read_document" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            let file = s(a, "file")
                .trim()
                .trim_start_matches(['x', 'X'])
                .to_string();
            let id: i64 = file
                .parse()
                .map_err(|_| "file is a file's x number, like x12".to_string())?;
            let page = n(a, "page").unwrap_or(0);
            let max = n(a, "max_chars").unwrap_or(6000).max(500) as usize;
            if let Some(sc) = &src.scope
                && !sc.has_file(id)
            {
                return Err(sc.file_outside(id));
            }
            let text = blocking(move || rec.read_document(id, page, max)).await?;
            Ok((text, false))
        }
        "list_things" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            let cid = src
                .scope
                .as_ref()
                .and_then(|x| x.collection_id)
                .ok_or("this conversation isn't about one collection")?;
            let limit = n(a, "limit").unwrap_or(60).clamp(1, 200) as usize;
            let text = blocking(move || rec.collection_things(cid, limit)).await?;
            Ok((text, false))
        }
        "graph_find" | "graph_walk" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            if !src.graph {
                return Err(
                    "this question may not use the knowledge graph (or it has nothing in reach)"
                        .into(),
                );
            }
            let scope = src.scope.clone();
            let a = a.clone();
            let walk = name == "graph_walk";
            let text = blocking(move || {
                if walk {
                    let from = [s(&a, "from"), s(&a, "id"), s(&a, "name")]
                        .into_iter()
                        .find(|x| !x.trim().is_empty())
                        .unwrap_or_default()
                        .to_string();
                    let hops = n(&a, "hops").unwrap_or(1).clamp(1, 3) as usize;
                    finding::graph_walk(&rec, scope.as_deref(), &from, s(&a, "to"), hops)
                } else {
                    let limit = n(&a, "limit").unwrap_or(12).clamp(1, 30) as usize;
                    finding::graph_find(&rec, scope.as_deref(), s(&a, "name"), s(&a, "type"), limit)
                }
            })
            .await?;
            Ok((text, false))
        }
        "search_conversations" => {
            let c = src
                .conversations
                .clone()
                .ok_or("this question wasn't given earlier conversations")?;
            let q = s(a, "query").to_string();
            let days = n(a, "days").map(|d| d as f64);
            let limit = n(a, "limit").unwrap_or(8).clamp(1, 20) as usize;
            let found = blocking(move || c.search(&q, days, limit)).await?;
            let numbered: Vec<(u32, Conv)> =
                found.into_iter().map(|c| (cited.chat(&c), c)).collect();
            Ok((crate::conversations::listing(&numbered), false))
        }
        "read_conversation" => {
            let c = src
                .conversations
                .clone()
                .ok_or("this question wasn't given earlier conversations")?;
            let raw = match a.get("conversation").or_else(|| a.get("id")) {
                Some(Value::Number(x)) => x.to_string(),
                Some(Value::String(t)) => t.trim().to_string(),
                _ => String::new(),
            };
            let id = match raw
                .strip_prefix(['C', 'c'])
                .map(|x| x.trim().parse::<u32>())
            {
                Some(Ok(k)) => cited
                    .chats
                    .iter()
                    .find(|x| x.n == k)
                    .map(|x| x.id)
                    .ok_or_else(|| format!("no C{k} yet: search_conversations finds them"))?,
                _ => raw
                    .trim_start_matches('#')
                    .parse::<i64>()
                    .map_err(|_| "conversation: its C number (C2) or its id".to_string())?,
            };
            let (conv, text) = blocking(move || c.read(id, 8000)).await?;
            let k = cited.chat(&conv);
            if let Some(x) = cited.chats.iter_mut().find(|x| x.n == k) {
                x.read = true;
            }
            Ok((format!("C{k} {text}"), false))
        }
        "read_recording" | "recording_info" | "list_recordings" | "list_speakers" => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            let a = a.clone();
            let which = name.to_string();
            let scope = src.scope.clone();
            let (text, found) = blocking(move || {
                let id = || -> Result<i64, String> {
                    let id = n(&a, "file_id").ok_or("file_id is a number, like 12")?;
                    match &scope {
                        Some(sc) if !sc.has(id) => Err(sc.outside(id)),
                        _ => Ok(id),
                    }
                };
                match which.as_str() {
                    "read_recording" => {
                        let max = n(&a, "max_chars").unwrap_or(6000).max(500) as usize;
                        rec.read(id()?, a.get("start").and_then(time_of), max)
                            .map(|(t, c)| (t, vec![c]))
                    }
                    "recording_info" => rec.info(id()?).map(|(t, c)| (t, vec![c])),
                    "list_recordings" => rec
                        .list(
                            s(&a, "sort"),
                            n(&a, "limit").unwrap_or(20).max(1) as usize,
                            s(&a, "language"),
                            s(&a, "year"),
                            s(&a, "folder"),
                            scope.as_deref().map(|sc| &sc.ids[..]),
                        )
                        .map(|t| (t, vec![])),
                    _ => match &scope {
                        Some(sc) => rec.speakers_in(&sc.ids),
                        None => rec.speakers(),
                    }
                    .map(|t| (t, vec![])),
                }
            })
            .await?;
            for (id, nm) in found {
                cited.recording(id, &nm);
            }
            Ok((text, false))
        }
        "web_search" => {
            let web = src
                .web
                .as_ref()
                .ok_or("this question wasn't given the web")?;
            let q = s(a, "query").trim();
            if q.is_empty() {
                return Err("nothing to search for".into());
            }
            let searcher = Searcher {
                http: &web.http,
                settings: &web.settings,
                secrets: &web.secrets,
                breakers: &web.breakers,
                model: cx.model,
            };
            let found = searcher.search(q, cx.cancel, cx.note).await?;
            let mut out = Vec::new();
            for note in &found.notes {
                out.push(format!("({note})"));
            }
            if found.hits.is_empty() {
                out.push("no results: try other words".into());
                return Ok((out.join("\n"), false));
            }
            out.push(format!(
                "{} results ({}):",
                found.hits.len(),
                crate::web::label(&found.backend)
            ));
            for h in &found.hits {
                let w = cited.web(&h.url, &h.title);
                out.push(format!(
                    "W{w} {} — {}",
                    if h.title.is_empty() {
                        "(no title)"
                    } else {
                        &h.title
                    },
                    h.url
                ));
                if !h.snippet.is_empty() {
                    out.push(format!("   {}", h.snippet));
                }
            }
            if !found.summary.trim().is_empty() {
                out.push(format!(
                    "Summary from {}: {}",
                    crate::web::label(&found.backend),
                    short(&found.summary, 1500)
                ));
            }
            Ok((out.join("\n"), false))
        }
        "read_web_page" => {
            let web = src
                .web
                .as_ref()
                .ok_or("this question wasn't given the web")?;
            if cx.pages_left == 0 {
                return Err(
                    "no pages left in this question's budget: answer from what you have".into(),
                );
            }
            let page = read_page(
                &web.settings,
                s(a, "url"),
                web.settings.max_page_chars,
                cx.cancel,
            )
            .await?;
            let w = cited.web(&page.url, &page.title);
            if let Some(x) = cited.web.iter_mut().find(|x| x.n == w) {
                x.read = true;
            }
            Ok((
                format!(
                    "W{w} {} — {}\n{}{}",
                    if page.title.is_empty() {
                        "(no title)"
                    } else {
                        &page.title
                    },
                    page.url,
                    page.text,
                    if page.truncated {
                        "\n… (the page goes on; this is its start)"
                    } else {
                        ""
                    }
                ),
                true,
            ))
        }
        "search_files" => {
            let f = src
                .folders
                .clone()
                .ok_or("this question wasn't given any folders")?;
            let (pattern, literal) = (
                s(a, "pattern").to_string(),
                a.get("literal").and_then(Value::as_bool).unwrap_or(false),
            );
            let (glob, within) = (s(a, "glob").to_string(), s(a, "folder").to_string());
            let (hits, note) =
                blocking(move || f.search(&pattern, literal, Some(&glob), Some(&within))).await?;
            if hits.is_empty() {
                return Ok((format!("no lines match {note}"), false));
            }
            let mut out = vec![format!("{} matching lines {note}:", hits.len())];
            for h in hits {
                let k = cited.file(&h.path, Some(h.line));
                out.push(format!("F{k} {}:{}: {}", h.path, h.line, h.text));
            }
            Ok((out.join("\n"), false))
        }
        "read_file" => {
            let f = src
                .folders
                .clone()
                .ok_or("this question wasn't given any folders")?;
            let (path, start, lines) = (
                s(a, "path").to_string(),
                n(a, "start_line").unwrap_or(1).max(1) as u64,
                n(a, "lines").map(|x| x.max(1) as usize),
            );
            let (shown, text, more) = blocking(move || f.read(&path, start, lines)).await?;
            let k = cited.file(&shown, Some(start));
            if let Some(x) = cited.files.iter_mut().find(|x| x.n == k) {
                x.read = true;
            }
            let last = start + text.lines().count() as u64 - 1;
            Ok((
                format!(
                    "F{k} {shown} (lines {start}-{last}{})\n{text}",
                    if more {
                        format!("; more: read_file path=\"{shown}\" start_line={}", last + 1)
                    } else {
                        String::new()
                    }
                ),
                false,
            ))
        }
        "list_folder" => {
            let f = src
                .folders
                .clone()
                .ok_or("this question wasn't given any folders")?;
            let path = s(a, "path").to_string();
            Ok((blocking(move || f.list_folder(Some(&path))).await?, false))
        }
        "run_command" => {
            let f = src
                .folders
                .clone()
                .ok_or("this conversation wasn't given any folders")?;
            let line = s(a, "command").to_string();
            let out = blocking(move || crate::shell::run(&f, &line)).await?;
            Ok((
                if out.is_empty() {
                    "(no output)".into()
                } else {
                    out
                },
                false,
            ))
        }
        fix if crate::fixing::is_fix(fix) => {
            let rec = src
                .recordings
                .clone()
                .ok_or("this question wasn't given the recordings")?;
            if !src.fixes {
                return Err("this conversation may not change the archive: the person can allow it in its Sources (Fix transcripts and the graph)".into());
            }
            let scope = src.scope.clone();
            let (name, args) = (fix.to_string(), a.clone());
            let (text, undo) = blocking(move || {
                let mut undo = Vec::new();
                let text =
                    crate::fixing::run_noting(&rec, scope.as_deref(), &name, &args, &mut undo)?;
                Ok((text, undo))
            })
            .await?;
            (cx.note)(
                json!({"type": "fix", "name": fix, "text": short(&text, 600), "args": a, "undo": undo}),
            );
            Ok((text, false))
        }
        "bash" => {
            let sb = src
                .sandbox
                .clone()
                .ok_or("this conversation has no sandbox")?;
            Ok((bash(cx, cited, &sb, s(a, "command")).await?, false))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

/// A command in the conversation's sandbox, answering the Fusion commands it runs (its own tools,
/// `bash` excepted) with the question's sources while it runs.
async fn bash(
    cx: &ToolCtx<'_>,
    cited: &mut Cited,
    sb: &crate::sandbox::Sandbox,
    command: &str,
) -> Result<String, String> {
    use crate::sandbox::{Cli, MAX_BRIDGED, Sandbox, TIMEOUT, parse_cli, report};
    if command.trim().is_empty() {
        return Err("command: the command line to run".into());
    }
    let specs: Vec<Value> = specs(cx.sources)
        .into_iter()
        .filter(|t| t["function"]["name"].as_str() != Some("bash"))
        .collect();
    sb.clear_queue();
    sb.write_commands(&specs)?;
    let script = Sandbox::script(command);
    let mut exec = sb.exec.run(&sb.plan, &script, TIMEOUT);
    let mut bridged = 0usize;
    let out = loop {
        tokio::select! {
            out = &mut exec => break out?,
            _ = cx.cancel.cancelled() => return Err("stopped".into()),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
                for r in sb.take_requests() {
                    let (code, text) = match parse_cli(&r.argv, &specs) {
                        Cli::Print(t) => (0, t),
                        Cli::Wrong(t) => (2, t),
                        Cli::Call(_, _) if bridged >= MAX_BRIDGED => {
                            (3, format!("fusion: at most {MAX_BRIDGED} Fusion commands in one command line"))
                        }
                        Cli::Call(name, args) => {
                            bridged += 1;
                            (cx.note)(json!({"type": "note", "text": format!("sandbox: {name} {args}")}));
                            let (text, _) = Box::pin(run(cx, cited, &name, &args)).await;
                            match text.strip_prefix("error: ") {
                                Some(why) => (1, format!("{name}: {why}")),
                                None => (0, text),
                            }
                        }
                    };
                    sb.answer(&r, code, &text);
                }
            }
        }
    };
    Ok(report(&out, bridged))
}
