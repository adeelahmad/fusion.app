//! The `fusion_papers` catalogue extension (ADR-025's mechanism, ADR-148), made the first time something writes, never
//! as the catalogue opens.
//!
//! A paper is a resource with a section, a type and fields. Who it's about, once filed, is `resource_people`; before
//! that, whom Fusion thinks it's about is `paper_people`.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

pub const KEY: &str = "fusion_papers_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS papers (
  resource_id INTEGER PRIMARY KEY REFERENCES resources(id) ON DELETE CASCADE,
  state TEXT NOT NULL,             -- waiting (suggested) | filed | no (left out: never suggested again)
  section TEXT NOT NULL,           -- identity | health | education | ... or the owner's own words
  type TEXT NOT NULL DEFAULT '',   -- passport | report_card | ... ('': something else)
  title TEXT, note TEXT,
  old INTEGER,                     -- 1 replaced, 0 still good, as the owner says; NULL: worked out from its dates
  seen TEXT,                       -- the expiry the owner has been told about: soon|expired and the day
  by TEXT NOT NULL,                -- you | rule | added (suggested, of a file put here by hand)
  score REAL, why TEXT,            -- why it was suggested, in plain words (never a sensitive value)
  sig TEXT,                        -- what its text was when it was looked at
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS papers_state ON papers(state, section);
CREATE TABLE IF NOT EXISTS paper_fields (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL REFERENCES papers(resource_id) ON DELETE CASCADE,
  key TEXT NOT NULL,               -- number | issued | expires | ... or made from the owner's label
  label TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'text', -- text | date (YYYY-MM-DD) | id
  value TEXT NOT NULL,             -- read and written only by hidden.rs when secret = 1
  secret INTEGER NOT NULL DEFAULT 0, -- 1: hidden until asked for, masked in anything that leaves
  sure INTEGER NOT NULL DEFAULT 1, -- 0: read from the page, worth a look (03/04/2027)
  by TEXT NOT NULL,                -- you | rule
  pos INTEGER NOT NULL DEFAULT 0, updated REAL NOT NULL,
  UNIQUE (resource_id, key));
CREATE INDEX IF NOT EXISTS paper_fields_secret ON paper_fields(secret);
CREATE TABLE IF NOT EXISTS paper_people (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL REFERENCES papers(resource_id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  UNIQUE (resource_id, voice_id));
CREATE TABLE IF NOT EXISTS tie_words (    -- the owner's own words for a relationship (mother, son), beside its link
  link_id INTEGER PRIMARY KEY REFERENCES onto_links(id) ON DELETE CASCADE,
  src_word TEXT, dst_word TEXT);   -- what the link's src is to its dst, and the other way; NULL: not said
CREATE TABLE IF NOT EXISTS tie_answers (  -- relationships Fusion asked about and the owner said no to
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  src INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  relation TEXT NOT NULL,
  dst INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  at REAL NOT NULL, UNIQUE (src, relation, dst));
"#;

/// What the owner made of the sections and kinds of document, and the days worth remembering of a person (ADR-193).
/// A built-in one has a row only once it's changed; what's NULL is as Fusion has it.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS paper_sections (
  id TEXT PRIMARY KEY,             -- a built-in one's id, or the owner's own words for it
  name TEXT, pos INTEGER,          -- where it's shown; NULL: after those that have one
  removed INTEGER NOT NULL DEFAULT 0, updated REAL NOT NULL);
CREATE TABLE IF NOT EXISTS paper_kinds (
  id TEXT PRIMARY KEY,             -- a built-in type's id, or own_...
  name TEXT, section TEXT,
  words TEXT,                      -- JSON: the owner's words that say it's one of these
  fields TEXT,                     -- JSON: [{key, label, kind, hidden}]
  renews INTEGER,                  -- 1: a newer one takes the older one's place
  notice INTEGER,                  -- how many days before it expires to bring it up
  removed INTEGER NOT NULL DEFAULT 0, updated REAL NOT NULL);
CREATE TABLE IF NOT EXISTS person_dates (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,              -- birthday | anniversary | other
  name TEXT NOT NULL DEFAULT '',   -- the owner's word for another day
  year INTEGER,                    -- NULL: not known
  month INTEGER NOT NULL, day INTEGER NOT NULL,
  note TEXT,
  remind INTEGER NOT NULL DEFAULT 7,  -- told this many days before, and on the day; -1: never
  told TEXT,                       -- the last time it was told: the day it's for, and before|day
  by TEXT NOT NULL,                -- you | paper | contact (on their contact card)
  created REAL NOT NULL, updated REAL NOT NULL,
  UNIQUE (voice_id, kind, name));
CREATE TABLE IF NOT EXISTS person_date_answers (  -- birthdays read on a document that the owner said no to
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  day TEXT NOT NULL, at REAL NOT NULL, UNIQUE (voice_id, day));
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[
        Step {
            version: 1,
            sql: V1,
            tolerate: false,
        },
        Step {
            version: 2,
            sql: V2,
            tolerate: false,
        },
    ],
    columns: &[],
};

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_papers",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The files' tables and the links', then these (writers call this before they write).
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    fusion_datasets::kinds::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    Ok(SCHEMA.version(st)? >= 1)
}

/// Whether the owner's own sections, kinds and people's days can be there; creates nothing.
pub fn here_own(st: &Store) -> Result<bool> {
    Ok(SCHEMA.version(st)? >= 2)
}
