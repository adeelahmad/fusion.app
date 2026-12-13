//! Python bindings for `rust/tools/store_probe.py`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

#![allow(clippy::too_many_arguments)]

use pyo3::prelude::*;

pub mod js;
pub mod port;
pub mod pyconv;
pub mod pynum;

#[allow(unused_imports)]
use pynum::Num;

fn error(message: String) -> PyErr {
    use pyo3::exceptions as e;
    /// `Err("Kind: text")` for a `Kind` the match below does not know: a built-in exception's name or
    /// `package.module.Class`, called with the text. None when it names no `Exception` subclass or the
    /// class cannot be made from the text alone (its constructor takes more arguments).
    fn named_error(kind: &str, text: &str) -> Option<PyErr> {
        Python::attach(|py| {
            // Each dotted part must be a Python identifier, by Python's own rules (`str.isidentifier`).
            let identifier = |part: &str| {
                pyo3::types::PyString::new(py, part)
                    .call_method0("isidentifier")
                    .and_then(|ok| ok.extract::<bool>())
                    .unwrap_or(false)
            };
            if !kind.split('.').all(identifier) {
                return None;
            }
            let (module, name) = kind.rsplit_once('.').unwrap_or(("builtins", kind));
            let class = py.import(module).ok()?.getattr(name).ok()?;
            let class = class.cast_into::<pyo3::types::PyType>().ok()?;
            if !class
                .is_subclass_of::<pyo3::exceptions::PyException>()
                .ok()?
            {
                return None;
            }
            let value = class.call1((text,)).ok()?;
            if !value.is_instance(&class).ok()? {
                return None;
            }
            Some(PyErr::from_value(value))
        })
    }
    let (kind, text) = message.split_once(": ").unwrap_or(("", message.as_str()));
    let text = text.to_string();
    match kind {
        "TypeError" => e::PyTypeError::new_err(text),
        "KeyError" => e::PyKeyError::new_err(text),
        "IndexError" => e::PyIndexError::new_err(text),
        "OverflowError" => e::PyOverflowError::new_err(text),
        "ZeroDivisionError" => e::PyZeroDivisionError::new_err(text),
        "AttributeError" => e::PyAttributeError::new_err(text),
        "RuntimeError" => e::PyRuntimeError::new_err(text),
        "NotImplementedError" => e::PyNotImplementedError::new_err(text),
        "LookupError" => e::PyLookupError::new_err(text),
        "ArithmeticError" => e::PyArithmeticError::new_err(text),
        "UnicodeError" => e::PyUnicodeError::new_err(text),
        "ValueError" => e::PyValueError::new_err(text),
        _ => named_error(kind, &text).unwrap_or_else(|| e::PyValueError::new_err(message)),
    }
}

fn reset_inner(source: String) -> Result<serde_json::Value, String> {
    let out = port::reset(source)?;
    Ok(out)
}

/// `reset`.
#[pyfunction]
#[pyo3(name = "reset", signature = (source))]
fn reset(py: Python<'_>, source: String) -> PyResult<Py<PyAny>> {
    reset_inner(source)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn close_inner() -> Result<(), String> {
    port::close()?;
    Ok(())
}

/// `close`.
#[pyfunction]
#[pyo3(name = "close", signature = ())]
fn close() -> PyResult<()> {
    close_inner().map_err(error)
}

fn schema_inner() -> Result<Vec<Vec<serde_json::Value>>, String> {
    let out = port::schema()?;
    Ok(out)
}

/// `schema`.
#[pyfunction]
#[pyo3(name = "schema", signature = ())]
fn schema(py: Python<'_>) -> PyResult<Py<PyAny>> {
    schema_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn columns_inner(table: String) -> Result<Vec<Vec<serde_json::Value>>, String> {
    let out = port::columns(table)?;
    Ok(out)
}

/// `columns`.
#[pyfunction]
#[pyo3(name = "columns", signature = (table))]
fn columns(py: Python<'_>, table: String) -> PyResult<Py<PyAny>> {
    columns_inner(table)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn one_inner(sql: String, args: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let args: Vec<serde_json::Value> = crate::pyconv::FromPy::from_py(&args)?;
    let out = port::one(sql, args)?;
    Ok(out)
}

/// `one`.
#[pyfunction]
#[pyo3(name = "one", signature = (sql, args))]
fn one(py: Python<'_>, sql: String, args: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    one_inner(sql, args)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rows_inner(sql: String, args: Bound<'_, PyAny>) -> Result<Vec<serde_json::Value>, String> {
    let args: Vec<serde_json::Value> = crate::pyconv::FromPy::from_py(&args)?;
    let out = port::rows(sql, args)?;
    Ok(out)
}

/// `rows`.
#[pyfunction]
#[pyo3(name = "rows", signature = (sql, args))]
fn rows(py: Python<'_>, sql: String, args: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rows_inner(sql, args)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn side_one_inner(sql: String) -> Result<serde_json::Value, String> {
    let out = port::side_one(sql)?;
    Ok(out)
}

/// `side_one`.
#[pyfunction]
#[pyo3(name = "side_one", signature = (sql))]
fn side_one(py: Python<'_>, sql: String) -> PyResult<Py<PyAny>> {
    side_one_inner(sql)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn begin_run_inner(settings: Bound<'_, PyAny>) -> Result<i64, String> {
    let settings: serde_json::Value = crate::pyconv::FromPy::from_py(&settings)?;
    let out = port::begin_run(settings)?;
    Ok(out)
}

/// `begin_run`.
#[pyfunction]
#[pyo3(name = "begin_run", signature = (settings))]
fn begin_run(settings: Bound<'_, PyAny>) -> PyResult<i64> {
    begin_run_inner(settings).map_err(error)
}

fn end_run_inner(run_id: i64, summary: Bound<'_, PyAny>) -> Result<(), String> {
    let summary: serde_json::Value = crate::pyconv::FromPy::from_py(&summary)?;
    port::end_run(run_id, summary)?;
    Ok(())
}

/// `end_run`.
#[pyfunction]
#[pyo3(name = "end_run", signature = (run_id, summary))]
fn end_run(run_id: i64, summary: Bound<'_, PyAny>) -> PyResult<()> {
    end_run_inner(run_id, summary).map_err(error)
}

fn add_vitals_inner(run_id: i64, data: Bound<'_, PyAny>) -> Result<(), String> {
    let data: serde_json::Value = crate::pyconv::FromPy::from_py(&data)?;
    port::add_vitals(run_id, data)?;
    Ok(())
}

/// `add_vitals`.
#[pyfunction]
#[pyo3(name = "add_vitals", signature = (run_id, data))]
fn add_vitals(run_id: i64, data: Bound<'_, PyAny>) -> PyResult<()> {
    add_vitals_inner(run_id, data).map_err(error)
}

fn done_inner(path: String, size: i64, mtime_ns: i64) -> Result<serde_json::Value, String> {
    let out = port::done(path, size, mtime_ns)?;
    Ok(out)
}

/// `done`.
#[pyfunction]
#[pyo3(name = "done", signature = (path, size, mtime_ns))]
fn done(py: Python<'_>, path: String, size: i64, mtime_ns: i64) -> PyResult<Py<PyAny>> {
    done_inner(path, size, mtime_ns)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn voices_only_inner(path: String, size: i64, mtime_ns: i64) -> Result<serde_json::Value, String> {
    let out = port::voices_only(path, size, mtime_ns)?;
    Ok(out)
}

/// `voices_only`.
#[pyfunction]
#[pyo3(name = "voices_only", signature = (path, size, mtime_ns))]
fn voices_only(py: Python<'_>, path: String, size: i64, mtime_ns: i64) -> PyResult<Py<PyAny>> {
    voices_only_inner(path, size, mtime_ns)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn known_voices_in_inner(media_id: i64) -> Result<Vec<String>, String> {
    let out = port::known_voices_in(media_id)?;
    Ok(out)
}

/// `known_voices_in`.
#[pyfunction]
#[pyo3(name = "known_voices_in", signature = (media_id))]
fn known_voices_in(media_id: i64) -> PyResult<Vec<String>> {
    known_voices_in_inner(media_id).map_err(error)
}

fn named_voice_vectors_inner() -> Result<serde_json::Value, String> {
    let out = port::named_voice_vectors()?;
    Ok(out)
}

/// `named_voice_vectors`.
#[pyfunction]
#[pyo3(name = "named_voice_vectors", signature = ())]
fn named_voice_vectors(py: Python<'_>) -> PyResult<Py<PyAny>> {
    named_voice_vectors_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn voice_vectors_inner(ids: Vec<i64>) -> Result<serde_json::Value, String> {
    let out = port::voice_vectors(ids)?;
    Ok(out)
}

/// `voice_vectors`.
#[pyfunction]
#[pyo3(name = "voice_vectors", signature = (ids))]
fn voice_vectors(py: Python<'_>, ids: Vec<i64>) -> PyResult<Py<PyAny>> {
    voice_vectors_inner(ids)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn voices_of_inner(media_id: i64) -> Result<serde_json::Value, String> {
    let out = port::voices_of(media_id)?;
    Ok(out)
}

/// `voices_of`.
#[pyfunction]
#[pyo3(name = "voices_of", signature = (media_id))]
fn voices_of(py: Python<'_>, media_id: i64) -> PyResult<Py<PyAny>> {
    voices_of_inner(media_id)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn same_audio_inner(key: String, path: String) -> Result<serde_json::Value, String> {
    let out = port::same_audio(key, path)?;
    Ok(out)
}

/// `same_audio`.
#[pyfunction]
#[pyo3(name = "same_audio", signature = (key, path))]
fn same_audio(py: Python<'_>, key: String, path: String) -> PyResult<Py<PyAny>> {
    same_audio_inner(key, path)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn same_sound_inner(audio_key: String, path: String) -> Result<serde_json::Value, String> {
    let out = port::same_sound(audio_key, path)?;
    Ok(out)
}

/// `same_sound`.
#[pyfunction]
#[pyo3(name = "same_sound", signature = (audio_key, path))]
fn same_sound(py: Python<'_>, audio_key: String, path: String) -> PyResult<Py<PyAny>> {
    same_sound_inner(audio_key, path)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn reuse_transcription_inner(
    src_id: i64,
    dst_id: i64,
    audio_key: Option<String>,
) -> Result<i64, String> {
    let out = port::reuse_transcription(src_id, dst_id, audio_key)?;
    Ok(out)
}

/// `reuse_transcription`.
#[pyfunction]
#[pyo3(name = "reuse_transcription", signature = (src_id, dst_id, audio_key=None))]
fn reuse_transcription(src_id: i64, dst_id: i64, audio_key: Option<String>) -> PyResult<i64> {
    reuse_transcription_inner(src_id, dst_id, audio_key).map_err(error)
}

fn set_audio_key_inner(media_id: i64, audio_key: String) -> Result<(), String> {
    port::set_audio_key(media_id, audio_key)?;
    Ok(())
}

/// `set_audio_key`.
#[pyfunction]
#[pyo3(name = "set_audio_key", signature = (media_id, audio_key))]
fn set_audio_key(media_id: i64, audio_key: String) -> PyResult<()> {
    set_audio_key_inner(media_id, audio_key).map_err(error)
}

fn media_id_inner(path: String) -> Result<Option<i64>, String> {
    let out = port::media_id(path)?;
    Ok(out)
}

/// `media_id`.
#[pyfunction]
#[pyo3(name = "media_id", signature = (path))]
fn media_id(path: String) -> PyResult<Option<i64>> {
    media_id_inner(path).map_err(error)
}

fn upsert_media_inner(
    path: String,
    fs: Bound<'_, PyAny>,
    info: Bound<'_, PyAny>,
    key: Option<String>,
    probe: Option<Bound<'_, PyAny>>,
    archive: Option<Bound<'_, PyAny>>,
    audio_key: Option<String>,
) -> Result<i64, String> {
    let fs: serde_json::Value = crate::pyconv::FromPy::from_py(&fs)?;
    let info: serde_json::Value = crate::pyconv::FromPy::from_py(&info)?;
    let probe: Option<serde_json::Value> = match &probe {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let archive: Option<serde_json::Value> = match &archive {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::upsert_media(path, fs, info, key, probe, archive, audio_key)?;
    Ok(out)
}

/// `upsert_media`.
#[pyfunction]
#[pyo3(name = "upsert_media", signature = (path, fs, info, key=None, probe=None, archive=None, audio_key=None))]
fn upsert_media(
    path: String,
    fs: Bound<'_, PyAny>,
    info: Bound<'_, PyAny>,
    key: Option<String>,
    probe: Option<Bound<'_, PyAny>>,
    archive: Option<Bound<'_, PyAny>>,
    audio_key: Option<String>,
) -> PyResult<i64> {
    upsert_media_inner(path, fs, info, key, probe, archive, audio_key).map_err(error)
}

fn save_result_inner(
    media_id: i64,
    run_id: Option<i64>,
    fields: Bound<'_, PyAny>,
) -> Result<(), String> {
    let fields: serde_json::Value = crate::pyconv::FromPy::from_py(&fields)?;
    port::save_result(media_id, run_id, fields)?;
    Ok(())
}

/// `save_result`.
#[pyfunction]
#[pyo3(name = "save_result", signature = (media_id, run_id, fields))]
fn save_result(media_id: i64, run_id: Option<i64>, fields: Bound<'_, PyAny>) -> PyResult<()> {
    save_result_inner(media_id, run_id, fields).map_err(error)
}

fn save_segments_inner(
    media_id: i64,
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    languages: Bound<'_, PyAny>,
    translations: Option<Bound<'_, PyAny>>,
) -> Result<(), String> {
    let segs: Vec<Vec<serde_json::Value>> = crate::pyconv::FromPy::from_py(&segs)?;
    let speakers: Vec<serde_json::Value> = crate::pyconv::FromPy::from_py(&speakers)?;
    let languages: Vec<serde_json::Value> = crate::pyconv::FromPy::from_py(&languages)?;
    let translations: Option<Vec<serde_json::Value>> = match &translations {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    port::save_segments(media_id, segs, speakers, languages, translations)?;
    Ok(())
}

/// `save_segments`.
#[pyfunction]
#[pyo3(name = "save_segments", signature = (media_id, segs, speakers, languages, translations=None))]
fn save_segments(
    media_id: i64,
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    languages: Bound<'_, PyAny>,
    translations: Option<Bound<'_, PyAny>>,
) -> PyResult<()> {
    save_segments_inner(media_id, segs, speakers, languages, translations).map_err(error)
}

fn set_outputs_inner(media_id: i64, outputs: Vec<String>) -> Result<(), String> {
    port::set_outputs(media_id, outputs)?;
    Ok(())
}

/// `set_outputs`.
#[pyfunction]
#[pyo3(name = "set_outputs", signature = (media_id, outputs))]
fn set_outputs(media_id: i64, outputs: Vec<String>) -> PyResult<()> {
    set_outputs_inner(media_id, outputs).map_err(error)
}

fn save_translation_inner(media_id: i64, lines: Vec<String>) -> Result<(), String> {
    port::save_translation(media_id, lines)?;
    Ok(())
}

/// `save_translation`.
#[pyfunction]
#[pyo3(name = "save_translation", signature = (media_id, lines))]
fn save_translation(media_id: i64, lines: Vec<String>) -> PyResult<()> {
    save_translation_inner(media_id, lines).map_err(error)
}

fn has_voice_inner(media_id: i64) -> Result<bool, String> {
    let out = port::has_voice(media_id)?;
    Ok(out)
}

/// `has_voice`.
#[pyfunction]
#[pyo3(name = "has_voice", signature = (media_id))]
fn has_voice(media_id: i64) -> PyResult<bool> {
    has_voice_inner(media_id).map_err(error)
}

fn save_voice_inner(
    media_id: i64,
    model: String,
    speakers: Bound<'_, PyAny>,
    windows: Bound<'_, PyAny>,
    turns: Bound<'_, PyAny>,
) -> Result<(), String> {
    let speakers: serde_json::Value = crate::pyconv::FromPy::from_py(&speakers)?;
    let windows: Vec<Vec<serde_json::Value>> = crate::pyconv::FromPy::from_py(&windows)?;
    let turns: Vec<Vec<serde_json::Value>> = crate::pyconv::FromPy::from_py(&turns)?;
    port::save_voice(media_id, model, speakers, windows, turns)?;
    Ok(())
}

/// `save_voice`.
#[pyfunction]
#[pyo3(name = "save_voice", signature = (media_id, model, speakers, windows, turns))]
fn save_voice(
    media_id: i64,
    model: String,
    speakers: Bound<'_, PyAny>,
    windows: Bound<'_, PyAny>,
    turns: Bound<'_, PyAny>,
) -> PyResult<()> {
    save_voice_inner(media_id, model, speakers, windows, turns).map_err(error)
}

fn media_inner(path: String) -> Result<serde_json::Value, String> {
    let out = port::media(path)?;
    Ok(out)
}

/// `media`.
#[pyfunction]
#[pyo3(name = "media", signature = (path))]
fn media(py: Python<'_>, path: String) -> PyResult<Py<PyAny>> {
    media_inner(path)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn media_many_inner(paths: Vec<String>) -> Result<serde_json::Value, String> {
    let out = port::media_many(paths)?;
    Ok(out)
}

/// `media_many`.
#[pyfunction]
#[pyo3(name = "media_many", signature = (paths))]
fn media_many(py: Python<'_>, paths: Vec<String>) -> PyResult<Py<PyAny>> {
    media_many_inner(paths)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn set_voice_model_inner(media_id: i64, model: Option<String>) -> Result<(), String> {
    port::set_voice_model(media_id, model)?;
    Ok(())
}

/// `set_voice_model`.
#[pyfunction]
#[pyo3(name = "set_voice_model", signature = (media_id, model))]
fn set_voice_model(media_id: i64, model: Option<String>) -> PyResult<()> {
    set_voice_model_inner(media_id, model).map_err(error)
}

fn set_speakers_inner(media_id: i64, speakers: Bound<'_, PyAny>) -> Result<(), String> {
    let speakers: Vec<serde_json::Value> = crate::pyconv::FromPy::from_py(&speakers)?;
    port::set_speakers(media_id, speakers)?;
    Ok(())
}

/// `set_speakers`.
#[pyfunction]
#[pyo3(name = "set_speakers", signature = (media_id, speakers))]
fn set_speakers(media_id: i64, speakers: Bound<'_, PyAny>) -> PyResult<()> {
    set_speakers_inner(media_id, speakers).map_err(error)
}

fn segments_inner(media_id: i64) -> Result<serde_json::Value, String> {
    let out = port::segments(media_id)?;
    Ok(out)
}

/// `segments`.
#[pyfunction]
#[pyo3(name = "segments", signature = (media_id))]
fn segments(py: Python<'_>, media_id: i64) -> PyResult<Py<PyAny>> {
    segments_inner(media_id)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn turns_inner(media_id: i64, label: Option<String>) -> Result<serde_json::Value, String> {
    let out = port::turns(media_id, label)?;
    Ok(out)
}

/// `turns`.
#[pyfunction]
#[pyo3(name = "turns", signature = (media_id, label=None))]
fn turns(py: Python<'_>, media_id: i64, label: Option<String>) -> PyResult<Py<PyAny>> {
    turns_inner(media_id, label)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn search_inner(
    query: String,
    language: Option<String>,
    speaker: Option<String>,
    path_like: Option<String>,
    limit: i64,
) -> Result<serde_json::Value, String> {
    let out = port::search(query, language, speaker, path_like, limit)?;
    Ok(out)
}

/// `search`.
#[pyfunction]
#[pyo3(name = "search", signature = (query, language=None, speaker=None, path_like=None, limit=20))]
fn search(
    py: Python<'_>,
    query: String,
    language: Option<String>,
    speaker: Option<String>,
    path_like: Option<String>,
    limit: i64,
) -> PyResult<Py<PyAny>> {
    search_inner(query, language, speaker, path_like, limit)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn stats_inner() -> Result<serde_json::Value, String> {
    let out = port::stats()?;
    Ok(out)
}

/// `stats`.
#[pyfunction]
#[pyo3(name = "stats", signature = ())]
fn stats(py: Python<'_>) -> PyResult<Py<PyAny>> {
    stats_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn timings_inner(runs: i64) -> Result<serde_json::Value, String> {
    let out = port::timings(runs)?;
    Ok(out)
}

/// `timings`.
#[pyfunction]
#[pyo3(name = "timings", signature = (runs=5))]
fn timings(py: Python<'_>, runs: i64) -> PyResult<Py<PyAny>> {
    timings_inner(runs)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn speakers_inner(
    path: Option<String>,
    unnamed: bool,
    voice: Option<String>,
) -> Result<serde_json::Value, String> {
    let out = port::speakers(path, unnamed, voice)?;
    Ok(out)
}

/// `speakers`.
#[pyfunction]
#[pyo3(name = "speakers", signature = (path=None, unnamed=false, voice=None))]
fn speakers(
    py: Python<'_>,
    path: Option<String>,
    unnamed: bool,
    voice: Option<String>,
) -> PyResult<Py<PyAny>> {
    speakers_inner(path, unnamed, voice)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn voices_inner() -> Result<serde_json::Value, String> {
    let out = port::voices()?;
    Ok(out)
}

/// `voices`.
#[pyfunction]
#[pyo3(name = "voices", signature = ())]
fn voices(py: Python<'_>) -> PyResult<Py<PyAny>> {
    voices_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn speaker_by_id_inner(speaker_id: i64) -> Result<serde_json::Value, String> {
    let out = port::speaker_by_id(speaker_id)?;
    Ok(out)
}

/// `speaker_by_id`.
#[pyfunction]
#[pyo3(name = "speaker_by_id", signature = (speaker_id))]
fn speaker_by_id(py: Python<'_>, speaker_id: i64) -> PyResult<Py<PyAny>> {
    speaker_by_id_inner(speaker_id)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn unname_speakers_inner(speaker_ids: Vec<i64>) -> Result<i64, String> {
    let out = port::unname_speakers(speaker_ids)?;
    Ok(out)
}

/// `unname_speakers`.
#[pyfunction]
#[pyo3(name = "unname_speakers", signature = (speaker_ids))]
fn unname_speakers(speaker_ids: Vec<i64>) -> PyResult<i64> {
    unname_speakers_inner(speaker_ids).map_err(error)
}

fn rename_voice_inner(old: String, new: String) -> Result<Vec<serde_json::Value>, String> {
    let out = port::rename_voice(old, new)?;
    Ok(out)
}

/// `rename_voice`.
#[pyfunction]
#[pyo3(name = "rename_voice", signature = (old, new))]
fn rename_voice(py: Python<'_>, old: String, new: String) -> PyResult<Py<PyAny>> {
    rename_voice_inner(old, new)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn merges_inner(into: Option<String>, include_undone: bool) -> Result<serde_json::Value, String> {
    let out = port::merges(into, include_undone)?;
    Ok(out)
}

/// `merges`.
#[pyfunction]
#[pyo3(name = "merges", signature = (into=None, include_undone=false))]
fn merges(py: Python<'_>, into: Option<String>, include_undone: bool) -> PyResult<Py<PyAny>> {
    merges_inner(into, include_undone)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn unmerge_inner(merge_id: i64, name: Option<String>) -> Result<serde_json::Value, String> {
    let out = port::unmerge(merge_id, name)?;
    Ok(out)
}

/// `unmerge`.
#[pyfunction]
#[pyo3(name = "unmerge", signature = (merge_id, name=None))]
fn unmerge(py: Python<'_>, merge_id: i64, name: Option<String>) -> PyResult<Py<PyAny>> {
    unmerge_inner(merge_id, name)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn delete_voice_inner(name: String) -> Result<i64, String> {
    let out = port::delete_voice(name)?;
    Ok(out)
}

/// `delete_voice`.
#[pyfunction]
#[pyo3(name = "delete_voice", signature = (name))]
fn delete_voice(name: String) -> PyResult<i64> {
    delete_voice_inner(name).map_err(error)
}

fn centroids_inner() -> Result<serde_json::Value, String> {
    let out = port::centroids()?;
    Ok(out)
}

/// `centroids`.
#[pyfunction]
#[pyo3(name = "centroids", signature = ())]
fn centroids(py: Python<'_>) -> PyResult<Py<PyAny>> {
    centroids_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn windows_inner(speaker_id: i64) -> Result<serde_json::Value, String> {
    let out = port::windows(speaker_id)?;
    Ok(out)
}

/// `windows`.
#[pyfunction]
#[pyo3(name = "windows", signature = (speaker_id))]
fn windows(py: Python<'_>, speaker_id: i64) -> PyResult<Py<PyAny>> {
    windows_inner(speaker_id)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn speaker_inner(reference: String) -> Result<serde_json::Value, String> {
    let out = port::speaker(reference)?;
    Ok(out)
}

/// `speaker`.
#[pyfunction]
#[pyo3(name = "speaker", signature = (reference))]
fn speaker(py: Python<'_>, reference: String) -> PyResult<Py<PyAny>> {
    speaker_inner(reference)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn voice_inner(name: String) -> Result<serde_json::Value, String> {
    let out = port::voice(name)?;
    Ok(out)
}

/// `voice`.
#[pyfunction]
#[pyo3(name = "voice", signature = (name))]
fn voice(py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
    voice_inner(name)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn name_speakers_inner(name: String, speaker_ids: Vec<i64>) -> Result<i64, String> {
    let out = port::name_speakers(name, speaker_ids)?;
    Ok(out)
}

/// `name_speakers`.
#[pyfunction]
#[pyo3(name = "name_speakers", signature = (name, speaker_ids))]
fn name_speakers(name: String, speaker_ids: Vec<i64>) -> PyResult<i64> {
    name_speakers_inner(name, speaker_ids).map_err(error)
}

fn group_speakers_inner(
    media_id: Option<i64>,
    sim: f64,
    min_seconds: f64,
    regroup: bool,
) -> Result<serde_json::Value, String> {
    let out = port::group_speakers(media_id, sim, min_seconds, regroup)?;
    Ok(out)
}

/// `group_speakers`.
#[pyfunction]
#[pyo3(name = "group_speakers", signature = (media_id=None, sim=0.70, min_seconds=8.0, regroup=false))]
fn group_speakers(
    py: Python<'_>,
    media_id: Option<i64>,
    sim: f64,
    min_seconds: f64,
    regroup: bool,
) -> PyResult<Py<PyAny>> {
    group_speakers_inner(media_id, sim, min_seconds, regroup)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn fts_query_inner(q: String) -> Result<String, String> {
    let out = port::fts_query(q)?;
    Ok(out)
}

/// `fts_query`.
#[pyfunction]
#[pyo3(name = "fts_query", signature = (q))]
fn fts_query(q: String) -> PyResult<String> {
    fts_query_inner(q).map_err(error)
}

fn media_date_inner(
    created: Bound<'_, PyAny>,
    birthtime: Option<f64>,
    mtime_ns: Option<i64>,
) -> Result<Option<f64>, String> {
    let created: serde_json::Value = crate::pyconv::FromPy::from_py(&created)?;
    let out = port::media_date(created, birthtime, mtime_ns)?;
    Ok(out)
}

/// `media_date`.
#[pyfunction]
#[pyo3(name = "media_date", signature = (created, birthtime, mtime_ns))]
fn media_date(
    created: Bound<'_, PyAny>,
    birthtime: Option<f64>,
    mtime_ns: Option<i64>,
) -> PyResult<Option<f64>> {
    media_date_inner(created, birthtime, mtime_ns).map_err(error)
}

fn is_busy_inner(text: String) -> Result<bool, String> {
    let out = port::is_busy(text)?;
    Ok(out)
}

/// `is_busy`.
#[pyfunction]
#[pyo3(name = "is_busy", signature = (text))]
fn is_busy(text: String) -> PyResult<bool> {
    is_busy_inner(text).map_err(error)
}

fn blob_of_inner(vec: Vec<f64>) -> Result<serde_json::Value, String> {
    let out = port::blob_of(vec)?;
    Ok(out)
}

/// `blob_of`.
#[pyfunction]
#[pyo3(name = "blob_of", signature = (vec))]
fn blob_of(py: Python<'_>, vec: Vec<f64>) -> PyResult<Py<PyAny>> {
    blob_of_inner(vec)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn vec_of_inner(blob: Bound<'_, PyAny>) -> Result<Vec<f64>, String> {
    let blob: serde_json::Value = crate::pyconv::FromPy::from_py(&blob)?;
    let out = port::vec_of(blob)?;
    Ok(out)
}

/// `vec_of`.
#[pyfunction]
#[pyo3(name = "vec_of", signature = (blob))]
fn vec_of(blob: Bound<'_, PyAny>) -> PyResult<Vec<f64>> {
    vec_of_inner(blob).map_err(error)
}

fn damage_inner(index: String) -> Result<i64, String> {
    let out = port::damage(index)?;
    Ok(out)
}

/// `damage`.
#[pyfunction]
#[pyo3(name = "damage", signature = (index))]
fn damage(index: String) -> PyResult<i64> {
    damage_inner(index).map_err(error)
}

fn is_corrupt_inner(kind: String, text: String) -> Result<bool, String> {
    let out = port::is_corrupt(kind, text)?;
    Ok(out)
}

/// `is_corrupt`.
#[pyfunction]
#[pyo3(name = "is_corrupt", signature = (kind, text))]
fn is_corrupt(kind: String, text: String) -> PyResult<bool> {
    is_corrupt_inner(kind, text).map_err(error)
}

fn risky_place_inner(path: String) -> Result<Option<String>, String> {
    let out = port::risky_place(path)?;
    Ok(out)
}

/// `risky_place`.
#[pyfunction]
#[pyo3(name = "risky_place", signature = (path))]
fn risky_place(path: String) -> PyResult<Option<String>> {
    risky_place_inner(path).map_err(error)
}

fn check_inner(thorough: bool) -> Result<serde_json::Value, String> {
    let out = port::check(thorough)?;
    Ok(out)
}

/// `check`.
#[pyfunction]
#[pyo3(name = "check", signature = (thorough=false))]
fn check(py: Python<'_>, thorough: bool) -> PyResult<Py<PyAny>> {
    check_inner(thorough)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn check_at_inner(path: String, thorough: bool) -> Result<serde_json::Value, String> {
    let out = port::check_at(path, thorough)?;
    Ok(out)
}

/// `check_at`.
#[pyfunction]
#[pyo3(name = "check_at", signature = (path, thorough=false))]
fn check_at(py: Python<'_>, path: String, thorough: bool) -> PyResult<Py<PyAny>> {
    check_at_inner(path, thorough)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rebuild_indexes_inner(names: Option<Bound<'_, PyAny>>) -> Result<serde_json::Value, String> {
    let names: Option<serde_json::Value> = match &names {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::rebuild_indexes(names)?;
    Ok(out)
}

/// `rebuild_indexes`.
#[pyfunction]
#[pyo3(name = "rebuild_indexes", signature = (names=None))]
fn rebuild_indexes(py: Python<'_>, names: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    rebuild_indexes_inner(names)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn side_dbs_inner() -> Result<Vec<Vec<String>>, String> {
    let out = port::side_dbs()?;
    Ok(out)
}

/// `side_dbs`.
#[pyfunction]
#[pyo3(name = "side_dbs", signature = ())]
fn side_dbs(py: Python<'_>) -> PyResult<Py<PyAny>> {
    side_dbs_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn check_side_inner() -> Result<Vec<serde_json::Value>, String> {
    let out = port::check_side()?;
    Ok(out)
}

/// `check_side`.
#[pyfunction]
#[pyo3(name = "check_side", signature = ())]
fn check_side(py: Python<'_>) -> PyResult<Py<PyAny>> {
    check_side_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn heal_inner() -> Result<serde_json::Value, String> {
    let out = port::heal()?;
    Ok(out)
}

/// `heal`.
#[pyfunction]
#[pyo3(name = "heal", signature = ())]
fn heal(py: Python<'_>) -> PyResult<Py<PyAny>> {
    heal_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn explain_inner() -> Result<String, String> {
    let out = port::explain()?;
    Ok(out)
}

/// `explain`.
#[pyfunction]
#[pyo3(name = "explain", signature = ())]
fn explain() -> PyResult<String> {
    explain_inner().map_err(error)
}

fn salvage_inner(force: bool) -> Result<serde_json::Value, String> {
    let out = port::salvage(force)?;
    Ok(out)
}

/// `salvage`.
#[pyfunction]
#[pyo3(name = "salvage", signature = (force=false))]
fn salvage(py: Python<'_>, force: bool) -> PyResult<Py<PyAny>> {
    salvage_inner(force)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn files_inner() -> Result<Vec<String>, String> {
    let out = port::files()?;
    Ok(out)
}

/// `files`.
#[pyfunction]
#[pyo3(name = "files", signature = ())]
fn files() -> PyResult<Vec<String>> {
    files_inner().map_err(error)
}

fn sql_inner(query: String, max_rows: i64, timeout: f64) -> Result<serde_json::Value, String> {
    let out = port::sql(query, max_rows, timeout)?;
    Ok(out)
}

/// `sql`.
#[pyfunction]
#[pyo3(name = "sql", signature = (query, max_rows=1000, timeout=5.0))]
fn sql(py: Python<'_>, query: String, max_rows: i64, timeout: f64) -> PyResult<Py<PyAny>> {
    sql_inner(query, max_rows, timeout)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn sql_tables_inner() -> Result<Vec<serde_json::Value>, String> {
    let out = port::sql_tables()?;
    Ok(out)
}

/// `sql_tables`.
#[pyfunction]
#[pyo3(name = "sql_tables", signature = ())]
fn sql_tables(py: Python<'_>) -> PyResult<Py<PyAny>> {
    sql_tables_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn upkeep_scene_inner(name: String) -> Result<Vec<serde_json::Value>, String> {
    let out = port::upkeep_scene(name)?;
    Ok(out)
}

/// `upkeep_scene`.
#[pyfunction]
#[pyo3(name = "upkeep_scene", signature = (name))]
fn upkeep_scene(py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
    upkeep_scene_inner(name)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(reset, m)?)?;
    m.add_function(wrap_pyfunction!(close, m)?)?;
    m.add_function(wrap_pyfunction!(schema, m)?)?;
    m.add_function(wrap_pyfunction!(columns, m)?)?;
    m.add_function(wrap_pyfunction!(one, m)?)?;
    m.add_function(wrap_pyfunction!(rows, m)?)?;
    m.add_function(wrap_pyfunction!(side_one, m)?)?;
    m.add_function(wrap_pyfunction!(begin_run, m)?)?;
    m.add_function(wrap_pyfunction!(end_run, m)?)?;
    m.add_function(wrap_pyfunction!(add_vitals, m)?)?;
    m.add_function(wrap_pyfunction!(done, m)?)?;
    m.add_function(wrap_pyfunction!(voices_only, m)?)?;
    m.add_function(wrap_pyfunction!(known_voices_in, m)?)?;
    m.add_function(wrap_pyfunction!(named_voice_vectors, m)?)?;
    m.add_function(wrap_pyfunction!(voice_vectors, m)?)?;
    m.add_function(wrap_pyfunction!(voices_of, m)?)?;
    m.add_function(wrap_pyfunction!(same_audio, m)?)?;
    m.add_function(wrap_pyfunction!(same_sound, m)?)?;
    m.add_function(wrap_pyfunction!(reuse_transcription, m)?)?;
    m.add_function(wrap_pyfunction!(set_audio_key, m)?)?;
    m.add_function(wrap_pyfunction!(media_id, m)?)?;
    m.add_function(wrap_pyfunction!(upsert_media, m)?)?;
    m.add_function(wrap_pyfunction!(save_result, m)?)?;
    m.add_function(wrap_pyfunction!(save_segments, m)?)?;
    m.add_function(wrap_pyfunction!(set_outputs, m)?)?;
    m.add_function(wrap_pyfunction!(save_translation, m)?)?;
    m.add_function(wrap_pyfunction!(has_voice, m)?)?;
    m.add_function(wrap_pyfunction!(save_voice, m)?)?;
    m.add_function(wrap_pyfunction!(media, m)?)?;
    m.add_function(wrap_pyfunction!(media_many, m)?)?;
    m.add_function(wrap_pyfunction!(set_voice_model, m)?)?;
    m.add_function(wrap_pyfunction!(set_speakers, m)?)?;
    m.add_function(wrap_pyfunction!(segments, m)?)?;
    m.add_function(wrap_pyfunction!(turns, m)?)?;
    m.add_function(wrap_pyfunction!(search, m)?)?;
    m.add_function(wrap_pyfunction!(stats, m)?)?;
    m.add_function(wrap_pyfunction!(timings, m)?)?;
    m.add_function(wrap_pyfunction!(speakers, m)?)?;
    m.add_function(wrap_pyfunction!(voices, m)?)?;
    m.add_function(wrap_pyfunction!(speaker_by_id, m)?)?;
    m.add_function(wrap_pyfunction!(unname_speakers, m)?)?;
    m.add_function(wrap_pyfunction!(rename_voice, m)?)?;
    m.add_function(wrap_pyfunction!(merges, m)?)?;
    m.add_function(wrap_pyfunction!(unmerge, m)?)?;
    m.add_function(wrap_pyfunction!(delete_voice, m)?)?;
    m.add_function(wrap_pyfunction!(centroids, m)?)?;
    m.add_function(wrap_pyfunction!(windows, m)?)?;
    m.add_function(wrap_pyfunction!(speaker, m)?)?;
    m.add_function(wrap_pyfunction!(voice, m)?)?;
    m.add_function(wrap_pyfunction!(name_speakers, m)?)?;
    m.add_function(wrap_pyfunction!(group_speakers, m)?)?;
    m.add_function(wrap_pyfunction!(fts_query, m)?)?;
    m.add_function(wrap_pyfunction!(media_date, m)?)?;
    m.add_function(wrap_pyfunction!(is_busy, m)?)?;
    m.add_function(wrap_pyfunction!(blob_of, m)?)?;
    m.add_function(wrap_pyfunction!(vec_of, m)?)?;
    m.add_function(wrap_pyfunction!(damage, m)?)?;
    m.add_function(wrap_pyfunction!(is_corrupt, m)?)?;
    m.add_function(wrap_pyfunction!(risky_place, m)?)?;
    m.add_function(wrap_pyfunction!(check, m)?)?;
    m.add_function(wrap_pyfunction!(check_at, m)?)?;
    m.add_function(wrap_pyfunction!(rebuild_indexes, m)?)?;
    m.add_function(wrap_pyfunction!(side_dbs, m)?)?;
    m.add_function(wrap_pyfunction!(check_side, m)?)?;
    m.add_function(wrap_pyfunction!(heal, m)?)?;
    m.add_function(wrap_pyfunction!(explain, m)?)?;
    m.add_function(wrap_pyfunction!(salvage, m)?)?;
    m.add_function(wrap_pyfunction!(files, m)?)?;
    m.add_function(wrap_pyfunction!(sql, m)?)?;
    m.add_function(wrap_pyfunction!(sql_tables, m)?)?;
    m.add_function(wrap_pyfunction!(upkeep_scene, m)?)?;
    Ok(())
}
