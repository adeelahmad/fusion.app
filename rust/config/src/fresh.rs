//! What a brand-new home starts with where it differs from the defaults every existing install keeps.
//!
//! Existing installs keep their behaviour (a setting they never set still means its old default); a home Fusion
//! has never run in gets these values written into its settings on its first start, so they show in Settings like
//! any choice and can be changed there. The owner's picks: DBpedia lookups start off, so nothing about the user's data
//! leaves the computer until they turn a service on (13 December 2026, the public alpha); and Fusion is for everyone,
//! not only people with a fast computer or money for AI services, so the speech model and the memory Fusion takes suit
//! the computer it starts on (27 December 2026, ADR-145).

use std::path::Path;

use crate::settings::{Paths, set_config_values};
use crate::{Result, prefs};
use pycompat::Py;

/// The settings a new home starts with on every computer, as config.yml would hold them.
///
/// - `language: auto`: whisper is told to hear which language is spoken. The default an existing install keeps
///   (`en`) goes with the owner's own Roman Urdu model; with OpenAI's models it turns everything that isn't English
///   into English words that were never said.
/// - `ai_provider: fusion`: Settings › Models shows what AI really uses with nothing set up, Fusion's own model on
///   this computer, not a paid provider with an empty key. A key in the environment starts no paid calls by itself.
/// - `language_probe_seconds: 0`: recordings are transcribed in the order they came, not the English ones last.
///
/// With the `light` speech model, `workers: 1` too.
pub const NEW_HOME: [(&str, &str); 4] = [
    ("graph_dbpedia", "off"),
    ("language", "auto"),
    ("ai_provider", "fusion"),
    ("language_probe_seconds", "0"),
];

const GIB: u64 = 1 << 30;

/// What decides which models a new home starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Computer {
    /// Its memory in bytes; 0 when it can't be read.
    pub memory: u64,
    /// Whether this build runs whisper on a graphics chip here (Metal or CUDA).
    pub gpu: bool,
}

impl Computer {
    /// The speech model that keeps up here: the large one only with a graphics chip and memory to spare, since on
    /// a processor alone it takes hours over an hour of sound. None keeps the default (`large-v3`).
    pub fn speech_model(self) -> Option<&'static str> {
        (!self.gpu || self.memory < 14 * GIB).then_some("light")
    }

    /// The memory Fusion keeps to, in MB, on a computer without much of it (up to 16 GB): 60%, so the browser and
    /// everything else open stay usable, and never less than its largest everyday model takes. None: no limit.
    pub fn memory_limit_mb(self) -> Option<u64> {
        // (a "16 GB" computer reports a little less, or a little more in decimal gigabytes)
        (self.memory > 0 && self.memory < 17 * GIB)
            .then(|| (self.memory / 10 * 6 / (1 << 20)).max(LEAST_MB))
    }
}

/// Room for Fusion's own chat model and the program around it.
const LEAST_MB: u64 = 2560;

/// A home Fusion has never run in: no catalogue, no config.yml (nor the copy left when it moved into the
/// system's preferences), no settings in the system's preferences, and no access token yet.
pub fn is_new_home(paths: &Paths) -> bool {
    let home = paths.home.to_string();
    let has = |name: &str| Path::new(&home).join(name).exists();
    !has("pytts.db")
        && !has("web.token")
        && !Path::new(&paths.config_file().to_string()).exists()
        && !Path::new(&format!("{}.moved", paths.config_file())).exists()
        && !prefs::active(paths)
}

/// On a new home, write [`NEW_HOME`] and what suits this computer into its settings; says what it set. Nothing
/// happens on any other home.
pub fn seed(paths: &Paths, computer: Computer) -> Result<Option<String>> {
    if !is_new_home(paths) {
        return Ok(None);
    }
    let mut said = vec![
        "a new home, so DBpedia lookups start off (Settings, DBpedia, to turn them on)".to_string(),
    ];
    let mut values = pycompat::Dict::new();
    for (k, v) in NEW_HOME
        .into_iter()
        .chain(computer.speech_model().map(|m| ("model", m)))
        // one recording at a time, with every core: two at once would halve each one's cores and take twice the memory
        .chain(computer.speech_model().map(|_| ("workers", "1")))
    {
        // (numbers as numbers, so config.yml reads as a person would write it)
        let v = v
            .parse::<i64>()
            .map_or_else(|_| Py::Str(v.into()), |n| Py::Int(n.into()));
        values.insert(Py::Str(k.into()), v);
    }
    set_config_values(&Py::Dict(values), paths)?;
    if let Some(m) = computer.speech_model() {
        said.push(format!(
            "the speech model is `{m}`, which suits this computer, one recording at a time"
        ));
    }
    if let Some(limit_mb) = computer.memory_limit_mb() {
        crate::memory::save(
            paths,
            crate::memory::Memory {
                limit_mb,
                ..crate::memory::Memory::default()
            },
        )?;
        said.push(format!(
            "Fusion keeps to {:.1} GB of memory (Settings, Memory, to change it)",
            limit_mb as f64 / 1024.0
        ));
    }
    Ok(Some(format!("settings: {}", said.join("; "))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::PurePath;

    fn paths_in(dir: &Path) -> Paths {
        let p = PurePath::new(&dir.to_string_lossy());
        Paths {
            home: p.clone(),
            root: p,
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-fresh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const SMALL: Computer = Computer {
        memory: 8 * GIB,
        gpu: false,
    };

    #[test]
    fn the_models_suit_the_computer() {
        let of = |gb: u64, gpu| Computer {
            memory: gb * GIB,
            gpu,
        };
        assert_eq!(SMALL.speech_model(), Some("light"));
        assert_eq!(of(64, false).speech_model(), Some("light"));
        assert_eq!(of(8, true).speech_model(), Some("light"));
        assert_eq!(of(16, true).speech_model(), None);
        assert_eq!(SMALL.memory_limit_mb(), Some(4915));
        assert_eq!(of(4, false).memory_limit_mb(), Some(LEAST_MB));
        assert_eq!(of(32, true).memory_limit_mb(), None);
        // memory that can't be read sets no limit, and the light model is the safe one
        assert_eq!(of(0, true).memory_limit_mb(), None);
        assert_eq!(of(0, true).speech_model(), Some("light"));
    }

    #[test]
    fn a_new_home_starts_with_dbpedia_off() {
        let d = scratch("new");
        let p = paths_in(&d);
        assert!(is_new_home(&p));
        let said = seed(&p, SMALL);
        assert!(matches!(said, Ok(Some(_))), "{said:?}");
        let text = std::fs::read_to_string(d.join("config.yml")).unwrap_or_default();
        assert!(
            text.contains("graph_dbpedia: 'off'") || text.contains("graph_dbpedia: off"),
            "{text}"
        );
        assert!(
            text.contains("model: light")
                && text.contains("workers: 1")
                && text.contains("language: auto")
                && text.contains("language_probe_seconds: 0")
                && text.contains("ai_provider: fusion"),
            "{text}"
        );
        assert_eq!(crate::memory::load(&p).limit_mb, 4915);
        // and only once: the home isn't new any more
        assert!(!is_new_home(&p));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_existing_home_keeps_its_default() {
        for marker in ["pytts.db", "web.token", "config.yml"] {
            let d = scratch(marker);
            assert!(std::fs::create_dir_all(&d).is_ok());
            assert!(std::fs::write(d.join(marker), "").is_ok());
            let p = paths_in(&d);
            assert!(!is_new_home(&p), "{marker}");
            assert!(matches!(seed(&p, SMALL), Ok(None)), "{marker}");
            let text = std::fs::read_to_string(d.join("config.yml")).unwrap_or_default();
            assert!(!text.contains("graph_dbpedia"), "{marker}: {text}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}
