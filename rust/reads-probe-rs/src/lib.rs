//! Python bindings for `rust/tools/reads_probe.py`: generated from the signatures in `port.rs` by rust-anything.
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

fn clean_inner(segs: Bound<'_, PyAny>, language: String) -> Result<serde_json::Value, String> {
    let segs: serde_json::Value = crate::pyconv::FromPy::from_py(&segs)?;
    let out = port::clean(segs, language)?;
    Ok(out)
}

/// `clean`.
#[pyfunction]
#[pyo3(name = "clean", signature = (segs, language))]
fn clean(py: Python<'_>, segs: Bound<'_, PyAny>, language: String) -> PyResult<Py<PyAny>> {
    clean_inner(segs, language)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn collapse_inner(text: String, keep: i64) -> Result<String, String> {
    let out = port::collapse(text, keep)?;
    Ok(out)
}

/// `collapse`.
#[pyfunction]
#[pyo3(name = "collapse", signature = (text, keep))]
fn collapse(text: String, keep: i64) -> PyResult<String> {
    collapse_inner(text, keep).map_err(error)
}

fn punctuate_inner(text: String, language: String) -> Result<String, String> {
    let out = port::punctuate(text, language)?;
    Ok(out)
}

/// `punctuate`.
#[pyfunction]
#[pyo3(name = "punctuate", signature = (text, language))]
fn punctuate(text: String, language: String) -> PyResult<String> {
    punctuate_inner(text, language).map_err(error)
}

fn annotations_inner(text: String) -> Result<String, String> {
    let out = port::annotations(text)?;
    Ok(out)
}

/// `annotations`.
#[pyfunction]
#[pyo3(name = "annotations", signature = (text))]
fn annotations(text: String) -> PyResult<String> {
    annotations_inner(text).map_err(error)
}

fn hallucination_inner(text: String) -> Result<bool, String> {
    let out = port::hallucination(text)?;
    Ok(out)
}

/// `hallucination`.
#[pyfunction]
#[pyo3(name = "hallucination", signature = (text))]
fn hallucination(text: String) -> PyResult<bool> {
    hallucination_inner(text).map_err(error)
}

fn key_inner(text: String) -> Result<String, String> {
    let out = port::key(text)?;
    Ok(out)
}

/// `key`.
#[pyfunction]
#[pyo3(name = "key", signature = (text))]
fn key(text: String) -> PyResult<String> {
    key_inner(text).map_err(error)
}

fn probe_language_inner(texts: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let texts: serde_json::Value = crate::pyconv::FromPy::from_py(&texts)?;
    let out = port::probe_language(texts)?;
    Ok(out)
}

/// `probe_language`.
#[pyfunction]
#[pyo3(name = "probe_language", signature = (texts))]
fn probe_language(py: Python<'_>, texts: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    probe_language_inner(texts)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn line_language_inner(text: String) -> Result<serde_json::Value, String> {
    let out = port::line_language(text)?;
    Ok(out)
}

/// `line_language`.
#[pyfunction]
#[pyo3(name = "line_language", signature = (text))]
fn line_language(py: Python<'_>, text: String) -> PyResult<Py<PyAny>> {
    line_language_inner(text)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn hms_inner(t: Bound<'_, PyAny>, ms: bool) -> Result<String, String> {
    let t: serde_json::Value = crate::pyconv::FromPy::from_py(&t)?;
    let out = port::hms(t, ms)?;
    Ok(out)
}

/// `hms`.
#[pyfunction]
#[pyo3(name = "hms", signature = (t, ms))]
fn hms(t: Bound<'_, PyAny>, ms: bool) -> PyResult<String> {
    hms_inner(t, ms).map_err(error)
}

fn srt_inner(segs: Bound<'_, PyAny>) -> Result<String, String> {
    let segs: serde_json::Value = crate::pyconv::FromPy::from_py(&segs)?;
    let out = port::srt(segs)?;
    Ok(out)
}

/// `srt`.
#[pyfunction]
#[pyo3(name = "srt", signature = (segs))]
fn srt(segs: Bound<'_, PyAny>) -> PyResult<String> {
    srt_inner(segs).map_err(error)
}

fn parse_srt_inner(text: String) -> Result<serde_json::Value, String> {
    let out = port::parse_srt(text)?;
    Ok(out)
}

/// `parse_srt`.
#[pyfunction]
#[pyo3(name = "parse_srt", signature = (text))]
fn parse_srt(py: Python<'_>, text: String) -> PyResult<Py<PyAny>> {
    parse_srt_inner(text)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn srt_seconds_inner(timing: String) -> Result<serde_json::Value, String> {
    let out = port::srt_seconds(timing)?;
    Ok(out)
}

/// `srt_seconds`.
#[pyfunction]
#[pyo3(name = "srt_seconds", signature = (timing))]
fn srt_seconds(py: Python<'_>, timing: String) -> PyResult<Py<PyAny>> {
    srt_seconds_inner(timing)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn chunks_inner(line: String) -> Result<serde_json::Value, String> {
    let out = port::chunks(line)?;
    Ok(out)
}

/// `chunks`.
#[pyfunction]
#[pyo3(name = "chunks", signature = (line))]
fn chunks(py: Python<'_>, line: String) -> PyResult<Py<PyAny>> {
    chunks_inner(line)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn dialog_inner(
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    names: Bound<'_, PyAny>,
) -> Result<String, String> {
    let segs: serde_json::Value = crate::pyconv::FromPy::from_py(&segs)?;
    let speakers: serde_json::Value = crate::pyconv::FromPy::from_py(&speakers)?;
    let names: serde_json::Value = crate::pyconv::FromPy::from_py(&names)?;
    let out = port::dialog(segs, speakers, names)?;
    Ok(out)
}

/// `dialog`.
#[pyfunction]
#[pyo3(name = "dialog", signature = (segs, speakers, names))]
fn dialog(
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    names: Bound<'_, PyAny>,
) -> PyResult<String> {
    dialog_inner(segs, speakers, names).map_err(error)
}

fn transcript_doc_inner(
    src: String,
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    translations: Bound<'_, PyAny>,
    extra: Bound<'_, PyAny>,
) -> Result<String, String> {
    let segs: serde_json::Value = crate::pyconv::FromPy::from_py(&segs)?;
    let speakers: serde_json::Value = crate::pyconv::FromPy::from_py(&speakers)?;
    let translations: serde_json::Value = crate::pyconv::FromPy::from_py(&translations)?;
    let extra: serde_json::Value = crate::pyconv::FromPy::from_py(&extra)?;
    let out = port::transcript_doc(src, segs, speakers, translations, extra)?;
    Ok(out)
}

/// `transcript_doc`.
#[pyfunction]
#[pyo3(name = "transcript_doc", signature = (src, segs, speakers, translations, extra))]
fn transcript_doc(
    src: String,
    segs: Bound<'_, PyAny>,
    speakers: Bound<'_, PyAny>,
    translations: Bound<'_, PyAny>,
    extra: Bound<'_, PyAny>,
) -> PyResult<String> {
    transcript_doc_inner(src, segs, speakers, translations, extra).map_err(error)
}

fn tokens_inner(text: String, min_len: i64) -> Result<serde_json::Value, String> {
    let out = port::tokens(text, min_len)?;
    Ok(out)
}

/// `tokens`.
#[pyfunction]
#[pyo3(name = "tokens", signature = (text, min_len))]
fn tokens(py: Python<'_>, text: String, min_len: i64) -> PyResult<Py<PyAny>> {
    tokens_inner(text, min_len)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn norm_inner(word: String) -> Result<String, String> {
    let out = port::norm(word)?;
    Ok(out)
}

/// `norm`.
#[pyfunction]
#[pyo3(name = "norm", signature = (word))]
fn norm(word: String) -> PyResult<String> {
    norm_inner(word).map_err(error)
}

fn extra_stopwords_inner(setting: String) -> Result<serde_json::Value, String> {
    let out = port::extra_stopwords(setting)?;
    Ok(out)
}

/// `extra_stopwords`.
#[pyfunction]
#[pyo3(name = "extra_stopwords", signature = (setting))]
fn extra_stopwords(py: Python<'_>, setting: String) -> PyResult<Py<PyAny>> {
    extra_stopwords_inner(setting)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn svg_inner(
    words: Bound<'_, PyAny>,
    width: i64,
    height: i64,
    title: String,
) -> Result<String, String> {
    let words: serde_json::Value = crate::pyconv::FromPy::from_py(&words)?;
    let out = port::svg(words, width, height, title)?;
    Ok(out)
}

/// `svg`.
#[pyfunction]
#[pyo3(name = "svg", signature = (words, width, height, title))]
fn svg(words: Bound<'_, PyAny>, width: i64, height: i64, title: String) -> PyResult<String> {
    svg_inner(words, width, height, title).map_err(error)
}

fn rule_parse_inner(text: String) -> Result<serde_json::Value, String> {
    let out = port::rule_parse(text)?;
    Ok(out)
}

/// `rule_parse`.
#[pyfunction]
#[pyo3(name = "rule_parse", signature = (text))]
fn rule_parse(py: Python<'_>, text: String) -> PyResult<Py<PyAny>> {
    rule_parse_inner(text)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_text_inner(node: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_text(node)?;
    Ok(out)
}

/// `rule_text`.
#[pyfunction]
#[pyo3(name = "rule_text", signature = (node))]
fn rule_text(py: Python<'_>, node: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_text_inner(node)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_normalize_inner(node: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_normalize(node)?;
    Ok(out)
}

/// `rule_normalize`.
#[pyfunction]
#[pyo3(name = "rule_normalize", signature = (node))]
fn rule_normalize(py: Python<'_>, node: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_normalize_inner(node)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_compile_inner(
    node: Bound<'_, PyAny>,
    fts: bool,
    near: Bound<'_, PyAny>,
) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let near: serde_json::Value = crate::pyconv::FromPy::from_py(&near)?;
    let out = port::rule_compile(node, fts, near)?;
    Ok(out)
}

/// `rule_compile`.
#[pyfunction]
#[pyo3(name = "rule_compile", signature = (node, fts, near))]
fn rule_compile(
    py: Python<'_>,
    node: Bound<'_, PyAny>,
    fts: bool,
    near: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    rule_compile_inner(node, fts, near)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_check_inner(node: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_check(node)?;
    Ok(out)
}

/// `rule_check`.
#[pyfunction]
#[pyo3(name = "rule_check", signature = (node))]
fn rule_check(py: Python<'_>, node: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_check_inner(node)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_hint_inner(node: Bound<'_, PyAny>, fts: bool) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_hint(node, fts)?;
    Ok(out)
}

/// `rule_hint`.
#[pyfunction]
#[pyo3(name = "rule_hint", signature = (node, fts))]
fn rule_hint(py: Python<'_>, node: Bound<'_, PyAny>, fts: bool) -> PyResult<Py<PyAny>> {
    rule_hint_inner(node, fts)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_field_inner(name: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let name: serde_json::Value = crate::pyconv::FromPy::from_py(&name)?;
    let out = port::rule_field(name)?;
    Ok(out)
}

/// `rule_field`.
#[pyfunction]
#[pyo3(name = "rule_field", signature = (name))]
fn rule_field(py: Python<'_>, name: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_field_inner(name)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_fields_inner() -> Result<serde_json::Value, String> {
    let out = port::rule_fields()?;
    Ok(out)
}

/// `rule_fields`.
#[pyfunction]
#[pyo3(name = "rule_fields", signature = ())]
fn rule_fields(py: Python<'_>) -> PyResult<Py<PyAny>> {
    rule_fields_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_terms_inner(v: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let v: serde_json::Value = crate::pyconv::FromPy::from_py(&v)?;
    let out = port::rule_terms(v)?;
    Ok(out)
}

/// `rule_terms`.
#[pyfunction]
#[pyo3(name = "rule_terms", signature = (v))]
fn rule_terms(py: Python<'_>, v: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_terms_inner(v)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_unknown_inner(
    node: Bound<'_, PyAny>,
    known: Bound<'_, PyAny>,
) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let known: serde_json::Value = crate::pyconv::FromPy::from_py(&known)?;
    let out = port::rule_unknown(node, known)?;
    Ok(out)
}

/// `rule_unknown`.
#[pyfunction]
#[pyo3(name = "rule_unknown", signature = (node, known))]
fn rule_unknown(
    py: Python<'_>,
    node: Bound<'_, PyAny>,
    known: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    rule_unknown_inner(node, known)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_custom_inner(node: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_custom(node)?;
    Ok(out)
}

/// `rule_custom`.
#[pyfunction]
#[pyo3(name = "rule_custom", signature = (node))]
fn rule_custom(py: Python<'_>, node: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_custom_inner(node)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn rule_positive_inner(node: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let node: serde_json::Value = crate::pyconv::FromPy::from_py(&node)?;
    let out = port::rule_positive(node)?;
    Ok(out)
}

/// `rule_positive`.
#[pyfunction]
#[pyo3(name = "rule_positive", signature = (node))]
fn rule_positive(py: Python<'_>, node: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    rule_positive_inner(node)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn search_parse_inner(q: String) -> Result<serde_json::Value, String> {
    let out = port::search_parse(q)?;
    Ok(out)
}

/// `search_parse`.
#[pyfunction]
#[pyo3(name = "search_parse", signature = (q))]
fn search_parse(py: Python<'_>, q: String) -> PyResult<Py<PyAny>> {
    search_parse_inner(q)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn search_plain_inner(q: String) -> Result<String, String> {
    let out = port::search_plain(q)?;
    Ok(out)
}

/// `search_plain`.
#[pyfunction]
#[pyo3(name = "search_plain", signature = (q))]
fn search_plain(q: String) -> PyResult<String> {
    search_plain_inner(q).map_err(error)
}

fn search_operators_inner(q: String) -> Result<bool, String> {
    let out = port::search_operators(q)?;
    Ok(out)
}

/// `search_operators`.
#[pyfunction]
#[pyo3(name = "search_operators", signature = (q))]
fn search_operators(q: String) -> PyResult<bool> {
    search_operators_inner(q).map_err(error)
}

fn search_boolean_inner(q: String) -> Result<bool, String> {
    let out = port::search_boolean(q)?;
    Ok(out)
}

/// `search_boolean`.
#[pyfunction]
#[pyo3(name = "search_boolean", signature = (q))]
fn search_boolean(q: String) -> PyResult<bool> {
    search_boolean_inner(q).map_err(error)
}

fn search_fts_inner(words: Bound<'_, PyAny>) -> Result<String, String> {
    let words: serde_json::Value = crate::pyconv::FromPy::from_py(&words)?;
    let out = port::search_fts(words)?;
    Ok(out)
}

/// `search_fts`.
#[pyfunction]
#[pyo3(name = "search_fts", signature = (words))]
fn search_fts(words: Bound<'_, PyAny>) -> PyResult<String> {
    search_fts_inner(words).map_err(error)
}

fn search_rule_inner(
    q: String,
    filters: Bound<'_, PyAny>,
    date_from: String,
    date_to: String,
    min_minutes: Bound<'_, PyAny>,
    max_minutes: Bound<'_, PyAny>,
) -> Result<serde_json::Value, String> {
    let filters: serde_json::Value = crate::pyconv::FromPy::from_py(&filters)?;
    let min_minutes: serde_json::Value = crate::pyconv::FromPy::from_py(&min_minutes)?;
    let max_minutes: serde_json::Value = crate::pyconv::FromPy::from_py(&max_minutes)?;
    let out = port::search_rule(q, filters, date_from, date_to, min_minutes, max_minutes)?;
    Ok(out)
}

/// `search_rule`.
#[pyfunction]
#[pyo3(name = "search_rule", signature = (q, filters, date_from, date_to, min_minutes, max_minutes))]
fn search_rule(
    py: Python<'_>,
    q: String,
    filters: Bound<'_, PyAny>,
    date_from: String,
    date_to: String,
    min_minutes: Bound<'_, PyAny>,
    max_minutes: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    search_rule_inner(q, filters, date_from, date_to, min_minutes, max_minutes)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn when_inner(text: String) -> Result<serde_json::Value, String> {
    let out = port::when(text)?;
    Ok(out)
}

/// `when`.
#[pyfunction]
#[pyo3(name = "when", signature = (text))]
fn when(py: Python<'_>, text: String) -> PyResult<Py<PyAny>> {
    when_inner(text)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(clean, m)?)?;
    m.add_function(wrap_pyfunction!(collapse, m)?)?;
    m.add_function(wrap_pyfunction!(punctuate, m)?)?;
    m.add_function(wrap_pyfunction!(annotations, m)?)?;
    m.add_function(wrap_pyfunction!(hallucination, m)?)?;
    m.add_function(wrap_pyfunction!(key, m)?)?;
    m.add_function(wrap_pyfunction!(probe_language, m)?)?;
    m.add_function(wrap_pyfunction!(line_language, m)?)?;
    m.add_function(wrap_pyfunction!(hms, m)?)?;
    m.add_function(wrap_pyfunction!(srt, m)?)?;
    m.add_function(wrap_pyfunction!(parse_srt, m)?)?;
    m.add_function(wrap_pyfunction!(srt_seconds, m)?)?;
    m.add_function(wrap_pyfunction!(chunks, m)?)?;
    m.add_function(wrap_pyfunction!(dialog, m)?)?;
    m.add_function(wrap_pyfunction!(transcript_doc, m)?)?;
    m.add_function(wrap_pyfunction!(tokens, m)?)?;
    m.add_function(wrap_pyfunction!(norm, m)?)?;
    m.add_function(wrap_pyfunction!(extra_stopwords, m)?)?;
    m.add_function(wrap_pyfunction!(svg, m)?)?;
    m.add_function(wrap_pyfunction!(rule_parse, m)?)?;
    m.add_function(wrap_pyfunction!(rule_text, m)?)?;
    m.add_function(wrap_pyfunction!(rule_normalize, m)?)?;
    m.add_function(wrap_pyfunction!(rule_compile, m)?)?;
    m.add_function(wrap_pyfunction!(rule_check, m)?)?;
    m.add_function(wrap_pyfunction!(rule_hint, m)?)?;
    m.add_function(wrap_pyfunction!(rule_field, m)?)?;
    m.add_function(wrap_pyfunction!(rule_fields, m)?)?;
    m.add_function(wrap_pyfunction!(rule_terms, m)?)?;
    m.add_function(wrap_pyfunction!(rule_unknown, m)?)?;
    m.add_function(wrap_pyfunction!(rule_custom, m)?)?;
    m.add_function(wrap_pyfunction!(rule_positive, m)?)?;
    m.add_function(wrap_pyfunction!(search_parse, m)?)?;
    m.add_function(wrap_pyfunction!(search_plain, m)?)?;
    m.add_function(wrap_pyfunction!(search_operators, m)?)?;
    m.add_function(wrap_pyfunction!(search_boolean, m)?)?;
    m.add_function(wrap_pyfunction!(search_fts, m)?)?;
    m.add_function(wrap_pyfunction!(search_rule, m)?)?;
    m.add_function(wrap_pyfunction!(when, m)?)?;
    Ok(())
}
