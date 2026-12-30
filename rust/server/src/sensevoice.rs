//! SenseVoice's emotion, sounds and language for each line (lines.py `listen_and_store`, meta_api.py
//! `listen`). The lines and what's kept of them are the catalogue's; hearing them is sherpa-onnx's, the
//! library the original runs, in this program (fusion_ml::sensevoice).

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_ml::sensevoice::SenseVoice;
use fusion_reads::activity::Entry;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, int, s};
use pycompat::{Dict, Py};

const SV_FILES: [&str; 2] = ["model.int8.onnx", "tokens.txt"];
const SR: usize = 16000;
const BATCH: usize = 16;

fn sv_dir(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
        .join("models")
        .join("sensevoice")
}

/// `sensevoice_ready()`: the model is here (sherpa-onnx is part of this program).
pub fn ready(api: &Api) -> bool {
    SV_FILES.iter().all(|f| sv_dir(api).join(f).is_file())
}

/// `ensure_sensevoice(log)`: the model (~240 MB, once), its lines to the job.
pub fn ensure(api: &Api, job: &Arc<Job>) -> Result<()> {
    fetch(api, &|m: &str| {
        job.add(dict([("type", s("log")), ("message", s(m))]));
    })
}

/// The model's files, downloaded where they aren't here yet.
fn fetch(api: &Api, log: &dyn Fn(&str)) -> Result<()> {
    // pinned: a fixed revision, each file's size and SHA-256 (fusion-ml `models`)
    for (f, id) in SV_FILES
        .into_iter()
        .zip(["sensevoice", "sensevoice-tokens"])
    {
        let p = sv_dir(api).join(f);
        if !p.metadata().is_ok_and(|m| m.is_file() && m.len() >= 1000) {
            log(&format!("downloading SenseVoice ({f})"));
            fusion_ml::models::get(id, &p, 1000, log)
                .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
        }
    }
    Ok(())
}

type Loaded = Mutex<Option<(Arc<Mutex<SenseVoice>>, fusion_memory::Resident)>>;

/// The recognizer, loaded once (`_recognizer`, two threads) and kept while Fusion's memory limit has room
/// for it (ADR-053).
static SV: Loaded = Mutex::new(None);

/// Let it go when the memory limit needs the room: not while it's listening.
fn unload() -> bool {
    let Ok(mut sv) = SV.try_lock() else {
        return false;
    };
    match sv.as_ref() {
        Some((r, _)) if Arc::strong_count(r) == 1 => {
            *sv = None;
            true
        }
        _ => false,
    }
}

/// The recognizer, loaded once and kept while the memory limit has room (the `asr.sensevoice` node uses it too).
pub fn recognizer(api: &Api) -> Result<Arc<Mutex<SenseVoice>>> {
    let lost = || PyError::new("RuntimeError", "SenseVoice stopped after an earlier error");
    if let Some((r, kept)) = SV.lock().map_err(|_| lost())?.as_ref() {
        kept.touch();
        return Ok(r.clone());
    }
    let d = sv_dir(api);
    let lease = fusion_memory::admit(
        "SenseVoice",
        fusion_memory::model_size(&d.join(SV_FILES[0]), 300 * fusion_memory::MIB),
        std::time::Duration::from_secs(15 * 60),
    )
    .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
    let mut held = SV.lock().map_err(|_| lost())?;
    if let Some((r, _)) = held.as_ref() {
        return Ok(r.clone());
    }
    let sv = SenseVoice::new(&d.join(SV_FILES[0]), &d.join(SV_FILES[1]), 2)
        .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
    let r = Arc::new(Mutex::new(sv));
    *held = Some((r.clone(), lease.keep(unload)));
    Ok(r)
}

/// `decode(path)`: the file as 16 kHz mono float samples, by ffmpeg.
fn decode(api: &Api, path: &str) -> Result<Vec<f32>> {
    let setting = api
        .cfg()
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default();
    let ff = fusion_reads::tools::need_ffmpeg(&setting)?;
    let out = Command::new(&ff)
        .args([
            "-v", "error", "-nostdin", "-i", path, "-vn", "-ac", "1", "-ar", "16000", "-f",
            "f32le", "-",
        ])
        .env("PATH", fusion_reads::tools::path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| fusion_config::path::os_error(&e, &ff))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let chars: Vec<char> = err.chars().collect();
        let tail: String = chars[chars.len().saturating_sub(200)..].iter().collect();
        return Err(PyError::new(
            "RuntimeError",
            format!("can't read the audio: {tail}"),
        ));
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect())
}

/// `listen(path, spans, progress)`: (idx, emotion, sounds, language) for each line span, 16 at a time.
fn listen(
    api: &Api,
    path: &str,
    spans: &[(Py, f64, f64)],
    progress: Option<&dyn Fn(i64, i64)>,
) -> Result<Vec<Py>> {
    let x = decode(api, path)?;
    let rec = recognizer(api)?;
    let mut out = Vec::with_capacity(spans.len());
    let total = i64::try_from(spans.len()).unwrap_or(i64::MAX);
    for (i, part) in spans.chunks(BATCH).enumerate() {
        let clips: Vec<&[f32]> = part
            .iter()
            .map(|(_, t0, t1)| {
                let a = (((t0 - 0.1) * SR as f64) as i64).max(0) as usize;
                let b = (((t1 + 0.1) * SR as f64) as i64).max(0) as usize;
                let (a, b) = (a.min(x.len()), b.min(x.len()));
                if b.saturating_sub(a) >= 1600 {
                    &x[a..b]
                } else {
                    &x[a..(a + 1600).min(x.len())]
                }
            })
            .collect();
        let heard = rec
            .lock()
            .map_err(|_| PyError::new("RuntimeError", "SenseVoice stopped after an earlier error"))?
            .listen(&clips)
            .map_err(|e| PyError::new("RuntimeError", e.to_string()))?;
        for ((idx, _, _), h) in part.iter().zip(heard) {
            let emo = if matches!(h.emotion.as_str(), "emo_unknown" | "unk" | "") {
                String::new()
            } else {
                h.emotion
            };
            let ev = if matches!(h.event.as_str(), "speech" | "" | "unk") {
                Py::List(vec![])
            } else {
                Py::List(vec![s(h.event)])
            };
            out.push(Py::List(vec![idx.clone(), s(emo), ev, s(h.lang)]));
        }
        if let Some(p) = progress {
            let done = i64::try_from((i + 1) * BATCH)
                .unwrap_or(i64::MAX)
                .min(total);
            p(done, total);
        }
    }
    Ok(out)
}

/// `listen_and_store(store, media_id, progress)`: each line's tags kept (line_tags); {lines, emotions, sounds}.
pub fn listen_and_store(api: &Api, st: &Store, mid: i64, job: Option<&Arc<Job>>) -> Result<Dict> {
    let m = db::one(st, "SELECT path FROM media WHERE id = ?", &[int(mid)])?;
    let path = m
        .and_then(|r| r.get_str("path").map(Py::to_str))
        .unwrap_or_default();
    if path.is_empty() || !std::path::Path::new(&path).is_file() {
        return Err(PyError::new(
            "LookupError",
            "the recording's file isn't there",
        ));
    }
    fusion_reads::vault::refuse(&path)?;
    let spans: Vec<(Py, f64, f64)> = db::rows(
        st,
        "SELECT idx, t0, t1 FROM segments WHERE media_id = ? AND t0 IS NOT NULL ORDER BY idx",
        &[int(mid)],
    )?
    .into_iter()
    .map(|r| {
        let f = |i: usize| r.get(i).and_then(fusion_reads::py::number).unwrap_or(0.0);
        (r.first().cloned().unwrap_or(Py::None), f(1), f(2))
    })
    .collect();
    let mut out = Dict::new();
    if spans.is_empty() {
        out.insert(s("lines"), int(0));
        return Ok(out);
    }
    let note = job.map(|j| {
        let j = j.clone();
        move |d: i64, t: i64| {
            j.add(dict([
                ("type", s("progress")),
                ("step", s("listening")),
                ("done", int(d)),
                ("total", int(t)),
            ]));
        }
    });
    let got = listen(
        api,
        &path,
        &spans,
        note.as_ref().map(|f| f as &dyn Fn(i64, i64)),
    )?;
    let (mut rows, mut emotions, mut sounds) = (Vec::new(), 0i64, 0i64);
    for g in &got {
        let Py::List(g) = g else { continue };
        let [idx, emo, ev, lang] = g.as_slice() else {
            continue;
        };
        let emo_s = emo.to_str();
        if emo.truthy() && emo_s != "neutral" {
            emotions += 1;
        }
        if ev.truthy() {
            sounds += 1;
        }
        let events = if ev.truthy() {
            s(db::dumps(ev))
        } else {
            Py::None
        };
        rows.push(vec![
            int(mid),
            idx.clone(),
            if emo.truthy() { emo.clone() } else { Py::None },
            events,
            lang.clone(),
        ]);
    }
    db::many(
        st,
        "INSERT INTO line_tags(media_id, idx, emotion, events, lang, method) VALUES (?, ?, ?, ?, ?, 'sensevoice') \
         ON CONFLICT(media_id, idx) DO UPDATE SET emotion = excluded.emotion, events = excluded.events, \
         lang = excluded.lang, method = excluded.method",
        &rows,
    )?;
    db::commit(st)?;
    out.insert(s("lines"), int(i64::try_from(got.len()).unwrap_or(0)));
    out.insert(s("emotions"), int(emotions));
    out.insert(s("sounds"), int(sounds));
    Ok(out)
}

/// How each line of a recording sounds: (speaker, start, end, feeling), '' where it isn't clear (ADR-222). What was
/// heard before is used (`line_tags`); nothing is written there, since those tags are the owner's to ask for.
pub fn feelings(api: &Api, st: &Store, mid: i64) -> Result<Vec<(String, f64, f64, String)>> {
    let rows = db::rows(
        st,
        "SELECT s.idx, s.t0, s.t1, s.speaker, t.emotion, t.media_id, m.path FROM segments s JOIN media m ON m.id = \
         s.media_id LEFT JOIN line_tags t ON t.media_id = s.media_id AND t.idx = s.idx WHERE s.media_id = ? AND s.t0 \
         IS NOT NULL ORDER BY s.idx",
        &[int(mid)],
    )?;
    let col = |r: &Vec<Py>, i: usize| r.get(i).cloned().unwrap_or(Py::None);
    let secs = |r: &Vec<Py>, i: usize| fusion_reads::py::number(&col(r, i)).unwrap_or(0.0);
    let word = |v: Py| v.str_value().unwrap_or("").to_string();
    let mut heard: Vec<String> = rows.iter().map(|r| word(col(r, 4))).collect();
    if rows.iter().any(|r| col(r, 5) == Py::None) {
        let path = rows.first().map(|r| word(col(r, 6))).unwrap_or_default();
        if path.is_empty() || !std::path::Path::new(&path).is_file() {
            return Err(PyError::new(
                "LookupError",
                "the recording's file isn't there",
            ));
        }
        fusion_reads::vault::refuse(&path)?;
        fetch(api, &|m: &str| log::info!("{m}"))?;
        let spans: Vec<(Py, f64, f64)> = rows
            .iter()
            .map(|r| (col(r, 0), secs(r, 1), secs(r, 2)))
            .collect();
        heard = listen(api, &path, &spans, None)?
            .into_iter()
            .map(|g| match g {
                Py::List(g) => g.get(1).map(|e| word(e.clone())).unwrap_or_default(),
                _ => String::new(),
            })
            .collect();
    }
    Ok(rows
        .iter()
        .zip(heard)
        .map(|(r, f)| (word(col(r, 3)), secs(r, 1), secs(r, 2), f))
        .collect())
}

/// POST /api/files/{id}/listen: a job hears each line (meta_api.py `listen`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if route != "POST /api/files/{id}/listen" {
        return None;
    }
    Some((|| {
        let mid = req.int_param("id")?;
        let a = api.clone();
        let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
            if !ready(&a) {
                job.add(dict([
                    ("type", s("note")),
                    ("text", s("getting SenseVoice (a 240 MB model, once)")),
                ]));
                ensure(&a, job)?;
            }
            let st = a.store()?;
            let res = listen_and_store(&a, &st, mid, Some(job))?;
            let mut detail = Dict::new();
            detail.insert(s("workflow"), s("sensevoice"));
            for (k, v) in res.iter() {
                detail.insert(k.clone(), v.clone());
            }
            a.log(&st, Entry::new("ai").media(mid).detail(Py::Dict(detail)));
            Ok(Py::Dict(res))
        });
        let job = jobs::new_job(api, "listen", "Emotions and sounds (SenseVoice)", work);
        Ok(Reply::ok(dict([("job", s(job.id.as_str()))])))
    })())
}
