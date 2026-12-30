//! `confirm.json` in the home: whether Fusion guesses gender and feelings. Both are on (the owner's ask) and stay on
//! this computer; off, nothing new is guessed and nothing is asked about them. What's already found is kept.

use std::path::Path;

use fusion_config::{PyError, Result};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "confirm.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub gender: bool,
    pub feelings: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            gender: true,
            feelings: true,
        }
    }
}

impl Settings {
    /// The topics that aren't guessed or asked about.
    pub fn off(self) -> Vec<&'static str> {
        [("gender", self.gender), ("feelings", self.feelings)]
            .into_iter()
            .filter_map(|(t, on)| (!on).then_some(t))
            .collect()
    }
}

/// The settings; a file that can't be read guesses nothing about people, since it may say "off".
pub fn read(home: &Path) -> Settings {
    match std::fs::read_to_string(home.join(FILE)) {
        Ok(t) => serde_json::from_str(&t).unwrap_or(Settings {
            gender: false,
            feelings: false,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(_) => Settings {
            gender: false,
            feelings: false,
        },
    }
}

/// Kept whole: written beside, then moved into place.
pub fn write(home: &Path, s: Settings) -> Result<()> {
    let failed =
        |e: std::io::Error| PyError::new("OSError", format!("the settings weren't saved: {e}"));
    let text =
        serde_json::to_string_pretty(&s).map_err(|e| PyError::new("ValueError", e.to_string()))?;
    let part = home.join(format!("{FILE}.part"));
    std::fs::write(&part, text + "\n").map_err(failed)?;
    std::fs::rename(&part, home.join(FILE)).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_until_switched_off() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()), Settings::default());
        write(
            d.path(),
            Settings {
                gender: false,
                feelings: true,
            },
        )
        .unwrap();
        let s = read(d.path());
        assert_eq!(s.off(), ["gender"]);
        std::fs::write(d.path().join(FILE), "{").unwrap();
        assert_eq!(read(d.path()).off(), ["gender", "feelings"]);
    }
}
