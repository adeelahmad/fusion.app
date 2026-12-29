//! The `fusion_tune` catalogue extension (ADR-025's mechanism, ADR-034): the pairs asked about, the answers, and
//! the adapters trained. Made by [`ensure`] the first time something writes (pairs picked, an answer given), never as
//! the catalogue opens; readers use [`here`], which creates nothing.
//!
//! A pair keeps both sides' text and their base model's vectors as they were when it was picked: training needs no
//! lookup, and an answer still means what the owner saw after a recording is indexed again.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step};
use fusion_config::Result;
use pycompat::Py;

/// The meta key holding the extension's version.
pub const KEY: &str = "fusion_tune_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS tune_pairs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  pair_key TEXT NOT NULL UNIQUE,   -- "<a>|<b>" (passage pairs in key order, so either way round is one pair)
  a_ref TEXT NOT NULL,             -- m<recording>:<first>-<last>
  a_text TEXT NOT NULL,
  b_ref TEXT NOT NULL,             -- a passage as a_ref, or a topic: e<entity> | t<onto topic> | g<graph group>
  b_text TEXT NOT NULL,
  b_kind TEXT NOT NULL,            -- passage|topic
  why TEXT NOT NULL,               -- uncertain|near|topic|random|graph|owner
  model TEXT NOT NULL,             -- the base model the vectors are from (rag's embedder id)
  a_vec BLOB, b_vec BLOB,          -- little-endian float32 unit vectors of that model
  score REAL,                      -- the score when picked, through the adapter in use then
  adapter TEXT,                    -- that adapter ('' the model as it was)
  task_id INTEGER,                 -- Label Studio's task, once pushed there
  created REAL);
CREATE INDEX IF NOT EXISTS tune_pairs_task ON tune_pairs(task_id);
CREATE TABLE IF NOT EXISTS tune_labels (
  pair_id INTEGER PRIMARY KEY REFERENCES tune_pairs(id) ON DELETE CASCADE,
  label INTEGER NOT NULL,          -- 1 similar, 0 not similar, -1 skipped
  by TEXT NOT NULL,                -- owner|graph
  via TEXT NOT NULL,               -- api|labelstudio|graph
  at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS tune_adapters (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  base TEXT NOT NULL,              -- the base model (rag's embedder id)
  dim INTEGER NOT NULL,
  path TEXT NOT NULL,              -- its folder under <home>/tune/adapters
  answers TEXT,                    -- JSON: how many answers trained it and were held out
  report TEXT,                     -- JSON: the held-out evaluation, before and after
  created REAL);
CREATE TABLE IF NOT EXISTS tune_topic_vectors (   -- topics embedded once per model, again when their text changes
  ref TEXT NOT NULL, model TEXT NOT NULL, text TEXT NOT NULL, vector BLOB NOT NULL, PRIMARY KEY (ref, model));
"#;

/// v2 (ADR-082): "Same or not?": pairs of faces, voices or pictures, the owner's answers, the adapters trained.
/// Tables only added, so a catalogue at v1 comes up safely, as many times as it's run.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS same_pairs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,              -- face|voice|picture
  pair_key TEXT NOT NULL UNIQUE,   -- "<kind>:<a>|<b>", the sides in key order (either way round is one pair)
  a_ref TEXT NOT NULL,             -- f<face print> | s<speaker> | p<picture vector>
  b_ref TEXT NOT NULL,
  model TEXT NOT NULL,             -- the base model of the prints
  a_vec BLOB, b_vec BLOB,          -- little-endian float32 unit vectors as they were when picked
  score REAL,                      -- the score when picked, through the adapter in use then
  adapter TEXT,                    -- that adapter ('' the model as it was)
  why TEXT NOT NULL,               -- uncertain|hard|near|random
  created REAL);
CREATE INDEX IF NOT EXISTS same_pairs_kind ON same_pairs(kind);
CREATE TABLE IF NOT EXISTS same_labels (
  pair_id INTEGER PRIMARY KEY REFERENCES same_pairs(id) ON DELETE CASCADE,
  label INTEGER NOT NULL,          -- 1 the same, 0 not the same, -1 skipped
  by TEXT NOT NULL,                -- owner
  via TEXT NOT NULL,               -- page|api
  at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS same_adapters (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  base TEXT NOT NULL,
  dim INTEGER NOT NULL,
  path TEXT NOT NULL,              -- its folder under <home>/tune/adapters
  answers TEXT,                    -- JSON
  report TEXT,                     -- JSON: the held-out evaluation, before and after
  created REAL);
"#;

/// v3 (ADR-084): "Better answer?": prompts written by models from a topic's passages, answers from several models, the
/// owner's picks (best and worst, an answer edited, feedback that sends one back to be written again). Tables only
/// added, so a catalogue at v1 or v2 comes up safely, as many times as it's run.
const V3: &str = r#"
CREATE TABLE IF NOT EXISTS prefer_prompts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  topic_ref TEXT NOT NULL,         -- e<entity> | t<onto topic> | g<graph group> | w:<words the owner typed>
  topic TEXT NOT NULL,             -- the topic as it was shown
  prompt TEXT NOT NULL,
  passages TEXT NOT NULL,          -- JSON [{n, ref, resource, text}]: what the prompt and its answers are grounded in
  cites TEXT,                      -- JSON [n]: the passages the writer said it asks about
  model TEXT NOT NULL,             -- who wrote it: <endpoint>/<model>
  state TEXT NOT NULL DEFAULT 'open',  -- open|skipped
  created REAL);
CREATE UNIQUE INDEX IF NOT EXISTS prefer_prompts_text ON prefer_prompts(topic_ref, prompt);
CREATE TABLE IF NOT EXISTS prefer_answers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  prompt_id INTEGER NOT NULL REFERENCES prefer_prompts(id) ON DELETE CASCADE,
  text TEXT NOT NULL,
  model TEXT NOT NULL,             -- <endpoint>/<model>, or owner
  endpoint TEXT NOT NULL,          -- main | a Settings › Ask › Models endpoint ('' the owner's own)
  parent_id INTEGER,               -- the answer this one mends (feedback) or the owner edited
  how TEXT NOT NULL,               -- written|rewritten|edited
  feedback TEXT,                   -- the owner's feedback on this answer (it sent it back)
  created REAL);
CREATE INDEX IF NOT EXISTS prefer_answers_prompt ON prefer_answers(prompt_id);
CREATE TABLE IF NOT EXISTS prefer_picks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  prompt_id INTEGER NOT NULL REFERENCES prefer_prompts(id) ON DELETE CASCADE,
  chosen_id INTEGER NOT NULL,      -- the best (the owner's edit when they edited)
  rejected_id INTEGER,             -- the worst (NULL: only the edit against its original)
  edited_from INTEGER,             -- the answer the owner edited into the chosen one
  shown TEXT NOT NULL,             -- JSON [answer id]: what was on the page
  rows TEXT,                       -- JSON {sft: [digest], dpo: [digest]}: the rows it put in the datasets
  via TEXT NOT NULL,               -- page|api
  at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS prefer_picks_prompt ON prefer_picks(prompt_id);
"#;

/// v4 (ADR-092): datasets made about topics: a run is the topics picked, the passages they're grounded in (a dataset
/// version of their own, which the owner looks over and may change in OpenRefine or Label Studio), and what was asked
/// of the models; the dataset it made. Tables only added.
const V4: &str = r#"
CREATE TABLE IF NOT EXISTS topic_runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  topics TEXT NOT NULL,            -- JSON [{ref, name, text}]: the topics picked, as they were shown
  sources TEXT NOT NULL,           -- the dataset holding the passages (topic-sources-<id>)
  state TEXT NOT NULL DEFAULT 'review',  -- review|making|made|failed
  settings TEXT,                   -- JSON {models, samples, grounded, prompt}: the last Generate
  dataset TEXT,                    -- the dataset the models' rows went in (topic-data-<id>)
  made INTEGER NOT NULL DEFAULT 0, -- rows put in
  error TEXT,
  created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS topic_run_topics (
  run_id INTEGER NOT NULL REFERENCES topic_runs(id) ON DELETE CASCADE,
  topic_ref TEXT NOT NULL,         -- e<entity> | t<onto topic> | g<graph group> | w:<words>
  PRIMARY KEY (run_id, topic_ref));
CREATE INDEX IF NOT EXISTS topic_run_topics_ref ON topic_run_topics(topic_ref);
"#;

/// v5 (ADR-103): the learning loop: each kind's settings (runs by itself or not, how many new corrections start a
/// run, whether a better adapter switches by itself or waits for the owner) and every run (the corrections it was
/// given, the dataset version they were frozen in, the adapter trained, its score on held-out answers against the
/// model in use, and what was decided). Tables only added.
const V5: &str = r#"
CREATE TABLE IF NOT EXISTS learn_loops (
  kind TEXT PRIMARY KEY,           -- face|voice|picture
  auto INTEGER NOT NULL DEFAULT 0, -- 1: a run starts by itself once `every` new corrections are in
  every INTEGER NOT NULL DEFAULT 20,
  switch TEXT NOT NULL DEFAULT 'ask',  -- ask|auto: a better adapter waits for the owner, or is used at once
  min_gain REAL NOT NULL DEFAULT 0.01, -- how much higher its held-out score must be than the model in use
  runs_a_day INTEGER NOT NULL DEFAULT 4,
  updated REAL);
CREATE TABLE IF NOT EXISTS learn_runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,
  why TEXT NOT NULL,               -- manual|auto|flow
  state TEXT NOT NULL,             -- running|waiting|switched|kept|rolled_back|stopped|failed|no_new|needs_corrections
  corrections INTEGER NOT NULL DEFAULT 0,  -- the owner's answers it was given
  new INTEGER NOT NULL DEFAULT 0,          -- ... of them new since the run before
  dataset TEXT, version INTEGER,   -- the dataset version they were frozen in
  candidate TEXT,                  -- the adapter trained
  current TEXT,                    -- what was in use when it was judged ('' the model as it is)
  base_score REAL, current_score REAL, candidate_score REAL, gain REAL,
  report TEXT,                     -- JSON: the held-out evaluation
  note TEXT,
  decided_by TEXT,                 -- owner|auto|loop
  started REAL NOT NULL, ended REAL);
CREATE INDEX IF NOT EXISTS learn_runs_kind ON learn_runs(kind, id);
"#;

/// v6 (ADR-117): similarity sets: passages the owner chose (in Search) and the passages nearest to each, asked about
/// one at a time (a "not similar" brings the next nearest, a "similar" closes the passage); and every answer given
/// or taken back, kept in order (the audit trail: `tune_labels` keeps only the answer as it is now). Tables only
/// added.
const V6: &str = r#"
CREATE TABLE IF NOT EXISTS tune_sets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  model TEXT NOT NULL,             -- the base model the passages' vectors are from
  adapter TEXT,                    -- the adapter in use when it was made ('' the model as it was)
  by TEXT NOT NULL,                -- owner|api|flow
  created REAL);
CREATE TABLE IF NOT EXISTS tune_set_seeds (
  set_id INTEGER NOT NULL REFERENCES tune_sets(id) ON DELETE CASCADE,
  seed_ref TEXT NOT NULL,          -- m<recording>:<first>-<last> | x<file>:c<passage> | w:<digest> (words given)
  ord INTEGER NOT NULL,            -- the order it was chosen in
  text TEXT NOT NULL,
  vec BLOB NOT NULL,               -- little-endian float32 unit vector of the set's model
  done INTEGER NOT NULL DEFAULT 0, -- 1: a passage was answered similar to it (or none nearer is left)
  tried INTEGER NOT NULL DEFAULT 0,-- how many of its nearest were asked about
  PRIMARY KEY (set_id, seed_ref));
CREATE TABLE IF NOT EXISTS tune_set_pairs (
  set_id INTEGER NOT NULL REFERENCES tune_sets(id) ON DELETE CASCADE,
  pair_id INTEGER NOT NULL REFERENCES tune_pairs(id) ON DELETE CASCADE,
  seed_ref TEXT NOT NULL,
  rank INTEGER NOT NULL,           -- 1 the nearest, 2 the next...
  PRIMARY KEY (set_id, pair_id));
CREATE INDEX IF NOT EXISTS tune_set_pairs_pair ON tune_set_pairs(pair_id);
CREATE TABLE IF NOT EXISTS tune_label_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  pair_id INTEGER NOT NULL,
  label INTEGER,                   -- 1 similar, 0 not similar, -1 skipped, NULL taken back
  by TEXT NOT NULL,
  via TEXT NOT NULL,
  at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS tune_label_log_pair ON tune_label_log(pair_id, id);
"#;

/// v7 (ADR-126): a loop for every model Fusion trains: each loop's options (`learn_loops.options`, JSON: `days`,
/// `where`) and the runs looked at by state (a training going on away from here is `training`). A column and an index
/// only.
const V7: &str = r#"
CREATE INDEX IF NOT EXISTS learn_runs_state ON learn_runs(kind, state);
"#;

/// The step that brought the loops' options (a constant: step numbers of threads working at once are settled at
/// merge).
pub const LEARN_OPTIONS_STEP: i64 = 7;

/// v8 (ADR-184): the nights Fusion learned in: when, how each ended, what each model came to. A table only.
const V8: &str = r#"
CREATE TABLE IF NOT EXISTS learn_nights (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  state TEXT NOT NULL,             -- going|done|stopped
  started REAL NOT NULL, ended REAL,
  note TEXT,                       -- why it stopped early
  detail TEXT,                     -- JSON: {wrote: {files, questions, note}, models: [{kind, title, state, text, run}]}
  told INTEGER NOT NULL DEFAULT 0  -- the morning's notification was given (or wasn't needed)
);
"#;

/// The step that brought the nights.
pub const NIGHTS_STEP: i64 = 8;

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
    Step {
        version: 3,
        sql: V3,
        tolerate: false,
    },
    Step {
        version: 4,
        sql: V4,
        tolerate: false,
    },
    Step {
        version: 5,
        sql: V5,
        tolerate: false,
    },
    Step {
        version: 6,
        sql: V6,
        tolerate: false,
    },
    Step {
        version: LEARN_OPTIONS_STEP,
        sql: V7,
        tolerate: false,
    },
    Step {
        version: NIGHTS_STEP,
        sql: V8,
        tolerate: false,
    },
];

/// Columns added later: (version, table, column, declaration).
pub const COLUMNS: &[Column] = &[(LEARN_OPTIONS_STEP, "learn_loops", "options", "TEXT")];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 19] = [
    "tune_pairs",
    "tune_labels",
    "tune_adapters",
    "tune_topic_vectors",
    "same_pairs",
    "same_labels",
    "same_adapters",
    "prefer_prompts",
    "prefer_answers",
    "prefer_picks",
    "topic_runs",
    "topic_run_topics",
    "learn_loops",
    "learn_runs",
    "learn_nights",
    "tune_sets",
    "tune_set_seeds",
    "tune_set_pairs",
    "tune_label_log",
];

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_tune",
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
