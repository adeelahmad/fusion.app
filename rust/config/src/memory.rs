//! Settings › Memory (ADR-053): Fusion's memory limit and how long a model nobody uses stays loaded. Kept
//! where the settings are kept: in the system's preferences (the plist `local.fusion.memory`, or
//! `HKEY_CURRENT_USER\Software\Fusion\Memory`) when the home keeps its settings there ([`crate::prefs::active`]),
//! else in `<home>/memory.json`. No limit by default, so an install that never sets one runs as before.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::settings::Paths;
use crate::{PyError, Result};

/// The file, when the settings are files.
pub const FILE: &str = "memory.json";
/// The preferences domain, when they're native.
pub const DOMAIN: &str = if cfg!(target_os = "macos") {
    "local.fusion.memory"
} else {
    "Fusion/Memory"
};
/// The smallest limit taken (MB): below it Fusion can't hold its own catalogue and a model.
pub const MIN_LIMIT_MB: u64 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    /// MB; 0: no limit.
    pub limit_mb: u64,
    /// A model unused this many minutes is unloaded while there's a limit; 0: never.
    pub idle_minutes: u64,
}

impl Default for Memory {
    fn default() -> Memory {
        Memory {
            limit_mb: 0,
            idle_minutes: 10,
        }
    }
}

impl Memory {
    fn from_map(m: &Map<String, Value>) -> Memory {
        let d = Memory::default();
        // (the registry gives whole numbers back; a hand-edited file may hold text)
        let num = |k: &str, dflt: u64| {
            match m.get(k) {
                Some(Value::Number(n)) => {
                    n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
                }
                Some(Value::String(s)) => s.trim().parse().ok(),
                _ => None,
            }
            .unwrap_or(dflt)
        };
        Memory {
            limit_mb: num("limit_mb", d.limit_mb),
            idle_minutes: num("idle_minutes", d.idle_minutes),
        }
    }

    fn to_map(self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("limit_mb".into(), json!(self.limit_mb));
        m.insert("idle_minutes".into(), json!(self.idle_minutes));
        m
    }

    /// A limit below [`MIN_LIMIT_MB`] (other than none) is refused with what to set.
    pub fn check(self) -> Result<Memory> {
        if self.limit_mb > 0 && self.limit_mb < MIN_LIMIT_MB {
            return Err(PyError::new(
                "ValueError",
                format!(
                    "a memory limit must be at least {MIN_LIMIT_MB} MB (or 0 for no limit); {} MB is too \
                     little for Fusion and one model",
                    self.limit_mb
                ),
            ));
        }
        Ok(self)
    }
}

fn file(paths: &Paths) -> PathBuf {
    PathBuf::from(paths.home.to_string()).join(FILE)
}

fn native(paths: &Paths) -> bool {
    fusion_native_prefs::available() && crate::prefs::active(paths)
}

fn read_file(paths: &Paths) -> Option<Memory> {
    let text = std::fs::read_to_string(file(paths)).ok()?;
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(Memory::from_map(&m)),
        _ => None,
    }
}

/// What the owner set (the defaults when nothing was).
pub fn load(paths: &Paths) -> Memory {
    if native(paths)
        && let Ok(m) = fusion_native_prefs::load(DOMAIN)
        && !m.is_empty()
    {
        return Memory::from_map(&m);
    }
    // a home whose settings just moved into the system's place still has its file until the next save
    read_file(paths).unwrap_or_default()
}

/// Keep it (checked first).
pub fn save(paths: &Paths, m: Memory) -> Result<Memory> {
    let m = m.check()?;
    if native(paths) {
        fusion_native_prefs::save(DOMAIN, &m.to_map()).map_err(|e| PyError::new("OSError", e))?;
        let _ = std::fs::remove_file(file(paths));
        return Ok(m);
    }
    let p = file(paths);
    let text = serde_json::to_string_pretty(&Value::Object(m.to_map()))
        .map_err(|e| PyError::new("ValueError", e.to_string()))?;
    std::fs::write(&p, text + "\n").map_err(|e| crate::path::os_error(&e, &p.to_string_lossy()))?;
    Ok(m)
}

/// Where it's kept, for the settings page.
pub fn location(paths: &Paths) -> String {
    if native(paths) {
        fusion_native_prefs::location(DOMAIN)
    } else {
        file(paths).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;

    fn paths(home: &std::path::Path) -> Paths {
        let mut e = Env::default();
        e.set("PYTTS_HOME", &home.to_string_lossy());
        Paths::from_env(&e)
    }

    #[test]
    fn no_limit_until_one_is_set_and_it_is_kept_in_the_home() {
        let dir = std::env::temp_dir().join(format!("fusion-memory-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = paths(&dir);
        assert_eq!(load(&p), Memory::default());
        assert_eq!(load(&p).limit_mb, 0);
        let set = Memory {
            limit_mb: 8192,
            idle_minutes: 5,
        };
        assert_eq!(save(&p, set).ok(), Some(set));
        assert_eq!(load(&p), set);
        assert!(location(&p).ends_with(FILE));
        let too_small = save(
            &p,
            Memory {
                limit_mb: 100,
                idle_minutes: 5,
            },
        );
        assert!(too_small.is_err_and(|e| e.message.contains("at least 512 MB")));
        assert_eq!(load(&p), set);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
