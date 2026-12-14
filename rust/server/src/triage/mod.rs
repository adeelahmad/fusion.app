//! Failed files: the recordings whose last run failed (the catalogue's `results.kind = 'failed'`), looked into one by
//! one and as a batch - is the file there, 0 bytes, only in iCloud, can it be opened, does it read as audio, how far
//! did the run and its transcript get - grouped by why they failed; packed as they are into a tar streamed to an rclone
//! remote (with a manifest of what was found); and deleted from their watched folders only after two confirmations
//! the server checks itself (`delete.rs`). New in the Rust app: there is no Python original of these routes.
//!
//! Invalid source files (`results.kind = 'invalid'`, ADR-104: the file can't be decoded or holds 0 bytes) are listed
//! here too, each with its `kind`, and `kind=failed|invalid` keeps one or the other. Check moves a failed recording
//! whose sound it proves unreadable (or 0 bytes) to invalid.
//!
//! The failed recordings themselves stay as the app keeps them: not tried again by themselves, left out of lists
//! unless a Status is chosen, and Try again (POST /api/failed/retry) puts them first in the queue.

pub mod archive;
pub mod delete;
pub mod inspect;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::jobs::{self, Job};
use pycompat::Py;
use serde_json::{Value, json};

use inspect::{Item, Reason};

/// The routes: the list, one file, the audio check, the archive, and the delete's two steps (and calling one off).
pub const ROUTES: [&str; 7] = [
    "GET /api/triage",
    "GET /api/triage/files/{id}",
    "POST /api/triage/check",
    "POST /api/triage/archive",
    "POST /api/triage/delete/prepare",
    "POST /api/triage/delete/confirm",
    "POST /api/triage/delete/cancel",
];

/// The most a selection may hold (as forgetting and exporting take).
pub const MOST: usize = 20000;

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/triage" => list(api, req),
        "GET /api/triage/files/{id}" => req
            .int_param("id")
            .and_then(|id| inspect::detail(api, id))
            .map(ok),
        "POST /api/triage/check" => body(req).and_then(|d| check(api, &d)),
        "POST /api/triage/archive" => body(req).and_then(|d| archive::start(api, &d)),
        "POST /api/triage/delete/prepare" => {
            body(req).and_then(|d| delete::prepare(api, &d)).map(ok)
        }
        "POST /api/triage/delete/confirm" => {
            body(req).and_then(|d| delete::confirm(api, &d)).map(ok)
        }
        "POST /api/triage/delete/cancel" => body(req).map(|d| ok(delete::cancel(&d))),
        _ => return None,
    })
}

pub(crate) fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub(crate) fn ok(v: Value) -> Reply {
    Reply::ok(pycompat::from_json(&v))
}

/// The JSON object sent (none: an empty one).
pub(crate) fn body(req: &Request) -> Result<Value> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    Ok(pycompat::to_json(&Py::Dict(req.json()?)))
}

pub(crate) fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// Which of them: the reasons (any of), the watched folder ("-": in none), words in the path or name, and the kind
/// (failed, or invalid: an invalid source file).
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub reasons: Vec<Reason>,
    pub folder: Option<String>,
    pub q: Option<String>,
    pub kind: Option<String>,
}

/// The kinds Failed files lists: (id, label, help).
pub const KINDS: [(&str, &str, &str); 2] = [
    (
        "failed",
        "Failed in processing",
        "The file reads as sound; a step of the run went wrong. Try again, or see the error.",
    ),
    (
        fusion_catalogue::invalid::KIND,
        fusion_catalogue::invalid::LABEL,
        "The file itself is broken: it can't be decoded (damaged, cut short, a bad container) or holds 0 bytes. \
         Not counted as a failure.",
    ),
];

fn kind_of(raw: Option<&str>) -> Result<Option<String>> {
    match raw.map(str::trim).filter(|k| !k.is_empty() && *k != "all") {
        None => Ok(None),
        Some(k) if KINDS.iter().any(|(id, _, _)| *id == k) => Ok(Some(k.to_string())),
        Some(k) => Err(value_error(format!(
            "no such kind: {k} (failed, invalid or all)"
        ))),
    }
}

impl Filter {
    fn reasons_of(raw: &[String]) -> Result<Vec<Reason>> {
        let mut out = Vec::new();
        for id in raw
            .iter()
            .flat_map(|r| r.split(','))
            .map(str::trim)
            .filter(|r| !r.is_empty())
        {
            out.push(Reason::from_id(id).ok_or_else(|| {
                value_error(format!(
                    "no such reason: {id} (one of {})",
                    Reason::ALL.map(Reason::id).join(", ")
                ))
            })?);
        }
        Ok(out)
    }

    pub fn of_query(req: &Request) -> Result<Filter> {
        let raw: Vec<String> = req
            .query
            .iter()
            .filter(|(k, _)| k == "reason")
            .map(|(_, v)| v.clone())
            .collect();
        Ok(Filter {
            reasons: Filter::reasons_of(&raw)?,
            folder: req.q_given("folder").map(str::to_string),
            q: req.q_given("q").map(str::to_string),
            kind: kind_of(req.q_given("kind"))?,
        })
    }

    pub fn of_json(v: &Value) -> Result<Filter> {
        let raw: Vec<String> = match &v["reason"] {
            Value::String(t) => vec![t.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        let text = |k: &str| {
            v[k].as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        Ok(Filter {
            reasons: Filter::reasons_of(&raw)?,
            folder: text("folder"),
            q: text("q"),
            kind: kind_of(v["kind"].as_str())?,
        })
    }

    fn in_folder(&self, it: &Item) -> bool {
        match self.folder.as_deref() {
            None => true,
            Some("-") => it.folder.is_none(),
            Some(f) => it.folder.as_ref().is_some_and(|x| x.path == f),
        }
    }

    fn of_reason(&self, it: &Item) -> bool {
        self.reasons.is_empty() || self.reasons.contains(&it.reason)
    }

    fn of_kind(&self, it: &Item) -> bool {
        self.kind.as_ref().is_none_or(|k| *k == it.row.kind)
    }

    pub fn keeps(&self, it: &Item) -> bool {
        self.in_folder(it) && self.of_reason(it) && self.of_kind(it)
    }
}

/// What to act on: these ids, or every failed recording the filter keeps (less `except`).
#[derive(Debug, Clone)]
pub enum Pick {
    Ids(Vec<i64>),
    All {
        filter: Filter,
        except: HashSet<i64>,
    },
}

fn ids_in(v: &Value) -> Result<Vec<i64>> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) => a
            .iter()
            .map(|x| match x {
                Value::Number(n) => n
                    .as_i64()
                    .ok_or_else(|| value_error("ids are whole numbers")),
                Value::String(t) => t
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| value_error("ids are whole numbers")),
                _ => Err(value_error("ids are whole numbers")),
            })
            .collect(),
        _ => Err(value_error("ids: a list of recordings' ids")),
    }
}

pub fn pick_of(d: &Value) -> Result<Pick> {
    if d["all"] == true {
        let filter = Filter::of_json(&d["filter"])?;
        return Ok(Pick::All {
            filter,
            except: ids_in(&d["except"])?.into_iter().collect(),
        });
    }
    let mut ids = ids_in(&d["ids"])?;
    let mut seen = HashSet::new();
    ids.retain(|i| seen.insert(*i));
    if ids.is_empty() {
        return Err(value_error("which files? (ids, or all with a filter)"));
    }
    if ids.len() > MOST {
        return Err(value_error(format!("at most {MOST} at a time")));
    }
    Ok(Pick::Ids(ids))
}

/// The failed recordings picked, looked at now (ids that aren't failed recordings are left out: the caller can tell).
pub fn resolve(api: &Api, pick: &Pick) -> Result<Vec<Item>> {
    let st = api.store()?;
    let folders = inspect::folders(api, &st)?;
    let busy = inspect::busy(&st);
    let rows = match pick {
        Pick::Ids(ids) => inspect::failed_rows(&st, Some(ids), None)?,
        Pick::All { filter, .. } => inspect::failed_rows(&st, None, filter.q.as_deref())?,
    };
    let mut items: Vec<Item> = rows
        .into_iter()
        .map(|r| inspect::inspect(r, &folders, &busy))
        .collect();
    if let Pick::All { filter, except } = pick {
        items.retain(|it| filter.keeps(it) && !except.contains(&it.row.id));
        if items.len() > MOST {
            return Err(value_error(format!(
                "{} match: at most {MOST} at a time (narrow it down)",
                items.len()
            )));
        }
    }
    Ok(items)
}

fn sort(items: &mut [Item], how: &str) {
    match how {
        "oldest" => {
            items.sort_by(|a, b| a.row.at.unwrap_or(0.0).total_cmp(&b.row.at.unwrap_or(0.0)))
        }
        "largest" => items.sort_by_key(|it| std::cmp::Reverse(it.bytes())),
        "smallest" => items.sort_by_key(Item::bytes),
        "name" => items.sort_by_key(|a| a.row.name.to_lowercase()),
        "path" => items.sort_by(|a, b| a.row.path.cmp(&b.row.path)),
        _ => {} // newest first: as the catalogue gave them
    }
}

/// GET /api/triage: every failed recording, grouped by why (counts and sizes), these filters' page of them.
fn list(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let filter = Filter::of_query(req)?;
    let limit = usize::try_from(req.int_query("limit", 100)?.clamp(1, 1000)).unwrap_or(100);
    let offset = usize::try_from(req.int_query("offset", 0)?.max(0)).unwrap_or(0);
    let st = api.store()?;
    let folders = inspect::folders(api, &st)?;
    let busy = inspect::busy(&st);
    let all: Vec<Item> = inspect::failed_rows(&st, None, filter.q.as_deref())?
        .into_iter()
        .map(|r| inspect::inspect(r, &folders, &busy))
        .collect();
    let mut by_reason: HashMap<Reason, (usize, u64)> = HashMap::new();
    let mut by_folder: Vec<(Option<String>, usize, u64)> = Vec::new();
    let mut by_kind: HashMap<String, (usize, u64)> = HashMap::new();
    for it in &all {
        if filter.in_folder(it) && filter.of_reason(it) {
            let e = by_kind.entry(it.row.kind.clone()).or_default();
            e.0 += 1;
            e.1 += it.bytes();
        }
        if !filter.of_kind(it) {
            continue;
        }
        if filter.in_folder(it) {
            let e = by_reason.entry(it.reason).or_default();
            e.0 += 1;
            e.1 += it.bytes();
        }
        if filter.of_reason(it) {
            let key = it.folder.as_ref().map(|f| f.path.clone());
            match by_folder.iter_mut().find(|f| f.0 == key) {
                Some(f) => {
                    f.1 += 1;
                    f.2 += it.bytes();
                }
                None => by_folder.push((key, 1, it.bytes())),
            }
        }
    }
    let mut kept: Vec<Item> = all.into_iter().filter(|it| filter.keeps(it)).collect();
    sort(&mut kept, req.q("sort").unwrap_or("newest"));
    let total = kept.len();
    let bytes: u64 = kept.iter().map(Item::bytes).sum();
    let checked = kept.iter().filter(|it| it.audio.is_some()).count();
    let page: Vec<Value> = kept
        .iter()
        .skip(offset)
        .take(limit)
        .map(|it| {
            let outs = inspect::outputs(std::path::Path::new(&it.row.path));
            let mut v = it.view();
            v["transcript"] = json!(inspect::transcript_state(&outs));
            v
        })
        .collect();
    let reasons: Vec<Value> = Reason::ALL
        .iter()
        .map(|r| {
            let (n, b) = by_reason.get(r).copied().unwrap_or_default();
            json!({"id": r.id(), "label": r.label(), "help": r.help(), "count": n, "bytes": b})
        })
        .collect();
    by_folder.sort_by_key(|b| std::cmp::Reverse(b.1));
    let in_folders: Vec<Value> = by_folder
        .into_iter()
        .map(|(path, n, b)| {
            let f = path.as_ref().and_then(|p| folders.iter().find(|f| &f.path == p));
            json!({"path": path, "kind": f.map(|f| f.view()["kind"].clone()), "count": n, "bytes": b})
        })
        .collect();
    let cfg = api.cfg()?;
    let tools = inspect::tools(&cfg);
    let count = |kind: &str| {
        fusion_reads::db::scalar(
            &st,
            "SELECT COUNT(*) FROM results WHERE kind = ?",
            &[Py::Str(kind.into())],
        )
        .ok()
        .and_then(|v| fusion_reads::db::i(&v))
        .unwrap_or(0)
    };
    let all_failed = count("failed");
    let all_invalid = count(fusion_catalogue::invalid::KIND);
    let kinds: Vec<Value> = KINDS
        .iter()
        .map(|(id, label, help)| {
            let (n, b) = by_kind.get(*id).copied().unwrap_or_default();
            json!({"id": id, "label": label, "help": help, "count": n, "bytes": b})
        })
        .collect();
    // (?ids=1: every match's id, for what takes ids only, like Try again)
    let every: Value = if req.q("ids") == Some("1") {
        json!(kept.iter().map(|it| it.row.id).collect::<Vec<_>>())
    } else {
        Value::Null
    };
    Ok(ok(json!({
        "ids": every,
        "total": total,
        "bytes": bytes,
        "failed": all_failed,
        "invalid": all_invalid,
        "kinds": kinds,
        "checked": checked,
        "offset": offset,
        "limit": limit,
        "reasons": reasons,
        "folders": in_folders,
        "sources": folders.iter().map(inspect::Folder::view).collect::<Vec<_>>(),
        "items": page,
        "tools": {"ffprobe": tools.ffprobe, "ffmpeg": tools.ffmpeg},
    })))
}

/// POST /api/triage/check: the picked ones probed (their sound) and their remotes asked, as a job; the list shows what
/// was found until the files change.
fn check(api: &Arc<Api>, d: &Value) -> Result<Reply> {
    let pick = pick_of(d)?;
    let items = resolve(api, &pick)?;
    if items.is_empty() {
        return Err(value_error("none of those failed"));
    }
    let cfg = api.cfg()?;
    let tools = inspect::tools(&cfg);
    if tools.ffprobe.is_none() && tools.ffmpeg.is_none() {
        // None on the computer: download Fusion's (once), or say why not.
        fusion_reads::tools::need_ffmpeg(&fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")))?;
    }
    let n = items.len();
    let ids: Vec<i64> = items.iter().map(|it| it.row.id).collect();
    let a = api.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| check_all(&a, &ids, job));
    let job = jobs::new_job(api, "check", &format!("Checking {}", files(n)), work);
    Ok(ok(json!({"job": job.id, "count": n})))
}

fn check_all(api: &Arc<Api>, ids: &[i64], job: &Arc<Job>) -> Result<Py> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let items = resolve(api, &Pick::Ids(ids.to_vec()))?;
    let cfg = api.cfg()?;
    let tools = inspect::tools(&cfg);
    let home = fusion_reads::api::home(api);
    let total = items.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<Item>> = std::sync::Mutex::new(Vec::with_capacity(total));
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let c = inspect::rclone_ctx(&cfg, api, &home);
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total || job.is_cancelled() {
                        break;
                    }
                    let mut it = items[i].clone();
                    inspect::deepen(&mut it, &tools, Some(&c));
                    let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                    job.add(pycompat::from_json(&json!({"type": "progress", "step": "check", "done": n, "total": total,
                        "text": format!("{} of {total}: {} ({})", n, it.row.name, it.reason.label())})));
                    results.lock().unwrap_or_else(|e| e.into_inner()).push(it);
                }
            });
        }
    });
    let checked = results.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for it in &checked {
        *counts.entry(it.reason.id()).or_default() += 1;
    }
    let unreadable = checked
        .iter()
        .filter(|it| it.audio.as_ref().is_some_and(|p| !p.ok))
        .count();
    // a failed recording whose own file is now proven broken (no sound could be read from it, or 0 bytes) is an
    // invalid source file (ADR-104); one that reads fine stays as it is (Try again runs it)
    let broken: Vec<i64> = checked
        .iter()
        .filter(|it| it.row.kind == "failed" && proven_broken(it))
        .map(|it| it.row.id)
        .collect();
    let moved = mark_invalid(api, &broken)?;
    Ok(pycompat::from_json(
        &json!({"checked": checked.len(), "unreadable": unreadable, "reasons": counts,
        "invalid": moved}),
    ))
}

/// Its file is there and this computer may read it, and it is empty or no sound could be read from it.
fn proven_broken(it: &Item) -> bool {
    match it.reason {
        Reason::Empty => it.row.remote.is_empty() || it.remote.is_some(),
        Reason::Unreadable => {
            it.found.exists == Some(true)
                && it.found.readable == Some(true)
                && it.audio.as_ref().is_some_and(|p| !p.ok)
        }
        _ => false,
    }
}

/// Failed rows moved to invalid (still failed when written: a run may have finished since). How many moved.
fn mark_invalid(api: &Api, ids: &[i64]) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let st = api.store()?;
    let mut moved = 0;
    for chunk in ids.chunks(500) {
        let sql = format!(
            "UPDATE results SET kind = '{kind}', status = CASE WHEN status LIKE 'FAILED: %' THEN '{prefix}' || \
             substr(status, 9) ELSE status END WHERE kind = 'failed' AND media_id IN ({})",
            fusion_reads::db::marks(chunk.len()),
            kind = fusion_catalogue::invalid::KIND,
            prefix = fusion_catalogue::invalid::STATUS_PREFIX,
        );
        moved += st.with(|db| {
            let done = db.execute(&sql, &fusion_reads::db::ints(chunk))?;
            db.commit()?;
            Ok(done.rowcount.max(0) as usize)
        })?;
    }
    Ok(moved)
}
