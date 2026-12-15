//! archive_api.py's batch work that needs the server: exports (the zip, then its download), re-processing
//! (reprocess.py: the files next to the recordings, voices matched again, waveforms, a run of their own, AI
//! summaries, SenseVoice) and recordings left out of the catalogue.

use std::path::PathBuf;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::activity::Entry;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::export as X;
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, get_or_none as at, int, s};
use pycompat::{Dict, Py};

use crate::runtime::Runtime;

/// reprocess.py ACTIONS.
pub const ACTIONS: [&str; 7] = [
    "files",
    "voices",
    "waveforms",
    "transcribe",
    "rest",
    "summary",
    "emotions",
];

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// `EXPORTS`: where export zips wait to be downloaded.
fn exports(api: &Api) -> PathBuf {
    fusion_reads::api::home(api).join("exports")
}

fn count(n: usize) -> Py {
    int(i64::try_from(n).unwrap_or(i64::MAX))
}

fn recordings(n: usize) -> String {
    format!("{n} recording{}", if n == 1 { "" } else { "s" })
}

fn setting(api: &Api, k: &str) -> String {
    api.cfg()
        .map(|c| fusion_reads::py::str_or_empty(c.get(k)))
        .unwrap_or_default()
}

pub fn route(me: &Arc<Runtime>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/export" => export(me, req),
        "GET /api/exports/{name}" => download_export(&me.api, req),
        "POST /api/forget" => forget(&me.api, req),
        "POST /api/reprocess" => reprocess(me, req),
        _ => return None,
    })
}

/// Strings of `d.get(k) or default`, as `[f for f in ... if f in X]` keeps them (a string is its letters).
fn strings_of(v: &Py, default: &[&str]) -> Result<Vec<String>> {
    if !v.truthy() {
        return Ok(default.iter().map(|x| (*x).to_string()).collect());
    }
    match v {
        Py::List(items) => Ok(items
            .iter()
            .filter_map(|x| match x {
                Py::Str(t) => Some(t.clone()),
                _ => None,
            })
            .collect()),
        Py::Str(t) => Ok(t.chars().map(String::from).collect()),
        Py::Dict(d) => Ok(d
            .iter()
            .filter(|&(k, _)| matches!(k, Py::Str(_)))
            .map(|(k, _)| k.to_str())
            .collect()),
        other => Err(PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

fn export(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let api = &me.api;
    let d = req.json()?;
    let st = api.store()?;
    let ids = fusion_reads::archive_api::ids_of(&st, &d, 20000)?;
    let formats: Vec<String> = strings_of(at(&Py::Dict(d.clone()), "formats"), &["txt", "md"])?
        .into_iter()
        .filter(|f| X::TEXT_FORMATS.contains(&f.as_str()))
        .collect();
    let audio = d.get_str("audio").cloned().unwrap_or_else(|| s("none"));
    let title = match d.get_str("title") {
        Some(t) if t.truthy() => fusion_reads::graph::pstr(t),
        _ => "fusion export".to_string(),
    };
    let folder = exports(api);
    std::fs::create_dir_all(&folder)
        .map_err(|e| fusion_config::path::os_error(&e, &folder.to_string_lossy()))?;
    X::cleanup(&folder, 6.0 * 3600.0);
    let name = format!(
        "{}.zip",
        X::safe_name(
            &format!(
                "{title} {}",
                fusion_catalogue::clock::strftime("%Y%m%d-%H%M%S")
            ),
            120
        )
    );
    let base = api.base(req)?;
    let collection = d.get_str("collection").cloned().unwrap_or(Py::None);
    let n = ids.len();
    let a = api.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let st = a.store()?;
        let dest = exports(&a).join(&name);
        let j = job.clone();
        let res = X::bundle(
            &st,
            &X::Bundle {
                ids: &ids,
                formats: &formats,
                dest: &dest,
                audio: &audio,
                font: &setting(&a, "pdf_font"),
                ffmpeg: &setting(&a, "ffmpeg_path"),
                title: &title,
                base: &base,
                collection: &collection,
            },
            &move |ev| j.add(ev),
        )?;
        a.log(
            &st,
            Entry::new("export").many(ids.clone()).detail(dict([
                ("formats", fusion_reads::py::strs(&formats)),
                ("audio", audio.clone()),
                ("zip", s(name.clone())),
            ])),
        );
        let mut out = match res {
            Py::Dict(d) => d,
            _ => Dict::new(),
        };
        out.insert(s("url"), s(format!("/api/exports/{name}")));
        out.insert(s("name"), s(name.clone()));
        Ok(Py::Dict(out))
    });
    let job = jobs::new_job(api, "export", &format!("Export {}", recordings(n)), work);
    Ok(Reply::ok(dict([
        ("job", s(job.id.as_str())),
        ("count", count(n)),
    ])))
}

/// An export's zip, downloaded (only from the exports folder).
fn download_export(api: &Api, req: &Request) -> Result<Reply> {
    let name = req.param("name").to_string();
    let folder = exports(api);
    let gone = || PyError::new("KeyError", "that export isn't there any more");
    let root = std::fs::canonicalize(&folder).map_err(|_| gone())?;
    let path = std::fs::canonicalize(folder.join(&name)).map_err(|_| gone())?;
    if path.parent() != Some(root.as_path()) || !path.is_file() {
        return Err(gone());
    }
    Ok(Reply::File {
        path,
        headers: vec![
            (
                "Content-Disposition".into(),
                format!("attachment; filename=\"{name}\""),
            ),
            ("Content-Type".into(), "application/zip".into()),
        ],
    })
}

/// Recordings out of the catalogue (their files and transcripts on disk stay).
fn forget(api: &Api, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    if !d.get_str("confirm").is_some_and(Py::truthy) {
        return Err(value_error(
            "send confirm: true (the recordings leave the catalogue; their files stay)",
        ));
    }
    let st = api.store()?;
    let ids = fusion_reads::archive_api::ids_of(&st, &d, 20000)?;
    let shown: Vec<i64> = ids.iter().take(200).copied().collect();
    api.log(
        &st,
        Entry::new("forget").detail(dict([
            ("ids", Py::List(shown.into_iter().map(int).collect())),
            ("count", count(ids.len())),
        ])),
    );
    let removed = if ids.is_empty() {
        0
    } else {
        let q = format!(
            "DELETE FROM media WHERE id IN ({})",
            vec!["?"; ids.len()].join(", ")
        );
        let done = db::exec(&st, &q, &db::ints(&ids))?;
        db::commit(&st)?;
        done.rowcount
    };
    Ok(Reply::ok(dict([("removed", int(removed))])))
}

/// reprocess.py `stale`: recordings whose speaker names changed after their files were last written.
fn stale(st: &fusion_catalogue::Store, ids: &[i64]) -> Result<Vec<i64>> {
    let q = format!(
        "SELECT r.media_id FROM results r WHERE r.names_at IS NOT NULL AND r.names_at > COALESCE(r.outputs_at, 0) \
         AND r.media_id IN ({})",
        vec!["?"; ids.len()].join(", ")
    );
    Ok(db::rows(st, &q, &db::ints(ids))?
        .into_iter()
        .filter_map(|r| r.first().and_then(db::i))
        .collect())
}

fn progress(job: &Arc<Job>, step: &str, done: usize, total: usize) {
    job.add(dict([
        ("type", s("progress")),
        ("step", s(step)),
        ("done", count(done)),
        ("total", count(total)),
    ]));
}

/// reprocess.py `rewrite_files`.
fn rewrite_files(
    st: &fusion_catalogue::Store,
    ids: &[i64],
    job: Option<&Arc<Job>>,
) -> Result<Dict> {
    let (mut written, mut skipped) = (0i64, Vec::new());
    for (n, &mid) in ids.iter().enumerate() {
        if fusion_reads::catalog::write_sidecars(st, mid)?.is_empty() {
            let row = db::one(st, "SELECT name FROM media WHERE id = ?", &[int(mid)])?;
            skipped.push(
                row.and_then(|r| r.get_str("name").cloned())
                    .unwrap_or_else(|| s(format!("#{mid}"))),
            );
        } else {
            written += 1;
        }
        if let Some(j) = job {
            progress(j, "files", n + 1, ids.len());
        }
    }
    let mut out = Dict::new();
    out.insert(s("rewritten"), int(written));
    out.insert(s("skipped"), Py::List(skipped));
    Ok(out)
}

/// reprocess.py `rematch`: unnamed speakers that sound like someone named since get that name; the rest
/// are grouped again ("Unknown N"); their files are rewritten with the names.
fn rematch(
    st: &fusion_catalogue::Store,
    ids: &[i64],
    min_sim: f64,
    job: &Arc<Job>,
) -> Result<Dict> {
    let grouped = st.group_speakers(None, 0.70, 8.0, false)?;
    let sugg = fusion_reads::catalog::suggestions(st, min_sim)?;
    let mut wanted: Vec<i64> = ids.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let rows = if wanted.is_empty() {
        Vec::new()
    } else {
        let q = format!(
            "SELECT id, media_id FROM speakers WHERE media_id IN ({})",
            vec!["?"; wanted.len()].join(", ")
        );
        db::all(st, &q, &db::ints(&wanted))?
    };
    let mut by_voice: Vec<(String, Vec<i64>)> = Vec::new();
    for r in &rows {
        let Some(sid) = db::i(at(&Py::Dict(r.clone()), "id")) else {
            continue;
        };
        if let Some(Py::Dict(sg)) = sugg.get(&int(sid)) {
            let voice = sg.get_str("voice").map(Py::to_str).unwrap_or_default();
            match by_voice.iter_mut().find(|(v, _)| *v == voice) {
                Some((_, sids)) => sids.push(sid),
                None => by_voice.push((voice, vec![sid])),
            }
        }
    }
    // (the original adds up the voices' ids here: kept, so the two agree)
    let mut named = 0i64;
    for (voice, sids) in &by_voice {
        named += db::i(&st.name_speakers(voice, sids)?).unwrap_or(0);
    }
    progress(job, "voices", ids.len(), ids.len());
    let mut media: Vec<i64> = rows
        .iter()
        .filter_map(|r| r.get_str("media_id").and_then(db::i))
        .collect();
    media.sort_unstable();
    media.dedup();
    let files = rewrite_files(st, &media, None)?;
    let mut people: Vec<String> = by_voice.iter().map(|(v, _)| v.clone()).collect();
    people.sort();
    let mut out = Dict::new();
    out.insert(s("named"), int(named));
    out.insert(s("people"), fusion_reads::py::strs(&people));
    out.insert(s("grouped"), Py::Dict(grouped));
    for (k, v) in files.iter() {
        out.insert(k.clone(), v.clone());
    }
    Ok(out)
}

/// reprocess.py `waveforms`.
fn waveforms(
    api: &Api,
    st: &Arc<fusion_catalogue::Store>,
    ids: &[i64],
    job: &Arc<Job>,
) -> Result<Dict> {
    let ff = setting(api, "ffmpeg_path");
    let (mut made, mut missing) = (0i64, 0i64);
    for (n, &mid) in ids.iter().enumerate() {
        if job.is_cancelled() {
            break; // Stop: what's done stays done
        }
        match fusion_reads::waveform::get(st, mid, 1600, true, &ff) {
            Ok(Some(got)) if got.truthy() => made += 1,
            Ok(_) => missing += 1,
            Err(e) if e.is_a("LookupError") => missing += 1,
            Err(e) => return Err(e),
        }
        progress(job, "waveforms", n + 1, ids.len());
    }
    let mut out = Dict::new();
    out.insert(s("waveforms"), int(made));
    out.insert(s("missing"), int(missing));
    Ok(out)
}

/// `float(v)`.
fn float_of(v: &Py) -> Result<f64> {
    match v {
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        Py::Str(t) => fusion_reads::api::to_float(t),
        other => fusion_reads::py::number(other).ok_or_else(|| {
            PyError::new(
                "TypeError",
                format!(
                    "float() argument must be a string or a real number, not '{}'",
                    other.type_name()
                ),
            )
        }),
    }
}

/// The steps' work, in the original's order.
struct Plan {
    actions: Vec<String>,
    ids: Vec<i64>,
    rewrite: Vec<i64>,
    extra: Vec<String>,
    /// `d.get("min_sim", 0.62)`, read as a float when the voices are matched.
    min_sim: Py,
}

fn reprocess(me: &Arc<Runtime>, req: &Request) -> Result<Reply> {
    let api = &me.api;
    let d = req.json()?;
    let dp = Py::Dict(d.clone());
    let actions: Vec<String> = fusion_reads::py::iter_or_empty(d.get_str("actions"))?
        .iter()
        .filter_map(|a| match a {
            Py::Str(t) if ACTIONS.contains(&t.as_str()) => Some(t.clone()),
            _ => None,
        })
        .collect();
    if actions.is_empty() {
        // (the original's list, as its answer said it; "rest" is ADR-133's)
        let names: Vec<&str> = ACTIONS.iter().copied().filter(|a| *a != "rest").collect();
        return Err(value_error(format!("which: {}", names.join(", "))));
    }
    let st = api.store()?;
    let ids = fusion_reads::archive_api::ids_of(&st, &d, 20000)?;
    // only_stale is about the files next to them: the other steps are for every recording picked
    let rewrite = if at(&dp, "only_stale").truthy() {
        stale(&st, &ids)?
    } else {
        ids.clone()
    };
    let has = |a: &str| actions.iter().any(|x| x == a);
    if has("summary") {
        fusion_reads::ai_api::need_ai(api)?;
    }
    if has("transcribe") || has("rest") || has("waveforms") || has("emotions") {
        fusion_reads::tools::need_ffmpeg(&setting(api, "ffmpeg_path"))?; // say so now, not after the other steps
    }
    crate::folders::prep_clean(at(&dp, "prep"))?; // the before-transcribing options: what's wrong with them, said now
    let mut extra = vec!["--overwrite".to_string()];
    if at(&dp, "enhance").truthy() {
        extra.extend([
            "--enhance".to_string(),
            fusion_reads::graph::pstr(at(&dp, "enhance")),
        ]);
    }
    extra.extend(crate::runs::prep_flags(at(&dp, "prep")));
    let min_sim = d.get_str("min_sim").cloned().unwrap_or(Py::Float(0.62));
    let n = ids.len();
    let plan = Arc::new(Plan {
        actions,
        ids,
        rewrite,
        extra,
        min_sim,
    });
    let m = me.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| steps(&m, &plan, job));
    let job = jobs::new_job(
        api,
        "reprocess",
        &format!("Re-process {}", recordings(n)),
        work,
    );
    Ok(Reply::ok(dict([
        ("job", s(job.id.as_str())),
        ("count", count(n)),
    ])))
}

fn steps(me: &Arc<Runtime>, p: &Plan, job: &Arc<Job>) -> Result<Py> {
    let api = &me.api;
    let st = api.store()?;
    let has = |a: &str| p.actions.iter().any(|x| x == a);
    let mut out = Dict::new();
    out.insert(s("count"), count(p.ids.len()));
    if has("transcribe") {
        let q = format!(
            "SELECT path FROM media WHERE id IN ({})",
            vec!["?"; p.ids.len()].join(", ")
        );
        let paths: Vec<String> = if p.ids.is_empty() {
            Vec::new()
        } else {
            db::all(&st, &q, &db::ints(&p.ids))?
                .iter()
                .map(|r| r.get_str("path").map(Py::to_str).unwrap_or_default())
                .collect()
        };
        let code = crate::runs::own_run(me, job, &paths, &p.extra)?;
        out.insert(s("transcribe"), dict([("code", int(code))]));
    }
    if has("rest") && !has("transcribe") {
        // only what their lines don't cover yet, merged in (ADR-133); those with no transcript are left be
        let q = format!(
            "SELECT m.path FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind = 'ok' AND m.id IN ({})",
            vec!["?"; p.ids.len()].join(", ")
        );
        let paths: Vec<String> = if p.ids.is_empty() {
            Vec::new()
        } else {
            db::all(&st, &q, &db::ints(&p.ids))?
                .iter()
                .map(|r| r.get_str("path").map(Py::to_str).unwrap_or_default())
                .filter(|p| std::path::Path::new(p).is_file())
                .collect()
        };
        let code = if paths.is_empty() {
            0
        } else {
            crate::runs::own_run(me, job, &paths, &["--fill-gaps".to_string()])?
        };
        out.insert(
            s("rest"),
            dict([
                ("code", int(code)),
                ("recordings", int(i64::try_from(paths.len()).unwrap_or(0))),
            ]),
        );
    }
    if has("voices") {
        out.insert(
            s("voices"),
            Py::Dict(rematch(&st, &p.ids, float_of(&p.min_sim)?, job)?),
        );
    }
    if has("files") {
        out.insert(
            s("files"),
            Py::Dict(rewrite_files(&st, &p.rewrite, Some(job))?),
        );
    }
    if has("waveforms") {
        out.insert(s("waveforms"), Py::Dict(waveforms(api, &st, &p.ids, job)?));
    }
    if has("emotions") {
        if !crate::sensevoice::ready(api) {
            job.add(dict([
                ("type", s("note")),
                ("text", s("getting SenseVoice (a 240 MB model, once)")),
            ]));
            crate::sensevoice::ensure(api, job)?;
        }
        let mut heard = 0i64;
        for (n, &mid) in p.ids.iter().enumerate() {
            if job.is_cancelled() {
                break; // Stop: what's done stays done
            }
            match crate::sensevoice::listen_and_store(api, &st, mid, None) {
                Ok(_) => heard += 1,
                Err(e) if e.is_a("LookupError") || e.is_a("RuntimeError") => {
                    job.add(dict([
                        ("type", s("log")),
                        ("message", s(format!("#{mid}: {}", e.message))),
                    ]));
                }
                Err(e) => return Err(e),
            }
            progress(job, "emotions", n + 1, p.ids.len());
        }
        out.insert(s("emotions"), dict([("recordings", int(heard))]));
    }
    if has("summary") {
        out.insert(
            s("summary"),
            dict([("made", int(summaries(api, &st, &p.ids, job)?))]),
        );
    }
    api.log(
        &st,
        Entry::new("reprocess")
            .many(p.ids.clone())
            .detail(dict([("actions", fusion_reads::py::strs(&p.actions))])),
    );
    Ok(Py::Dict(out))
}

/// AI summaries (the summary workflow) of each recording, kept as its notes.
fn summaries(
    api: &Arc<Api>,
    st: &Arc<fusion_catalogue::Store>,
    ids: &[i64],
    job: &Arc<Job>,
) -> Result<i64> {
    use fusion_reads::ai::{Recording, Runner, get_workflow};
    let client = fusion_reads::ai_api::need_ai(api)?;
    let wf = get_workflow(&fusion_reads::api::home(api), "summary")?;
    let mut made = 0i64;
    for (n, &mid) in ids.iter().enumerate() {
        if job.is_cancelled() {
            break; // Stop: what's done stays done
        }
        let rec = match Recording::load(st, mid) {
            Ok(r) => r,
            Err(e) if e.is_a("LookupError") => continue,
            Err(e) => return Err(e),
        };
        let mut runner = Runner::new(
            client.clone(),
            api.cfg()?,
            Some(fusion_reads::ai_api::events_of(job)),
        );
        let res = runner.run(&wf, &rec)?;
        let content = fusion_reads::py::get_or_none(&res, "content").to_str();
        let meta = dict([(
            "calls",
            fusion_reads::py::get_or_none(&res, "calls").clone(),
        )]);
        fusion_reads::catalog::save_doc(
            st,
            &fusion_reads::catalog::NewDoc {
                media_id: Some(mid),
                kind: "workflow",
                title: &format!("{} - {}", wf.title.to_str(), rec.title),
                content: &content,
                workflow: &wf.name,
                prompt: "",
                model: &client.model,
                meta: Some(&meta),
                collection_id: None,
                voice: None,
            },
        )?;
        made += 1;
        progress(job, "summary", n + 1, ids.len());
    }
    Ok(made)
}
