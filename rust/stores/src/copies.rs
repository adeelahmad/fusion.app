//! copies.py: the default store (archive_store), every transcribed recording copied to one rclone
//! remote with its transcripts, so other machines and nodes can play it from there. rclone checks
//! each copy; transcripts go again when they change; the recordings here stay where they are. The
//! copier runs in the background with the web app (its own connection to the catalogue), and on
//! demand (Storage > Copy what's missing now). (`where`, a copy to play from, is fusion_reads::copies.)

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_catalogue::{Store, clock};
use fusion_config::settings::Settings;
use fusion_config::{PyError, Result};
use fusion_reads::db::{self, at};
use fusion_reads::py::{int, s, str_or_empty};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};

use crate::archive;

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;
/// Told the recording being copied, and None after.
pub type Doing<'a> = &'a (dyn Fn(Option<&str>) + Sync);

fn store_rx() -> &'static pycompat::re::Re {
    pycompat::re!(r"^[A-Za-z0-9_][A-Za-z0-9_. -]*:")
}

/// The default store as set (remote: or remote:folder), '' when there's none.
pub fn store_of(cfg: &Settings) -> Result<String> {
    let st = pycompat::strip(&str_or_empty(cfg.get("archive_store"))).to_string();
    if !st.is_empty() && store_rx().match_start(&st).is_none() {
        return Err(PyError::new(
            "ValueError",
            format!(
                "the default store is remote: or remote:folder, not {}",
                Py::Str(st).repr()
            ),
        ));
    }
    Ok(st)
}

pub fn join(store: &str, rel: &str) -> String {
    if store.ends_with(':') || store.ends_with('/') {
        format!("{store}{rel}")
    } else {
        format!("{store}/{rel}")
    }
}

/// `Path(p).name`.
fn name_of(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Where a recording goes in the store, by archive_layout.
pub fn relative(cfg: &Settings, row: &Dict) -> Result<String> {
    let path = at(row, "path").to_str();
    let name = match at(row, "name") {
        v if v.truthy() => v.to_str(),
        _ => name_of(&path),
    };
    let (stem, ext) = fusion_reads::mime::splitext(&name);
    let when = match at(row, "dated") {
        v if v.truthy() => fusion_reads::py::number(v).unwrap_or_else(clock::time),
        _ => clock::time(),
    };
    let d =
        pycompat::datetime::fromtimestamp(when).map_err(|e| PyError::parse(&e, "ValueError"))?;
    let folder = Path::new(&path)
        .parent()
        .map(|p| path_name(&p.to_string_lossy()))
        .unwrap_or_default();
    let key: String = str_or_empty(at(row, "content_key"))
        .chars()
        .take(12)
        .collect();
    let vals: Vec<(&str, String)> = vec![
        ("year", format!("{:04}", d.year)),
        ("month", format!("{:02}", d.month)),
        ("day", format!("{:02}", d.day)),
        ("name", name.clone()),
        ("stem", stem),
        ("ext", ext.trim_start_matches('.').to_string()),
        (
            "folder",
            if folder.is_empty() {
                "recordings".into()
            } else {
                folder
            },
        ),
        ("key", key),
    ];
    let layout = match str_or_empty(cfg.get("archive_layout")) {
        l if l.is_empty() => "{year}/{month}/{name}".to_string(),
        l => l,
    };
    let get = |k: &str| match vals.iter().find(|(n, _)| *n == k) {
        Some((_, v)) => Ok(s(v)),
        None => Err(fusion_reads::pyfmt::FmtError::Hard(
            "KeyError",
            Py::Str(k.into()).repr(),
        )),
    };
    let rel = match fusion_reads::pyfmt::format_kw(&layout, &get) {
        Ok(r) => r,
        Err(
            fusion_reads::pyfmt::FmtError::Soft(m)
            | fusion_reads::pyfmt::FmtError::Hard("KeyError", m),
        ) => {
            let names: Vec<String> = vals.iter().map(|(k, _)| format!("{{{k}}}")).collect();
            return Err(PyError::new(
                "ValueError",
                format!("archive_layout: {m} isn't one of {}", names.join(", ")),
            ));
        }
        Err(fusion_reads::pyfmt::FmtError::Hard(kind, m)) => return Err(PyError::new(kind, m)),
    };
    let mut parts: Vec<String> = rel
        .replace('\\', "/")
        .split('/')
        .filter(|p| !matches!(*p, "" | "." | ".."))
        .map(str::to_string)
        .collect();
    if parts
        .last()
        .is_none_or(|l| fusion_reads::mime::splitext(l).1.is_empty())
    {
        parts.push(name); // a layout that names only folders: the file keeps its name
    }
    Ok(parts.join("/"))
}

/// `Path(p).name` of a folder ("" for the root and for ".").
fn path_name(p: &str) -> String {
    match p {
        "" | "." | "/" => String::new(),
        _ => name_of(p),
    }
}

/// A copy of a file catalogued before (the same bytes, its transcript reused) isn't copied again.
pub const FIRST_COPY: &str = "NOT EXISTS (SELECT 1 FROM media o JOIN results ro ON ro.media_id = o.id WHERE \
                              o.content_key = m.content_key AND o.id < m.id AND ro.kind = 'ok')";

/// Transcribed recordings not in the default store yet, or whose transcripts changed since they
/// were copied; ones that failed lately wait a while (longer each time).
pub fn pending(st: &Store, cfg: &Settings, limit: i64) -> Result<Vec<Dict>> {
    let store = store_of(cfg)?;
    if store.is_empty() {
        return Ok(Vec::new());
    }
    let now = clock::time();
    let outputs = cfg.get("archive_outputs").truthy();
    let vault = crate::vault::left_out(st, "m.id", "media_id")?;
    let rows = db::all(
        st,
        &format!(
            "SELECT m.id, m.path, m.name, m.dated, m.content_key, m.size, m.remote, r.outputs, \
             COALESCE(r.outputs_at, r.updated, 0) AS outputs_at, c.path AS copied, c.outputs_at AS \
             copied_outputs, c.at AS tried, c.error, COALESCE(c.tries, 0) AS tries FROM media m JOIN results r \
             ON r.media_id = m.id LEFT JOIN copies c ON c.media_id = m.id AND c.store = ? WHERE r.kind = 'ok' \
             AND {FIRST_COPY} {vault} AND (c.path IS NULL OR c.error IS NOT NULL OR (? AND COALESCE(r.outputs_at, \
             r.updated, 0) > COALESCE(c.outputs_at, 0))) ORDER BY m.dated DESC LIMIT ?"
        ),
        &[s(&store), int(i64::from(outputs)), int(limit * 3)],
    )?;
    let mut out = Vec::new();
    for r in rows {
        if at(&r, "error").truthy() {
            let tried = fusion_reads::py::number(at(&r, "tried")).unwrap_or(0.0);
            let tries = db::i(at(&r, "tries")).unwrap_or(0).clamp(0, 8);
            if now - tried < (300.0 * 2f64.powi(tries as i32)).min(86400.0) {
                continue;
            }
        }
        out.push(r);
        if out.len() as i64 >= limit {
            break;
        }
    }
    Ok(out)
}

/// The transcript files written next to the recording (here, or next to its copy in the mirror).
pub fn outputs(row: &Dict, src: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let text = match at(row, "outputs") {
        v if v.truthy() => v.to_str(),
        _ => "[]".into(),
    };
    let listed: Vec<Py> = match pycompat::json_loads(&text) {
        Ok(Py::List(x)) => x,
        Ok(Py::Dict(m)) => m
            .iter()
            .flat_map(|(_, v)| match v {
                Py::List(x) => x.clone(),
                other => vec![other.clone()],
            })
            .collect(),
        _ => Vec::new(),
    };
    for o in listed {
        let p = PathBuf::from(o.to_str());
        if p.is_file() && !found.contains(&p) {
            found.push(p);
        }
    }
    let base = format!("{}.transcription.", fusion_reads::outputs::output_base(src));
    let mut next: Vec<PathBuf> = std::fs::read_dir(src.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            n.starts_with(&base) && !n.ends_with(".partial") && !n.ends_with(".deferred")
        })
        .collect();
    next.sort();
    for p in next {
        if p.is_file() && !found.contains(&p) {
            found.push(p);
        }
    }
    found
}

/// Copy a recording (unless only its transcripts changed) and its transcripts to dest in the store. With a record,
/// a recording here goes with Fusion's metadata inside it (or beside it, ADR-120); `archived` says what was written.
pub fn copy_one(
    c: &ST::Ctx,
    row: &Dict,
    dest: &str,
    outputs_only: bool,
    rec: Option<&fusion_xmp::Record>,
    archived: &mut Option<archive::Archived>,
) -> Result<Dict> {
    let path = at(row, "path").to_str();
    let src = PathBuf::from(&path);
    if !outputs_only {
        if src.is_file() {
            match rec {
                Some(rec) => *archived = Some(archive::put(c, &src, dest, rec, None)?),
                None => {
                    ST::run(c, &["copyto", &path, dest], 86400.0, true, Some("copy"))?;
                }
            }
        } else if at(row, "remote").truthy() {
            // from where it lives, remote to remote
            ST::run(
                c,
                &["copyto", &at(row, "remote").to_str(), dest],
                86400.0,
                true,
                Some("copy"),
            )?;
        } else {
            return Err(PyError::new(
                "FileNotFoundError",
                "the recording isn't here any more (moved, or its volume isn't mounted)",
            ));
        }
    }
    let mut sent = 0;
    if c.cfg.get("archive_outputs").truthy() {
        let (remote, rel) = dest.split_once(':').unwrap_or((dest, ""));
        let (folder, base) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel),
        };
        let prefix = if folder.is_empty() {
            format!("{remote}:")
        } else {
            format!("{remote}:{folder}/")
        };
        let src_name = name_of(&path);
        for p in outputs(row, &src) {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let suffix = n.strip_prefix(&src_name).unwrap_or("");
            if !suffix.is_empty() {
                // next to the copy, named after it: <copy name>.transcription.txt ...
                let to = format!("{prefix}{base}{suffix}");
                ST::run(
                    c,
                    &["copyto", &p.to_string_lossy(), &to],
                    3600.0,
                    true,
                    Some("copy"),
                )?;
                sent += 1;
            }
        }
    }
    let size = match std::fs::metadata(&src) {
        Ok(m) if m.is_file() => int(m.len() as i64),
        _ => at(row, "size").clone(),
    };
    let mut out = Dict::new();
    out.insert(s("path"), s(dest));
    out.insert(s("size"), size);
    out.insert(s("outputs"), int(sent));
    Ok(out)
}

/// Where this recording goes: its layout path, made unique when another recording already has it.
pub fn place(st: &Store, cfg: &Settings, row: &Dict) -> Result<String> {
    let store = store_of(cfg)?;
    if at(row, "copied").truthy() && !at(row, "error").truthy() {
        return Ok(at(row, "copied").to_str());
    }
    let mut dest = join(&store, &relative(cfg, row)?);
    let other = db::one(
        st,
        "SELECT m.content_key FROM copies c JOIN media m ON m.id = c.media_id WHERE c.store = ? AND c.path = ? \
         AND c.media_id != ?",
        &[s(&store), s(&dest), at(row, "id").clone()],
    )?;
    if let Some(o) = other
        && at(&o, "content_key") != at(row, "content_key")
    {
        let (stem, ext) = fusion_reads::mime::splitext(&dest);
        let key = match at(row, "content_key") {
            k if k.truthy() => k.to_str(),
            _ => at(row, "id").to_str(),
        };
        dest = format!("{stem}-{}{ext}", key.chars().take(8).collect::<String>());
    }
    Ok(dest)
}

/// What a copy left: where it went (or why it failed).
pub struct Copied {
    pub path: Py,
    pub size: Py,
    pub outputs_at: Py,
    pub error: Py,
    pub tries: i64,
}

impl Default for Copied {
    fn default() -> Copied {
        Copied {
            path: Py::None,
            size: Py::None,
            outputs_at: Py::None,
            error: Py::None,
            tries: 0,
        }
    }
}

pub fn record(st: &Store, store: &str, mid: &Py, kw: &Copied) -> Result<()> {
    db::exec(
        st,
        "INSERT INTO copies(media_id, store, path, size, outputs_at, at, error, tries) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(media_id, store) DO UPDATE SET path = COALESCE(excluded.path, copies.path), size = \
         COALESCE(excluded.size, copies.size), outputs_at = COALESCE(excluded.outputs_at, copies.outputs_at), at = \
         excluded.at, error = excluded.error, tries = excluded.tries",
        &[
            mid.clone(),
            s(store),
            kw.path.clone(),
            kw.size.clone(),
            kw.outputs_at.clone(),
            Py::Float(clock::time()),
            kw.error.clone(),
            int(kw.tries),
        ],
    )?;
    db::commit(st)
}

/// What a copying round is told and asked: `halted` before each recording (a pause: the copy
/// going finishes, no new one starts); `doing` the recording being copied, and None after;
/// `cancelled` after each copy (the copier stopped at once: nothing is recorded, the round ends).
#[derive(Default)]
pub struct Hooks<'a> {
    pub log: Option<&'a (dyn Fn(&str) + Sync)>,
    pub progress: Option<&'a (dyn Fn(usize, usize) + Sync)>,
    pub halted: Option<&'a (dyn Fn() -> bool + Sync)>,
    pub doing: Option<Doing<'a>>,
    pub cancelled: Option<&'a (dyn Fn() -> bool + Sync)>,
}

fn cancelled() -> PyError {
    PyError::new("asyncio.CancelledError", "")
}

/// Copy what's missing (up to limit recordings): copied / transcripts updated / failed counts.
pub fn run(st: &Store, c: &ST::Ctx, hooks: &Hooks, limit: i64) -> Result<Dict> {
    let store = store_of(c.cfg)?;
    let mut out = Dict::new();
    out.insert(s("store"), s(&store));
    for k in ["copied", "updated", "failed"] {
        out.insert(s(k), int(0));
    }
    if store.is_empty() {
        return Ok(out);
    }
    let rows = pending(st, c.cfg, limit)?;
    out.insert(s("errors"), Py::List(Vec::new()));
    let mut errors: Vec<Py> = Vec::new();
    let halted = || hooks.halted.is_some_and(|h| h());
    let bump = |out: &mut Dict, k: &str| {
        let n = db::i(at(out, k)).unwrap_or(0) + 1;
        out.insert(s(k), int(n));
    };
    for (i, row) in rows.iter().enumerate() {
        if halted() {
            out.insert(s("halted"), Py::Bool(true));
            break;
        }
        if let Some(p) = hooks.progress {
            p(i, rows.len());
        }
        let only = at(row, "copied").truthy() && !at(row, "error").truthy();
        let name = at(row, "name").to_str();
        if let Some(d) = hooks.doing {
            d(Some(&name));
        }
        let mid = db::i(at(row, "id"));
        let went = (|| -> Result<()> {
            let dest = place(st, c.cfg, row)?;
            // Fusion's record of it, written into the copy (ADR-120); without one the copy goes as before
            let rec = match (only, mid) {
                (false, Some(m)) => match archive::record_of(
                    st,
                    Some(m),
                    None,
                    Path::new(&at(row, "path").to_str()),
                ) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        if let Some(l) = hooks.log {
                            l(&format!(
                                "default store: {name}: Fusion's metadata wasn't gathered: {}",
                                e.message
                            ));
                        }
                        None
                    }
                },
                _ => None,
            };
            let mut archived = None;
            let res = copy_one(c, row, &dest, only, rec.as_ref(), &mut archived);
            if hooks.cancelled.is_some_and(|x| x()) {
                return Err(cancelled());
            }
            let res = res?;
            let kw = Copied {
                path: at(&res, "path").clone(),
                size: at(&res, "size").clone(),
                outputs_at: at(row, "outputs_at").clone(),
                ..Copied::default()
            };
            record(st, &store, at(row, "id"), &kw)?;
            if let (Some(a), Some(rec)) = (archived.as_ref(), rec.as_ref())
                && let Some(rid) = rec.resource_id
            {
                archive::note(st, &store, rid, Some(&dest), Ok(a), 0)?;
                archive::note_record(st, &store, rid, rec)?;
            }
            Ok(())
        })();
        match went {
            Ok(()) => bump(&mut out, if only { "updated" } else { "copied" }),
            Err(e) if e.kind == "asyncio.CancelledError" => {
                if let Some(d) = hooks.doing {
                    d(None);
                }
                return Err(e);
            }
            Err(e) => {
                // rclone, a missing file, a bad layout: noted, tried again later
                if halted() {
                    // stopped by a pause (or failed during one): copied after Resume
                    out.insert(s("halted"), Py::Bool(true));
                    if let Some(d) = hooks.doing {
                        d(None);
                    }
                    break;
                }
                let why = if e.is_a("OSError") || e.is_a("ValueError") || e.is_a("RuntimeError") {
                    e.message.clone()
                } else {
                    fusion_nodes::peer::described(&e)
                };
                let tries = db::i(at(row, "tries")).unwrap_or(0) + 1;
                let kw = Copied {
                    error: s(why.chars().take(500).collect::<String>()),
                    tries,
                    ..Copied::default()
                };
                let noted = record(st, &store, at(row, "id"), &kw);
                if let Err(e) = noted {
                    if let Some(d) = hooks.doing {
                        d(None);
                    }
                    return Err(e);
                }
                bump(&mut out, "failed");
                let mut e = Dict::new();
                e.insert(s("name"), at(row, "name").clone());
                e.insert(s("error"), s(why.chars().take(300).collect::<String>()));
                errors.push(Py::Dict(e));
                if let Some(l) = hooks.log {
                    l(&format!("default store: {name}: {why}"));
                }
            }
        }
        if let Some(d) = hooks.doing {
            d(None);
        }
    }
    if let Some(p) = hooks.progress {
        p(rows.len(), rows.len());
    }
    if !at(&out, "halted").truthy() {
        others(st, c, hooks, limit, &store, &mut out, &mut errors)?;
    }
    if !at(&out, "halted").truthy() {
        refresh(st, c, hooks, limit, &store, &mut out)?;
    }
    out.insert(s("errors"), Py::List(errors));
    Ok(out)
}

/// The files of other kinds (pictures, videos, sounds, documents of their own, ADR-120), after the recordings:
/// each with Fusion's metadata inside or beside it, counted with the recordings (`copied`, `failed`).
fn others(
    st: &Store,
    c: &ST::Ctx,
    hooks: &Hooks,
    limit: i64,
    store: &str,
    out: &mut Dict,
    errors: &mut Vec<Py>,
) -> Result<()> {
    let rows = archive::pending(st, store, limit)?;
    let bump = |out: &mut Dict, k: &str| {
        let n = db::i(at(out, k)).unwrap_or(0) + 1;
        out.insert(s(k), int(n));
    };
    for row in &rows {
        if hooks.halted.is_some_and(|h| h()) {
            out.insert(s("halted"), Py::Bool(true));
            break;
        }
        let Some(rid) = db::i(at(row, "id")) else {
            continue;
        };
        let name = match at(row, "name") {
            v if v.truthy() => v.to_str(),
            _ => name_of(&at(row, "path").to_str()),
        };
        if let Some(d) = hooks.doing {
            d(Some(&name));
        }
        let src = PathBuf::from(at(row, "path").to_str());
        let went = (|| -> Result<(String, archive::Archived, fusion_xmp::Record)> {
            let dest = archive::place(st, c.cfg, store, row)?;
            if !src.is_file() {
                return Err(PyError::new(
                    "FileNotFoundError",
                    "the file isn't here any more (moved, or its volume isn't mounted)",
                ));
            }
            let rec = archive::record_of(st, None, Some(rid), &src)?;
            let a = archive::put(c, &src, &dest, &rec, hooks.log);
            if hooks.cancelled.is_some_and(|x| x()) {
                return Err(cancelled());
            }
            Ok((dest, a?, rec))
        })();
        if let Some(d) = hooks.doing {
            d(None);
        }
        match went {
            Ok((dest, a, rec)) => {
                archive::note(st, store, rid, Some(&dest), Ok(&a), 0)?;
                archive::note_record(st, store, rid, &rec)?;
                bump(out, "copied");
            }
            Err(e) if e.kind == "asyncio.CancelledError" => return Err(e),
            Err(e) => {
                if hooks.halted.is_some_and(|h| h()) {
                    out.insert(s("halted"), Py::Bool(true));
                    break;
                }
                let why = if e.is_a("OSError") || e.is_a("ValueError") || e.is_a("RuntimeError") {
                    e.message.clone()
                } else {
                    fusion_nodes::peer::described(&e)
                };
                let tries = db::i(at(row, "tries")).unwrap_or(0) + 1;
                let why: String = why.chars().take(500).collect();
                archive::note(st, store, rid, None, Err(&why), tries)?;
                bump(out, "failed");
                let mut e = Dict::new();
                e.insert(s("name"), s(&name));
                e.insert(s("error"), s(why.chars().take(300).collect::<String>()));
                errors.push(Py::Dict(e));
                if let Some(l) = hooks.log {
                    l(&format!("default store: {name}: {why}"));
                }
            }
        }
    }
    Ok(())
}

/// Copies whose tags, people, homes or collections changed since they were copied are written again with what
/// Fusion knows now (ADR-120): a few hundred are compared each round, the longest unchecked first, and at most
/// `limit` are sent again. A copy made before fingerprints were kept takes today's as its own (it isn't sent again).
/// A copy whose original is gone, or that fails to go, is left as it is and compared again later. `refreshed` in
/// the round's answer counts the copies sent again (absent when none, as the original app's answer has no such key).
fn refresh(
    st: &Store,
    c: &ST::Ctx,
    hooks: &Hooks,
    limit: i64,
    store: &str,
    out: &mut Dict,
) -> Result<()> {
    let rows = archive::to_check(st, store, (limit * 20).max(200))?;
    let mut sent = 0i64;
    for row in &rows {
        if hooks.halted.is_some_and(|h| h()) {
            out.insert(s("halted"), Py::Bool(true));
            break;
        }
        if sent >= limit {
            break;
        }
        let Some(rid) = db::i(at(row, "resource_id")) else {
            continue;
        };
        let src = PathBuf::from(at(row, "original").to_str());
        let rec = match archive::record_of(st, db::i(at(row, "media_id")), Some(rid), &src) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let was = at(row, "record");
        if !was.truthy() || was.to_str() == archive::fingerprint(&rec) || !src.is_file() {
            archive::note_record_checked(st, store, rid, (!was.truthy()).then_some(&rec))?;
            continue;
        }
        let name = match at(row, "name") {
            v if v.truthy() => v.to_str(),
            _ => name_of(&src.to_string_lossy()),
        };
        if let Some(d) = hooks.doing {
            d(Some(&name));
        }
        let dest = at(row, "dest").to_str();
        let a = archive::put(c, &src, &dest, &rec, hooks.log);
        if let Some(d) = hooks.doing {
            d(None);
        }
        if hooks.cancelled.is_some_and(|x| x()) {
            return Err(cancelled());
        }
        sent += 1;
        match a {
            Ok(a) => {
                archive::note(st, store, rid, Some(&dest), Ok(&a), 0)?;
                archive::note_record(st, store, rid, &rec)?;
                let n = db::i(at(out, "refreshed")).unwrap_or(0) + 1;
                out.insert(s("refreshed"), int(n));
            }
            Err(e) => {
                // the copy in the store is still good, only older: compared again next time round
                archive::note_record_checked(st, store, rid, None)?;
                if let Some(l) = hooks.log {
                    l(&format!(
                        "default store: {name}: its metadata wasn't brought up to date: {}",
                        e.message
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Places that were the default store before, and how many recordings and other files still have a copy there.
pub fn elsewhere(st: &Store, cfg: &Settings) -> Result<Vec<Py>> {
    let store = store_of(cfg)?;
    let mut sql = "SELECT store, media_id AS id FROM copies WHERE path IS NOT NULL".to_string();
    if archive::has_table(st, "archive_copies")? {
        // (a recording is in both tables)
        sql += " UNION ALL SELECT a.store, -a.resource_id FROM archive_copies a WHERE a.path IS NOT NULL AND NOT EXISTS \
                (SELECT 1 FROM copies c WHERE c.store = a.store AND c.path = a.path)";
    }
    Ok(db::all(
        st,
        &format!("SELECT store, COUNT(*) AS copies FROM ({sql}) WHERE store != ? GROUP BY store ORDER BY store"),
        &[s(&store)],
    )?
    .into_iter()
    .map(Py::Dict)
    .collect())
}

pub fn status(st: &Store, cfg: &Settings) -> Result<Dict> {
    let store = pycompat::strip(&str_or_empty(cfg.get("archive_store"))).to_string();
    let count = |sql: &str, args: &[Py]| -> Result<Py> {
        Ok(db::one(st, sql, args)?
            .map(|r| at(&r, "n").clone())
            .unwrap_or(int(0)))
    };
    let total = count(
        &format!(
            "SELECT COUNT(*) AS n FROM results r JOIN media m ON m.id = r.media_id WHERE r.kind = 'ok' AND {FIRST_COPY}"
        ),
        &[],
    )?;
    let mut out = Dict::new();
    out.insert(s("store"), s(&store));
    out.insert(s("transcribed"), total);
    if store.is_empty() {
        out.insert(s("copied"), int(0));
        out.insert(s("failing"), int(0));
        out.insert(s("errors"), Py::List(Vec::new()));
        return Ok(out);
    }
    let copied = count(
        "SELECT COUNT(*) AS n FROM copies c JOIN results r ON r.media_id = c.media_id AND r.kind = 'ok' WHERE \
         c.store = ? AND c.path IS NOT NULL AND c.error IS NULL",
        &[s(&store)],
    )?;
    let errors = db::all(
        st,
        "SELECT m.name, c.error, c.at FROM copies c JOIN media m ON m.id = c.media_id WHERE c.store = ? AND \
         c.error IS NOT NULL ORDER BY c.at DESC LIMIT 5",
        &[s(&store)],
    )?;
    let failing = count(
        "SELECT COUNT(*) AS n FROM copies WHERE store = ? AND error IS NOT NULL",
        &[s(&store)],
    )?;
    out.insert(s("copied"), copied);
    out.insert(s("failing"), failing);
    // files of other kinds, and where Fusion's metadata is (ADR-120): only in catalogues that have them
    for (k, v) in archive::status(st, &store)?.iter() {
        out.insert(k.clone(), v.clone());
    }
    out.insert(
        s("errors"),
        Py::List(errors.into_iter().map(Py::Dict).collect()),
    );
    Ok(out)
}

/// In the web app: copies what's missing every few minutes, and soon after a watched run.
pub struct Copier {
    cfg: Settings,
    env: fusion_config::Env,
    home: PathBuf,
    log: Log,
    every: f64,
    state: Mutex<CopierState>,
    wake: Arc<tokio::sync::Notify>,
    /// The copier stopped at once (pause now, stop): the copy going isn't recorded.
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct CopierState {
    task: Option<tokio::task::JoinHandle<()>>,
    last: Dict,
    paused: bool,
    copying: Option<String>,
    /// The key last seen beside a locked store ([`crate::locked_store::refresh`]).
    key: Option<Py>,
}

impl Copier {
    pub fn new(
        cfg: Settings,
        env: fusion_config::Env,
        home: PathBuf,
        log: Log,
        every: f64,
    ) -> Arc<Copier> {
        Arc::new(Copier {
            cfg,
            env,
            home,
            log,
            every,
            state: Mutex::default(),
            wake: Arc::default(),
            cancel: Arc::default(),
        })
    }

    fn st(&self) -> std::sync::MutexGuard<'_, CopierState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last round's counts.
    pub fn last(&self) -> Dict {
        self.st().last.clone()
    }

    /// The recording being copied now.
    pub fn copying(&self) -> Option<String> {
        self.st().copying.clone()
    }

    pub fn paused(&self) -> bool {
        self.st().paused
    }

    /// A round going (or waiting for the next).
    pub fn running(&self) -> bool {
        self.st().task.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn poke(self: &Arc<Self>) {
        self.wake.notify_waiters();
        let mut st = self.st();
        if st.paused {
            return;
        }
        if st.task.as_ref().is_none_or(|t| t.is_finished()) {
            self.cancel.store(false, Ordering::SeqCst);
            let me = self.clone();
            st.task = Some(tokio::spawn(async move { me.run_loop().await }));
        }
    }

    /// No new copy; `now`: the one going stops too (it's copied again after Resume).
    pub fn pause(&self, now: bool) {
        let mut st = self.st();
        st.paused = true;
        if now {
            ST::stop_running("copy");
            if let Some(t) = st.task.as_ref()
                && !t.is_finished()
            {
                self.cancel.store(true, Ordering::SeqCst);
                t.abort();
            }
            st.copying = None;
        }
    }

    pub fn resume(self: &Arc<Self>) {
        self.st().paused = false;
        self.poke();
    }

    /// `wake.clear()` and a wait for the next poke (or `every` seconds).
    async fn wait(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs_f64(self.every.max(0.0)),
            self.wake.notified(),
        )
        .await;
    }

    /// After the passphrase changed, the key beside a locked store changes too. Asked of the store once for each key.
    fn key_beside_the_store(&self) {
        let here = crate::offsite::Here::new(self.cfg.clone(), self.env.clone(), self.home.clone());
        let now = crate::backup::local(&here);
        if now.is_none() || self.st().key == now {
            return;
        }
        match crate::locked_store::refresh(&here) {
            Ok(_) => self.st().key = now,
            Err(e) => (self.log)(&format!(
                "default store: its key wasn't brought up to date: {}",
                e.message
            )),
        }
    }

    async fn run_loop(self: Arc<Self>) {
        let store: Mutex<Option<Arc<Store>>> = Mutex::new(None);
        loop {
            let set = match store_of(&self.cfg) {
                Ok(s) => s,
                Err(e) => {
                    // a store that isn't remote:path
                    (self.log)(&e.message);
                    break;
                }
            };
            if set.is_empty() || self.st().paused {
                break;
            }
            let me = self.clone();
            let opened = store.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let round =
                tokio::task::spawn_blocking(move || -> (Option<Arc<Store>>, Result<Dict>) {
                    let st = match opened {
                        Some(st) => st,
                        // its own connection: waiting to write holds up nothing else
                        None => match Store::new(&me.cfg.get("db").to_str()).and_then(|s| s.open())
                        {
                            Ok(st) => Arc::new(st),
                            Err(e) => {
                                return (None, Err(PyError::new("StoreUnavailable", e.message)));
                            }
                        },
                    };
                    let ctx = ST::Ctx {
                        cfg: &me.cfg,
                        env: &me.env,
                        home: &me.home,
                    };
                    let doing = |name: Option<&str>| me.st().copying = name.map(str::to_string);
                    let halted = || me.st().paused;
                    let cancel = || me.cancel.load(Ordering::SeqCst);
                    let log = |m: &str| (me.log)(m);
                    let hooks = Hooks {
                        log: Some(&log),
                        halted: Some(&halted),
                        doing: Some(&doing),
                        cancelled: Some(&cancel),
                        progress: None,
                    };
                    me.key_beside_the_store();
                    let got = run(&st, &ctx, &hooks, 50);
                    (Some(st), got)
                })
                .await;
            let Ok((st, got)) = round else { break };
            *store.lock().unwrap_or_else(|e| e.into_inner()) = st;
            match got {
                Ok(last) => self.st().last = last,
                // (the catalogue can't be opened: the copier ends, as the original's task does)
                Err(e) if e.kind == "asyncio.CancelledError" || e.kind == "StoreUnavailable" => {
                    break;
                }
                Err(e) => (self.log)(&format!(
                    "default store: {}",
                    fusion_nodes::peer::described(&e)
                )),
            }
            if self.st().paused {
                break;
            }
            let last = self.st().last.clone();
            if at(&last, "copied").truthy() || at(&last, "updated").truthy() {
                continue; // more may be waiting
            }
            self.wait().await;
        }
        let st = store.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(st) = st {
            let _ = st.close();
        }
    }

    pub async fn stop(&self) {
        let task = self.st().task.take();
        if let Some(t) = task
            && !t.is_finished()
        {
            self.cancel.store(true, Ordering::SeqCst);
            t.abort();
            let _ = t.await;
        }
    }
}
