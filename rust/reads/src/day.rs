//! The day page (ADR-099): one day of everything, put together by date. It is a view over what already exists
//! (recordings, files, the people heard in them, what was filed in a home, notes written) and stores nothing.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::homes::describe;
use crate::py::{dict, float, int, list, number, s, str_or_empty};

/// The most of each kind of thing one day shows.
const MOST: i64 = 300;

/// When a recording was made: its creation time, or when it was last changed.
const MEDIA_T: &str = "COALESCE(m.birthtime, m.mtime_ns / 1e9)";
/// When a file is from: its own date (taken, sent, written), or when it was last changed or first seen.
const FILE_T: &str = "COALESCE(r.dated, r.mtime_ns / 1e9, r.first_seen)";

fn table_there(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

/// A day's start and end (epoch seconds), from `YYYY-MM-DD` in this computer's time zone.
pub fn bounds(st: &Store, date: &str) -> Result<(f64, f64)> {
    let d = date.trim();
    let shaped = d.len() == 10
        && d.chars().enumerate().all(|(n, c)| {
            if n == 4 || n == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        });
    if !shaped {
        return Err(db::value_error(format!(
            "{d:?} isn't a day: write it as YYYY-MM-DD, like 2026-12-13"
        )));
    }
    let row = db::rows(
        st,
        "SELECT CAST(strftime('%s', ?1, 'utc') AS REAL), CAST(strftime('%s', ?1, '+1 day', 'utc') AS REAL)",
        &[s(d)],
    )?;
    let first = row.first();
    match (
        first.and_then(|r| r.first()).and_then(number),
        first.and_then(|r| r.get(1)).and_then(number),
    ) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(db::value_error(format!(
            "{d:?} isn't a day in the calendar"
        ))),
    }
}

/// The homes things are filed in, for a set of targets: target -> {id, name, kind}.
fn homes_of(st: &Store, targets: &[String]) -> Result<HashMap<String, Py>> {
    let mut out = HashMap::new();
    if targets.is_empty() || !table_there(st, "filings")? || !table_there(st, "homes")? {
        return Ok(out);
    }
    for chunk in targets.chunks(400) {
        let args: Vec<Py> = chunk.iter().map(|t| s(t.as_str())).collect();
        for r in db::all(
            st,
            &format!(
                "SELECT f.target, h.id, h.name, h.kind FROM filings f JOIN homes h ON h.id = f.home_id \
                 WHERE f.target IN ({})",
                db::marks(chunk.len())
            ),
            &args,
        )? {
            out.insert(
                str_or_empty(at(&r, "target")),
                dict([
                    ("id", at(&r, "id").clone()),
                    ("name", at(&r, "name").clone()),
                    ("kind", at(&r, "kind").clone()),
                ]),
            );
        }
    }
    Ok(out)
}

fn item(target: String, name: Py, detail: Py, href: String, t: Py) -> Dict {
    let mut d = Dict::new();
    db::set(&mut d, "target", s(target));
    db::set(&mut d, "name", name);
    db::set(&mut d, "detail", detail);
    db::set(&mut d, "href", s(href));
    db::set(&mut d, "t", t);
    d
}

/// The nearest moment with a recording or a file before `from` (or from `to` on, when `after`).
fn neighbour(st: &Store, from: f64, to: f64, after: bool) -> Result<Py> {
    let (op, agg, edge) = if after {
        (">=", "MIN", to)
    } else {
        ("<", "MAX", from)
    };
    let mut best: Option<f64> = None;
    let mut take = |v: Py| {
        if let Some(x) = number(&v) {
            best = Some(match best {
                Some(b) if after => b.min(x),
                Some(b) => b.max(x),
                None => x,
            });
        }
    };
    if table_there(st, "media")? {
        take(db::scalar(
            st,
            &format!("SELECT {agg}({MEDIA_T}) FROM media m WHERE {MEDIA_T} {op} ?"),
            &[float(edge)],
        )?);
    }
    if table_there(st, "resources")? {
        take(db::scalar(
            st,
            &format!(
                "SELECT {agg}({FILE_T}) FROM resources r WHERE r.media_id IS NULL AND r.kind != 'mailbox' \
                 AND r.state = 'ok' AND {FILE_T} {op} ?"
            ),
            &[float(edge)],
        )?);
    }
    Ok(best.map_or(Py::None, float))
}

/// Everything from one day, `from` to `to` (epoch seconds). Read-only.
pub fn day(st: &Store, from: f64, to: f64) -> Result<Py> {
    if to <= from {
        return Err(db::value_error("a day ends after it starts"));
    }
    let span = [float(from), float(to), int(MOST)];
    let mut recordings = Vec::new();
    let mut media_ids = Vec::new();
    if table_there(st, "media")? {
        for r in db::all(
            st,
            &format!(
                "SELECT m.id, m.name, m.duration, m.has_video, {MEDIA_T} AS t FROM media m \
                 WHERE {MEDIA_T} >= ? AND {MEDIA_T} < ? ORDER BY t LIMIT ?"
            ),
            &span,
        )? {
            let id = i(at(&r, "id")).unwrap_or(0);
            media_ids.push(id);
            let mut d = item(
                format!("m{id}"),
                at(&r, "name").clone(),
                s(if i(at(&r, "has_video")).unwrap_or(0) != 0 {
                    "video"
                } else {
                    "audio"
                }),
                format!("/file/{id}"),
                at(&r, "t").clone(),
            );
            db::set(&mut d, "duration", at(&r, "duration").clone());
            recordings.push(d);
        }
    }
    let mut files = Vec::new();
    if table_there(st, "resources")? {
        for r in db::all(
            st,
            &format!(
                "SELECT r.id, COALESCE(NULLIF(r.title, ''), r.name) AS name, r.kind, {FILE_T} AS t FROM resources r \
                 WHERE r.media_id IS NULL AND r.kind != 'mailbox' AND r.state = 'ok' \
                 AND {FILE_T} >= ? AND {FILE_T} < ? ORDER BY t LIMIT ?"
            ),
            &span,
        )? {
            let id = i(at(&r, "id")).unwrap_or(0);
            files.push(item(
                format!("x{id}"),
                at(&r, "name").clone(),
                at(&r, "kind").clone(),
                format!("/resource/x{id}"),
                at(&r, "t").clone(),
            ));
        }
    }
    // the people and other things heard in that day's recordings, most mentioned first
    let mut people = Vec::new();
    if !media_ids.is_empty() && table_there(st, "kg_evidence")? && table_there(st, "kg_entities")? {
        let args = db::ints(&media_ids);
        for r in db::all(
            st,
            &format!(
                "SELECT e.id, e.name, e.type, count(*) AS mentions, count(DISTINCT v.media_id) AS recordings \
                 FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id \
                 WHERE v.media_id IN ({}) AND e.type = 'Person' GROUP BY e.id ORDER BY mentions DESC LIMIT 60",
                db::marks(media_ids.len())
            ),
            &args,
        )? {
            let id = i(at(&r, "id")).unwrap_or(0);
            let mut d = item(
                format!("e{id}"),
                at(&r, "name").clone(),
                at(&r, "type").clone(),
                format!("/graph/node/e{id}"),
                Py::None,
            );
            db::set(&mut d, "mentions", at(&r, "mentions").clone());
            db::set(&mut d, "recordings", at(&r, "recordings").clone());
            people.push(d);
        }
    }
    // what was filed in a home that day (by you or taken from a guess)
    let mut filed = Vec::new();
    if table_there(st, "filings")? && table_there(st, "homes")? {
        for r in db::all(
            st,
            "SELECT f.target, f.by, f.at AS t, h.id AS home_id, h.name AS home FROM filings f \
             JOIN homes h ON h.id = f.home_id WHERE f.at >= ? AND f.at < ? AND f.confirmed = 1 \
             ORDER BY f.at LIMIT ?",
            &span,
        )? {
            let target = str_or_empty(at(&r, "target"));
            let Some(found) = describe(st, &target)? else {
                continue;
            };
            let mut d = item(
                target,
                at(&found, "name").clone(),
                at(&found, "kind").clone(),
                str_or_empty(at(&found, "href")),
                at(&r, "t").clone(),
            );
            db::set(&mut d, "by", at(&r, "by").clone());
            db::set(
                &mut d,
                "home",
                dict([
                    ("id", at(&r, "home_id").clone()),
                    ("name", at(&r, "home").clone()),
                ]),
            );
            filed.push(d);
        }
    }
    let mut notes = Vec::new();
    if table_there(st, "notes")? && table_there(st, "media")? {
        for r in db::all(
            st,
            "SELECT n.id, n.media_id, n.t AS at_s, n.text, COALESCE(n.updated, n.created) AS t, m.name AS recording \
             FROM notes n JOIN media m ON m.id = n.media_id \
             WHERE COALESCE(n.updated, n.created) >= ? AND COALESCE(n.updated, n.created) < ? ORDER BY t LIMIT ?",
            &span,
        )? {
            let mid = i(at(&r, "media_id")).unwrap_or(0);
            let mut d = item(
                format!("m{mid}"),
                at(&r, "recording").clone(),
                s("note"),
                format!("/file/{mid}"),
                at(&r, "t").clone(),
            );
            db::set(
                &mut d,
                "text",
                s(crate::pages::plain(&at(&r, "text").to_str())),
            );
            db::set(&mut d, "at", at(&r, "at_s").clone());
            notes.push(d);
        }
    }
    // each recording and file shows the home it's filed in
    let targets: Vec<String> = recordings
        .iter()
        .chain(files.iter())
        .chain(people.iter())
        .map(|d| str_or_empty(at(d, "target")))
        .collect();
    let homes = homes_of(st, &targets)?;
    let with_homes = |v: Vec<Dict>| -> Py {
        list(
            v.into_iter()
                .map(|mut d| {
                    let t = str_or_empty(at(&d, "target"));
                    db::set(&mut d, "home", homes.get(&t).cloned().unwrap_or(Py::None));
                    Py::Dict(d)
                })
                .collect(),
        )
    };
    let counts = dict([
        ("recordings", int(recordings.len() as i64)),
        ("files", int(files.len() as i64)),
        ("people", int(people.len() as i64)),
        ("filed", int(filed.len() as i64)),
        ("notes", int(notes.len() as i64)),
    ]);
    let (prev, next) = (
        neighbour(st, from, to, false)?,
        neighbour(st, from, to, true)?,
    );
    Ok(dict([
        ("from", float(from)),
        ("to", float(to)),
        ("counts", counts),
        ("recordings", with_homes(recordings)),
        ("files", with_homes(files)),
        ("people", with_homes(people)),
        ("filed", list(filed.into_iter().map(Py::Dict).collect())),
        ("notes", list(notes.into_iter().map(Py::Dict).collect())),
        ("prev", prev),
        ("next", next),
    ]))
}

#[cfg(test)]
mod tests;
