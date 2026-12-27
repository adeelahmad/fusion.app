use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The most characters an entry's text holds.
pub const MAX_TEXT: usize = 20_000;
pub const MAX_NOTE: usize = 500;
pub const MAX_SHORTCUT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A name, a spelling, a term.
    #[default]
    Word,
    /// A text a shortcut types for you.
    Snippet,
}

/// Where in the archive an entry was found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct From {
    pub title: String,
    /// The page in Fusion (`/file/12?t=30`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

/// A word or a snippet. A field this version doesn't know is kept as it came.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Made once, where the entry was: up to 64 letters, digits, `-` or `_`.
    pub id: String,
    pub kind: Kind,
    pub text: String,
    /// What you type for it (`;addr`); none: found by its own words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shortcut: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// BCP-47 (`en`, `ur`, `ur-Latn`); empty: not said.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lang: String,
    /// How many times it was typed for you.
    pub uses: u64,
    /// Milliseconds since 1970.
    pub made: i64,
    /// When it was last edited (using it isn't an edit): the newest edit wins.
    pub updated: i64,
    /// Deleted: kept, without its text, so copies elsewhere hear of it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// The store's count when it last changed there; ignored in what a copy sends.
    pub rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<From>,
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

/// An id a store takes.
pub fn clean_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Entry {
    pub fn new(id: &str, kind: Kind, text: &str, now: i64) -> Entry {
        Entry {
            id: id.into(),
            kind,
            text: text.into(),
            made: now,
            updated: now,
            ..Entry::default()
        }
    }

    /// The entry as it's kept (ends trimmed), or why it can't be.
    pub fn checked(mut self) -> Result<Entry, String> {
        if !clean_id(&self.id) {
            return Err("an entry's id is up to 64 letters, digits, - or _".into());
        }
        if self.deleted {
            // nothing of a deleted entry is kept but that it's gone
            return Ok(Entry {
                id: self.id,
                kind: self.kind,
                made: self.made,
                updated: self.updated,
                deleted: true,
                ..Entry::default()
            });
        }
        self.shortcut = self.shortcut.trim().into();
        self.note = self.note.trim().into();
        self.lang = self.lang.trim().into();
        if self.kind == Kind::Word {
            self.text = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        if self.text.trim().is_empty() {
            return Err("Write the word or the text first.".into());
        }
        if self.text.chars().count() > MAX_TEXT {
            return Err(format!("A snippet holds up to {MAX_TEXT} characters."));
        }
        if self.shortcut.chars().any(char::is_whitespace) {
            return Err("A shortcut has no spaces.".into());
        }
        if self.shortcut.chars().count() > MAX_SHORTCUT {
            return Err(format!("A shortcut is up to {MAX_SHORTCUT} characters."));
        }
        if self.shortcut.starts_with(crate::typing::SEARCH) {
            return Err(
                "A shortcut can't start with ;; because that searches your archive.".into(),
            );
        }
        if self.note.chars().count() > MAX_NOTE {
            return Err(format!("A note is up to {MAX_NOTE} characters."));
        }
        if self.lang.len() > 35 {
            return Err("The language is a code such as en or ur.".into());
        }
        Ok(self)
    }

    /// The same content: all but the counters.
    pub(crate) fn same(&self, o: &Entry) -> bool {
        let bare = |e: &Entry| Entry {
            uses: 0,
            rev: 0,
            ..e.clone()
        };
        bare(self) == bare(o)
    }
}
