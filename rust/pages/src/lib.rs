//! fusion-pages: notes of a person's own (ADR-198), what people keep in Notion.
//!
//! A note is a file of the library like any other: `<home>/added/Notes/My notes/Trip.md`, a resource `x12`, so search,
//! Ask, tags, people, homes, collections, datasets and backups have it with nothing made for notes. Beside the file is
//! its page (`fusion_reads::pages`, target `x12`), the form the editor writes. The page is what's edited; a moment after
//! the writing stops the file is written again from it ([`files`]). A file changed by another program is read into
//! its page the next time it opens, and what the page said is kept among its earlier versions.
//!
//! - [`tree`]: which note is under which, their order, icons, stars, templates and the trash. Notes brought from other
//!   apps are in it too, where they were there.
//! - [`save`]: a page saved from several windows and devices at once, and its earlier versions.
//! - [`ydoc`]: a page as Markdown.
//! - [`api`]: the routes.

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

pub mod api;
pub mod files;
pub mod save;
pub mod templates;
pub mod tree;
pub mod words;
pub mod ydoc;

#[cfg(test)]
mod tests;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

/// The meta key a catalogue with notes has.
pub const KEY: &str = "fusion_pages";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS note_tree (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER UNIQUE,           -- its file; NULL: a folder, which only holds notes
  key TEXT UNIQUE,                      -- where it came from ('notion:…'), or a folder Fusion made ('own:days')
  parent INTEGER REFERENCES note_tree(id) ON DELETE SET NULL,
  parent_key TEXT,                      -- its parent, while that hasn't come yet
  position REAL NOT NULL DEFAULT 0,
  title TEXT,                           -- a folder's name
  icon TEXT,
  starred REAL,
  trashed REAL,                         -- when; what was under it went at the same moment
  template TEXT,                        -- 'page': new notes can start from it; 'day': each day's note does
  day TEXT UNIQUE,                      -- 2026-12-29: that day's note
  sha TEXT,                             -- the file its page holds; NULL: only the file has the words so far
  stamp TEXT,                           -- that file's size and time, so it's read again only once it's different
  written REAL,                         -- the page's time when the file was last written from it
  created REAL);
CREATE INDEX IF NOT EXISTS note_tree_under ON note_tree(parent, position);
CREATE TABLE IF NOT EXISTS page_versions (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  target TEXT NOT NULL,                 -- as pages: x12, m3, c4
  at REAL NOT NULL,                     -- when the page said this
  title TEXT, text TEXT,
  state BLOB NOT NULL);                 -- the page's Yjs state, deflated
CREATE INDEX IF NOT EXISTS page_versions_of ON page_versions(target, at);
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

pub const EXTENSION: Extension = Extension {
    name: "fusion_pages",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}
