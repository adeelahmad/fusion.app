//! Unit 4: the API's own routes (pytts/web/server.py and the *_api.py modules) over unit 3's
//! modules. A request is read as aiohttp gives it to the handlers (match_info, request.query, the
//! JSON body); a reply is what `ok()` / `fail()` / a `web.Response` sends; an error is the exception
//! the guard middleware turns into a status (KeyError/LookupError 404, ValueError 400, ...).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fusion_catalogue::Store;
use fusion_config::{Env, PyError, Result, Settings};
use pycompat::{Dict, Py};

use crate::activity::{self as act, Entry};
use crate::db::{self, at, set};
use crate::py::{dict, int, s};
use crate::{catalog as C, detail as D};

/// A request as the handlers read it.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    /// The path's parameters (`match_info`), percent-decoded.
    pub params: HashMap<String, String>,
    /// `request.query`: decoded pairs, in order (a name may repeat).
    pub query: Vec<(String, String)>,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub scheme: String,
}

impl Request {
    /// `request.query.get(k)`: the first value.
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }

    /// `request.query.get(k, "")`, given and not empty.
    pub fn q_given(&self, k: &str) -> Option<&str> {
        self.q(k).filter(|v| !v.is_empty())
    }

    pub fn header(&self, k: &str) -> Option<&str> {
        let k = k.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.as_str())
    }

    /// `request.match_info[k]`.
    pub fn param(&self, k: &str) -> &str {
        self.params.get(k).map_or("", String::as_str)
    }

    /// `int(request.match_info[k])`.
    pub fn int_param(&self, k: &str) -> Result<i64> {
        to_int(self.param(k))
    }

    /// `int(request.query.get(k, default))`.
    pub fn int_query(&self, k: &str, default: i64) -> Result<i64> {
        match self.q(k) {
            Some(v) => to_int(v),
            None => Ok(default),
        }
    }

    /// `server.body(request)`: the JSON object sent.
    pub fn json(&self) -> Result<Dict> {
        let text = std::str::from_utf8(&self.body).map_err(|_| expected_body())?;
        match pycompat::json_loads(text) {
            Ok(Py::Dict(d)) => Ok(d),
            Ok(_) => Err(db::value_error("expected a JSON object")),
            Err(_) => Err(expected_body()),
        }
    }

    /// `request.host`.
    pub fn host(&self) -> String {
        self.header("host").unwrap_or_default().to_string()
    }
}

fn expected_body() -> PyError {
    db::value_error("expected a JSON body")
}

/// `int(text)`: Python's rules (spaces around, Unicode digits, underscores) and its message.
pub fn to_int(text: &str) -> Result<i64> {
    crate::py::py_int(&s(text)).map_err(|e| {
        let m = e
            .split_once(": ")
            .map_or(e.as_str(), |(_, m)| m)
            .to_string();
        PyError::new("ValueError", m)
    })
}

/// What a handler sends.
#[derive(Debug, Clone)]
pub enum Reply {
    /// `ok(data, status)`: JSON as the server writes it.
    Json { status: u16, body: Py },
    /// Any other answer: its status, headers and bytes.
    Raw {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// `web.FileResponse(path, headers=...)`: the server sends the file as aiohttp does
    /// (`fileresponse::plan`: ranges, conditional requests, its type).
    File {
        path: std::path::PathBuf,
        headers: Vec<(String, String)>,
    },
    /// An upstream answer streamed through (aiohttp's ClientSession in `stream_remote`): the
    /// request's `forward` headers sent, the upstream's status and its `keep` headers back, then
    /// `headers`.
    Proxy {
        url: String,
        forward: Vec<(String, String)>,
        keep: Vec<String>,
        headers: Vec<(String, String)>,
    },
    /// A program's output streamed as the body (rclone cat).
    Command {
        argv: Vec<String>,
        /// Variables for the program (rclone's config password).
        env: Vec<(String, String)>,
        headers: Vec<(String, String)>,
    },
    /// Not this unit's: the request goes to the original as it came (during the transition, where
    /// aiohttp's routes take a path the front door's wired route would catch).
    Original,
    /// A body sent as it comes (server-sent events): the chunks a thread writes, until it stops.
    Stream {
        headers: Vec<(String, String)>,
        rx: Arc<Mutex<Option<std::sync::mpsc::Receiver<Vec<u8>>>>>,
    },
}

impl Reply {
    pub fn ok(body: Py) -> Reply {
        Reply::Json { status: 200, body }
    }

    /// `ok()`: `{"ok": true}`.
    pub fn done() -> Reply {
        Reply::ok(dict([("ok", Py::Bool(true))]))
    }

    pub fn status(&self) -> u16 {
        match self {
            Reply::Json { status, .. } | Reply::Raw { status, .. } => *status,
            Reply::File { .. }
            | Reply::Proxy { .. }
            | Reply::Command { .. }
            | Reply::Original
            | Reply::Stream { .. } => 200,
        }
    }

    pub fn content_type(&self) -> String {
        match self {
            Reply::Json { .. } | Reply::Original => "application/json; charset=utf-8".into(),
            Reply::Raw { headers, .. }
            | Reply::File { headers, .. }
            | Reply::Proxy { headers, .. }
            | Reply::Command { headers, .. }
            | Reply::Stream { headers, .. } => headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| "application/octet-stream".into()),
        }
    }

    /// The body's bytes (JSON as `json.dumps(o, ensure_ascii=False, default=str)`).
    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Reply::Json { body, .. } => db::dumps_u(body).into_bytes(),
            Reply::Raw { body, .. } => body.clone(),
            Reply::File { path, .. } => std::fs::read(path).unwrap_or_default(),
            Reply::Proxy { .. }
            | Reply::Command { .. }
            | Reply::Original
            | Reply::Stream { .. } => Vec::new(),
        }
    }

    /// The headers past the content type.
    pub fn headers(&self) -> Vec<(String, String)> {
        match self {
            Reply::Json { .. } | Reply::Original => Vec::new(),
            Reply::Raw { headers, .. }
            | Reply::File { headers, .. }
            | Reply::Proxy { headers, .. }
            | Reply::Command { headers, .. }
            | Reply::Stream { headers, .. } => headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
                .cloned()
                .collect(),
        }
    }
}

/// `fail(message, status)`.
pub fn fail(message: &str, status: u16) -> Reply {
    Reply::Json {
        status,
        body: dict([("error", s(message))]),
    }
}

/// The guard middleware's answer to an exception a handler raised.
pub fn failure(e: &PyError, db_path: &str) -> Reply {
    let kind = e.kind;
    // the original's str(e).strip("'\""): a KeyError's repr loses its quotes; a message that only ends in a quote
    // (no dataset 'x') keeps it (none of the original's messages starts or ends with one otherwise)
    let quotes = |m: &str| {
        let q = |c: char| c == '\'' || c == '"';
        if m.starts_with(q) && m.ends_with(q) {
            m.trim_matches(q).to_string()
        } else {
            m.to_string()
        }
    };
    match kind {
        "KeyError" => fail(&quotes(&pycompat::str_repr(&e.message)), 404),
        "LookupError" | "IndexError" => fail(&quotes(&e.message), 404),
        "ToolMissing" | "pytts.audio.ToolMissing" => fail(&e.message, 503),
        "PermissionError" => fail(&e.message, 403),
        "StorageFull" => fail(&e.message, 507),
        "ValueError"
        | "pytts.rules.RuleError"
        | "json.decoder.JSONDecodeError"
        | "UnicodeDecodeError"
        | "UnicodeEncodeError" => fail(&e.message, 400),
        _ => {
            if fusion_catalogue::store::is_busy(&e.message) {
                return fail(
                    &format!(
                        "The catalogue is busy: another process using it (a transcription run, a Fusion command, \
                         or the other Fusion server) held it for over {:.0} s. Try again in a moment (System > Logs \
                         > api.log says more).",
                        fusion_catalogue::store::busy_ms() as f64 / 1000.0
                    ),
                    503,
                );
            }
            if fusion_catalogue::dbcare::is_corrupt(e) && !db_path.is_empty() {
                fusion_catalogue::dbcare::heal_soon(db_path);
                return fail(&fusion_catalogue::dbcare::explain(db_path), 500);
            }
            let name = kind.rsplit('.').next().unwrap_or(kind);
            fail(
                &format!(
                    "{name}: {} (the details are in System > Logs > api.log)",
                    e.message
                ),
                500,
            )
        }
    }
}

/// The guard middleware's log line for a request: its time at debug, and what an exception says
/// at the level the original gives it (`path_qs`: the path with its query).
pub fn log_outcome(method: &str, path: &str, path_qs: &str, outcome: &Result<u16>, ms: f64) {
    use crate::logs as L;
    match outcome {
        Ok(status) => {
            if L::debug_on() && !path.starts_with("/api/events") && !path.starts_with("/api/jobs/")
            {
                L::debug(&format!(
                    "{method} {} {status} {ms:.0} ms",
                    L::masked(path_qs)
                ));
            }
        }
        Err(e) => {
            let text = if e.kind == "KeyError" {
                pycompat::str_repr(&e.message)
            } else {
                e.message.clone()
            };
            match e.kind {
                "KeyError" | "LookupError" | "IndexError" => {
                    L::debug(&format!("{method} {path} 404: {text}"));
                }
                "ToolMissing" | "pytts.audio.ToolMissing" => {
                    L::warning(&format!("{method} {}: {text}", L::masked(path_qs)));
                }
                "PermissionError" => {}
                "ValueError"
                | "pytts.rules.RuleError"
                | "json.decoder.JSONDecodeError"
                | "UnicodeDecodeError"
                | "UnicodeEncodeError" => L::info(&format!("{method} {path} 400: {text}")),
                kind => {
                    if fusion_catalogue::store::is_busy(&e.message) {
                        L::warning(&format!(
                            "{method} {}: the catalogue was busy - another process held it for over {:.0} s",
                            L::masked(path_qs),
                            fusion_catalogue::store::busy_ms() as f64 / 1000.0
                        ));
                    } else {
                        let name = kind.rsplit('.').next().unwrap_or(kind);
                        L::error(&format!(
                            "{method} {} failed: {name}: {text}",
                            L::masked(path_qs)
                        ));
                    }
                }
            }
        }
    }
}

/// Recordings the browser plays as they are.
pub const DIRECT: [&str; 13] = [
    "mp3", "m4a", "m4b", "aac", "mp4", "m4v", "mov", "wav", "flac", "webm", "ogg", "oga", "opus",
];

/// `_safe(name)`: letters, digits and ` ._-()`, the rest `_`; 120 at most.
pub fn safe_name(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| {
            if pycompat::is_alnum(c) || " ._-()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    if out.is_empty() { "file".into() } else { out }
}

/// The settings the original's server holds: loaded as it starts, and again when its files change
/// (Settings saves them there).
struct Loaded {
    stamp: Vec<Option<SystemTime>>,
    settings: Arc<Settings>,
}

/// What every handler can reach: the catalogue (opened beside the running original) and the
/// settings.
pub struct Api {
    pub env: Env,
    pub paths: fusion_config::Paths,
    /// `pytts api --config`: a file read after config.yml.
    config: Option<String>,
    /// `pytts api --db`.
    db: Option<String>,
    store: Mutex<Option<Arc<Store>>>,
    loaded: Mutex<Option<Loaded>>,
    /// The event bus (`/api/events`): what the front door sends the open streams.
    bus: Mutex<Option<Bus>>,
}

/// Where published events go (the text after `data: `).
pub type Bus = Box<dyn Fn(String) + Send + Sync>;

/// Something in this process that sees each published event as it is published (Fusion's flow runner wakes on the
/// watcher's events). It must be quick: it runs on the publisher's thread.
pub type Observer = Box<dyn Fn(&Py) + Send + Sync>;

static OBSERVERS: std::sync::RwLock<Vec<Observer>> = std::sync::RwLock::new(Vec::new());

/// Every event `publish` sends, also to `f` (the bus and its streams are unchanged).
pub fn add_observer(f: Observer) {
    OBSERVERS.write().unwrap_or_else(|e| e.into_inner()).push(f);
}

fn mtime(p: &str) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Api {
    pub fn new(env: Env, config: Option<String>, db: Option<String>) -> Api {
        let paths = fusion_config::Paths::from_env(&env);
        Api {
            env,
            paths,
            config,
            db,
            store: Mutex::new(None),
            loaded: Mutex::new(None),
            bus: Mutex::new(None),
        }
    }

    /// Where `publish` sends events.
    pub fn set_bus(&self, bus: Bus) {
        *self.bus.lock().unwrap_or_else(|e| e.into_inner()) = Some(bus);
    }

    /// `bus.publish(ev)`: to every open event stream; then to the observers in this process ([`add_observer`]).
    pub fn publish(&self, ev: &Py) {
        if let Some(bus) = self.bus.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            bus(db::dumps_u(ev));
        }
        for watch in OBSERVERS.read().unwrap_or_else(|e| e.into_inner()).iter() {
            watch(ev);
        }
    }

    fn stamps(&self) -> Vec<Option<SystemTime>> {
        let mut out = vec![
            mtime(&self.paths.config_file().to_string()),
            mtime(&self.paths.secrets_file().to_string()),
            // secrets kept in the OS's store change this note on each write (fusion_config::vault)
            mtime(
                &self
                    .paths
                    .home
                    .join(fusion_config::vault::MARKER)
                    .to_string(),
            ),
            // and settings kept in the plist or the registry touch theirs (fusion_config::prefs)
            mtime(
                &self
                    .paths
                    .home
                    .join(fusion_config::prefs::MARKER)
                    .to_string(),
            ),
        ];
        if let Some(c) = &self.config {
            out.push(mtime(c));
        }
        out
    }

    /// `pytts api --config`: a file read after config.yml.
    pub fn config_path(&self) -> Option<&str> {
        self.config.as_deref()
    }

    /// The settings now.
    pub fn cfg(&self) -> Result<Arc<Settings>> {
        let stamp = self.stamps();
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = loaded.as_ref()
            && l.stamp == stamp
        {
            return Ok(l.settings.clone());
        }
        let mut flags = Dict::new();
        flags.insert(s("db"), self.db.clone().map_or(Py::None, Py::Str));
        let (settings, _notes) = fusion_config::settings::load(
            &Py::Dict(flags),
            self.config.as_deref(),
            &self.paths,
            &self.env,
        )?;
        // the stop words follow the settings (graph_api's start and reload), and so do the logs
        crate::stopwords::configure(&settings);
        crate::logs::setup(
            "api",
            &crate::logs::folder_for(
                &crate::py::str_or_empty(settings.get("log_dir")),
                &self.paths.home.to_string(),
                &self.env,
            ),
            crate::logs::wanted_level(
                &self.env,
                &crate::py::str_or_empty(settings.get("log_level")),
            ),
        );
        let settings = Arc::new(settings);
        *loaded = Some(Loaded {
            stamp,
            settings: settings.clone(),
        });
        Ok(settings)
    }

    /// The catalogue's file.
    pub fn db_path(&self) -> String {
        self.cfg().map(|c| c.get("db").to_str()).unwrap_or_default()
    }

    /// The catalogue, opened the first time it's needed.
    /// `settings.CACHE_DIR`: PYTTS_CACHE, else the home's cache folder.
    pub fn cache_dir(&self) -> PathBuf {
        let dir = match self.env.non_empty("PYTTS_CACHE") {
            Some(c) => c.to_string(),
            None => self.paths.home.join("cache").to_string(),
        };
        PathBuf::from(fusion_config::path::expanduser(&dir, &self.env))
    }

    pub fn store(&self) -> Result<Arc<Store>> {
        let mut guard = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = guard.as_ref() {
            return Ok(st.clone());
        }
        let db = self.db_path();
        let st = Arc::new(Store::new(&db)?.open()?);
        *guard = Some(st.clone());
        Ok(st)
    }

    fn activity_on(&self) -> bool {
        self.cfg()
            .map(|c| c.get("activity").truthy())
            .unwrap_or(true)
    }

    /// `archive.log(action, ...)`.
    pub fn log(&self, st: &Arc<Store>, e: Entry) {
        act::log(st, e, self.activity_on());
    }

    /// `base(request)`: iiif_base, else where the request came in.
    pub fn base(&self, req: &Request) -> Result<String> {
        let cfg = self.cfg()?;
        let b = cfg.get("iiif_base");
        if b.truthy() {
            return Ok(b.to_str().trim_end_matches('/').to_string());
        }
        Ok(origin(req))
    }
}

/// `{X-Forwarded-Proto or scheme}://{X-Forwarded-Host or host}`.
pub fn origin(req: &Request) -> String {
    let proto = req
        .header("x-forwarded-proto")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || {
                if req.scheme.is_empty() {
                    "http".to_string()
                } else {
                    req.scheme.clone()
                }
            },
            str::to_string,
        );
    let host = req
        .header("x-forwarded-host")
        .filter(|v| !v.is_empty())
        .map_or_else(|| req.host(), str::to_string);
    format!("{proto}://{host}")
}

/// `peer_uri(cfg, path)`: a recording kept on another node, as remote:path on the rclone remote
/// that reaches that node's files.
pub fn peer_uri(cfg: &Settings, path: &str) -> Option<String> {
    if !path.starts_with("node:") || path.matches(':').count() < 2 {
        return None;
    }
    let mut parts = path.splitn(3, ':');
    let (_, node, there) = (parts.next()?, parts.next()?, parts.next()?);
    let head = |t: &str| t.chars().take(7).collect::<String>();
    if let Py::List(peers) = cfg.get("peer_remotes") {
        for p in peers {
            let remote = crate::py::get_or_none(p, "remote");
            let pn = crate::py::get_or_none(p, "node");
            let pn = if pn.truthy() {
                pn.to_str()
            } else {
                String::new()
            };
            if remote.truthy() && head(&pn) == head(node) {
                return Some(format!(
                    "{}:{}",
                    remote.to_str(),
                    there.trim_start_matches('/')
                ));
            }
        }
    }
    None
}

/// Voices and speakers: renames, merges, naming (server.py's voice routes).
pub const VOICE_ROUTES: [&str; 9] = [
    "POST /api/voices/regroup",
    "POST /api/voices/{name}/rename",
    "POST /api/people/merge",
    "GET /api/voices/{name}/merges",
    "GET /api/merges",
    "POST /api/merges/{id}/undo",
    "DELETE /api/voices/{name}",
    "POST /api/speakers/name",
    "POST /api/speakers/unname",
];

/// `refresh_files`: names changed, so the dialog/json files of the recordings involved are written
/// again.
fn refresh_files(st: &Store, voice: Option<&str>, speakers: &[i64], ids: &[i64]) -> Result<()> {
    let mut media: Vec<i64> = Vec::new();
    let add = |m: i64, media: &mut Vec<i64>| {
        if !media.contains(&m) {
            media.push(m);
        }
    };
    for &m in ids {
        add(m, &mut media);
    }
    if let Some(v) = voice.filter(|v| !v.is_empty()) {
        for r in C::speakers_list(st, Some(v), false, None, 500)? {
            if let Some(m) = crate::db::i(at(&r, "media_id")) {
                add(m, &mut media);
            }
        }
    }
    for &sid in speakers {
        if let Some(sp) = st.speaker_by_id(&int(sid))?
            && let Some(m) = crate::db::i(at(&sp, "media_id"))
        {
            add(m, &mut media);
        }
    }
    media.sort_unstable();
    for m in media.into_iter().take(500) {
        C::write_sidecars(st, m)?;
    }
    Ok(())
}

fn ids_in(d: &Dict) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for x in crate::py::iter_or_empty(d.get_str("ids"))? {
        out.push(crate::py::py_int(&x).map_err(|e| PyError::new("ValueError", strip_kind(&e)))?);
    }
    Ok(out)
}

fn voices(api: &Api, st: &Arc<Store>, route: &str, req: &Request) -> Option<Result<Reply>> {
    let r = match route {
        "POST /api/voices/regroup" => (|| {
            let cfg = api.cfg()?;
            let sim = crate::py::number(cfg.get("group_sim")).unwrap_or(0.70);
            Ok(Reply::ok(Py::Dict(
                st.group_speakers(None, sim, 8.0, true)?,
            )))
        })(),
        "POST /api/voices/{name}/rename" => (|| {
            let data = req.json()?;
            let new = pycompat::strip(&match data.get_str("to") {
                Some(v) => v.to_str(),
                None => String::new(),
            })
            .to_string();
            if new.is_empty() {
                return Err(db::value_error("a name is needed"));
            }
            *st.last_merge.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let res = st.rename_voice(req.param("name"), &new)?;
            refresh_files(st, Some(&new), &[], &[])?;
            let merge = if res == "merged" {
                let id = *st.last_merge.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(id) = id {
                    // their graph entity, names and mentions join the kept person's (ADR-093)
                    crate::people_merge::join_graph(st, id, &new)?;
                }
                id.map_or(Py::None, int)
            } else {
                Py::None
            };
            Ok(Reply::ok(dict([("result", s(res)), ("merge", merge)])))
        })(),
        "GET /api/voices/{name}/merges" | "GET /api/merges" => (|| {
            let name = req.params.get("name").map_or(Py::None, |n| s(n.clone()));
            let rows = st.merges(&name, req.q("all") == Some("1"))?;
            Ok(Reply::ok(dicts(rows)))
        })(),
        "POST /api/merges/{id}/undo" => (|| {
            let data = req.json()?;
            let id = req.int_param("id")?;
            let name = pycompat::strip(&crate::py::str_or_empty(at(&data, "name"))).to_string();
            let name = if name.is_empty() { Py::None } else { s(name) };
            crate::people_merge::unjoin_graph(st, id)?;
            let res = st.unmerge(&int(id), &name)?;
            let ids: Vec<i64> = match at(&res, "media_ids") {
                Py::List(l) => l.iter().filter_map(crate::db::i).collect(),
                _ => Vec::new(),
            };
            refresh_files(st, None, &[], &ids)?;
            api.log(
                st,
                Entry::new("name").detail(dict([
                    ("unmerged", at(&res, "name").clone()),
                    ("from", at(&res, "into").clone()),
                    ("speakers", at(&res, "speakers").clone()),
                ])),
            );
            Ok(Reply::ok(Py::Dict(res)))
        })(),
        "POST /api/people/merge" => (|| {
            let data = req.json()?;
            let into = pycompat::strip(&crate::py::str_or_empty(at(&data, "into"))).to_string();
            let names: Vec<String> = match at(&data, "names") {
                Py::List(l) => l
                    .iter()
                    .map(|n| pycompat::strip(&n.to_str()).to_string())
                    .filter(|n| !n.is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            if into.is_empty() || names.iter().all(|n| *n == into) {
                return Err(db::value_error(
                    "a person to keep and at least one other to merge into them are needed",
                ));
            }
            let (merges, ids) = crate::people_merge::merge(st, &into, &names)?;
            refresh_files(st, Some(&into), &[], &[])?;
            api.log(
                st,
                Entry::new("name").detail(dict([
                    (
                        "merged",
                        Py::List(
                            names
                                .iter()
                                .filter(|n| **n != into)
                                .map(|n| s(n.clone()))
                                .collect(),
                        ),
                    ),
                    ("into", s(into.clone())),
                ])),
            );
            Ok(Reply::ok(dict([
                ("into", s(into)),
                ("merges", Py::List(merges)),
                ("count", int(ids.len() as i64)),
            ])))
        })(),
        "DELETE /api/voices/{name}" => (|| {
            let name = req.param("name").to_string();
            let files: Vec<i64> = C::speakers_list(st, Some(&name), false, None, 500)?
                .iter()
                .filter_map(|r| crate::db::i(at(r, "media_id")))
                .collect();
            let n = st.delete_voice(&name)?;
            refresh_files(st, None, &[], &files)?;
            Ok(Reply::ok(dict([("speakers", n)])))
        })(),
        "POST /api/speakers/name" => (|| {
            let data = req.json()?;
            let ids = ids_in(&data)?;
            let name = pycompat::strip(&match data.get_str("name") {
                Some(v) => v.to_str(),
                None => String::new(),
            })
            .to_string();
            if ids.is_empty() || name.is_empty() {
                return Err(db::value_error("speaker ids and a name are needed"));
            }
            st.name_speakers(&name, &ids)?;
            refresh_files(st, None, &ids, &[])?;
            api.log(
                st,
                Entry::new("name").detail(dict([
                    ("name", s(name)),
                    ("speakers", int(ids.len() as i64)),
                ])),
            );
            Ok(Reply::done())
        })(),
        "POST /api/speakers/unname" => (|| {
            let data = req.json()?;
            let ids = ids_in(&data)?;
            let n = st.unname_speakers(&ids)?;
            refresh_files(st, None, &ids, &[])?;
            Ok(Reply::ok(dict([("speakers", int(n))])))
        })(),
        _ => return None,
    };
    Some(r)
}

/// The routes this unit answers, as the front door wires them.
pub const ROUTES: [&str; 27] = [
    "GET /api/search",
    "GET /api/files/{id}",
    "PATCH /api/files/{id}/segments/{idx}",
    "DELETE /api/files/{id}/segments/{idx}",
    "POST /api/files/{id}/undo",
    "GET /api/dashboard",
    "GET /api/voices",
    "GET /api/speakers",
    "GET /api/speakers/{id}/similar",
    "GET /api/docs",
    "GET /api/docs/{id}",
    "DELETE /api/docs/{id}",
    "GET /api/docs/{id}/download",
    "GET /api/chats",
    "GET /api/chats/{id}",
    "GET /api/files/{id}/chapters",
    "PUT /api/files/{id}/chapters",
    "DELETE /api/files/{id}/chapters",
    "GET /api/files/{id}/speakers/matches",
    "GET /api/files/{id}/similar",
    "GET /api/files/{id}/description",
    "PATCH /api/files/{id}/description",
    "GET /api/activity",
    "GET /api/files/{id}/activity",
    "POST /api/activity",
    "DELETE /api/activity",
    "GET /api/analytics",
];

static SHARED: std::sync::OnceLock<Arc<Api>> = std::sync::OnceLock::new();

/// The one `Api` of this process: the front door's routes and its services (the notifications' look)
/// share it, and so its event bus and its caches.
pub fn shared(env: Env, config: Option<String>, db: Option<String>) -> Arc<Api> {
    Arc::clone(SHARED.get_or_init(|| Arc::new(Api::new(env, config, db))))
}

/// Answers one route.
/// A handler of a crate built on this one (fusion-stores' backups), tried after this crate's own.
pub type Extra = fn(&Arc<Api>, &str, &Request) -> Option<Result<Reply>>;

static EXTRA: std::sync::RwLock<Vec<Extra>> = std::sync::RwLock::new(Vec::new());

/// Routes answered by another crate (the front door adds them as it starts).
pub fn add_handler(f: Extra) {
    EXTRA.write().unwrap_or_else(|e| e.into_inner()).push(f);
}

pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    // first: a crate built on this one answers the routes it takes (some of them this crate's own, which
    // it would hand to the original)
    let extra: Vec<Extra> = EXTRA.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(r) = extra.iter().find_map(|f| f(api, route, req)) {
        return r;
    }
    let st = api.store()?;
    if let Some(r) = crate::archive_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::meta_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::files_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::storage_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::system_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::graph_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::find_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::ai_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::library_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::watch_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::notify_api::handle(api, route, req) {
        return r;
    }
    if let Some(r) = crate::jobs_api::handle(api, route, req) {
        return r;
    }
    if let Some(r) = crate::dedup_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::homes_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::todos_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::links_api::handle(api, &st, route, req) {
        return r;
    }
    if let Some(r) = crate::day_api::handle(&st, route, req) {
        return r;
    }
    if let Some(r) = crate::cheap::handle(api, route, req) {
        return r;
    }
    if let Some(r) = voices(api, &st, route, req) {
        return r;
    }
    match route {
        "GET /api/search" => search(api, &st, req),
        "GET /api/files/{id}" => file(api, &st, req),
        "PATCH /api/files/{id}/segments/{idx}" => edit(api, &st, req),
        "DELETE /api/files/{id}/segments/{idx}" => {
            let mid = req.int_param("id")?;
            C::delete_segment(&st, mid, req.int_param("idx")?)?;
            api.log(
                &st,
                Entry::new("edit")
                    .media(mid)
                    .detail(dict([("deleted", Py::Bool(true))])),
            );
            Ok(Reply::done())
        }
        "POST /api/files/{id}/undo" => {
            let e = C::undo_edit(&st, req.int_param("id")?)?;
            Ok(Reply::ok(dict([("undone", e)])))
        }
        "GET /api/dashboard" => Ok(Reply::ok(C::dashboard(&st)?)),
        "GET /api/voices" => Ok(Reply::ok(C::voices_overview(&st)?)),
        "GET /api/speakers" => speakers(&st, req),
        "GET /api/speakers/{id}/similar" => Ok(Reply::ok(Py::List(C::similar_speakers(
            &st,
            Some(req.int_param("id")?),
            None,
            30,
        )?))),
        "GET /api/docs" => {
            let file = opt_int_query(req, "file")?;
            let collection = opt_int_query(req, "collection")?;
            let rows = C::docs(
                &st,
                file,
                req.q_given("kind"),
                100,
                collection,
                req.q_given("voice"),
            )?;
            Ok(Reply::ok(dicts(rows)))
        }
        "GET /api/docs/{id}" => match C::doc(&st, req.int_param("id")?)? {
            Some(d) => Ok(Reply::ok(Py::Dict(d))),
            None => Err(db::key_error("no such document")),
        },
        "DELETE /api/docs/{id}" => {
            C::delete_doc(&st, req.int_param("id")?)?;
            Ok(Reply::done())
        }
        "GET /api/docs/{id}/download" => download_doc(&st, req),
        "GET /api/chats" => {
            let file = opt_int_query(req, "file")?;
            let collection = opt_int_query(req, "collection")?;
            Ok(Reply::ok(dicts(C::chats(&st, file, 50, collection)?)))
        }
        "GET /api/chats/{id}" => {
            let cid = req.int_param("id")?;
            let Some(mut head) = db::one(&st, "SELECT * FROM chats WHERE id = ?", &[int(cid)])?
            else {
                return Err(db::key_error("no such chat"));
            };
            set(&mut head, "messages", dicts(C::chat_messages(&st, cid)?));
            Ok(Reply::ok(Py::Dict(head)))
        }
        "GET /api/files/{id}/chapters" => Ok(Reply::ok(D::chapters(&st, req.int_param("id")?)?)),
        "PUT /api/files/{id}/chapters" => {
            let mid = req.int_param("id")?;
            let d = req.json()?;
            let items = match d.get_str("items") {
                Some(v) if v.truthy() => v.clone(),
                _ => Py::List(Vec::new()),
            };
            let out = D::save_chapters(&st, mid, &items)?;
            let n = match crate::py::get(&out, "items") {
                Some(Py::List(l)) => l.len(),
                Some(Py::Dict(d)) => d.len(),
                _ => 0,
            };
            api.log(
                &st,
                Entry::new("edit")
                    .media(mid)
                    .detail(dict([("chapters", int(n as i64))])),
            );
            Ok(Reply::ok(out))
        }
        "DELETE /api/files/{id}/chapters" => Ok(Reply::ok(D::save_chapters(
            &st,
            req.int_param("id")?,
            &Py::None,
        )?)),
        "GET /api/files/{id}/speakers/matches" => {
            let mid = req.int_param("id")?;
            let cfg = api.cfg()?;
            let g = cfg.get("group_sim");
            let threshold = if g.truthy() {
                crate::py::py_float(g).map_err(|e| PyError::new("ValueError", e))?
            } else {
                0.6
            };
            Ok(Reply::ok(dict([
                (
                    "threshold",
                    Py::Float(if threshold == 0.0 { 0.6 } else { threshold }),
                ),
                ("speakers", D::speaker_matches(&st, mid)?),
            ])))
        }
        "GET /api/files/{id}/similar" => {
            let mid = req.int_param("id")?;
            let k = req.int_query("k", 8)?;
            Ok(Reply::ok(Py::List(D::similar(&st, mid, k)?)))
        }
        "GET /api/files/{id}/description" => {
            let mid = req.int_param("id")?;
            let mut out = D::description(&st, mid)?;
            published(api, req, mid, &mut out)?;
            Ok(Reply::ok(out))
        }
        "PATCH /api/files/{id}/description" => {
            let mid = req.int_param("id")?;
            let d = req.json()?;
            let mut out = D::describe(&st, mid, &Py::Dict(d.clone()))?;
            let mut keys: Vec<String> = d.iter().map(|(k, _)| k.to_str()).collect();
            keys.sort();
            api.log(
                &st,
                Entry::new("edit")
                    .media(mid)
                    .detail(dict([("description", crate::py::strs(&keys))])),
            );
            published(api, req, mid, &mut out)?;
            Ok(Reply::ok(out))
        }
        "GET /api/activity" => {
            let limit = req.int_query("limit", 100)?;
            let media = opt_int_query(req, "media")?;
            let before = match req.q_given("before") {
                Some(b) => Some(to_float(b)?),
                None => None,
            };
            let rows = act::feed(&st, limit, media, req.q_given("action"), before, true)?;
            Ok(Reply::ok(dicts(rows)))
        }
        "GET /api/files/{id}/activity" => {
            let mid = req.int_param("id")?;
            Ok(Reply::ok(dict([
                ("stats", act::stats(&st, mid)?),
                (
                    "feed",
                    dicts(act::feed(&st, 40, Some(mid), None, None, true)?),
                ),
            ])))
        }
        "POST /api/activity" => {
            let d = req.json()?;
            let action = match d.get_str("action") {
                Some(v) => v.to_str(),
                None => String::new(),
            };
            if !["view", "play", "download", "search"].contains(&action.as_str()) {
                return Err(db::value_error(
                    "the browser can log: view, play, download, search",
                ));
            }
            let mut e = Entry::new(&action).media_as_given(at(&d, "media_id").clone());
            if let Some(detail) = d.get_str("detail") {
                e = e.detail(detail.clone());
            }
            api.log(&st, e);
            Ok(Reply::done())
        }
        "DELETE /api/activity" => Ok(Reply::ok(dict([("removed", int(act::clear(&st, None)?))]))),
        "GET /api/analytics" => {
            let days = req.int_query("days", 90)?;
            Ok(Reply::ok(act::analytics(&st, days)?))
        }
        _ => Err(PyError::new("LookupError", format!("no route {route}"))),
    }
}

fn strip_kind(e: &str) -> String {
    e.split_once(": ").map_or(e, |(_, m)| m).to_string()
}

/// `float(text)`: Python's rules and its message.
pub fn to_float(text: &str) -> Result<f64> {
    crate::py::py_float(&s(text)).map_err(|e| PyError::new("ValueError", strip_kind(&e)))
}

fn dicts(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

/// `int(q[k]) if q.get(k) else None`.
fn opt_int_query(req: &Request, k: &str) -> Result<Option<i64>> {
    req.q_given(k).map(to_int).transpose()
}

fn published(api: &Api, req: &Request, mid: i64, out: &mut Py) -> Result<()> {
    let public = *crate::py::get_or_none(out, "access") == s("public");
    let v = if public {
        s(format!("{}/iiif/{mid}/manifest", api.base(req)?))
    } else {
        Py::None
    };
    crate::py::set(out, "published", v);
    Ok(())
}

fn search(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mut params = Dict::new();
    for (k, _) in &req.query {
        if params.get_str(k).is_some() {
            continue;
        }
        let all: Vec<Py> = req
            .query
            .iter()
            .filter(|(n, _)| n == k)
            .map(|(_, v)| s(v.clone()))
            .collect();
        params.insert(s(k.clone()), Py::List(all));
    }
    let mut q = C::Query::from_params(&params)?;
    let res = C::search(st, &mut q, true, 3)?;
    if !q.q.is_empty() && q.page == 1 {
        let total = crate::py::get_or_none(&res, "total").clone();
        api.log(
            st,
            Entry::new("search").detail(dict([("q", s(q.q.clone())), ("results", total)])),
        );
    }
    Ok(Reply::ok(res))
}

fn file(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let Some(mut doc) = C::file_doc(st, mid)? else {
        return Err(db::key_error("no such file"));
    };
    let cfg = api.cfg()?;
    if let Py::Dict(d) = &mut doc
        && let Some(Py::Dict(m)) =
            d.0.iter_mut()
                .find(|(k, _)| *k == s("media"))
                .map(|(_, v)| v)
    {
        let ext = at(m, "ext").clone();
        let playable = matches!(&ext, Py::Str(e) if DIRECT.contains(&e.trim_start_matches('.')));
        let path = at(m, "path").to_str();
        let exists = Path::new(&path).is_file() || peer_uri(&cfg, &path).is_some();
        set(m, "playable", Py::Bool(playable));
        set(m, "exists", Py::Bool(exists));
        // where the player plays it from: here, or (not here) the copy in a store or its remote, streamed
        let from = if exists {
            Some("here")
        } else {
            crate::files_api::plays_from(st, &cfg, mid)?
        };
        set(m, "plays_from", crate::py::opt_s(from));
    }
    Ok(Reply::ok(doc))
}

fn edit(api: &Api, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let mid = req.int_param("id")?;
    let idx = req.int_param("idx")?;
    let text = match data.get_str("text") {
        None | Some(Py::None) => None,
        Some(Py::Str(t)) => Some(t.clone()),
        Some(other) => {
            return Err(PyError::new(
                "AttributeError",
                format!("'{}' object has no attribute 'split'", other.type_name()),
            ));
        }
    };
    let speaker = match data.get_str("speaker") {
        None | Some(Py::None) => None,
        Some(v) => Some(v.to_str()),
    };
    let res = C::edit_segment(st, mid, idx, text, speaker, None, "hand", true)?;
    let changed = crate::py::get_or_none(&res, "changed").clone();
    if changed.truthy() {
        api.log(
            st,
            Entry::new("edit")
                .media(mid)
                .detail(dict([("line", int(idx)), ("fields", changed)])),
        );
    }
    Ok(Reply::ok(res))
}

fn speakers(st: &Store, req: &Request) -> Result<Reply> {
    let unnamed = req.q("unnamed") == Some("1");
    let media_id = opt_int_query(req, "file")?;
    let mut rows = C::speakers_list(st, req.q_given("voice"), unnamed, media_id, 500)?;
    if unnamed {
        let sug = C::suggestions(st, 0.45)?;
        for r in rows.iter_mut() {
            if let Some(v) = sug.get(at(r, "id")).cloned() {
                set(r, "suggestion", v);
            }
        }
    }
    Ok(Reply::ok(dicts(rows)))
}

fn download_doc(st: &Store, req: &Request) -> Result<Reply> {
    let Some(d) = C::doc(st, req.int_param("id")?)? else {
        return Err(db::key_error("no such document"));
    };
    let base = origin(req);
    let cite = pycompat::re!(r"\[#(\d+)(?:\s*@\s*(\d{1,2}:\d{2}(?::\d{2})?))?\]");
    let md = cite.sub_with(&crate::py::str_or_empty(at(&d, "content")), 0, |m| {
        let id = m.group(1).unwrap_or_default();
        match m.group(2) {
            Some(t) if !t.is_empty() => {
                let secs: i64 = t
                    .split(':')
                    .rev()
                    .enumerate()
                    .map(|(k, p)| p.parse::<i64>().unwrap_or(0) * 60i64.pow(k as u32))
                    .sum();
                format!("[#{id} @ {t}]({base}/file/{id}?t={secs})")
            }
            _ => format!("[#{id}]({base}/file/{id})"),
        }
    });
    let title = crate::py::str_or_empty(at(&d, "title"));
    let title = if title.is_empty() {
        "report".into()
    } else {
        title
    };
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "text/markdown; charset=utf-8".into()),
            (
                "Content-Disposition".into(),
                format!("attachment; filename=\"{}.md\"", safe_name(&title)),
            ),
        ],
        body: md.into_bytes(),
    })
}

/// What `PathBuf` the front door's home is (for the guard's token).
pub fn home(api: &Api) -> PathBuf {
    PathBuf::from(api.paths.home.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 404's message: a KeyError's repr loses its quotes; one that only ends in a quote keeps it.
    #[test]
    fn not_found_messages_keep_a_closing_quote() {
        let said = |e: PyError| match failure(&e, "") {
            Reply::Json { status, body } => (status, pycompat::to_json(&body)["error"].clone()),
            _ => (0, serde_json::Value::Null),
        };
        assert_eq!(
            said(PyError::new("LookupError", "no dataset 'prefer-sft'")),
            (404, serde_json::json!("no dataset 'prefer-sft'"))
        );
        assert_eq!(
            said(PyError::new("KeyError", "x7")),
            (404, serde_json::json!("x7"))
        );
        assert_eq!(
            said(PyError::new("LookupError", "no such recording")),
            (404, serde_json::json!("no such recording"))
        );
    }

    /// An observer sees what is published, bus or no bus, in order; the bus still gets its text.
    #[test]
    fn observers_see_what_is_published() {
        static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        add_observer(Box::new(|ev: &Py| {
            if let Py::Dict(d) = ev
                && let Some(Py::Str(t)) = d.get_str("type")
                && t.starts_with("test.observer")
            {
                SEEN.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(t.clone());
            }
        }));
        let api = Api::new(Env::default(), None, None);
        api.publish(&dict([("type", s("test.observer.one"))]));
        let sent = Arc::new(Mutex::new(Vec::<String>::new()));
        let to = sent.clone();
        api.set_bus(Box::new(move |text| {
            to.lock().unwrap_or_else(|e| e.into_inner()).push(text)
        }));
        api.publish(&dict([("type", s("test.observer.two"))]));
        let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(seen, ["test.observer.one", "test.observer.two"]);
        assert_eq!(
            sent.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            [r#"{"type": "test.observer.two"}"#]
        );
    }
}
