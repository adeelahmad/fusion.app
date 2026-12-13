//! flows.db: the runs, every (run, resource, node, shard) item's state, the runs' events, and meta. Its
//! own file in the home (`<home>/flows.db`), in WAL mode, not backed up: it can be rebuilt, and the memo
//! in the catalogue is the durable record of work done.
//!
//! The schema grows by numbered steps (§5's pattern): each step is idempotent DDL and `meta('schema')`
//! is bumped last; a file written by a newer build (a higher number) is left as it is.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const SCHEMA_KEY: &str = "schema";

/// (version, SQL). v6 (ADR-079 part 3): `scores`, a value per (flow, run, resource, node, name), from a node's
/// `score` or the API, with the flow's `shadow_of` and variant group, for comparing and for eval sets.
/// v5 (ADR-079 part 2): `spans` (every try of every step, from ready to its end, for traces and the
/// dashboard), `logs` (structured lines from steps and the engine) and `gauges` (queue depth each minute).
/// v4 (ADR-079): `control`, what flow control remembers (resources that started a flow, the starts a
/// throttle or rate limit counts, a debounce's waiting resource per key), and `bus`, the last events heard (what
/// runs, waits and cancels listened for, and what took each). §7's tables, with three additions: `items.inputs` (what the item was given, kept
/// when it is made, so a retry or a restart runs it on the same values), `items.outputs` (its values,
/// for the nodes after it), and an index of a sharded item's shards.
pub(crate) const STEPS: &[(i64, &str)] = &[
    (
    1,
    "
CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, flow TEXT NOT NULL, flow_version INTEGER NOT NULL,
  definition TEXT NOT NULL, trigger TEXT NOT NULL, scope TEXT, state TEXT NOT NULL, priority INTEGER NOT NULL DEFAULT 0,
  budget TEXT, spent TEXT, counts TEXT, cursor TEXT, created REAL NOT NULL, started REAL, finished REAL,
  updated REAL NOT NULL, error TEXT);
CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  resource_id INTEGER NOT NULL, node TEXT NOT NULL, shard TEXT NOT NULL DEFAULT '', parent_item INTEGER,
  state TEXT NOT NULL, class TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0, crashes INTEGER NOT NULL DEFAULT 0,
  next_at REAL, lease TEXT, lease_until REAL, memo TEXT, failure TEXT, error TEXT, progress REAL, checkpoint TEXT,
  inputs TEXT, outputs TEXT,
  created REAL NOT NULL, updated REAL NOT NULL, UNIQUE (run_id, resource_id, node, shard));
CREATE INDEX IF NOT EXISTS items_ready ON items(state, class, run_id) WHERE state IN ('ready', 'retry', 'blocked');
CREATE INDEX IF NOT EXISTS items_run ON items(run_id, node, state);
CREATE INDEX IF NOT EXISTS items_parent ON items(parent_item) WHERE parent_item IS NOT NULL;
CREATE TABLE IF NOT EXISTS events (run_id TEXT NOT NULL, seq INTEGER NOT NULL, at REAL NOT NULL, data TEXT NOT NULL,
  PRIMARY KEY (run_id, seq));
",
    ),
    (2, ""),
    (3, ""),
    (
        4,
        "
CREATE TABLE IF NOT EXISTS control (flow TEXT NOT NULL, what TEXT NOT NULL, key TEXT NOT NULL, run_id TEXT NOT NULL,
  resource_id INTEGER NOT NULL, at REAL NOT NULL, first REAL, PRIMARY KEY (flow, what, run_id, resource_id));
CREATE INDEX IF NOT EXISTS control_key ON control(flow, what, key, at);
CREATE TABLE IF NOT EXISTS bus (seq INTEGER PRIMARY KEY, at REAL NOT NULL, name TEXT NOT NULL, resources TEXT,
  data TEXT, took TEXT);
CREATE INDEX IF NOT EXISTS bus_name ON bus(name, seq);
",
    ),
    (
        5,
        "
CREATE TABLE IF NOT EXISTS spans (id INTEGER PRIMARY KEY, flow TEXT NOT NULL, run_id TEXT NOT NULL, item INTEGER NOT NULL,
  resource_id INTEGER NOT NULL, node TEXT NOT NULL, step TEXT NOT NULL, attempt INTEGER NOT NULL, queued REAL,
  started REAL, ended REAL NOT NULL, state TEXT NOT NULL, kind TEXT, error TEXT);
CREATE INDEX IF NOT EXISTS spans_run ON spans(run_id, resource_id, id);
CREATE INDEX IF NOT EXISTS spans_ended ON spans(ended);
CREATE TABLE IF NOT EXISTS logs (id INTEGER PRIMARY KEY, at REAL NOT NULL, run_id TEXT, item INTEGER, resource_id INTEGER,
  node TEXT, level TEXT NOT NULL, msg TEXT NOT NULL, fields TEXT);
CREATE INDEX IF NOT EXISTS logs_run ON logs(run_id, resource_id, id);
CREATE TABLE IF NOT EXISTS gauges (at REAL PRIMARY KEY, ready INTEGER NOT NULL, running INTEGER NOT NULL,
  waiting INTEGER NOT NULL, blocked INTEGER NOT NULL, runs INTEGER NOT NULL);
",
    ),
    (
        6,
        "
CREATE TABLE IF NOT EXISTS scores (id INTEGER PRIMARY KEY, at REAL NOT NULL, flow TEXT NOT NULL, run_id TEXT NOT NULL,
  resource_id INTEGER NOT NULL, node TEXT NOT NULL, name TEXT NOT NULL, value REAL NOT NULL, source TEXT NOT NULL,
  note TEXT, shadow_of TEXT, variant TEXT);
CREATE INDEX IF NOT EXISTS scores_flow ON scores(flow, name, at);
CREATE INDEX IF NOT EXISTS scores_resource ON scores(resource_id, name);
",
    ),
];

pub(crate) fn e(err: rusqlite::Error) -> String {
    format!("flows.db: {err}")
}

/// Opens flows.db (made when missing) with its schema up to date.
pub(crate) fn open(path: &Path) -> Result<Connection, String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|err| format!("can't make {}: {err}", dir.display()))?;
    }
    let conn = Connection::open(path).map_err(e)?;
    conn.busy_timeout(Duration::from_secs(10)).map_err(e)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);",
    )
    .map_err(e)?;
    ensure(&conn)?;
    Ok(conn)
}

/// Runs the schema steps this file hasn't had.
pub(crate) fn ensure(conn: &Connection) -> Result<(), String> {
    let have: i64 = meta_get(conn, SCHEMA_KEY)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max = STEPS.iter().map(|(v, _)| *v).max().unwrap_or(0);
    if have > max {
        log::warn!("flows.db is at schema {have}, newer than this build's {max}: left as it is");
        return Ok(());
    }
    for (version, sql) in STEPS.iter().filter(|(v, _)| *v > have) {
        conn.execute_batch(sql).map_err(e)?;
        for (_, table, column, decl) in COLUMNS.iter().filter(|(v, ..)| v == version) {
            add_column(conn, table, column, decl)?;
        }
        meta_set(conn, SCHEMA_KEY, &version.to_string())?;
    }
    Ok(())
}

/// Columns added by a schema step: (version, table, column, declaration). SQLite's `ADD COLUMN` has no
/// `IF NOT EXISTS`, so each is added only when the table doesn't have it (a step run again after a crash
/// before its bump does no harm).
const COLUMNS: &[(i64, &str, &str, &str)] = &[
    // v2: an item replayed from the run view (`Runner::replay`) runs again without the memo, and so do the
    // items after it that it makes (Rivet's "replay from this step").
    (2, "items", "replay", "INTEGER NOT NULL DEFAULT 0"),
    // v3: when an item's last try started (a memo hit's too), so the Workflows page shows how long each step took.
    (3, "items", "started", "REAL"),
    // v5 (ADR-079 part 2): when an item last became ready, kept as its try starts, so a trace shows how long it waited.
    (5, "items", "queued", "REAL"),
];

fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<(), String> {
    let has: bool = conn
        .query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"),
            params![column],
            |r| r.get(0),
        )
        .map_err(e)?;
    if !has {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))
            .map_err(e)?;
    }
    Ok(())
}

pub(crate) fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
        r.get(0)
    })
    .optional()
    .map_err(e)
}

pub(crate) fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_steps_are_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);")
            .unwrap();
        ensure(&conn).unwrap();
        ensure(&conn).unwrap();
        assert_eq!(meta_get(&conn, SCHEMA_KEY).unwrap().as_deref(), Some("6"));
        // a newer build's file is left alone
        meta_set(&conn, SCHEMA_KEY, "9").unwrap();
        ensure(&conn).unwrap();
        assert_eq!(meta_get(&conn, SCHEMA_KEY).unwrap().as_deref(), Some("9"));
        // the step again on a file at 0 (a crash before the bump) does no harm
        meta_set(&conn, SCHEMA_KEY, "0").unwrap();
        ensure(&conn).unwrap();
        let tables: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('runs', 'items', 'events', 'meta')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tables, 4);
        let replay: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('items') WHERE name = 'replay'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(replay, 1);
    }

    #[test]
    fn a_v1_file_gets_the_replay_column() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute_batch(STEPS[0].1).unwrap();
        meta_set(&conn, SCHEMA_KEY, "1").unwrap();
        conn.execute(
            "INSERT INTO runs (id, flow, flow_version, definition, trigger, state, created, updated) \
             VALUES ('r', 'f', 1, '{}', 'manual', 'done', 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO items (run_id, resource_id, node, state, class, created, updated) \
             VALUES ('r', 1, 'n', 'done', 'cpu', 0, 0)",
            [],
        )
        .unwrap();
        ensure(&conn).unwrap();
        let replay: i64 = conn
            .query_row("SELECT replay FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(replay, 0);
        // v3: the items' start times (none for items made before it)
        let started: Option<f64> = conn
            .query_row("SELECT started FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(started, None);
        assert_eq!(meta_get(&conn, SCHEMA_KEY).unwrap().as_deref(), Some("6"));
    }
}
