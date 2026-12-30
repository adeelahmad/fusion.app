//! The watched email accounts: `<home>/mail.json` (no secrets in it), and each account's password or token in
//! `mail-secrets.json`, a secrets file kept in the system's own store when the home keeps its secrets there (ADR-042),
//! else on disk, owner-only.
//!
//! An account is a source like a watched folder, and carries the same per-source rules: `kinds` (the kinds of
//! resource its attachments may become; empty: all) and `flows` (`{"<flow id>": bool}`: false never runs that flow
//! on its mail, true runs it even when the flow is run only by hand; absent: the flow's own default). Its mail is
//! catalogued with `watch_path` `imap:<id>`, so the rules find it (and its attachments, through their parent).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::imap::{Credential, ImapConfig, SenderPolicy, TlsMode, WatchOptions};

/// The accounts' file in the home.
pub const FILE: &str = "mail.json";
/// Their secrets (a secrets file: the OS store or the disk).
pub use fusion_signin::SECRETS;
/// Where each account keeps its state and its messages: `<home>/mail/<id>/`.
pub const DIR: &str = "mail";
/// The kinds a resource can be (fusion-resources' `Kind`).
pub const KINDS: [&str; 10] = [
    "audio", "video", "image", "sequence", "document", "email", "mailbox", "webpage", "archive",
    "other",
];

/// The most folders watched beside the first.
pub const MAX_FOLDERS: usize = 30;

/// Only relevant mail becomes a resource ([`Account::filter`]).
pub const FILTER_RELEVANT: &str = "relevant";
/// Every message becomes a resource.
pub const FILTER_ALL: &str = "all";

/// One watched mailbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    /// Lower-case letters, digits, `-` and `_`; made from the address when not given. Saved flows' rules and the
    /// catalogue (`imap:<id>`) carry it, so it never changes.
    pub id: String,
    /// What the app calls it; the address when empty.
    pub title: String,
    pub host: String,
    /// The port; 0: the usual one for `tls` (993, or 143).
    pub port: u16,
    /// `implicit` (TLS from the start, the usual), `starttls`, or `none` (only to this computer).
    pub tls: String,
    pub user: String,
    /// `password` (an app password works) or `oauth2` (an XOAUTH2 access token, Gmail and Microsoft 365).
    pub auth: String,
    /// The folder watched.
    pub mailbox: String,
    /// More folders of the same account to take mail from (Sent, a label), looked at every `poll_minutes` and
    /// whenever `mailbox` has something new.
    pub folders: Vec<String>,
    pub enabled: bool,
    /// Take the mail already there too, the first time (else only what arrives from now on).
    pub backfill: bool,
    /// Mark each message read once it's taken (else it stays as it was: Fusion reads without marking).
    pub mark_seen: bool,
    /// Move each message to this folder once it's taken.
    pub move_to: Option<String>,
    /// Only mail from these addresses or domains (`a@example.com`, `example.com`); empty: everyone.
    pub allow_from: Vec<String>,
    /// Only mail this receiving server (its authserv-id, `mx.google.com`) says passed DMARC.
    pub require_dmarc: Option<String>,
    /// More IMAP SEARCH criteria (`FROM "x@example.com"`, `SINCE 1-Jan-2026`), one line.
    pub search: Option<String>,
    /// Messages bigger than this are left on the server, in MB.
    pub max_message_mb: u64,
    /// How often to look when the server can't tell Fusion about new mail (IDLE), in minutes.
    pub poll_minutes: u64,
    /// A PEM file of certificates to trust besides the system's (a server of your own).
    pub ca_file: Option<String>,
    /// The kinds of resource its attachments may become; empty: all.
    pub kinds: Vec<String>,
    /// Flows on or off for its mail; absent: the flow's own default.
    pub flows: BTreeMap<String, bool>,
    /// The server mail is sent through (`smtp.example.org:465`), for what Fusion sends to this same address; empty:
    /// worked out from `host`.
    pub smtp: String,
    /// Which mail becomes a resource (ADR-122): `relevant` (the default: only mail with a meaningful attachment or
    /// someone or something you know in it; the rest is held back in the Inbox) or `all`. Every message is kept on
    /// disk and backed up either way.
    pub filter: String,
    /// The whole mailbox is here (ADR-196): every folder, older mail too, brought in newest first and kept in step
    /// with the server. Off: only `mailbox` and `folders`, from when they were first watched.
    pub whole: bool,
    /// The name others see on what's written from here; empty: only the address.
    pub from_name: String,
    /// Put under what's written from here, plain words.
    pub signature: String,
}

impl Default for Account {
    fn default() -> Account {
        Account {
            id: String::new(),
            title: String::new(),
            host: String::new(),
            port: 0,
            tls: "implicit".into(),
            user: String::new(),
            auth: "password".into(),
            mailbox: "INBOX".into(),
            folders: Vec::new(),
            enabled: true,
            backfill: false,
            mark_seen: false,
            move_to: None,
            allow_from: Vec::new(),
            require_dmarc: None,
            search: None,
            max_message_mb: 50,
            poll_minutes: 5,
            ca_file: None,
            kinds: Vec::new(),
            flows: BTreeMap::new(),
            smtp: String::new(),
            filter: FILTER_RELEVANT.into(),
            whole: false,
            from_name: String::new(),
            signature: String::new(),
        }
    }
}

/// `mail.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailSettings {
    pub accounts: Vec<Account>,
    /// What's done with mail as it comes (ADR-204), in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    /// Letters written once and used again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub templates: Vec<Template>,
    /// Searches kept beside the folders.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub searches: Vec<Search>,
}

/// What to do with mail a search finds, or a model says is meant (ADR-225), as it comes to the inbox. There's no rule that sends, answers or passes on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub id: u64,
    /// What it's called; empty: it's shown by what it does.
    pub name: String,
    /// The mail it's about, as it's typed in the search box (`from:shop.example has:attachment`). With a model, only
    /// what this finds is shown to it; empty: every message.
    pub q: String,
    /// What a model has to find true of the email, in the person's words ("It's an invoice"). Empty: a search is enough.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ask: String,
    /// The model that says so: empty for the small one on this computer, `examples` for one taught by the person's own
    /// email (`yes`, `no`), `main` for Settings › AI's, `fusion:<model>` for one of Fusion's or one the person taught,
    /// or the id of an endpoint of Settings › Ask › Models.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// The messages it learns from: those it's about, and those it isn't.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub yes: Vec<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub no: Vec<i64>,
    /// What it learnt from them (`fusion_steps::decide::Lesson`, as JSON), so it stays when those messages are gone.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lesson: String,
    pub read: bool,
    pub star: bool,
    /// Where it goes: empty (stays in the inbox), `archive`, `trash`, `spam` or `move` (to `folder`).
    pub put: String,
    pub folder: String,
    pub on: bool,
}

/// A letter to begin from. `{name}` in it is who it's to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub id: u64,
    pub name: String,
    pub subject: String,
    pub html: String,
}

/// A search kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub id: u64,
    pub name: String,
    pub q: String,
}

impl Account {
    pub fn tls_mode(&self) -> Result<TlsMode, String> {
        self.tls.parse().map_err(|e: anyhow::Error| e.to_string())
    }

    pub fn port(&self) -> u16 {
        match (self.port, self.tls_mode()) {
            (0, Ok(t)) => t.default_port(),
            (0, Err(_)) => 993,
            (p, _) => p,
        }
    }

    /// Where it keeps its state and messages.
    pub fn dir(&self, home: &Path) -> PathBuf {
        home.join(DIR).join(&self.id)
    }

    /// The folders after the first, each once.
    pub fn more_folders(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for f in &self.folders {
            let f = f.trim();
            if !f.is_empty() && f != self.mailbox && !out.iter().any(|o| o == f) {
                out.push(f.to_string());
            }
        }
        out
    }

    /// Where one of [`Account::more_folders`] keeps its state and messages: a folder of its own beside the
    /// account's (UIDs mean something only within one mailbox), which the backups find as they find the account's.
    pub fn folder_dir(&self, home: &Path, folder: &str) -> PathBuf {
        let mut slug: String = folder
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(32)
            .collect();
        slug.truncate(slug.trim_end_matches('-').len());
        let sum = format!("{:x}", Sha256::digest(folder.as_bytes()));
        home.join(DIR).join(format!(
            "{}--{}-{}",
            self.id,
            slug.trim_matches('-'),
            &sum[..8]
        ))
    }

    /// What its mail's resources carry as `watch_path`.
    pub fn watch_path(&self) -> String {
        format!("imap:{}", self.id)
    }

    /// The name shown: its title, else `user@host`.
    pub fn label(&self) -> String {
        if self.title.trim().is_empty() {
            format!("{} on {}", self.user, self.host)
        } else {
            self.title.clone()
        }
    }

    /// Whether an attachment of this kind is taken (`kinds` empty: all).
    pub fn takes_kind(&self, kind: &str) -> bool {
        self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind)
    }

    /// What's wrong with it, in the app's words; empty when nothing.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !id_ok(&self.id) {
            out.push(format!(
                "the account's id {:?} isn't lower-case letters, digits, - and _",
                self.id
            ));
        }
        if self.host.trim().is_empty() {
            out.push("give the mail server's name (host), such as imap.gmail.com".into());
        }
        if self.user.trim().is_empty() {
            out.push("give the account's user name (usually the email address)".into());
        }
        if self.mailbox.trim().is_empty() {
            out.push("give the folder to watch, such as INBOX".into());
        }
        if self.folders.len() > MAX_FOLDERS {
            out.push(format!("at most {MAX_FOLDERS} more folders to watch"));
        }
        if self.folders.iter().any(|f| f.contains(['\r', '\n', '\0'])) {
            out.push("a folder's name is one line".into());
        }
        match self.tls_mode() {
            Err(e) => out.push(e),
            Ok(TlsMode::None) if !crate::imap::is_loopback_host(&self.host) => out.push(format!(
                "a connection without TLS is only allowed to this computer; {} would receive the password in clear text",
                self.host
            )),
            Ok(_) => {}
        }
        if !matches!(self.filter.as_str(), FILTER_RELEVANT | FILTER_ALL) {
            out.push(format!(
                "filter is relevant (only mail worth keeping) or all, not {:?}",
                self.filter
            ));
        }
        if !matches!(self.auth.as_str(), "password" | "oauth2") {
            out.push(format!("auth is password or oauth2, not {:?}", self.auth));
        }
        if let Err(e) = SenderPolicy::new(&self.allow_from, self.require_dmarc.as_deref()) {
            out.push(e.to_string());
        }
        if self
            .search
            .as_deref()
            .is_some_and(|s| s.contains(['\r', '\n']))
        {
            out.push("the search criteria are one line".into());
        }
        if self.max_message_mb == 0 {
            out.push("the biggest message is at least 1 MB".into());
        }
        if self.poll_minutes == 0 {
            out.push("look for mail at least every minute (poll_minutes 1 or more)".into());
        }
        for k in &self.kinds {
            if !KINDS.contains(&k.as_str()) {
                out.push(format!("{k:?} isn't a kind (one of {})", KINDS.join(", ")));
            }
        }
        out
    }

    /// The connection, with this secret.
    pub fn config(&self, secret: &str) -> Result<ImapConfig, String> {
        let tls = self.tls_mode()?;
        let credential = match self.auth.as_str() {
            "oauth2" => match fusion_signin::of_handle(secret) {
                Some((home, id)) => Credential::SignIn { home, id },
                None => Credential::OAuth2Token(secret.to_string()),
            },
            _ => Credential::Password(secret.to_string()),
        };
        Ok(ImapConfig {
            host: self.host.trim().to_string(),
            port: self.port(),
            tls,
            user: self.user.trim().to_string(),
            credential,
            mailbox: self.mailbox.clone(),
            search: self.search.clone().filter(|s| !s.trim().is_empty()),
            ca_file: self
                .ca_file
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            io_timeout: Duration::from_secs(60),
        })
    }

    /// The watcher's options: the state and messages in [`Account::dir`], messages kept (they're the resources'
    /// files).
    pub fn options(&self, home: &Path) -> Result<WatchOptions, String> {
        Ok(WatchOptions {
            state_dir: self.dir(home),
            backfill: self.backfill,
            max_message_bytes: self.max_message_mb.saturating_mul(1024 * 1024),
            max_attempts: 5,
            mark_seen: self.mark_seen,
            move_to: self.move_to.clone().filter(|s| !s.trim().is_empty()),
            keep_eml: true,
            senders: SenderPolicy::new(&self.allow_from, self.require_dmarc.as_deref())
                .map_err(|e| e.to_string())?,
            quiet: false,
        })
    }
}

/// Whether `s` can be an account's id.
pub fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// An id for a new account: from the user name (`ada@example.com` gives `ada-example-com`), not one of `taken`.
pub fn new_id(user: &str, host: &str, taken: &[String]) -> String {
    let from = if user.trim().is_empty() { host } else { user };
    let mut base: String = from
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let base = base.trim_matches('-').chars().take(48).collect::<String>();
    let base = if base.is_empty() {
        "mail".to_string()
    } else {
        base
    };
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken.contains(c))
        .unwrap_or(base)
}

pub fn load(home: &Path) -> MailSettings {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(home: &Path, s: &MailSettings) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;
    let path = home.join(FILE);
    let tmp = home.join(format!(".{FILE}.tmp"));
    std::fs::create_dir_all(home)?;
    std::fs::write(&tmp, format!("{text}\n"))?;
    std::fs::rename(&tmp, &path)
}

pub fn find<'a>(s: &'a MailSettings, id: &str) -> Option<&'a Account> {
    s.accounts.iter().find(|a| a.id == id)
}

/// The account a resource's `watch_path` (`imap:<id>`) names.
pub fn account_of(home: &Path, watch_path: &str) -> Option<Account> {
    let id = watch_path.strip_prefix("imap:")?;
    find(&load(home), id).cloned()
}

// ------------------------------------------------------------------------------------------------ secrets

pub use fusion_signin::{has_secret, secret, set_secret};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_problems() {
        let a = Account {
            id: "ada-example-com".into(),
            host: "imap.example.com".into(),
            user: "ada@example.com".into(),
            ..Account::default()
        };
        assert!(a.problems().is_empty(), "{:?}", a.problems());
        assert_eq!(a.port(), 993);
        assert_eq!(a.watch_path(), "imap:ada-example-com");
        assert!(a.takes_kind("audio"));
        let plain = Account {
            tls: "none".into(),
            ..a.clone()
        };
        assert_eq!(plain.port(), 143);
        assert!(plain.problems().iter().any(|p| p.contains("clear text")));
        let local = Account {
            host: "127.0.0.1".into(),
            ..plain
        };
        assert!(local.problems().is_empty());
        let bad = Account {
            id: "Bad Id".into(),
            kinds: vec!["sound".into()],
            allow_from: vec!["nodomain".into()],
            auth: "kerberos".into(),
            ..a.clone()
        };
        assert_eq!(bad.problems().len(), 4, "{:?}", bad.problems());
        let picky = Account {
            kinds: vec!["audio".into()],
            ..a
        };
        assert!(picky.takes_kind("audio") && !picky.takes_kind("image"));
    }

    #[test]
    fn ids() {
        assert_eq!(new_id("Ada@Example.com", "h", &[]), "ada-example-com");
        assert_eq!(
            new_id("ada@example.com", "h", &["ada-example-com".into()]),
            "ada-example-com-2"
        );
        assert_eq!(new_id("", "imap.x.org", &[]), "imap-x-org");
        assert_eq!(new_id("…", "", &[]), "mail");
        assert!(id_ok("a-b_1") && !id_ok("") && !id_ok("A"));
    }

    #[test]
    fn settings_and_secrets_round_trip() {
        let home = tempfile::tempdir().unwrap();
        let s = MailSettings {
            accounts: vec![Account {
                id: "a".into(),
                host: "h".into(),
                user: "u".into(),
                flows: BTreeMap::from([("transcription".to_string(), false)]),
                ..Account::default()
            }],
            ..MailSettings::default()
        };
        save(home.path(), &s).unwrap();
        assert_eq!(load(home.path()), s);
        assert_eq!(account_of(home.path(), "imap:a").unwrap().host, "h");
        assert!(account_of(home.path(), "imap:b").is_none());
        assert!(account_of(home.path(), "/a/folder").is_none());
        let text = std::fs::read_to_string(home.path().join(FILE)).unwrap();
        assert!(!text.contains("hunter2"));
        assert!(!has_secret(home.path(), "a"));
        set_secret(home.path(), "a", Some("hunter2")).unwrap();
        assert_eq!(secret(home.path(), "a").as_deref(), Some("hunter2"));
        set_secret(home.path(), "a", None).unwrap();
        assert!(!has_secret(home.path(), "a"));
    }
}
