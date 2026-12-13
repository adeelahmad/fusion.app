//! The bot's settings (telegram.json in pytts's home, beside mcp.json and notify.json) and its token, kept where
//! pytts keeps its secrets: secrets.yml, readable by the owner only (the app's `SecretStore`). The web app learns
//! whether a token is set and the bot's @username, never the token.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The settings' file in pytts's home.
pub const FILE: &str = "telegram.json";
/// The token's name in secrets.yml.
pub const TOKEN: &str = "telegram_bot_token";

/// What goes to the owner's chat.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Alerts {
    /// New notifications that pop up.
    #[default]
    Popups,
    /// Every new notification: in the bell or popped up.
    All,
    /// None.
    Off,
}

impl Alerts {
    pub fn parse(text: &str) -> Option<Alerts> {
        match text {
            "popups" => Some(Alerts::Popups),
            "all" => Some(Alerts::All),
            "off" => Some(Alerts::Off),
            _ => None,
        }
    }

    /// Whether a new notification goes to Telegram: one that pops up (`popups`), one that pops up or is listed in
    /// the bell (`all`), none (`off`).
    pub fn wants(self, popup: bool, listed: bool) -> bool {
        match self {
            Alerts::Popups => popup,
            Alerts::All => popup || listed,
            Alerts::Off => false,
        }
    }
}

/// The linked owner: the one private chat the bot answers and sends alerts to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Owner {
    /// The chat's id (a private chat's is the user's own).
    pub id: i64,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub username: String,
    /// When it was linked (seconds since 1970).
    #[serde(default)]
    pub linked_at: f64,
}

/// A code that links the first private chat to send it (`/start <code>`, from the deep link the settings page
/// shows) while it's valid.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pairing {
    pub code: String,
    /// Valid until (seconds since 1970).
    pub until: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TelegramSettings {
    /// The bot is polled while a token is set and this is on.
    pub enabled: bool,
    pub send: Alerts,
    /// The linked owner (None: no one).
    pub chat: Option<Owner>,
    pub pairing: Option<Pairing>,
    /// The Ask conversation a question from Telegram continues (None: the next one starts a new one).
    pub ask_chat: Option<i64>,
}

impl Default for TelegramSettings {
    fn default() -> Self {
        TelegramSettings {
            enabled: true,
            send: Alerts::Popups,
            chat: None,
            pairing: None,
            ask_chat: None,
        }
    }
}

impl TelegramSettings {
    /// The pairing code, while it's valid at `at`.
    pub fn pairing_at(&self, at: f64) -> Option<&Pairing> {
        self.pairing.as_ref().filter(|p| at < p.until)
    }
}

/// Where the secrets are kept (the app: secrets.yml).
pub trait SecretStore: Send + Sync {
    /// The secret's value ("" when it isn't set); an error when the store can't be read.
    fn get(&self, name: &str) -> Result<String, String>;
    /// Each one set, or removed when its value is ""; the rest kept.
    fn set(&self, values: &[(&str, &str)]) -> Result<(), String>;
}

/// Secrets kept in memory (tests).
#[derive(Default)]
pub struct MemorySecrets(pub Mutex<BTreeMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, name: &str) -> Result<String, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .unwrap_or_default())
    }

    fn set(&self, values: &[(&str, &str)]) -> Result<(), String> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in values {
            if v.is_empty() {
                m.remove(*k);
            } else {
                m.insert((*k).to_string(), (*v).to_string());
            }
        }
        Ok(())
    }
}

/// Where the bot keeps its settings and token.
#[derive(Clone)]
pub struct Files {
    pub home: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
}

impl Files {
    pub fn settings(&self) -> PathBuf {
        self.home.join(FILE)
    }

    /// The settings as saved (the defaults where nothing is), and why the file couldn't be read.
    pub fn load(&self) -> (TelegramSettings, Option<String>) {
        match std::fs::read_to_string(self.settings()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (TelegramSettings::default(), None)
            }
            Err(e) => (
                TelegramSettings::default(),
                Some(format!("can't read {}: {e}", self.settings().display())),
            ),
            Ok(text) => match serde_json::from_str::<TelegramSettings>(&text) {
                Ok(s) => (s, None),
                Err(e) => (
                    TelegramSettings::default(),
                    Some(format!("{} isn't valid: {e}", self.settings().display())),
                ),
            },
        }
    }

    /// Saved whole or not at all, readable by the owner only (it names the linked chat and holds the pairing code).
    pub fn save(&self, s: &TelegramSettings) -> Result<(), String> {
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        write_atomic(&self.settings(), &text, true)
    }

    /// The bot's token ("" when none is set).
    pub fn token(&self) -> Result<String, String> {
        Ok(self.secrets.get(TOKEN)?.trim().to_string())
    }

    /// The token set ("" removes it).
    pub fn set_token(&self, token: &str) -> Result<(), String> {
        self.secrets.set(&[(TOKEN, token)])
    }
}

/// Seconds since 1970.
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// A pairing code: 8 random characters a deep link takes as they are (letters, digits, `-` and `_`).
pub fn pairing_code() -> Result<String, String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random bytes: {e}"))?;
    // 64 characters: each byte's low 6 bits pick one, all equally likely
    Ok(bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(b & 63)]))
        .collect())
}

/// Equal, in time that doesn't depend on where they differ.
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A bot token's shape, as BotFather gives them: the bot's number, a colon, then letters, digits, `-` and `_`.
pub fn looks_like_token(token: &str) -> bool {
    let Some((id, secret)) = token.split_once(':') else {
        return false;
    };
    !id.is_empty()
        && id.len() <= 20
        && id.bytes().all(|b| b.is_ascii_digit())
        && (20..=100).contains(&secret.len())
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The bot's own id, the part of its token before the colon.
pub fn bot_id(token: &str) -> Option<i64> {
    token.split_once(':')?.0.parse().ok()
}

/// `text` with the token (and its secret part alone) taken out: for logs and the errors the page shows.
pub fn mask(text: &str, token: &str) -> String {
    if token.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(token, "<token>");
    if let Some((_, secret)) = token.split_once(':')
        && secret.len() >= 8
    {
        out = out.replace(secret, "<token>");
    }
    out
}

/// Write a file whole or not at all (a temporary file renamed over it); `private`: readable by the owner only.
pub fn write_atomic(path: &Path, text: &str, private: bool) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("can't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fusion-telegram-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_start_on_with_popups_and_round_trip() {
        let home = temp_home("round");
        let files = Files {
            home: home.clone(),
            secrets: Arc::new(MemorySecrets::default()),
        };
        let (s, problem) = files.load();
        assert_eq!(s, TelegramSettings::default());
        assert!(s.enabled && s.send == Alerts::Popups && s.chat.is_none() && problem.is_none());
        let mut s = s;
        s.send = Alerts::All;
        s.chat = Some(Owner {
            id: 42,
            first_name: "Sara".into(),
            username: "sara".into(),
            linked_at: 1.5,
        });
        s.pairing = Some(Pairing {
            code: "abcDEF12".into(),
            until: 99.0,
        });
        s.ask_chat = Some(7);
        files.save(&s).unwrap();
        assert_eq!(files.load().0, s);
        let text = std::fs::read_to_string(files.settings()).unwrap();
        assert!(
            text.contains("\"send\": \"all\"") && text.contains("\"ask_chat\": 7"),
            "{text}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(files.settings())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "telegram.json is the owner's only");
        }
        assert_eq!(
            s.pairing_at(98.0).map(|p| p.code.as_str()),
            Some("abcDEF12")
        );
        assert!(
            s.pairing_at(99.0).is_none(),
            "a code is valid until its time, not at it"
        );
        // a file that doesn't read: the defaults, and why
        std::fs::write(files.settings(), "{not json").unwrap();
        let (s, problem) = files.load();
        assert_eq!(s, TelegramSettings::default());
        assert!(problem.unwrap().contains("isn't valid"));
        // an older file with fewer keys takes the defaults for the rest
        std::fs::write(files.settings(), r#"{"send": "off"}"#).unwrap();
        let (s, _) = files.load();
        assert!(s.enabled && s.send == Alerts::Off);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_token_is_a_secret_and_masked() {
        let store = Arc::new(MemorySecrets::default());
        let files = Files {
            home: PathBuf::from("/nonexistent"),
            secrets: store.clone(),
        };
        assert_eq!(files.token().unwrap(), "");
        let token = "123456789:AAFakeTokenForTestsOnly_abcdefghijkl";
        assert!(looks_like_token(token));
        files.set_token(token).unwrap();
        assert_eq!(store.get(TOKEN).unwrap(), token);
        assert_eq!(bot_id(token), Some(123_456_789));
        let said =
            format!("error sending request for url (https://api.telegram.org/bot{token}/getMe)");
        let masked = mask(&said, token);
        assert!(!masked.contains("AAFakeToken"), "{masked}");
        assert!(masked.contains("/bot<token>/getMe"), "{masked}");
        assert!(
            !mask("secret AAFakeTokenForTestsOnly_abcdefghijkl alone", token).contains("AAFake")
        );
        for bad in [
            "",
            "123",
            "abc:AAFakeTokenForTestsOnly_abcdefghijkl",
            "123:short",
            "123:has space in it here ok?",
            ":AAFakeTokenForTestsOnly_abcdefghijkl",
        ] {
            assert!(!looks_like_token(bad), "{bad}");
        }
        files.set_token("").unwrap();
        assert_eq!(files.token().unwrap(), "");
    }

    #[test]
    fn pairing_codes_are_eight_link_safe_characters() {
        let a = pairing_code().unwrap();
        let b = pairing_code().unwrap();
        assert_eq!(a.len(), 8);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
            "{a}"
        );
        assert_ne!(a, b);
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
        assert!(Alerts::Popups.wants(true, false) && !Alerts::Popups.wants(false, true));
        assert!(
            Alerts::All.wants(false, true)
                && Alerts::All.wants(true, false)
                && !Alerts::All.wants(false, false)
        );
        assert!(!Alerts::Off.wants(true, true));
        assert_eq!(Alerts::parse("all"), Some(Alerts::All));
        assert_eq!(Alerts::parse("loud"), None);
    }
}
