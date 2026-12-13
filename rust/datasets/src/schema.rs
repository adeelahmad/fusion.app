//! The `fusion_datasets` catalogue extension (ADR-025's mechanism, ADR-028; research/fusion-plan-2026-12-02.md §4 and
//! §5): v1 the ontology, v2 datasets with their versions, content-addressed rows, provenance, members, review decisions,
//! exports and PII rules. Made by [`ensure`] the first time a writer needs it (a dataset made, rows put in, a topic
//! added), never as the catalogue opens; readers use [`here`], which creates nothing, so the catalogue's table list is
//! the same until a dataset is made.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step};
use fusion_config::Result;
use pycompat::Py;

/// The meta key holding the extension's version.
pub const KEY: &str = "fusion_datasets_schema";

/// v1: the ontology (validated by the owner, a model proposing): classes, relations, topics (with a PARA area) and
/// what's assigned to them. Column for column as the plan's §4.
const V1: &str = r#"
CREATE TABLE IF NOT EXISTS onto_classes (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  parent_id INTEGER REFERENCES onto_classes(id) ON DELETE SET NULL, definition TEXT,
  graph_types TEXT,          -- JSON: the kg_entities.type values it covers
  state TEXT NOT NULL DEFAULT 'proposed', by TEXT, created REAL, updated REAL);   -- proposed|accepted|rejected
CREATE TABLE IF NOT EXISTS onto_relations (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  domain_id INTEGER REFERENCES onto_classes(id) ON DELETE SET NULL,
  range_id INTEGER REFERENCES onto_classes(id) ON DELETE SET NULL,
  link_types TEXT,           -- JSON: kg_link_types.type values
  definition TEXT, state TEXT NOT NULL DEFAULT 'proposed', by TEXT, created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS onto_topics (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL,
  parent_id INTEGER REFERENCES onto_topics(id) ON DELETE CASCADE, definition TEXT,
  area TEXT,                 -- PARA: project|area|resource|archive
  keywords TEXT, state TEXT NOT NULL DEFAULT 'proposed', by TEXT, created REAL, updated REAL);
CREATE UNIQUE INDEX IF NOT EXISTS onto_topics_name ON onto_topics(name COLLATE NOCASE);
CREATE TABLE IF NOT EXISTS onto_assign (
  topic_id INTEGER NOT NULL REFERENCES onto_topics(id) ON DELETE CASCADE,
  target TEXT NOT NULL,      -- 'm12' | 'x45' (resource) | 'e7' | 'g3' (graph group)
  score REAL, by TEXT, PRIMARY KEY (topic_id, target));
"#;

/// v2: datasets, their versions (a draft until frozen, then immutable with its digest), rows content-addressed by the
/// SHA-256 of the canonical row after masking (shared by versions and datasets: stored once), where each row came from
/// (every place: a recording's lines and times, the steps and models that made it), each version's members (split
/// and state), the owner's review decisions, exports, and PII rules of the owner's own. Never an original of a masked
/// span: rows hold masked text and the spans' positions, types, rules and masks only.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS datasets (
  id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT NOT NULL UNIQUE, title TEXT NOT NULL, description TEXT,
  task TEXT,                 -- sft|asr|tts|classification|retrieval|preference|custom
  schema TEXT,               -- JSON: row fields and types, plus the ontology terms drawn on
  license TEXT, card TEXT, created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS dataset_versions (
  id INTEGER PRIMARY KEY AUTOINCREMENT, dataset_id INTEGER NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
  version INTEGER NOT NULL, parent_id INTEGER REFERENCES dataset_versions(id) ON DELETE SET NULL,
  state TEXT NOT NULL,       -- draft|frozen
  recipe TEXT NOT NULL,      -- JSON: the flows and runs that put rows in, the version it started from
  counts TEXT, digest TEXT,  -- digest: fusion-dataset-version/1 over the kept rows' (digest, split), when frozen
  note TEXT, created REAL, frozen REAL, UNIQUE (dataset_id, version));
CREATE TABLE IF NOT EXISTS dataset_rows (
  id INTEGER PRIMARY KEY AUTOINCREMENT, digest TEXT NOT NULL UNIQUE,  -- sha256 of the canonical row, after masking
  kind TEXT NOT NULL,        -- passage|pair|conversation|clip|image_text|label
  input TEXT, output TEXT, data TEXT,                   -- data: the schema's other fields (JSON)
  source TEXT NOT NULL,      -- JSON: where it was first made; every place is in dataset_provenance
  pii TEXT,                  -- JSON spans masked [{field,start,end,type,rule,how,mask}]; never the originals
  created REAL);
CREATE TABLE IF NOT EXISTS dataset_provenance (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  row_id INTEGER NOT NULL REFERENCES dataset_rows(id) ON DELETE CASCADE,
  resource_id INTEGER REFERENCES resources(id) ON DELETE SET NULL,
  media_id INTEGER REFERENCES media(id) ON DELETE SET NULL,
  idx0 INTEGER, idx1 INTEGER, t0 REAL, t1 REAL,         -- the lines and times it was made from
  steps TEXT, models TEXT,   -- JSON: the steps (kind@version) and the models (llm:<endpoint>/<model>) that made it
  run TEXT, flow TEXT, created REAL,
  UNIQUE (row_id, resource_id, idx0, idx1));
CREATE INDEX IF NOT EXISTS dataset_provenance_resource ON dataset_provenance(resource_id);
CREATE INDEX IF NOT EXISTS dataset_provenance_media ON dataset_provenance(media_id);
CREATE TABLE IF NOT EXISTS dataset_members (
  version_id INTEGER NOT NULL REFERENCES dataset_versions(id) ON DELETE CASCADE,
  row_id INTEGER NOT NULL REFERENCES dataset_rows(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL, split TEXT NOT NULL DEFAULT 'train',
  state TEXT NOT NULL DEFAULT 'review',   -- review|kept|dropped
  resource_id INTEGER REFERENCES resources(id) ON DELETE SET NULL,  -- whose run put it here (the review queue's group)
  note TEXT, PRIMARY KEY (version_id, row_id));
CREATE INDEX IF NOT EXISTS dataset_members_seq ON dataset_members(version_id, seq);
CREATE INDEX IF NOT EXISTS dataset_members_state ON dataset_members(version_id, state, resource_id);
CREATE INDEX IF NOT EXISTS dataset_members_row ON dataset_members(row_id);
CREATE TABLE IF NOT EXISTS dataset_reviews (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  dataset_id INTEGER NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
  version_id INTEGER REFERENCES dataset_versions(id) ON DELETE CASCADE,
  row_id INTEGER REFERENCES dataset_rows(id) ON DELETE CASCADE,
  resource_id INTEGER REFERENCES resources(id) ON DELETE SET NULL,
  decision TEXT NOT NULL,    -- keep|drop
  by TEXT NOT NULL,          -- owner|gate|flow|freeze
  note TEXT, at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS dataset_reviews_dataset ON dataset_reviews(dataset_id, id);
CREATE TABLE IF NOT EXISTS dataset_exports (
  id INTEGER PRIMARY KEY AUTOINCREMENT, version_id INTEGER NOT NULL REFERENCES dataset_versions(id) ON DELETE CASCADE,
  format TEXT NOT NULL,      -- jsonl|parquet|hf
  target TEXT NOT NULL,      -- a folder, or hf:<owner>/<name>
  files TEXT, commit_id TEXT, state TEXT NOT NULL, error TEXT, at REAL);
CREATE INDEX IF NOT EXISTS dataset_exports_version ON dataset_exports(version_id, format);
CREATE TABLE IF NOT EXISTS pii_rules (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, kind TEXT NOT NULL,  -- regex|list
  pattern TEXT, how TEXT NOT NULL,                     -- redact|pseudonym|keep
  on_ INTEGER NOT NULL DEFAULT 1, created REAL);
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

/// Columns added to these tables later: (version, table, column, declaration). None yet.
pub const COLUMNS: &[Column] = &[];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

/// The tables the extension makes, in the order its steps make them (SQLite adds `sqlite_sequence` for the
/// AUTOINCREMENT ids).
pub const TABLES: [&str; 12] = [
    "onto_classes",
    "onto_relations",
    "onto_topics",
    "onto_assign",
    "datasets",
    "dataset_versions",
    "dataset_rows",
    "dataset_provenance",
    "dataset_members",
    "dataset_reviews",
    "dataset_exports",
    "pii_rules",
];

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_datasets",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The catalogue brought up to v2 (writers call this before they write): its version.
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

/// What a reader may use: whether the tables of step `v` are there. Creates nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Here {
    pub version: i64,
}

impl Here {
    pub fn present(&self) -> bool {
        self.version > 0
    }

    /// The ontology's tables are there.
    pub fn ontology(&self) -> bool {
        self.version >= 1
    }

    /// The datasets' tables are there.
    pub fn datasets(&self) -> bool {
        self.version >= 2
    }
}

/// [`Here`]; creates nothing.
pub fn here(st: &Store) -> Result<Here> {
    Ok(Here {
        version: version(st)?,
    })
}
