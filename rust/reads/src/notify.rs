//! Notifications (pytts/notify.py): what happened that you'd want to know - a recording transcribed or
//! failed, new recordings in a collection, a voice you follow speaking, a transcription run ending, AI work
//! done or failed, a node gone quiet or back, a remote that can't be reached or is back, space running
//! low, a backup done or failed, duplicates found.
//!
//! They're kept in the bell and, as you set it, shown as pop-ups (in the browser, and by the desktop app).
//! What becomes one is yours to set, in notify.json in pytts's home: each kind off, in the app, pop-ups or
//! both; collections and watched folders their own way; quiet hours; like ones within a few minutes
//! grouped into one.
//!
//! The front door runs them (ADR-019, slice L2): a look every 15 seconds at what changed in the catalogue
//! (and Ask's runs), and the inbox (a table in notifications.db) that any process can post to - the
//! original's AI work and backups while they're there, this side's jobs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use fusion_catalogue::Store;
use pycompat::{Dict, Py};
use pycompat::{JsonOpts as Opts, json_dumps_opts, json_loads};
use rusqlite::{Connection, OptionalExtension, params};

use crate::api::Api;
use crate::db;
use crate::py::{dict, float, int, list, s};

pub const FILE: &str = "notifications.db";
pub const SETTINGS: &str = "notify.json";
pub const LEVELS: [&str; 4] = ["off", "app", "popup", "both"];
/// kind: what it is (for Settings), what more it says, and its level unless you set one.
pub const KINDS: [(&str, &str, &str, &str); 20] = [
    (
        "transcribed",
        "A recording is transcribed",
        "Grouped by folder.",
        "app",
    ),
    (
        "failed",
        "A recording fails to transcribe",
        "Why, and the way to retry it.",
        "both",
    ),
    (
        "run_done",
        "A transcription run ends",
        "How many were transcribed, failed or left.",
        "off",
    ),
    (
        "collection_new",
        "New recordings in a collection",
        "Brought in by its rules, not ones you add yourself.",
        "app",
    ),
    (
        "voice",
        "A voice you follow speaks",
        "In a newly transcribed recording: choose the voices.",
        "app",
    ),
    (
        "ai_done",
        "AI work is done",
        "Summaries, workflows, fixes, graph work and research in Chats.",
        "app",
    ),
    ("ai_failed", "AI work fails", "With why.", "both"),
    (
        "node",
        "A node goes quiet or comes back",
        "After five minutes without an answer.",
        "app",
    ),
    (
        "remote",
        "A remote can't be reached, or is back",
        "A watched folder on a remote (rclone), after ten minutes.",
        "app",
    ),
    (
        "low_disk",
        "Space runs low",
        "Where the catalogue and cache are, and on each watched folder's disk.",
        "both",
    ),
    ("backup_done", "A backup is made", "", "off"),
    ("backup_failed", "A backup fails", "With why.", "both"),
    (
        "duplicates",
        "Duplicates are found",
        "Recordings that are the same, or transcripts alike.",
        "app",
    ),
    (
        "sent",
        "Something you sent is in Fusion",
        "From a right-click, a Share menu or the command line.",
        "both",
    ),
    (
        "learned",
        "Fusion learned something overnight",
        "A model does better and is used, waits for your OK, or couldn't be taught.",
        "app",
    ),
    (
        "email",
        "An important email comes",
        "From people you know, answers to you, what you're asked for by a day, and warnings.",
        "both",
    ),
    (
        "birthday",
        "A birthday or another day is coming up",
        "A week before unless you say otherwise, and on the day.",
        "both",
    ),
    (
        "event",
        "An event is about to start",
        "At the times the event itself says, for the calendars you choose on the Calendar page.",
        "both",
    ),
    (
        "briefing",
        "Your briefing is ready to hear",
        "Once you've asked for a morning or evening one on the Briefing page.",
        "both",
    ),
    (
        "agent",
        "An agent has something to tell you",
        "What the agents you made say.",
        "both",
    ),
];
/// The kinds a watched folder can set its own way, and a collection.
pub const FOLDER_KINDS: [&str; 3] = ["transcribed", "failed", "voice"];
pub const COLLECTION_KINDS: [&str; 1] = ["collection_new"];
/// The jobs that are AI work.
pub const AI_JOBS: [&str; 6] = ["workflow", "ai_fix", "graph", "profile", "ask", "research"];

/// The tables of notifications.db.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS notes (
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL, key TEXT NOT NULL, title TEXT NOT NULL, body TEXT, link TEXT,
  created REAL NOT NULL, updated REAL NOT NULL, count INTEGER NOT NULL DEFAULT 1, read_at REAL,
  listed INTEGER NOT NULL DEFAULT 1, popup INTEGER NOT NULL DEFAULT 0, seq INTEGER NOT NULL DEFAULT 0, data TEXT);
CREATE INDEX IF NOT EXISTS notes_key ON notes(key, updated);
CREATE INDEX IF NOT EXISTS notes_seq ON notes(seq);
CREATE TABLE IF NOT EXISTS inbox (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, data TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS state (k TEXT PRIMARY KEY, v TEXT);
";
/// Notifications kept (the oldest read ones go first).
const KEEP: i64 = 1000;
/// A node offline this long is told.
const NODE_QUIET: f64 = 300.0;
/// A remote failing this long is told.
const REMOTE_QUIET: f64 = 600.0;
/// The desktop app took pop-ups this recently: the browser leaves them to it.
const DESKTOP_FRESH: f64 = 20.0;

fn kind_info(
    kind: &str,
) -> Option<&'static (&'static str, &'static str, &'static str, &'static str)> {
    KINDS.iter().find(|k| k.0 == kind)
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn at<'a>(v: &'a Py, k: &str) -> &'a Py {
    match v {
        Py::Dict(d) => d.get_str(k).unwrap_or(&Py::None),
        _ => &Py::None,
    }
}

/// `str(x)` of a value, "" for None.
fn text(v: &Py) -> String {
    match v {
        Py::None => String::new(),
        Py::Str(t) => t.clone(),
        other => other.to_str(),
    }
}

/// `v or ""` then str(): "" for anything falsy.
fn text_or_empty(v: &Py) -> String {
    if v.truthy() { text(v) } else { String::new() }
}

fn as_f64(v: &Py) -> Option<f64> {
    crate::py::number(v)
}

/// A collection's name as a channel: lower case, words joined by hyphens (as the side bar shows it).
pub fn channel(name: &str) -> String {
    let lowered = pycompat::lower(&pycompat::nfkc(name));
    let stripped = pycompat::strip(&lowered);
    let mut joined = String::new();
    let mut in_run = false;
    for ch in stripped.chars() {
        if pycompat::is_space(ch) || ch == '_' || ch == '/' {
            if !in_run {
                joined.push('-');
                in_run = true;
            }
        } else {
            joined.push(ch);
            in_run = false;
        }
    }
    let kept: String = joined
        .chars()
        .filter(|&ch| ch == '-' || letter_or_number(ch))
        .collect();
    let mut collapsed = String::new();
    for ch in kept.chars() {
        if ch == '-' && collapsed.ends_with('-') {
            continue;
        }
        collapsed.push(ch);
    }
    let out = collapsed.trim_matches('-');
    if out.is_empty() {
        "collection".into()
    } else {
        out.into()
    }
}

/// `unicodedata.category(ch)[0] in "LN"` (what `str.isalnum` takes).
fn letter_or_number(ch: char) -> bool {
    pycompat::is_alnum(ch)
}

/// `os.path.splitext(name)[0] or name`.
pub fn stem(name: &str) -> String {
    if let Some(i) = name.rfind('.') {
        let sep = name.rfind('/').map_or(0, |j| j + 1);
        if i > sep && name[sep..i].chars().any(|c| c != '.') {
            return name[..i].to_string();
        }
    }
    name.to_string()
}

pub fn plural(n: i64, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

pub fn names_text(names: &[String], count: i64) -> String {
    let shown: Vec<&String> = names.iter().filter(|n| !n.is_empty()).take(3).collect();
    let more = count - shown.len() as i64;
    if shown.is_empty() {
        return String::new();
    }
    let all: Vec<&str> = shown.iter().map(|s| s.as_str()).collect();
    if more > 0 {
        return format!("{} and {more} more", all.join(", "));
    }
    if all.len() == 1 {
        all[0].to_string()
    } else {
        format!(
            "{} and {}",
            all[..all.len() - 1].join(", "),
            all[all.len() - 1]
        )
    }
}

fn names_of(d: &Dict) -> Vec<String> {
    match d.get_str("names") {
        Some(Py::List(items)) => items.iter().map(text).collect(),
        _ => Vec::new(),
    }
}

fn first_name(d: &Dict) -> String {
    names_of(d).into_iter().next().unwrap_or_default()
}

// ------------------------------------------------------------------------- settings

fn defaults() -> Dict {
    let mut kinds = Dict::new();
    for (k, _, _, level) in KINDS {
        kinds.insert(s(k), s(level));
    }
    let mut out = Dict::new();
    out.insert(s("kinds"), Py::Dict(kinds));
    out.insert(
        s("quiet"),
        dict([
            ("on", Py::Bool(false)),
            ("from", s("22:00")),
            ("to", s("07:00")),
        ]),
    );
    out.insert(s("group_minutes"), int(10));
    out.insert(s("collections"), Py::Dict(Dict::new()));
    out.insert(s("folders"), Py::Dict(Dict::new()));
    out.insert(s("voices"), list(Vec::new()));
    out.insert(s("low_disk_gb"), int(10));
    out
}

fn is_level(v: &Py) -> bool {
    matches!(v, Py::Str(t) if LEVELS.contains(&t.as_str()))
}

fn dict_mut<'a>(d: &'a mut Dict, k: &str) -> &'a mut Dict {
    if !matches!(d.get_str(k), Some(Py::Dict(_))) {
        d.insert(s(k), Py::Dict(Dict::new()));
    }
    for (key, v) in d.0.iter_mut() {
        if matches!(key, Py::Str(t) if t == k)
            && let Py::Dict(inner) = v
        {
            return inner;
        }
    }
    unreachable!("INFALLIBLE: the key was just put in as a dict")
}

/// `min(a, b)` and `max(a, b)` as Python picks (the first unless the second is less, or more).
fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Settings as given, made safe: unknown kinds and levels dropped, times checked, numbers bounded.
pub fn clean(raw: &Py) -> Dict {
    let mut out = defaults();
    let Py::Dict(raw) = raw else {
        return out;
    };
    if let Some(Py::Dict(kinds)) = raw.get_str("kinds") {
        let target = dict_mut(&mut out, "kinds");
        for (k, v) in kinds.iter() {
            if let Py::Str(k) = k
                && kind_info(k).is_some()
                && is_level(v)
            {
                target.insert(s(k.as_str()), v.clone());
            }
        }
    }
    if let Some(Py::Dict(q)) = raw.get_str("quiet") {
        let target = dict_mut(&mut out, "quiet");
        target.insert(s("on"), Py::Bool(q.get_str("on").is_some_and(Py::truthy)));
        static TIME: OnceLock<regex::Regex> = OnceLock::new();
        let re = TIME.get_or_init(|| {
            regex::Regex::new(r"^(?:[01]?\d|2[0-3]):[0-5]\d$").unwrap_or_else(|_| unreachable!())
        });
        for end in ["from", "to"] {
            let v = text_or_empty(q.get_str(end).unwrap_or(&Py::None));
            if re.is_match(&v)
                && let Some((h, m)) = v.split_once(':')
                && let Ok(h) = crate::py::py_int(&s(h))
            {
                target.insert(s(end), s(format!("{h:02}:{m}")));
            }
        }
    }
    let gm = raw.get_str("group_minutes").cloned().unwrap_or(int(10));
    if let Ok(v) = crate::py::py_int(&gm) {
        out.insert(s("group_minutes"), int(v.clamp(0, 240)));
    }
    let gb = raw.get_str("low_disk_gb").cloned().unwrap_or(int(10));
    if let Ok(v) = crate::py::py_float(&gb) {
        let v = py_max(0.0, py_min(100000.0, v));
        out.insert(
            s("low_disk_gb"),
            if v == v.trunc() {
                int(v as i64)
            } else {
                float(v)
            },
        );
    }
    for scope in ["collections", "folders"] {
        if let Some(Py::Dict(given)) = raw.get_str(scope) {
            let mut kept = Dict::new();
            for (k, v) in given.iter() {
                let k = text(k);
                if is_level(v) && !pycompat::strip(&k).is_empty() {
                    kept.insert(s(k), v.clone());
                }
            }
            out.insert(s(scope), Py::Dict(kept));
        }
    }
    if let Some(Py::List(voices)) = raw.get_str("voices") {
        let mut set: Vec<String> = voices
            .iter()
            .map(|v| pycompat::strip(&v.to_str()).to_string())
            .filter(|v| !v.is_empty())
            .collect();
        set.sort();
        set.dedup();
        set.truncate(200);
        out.insert(s("voices"), list(set.into_iter().map(s).collect()));
    }
    out
}

pub fn settings_path(home: &Path) -> PathBuf {
    home.join(SETTINGS)
}

pub fn load_settings(home: &Path) -> Dict {
    std::fs::read_to_string(settings_path(home))
        .ok()
        .and_then(|t| json_loads(&t).ok())
        .map_or_else(|| clean(&Py::None), |v| clean(&v))
}

pub fn save_settings(home: &Path, raw: &Py) -> std::io::Result<Dict> {
    let data = clean(raw);
    let p = settings_path(home);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("tmp");
    let opts = Opts {
        ensure_ascii: false,
        indent: Some(2),
        ..Opts::default()
    };
    let body = json_dumps_opts(&Py::Dict(data.clone()), &opts).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, &p)?;
    Ok(data)
}

/// "HH:MM" now, here.
fn clock_now() -> String {
    match pycompat::datetime::fromtimestamp(now()) {
        Ok(m) => format!("{:02}:{:02}", m.hour, m.minute),
        Err(_) => "00:00".into(),
    }
}

pub fn quiet_now(settings: &Dict, when: Option<&str>) -> bool {
    let q = settings.get_str("quiet").cloned().unwrap_or(Py::None);
    if !at(&q, "on").truthy() {
        return false;
    }
    let t = when.map_or_else(clock_now, str::to_string);
    let start = match at(&q, "from") {
        Py::None => "22:00".to_string(),
        v => text(v),
    };
    let end = match at(&q, "to") {
        Py::None => "07:00".to_string(),
        v => text(v),
    };
    if start == end {
        return true;
    }
    if start < end {
        start <= t && t < end
    } else {
        t >= start || t < end
    }
}

/// The watched folder (with its own setting) a recording is in: the longest that holds one of its
/// places.
pub fn folder_of(settings: &Dict, places: &[Option<String>]) -> Option<String> {
    let Some(Py::Dict(folders)) = settings.get_str("folders") else {
        return None;
    };
    let mut best: Option<String> = None;
    for (folder, _) in folders.iter() {
        let folder = text(folder);
        let f = folder.trim_end_matches('/');
        for place in places.iter().flatten() {
            if place.is_empty() {
                continue;
            }
            if place == f
                || place.starts_with(&format!("{f}/"))
                || (f.ends_with(':') && place.starts_with(f))
            {
                let longer = best
                    .as_ref()
                    .is_none_or(|b| f.chars().count() > b.trim_end_matches('/').chars().count());
                if longer {
                    best = Some(folder.clone());
                }
            }
        }
    }
    best
}

pub fn level_of(
    settings: &Dict,
    kind: &str,
    collection: Option<&Py>,
    places: &[Option<String>],
) -> String {
    let given = settings
        .get_str("kinds")
        .map(|k| at(k, kind))
        .filter(|v| v.truthy())
        .map(text);
    let mut level = given.unwrap_or_else(|| kind_info(kind).map_or("app", |k| k.3).to_string());
    if let Some(c) = collection
        && !matches!(c, Py::None)
        && COLLECTION_KINDS.contains(&kind)
    {
        let own = settings
            .get_str("collections")
            .map(|cs| at(cs, &c.to_str()).clone())
            .unwrap_or(Py::None);
        if is_level(&own) {
            level = text(&own);
        }
    }
    if !places.is_empty()
        && FOLDER_KINDS.contains(&kind)
        && let Some(folder) = folder_of(settings, places)
        && let Some(v) = settings.get_str("folders").map(|f| at(f, &folder))
    {
        level = text(v);
    }
    level
}

// ------------------------------------------------------------------------- the inbox (any process)

/// Something happened that may be worth a notification. A failure here is only logged: a notification
/// isn't worth failing the work for.
pub fn post(home: &Path, kind: &str, data: &str) {
    let put = || -> rusqlite::Result<()> {
        let con = fusion_db::open(home.join(FILE))?;
        con.busy_timeout(Duration::from_secs(5))?;
        con.execute_batch(SCHEMA)?;
        con.execute(
            "INSERT INTO inbox(kind, data, at) VALUES (?1, ?2, ?3)",
            params![kind, data, now()],
        )?;
        Ok(())
    };
    if let Err(e) = put() {
        crate::logs::info(&format!("notifications: couldn't post {kind}: {e}"));
    }
}

/// A job ended: AI work is told (done or failed), anything else isn't.
pub fn job_ended(home: &Path, kind: &str, title: &str, status: &str, error: &str) {
    if !AI_JOBS.contains(&kind) || !matches!(status, "done" | "failed") {
        return;
    }
    let data = serde_json::json!({"kind": kind, "title": title, "status": status, "error": error});
    post(home, "job", &data.to_string());
}

// ------------------------------------------------------------------------- the server's part

/// What a notification says for a count and its data: title, body, link.
pub type Render<'a> = &'a dyn Fn(i64, &Dict) -> (String, String, Option<String>);

/// The rest of `add`'s arguments.
#[derive(Default)]
pub struct More {
    pub n: Option<i64>,
    pub collection: Option<Py>,
    pub places: Vec<Option<String>>,
    pub level: Option<String>,
    pub at: Option<f64>,
    pub loud: bool,
}

type Publish = Box<dyn Fn(&Py) + Send + Sync>;

/// What `Forward` is told each time a notification is made or added to: the note as the bell shows it, whether
/// it's a new one (else a like one it was grouped into), whether it pops up (its level says so and it isn't quiet
/// hours, or it's loud) and whether it's listed in the bell.
pub struct Forwarded<'a> {
    pub note: &'a Py,
    pub fresh: bool,
    pub popup: bool,
    pub listed: bool,
    /// It's quiet hours, and it isn't one that's told even then.
    pub quiet: bool,
}

/// Something outside the app told of every notification as it's made (the Telegram bot, the owner's phones). It's
/// called while the notification is made, so it must be cheap and never block: queue and return.
pub type Forward = Box<dyn Fn(&Forwarded<'_>) + Send + Sync>;

static FORWARD: RwLock<Vec<Forward>> = RwLock::new(Vec::new());

/// Tell `f` too of every notification from now on, process-wide.
pub fn add_forward(f: Forward) {
    FORWARD.write().unwrap_or_else(|e| e.into_inner()).push(f);
}

pub struct Notifier {
    pub home: PathBuf,
    con: Mutex<Connection>,
    desktop_at: Mutex<f64>,
    cache: Mutex<(f64, Dict)>,
    publish: Publish,
}

struct Row {
    id: i64,
    kind: String,
    title: String,
    body: Option<String>,
    link: Option<String>,
    created: f64,
    updated: f64,
    count: i64,
    read_at: Option<f64>,
    listed: i64,
    popup: i64,
    seq: i64,
    data: Option<String>,
}

const COLUMNS: &str =
    "id, kind, title, body, link, created, updated, count, read_at, listed, popup, seq, data";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        link: link_of(r.get_ref(4)?),
        created: r.get(5)?,
        updated: r.get(6)?,
        count: r.get(7)?,
        read_at: r.get(8)?,
        listed: r.get(9)?,
        popup: r.get(10)?,
        seq: r.get(11)?,
        data: r.get(12)?,
    })
}

fn link_of(v: rusqlite::types::ValueRef<'_>) -> Option<String> {
    use rusqlite::types::ValueRef as V;
    match v {
        V::Null => None,
        V::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        V::Integer(i) => Some(i.to_string()),
        V::Real(x) => Some(pycompat::float_repr(x)),
        V::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
    }
}

fn view(r: &Row) -> Py {
    dict([
        ("id", int(r.id)),
        ("kind", s(r.kind.as_str())),
        ("title", s(r.title.as_str())),
        ("body", s(r.body.clone().unwrap_or_default())),
        ("link", r.link.clone().map_or(Py::None, s)),
        ("created", float(r.created)),
        ("updated", float(r.updated)),
        ("count", int(r.count)),
        ("read", Py::Bool(r.read_at.is_some())),
        ("listed", Py::Bool(r.listed != 0)),
        ("popup", Py::Bool(r.popup != 0)),
        ("seq", int(r.seq)),
    ])
}

fn dumps(v: &Py) -> String {
    db::dumps_u(v)
}

fn qmarks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

impl Notifier {
    pub fn open(home: &Path, publish: Publish) -> rusqlite::Result<Notifier> {
        let _ = std::fs::create_dir_all(home);
        let con = fusion_db::open(home.join(FILE))?;
        con.busy_timeout(Duration::from_secs(10))?;
        let _ = con.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0));
        con.execute_batch(SCHEMA)?;
        Ok(Notifier {
            home: home.to_path_buf(),
            con: Mutex::new(con),
            desktop_at: Mutex::new(0.0),
            cache: Mutex::new((-1.0, clean(&Py::None))),
            publish,
        })
    }

    fn con(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.con.lock().unwrap_or_else(|e| e.into_inner())
    }

    // --------------------------------------------------------------- settings and state

    pub fn settings(&self) -> Dict {
        let stamp = std::fs::metadata(settings_path(&self.home))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64());
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if stamp != cache.0 {
            *cache = (stamp, load_settings(&self.home));
        }
        cache.1.clone()
    }

    pub fn save(&self, raw: &Py) -> std::io::Result<Dict> {
        let data = save_settings(&self.home, raw)?;
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = (-1.0, data.clone());
        Ok(data)
    }

    pub fn state(&self, k: &str) -> Option<Py> {
        let v: Option<Option<String>> = self
            .con()
            .query_row("SELECT v FROM state WHERE k = ?1", [k], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        v.flatten().and_then(|t| json_loads(&t).ok())
    }

    pub fn set_state(&self, k: &str, v: &Py) {
        let _ = self.con().execute(
            "INSERT INTO state(k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![k, dumps(v)],
        );
    }

    fn next_seq(con: &Connection) -> rusqlite::Result<i64> {
        let v: Option<String> = con
            .query_row("SELECT v FROM state WHERE k = 'seq'", [], |r| r.get(0))
            .optional()?;
        let seq = v
            .and_then(|t| json_loads(&t).ok())
            .and_then(|p| crate::py::py_int(&p).ok())
            .unwrap_or(0)
            + 1;
        con.execute(
            "INSERT INTO state(k, v) VALUES ('seq', ?1) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            [seq.to_string()],
        )?;
        Ok(seq)
    }

    /// The desktop app is taking pop-ups (it asked lately).
    pub fn desktop(&self) -> bool {
        now() - *self.desktop_at.lock().unwrap_or_else(|e| e.into_inner()) < DESKTOP_FRESH
    }

    // --------------------------------------------------------------- making them

    /// One more of something: a new notification, or added to the like one of the last few minutes.
    /// `render` gives the title, body and link for a count and the data (its `names` grow as like ones
    /// are added).
    pub fn add(
        &self,
        kind: &str,
        key: &str,
        render: Render<'_>,
        data: Dict,
        more: More,
    ) -> Option<Py> {
        let settings = self.settings();
        let level = more
            .level
            .clone()
            .unwrap_or_else(|| level_of(&settings, kind, more.collection.as_ref(), &more.places));
        if level == "off" {
            return None;
        }
        let n = more.n.unwrap_or(1);
        let when = more.at.filter(|t| *t != 0.0).unwrap_or_else(now);
        let listed = matches!(level.as_str(), "app" | "both");
        let quiet = !more.loud && quiet_now(&settings, None);
        let popup = matches!(level.as_str(), "popup" | "both") && !quiet;
        let window = crate::py::number(settings.get_str("group_minutes").unwrap_or(&Py::None))
            .filter(|m| *m != 0.0)
            .unwrap_or(0.0)
            * 60.0;
        let (note, fresh) = {
            let con = self.con();
            let found = if window > 0.0 {
                con.query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM notes WHERE key = ?1 AND updated > ?2 AND (read_at IS NULL OR \
                         listed = 0) AND listed = ?3 ORDER BY id DESC LIMIT 1"
                    ),
                    params![key, when - window, i64::from(listed)],
                    row,
                )
                .optional()
                .ok()
                .flatten()
            } else {
                None
            };
            let (nid, fresh) = if let Some(old_row) = found {
                let old = old_row
                    .data
                    .as_deref()
                    .and_then(|t| json_loads(if t.is_empty() { "{}" } else { t }).ok());
                let mut merged = match old {
                    Some(Py::Dict(d)) => d,
                    _ => Dict::new(),
                };
                let old_names = names_of(&merged);
                let mut names = old_names.clone();
                for x in names_of(&data) {
                    if !old_names.contains(&x) {
                        names.push(x);
                    }
                }
                for (k, v) in data.iter() {
                    merged.insert(k.clone(), v.clone());
                }
                names.truncate(50);
                merged.insert(s("names"), list(names.into_iter().map(s).collect()));
                let count = old_row.count + n;
                let (title, body, link) = render(count, &merged);
                let _ = con.execute(
                    "UPDATE notes SET title = ?1, body = ?2, link = ?3, updated = ?4, count = ?5, data = ?6 \
                     WHERE id = ?7",
                    params![title, body, link, when, count, dumps(&Py::Dict(merged)), old_row.id],
                );
                (old_row.id, false)
            } else {
                let (title, body, link) = render(n, &data);
                let seq = if popup {
                    Self::next_seq(&con).unwrap_or(0)
                } else {
                    0
                };
                let inserted = con.execute(
                    "INSERT INTO notes(kind, key, title, body, link, created, updated, count, read_at, listed, \
                     popup, seq, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        kind,
                        key,
                        title,
                        body,
                        link,
                        when,
                        when,
                        n,
                        if listed { None } else { Some(when) },
                        i64::from(listed),
                        i64::from(popup),
                        seq,
                        dumps(&Py::Dict(data.clone()))
                    ],
                );
                if inserted.is_err() {
                    return None;
                }
                let nid = con.last_insert_rowid();
                Self::trim(&con);
                (nid, true)
            };
            let note = con
                .query_row(
                    &format!("SELECT {COLUMNS} FROM notes WHERE id = ?1"),
                    [nid],
                    row,
                )
                .ok()
                .map(|r| view(&r))?;
            (note, fresh)
        };
        for forward in FORWARD.read().unwrap_or_else(|e| e.into_inner()).iter() {
            forward(&Forwarded {
                note: &note,
                fresh,
                popup,
                listed,
                quiet,
            });
        }
        (self.publish)(&dict([
            ("type", s("notify")),
            ("note", note.clone()),
            ("popup", Py::Bool(fresh && popup)),
            ("desktop", Py::Bool(self.desktop())),
            ("unread", int(self.unread())),
        ]));
        Some(note)
    }

    fn trim(con: &Connection) {
        let n: i64 = con
            .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
            .unwrap_or(0);
        if n > KEEP {
            let _ = con.execute(
                "DELETE FROM notes WHERE id IN (SELECT id FROM notes ORDER BY read_at IS NULL, id LIMIT ?1)",
                [n - KEEP],
            );
        }
    }

    // --------------------------------------------------------------- reading them

    pub fn unread(&self) -> i64 {
        self.con()
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE listed = 1 AND read_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
    }

    pub fn listing(&self, limit: i64, before: Option<i64>, unread_only: bool) -> Py {
        let mut conds = vec!["listed = 1".to_string()];
        let mut args: Vec<i64> = Vec::new();
        if let Some(b) = before.filter(|b| *b != 0) {
            conds.push("id < ?".into());
            args.push(b);
        }
        if unread_only {
            conds.push("read_at IS NULL".into());
        }
        args.push(limit.clamp(1, 200));
        let items: Vec<Py> = {
            let con = self.con();
            let sql = format!(
                "SELECT {COLUMNS} FROM notes WHERE {} ORDER BY updated DESC, id DESC LIMIT ?",
                conds.join(" AND ")
            );
            con.prepare(&sql)
                .and_then(|mut st| {
                    st.query_map(rusqlite::params_from_iter(args.iter()), row)?
                        .collect::<rusqlite::Result<Vec<Row>>>()
                })
                .map(|rows| rows.iter().map(view).collect())
                .unwrap_or_default()
        };
        dict([
            ("items", list(items)),
            ("unread", int(self.unread())),
            ("desktop", Py::Bool(self.desktop())),
            ("quiet", Py::Bool(quiet_now(&self.settings(), None))),
        ])
    }

    pub fn mark_read(&self, ids: &[i64], everything: bool) -> i64 {
        let when = now();
        let changed = {
            let con = self.con();
            if everything {
                con.execute(
                    "UPDATE notes SET read_at = ?1 WHERE read_at IS NULL",
                    [when],
                )
            } else {
                if ids.is_empty() {
                    return 0;
                }
                let mut args: Vec<rusqlite::types::Value> = vec![when.into()];
                args.extend(ids.iter().map(|i| rusqlite::types::Value::Integer(*i)));
                con.execute(
                    &format!(
                        "UPDATE notes SET read_at = ? WHERE read_at IS NULL AND id IN ({})",
                        qmarks(ids.len())
                    ),
                    rusqlite::params_from_iter(args.iter()),
                )
            }
            .unwrap_or(0)
        };
        (self.publish)(&dict([
            ("type", s("notify")),
            ("read", Py::Bool(true)),
            ("unread", int(self.unread())),
        ]));
        changed as i64
    }

    /// Gone from the bell: these, or every one already read.
    pub fn dismiss(&self, ids: &[i64], read: bool) -> i64 {
        let gone = {
            let con = self.con();
            if read {
                con.execute(
                    "DELETE FROM notes WHERE read_at IS NOT NULL AND listed = 1",
                    [],
                )
            } else {
                if ids.is_empty() {
                    return 0;
                }
                con.execute(
                    &format!("DELETE FROM notes WHERE id IN ({})", qmarks(ids.len())),
                    rusqlite::params_from_iter(ids.iter()),
                )
            }
            .unwrap_or(0)
        };
        (self.publish)(&dict([
            ("type", s("notify")),
            ("read", Py::Bool(true)),
            ("unread", int(self.unread())),
        ]));
        gone as i64
    }

    /// Pop-ups since `after` (a seq), for the desktop app (which then takes them) or a browser.
    pub fn popups(&self, after: i64, desktop: bool) -> Py {
        if desktop {
            *self.desktop_at.lock().unwrap_or_else(|e| e.into_inner()) = now();
        }
        let con = self.con();
        let items: Vec<Py> = con
            .prepare(&format!(
                "SELECT {COLUMNS} FROM notes WHERE popup = 1 AND seq > ?1 ORDER BY seq LIMIT 20"
            ))
            .and_then(|mut st| {
                st.query_map([after], row)?
                    .collect::<rusqlite::Result<Vec<Row>>>()
            })
            .map(|rows| rows.iter().map(view).collect())
            .unwrap_or_default();
        let top: Option<String> = con
            .query_row("SELECT v FROM state WHERE k = 'seq'", [], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        let seq = top
            .and_then(|t| json_loads(&t).ok())
            .and_then(|p| crate::py::py_int(&p).ok())
            .unwrap_or(0);
        dict([("items", list(items)), ("seq", int(seq))])
    }

    // --------------------------------------------------------------- the kinds

    /// AI work ended (a job of this side's or the original's, through the inbox).
    pub fn job(&self, kind: &str, title: &str, status: &str, error: &str, link: Option<String>) {
        if !AI_JOBS.contains(&kind) || !matches!(status, "done" | "failed") {
            return;
        }
        let what = if status == "done" {
            "ai_done"
        } else {
            "ai_failed"
        };
        let shown_title = if title.is_empty() { kind } else { title };
        let render = |n: i64, d: &Dict| -> (String, String, Option<String>) {
            let t = text(d.get_str("title").unwrap_or(&Py::None));
            let link = match d.get_str("link") {
                Some(Py::None) | None => None,
                Some(v) => Some(text(v)),
            };
            let names = names_of(d);
            if what == "ai_done" {
                if n == 1 {
                    (format!("{t}: done"), String::new(), link)
                } else {
                    (
                        format!("{n} pieces of AI work done"),
                        names_text(&names, n),
                        None,
                    )
                }
            } else if n == 1 {
                (
                    format!("{t}: failed"),
                    text(d.get_str("error").unwrap_or(&Py::None)),
                    link,
                )
            } else {
                (
                    format!("{n} pieces of AI work failed"),
                    names_text(&names, n),
                    None,
                )
            }
        };
        let error: String = error.chars().take(400).collect();
        let mut data = Dict::new();
        data.insert(s("title"), s(shown_title));
        data.insert(s("error"), s(error));
        data.insert(s("link"), link.map_or(Py::None, s));
        data.insert(s("names"), list(vec![s(shown_title)]));
        self.add(what, what, &render, data, More::default());
    }

    pub fn from_inbox(&self) -> usize {
        let rows: Vec<(i64, String, String, f64)> = {
            let con = self.con();
            let rows: Vec<(i64, String, String, f64)> = con
                .prepare("SELECT id, kind, data, at FROM inbox ORDER BY id LIMIT 500")
                .and_then(|mut st| {
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                        .collect()
                })
                .unwrap_or_default();
            if !rows.is_empty() {
                let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
                let _ = con.execute(
                    &format!("DELETE FROM inbox WHERE id IN ({})", qmarks(ids.len())),
                    rusqlite::params_from_iter(ids.iter()),
                );
            }
            rows
        };
        for (_, kind, raw, when) in &rows {
            let Ok(Py::Dict(d)) = json_loads(raw) else {
                continue;
            };
            let get = |k: &str| d.get_str(k).cloned().unwrap_or(Py::None);
            if kind == "job" {
                let link = match get("link") {
                    Py::None => None,
                    v => Some(text(&v)),
                };
                self.job(
                    &text_or_empty(&get("kind")),
                    &text_or_empty(&get("title")),
                    &text_or_empty(&get("status")),
                    &text_or_empty(&get("error")),
                    link,
                );
            } else if let Some(info) = kind_info(kind) {
                let title = if get("title").truthy() {
                    text(&get("title"))
                } else {
                    info.1.to_string()
                };
                let body = text_or_empty(&get("body"));
                let link = match get("link") {
                    Py::None => None,
                    v => Some(text(&v)),
                };
                let key = if get("key").truthy() {
                    text(&get("key"))
                } else {
                    kind.clone()
                };
                let render = |n: i64, _d: &Dict| -> (String, String, Option<String>) {
                    let t = if n == 1 {
                        title.clone()
                    } else {
                        format!("{title} (and {} more)", n - 1)
                    };
                    (t, body.clone(), link.clone())
                };
                let mut data = Dict::new();
                data.insert(s("names"), list(vec![s(title.as_str())]));
                let collection = match get("collection") {
                    Py::None => None,
                    v => Some(v),
                };
                self.add(
                    kind,
                    &key,
                    &render,
                    data,
                    More {
                        collection,
                        at: Some(*when),
                        ..More::default()
                    },
                );
            }
        }
        rows.len()
    }

    // --------------------------------------------------------------- looking at what changed

    /// Turn what changed since the last look into notifications (each source on its own: one failing
    /// doesn't stop the others).
    pub fn look(&self, st: &Store, db_path: &str) {
        let when = now();
        self.from_inbox();
        let steps: [(&str, &dyn Fn() -> fusion_config::Result<()>); 7] = [
            ("results", &|| self.results(st, when)),
            ("runs", &|| self.runs(st, when)),
            ("collections", &|| self.members(st, when)),
            ("nodes", &|| self.nodes(st, when)),
            ("remotes", &|| self.remotes(st, when)),
            ("disk", &|| self.disk(st, db_path, when)),
            ("ask", &|| self.ask(when)),
        ];
        for (name, step) in steps {
            if let Err(e) = step() {
                crate::logs::debug(&format!("notifications: {name}: {}", e.message));
            }
        }
    }

    fn cursor(&self, k: &str, when: f64) -> f64 {
        match self.state(k).as_ref().and_then(as_f64) {
            Some(v) => v,
            None => {
                // the first look: only what comes from now on
                self.set_state(k, &float(when));
                when
            }
        }
    }

    fn results(&self, st: &Store, when: f64) -> fusion_config::Result<()> {
        let since = self.cursor("results_t", when);
        let rows = db::all(
            st,
            "SELECT r.media_id, r.kind, r.status, r.updated, r.run_id, m.name, m.title, m.dir, m.path, \
             m.remote, ru.started AS run_started, ru.finished AS run_finished FROM results r JOIN media m ON \
             m.id = r.media_id LEFT JOIN runs ru ON ru.id = r.run_id WHERE r.updated > ? ORDER BY r.updated \
             LIMIT 1000",
            &[float(since)],
        )?;
        if rows.is_empty() {
            return Ok(());
        }
        let settings = self.settings();
        let mut done: Vec<&Dict> = Vec::new();
        let mut top = f64::MIN;
        for r in &rows {
            let g = |k: &str| r.get_str(k).cloned().unwrap_or(Py::None);
            let updated = as_f64(&g("updated")).unwrap_or(0.0);
            top = top.max(updated);
            let kind = text(&g("kind"));
            if kind != "ok" && kind != "failed" {
                continue;
            }
            // a transcription, not a later change to it (an edit, a translation): written while its run
            // went on
            if let Some(started) = as_f64(&g("run_started")) {
                let end = as_f64(&g("run_finished")).unwrap_or(when) + 120.0;
                if !(started - 5.0 <= updated && updated <= end) {
                    continue;
                }
            }
            let name = if g("title").truthy() {
                text(&g("title"))
            } else {
                stem(&text(&g("name")))
            };
            let places = vec![
                Some(text(&g("path"))).filter(|p| !p.is_empty()),
                Some(text(&g("remote"))).filter(|p| !p.is_empty()),
            ];
            let folder = text_or_empty(&g("dir"));
            let trimmed = folder.trim_end_matches('/');
            let base = trimmed.rsplit('/').next().unwrap_or("").to_string();
            let where_ = if base.is_empty() {
                folder.clone()
            } else {
                base
            };
            let mid = text(&g("media_id"));
            let mut data = Dict::new();
            data.insert(s("names"), list(vec![s(name.as_str())]));
            data.insert(s("folder"), s(folder.as_str()));
            data.insert(s("where"), s(where_.as_str()));
            if kind == "ok" {
                done.push(r);
                let render = |n: i64, d: &Dict| -> (String, String, Option<String>) {
                    if n == 1 {
                        return (
                            format!("{} is transcribed", first_name(d)),
                            text(d.get_str("folder").unwrap_or(&Py::None)),
                            Some(format!("/file/{mid}")),
                        );
                    }
                    let w = text_or_empty(d.get_str("where").unwrap_or(&Py::None));
                    (
                        format!(
                            "{n} recordings transcribed in {}",
                            if w.is_empty() {
                                "a folder".to_string()
                            } else {
                                w
                            }
                        ),
                        names_text(&names_of(d), n),
                        Some(format!(
                            "/search?{}",
                            qs(&[
                                ("f.folder", d.get_str("folder").cloned().unwrap_or(s(""))),
                                ("sort", s("updated"))
                            ])
                        )),
                    )
                };
                self.add(
                    "transcribed",
                    &format!("transcribed:{folder}"),
                    &render,
                    data,
                    More {
                        places,
                        at: Some(updated),
                        ..More::default()
                    },
                );
            } else {
                let why: String = text_or_empty(&g("status")).chars().take(300).collect();
                data.insert(s("why"), s(why));
                self.tell_failed(&mid, data, &folder, places, updated);
            }
        }
        self.set_state("results_t", &float(top));
        let followed: Vec<String> = match settings.get_str("voices") {
            Some(Py::List(v)) => v.iter().map(text).collect(),
            _ => Vec::new(),
        };
        if followed.is_empty() || done.is_empty() {
            return Ok(());
        }
        let ids: Vec<Py> = done
            .iter()
            .map(|r| r.get_str("media_id").cloned().unwrap_or(Py::None))
            .collect();
        let heard = db::all(
            st,
            &format!(
                "SELECT DISTINCT sp.media_id, v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id \
                 WHERE sp.media_id IN ({})",
                qmarks(ids.len())
            ),
            &ids,
        )?;
        for h in &heard {
            let voice = text(h.get_str("name").unwrap_or(&Py::None));
            if !followed.contains(&voice) {
                continue;
            }
            let hid = text(h.get_str("media_id").unwrap_or(&Py::None));
            let Some(r) = done
                .iter()
                .find(|r| text(r.get_str("media_id").unwrap_or(&Py::None)) == hid)
            else {
                continue;
            };
            let g = |k: &str| r.get_str(k).cloned().unwrap_or(Py::None);
            let name = if g("title").truthy() {
                text(&g("title"))
            } else {
                stem(&text(&g("name")))
            };
            let render = |n: i64, d: &Dict| -> (String, String, Option<String>) {
                if n == 1 {
                    return (
                        format!("{voice} speaks in {}", first_name(d)),
                        String::new(),
                        Some(format!("/file/{hid}")),
                    );
                }
                (
                    format!("{voice} speaks in {n} new recordings"),
                    names_text(&names_of(d), n),
                    Some(format!(
                        "/search?{}",
                        qs(&[("f.voice", s(voice.as_str())), ("sort", s("updated"))])
                    )),
                )
            };
            let mut data = Dict::new();
            data.insert(s("names"), list(vec![s(name)]));
            self.add(
                "voice",
                &format!("voice:{voice}"),
                &render,
                data,
                More {
                    places: vec![
                        Some(text(&g("path"))).filter(|p| !p.is_empty()),
                        Some(text(&g("remote"))).filter(|p| !p.is_empty()),
                    ],
                    at: as_f64(&g("updated")),
                    ..More::default()
                },
            );
        }
        Ok(())
    }

    fn runs(&self, st: &Store, when: f64) -> fusion_config::Result<()> {
        let since = self.cursor("runs_t", when);
        let rows = db::all(
            st,
            "SELECT id, started, finished, summary FROM runs WHERE finished > ? ORDER BY finished LIMIT 50",
            &[float(since)],
        )?;
        let mut top = f64::MIN;
        for r in &rows {
            let finished = as_f64(r.get_str("finished").unwrap_or(&Py::None)).unwrap_or(0.0);
            top = top.max(finished);
            let summary = text_or_empty(r.get_str("summary").unwrap_or(&Py::None));
            let sm = match json_loads(if summary.is_empty() { "{}" } else { &summary }) {
                Ok(Py::Dict(d)) => d,
                _ => Dict::new(),
            };
            let Some(body) = run_body(&sm) else {
                continue; // nothing done (every file already done, or none got to): nothing to tell
            };
            let get = |k: &str| sm.get_str(k).cloned().unwrap_or(Py::None);
            let seconds = if get("seconds").truthy() {
                as_f64(&get("seconds")).unwrap_or(0.0)
            } else {
                0.0
            };
            let mins = (seconds / 60.0).round_ties_even() as i64;
            let body = format!(
                "{body}{}",
                if mins != 0 {
                    format!(" in {mins} min")
                } else {
                    String::new()
                }
            );
            let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                (
                    "A transcription run ended".into(),
                    body.clone(),
                    Some("/".into()),
                )
            };
            self.add(
                "run_done",
                &format!("run:{}", text(r.get_str("id").unwrap_or(&Py::None))),
                &render,
                Dict::new(),
                More {
                    at: Some(finished),
                    ..More::default()
                },
            );
        }
        if !rows.is_empty() {
            self.set_state("runs_t", &float(top));
        }
        Ok(())
    }

    fn members(&self, st: &Store, when: f64) -> fusion_config::Result<()> {
        let since = self.cursor("members_t", when);
        let rows = db::all(
            st,
            "SELECT cm.collection_id, cm.media_id, cm.at, c.name AS cname, c.created AS ccreated, c.updated AS \
             cupdated, m.name, m.title FROM collection_members cm JOIN collections c ON c.id = cm.collection_id \
             JOIN media m ON m.id = cm.media_id WHERE cm.at > ? AND NOT EXISTS (SELECT 1 FROM collection_items i \
             WHERE i.collection_id = cm.collection_id AND i.media_id = cm.media_id AND i.how = 'added') ORDER BY \
             cm.at LIMIT 2000",
            &[float(since)],
        )?;
        let mut top = f64::MIN;
        for r in &rows {
            let g = |k: &str| r.get_str(k).cloned().unwrap_or(Py::None);
            let at_ = as_f64(&g("at")).unwrap_or(0.0);
            top = top.max(at_);
            let created = if g("ccreated").truthy() {
                as_f64(&g("ccreated")).unwrap_or(0.0)
            } else {
                0.0
            };
            let updated = if g("cupdated").truthy() {
                as_f64(&g("cupdated")).unwrap_or(0.0)
            } else {
                0.0
            };
            // what it started with, or what a change of its rules brought in at once: you made that happen
            if at_ <= created + 10.0 || (at_ - updated).abs() <= 10.0 {
                continue;
            }
            let chan = channel(&text_or_empty(&g("cname")));
            let cid = text(&g("collection_id"));
            let name = if g("title").truthy() {
                text(&g("title"))
            } else {
                stem(&text(&g("name")))
            };
            let render = |n: i64, d: &Dict| -> (String, String, Option<String>) {
                if n == 1 {
                    return (
                        format!("{} is new in #{chan}", first_name(d)),
                        String::new(),
                        Some(format!("/collections/{cid}")),
                    );
                }
                (
                    format!("{n} new in #{chan}"),
                    names_text(&names_of(d), n),
                    Some(format!("/collections/{cid}")),
                )
            };
            let mut data = Dict::new();
            data.insert(s("names"), list(vec![s(name)]));
            self.add(
                "collection_new",
                &format!("collection:{cid}"),
                &render,
                data,
                More {
                    collection: Some(g("collection_id")),
                    at: Some(at_),
                    ..More::default()
                },
            );
        }
        if !rows.is_empty() {
            self.set_state("members_t", &float(top));
        }
        Ok(())
    }

    fn nodes(&self, st: &Store, when: f64) -> fusion_config::Result<()> {
        let Ok(rows) = db::all(
            st,
            "SELECT id, name, status, last_seen, error FROM peers",
            &[],
        ) else {
            return Ok(()); // no peers table: no nodes
        };
        let mut told = match self.state("nodes") {
            Some(Py::Dict(d)) => d,
            _ => Dict::new(),
        };
        let first = told.is_empty();
        for r in &rows {
            let g = |k: &str| r.get_str(k).cloned().unwrap_or(Py::None);
            let pid = text(&g("id"));
            let name = if g("name").truthy() {
                text(&g("name"))
            } else {
                pid.chars().take(8).collect()
            };
            let was = told
                .get_str(&pid)
                .map(|t| at(t, "told").clone())
                .unwrap_or(Py::None);
            let last_seen = as_f64(&g("last_seen"));
            let status = text(&g("status"));
            let quiet = status == "offline" && when - last_seen.unwrap_or(0.0) > NODE_QUIET;
            if first || matches!(was, Py::None) {
                told.insert(
                    s(pid.as_str()),
                    dict([("told", s(if quiet { "offline" } else { "online" }))]),
                );
                continue;
            }
            let was = text(&was);
            if quiet && was != "offline" {
                told.insert(s(pid.as_str()), dict([("told", s("offline"))]));
                let seen = match last_seen.filter(|t| *t != 0.0) {
                    Some(t) => pycompat::datetime::fromtimestamp(t)
                        .map(|m| format!("{:02}:{:02}", m.hour, m.minute))
                        .unwrap_or_else(|_| "a while".into()),
                    None => "a while".into(),
                };
                let err = text_or_empty(&g("error"));
                let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                    (
                        format!("{name} has gone quiet"),
                        format!(
                            "No answer since {seen}{}",
                            if err.is_empty() {
                                String::new()
                            } else {
                                format!(": {err}")
                            }
                        ),
                        Some("/nodes".into()),
                    )
                };
                self.add(
                    "node",
                    &format!("node:{pid}:offline"),
                    &render,
                    Dict::new(),
                    More::default(),
                );
            } else if status == "online" && was == "offline" {
                told.insert(s(pid.as_str()), dict([("told", s("online"))]));
                let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                    (
                        format!("{name} is back"),
                        String::new(),
                        Some("/nodes".into()),
                    )
                };
                self.add(
                    "node",
                    &format!("node:{pid}:back"),
                    &render,
                    Dict::new(),
                    More::default(),
                );
            }
        }
        self.set_state("nodes", &Py::Dict(told));
        Ok(())
    }

    fn remotes(&self, st: &Store, when: f64) -> fusion_config::Result<()> {
        let rows = db::all(st, "SELECT path, note FROM watches WHERE enabled = 1", &[])?;
        let mut told = match self.state("remotes") {
            Some(Py::Dict(d)) => d,
            _ => Dict::new(),
        };
        for r in &rows {
            let path = text_or_empty(r.get_str("path").unwrap_or(&Py::None));
            if path.starts_with('/') || !path.contains(':') {
                continue; // a folder here, not a remote
            }
            let note = text_or_empty(r.get_str("note").unwrap_or(&Py::None));
            let failing = note.starts_with("can't be listed");
            let mut t = match told.get_str(&path) {
                Some(v) if v.truthy() => v.clone(),
                _ => dict([("told", s("ok")), ("since", Py::None)]),
            };
            if failing {
                let since = match at(&t, "since") {
                    v if v.truthy() => as_f64(v).unwrap_or(when),
                    _ => when,
                };
                let kept = float_or_int(at(&t, "since"), since);
                crate::py::set(&mut t, "since", kept);
                if text(at(&t, "told")) != "failing" && when - since >= REMOTE_QUIET {
                    crate::py::set(&mut t, "told", s("failing"));
                    let why: String = note.chars().skip("can't be listed: ".len()).collect();
                    let p = path.clone();
                    let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                        (
                            format!("{p} can't be reached"),
                            why.clone(),
                            Some("/watch".into()),
                        )
                    };
                    self.add(
                        "remote",
                        &format!("remote:{path}:failing"),
                        &render,
                        Dict::new(),
                        More::default(),
                    );
                }
            } else {
                if text(at(&t, "told")) == "failing" {
                    let p = path.clone();
                    let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                        (
                            format!("{p} can be reached again"),
                            String::new(),
                            Some("/watch".into()),
                        )
                    };
                    self.add(
                        "remote",
                        &format!("remote:{path}:back"),
                        &render,
                        Dict::new(),
                        More::default(),
                    );
                }
                t = dict([("told", s("ok")), ("since", Py::None)]);
            }
            told.insert(s(path.as_str()), t);
        }
        self.set_state("remotes", &Py::Dict(told));
        Ok(())
    }

    fn disk(&self, st: &Store, db_path: &str, when: f64) -> fusion_config::Result<()> {
        let last = self
            .state("disk_t")
            .as_ref()
            .and_then(as_f64)
            .unwrap_or(0.0);
        if when - last < 600.0 {
            return Ok(()); // every ten minutes is plenty
        }
        self.set_state("disk_t", &float(when));
        let settings = self.settings();
        let gb = settings.get_str("low_disk_gb").cloned().unwrap_or(Py::None);
        let limit = if gb.truthy() {
            as_f64(&gb).unwrap_or(0.0)
        } else {
            0.0
        } * 1e9;
        if limit <= 0.0 {
            return Ok(());
        }
        let mut places: Vec<(String, String)> = vec![(
            "the catalogue".into(),
            self.home.to_string_lossy().into_owned(),
        )];
        if !db_path.is_empty() {
            let full = crate::select::expanduser(db_path);
            let parent = Path::new(&full)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            places.push(("the catalogue".into(), parent));
        }
        for r in db::all(st, "SELECT path FROM watches WHERE enabled = 1", &[])? {
            let path = text_or_empty(r.get_str("path").unwrap_or(&Py::None));
            if path.starts_with('/') {
                let trimmed = path.trim_end_matches('/');
                let base = trimmed.rsplit('/').next().unwrap_or("").to_string();
                places.push((if base.is_empty() { path.clone() } else { base }, path));
            }
        }
        let mut told = match self.state("disks") {
            Some(Py::Dict(d)) => d,
            _ => Dict::new(),
        };
        let mut seen: Vec<String> = Vec::new();
        for (label, path) in places {
            let Some((dev, free)) = disk_of(&path) else {
                continue;
            };
            if seen.contains(&dev) {
                continue;
            }
            seen.push(dev.clone());
            let low = free < limit;
            let was = told.get_str(&dev).is_some_and(Py::truthy);
            if low && !was {
                told.insert(s(dev.as_str()), Py::Bool(true));
                let left = format!("{:.1} GB", free / 1e9);
                let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
                    (
                        format!("Space is low where {label} is: {left} left"),
                        path.clone(),
                        Some("/system".into()),
                    )
                };
                self.add(
                    "low_disk",
                    &format!("disk:{dev}"),
                    &render,
                    Dict::new(),
                    More::default(),
                );
            } else if !low && was && free > limit * 1.2 {
                told.insert(s(dev.as_str()), Py::Bool(false));
            }
        }
        self.set_state("disks", &Py::Dict(told));
        Ok(())
    }

    fn ask(&self, when: f64) -> fusion_config::Result<()> {
        let db = self.home.join("ask.db");
        if !db.is_file() {
            return Ok(());
        }
        let since = self.cursor("ask_t", when);
        let rows: Vec<(Py, String, String, f64, String)> = (|| -> rusqlite::Result<_> {
            let con = fusion_db::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            con.busy_timeout(Duration::from_secs(2))?;
            let mut st = con.prepare(
                "SELECT id, question, status, finished, error FROM runs WHERE finished > ?1 ORDER BY finished \
                 LIMIT 50",
            )?;
            let rows = st
                .query_map([since], |r| {
                    let id: rusqlite::types::Value = r.get(0)?;
                    Ok((
                        match id {
                            rusqlite::types::Value::Integer(i) => int(i),
                            rusqlite::types::Value::Text(t) => s(t),
                            _ => Py::None,
                        },
                        r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        r.get::<_, f64>(3)?,
                        r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })()
        .map_err(|e| fusion_config::PyError::new("OperationalError", e.to_string()))?;
        let mut top = f64::MIN;
        for (_, question, status, finished, error) in &rows {
            top = top.max(*finished);
            let status = match status.as_str() {
                "done" => "done",
                "failed" => "failed",
                _ => "",
            };
            if status.is_empty() {
                continue;
            }
            let q = pycompat::strip(question);
            let short: String = q.chars().take(80).collect();
            let title = format!(
                "Chats: {short}{}",
                if q.chars().count() > 80 { "…" } else { "" }
            );
            self.job("research", &title, status, error, Some("/chats".into()));
        }
        if !rows.is_empty() {
            self.set_state("ask_t", &float(top));
        }
        Ok(())
    }

    /// A recording failed to transcribe (`results`, for each failure it finds): its own notification, or one
    /// more in its folder's of the last few minutes. `data` has its `names` (the recording's), `folder`,
    /// `where` (the folder's own name) and `why`; `mid` is its id.
    pub fn tell_failed(
        &self,
        mid: &str,
        data: Dict,
        folder: &str,
        places: Vec<Option<String>>,
        at: f64,
    ) -> Option<Py> {
        let render = |n: i64, d: &Dict| -> (String, String, Option<String>) {
            if n == 1 {
                return (
                    format!("{} failed to transcribe", first_name(d)),
                    text(d.get_str("why").unwrap_or(&Py::None)),
                    Some(format!("/file/{mid}")),
                );
            }
            let w = text_or_empty(d.get_str("where").unwrap_or(&Py::None));
            (
                format!(
                    "{n} recordings failed in {}",
                    if w.is_empty() {
                        "a folder".to_string()
                    } else {
                        w
                    }
                ),
                names_text(&names_of(d), n),
                Some("/watch".into()),
            )
        };
        self.add(
            "failed",
            &format!("failed:{folder}"),
            &render,
            data,
            More {
                places,
                at: Some(at),
                ..More::default()
            },
        )
    }

    /// A notification to see that they work (as a pop-up too, quiet hours or not).
    pub fn test(&self) -> Option<Py> {
        let render = |_n: i64, _d: &Dict| -> (String, String, Option<String>) {
            (
                "Notifications work".into(),
                "This is how Fusion tells you things.".into(),
                Some("/settings/notifications".into()),
            )
        };
        self.add(
            "ai_done",
            &format!("test:{}", pycompat::float_repr(now())),
            &render,
            Dict::new(),
            More {
                level: Some("both".into()),
                loud: true,
                ..More::default()
            },
        )
    }
}

/// `t["since"] = t.get("since") or now`: kept as it was when it was set.
/// What a transcription run did, in a few words ("3 transcribed, 12 already done, 1 failed"), from its
/// summary; None when it did nothing worth telling: no file transcribed, found silent, voice-indexed or
/// failed (a run whose files were all done before, or stopped before any).
pub fn run_body(sm: &Dict) -> Option<String> {
    let n = |k: &str| sm.get_str(k).and_then(as_f64).unwrap_or(0.0).max(0.0) as i64;
    let (ok, reused) = (n("ok"), n("reused").min(n("ok")));
    if n("files") == 0 || ok + n("no speech") + n("voices") + n("failed") == 0 {
        return None;
    }
    let mut parts = Vec::new();
    for (count, label) in [
        (ok - reused, "transcribed"),
        (reused, "reused from a copy"),
        (n("failed"), "failed"),
        (n("no speech"), "no speech"),
        (n("voices"), "voices only"),
        (n("skipped"), "already done"),
        (n("english"), "left for later"),
        (n("not_run"), "not got to"),
    ] {
        if count > 0 {
            parts.push(format!("{count} {label}"));
        }
    }
    Some(parts.join(", "))
}

fn float_or_int(was: &Py, value: f64) -> Py {
    if was.truthy() {
        was.clone()
    } else {
        float(value)
    }
}

/// A place's device and its free bytes (`os.stat(path).st_dev`, `shutil.disk_usage(path).free`).
#[cfg(unix)]
fn disk_of(path: &str) -> Option<(String, f64)> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.dev();
    let vfs = nix::sys::statvfs::statvfs(path).ok()?;
    let free = (vfs.blocks_available() as f64) * (vfs.fragment_size() as f64);
    Some((dev.to_string(), free))
}

/// Windows: st_dev is the volume's serial number there.
#[cfg(not(unix))]
fn disk_of(path: &str) -> Option<(String, f64)> {
    let p = std::path::Path::new(path);
    let (dev, _, _) = fusion_config::win::file_ids(p, true).ok()?;
    let free = fusion_config::win::disk_free(p)? as f64;
    Some((dev.to_string(), free))
}

fn qs(params: &[(&str, Py)]) -> String {
    let kept: Vec<(&str, Py)> = params
        .iter()
        .filter(|(_, v)| !matches!(v, Py::None) && !matches!(v, Py::Str(t) if t.is_empty()))
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    crate::dbpedia::urlencode(&kept)
}

// ------------------------------------------------------------------------- the front door's notifier

static NOTIFIER: OnceLock<Option<Arc<Notifier>>> = OnceLock::new();

/// The notifier, opened at the first use (None when notifications.db can't be opened: the routes then
/// answer "notifications are starting", as the original does while its notifier is missing).
pub fn get(api: &Arc<Api>) -> Option<Arc<Notifier>> {
    NOTIFIER
        .get_or_init(|| {
            let home = crate::api::home(api);
            let bus = Arc::clone(api);
            match Notifier::open(&home, Box::new(move |ev| bus.publish(ev))) {
                Ok(n) => Some(Arc::new(n)),
                Err(e) => {
                    crate::logs::warning(&format!("notifications: {e}"));
                    None
                }
            }
        })
        .clone()
}

/// What changed, as notifications: a look every 15 seconds (the first after a short wait), for as
/// long as the process runs.
pub fn start(api: Arc<Api>) {
    let spawned = std::thread::Builder::new()
        .name("notifications".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            loop {
                if let Some(n) = get(&api)
                    && let Ok(st) = api.store()
                {
                    n.look(&st, &api.db_path());
                }
                std::thread::sleep(Duration::from_secs(15));
            }
        });
    if let Err(e) = spawned {
        crate::logs::warning(&format!("notifications: can't start the look: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pytts-notify-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn notifier(dir: &Path) -> Notifier {
        Notifier::open(dir, Box::new(|_| {})).unwrap()
    }

    #[test]
    fn ai_work_reaches_the_inbox() {
        let dir = home("inbox");
        job_ended(&dir, "workflow", "Summary of the call", "done", "");
        job_ended(&dir, "chat", "A chat", "done", ""); // not told
        job_ended(&dir, "ai_fix", "Fix lines", "failed", "busy");
        let n = notifier(&dir);
        assert_eq!(n.from_inbox(), 2);
        let l = n.listing(50, None, false);
        let items = match at(&l, "items") {
            Py::List(v) => v.clone(),
            _ => panic!("items"),
        };
        assert_eq!(items.len(), 2);
        assert_eq!(text(at(&items[0], "title")), "Fix lines: failed");
        assert_eq!(text(at(&items[0], "body")), "busy");
        assert_eq!(text(at(&items[1], "title")), "Summary of the call: done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn summary(j: &str) -> Dict {
        match json_loads(j) {
            Ok(Py::Dict(d)) => d,
            _ => panic!("summary"),
        }
    }

    #[test]
    fn a_run_says_what_it_did() {
        let said = |j: &str| run_body(&summary(j));
        // nothing done: every file was done before, or none got to - nothing to tell
        assert_eq!(
            said(r#"{"files": 12, "ok": 0, "skipped": 12, "not_run": 0}"#),
            None
        );
        assert_eq!(said(r#"{"files": 3, "ok": 0, "not_run": 3}"#), None);
        assert_eq!(said(r#"{"files": 0}"#), None);
        assert_eq!(said("{}"), None);
        assert_eq!(
            said(
                r#"{"files": 16, "ok": 3, "skipped": 12, "failed": 1, "reused": 0, "not_run": 0}"#
            )
            .as_deref(),
            Some("3 transcribed, 1 failed, 12 already done")
        );
        assert_eq!(
            said(
                r#"{"files": 5, "ok": 2, "reused": 2, "no speech": 1, "voices": 1, "english": 1}"#
            )
            .as_deref(),
            Some("2 reused from a copy, 1 no speech, 1 voices only, 1 left for later")
        );
        assert_eq!(
            said(r#"{"files": 4, "ok": 0, "failed": 2, "not_run": 2}"#).as_deref(),
            Some("2 failed, 2 not got to")
        );
    }

    #[test]
    fn a_run_that_did_nothing_tells_nothing() {
        let dir = home("runs");
        let st = Store::new(&dir.join("pytts.db").to_string_lossy())
            .and_then(Store::open)
            .unwrap_or_else(|e| panic!("{}", e.message));
        let n = notifier(&dir);
        let _ = n.save(&json_loads(r#"{"kinds": {"run_done": "app"}}"#).unwrap());
        n.set_state("runs_t", &float(0.0));
        let idle = st.begin_run(&Py::Dict(Dict::new())).unwrap();
        st.end_run(
            &int(idle),
            &json_loads(r#"{"files": 12, "ok": 0, "skipped": 12, "not_run": 0, "seconds": 3}"#)
                .unwrap(),
        )
        .unwrap();
        let busy = st.begin_run(&Py::Dict(Dict::new())).unwrap();
        st.end_run(
            &int(busy),
            &json_loads(r#"{"files": 16, "ok": 3, "skipped": 12, "failed": 1, "seconds": 600}"#)
                .unwrap(),
        )
        .unwrap();
        n.runs(&st, now()).unwrap();
        let l = n.listing(50, None, false);
        let Py::List(items) = at(&l, "items") else {
            panic!("items")
        };
        assert_eq!(items.len(), 1);
        assert_eq!(text(at(&items[0], "title")), "A transcription run ended");
        assert_eq!(
            text(at(&items[0], "body")),
            "3 transcribed, 1 failed, 12 already done in 10 min"
        );
        let _ = st.close();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn like_ones_are_grouped_and_counted() {
        let dir = home("group");
        let n = notifier(&dir);
        for t in ["One", "Two", "Three", "Four"] {
            n.job("workflow", t, "done", "", None);
        }
        let l = n.listing(50, None, false);
        let Py::List(items) = at(&l, "items") else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(text(at(&items[0], "title")), "4 pieces of AI work done");
        assert_eq!(text(at(&items[0], "body")), "One, Two, Three and 1 more");
        assert_eq!(n.unread(), 1);
        assert_eq!(n.mark_read(&[], true), 1);
        assert_eq!(n.unread(), 0);
        assert_eq!(n.dismiss(&[], true), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_are_cleaned() {
        let raw = json_loads(
            r#"{"kinds": {"failed": "off", "nope": "app", "voice": "loud"}, "quiet": {"on": 1, "from": "7:05",
            "to": "25:00"}, "group_minutes": "999", "low_disk_gb": 2.5, "collections": {"3": "popup", " ": "app"},
            "voices": [" Ali ", "Sara", "Ali", ""]}"#,
        )
        .unwrap();
        let c = clean(&raw);
        let p = Py::Dict(c);
        assert_eq!(text(at(at(&p, "kinds"), "failed")), "off");
        assert_eq!(text(at(at(&p, "kinds"), "voice")), "app");
        assert_eq!(text(at(at(&p, "quiet"), "from")), "07:05");
        assert_eq!(text(at(at(&p, "quiet"), "to")), "07:00");
        assert_eq!(at(&p, "group_minutes").to_str(), "240");
        assert_eq!(at(&p, "low_disk_gb").to_str(), "2.5");
        assert_eq!(text(at(at(&p, "collections"), "3")), "popup");
        let Py::List(v) = at(&p, "voices") else {
            panic!()
        };
        assert_eq!(v.iter().map(text).collect::<Vec<_>>(), vec!["Ali", "Sara"]);
    }

    #[test]
    fn quiet_hours_cross_midnight() {
        let mut c = clean(&Py::None);
        c.insert(
            s("quiet"),
            dict([
                ("on", Py::Bool(true)),
                ("from", s("22:00")),
                ("to", s("07:00")),
            ]),
        );
        assert!(quiet_now(&c, Some("23:30")));
        assert!(quiet_now(&c, Some("06:59")));
        assert!(!quiet_now(&c, Some("07:00")));
        assert!(!quiet_now(&c, Some("12:00")));
    }

    #[test]
    fn channels_and_folders() {
        assert_eq!(channel("Family  Dinners/2024"), "family-dinners-2024");
        assert_eq!(channel("  "), "collection");
        assert_eq!(channel("Hina_ki batein!"), "hina-ki-batein");
        let mut c = clean(&Py::None);
        c.insert(
            s("folders"),
            dict([
                ("/a", s("off")),
                ("/a/b/", s("both")),
                ("gdrive:", s("app")),
            ]),
        );
        assert_eq!(
            folder_of(&c, &[Some("/a/b/c.m4a".into())]).as_deref(),
            Some("/a/b/")
        );
        assert_eq!(
            folder_of(&c, &[Some("/a/x.m4a".into())]).as_deref(),
            Some("/a")
        );
        assert_eq!(
            folder_of(&c, &[None, Some("gdrive:calls/x".into())]).as_deref(),
            Some("gdrive:")
        );
        assert_eq!(
            level_of(&c, "transcribed", None, &[Some("/a/b/c".into())]),
            "both"
        );
        assert_eq!(
            level_of(&c, "run_done", None, &[Some("/a/b/c".into())]),
            "off"
        );
        assert_eq!(names_text(&["a".into(), "b".into()], 2), "a and b");
        assert_eq!(stem("call.m4a"), "call");
        assert_eq!(stem(".hidden"), ".hidden");
    }

    /// A note the hook was told of: its id and title, and whether it was fresh, pops up, is listed.
    type Told = (i64, String, bool, bool, bool);

    /// What the forwarding hook saw of the failures (this test's folder only: other tests' notes pass it too).
    static FORWARDED: Mutex<Vec<Told>> = Mutex::new(Vec::new());

    #[test]
    fn a_failed_recording_is_forwarded_with_default_settings() {
        add_forward(Box::new(|f: &Forwarded<'_>| {
            if (text(at(f.note, "kind")) == "failed"
                && text(at(f.note, "link")).starts_with("/file/9"))
                || text(at(f.note, "title")).ends_with("failed in forwarded")
            {
                let id = crate::py::py_int(at(f.note, "id")).unwrap_or(-1);
                FORWARDED.lock().unwrap().push((
                    id,
                    text(at(f.note, "title")),
                    f.fresh,
                    f.popup,
                    f.listed,
                ));
            }
        }));
        let dir = home("forward");
        let n = notifier(&dir);
        let failed = |name: &str, why: &str| {
            let mut data = Dict::new();
            data.insert(s("names"), list(vec![s(name)]));
            data.insert(s("folder"), s("/rec/forwarded/"));
            data.insert(s("where"), s("forwarded"));
            data.insert(s("why"), s(why));
            data
        };
        // as `results` tells one: default settings ("failed" is "both": listed and a pop-up)
        let note = n
            .tell_failed(
                "9",
                failed("call", "ffmpeg: no audio"),
                "/rec/forwarded/",
                vec![Some("/rec/forwarded/call.m4a".into())],
                now(),
            )
            .unwrap();
        let first = crate::py::py_int(at(&note, "id")).unwrap();
        let seen = FORWARDED.lock().unwrap().clone();
        assert_eq!(
            seen,
            vec![(
                first,
                "call failed to transcribe".to_string(),
                true,
                true,
                true
            )]
        );
        assert_eq!(text(at(&note, "body")), "ffmpeg: no audio");
        // a second failure in that folder within the grouping window: the same note, told as grouped
        n.tell_failed(
            "10",
            failed("other", "0 bytes"),
            "/rec/forwarded/",
            vec![Some("/rec/forwarded/other.m4a".into())],
            now(),
        );
        let seen = FORWARDED.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(
            seen[1],
            (
                first,
                "2 recordings failed in forwarded".to_string(),
                false,
                true,
                true
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn popups_take_a_sequence() {
        let dir = home("popups");
        let n = notifier(&dir);
        let note = n.test().unwrap();
        assert!(at(&note, "popup").truthy());
        let p = n.popups(0, true);
        let Py::List(items) = at(&p, "items") else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(at(&p, "seq").to_str(), "1");
        assert!(n.desktop());
        let p = n.popups(1, false);
        let Py::List(items) = at(&p, "items") else {
            panic!()
        };
        assert!(items.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
