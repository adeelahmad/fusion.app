//! The `fusion_facts` catalogue extension (ADR-025's mechanism, ADR-118): the facts and questions found in each
//! resource's text, every change to them, and when each resource was last read. Made by [`ensure`] the first time
//! something writes, never as the catalogue opens; readers use [`here`], which creates nothing.
//!
//! An item keeps the passage it came from as it was read (`context`) and where in it (`start`, `end`), so it still
//! means what it said after the resource's text changes.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step};
use fusion_config::Result;
use pycompat::Py;

/// The meta key holding the extension's version.
pub const KEY: &str = "fusion_facts_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS facts_items (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL,    -- the resource it is about (a recording's resource for a recording)
  media_id INTEGER,                -- the recording, when it is one
  kind TEXT NOT NULL,              -- fact|question
  text TEXT NOT NULL,              -- the fact (a sentence of the text), or the question
  answer TEXT,                     -- a question's answer: words of the passage
  passage TEXT NOT NULL,           -- m<recording>:<first line>-<last line> | x<file>:<passage> | owner
  context TEXT NOT NULL,           -- the passage's text as it was read
  start INTEGER, end INTEGER,      -- the fact's, or the answer's, bytes in context
  at REAL,                         -- where in the recording (seconds), or the page
  fact_id INTEGER,                 -- the fact a question was asked about
  score REAL,                      -- how sure the reader was that the passage answers the question (0 to 1)
  source TEXT NOT NULL,            -- model|owner
  model TEXT,                      -- the models that made it (lineage)
  run TEXT,                        -- the flow run or call that made it
  state TEXT NOT NULL DEFAULT 'auto', -- auto|edited|added|removed
  version INTEGER NOT NULL DEFAULT 1,
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS facts_items_resource ON facts_items(resource_id, kind, id);
CREATE TABLE IF NOT EXISTS facts_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id INTEGER NOT NULL,
  version INTEGER NOT NULL,        -- the item's version after this change
  action TEXT NOT NULL,            -- made|edited|added|removed|restored|replaced
  before TEXT, after TEXT,         -- JSON: the fields that changed, before and after
  by TEXT NOT NULL,                -- owner|model|flow|api
  via TEXT NOT NULL,               -- page|api|flow|backfill
  at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS facts_log_item ON facts_log(item_id, id);
CREATE TABLE IF NOT EXISTS facts_runs (
  resource_id INTEGER PRIMARY KEY,
  digest TEXT NOT NULL,            -- what the text was when it was read (read again when it changes)
  model TEXT NOT NULL,
  facts INTEGER NOT NULL, questions INTEGER NOT NULL,
  passages INTEGER NOT NULL,
  note TEXT,                       -- why nothing was found, when nothing was
  at REAL NOT NULL);
"#;

/// Reranking (ADR-119): a question and the passages search by meaning found for it, stacked; the one the owner picked.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS facts_ranks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  question_id INTEGER,             -- the question asked about (facts_items), or none for words typed
  query TEXT NOT NULL,             -- the question as it was asked
  answer TEXT,                     -- its answer, when it has one
  candidates TEXT NOT NULL,        -- JSON: [{ref, text, resource, recording, score, own}] in the order shown
  picked INTEGER,                  -- the one the owner picked (its index), -1 none of them, null not yet
  state TEXT NOT NULL DEFAULT 'waiting', -- waiting|answered|skipped
  model TEXT NOT NULL,             -- the embedding model that found them
  version INTEGER NOT NULL DEFAULT 1,
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS facts_ranks_state ON facts_ranks(state, id);
CREATE INDEX IF NOT EXISTS facts_ranks_question ON facts_ranks(question_id);
CREATE TABLE IF NOT EXISTS facts_rank_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  rank_id INTEGER NOT NULL,
  version INTEGER NOT NULL,
  action TEXT NOT NULL,            -- asked|picked|none|skipped|taken back
  before TEXT, after TEXT,         -- JSON: picked and state, before and after
  by TEXT NOT NULL, via TEXT NOT NULL,
  at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS facts_rank_log_rank ON facts_rank_log(rank_id, id);
"#;

pub const STEPS: &[Step] = &[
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
];

/// Columns added later: none yet.
pub const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 5] = [
    "facts_items",
    "facts_log",
    "facts_runs",
    "facts_ranks",
    "facts_rank_log",
];

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_facts",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The catalogue brought up to the newest step (writers call this before they write): its version.
pub fn ensure(st: &Store) -> Result<i64> {
    Ok(SCHEMA.ensure(st)?.version)
}

/// The extension's version in this catalogue (0: not there); reads only.
pub fn version(st: &Store) -> Result<i64> {
    st.with(|db| {
        let row = db.first(
            "SELECT value FROM meta WHERE key = ?",
            &[Py::Str(KEY.into())],
        )?;
        Ok(match row.and_then(|r| r.values.into_iter().next()) {
            None | Some(Py::None) => 0,
            Some(Py::Str(t)) => t.trim().parse::<i64>().unwrap_or(i64::MAX),
            Some(v) => fusion_catalogue::store::as_i64(&v).unwrap_or(i64::MAX),
        })
    })
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    Ok(version(st)? >= 1)
}
