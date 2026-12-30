//! Asking again without losing the first answer (ADR-210). A question can be changed, or asked again as it was, at any
//! point of its conversation: what was there from that question on is set aside whole, and can be brought back. And an
//! answer can be marked good or not.
//!
//! The conversation in the catalogue always has the version shown and nothing else, so whatever reads conversations
//! (search, exports, what the next question knows of this one) needs to know nothing of this, an older Fusion
//! included. What's set aside is in ask.db: the messages as they were, under the number of the question they start
//! with. A version of a later question goes with the conversation it was in (`packed`), and comes back with it.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::recordings::{Recordings, Said, now};
use crate::service::{Ask, Refused};
use crate::store::{Db, RunRow, e};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS versions (
  id INTEGER PRIMARY KEY AUTOINCREMENT, chat_id INTEGER NOT NULL, n INTEGER NOT NULL, asked REAL NOT NULL,
  messages TEXT NOT NULL, packed INTEGER);
CREATE INDEX IF NOT EXISTS versions_chat ON versions(chat_id);
CREATE TABLE IF NOT EXISTS ratings (
  run_id TEXT PRIMARY KEY, chat_id INTEGER NOT NULL, good INTEGER NOT NULL, note TEXT NOT NULL DEFAULT '', at REAL NOT NULL);
";

/// One set aside: which question it starts with (0 is the first), when that was asked, and its messages.
pub(crate) struct Aside {
    id: i64,
    n: usize,
    asked: f64,
    messages: Vec<Said>,
}

impl Db {
    fn set_aside(&self, chat: i64, n: usize, messages: &[Said]) -> Result<i64, String> {
        let text = serde_json::to_string(messages).map_err(|e| e.to_string())?;
        let mut c = self.c();
        let tx = c.transaction().map_err(e)?;
        tx.execute(
            "INSERT INTO versions(chat_id, n, asked, messages) VALUES (?1, ?2, ?3, ?4)",
            params![chat, n as i64, messages.first().map_or(0.0, |m| m.at), text],
        )
        .map_err(e)?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE versions SET packed = ?1 WHERE chat_id = ?2 AND n > ?3 AND packed IS NULL",
            params![id, chat, n as i64],
        )
        .map_err(e)?;
        tx.commit().map_err(e)?;
        Ok(id)
    }

    /// The ones that start in the conversation as it's shown, oldest first.
    fn asides(&self, chat: i64) -> Result<Vec<Aside>, String> {
        let c = self.c();
        let mut st = c
            .prepare(
                "SELECT id, n, asked, messages FROM versions WHERE chat_id = ?1 AND packed IS NULL ORDER BY n, asked, id",
            )
            .map_err(e)?;
        let rows = st
            .query_map(params![chat], |r| {
                Ok(Aside {
                    id: r.get(0)?,
                    n: usize::try_from(r.get::<_, i64>(1)?).unwrap_or_default(),
                    asked: r.get(2)?,
                    messages: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                })
            })
            .map_err(e)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(e)
    }

    /// Whether a run's answer is in a version that isn't shown. The message number it knows is another's by now.
    pub(crate) fn put_away(&self, chat: i64, run: &str) -> Result<bool, String> {
        self.c()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM versions WHERE chat_id = ?1 AND instr(messages, ?2) > 0)",
                params![chat, run],
                |r| r.get(0),
            )
            .map_err(e)
    }

    /// It's in the conversation again: its row goes, and what was packed with it is reachable again.
    fn brought_back(&self, id: i64) -> Result<(), String> {
        let mut c = self.c();
        let tx = c.transaction().map_err(e)?;
        tx.execute(
            "UPDATE versions SET packed = NULL WHERE packed = ?1",
            params![id],
        )
        .map_err(e)?;
        tx.execute("DELETE FROM versions WHERE id = ?1", params![id])
            .map_err(e)?;
        tx.commit().map_err(e)
    }

    /// A conversation that's new: a number used before by one since deleted starts clean.
    pub(crate) fn forget_versions(&self, chat: i64) -> Result<(), String> {
        let c = self.c();
        for table in ["versions", "ratings"] {
            c.execute(
                &format!("DELETE FROM {table} WHERE chat_id = ?1"),
                params![chat],
            )
            .map_err(e)?;
        }
        Ok(())
    }

    fn rate(
        &self,
        run: &str,
        chat: i64,
        good: Option<bool>,
        note: &str,
        at: f64,
    ) -> Result<(), String> {
        let c = self.c();
        match good {
            None => c.execute("DELETE FROM ratings WHERE run_id = ?1", params![run]),
            Some(g) => c.execute(
                "INSERT INTO ratings(run_id, chat_id, good, note, at) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(run_id) DO UPDATE SET good = ?3, note = ?4, at = ?5",
                params![run, chat, g, note, at],
            ),
        }
        .map(|_| ())
        .map_err(e)
    }

    /// Whether an answer was marked good (None: it wasn't marked).
    pub fn rating(&self, run: &str) -> Result<Option<bool>, String> {
        self.c()
            .query_row(
                "SELECT good FROM ratings WHERE run_id = ?1",
                params![run],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)
    }

    fn ratings(&self, chat: i64) -> Result<Value, String> {
        let c = self.c();
        let mut st = c
            .prepare("SELECT run_id, good, note FROM ratings WHERE chat_id = ?1")
            .map_err(e)?;
        let rows = st
            .query_map(params![chat], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    json!({"good": r.get::<_, bool>(1)?, "note": r.get::<_, String>(2)?}),
                ))
            })
            .map_err(e)?;
        Ok(Value::Object(
            rows.collect::<rusqlite::Result<_>>().map_err(e)?,
        ))
    }
}

/// Where a conversation's `n`th question is among its messages.
fn place(messages: &[Said], n: usize) -> Option<usize> {
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "user")
        .nth(n)
        .map(|(i, _)| i)
}

impl Ask {
    /// Sets the conversation aside from its `n`th question on; gives that question back. Kept first, then taken out: a
    /// stop in between leaves it in both, never in none.
    pub(crate) fn step_back(&self, cat: &Recordings, chat: i64, n: usize) -> Result<Said, Refused> {
        self.quiet(chat)?;
        let all = cat.said(chat)?;
        let from = place(&all, n).ok_or("that question isn't in this chat any more")?;
        self.db.set_aside(chat, n, &all[from..])?;
        cat.replace_said(chat, all[from].id, &[])?;
        Ok(all[from].clone())
    }

    /// The last question of the conversation as it's shown.
    pub(crate) fn last_shown(&self, chat: i64) -> Result<Option<RunRow>, String> {
        for r in self.db.list(Some(chat), 200)? {
            if !self.db.put_away(chat, &r.id)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Nothing is being answered in this conversation.
    fn quiet(&self, chat: i64) -> Result<(), Refused> {
        let busy = self
            .db
            .list(Some(chat), 20)?
            .iter()
            .any(|r| r.status == "running");
        if busy {
            return Err("a question is still being answered here: wait for it, or stop it".into());
        }
        Ok(())
    }

    /// A conversation's versions and marks: `{versions: [{n, shown, of: [id or null for the one shown]}], ratings}`,
    /// each question's in the order they were asked.
    pub fn versions(&self, chat: i64) -> Result<Value, Refused> {
        let cat = self.recordings()?;
        let asides = self.db.asides(chat)?;
        let mut out: Vec<Value> = Vec::new();
        if !asides.is_empty() {
            let all = cat.said(chat)?;
            let mut ns: Vec<usize> = asides.iter().map(|a| a.n).collect();
            ns.dedup();
            for n in ns {
                let Some(at) = place(&all, n) else { continue };
                let mut of: Vec<(f64, Option<i64>)> = asides
                    .iter()
                    .filter(|a| a.n == n)
                    .map(|a| (a.asked, Some(a.id)))
                    .collect();
                of.push((all[at].at, None));
                of.sort_by(|a, b| a.0.total_cmp(&b.0));
                out.push(
                    json!({"n": n, "shown": of.iter().position(|(_, id)| id.is_none()),
                                "of": of.iter().map(|(_, id)| id).collect::<Vec<_>>()}),
                );
            }
        }
        Ok(json!({"versions": out, "ratings": self.db.ratings(chat)?}))
    }

    /// Shows a version that was set aside; the one shown until now is set aside in its place.
    pub fn show_version(&self, chat: i64, id: i64) -> Result<Value, Refused> {
        self.quiet(chat)?;
        let cat = self.recordings()?;
        let about = cat.about_chat(chat)?;
        let back = self
            .db
            .asides(chat)?
            .into_iter()
            .find(|a| a.id == id)
            .ok_or("that version isn't there any more")?;
        let all = cat.said(chat)?;
        let from = place(&all, back.n).ok_or("that question isn't in this chat any more")?;
        self.db.set_aside(chat, back.n, &all[from..])?;
        for (run, message) in cat.replace_said(chat, all[from].id, &back.messages)? {
            // (a question that can go on writes its answer where it is now)
            if let Some(mut row) = self.db.get(&run)? {
                row.message_id = Some(message);
                self.db.update(&row)?;
            }
        }
        cat.about_kept(chat, about)?;
        self.db.brought_back(id)?;
        self.versions(chat)
    }

    /// Marks an answer good or not (`good: null` takes the mark off), with a word on why if there is one.
    pub fn rate(&self, run: &str, body: &Value) -> Result<Value, Refused> {
        let row = self.db.get(run)?.ok_or("no such question")?;
        let good = match &body["good"] {
            Value::Null => None,
            Value::Bool(b) => Some(*b),
            _ => return Err("good: true, false, or null to take the mark off".into()),
        };
        let note: String = body["note"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(1000)
            .collect();
        self.db.rate(run, row.chat_id, good, &note, now())?;
        Ok(json!({"run": run, "good": good, "note": note}))
    }
}
