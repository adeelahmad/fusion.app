//! The `fusion_catchup` catalogue extension (ADR-025's mechanism, ADR-144): what was found in each conversation, what
//! the owner added themselves, what they said of each (done, not that), and how often they want to be in touch.
//! Made by [`ensure`] the first time something writes, never as the catalogue opens.
//!
//! An item keeps the speaker's label in its recording, not the person: naming or correcting a voice later puts
//! everything they said with the right person by itself.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

pub const KEY: &str = "fusion_catchup_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS catchup_items (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,              -- promise|news|note
  media_id INTEGER REFERENCES media(id) ON DELETE CASCADE,  -- the conversation (none: the owner wrote it)
  idx INTEGER, t0 REAL,            -- its line, and when in it (seconds)
  label TEXT,                      -- who will do it, or whose news it is: their label in the recording
  to_label TEXT,                   -- whom it's for, when that's clear
  voice_id INTEGER REFERENCES voices(id) ON DELETE CASCADE, -- the person, for one the owner wrote
  side TEXT,                       -- mine|theirs: who does it, for a promise the owner wrote
  text TEXT NOT NULL,
  shape TEXT NOT NULL,             -- said|asked|plain: whose words the text is in
  quote TEXT,                      -- the words, as said
  topic TEXT,                      -- a promise's verb, or what the news is of (exam, trip...)
  due TEXT,                        -- YYYY-MM-DD: the day said, or set by the owner
  source TEXT NOT NULL,            -- rule|model|owner
  model TEXT,
  state TEXT NOT NULL DEFAULT 'open', -- open|done|no (not a promise, or nothing to ask)
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS catchup_items_media ON catchup_items(media_id);
CREATE INDEX IF NOT EXISTS catchup_items_state ON catchup_items(state, kind);
CREATE INDEX IF NOT EXISTS catchup_items_voice ON catchup_items(voice_id);
CREATE TABLE IF NOT EXISTS catchup_reads (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
  sig TEXT NOT NULL,               -- what its lines were when it was read (read again when they change)
  found INTEGER NOT NULL,
  model TEXT,                      -- the AI model that read it too, when one did
  at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS catchup_people (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  voice_id INTEGER NOT NULL UNIQUE REFERENCES voices(id) ON DELETE CASCADE,
  every INTEGER NOT NULL,          -- days: how often to be in touch; 0: never bring them up
  updated REAL NOT NULL);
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
    name: "fusion_catchup",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

pub fn ensure(st: &Store) -> Result<i64> {
    Ok(SCHEMA.ensure(st)?.version)
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    Ok(SCHEMA.version(st)? >= 1)
}
