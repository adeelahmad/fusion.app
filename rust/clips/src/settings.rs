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
    /// Keep going while Fusion is closed (a Mac: Fusion.app's small background part, from login on).
    pub closed: bool,
    /// Paused until then (ms since 1970; 0: not paused, [`FOR_GOOD`]: until resumed).
    pub until: i64,
    /// Nothing copied before then is kept: when the history was turned on, or a pause ended.
    pub since: i64,
}

/// [`Settings::until`] of a pause that only Resume ends.
pub const FOR_GOOD: i64 = -1;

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
            closed: true,
            until: 0,
            since: 0,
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

    /// Whether keeping is paused at `now`.
    pub fn paused(&self, now: i64) -> bool {
        self.until == FOR_GOOD || self.until > now
    }

    /// Pauses at `now`, for so many minutes or until [`Settings::resume`].
    pub fn pause(&mut self, now: i64, minutes: Option<u32>) {
        self.since = self.kept_since(now);
        self.until = minutes.map_or(FOR_GOOD, |m| now + i64::from(m) * 60_000);
    }

    /// Goes on from `now`: what was copied until then stays unkept.
    pub fn resume(&mut self, now: i64) {
        if self.paused(now) {
            self.since = now;
        } else {
            self.since = self.kept_since(now);
        }
        self.until = 0;
    }

    /// From when what's copied may be kept: a pause that ran out counts too.
    fn kept_since(&self, now: i64) -> i64 {
        if self.until > 0 && self.until <= now {
            self.since.max(self.until)
        } else {
            self.since
        }
    }

    /// Why something that may have been copied as early as `from` isn't kept at `now` (none: it may be). The program
    /// that watches the clipboard only knows when it last saw it unchanged: from then on, it may have been copied.
    pub fn too_early(&self, now: i64, from: Option<i64>) -> Option<&'static str> {
        if self.paused(now) {
            return Some("Clipboard history is paused.");
        }
        from.is_some_and(|t| t < self.kept_since(now))
            .then_some("It was copied while clipboard history was paused or off.")
    }

    /// Values brought into range.
    pub fn clean(mut self) -> Settings {
        if !self.gb.is_finite() || self.gb < 0.0 {
            self.gb = 0.0;
        }
        self.days = self.days.min(36_500);
        self.until = self.until.max(FOR_GOOD);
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
