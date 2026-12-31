//! The words transcription wasn't sure of, underlined on a recording's page so they're the ones listened to again.
//!
//! Whisper gives each piece of a word a likelihood. A word under [`DOUBT`] is kept with the words around it, not with
//! its line: lines are split, merged and moved afterwards, and a word is found again by its neighbours. A word that was
//! corrected isn't found any more, so its underline goes by itself. Parakeet says how likely its words are too.
//!
//! The table is the catalogue extension `fusion_unsure`, made with the first doubtful word.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::db;
use crate::py::{dict, int, list, number, s};

pub const KEY: &str = "fusion_unsure";
/// A word less likely than this is doubtful.
pub const DOUBT: f32 = 0.45;
/// The most words kept of one recording: past that it's the recording that's unclear, not its words.
const MOST: usize = 3000;

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS unsure_words (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  word TEXT NOT NULL,
  before TEXT NOT NULL DEFAULT '',       -- the word before it and the one after ('': none in its line)
  after TEXT NOT NULL DEFAULT '',
  p REAL NOT NULL);                      -- how likely, 0 to 1
CREATE INDEX IF NOT EXISTS unsure_words_of ON unsure_words(media_id);
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

pub fn register() {
    fusion_catalogue::extend::register(Extension {
        name: KEY,
        marker: KEY,
        ensure: |st| SCHEMA.ensure(st).map(|_| ()),
    });
}

pub const ROUTES: [&str; 1] = ["GET /api/files/{id}/unsure"];

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    ROUTES.contains(&route).then(|| {
        let words = of(&*api.store()?, req.int_param("id")?)?;
        Ok(Reply::ok(dict([(
            "words",
            list(words.into_iter().map(Py::Dict).collect()),
        )])))
    })
}

/// A doubtful word, and the words around it in what was heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsure {
    pub word: String,
    pub before: String,
    pub after: String,
    pub p: f64,
}

/// The doubtful words of a line, from its words and how likely each is. `under`: how likely a word is that isn't
/// doubted, as models don't count alike ([`DOUBT`] is Whisper's).
pub fn doubtful(words: &[(String, f32)], under: f32) -> Vec<Unsure> {
    let at = |i: Option<usize>| {
        i.and_then(|i| words.get(i))
            .map(|w| w.0.clone())
            .unwrap_or_default()
    };
    words
        .iter()
        .enumerate()
        .filter(|(_, (w, p))| *p < under && w.chars().any(char::is_alphanumeric))
        .map(|(i, (w, p))| Unsure {
            word: w.clone(),
            before: at(i.checked_sub(1)),
            after: at(Some(i + 1)),
            p: (f64::from(*p) * 100.0).round() / 100.0,
        })
        .collect()
}

impl Unsure {
    pub fn to_py(&self) -> Py {
        list(vec![
            s(&self.word),
            s(&self.before),
            s(&self.after),
            Py::Float(self.p),
        ])
    }

    pub fn from_py(v: &Py) -> Option<Unsure> {
        let Py::List(v) = v else { return None };
        let [word, before, after, p] = v.as_slice() else {
            return None;
        };
        Some(Unsure {
            word: word.to_str(),
            before: before.to_str(),
            after: after.to_str(),
            p: number(p)?,
        })
    }
}

/// Keeps a recording's doubtful words: instead of the ones it had, or besides them when only a part was heard now.
pub fn save(st: &Store, media: i64, words: &[Unsure], besides: bool) -> Result<()> {
    if words.is_empty() && !SCHEMA.present(st)? {
        return Ok(());
    }
    SCHEMA.ensure(st)?;
    if !besides {
        db::exec(
            st,
            "DELETE FROM unsure_words WHERE media_id = ?",
            &[int(media)],
        )?;
    }
    for w in words.iter().take(MOST) {
        db::exec(
            st,
            "INSERT INTO unsure_words(media_id, word, before, after, p) VALUES (?, ?, ?, ?, ?)",
            &[
                int(media),
                s(&w.word),
                s(&w.before),
                s(&w.after),
                Py::Float(w.p),
            ],
        )?;
    }
    db::commit(st)
}

/// A recording's doubtful words, as they were heard.
pub fn of(st: &Store, media: i64) -> Result<Vec<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    db::all(
        st,
        "SELECT word, before, after, p FROM unsure_words WHERE media_id = ? ORDER BY id",
        &[int(media)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok<T>(r: Result<T>) -> T {
        r.unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message))
    }

    #[test]
    fn doubtful_words_are_kept_with_their_neighbours() {
        let heard = [
            ("The", 0.9),
            ("quay", 0.2),
            ("at", 0.8),
            ("—", 0.1),
            ("noon.", 0.3),
        ]
        .map(|(w, p)| (w.to_string(), p));
        let d = doubtful(&heard, DOUBT);
        assert_eq!(d.len(), 2);
        assert_eq!(
            d[0],
            Unsure {
                word: "quay".into(),
                before: "The".into(),
                after: "at".into(),
                p: 0.2
            }
        );
        assert_eq!((d[1].word.as_str(), d[1].after.as_str()), ("noon.", ""));
        assert_eq!(Unsure::from_py(&d[0].to_py()), Some(d[0].clone()));

        let dir = std::env::temp_dir().join(format!(
            "unsure-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
        std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
        let open = || ok(Store::new(&dir.join("pytts.db").to_string_lossy()).and_then(Store::open));
        let st = open();
        ok(save(&st, 1, &[], false));
        assert!(!ok(SCHEMA.present(&st)), "nothing is made for nothing");
        ok(save(&st, 1, &d, false));
        ok(save(&st, 1, &d[..1], true));
        assert_eq!(ok(of(&open(), 1)).len(), 3);
        ok(save(&st, 1, &d[1..], false)); // transcribed again
        assert_eq!(ok(of(&open(), 1)).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
