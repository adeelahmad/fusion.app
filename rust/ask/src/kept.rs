//! Chats as a person keeps them (ADR-220): found again, starred, renamed, deleted, and those brought in from other apps.
//!
//! What makes a chat more than its title (where it came from, its star) is in its first message's `meta`, under
//! `chat`: in the catalogue, so a backup has it, and gone with the chat. `from`: `{app, key, title, url, count,
//! theirs, batch}`, the chat as it was brought.

use std::collections::BTreeMap;

use fusion_catalogue::store::{as_i64, at, int, text};
use pycompat::Py;
use serde_json::{Value, json};

use crate::recordings::Recordings;

fn as_text(v: &Py) -> String {
    match v {
        Py::Str(s) => s.clone(),
        _ => String::new(),
    }
}

fn as_f64(v: &Py) -> f64 {
    match v {
        Py::Float(f) => *f,
        v => as_i64(v).map_or(0.0, |i| i as f64),
    }
}

/// A chat in the list.
#[derive(Debug, Clone, Default)]
pub struct Head {
    pub id: i64,
    pub title: String,
    pub created: f64,
    pub updated: f64,
    pub media_id: Option<i64>,
    pub collection_id: Option<i64>,
    pub questions: i64,
    pub messages: i64,
    pub starred: bool,
    /// Null for Fusion's own.
    pub from: Value,
}

impl Head {
    pub fn app(&self) -> &str {
        self.from["app"].as_str().unwrap_or("fusion")
    }

    /// Whether something was said in it since it was brought.
    pub fn went_on(&self) -> bool {
        self.from["count"]
            .as_i64()
            .is_some_and(|n| self.messages > n)
    }

    pub fn json(&self) -> Value {
        json!({"id": self.id, "title": self.title, "created": self.created, "updated": self.updated,
               "media_id": self.media_id, "collection_id": self.collection_id, "questions": self.questions,
               "starred": self.starred, "source": self.app(), "url": self.from["url"].as_str().unwrap_or_default()})
    }
}

/// Which chats to list.
#[derive(Debug, Clone, Default)]
pub struct Which {
    /// Every one of these words, in the title or a message.
    pub q: String,
    /// An app's name (`chatgpt`), or `fusion` for the chats that began here. Empty: every one.
    pub source: String,
    pub starred: bool,
    /// Only the chats about nothing in particular (not a recording's or a collection's).
    pub own: bool,
    /// Only this one.
    pub id: Option<i64>,
}

/// The part of a text around the first word found in it.
fn around(content: &str, words: &[String]) -> String {
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = flat.to_lowercase();
    let at = words
        .iter()
        .filter_map(|w| low.find(w.as_str()))
        .min()
        .map_or(0, |b| low[..b].chars().count());
    let start = at.saturating_sub(60);
    let part: String = flat.chars().skip(start).take(200).collect();
    format!(
        "{}{part}{}",
        if start > 0 { "…" } else { "" },
        if flat.chars().count() > start + 200 {
            "…"
        } else {
            ""
        }
    )
}

pub(crate) struct Put<'a> {
    pub role: &'a str,
    pub content: &'a str,
    pub meta: Value,
    pub at: f64,
}

fn dumped(meta: &Value) -> Py {
    text(&pycompat::json_dumps(&pycompat::from_json(meta), false).unwrap_or_else(|_| "{}".into()))
}

impl Recordings {
    /// Every chat with a message that fits, the last added to first.
    pub fn chat_heads(&self, w: &Which) -> Result<Vec<Head>, String> {
        let mut cond =
            vec!["EXISTS (SELECT 1 FROM chat_messages x WHERE x.chat_id = c.id)".to_string()];
        let mut args = Vec::new();
        for word in w.q.split_whitespace().take(8) {
            let like = text(&format!(
                "%{}%",
                word.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            ));
            cond.push(
                "(c.title LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM chat_messages x WHERE x.chat_id = c.id \
                 AND x.content LIKE ? ESCAPE '\\'))"
                    .into(),
            );
            args.extend([like.clone(), like]);
        }
        if w.own {
            cond.push("c.media_id IS NULL AND c.collection_id IS NULL".into());
        }
        let rows = self.rows(
            &format!(
                "SELECT c.id, c.title, c.created, c.updated, c.media_id, c.collection_id, \
                 (SELECT COUNT(*) FROM chat_messages x WHERE x.chat_id = c.id) AS n, \
                 (SELECT COUNT(*) FROM chat_messages x WHERE x.chat_id = c.id AND x.role = 'user') AS q, \
                 (SELECT CASE WHEN json_valid(x.meta) THEN json_extract(x.meta, '$.chat') END FROM chat_messages x \
                 WHERE x.chat_id = c.id ORDER BY x.id LIMIT 1) AS more \
                 FROM chats c WHERE {} ORDER BY c.updated DESC, c.id DESC",
                cond.join(" AND ")
            ),
            &args,
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                let more: Value =
                    serde_json::from_str(&as_text(at(r, "more"))).unwrap_or(Value::Null);
                let n = |k: &str| as_i64(at(r, k));
                Head {
                    id: n("id").unwrap_or(0),
                    title: as_text(at(r, "title")),
                    created: as_f64(at(r, "created")),
                    updated: as_f64(at(r, "updated")),
                    media_id: n("media_id"),
                    collection_id: n("collection_id"),
                    questions: n("q").unwrap_or(0),
                    messages: n("n").unwrap_or(0),
                    starred: more["star"] == true,
                    from: more["from"].clone(),
                }
            })
            .filter(|h| w.id.is_none_or(|id| h.id == id))
            .filter(|h| !w.starred || h.starred)
            .filter(|h| w.source.is_empty() || h.app() == w.source)
            .collect())
    }

    /// How many chats there are from each app.
    pub fn chat_sources(&self) -> Result<BTreeMap<String, usize>, String> {
        let mut out = BTreeMap::new();
        for h in self.chat_heads(&Which::default())? {
            *out.entry(h.app().to_string()).or_default() += 1;
        }
        Ok(out)
    }

    /// Where the words are in a chat, when its title isn't it.
    pub fn chat_snippet(&self, chat: i64, q: &str) -> Result<String, String> {
        let words: Vec<String> = q
            .split_whitespace()
            .take(8)
            .map(str::to_lowercase)
            .collect();
        for w in &words {
            let like = format!(
                "%{}%",
                w.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            if let Some(r) = self
                .rows(
                    "SELECT content FROM chat_messages WHERE chat_id = ? AND content LIKE ? ESCAPE '\\' ORDER BY id LIMIT 1",
                    &[int(chat), text(&like)],
                )?
                .first()
            {
                return Ok(around(&as_text(at(r, "content")), &words));
            }
        }
        Ok(String::new())
    }

    /// The first message of a chat, and its meta.
    fn first_of(&self, chat: i64) -> Result<Option<(i64, Value)>, String> {
        Ok(self
            .rows(
                "SELECT id, meta FROM chat_messages WHERE chat_id = ? ORDER BY id LIMIT 1",
                &[int(chat)],
            )?
            .first()
            .and_then(|r| {
                Some((
                    as_i64(at(r, "id"))?,
                    serde_json::from_str(&as_text(at(r, "meta")))
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| json!({})),
                ))
            }))
    }

    /// Stars a chat, or takes its star. False: no such chat.
    pub fn star_chat(&self, chat: i64, on: bool) -> Result<bool, String> {
        let Some((id, mut meta)) = self.first_of(chat)? else {
            return Ok(false);
        };
        if !meta["chat"].is_object() {
            meta["chat"] = json!({});
        }
        meta["chat"]["star"] = json!(on);
        self.write(|db| {
            db.execute(
                "UPDATE chat_messages SET meta = ? WHERE id = ?",
                &[dumped(&meta), int(id)],
            )?;
            Ok(())
        })?;
        Ok(true)
    }

    /// What a chat's first message says of the chat: its star, and where it came from.
    pub(crate) fn about_chat(&self, chat: i64) -> Result<Value, String> {
        Ok(self
            .first_of(chat)?
            .map_or(Value::Null, |(_, meta)| meta["chat"].clone()))
    }

    /// Says it again on the first message there is now, after a question was changed or an earlier version shown. A chat
    /// brought in counts as gone on with here from then on, so bringing it in again leaves it alone.
    pub(crate) fn about_kept(&self, chat: i64, mut about: Value) -> Result<(), String> {
        if about["from"].is_object() {
            about["from"]["count"] = json!(0);
        }
        let Some((id, mut meta)) = self.first_of(chat)? else {
            return Ok(());
        };
        if about.is_object() {
            meta["chat"] = about;
        } else if let Some(m) = meta.as_object_mut() {
            m.remove("chat");
        }
        self.write(|db| {
            db.execute(
                "UPDATE chat_messages SET meta = ? WHERE id = ?",
                &[dumped(&meta), int(id)],
            )?;
            Ok(())
        })
    }

    pub fn rename_chat(&self, chat: i64, title: &str) -> Result<(), String> {
        let title: String = title.trim().chars().take(200).collect();
        self.write(|db| {
            db.execute(
                "UPDATE chats SET title = ? WHERE id = ?",
                &[text(&title), int(chat)],
            )?;
            Ok(())
        })
    }

    pub fn delete_chat(&self, chat: i64) -> Result<(), String> {
        self.write(|db| {
            db.execute("DELETE FROM chat_messages WHERE chat_id = ?", &[int(chat)])?;
            db.execute("DELETE FROM chats WHERE id = ?", &[int(chat)])?;
            Ok(())
        })
    }

    /// Room for a chat to be brought: it's in no list until it has messages.
    pub(crate) fn room_for(&self, title: &str, created: f64) -> Result<i64, String> {
        self.write(|db| {
            Ok(db
                .execute(
                    "INSERT INTO chats(media_id, title, created, updated, collection_id) VALUES (NULL, ?, ?, ?, NULL)",
                    &[text(title), Py::Float(created), Py::Float(created)],
                )?
                .lastrowid)
        })
    }

    /// A brought chat's messages, all at once, in place of any it had.
    pub(crate) fn fill_chat(
        &self,
        chat: i64,
        title: &str,
        updated: f64,
        messages: &[Put],
    ) -> Result<(), String> {
        self.write(|db| {
            db.execute("DELETE FROM chat_messages WHERE chat_id = ?", &[int(chat)])?;
            for m in messages {
                db.execute(
                    "INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (?, ?, ?, ?, ?)",
                    &[
                        int(chat),
                        text(m.role),
                        text(m.content),
                        dumped(&m.meta),
                        Py::Float(m.at),
                    ],
                )?;
            }
            db.execute(
                "UPDATE chats SET title = ?, updated = ? WHERE id = ?",
                &[text(title), Py::Float(updated), int(chat)],
            )?;
            Ok(())
        })
    }

    pub(crate) fn first_words(&self, chat: i64) -> Result<String, String> {
        Ok(self
            .rows(
                "SELECT content FROM chat_messages WHERE chat_id = ? ORDER BY id LIMIT 1",
                &[int(chat)],
            )?
            .first()
            .map(|r| as_text(at(r, "content")))
            .unwrap_or_default())
    }
}
