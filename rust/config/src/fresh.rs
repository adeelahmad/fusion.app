//! What a brand-new home starts with where it differs from the defaults every existing install keeps.
//!
//! Existing installs keep their behaviour (a setting they never set still means its old default); a home Fusion
//! has never run in gets these values written into its settings on its first start, so they show in Settings like
//! any choice and can be changed there. The owner's pick (13 December 2026, the public alpha): DBpedia lookups
//! start off, so nothing about the user's data leaves the computer until they turn a service on.

use std::path::Path;

use crate::settings::{Paths, set_config_values};
use crate::{Result, prefs};
use pycompat::Py;

/// The settings a new home starts with, as config.yml would hold them.
pub const NEW_HOME: [(&str, &str); 1] = [("graph_dbpedia", "off")];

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

/// On a new home, write [`NEW_HOME`] into its settings; says what it set. Nothing happens on any other home.
pub fn seed(paths: &Paths) -> Result<Option<String>> {
    if !is_new_home(paths) {
        return Ok(None);
    }
    let mut values = pycompat::Dict::new();
    for (k, v) in NEW_HOME {
        values.insert(Py::Str(k.into()), Py::Str(v.into()));
    }
    set_config_values(&Py::Dict(values), paths)?;
    Ok(Some(
        "settings: a new home, so DBpedia lookups start off (Settings, DBpedia, to turn them on)"
            .into(),
    ))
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

    #[test]
    fn a_new_home_starts_with_dbpedia_off() {
        let d = scratch("new");
        let p = paths_in(&d);
        assert!(is_new_home(&p));
        let said = seed(&p);
        assert!(matches!(said, Ok(Some(_))), "{said:?}");
        let text = std::fs::read_to_string(d.join("config.yml")).unwrap_or_default();
        assert!(
            text.contains("graph_dbpedia: 'off'") || text.contains("graph_dbpedia: off"),
            "{text}"
        );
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
            assert!(matches!(seed(&p), Ok(None)), "{marker}");
            let text = std::fs::read_to_string(d.join("config.yml")).unwrap_or_default();
            assert!(!text.contains("graph_dbpedia"), "{marker}: {text}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}
