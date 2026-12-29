//! What Fusion keeps about the person's folders beside the files themselves.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

const KEY: &str = "fusion_files_schema";

const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[
 Step {
        version: 1,
        sql: "CREATE TABLE IF NOT EXISTS files_star (
  ref TEXT PRIMARY KEY,                -- 'm12' (a recording), 'x34' (another file) or 'folder:5'
  at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS files_folders (         -- folders something points to: starred, linked, shared
  id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL UNIQUE, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS files_trash_entries (   -- one for each file or folder put in the trash
  id TEXT PRIMARY KEY,                 -- its folder in <root>/.fusion-trash
  name TEXT NOT NULL, folder INTEGER NOT NULL DEFAULT 0,
  root TEXT NOT NULL, was TEXT NOT NULL, now TEXT NOT NULL,
  size INTEGER, files INTEGER NOT NULL DEFAULT 1, at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS files_trash_entries_at ON files_trash_entries(at);
CREATE TABLE IF NOT EXISTS files_trash (           -- what of the library is in the trash with it
  ref TEXT PRIMARY KEY, entry TEXT NOT NULL REFERENCES files_trash_entries(id) ON DELETE CASCADE,
  was TEXT, now TEXT, at REAL NOT NULL,
  prior TEXT);                         -- a file's state, or the class chosen for a recording, before
CREATE INDEX IF NOT EXISTS files_trash_entry ON files_trash(entry);
CREATE TABLE IF NOT EXISTS files_versions (        -- what a file was before it was replaced
  id TEXT PRIMARY KEY,                 -- its folder in <root>/.fusion-versions
  path TEXT NOT NULL,                  -- the file it's a version of, where that is now
  root TEXT NOT NULL, kept TEXT NOT NULL, size INTEGER, modified REAL, at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS files_versions_path ON files_versions(path, at);
CREATE TABLE IF NOT EXISTS files_moving (          -- moves begun: undone at the next start if Fusion stopped in one
  id TEXT PRIMARY KEY, steps TEXT NOT NULL, at REAL NOT NULL);",
        tolerate: false,
    },
    Step {
        version: 2,
        sql: "CREATE TABLE IF NOT EXISTS files_links (           -- links anyone who has them can open
  id TEXT PRIMARY KEY,                 -- /s/<id>: 32 random bytes
  ref TEXT NOT NULL, name TEXT NOT NULL,
  mark TEXT,                           -- a recording's lasting name: its number may be given again
  password TEXT,                       -- its Argon2id hash
  until REAL, at REAL NOT NULL, opened INTEGER NOT NULL DEFAULT 0, last REAL);
CREATE INDEX IF NOT EXISTS files_links_ref ON files_links(ref);",
        tolerate: false,
    }],
    columns: &[],
};

pub const EXTENSION: Extension = Extension {
    name: "fusion_files",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st)
}

/// The resources' tables, then these (writers call this before they write).
pub fn ensure(st: &Store) -> Result<()> {
    fusion_resources::schema::ensure(st)?;
    SCHEMA.ensure(st).map(|_| ())
}

/// Whether anything was ever written here (readers ask this first).
pub fn here(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}
