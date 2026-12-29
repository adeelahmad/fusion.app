//! The rest of pytts/web/system_api.py that needs the server: failed recordings (their logs' excerpts, trying
//! them again), the performance charts, the log level.

use std::path::Path;

use fusion_config::{PyError, Result, settings as S};
use fusion_reads::api::{Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{dict, get_or_none as at, int, list, s};
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

const STAGES: [&str; 12] = [
    "decode",
    "quality",
    "restore",
    "prepare",
    "classify",
    "speech_check",
    "vad",
    "whisper",
    "diarize",
    "voiceprints",
    "translate",
    "tags",
];

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn rows(st: &fusion_catalogue::Store, sql: &str, args: &[Py]) -> Result<Vec<Dict>> {
    db::all(st, sql, args)
}

/// Recordings whose last run failed: why (the message), when, and the run log that tells it in full.
fn failed(me: &Runtime, req: &Request) -> Result<Reply> {
    let limit = req.int_query("limit", 200)?.clamp(1, 1000);
    let st = me.api.store()?;
    let found = rows(
        &st,
        "SELECT m.id, m.path, m.name, r.status, r.updated AS at, r.error IS NOT NULL AS has_trace FROM results r JOIN \
         media m ON m.id = r.media_id WHERE r.kind = 'failed' ORDER BY r.updated DESC LIMIT ?",
        &[int(limit)],
    )?;
    let total = db::one(
        &st,
        "SELECT COUNT(*) AS n FROM results WHERE kind = 'failed'",
        &[],
    )?
    .and_then(|r| r.get_str("n").cloned())
    .unwrap_or(int(0));
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let busy: Vec<String> = w
        .as_ref()
        .map(|w| w.in_progress().into_iter().map(|(p, _)| p).collect())
        .unwrap_or_default();
    let out: Vec<Py> = found
        .into_iter()
        .map(|mut r| {
            let path = r.get_str("path").map(Py::to_str).unwrap_or_default();
            let log = w
                .as_ref()
                .and_then(|w| w.file_log(&path))
                .map_or(Py::None, s);
            r.insert(s("log"), log);
            r.insert(s("queued"), Py::Bool(busy.contains(&path)));
            Py::Dict(r)
        })
        .collect();
    let mut reply = dict([("failed", list(out)), ("total", total)]);
    // invalid source files (ADR-104) aren't failures: only their count, and only when there are some
    let invalid = db::one(
        &st,
        "SELECT COUNT(*) AS n FROM results WHERE kind = 'invalid'",
        &[],
    )?
    .and_then(|r| r.get_str("n").and_then(db::i))
    .unwrap_or(0);
    if invalid > 0
        && let Py::Dict(d) = &mut reply
    {
        d.insert(s("invalid"), int(invalid));
    }
    Ok(Reply::ok(reply))
}

/// The run logs' folder (logs/runs).
fn runs_folder(me: &Runtime) -> Result<std::path::PathBuf> {
    let cfg = me.api.cfg()?;
    let dir = fusion_reads::logs::folder_for(
        &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
        &me.api.paths.home.to_string(),
        &me.api.env,
    );
    Ok(dir.join("runs"))
}

/// The lines of a run's log about this file (its error and traceback), from its run or the newest that has it.
fn excerpt(me: &Runtime, path: &str, log: Option<String>) -> Result<(Option<String>, Vec<String>)> {
    let folder = runs_folder(me)?;
    let names: Vec<String> = match log {
        Some(l) => vec![l],
        None => fusion_reads::logs::files(folder.parent().unwrap_or(&folder), "runs")
            .into_iter()
            .take(60)
            .map(|f| f.get_str("name").map(Py::to_str).unwrap_or_default())
            .collect(),
    };
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for n in names {
        let Ok(raw) = fusion_crypt::door::read(folder.join(&n)) else {
            continue;
        };
        let text = String::from_utf8_lossy(&raw);
        let lines: Vec<&str> = pycompat::splitlines(&text);
        let hits: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.contains(&name))
            .map(|(i, _)| i)
            .collect();
        if hits.is_empty() {
            continue;
        }
        let mut keep: Vec<usize> = hits
            .iter()
            .flat_map(|&i| i.saturating_sub(2)..(i + 40).min(lines.len()))
            .collect();
        keep.sort_unstable();
        keep.dedup();
        let mut out: Vec<String> = Vec::new();
        let mut last: Option<usize> = None;
        for i in keep {
            if last.is_some_and(|l| i != l + 1) && !out.is_empty() {
                out.push("…".into());
            }
            out.push(lines[i].to_string());
            last = Some(i);
        }
        let from = out.len().saturating_sub(400);
        return Ok((Some(n), out[from..].to_vec()));
    }
    Ok((None, Vec::new()))
}

fn failure(me: &Runtime, req: &Request) -> Result<Reply> {
    let mid = req.int_param("id")?;
    let st = me.api.store()?;
    let Some(mut r) = db::one(
        &st,
        "SELECT m.id, m.path, m.name, r.kind, r.status, r.error, r.updated AS at FROM media m JOIN results r ON \
         r.media_id = m.id WHERE m.id = ?",
        &[int(mid)],
    )?
    else {
        return Err(PyError::new("KeyError", "no such recording"));
    };
    let path = r.get_str("path").map(Py::to_str).unwrap_or_default();
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (log, lines) = excerpt(me, &path, w.and_then(|w| w.file_log(&path)))?;
    r.insert(s("log"), log.map_or(Py::None, s));
    r.insert(s("excerpt"), list(lines.into_iter().map(s).collect()));
    Ok(Reply::ok(Py::Dict(r)))
}

fn day_of(t: f64) -> String {
    pycompat::datetime::local_strftime("%Y-%m-%d", t)
}

/// For the charts: recordings done per day (files, hours of audio, hours of work), the last ones with how
/// fast each went and the time in each stage, and the run's progress and vitals over time.
fn performance(me: &Runtime, req: &Request) -> Result<Reply> {
    let days = req.int_query("days", 30)?.clamp(1, 366);
    let now = fusion_catalogue::clock::time();
    let since = now - days as f64 * 86400.0;
    let st = me.api.store()?;
    let found = rows(
        &st,
        "SELECT r.updated AS at, r.kind, r.timings, m.duration, m.name FROM results r JOIN media m ON m.id = r.media_id \
         WHERE r.updated >= ? AND r.kind IN ('ok', 'english', 'voices') ORDER BY r.updated",
        &[Py::Float(since)],
    )?;
    let mut daily: std::collections::HashMap<String, (i64, f64, f64)> =
        std::collections::HashMap::new();
    let mut recent: Vec<(Py, Vec<(String, f64)>)> = Vec::new();
    for r in &found {
        let r = Py::Dict(r.clone());
        let timings = match at(&r, "timings") {
            v if v.truthy() => pycompat::json_loads(&v.to_str()).unwrap_or(Py::None),
            _ => Py::None,
        };
        let mut stages: Vec<(String, f64)> = Vec::new();
        if let Py::Dict(t) = &timings {
            for (k, v) in t.iter() {
                let k = k.to_str();
                if matches!(v, Py::Int(_) | Py::Float(_))
                    && !k.starts_with("whisper_")
                    && !k.ends_with("_pieces")
                {
                    stages.push((k, fusion_reads::py::number(v).unwrap_or(0.0)));
                }
            }
        }
        let work: f64 = stages.iter().map(|(_, v)| v).sum();
        let at_t = fusion_reads::py::number(at(&r, "at")).unwrap_or(0.0);
        let duration = fusion_reads::py::number(at(&r, "duration")).unwrap_or(0.0);
        let d = daily.entry(day_of(at_t)).or_insert((0, 0.0, 0.0));
        d.0 += 1;
        d.1 += duration / 3600.0;
        d.2 += work / 3600.0;
        if !stages.is_empty() {
            let speed = if work != 0.0 {
                Py::Float(pycompat::round_float(duration / work, 2))
            } else {
                Py::None
            };
            let mut sd = Dict::new();
            for (k, v) in &stages {
                sd.insert(s(k.as_str()), Py::Float(*v));
            }
            let row = dict([
                ("name", at(&r, "name").clone()),
                ("at", at(&r, "at").clone()),
                ("audio_s", at(&r, "duration").clone()),
                ("work_s", Py::Float(pycompat::round_float(work, 1))),
                ("speed", speed),
                ("stages", Py::Dict(sd)),
            ]);
            recent.push((row, stages));
        }
    }
    let mut totals: Vec<(String, f64)> = Vec::new();
    for (_, stages) in &recent[recent.len().saturating_sub(200)..] {
        for (k, v) in stages {
            match totals.iter_mut().find(|(n, _)| n == k) {
                Some(t) => t.1 += v,
                None => totals.push((k.clone(), *v)),
            }
        }
    }
    let order = |k: &str| STAGES.iter().position(|x| *x == k).unwrap_or(99);
    totals.sort_by_key(|(k, _)| order(k)); // (stable, as sorted() is)
    let stages: Vec<Py> = totals
        .into_iter()
        .map(|(k, v)| {
            dict([
                ("stage", s(k)),
                ("seconds", Py::Float(pycompat::round_float(v, 1))),
            ])
        })
        .collect();
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (series, live) = match &w {
        Some(w) => {
            let (now_s, last_s) = w.series();
            let live = !now_s.is_empty();
            (if now_s.is_empty() { last_s } else { now_s }, live)
        }
        None => (Vec::new(), false),
    };
    let mut out_days = Vec::new();
    for i in (0..days).rev() {
        let day = day_of(now - i as f64 * 86400.0);
        let (files, audio, work) = daily.get(&day).copied().unwrap_or((0, 0.0, 0.0));
        out_days.push(dict([
            ("day", s(day)),
            ("files", int(files)),
            ("audio_h", Py::Float(pycompat::round_float(audio, 2))),
            ("work_h", Py::Float(pycompat::round_float(work, 2))),
        ]));
    }
    let recent: Vec<Py> = recent.into_iter().map(|(r, _)| r).collect();
    Ok(Reply::ok(dict([
        ("daily", list(out_days)),
        (
            "recent",
            list(recent[recent.len().saturating_sub(60)..].to_vec()),
        ),
        ("stages", list(stages)),
        (
            "series",
            list(series[series.len().saturating_sub(720)..].to_vec()),
        ),
        ("live", Py::Bool(live)),
    ])))
}

fn level(me: &Runtime, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let name =
        pycompat::strip(&data.get_str("level").map_or(String::new(), Py::to_str)).to_lowercase();
    if !["debug", "info", "warning", "error"].contains(&name.as_str()) {
        return Err(value_error(
            "log level is one of debug, info, warning, error",
        ));
    }
    if data.get_str("save").is_none_or(Py::truthy) {
        S::set_config_values(&dict([("log_level", s(name.as_str()))]), &me.api.paths)?;
    }
    let got = fusion_reads::logs::set_level(&name)?;
    fusion_reads::logs::info(&format!("log level: {got} (from the app)"));
    Ok(Reply::ok(dict([
        ("level", s(got)),
        ("debug", Py::Bool(fusion_reads::logs::debug_on())),
    ])))
}

const SETTINGS: [(&str, &[&str]); 10] = [
    (
        "watcher",
        &[
            "watch_interval",
            "watch_settle",
            "watch_batch_files",
            "watch_only_known_voices",
            "watch_on_start",
            "watch_skip",
            "watch_args",
        ],
    ),
    (
        "run",
        &[
            "workers",
            "cpu_workers",
            "translate_workers",
            "threads",
            "worker_memory_gb",
            "device",
            "model",
            "language",
            "diarize",
            "translate",
            "checkpoint_minutes",
        ],
    ),
    (
        "nodes",
        &[
            "node_enabled",
            "node_name",
            "node_sync_seconds",
            "node_defer_minutes",
            "node_weight",
            "node_port",
            "node_inbox",
        ],
    ),
    ("sender", &["node_inbox"]),
    (
        "copier",
        &["archive_store", "archive_layout", "archive_outputs"],
    ),
    (
        "ai",
        &[
            "ai_concurrent",
            "ai_per_minute",
            "ai_retries",
            "ai_retry_forever",
            "ai_backoff_max",
            "ai_call_timeout",
            "ai_timeout",
        ],
    ),
    ("search", &["search_engine", "sonic_bin", "sonic_port"]),
    ("api", &["api_port", "log_level", "log_dir", "activity"]),
    ("ui", &["web_host", "web_port"]),
    ("", &[]),
];

/// ffmpeg and ffprobe: where they are and how they were found (audio.py `tool_report`).
pub fn tool_report(cfg: &fusion_config::Settings) -> Py {
    let setting = fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path"));
    let (path, how) = fusion_reads::tools::locate("ffmpeg", &setting);
    let (set_to, bad) = fusion_reads::tools::from_setting("ffmpeg", &setting);
    let ffmpeg = dict([
        ("path", path.clone().map_or(Py::None, s)),
        ("how", s(if path.is_some() { how } else { String::new() })),
        (
            "missing",
            if path.is_some() {
                Py::None
            } else {
                s(fusion_reads::tools::ffmpeg_missing())
            },
        ),
        ("setting", if bad.is_empty() { Py::None } else { s(bad) }),
    ]);
    let sibling = |f: &str| {
        let p = Path::new(f);
        let ext = p
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        let sib = p.with_file_name(format!("ffprobe{ext}"));
        sib.is_file().then(|| sib.to_string_lossy().into_owned())
    };
    let probe = set_to
        .as_deref()
        .and_then(sibling)
        .or_else(|| fusion_reads::tools::find("ffprobe", ""))
        .or_else(|| path.as_deref().and_then(sibling));
    let ffprobe = dict([
        ("path", probe.clone().map_or(Py::None, s)),
        (
            "missing",
            if probe.is_some() {
                Py::None
            } else {
                s(
                    "ffprobe wasn't found (Fusion reads what ffmpeg -i prints instead, which knows less about a file)",
                )
            },
        ),
    ]);
    dict([("ffmpeg", ffmpeg), ("ffprobe", ffprobe)])
}

/// This process's memory (MB), as psutil's rss.
fn memory_mb() -> Py {
    fusion_config::ports::rss(std::process::id()).map_or(Py::None, |bytes| {
        int((bytes as f64 / 1_048_576.0).round() as i64)
    })
}

fn overview(me: &Runtime) -> Result<Reply> {
    let cfg = me.api.cfg()?;
    let st_db = me.api.store()?;
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let wst = w.as_ref().map(|w| w.status());
    let num = |k: &str| fusion_reads::py::py_int(cfg.get(k)).unwrap_or(0);
    let ui = u16::try_from(num("web_port"))
        .ok()
        .and_then(fusion_config::ports::holder)
        .map_or(Py::None, |h| {
            let can = !cfg!(windows) && h.pytts == "ui";
            dict([
                ("pid", int(i64::from(h.pid))),
                ("role", s(h.pytts)),
                ("port", int(num("web_port"))),
                ("can_restart", Py::Bool(can)),
                ("log", s("ui.log")),
            ])
        });
    let mut status_view = wst.clone();
    if let Some(v) = status_view.as_mut() {
        v.remove_str("recent");
    }
    let run = match wst.as_ref().and_then(|x| x.get_str("running")) {
        Some(Py::Dict(r)) => {
            let mut r = r.clone();
            if r.get_str("pid").is_none() {
                r.insert(s("pid"), Py::None);
            }
            Py::Dict(r)
        }
        _ => Py::None,
    };
    let mut runs: Vec<Py> = w
        .as_ref()
        .map(|w| w.run_logs())
        .unwrap_or_default()
        .into_iter()
        .take(15)
        .map(Py::Dict)
        .collect();
    if runs.is_empty() {
        let logs = fusion_reads::logs::folder_for(
            &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
            &me.api.paths.home.to_string(),
            &me.api.env,
        );
        runs = fusion_reads::logs::files(&logs, "runs")
            .into_iter()
            .take(15)
            .map(|f| {
                let f = Py::Dict(f);
                dict([
                    ("log", at(&f, "name").clone()),
                    ("started", at(&f, "modified").clone()),
                    ("size", at(&f, "size").clone()),
                ])
            })
            .collect();
    }
    let svc = me.rt.block_on(me.nodes.running());
    let syncing: Vec<Py> = svc
        .as_ref()
        .map(|n| {
            n.syncing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(k, _)| s(k.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let nodes = dict([
        ("on", Py::Bool(svc.is_some())),
        ("enabled", Py::Bool(cfg.get("node_enabled").truthy())),
        (
            "listening",
            Py::Bool(svc.as_ref().is_some_and(|n| n.listening())),
        ),
        ("port", int(num("node_port"))),
        ("syncing", list(syncing)),
        ("log", s("api.log")),
    ]);
    let mut counts = Dict::new();
    if fusion_nodes::sends::ensure(&st_db).is_ok() {
        for r in db::all(
            &st_db,
            "SELECT status, COUNT(*) AS n FROM node_sends GROUP BY status",
            &[],
        )
        .unwrap_or_default()
        {
            let r = Py::Dict(r);
            counts.insert(at(&r, "status").clone(), at(&r, "n").clone());
        }
    }
    let snd = me.sender.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let sender = dict([
        ("on", Py::Bool(snd.as_ref().is_some_and(|x| x.running()))),
        (
            "current",
            snd.as_ref()
                .and_then(|x| x.current.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .map_or(Py::None, Py::Dict),
        ),
        (
            "last",
            Py::Dict(
                snd.as_ref()
                    .map(|x| x.last.lock().unwrap_or_else(|e| e.into_inner()).clone())
                    .unwrap_or_default(),
            ),
        ),
        ("counts", Py::Dict(counts)),
        ("log", s("api.log")),
    ]);
    let cp = me
        .storage
        .copier
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let copier = dict([
        ("on", Py::Bool(cp.as_ref().is_some_and(|c| c.running()))),
        (
            "store",
            s(pycompat::strip(&fusion_reads::py::str_or_empty(
                cfg.get("archive_store"),
            ))),
        ),
        (
            "last",
            Py::Dict(cp.as_ref().map(|c| c.last()).unwrap_or_default()),
        ),
        ("log", s("api.log")),
    ]);
    let folder = fusion_reads::logs::folder().unwrap_or_else(|| {
        fusion_reads::logs::folder_for(
            &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
            &me.api.paths.home.to_string(),
            &me.api.env,
        )
    });
    let logging = dict([
        ("level", s(fusion_reads::logs::level().name())),
        ("folder", s(folder.to_string_lossy())),
        ("debug", Py::Bool(fusion_reads::logs::debug_on())),
    ]);
    let mut ai = fusion_reads::llmgate::GATE.view();
    match fusion_reads::llm::Client::from_settings(&cfg) {
        Ok(c) => {
            fusion_reads::py::set(&mut ai, "provider", s(c.provider.as_str()));
            fusion_reads::py::set(&mut ai, "model", s(c.model.as_str()));
            fusion_reads::py::set(&mut ai, "problem", s(c.problem()));
        }
        Err(e) => fusion_reads::py::set(&mut ai, "problem", s(PyError::from(e).message)),
    }
    let queue = w.as_ref().map(|w| w.queue_view()).unwrap_or_default();
    let in_run = match wst.as_ref().and_then(|x| x.get_str("running")) {
        Some(Py::Dict(r)) => r
            .get_str("list")
            .cloned()
            .unwrap_or_else(|| list(Vec::new())),
        _ => list(Vec::new()),
    };
    let mut settings = Dict::new();
    for (k, v) in SETTINGS.iter().filter(|(k, _)| !k.is_empty()) {
        settings.insert(s(*k), list(v.iter().map(|x| s(*x)).collect()));
    }
    let api = dict([
        ("pid", int(i64::from(std::process::id()))),
        ("version", s(fusion_config::VERSION)),
        ("started", Py::Float(me.started)),
        ("memory_mb", memory_mb()),
        (
            "supervised",
            Py::Bool(me.api.env.non_empty("PYTTS_SUPERVISOR").is_some()),
        ),
        ("port", int(i64::from(me.port))),
        // the original named its Python here; Fusion runs none (the single binary, unit SB)
        ("python", Py::None),
        ("log", s("api.log")),
    ]);
    Ok(Reply::ok(dict([
        ("api", api),
        ("ui", ui),
        (
            "watcher",
            dict([
                ("on", Py::Bool(w.is_some())),
                ("status", status_view.map_or(Py::None, Py::Dict)),
                ("log", s("api.log")),
            ]),
        ),
        ("run", run),
        ("runs", list(runs)),
        ("nodes", nodes),
        ("sender", sender),
        ("copier", copier),
        ("logging", logging),
        ("pause", me.pausing.status()),
        ("ai", ai),
        ("search", crate::watch::search_status(me)?),
        ("tools", tool_report(&cfg)),
        ("queue", list(queue)),
        ("in_run", in_run),
        ("settings", Py::Dict(settings)),
    ])))
}

const WORKERS: [&str; 9] = [
    "watcher", "run", "nodes", "copier", "sender", "ai", "search", "api", "ui",
];

/// The System page's buttons: a worker started, stopped, restarted, paused, resumed, or told to go now.
fn act(me: &Runtime, req: &Request) -> Result<Reply> {
    let (worker, action) = (
        req.param("worker").to_string(),
        req.param("action").to_string(),
    );
    if !WORKERS.contains(&worker.as_str()) {
        return Err(PyError::new("KeyError", format!("no worker {worker}")));
    }
    fusion_reads::logs::info(&format!("system: {action} {worker} (from the app)"));
    let w = me.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let cfg = me.api.cfg()?;
    let store = fusion_reads::py::str_or_empty(cfg.get("archive_store"));
    let rt = crate::runtime::get();
    match worker.as_str() {
        "watcher" => match action.as_str() {
            "pause" | "resume" | "drain" => {
                let Some(w) = w else {
                    return Err(value_error("not watching"));
                };
                match action.as_str() {
                    "pause" => w.pause(),
                    "resume" if me.pausing.active() => {
                        me.pausing.resume("from the app"); // one pause: resuming the watcher resumes the node
                    }
                    "resume" => w.resume(),
                    _ => w.drain(), // the run going finishes; then paused
                }
            }
            "stop" | "restart" | "start" | "now" => {
                if matches!(action.as_str(), "stop" | "restart") {
                    me.rt
                        .block_on(me.stop_watch(std::time::Duration::from_secs(20)));
                }
                if action != "stop"
                    && let Some(rt) = &rt
                {
                    rt.start_watch()?;
                    if let Some(w) = rt.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                        w.poke();
                    }
                }
            }
            _ => {
                return Err(value_error(
                    "the watcher can start, stop, restart, pause, resume, drain or look now",
                ));
            }
        },
        "run" => {
            let Some(w) = w.filter(|w| w.run_going()) else {
                return Err(value_error("no run going"));
            };
            match action.as_str() {
                // stopped, its memory given back; it carries on from what's saved after Resume
                "pause" => w.put_down(crate::pause::SOON),
                "resume" => {
                    if me.pausing.active() {
                        me.pausing.resume("from the app");
                    } else {
                        w.resume();
                    }
                }
                "stop" | "drain" => w.drain_run(true), // the files on the GPU finish, the rest wait
                "restart" => w.drain_run(false),       // the same, and a new run starts right away
                "kill" => {
                    w.drain();
                    w.kill_run();
                }
                _ => {
                    return Err(value_error(
                        "a run can pause, resume, drain, restart, stop or be stopped now (kill)",
                    ));
                }
            }
        }
        "nodes" => match action.as_str() {
            "now" => me
                .rt
                .block_on(async { me.nodes.ready().await.map(|svc| svc.poke()) })?,
            "restart" | "stop" | "start" => me.rt.block_on(async {
                if action != "start" {
                    me.nodes.stop().await;
                }
                if action != "stop" {
                    me.nodes.start().await?;
                }
                Ok::<(), PyError>(())
            })?,
            _ => return Err(value_error("nodes can start, stop, restart or sync now")),
        },
        "copier" => {
            let old = me
                .storage
                .copier
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if matches!(action.as_str(), "restart" | "stop")
                && let Some(c) = old
            {
                me.rt.block_on(c.stop());
            }
            if matches!(action.as_str(), "restart" | "start") {
                let h = me.here()?;
                let m = rt.as_ref().map(std::sync::Arc::downgrade);
                let say: fusion_stores::copies::Log = std::sync::Arc::new(move |t: &str| {
                    if let Some(me) = m.as_ref().and_then(std::sync::Weak::upgrade) {
                        me.note(t);
                    }
                });
                let c = fusion_stores::copies::Copier::new(
                    h.cfg.clone(),
                    h.env.clone(),
                    h.home.clone(),
                    say,
                    300.0,
                );
                if me.pausing.active() {
                    c.pause(false);
                }
                *me.storage.copier.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
            }
            if matches!(action.as_str(), "restart" | "start" | "now") {
                if pycompat::strip(&store).is_empty() {
                    return Err(value_error(
                        "no default store set (Storage > Default store)",
                    ));
                }
                if let Some(c) = me
                    .storage
                    .copier
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                {
                    me.rt.block_on(async { c.poke() });
                }
            }
        }
        "sender" => {
            let old = me.sender.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if matches!(action.as_str(), "restart" | "stop")
                && let Some(s) = old.clone()
            {
                me.rt.block_on(s.stop());
            }
            if matches!(action.as_str(), "restart" | "start" | "now") {
                if let Some(s) = me.sender.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                    if me.pausing.active() {
                        s.pause(false);
                    }
                    me.rt.block_on(async { s.poke() });
                }
            } else if action != "stop" {
                return Err(value_error("sending can start, stop, restart or go now"));
            }
        }
        "ai" => {
            let body = if req.body.is_empty() {
                Dict::new()
            } else {
                req.json()?
            };
            let ticket = match body.get_str("id") {
                None | Some(Py::None) => None,
                Some(v) => Some(
                    u64::try_from(fusion_reads::py::py_int(v).map_err(value_error)?).unwrap_or(0),
                ),
            };
            let gate = &fusion_reads::llmgate::GATE;
            match action.as_str() {
                "now" => {
                    return Ok(Reply::ok(dict([(
                        "tried",
                        int(i64::try_from(gate.try_now(ticket)).unwrap_or(0)),
                    )])));
                }
                "cancel" => {
                    if !ticket.is_some_and(|t| gate.cancel(t)) {
                        return Err(PyError::new("KeyError", "no such call waiting"));
                    }
                }
                "pause" => gate.pause(true),
                "resume" => gate.pause(false),
                _ => {
                    return Err(value_error(
                        "AI calls can be tried now, cancelled while waiting, paused or resumed",
                    ));
                }
            }
        }
        "search" => {
            if !fusion_reads::near::wanted(&cfg) {
                return Err(value_error(
                    "search_engine is sqlite: words as written only (Settings > Search)",
                ));
            }
            match action.as_str() {
                "now" | "reindex" | "restart" | "start" => {
                    fusion_reads::near::rebuild(&me.api.store()?)?;
                }
                _ => {
                    return Err(value_error(
                        "the spelling index can look now or index again",
                    ));
                }
            }
        }
        "api" => {
            if action != "restart" {
                return Err(value_error("the API can restart"));
            }
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(400));
                crate::ask_restart();
            });
        }
        _ => {
            if action != "restart" {
                return Err(value_error("the web app can restart"));
            }
            restart_ui(&cfg)?;
        }
    }
    Ok(Reply::ok(dict([
        ("ok", Py::Bool(true)),
        ("worker", s(worker)),
        ("action", s(action)),
    ])))
}

/// The web app's own service (pytts ui) asked to start again (SIGUSR2).
fn restart_ui(cfg: &fusion_config::Settings) -> Result<()> {
    if cfg!(windows) {
        return Err(value_error("on Windows, restart fusion serve itself"));
    }
    let port = fusion_reads::py::py_int(cfg.get("web_port")).unwrap_or(0);
    let h = u16::try_from(port)
        .ok()
        .and_then(fusion_config::ports::holder)
        .filter(|h| h.pytts == "ui");
    let Some(h) = h else {
        return Err(value_error(
            "the web app isn't running as its own service here (fusion ui)",
        ));
    };
    #[cfg(unix)]
    {
        let pid = nix::unistd::Pid::from_raw(i32::try_from(h.pid).unwrap_or(0));
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGUSR2)
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
    }
    #[cfg(not(unix))]
    let _ = h;
    Ok(())
}

/// GET /api/logs/bundle (system_api.py `bundle`, logs.py `bundle`): one zip - every log (its last 2 MB), the
/// last ten runs' logs, and about.json (versions, platform, the settings with keys and tokens left out, what
/// the System page shows) - to send when asking for help.
fn bundle(me: &Runtime) -> Result<Reply> {
    let cfg = me.api.cfg()?;
    let dir = fusion_reads::logs::folder_for(
        &fusion_reads::py::str_or_empty(cfg.get("log_dir")),
        &me.api.paths.home.to_string(),
        &me.api.env,
    );
    let workers = match overview(me) {
        Ok(Reply::Json { body, .. }) => body,
        Ok(_) => Py::None,
        Err(e) => s(format!(
            "{}: {}",
            e.kind.rsplit('.').next().unwrap_or(e.kind),
            e.message
        )),
    };
    let mut extra = Dict::new();
    extra.insert(s("workers"), workers);
    let about = fusion_reads::logs::about(&dir);
    let body = fusion_reads::logs::bundle(&dir, about, &cfg.as_dict(), extra)?;
    let name = fusion_catalogue::clock::strftime("pytts-logs-%Y%m%d-%H%M.zip");
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "application/zip".into()),
            (
                "Content-Disposition".into(),
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        body,
    })
}

pub fn route(me: &Runtime, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/logs/bundle" => bundle(me),
        "GET /api/system" => overview(me),
        "POST /api/system/{worker}/{action}" => act(me, req),
        "GET /api/failed" => failed(me, req),
        "GET /api/failed/{id}" => failure(me, req),
        "GET /api/system/performance" => performance(me, req),
        "PUT /api/logs/level" => level(me, req),
        _ => return None,
    })
}
