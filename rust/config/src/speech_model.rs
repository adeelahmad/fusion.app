//! The Whisper model Fusion fetches for itself. `model: large-v3` (the default) and `turbo` name files the original
//! kept beside the program (`runs/…`), and `light` the small ones for ordinary computers. Where those aren't there, as
//! on every new install, Fusion downloads OpenAI's model of that name once, into its cache folder, and uses that. This module only says which file that
//! is and where it goes; the download itself is `fusion_pipeline::preflight::speech_model`.

use std::path::{Path, PathBuf};

use crate::table::TABLE;

/// One of the named models: its id in fusion-ml's list, and its file in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Own {
    pub id: &'static str,
    pub file: &'static str,
    /// Its size in words, for what the app says before the download.
    pub size: &'static str,
}

const OWN: [(&str, Own); 3] = [
    (
        "large-v3",
        Own {
            id: "whisper-large-v3",
            file: "ggml-large-v3.bin",
            size: "3.1 GB",
        },
    ),
    (
        "turbo",
        Own {
            id: "whisper-turbo",
            file: "ggml-large-v3-turbo.bin",
            size: "1.6 GB",
        },
    ),
    (
        LIGHT,
        Own {
            id: "whisper-light",
            file: LIGHT_FILE,
            size: "60 MB",
        },
    ),
];

/// The model for computers without a graphics chip or much memory (`fresh.rs` picks it on a new install). It has no file
/// of the original's, so its name alone means the download: the small Whisper that tells languages apart, which
/// `fusion_pipeline::light` starts from.
pub const LIGHT: &str = "light";
pub const LIGHT_FILE: &str = "light.bin";

/// What `light` hears the languages Parakeet doesn't know with, downloaded when one is first spoken.
pub const LIGHT_OTHERS: Own = Own {
    id: "whisper-light-others",
    file: "ggml-large-v3-turbo-q5_0.bin",
    size: "574 MB",
};

/// The cache folder: FUSION_CACHE (or PYTTS_CACHE), else `cache` in Fusion's home.
pub fn cache_dir() -> PathBuf {
    match crate::brand::var_os("CACHE").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(crate::settings::PATHS.home.to_string()).join("cache"),
    }
}

/// The named model a resolved `model` setting stands for: its path ends in the file `large-v3` or `turbo` means.
pub fn own(resolved: &str) -> Option<Own> {
    let slashed = resolved.replace('\\', "/");
    OWN.iter()
        .find(|(name, _)| {
            // (`light` resolves as a path would: a folder, then the name)
            if *name == LIGHT {
                return slashed == LIGHT || slashed.ends_with(&format!("/{LIGHT}"));
            }
            TABLE
                .model_aliases
                .iter()
                .any(|(k, v)| k == name && slashed.ends_with(&format!("/{v}")))
        })
        .map(|(_, o)| *o)
}

/// Where a named model is downloaded to.
pub fn place(cache: &Path, own: Own) -> PathBuf {
    cache.join("models").join("whisper").join(own.file)
}

/// The model file to use for a resolved `model` setting, when it's on this computer: the file itself, else the
/// downloaded copy of the named model it stands for.
pub fn here(resolved: &str, cache: &Path) -> Option<PathBuf> {
    let p = Path::new(resolved);
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    own(resolved)
        .map(|o| place(cache, o))
        .filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_named_models_are_known_by_the_file_they_stand_for() {
        for (name, target) in &TABLE.model_aliases {
            let o = own(&format!("/opt/app/{target}"));
            assert!(
                o.is_some_and(|o| o.id.ends_with(name.as_str())),
                "{name}: {o:?}"
            );
        }
        for set in ["light", "/opt/app/light", "C:\\fusion\\light"] {
            assert_eq!(own(set).map(|o| o.id), Some("whisper-light"), "{set}");
        }
        assert_eq!(own("/models/daylight"), None);
        assert_eq!(own("/models/my-own.bin"), None);
        assert_eq!(own(""), None);
    }

    #[test]
    fn a_file_thats_there_wins_and_else_the_downloaded_copy() {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("speech-model-{:x}", std::process::id()));
        let target = TABLE
            .model_aliases
            .iter()
            .find(|(k, _)| k == "large-v3")
            .map(|(_, v)| dir.join(v))
            .unwrap_or_default();
        let set = target.to_string_lossy().into_owned();
        assert_eq!(here(&set, &dir), None);
        let copy = dir.join("models/whisper/ggml-large-v3.bin");
        for (f, want) in [(&copy, &copy), (&target, &target)] {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, b"x");
            assert_eq!(here(&set, &dir).as_ref(), Some(want));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
