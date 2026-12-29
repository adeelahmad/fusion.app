//! Runs the server starts itself and the queue's buttons: re-transcribing a recording (server.py
//! `retranscribe`), failed ones again, recordings added to the queue and reordered, ffmpeg looked for again,
//! the search indexes rebuilt (system_api.py `retry`, `add`, `queue`, `find_tools`, `catalogue_repair`).

use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Reply, Request};
use fusion_reads::db;
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, get_or_none as at, int, list, s};
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

const PREP_KEYS: [&str; 8] = [
    "prepare",
    "denoise",
    "enhance",
    "denoiser",
    "level",
    "silence",
    "vad",
    "vad_threshold",
];

/// prep.py PRESETS: a preset's own values.
fn preset(name: &str) -> Vec<(&'static str, Py)> {
    let b = Py::Bool;
    match name {
        "standard" => vec![
            ("prepare", b(true)),
            ("denoise", s("light")),
            ("enhance", s("off")),
            ("level", s("auto")),
            ("silence", s("auto")),
            ("vad", b(true)),
            ("vad_threshold", Py::Float(0.5)),
        ],
        "quiet" => vec![
            ("enhance", s("gtcrn")),
            ("level", s("strong")),
            ("silence", s("gentle")),
            ("vad_threshold", Py::Float(0.4)),
        ],
        "whispers" => vec![
            ("enhance", s("gtcrn")),
            ("level", s("whisper")),
            ("silence", s("gentle")),
            ("vad_threshold", Py::Float(0.3)),
        ],
        "noisy" => vec![("enhance", s("auto")), ("level", s("normal"))],
        "as_recorded" => vec![("prepare", b(false)), ("enhance", s("off"))],
        _ => Vec::new(),
    }
}

/// prep.py `flags`: the run's flags for these options (none for an empty set: the settings' own then).
pub fn prep_flags(prep: &Py) -> Vec<String> {
    let Ok(p) = crate::folders::prep_clean(prep) else {
        return Vec::new();
    };
    let mut values = Dict::new();
    for (k, v) in preset(&p.get_str("preset").map(Py::to_str).unwrap_or_default()) {
        values.insert(s(k), v);
    }
    for (k, v) in p.iter().filter(|(k, _)| k.to_str() != "preset") {
        values.insert(k.clone(), v.clone());
    }
    let mut out = Vec::new();
    for k in PREP_KEYS {
        let Some(v) = values.get_str(k) else {
            continue;
        };
        let flag = format!("--{}", k.replace('_', "-"));
        match v {
            Py::Bool(true) => out.push(flag),
            Py::Bool(false) => out.push(format!("--no-{}", k.replace('_', "-"))),
            Py::Float(x) => out.extend([
                flag,
                fusion_reads::pyfmt::format(&Py::Float(*x), "g").unwrap_or_default(),
            ]),
            other => out.extend([flag, other.to_str()]),
        }
    }
    out
}

/// A run of these files of its own (not the watcher's), as a job's work: its log lines and events go to the job.
pub(crate) fn own_run(
    me: &Arc<Runtime>,
    job: &Arc<Job>,
    paths: &[String],
    extra: &[String],
) -> Result<i64> {
    let ctx = fusion_nodes::nodes::Ctx {
        cfg: (*me.api.cfg()?).clone(),
        env: me.api.env.clone(),
        paths: me.api.paths.clone(),
    };
    let j = job.clone();
    let log: fusion_watch::Log =
        Arc::new(move |m: &str| j.add(dict([("type", s("log")), ("message", s(m))])));
    let j = job.clone();
    let on_event: fusion_watch::OnEvent = Arc::new(move |ev: Dict| j.add(Py::Dict(ev)));
    // (one in the vault is left as it is; asked for by itself, it says so)
    if let [one] = paths {
        fusion_reads::vault::refuse(one)?;
    }
    let mut left: Vec<String> = paths
        .iter()
        .filter(|p| fusion_reads::vault::refuse(p).is_ok())
        .cloned()
        .collect();
    if left.is_empty() {
        return Ok(0);
    }
    loop {
        // (paused: it waits here; one stopped by the pause carries on from what's saved)
        if !job.go_on() {
            return Ok(STOPPED);
        }
        let w = fusion_watch::Watcher::new(
            ctx.clone(),
            &[],
            log.clone(),
            Some(on_event.clone()),
            false,
        );
        let code = run_once(me, &w, &left, extra)?;
        let unfinished = w.take_unfinished();
        if w.is_paused() && !unfinished.is_empty() {
            left = unfinished;
            continue;
        }
        return Ok(code);
    }
}

/// A run stopped as Ctrl-C stops one.
const STOPPED: i64 = 130;

fn run_once(
    me: &Arc<Runtime>,
    w: &Arc<fusion_watch::Watcher>,
    paths: &[String],
    extra: &[String],
) -> Result<i64> {
    {
        let mut t = me.transcribing.lock().unwrap_or_else(|e| e.into_inner());
        for p in paths {
            t.insert(p.clone(), "running".into());
        }
    }
    let own = || me.own_runs.lock().unwrap_or_else(|e| e.into_inner());
    own().push(w.clone());
    // (paused since it was asked: the pause may have looked before this run was there)
    let code = if fusion_reads::rest::state().is_some() {
        w.put_down(crate::pause::SOON);
        w.put_back(paths);
        Ok(STOPPED)
    } else {
        me.rt.block_on(w.run_batch(paths, false, extra))
    };
    own().retain(|x| !Arc::ptr_eq(x, w));
    {
        let mut t = me.transcribing.lock().unwrap_or_else(|e| e.into_inner());
        for p in paths {
            t.remove(p);
        }
    }
    code
}

fn retranscribe(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let st = me.api.store()?;
    let Some(row) = db::one(
        &st,
        "SELECT path, name FROM media WHERE id = ?",
        &[int(mid)],
    )?
    else {
        return Err(PyError::new("KeyError", "no such file"));
    };
    let data = Py::Dict(if req.body.is_empty() {
        Dict::new()
    } else {
        req.json()?
    });
    crate::folders::prep_clean(at(&data, "prep"))?; // (what's wrong with them, said now)
    let mut extra = vec!["--overwrite".to_string()];
    if at(&data, "enhance").truthy() {
        extra.extend(["--enhance".to_string(), at(&data, "enhance").to_str()]);
    }
    extra.extend(prep_flags(at(&data, "prep")));
    let path = row.get_str("path").map(Py::to_str).unwrap_or_default();
    let name = row.get_str("name").map(Py::to_str).unwrap_or_default();
    let m = me.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let code = own_run(&m, job, std::slice::from_ref(&path), &extra)?;
        if code != 0 {
            return Err(PyError::new(
                "RuntimeError",
                format!("the run ended with code {code}"),
            ));
        }
        Ok(dict([("file_id", int(mid))]))
    });
    let job = jobs::new_job(
        &me.api,
        "transcribe",
        &format!("Re-transcribe {name}"),
        work,
    );
    Ok(Reply::ok(dict([("job", s(job.id.as_str()))])))
}

/// What a job transcribing the rest of these recordings does: one run of its own with `--fill-gaps`
/// (ADR-133): only what their lines don't cover yet is transcribed and merged in.
fn fill_job(me: &Arc<Runtime>, rows: Vec<Dict>, title: String) -> Result<Reply> {
    let path_of = |r: &Dict| r.get_str("path").map(Py::to_str).unwrap_or_default();
    let paths: Vec<String> = rows
        .iter()
        .map(path_of)
        .filter(|p| std::path::Path::new(p).is_file())
        .collect();
    let gone = i64::try_from(rows.len() - paths.len()).unwrap_or(0);
    if paths.is_empty() {
        return Err(value_error(if rows.is_empty() {
            "no recording is partly transcribed"
        } else {
            "their files can't be reached from here: connect the drive they're on and try again"
        }));
    }
    let ids: Vec<Py> = rows
        .iter()
        .map(|r| r.get_str("id").cloned().unwrap_or(Py::None))
        .collect();
    fusion_reads::logs::info(&format!(
        "transcribing the rest of {} recording(s) (from the app)",
        paths.len()
    ));
    let n = paths.len();
    let m = me.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let code = own_run(&m, job, &paths, &["--fill-gaps".to_string()])?;
        if code != 0 {
            return Err(PyError::new(
                "RuntimeError",
                format!("the run ended with code {code} (its log: System > Logs > runs)"),
            ));
        }
        Ok(dict([
            ("files", int(i64::try_from(n).unwrap_or(0))),
            ("file_ids", Py::List(ids.clone())),
        ]))
    });
    let job = jobs::new_job(&me.api, "transcribe", &title, work);
    Ok(Reply::ok(dict([
        ("job", s(job.id.as_str())),
        ("files", int(i64::try_from(n).unwrap_or(0))),
        ("unreachable", int(gone)),
    ])))
}

/// POST /api/files/{id}/transcribe-rest: transcribe what this recording's lines don't cover yet.
fn transcribe_rest(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let st = me.api.store()?;
    let Some(row) = db::one(
        &st,
        "SELECT m.id, m.path, m.name FROM media m JOIN results r ON r.media_id = m.id \
         WHERE m.id = ? AND r.kind = 'ok'",
        &[int(mid)],
    )?
    else {
        return Err(value_error(
            "this recording has no transcript yet: transcribe it first",
        ));
    };
    let name = row.get_str("name").map(Py::to_str).unwrap_or_default();
    fill_job(me, vec![row], format!("Transcribe the rest of {name}"))
}

/// POST /api/files/transcribe-rest: {ids: [...]} (those of them that have a transcript) or {all: true}
/// (every partly transcribed recording), as one background job.
fn transcribe_rest_many(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let d = Py::Dict(if req.body.is_empty() {
        Dict::new()
    } else {
        req.json()?
    });
    let st = me.api.store()?;
    let rows = if at(&d, "all").truthy() {
        fusion_reads::gaps::partial(&st, None, 0)?
    } else {
        let ids: Vec<Py> = match at(&d, "ids") {
            Py::List(v) => v
                .iter()
                .map(|x| {
                    fusion_reads::py::py_int(x)
                        .map(int)
                        .map_err(|e| PyError::parse(&e, "ValueError"))
                })
                .collect::<Result<_>>()?,
            _ => Vec::new(),
        };
        if ids.is_empty() {
            return Err(value_error("which recordings? (ids, or all)"));
        }
        let q = format!(
            "SELECT m.id, m.path, m.name FROM media m JOIN results r ON r.media_id = m.id \
             WHERE r.kind = 'ok' AND m.id IN ({})",
            vec!["?"; ids.len()].join(", ")
        );
        db::all(&st, &q, &ids)?
    };
    let n = rows.len();
    fill_job(
        me,
        rows,
        format!(
            "Transcribe the rest of {n} recording{}",
            if n == 1 { "" } else { "s" }
        ),
    )
}

/// GET /api/files/partial: the partly transcribed recordings (?limit=, default 500) and how many.
fn partial(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let st = me.api.store()?;
    let limit = req.int_query("limit", 500)?;
    let rows = fusion_reads::gaps::partial(&st, None, limit)?;
    Ok(Reply::ok(dict([
        ("count", int(fusion_reads::gaps::count(&st)?)),
        ("files", Py::List(rows.into_iter().map(Py::Dict).collect())),
    ])))
}

fn esc(x: &str) -> String {
    x.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Transcribe failed recordings again: {ids: [...]}, {folder} or {all: true}. With the watcher on they go first in
/// its queue; otherwise a run of their own starts (a job).
fn retry(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let st = me.api.store()?;
    let rows = if at(&d, "all").truthy() || at(&d, "folder").truthy() {
        // failed ones (kind: "invalid" for invalid source files, ADR-104; "all" for both)
        let kinds = match at(&d, "kind").to_str().as_str() {
            "invalid" => "('invalid')",
            "all" => "('failed', 'invalid')",
            _ => "('failed')",
        };
        let mut sql = format!(
            "SELECT m.id, m.path, m.remote FROM results r JOIN media m ON m.id = r.media_id WHERE r.kind IN {kinds}"
        );
        let mut args = Vec::new();
        if at(&d, "folder").truthy() {
            // those under one watched folder (a remote one: by where they came from)
            let folder = at(&d, "folder").to_str();
            let remote = folder.contains(':') && !std::path::Path::new(&folder).is_dir();
            let prefix = if remote {
                format!("{}/", folder.trim_end_matches('/'))
            } else {
                format!(
                    "{}{}",
                    folder.trim_end_matches(['/', '\\']),
                    std::path::MAIN_SEPARATOR
                )
            };
            sql.push_str(&format!(
                " AND {} LIKE ? ESCAPE '\\'",
                if remote { "m.remote" } else { "m.path" }
            ));
            args.push(s(format!("{}%", esc(&prefix))));
        }
        db::all(&st, &sql, &args)?
    } else {
        let ids: Vec<Py> = match at(&d, "ids") {
            Py::List(v) => v
                .iter()
                .map(|x| {
                    fusion_reads::py::py_int(x)
                        .map(int)
                        .map_err(|e| PyError::parse(&e, "ValueError"))
                })
                .collect::<Result<_>>()?,
            _ => Vec::new(),
        };
        if ids.is_empty() {
            return Err(value_error("which recordings? (ids, folder, or all)"));
        }
        let q = format!(
            "SELECT id, path, remote FROM media WHERE id IN ({})",
            vec!["?"; ids.len()].join(", ")
        );
        db::all(&st, &q, &ids)?
    };
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let path_of = |r: &Dict| r.get_str("path").map(Py::to_str).unwrap_or_default();
    let paths: Vec<String> = rows
        .iter()
        .map(path_of)
        .filter(|p| std::path::Path::new(p).is_file())
        .collect();
    // on a remote and not here (any more): the watcher fetches it again
    let far: Vec<String> = if w.is_some() {
        rows.iter()
            .filter(|r| {
                r.get_str("remote").is_some_and(Py::truthy)
                    && !std::path::Path::new(&path_of(r)).is_file()
            })
            .map(|r| r.get_str("remote").map(Py::to_str).unwrap_or_default())
            .collect()
    } else {
        Vec::new()
    };
    let gone = i64::try_from(rows.len() - paths.len() - far.len()).unwrap_or(0);
    if paths.is_empty() && far.is_empty() {
        return Err(value_error(if rows.is_empty() {
            "nothing failed"
        } else {
            "their files can't be reached from here"
        }));
    }
    fusion_reads::logs::info(&format!(
        "retrying {} failed recording(s) (from the app)",
        paths.len() + far.len()
    ));
    if let Some(w) = w {
        let all: Vec<String> = paths.iter().chain(&far).cloned().collect();
        fusion_reads::rest::asked();
        let n = w.by_hand(&all);
        let paused = w.status().get_str("paused").is_some_and(Py::truthy);
        return Ok(Reply::ok(dict([
            ("queued", int(i64::try_from(n).unwrap_or(0))),
            ("via", s("queue")),
            ("unreachable", int(gone)),
            ("paused", Py::Bool(paused)),
        ])));
    }
    let n = paths.len();
    let m = me.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let code = own_run(&m, job, &paths, &[])?;
        if code != 0 {
            return Err(PyError::new(
                "RuntimeError",
                format!("the run ended with code {code} (its log: System > Logs > runs)"),
            ));
        }
        Ok(dict([(
            "files",
            int(i64::try_from(paths.len()).unwrap_or(0)),
        )]))
    });
    let title = format!(
        "Transcribing {n} recording{} again",
        if n == 1 { "" } else { "s" }
    );
    let job = jobs::new_job(&me.api, "transcribe", &title, work);
    Ok(Reply::ok(dict([
        ("job", s(job.id.as_str())),
        ("via", s("job")),
        ("unreachable", int(gone)),
    ])))
}

fn watcher(me: &Runtime) -> Option<Arc<fusion_watch::Watcher>> {
    me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The files waiting for the next run: {order: [file, ...]} puts these first, {top: file}, {skip: [...]} takes
/// them out (not transcribed unless they change).
fn queue(me: &Runtime, req: &Request) -> Result<Reply> {
    let Some(w) = watcher(me) else {
        return Err(value_error("not watching"));
    };
    let data = Py::Dict(req.json()?);
    let strs = |v: &Py| match v {
        Py::List(x) => x.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let mut skipped = 0;
    if at(&data, "order").truthy() {
        w.reorder(&strs(at(&data, "order")));
    }
    if at(&data, "top").truthy() {
        w.reorder(&[at(&data, "top").to_str()]);
    }
    if at(&data, "skip").truthy() {
        skipped = w.skip(&strs(at(&data, "skip")));
    }
    Ok(Reply::ok(dict([
        ("queue", list(w.queue_view())),
        ("skipped", int(i64::try_from(skipped).unwrap_or(0))),
    ])))
}

/// {files: [path, ...]}: recordings (or folders of them) to transcribe next, first in the watcher's queue.
fn add(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let data = Py::Dict(req.json()?);
    let raw: Vec<String> = match at(&data, "files") {
        Py::List(v) => v
            .iter()
            .map(Py::to_str)
            .filter(|x| !pycompat::strip(x).is_empty())
            .collect(),
        _ => Vec::new(),
    };
    if raw.is_empty() {
        return Err(value_error(
            "files: the recordings (or folders) to transcribe",
        ));
    }
    let cfg = me.api.cfg()?;
    let wanted: Vec<String> = fusion_reads::py::iter_or_empty(Some(cfg.get("extensions")))?
        .iter()
        .map(|e| format!(".{}", e.to_str().to_lowercase().trim_start_matches('.')))
        .collect();
    let (mut files, mut missing) = (Vec::new(), Vec::new());
    for x in &raw {
        let p = std::path::PathBuf::from(fusion_config::path::expanduser(x, &me.api.env));
        if p.is_dir() {
            let mut found: Vec<String> = walk(&p)
                .into_iter()
                .filter(|q| {
                    let suffix = q
                        .extension()
                        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                        .unwrap_or_default();
                    let hidden = q.strip_prefix(&p).is_ok_and(|rel| {
                        rel.components()
                            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
                    });
                    wanted.contains(&suffix) && !hidden
                })
                .map(|q| q.to_string_lossy().into_owned())
                .collect();
            found.sort();
            files.extend(found);
        } else if p.is_file() {
            files.push(p.to_string_lossy().into_owned());
        } else {
            missing.push(s(x.as_str()));
        }
    }
    if files.is_empty() {
        return Err(value_error(if missing.is_empty() {
            "no recordings in those folders"
        } else {
            "those files can't be found here"
        }));
    }
    me.start_watch()?;
    let Some(w) = watcher(me) else {
        return Err(value_error("not watching"));
    };
    fusion_reads::rest::asked();
    let n = w.by_hand(&files);
    let by = match at(&data, "by") {
        v if v.truthy() => v.to_str(),
        _ => "the app".into(),
    };
    fusion_reads::logs::info(&format!("added {n} recording(s) to the queue (from {by})"));
    me.api.publish(&dict([
        ("type", s("watch.queue")),
        ("added", int(i64::try_from(n).unwrap_or(0))),
    ]));
    let paused = w.status().get_str("paused").is_some_and(Py::truthy);
    Ok(Reply::ok(dict([
        ("added", int(i64::try_from(n).unwrap_or(0))),
        ("missing", list(missing)),
        ("paused", Py::Bool(paused)),
        ("queue", list(w.queue_view())),
    ])))
}

/// Every file under a folder (`rglob("*")` and `is_file`).
fn walk(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out
}

/// Rebuild the search indexes from what they index (with pytts running; nothing is lost).
fn catalogue_repair(me: &Runtime) -> Result<Reply> {
    let db_path = fusion_reads::py::str_or_empty(me.api.cfg()?.get("db"));
    if db_path.is_empty() {
        return Err(PyError::new(
            "LookupError",
            "this Fusion runs without a catalogue",
        ));
    }
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let j = job.clone();
        let log = move |m: &str| j.add(dict([("type", s("note")), ("text", s(m))]));
        let done = fusion_catalogue::dbcare::rebuild_indexes(&db_path, None, &log)?;
        let after = fusion_catalogue::dbcare::check(&db_path, false)?;
        Ok(dict([
            ("rebuilt", Py::Dict(done)),
            ("after", Py::Dict(after)),
        ]))
    });
    let job = jobs::new_job(&me.api, "catalogue", "Rebuilding the search indexes", work);
    Ok(Reply::ok(dict([("job", s(job.id.as_str()))])))
}

pub fn route(me: &Arc<Runtime>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/files/{id}/retranscribe" => retranscribe(me, req),
        "POST /api/files/{id}/transcribe-rest" => transcribe_rest(me, req),
        "POST /api/files/transcribe-rest" => transcribe_rest_many(me, req),
        "GET /api/files/partial" => partial(me, req),
        "POST /api/failed/retry" => retry(me, req),
        "POST /api/watch/queue" => queue(me, req),
        "POST /api/watch/add" => add(me, req),
        "POST /api/tools/find" => me.api.cfg().map(|cfg| {
            fusion_reads::tools::forget(); // (after installing it: the login shell is asked afresh)
            Reply::ok(crate::system::tool_report(&cfg))
        }),
        "POST /api/catalogue/repair" => catalogue_repair(me),
        _ => return None,
    })
}

/// PUT /api/files/{id}/class for a recording skipped as music that is to be transcribed now (library_api.py
/// `set_class`, `_transcribe`): the class kept, then a run of its own without the speech check. None otherwise
/// (the reads crate answers it, and says what's wrong with a request).
pub fn set_class(api: &Arc<fusion_reads::api::Api>, req: &Request) -> Option<Result<Reply>> {
    use fusion_reads::audioclass as AC;
    let me = crate::runtime::get()?;
    let mid = req.int_param("id").ok()?;
    let d = req.json().ok()?;
    let cls = match d.get_str("class") {
        None | Some(Py::None) => None,
        Some(Py::Str(t)) if t.is_empty() || t == "auto" => None,
        Some(other) => Some(other.to_str()),
    };
    let st = api.store().ok()?;
    if !AC::needs_transcribing(&st, mid, cls.as_deref()).ok()? {
        return None;
    }
    Some((|| {
        let out = AC::choose(&st, mid, cls.as_deref())?;
        api.log(
            &st,
            fusion_reads::activity::Entry::new("edit")
                .media(mid)
                .detail(dict([("class", at(&out, "class").clone())])),
        );
        let m = me.clone();
        let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
            let st = m.api.store()?;
            let Some(row) = db::one(&st, "SELECT path FROM media WHERE id = ?", &[int(mid)])?
            else {
                return Err(PyError::new("KeyError", "no such file"));
            };
            let path = row.get_str("path").map(Py::to_str).unwrap_or_default();
            let extra = ["--overwrite".to_string(), "--no-classify".to_string()];
            let code = own_run(&m, job, std::slice::from_ref(&path), &extra)?;
            if code != 0 {
                return Err(PyError::new(
                    "RuntimeError",
                    format!("the run ended with code {code}"),
                ));
            }
            Ok(dict([("file_id", int(mid))]))
        });
        let job = jobs::new_job(
            api,
            "transcribe",
            &format!("Transcribe #{mid} (not music after all)"),
            work,
        );
        let mut out = match out {
            Py::Dict(d) => d,
            _ => Dict::new(),
        };
        out.insert(s("job"), s(job.id.as_str()));
        Ok(Reply::ok(Py::Dict(out)))
    })())
}
