//! Every event once in the catalogue (the extension `fusion_events`), so search finds it and `event:` links have its
//! name. All of it is worked out from the calendars' own files and can be made again at any time: the files are what
//! counts.

use std::collections::HashMap;
use std::path::Path;

use chrono::NaiveDate;
use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use fusion_reads::db::{self, at};
use fusion_reads::links;
use pycompat::Py;
use serde_json::{Value, json};

use crate::read::Time;
use crate::store;
use crate::zone::{self, Tz};

pub const KEY: &str = "fusion_events";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS calendar_events (
  id TEXT PRIMARY KEY,                   -- what event: links to
  calendar TEXT NOT NULL, calendar_name TEXT NOT NULL, colour TEXT NOT NULL,
  title TEXT NOT NULL, place TEXT NOT NULL, notes TEXT NOT NULL, people TEXT NOT NULL,
  start INTEGER NOT NULL, day TEXT NOT NULL,  -- the next time it's on, or the last when it's over
  clock TEXT NOT NULL,                   -- 09:30 where the owner is; '' when it's all day
  repeats INTEGER NOT NULL,
  shown INTEGER NOT NULL);               -- its calendar isn't hidden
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

pub const EXTENSION: Extension = Extension {
    name: "fusion_events",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

const COLUMNS: [&str; 13] = [
    "id",
    "calendar",
    "calendar_name",
    "colour",
    "title",
    "place",
    "notes",
    "people",
    "start",
    "day",
    "clock",
    "repeats",
    "shown",
];

/// Brings the catalogue's list up to date with the calendars. How many events are different.
pub fn refresh(home: &Path, st: &Store) -> std::result::Result<usize, String> {
    let z = zone::here();
    let rows = rows(home, z)?;
    let said = |e: fusion_config::PyError| e.message;
    // (nobody has a calendar yet: nothing is made for it)
    if rows.is_empty() && !SCHEMA.present(st).map_err(said)? {
        return Ok(0);
    }
    SCHEMA.ensure(st).map_err(said)?;
    let was: HashMap<String, Vec<Py>> = db::all(st, "SELECT * FROM calendar_events", &[])
        .map_err(said)?
        .iter()
        .map(|r| {
            let row: Vec<Py> = COLUMNS.iter().map(|c| at(r, c).clone()).collect();
            (row[0].to_str(), row)
        })
        .collect();
    let gone: Vec<Vec<Py>> = was
        .keys()
        .filter(|k| !rows.contains_key(*k))
        .map(|k| vec![Py::Str(k.clone())])
        .collect();
    let new: Vec<Vec<Py>> = rows
        .into_iter()
        .filter(|(k, r)| was.get(k) != Some(r))
        .map(|(_, r)| r)
        .collect();
    let n = gone.len() + new.len();
    if n > 0 {
        let marks = db::marks(COLUMNS.len());
        db::many(st, "DELETE FROM calendar_events WHERE id = ?", &gone)
            .and_then(|_| {
                db::many(
                    st,
                    &format!(
                        "INSERT OR REPLACE INTO calendar_events ({}) VALUES ({marks})",
                        COLUMNS.join(", ")
                    ),
                    &new,
                )
            })
            .and_then(|_| db::commit(st))
            .map_err(said)?;
    }
    Ok(n)
}

fn rows(home: &Path, z: Tz) -> std::result::Result<HashMap<String, Vec<Py>>, String> {
    let now = zone::now();
    let mut out: HashMap<String, Vec<Py>> = HashMap::new();
    let mut cals = store::list(home)?;
    // (an event in two of them is the one that's shown, and a calendar's before the invitation's)
    cals.sort_by_key(|c| (!c.on, c.id == store::EMAIL));
    for c in cals {
        let b = store::book_of(home, &c, z);
        let mut best: HashMap<&str, &Time> = HashMap::new();
        for t in &b.times {
            let k = best.entry(&t.what.uid).or_insert(t);
            // (in order: the last that's over, until one that isn't)
            if k.end <= now {
                *k = t;
            }
        }
        for (uid, t) in best {
            if uid.is_empty() {
                continue;
            }
            let id = store::short(uid);
            let w = &t.what;
            let words = |s: &str| Py::Str(s.to_string());
            let people: Vec<&str> = w
                .guests
                .iter()
                .map(|g| if g.name.is_empty() { &g.email } else { &g.name }.as_str())
                .collect();
            out.entry(id.clone()).or_insert_with(|| {
                vec![
                    Py::Str(id),
                    words(&c.id),
                    words(&c.name),
                    words(&c.colour),
                    words(&w.title),
                    words(&w.place),
                    words(&w.notes),
                    Py::Str(people.join(", ")),
                    Py::Int(t.start.into()),
                    Py::Str(t.first.to_string()),
                    Py::Str(if t.all_day {
                        String::new()
                    } else {
                        zone::local(z, t.start).format("%H:%M").to_string()
                    }),
                    Py::Int(i64::from(w.repeats).into()),
                    Py::Int(i64::from(c.on).into()),
                ]
            });
        }
    }
    Ok(out)
}

/// Events with these words in their name, place, notes or people, in calendars that aren't hidden: the ones to come
/// first, the soonest first, then the ones that are over, the latest first.
pub fn search(st: &Store, q: &str, most: usize) -> std::result::Result<Vec<Value>, String> {
    let said = |e: fusion_config::PyError| e.message;
    let words: Vec<Py> = q
        .split_whitespace()
        .take(12)
        .map(|w| {
            let w = w
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            Py::Str(format!("%{w}%"))
        })
        .collect();
    if words.is_empty() || !SCHEMA.present(st).map_err(said)? {
        return Ok(Vec::new());
    }
    let has = vec![
        "(title || ' ' || place || ' ' || people || ' ' || notes) LIKE ? ESCAPE '\\'";
        words.len()
    ]
    .join(" AND ");
    let now = zone::now();
    let rows = db::all(
        st,
        &format!(
            "SELECT * FROM calendar_events WHERE shown = 1 AND {has} \
             ORDER BY start < {now}, abs(start - {now}), id LIMIT {most}"
        ),
        &words,
    )
    .map_err(said)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let mut v = pycompat::to_json(&Py::Dict(r));
            v["ref"] = json!(format!("event:{}", v["id"].as_str().unwrap_or_default()));
            v
        })
        .collect())
}

/// The event on this day whose notes link to this thing (`m2`): its id and name.
pub fn linked(
    st: &Store,
    target: &str,
    day: NaiveDate,
) -> std::result::Result<Option<(String, String)>, String> {
    let rows = SCHEMA
        .ensure(st)
        .and_then(|_| {
            db::all(
                st,
                "SELECT id, title, notes FROM calendar_events WHERE day = ? AND notes LIKE '%](/%' ORDER BY start, id",
                &[Py::Str(day.to_string())],
            )
        })
        .map_err(|e| e.message)?;
    Ok(rows
        .iter()
        .find(|r| {
            links::mentioned(&at(r, "notes").to_str())
                .iter()
                .any(|x| x == target)
        })
        .map(|r| (at(r, "id").to_str(), at(r, "title").to_str())))
}
