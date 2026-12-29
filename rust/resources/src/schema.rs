//! The `fusion_resources` catalogue extension (ADR-025; research/fusion-plan-2026-12-02.md §3): its steps v1 to v8,
//! column for column as the plan writes them. Made by [`ensure`] the first time a writer needs it, never as the
//! catalogue opens; readers use [`here`], which creates nothing.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step};
use fusion_config::Result;
use pycompat::Py;

/// The meta key holding the extension's version.
pub const KEY: &str = "fusion_resources_schema";
/// `'off'` when SQLite has no FTS5 (v3 couldn't be made): text search falls back to LIKE.
pub const FTS_KEY: &str = "fusion_resources_fts";

/// v1: resources, their facts, derivatives, the memo, and the view of every resource (recordings without a link
/// included).
const V1: &str = r#"
CREATE TABLE IF NOT EXISTS resources (
  id INTEGER PRIMARY KEY AUTOINCREMENT,   -- never reused: plugin outputs and logs refer to ids
  uid TEXT NOT NULL UNIQUE,               -- 16 random hex: its name outside the catalogue
  kind TEXT NOT NULL,                     -- audio|video|image|sequence|document|email|mailbox|webpage|archive|other
  origin TEXT NOT NULL DEFAULT 'found',   -- found|part|imported|made
  media_id INTEGER UNIQUE REFERENCES media(id) ON DELETE CASCADE,  -- the recording (NULL otherwise)
  parent_id INTEGER REFERENCES resources(id) ON DELETE CASCADE,    -- mbox -> message -> attachment
  part TEXT,                              -- 'msg:<n>@<offset>+<len>' | 'att:<n>' | 'page:<n>'
  path TEXT,                              -- own file; NULL when media-backed (media.path is the truth) or a part
  url TEXT, name TEXT, ext TEXT, mime TEXT, size INTEGER, mtime_ns INTEGER,
  digest TEXT,                            -- sha256 (files up to 256 MiB, and parts)
  content_key TEXT,                       -- size + first/last 64 KiB (fusion_nodes::replicate::content_key)
  title TEXT, description TEXT, author TEXT, language TEXT,  -- canonical facts, best source wins
  dated REAL, lat REAL, lon REAL, width INTEGER, height INTEGER, duration REAL,
  pages INTEGER, items INTEGER,           -- items: messages in a mailbox, frames in a sequence
  state TEXT NOT NULL DEFAULT 'ok',       -- ok|gone|empty|icloud|permission|unreadable (triage Reason ids)
  error TEXT, watch_path TEXT, first_seen REAL NOT NULL, updated REAL NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS resources_path ON resources(path) WHERE path IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS resources_part ON resources(parent_id, part) WHERE parent_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS resources_kind ON resources(kind, dated);
CREATE INDEX IF NOT EXISTS resources_parent ON resources(parent_id);
CREATE INDEX IF NOT EXISTS resources_digest ON resources(digest);
CREATE INDEX IF NOT EXISTS resources_content ON resources(content_key);

-- one row per source and producer, not per key: about 3-5 rows per photo instead of 50 at 82 TB
CREATE TABLE IF NOT EXISTS resource_facts (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  source TEXT NOT NULL,      -- user > embedded > sidecar > fs > derived > model (precedence)
  producer TEXT NOT NULL,    -- 'scan' | 'image.meta@1' | 'plugin:takeout/import@2' | 'user'
  data TEXT NOT NULL,        -- JSON: canonical keys plus raw namespaces (exif, xmp, iptc, id3, pdf, og, jsonld, email)
  confidence REAL, at REAL NOT NULL,
  PRIMARY KEY (resource_id, source, producer));

CREATE TABLE IF NOT EXISTS derivatives (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,        -- keyframe|frame|thumb|page_image|scenes|ocr|caption|detections|faces|body|attachment|proxy
  key TEXT NOT NULL DEFAULT '',  -- 't=000123.456' | 'page=3' | 'shard=000000-000255'
  producer TEXT NOT NULL,    -- 'video.keyframes@2'
  t0 REAL, t1 REAL, page INTEGER, box TEXT,  -- box: JSON [x,y,w,h] in 0..1
  mime TEXT, file TEXT,      -- relative to the derived store (NULL when inline)
  size INTEGER, digest TEXT, data TEXT,      -- data: inline JSON or text (OCR blocks, detections)
  parent_id INTEGER REFERENCES derivatives(id) ON DELETE CASCADE,  -- the OCR of frame 17 points at frame 17
  memo TEXT, created REAL NOT NULL,
  UNIQUE (resource_id, kind, key, producer));
CREATE INDEX IF NOT EXISTS derivatives_resource ON derivatives(resource_id, kind, t0);
CREATE INDEX IF NOT EXISTS derivatives_parent ON derivatives(parent_id);
CREATE INDEX IF NOT EXISTS derivatives_memo ON derivatives(memo);

-- idempotency, content-addressed: the same bytes and params never run twice, even under another path
CREATE TABLE IF NOT EXISTS flow_memo (
  key TEXT PRIMARY KEY,      -- sha256(step | version | canonical params | input digests | shard)
  step TEXT NOT NULL, version INTEGER NOT NULL, inputs TEXT NOT NULL, shard TEXT NOT NULL DEFAULT '',
  outputs TEXT NOT NULL,     -- JSON: port -> value or refs ({"derivatives":[...]}, facts, small scalars)
  at REAL NOT NULL);

DROP VIEW IF EXISTS resources_all;
CREATE VIEW resources_all AS
SELECT r.id AS resource_id, r.uid, r.kind, r.origin, r.media_id, r.parent_id,
       COALESCE(m.path, r.path) AS path, COALESCE(m.name, r.name) AS name, COALESCE(m.ext, r.ext) AS ext,
       COALESCE(m.size, r.size) AS size, COALESCE(m.content_key, r.content_key) AS content_key,
       COALESCE(m.title, r.title) AS title, COALESCE(m.dated, r.dated) AS dated, r.state, r.first_seen
FROM resources r LEFT JOIN media m ON m.id = r.media_id
UNION ALL
SELECT NULL, NULL, CASE WHEN m.has_video = 1 THEN 'video' ELSE 'audio' END, 'found', m.id, NULL,
       m.path, m.name, m.ext, m.size, m.content_key, m.title, m.dated, 'ok', m.first_seen
FROM media m WHERE NOT EXISTS (SELECT 1 FROM resources r WHERE r.media_id = m.id);
"#;

/// v2: text found in resources (OCR, captions, pages, cells, bodies, subjects, labels).
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS resource_text (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  derivative_id INTEGER REFERENCES derivatives(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,        -- ocr|caption|page|cell|body|subject|label
  t0 REAL, page INTEGER, lang TEXT, text TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS resource_text_resource ON resource_text(resource_id, kind);
"#;

/// v3: the full-text index over that text (tolerated: without FTS5, `meta(FTS_KEY)='off'`).
const V3: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS resource_fts USING fts5(
  text, content='resource_text', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS resource_text_ai AFTER INSERT ON resource_text BEGIN
  INSERT INTO resource_fts(rowid, text) VALUES (new.id, new.text); END;
CREATE TRIGGER IF NOT EXISTS resource_text_ad AFTER DELETE ON resource_text BEGIN
  INSERT INTO resource_fts(resource_fts, rowid, text) VALUES ('delete', old.id, old.text); END;
CREATE TRIGGER IF NOT EXISTS resource_text_au AFTER UPDATE OF text ON resource_text BEGIN
  INSERT INTO resource_fts(resource_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO resource_fts(rowid, text) VALUES (new.id, new.text); END;
"#;

/// v4: collections' members that aren't recordings, and Make's provenance.
const V4: &str = r#"
CREATE TABLE IF NOT EXISTS collection_resources (    -- non-recording members only
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  how TEXT NOT NULL,         -- added|excluded|flow:<id>
  at REAL, PRIMARY KEY (collection_id, resource_id));
CREATE INDEX IF NOT EXISTS collection_resources_resource ON collection_resources(resource_id);

CREATE TABLE IF NOT EXISTS generations (             -- Make: one row per made resource
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,  -- origin='made'
  run_id TEXT, node TEXT, step TEXT NOT NULL,        -- 'make.image@1'
  executor TEXT NOT NULL,    -- builtin:kokoro | comfyui:<server> | llm:<endpoint>/<model> | plugin:<id>/<node>
  model TEXT, prompt TEXT, params TEXT, inputs TEXT, -- inputs: JSON refs (resources, derivatives, lines)
  seed INTEGER, cost REAL,
  consent TEXT,              -- a real person's voice or face: which consent it relied on
  created REAL NOT NULL);
CREATE INDEX IF NOT EXISTS generations_resource ON generations(resource_id);
"#;

/// v5: the graph's evidence from resources (graph_build's tidy deletes entities without evidence).
const V5: &str = r#"
CREATE TABLE IF NOT EXISTS kg_resource_evidence (
  id INTEGER PRIMARY KEY,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  text_id INTEGER REFERENCES resource_text(id) ON DELETE CASCADE,
  entity_key TEXT, entity_type TEXT,  -- by key, not FK: survives an older build's tidy and is re-ensured
  relation TEXT,                      -- 'srckey|type|dstkey'
  a INTEGER, b INTEGER, t0 REAL, page INTEGER, quote TEXT, origin TEXT NOT NULL, how TEXT, created REAL);
CREATE INDEX IF NOT EXISTS kg_resource_evidence_entity ON kg_resource_evidence(entity_key);
CREATE INDEX IF NOT EXISTS kg_resource_evidence_resource ON kg_resource_evidence(resource_id);
"#;

/// v6: the flow engine's commit ledger (ADR-035): one row per item whose outputs a commit wrote, in the same
/// transaction, so a commit the engine makes again after the app stopped between the catalogue's transaction and
/// flows.db's writes nothing twice, and the engine finds the values of items it left running. Kept 30 days.
const V6: &str = r#"
CREATE TABLE IF NOT EXISTS flow_commits (
  run TEXT NOT NULL,                 -- the flow run's id
  item INTEGER NOT NULL,             -- the item's id in flows.db
  node TEXT NOT NULL,
  resource_id INTEGER,               -- (no reference: the ledger outlives a forgotten resource)
  vals TEXT,                         -- JSON {port: value} the step put out; NULL for a memo hit
  memo TEXT,
  children TEXT NOT NULL,            -- JSON [ids of the child resources it catalogued]
  at REAL NOT NULL,
  PRIMARY KEY (run, item)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS flow_commits_at ON flow_commits(at);
"#;

/// v7: people a resource is about (ADR-122): a person (a `voices` row, the one person record) the user assigned to a
/// document or an email, so the person's page lists it under Resources. `relation` is `about` for now; more names may
/// come, each an ADR's.
const V7: &str = r#"
CREATE TABLE IF NOT EXISTS resource_people (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE,
  relation TEXT NOT NULL DEFAULT 'about',
  by TEXT NOT NULL DEFAULT 'you',    -- you | step:<kind>
  at REAL,
  PRIMARY KEY (resource_id, voice_id, relation));
CREATE INDEX IF NOT EXISTS resource_people_voice ON resource_people(voice_id);
"#;

/// v8 (ADR-121): every resource's language as a BCP-47 tag (the `language` column v1 made, now always a tag) and the
/// languages it has been translated into (`translations`, a JSON list of tags, added below); a lookup by language.
const V8: &str = r#"
CREATE INDEX IF NOT EXISTS resources_language ON resources(language);
"#;

/// v9 (ADR-177): highlights on a PDF, kept beside it, and the comments on them. AUTOINCREMENT: a note holds a highlight's
/// number, so it's never used again.
const V9: &str = r#"
CREATE TABLE IF NOT EXISTS resource_highlights (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,        -- text | area
  page INTEGER NOT NULL,     -- from 1
  rects TEXT NOT NULL,       -- JSON [[x0, y0, x1, y1], ...] in the page's own user space (PDF points)
  quote TEXT,                -- the words (text)
  color TEXT NOT NULL,       -- yellow | green | blue | pink | purple
  created REAL NOT NULL, updated REAL);
CREATE INDEX IF NOT EXISTS resource_highlights_resource ON resource_highlights(resource_id, page);
CREATE TABLE IF NOT EXISTS resource_comments (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  highlight_id INTEGER NOT NULL REFERENCES resource_highlights(id) ON DELETE CASCADE,
  text_id INTEGER,           -- its piece of resource_text (kind 'comment'), so search finds it
  text TEXT NOT NULL,
  created REAL NOT NULL, updated REAL);
CREATE INDEX IF NOT EXISTS resource_comments_highlight ON resource_comments(highlight_id);
"#;

/// The step that brought languages (a constant: the step numbers of threads working at once are settled at merge).
pub const LANGUAGE_STEP: i64 = 8;

/// The step that brought highlights on PDFs.
pub const HIGHLIGHTS_STEP: i64 = 9;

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
        tolerate: true,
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
        version: 7,
        sql: V7,
        tolerate: false,
    },
    Step {
        version: LANGUAGE_STEP,
        sql: V8,
        tolerate: false,
    },
    Step {
        version: HIGHLIGHTS_STEP,
        sql: V9,
        tolerate: false,
    },
];

/// Columns added to these tables later: (version, table, column, declaration).
pub const COLUMNS: &[Column] = &[(LANGUAGE_STEP, "resources", "translations", "TEXT")];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

/// The tables and views the extension makes, in the order its steps make them (SQLite adds `sqlite_sequence` for
/// the AUTOINCREMENT ids, and resource_fts's own shadow tables).
pub const OBJECTS: [&str; 14] = [
    "resources",
    "resource_facts",
    "derivatives",
    "flow_memo",
    "resources_all",
    "resource_text",
    "resource_fts",
    "collection_resources",
    "generations",
    "kg_resource_evidence",
    "flow_commits",
    "resource_people",
    "resource_highlights",
    "resource_comments",
];

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_resources",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The catalogue brought up to the newest step (writers call this before they write): its version. A v3 that SQLite can't make
/// (no FTS5) is noted as `meta(FTS_KEY)='off'` and said once in the log.
pub fn ensure(st: &Store) -> Result<i64> {
    let done = SCHEMA.ensure(st)?;
    if let Some((_, why)) = done.skipped.iter().find(|(v, _)| *v == 3) {
        st.with(|db| {
            db.execute(
                "INSERT INTO meta(key, value) VALUES (?, 'off') ON CONFLICT(key) DO UPDATE SET value = 'off'",
                &[Py::Str(FTS_KEY.into())],
            )?;
            db.commit()
        })?;
        fusion_reads::logs::warning(&format!(
            "resources: no full-text index for their text ({why}): text search looks for the words as they are"
        ));
    }
    Ok(done.version)
}

/// What a reader may use: the extension's version (0: not there) and whether its full-text index is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Here {
    pub version: i64,
    pub fts: bool,
}

impl Here {
    pub fn present(&self) -> bool {
        self.version > 0
    }

    /// The tables of step `v` are there.
    pub fn has(&self, v: i64) -> bool {
        self.version >= v
    }
}

/// [`Here`], read in one query; creates nothing.
pub fn here(st: &Store) -> Result<Here> {
    st.with(|db| {
        let row = db.first(
            "SELECT (SELECT value FROM meta WHERE key = ?), (SELECT value FROM meta WHERE key = ?), \
             EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'resource_fts')",
            &[Py::Str(KEY.into()), Py::Str(FTS_KEY.into())],
        )?;
        let values = row.map(|r| r.values).unwrap_or_default();
        let version = match values.first() {
            None | Some(Py::None) => 0,
            Some(Py::Str(t)) => t.trim().parse::<i64>().unwrap_or(i64::MAX),
            Some(v) => fusion_catalogue::store::as_i64(v).unwrap_or(i64::MAX),
        };
        let off = values.get(1) == Some(&Py::Str("off".into()));
        let made = values
            .get(2)
            .and_then(fusion_catalogue::store::as_i64)
            .unwrap_or(0)
            == 1;
        Ok(Here {
            version,
            fts: version >= 3 && made && !off,
        })
    })
}

/// Whether the extension is in this catalogue (remembered once it is).
pub fn present(st: &Store) -> Result<bool> {
    SCHEMA.present(st)
}
