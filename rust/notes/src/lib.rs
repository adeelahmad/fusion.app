//! Notes from other apps (ADR-176). Several ways in, one way out:
//!
//! - [`trilium`]: Trilium's own export, a zip of HTML or Markdown with `!!!meta.json`;
//! - [`notion`]: Notion's export, in one zip or many, some inside others, as HTML or as Markdown and CSV;
//! - [`apple`]: Apple Notes, from the Notes app on a Mac or from Apple's copy of a person's data;
//! - [`plain`]: a folder or a zip of Markdown (Obsidian, Bear, Apple Notes' own export).
//!
//! [`files`] opens what was given without unpacking it. Each reader makes [`Item`]s of it, [`bring`] writes them as
//! Markdown and plain files in one folder, and keeps the list that lets it stop, go on, and find nothing to do when the
//! same export comes again. It only ever reads from what it's given.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod apple;
pub mod bring;
pub mod files;
pub mod md;
pub mod notion;
pub mod plain;
pub mod trilium;
pub mod when;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Where notes come from. The names are in files' metadata (`note.from`): they never change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Trilium,
    Notion,
    Apple,
    Markdown,
}

impl App {
    pub fn as_str(self) -> &'static str {
        match self {
            App::Trilium => "trilium",
            App::Notion => "notion",
            App::Apple => "apple",
            App::Markdown => "markdown",
        }
    }

    /// What a person calls it, and its folder.
    pub fn name(self) -> &'static str {
        match self {
            App::Trilium => "Trilium",
            App::Notion => "Notion",
            App::Apple => "Apple Notes",
            App::Markdown => "Markdown",
        }
    }
}

/// Why it stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// The person stopped it.
    Stopped,
    /// This one only; the rest goes on.
    This(String),
    /// Nothing else will work either.
    End(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Stopped => f.write_str("Stopped."),
            Trouble::This(e) | Trouble::End(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Trouble {}

/// How a note's words are written where it comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Words {
    Html,
    Markdown,
    Text,
    /// Kept in a code block of this language.
    Code(String),
    /// There are none: its title and what's known of it.
    None,
}

/// A note, or a file that came with one.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Its name in the list, the same in every export: `notion:<id>`.
    pub key: String,
    /// The note's words are read from here; a file is copied from here.
    pub at: Option<usize>,
    /// `None`: a file, copied as it is.
    pub words: Option<Words>,
    pub title: String,
    /// A file's ending, with its dot.
    pub ext: String,
    /// The note it's under, by key.
    pub parent: Option<String>,
    /// Other places it's in as well (Trilium's clones): notes, by key.
    pub also: Vec<String>,
    pub about: About,
    /// A database: its notes are its rows.
    pub table: bool,
}

/// What's known of a note beside its words.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// Seconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Its columns, labels and relations, in their order.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
    /// What kind of value a field has, where that's known: text, longtext, number, date, boolean, url, choice,
    /// multichoice, tags or person.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub types: Map<String, Value>,
    /// Fields whose value is other notes: (field, a link that [`Reader::find`] knows, after its words and a line
    /// break when it has words).
    #[serde(skip)]
    pub relations: Vec<(String, String)>,
}

impl About {
    /// A field's value; the second one of a name makes a list.
    pub fn field(&mut self, name: &str, v: Value) {
        match self.fields.get_mut(name) {
            None => {
                self.fields.insert(name.to_string(), v);
            }
            Some(Value::Array(all)) => all.push(v),
            Some(one) => {
                let first = one.take();
                *one = Value::Array(vec![first, v]);
            }
        }
    }
}

/// Everything there is to bring, a note before what's under it.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub items: Vec<Item>,
    /// Where a path in the export is: the item's key.
    pub paths: std::collections::HashMap<String, String>,
    /// (name, why): what's there and can't come.
    pub left: Vec<(String, String)>,
    /// Where each key is in `items` ([`Plan::seal`]).
    pub keys: std::collections::HashMap<String, usize>,
    /// What came before, by key: a link may go there too.
    pub known: std::collections::HashSet<String>,
}

impl Plan {
    /// Once every item is in: one a key, each findable by it.
    pub fn seal(&mut self) {
        let mut keys = std::collections::HashMap::new();
        self.items.retain(|i| {
            let n = keys.len();
            match keys.entry(i.key.clone()) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(n);
                    true
                }
                std::collections::hash_map::Entry::Occupied(_) => false,
            }
        });
        self.keys = keys;
    }

    pub fn has(&self, key: &str) -> bool {
        self.keys.contains_key(key) || self.known.contains(key)
    }
}

/// Which app an export is from.
pub fn sniff(files: &files::Files) -> Result<App, Trouble> {
    plain::sniff(files).ok_or_else(|| {
        Trouble::End(
            "There are no notes in it that Fusion knows. It reads exports from Trilium, Notion and Apple Notes, and \
             folders or zips of Markdown."
                .into(),
        )
    })
}

/// How to read an export's words, and what's in it. `known`: the keys of what came before from the same app.
pub fn plan(
    files: &mut files::Files,
    app: App,
    known: std::collections::HashSet<String>,
) -> Result<(Box<dyn Reader>, Plan), Trouble> {
    let (reader, mut plan): (Box<dyn Reader>, Plan) = match app {
        App::Trilium => {
            let (r, p) = trilium::plan(files)?;
            (Box::new(r), p)
        }
        App::Notion => {
            let (r, p) = notion::plan(files, &known)?;
            (Box::new(r), p)
        }
        App::Apple => {
            let (r, p) = apple::plan(files)?;
            (Box::new(r), p)
        }
        App::Markdown => {
            let (r, p) = plain::plan(files)?;
            (Box::new(r), p)
        }
    };
    plan.left.extend(files.left.iter().cloned());
    plan.seal();
    plan.known = known;
    Ok((reader, plan))
}

/// An app's own way with a note's words.
pub trait Reader {
    /// What the words themselves say of the note: its title, dates and columns, and the words without them.
    fn look(&self, item: &Item, text: String, about: &mut About) -> Looked;

    /// The key of the note or file a link in `from` goes to.
    fn find(&self, plan: &Plan, from: &str, link: &str) -> Option<String>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Looked {
    pub title: Option<String>,
    pub text: String,
}
