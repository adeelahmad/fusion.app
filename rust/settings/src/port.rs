//! The Rust port of `rust/tools/settings_probe.py`: the probe's API over fusion-config (rust/config),
//! which holds the port of pytts/settings.py itself. Values cross as JSON with rust-anything's markers
//! (pycompat converts them to Python values and back); errors cross as `Kind: text`, SystemExit as the
//! probe's SettingsExit.
//!
//! The recording was made with its fixture in /tmp/pytts-rust-settings, and its arguments and answers name
//! that folder. rust/tools/settings_env.sh now makes the fixture in PARITY_FIXTURES/pytts-rust-settings
//! (never /tmp) and sets PARITY_FIXTURES: then each function gets its arguments with the recorded folder as
//! the one there is, and gives its answer with that folder named as the recording names it, so the cases
//! compare as they were made. Without PARITY_FIXTURES (only that script sets it) nothing is mapped. This
//! crate is the recording's bridge, not part of the app (ADR-012).

#![forbid(unsafe_code)]

use std::sync::OnceLock;

use fusion_config::path::{PurePath, read_text};
use fusion_config::settings::{self as s, PATHS};
use fusion_config::{Env, PyError};
use pycompat::{Py, from_json, to_json};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn err(e: PyError) -> String {
    let kind = if e.kind == "SystemExit" {
        "settings_probe.SettingsExit"
    } else {
        e.kind
    };
    format!("{kind}: {}", e.message)
}

/// The fixture's folder as the recording names it.
const RECORDED: &str = "/tmp/pytts-rust-settings"; // recorded-literal: where settings_env.sh made it then

/// PARITY_FIXTURES/pytts-rust-settings, where settings_env.sh makes the fixture now; None without
/// PARITY_FIXTURES (only that script sets it): then nothing is mapped.
fn here() -> Option<&'static str> {
    static HERE: OnceLock<Option<String>> = OnceLock::new();
    HERE.get_or_init(|| {
        let fixtures = std::env::var("PARITY_FIXTURES")
            .ok()
            .filter(|f| !f.is_empty())?;
        Some(format!(
            "{}/pytts-rust-settings",
            fixtures.trim_end_matches('/')
        ))
    })
    .as_deref()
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

/// An argument (`back`: an answer) with the recorded folder as `here` (`here` named as recorded); as it
/// is without `here`.
fn mapped<T: Serialize + DeserializeOwned>(v: T, here: Option<&str>, back: bool) -> T {
    let Some(h) = here else { return v };
    let (from, to) = if back { (h, RECORDED) } else { (RECORDED, h) };
    match serde_json::to_value(&v) {
        Ok(json) => serde_json::from_value(swap(json, from, to)).unwrap_or(v),
        Err(_) => v,
    }
}

fn arg<T: Serialize + DeserializeOwned>(v: T) -> T {
    mapped(v, here(), false)
}

fn answer<T: Serialize + DeserializeOwned>(r: Result<T, String>) -> Result<T, String> {
    r.map(|v| mapped(v, here(), true))
        .map_err(|e| mapped(e, here(), true))
}

/// A dict argument (`x.items()`): AttributeError for anything else.
fn dict(v: &Value) -> Result<pycompat::Dict, String> {
    match from_json(v) {
        Py::Dict(d) => Ok(d),
        other => Err(err(fusion_config::py::attribute_error(&other, "items"))),
    }
}

/// The process's environment with `env` set over it (the probe sets them for one call).
fn env_with(env: &Value) -> Result<Env, String> {
    let mut out = Env::process();
    for (k, v) in dict(env)?.iter() {
        let (k, v) = (k.to_str(), v.to_str());
        if k.is_empty() || k.contains('=') {
            return Err("ValueError: illegal environment variable name".into());
        }
        if k.contains('\0') || v.contains('\0') {
            return Err("ValueError: embedded null byte".into());
        }
        out.set(&k, &v);
    }
    Ok(out)
}

fn load_in(flags: &Value, config: Option<&str>, env: &Env) -> Result<Vec<Value>, String> {
    let (settings, notes) = s::load(&from_json(flags), config, &PATHS, env).map_err(err)?;
    Ok(vec![to_json(&Py::Dict(settings.to_dict())), json!(notes)])
}

/// Port of `load` (`rust/tools/settings_probe.py:56`).
///
/// `config` defaults to `None` in the source.
pub fn load(
    flags: serde_json::Value,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    answer(load_in(
        &arg(flags),
        arg(config).as_deref(),
        &Env::process(),
    ))
}

/// Port of `load_with_env` (`rust/tools/settings_probe.py:61`).
///
/// `config` defaults to `None` in the source.
pub fn load_with_env(
    env: serde_json::Value,
    flags: serde_json::Value,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    answer(load_in(
        &arg(flags),
        arg(config).as_deref(),
        &env_with(&arg(env))?,
    ))
}

/// Port of `coerce` (`rust/tools/settings_probe.py:66`).
pub fn coerce(name: String, value: serde_json::Value) -> Result<serde_json::Value, String> {
    answer(
        s::coerce(&name, &from_json(&arg(value)))
            .map(|v| to_json(&v))
            .map_err(err),
    )
}

/// Port of `finalize` (`rust/tools/settings_probe.py:70`).
pub fn finalize(fields: serde_json::Value) -> Result<serde_json::Value, String> {
    answer(finalize_in(&arg(fields)))
}

fn finalize_in(fields: &Value) -> Result<Value, String> {
    let settings = s::Settings::from_kwargs(&from_json(fields), &PATHS).map_err(err)?;
    // finalize reads only HOME (~ in paths) and PATH (whisper-cli, nvidia-smi) of the environment
    let done = s::finalize(settings, &PATHS, &Env::only(&["HOME", "PATH"])).map_err(err)?;
    Ok(to_json(&Py::Dict(done.to_dict())))
}

/// Port of `as_dict` (`rust/tools/settings_probe.py:74`).
pub fn as_dict(fields: serde_json::Value) -> Result<serde_json::Value, String> {
    answer(as_dict_in(&arg(fields)))
}

fn as_dict_in(fields: &Value) -> Result<Value, String> {
    let settings = s::Settings::from_kwargs(&from_json(fields), &PATHS).map_err(err)?;
    Ok(to_json(&Py::Dict(settings.as_dict())))
}

/// Port of `resolve_path` (`rust/tools/settings_probe.py:78`).
pub fn resolve_path(p: String, root: String) -> Result<String, String> {
    answer(
        s::resolve_path(
            &Py::Str(arg(p)),
            &PurePath::new(&arg(root)),
            &Env::only(&["HOME"]),
        )
        .map_err(err),
    )
}

/// Port of `built_whisper` (`rust/tools/settings_probe.py:82`).
pub fn built_whisper(checkout: String) -> Result<Option<String>, String> {
    answer(Ok(s::built_whisper(&PurePath::new(&arg(checkout)))))
}

/// Port of `find_whisper` (`rust/tools/settings_probe.py:87`).
pub fn find_whisper(setting: String, root: String) -> Result<String, String> {
    answer(
        s::find_whisper(
            &Py::Str(arg(setting)),
            &PurePath::new(&arg(root)),
            &PATHS,
            &Env::only(&["HOME", "PATH"]),
        )
        .map_err(err),
    )
}

/// Port of `detect_device` (`rust/tools/settings_probe.py:91`).
pub fn detect_device() -> Result<String, String> {
    Ok(s::detect_device(&Env::only(&["PATH"])))
}

/// Port of `read_secrets` (`rust/tools/settings_probe.py:95`).
pub fn read_secrets() -> Result<serde_json::Value, String> {
    answer(Ok(to_json(&Py::Dict(s::read_secrets(&PATHS)))))
}

/// Port of `write_secret` (`rust/tools/settings_probe.py:99`): secrets.yml's text after, and its mode.
pub fn write_secret(name: String, value: String) -> Result<Vec<serde_json::Value>, String> {
    answer(write_secret_in(&name, &arg(value)))
}

fn write_secret_in(name: &str, value: &str) -> Result<Vec<Value>, String> {
    s::write_secret(name, value, &PATHS).map_err(err)?;
    let file = PATHS.secrets_file().to_string();
    let text = read_text(&file).map_err(err)?;
    let meta =
        std::fs::metadata(&file).map_err(|e| err(fusion_config::path::os_error(&e, &file)))?;
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777;
    #[cfg(not(unix))]
    let mode = if meta.permissions().readonly() {
        0o444
    } else {
        0o666
    };
    Ok(vec![json!(text), json!(format!("0o{mode:o}"))])
}

/// Port of `set_config_values` (`rust/tools/settings_probe.py:105`): the file written and its text.
pub fn set_config_values(values: serde_json::Value) -> Result<Vec<String>, String> {
    answer(set_config_values_in(&arg(values)))
}

fn set_config_values_in(values: &Value) -> Result<Vec<String>, String> {
    let path = s::set_config_values(&from_json(values), &PATHS)
        .map_err(err)?
        .to_string();
    let text = read_text(&path).map_err(err)?;
    Ok(vec![path, text])
}

/// Port of `default_of` (`rust/tools/settings_probe.py:111`).
pub fn default_of(name: String) -> Result<serde_json::Value, String> {
    answer(
        s::default_of(&name, &PATHS)
            .map(|v| to_json(&v))
            .map_err(err),
    )
}

/// Port of `describe` (`rust/tools/settings_probe.py:115`).
///
/// `providers` defaults to `None` in the source.
pub fn describe(providers: Option<serde_json::Value>) -> Result<Vec<serde_json::Value>, String> {
    // list(providers) when it is set; a str's characters, a dict's keys, as Python's list() gives them
    let providers = match providers.map(|p| from_json(&p)) {
        None | Some(Py::None) => None,
        Some(p) => Some(
            fusion_config::py::iterate(&p)
                .map_err(err)?
                .iter()
                .map(Py::to_str)
                .collect::<Vec<_>>(),
        ),
    };
    answer(Ok(s::describe(providers.as_deref(), &PATHS)
        .into_iter()
        .map(Value::Object)
        .collect()))
}

fn raw_in(config: Option<&str>, env: &Env) -> Result<Vec<Value>, String> {
    let (values, source) = s::raw_values(config, &PATHS, env).map_err(err)?;
    let source: serde_json::Map<String, Value> = source
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    Ok(vec![to_json(&Py::Dict(values)), Value::Object(source)])
}

/// Port of `raw_values` (`rust/tools/settings_probe.py:119`).
///
/// `config` defaults to `None` in the source.
pub fn raw_values(config: Option<String>) -> Result<Vec<serde_json::Value>, String> {
    answer(raw_in(arg(config).as_deref(), &Env::process()))
}

/// Port of `raw_values_with_env` (`rust/tools/settings_probe.py:124`).
///
/// `config` defaults to `None` in the source.
pub fn raw_values_with_env(
    env: serde_json::Value,
    config: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    answer(raw_in(arg(config).as_deref(), &env_with(&arg(env))?))
}

/// Port of `check` (`rust/tools/settings_probe.py:129`).
///
/// `config` defaults to `None` in the source.
pub fn check(values: serde_json::Value, config: Option<String>) -> Result<(), String> {
    answer(
        s::check(
            &from_json(&arg(values)),
            arg(config).as_deref(),
            &PATHS,
            &Env::process(),
        )
        .map_err(err),
    )
}

/// Port of `editable` (`rust/tools/settings_probe.py:133`).
pub fn editable() -> Result<Vec<String>, String> {
    Ok(s::editable())
}

/// Port of `read_config` (`rust/tools/settings_probe.py:137`): a settings file as settings reads it.
pub fn read_config(path: String) -> Result<serde_json::Value, String> {
    let path = PurePath::new(&arg(path)).to_string();
    answer(
        s::read_yaml(&path)
            .map(|d| to_json(&Py::Dict(d)))
            .map_err(err),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_probe_and_python_classes() {
        assert_eq!(err(PyError::exit("x")), "settings_probe.SettingsExit: x");
        assert_eq!(
            coerce("nope".into(), json!(1)).unwrap_err(),
            "KeyError: 'nope'"
        );
        assert_eq!(coerce("workers".into(), json!(" 4 ")).unwrap(), json!(4));
        assert!(
            env_with(&json!(true))
                .unwrap_err()
                .starts_with("AttributeError")
        );
    }

    #[test]
    fn the_fixture_folder_is_mapped_only_when_the_tools_name_one() {
        let recorded = json!({"model": "/tmp/pytts-rust-settings/m.bin", "/tmp/pytts-rust-settings/a": [1], "o": "/tmp/x"});
        // without PARITY_FIXTURES (only settings_env.sh sets it): as they are, either way
        assert_eq!(mapped(recorded.clone(), None, false), recorded);
        assert_eq!(mapped(recorded.clone(), None, true), recorded);
        // with it: the recorded folder in, the one there is out, and nothing else
        let there = mapped(recorded.clone(), Some("/s/pytts-rust-settings"), false);
        assert_eq!(
            there,
            json!({"model": "/s/pytts-rust-settings/m.bin", "/s/pytts-rust-settings/a": [1], "o": "/tmp/x"})
        );
        assert_eq!(
            mapped(there, Some("/s/pytts-rust-settings"), true),
            recorded
        );
        let answer = Some(vec!["in \"/s/pytts-rust-settings/b.yml\"".to_string()]);
        assert_eq!(
            mapped(answer, Some("/s/pytts-rust-settings"), true).unwrap()[0],
            "in \"/tmp/pytts-rust-settings/b.yml\""
        );
    }
}
