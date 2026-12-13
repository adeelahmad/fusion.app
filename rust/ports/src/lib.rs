//! Python bindings for `rust/tools/ports_probe.py`: generated from the signatures in `port.rs` by rust-anything.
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

fn constants_inner() -> Result<Vec<i64>, String> {
    let out = port::constants()?;
    Ok(out)
}

/// `constants`.
#[pyfunction]
#[pyo3(name = "constants", signature = ())]
fn constants() -> PyResult<Vec<i64>> {
    constants_inner().map_err(error)
}

fn role_inner(cmd: Vec<String>) -> Result<String, String> {
    let out = port::role(cmd)?;
    Ok(out)
}

/// `role`.
#[pyfunction]
#[pyo3(name = "role", signature = (cmd))]
fn role(cmd: Vec<String>) -> PyResult<String> {
    role_inner(cmd).map_err(error)
}

fn free_inner(host: String, port: i64) -> Result<bool, String> {
    let out = port::free(host, port)?;
    Ok(out)
}

/// `free`.
#[pyfunction]
#[pyo3(name = "free", signature = (host, port))]
fn free(host: String, port: i64) -> PyResult<bool> {
    free_inner(host, port).map_err(error)
}

fn occupy_inner(port: i64) -> Result<bool, String> {
    let out = port::occupy(port)?;
    Ok(out)
}

/// `occupy`.
#[pyfunction]
#[pyo3(name = "occupy", signature = (port))]
fn occupy(port: i64) -> PyResult<bool> {
    occupy_inner(port).map_err(error)
}

fn release_inner(port: i64) -> Result<bool, String> {
    let out = port::release(port)?;
    Ok(out)
}

/// `release`.
#[pyfunction]
#[pyo3(name = "release", signature = (port))]
fn release(port: i64) -> PyResult<bool> {
    release_inner(port).map_err(error)
}

fn spawn_inner(name: String, pytts_role: String, port: i64) -> Result<bool, String> {
    let out = port::spawn(name, pytts_role, port)?;
    Ok(out)
}

/// `spawn`.
#[pyfunction]
#[pyo3(name = "spawn", signature = (name, pytts_role, port))]
fn spawn(name: String, pytts_role: String, port: i64) -> PyResult<bool> {
    spawn_inner(name, pytts_role, port).map_err(error)
}

fn holder_inner(port: i64) -> Result<Option<serde_json::Value>, String> {
    let out = port::holder(port)?;
    Ok(out)
}

/// `holder`.
#[pyfunction]
#[pyo3(name = "holder", signature = (port))]
fn holder(py: Python<'_>, port: i64) -> PyResult<Py<PyAny>> {
    holder_inner(port)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn claim_inner(host: String, port: i64, what: String, other_port: String) -> Result<(), String> {
    port::claim(host, port, what, other_port)?;
    Ok(())
}

/// `claim`.
#[pyfunction]
#[pyo3(name = "claim", signature = (host, port, what, other_port))]
fn claim(host: String, port: i64, what: String, other_port: String) -> PyResult<()> {
    claim_inner(host, port, what, other_port).map_err(error)
}

fn stop_child_inner(name: String) -> Result<bool, String> {
    let out = port::stop_child(name)?;
    Ok(out)
}

/// `stop_child`.
#[pyfunction]
#[pyo3(name = "stop_child", signature = (name))]
fn stop_child(name: String) -> PyResult<bool> {
    stop_child_inner(name).map_err(error)
}

fn stop_missing_inner() -> Result<bool, String> {
    let out = port::stop_missing()?;
    Ok(out)
}

/// `stop_missing`.
#[pyfunction]
#[pyo3(name = "stop_missing", signature = ())]
fn stop_missing() -> PyResult<bool> {
    stop_missing_inner().map_err(error)
}

fn in_use_os_inner(err: i64, text: String) -> Result<bool, String> {
    let out = port::in_use_os(err, text)?;
    Ok(out)
}

/// `in_use_os`.
#[pyfunction]
#[pyo3(name = "in_use_os", signature = (err, text))]
fn in_use_os(err: i64, text: String) -> PyResult<bool> {
    in_use_os_inner(err, text).map_err(error)
}

fn in_use_other_inner(text: String) -> Result<bool, String> {
    let out = port::in_use_other(text)?;
    Ok(out)
}

/// `in_use_other`.
#[pyfunction]
#[pyo3(name = "in_use_other", signature = (text))]
fn in_use_other(text: String) -> PyResult<bool> {
    in_use_other_inner(text).map_err(error)
}

fn eaddrinuse_inner() -> Result<i64, String> {
    let out = port::eaddrinuse()?;
    Ok(out)
}

/// `eaddrinuse`.
#[pyfunction]
#[pyo3(name = "eaddrinuse", signature = ())]
fn eaddrinuse() -> PyResult<i64> {
    eaddrinuse_inner().map_err(error)
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(constants, m)?)?;
    m.add_function(wrap_pyfunction!(role, m)?)?;
    m.add_function(wrap_pyfunction!(free, m)?)?;
    m.add_function(wrap_pyfunction!(occupy, m)?)?;
    m.add_function(wrap_pyfunction!(release, m)?)?;
    m.add_function(wrap_pyfunction!(spawn, m)?)?;
    m.add_function(wrap_pyfunction!(holder, m)?)?;
    m.add_function(wrap_pyfunction!(claim, m)?)?;
    m.add_function(wrap_pyfunction!(stop_child, m)?)?;
    m.add_function(wrap_pyfunction!(stop_missing, m)?)?;
    m.add_function(wrap_pyfunction!(in_use_os, m)?)?;
    m.add_function(wrap_pyfunction!(in_use_other, m)?)?;
    m.add_function(wrap_pyfunction!(eaddrinuse, m)?)?;
    Ok(())
}
