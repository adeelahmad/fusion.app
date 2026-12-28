//! The `fusion_noticed` catalogue extension (ADR-025's mechanism, ADR-153): facts found in files, which files were
//! read, and what the owner said of what was noticed. Made the first time something writes, never as the catalogue
//! opens. What was noticed isn't stored: it's worked out from the facts each time, so it's never older than they are.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

pub const KEY: &str = "fusion_noticed_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS noticed_facts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  media_id INTEGER REFERENCES media(id) ON DELETE CASCADE,         -- the recording it was said in, or
  resource_id INTEGER REFERENCES resources(id) ON DELETE CASCADE,  -- the file it's written in
  kind TEXT NOT NULL,              -- trip | rule | gathering | avoid | recipe | price | bill
  data TEXT NOT NULL,              -- JSON, by kind (facts.rs)
  quote TEXT NOT NULL,             -- the words it rests on
  label TEXT,                      -- who said it: their label in the recording
  t0 REAL, page INTEGER,           -- where: seconds, or the page
  state TEXT NOT NULL DEFAULT 'ok', -- ok | no (the owner: that isn't right)
  created REAL NOT NULL);
CREATE INDEX IF NOT EXISTS noticed_facts_media ON noticed_facts(media_id);
CREATE INDEX IF NOT EXISTS noticed_facts_resource ON noticed_facts(resource_id);
CREATE TABLE IF NOT EXISTS noticed_reads (
  ref TEXT PRIMARY KEY,            -- m<media id> | x<resource id>
  sig TEXT NOT NULL,               -- what its words were when it was read
  at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS noticed_said (
  key TEXT PRIMARY KEY,            -- which one: its kind and the facts it rests on
  state TEXT NOT NULL,             -- done | no (not worth knowing)
  at REAL NOT NULL);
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

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_noticed",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The files' tables, then these (writers call this before they write).
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    Ok(SCHEMA.version(st)? >= 1)
}
