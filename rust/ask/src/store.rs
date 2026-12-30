//! ask.db: each run (its question, choices, state, answer), its events in order (so a page that comes
//! back, or a second one, sees everything from the start or from the last event it had), and the
//! checkpoint it resumes from; and each conversation's own settings (its model, sources, depth, budgets).

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

pub struct Db {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Default)]
pub struct RunRow {
    pub id: String,
    pub chat_id: i64,
    pub question: String,
    pub options: Value,
    pub status: String,
    pub created: f64,
    pub updated: f64,
    pub finished: Option<f64>,
    pub result: Value,
    pub error: String,
    pub attempt: i64,
    pub message_id: Option<i64>,
}

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS runs (
  id TEXT PRIMARY KEY, chat_id INTEGER, question TEXT NOT NULL, options TEXT NOT NULL, status TEXT NOT NULL,
  created REAL NOT NULL, updated REAL NOT NULL, finished REAL, result TEXT, error TEXT, attempt INTEGER DEFAULT 1,
  message_id INTEGER);
CREATE INDEX IF NOT EXISTS runs_chat ON runs(chat_id);
CREATE TABLE IF NOT EXISTS events (
  run_id TEXT NOT NULL, seq INTEGER NOT NULL, at REAL NOT NULL, data TEXT NOT NULL, PRIMARY KEY (run_id, seq));
CREATE TABLE IF NOT EXISTS checkpoints (run_id TEXT PRIMARY KEY, state TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS chat_settings (chat_id INTEGER PRIMARY KEY, settings TEXT NOT NULL, updated REAL NOT NULL);
CREATE TABLE IF NOT EXISTS changes (
  id INTEGER PRIMARY KEY, chat_id INTEGER NOT NULL, run_id TEXT NOT NULL, at REAL NOT NULL, tool TEXT NOT NULL,
  label TEXT NOT NULL, detail TEXT NOT NULL, undo TEXT NOT NULL, undone REAL);
CREATE INDEX IF NOT EXISTS changes_chat ON changes(chat_id);
";

pub(crate) fn e(err: rusqlite::Error) -> String {
    format!("ask.db: {err}")
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RunRow> {
    let json = |s: Option<String>| {
        s.and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
    };
    Ok(RunRow {
        id: r.get(0)?,
        chat_id: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
        question: r.get(2)?,
        options: json(r.get(3)?),
        status: r.get(4)?,
        created: r.get(5)?,
        updated: r.get(6)?,
        finished: r.get(7)?,
        result: json(r.get(8)?),
        error: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
        attempt: r.get::<_, Option<i64>>(10)?.unwrap_or(1),
        message_id: r.get(11)?,
    })
}

/// Something a conversation's AI changed in the archive (a line, a name, a merge), with the way back.
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub id: i64,
    pub chat_id: i64,
    pub run_id: String,
    pub at: f64,
    pub tool: String,
    pub label: String,
    pub detail: String,
    /// The steps that put it back (`fixing::put_back`).
    pub undo: Vec<Value>,
    pub undone: Option<f64>,
}

const COLS: &str = "id, chat_id, question, options, status, created, updated, finished, result, error, attempt, message_id";

impl Db {
    pub fn open(path: &Path) -> Result<Db, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|err| format!("can't make {}: {err}", dir.display()))?;
        }
        let conn = fusion_db::open(path).map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(e)?;
        conn.execute_batch(SCHEMA).map_err(e)?;
        conn.execute_batch(crate::versions::SCHEMA).map_err(e)?;
        Ok(Db {
            conn: Mutex::new(conn),
        })
    }

    pub(crate) fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs that were going when pytts stopped: interrupted now (they can be continued).
    pub fn interrupted(&self, now: f64) -> Result<usize, String> {
        self.c()
            .execute(
                "UPDATE runs SET status = 'interrupted', error = 'Fusion stopped while this was running: Continue goes on from the last step', updated = ?1 WHERE status = 'running'",
                params![now],
            )
            .map_err(e)
    }

    pub fn insert(&self, r: &RunRow) -> Result<(), String> {
        self.c()
            .execute(
                &format!("INSERT INTO runs({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"),
                params![
                    r.id, r.chat_id, r.question, r.options.to_string(), r.status, r.created, r.updated, r.finished,
                    r.result.to_string(), r.error, r.attempt, r.message_id
                ],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn update(&self, r: &RunRow) -> Result<(), String> {
        self.c()
            .execute(
                "UPDATE runs SET chat_id = ?2, options = ?3, status = ?4, updated = ?5, finished = ?6, result = ?7, error = ?8, \
                 attempt = ?9, message_id = ?10 WHERE id = ?1",
                params![
                    r.id, r.chat_id, r.options.to_string(), r.status, r.updated, r.finished, r.result.to_string(), r.error,
                    r.attempt, r.message_id
                ],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn get(&self, id: &str) -> Result<Option<RunRow>, String> {
        self.c()
            .query_row(
                &format!("SELECT {COLS} FROM runs WHERE id = ?1"),
                params![id],
                row,
            )
            .optional()
            .map_err(e)
    }

    pub fn list(&self, chat_id: Option<i64>, limit: usize) -> Result<Vec<RunRow>, String> {
        let c = self.c();
        let (sql, args): (String, Vec<i64>) = match chat_id {
            Some(ch) => (
                format!(
                    "SELECT {COLS} FROM runs WHERE chat_id = ?1 ORDER BY created DESC LIMIT ?2"
                ),
                vec![ch, limit as i64],
            ),
            None => (
                format!("SELECT {COLS} FROM runs ORDER BY created DESC LIMIT ?1"),
                vec![limit as i64],
            ),
        };
        let mut st = c.prepare(&sql).map_err(e)?;
        let rows = st
            .query_map(rusqlite::params_from_iter(args.iter()), row)
            .map_err(e)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e)
    }

    pub fn add_event(&self, run: &str, seq: u64, at: f64, data: &Value) -> Result<(), String> {
        self.c()
            .execute(
                "INSERT OR REPLACE INTO events(run_id, seq, at, data) VALUES (?1, ?2, ?3, ?4)",
                params![run, seq as i64, at, data.to_string()],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn events_after(&self, run: &str, after: u64) -> Result<Vec<(u64, Value)>, String> {
        let c = self.c();
        let mut st = c
            .prepare("SELECT seq, data FROM events WHERE run_id = ?1 AND seq > ?2 ORDER BY seq")
            .map_err(e)?;
        let rows = st
            .query_map(params![run, after as i64], |r| {
                let seq: i64 = r.get(0)?;
                let data: String = r.get(1)?;
                Ok((
                    seq as u64,
                    serde_json::from_str(&data).unwrap_or(Value::Null),
                ))
            })
            .map_err(e)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e)
    }

    pub fn last_seq(&self, run: &str) -> Result<u64, String> {
        self.c()
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM events WHERE run_id = ?1",
                params![run],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u64)
            .map_err(e)
    }

    pub fn add_change(&self, c: &Change) -> Result<i64, String> {
        let conn = self.c();
        conn.execute(
            "INSERT INTO changes(chat_id, run_id, at, tool, label, detail, undo) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![c.chat_id, c.run_id, c.at, c.tool, c.label, c.detail, Value::Array(c.undo.clone()).to_string()],
        )
        .map_err(e)?;
        Ok(conn.last_insert_rowid())
    }

    /// What a conversation changed, oldest first.
    pub fn changes(&self, chat_id: i64) -> Result<Vec<Change>, String> {
        let c = self.c();
        let mut st = c
            .prepare("SELECT id, chat_id, run_id, at, tool, label, detail, undo, undone FROM changes WHERE chat_id = ?1 ORDER BY id")
            .map_err(e)?;
        let rows = st
            .query_map(params![chat_id], |r| {
                Ok(Change {
                    id: r.get(0)?,
                    chat_id: r.get(1)?,
                    run_id: r.get(2)?,
                    at: r.get(3)?,
                    tool: r.get(4)?,
                    label: r.get(5)?,
                    detail: r.get(6)?,
                    undo: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                    undone: r.get(8)?,
                })
            })
            .map_err(e)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e)
    }

    /// Everything kept about a chat that's gone.
    pub fn forget_chat(&self, chat_id: i64) -> Result<(), String> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        for sql in [
            "DELETE FROM events WHERE run_id IN (SELECT id FROM runs WHERE chat_id = ?1)",
            "DELETE FROM checkpoints WHERE run_id IN (SELECT id FROM runs WHERE chat_id = ?1)",
            "DELETE FROM runs WHERE chat_id = ?1",
            "DELETE FROM chat_settings WHERE chat_id = ?1",
            "DELETE FROM changes WHERE chat_id = ?1",
            "DELETE FROM versions WHERE chat_id = ?1",
            "DELETE FROM ratings WHERE chat_id = ?1",
        ] {
            t.execute(sql, params![chat_id]).map_err(e)?;
        }
        t.commit().map_err(e)
    }

    /// Whether a chat has a question being answered.
    pub fn answering(&self, chat_id: i64) -> Result<bool, String> {
        self.c()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE chat_id = ?1 AND status = 'running')",
                params![chat_id],
                |r| r.get(0),
            )
            .map_err(e)
    }

    pub fn change_undone(&self, id: i64, at: f64) -> Result<(), String> {
        self.c()
            .execute(
                "UPDATE changes SET undone = ?2 WHERE id = ?1",
                params![id, at],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn save_checkpoint(&self, run: &str, state: &Value, at: f64) -> Result<(), String> {
        self.c()
            .execute(
                "INSERT OR REPLACE INTO checkpoints(run_id, state, at) VALUES (?1, ?2, ?3)",
                params![run, state.to_string(), at],
            )
            .map(|_| ())
            .map_err(e)
    }

    /// A conversation's own settings, as saved (None: it has none, the defaults apply).
    pub fn chat_settings(&self, chat_id: i64) -> Result<Option<Value>, String> {
        self.c()
            .query_row(
                "SELECT settings FROM chat_settings WHERE chat_id = ?1",
                params![chat_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|s| s.and_then(|t| serde_json::from_str(&t).ok()))
            .map_err(e)
    }

    pub fn save_chat_settings(
        &self,
        chat_id: i64,
        settings: &Value,
        at: f64,
    ) -> Result<(), String> {
        self.c()
            .execute(
                "INSERT OR REPLACE INTO chat_settings(chat_id, settings, updated) VALUES (?1, ?2, ?3)",
                params![chat_id, settings.to_string(), at],
            )
            .map(|_| ())
            .map_err(e)
    }

    pub fn checkpoint(&self, run: &str) -> Result<Option<Value>, String> {
        self.c()
            .query_row(
                "SELECT state FROM checkpoints WHERE run_id = ?1",
                params![run],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|s| s.and_then(|t| serde_json::from_str(&t).ok()))
            .map_err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_events_and_checkpoints_keep() {
        let dir = std::env::temp_dir().join(format!(
            "fusion-ask-db-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        let db = Db::open(&dir.join("ask.db")).unwrap();
        let mut r = RunRow {
            id: "r1".into(),
            question: "q".into(),
            options: serde_json::json!({"depth": "deep"}),
            status: "running".into(),
            created: 1.0,
            updated: 1.0,
            ..RunRow::default()
        };
        db.insert(&r).unwrap();
        db.add_event("r1", 1, 1.0, &serde_json::json!({"type": "tool"}))
            .unwrap();
        db.add_event("r1", 2, 1.5, &serde_json::json!({"type": "result"}))
            .unwrap();
        assert_eq!(db.events_after("r1", 1).unwrap().len(), 1);
        assert_eq!(db.last_seq("r1").unwrap(), 2);
        db.save_checkpoint("r1", &serde_json::json!({"calls": 3}), 2.0)
            .unwrap();
        assert_eq!(db.checkpoint("r1").unwrap().unwrap()["calls"], 3);
        assert_eq!(db.interrupted(3.0).unwrap(), 1);
        r = db.get("r1").unwrap().unwrap();
        assert_eq!(
            (r.status.as_str(), r.options["depth"].as_str()),
            ("interrupted", Some("deep"))
        );
        r.status = "done".into();
        r.message_id = Some(7);
        db.update(&r).unwrap();
        assert_eq!(db.list(None, 5).unwrap()[0].message_id, Some(7));
        assert_eq!(db.chat_settings(4).unwrap(), None);
        db.save_chat_settings(4, &serde_json::json!({"depth": "deep"}), 3.0)
            .unwrap();
        db.save_chat_settings(4, &serde_json::json!({"depth": "quick", "web": true}), 4.0)
            .unwrap();
        assert_eq!(
            db.chat_settings(4).unwrap(),
            Some(serde_json::json!({"depth": "quick", "web": true}))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
