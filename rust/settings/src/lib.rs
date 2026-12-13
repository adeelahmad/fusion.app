//! Python bindings for `rust/tools/settings_probe.py`: generated from the signatures in `port.rs` by rust-anything.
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

fn load_inner(
    flags: Bound<'_, PyAny>,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let flags: serde_json::Value = crate::pyconv::FromPy::from_py(&flags)?;
    let out = port::load(flags, config)?;
    Ok(out)
}

/// `load`.
#[pyfunction]
#[pyo3(name = "load", signature = (flags, config=None))]
fn load(py: Python<'_>, flags: Bound<'_, PyAny>, config: Option<String>) -> PyResult<Py<PyAny>> {
    load_inner(flags, config)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn load_with_env_inner(
    env: Bound<'_, PyAny>,
    flags: Bound<'_, PyAny>,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let env: serde_json::Value = crate::pyconv::FromPy::from_py(&env)?;
    let flags: serde_json::Value = crate::pyconv::FromPy::from_py(&flags)?;
    let out = port::load_with_env(env, flags, config)?;
    Ok(out)
}

/// `load_with_env`.
#[pyfunction]
#[pyo3(name = "load_with_env", signature = (env, flags, config=None))]
fn load_with_env(
    py: Python<'_>,
    env: Bound<'_, PyAny>,
    flags: Bound<'_, PyAny>,
    config: Option<String>,
) -> PyResult<Py<PyAny>> {
    load_with_env_inner(env, flags, config)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn coerce_inner(name: String, value: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let value: serde_json::Value = crate::pyconv::FromPy::from_py(&value)?;
    let out = port::coerce(name, value)?;
    Ok(out)
}

/// `coerce`.
#[pyfunction]
#[pyo3(name = "coerce", signature = (name, value))]
fn coerce(py: Python<'_>, name: String, value: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    coerce_inner(name, value)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn finalize_inner(fields: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let fields: serde_json::Value = crate::pyconv::FromPy::from_py(&fields)?;
    let out = port::finalize(fields)?;
    Ok(out)
}

/// `finalize`.
#[pyfunction]
#[pyo3(name = "finalize", signature = (fields))]
fn finalize(py: Python<'_>, fields: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    finalize_inner(fields)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn as_dict_inner(fields: Bound<'_, PyAny>) -> Result<serde_json::Value, String> {
    let fields: serde_json::Value = crate::pyconv::FromPy::from_py(&fields)?;
    let out = port::as_dict(fields)?;
    Ok(out)
}

/// `as_dict`.
#[pyfunction]
#[pyo3(name = "as_dict", signature = (fields))]
fn as_dict(py: Python<'_>, fields: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    as_dict_inner(fields)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn resolve_path_inner(p: String, root: String) -> Result<String, String> {
    let out = port::resolve_path(p, root)?;
    Ok(out)
}

/// `resolve_path`.
#[pyfunction]
#[pyo3(name = "resolve_path", signature = (p, root))]
fn resolve_path(p: String, root: String) -> PyResult<String> {
    resolve_path_inner(p, root).map_err(error)
}

fn built_whisper_inner(checkout: String) -> Result<Option<String>, String> {
    let out = port::built_whisper(checkout)?;
    Ok(out)
}

/// `built_whisper`.
#[pyfunction]
#[pyo3(name = "built_whisper", signature = (checkout))]
fn built_whisper(checkout: String) -> PyResult<Option<String>> {
    built_whisper_inner(checkout).map_err(error)
}

fn find_whisper_inner(setting: String, root: String) -> Result<String, String> {
    let out = port::find_whisper(setting, root)?;
    Ok(out)
}

/// `find_whisper`.
#[pyfunction]
#[pyo3(name = "find_whisper", signature = (setting, root))]
fn find_whisper(setting: String, root: String) -> PyResult<String> {
    find_whisper_inner(setting, root).map_err(error)
}

fn detect_device_inner() -> Result<String, String> {
    let out = port::detect_device()?;
    Ok(out)
}

/// `detect_device`.
#[pyfunction]
#[pyo3(name = "detect_device", signature = ())]
fn detect_device() -> PyResult<String> {
    detect_device_inner().map_err(error)
}

fn read_secrets_inner() -> Result<serde_json::Value, String> {
    let out = port::read_secrets()?;
    Ok(out)
}

/// `read_secrets`.
#[pyfunction]
#[pyo3(name = "read_secrets", signature = ())]
fn read_secrets(py: Python<'_>) -> PyResult<Py<PyAny>> {
    read_secrets_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn write_secret_inner(name: String, value: String) -> Result<Vec<serde_json::Value>, String> {
    let out = port::write_secret(name, value)?;
    Ok(out)
}

/// `write_secret`.
#[pyfunction]
#[pyo3(name = "write_secret", signature = (name, value))]
fn write_secret(py: Python<'_>, name: String, value: String) -> PyResult<Py<PyAny>> {
    write_secret_inner(name, value)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn set_config_values_inner(values: Bound<'_, PyAny>) -> Result<Vec<String>, String> {
    let values: serde_json::Value = crate::pyconv::FromPy::from_py(&values)?;
    let out = port::set_config_values(values)?;
    Ok(out)
}

/// `set_config_values`.
#[pyfunction]
#[pyo3(name = "set_config_values", signature = (values))]
fn set_config_values(values: Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    set_config_values_inner(values).map_err(error)
}

fn default_of_inner(name: String) -> Result<serde_json::Value, String> {
    let out = port::default_of(name)?;
    Ok(out)
}

/// `default_of`.
#[pyfunction]
#[pyo3(name = "default_of", signature = (name))]
fn default_of(py: Python<'_>, name: String) -> PyResult<Py<PyAny>> {
    default_of_inner(name)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn describe_inner(providers: Option<Bound<'_, PyAny>>) -> Result<Vec<serde_json::Value>, String> {
    let providers: Option<serde_json::Value> = match &providers {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::describe(providers)?;
    Ok(out)
}

/// `describe`.
#[pyfunction]
#[pyo3(name = "describe", signature = (providers=None))]
fn describe(py: Python<'_>, providers: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    describe_inner(providers)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn raw_values_inner(config: Option<String>) -> Result<Vec<serde_json::Value>, String> {
    let out = port::raw_values(config)?;
    Ok(out)
}

/// `raw_values`.
#[pyfunction]
#[pyo3(name = "raw_values", signature = (config=None))]
fn raw_values(py: Python<'_>, config: Option<String>) -> PyResult<Py<PyAny>> {
    raw_values_inner(config)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn raw_values_with_env_inner(
    env: Bound<'_, PyAny>,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    let env: serde_json::Value = crate::pyconv::FromPy::from_py(&env)?;
    let out = port::raw_values_with_env(env, config)?;
    Ok(out)
}

/// `raw_values_with_env`.
#[pyfunction]
#[pyo3(name = "raw_values_with_env", signature = (env, config=None))]
fn raw_values_with_env(
    py: Python<'_>,
    env: Bound<'_, PyAny>,
    config: Option<String>,
) -> PyResult<Py<PyAny>> {
    raw_values_with_env_inner(env, config)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn check_inner(values: Bound<'_, PyAny>, config: Option<String>) -> Result<(), String> {
    let values: serde_json::Value = crate::pyconv::FromPy::from_py(&values)?;
    port::check(values, config)?;
    Ok(())
}

/// `check`.
#[pyfunction]
#[pyo3(name = "check", signature = (values, config=None))]
fn check(values: Bound<'_, PyAny>, config: Option<String>) -> PyResult<()> {
    check_inner(values, config).map_err(error)
}

fn editable_inner() -> Result<Vec<String>, String> {
    let out = port::editable()?;
    Ok(out)
}

/// `editable`.
#[pyfunction]
#[pyo3(name = "editable", signature = ())]
fn editable() -> PyResult<Vec<String>> {
    editable_inner().map_err(error)
}

fn read_config_inner(path: String) -> Result<serde_json::Value, String> {
    let out = port::read_config(path)?;
    Ok(out)
}

/// `read_config`.
#[pyfunction]
#[pyo3(name = "read_config", signature = (path))]
fn read_config(py: Python<'_>, path: String) -> PyResult<Py<PyAny>> {
    read_config_inner(path)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(load, m)?)?;
    m.add_function(wrap_pyfunction!(load_with_env, m)?)?;
    m.add_function(wrap_pyfunction!(coerce, m)?)?;
    m.add_function(wrap_pyfunction!(finalize, m)?)?;
    m.add_function(wrap_pyfunction!(as_dict, m)?)?;
    m.add_function(wrap_pyfunction!(resolve_path, m)?)?;
    m.add_function(wrap_pyfunction!(built_whisper, m)?)?;
    m.add_function(wrap_pyfunction!(find_whisper, m)?)?;
    m.add_function(wrap_pyfunction!(detect_device, m)?)?;
    m.add_function(wrap_pyfunction!(read_secrets, m)?)?;
    m.add_function(wrap_pyfunction!(write_secret, m)?)?;
    m.add_function(wrap_pyfunction!(set_config_values, m)?)?;
    m.add_function(wrap_pyfunction!(default_of, m)?)?;
    m.add_function(wrap_pyfunction!(describe, m)?)?;
    m.add_function(wrap_pyfunction!(raw_values, m)?)?;
    m.add_function(wrap_pyfunction!(raw_values_with_env, m)?)?;
    m.add_function(wrap_pyfunction!(check, m)?)?;
    m.add_function(wrap_pyfunction!(editable, m)?)?;
    m.add_function(wrap_pyfunction!(read_config, m)?)?;
    Ok(())
}
