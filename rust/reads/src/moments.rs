//! Clips (ADR-209): a moment of a recording kept under a name, from one second to another. Nothing is cut and no file
//! is made: a clip is where to start and where to stop, so it plays from the recording, any number of them back to
//! back. `media.cut` (ADR-192) makes a file of one when it has to leave Fusion.
//!
//! The table is the catalogue extension `fusion_moments`, made the first time a clip is kept. Elsewhere a clip is
//! `k<id>`, as a person is `v<id>`: that's how a collection holds it (ADR-175).

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::db::{self, at, i};
use crate::py::{dict, int, list, number, s, str_or_empty};

/// The meta key a catalogue with clips has.
pub const KEY: &str = "fusion_moments";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS moments (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  t0 REAL NOT NULL,                      -- seconds from the recording's start
  t1 REAL NOT NULL,
  title TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  created REAL, updated REAL);
CREATE INDEX IF NOT EXISTS moments_of ON moments(media_id, t0);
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

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(Extension {
        name: KEY,
        marker: KEY,
        ensure: |st| SCHEMA.ensure(st).map(|_| ()),
    });
}

pub const ROUTES: [&str; 4] = [
    "GET /api/moments",
    "POST /api/moments",
    "PATCH /api/moments/{id}",
    "DELETE /api/moments/{id}",
];

const COLUMNS: &str = "k.id, k.media_id, k.t0, k.t1, k.title, k.note, k.created, COALESCE(NULLIF(m.title, ''), m.name) AS recording, m.name, \
                       m.duration, m.has_video";
/// The most clips one list has.
const MOST: i64 = 2000;

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    ROUTES
        .contains(&route)
        .then(|| answer(api, route, req).map(Reply::ok))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Py> {
    let st = api.store()?;
    let out = match route {
        "GET /api/moments" => {
            let media = req.q_given("media").map(crate::api::to_int).transpose()?;
            return Ok(dict([(
                "clips",
                list(
                    all(&st, media, req.q("q").unwrap_or_default())?
                        .into_iter()
                        .map(Py::Dict)
                        .collect(),
                ),
            )]));
        }
        "POST /api/moments" => Py::Dict(add(&st, &req.json()?)?),
        "PATCH /api/moments/{id}" => Py::Dict(edit(&st, req.int_param("id")?, &req.json()?)?),
        _ => {
            let id = req.int_param("id")?;
            delete(&st, id)?;
            dict([("deleted", int(id))])
        }
    };
    api.publish(&dict([("type", s("moments"))]));
    Ok(out)
}

/// Clips, the newest first; one recording's, as they come in it.
pub fn all(st: &Store, media: Option<i64>, q: &str) -> Result<Vec<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(Vec::new());
    }
    let words = format!("%{}%", q.trim());
    let order = if media.is_some() {
        "k.t0, k.id"
    } else {
        "k.created DESC, k.id DESC"
    };
    let rows = db::all(
        st,
        &format!(
            "SELECT {COLUMNS} FROM moments k JOIN media m ON m.id = k.media_id WHERE (?1 IS NULL OR k.media_id = ?1) \
             AND (k.title LIKE ?2 OR k.note LIKE ?2 OR m.name LIKE ?2) ORDER BY {order} LIMIT {MOST}"
        ),
        &[media.map_or(Py::None, int), s(words)],
    )?;
    Ok(rows.into_iter().map(shown).collect())
}

fn shown(mut r: Dict) -> Dict {
    let id = i(at(&r, "id")).unwrap_or_default();
    let video = at(&r, "has_video").truthy();
    db::set(&mut r, "ref", s(format!("k{id}")));
    db::set(&mut r, "has_video", Py::Bool(video));
    r
}

pub fn get(st: &Store, id: i64) -> Result<Option<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(None);
    }
    Ok(db::one(
        st,
        &format!(
            "SELECT {COLUMNS} FROM moments k JOIN media m ON m.id = k.media_id WHERE k.id = ?"
        ),
        &[int(id)],
    )?
    .map(shown))
}

fn the(st: &Store, id: i64) -> Result<Dict> {
    get(st, id)?.ok_or_else(|| db::lookup_error("That clip isn't there any more."))
}

fn seconds(d: &Dict, k: &str) -> Result<Option<f64>> {
    match d.get_str(k) {
        None | Some(Py::None) => Ok(None),
        Some(v) => number(v)
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| db::value_error(format!("{k} is a number of seconds"))),
    }
}

fn text(d: &Dict, k: &str) -> Option<String> {
    d.get_str(k)
        .map(|v| str_or_empty(v).trim().chars().take(2000).collect())
}

/// Checked against the recording: inside it, and longer than nothing.
fn span(t0: f64, t1: f64, duration: Option<f64>) -> Result<(f64, f64)> {
    let end = duration.filter(|d| *d > 0.0).unwrap_or(f64::MAX);
    let (t0, t1) = (t0.max(0.0), t1.min(end));
    if t1 - t0 < 0.1 {
        return Err(db::value_error(
            "A clip ends after it starts, inside the recording.",
        ));
    }
    Ok((t0, t1))
}

/// What's said where a clip starts, as its name when it was given none.
fn said(st: &Store, media: i64, t0: f64, t1: f64) -> Result<String> {
    let words: String = db::rows(
        st,
        "SELECT text FROM segments WHERE media_id = ? AND t1 > ? AND t0 < ? ORDER BY t0 LIMIT 5",
        &[int(media), Py::Float(t0 + 0.05), Py::Float(t1)],
    )?
    .iter()
    .map(|r| r[0].to_str())
    .collect::<Vec<_>>()
    .join(" ");
    let words: Vec<&str> = words.split_whitespace().collect();
    let some = words.iter().take(9).copied().collect::<Vec<_>>().join(" ");
    Ok(match (some.is_empty(), words.len() > 9) {
        (true, _) => {
            let t = t0 as i64;
            format!("From {}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
        }
        (_, true) => format!("{some}…"),
        _ => some,
    })
}

/// `{media_id, t0, t1, title?, note?}`.
pub fn add(st: &Store, d: &Dict) -> Result<Dict> {
    let media = d
        .get_str("media_id")
        .and_then(i)
        .ok_or_else(|| db::value_error("media_id: the recording's number"))?;
    let m = db::one(st, "SELECT duration FROM media WHERE id = ?", &[int(media)])?
        .ok_or_else(|| db::lookup_error(format!("There's no recording {media}.")))?;
    let (Some(t0), Some(t1)) = (seconds(d, "t0")?, seconds(d, "t1")?) else {
        return Err(db::value_error("t0 and t1: where the clip starts and ends"));
    };
    let (t0, t1) = span(t0, t1, number(at(&m, "duration")))?;
    let title = match text(d, "title").filter(|t| !t.is_empty()) {
        Some(t) => t,
        None => said(st, media, t0, t1)?,
    };
    SCHEMA.ensure(st)?;
    let now = Py::Float(fusion_catalogue::clock::time());
    let id = db::scalar(
        st,
        "INSERT INTO moments(media_id, t0, t1, title, note, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
        &[
            int(media),
            Py::Float(t0),
            Py::Float(t1),
            s(title),
            s(text(d, "note").unwrap_or_default()),
            now.clone(),
            now,
        ],
    )?;
    db::commit(st)?;
    the(st, i(&id).unwrap_or_default())
}

/// What's given of `{t0, t1, title, note}` changed.
pub fn edit(st: &Store, id: i64, d: &Dict) -> Result<Dict> {
    let was = the(st, id)?;
    let old = |k: &str| number(at(&was, k)).unwrap_or_default();
    let (t0, t1) = span(
        seconds(d, "t0")?.unwrap_or_else(|| old("t0")),
        seconds(d, "t1")?.unwrap_or_else(|| old("t1")),
        number(at(&was, "duration")),
    )?;
    let title = text(d, "title")
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| str_or_empty(at(&was, "title")));
    let note = text(d, "note").unwrap_or_else(|| str_or_empty(at(&was, "note")));
    db::exec(
        st,
        "UPDATE moments SET t0 = ?, t1 = ?, title = ?, note = ?, updated = ? WHERE id = ?",
        &[
            Py::Float(t0),
            Py::Float(t1),
            s(title),
            s(note),
            Py::Float(fusion_catalogue::clock::time()),
            int(id),
        ],
    )?;
    db::commit(st)?;
    the(st, id)
}

/// Gone, and out of the collections that held it. The recording is untouched.
pub fn delete(st: &Store, id: i64) -> Result<()> {
    the(st, id)?;
    db::exec(st, "DELETE FROM moments WHERE id = ?", &[int(id)])?;
    if crate::shelf::SCHEMA.present(st)? {
        for table in ["collection_things", "collection_order"] {
            db::exec(
                st,
                &format!("DELETE FROM {table} WHERE target = ?"),
                &[s(format!("k{id}"))],
            )?;
        }
    }
    db::commit(st)
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
