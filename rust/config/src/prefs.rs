//! The settings (config.yml's) in the system's own place for preferences: a plist on macOS (CFPreferences,
//! `defaults read local.fusion`), the registry on Windows (`HKEY_CURRENT_USER\Software\Fusion\Settings`), one
//! native value a setting. Linux's own place is `$XDG_CONFIG_HOME`, where config.yml already is. ADR-043.
//!
//! The rules match the secrets' (vault.rs):
//! - `<home>/settings-store.json` marks a home whose settings are in the native place; a home without it reads
//!   and writes config.yml as always (tests, fixtures, parity recordings).
//! - **config.yml on disk wins**: when it's there it's read (and written) in place, as before, and the next
//!   [`seal`] (each `serve` start) moves its values in.
//! - [`enable`] moves config.yml's values in, checks they come back the same, and only then renames the file to
//!   `config.yml.moved` (comments kept, never read). [`disable`] writes config.yml back from the values.
//! - `--config FILE`, secrets.yml and PYTTS_ variables stay the layers they were.

use std::path::{Path, PathBuf};

use pycompat::{DumpOptions, Py, safe_dump};
use serde_json::{Map, Value, json};

use crate::settings::{Paths, coerce};
use crate::table::{Kind, TABLE};
use crate::{PyError, Result};

/// The preferences domain: CFPreferences' application id on macOS, the key under HKCU\Software on Windows.
pub const DOMAIN: &str = if cfg!(target_os = "macos") {
    "local.fusion"
} else {
    "Fusion/Settings"
};
/// Marks a home whose settings are in the native place (no settings in it).
pub const MARKER: &str = "settings-store.json";

fn home(paths: &Paths) -> PathBuf {
    PathBuf::from(paths.home.to_string())
}

fn err(m: impl Into<String>) -> PyError {
    PyError::new("OSError", m)
}

/// Where the settings are kept natively, for messages (empty on Linux).
pub fn location() -> String {
    fusion_native_prefs::location(DOMAIN)
}

/// Whether this home keeps its settings in the native place.
pub fn active(paths: &Paths) -> bool {
    home(paths).join(MARKER).is_file()
}

fn config_on_disk(paths: &Paths) -> bool {
    Path::new(&paths.config_file().to_string()).is_file()
}

/// The native settings as config.yml's mapping would hold them, when the home keeps them natively and
/// config.yml isn't on disk (None: read config.yml as always).
pub fn read(paths: &Paths) -> Option<Result<pycompat::Dict>> {
    if config_on_disk(paths) || !active(paths) {
        return None;
    }
    Some(
        fusion_native_prefs::load(DOMAIN)
            .map_err(err)
            .map(|m| from_native(&m)),
    )
}

/// A native value as the setting's own: a registry number read back as a boolean, JSON text as a list.
fn from_native(m: &Map<String, Value>) -> pycompat::Dict {
    let mut out = pycompat::Dict::new();
    for (k, v) in m {
        let Some(field) = TABLE.field(k) else {
            continue;
        };
        let mut py = pycompat::from_json(v);
        if let (Kind::List | Kind::Items, Value::String(t)) = (&field.kind, v)
            && (t.starts_with('[') || t.starts_with('{'))
            && let Ok(j) = serde_json::from_str::<Value>(t)
        {
            py = pycompat::from_json(&j);
        }
        let fix = matches!(
            (&field.kind, &py),
            (Kind::Bool, Py::Int(_) | Py::Str(_))
                | (Kind::Float, Py::Str(_))
                | (Kind::Int, Py::Str(_))
        );
        if fix && let Ok(c) = coerce(k, &py) {
            py = c;
        }
        out.insert(Py::Str(k.clone()), py);
    }
    out
}

fn to_native(d: &pycompat::Dict) -> Map<String, Value> {
    d.iter()
        .filter_map(|(k, v)| {
            let k = k.str_value()?.to_string();
            (!matches!(v, Py::None)).then(|| (k, pycompat::to_json(v)))
        })
        .collect()
}

/// Keep the settings natively (all of them, as config.yml's mapping); the marker touched so a running
/// server reloads.
pub fn write(paths: &Paths, values: &pycompat::Dict) -> Result<()> {
    let want = to_native(values);
    fusion_native_prefs::save(DOMAIN, &want).map_err(err)?;
    let back = fusion_native_prefs::load(DOMAIN).map_err(err)?;
    if Py::Dict(from_native(&back)) != Py::Dict(from_native(&want)) {
        return Err(err(format!(
            "{} gave back other settings than were saved",
            location()
        )));
    }
    mark(paths)
}

fn mark(paths: &Paths) -> Result<()> {
    let text = serde_json::to_string_pretty(&json!({
        "store": "native",
        "where": location(),
        "note": "Fusion's settings (config.yml's) are kept in the system's preferences, not in a file.",
    }))
    .map_err(|e| err(e.to_string()))?;
    let p = home(paths).join(MARKER);
    std::fs::write(&p, text).map_err(|e| crate::path::os_error(&e, &p.to_string_lossy()))
}

/// Move config.yml's values into the native place (when this system has one): written, read back, and only
/// then the file renamed to config.yml.moved. A home with no config.yml just starts keeping them there.
pub fn enable(paths: &Paths) -> Result<bool> {
    if !fusion_native_prefs::available() {
        return Ok(false);
    }
    let file = paths.config_file().to_string();
    let values = if config_on_disk(paths) {
        crate::settings::read_yaml(&file)?
    } else if active(paths) {
        return Ok(false);
    } else {
        pycompat::Dict::new()
    };
    write(paths, &values)?;
    if config_on_disk(paths) {
        let moved = format!("{file}.moved");
        std::fs::rename(&file, &moved).map_err(|e| crate::path::os_error(&e, &file))?;
    }
    Ok(true)
}

/// config.yml back on disk from the native values (when it isn't there already), the native values removed
/// and the marker gone.
pub fn disable(paths: &Paths) -> Result<bool> {
    if !active(paths) {
        return Ok(false);
    }
    if !config_on_disk(paths)
        && let Some(values) = read(paths)
    {
        let values = values?;
        let file = paths.config_file().to_string();
        let text = if values.is_empty() {
            String::new()
        } else {
            safe_dump(&Py::Dict(values), DumpOptions::default())
        };
        std::fs::write(&file, text).map_err(|e| crate::path::os_error(&e, &file))?;
    }
    fusion_native_prefs::clear(DOMAIN).map_err(err)?;
    let p = home(paths).join(MARKER);
    std::fs::remove_file(&p).map_err(|e| crate::path::os_error(&e, &p.to_string_lossy()))?;
    Ok(true)
}

/// A config.yml written since (a restore, a hand edit, `config --init`) moved in.
pub fn seal(paths: &Paths) -> Result<bool> {
    if !active(paths) || !config_on_disk(paths) {
        return Ok(false);
    }
    let file = paths.config_file().to_string();
    let values = crate::settings::read_yaml(&file)?;
    write(paths, &values)?;
    std::fs::rename(&file, format!("{file}.moved"))
        .map_err(|e| crate::path::os_error(&e, &file))?;
    Ok(true)
}

/// Where the settings are: `{store: "native"|"file", where, available}`.
pub fn status(paths: &Paths) -> Value {
    let native = active(paths) && !config_on_disk(paths);
    json!({
        "store": if native { "native" } else { "file" },
        "where": if native { location() } else { paths.config_file().to_string() },
        "native_place": location(),
        "available": fusion_native_prefs::available(),
    })
}

/// What `serve` does as it starts, as vault::startup_env: `FUSION_SETTINGS_STORE=native|file` chooses;
/// unset, the usual home (no FUSION_HOME or PYTTS_HOME) moves in where the system has a place.
pub fn startup_env(env: &crate::Env, paths: &Paths) -> Option<String> {
    let wanted = crate::brand::var_names("SETTINGS_STORE")
        .iter()
        .find_map(|n| env.non_empty(n).map(|v| v.trim().to_ascii_lowercase()));
    // (a namespace's home other than the top one keeps config.yml: the native place is one per install)
    let given_home = crate::brand::var_names("HOME")
        .iter()
        .any(|n| env.non_empty(n).is_some())
        || crate::namespaces::is_space_home(Path::new(&paths.home.to_string()));
    let said = |r: Result<bool>, done: String| match r {
        Ok(true) => Some(done),
        Ok(false) => None,
        Err(e) => Some(format!("settings: {}; they stay in config.yml", e.message)),
    };
    match wanted.as_deref() {
        Some("file" | "files" | "off") => {
            said(disable(paths), "settings: back in config.yml".into())
        }
        _ if active(paths) => said(
            seal(paths),
            format!("settings: config.yml moved into {}", location()),
        ),
        None if given_home => None,
        _ => said(
            enable(paths),
            format!("settings: now kept in {}", location()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths() -> Paths {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let h = base.join(format!("prefs-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&h);
        let p = crate::path::PurePath::new(&h.to_string_lossy());
        Paths {
            home: p.clone(),
            root: p,
        }
    }

    #[test]
    fn registry_values_read_back_as_the_settings_types() {
        // as the registry gives them: a DWORD for a boolean, JSON text for a list and a fraction
        let m: Map<String, Value> = serde_json::from_value(json!({
            "workers": 3, "vad": 1, "inputs": "[\"/a\", \"/b\"]", "vad_threshold": "0.5",
            "model": "large-v3", "unknown_one": "x",
        }))
        .unwrap_or_default();
        let d = from_native(&m);
        assert!(d.get_str("unknown_one").is_none(), "only settings");
        assert_eq!(d.get_str("workers"), Some(&Py::Int(3.into())));
        assert_eq!(d.get_str("vad"), Some(&Py::Bool(true)));
        assert_eq!(d.get_str("vad_threshold"), Some(&Py::Float(0.5)));
        assert_eq!(
            d.get_str("inputs"),
            Some(&Py::List(vec![Py::Str("/a".into()), Py::Str("/b".into())]))
        );
        assert_eq!(d.get_str("model"), Some(&Py::Str("large-v3".into())));
        // and as the plist gives them: their own types, unchanged
        let native = to_native(&d);
        assert_eq!(native["vad"], true);
        assert_eq!(native["inputs"], json!(["/a", "/b"]));
    }

    #[test]
    fn a_home_without_the_marker_reads_config_yml() {
        let p = temp_paths();
        assert!(!active(&p));
        assert!(read(&p).is_none());
        assert_eq!(status(&p)["store"], "file");
        if !fusion_native_prefs::available() {
            assert!(matches!(enable(&p), Ok(false)), "Linux keeps config.yml");
            assert_eq!(startup_env(&crate::Env::default(), &p), None);
        }
    }
}
