//! Earlier conversations as a source (off unless a conversation allows it): Ask's, and the recordings' and
//! collections' chats, all kept in the catalogue's chats. Found by their words (newest first) or as the most
//! recent ones; read one at a time; cited as [C<n>]. The conversation being had is left out, and a
//! collection's or a recording's conversation sees only that collection's or that recording's.

use std::sync::Arc;

use fusion_catalogue::store::{at, int, text};
use pycompat::{Dict, Py};

use crate::recordings::{Recordings, now};

#[derive(Clone)]
pub struct Conversations {
    pub rec: Arc<Recordings>,
    /// This conversation (not a source for itself).
    pub exclude: Option<i64>,
    /// A collection's conversation: only that collection's.
    pub collection: Option<i64>,
    /// A recording's conversation: only that recording's.
    pub media: Option<i64>,
}

/// An earlier conversation, and the parts of it that matched.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conv {
    pub id: i64,
    pub title: String,
    /// "Ask", "the recording #12 ...", "the collection Budgets".
    pub about: String,
    pub media_id: Option<i64>,
    pub collection_id: Option<i64>,
    pub updated: f64,
    pub messages: i64,
    pub parts: Vec<(String, String)>,
}

fn s(d: &Dict, k: &str) -> String {
    match at(d, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

fn n(d: &Dict, k: &str) -> Option<i64> {
    fusion_catalogue::store::as_i64(at(d, k))
}

fn day(t: f64) -> String {
    if t > 0.0 {
        pycompat::datetime::local_strftime("%Y-%m-%d", t)
    } else {
        "date unknown".into()
    }
}

/// A LIKE pattern for a word (its % and _ taken as they are).
fn like(w: &str) -> String {
    format!(
        "%{}%",
        w.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

/// Up to `width` characters of `t` around the first of the words in it (case set aside), else its start.
fn around(t: &str, words: &[String], width: usize) -> String {
    let chars: Vec<char> = t.chars().collect();
    let low: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let at_ = words.iter().find_map(|w| {
        let w: Vec<char> = w
            .chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect();
        (!w.is_empty() && w.len() <= low.len())
            .then(|| low.windows(w.len()).position(|x| x == w.as_slice()))
            .flatten()
    });
    let start = at_.map_or(0, |i| i.saturating_sub(width / 3));
    let end = (start + width).min(chars.len());
    let mut out: String = chars[start..end].iter().collect();
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}{out}{}",
        if start > 0 { "…" } else { "" },
        if end < chars.len() { "…" } else { "" }
    )
}

impl Conversations {
    fn head_sql(&self) -> &'static str {
        "SELECT c.id, c.title, c.media_id, c.collection_id, c.updated, m.name AS media_name, m.title AS media_title, \
         col.name AS collection_name, (SELECT COUNT(*) FROM chat_messages x WHERE x.chat_id = c.id) AS n FROM chats c \
         LEFT JOIN media m ON m.id = c.media_id LEFT JOIN collections col ON col.id = c.collection_id"
    }

    fn conv(r: &Dict) -> Conv {
        let media_id = n(r, "media_id");
        let collection_id = n(r, "collection_id");
        let about = match (media_id, collection_id) {
            (Some(m), _) => {
                let t = s(r, "media_title");
                format!(
                    "the recording #{m} {}",
                    if t.is_empty() { s(r, "media_name") } else { t }
                )
            }
            (None, Some(c)) => match s(r, "collection_name") {
                name if name.is_empty() => format!("the collection #{c}"),
                name => format!("the collection {name}"),
            },
            _ => "Chats".into(),
        };
        Conv {
            id: n(r, "id").unwrap_or(0),
            title: s(r, "title"),
            about,
            media_id,
            collection_id,
            updated: match at(r, "updated") {
                Py::Float(f) => *f,
                v => fusion_catalogue::store::as_i64(v).map_or(0.0, |i| i as f64),
            },
            messages: n(r, "n").unwrap_or(0),
            parts: Vec::new(),
        }
    }

    /// What this conversation may see of the others (the WHERE parts and their arguments).
    fn reach(&self) -> (Vec<String>, Vec<Py>) {
        let mut cond =
            vec!["EXISTS (SELECT 1 FROM chat_messages x WHERE x.chat_id = c.id)".to_string()];
        let mut args = Vec::new();
        if let Some(e) = self.exclude {
            cond.push("c.id != ?".into());
            args.push(int(e));
        }
        if let Some(c) = self.collection {
            cond.push("c.collection_id = ?".into());
            args.push(int(c));
        }
        if let Some(m) = self.media {
            cond.push("c.media_id = ?".into());
            args.push(int(m));
        }
        (cond, args)
    }

    /// The conversations that hold every one of the words (in their title or a message), newest first, with
    /// the messages that hold them; with no words, the most recent ones with their last question and answer.
    pub fn search(
        &self,
        query: &str,
        days: Option<f64>,
        limit: usize,
    ) -> Result<Vec<Conv>, String> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
            .filter(|w| !w.is_empty())
            .take(8)
            .collect();
        let (mut cond, mut args) = self.reach();
        if let Some(d) = days.filter(|d| *d > 0.0) {
            cond.push("c.updated >= ?".into());
            args.push(Py::Float(now() - d * 86400.0));
        }
        for w in &words {
            cond.push(
                "(c.title LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM chat_messages x WHERE x.chat_id = c.id AND \
                 x.content LIKE ? ESCAPE '\\'))"
                    .into(),
            );
            args.extend([text(&like(w)), text(&like(w))]);
        }
        args.push(int(limit.clamp(1, 20) as i64));
        let rows = self.rec.rows(
            &format!(
                "{} WHERE {} ORDER BY c.updated DESC, c.id DESC LIMIT ?",
                self.head_sql(),
                cond.join(" AND ")
            ),
            &args,
        )?;
        let mut out = Vec::new();
        for r in &rows {
            let mut c = Conversations::conv(r);
            let msgs = self.rec.rows(
                "SELECT role, content FROM chat_messages WHERE chat_id = ? ORDER BY id DESC LIMIT 400",
                &[int(c.id)],
            )?;
            let lowered: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
            let mut parts: Vec<(String, String)> = Vec::new();
            for m in msgs.iter().rev() {
                let content = s(m, "content");
                let low = content.to_lowercase();
                if !words.is_empty() && !lowered.iter().any(|w| low.contains(w.as_str())) {
                    continue;
                }
                parts.push((s(m, "role"), around(&content, &words, 300)));
            }
            if words.is_empty() {
                let k = parts.len().saturating_sub(2);
                parts.drain(..k);
            } else {
                parts.truncate(3);
            }
            c.parts = parts;
            out.push(c);
        }
        Ok(out)
    }

    /// One earlier conversation, its messages in order (each cut, the whole kept under `max_chars`).
    pub fn read(&self, id: i64, max_chars: usize) -> Result<(Conv, String), String> {
        if Some(id) == self.exclude {
            return Err("that's this conversation".into());
        }
        let (mut cond, mut args) = self.reach();
        cond.push("c.id = ?".into());
        args.push(int(id));
        let Some(head) = self
            .rec
            .rows(
                &format!("{} WHERE {}", self.head_sql(), cond.join(" AND ")),
                &args,
            )?
            .into_iter()
            .next()
        else {
            return Err(format!(
                "no earlier conversation {id} that this one may read"
            ));
        };
        let c = Conversations::conv(&head);
        let msgs = self.rec.rows(
            "SELECT role, content, at FROM chat_messages WHERE chat_id = ? ORDER BY id",
            &[int(id)],
        )?;
        let mut out = vec![format!(
            "\"{}\" · {} · {} · {} messages",
            c.title,
            c.about,
            day(c.updated),
            c.messages
        )];
        let mut used = 0;
        for (k, m) in msgs.iter().enumerate() {
            let content: String = s(m, "content").chars().take(2500).collect();
            let line = format!(
                "{}: {}",
                if s(m, "role") == "user" {
                    "question"
                } else {
                    "answer"
                },
                content
            );
            if used + line.len() > max_chars && k > 0 {
                out.push(format!("… {} more messages", msgs.len() - k));
                break;
            }
            used += line.len();
            out.push(line);
        }
        Ok((c, out.join("\n")))
    }

    /// How many conversations there are to search.
    pub fn count(&self) -> Result<i64, String> {
        let (cond, args) = self.reach();
        let r = self.rec.rows(
            &format!(
                "SELECT COUNT(*) AS n FROM chats c WHERE {}",
                cond.join(" AND ")
            ),
            &args,
        )?;
        Ok(r.first().and_then(|r| n(r, "n")).unwrap_or(0))
    }
}

/// A list of conversations for the model, each with the C number it's cited by.
pub fn listing(found: &[(u32, Conv)]) -> String {
    if found.is_empty() {
        return "no earlier conversations match (try other words, or none for the most recent)"
            .into();
    }
    let mut out = vec![format!("{} conversation(s), newest first:", found.len())];
    for (k, c) in found {
        out.push(format!(
            "C{k} \"{}\" · {} · {} · {} messages",
            c.title,
            c.about,
            day(c.updated),
            c.messages
        ));
        for (role, part) in &c.parts {
            out.push(format!(
                "   {}: {part}",
                if role == "user" { "question" } else { "answer" }
            ));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its folder, gone when the test ends (passed or not).
    struct Gone(std::path::PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn home() -> (Gone, Arc<Recordings>) {
        let dir = std::env::temp_dir().join(format!(
            "fusion-ask-conv-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
        std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
        let r = Recordings::open(&dir.join("pytts.db").to_string_lossy())
            .unwrap_or_else(|e| panic!("{e}"));
        (Gone(dir), Arc::new(r))
    }

    #[test]
    fn earlier_conversations_by_their_words_within_reach() {
        let (dir, rec) = home();
        let ask = rec.new_chat("When is the launch?").unwrap_or_default();
        let meta = serde_json::json!({});
        let say = |chat: i64, role: &str, text: &str| {
            rec.put_message(chat, None, role, text, &meta)
                .unwrap_or_else(|e| panic!("{e}"));
        };
        say(ask, "user", "When is the launch?");
        say(
            ask,
            "assistant",
            "The party is on the 15th, in Lahore [#1 @ 00:00:13].",
        );
        let cid = rec
            .make_collection("Family", "", &[1, 4])
            .unwrap_or_else(|e| panic!("{e}"))
            .0;
        let coll = rec
            .new_chat_for("Who cooks?", None, Some(cid))
            .unwrap_or_default();
        say(coll, "user", "Who caters the launch party?");
        say(coll, "assistant", "Hina does [#4 @ 00:00:20].");
        let file = rec
            .new_chat_for("Budget?", Some(2), None)
            .unwrap_or_default();
        say(file, "user", "What's the kitchen budget?");
        say(file, "assistant", "Two lakh [#2 @ 00:00:31].");
        let now = rec.new_chat("Tell me about the launch").unwrap_or_default();
        say(now, "user", "Tell me about the launch");
        let all = Conversations {
            rec: rec.clone(),
            exclude: Some(now),
            collection: None,
            media: None,
        };
        // the words, in any of the three kinds of conversation; never the one being had
        let found = all
            .search("launch", None, 10)
            .unwrap_or_else(|e| panic!("{e}"));
        let ids: Vec<i64> = found.iter().map(|c| c.id).collect();
        assert!(
            ids.contains(&ask) && ids.contains(&coll) && !ids.contains(&now),
            "{found:?}"
        );
        assert!(
            found.iter().any(|c| c.about == "the collection Family"),
            "{found:?}"
        );
        let budget = all
            .search("kitchen lakh", None, 10)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(budget.len(), 1);
        assert!(
            budget[0].about.starts_with("the recording #2"),
            "{budget:?}"
        );
        let listed = listing(&[(1, budget[0].clone())]);
        assert!(
            listed.contains("C1 \"Budget?\"") && listed.contains("answer: Two lakh"),
            "{listed}"
        );
        // no words: the most recent, with their last question and answer
        let recent = all.search("", None, 2).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(recent.len(), 2);
        assert!(recent.iter().all(|c| c.parts.len() <= 2));
        let (c, read) = all.read(ask, 4000).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.about, "Chats");
        assert!(read.contains("answer: The party is on the 15th"), "{read}");
        assert!(all.read(now, 4000).is_err());
        // a collection's conversation: only that collection's
        let in_family = Conversations {
            rec: rec.clone(),
            exclude: None,
            collection: Some(cid),
            media: None,
        };
        let f = in_family
            .search("launch", None, 10)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(f.iter().map(|c| c.id).collect::<Vec<_>>(), vec![coll]);
        assert!(in_family.read(ask, 4000).is_err());
        assert_eq!(in_family.count().unwrap_or_default(), 1);
        drop(dir);
    }

    #[test]
    fn excerpts_are_cut_around_the_words() {
        let long = format!(
            "{} the launch is on Friday {}",
            "x ".repeat(400),
            "y ".repeat(400)
        );
        let got = around(&long, &["LAUNCH".to_string()], 60);
        assert!(
            got.starts_with('…') && got.ends_with('…') && got.contains("launch"),
            "{got}"
        );
        assert_eq!(around("short", &[], 60), "short");
        assert_eq!(like("50%_off"), "%50\\%\\_off%");
    }
}
