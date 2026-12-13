//! The Rust port of `rust/tools/store_probe.py`: the probe's functions over fusion-catalogue (the port
//! of pytts/store.py, dbcare.py, upkeep.py and sqlconsole.py).
//!
//! As the probe does, this works on a copy of the HTTP fixture's catalogue (or a new empty one) in
//! /tmp/pytts-rust-store, kept open between calls; fixes the catalogue's clock (1800000000.0, a second
//! later at each `time.time()`) and sys.argv; checks arguments first as the probe checks them; gives
//! blobs as {"blob": hex}, vectors as lists, and hides the file's size.
//!
//! The recording was made in /tmp/pytts-rust-store, on a catalogue whose recordings are in
//! /tmp/pytts-rust-fixture, and names both. With PARITY_FIXTURES set (only rust/tools/settings_env.sh sets
//! it) both are in PARITY_FIXTURES instead, never /tmp: the copy's recordings are named there, arguments
//! naming the recorded folders go to the ones there are, and answers name them as the recording does.
//! Without PARITY_FIXTURES nothing changes. This crate is the recording's bridge, not part of the app
//! (ADR-012).

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex, Once, OnceLock};

use fusion_catalogue::store::{self as st, int, text};
use fusion_catalogue::{Store, clock, console, dbcare, upkeep};
use fusion_config::PyError;
use fusion_config::path::PurePath;
use pycompat::{Dict, Py};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

type R<T> = Result<T, String>;

/// The probe's folder, and the HTTP fixture's whose recordings its catalogue names, as recorded.
const RECORDED: &str = "/tmp/pytts-rust-store"; // recorded-literal: the probe's folder then
const RECORDED_FIXTURE: &str = "/tmp/pytts-rust-fixture"; // recorded-literal: the recordings' then
const START: f64 = 1_800_000_000.0;

static ST: Mutex<Option<Arc<Store>>> = Mutex::new(None);
static INIT: Once = Once::new();

/// PARITY_FIXTURES, when it's set and not empty (only rust/tools/settings_env.sh sets it).
fn fixtures() -> Option<&'static str> {
    static FIXTURES: OnceLock<Option<String>> = OnceLock::new();
    FIXTURES
        .get_or_init(|| {
            let f = std::env::var("PARITY_FIXTURES").ok()?;
            Some(f.trim_end_matches('/').to_string()).filter(|f| !f.is_empty())
        })
        .as_deref()
}

/// Where a recorded folder is: its name in `fixtures`, or itself without them.
fn moved(recorded: &str, fixtures: Option<&str>) -> String {
    match fixtures {
        Some(f) => format!("{f}/{}", recorded.trim_start_matches("/tmp/")),
        None => recorded.to_string(),
    }
}

/// The probe's folder.
fn folder() -> &'static str {
    static FOLDER: OnceLock<String> = OnceLock::new();
    FOLDER.get_or_init(|| moved(RECORDED, fixtures()))
}

/// `v` with every string (and key) naming `from` naming `to` instead.
fn swap(v: Value, from: &str, to: &str) -> Value {
    match v {
        Value::String(t) => Value::String(t.replace(from, to)),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| swap(x, from, to)).collect()),
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, x)| (k.replace(from, to), swap(x, from, to)))
                .collect(),
        ),
        other => other,
    }
}

/// An argument (`back`: an answer) with each recorded folder as the one there is (that one named as
/// recorded); as it is without `fixtures`.
fn mapped<T: Serialize + DeserializeOwned>(v: T, fixtures: Option<&str>, back: bool) -> T {
    if fixtures.is_none() {
        return v;
    }
    let Ok(mut json) = serde_json::to_value(&v) else {
        return v;
    };
    for recorded in [RECORDED, RECORDED_FIXTURE] {
        let now = moved(recorded, fixtures);
        let (from, to) = if back {
            (now.as_str(), recorded)
        } else {
            (recorded, now.as_str())
        };
        json = swap(json, from, to);
    }
    serde_json::from_value(json).unwrap_or(v)
}

fn arg<T: Serialize + DeserializeOwned>(v: T) -> T {
    mapped(v, fixtures(), false)
}

fn answer<T: Serialize + DeserializeOwned>(r: R<T>) -> R<T> {
    r.map(|v| mapped(v, fixtures(), true))
        .map_err(|e| mapped(e, fixtures(), true))
}

/// The fresh copy's recordings named where the HTTP fixture's are (its revision counter kept as it was);
/// nothing without PARITY_FIXTURES.
fn repoint(db: &str) -> R<()> {
    let Some(f) = fixtures() else { return Ok(()) };
    let now = moved(RECORDED_FIXTURE, Some(f));
    let n = RECORDED_FIXTURE.chars().count() as i64;
    let c = fusion_catalogue::sql::Conn::open(db, 5.0, false).map_err(err)?;
    let revision = c
        .all("SELECT value FROM meta WHERE key = 'revision'", &[])
        .map_err(err)?;
    c.execute(
        "UPDATE media SET path = ? || substr(path, ?), dir = ? || substr(dir, ?) WHERE substr(dir, 1, ?) = ?",
        &[text(&now), int(n + 1), text(&now), int(n + 1), int(n), text(RECORDED_FIXTURE)],
    )
    .map_err(err)?;
    if let Some(r) = revision.first() {
        c.execute(
            "UPDATE meta SET value = ? WHERE key = 'revision'",
            &r.values,
        )
        .map_err(err)?;
    }
    c.commit().map_err(err)
}

/// What the probe does when it's imported: the clock and argv fixed, the folder cleared.
fn init() {
    INIT.call_once(|| {
        clock::fix(Some(START));
        st::set_argv(Some(vec!["pytts".into(), "probe".into()]));
        let _ = std::fs::remove_dir_all(folder());
    });
}

fn db_path() -> String {
    format!("{}/pytts.db", folder())
}

fn fixture() -> String {
    format!("{}/../fixture/home", env!("CARGO_MANIFEST_DIR"))
}

fn err(e: PyError) -> String {
    format!("{}: {}", e.kind, e.message)
}

fn need(ok: bool, what: &str) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err(format!("ValueError: the probe passes {what}"))
    }
}

fn store() -> R<Arc<Store>> {
    init();
    ST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| "RuntimeError: no catalogue open: reset first".to_string())
}

fn py(v: &Value) -> Py {
    pycompat::from_json(v)
}

fn opt(v: Option<String>) -> Py {
    v.map_or(Py::None, Py::Str)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `_plain(v)`: blobs as {"blob": hex}, tuples as lists.
fn plain(v: &Py) -> Value {
    match v {
        Py::Bytes(b) => json!({"blob": hex(b)}),
        Py::List(items) | Py::Tuple(items) => Value::Array(items.iter().map(plain).collect()),
        Py::Dict(d) => {
            if d.iter().all(|(k, _)| matches!(k, Py::Str(_))) {
                let mut m = serde_json::Map::new();
                for (k, x) in d.iter() {
                    m.insert(k.to_str(), plain(x));
                }
                Value::Object(m)
            } else {
                pycompat::to_json(v)
            }
        }
        other => pycompat::to_json(other),
    }
}

fn plain_opt(d: Option<Dict>) -> Value {
    d.map_or(Value::Null, |d| plain(&Py::Dict(d)))
}

fn plain_dicts(ds: Vec<Dict>) -> Value {
    Value::Array(ds.into_iter().map(|d| plain(&Py::Dict(d))).collect())
}

fn floats(v: &[f32]) -> Value {
    Value::Array(
        v.iter()
            .map(|x| pycompat::to_json(&Py::Float(f64::from(*x))))
            .collect(),
    )
}

fn matrix(m: &[Vec<f32>]) -> Value {
    Value::Array(m.iter().map(|r| floats(r)).collect())
}

/// `_blobs(v)`: {"blob": hex} as bytes, in lists too.
fn blobs(v: &Value) -> R<Py> {
    if let Value::Object(o) = v
        && o.len() == 1
        && let Some(Value::String(h)) = o.get("blob")
    {
        return pycompat::fromhex(h).map(Py::Bytes);
    }
    if let Value::Array(items) = v {
        return Ok(Py::List(items.iter().map(blobs).collect::<R<_>>()?));
    }
    Ok(py(v))
}

fn is_dict(v: &Value) -> bool {
    matches!(py(v), Py::Dict(_))
}

/// `re.match(r"\s*(SELECT|WITH)\b", sql, re.I)`.
fn reading(sql: &str) -> R<()> {
    let rest: Vec<char> = sql.trim_start_matches(pycompat::is_space).chars().collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let starts = |kw: &str| {
        let n = kw.len();
        rest.len() >= n
            && rest[..n]
                .iter()
                .zip(kw.chars())
                .all(|(a, b)| a.eq_ignore_ascii_case(&b))
            && !word(rest.get(n))
    };
    need(
        starts("SELECT") || starts("WITH"),
        "SQL that starts with SELECT or WITH",
    )
}

fn ident(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.chars().count() <= max
        && s.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn masked(mut found: Dict) -> Dict {
    if found.get_str("bytes").is_some_and(Py::truthy) {
        found.insert(text("bytes"), text("<bytes>"));
    }
    found
}

fn with_db<T>(f: impl FnOnce(&mut st::Db) -> fusion_config::Result<T>) -> R<T> {
    store()?.with(f).map_err(err)
}

fn rows_out(rows: Vec<fusion_catalogue::sql::Row>) -> Vec<Vec<Value>> {
    rows.into_iter()
        .map(|r| r.values.iter().map(plain).collect())
        .collect()
}

// ------------------------------------------------------------------------------------ the catalogue
pub fn reset(source: String) -> Result<serde_json::Value, String> {
    init();
    if source != "fixture" && source != "empty" {
        return Err("ValueError: source is 'fixture' or 'empty'".into());
    }
    close()?;
    let _ = std::fs::remove_dir_all(folder());
    std::fs::create_dir_all(folder()).map_err(|e| format!("OSError: {e}"))?;
    if source == "fixture" {
        for name in ["pytts.db", "pytts.dbpedia.db"] {
            std::fs::copy(
                format!("{}/{name}", fixture()),
                format!("{}/{name}", folder()),
            )
            .map_err(|e| format!("OSError: {e}"))?;
        }
        repoint(&db_path())?;
    }
    clock::fix(Some(START));
    let s = Store::new(&db_path()).and_then(Store::open).map_err(err)?;
    let out = answer(Ok(json!({"fts": s.fts(), "path": s.path})))?;
    *ST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(s));
    Ok(out)
}

pub fn close() -> Result<(), String> {
    init();
    let s = ST.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = s {
        s.close().map_err(err)?;
    }
    Ok(())
}

pub fn schema() -> Result<Vec<Vec<serde_json::Value>>, String> {
    with_db(|db| {
        db.all(
            "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name",
            &[],
        )
    })
    .map(rows_out)
}

pub fn columns(table: String) -> Result<Vec<Vec<serde_json::Value>>, String> {
    need(ident(&table, 40), "table names of a-z and _")?;
    with_db(|db| db.all(&format!("PRAGMA table_info(\"{table}\")"), &[])).map(rows_out)
}

fn args_of(args: &[Value]) -> R<Vec<Py>> {
    args.iter().map(blobs).collect()
}

pub fn one(sql: String, args: Vec<serde_json::Value>) -> Result<serde_json::Value, String> {
    reading(&sql)?;
    let s = store()?;
    let args = args_of(&args)?;
    s.with(|db| db.one(&sql, &args)).map(plain_opt).map_err(err)
}

pub fn rows(sql: String, args: Vec<serde_json::Value>) -> Result<Vec<serde_json::Value>, String> {
    reading(&sql)?;
    let s = store()?;
    let args = args_of(&args)?;
    s.with(|db| db.dicts(&sql, &args))
        .map(|ds| ds.into_iter().map(|d| plain(&Py::Dict(d))).collect())
        .map_err(err)
}

pub fn side_one(sql: String) -> Result<serde_json::Value, String> {
    reading(&sql)?;
    let side = store()?.side().map_err(err)?;
    side.with(|db| db.one(&sql, &[]))
        .map(plain_opt)
        .map_err(err)
}

// --------------------------------------------------------------------------------------------- runs
pub fn begin_run(settings: serde_json::Value) -> Result<i64, String> {
    need(is_dict(&settings), "settings as a dict")?;
    store()?.begin_run(&py(&settings)).map_err(err)
}

pub fn end_run(run_id: i64, summary: serde_json::Value) -> Result<(), String> {
    need(is_dict(&summary), "a run id and a summary dict")?;
    store()?.end_run(&int(run_id), &py(&summary)).map_err(err)
}

pub fn add_vitals(run_id: i64, data: serde_json::Value) -> Result<(), String> {
    need(is_dict(&data), "a run id and a dict")?;
    store()?.add_vitals(&int(run_id), &py(&data)).map_err(err)
}

// ------------------------------------------------------------------------------------ media, results
pub fn done(path: String, size: i64, mtime_ns: i64) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .done(&text(&arg(path)), &int(size), &int(mtime_ns))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn voices_only(path: String, size: i64, mtime_ns: i64) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .voices_only(&text(&arg(path)), &int(size), &int(mtime_ns))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn known_voices_in(media_id: i64) -> Result<Vec<String>, String> {
    store()?
        .known_voices_in(&int(media_id))
        .map(|names| names.iter().map(Py::to_str).collect())
        .map_err(err)
}

pub fn named_voice_vectors() -> Result<serde_json::Value, String> {
    let out = store()?.named_voice_vectors().map_err(err)?;
    Ok(Value::Array(
        out.iter()
            .map(|(name, c, members)| json!([plain(name), floats(c), matrix(members)]))
            .collect(),
    ))
}

pub fn voice_vectors(ids: Vec<i64>) -> Result<serde_json::Value, String> {
    let out = store()?.voice_vectors(&ids).map_err(err)?;
    Ok(Value::Array(
        out.iter()
            .map(|(id, name, c, members)| {
                json!([plain(id), plain(name), floats(c), matrix(members)])
            })
            .collect(),
    ))
}

pub fn voices_of(media_id: i64) -> Result<serde_json::Value, String> {
    store()?
        .voices_of(&int(media_id))
        .map(plain_dicts)
        .map_err(err)
}

pub fn same_audio(key: String, path: String) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .same_audio(&text(&key), &text(&arg(path)))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn same_sound(audio_key: String, path: String) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .same_sound(&text(&audio_key), &text(&arg(path)))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn reuse_transcription(
    src_id: i64,
    dst_id: i64,
    audio_key: Option<String>,
) -> Result<i64, String> {
    store()?
        .reuse_transcription(src_id, dst_id, &opt(audio_key))
        .map_err(err)
}

pub fn set_audio_key(media_id: i64, audio_key: String) -> Result<(), String> {
    store()?
        .set_audio_key(&int(media_id), &text(&audio_key))
        .map_err(err)
}

pub fn media_id(path: String) -> Result<Option<i64>, String> {
    store()?.media_id(&text(&arg(path))).map_err(err)
}

fn dict_of(v: &Value) -> Dict {
    match py(v) {
        Py::Dict(d) => d,
        _ => Dict::new(),
    }
}

pub fn upsert_media(
    path: String,
    fs: serde_json::Value,
    info: serde_json::Value,
    key: Option<String>,
    probe: Option<serde_json::Value>,
    archive: Option<serde_json::Value>,
    audio_key: Option<String>,
) -> Result<i64, String> {
    need(is_dict(&fs) && is_dict(&info), "fs and info as dicts")?;
    need(
        probe.as_ref().is_none_or(|p| is_dict(p) || p.is_null()),
        "probe as a dict or None",
    )?;
    need(
        archive.as_ref().is_none_or(|p| is_dict(p) || p.is_null()),
        "archive as a dict or None",
    )?;
    let s = store()?;
    let v = |o: &Option<Value>| o.as_ref().map_or(Py::None, py);
    s.upsert_media(
        &PurePath::new(&arg(path)),
        &dict_of(&fs),
        &dict_of(&info),
        &opt(key),
        &v(&probe),
        &v(&archive),
        &opt(audio_key),
    )
    .map_err(err)
}

pub fn save_result(
    media_id: i64,
    run_id: Option<i64>,
    fields: serde_json::Value,
) -> Result<(), String> {
    let ok = is_dict(&fields)
        && fields
            .as_object()
            .is_some_and(|o| o.keys().all(|k| ident(k, 30)));
    need(ok, "fields as a dict with names of a-z and _")?;
    let s = store()?;
    s.save_result(
        &int(media_id),
        &run_id.map_or(Py::None, int),
        &dict_of(&fields),
    )
    .map_err(err)
}

pub fn save_segments(
    media_id: i64,
    segs: Vec<Vec<serde_json::Value>>,
    speakers: Vec<serde_json::Value>,
    languages: Vec<serde_json::Value>,
    translations: Option<Vec<serde_json::Value>>,
) -> Result<(), String> {
    let s = store()?;
    let segs: Vec<Py> = segs
        .iter()
        .map(|x| Py::Tuple(x.iter().map(py).collect()))
        .collect();
    let list = |v: &[Value]| v.iter().map(py).collect::<Vec<_>>();
    let tr = translations.as_deref().map(list);
    s.save_segments(
        &int(media_id),
        &segs,
        &list(&speakers),
        &list(&languages),
        tr.as_deref(),
    )
    .map_err(err)
}

pub fn set_outputs(media_id: i64, outputs: Vec<String>) -> Result<(), String> {
    let outputs: Vec<Py> = outputs.iter().map(|o| text(o)).collect();
    store()?.set_outputs(&int(media_id), &outputs).map_err(err)
}

pub fn save_translation(media_id: i64, lines: Vec<String>) -> Result<(), String> {
    store()?
        .save_translation(&int(media_id), &lines)
        .map_err(err)
}

pub fn has_voice(media_id: i64) -> Result<bool, String> {
    store()?.has_voice(&int(media_id)).map_err(err)
}

fn numbers(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.iter()
            .all(|x| x.is_number() || x.get("$num").is_some() || x.get("$int").is_some())
    })
}

pub fn save_voice(
    media_id: i64,
    model: String,
    speakers: serde_json::Value,
    windows: Vec<Vec<serde_json::Value>>,
    turns: Vec<Vec<serde_json::Value>>,
) -> Result<(), String> {
    let sp = speakers.as_object().filter(|_| is_dict(&speakers));
    need(
        sp.is_some_and(|o| o.values().all(is_dict)),
        "speakers as dicts",
    )?;
    for v in sp.into_iter().flat_map(|o| o.values()) {
        need(
            v.get("centroid").is_some_and(numbers),
            "vectors as lists of numbers",
        )?;
    }
    need(
        windows.iter().all(|w| w.len() == 4 && w[2].is_string()),
        "windows as [t0, t1, label, vector]",
    )?;
    for w in &windows {
        need(numbers(&w[3]), "vectors as lists of numbers")?;
    }
    need(
        turns.iter().all(|t| t.len() == 3),
        "turns as [t0, t1, label]",
    )?;
    let s = store()?;
    let rows = |v: &[Vec<Value>]| {
        v.iter()
            .map(|x| Py::Tuple(x.iter().map(py).collect()))
            .collect::<Vec<_>>()
    };
    s.save_voice(
        &int(media_id),
        &text(&model),
        &dict_of(&speakers),
        &rows(&windows),
        &rows(&turns),
    )
    .map_err(err)
}

pub fn media(path: String) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .media(&text(&arg(path)))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn media_many(paths: Vec<String>) -> Result<serde_json::Value, String> {
    let paths: Vec<Py> = arg(paths).iter().map(|p| text(p)).collect();
    answer(
        store()?
            .media_many(&paths)
            .map(|d| plain(&Py::Dict(d)))
            .map_err(err),
    )
}

pub fn set_voice_model(media_id: i64, model: Option<String>) -> Result<(), String> {
    store()?
        .set_voice_model(&int(media_id), &opt(model))
        .map_err(err)
}

pub fn set_speakers(media_id: i64, speakers: Vec<serde_json::Value>) -> Result<(), String> {
    let speakers: Vec<Py> = speakers.iter().map(py).collect();
    store()?
        .set_speakers(&int(media_id), &speakers)
        .map_err(err)
}

pub fn segments(media_id: i64) -> Result<serde_json::Value, String> {
    store()?
        .segments(&int(media_id))
        .map(plain_dicts)
        .map_err(err)
}

pub fn turns(media_id: i64, label: Option<String>) -> Result<serde_json::Value, String> {
    store()?
        .turns(&int(media_id), &opt(label))
        .map(plain_dicts)
        .map_err(err)
}

pub fn search(
    query: String,
    language: Option<String>,
    speaker: Option<String>,
    path_like: Option<String>,
    limit: i64,
) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .search(
                &query,
                &opt(language),
                &opt(speaker),
                &opt(arg(path_like)),
                &int(limit),
            )
            .map(plain_dicts)
            .map_err(err),
    )
}

pub fn stats() -> Result<serde_json::Value, String> {
    let mut out = store()?.stats().map_err(err)?;
    if matches!(out.get_str("size_mb"), Some(Py::Int(_) | Py::Float(_))) {
        out.insert(text("size_mb"), text("<size>"));
    }
    answer(Ok(plain(&Py::Dict(out))))
}

pub fn timings(runs: i64) -> Result<serde_json::Value, String> {
    store()?
        .timings(&int(runs))
        .map(|d| plain(&Py::Dict(d)))
        .map_err(err)
}

// -------------------------------------------------------------------------------- speakers, voices
pub fn speakers(
    path: Option<String>,
    unnamed: bool,
    voice: Option<String>,
) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .speakers(&opt(arg(path)), &Py::Bool(unnamed), &opt(voice))
            .map(plain_dicts)
            .map_err(err),
    )
}

pub fn voices() -> Result<serde_json::Value, String> {
    store()?.voices().map(plain_dicts).map_err(err)
}

pub fn speaker_by_id(speaker_id: i64) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .speaker_by_id(&int(speaker_id))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn unname_speakers(speaker_ids: Vec<i64>) -> Result<i64, String> {
    store()?.unname_speakers(&speaker_ids).map_err(err)
}

pub fn rename_voice(old: String, new: String) -> Result<Vec<serde_json::Value>, String> {
    let s = store()?;
    *s.last_merge.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let result = s.rename_voice(&old, &new).map_err(err)?;
    let merge = *s.last_merge.lock().unwrap_or_else(|e| e.into_inner());
    Ok(vec![
        Value::String(result),
        merge.map_or(Value::Null, |m| json!(m)),
    ])
}

pub fn merges(into: Option<String>, include_undone: bool) -> Result<serde_json::Value, String> {
    store()?
        .merges(&opt(into), include_undone)
        .map(plain_dicts)
        .map_err(err)
}

pub fn unmerge(merge_id: i64, name: Option<String>) -> Result<serde_json::Value, String> {
    store()?
        .unmerge(&int(merge_id), &opt(name))
        .map(|d| plain(&Py::Dict(d)))
        .map_err(err)
}

pub fn delete_voice(name: String) -> Result<i64, String> {
    let n = store()?.delete_voice(&name).map_err(err)?;
    Ok(st::as_i64(&n).unwrap_or(0))
}

pub fn centroids() -> Result<serde_json::Value, String> {
    let (rows, mat) = store()?.centroids().map_err(err)?;
    answer(Ok(json!([plain_dicts(rows), matrix(&mat)])))
}

pub fn windows(speaker_id: i64) -> Result<serde_json::Value, String> {
    let (times, mat) = store()?.windows(&int(speaker_id)).map_err(err)?;
    let times: Vec<Value> = times
        .iter()
        .map(|(a, b)| json!([plain(a), plain(b)]))
        .collect();
    Ok(json!([times, matrix(&mat)]))
}

pub fn speaker(reference: String) -> Result<serde_json::Value, String> {
    answer(
        store()?
            .speaker(&arg(reference))
            .map(plain_opt)
            .map_err(err),
    )
}

pub fn voice(name: String) -> Result<serde_json::Value, String> {
    store()?.voice(&text(&name)).map(plain_opt).map_err(err)
}

pub fn name_speakers(name: String, speaker_ids: Vec<i64>) -> Result<i64, String> {
    let vid = store()?.name_speakers(&name, &speaker_ids).map_err(err)?;
    Ok(st::as_i64(&vid).unwrap_or(0))
}

pub fn group_speakers(
    media_id: Option<i64>,
    sim: f64,
    min_seconds: f64,
    regroup: bool,
) -> Result<serde_json::Value, String> {
    store()?
        .group_speakers(media_id, sim, min_seconds, regroup)
        .map(|d| plain(&Py::Dict(d)))
        .map_err(err)
}

// --------------------------------------------------------------------------------- module helpers
pub fn fts_query(q: String) -> Result<String, String> {
    Ok(st::fts_query(&q))
}

pub fn media_date(
    created: serde_json::Value,
    birthtime: Option<f64>,
    mtime_ns: Option<i64>,
) -> Result<Option<f64>, String> {
    st::media_date(
        &py(&created),
        &birthtime.map_or(Py::None, Py::Float),
        &mtime_ns.map_or(Py::None, int),
    )
    .map_err(err)
}

pub fn is_busy(text: String) -> Result<bool, String> {
    Ok(st::is_busy(&text))
}

pub fn blob_of(vec: Vec<f64>) -> Result<serde_json::Value, String> {
    Ok(json!({"blob": hex(&fusion_catalogue::vec::blob(&vec))}))
}

pub fn vec_of(blob: serde_json::Value) -> Result<Vec<f64>, String> {
    let b = blobs(&blob)?;
    let v = fusion_catalogue::vec::vec(&b).map_err(err)?;
    Ok(v.iter().map(|x| f64::from(*x)).collect())
}

// ------------------------------------------------------------------------------------------ dbcare
pub fn damage(index: String) -> Result<i64, String> {
    if index != "segments_fts" && index != "extra_fts" {
        return Err("ValueError: index is segments_fts or extra_fts".into());
    }
    with_db(|db| {
        let done = db.execute(
            &format!("UPDATE {index}_data SET block = x'00' WHERE id > 1"),
            &[],
        )?;
        db.commit()?;
        Ok(done.rowcount)
    })
}

pub fn is_corrupt(kind: String, text: String) -> Result<bool, String> {
    let kind = match kind.as_str() {
        "DatabaseError" => "sqlite3.DatabaseError",
        "OperationalError" => "sqlite3.OperationalError",
        "ValueError" => "ValueError",
        _ => {
            return Err(
                "ValueError: kind is one of DatabaseError, OperationalError, ValueError".into(),
            );
        }
    };
    Ok(dbcare::is_corrupt(&PyError::new(kind, text)))
}

pub fn risky_place(path: String) -> Result<Option<String>, String> {
    need(
        path.starts_with('/') && !path.contains('\0'),
        "absolute paths",
    )?;
    answer(dbcare::risky_place(&arg(path)).map_err(err))
}

pub fn check(thorough: bool) -> Result<serde_json::Value, String> {
    init();
    answer(
        dbcare::check(&db_path(), thorough)
            .map(|d| plain(&Py::Dict(masked(d))))
            .map_err(err),
    )
}

pub fn check_at(path: String, thorough: bool) -> Result<serde_json::Value, String> {
    let ok = ["/tmp/pytts-rust-store/", "/nonexistent/"]
        .iter()
        .any(|dir| {
            path.strip_prefix(dir).is_some_and(|rest| {
                (1..=60).contains(&rest.chars().count())
                    && rest
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            })
        });
    need(ok, "a file in /tmp/pytts-rust-store or /nonexistent")?;
    init();
    answer(
        dbcare::check(&arg(path), thorough)
            .map(|d| plain(&Py::Dict(masked(d))))
            .map_err(err),
    )
}

pub fn rebuild_indexes(names: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let names: Option<Vec<String>> = match names {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let picked: Vec<String> = items
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect();
            need(
                picked.len() == items.len() && picked.iter().all(|x| ident(x, 40)),
                "index names of a-z and _",
            )?;
            Some(picked)
        }
        Some(_) => return Err("ValueError: the probe passes index names of a-z and _".into()),
    };
    init();
    answer(
        dbcare::rebuild_indexes(&db_path(), names.as_deref(), &|_| {})
            .map(|d| plain(&Py::Dict(d)))
            .map_err(err),
    )
}

pub fn side_dbs() -> Result<Vec<Vec<String>>, String> {
    init();
    answer(
        dbcare::side_dbs(&db_path())
            .map(|v| v.into_iter().map(|(w, p)| vec![w, p]).collect())
            .map_err(err),
    )
}

pub fn check_side() -> Result<Vec<serde_json::Value>, String> {
    init();
    answer(
        dbcare::check_side(&db_path())
            .map(|v| v.into_iter().map(|d| plain(&Py::Dict(d))).collect())
            .map_err(err),
    )
}

pub fn heal() -> Result<serde_json::Value, String> {
    init();
    dbcare::forget_heal_timing();
    dbcare::heal(&db_path());
    let Some(mut last) = dbcare::last_heal() else {
        return Ok(Value::Null);
    };
    for k in ["before", "after"] {
        if let Some(Py::Dict(d)) = last.get_str(k).cloned() {
            last.insert(text(k), Py::Dict(masked(d)));
        }
    }
    answer(Ok(plain(&Py::Dict(last))))
}

pub fn explain() -> Result<String, String> {
    init();
    answer(Ok(dbcare::explain(&db_path())))
}

pub fn salvage(force: bool) -> Result<serde_json::Value, String> {
    close()?;
    let out = dbcare::salvage(&db_path(), force, &|_| {});
    let reopened = Store::new(&db_path()).and_then(Store::open).map_err(err)?;
    *ST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(reopened));
    answer(out.map(|d| plain(&Py::Dict(d))).map_err(err))
}

pub fn files() -> Result<Vec<String>, String> {
    init();
    let mut names: Vec<String> = std::fs::read_dir(folder())
        .map_err(|e| err(fusion_config::path::os_error(&e, RECORDED)))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

// --------------------------------------------------------------------------------------- sqlconsole
pub fn sql(query: String, max_rows: i64, timeout: f64) -> Result<serde_json::Value, String> {
    need(
        timeout == 0.0 || (0.1..=10.0).contains(&timeout),
        "a timeout of 0 or 0.1 to 10 seconds",
    )?;
    init();
    let mut out = console::run(&db_path(), &query, max_rows, timeout)
        .map_err(|e| mapped(err(e), fixtures(), true))?;
    out.insert(text("ms"), int(0));
    answer(Ok(plain(&Py::Dict(out))))
}

pub fn sql_tables() -> Result<Vec<serde_json::Value>, String> {
    init();
    answer(
        console::tables(&db_path())
            .map(|v| v.into_iter().map(|d| plain(&Py::Dict(d))).collect())
            .map_err(err),
    )
}

// ------------------------------------------------------------------------------------------- upkeep
fn work(seconds: f64, fail: &str) -> upkeep::Work {
    let fail = fail.to_string();
    Box::new(move |side: &Store, cancel: &upkeep::Cancel| {
        cancel.sleep(seconds)?;
        if !fail.is_empty() {
            return Err(PyError::new("RuntimeError", fail));
        }
        side.with(|db| db.one("SELECT COUNT(*) AS n FROM media", &[]))
            .map(|d| d.map_or(Py::None, Py::Dict))
    })
}

pub fn upkeep_scene(name: String) -> Result<Vec<serde_json::Value>, String> {
    let scenes = ["quick", "slow", "failing", "cancelled"];
    if !scenes.contains(&name.as_str()) {
        return Err(format!(
            "ValueError: the probe passes a scene: {}",
            scenes.join(", ")
        ));
    }
    let s = store()?;
    let soon = |n: &str, secs: f64, wait: f64, fail: &str| {
        json!(upkeep::soon(&s, n, work(secs, fail), wait))
    };
    let side =
        |secs: f64, wait: f64, fail: &str| json!(upkeep::side_task(&s, work(secs, fail), wait));
    let settle = |t: f64| {
        upkeep::settle(&s, t);
        Value::Null
    };
    settle(5.0);
    Ok(match name.as_str() {
        "quick" => vec![
            soon("a", 0.0, 2.0, ""),
            soon("a", 0.0, 2.0, ""),
            side(0.0, 2.0, ""),
            soon("a", 0.0, 0.0, ""),
        ],
        "slow" => vec![
            soon("b", 0.6, 0.05, ""),
            soon("b", 0.6, 2.0, ""),
            soon("c", 0.0, 2.0, ""),
            settle(5.0),
            soon("b", 0.0, 1.0, ""),
            soon("c", 0.0, 1.0, ""),
        ],
        "failing" => vec![
            side(0.0, 1.0, "boom"),
            soon("c", 0.0, 1.0, "boom"),
            soon("c", 0.0, 1.0, ""),
            side(0.0, 0.0, "boom"),
            settle(5.0),
        ],
        _ => vec![
            soon("e", 2.0, 0.05, ""),
            settle(0.2),
            soon("e", 0.0, 1.0, ""),
            side(2.0, 0.05, ""),
            settle(0.2),
            side(0.0, 1.0, ""),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_move_only_when_the_tools_name_one() {
        let args = json!([
            "/tmp/pytts-rust-store/rec/a.wav",
            "/tmp/pytts-rust-fixture/media/b.wav:S2",
            "/tmp/x"
        ]);
        // without PARITY_FIXTURES (only rust/tools/settings_env.sh sets it): the recorded folders, as before
        assert_eq!(moved(RECORDED, None), RECORDED);
        assert_eq!(mapped(args.clone(), None, false), args);
        assert_eq!(mapped(args.clone(), None, true), args);
        // with it: both folders there, and answers naming them as the recording does
        assert_eq!(moved(RECORDED, Some("/s")), "/s/pytts-rust-store");
        let there = mapped(args.clone(), Some("/s"), false);
        assert_eq!(
            there,
            json!([
                "/s/pytts-rust-store/rec/a.wav",
                "/s/pytts-rust-fixture/media/b.wav:S2",
                "/tmp/x"
            ])
        );
        assert_eq!(mapped(there, Some("/s"), true), args);
        let keyed =
            json!({"/s/pytts-rust-fixture/media/b.wav": {"dir": "/s/pytts-rust-fixture/media"}});
        assert_eq!(
            mapped(keyed, Some("/s"), true),
            json!({"/tmp/pytts-rust-fixture/media/b.wav": {"dir": "/tmp/pytts-rust-fixture/media"}})
        );
    }
}
