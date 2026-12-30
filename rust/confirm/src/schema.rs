//! The `fusion_confirm` catalogue extension (ADR-025's mechanism, ADR-222). `confirm_finds` is an index made from the
//! nodes' own results: it can be thrown away and gathered again. `confirm_groups`' two limits, `confirm_own` and
//! `confirm_answers` are the person's answers: they are what must never be lost.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step};
use fusion_config::Result;

/// The meta key holding the extension's version.
pub const KEY: &str = "fusion_confirm_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS confirm_groups (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  topic TEXT NOT NULL,             -- things|actions|sounds|places|dates|gender|feelings|facts|questions|descriptions
  concept TEXT NOT NULL,           -- what they all say, one spelling (dog, rain, 2024-06-12, woman)
  who TEXT NOT NULL DEFAULT '',    -- whose it is, where it's about a person (v<voice>, g<faces' group>, x<file>...)
  yes_at REAL,                     -- finds this sure or surer are right (the person said so)
  no_at REAL,                      -- finds this sure or less are wrong
  later REAL,                      -- "not sure": asked again after the others
  UNIQUE (topic, concept, who));
CREATE TABLE IF NOT EXISTS confirm_finds (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  group_id INTEGER NOT NULL REFERENCES confirm_groups(id) ON DELETE CASCADE,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  derivative_id INTEGER,           -- the result it came from, and which of its items (NULL: the person's own, a fact)
  item INTEGER,
  src TEXT NOT NULL,               -- what it is in that file, the same when a node looks again
  node TEXT NOT NULL,              -- who found it: image.detect, sound.classify..., you
  label TEXT NOT NULL,             -- as the node wrote it
  kind TEXT NOT NULL,              -- picture|video|sound|text: how it's shown
  conf REAL, sure REAL NOT NULL,   -- as the node said, and on one scale for every node (0.5 to 1)
  t0 REAL, t1 REAL, page INTEGER, box TEXT, frame INTEGER, text TEXT,
  state TEXT NOT NULL);            -- waiting|yes|no
CREATE INDEX IF NOT EXISTS confirm_finds_group ON confirm_finds(group_id, state, sure);
CREATE INDEX IF NOT EXISTS confirm_finds_resource ON confirm_finds(resource_id);
CREATE INDEX IF NOT EXISTS confirm_finds_derivative ON confirm_finds(derivative_id, item);
CREATE TABLE IF NOT EXISTS confirm_own (     -- what the person said about one find, whatever its group's limits say
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  topic TEXT NOT NULL, concept TEXT NOT NULL, src TEXT NOT NULL,
  state TEXT NOT NULL,             -- yes|no
  at REAL NOT NULL,
  PRIMARY KEY (resource_id, topic, concept, src));
CREATE TABLE IF NOT EXISTS confirm_answers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ask TEXT NOT NULL,               -- the kind of question
  question TEXT NOT NULL,          -- as it was asked
  topic TEXT, answer TEXT NOT NULL, value TEXT,
  guess TEXT,                      -- JSON: what Fusion thought and how sure it was, as it stood then
  settled INTEGER NOT NULL, files INTEGER NOT NULL,
  before TEXT NOT NULL,            -- JSON: what Undo puts back
  via TEXT NOT NULL,               -- page|phone|watch|assistant|mcp|api
  at REAL NOT NULL, undone REAL);
CREATE TABLE IF NOT EXISTS confirm_marks (k TEXT PRIMARY KEY, a REAL NOT NULL, b INTEGER NOT NULL, note TEXT);
CREATE INDEX IF NOT EXISTS derivatives_created ON derivatives(created, id);
"#;

pub const STEPS: &[Step] = &[Step {
    version: 1,
    sql: V1,
    tolerate: false,
}];

pub const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 5] = [
    "confirm_groups",
    "confirm_finds",
    "confirm_own",
    "confirm_answers",
    "confirm_marks",
];

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_confirm",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The tables made (after fusion-resources', which they point at): the version.
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}
