//! Data (`/api/data…`, ADR-189): the library, spreadsheets, SQLite files and GitHub repositories as tables to sort,
//! filter, count, ask in SQL and take away. What reads them is `fusion-tables`; here is where they are.
//!
//! `<home>/data.json` has the files opened, the queries saved and the repositories brought in. Files sent from another
//! device are kept in `<home>/data/`; what comes from GitHub is `<home>/github.db`, with what people wrote as Markdown in
//! `added/GitHub`, so search and Ask read it too.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_config::PyError;
use fusion_crypt::door;
use fusion_marketplace::publish;
use fusion_reads::api::Api;
use fusion_reads::jobs::{Job, new_job};
use fusion_reads::py::{dict, s as text};
use fusion_stores::locked;
use fusion_tables::export::{About, Format, What};
use fusion_tables::github::{self, Came, Stop, Which};
use fusion_tables::{Ask, Sheet, Source};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::added;
use crate::ask::{AskState, ok};
use crate::data_graph;
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 14] = [
    "GET /api/data",
    "POST /api/data/tables",
    "POST /api/data/rows",
    "POST /api/data/row",
    "POST /api/data/query",
    "POST /api/data/export",
    "GET /api/data/exports/{name}",
    "POST /api/data/open",
    "POST /api/data/upload",
    "DELETE /api/data/files/{id}",
    "POST /api/data/queries",
    "DELETE /api/data/queries/{id}",
    "POST /api/data/github",
    "DELETE /api/data/github/{id}",
];

const FILE: &str = "data.json";
/// Files sent here to be looked through.
const FOLDER: &str = "data";
/// What was brought in from GitHub.
pub const GITHUB: &str = "github.db";
/// Rows taken from one sheet.
const MOST: usize = 500_000;
/// Rows an answer has when nobody says how many.
const ANSWER: usize = 200;
/// How long the tables' rows are counted for, all together.
const COUNTING: Duration = Duration::from_secs(2);
/// Spreadsheets kept read.
const KEPT: usize = 4;
const ENDINGS: [&str; 13] = [
    "csv", "tsv", "json", "jsonl", "ndjson", "xlsx", "xlsm", "xls", "ods", "db", "sqlite",
    "sqlite3", "db3",
];

/// A file opened to look through.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Opened {
    id: String,
    name: String,
    path: PathBuf,
    at: i64,
    /// Sent here: the file is Fusion's copy, and goes when it's taken off the list.
    sent: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    id: String,
    name: String,
    source: String,
    sql: String,
    at: i64,
}

/// What's kept up to date from GitHub.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Followed {
    id: String,
    /// As `Which::words` says it.
    what: String,
    /// Hours between looks; 0: only when asked.
    every: u32,
    at: i64,
    checked: Option<i64>,
    /// GitHub answers no more until then, or there's more than one look took: gone on with from then.
    next: Option<i64>,
    came: Came,
    error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    files: Vec<Opened>,
    queries: Vec<Saved>,
    github: Vec<Followed>,
}

static FILES: Mutex<()> = Mutex::new(());
/// The look at GitHub that's going on.
static LOOKING: Mutex<Option<Arc<Job>>> = Mutex::new(None);

struct Sheets {
    path: PathBuf,
    changed: Option<std::time::SystemTime>,
    source: Arc<Mutex<Source>>,
}
/// Spreadsheets read, the last used last.
static READ: LazyLock<Mutex<Vec<Sheets>>> = LazyLock::new(Mutex::default);

/// Seconds since 1970.
fn now() -> i64 {
    crate::dictionary::now() / 1000
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn load(home: &Path) -> Result<Kept, String> {
    match door::read_to_string(home.join(FILE)) {
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{FILE} in Fusion's folder can't be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(format!("{FILE} in Fusion's folder can't be read: {e}")),
    }
}

fn kept(home: &Path) -> Result<Kept, String> {
    let _one = held(&FILES);
    load(home)
}

fn change<T>(home: &Path, f: impl FnOnce(&mut Kept) -> Result<T, String>) -> Result<T, String> {
    let _one = held(&FILES);
    let mut k = load(home)?;
    let out = f(&mut k)?;
    let text = serde_json::to_string_pretty(&k).map_err(|e| e.to_string())?;
    fusion_reads::sidecars::write_kept(&home.join(FILE), &text)
        .map_err(|e| format!("{FILE} wasn't saved: {e}"))?;
    Ok(out)
}

fn short(t: &str) -> String {
    Sha256::digest(t.as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn ending(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Whether a file starts as every SQLite file does.
fn is_sqlite(p: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 16];
    door::open(p)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| &head == b"SQLite format 3\0")
}

/// A file's own databases that hold keys, or what's kept hidden, aren't opened here.
fn ours(home: &Path, p: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (home, p) = (real(home), real(p));
    p.starts_with(&home)
        && !p.starts_with(home.join(FOLDER))
        && !p.starts_with(home.join(added::FOLDER))
}

/// Opens a file as tables.
fn open_file(home: &Path, p: &Path) -> Result<Arc<Mutex<Source>>, String> {
    if ours(home, p) {
        return Err("This is one of Fusion's own files. Its tables are in Your library.".into());
    }
    if !p.is_file() {
        return Err(format!(
            "{} isn't on this computer right now. Connect its disk, or open it from where it is now.",
            p.display()
        ));
    }
    if is_sqlite(p) {
        if door::is_ours(p) {
            // (read into memory: a readable copy never lies on the disk)
            let f = door::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
            if f.len().is_ok_and(|n| n > locked::IN_MEMORY) {
                return Err("This database is locked, and too large to open that way. If it's in the vault, take it out first, and put it back after. If Fusion made it, save a copy from its page and open that.".into());
            }
            let raw = door::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            return Source::bytes(raw)
                .map(|s| Arc::new(Mutex::new(s)))
                .map_err(|e| e.0);
        }
        return Source::file(p)
            .map(|s| Arc::new(Mutex::new(s)))
            .map_err(|e| e.0);
    }
    let changed = std::fs::metadata(p).and_then(|m| m.modified()).ok();
    {
        let mut read = held(&READ);
        if let Some(i) = read.iter().position(|r| r.path == p) {
            let r = read.remove(i);
            if r.changed == changed && changed.is_some() {
                let s = r.source.clone();
                read.push(r);
                return Ok(s);
            }
        }
    }
    let sheets: Vec<Sheet> = fusion_documents::records::tables(p, MOST)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|t| Sheet {
            name: t.name.unwrap_or_else(|| {
                p.file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }),
            columns: t.columns,
            rows: t.rows,
        })
        .filter(|s| !s.columns.is_empty())
        .collect();
    if sheets.is_empty() {
        return Err("There are no tables in this file.".into());
    }
    let source = Arc::new(Mutex::new(Source::sheets(&sheets).map_err(|e| e.0)?));
    // (what's in the vault isn't remembered: it can be locked at any moment)
    if door::in_vault(p) {
        return Ok(source);
    }
    let mut read = held(&READ);
    if read.len() >= KEPT {
        read.remove(0);
    }
    read.push(Sheets {
        path: p.to_path_buf(),
        changed,
        source: source.clone(),
    });
    Ok(source)
}

/// `library`, `github`, `f-…` (a file opened here), or a file of the library by its ref (`x12`).
fn open(api: &Arc<Api>, home: &Path, id: &str) -> Result<Arc<Mutex<Source>>, String> {
    let one =
        |s: fusion_tables::Result<Source>| s.map(|s| Arc::new(Mutex::new(s))).map_err(|e| e.0);
    match id {
        "" | "library" => {
            api.store().map_err(|e| e.message)?;
            one(Source::library(
                Path::new(&api.db_path()),
                fusion_papers::hidden::mask,
            ))
        }
        "github" => {
            let p = home.join(GITHUB);
            if !p.is_file() {
                return Err("Nothing has been brought in from GitHub yet.".into());
            }
            one(Source::file(&p))
        }
        id if id.starts_with("f-") => {
            let k = kept(home)?;
            let f = k
                .files
                .iter()
                .find(|f| f.id == id)
                .ok_or("This file isn't on the list any more.")?;
            open_file(home, &f.path)
        }
        id => {
            let (_, p) = crate::tables::file(api, id).map_err(|e| e.message)?;
            open_file(home, &p)
        }
    }
}

/// The library's files that are tables, the newest first.
fn in_library(api: &Arc<Api>) -> Result<Vec<Value>, PyError> {
    let st = api.store()?;
    fusion_resources::schema::here(&st)?;
    let any = vec!["lower(path) LIKE ?"; ENDINGS.len()].join(" OR ");
    let args: Vec<pycompat::Py> = ENDINGS.iter().map(|e| text(format!("%.{e}"))).collect();
    let rows = fusion_reads::db::all(
        &st,
        &format!(
            "SELECT id, name, path, size FROM resources WHERE media_id IS NULL AND path IS NOT NULL AND ({any}) \
             ORDER BY first_seen DESC LIMIT 200"
        ),
        &args,
    )?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let v: Value = pycompat::json_dumps(&pycompat::Py::Dict(r), false)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
            json!({"id": format!("x{}", v["id"]), "name": v["name"], "path": v["path"], "size": v["size"]})
        })
        .collect())
}

fn has_token(home: &Path) -> bool {
    crate::market::saved_token(&crate::plugin::current(home)).is_some()
}

fn everything(api: &Arc<Api>, home: &Path) -> Result<Value, String> {
    let k = kept(home)?;
    let files: Vec<Value> = k
        .files
        .iter()
        .map(|f| {
            json!({"id": f.id, "name": f.name, "path": f.path, "sent": f.sent, "here": f.path.is_file(),
                   "size": std::fs::metadata(&f.path).map(|m| m.len()).ok()})
        })
        .collect();
    let counts = if home.join(GITHUB).is_file() {
        github::open(&home.join(GITHUB))
            .and_then(|c| github::counts(&c))
            .map_err(|e| e.0)?
    } else {
        Vec::new()
    };
    let counts: Map<String, Value> = counts.into_iter().map(|(k, n)| (k, json!(n))).collect();
    let busy = held(&LOOKING)
        .as_ref()
        .filter(|j| !matches!(j.status().as_str(), "done" | "failed" | "cancelled"))
        .map(|j| j.id.clone());
    Ok(json!({
        "files": files,
        "library": in_library(api).map_err(|e| e.message)?,
        "queries": k.queries,
        "github": {"follow": k.github, "counts": counts, "job": busy, "token": has_token(home)},
    }))
}

/// The source whose queries are in Cypher: the library as things and the links between them.
const GRAPH: &str = "graph";

fn tables(api: &Arc<Api>, home: &Path, id: &str) -> Result<Value, String> {
    if id == GRAPH {
        return data_graph::kinds(&*data_graph::read(api, || open(api, home, "library"))?);
    }
    let s = open(api, home, id)?;
    let s = held(&s);
    let all = s.tables().map_err(|e| e.0)?;
    let from = Instant::now();
    let out: Vec<Value> = all
        .iter()
        .filter(|t| !t.name.starts_with('_') || id != "github")
        .map(|t| {
            let left = COUNTING.saturating_sub(from.elapsed());
            s.set_patience(left);
            let n = (!left.is_zero()).then(|| s.count(&t.name).ok()).flatten();
            let mut v = json!(t);
            v["rows"] = json!(n);
            v
        })
        .collect();
    s.set_patience(fusion_tables::PATIENCE);
    Ok(json!({"tables": out}))
}

/// What's asked of a table, out of a request's body.
fn asked(b: &Value) -> Result<Ask, String> {
    serde_json::from_value(b.clone()).map_err(|e| format!("Fusion can't read what's asked: {e}"))
}

fn params(b: &Value) -> Map<String, Value> {
    b["params"].as_object().cloned().unwrap_or_default()
}

fn rows(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    let s = open(api, home, b["source"].as_str().unwrap_or(""))?;
    let p = held(&s).page(&asked(b)?).map_err(|e| e.0)?;
    Ok(json!(p))
}

fn row(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    let s = open(api, home, b["source"].as_str().unwrap_or(""))?;
    let r = held(&s).row(&asked(b)?).map_err(|e| e.0)?;
    Ok(json!({"cells": r}))
}

fn query(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    let sql = b["sql"].as_str().unwrap_or("").trim();
    if sql.is_empty() {
        return Err("sql: the query to run".into());
    }
    let graph = b["source"].as_str() == Some(GRAPH);
    let s = open(
        api,
        home,
        if graph {
            "library"
        } else {
            b["source"].as_str().unwrap_or("")
        },
    )?;
    let blanks = if graph {
        fusion_cypher::blanks(sql).map_err(|e| e.0)?
    } else {
        held(&s).blanks(sql).map_err(|e| e.0)?
    };
    let given = params(b);
    // (the page asks what to fill in, then sends it again)
    if blanks.iter().any(|n| !given.contains_key(n)) && b["ask"] == json!(true) {
        return Ok(json!({"blanks": blanks}));
    }
    let most = b["limit"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .map_or(ANSWER, |n| n.clamp(1, 10_000));
    let mut v = if graph {
        let mut a = data_graph::ask(&*data_graph::read(api, || Ok(s))?, sql, &given, most)?;
        if b["draw"].as_bool() != Some(true) {
            (a.nodes, a.links) = (Vec::new(), Vec::new());
        }
        json!(a)
    } else {
        json!(held(&s).query(sql, &given, most).map_err(|e| e.0)?)
    };
    v["blanks"] = json!(blanks);
    Ok(v)
}

fn exports(home: &Path) -> PathBuf {
    home.join("exports").join(FOLDER)
}

/// Writes what's asked for to `<home>/exports/data`, and says where.
fn export(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    let words = |k: &str| b[k].as_str().map(str::trim).unwrap_or("").to_string();
    let format = Format::of(&words("format"))
        .ok_or("format: csv, json, ndjson, sqlite, or page for a page anyone can open")?;
    let (sql, given) = (words("sql"), params(b));
    // (an answer about the graph is a sheet of its own to save)
    let graph = b["source"].as_str() == Some(GRAPH);
    let s = if graph {
        let g = data_graph::read(api, || open(api, home, "library"))?;
        let a = data_graph::ask(&g, &sql, &given, MOST)?;
        let sheet = data_graph::sheet(a);
        Arc::new(Mutex::new(Source::sheets(&[sheet]).map_err(|e| e.0)?))
    } else {
        open(api, home, b["source"].as_str().unwrap_or(""))?
    };
    let ask;
    let (what, name) = if graph {
        ask = Ask {
            table: data_graph::SHEET.into(),
            ..Ask::default()
        };
        (What::Table(&ask), "Answer".to_string())
    } else if sql.is_empty() {
        ask = asked(b)?;
        (What::Table(&ask), ask.table.clone())
    } else {
        (What::Query(&sql, &given), "Answer".to_string())
    };
    let title = match words("title") {
        t if t.is_empty() => name,
        t => t,
    };
    let dir = exports(home);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = added::safe_name(&title.replace(['.', '/', '\\'], " "));
    let mut to = dir.join(format!("{stem}.{}", format.ending()));
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = dir.join(format!("{stem} {n}.{}", format.ending()));
    }
    let about = About {
        title,
        text: words("text"),
        source: words("credit"),
        licence: words("licence"),
    };
    let done = fusion_tables::export::write(&held(&s), &what, format, &about, &to);
    match done {
        Ok(rows) => Ok(json!({
            "rows": rows, "path": to, "name": to.file_name().map(|n| n.to_string_lossy()),
            "size": std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0),
        })),
        Err(e) => {
            let _ = std::fs::remove_file(&to);
            Err(e.0)
        }
    }
}

/// Puts a file on the list, once it's opened well.
fn keep(home: &Path, p: &Path, sent: bool) -> Result<Value, String> {
    let p = std::fs::canonicalize(p)
        .map_err(|_| format!("There's no file at {} on this computer.", p.display()))?;
    open_file(home, &p)?;
    let f = Opened {
        id: format!("f-{}", short(&p.to_string_lossy())),
        name: p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: p,
        at: now(),
        sent,
    };
    change(home, |k| {
        if !k.files.iter().any(|x| x.id == f.id) {
            k.files.push(f.clone());
        }
        Ok(json!({"file": f}))
    })
}

fn open_path(home: &Path, b: &Value) -> Result<Value, String> {
    let t = b["path"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_matches(['"', '\'']);
    if t.is_empty() {
        return Err("path: the file to open".into());
    }
    let p = fusion_config::path::expanduser(t, &crate::place::get().env);
    keep(home, Path::new(&p), false)
}

fn forget(home: &Path, id: &str) -> Result<Value, String> {
    let gone = change(home, |k| {
        let at = k
            .files
            .iter()
            .position(|f| f.id == id)
            .ok_or("This file isn't on the list any more.")?;
        Ok(k.files.remove(at))
    })?;
    held(&READ).retain(|r| r.path != gone.path);
    // (only ever the copy that was sent here)
    if gone.sent
        && gone
            .path
            .starts_with(std::fs::canonicalize(home.join(FOLDER)).unwrap_or_default())
    {
        std::fs::remove_file(&gone.path).map_err(|e| e.to_string())?;
    }
    Ok(json!({"ok": true}))
}

fn save_query(home: &Path, b: &Value) -> Result<Value, String> {
    let words = |k: &str| b[k].as_str().map(str::trim).unwrap_or("").to_string();
    let q = Saved {
        id: match words("id") {
            i if i.is_empty() => short(&format!("{} {}", now(), words("sql"))),
            i => i,
        },
        name: words("name"),
        source: match words("source") {
            s if s.is_empty() => "library".into(),
            s => s,
        },
        sql: words("sql"),
        at: now(),
    };
    if q.name.is_empty() || q.sql.is_empty() {
        return Err("Give the query a name.".into());
    }
    change(home, |k| {
        k.queries.retain(|x| x.id != q.id);
        k.queries.push(q.clone());
        Ok(json!({"query": q}))
    })
}

// ---------------------------------------------------------------------------------------------- GitHub

struct Hub {
    base: String,
    token: Option<String>,
}

impl github::Api for Hub {
    fn get(&self, path: &str, accept: &str) -> Result<github::Answer, String> {
        let p = publish::read(&self.base, self.token.as_deref(), path, accept)?;
        Ok(github::Answer {
            status: p.status,
            body: p.body,
            next: p.next,
            again: p.again,
        })
    }
}

/// Follows a repository, a person or their stars, and looks now. Without `what`: looks at everything followed.
fn follow(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    let what = b["what"].as_str().unwrap_or("").trim();
    if what.is_empty() {
        if kept(home)?.github.is_empty() {
            return Err(
                "what: a repository as owner/name, a name, or an address on github.com".into(),
            );
        }
        look(api, home, None, false)?;
        return Ok(json!({"ok": true}));
    }
    let which = Which::of(what).map_err(|e| e.0)?;
    let words = which.words();
    let id = short(&words.to_lowercase());
    let every = b["every"]
        .as_u64()
        .map(|n| u32::try_from(n.min(720)).unwrap_or(24));
    let f = change(home, |k| {
        if let Some(f) = k.github.iter_mut().find(|f| f.id == id) {
            f.every = every.unwrap_or(f.every);
            return Ok(f.clone());
        }
        let f = Followed {
            id: id.clone(),
            what: words,
            every: every.unwrap_or(24),
            at: now(),
            ..Followed::default()
        };
        k.github.push(f.clone());
        Ok(f)
    })?;
    look(api, home, Some(id), false)?;
    Ok(json!({"follow": f}))
}

/// Starts a look, unless one is going on: that one takes in what was added meanwhile.
fn look(api: &Arc<Api>, home: &Path, only: Option<String>, due: bool) -> Result<(), String> {
    let mut l = held(&LOOKING);
    if l.as_ref()
        .is_some_and(|j| !matches!(j.status().as_str(), "done" | "failed" | "cancelled"))
    {
        return Ok(());
    }
    let (a, h) = (api.clone(), home.to_path_buf());
    *l = Some(new_job(
        api,
        "github",
        "GitHub",
        Arc::new(move |job: &Arc<Job>| {
            look_now(&a, &h, only.clone(), due, job)
                .map_err(|e| PyError::new("RuntimeError", e))?;
            a.publish(&dict([("type", text("data"))]));
            Ok(dict([]))
        }),
    ));
    Ok(())
}

fn is_due(f: &Followed, t: i64) -> bool {
    match (f.next, f.checked) {
        (Some(n), _) => t >= n,
        (None, None) => true,
        (None, Some(c)) => f.every > 0 && t - c >= i64::from(f.every) * 3600,
    }
}

fn look_now(
    api: &Arc<Api>,
    home: &Path,
    only: Option<String>,
    due: bool,
    job: &Job,
) -> Result<(), String> {
    let hub = Hub {
        base: std::env::var("FUSION_GITHUB_API")
            .ok()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "https://api.github.com".into())
            .trim_end_matches('/')
            .to_string(),
        token: publish::token(crate::market::saved_token(&crate::plugin::current(home))),
    };
    let folder = added::folder_of(api)
        .map_err(|e| format!("Fusion's folder: {e}"))?
        .join("GitHub");
    let files = github::Files {
        to: &folder,
        settled: std::time::SystemTime::now()
            .checked_sub(added::settle(api) + Duration::from_secs(2))
            .unwrap_or(std::time::UNIX_EPOCH),
    };
    let begun = now();
    let mut done: Vec<String> = Vec::new();
    let mut failed = None;
    loop {
        // (one added while this looks is looked at too)
        let next = kept(home)?.github.into_iter().find(|f| {
            !done.contains(&f.id)
                && match &only {
                    Some(id) if !due => *id == f.id || f.at >= begun,
                    _ => !due || is_due(f, now()),
                }
        });
        let Some(f) = next else { break };
        done.push(f.id.clone());
        let which = Which::of(&f.what).map_err(|e| e.0)?;
        let mut c = github::open(&home.join(GITHUB)).map_err(|e| e.0)?;
        let (came, end) = github::bring(&mut c, &hub, &which, Some(files), &mut |t| {
            job.add(dict([("type", text("progress")), ("text", text(t))]));
            job.go_on()
        });
        let t = now();
        change(home, |k| {
            let Some(x) = k.github.iter_mut().find(|x| x.id == f.id) else {
                return Ok(());
            };
            x.next = came.more.then_some(t);
            x.error = None;
            match &end {
                Some(Stop::Wait(at)) => {
                    x.next = Some(*at);
                    x.error = Some(if hub.token.is_some() {
                        "GitHub has answered as much as it does in an hour. Fusion goes on by itself.".into()
                    } else {
                        "GitHub answers 60 questions an hour without a token. Fusion goes on by itself, or add a token to go on now.".into()
                    });
                }
                Some(Stop::Asked) => x.next = Some(t + 3600),
                Some(Stop::Failed(e)) => {
                    x.error = Some(e.clone());
                    failed = Some(format!("{}: {e}", x.what));
                }
                None => {}
            }
            x.checked = Some(t);
            x.came = came.clone();
            Ok(())
        })?;
        // (`added` is a watched folder: this only says not to wait for the next scan)
        if folder.is_dir()
            && let Ok(all) = added::folder_of(api)
        {
            added::take_in(api, &all, &json!({"kinds": added::KINDS}))
                .map_err(|e| format!("Fusion's folder: {e}"))?;
        }
        if matches!(end, Some(Stop::Asked)) {
            break;
        }
        if matches!(end, Some(Stop::Wait(_))) {
            break;
        }
    }
    match failed {
        Some(e) if done.len() == 1 => Err(e),
        _ => Ok(()),
    }
}

/// Stops following; the rows of repositories nothing else follows stay, as does what's in the library.
fn unfollow(home: &Path, id: &str) -> Result<Value, String> {
    change(home, |k| {
        k.github.retain(|f| f.id != id);
        Ok(json!({"ok": true}))
    })
}

// ---------------------------------------------------------------------------------------------- the API

pub fn router(state: AskState) -> Router<Original> {
    // (the router is also built without a runtime, to look at its routes)
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                let _ = tokio::task::spawn_blocking(|| {
                    let api = added::api();
                    let home = fusion_reads::api::home(&api);
                    let due = kept(&home).is_ok_and(|k| k.github.iter().any(|f| is_due(f, now())));
                    if due
                        && fusion_reads::rest::state().is_none()
                        && let Err(e) = look(&api, &home, None, true)
                    {
                        fusion_reads::logs::warning(&format!("GitHub: {e}"));
                    }
                })
                .await;
                tokio::time::sleep(Duration::from_secs(300)).await;
            }
        });
    }
    Router::new()
        .route("/api/data", get(all))
        .route("/api/data/tables", post(plain(tables_of)))
        .route("/api/data/rows", post(plain(rows)))
        .route("/api/data/row", post(plain(row)))
        .route("/api/data/query", post(plain(query)))
        .route("/api/data/export", post(plain(export)))
        .route("/api/data/exports/{name}", get(taken))
        .route("/api/data/open", post(plain(|_, h, b| open_path(h, b))))
        .route("/api/data/upload", post(upload))
        .route("/api/data/files/{id}", delete(gone_file))
        .route("/api/data/queries", post(plain(|_, h, b| save_query(h, b))))
        .route("/api/data/queries/{id}", delete(gone_query))
        .route("/api/data/github", post(plain(follow)))
        .route("/api/data/github/{id}", delete(gone_repo))
        .with_state(state)
}

fn tables_of(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Value, String> {
    tables(api, home, b["source"].as_str().unwrap_or(""))
}

type Work = fn(&Arc<Api>, &Path, &Value) -> Result<Value, String>;
type Answering = std::pin::Pin<Box<dyn Future<Output = Response> + Send>>;

/// Work with files and databases, off the threads that answer.
async fn away(
    f: impl FnOnce(&Arc<Api>, &Path) -> Result<Value, String> + Send + 'static,
) -> Response {
    let done = tokio::task::spawn_blocking(move || {
        let api = added::api();
        let home = fusion_reads::api::home(&api);
        f(&api, &home)
    })
    .await;
    match done {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(_) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "This stopped part way. Try again.",
        ),
    }
}

/// A route that takes JSON and gives JSON.
fn plain(
    f: Work,
) -> impl Fn(State<AskState>, Method, HeaderMap, axum::Json<Value>) -> Answering
+ Clone
+ Send
+ Sync
+ 'static {
    move |State(s), m, h, axum::Json(b)| {
        Box::pin(async move {
            if let Err(r) = s.guard.check(&m, &h) {
                return r.into_response();
            }
            away(move |api, home| f(api, home, &b)).await
        })
    }
}

async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    away(everything).await
}

macro_rules! gone {
    ($name:ident, $f:expr) => {
        async fn $name(
            State(s): State<AskState>,
            m: Method,
            h: HeaderMap,
            UrlPath(id): UrlPath<String>,
        ) -> Response {
            if let Err(r) = s.guard.check(&m, &h) {
                return r.into_response();
            }
            away(move |_, home| $f(home, &id)).await
        }
    };
}

gone!(gone_file, forget);
gone!(gone_repo, unfollow);
gone!(gone_query, |home: &Path, id: &str| change(home, |k| {
    k.queries.retain(|q| q.id != id);
    Ok(json!({"ok": true}))
}));

fn is_a_database(name: &str) -> bool {
    matches!(
        ending(Path::new(name)).as_str(),
        "db" | "sqlite" | "sqlite3" | "db3"
    )
}

/// What came, in a new file: locked from its first byte when Fusion's own files are.
fn written(to: &Path, from: &mut impl std::io::Read, lock: bool) -> std::io::Result<()> {
    if lock {
        let mut f = door::create(to)?;
        std::io::copy(from, &mut f)?;
        f.finish()?;
    } else {
        std::io::copy(from, &mut std::fs::File::create(to)?)?;
    }
    std::fs::File::options().write(true).open(to)?.sync_all()
}

/// `POST /api/data/upload?name=`: the file is the body, written as it comes.
async fn upload(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
    req: axum::extract::Request,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let name = added::safe_name(q.get("name").map(String::as_str).unwrap_or(""));
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let mut body = crate::units::fusion_reads::Chunks::of(req.into_body());
    away(move |_, home| {
        if !ENDINGS.contains(&ending(Path::new(&name)).as_str()) {
            return Err("Give Fusion a spreadsheet, a CSV, a JSON or a SQLite file.".into());
        }
        let dir = home.join(FOLDER);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let part = added::part_in(&dir);
        let mut to = PathBuf::new();
        // (a database too large to open from memory stays an ordinary file)
        let large = is_a_database(&name) && size.is_none_or(|n| n > locked::IN_MEMORY);
        let done = written(&part, &mut body, !large).and_then(|()| {
            (to, _) = added::keep(&dir, &part, &name, None, Duration::ZERO)?;
            Ok(())
        });
        if let Err(e) = done {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{name} wasn't kept: {e}"));
        }
        keep(home, &to, true).inspect_err(|_| {
            let _ = std::fs::remove_file(&to);
        })
    })
    .await
}

/// `GET /api/data/exports/{name}`: a file made by an export.
async fn taken(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(name): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let home = fusion_reads::api::home(&added::api());
    let gone = || {
        fail(
            StatusCode::NOT_FOUND,
            "This file isn't here any more. Save it again.",
        )
    };
    if name.contains(['/', '\\']) || name.starts_with('.') {
        return gone();
    }
    let p = exports(&home).join(&name);
    let Ok(f) = tokio::fs::File::open(&p).await else {
        return gone();
    };
    let mime = Format::of(&ending(&p)).map_or("application/octet-stream", Format::mime);
    // (always a download: a page's own script never runs as a page of Fusion's)
    (
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename*=UTF-8''{}", percent(&name)),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response()
}

fn percent(t: &str) -> String {
    t.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_due() {
        let f = |next, checked, every| Followed {
            next,
            checked,
            every,
            ..Followed::default()
        };
        assert!(is_due(&f(None, None, 24), 100_000));
        assert!(!is_due(&f(None, Some(90_000), 24), 100_000));
        assert!(is_due(&f(None, Some(10_000), 24), 100_000));
        assert!(!is_due(&f(None, Some(10_000), 0), 100_000));
        assert!(!is_due(&f(Some(100_001), Some(1), 1), 100_000));
        assert!(is_due(&f(Some(99_999), Some(99_998), 24), 100_000));
    }

    #[test]
    fn fusions_own_files_stay_closed() {
        let home = std::env::temp_dir().join(format!("fusion-data-{}", std::process::id()));
        std::fs::create_dir_all(home.join("data")).expect("folder");
        for (f, own) in [("papers.db", true), ("data/shop.db", false)] {
            std::fs::write(home.join(f), "x").expect("file");
            assert_eq!(ours(&home, &home.join(f)), own, "{f}");
        }
        assert!(open_file(&home, &home.join("papers.db")).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
