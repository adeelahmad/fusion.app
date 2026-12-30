//! Searching a folder where it is (ADR-191): the text files of the folders Ask may read, or of any folder named on the
//! command line (`fusion grep`), by words, by a pattern and by meaning. Nothing is brought into the library.
//!
//! A file is looked at in sections: a function, a heading's text, a paragraph. Their vectors are kept in
//! `<home>/lancedb/folders.db` with the lines they're at, never their text, which is read from the file when it's shown.
//! What's private stays so: `fusion_ask::folders` leaves out what git ignores, names that hold keys, and Fusion's own home.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_ask::folders::Folders;
use fusion_ask::settings::{FileCaps, Files};
use fusion_reads::rag::{self, Embedder};
use fusion_reads::{rag_texts, rest};
use fusion_steps::chunk;
use regex::{Regex, RegexBuilder};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 2] = ["GET /api/folders", "POST /api/folders/search"];

/// The characters a section holds at most.
const SECTION: usize = 1200;
/// The longest a section is shown.
const SHOWN: usize = 1600;
/// Sections read of all the folders together: a disk of code would never end.
const MOST: i64 = 60_000;
/// Results when nobody says how many.
const RESULTS: usize = 20;
/// What rank a list's first result counts as.
const FUSION: f64 = 60.0;
/// How much closer the best section may be than the last one shown.
const NEAR_ENOUGH: f64 = 0.85;
/// Sections of one file in an answer.
const PER_FILE: usize = 3;
/// Sections read at a time.
const AT_ONCE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Both,
    Words,
    Meaning,
}

#[derive(Debug, Clone)]
pub struct Ask {
    pub q: String,
    pub by: By,
    /// `q` is a pattern (a regular expression), not words.
    pub pattern: bool,
    pub glob: String,
    /// A folder's name, or one inside it (`code/src`).
    pub within: String,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hit {
    /// With its folder's name before it.
    pub path: String,
    /// On this computer.
    pub full: String,
    pub line: usize,
    pub end: usize,
    /// The headings it's under.
    pub heading: String,
    pub text: String,
    /// Found by `words`, by `meaning`, or by both.
    pub by: Vec<&'static str>,
}

#[derive(Debug, Default, Serialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub files: usize,
    /// There's more than was looked at.
    pub capped: bool,
    /// Files not read by meaning yet.
    pub left: usize,
    /// Why meaning wasn't used, when it wasn't.
    pub problem: String,
    /// What was found by meaning is only the closest there is.
    pub closest: bool,
}

/// A part of a file: its lines, counted from 1.
#[derive(Debug, Clone, PartialEq)]
struct Section {
    line: usize,
    end: usize,
    heading: String,
    text: String,
}

fn text_of(path: &Path) -> Option<String> {
    let b = std::fs::read(path).ok()?;
    if b.iter().take(8192).any(|c| *c == 0) {
        return None;
    }
    String::from_utf8(b).ok().filter(|t| !t.trim().is_empty())
}

fn sections(text: &str, name: &str) -> Vec<Section> {
    let how = chunk::How {
        size: SECTION,
        overlap: 0,
        min: 40,
        name: name.to_string(),
        ..chunk::How::default()
    };
    let cs: Vec<char> = text.chars().collect();
    let (mut at, mut line) = (0, 1);
    chunk::split(text, &how)
        .into_iter()
        .map(|p| {
            // (sections come in order, so the lines are counted once)
            line += cs[at..p.start].iter().filter(|c| **c == '\n').count();
            at = p.start;
            let text: String = cs[p.start..p.end].iter().collect();
            Section {
                line,
                end: line + text.matches('\n').count(),
                heading: p.heading,
                text,
            }
        })
        .collect()
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------ by words

/// What to look for: the words of a search (its phrases whole), or one pattern.
fn terms(a: &Ask) -> Result<Vec<Regex>, String> {
    let q = a.q.trim();
    let build = |p: &str| {
        // (words find both small letters and capitals; a pattern with a capital in it means it, as in ripgrep)
        RegexBuilder::new(p)
            .case_insensitive(!a.pattern || !q.chars().any(char::is_uppercase))
            .multi_line(true)
            .size_limit(4 << 20)
            .build()
            .map_err(|e| format!("That pattern can't be read: {e}"))
    };
    if a.pattern {
        return Ok(vec![build(q)?]);
    }
    let mut out = Vec::new();
    for (i, part) in q.split('"').enumerate() {
        if i % 2 == 1 {
            if !part.trim().is_empty() {
                out.push(build(&regex::escape(part.trim()))?);
            }
        } else {
            for w in part.split_whitespace() {
                out.push(build(&regex::escape(w))?);
            }
        }
    }
    Ok(out)
}

struct Scored {
    path: PathBuf,
    section: Section,
    score: f64,
}

/// The sections with the most of the words, the rare ones counting for more (BM25 over sections).
fn by_words(looked: &[(PathBuf, Vec<Section>)], find: &[Regex], total: f64) -> Vec<Scored> {
    let counts: Vec<(usize, usize, Vec<usize>)> = looked
        .iter()
        .enumerate()
        .flat_map(|(f, (_, all))| {
            all.iter().enumerate().filter_map(move |(i, s)| {
                let n: Vec<usize> = find
                    .iter()
                    .map(|r| {
                        r.find_iter(&s.text).take(50).count() + r.find_iter(&s.heading).count()
                    })
                    .collect();
                n.iter().any(|c| *c > 0).then_some((f, i, n))
            })
        })
        .collect();
    let rare: Vec<f64> = (0..find.len())
        .map(|t| {
            let with = counts.iter().filter(|c| c.2[t] > 0).count() as f64;
            (1.0 + (total.max(with) - with + 0.5) / (with + 0.5)).ln()
        })
        .collect();
    let mut out: Vec<Scored> = counts
        .into_iter()
        .map(|(f, i, n)| {
            let s = &looked[f].1[i];
            let long = s.text.len() as f64 / (SECTION as f64 / 2.0);
            let score: f64 = n
                .iter()
                .zip(&rare)
                .map(|(c, r)| {
                    let c = *c as f64;
                    r * c * 2.2 / (c + 1.2 * (0.25 + 0.75 * long))
                })
                .sum();
            // a section with every word comes before one with some of them
            let share = n.iter().filter(|c| **c > 0).count() as f64 / find.len() as f64;
            Scored {
                path: looked[f].0.clone(),
                section: s.clone(),
                score: score * share,
            }
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

// ------------------------------------------------------------------------------------------------ by meaning

fn sql(e: rusqlite::Error) -> String {
    format!("What was read of your folders can't be opened: {e}")
}

fn open(home: &Path) -> Result<Connection, String> {
    let at = home.join("lancedb");
    std::fs::create_dir_all(&at).map_err(|e| e.to_string())?;
    let c = fusion_db::open(at.join("folders.db")).map_err(sql)?;
    c.busy_timeout(Duration::from_secs(10)).map_err(sql)?;
    c.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS files (id INTEGER PRIMARY KEY, path TEXT NOT NULL, model TEXT NOT NULL,
           stamp TEXT NOT NULL, UNIQUE (path, model));
         CREATE TABLE IF NOT EXISTS sections (file INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
           line INTEGER NOT NULL, end INTEGER NOT NULL, vector BLOB NOT NULL);
         CREATE INDEX IF NOT EXISTS sections_file ON sections(file);",
    )
    .map_err(sql)?;
    Ok(c)
}

/// What changes when a file does.
fn stamp(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    let at = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}-{}", at.as_nanos(), m.len()))
}

fn read_already(c: &Connection, model: &str) -> Result<HashMap<String, (i64, String)>, String> {
    let mut st = c
        .prepare("SELECT path, id, stamp FROM files WHERE model = ?")
        .map_err(sql)?;
    let rows = st
        .query_map([model], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
        .map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// The files not read as they are now.
fn unread(c: &Connection, model: &str, files: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let have = read_already(c, model)?;
    Ok(files
        .iter()
        .filter(|p| {
            let now = stamp(p);
            have.get(p.to_string_lossy().as_ref())
                .is_none_or(|(_, then)| Some(then) != now.as_ref())
        })
        .cloned()
        .collect())
}

/// Read files by meaning until they're done, `go_on` says no, or there are as many sections as are kept: how many were read.
fn read_files(
    home: &Path,
    emb: &Embedder,
    folders: &Folders,
    files: &[PathBuf],
    go_on: &dyn Fn(usize) -> bool,
) -> Result<usize, String> {
    let mut c = open(home)?;
    // (gone files make room)
    let gone: Vec<i64> = read_already(&c, &emb.id)?
        .into_iter()
        .filter(|(p, _)| !Path::new(p).is_file())
        .map(|(_, (id, _))| id)
        .collect();
    for id in gone {
        c.execute("DELETE FROM files WHERE id = ?", [id])
            .map_err(sql)?;
    }
    for (i, p) in files.iter().enumerate() {
        let kept: i64 = c
            .query_row("SELECT count(*) FROM sections", [], |r| r.get(0))
            .map_err(sql)?;
        if kept >= MOST || !go_on(i) {
            return Ok(i);
        }
        let Some(now) = stamp(p) else { continue };
        let all = text_of(p).map_or_else(Vec::new, |t| sections(&t, &name_of(p)));
        let inside = folders.inside(p);
        let texts: Vec<String> = all
            .iter()
            .map(|s| format!("{inside}\n{}\n{}", s.heading, s.text))
            .collect();
        let mut vectors = Vec::with_capacity(texts.len());
        for part in texts.chunks(AT_ONCE) {
            if !go_on(i) {
                return Ok(i);
            }
            vectors.extend(emb.embed(part).map_err(|e| e.message)?);
        }
        // (a file is read whole or not at all)
        let tx = c.transaction().map_err(sql)?;
        let path = p.to_string_lossy();
        tx.execute(
            "DELETE FROM files WHERE path = ? AND model = ?",
            params![path, emb.id],
        )
        .map_err(sql)?;
        tx.execute(
            "INSERT INTO files (path, model, stamp) VALUES (?, ?, ?)",
            params![path, emb.id, now],
        )
        .map_err(sql)?;
        let id = tx.last_insert_rowid();
        for (s, v) in all.iter().zip(vectors) {
            let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            tx.execute(
                "INSERT INTO sections (file, line, end, vector) VALUES (?, ?, ?, ?)",
                params![id, s.line as i64, s.end as i64, blob],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
    }
    Ok(files.len())
}

/// The sections closest to what's asked, of these files: (file, first line, score).
fn by_meaning(
    c: &Connection,
    model: &str,
    q: &[f32],
    files: &HashSet<String>,
    most: usize,
) -> Result<Vec<(PathBuf, usize, f64)>, String> {
    let mut st = c
        .prepare("SELECT f.path, s.line, s.vector FROM sections s JOIN files f ON f.id = s.file WHERE f.model = ?")
        .map_err(sql)?;
    let mut rows = st.query([model]).map_err(sql)?;
    let mut out: Vec<(PathBuf, usize, f64)> = Vec::new();
    while let Some(r) = rows.next().map_err(sql)? {
        let path: String = r.get(0).map_err(sql)?;
        if !files.contains(&path) {
            continue;
        }
        let blob: Vec<u8> = r.get(2).map_err(sql)?;
        let score: f64 = blob
            .as_chunks::<4>()
            .0
            .iter()
            .zip(q)
            .map(|(b, x)| f64::from(f32::from_le_bytes(*b)) * f64::from(*x))
            .sum();
        let line: i64 = r.get(1).map_err(sql)?;
        out.push((path.into(), usize::try_from(line).unwrap_or(1), score));
    }
    out.sort_by(|a, b| b.2.total_cmp(&a.2));
    let far = rag::close_enough(model).any;
    let best = out.first().map_or(0.0, |x| x.2);
    out.retain(|x| x.2 >= far && x.2 >= best * NEAR_ENOUGH);
    out.truncate(most);
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ both

/// Look through the folders. `emb`: the model for meaning, or why there's none.
pub fn find(
    folders: &Folders,
    home: &Path,
    emb: Option<Result<&Embedder, String>>,
    a: &Ask,
) -> Result<(Found, Vec<PathBuf>), String> {
    if a.q.trim().is_empty() {
        return Err("Type what to look for.".into());
    }
    if folders.list.is_empty() {
        return Err(
            "No folder is picked. Add one in Settings › Search and chats › Folders.".into(),
        );
    }
    let glob = Some(a.glob.as_str());
    let within = Some(a.within.as_str());
    let find = terms(a)?;
    let words = a.by != By::Meaning || a.pattern;
    let mut files = Vec::new();
    let mut looked = Vec::new();
    let mut size = 0;
    let (count, capped) = folders.each(glob, within, |_, p| {
        files.push(p.to_path_buf());
        if words && let Some(t) = text_of(p) {
            size += t.len();
            if find.iter().any(|r| r.is_match(&t)) {
                looked.push((p.to_path_buf(), sections(&t, &name_of(p))));
            }
        }
        true
    })?;
    let mut out = Found {
        files: count,
        capped,
        ..Found::default()
    };
    let most = a.limit.max(1) * 3;
    let mut found: Vec<(PathBuf, Section, f64, Vec<&'static str>)> = Vec::new();
    let mut add = |path: PathBuf, s: Section, rank: usize, by: &'static str| {
        let more = 1.0 / (FUSION + rank as f64 + 1.0);
        match found.iter_mut().find(|f| f.0 == path && f.1.line == s.line) {
            Some(f) => {
                f.2 += more;
                f.3.push(by);
            }
            None => found.push((path, s, more, vec![by])),
        }
    };
    for (i, s) in by_words(&looked, &find, size as f64 / SECTION as f64)
        .into_iter()
        .take(most)
        .enumerate()
    {
        add(s.path, s.section, i, "words");
    }
    let mut left = Vec::new();
    match emb.filter(|_| a.by != By::Words && !a.pattern) {
        None => {}
        Some(Err(e)) => out.problem = e,
        Some(Ok(emb)) => {
            let c = open(home)?;
            left = unread(&c, &emb.id, &files)?;
            out.left = left.len();
            let changed: HashSet<&PathBuf> = left.iter().collect();
            // (lines of a file that changed since are somewhere else now)
            let these: HashSet<String> = files
                .iter()
                .filter(|p| !changed.contains(p))
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            if !these.is_empty() {
                let v = emb
                    .embed_query(std::slice::from_ref(&a.q))
                    .map_err(|e| e.message)?;
                let v = v.into_iter().next().unwrap_or_default();
                let near = by_meaning(&c, &emb.id, &v, &these, most)?;
                out.closest = near
                    .first()
                    .is_some_and(|n| n.2 < rag::close_enough(&emb.id).sure);
                let mut read: HashMap<PathBuf, Vec<Section>> = HashMap::new();
                for (i, (p, line, _)) in near.into_iter().enumerate() {
                    let all = read.entry(p.clone()).or_insert_with(|| {
                        text_of(&p).map_or_else(Vec::new, |t| sections(&t, &name_of(&p)))
                    });
                    if let Some(s) = all.iter().find(|s| s.line == line) {
                        add(p, s.clone(), i, "meaning");
                    }
                }
            }
        }
    }
    found.sort_by(|x, y| y.2.total_cmp(&x.2));
    out.closest &= found.iter().all(|f| !f.3.contains(&"words"));
    let mut per: HashMap<PathBuf, usize> = HashMap::new();
    for (path, s, _, by) in found {
        let n = per.entry(path.clone()).or_default();
        *n += 1;
        if *n > PER_FILE || out.hits.len() == a.limit.max(1) {
            continue;
        }
        out.hits.push(Hit {
            full: path.to_string_lossy().into_owned(),
            path: folders.inside(&path),
            line: s.line,
            end: s.end,
            heading: s.heading,
            text: s.text.chars().take(SHOWN).collect(),
            by,
        });
    }
    Ok((out, left))
}

/// The model for meaning, when it costs nothing.
fn embedder(home: &Path) -> Result<Embedder, String> {
    let cfg = added::api().cfg().map_err(|e| e.message)?;
    let e = Embedder::new(&cfg, home).map_err(|e| e.message)?;
    if !rag_texts::free(&e.id) {
        return Err(
            "Folders are read by meaning only by a model on this computer. Pick one in Settings › Search by meaning."
                .into(),
        );
    }
    Ok(e)
}

// ------------------------------------------------------------------------------------------------ the page

/// What's being read by meaning now, one at a time.
static READING: Mutex<Option<Reading>> = Mutex::new(None);

#[derive(Debug, Clone, Default, Serialize)]
struct Reading {
    done: usize,
    of: usize,
    going: bool,
    problem: String,
}

fn reading() -> std::sync::MutexGuard<'static, Option<Reading>> {
    READING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read the files by meaning in the background, unless something is being read already.
fn read_on(home: PathBuf, folders: Folders, files: Vec<PathBuf>) {
    {
        let mut r = reading();
        if files.is_empty() || r.as_ref().is_some_and(|r| r.going) {
            return;
        }
        *r = Some(Reading {
            of: files.len(),
            going: true,
            ..Reading::default()
        });
    }
    let started = std::thread::Builder::new()
        .name("folder-search".into())
        .spawn(move || {
            let work = rest::begin("reading folders for search by meaning");
            let done = embedder(&home).and_then(|emb| {
                read_files(&home, &emb, &folders, &files, &|n| {
                    work.hold();
                    if let Some(r) = reading().as_mut() {
                        r.done = n;
                    }
                    true
                })
            });
            if let Some(r) = reading().as_mut() {
                r.going = false;
                match done {
                    Ok(n) => r.done = n,
                    Err(e) => r.problem = e,
                }
            }
        });
    if let Err(e) = started
        && let Some(r) = reading().as_mut()
    {
        r.going = false;
        r.problem = e.to_string();
    }
}

fn folders_of(home: &Path) -> Folders {
    let s = Files {
        home: home.to_path_buf(),
    }
    .load()
    .0;
    Folders::new(&s.folders, &s.files, home)
}

fn asked(b: &Value) -> Ask {
    let text = |k: &str| b[k].as_str().unwrap_or_default().trim().to_string();
    Ask {
        q: text("q"),
        by: match b["by"].as_str() {
            Some("words") => By::Words,
            Some("meaning") => By::Meaning,
            _ => By::Both,
        },
        pattern: b["pattern"].as_bool().unwrap_or(false),
        glob: text("glob"),
        within: text("folder"),
        limit: b["limit"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .map_or(RESULTS, |n| n.clamp(1, 100)),
    }
}

fn answer(home: &Path, b: &Value) -> Result<Value, String> {
    let started = Instant::now();
    let a = asked(b);
    let folders = folders_of(home);
    let wants = a.by != By::Words && !a.pattern;
    let emb = wants.then(|| embedder(home));
    let (found, left) = find(
        &folders,
        home,
        emb.as_ref().map(|e| e.as_ref().map_err(Clone::clone)),
        &a,
    )?;
    if emb.is_some_and(|e| e.is_ok()) {
        read_on(home.to_path_buf(), folders, left);
    }
    let mut v = json!(found);
    v["reading"] = json!(reading().clone());
    v["seconds"] = json!(started.elapsed().as_secs_f64());
    Ok(v)
}

async fn work(f: impl FnOnce(&Path) -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(move || f(&fusion_reads::api::home(&added::api()))).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(axum::http::StatusCode::BAD_REQUEST, &e),
        Err(_) => fail(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "This stopped part way. Try again.",
        ),
    }
}

async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    work(|home| {
        let list = folders_of(home).list;
        Ok(json!({
            "folders": list.iter().map(|(f, _)| json!({"id": f.id, "label": f.label, "path": f.path})).collect::<Vec<_>>(),
            "reading": reading().clone(),
        }))
    })
    .await
}

async fn search(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(b): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    work(move |home| answer(home, &b)).await
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/folders", get(all))
        .route("/api/folders/search", post(search))
        .with_state(state)
}

// ------------------------------------------------------------------------------------------------ the command

const USAGE: &str = "usage: fusion grep [--words | --meaning | --pattern] [--glob '*.md'] [-n 20] [--json] WHAT [FOLDER]

Look for WHAT in the text files of FOLDER (this one when none is named), by words and by meaning.
Results are sections: a function, the text under a heading, a paragraph.

  --words     only the words
  --meaning   only by meaning; the first time, the whole folder is read before the answer
  --pattern   WHAT is a regular expression
  --glob      only files like this
  -n          how many results
  --json      as JSON, for programs

Files git ignores, hidden files and files that hold keys are left out. Nothing leaves this computer.";

/// How long files are read for before an answer by words and by meaning.
const PATIENCE: Duration = Duration::from_secs(8);

/// `fusion grep`: 0 when something was found, 1 when nothing was, 2 when it couldn't look (as grep does).
pub fn command(words: &[String]) -> std::process::ExitCode {
    let code = std::process::ExitCode::from;
    let mut a = asked(&json!({}));
    let (mut rest_, mut as_json) = (Vec::new(), false);
    let mut it = words.iter();
    while let Some(w) = it.next() {
        match w.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return code(0);
            }
            "--words" => a.by = By::Words,
            "--meaning" => a.by = By::Meaning,
            "--pattern" => a.pattern = true,
            "--json" => as_json = true,
            "--glob" => a.glob = it.next().cloned().unwrap_or_default(),
            "-n" => match it.next().and_then(|n| n.parse().ok()) {
                Some(n) => a.limit = n,
                None => {
                    eprintln!("{USAGE}");
                    return code(2);
                }
            },
            "--" => rest_.extend(it.by_ref().cloned()),
            w if w.starts_with('-') && w.len() > 1 => {
                eprintln!("{USAGE}");
                return code(2);
            }
            w => rest_.push(w.to_string()),
        }
    }
    if rest_.is_empty() || rest_.len() > 2 {
        eprintln!("{USAGE}");
        return code(2);
    }
    a.q = rest_.remove(0);
    match look(&a, rest_.first().map_or(".", String::as_str)) {
        Ok(f) => {
            show(&f, as_json);
            code(u8::from(f.hits.is_empty()))
        }
        Err(e) => {
            eprintln!("{e}");
            code(2)
        }
    }
}

fn look(a: &Ask, at: &str) -> Result<Found, String> {
    let home = fusion_reads::api::home(&added::api());
    let real = std::fs::canonicalize(at).map_err(|e| format!("{at}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("{at} isn't a folder."));
    }
    let folders = Folders::new(&[], &FileCaps::default(), &home)
        .with_chat(&[real.to_string_lossy().into_owned()], None);
    if folders.list.is_empty() {
        return Err("The whole disk can't be searched at once: name a folder.".into());
    }
    let emb = (a.by != By::Words && !a.pattern).then(|| embedder(&home));
    if let Some(Ok(emb)) = &emb {
        let mut files = Vec::new();
        folders.each(Some(&a.glob), None, |_, p| {
            files.push(p.to_path_buf());
            true
        })?;
        let left = unread(&open(&home)?, &emb.id, &files)?;
        let (all, started) = (left.len(), Instant::now());
        let whole = a.by == By::Meaning;
        read_files(&home, emb, &folders, &left, &|n| {
            if whole && n > 0 && n % 25 == 0 {
                eprintln!("read {n} of {all} files");
            }
            whole || started.elapsed() < PATIENCE
        })?;
    }
    let (mut f, _) = find(
        &folders,
        &home,
        emb.as_ref().map(|e| e.as_ref().map_err(Clone::clone)),
        a,
    )?;
    // (paths as they're typed from here)
    let base = std::env::current_dir().and_then(std::fs::canonicalize).ok();
    for h in &mut f.hits {
        let full = Path::new(&h.full);
        let short = base.as_ref().and_then(|b| full.strip_prefix(b).ok());
        h.path = short.unwrap_or(full).to_string_lossy().into_owned();
    }
    Ok(f)
}

fn show(f: &Found, as_json: bool) {
    if as_json {
        println!("{}", json!(f));
        return;
    }
    for h in &f.hits {
        println!("{}:{}-{}  ({})", h.path, h.line, h.end, h.by.join(" and "));
        for l in h.text.lines().take(6) {
            println!("    {}", l.chars().take(160).collect::<String>());
        }
        println!();
    }
    if f.hits.is_empty() {
        eprintln!("Nothing found in {} files.", f.files);
    } else if f.closest {
        eprintln!("Nothing says this outright. These are only the closest by meaning.");
    }
    if f.capped {
        eprintln!(
            "Only the first {} files were looked at: name a folder inside, or use --glob.",
            f.files
        );
    }
    if f.left > 0 {
        eprintln!(
            "{} files aren't read by meaning yet: run it again, or once with --meaning to read them all.",
            f.left
        );
    }
    if !f.problem.is_empty() {
        eprintln!("By words only. {}", f.problem);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, gone after.
    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn folder(name: &str) -> Tmp {
        let at = std::env::temp_dir().join(format!("fusion-folders-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&at).expect("made");
        Tmp(at)
    }

    fn ask(q: &str) -> Ask {
        Ask {
            by: By::Words,
            ..asked(&json!({"q": q}))
        }
    }

    #[test]
    fn a_folder_by_words() {
        let tmp = folder("words");
        let (home, code) = (tmp.0.join("home"), tmp.0.join("boat"));
        std::fs::create_dir_all(&home).expect("made");
        std::fs::create_dir_all(code.join("src")).expect("made");
        let write = |n: &str, t: &str| std::fs::write(code.join(n), t).expect("written");
        write(
            "src/tide.py",
            "import math\n\n\ndef height(hour):\n    \"\"\"How high the tide is.\"\"\"\n    return 3 + 2 * math.sin(hour)\n\n\ndef safe(hour, draught):\n    return height(hour) > draught + 0.5\n",
        );
        write(
            "notes.md",
            "# Mooring\n\nTie up on the north side.\n\n# Tides\n\nLeave two hours after the tide turns, or the draught is too much.\n",
        );
        write(".env", "TIDE_KEY=nothing\n");
        write("id_rsa", "tide\n");
        std::fs::write(code.join("tide.bin"), b"tide\0\0").expect("written");
        let folders = Folders::new(&[], &FileCaps::default(), &home)
            .with_chat(&[code.to_string_lossy().into_owned()], None);
        let look = |a: &Ask| find(&folders, &home, None, a).expect("looked").0;
        let at = |f: &Found| {
            f.hits
                .iter()
                .map(|h| format!("{}:{}", h.path, h.line))
                .collect::<Vec<_>>()
        };
        let f = look(&ask("tide draught"));
        // (notes this short are one piece)
        assert_eq!(at(&f)[0], "boat/notes.md:1", "{f:?}");
        assert!(
            !at(&f)
                .iter()
                .any(|p| p.contains("env") || p.contains("rsa") || p.contains("bin"))
        );
        assert_eq!(at(&look(&ask("\"north side\""))), ["boat/notes.md:1"]);
        // capitals don't matter in words; in a pattern they do
        assert_eq!(at(&look(&ask("TIDE Draught"))), at(&f));
        let capitals = Ask {
            pattern: true,
            ..ask("TIDE")
        };
        assert!(look(&capitals).hits.is_empty());
        let p = Ask {
            pattern: true,
            ..ask(r"def \w+\(hour, ")
        };
        assert_eq!(look(&p).hits.len(), 1);
        assert!(
            find(
                &folders,
                &home,
                None,
                &Ask {
                    pattern: true,
                    ..ask("(")
                }
            )
            .is_err()
        );
        let g = Ask {
            glob: "*.md".into(),
            ..ask("tide")
        };
        assert!(look(&g).hits.iter().all(|h| h.path.ends_with(".md")));
        // nothing outside the folder
        let out = Ask {
            within: "../home".into(),
            ..ask("tide")
        };
        assert!(find(&folders, &home, None, &out).is_err());
    }

    #[test]
    fn vectors_go_with_the_file_they_are_of() {
        let tmp = folder("vectors");
        let c = open(&tmp.0).expect("opened");
        let f = tmp.0.join("a.txt");
        std::fs::write(&f, "one").expect("written");
        let files = [f.clone()];
        assert_eq!(unread(&c, "m", &files).expect("read"), files);
        c.execute(
            "INSERT INTO files (path, model, stamp) VALUES (?, 'm', ?)",
            params![f.to_string_lossy(), stamp(&f)],
        )
        .expect("kept");
        for (line, v) in [(1, [1.0f32, 0.0]), (9, [0.0, 1.0])] {
            let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            c.execute(
                "INSERT INTO sections VALUES (1, ?, ?, ?)",
                params![line, line, b],
            )
            .expect("kept");
        }
        assert!(unread(&c, "m", &files).expect("read").is_empty());
        assert_eq!(unread(&c, "another", &files).expect("read").len(), 1);
        let these = HashSet::from([f.to_string_lossy().into_owned()]);
        let near = by_meaning(&c, "m", &[0.1, 0.9], &these, 5).expect("near");
        assert_eq!((near.len(), near[0].1), (1, 9));
        assert!(
            by_meaning(&c, "m", &[0.1, 0.9], &HashSet::new(), 5)
                .expect("near")
                .is_empty()
        );
        std::fs::write(&f, "one and two").expect("written");
        assert_eq!(
            unread(&c, "m", &files).expect("read").len(),
            1,
            "it changed"
        );
    }
}
