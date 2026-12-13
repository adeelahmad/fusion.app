//! Where the front door runs, for the units it answers itself: the host it listens on, the
//! environment, and `pytts api`'s own `--config` / `--db` (the original was started with the same).
//! A recording runs the original on the fixture's home (rust/tools/original.sh): so do the units.

use std::sync::OnceLock;

use fusion_config::Env;

#[derive(Debug, Clone)]
pub struct Place {
    pub host: String,
    pub env: Env,
    pub config: Option<String>,
    pub db: Option<String>,
}

static PLACE: OnceLock<Place> = OnceLock::new();

pub fn set(place: Place) {
    let _ = PLACE.set(place);
}

pub fn get() -> &'static Place {
    PLACE.get_or_init(|| Place {
        host: "127.0.0.1".into(),
        env: Env::process(),
        config: None,
        db: None,
    })
}

/// The home original.sh gives the original: the fresh copy's in the folder the recording runs
/// in, else the repository's.
pub fn recording_home(root: &str) -> String {
    let here = std::env::current_dir()
        .map(|d| d.join("rust/fixture/home"))
        .unwrap_or_default();
    if here.is_dir() {
        here.display().to_string()
    } else {
        std::path::Path::new(root)
            .join("rust/fixture/home")
            .display()
            .to_string()
    }
}

static ORIGINAL: OnceLock<String> = OnceLock::new();

/// Where the original listens (its event stream is merged with the units' events).
pub fn set_original(base: &str) {
    let _ = ORIGINAL.set(base.to_string());
}

pub fn original() -> Option<&'static str> {
    ORIGINAL.get().map(String::as_str)
}
