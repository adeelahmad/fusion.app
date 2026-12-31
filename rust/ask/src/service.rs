//! The Ask service the front door serves: questions run in the background; their events are streamed
//! and kept (a page that reloads, or a second one, sees them all); a run can be stopped and continued or
//! tried again from its checkpoint; the settings and what's available to choose from.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fusion_config::Env;
use fusion_config::settings::Paths;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::chats;
use crate::conversations::Conversations;
use crate::finding::Scope;
use crate::folders::Folders;
use crate::gate::Gate;
use crate::llm::{Client, Endpoint};
use crate::meaning::{Building, Meaning};
use crate::recordings::{Recordings, now};
use crate::research::{self, End, Options, Run, State};
use crate::retry::{Breakers, short};
use crate::settings::{self, Ai, AskSettings, Files, SearchKinds, Secrets};
use crate::store::{Db, RunRow};
use crate::tools::{Sources, WebSources};
use crate::web::{Searcher, label};

type Events = broadcast::Sender<(u64, Value)>;
/// The events so far, and a receiver for those to come while the run goes on.
pub type Feed = (Vec<(u64, Value)>, Option<broadcast::Receiver<(u64, Value)>>);

struct Live {
    cancel: CancellationToken,
    tx: Events,
    seq: AtomicU64,
    steps: Mutex<Vec<Value>>,
    written: Mutex<Written>,
}

/// An answer as far as it's written, and the last event that's in it. Its pieces aren't stored, so whoever comes late
/// has them from here.
#[derive(Clone, Default)]
struct Written {
    seq: u64,
    text: String,
}

impl Written {
    fn hear(&mut self, seq: u64, ev: &Value) {
        let text = ev["text"].as_str().unwrap_or_default();
        match ev["type"].as_str().unwrap_or_default() {
            "text" => self.text.push_str(text),
            "restart" => self.text.clear(),
            "answer" => self.text = text.to_string(),
            _ => {}
        }
        self.seq = self.seq.max(seq);
    }
}

#[derive(Clone, PartialEq)]
struct ClientKey(usize, usize, u32, bool, u64, u64);

/// A question that made Ask do something ([`Ask::did`]).
#[derive(Debug, Clone)]
pub struct Did {
    pub run: String,
    pub asked: String,
    pub at: f64,
    /// Whose model answered it, and where (empty: it was removed since).
    pub provider: String,
    pub base_url: String,
    /// Every tool it used, with its arguments.
    pub calls: Vec<(String, Value)>,
}

/// The models you taught Fusion yourself (ADR-146): the endpoint's id, its title, the model's name.
type OwnModels = fn() -> Vec<(String, String, String)>;
static OWN_MODELS: OnceLock<OwnModels> = OnceLock::new();

/// What the server's own models are, asked each time: one is there as soon as it's taught, and gone when deleted.
pub fn set_own_models(f: OwnModels) {
    let _ = OWN_MODELS.set(f);
}

/// What such a model learned from that bears on a question: the file it's in (`x12` or `#12`), its title, the passage.
type OwnNotes = fn(&str, &str) -> Vec<(String, String, String)>;
static OWN_NOTES: OnceLock<OwnNotes> = OnceLock::new();

pub fn set_own_notes(f: OwnNotes) {
    let _ = OWN_NOTES.set(f);
}

/// The best files for a question and what each says, at most so many characters in all, as a search's answer is written
/// from (the app's finder): `ref`, `title`, `text`, `t0`, `page`...
type Finder = fn(&str, usize) -> Result<Vec<Value>, String>;
static FINDER: OnceLock<Finder> = OnceLock::new();

pub fn set_finder(f: Finder) {
    let _ = FINDER.set(f);
}

pub(crate) fn can_find() -> bool {
    FINDER.get().is_some()
}

/// Finds them off the async threads. None: nothing here can (a node's agent, a test).
pub(crate) async fn find(question: &str, chars: usize) -> Option<Result<Vec<Value>, String>> {
    let (f, q) = (*FINDER.get()?, question.to_string());
    let found = tokio::task::spawn_blocking(move || f(&q, chars)).await;
    Some(found.unwrap_or_else(|_| Err("the search stopped part way".into())))
}

pub(crate) fn own_notes(model: &str, question: &str) -> Vec<(String, String, String)> {
    OWN_NOTES
        .get()
        .map(|f| f(model, question))
        .unwrap_or_default()
}

pub(crate) fn own_models() -> Vec<(String, String, String)> {
    OWN_MODELS.get().map(|f| f()).unwrap_or_default()
}

/// The model endpoints: Settings › AI's (`main`), then the ones you taught, then Settings › Ask › Models' with their
/// keys.
pub(crate) fn endpoints(env: &Env, ai: &Ai, s: &AskSettings, secrets: &Secrets) -> Vec<Endpoint> {
    let mut out = vec![ai.main.clone()];
    for (id, title, model) in own_models() {
        let m = &ai.main;
        let own = Endpoint::new(&id, &title, fusion_reads::llm::BUILTIN, "", &model, "");
        // (its context is Fusion's own model's, whatever Settings › AI says of the main one)
        out.push(own.with_options(
            "",
            "",
            fusion_reads::llm::BUILTIN_CONTEXT,
            m.max_tokens,
            m.temperature,
            m.idle,
        ));
    }
    for e in &s.models.endpoints {
        let key = settings::api_key(
            &e.provider,
            secrets.endpoint_keys.get(&e.id).map_or("", String::as_str),
            env,
        );
        let m = &ai.main;
        out.push(
            Endpoint::new(&e.id, &e.label, &e.provider, &e.base_url, &e.model, &key).with_options(
                &m.api_version,
                &m.reasoning,
                m.context_tokens,
                m.max_tokens,
                m.temperature,
                m.idle,
            ),
        );
    }
    out
}

/// An endpoint by its id (empty: Settings › Ask's default, else `main`) and the model (empty: its own), or what
/// stands in its way.
pub(crate) fn choose(
    eps: &[Endpoint],
    s: &AskSettings,
    endpoint: &str,
    model: &str,
) -> Result<(Endpoint, String), String> {
    let default = s.models.default.clone().unwrap_or_default();
    let id = if endpoint.trim().is_empty() {
        if default.endpoint.is_empty() {
            "main".to_string()
        } else {
            default.endpoint.clone()
        }
    } else {
        endpoint.trim().to_string()
    };
    let ep = eps
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| format!("no model endpoint {id:?}"))?;
    let model = match model.trim() {
        "" if default.endpoint == ep.id && !default.model.is_empty() => default.model.clone(),
        "" => ep.model.clone(),
        m => m.to_string(),
    };
    let mut check = ep.clone();
    check.model = model.clone();
    let problem = check.problem();
    if !problem.is_empty() {
        return Err(format!(
            "{}: {problem} ({})",
            ep.label,
            if ep.id == "main" {
                "Settings › AI"
            } else {
                "Settings › Search and chats"
            }
        ));
    }
    Ok((ep, model))
}

pub struct Ask {
    env: Env,
    pub(crate) files: Files,
    pub(crate) db: Arc<Db>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    breakers: Arc<Breakers>,
    client: Mutex<Option<(ClientKey, Arc<Client>)>>,
    catalogue: Mutex<Option<(String, Arc<Recordings>)>>,
    models: Mutex<HashMap<String, (Instant, Vec<String>)>>,
    pub(crate) http: reqwest::Client,
    /// Search answers already written (ADR-141).
    pub(crate) kept: Mutex<crate::answer::Kept>,
    /// The whole archive's index of meanings being built (or how the last build went), and its stop.
    building: Arc<Mutex<Building>>,
    stop_building: Arc<AtomicBool>,
    /// Where a conversation's `bash` runs: the microVM when this build has it.
    /// The conversations' shell: None for where each conversation says (ADR-100); Some when tests fix it.
    sandbox: Mutex<Option<Option<Arc<dyn crate::sandbox::Exec>>>>,
    /// The assistant's actions and permissions, given by the app (ADR-129).
    assist: Mutex<Option<Arc<dyn crate::assist::Assist>>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An error the web app shows as it is (a 400).
#[derive(Debug)]
pub struct Refused(pub String);

impl From<String> for Refused {
    fn from(s: String) -> Refused {
        Refused(s)
    }
}

impl From<&str> for Refused {
    fn from(s: &str) -> Refused {
        Refused(s.to_string())
    }
}

/// What stands in the way of an endpoint, whatever model a question picks.
/// A question's steps when it doesn't say: Settings › Ask's for that depth, else the AI settings'
/// (ai_tool_calls, ai_deep_tool_calls; a collection gets at least four times the deep steps).
fn default_steps(d: &settings::Defaults, ai: &Ai, depth: &str) -> u32 {
    let set = match depth {
        "deep" => d.steps_deep,
        "collect" => d.steps_collect,
        _ => d.steps_quick,
    };
    if set > 0 {
        return set;
    }
    match depth {
        "deep" => ai.deep_tool_calls,
        "collect" => (ai.deep_tool_calls * 4).clamp(60, settings::MAX_STEPS),
        _ => ai.tool_calls,
    }
}

/// A depth's steps and minutes when a question doesn't say (Settings › Ask's, else the AI settings').
fn budgets(d: &settings::Defaults, ai: &Ai, depth: &str) -> (u32, u32) {
    (
        default_steps(d, ai, depth),
        match depth {
            "deep" => d.minutes_deep,
            "collect" => d.minutes_collect,
            _ => d.minutes_quick,
        },
    )
}

/// The recordings a conversation may see: a collection's, or one recording (None: all of them).
fn scope_for(
    cat: &Recordings,
    collection_id: Option<i64>,
    file_id: Option<i64>,
) -> Result<Option<Scope>, String> {
    match (collection_id, file_id) {
        (Some(c), _) => cat.collection_scope(c).map(Some),
        (None, Some(m)) => cat.recording_scope(m).map(Some),
        _ => Ok(None),
    }
}

fn reachable(e: &Endpoint) -> String {
    let mut c = e.clone();
    if c.model.is_empty() {
        c.model = "any".into();
    }
    c.problem()
}

fn status_view(s: &str) -> &'static str {
    match s {
        "running" => "running",
        "done" => "done",
        "cancelled" => "cancelled",
        _ => "failed",
    }
}

fn size_text(b: u64) -> String {
    if b < 1024 {
        format!("{b} bytes")
    } else if b < 1024 * 1024 {
        format!("{} KB", b / 1024)
    } else {
        format!("{:.1} MB", b as f64 / 1024.0 / 1024.0)
    }
}

/// The most a question may attach: files, and bytes each.
pub const MAX_ATTACHMENTS: usize = 20;
pub const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
/// How much of the attachments' text goes into the question itself (the rest is read with the tools).
const INLINE_CHARS: usize = 40_000;

/// A file name kept as it was given, but only its last part and without anything a path could use.
pub fn safe_name(given: &str) -> String {
    let base = given.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim().to_string();
    if clean.is_empty() {
        "file".into()
    } else {
        clean.chars().take(120).collect()
    }
}

/// Folders added to a conversation, checked: each must be a folder that's there, not the whole disk and not
/// inside pytts's home; kept as their real paths (links resolved), without repeats.
pub fn check_dirs(given: &Value, home: &std::path::Path) -> Result<Vec<String>, String> {
    let Some(list) = given.as_array() else {
        return Err("dirs: a list of folder paths".into());
    };
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let mut out: Vec<String> = Vec::new();
    for d in list {
        let raw = d.as_str().unwrap_or_default().trim();
        if raw.is_empty() {
            continue;
        }
        let expanded = match raw.strip_prefix("~/").or((raw == "~").then_some("")) {
            Some(rest) => std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join(rest))
                .ok_or("~ can't be read here: give the whole path")?,
            None => std::path::PathBuf::from(raw),
        };
        if !expanded.is_absolute() {
            return Err(format!(
                "{raw}: give the whole path (like /Users/me/Documents)"
            ));
        }
        let real =
            std::fs::canonicalize(&expanded).map_err(|_| format!("{raw}: no such folder"))?;
        if !real.is_dir() {
            return Err(format!("{raw}: not a folder"));
        }
        if real.parent().is_none() {
            return Err(format!(
                "{raw}: the whole disk can't be added; pick a folder"
            ));
        }
        if real.starts_with(&home) {
            return Err(format!("{raw}: Fusion's own files can't be added"));
        }
        let r = real.to_string_lossy().to_string();
        if !out.contains(&r) {
            out.push(r);
        }
    }
    if out.len() > 20 {
        return Err("at most 20 folders in a conversation".into());
    }
    Ok(out)
}

impl Ask {
    pub fn new(env: Env) -> Result<Arc<Ask>, String> {
        let paths = Paths::from_env(&env);
        let files = Files {
            home: std::path::PathBuf::from(paths.home.to_string()),
        };
        let db = Db::open(&files.db())?;
        db.interrupted(now())?;
        Ok(Arc::new(Ask {
            env,
            files,
            db: Arc::new(db),
            live: Mutex::new(HashMap::new()),
            breakers: Arc::new(Breakers::default()),
            client: Mutex::new(None),
            catalogue: Mutex::new(None),
            models: Mutex::new(HashMap::new()),
            http: crate::llm::http_client()?,
            kept: Mutex::default(),
            building: Arc::new(Mutex::new(Building::default())),
            stop_building: Arc::new(AtomicBool::new(false)),
            sandbox: Mutex::new(None),
            assist: Mutex::new(None),
        }))
    }

    /// The assistant's actions and permissions (the app gives them once it has its routes).
    pub fn set_assist(&self, assist: Arc<dyn crate::assist::Assist>) {
        *lock(&self.assist) = Some(assist);
    }

    fn assist(&self) -> Option<Arc<dyn crate::assist::Assist>> {
        lock(&self.assist).clone()
    }

    pub(crate) fn ai(&self) -> Result<Ai, String> {
        settings::ai(&self.env)
    }

    pub(crate) fn client(&self, ai: &Ai) -> Result<Arc<Client>, String> {
        let key = ClientKey(
            ai.concurrent,
            ai.per_minute,
            ai.policy.retries,
            ai.policy.forever,
            ai.policy.cap.as_millis() as u64,
            ai.call_timeout.map_or(0, |d| d.as_millis() as u64),
        );
        let mut c = lock(&self.client);
        if let Some((k, client)) = c.as_ref()
            && *k == key
        {
            return Ok(client.clone());
        }
        let gate = Arc::new(Gate::new(ai.concurrent, ai.per_minute));
        let client = Arc::new(Client::new(gate, ai.policy.clone(), ai.call_timeout)?);
        *c = Some((key, client.clone()));
        Ok(client)
    }

    /// Run conversations' `bash` here instead (None: no shell). Tests give it this computer's shell.
    pub fn set_sandbox(&self, exec: Option<Arc<dyn crate::sandbox::Exec>>) {
        *lock(&self.sandbox) = Some(exec);
    }

    /// Whether conversations get a shell (here or on a node).
    pub fn has_sandbox(&self) -> bool {
        match &*lock(&self.sandbox) {
            Some(fixed) => fixed.is_some(),
            None => fusion_sandbox::any(),
        }
    }

    /// The shell for a conversation that asked for `place` ("" for Settings › Sandboxes' choice).
    fn shell_for(&self, place: &str) -> Result<Arc<dyn crate::sandbox::Exec>, String> {
        match &*lock(&self.sandbox) {
            Some(Some(fixed)) => Ok(fixed.clone()),
            Some(None) => Err("this Fusion gives conversations no shell".into()),
            None => fusion_sandbox::exec_for(&fusion_sandbox::Place::parse(place)),
        }
    }

    /// Where a conversation's attachments are kept.
    pub fn attachments_dir(&self, chat_id: i64) -> std::path::PathBuf {
        self.files
            .home
            .join("ask-chats")
            .join(chat_id.to_string())
            .join("files")
    }

    /// A conversation's attachments: `attachments/<name> (<size>)`.
    fn attachment_list(&self, chat_id: i64) -> Vec<String> {
        let mut out: Vec<(String, u64)> = std::fs::read_dir(self.attachments_dir(chat_id))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            // (Fusion's own note that a shell works on them)
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| {
                (
                    e.file_name().to_string_lossy().to_string(),
                    crate::folders::length(&e.path()),
                )
            })
            .collect();
        out.sort();
        out.into_iter()
            .map(|(n, b)| format!("attachments/{n} ({})", size_text(b)))
            .collect()
    }

    /// Save a question's attachments (`[{name, data: base64}]` or `[{name, text}]`) with its conversation;
    /// what they add to the question for the model, and what the chat shows of them.
    fn save_attachments(
        &self,
        chat_id: i64,
        given: &Value,
    ) -> Result<(String, Vec<Value>), String> {
        use base64::Engine as _;
        let Some(list) = given.as_array().filter(|l| !l.is_empty()) else {
            return Ok((String::new(), Vec::new()));
        };
        if list.len() > MAX_ATTACHMENTS {
            return Err(format!("at most {MAX_ATTACHMENTS} files at a time"));
        }
        let dir = self.attachments_dir(chat_id);
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't keep the attachments: {e}"))?;
        let (mut note, mut shown, mut inline) = (String::new(), Vec::new(), 0usize);
        for a in list {
            let name = safe_name(a.get("name").and_then(Value::as_str).unwrap_or("file"));
            let bytes = match (
                a.get("data").and_then(Value::as_str),
                a.get("text").and_then(Value::as_str),
            ) {
                (Some(d), _) => {
                    let d = d.split_once(";base64,").map(|x| x.1).unwrap_or(d);
                    base64::engine::general_purpose::STANDARD
                        .decode(d.trim())
                        .map_err(|_| format!("{name}: not readable (base64 expected)"))?
                }
                (None, Some(t)) => t.as_bytes().to_vec(),
                _ => return Err(format!("{name}: no content")),
            };
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                return Err(format!(
                    "{name}: larger than {} MB",
                    MAX_ATTACHMENT_BYTES / 1024 / 1024
                ));
            }
            // a name already there gets a number
            let (stem, ext) = match name.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
                _ => (name.clone(), String::new()),
            };
            let mut file = name.clone();
            let mut k = 2;
            while dir.join(&file).exists() {
                file = format!("{stem}-{k}{ext}");
                k += 1;
            }
            fusion_crypt::door::put(dir.join(&file), &bytes)
                .map_err(|e| format!("can't keep {name}: {e}"))?;
            let text =
                !bytes.iter().take(8192).any(|b| *b == 0) && std::str::from_utf8(&bytes).is_ok();
            note.push_str(&format!(
                "\n- attachments/{file} ({}{})",
                size_text(bytes.len() as u64),
                if text { "" } else { ", not text" }
            ));
            if text && inline < INLINE_CHARS {
                let body = String::from_utf8_lossy(&bytes);
                let room = INLINE_CHARS - inline;
                let part: String = body.chars().take(room).collect();
                inline += part.len();
                let more = if body.chars().count() > room {
                    format!("\n… (the rest: read_file path=\"attachments/{file}\")")
                } else {
                    String::new()
                };
                note.push_str(&format!(
                    "\n<file name=\"attachments/{file}\">\n{part}{more}\n</file>"
                ));
            }
            shown.push(json!({"name": file, "size": bytes.len(), "text": text}));
        }
        Ok((
            format!("\n\nAttached files (kept with this conversation):{note}"),
            shown,
        ))
    }

    /// The conversation so far for a new question in it: the last run's own messages (tools and all,
    /// flattened), or the chat's questions and answers when that run kept none.
    fn history_for(&self, ai: &Ai, chat_id: i64, except: Option<&str>) -> Vec<Value> {
        if chat_id <= 0 {
            return Vec::new();
        }
        // (the last one that's in the conversation as it's shown: a later one may have been set aside, ADR-210)
        let shown = self
            .catalogue(ai)
            .ok()
            .and_then(|c| c.said(chat_id).ok())
            .unwrap_or_default();
        let asked = shown.iter().rev().find(|m| m.role == "user");
        let prev = self
            .db
            .list(Some(chat_id), 200)
            .unwrap_or_default()
            .into_iter()
            .find(|r| {
                Some(r.id.as_str()) != except
                    && match r.message_id {
                        Some(id) => shown.iter().any(|m| m.is_from(&r.id, id)),
                        // (stopped before it wrote anything)
                        None => asked.is_some_and(|m| m.content == r.question),
                    }
            });
        if let Some(row) = prev
            && let Some(st) = self
                .db
                .checkpoint(&row.id)
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_value::<State>(v).ok())
            && st.messages.len() > 1
        {
            return research::carry(&st.messages, &st.answer);
        }
        let pairs = self
            .catalogue(ai)
            .ok()
            .and_then(|c| c.chat_history(chat_id).ok())
            .unwrap_or_default();
        let msgs: Vec<Value> = pairs
            .into_iter()
            .filter(|(r, c)| (r == "user" || r == "assistant") && !c.is_empty())
            .map(|(r, c)| json!({"role": r, "content": c}))
            .collect();
        research::carry(&msgs, "")
    }

    fn db_path(&self, ai: &Ai) -> String {
        if ai.db.is_empty() {
            Paths::from_env(&self.env).default_db().to_string()
        } else {
            ai.db.clone()
        }
    }

    fn catalogue(&self, ai: &Ai) -> Result<Arc<Recordings>, String> {
        let path = self.db_path(ai);
        let mut c = lock(&self.catalogue);
        if let Some((p, r)) = c.as_ref()
            && *p == path
        {
            return Ok(r.clone());
        }
        let r = Arc::new(Recordings::open(&path)?);
        *c = Some((path, r.clone()));
        Ok(r)
    }

    pub(crate) fn endpoints(&self, ai: &Ai, s: &AskSettings, secrets: &Secrets) -> Vec<Endpoint> {
        endpoints(&self.env, ai, s, secrets)
    }

    fn choose(
        &self,
        eps: &[Endpoint],
        s: &AskSettings,
        endpoint: &str,
        model: &str,
    ) -> Result<(Endpoint, String), String> {
        choose(eps, s, endpoint, model)
    }

    /// What a question can be asked with: models, sources, defaults.
    pub async fn options(&self) -> Result<Value, String> {
        let ai = self.ai()?;
        let (s, problem) = self.files.load();
        let secrets = self.files.secrets_now();
        let eps = self.endpoints(&ai, &s, &secrets);
        let cat = self.catalogue(&ai);
        let recordings = match &cat {
            Ok(r) => json!({"available": true, "count": r.count().unwrap_or(0)}),
            Err(e) => json!({"available": false, "problem": e}),
        };
        let building = lock(&self.building).running;
        let meaning = match cat
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|c| Ok((c.clone(), Meaning::from_env(&self.env)?)))
            .and_then(|(c, m)| m.coverage(c.store(), None))
        {
            Ok(cov) => {
                json!({"available": cov.any(), "indexed": cov.indexed, "recordings": cov.recordings, "files": cov.files,
                       "files_indexed": cov.files_indexed, "model": cov.model,
                       "costs": !fusion_reads::rag_texts::free(&cov.model), "building": building})
            }
            Err(e) => {
                json!({"available": false, "indexed": 0, "recordings": 0, "problem": e, "building": building})
            }
        };
        let (graph, conversations) = match &cat {
            Ok(c) => {
                let n = c.graph_size(None).unwrap_or(0);
                let talks = Conversations {
                    rec: c.clone(),
                    exclude: None,
                    collection: None,
                    media: None,
                }
                .count()
                .unwrap_or(0);
                (
                    json!({"available": n > 0, "entities": n}),
                    json!({"count": talks}),
                )
            }
            Err(_) => (
                json!({"available": false, "entities": 0}),
                json!({"count": 0}),
            ),
        };
        let searcher = Searcher {
            http: &self.http,
            settings: &s.web,
            secrets: &secrets,
            breakers: &self.breakers,
            model: None,
        };
        let backends: Vec<Value> = s
            .web
            .order
            .iter()
            .map(|b| {
                let why = searcher.unusable(b);
                let why = if b == "model" && why == "no model" {
                    String::new()
                } else {
                    why
                };
                json!({"name": b, "label": label(b), "usable": why.is_empty(), "why": why,
                       "resting": self.breakers.resting(b).map(|d| d.as_secs())})
            })
            .collect();
        let folders = Folders::new(&s.folders, &s.files, &ai.home);
        let folder_list: Vec<Value> = s
            .folders
            .iter()
            .map(|f| json!({"id": f.id, "label": f.label, "path": f.path, "ok": folders.list.iter().any(|(x, _)| x.id == f.id)}))
            .collect();
        let d = &s.defaults;
        let default = s.models.default.clone().unwrap_or(settings::ModelChoice {
            endpoint: "main".into(),
            model: ai.main.model.clone(),
        });
        Ok(json!({
            "ai": {"ready": ai.problem.is_empty(), "problem": ai.problem, "provider": ai.main.provider, "model": ai.main.model},
            "endpoints": eps.iter().map(|e| json!({"id": e.id, "label": e.label, "provider": e.provider, "base_url": e.base_url,
                "model": e.model, "problem": reachable(e)})).collect::<Vec<_>>(),
            "default": default,
            "fallback": s.models.fallback,
            "sources": {"recordings": recordings, "web": {"backends": backends}, "folders": folder_list,
                        "meaning": meaning, "graph": graph, "conversations": conversations},
            "defaults": {
                "depth": d.depth, "recordings": d.recordings, "web": d.web, "folders": d.folders,
                "conversations": d.conversations, "search": d.search,
                "steps_quick": default_steps(d, &ai, "quick"),
                "steps_deep": default_steps(d, &ai, "deep"),
                "steps_collect": default_steps(d, &ai, "collect"),
                "minutes_quick": d.minutes_quick, "minutes_deep": d.minutes_deep, "minutes_collect": d.minutes_collect,
                "pages": d.pages, "report": d.report,
            },
            "limits": {"steps": [1, settings::MAX_STEPS], "minutes": [1, 240], "pages": [0, 100]},
            "sandbox": self.has_sandbox(),
            // where a conversation's shell can run (ADR-100)
            "machines": fusion_sandbox::machines(),
            "settings_problem": problem,
        }))
    }

    /// The models an endpoint offers (kept ten minutes).
    pub async fn models(&self, endpoint: &str, refresh: bool) -> Result<Value, String> {
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        let eps = self.endpoints(&ai, &s, &self.files.secrets_now());
        let id = if endpoint.is_empty() {
            "main"
        } else {
            endpoint
        };
        let ep = eps
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| format!("no model endpoint {id:?}"))?;
        if !refresh
            && let Some((at, list)) = lock(&self.models).get(id)
            && at.elapsed() < Duration::from_secs(600)
        {
            return Ok(json!({"endpoint": id, "models": list, "current": ep.model}));
        }
        let client = self.client(&ai)?;
        match client.models(ep).await {
            Ok(list) => {
                lock(&self.models).insert(id.to_string(), (Instant::now(), list.clone()));
                Ok(json!({"endpoint": id, "models": list, "current": ep.model}))
            }
            Err(e) => {
                Ok(json!({"endpoint": id, "models": [], "current": ep.model, "problem": e.message}))
            }
        }
    }

    /// A new conversation's settings: the defaults (Settings › Ask) with their model.
    fn defaults_choice(&self, s: &AskSettings, ai: &Ai) -> Value {
        let d = &s.defaults;
        let m = s.models.default.clone().unwrap_or(settings::ModelChoice {
            endpoint: "main".into(),
            model: ai.main.model.clone(),
        });
        let (steps, minutes) = budgets(d, ai, &d.depth);
        let endpoint = if m.endpoint.is_empty() {
            "main"
        } else {
            m.endpoint.as_str()
        };
        json!({"endpoint": endpoint, "model": m.model,
               "recordings": d.recordings, "conversations": d.conversations, "web": d.web, "folders": d.folders,
               "search": d.search, "depth": d.depth, "steps": steps, "minutes": minutes, "pages": d.pages, "report": d.report,
               "dirs": [], "sandbox_write": false, "sandbox_on": "", "fixes": false})
    }

    /// The catalogue as it's set now.
    pub(crate) fn recordings(&self) -> Result<Arc<Recordings>, Refused> {
        Ok(self.catalogue(&self.ai()?)?)
    }

    pub(crate) fn is_answering(&self, chat: i64) -> bool {
        self.db.answering(chat).unwrap_or(false)
    }

    /// The chats page's list: `{chats, total, sources}`, the last added to first. `q`: words in the title or a message.
    pub fn history(
        &self,
        which: &crate::kept::Which,
        limit: usize,
        offset: usize,
    ) -> Result<Value, Refused> {
        let cat = self.recordings()?;
        let all = cat.chat_heads(which)?;
        let mut chats = Vec::new();
        for h in all.iter().skip(offset).take(limit.clamp(1, 500)) {
            let mut v = h.json();
            if !which.q.trim().is_empty() {
                v["snippet"] = json!(cat.chat_snippet(h.id, &which.q)?);
            }
            chats.push(v);
        }
        Ok(json!({"chats": chats, "total": all.len(), "sources": cat.chat_sources()?}))
    }

    /// Renames or stars a chat: `{title?, starred?}`.
    pub fn change_chat(&self, chat: i64, body: &Value) -> Result<Value, Refused> {
        let cat = self.recordings()?;
        if cat.chat_scope(chat)?.is_none() {
            return Err(format!("there's no chat {chat}").into());
        }
        if let Some(t) = body["title"].as_str() {
            if t.trim().is_empty() {
                return Err("a chat needs a name".into());
            }
            cat.rename_chat(chat, t)?;
        }
        if let Some(on) = body["starred"].as_bool()
            && !cat.star_chat(chat, on)?
        {
            return Err("ask something in it first".into());
        }
        Ok(json!({"ok": true}))
    }

    /// The conversations asked for: "all" (every one that has a message), "starred", an app's ("from:chatgpt"), or ids
    /// as 1,2,3 or [1, 2, 3].
    fn chats_given(&self, cat: &Recordings, given: &Value) -> Result<Vec<i64>, Refused> {
        let ids: Vec<i64> = match given {
            Value::String(s) if s.trim().eq_ignore_ascii_case("all") => cat.chat_ids()?,
            Value::String(s)
                if s.trim().eq_ignore_ascii_case("starred") || s.trim().starts_with("from:") =>
            {
                let source = s.trim().strip_prefix("from:").unwrap_or_default();
                cat.chat_heads(&crate::kept::Which {
                    source: source.trim().to_lowercase(),
                    starred: source.is_empty(),
                    ..Default::default()
                })?
                .iter()
                .map(|h| h.id)
                .collect()
            }
            Value::String(s) => s
                .split([',', ' '])
                .filter(|p| !p.trim().is_empty())
                .map(|p| {
                    p.trim()
                        .parse::<i64>()
                        .map_err(|_| format!("{p:?} isn't a conversation's number"))
                })
                .collect::<Result<_, _>>()?,
            Value::Number(n) => n.as_i64().into_iter().collect(),
            Value::Array(a) => a
                .iter()
                .map(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                        .ok_or_else(|| format!("{v} isn't a conversation's number"))
                })
                .collect::<Result<_, _>>()?,
            _ => {
                return Err(
                    "which conversations? Give their numbers (chats: [1, 2]) or \"all\"".into(),
                );
            }
        };
        let mut seen = std::collections::HashSet::new();
        let ids: Vec<i64> = ids.into_iter().filter(|i| seen.insert(*i)).collect();
        if ids.is_empty() {
            return Err("there are no conversations to use yet".into());
        }
        if ids.len() > 50_000 {
            return Err("at most 50,000 conversations at a time".into());
        }
        Ok(ids)
    }

    /// The conversations, ready to export (from the catalogue, with each question's steps from its checkpoint).
    fn chats_for_export(
        &self,
        given: &Value,
    ) -> Result<(Arc<Recordings>, Vec<crate::export::Chat>), Refused> {
        let ai = self.ai()?;
        let cat = self.catalogue(&ai)?;
        let mut out = Vec::new();
        for id in self.chats_given(&cat, given)? {
            let Some(kept) = cat.chat_for_export(id)? else {
                return Err(format!("there's no conversation {id}").into());
            };
            out.push(crate::export::build(
                &kept,
                &|run| self.db.checkpoint(run).ok().flatten(),
                &|r| cat.report_text(r).ok().flatten(),
            ));
        }
        Ok((cat, out))
    }

    /// Every conversation that has a message, newest first (`fusion chats ls`).
    pub fn chat_list(&self) -> Result<Value, Refused> {
        let ai = self.ai()?;
        Ok(Value::Array(
            self.catalogue(&ai)?
                .chat_heads(&crate::kept::Which::default())?
                .iter()
                .map(|h| {
                    json!({"id": h.id, "title": h.title, "updated": h.updated, "questions": h.questions,
                           "source": h.app(), "starred": h.starred})
                })
                .collect(),
        ))
    }

    /// The newest questions that made Ask do something, each with what it did, in order (ADR-183: a person picks some of
    /// them to teach Ask's own model with).
    pub fn did(&self, most: usize) -> Result<Vec<Did>, String> {
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        // (no key is needed to know where a model is)
        let eps = self.endpoints(&ai, &s, &Secrets::default());
        let mut out = Vec::new();
        for r in self.db.list(None, 1000)? {
            if out.len() >= most {
                break;
            }
            // (one marked as not good isn't an example of anything)
            if r.status != "done" || self.db.rating(&r.id)? == Some(false) {
                continue;
            }
            let calls: Vec<(String, Value)> = self
                .db
                .events_after(&r.id, 0)?
                .into_iter()
                .filter(|(_, e)| e["type"] == "tool")
                .filter_map(|(_, e)| Some((e["name"].as_str()?.to_string(), e["args"].clone())))
                .collect();
            if calls.is_empty() {
                continue;
            }
            let id = r.result["endpoint"]
                .as_str()
                .or(r.options["endpoint"].as_str())
                .unwrap_or("main");
            let ep = eps.iter().find(|e| e.id == id);
            out.push(Did {
                run: r.id,
                asked: r.question,
                at: r.created,
                provider: ep.map(|e| e.provider.clone()).unwrap_or_default(),
                base_url: ep.map(|e| e.base_url.clone()).unwrap_or_default(),
                calls,
            });
        }
        Ok(out)
    }

    /// Conversations exported (ADR-116): one file, or a zip of one file each when there are several and they
    /// aren't put together.
    pub fn export_chats(
        &self,
        given: &Value,
        o: &crate::export::Options,
    ) -> Result<crate::export::Exported, Refused> {
        let (_, chats) = self.chats_for_export(given)?;
        let font = if o.format == crate::export::Format::Pdf {
            fusion_reads::export::find_font("")
        } else {
            None
        };
        Ok(crate::export::export(&chats, o, font.as_deref())?)
    }

    /// What the AI read in these conversations (and, with `cited`, what its answers cite): the files, with
    /// their names, for a collection.
    pub fn chats_read(&self, given: &Value, cited: bool) -> Result<Value, Refused> {
        let (cat, chats) = self.chats_for_export(given)?;
        let mut ids: Vec<i64> = Vec::new();
        for c in &chats {
            for id in crate::export::read_ids(c, cited, &|p: &str| cat.media_at(p).ok().flatten()) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        let names = cat.names(&ids)?;
        let files: Vec<Value> = ids
            .iter()
            .filter_map(|i| names.iter().find(|(n, _)| n == i))
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect();
        Ok(json!({
            "conversations": chats.iter().map(|c| json!({"id": c.id, "title": c.title})).collect::<Vec<_>>(),
            "files": files,
        }))
    }

    /// A collection of what the AI read in these conversations (body: chats, and name, description, cited
    /// when given). Its members are fixed: they don't change as the library does.
    pub fn collection_from_chats(&self, body: &Value) -> Result<Value, Refused> {
        let given = body.get("chats").unwrap_or(&Value::Null);
        let cited = body["cited"].as_bool().unwrap_or(false);
        let read = self.chats_read(given, cited)?;
        let ids: Vec<i64> = read["files"]
            .as_array()
            .map(|a| a.iter().filter_map(|f| f["id"].as_i64()).collect())
            .unwrap_or_default();
        let chats = read["conversations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if ids.is_empty() {
            return Err(if chats.len() == 1 {
                "the AI didn't open any file in this conversation, so there's nothing to put in a collection"
            } else {
                "the AI didn't open any file in these conversations, so there's nothing to put in a collection"
            }
            .into());
        }
        let titles: Vec<String> = chats
            .iter()
            .map(|c| c["title"].as_str().unwrap_or_default().trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let name = match body["name"].as_str().map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ if chats.len() == 1 && !titles.is_empty() => format!("Read in: {}", titles[0]),
            _ => format!("Read in {} chats", chats.len()),
        };
        let description = match body["description"].as_str().map(str::trim) {
            Some(d) if !d.is_empty() => d.to_string(),
            _ => format!(
                "What the AI read in {}: {}",
                if chats.len() == 1 {
                    "the chat".to_string()
                } else {
                    format!("{} chats", chats.len())
                },
                titles.join("; ")
            ),
        };
        let ai = self.ai()?;
        let (cid, made) = self
            .catalogue(&ai)?
            .make_collection(&name, &description, &ids)?;
        Ok(
            json!({"id": cid, "name": made, "count": ids.len(), "conversations": chats.len(), "files": read["files"]}),
        )
    }

    /// A conversation's settings: the defaults with its own over them (chat 0: a new conversation's), and
    /// whom it belongs to (a recording, a collection).
    pub fn chat_settings(&self, chat_id: i64) -> Result<Value, Refused> {
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        let eps = self.endpoints(&ai, &s, &self.files.secrets_now());
        let defaults = self.defaults_choice(&s, &ai);
        let saved = if chat_id > 0 {
            self.db.chat_settings(chat_id)?
        } else {
            None
        };
        let empty = json!({});
        let mut v = chats::resolve(
            &defaults,
            &[saved.as_ref().unwrap_or(&empty)],
            &|d: &str| budgets(&s.defaults, &ai, d),
        );
        // what's no longer there: the defaults' model; the folders that are left
        if !eps
            .iter()
            .any(|e| Some(e.id.as_str()) == v["endpoint"].as_str())
        {
            v["endpoint"] = defaults["endpoint"].clone();
            v["model"] = defaults["model"].clone();
        }
        if v["model"].as_str().is_none_or(str::is_empty)
            && let Some(e) = eps
                .iter()
                .find(|e| Some(e.id.as_str()) == v["endpoint"].as_str())
        {
            v["model"] = json!(e.model);
        }
        if let Some(Value::Array(d)) = v.get_mut("dirs") {
            d.retain(|x| x.as_str().is_some_and(|x| std::path::Path::new(x).is_dir()));
        }
        if let Some(Value::Array(f)) = v.get_mut("folders") {
            f.retain(|x| {
                x.as_str()
                    .is_some_and(|x| s.folders.iter().any(|y| y.id == x))
            });
        }
        let scope = if chat_id > 0 {
            self.catalogue(&ai)
                .ok()
                .and_then(|c| c.chat_scope(chat_id).ok().flatten())
        } else {
            None
        };
        Ok(
            json!({"chat_id": chat_id, "settings": v, "saved": saved.is_some(), "defaults": defaults,
                  "scope": scope.map(|(m, c)| json!({"file_id": m, "collection_id": c}))}),
        )
    }

    /// Keep a conversation's own settings (what's given over what it had); the defaults stay as they are.
    pub fn put_chat_settings(&self, chat_id: i64, body: &Value) -> Result<Value, Refused> {
        if chat_id <= 0 {
            return Err(
                "which conversation? (a new one keeps its settings with its first question)".into(),
            );
        }
        let given = body.get("settings").unwrap_or(body);
        if !given.is_object() {
            return Err("settings: a JSON object".into());
        }
        // each as a question would give it
        let _: Options =
            serde_json::from_value(given.clone()).map_err(|e| format!("settings: {e}"))?;
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        let eps = self.endpoints(&ai, &s, &self.files.secrets_now());
        for f in given
            .get("folders")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = f.as_str().unwrap_or_default();
            if !s.folders.iter().any(|y| y.id == id) {
                return Err(format!("no folder {id:?} in Settings › Ask").into());
            }
        }
        if let Some(e) = given.get("endpoint").and_then(Value::as_str)
            && !eps.iter().any(|x| x.id == e)
        {
            return Err(format!("no model endpoint {e:?}").into());
        }
        if let Some(d) = given.get("depth").and_then(Value::as_str)
            && !matches!(d, "quick" | "deep" | "collect")
        {
            return Err(format!("depth: quick, deep or collect, not {d:?}").into());
        }
        let current = self.chat_settings(chat_id)?["settings"].clone();
        let mut given = given.clone();
        if let Some(d) = given.get("dirs").filter(|d| !d.is_null()) {
            // the folders it has keep without a second look; a new one is checked
            let had: Vec<&str> = current["dirs"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let (kept, new): (Vec<&Value>, Vec<&Value>) = d
                .as_array()
                .ok_or("dirs: a list of folder paths")?
                .iter()
                .partition(|x| x.as_str().is_some_and(|x| had.contains(&x)));
            let mut dirs: Vec<String> = kept
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            for n in check_dirs(&json!(new), &ai.home)? {
                if !dirs.contains(&n) {
                    dirs.push(n);
                }
            }
            given["dirs"] = json!(dirs);
        }
        let given = &given;
        let mut v = chats::resolve(&current, &[given], &|d: &str| budgets(&s.defaults, &ai, d));
        let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
        v["steps"] = json!(num(&v, "steps").clamp(1, settings::MAX_STEPS));
        v["minutes"] = json!(num(&v, "minutes").clamp(1, 240));
        v["pages"] = json!(num(&v, "pages").min(100));
        self.db
            .save_chat_settings(chat_id, &chats::pick(&v), now())?;
        self.chat_settings(chat_id)
    }

    /// The whole archive's index of meanings: how much is indexed, with which model, and its build.
    pub fn meaning_status(&self) -> Value {
        let building = lock(&self.building).clone();
        let cov = self
            .ai()
            .and_then(|ai| self.catalogue(&ai))
            .and_then(|cat| Meaning::from_env(&self.env)?.coverage(cat.store(), None));
        // every index kept side by side, one per embedding model (ADR-125), and the local models to add one with
        let indexes = Meaning::from_env(&self.env)
            .and_then(|m| m.indexes())
            .map(|(all, current)| {
                all.into_iter()
                    .map(|i| {
                        json!({"model": i.model, "recordings": i.recordings, "files": i.files,
                               "passages": i.passages, "media": i.media, "in_use": i.model == current,
                               "costs": !fusion_reads::rag_texts::free(&i.model)})
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let local: Vec<String> = fusion_reads::rag::BUILT_IN
            .iter()
            .map(|m| format!("fastembed:{m}"))
            .collect();
        match cov {
            Ok(c) => {
                json!({"model": c.model, "recordings": c.recordings, "indexed": c.indexed, "files": c.files,
                            "files_indexed": c.files_indexed, "costs": !fusion_reads::rag_texts::free(&c.model),
                            "problem": "", "building": building, "indexes": indexes, "local": local})
            }
            Err(e) => {
                json!({"model": "", "recordings": 0, "indexed": 0, "files": 0, "files_indexed": 0, "costs": false,
                       "problem": e, "building": building, "indexes": indexes, "local": local})
            }
        }
    }

    /// Throw one index of meanings away (not the one search uses): its passages and vectors, recordings' and
    /// files'. The others are kept as they are.
    pub fn remove_meaning_index(&self, body: &Value) -> Result<Value, Refused> {
        let model = body
            .get("index")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if model.is_empty() {
            return Err(Refused::from("say which index to remove"));
        }
        let m = Meaning::from_env(&self.env)?;
        if m.model()? == model {
            return Err(Refused::from(
                "search uses this index: pick another one for search first, then remove this one",
            ));
        }
        if lock(&self.building).running && lock(&self.building).model == model {
            return Err(Refused::from(
                "this index is being built: stop the build first, then remove it",
            ));
        }
        let ai = self.ai()?;
        let cat = self.catalogue(&ai)?;
        fusion_reads::rag_texts::remove_index(cat.store(), m.home(), model)
            .map_err(|e| Refused(e.message))?;
        Ok(self.meaning_status())
    }

    /// Build the whole archive's index of meanings in the background: the recordings not indexed yet, or
    /// changed since (with force, all of them again), one at a time until done or stopped.
    pub fn build_meaning(self: &Arc<Self>, body: &Value) -> Result<Value, Refused> {
        let force = body.get("force").and_then(Value::as_bool).unwrap_or(false);
        let ai = self.ai()?;
        let cat = self.catalogue(&ai)?;
        // another index than the one in use: kept beside it (ADR-125)
        let m = Meaning::from_env(&self.env)?.with_index(body.get("index").and_then(Value::as_str));
        let model = m.model()?;
        {
            let mut b = lock(&self.building);
            if b.running {
                drop(b);
                return Ok(self.meaning_status());
            }
            *b = Building {
                running: true,
                model,
                started: now(),
                ..Building::default()
            };
        }
        self.stop_building.store(false, Ordering::SeqCst);
        let (building, stop) = (self.building.clone(), self.stop_building.clone());
        std::thread::spawn(move || {
            let outcome = (|| -> Result<(), String> {
                let emb = m.embedder()?;
                let ids = Meaning::candidates(cat.store(), None)?;
                // the files with text found in them (documents, emails, OCR) after the recordings (ADR-075)
                let files =
                    fusion_reads::rag_texts::candidates(cat.store()).map_err(|e| e.message)?;
                lock(&building).total = ids.len() + files.len();
                for id in ids {
                    if stop.load(Ordering::SeqCst) {
                        lock(&building).stopped = true;
                        return Ok(());
                    }
                    let (made, passages) = m
                        .build_one(cat.store(), &emb, id, force)
                        .map_err(|e| format!("#{id}: {e}"))?;
                    let mut b = lock(&building);
                    b.done += 1;
                    b.indexed += usize::from(made);
                    b.passages += passages;
                }
                for id in files {
                    if stop.load(Ordering::SeqCst) {
                        lock(&building).stopped = true;
                        return Ok(());
                    }
                    let (made, passages) = m
                        .build_file(cat.store(), &emb, id, force)
                        .map_err(|e| format!("x{id}: {e}"))?;
                    let mut b = lock(&building);
                    b.done += 1;
                    b.files_done += 1;
                    b.indexed += usize::from(made);
                    b.files_indexed += usize::from(made);
                    b.passages += passages;
                }
                Ok(())
            })();
            let mut b = lock(&building);
            b.running = false;
            b.finished = Some(now());
            if let Err(e) = outcome {
                b.error = e;
            }
        });
        Ok(self.meaning_status())
    }

    /// Stop a build of the index of meanings after the recording it's on.
    pub fn stop_meaning(&self) -> Value {
        self.stop_building.store(true, Ordering::SeqCst);
        self.meaning_status()
    }

    /// How pages are read from the web, as it's set now.
    pub fn web_settings(&self) -> crate::settings::WebSettings {
        self.files.load().0.web
    }

    pub fn settings_view(&self) -> Value {
        let (s, problem) = self.files.load();
        let secrets = self.files.secrets_now();
        json!({
            "settings": s,
            "secrets": {"brave_key": !secrets.brave_key.is_empty(),
                        "searxng_password": !secrets.searxng_password.is_empty(),
                        "endpoint_keys": s.models.endpoints.iter().map(|e| (e.id.clone(), json!(secrets.endpoint_keys.get(&e.id).is_some_and(|k| !k.is_empty())))).collect::<serde_json::Map<_, _>>()},
            "problem": problem,
            "files": {"settings": self.files.settings(), "secrets": self.files.secrets()},
        })
    }

    /// New settings (checked); keys given are set ("" clears one), keys not given are kept.
    pub fn put_settings(&self, body: &Value) -> Result<Value, Refused> {
        let raw = body
            .get("settings")
            .cloned()
            .unwrap_or_else(|| body.clone());
        let said_search = raw.get("search").is_some();
        let mut s: AskSettings =
            serde_json::from_value(raw).map_err(|e| format!("settings: {e}"))?;
        // a page that doesn't know the search settings leaves them as they are
        if !said_search {
            s.search = self.files.load().0.search;
        }
        let home = Paths::from_env(&self.env).home.to_string();
        let s = s.checked(std::path::Path::new(&home))?;
        let mut secrets = self.files.secrets_now();
        if let Some(k) = body.pointer("/secrets/brave_key").and_then(Value::as_str) {
            secrets.brave_key = k.trim().to_string();
        }
        if let Some(k) = body
            .pointer("/secrets/searxng_password")
            .and_then(Value::as_str)
        {
            secrets.searxng_password = k.trim().to_string();
        }
        if let Some(keys) = body
            .pointer("/secrets/endpoint_keys")
            .and_then(Value::as_object)
        {
            for (id, k) in keys {
                if let Some(k) = k.as_str() {
                    secrets
                        .endpoint_keys
                        .insert(id.clone(), k.trim().to_string());
                }
            }
        }
        secrets
            .endpoint_keys
            .retain(|id, k| !k.is_empty() && s.models.endpoints.iter().any(|e| e.id == *id));
        self.files.save(&s)?;
        self.files.save_secrets(&secrets)?;
        lock(&self.models).clear();
        Ok(self.settings_view())
    }

    fn live(&self, id: &str) -> Option<Arc<Live>> {
        lock(&self.live).get(id).cloned()
    }

    /// Ask a question: the run starts at once; its id and the chat it's in come back. It's asked with the
    /// defaults, then its conversation's own settings, then what it gives itself; what it's asked with is kept
    /// as the conversation's settings. A collection's or a recording's conversation sees only those recordings.
    pub async fn start(self: &Arc<Self>, body: &Value) -> Result<Value, Refused> {
        let given: Options =
            serde_json::from_value(body.clone()).map_err(|e| format!("the question: {e}"))?;
        let question: String = given.question.trim().chars().take(8000).collect();
        if question.is_empty() {
            return Err("empty question".into());
        }
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        for f in &given.folders {
            if !s.folders.iter().any(|x| x.id == *f) {
                return Err(format!("no folder {f:?} in Settings › Ask").into());
            }
        }
        let secrets = self.files.secrets_now();
        let eps = self.endpoints(&ai, &s, &secrets);
        let catalogue = self.catalogue(&ai);
        let mut chat_id = given.chat_id.filter(|c| *c > 0).unwrap_or(0);
        // another go at a question of this conversation: it and what follows are set aside once all else is in order
        let instead = body["instead_of"].as_u64().filter(|_| chat_id > 0);
        // "continue" after a run that stopped or failed: that run goes on from its last step
        let continuing = chat_id > 0 && instead.is_none() && research::is_continue(&question);
        if continuing
            && body
                .get("attachments")
                .is_none_or(|a| a.as_array().is_none_or(Vec::is_empty))
            && let Some(prev) = self.last_shown(chat_id)?
            && prev.status != "running"
            && prev.status != "done"
            && !allows_more(&prev.options, body)
        {
            return self.retry(&prev.id, &json!({})).await;
        }
        let dirs = match body.get("dirs") {
            Some(d) if !d.is_null() => Some(check_dirs(d, &ai.home)?),
            _ => None,
        };
        // whom the conversation belongs to: an existing chat's own, else what the question asks for
        let (mut file_id, mut collection_id) = (given.file_id, given.collection_id);
        if chat_id > 0
            && let Ok(cat) = &catalogue
            && let Some((m, c)) = cat.chat_scope(chat_id)?
        {
            (file_id, collection_id) = (m, c);
        }
        let scope = match &catalogue {
            Ok(cat) => scope_for(cat, collection_id, file_id)?,
            Err(e) if collection_id.is_some() || file_id.is_some() => return Err(e.clone().into()),
            Err(_) => None,
        };
        let saved = if chat_id > 0 {
            self.db.chat_settings(chat_id)?
        } else {
            None
        };
        let defaults = self.defaults_choice(&s, &ai);
        let empty = json!({});
        let resolved = chats::resolve(
            &defaults,
            &[saved.as_ref().unwrap_or(&empty), body],
            &|d: &str| budgets(&s.defaults, &ai, d),
        );
        let mut o: Options =
            serde_json::from_value(resolved).map_err(|e| format!("the question: {e}"))?;
        o.question = question;
        o.continuing = continuing;
        if let Some(d) = dirs {
            o.dirs = d;
        }
        // (folders added to the conversation that are gone since)
        o.dirs.retain(|d| std::path::Path::new(d).is_dir());
        (o.collection_id, o.file_id) = (collection_id, file_id);
        // a model kept with the conversation that's gone since: the defaults' (one asked for must be there)
        if body.get("endpoint").is_none() && !eps.iter().any(|e| e.id == o.endpoint) {
            o.endpoint = defaults["endpoint"].as_str().unwrap_or("main").to_string();
            o.model = defaults["model"].as_str().unwrap_or_default().to_string();
        }
        let (ep, model) = self.choose(&eps, &s, &o.endpoint, &o.model)?;
        o.endpoint = ep.id.clone();
        o.model = model;
        if !matches!(o.depth.as_str(), "deep" | "quick" | "collect") {
            o.depth = s.defaults.depth.clone();
        }
        if o.collect() && !o.recordings {
            return Err("building a collection needs the recordings as a source".into());
        }
        let d = &s.defaults;
        if o.steps == 0 {
            o.steps = default_steps(d, &ai, &o.depth);
        }
        o.steps = o.steps.clamp(1, settings::MAX_STEPS);
        if o.minutes == 0 {
            o.minutes = budgets(d, &ai, &o.depth).1;
        }
        o.minutes = o.minutes.clamp(1, 240);
        o.pages = o.pages.min(100);
        // (folders kept with the conversation that are gone from the settings since)
        o.folders.retain(|f| s.folders.iter().any(|x| x.id == *f));
        if (o.recordings || o.conversations)
            && let Err(e) = &catalogue
        {
            return Err(e.clone().into());
        }
        let mut history = Vec::new();
        let mut was = None;
        let mut about = None;
        let mut shown_files = Vec::new();
        if let Ok(cat) = &catalogue {
            if chat_id == 0 {
                chat_id = cat
                    .new_chat_for(
                        &o.question,
                        scope.as_ref().and_then(|x| x.media_id),
                        scope.as_ref().and_then(|x| x.collection_id),
                    )
                    // (asked anyway, the question and its answer would be gone afterwards)
                    .map_err(|e| {
                        format!("Fusion couldn’t keep this chat, so it didn’t ask yet: {e}. Ask again in a minute.")
                    })?;
                self.db.forget_versions(chat_id)?;
                // (another app's conversation, whose first questions weren't asked here: what it says was said)
                if let Some(e) = body["earlier"].as_array() {
                    history = research::carry(e, "");
                }
            } else {
                if let Some(n) = instead {
                    about = Some(cat.about_chat(chat_id)?);
                    was = Some(self.step_back(cat, chat_id, n as usize)?);
                }
                history = self.history_for(&ai, chat_id, None);
            }
            if chat_id > 0 {
                let (attached, shown) = self
                    .save_attachments(chat_id, body.get("attachments").unwrap_or(&Value::Null))?;
                o.attached = attached;
                shown_files = shown;
                // (asked again, it still has the files it was asked with)
                if shown_files.is_empty()
                    && let Some(q) = was.as_ref()
                {
                    (o.attached, shown_files) = self.files_of(chat_id, q);
                }
                let meta = json!({"deep": o.deep(), "collect": o.collect(), "model": o.model, "endpoint": o.endpoint,
                                  "attachments": shown_files,
                                  "sources": {"recordings": o.recordings, "web": o.web, "folders": o.folders, "dirs": o.dirs,
                                              "conversations": o.conversations, "search": o.search}});
                cat.put_message(chat_id, None, "user", &o.question, &meta)
                    .map_err(|e| {
                        format!("Fusion couldn’t keep your question, so it didn’t ask yet: {e}. Ask again in a minute.")
                    })?;
                if let Some(about) = about {
                    cat.about_kept(chat_id, about)?;
                }
            }
        }
        if chat_id == 0
            && body
                .get("attachments")
                .is_some_and(|a| a.as_array().is_some_and(|l| !l.is_empty()))
        {
            return Err(
                "attachments need a conversation: the recordings' catalogue isn't open".into(),
            );
        }
        o.chat_id = (chat_id > 0).then_some(chat_id);
        if chat_id > 0 {
            let _ = self.db.save_chat_settings(
                chat_id,
                &chats::pick(&serde_json::to_value(&o).unwrap_or(Value::Null)),
                now(),
            );
        }
        let id = format!("a{:x}{:04x}", (now() * 1000.0) as u64, fastrand::u16(..));
        let row = RunRow {
            id: id.clone(),
            chat_id,
            question: o.question.clone(),
            options: serde_json::to_value(&o).unwrap_or(Value::Null),
            status: "running".into(),
            created: now(),
            updated: now(),
            attempt: 1,
            ..RunRow::default()
        };
        self.db.insert(&row)?;
        self.spawn(id.clone(), o, State::default(), history);
        Ok(json!({"run": id, "job": id, "chat_id": chat_id, "attachments": shown_files}))
    }

    /// The files a question set aside was asked with: what its AI was told of them, and what the page shows.
    fn files_of(&self, chat: i64, q: &crate::recordings::Said) -> (String, Vec<Value>) {
        let meta: Value = serde_json::from_str(&q.meta).unwrap_or_default();
        let shown = meta["attachments"].as_array().cloned().unwrap_or_default();
        if shown.is_empty() {
            return (String::new(), shown);
        }
        let told = self
            .db
            .list(Some(chat), 200)
            .unwrap_or_default()
            .into_iter()
            .find(|r| {
                r.question == q.content
                    && r.options["attached"]
                        .as_str()
                        .is_some_and(|a| !a.is_empty())
            })
            .and_then(|r| r.options["attached"].as_str().map(str::to_string))
            .unwrap_or_default();
        (told, shown)
    }

    fn spawn(self: &Arc<Self>, id: String, o: Options, st: State, history: Vec<Value>) {
        let (tx, _) = broadcast::channel(2048);
        let live = Arc::new(Live {
            cancel: CancellationToken::new(),
            tx,
            seq: AtomicU64::new(self.db.last_seq(&id).unwrap_or(0)),
            steps: Mutex::new(Vec::new()),
            written: Mutex::default(),
        });
        lock(&self.live).insert(id.clone(), live.clone());
        let me = self.clone();
        tokio::spawn(async move {
            me.execute(&id, o, st, history, live).await;
            lock(&me.live).remove(&id);
        });
    }

    /// A fix's way back is kept with the conversation (its list of changes), not in the run's events.
    fn keep_change(&self, run: &str, ev: &mut Value) {
        let undo = match ev.as_object_mut().and_then(|o| o.remove("undo")) {
            Some(Value::Array(u)) => u,
            _ => Vec::new(),
        };
        let args = ev
            .as_object_mut()
            .and_then(|o| o.remove("args"))
            .unwrap_or(Value::Null);
        let Some(chat) = self.db.get(run).ok().flatten().map(|r| r.chat_id) else {
            return;
        };
        let tool = ev["name"].as_str().unwrap_or_default().to_string();
        if tool == "undo_fix" {
            // the AI put one of its own changes back: the list says so
            let same = |step: &Value| {
                step["tool"] == "undo_fix"
                    && ["batch", "merge"].iter().any(|k| {
                        !step["args"][k].is_null()
                            && crate::fixing::word(&step["args"][k])
                                == crate::fixing::word(&args[k])
                    })
            };
            for c in self.db.changes(chat).unwrap_or_default() {
                if c.undone.is_none() && c.undo.iter().any(same) {
                    let _ = self.db.change_undone(c.id, now());
                }
            }
            return;
        }
        if undo.is_empty() {
            return;
        }
        let (label, detail) =
            crate::fixing::said(&tool, &args, ev["text"].as_str().unwrap_or_default());
        let kept = self.db.add_change(&crate::store::Change {
            chat_id: chat,
            run_id: run.to_string(),
            at: now(),
            tool,
            label,
            detail,
            undo,
            ..Default::default()
        });
        if let Ok(n) = kept {
            ev["change"] = json!(format!("f{n}"));
        }
    }

    /// What a conversation's AI corrected in the archive, oldest first: `{id, at, label, detail, can_undo, undone}`.
    pub fn changes(&self, chat: i64) -> Result<Vec<Value>, String> {
        Ok(self
            .db
            .changes(chat)?
            .into_iter()
            .map(|c| {
                json!({"id": format!("f{}", c.id), "at": c.at, "tool": c.tool, "label": c.label,
                       "detail": c.detail, "can_undo": c.undone.is_none(), "undone": c.undone.is_some()})
            })
            .collect())
    }

    /// Puts one of them back.
    pub fn undo_change(&self, chat: i64, id: &str) -> Result<String, Refused> {
        let c = self
            .db
            .changes(chat)?
            .into_iter()
            .find(|c| format!("f{}", c.id) == id)
            .ok_or("this conversation has no such change")?;
        if c.undone.is_some() {
            return Err("that change was already undone".into());
        }
        let rec = self.catalogue(&self.ai()?)?;
        let said = crate::fixing::put_back(&rec, &c.undo)?;
        self.db.change_undone(c.id, now())?;
        Ok(said)
    }

    fn emit(&self, id: &str, live: &Live, mut ev: Value) {
        let seq = live.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let kind = ev
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if kind == "fix" {
            self.keep_change(id, &mut ev);
        }
        if kind != "text" {
            let _ = self.db.add_event(id, seq, now(), &ev);
        }
        if matches!(
            kind.as_str(),
            "tool" | "result" | "thinking" | "note" | "plan" | "phase" | "open" | "choose"
        ) {
            let trimmed: serde_json::Map<String, Value> = ev
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                if let Value::String(s) = v {
                                    json!(short(s, 1500))
                                } else {
                                    v.clone()
                                },
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut steps = lock(&live.steps);
            steps.push(Value::Object(trimmed));
            if steps.len() > 120 {
                let cut = steps.len() - 120;
                steps.drain(..cut);
            }
        }
        lock(&live.written).hear(seq, &ev);
        let _ = live.tx.send((seq, ev));
    }

    async fn execute(
        self: &Arc<Self>,
        id: &str,
        o: Options,
        mut st: State,
        history: Vec<Value>,
        live: Arc<Live>,
    ) {
        let emit = |ev: Value| self.emit(id, &live, ev);
        let outcome = self.research(id, &o, &mut st, history, &live, &emit).await;
        let (status, error) = match outcome {
            Ok(End::Done) => ("done", String::new()),
            Ok(End::Stopped) => ("cancelled", "stopped".to_string()),
            Ok(End::Failed(e) | End::OverBudget { message: e, .. }) | Err(e) => ("failed", e),
        };
        let ai = self.ai().ok();
        let catalogue = ai.as_ref().and_then(|a| self.catalogue(a).ok());
        let within: Option<Vec<i64>> = catalogue
            .as_ref()
            .and_then(|c| scope_for(c, o.collection_id, o.file_id).ok().flatten())
            .map(|x| x.ids);
        // every recording the answer cites, by name (a scoped conversation's own only)
        if let Some(cat) = &catalogue {
            let cite = regex::Regex::new(r"\[#(\d+)").ok();
            for c in cite
                .iter()
                .flat_map(|re| re.captures_iter(&st.answer).collect::<Vec<_>>())
            {
                if let Some(n) = c.get(1).and_then(|m| m.as_str().parse::<i64>().ok())
                    && within.as_ref().is_none_or(|ids| ids.contains(&n))
                    && !st.cited.recordings.iter().any(|(i, _)| *i == n)
                    && let Some(name) = cat.name_of(n)
                {
                    st.cited.recording(n, &name);
                }
            }
        }
        // and every other file it cites
        if let Some(cat) = &catalogue {
            for id in research::cited_things(&st.answer) {
                if let Some(name) = cat.thing_name(id) {
                    st.cited.thing(id, &name);
                }
            }
        }
        let used = |tag: char, n: u32| {
            st.answer.contains(&format!("[{tag}{n}]"))
                || st.answer.contains(&format!("{tag}{n},"))
                || st.answer.contains(&format!("{tag}{n} "))
        };
        let mut sources: Vec<Value> = st
            .cited
            .recordings
            .iter()
            .map(|(i, n)| json!({"kind": "recording", "id": i, "name": n}))
            .collect();
        sources.extend(
            st.cited
                .things
                .iter()
                .map(|(i, n)| json!({"kind": "document", "id": i, "name": n})),
        );
        sources.extend(st.cited.web.iter().filter(|w| w.read || used('W', w.n)).map(|w| json!({"kind": "web", "n": w.n, "url": w.url, "title": w.title, "read": w.read})));
        sources.extend(st.cited.files.iter().filter(|f| f.read || used('F', f.n)).map(|f| json!({"kind": "file", "n": f.n, "path": f.path, "lines": f.lines, "read": f.read})));
        sources.extend(st.cited.chats.iter().filter(|c| c.read || used('C', c.n)).map(|c| json!({"kind": "conversation", "n": c.n, "id": c.id, "title": c.title, "about": c.about, "media_id": c.media_id, "collection_id": c.collection_id, "read": c.read})));
        let mut report_id = Value::Null;
        if status == "done"
            && !st.report.is_empty()
            && let Some(cat) = &catalogue
        {
            let title = st
                .report
                .lines()
                .find_map(|l| l.strip_prefix("# "))
                .map(str::trim)
                .unwrap_or(&o.question)
                .chars()
                .take(120)
                .collect::<String>();
            if let Ok(rid) = cat.save_report(&title, &st.report, &o.question, &st.model, &json!({"question": o.question, "tool_calls": st.calls, "sources": sources, "deep": o.deep()})) {
                report_id = json!(rid);
            }
        }
        let mut collection = Value::Null;
        if status == "done"
            && o.collect()
            && let Some(cat) = &catalogue
        {
            if st.picked.is_empty() {
                st.answer.push_str(
                    "\n\nNothing was put in a collection: no recording was found that fits.",
                );
            } else {
                let name = if st.collection_name.is_empty() {
                    o.question.clone()
                } else {
                    st.collection_name.clone()
                };
                let description = if st.collection_description.is_empty() {
                    format!("Found by Ask: {}", o.question)
                } else {
                    st.collection_description.clone()
                };
                let ids: Vec<i64> = st.picked.iter().map(|p| p.id).collect();
                match cat.make_collection(&name, &description, &ids) {
                    Ok((cid, made)) => {
                        let n = ids.len();
                        st.answer.push_str(&format!(
                            "\n\nMade the collection [{}](/collections/{cid}) with {n} recording{}.",
                            made.replace(['[', ']'], ""),
                            if n == 1 { "" } else { "s" }
                        ));
                        collection = json!({"id": cid, "name": made, "count": n});
                    }
                    Err(e) => {
                        st.answer.push_str(&format!(
                            "\n\n(The collection couldn't be made: {}. Retry makes it from what was found.)",
                            short(&e, 300)
                        ));
                    }
                }
            }
        }
        let kind = match status {
            "done" if st.cut.is_empty() => "complete",
            "done" => "budget",
            "cancelled" => "stopped",
            _ => "failed",
        };
        let result = json!({
            "answer": st.answer, "sources": sources, "chat_id": o.chat_id, "tool_calls": st.calls, "pages": st.pages,
            "status": kind, "cut": st.cut, "model": st.model, "endpoint": st.endpoint, "fell_back": st.fell_back,
            "plan": st.plan, "report_id": report_id, "report": if report_id.is_null() { Value::Null } else { json!(st.report) },
            "tokens": st.tokens, "error": error, "found": st.notes.len(), "json_mode": st.json_mode,
            "collection": collection, "picked": st.picked.len(),
            "scope": {"collection_id": o.collection_id, "file_id": o.file_id},
        });
        let mut row = self.db.get(id).ok().flatten().unwrap_or_default();
        if let (Some(cat), Some(chat)) = (&catalogue, o.chat_id) {
            let content = if !st.answer.is_empty() {
                st.answer.clone()
            } else if status == "cancelled" {
                format!(
                    "(Stopped before an answer, after {} steps. Continue goes on from there.)",
                    st.calls
                )
            } else {
                format!(
                    "(This question couldn't be finished: {}. What was found is kept: Retry goes on from the last step.)",
                    short(&error, 300)
                )
            };
            let steps = lock(&live.steps).clone();
            let meta = json!({"run_id": id, "status": kind, "sources": result["sources"], "steps": steps, "tool_calls": st.calls,
                              "deep": o.deep(), "model": st.model, "report_id": report_id, "plan": st.plan, "error": error,
                              "collection": collection});
            // (something else may be writing for long: an answer that took a minute isn't dropped for that)
            for again in 0..6 {
                match cat.put_message(chat, row.message_id, "assistant", &content, &meta) {
                    Ok(mid) => {
                        row.message_id = Some(mid);
                        break;
                    }
                    Err(e) => fusion_reads::logs::warning(&format!(
                        "Ask: the answer couldn't be kept in its chat ({e}){}",
                        if again < 5 {
                            "; Fusion tries again"
                        } else {
                            ""
                        }
                    )),
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
        row.status = status.into();
        row.updated = now();
        row.finished = Some(now());
        row.result = result.clone();
        row.error = error.clone();
        let _ = self.db.update(&row);
        if !st.answer.is_empty() {
            emit(json!({"type": "answer", "text": st.answer}));
        }
        emit(json!({"type": "end", "status": status_view(status), "result": result}));
    }

    async fn research(
        self: &Arc<Self>,
        id: &str,
        o: &Options,
        st: &mut State,
        history: Vec<Value>,
        live: &Live,
        emit: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<End, String> {
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        let secrets = self.files.secrets_now();
        let eps = self.endpoints(&ai, &s, &secrets);
        let (mut ep, mut model) = self.choose(&eps, &s, &o.endpoint, &o.model)?;
        if !st.endpoint.is_empty()
            && let Some(e) = eps.iter().find(|e| e.id == st.endpoint)
        {
            ep = e.clone();
            model = st.model.clone();
        }
        let fallback = s
            .models
            .fallback
            .as_ref()
            .filter(|_| !st.fell_back)
            .and_then(|f| self.choose(&eps, &s, &f.endpoint, &f.model).ok())
            .filter(|(e, m)| !(e.id == ep.id && *m == model));
        // the recordings in reach (a collection's or a recording's conversation: those alone), and how they
        // may be searched: by words, by meaning (when something in reach is indexed), the graph (when it has
        // something in reach)
        let cat = if o.recordings
            || o.conversations
            || o.collection_id.is_some()
            || o.file_id.is_some()
        {
            Some(self.catalogue(&ai)?)
        } else {
            None
        };
        let scope = match &cat {
            Some(c) => scope_for(c, o.collection_id, o.file_id)?.map(Arc::new),
            None => None,
        };
        let ids = scope.as_ref().map(|x| x.ids.clone());
        let in_it = scope.as_ref().map(|x| x.files.clone()).unwrap_or_default();
        let recordings = if o.recordings { cat.clone() } else { None };
        let kinds = if o.recordings {
            o.search.clone()
        } else {
            SearchKinds {
                words: false,
                meaning: false,
                graph: false,
            }
        };
        let meaning = match &recordings {
            Some(c) if kinds.meaning => Meaning::from_env(&self.env)
                .ok()
                .filter(|m| {
                    m.coverage_with(c.store(), ids.as_deref(), &in_it)
                        .is_ok_and(|v| v.any())
                })
                .map(Arc::new),
            _ => None,
        };
        let graph = kinds.graph
            && recordings
                .as_ref()
                .is_some_and(|c| c.graph_size(ids.as_deref()).unwrap_or(0) > 0);
        let conversations = match &cat {
            Some(c) if o.conversations => Some(Conversations {
                rec: c.clone(),
                exclude: o.chat_id,
                collection: o.collection_id,
                media: o.file_id,
            }),
            _ => None,
        };
        let attachments = o
            .chat_id
            .map(|c| self.attachments_dir(c))
            .filter(|d| d.is_dir());
        let folders = Folders::new(&s.folders, &s.files, &ai.home)
            .only(&o.folders)
            .with_chat(&o.dirs, attachments.as_deref());
        let sources = Sources {
            recordings,
            kinds,
            meaning,
            graph,
            conversations,
            scope: scope.clone(),
            fixes: o.fixes,
            web: o.web.then(|| WebSources {
                settings: s.web.clone(),
                secrets: secrets.clone(),
                breakers: self.breakers.clone(),
                http: self.http.clone(),
            }),
            folders: (!folders.list.is_empty()).then(|| folders.clone()),
            sandbox: match (o.chat_id, self.has_sandbox()) {
                (Some(chat), true) => match self.shell_for(&o.sandbox_on) {
                    Err(e) => {
                        emit(json!({"type": "note", "text": format!("no shell: {e}")}));
                        None
                    }
                    Ok(exec) => {
                        // the folders the person added to this conversation, not Settings › Ask's
                        let mine: Vec<(String, std::path::PathBuf)> = folders
                            .list
                            .iter()
                            .filter(|(f, _)| f.id.starts_with("chat"))
                            .map(|(f, p)| (f.label.clone(), p.clone()))
                            .collect();
                        match crate::sandbox::Sandbox::new(
                            exec,
                            chat,
                            &mine,
                            attachments.as_deref(),
                            o.sandbox_write,
                            self.files
                                .home
                                .join("ask-chats")
                                .join(chat.to_string())
                                .join("sandbox"),
                            &ai.home,
                        ) {
                            Ok(sb) => Some(sb),
                            Err(e) => {
                                emit(json!({"type": "note", "text": format!("no sandbox: {e}")}));
                                None
                            }
                        }
                    }
                },
                _ => None,
            },
            only: None,
            assist: match self.assist() {
                Some(a) if o.assistant => Some(a),
                Some(a) if o.act => Some(Arc::new(crate::assist::InAsk(a))),
                _ => None,
            },
            chat: o.chat_id,
        };
        let client = self.client(&ai)?;
        let db = self.db.clone();
        let run_id = id.to_string();
        let save = move |state: &State| {
            if let Ok(v) = serde_json::to_value(state) {
                let _ = db.save_checkpoint(&run_id, &v, now());
            }
        };
        emit(
            json!({"type": "start", "question": o.question, "model": model, "endpoint": ep.label, "depth": o.depth,
                    "steps": o.steps, "minutes": o.minutes, "pages": o.pages,
                    "sources": {"recordings": o.recordings, "web": o.web, "folders": o.folders, "dirs": o.dirs,
                                "conversations": sources.conversations.is_some(),
                                "search": {"words": sources.recordings.is_some() && sources.kinds.words,
                                           "meaning": sources.meaning.is_some(), "graph": sources.graph},
                                "scope": scope.as_ref().map(|x| x.name.clone())}}),
        );
        let mut run = Run {
            client: &client,
            endpoint: ep,
            model,
            fallback,
            sources: &sources,
            options: o,
            history,
            continuing: o.continuing,
            attachments: o
                .chat_id
                .map(|c| self.attachment_list(c))
                .unwrap_or_default(),
            output_language: ai.output_language.clone(),
            cancel: live.cancel.clone(),
            emit,
            save: &save,
            limits: research::Limits::default(),
            // the assistant's own opening (ADR-129), or Ask's with how to act (ADR-154); the sources' parts follow
            instructions: sources.assist.as_ref().map(|a| a.instructions()),
            finish: None,
        };
        Ok(run.go(st).await)
    }

    pub fn stop(&self, id: &str) -> Result<Value, Refused> {
        match self.live(id) {
            Some(l) => {
                l.cancel.cancel();
                Ok(json!({"ok": true}))
            }
            None => Err("that question isn't running".into()),
        }
    }

    /// Go on from the checkpoint (Continue, Retry), with another model when one is given, and more
    /// steps, minutes or pages when given.
    pub async fn retry(self: &Arc<Self>, id: &str, body: &Value) -> Result<Value, Refused> {
        if self.live(id).is_some() {
            return Err("that question is still running".into());
        }
        let mut row = self.db.get(id)?.ok_or("no such question")?;
        if self.db.put_away(row.chat_id, id)? {
            return Err("that question is in another version: show it first, then go on".into());
        }
        let mut o: Options =
            serde_json::from_value(row.options.clone()).map_err(|e| e.to_string())?;
        let mut st: State = self
            .db
            .checkpoint(id)?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if st.phase == "done" && row.status == "done" {
            return Err("that question was answered: ask again to start afresh".into());
        }
        let ai = self.ai()?;
        let (s, _) = self.files.load();
        let eps = self.endpoints(&ai, &s, &self.files.secrets_now());
        let endpoint = body
            .get("endpoint")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !endpoint.is_empty() || !model.is_empty() {
            let (ep, m) = self.choose(
                &eps,
                &s,
                if endpoint.is_empty() {
                    &o.endpoint
                } else {
                    endpoint
                },
                model,
            )?;
            o.endpoint = ep.id.clone();
            o.model = m.clone();
            st.endpoint = ep.id;
            st.model = m;
            st.fell_back = false;
        }
        let more = |k: &str| body.get(k).and_then(Value::as_u64).map(|x| x as u32);
        if let Some(x) = more("steps") {
            o.steps = (st.calls + x).clamp(1, settings::MAX_STEPS);
        } else if st.calls >= o.steps && st.phase == "research" {
            o.steps = (st.calls + o.steps.max(4) / 2).min(settings::MAX_STEPS);
        }
        if let Some(x) = more("minutes") {
            o.minutes = x.clamp(1, 240);
        }
        if let Some(x) = more("pages") {
            o.pages = (st.pages + x).min(100);
        }
        if st.phase == "final" && st.answer.is_empty() {
            st.messages.retain(|m| {
                !m.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.starts_with("You have used "))
            });
        }
        let history = if st.phase.is_empty() {
            self.history_for(&ai, row.chat_id, Some(id))
        } else {
            Vec::new()
        };
        row.attempt += 1;
        row.status = "running".into();
        row.error = String::new();
        row.updated = now();
        row.finished = None;
        row.options = serde_json::to_value(&o).unwrap_or(Value::Null);
        self.db.update(&row)?;
        self.spawn(id.to_string(), o, st, history);
        Ok(json!({"run": id, "job": id, "chat_id": row.chat_id, "attempt": row.attempt}))
    }

    pub fn view(&self, id: &str) -> Option<Value> {
        let row = self.db.get(id).ok()??;
        let st: Option<State> = self
            .db
            .checkpoint(id)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok());
        let resumable = row.status != "running" && row.status != "done"
            || st
                .as_ref()
                .is_some_and(|s| s.phase != "done" && row.status != "running");
        Some(json!({
            "id": row.id, "kind": "ask", "title": short(&row.question, 80), "status": status_view(&row.status), "state": row.status,
            "error": row.error, "created": row.created, "finished": row.finished, "result": row.result, "attempt": row.attempt,
            "resumable": resumable, "options": row.options, "chat_id": row.chat_id,
            "progress": st.map(|s| json!({"phase": s.phase, "calls": s.calls, "pages": s.pages, "found": s.notes.len()})),
        }))
    }

    pub fn list(&self, chat_id: Option<i64>) -> Value {
        Value::Array(
            self.db
                .list(chat_id, 50)
                .unwrap_or_default()
                .iter()
                .filter_map(|r| self.view(&r.id))
                .collect(),
        )
    }

    /// The events so far (after `after`), and the live ones to come while it runs.
    pub fn subscribe(&self, id: &str, after: u64) -> Option<Feed> {
        self.db.get(id).ok()??;
        let rx = self.live(id).map(|l| l.tx.subscribe());
        let past = self.db.events_after(id, after).unwrap_or_default();
        Some((past, rx))
    }

    /// The answer as far as it's written while a question is worked on, and the last event that's in it.
    pub fn written(&self, id: &str) -> Option<(u64, String)> {
        self.live(id).map(|l| {
            let w = lock(&l.written).clone();
            (w.seq, w.text)
        })
    }

    /// Try one thing from the settings: a web backend, a model endpoint, a folder.
    pub async fn test(&self, body: &Value) -> Value {
        let (s, _) = self.files.load();
        let secrets = self.files.secrets_now();
        if let Some(b) = body.get("web").and_then(Value::as_str) {
            let mut one = s.web.clone();
            one.order = vec![b.to_string()];
            let searcher = Searcher {
                http: &self.http,
                settings: &one,
                secrets: &secrets,
                breakers: &Breakers::default(),
                model: None,
            };
            let why = searcher.unusable(b);
            if !why.is_empty() {
                return json!({"ok": false, "message": format!("{}: {why}", label(b))});
            }
            let cancel = CancellationToken::new();
            return match searcher
                .search("Fusion speech to text", &cancel, &|_| {})
                .await
            {
                Ok(f) if !f.hits.is_empty() => {
                    json!({"ok": true, "message": format!("{} answered: {} results", label(b), f.hits.len())})
                }
                Ok(f) => json!({"ok": false, "message": f.notes.join("; ")}),
                Err(e) => json!({"ok": false, "message": e}),
            };
        }
        if let Some(e) = body.get("endpoint").and_then(Value::as_str) {
            return match self.models(e, true).await {
                Ok(v) if v.get("problem").is_none() => {
                    json!({"ok": true, "message": format!("{} models", v["models"].as_array().map_or(0, Vec::len)), "models": v["models"]})
                }
                Ok(v) => json!({"ok": false, "message": v["problem"]}),
                Err(e) => json!({"ok": false, "message": e}),
            };
        }
        if let Some(p) = body.get("folder").and_then(Value::as_str) {
            let path = settings::expand_home(p);
            return match std::fs::canonicalize(&path) {
                Ok(real) if real.is_dir() => {
                    let n = ignore::WalkBuilder::new(&real)
                        .max_depth(Some(3))
                        .build()
                        .filter(|e| {
                            e.as_ref()
                                .is_ok_and(|e| e.file_type().is_some_and(|t| t.is_file()))
                        })
                        .take(10_000)
                        .count();
                    json!({"ok": true, "message": format!("{} ({}{} files near the top)", real.display(), n, if n >= 10_000 { "+" } else { "" })})
                }
                Ok(_) => json!({"ok": false, "message": "not a folder"}),
                Err(e) => json!({"ok": false, "message": e.to_string()}),
            };
        }
        json!({"ok": false, "message": "nothing to test"})
    }
}

/// Whether a run may do more than a question says it may: going on with it would give the question what it was
/// refused (a phone's only reads, whatever the conversation it's in was allowed).
fn allows_more(run: &Value, question: &Value) -> bool {
    ["fixes", "assistant", "act", "sandbox_write"]
        .iter()
        .any(|k| run[k] == true && question[k] == false)
        || ["dirs", "folders"].iter().any(|k| {
            let some = |v: &Value| v[k].as_array().is_some_and(|a| !a.is_empty());
            some(run) && question[k].is_array() && !some(question)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_on_never_gives_what_the_question_was_refused() {
        let phone = json!({"act": false, "fixes": false, "assistant": false, "sandbox_write": false, "dirs": [], "folders": []});
        for run in [
            json!({"act": true}),
            json!({"fixes": true}),
            json!({"assistant": true}),
            json!({"sandbox_write": true}),
            json!({"dirs": ["/home/me/letters"]}),
            json!({"folders": ["letters"]}),
        ] {
            assert!(allows_more(&run, &phone), "{run}");
            assert!(!allows_more(&run, &json!({})), "{run}");
            assert!(!allows_more(&run, &run), "{run}");
        }
        assert!(!allows_more(&json!({"act": false, "dirs": []}), &phone));
    }

    #[test]
    fn whoever_comes_late_has_the_answer_so_far() {
        let mut w = Written::default();
        for (n, ev) in [
            (3, json!({"type": "tool", "text": "not part of it"})),
            (4, json!({"type": "text", "text": "Let me"})),
            (5, json!({"type": "restart"})),
            (6, json!({"type": "text", "text": "It came "})),
            (7, json!({"type": "text", "text": "up"})),
        ] {
            w.hear(n, &ev);
        }
        assert_eq!((w.seq, w.text.as_str()), (7, "It came up"));
        w.hear(8, &json!({"type": "answer", "text": "It came up in May."}));
        assert_eq!((w.seq, w.text.as_str()), (8, "It came up in May."));
    }
}
