//! What's kept, and for how long: `<home>/clips.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The settings' file in Fusion's home.
pub const SETTINGS: &str = "clips.json";

/// An app, as macOS knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct App {
    /// Its bundle id (`com.apple.Safari`).
    pub id: String,
    pub name: String,
}

/// Password managers, never kept from the start (you can take one off the list).
pub const FORBIDDEN: [(&str, &str); 9] = [
    ("com.1password.1password", "1Password"),
    ("com.agilebits.onepassword7", "1Password 7"),
    ("com.apple.Passwords", "Passwords"),
    ("com.apple.keychainaccess", "Keychain Access"),
    ("com.bitwarden.desktop", "Bitwarden"),
    ("com.dashlane.dashlanephonefinal", "Dashlane"),
    ("com.lastpass.LastPass", "LastPass"),
    ("org.keepassxc.keepassxc", "KeePassXC"),
    ("me.proton.pass.electron", "Proton Pass"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Off until you turn it on.
    pub on: bool,
    /// Clips older than this many days go (0: none do).
    pub days: u32,
    /// The oldest go once the history is over this many GB (0: no limit).
    pub gb: f64,
    /// Pictures too, not only text.
    pub pictures: bool,
    /// Leave out what looks like a password or a key.
    pub skip_secrets: bool,
    /// Apps nothing is kept from.
    pub forbidden: Vec<App>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: false,
            days: 0,
            gb: 0.0,
            pictures: true,
            skip_secrets: true,
            forbidden: FORBIDDEN
                .iter()
                .map(|(id, name)| App {
                    id: (*id).into(),
                    name: (*name).into(),
                })
                .collect(),
        }
    }
}

impl Settings {
    /// The saved settings. A file that can't be read turns the history off rather than guess.
    pub fn load(home: &Path) -> Settings {
        std::fs::read(home.join(SETTINGS))
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default()
            .clean()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("The settings weren't saved: {e}");
        let text = serde_json::to_vec_pretty(self).map_err(|e| fail(&e))?;
        let tmp = home.join(format!("{SETTINGS}.part"));
        std::fs::write(&tmp, text).map_err(|e| fail(&e))?;
        std::fs::rename(tmp, home.join(SETTINGS)).map_err(|e| fail(&e))
    }

    /// Values brought into range.
    pub fn clean(mut self) -> Settings {
        if !self.gb.is_finite() || self.gb < 0.0 {
            self.gb = 0.0;
        }
        self.days = self.days.min(36_500);
        for a in &mut self.forbidden {
            a.id = a.id.trim().into();
            a.name = a.name.trim().into();
        }
        self.forbidden.retain(|a| !a.id.is_empty());
        let mut seen = std::collections::HashSet::new();
        self.forbidden.retain(|a| seen.insert(a.id.to_lowercase()));
        self
    }

    /// Why a clip from `app` isn't kept (none: it may be).
    pub fn refuses(&self, app: &str) -> Option<&'static str> {
        if !self.on {
            return Some("Clipboard history is off.");
        }
        self.forbidden
            .iter()
            .any(|a| a.id.eq_ignore_ascii_case(app))
            .then_some("Nothing is kept from that app.")
    }
}
