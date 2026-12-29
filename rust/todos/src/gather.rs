//! The one list: every line with where it's from and the way back there. A line's `ref` says which place keeps it:
//! `list:<uid>`, `notes:<page>:<block>`, `talk:<item>` or `email:<item>`.

use std::cmp::Ordering;

use fusion_catalogue::Store;
use fusion_catchup::brief::{self, Who};
use fusion_catchup::store::{self as talk, Change};
use fusion_catchup::when::Day;
use fusion_config::Result;
use fusion_reads::db::{self, at};
use fusion_reads::{fieldsets, todos};
use pycompat::{Dict, Py};
use serde_json::{Map, Value, json};

use crate::{mail, page};

/// The most ticked-off ones shown.
const DONE_SHOWN: usize = 200;

/// The to-dos themselves.
fn listed(st: &Store, done: bool) -> Result<Vec<Value>> {
    let all = pycompat::to_json(&todos::list(st, None, done)?);
    let rows = all["todos"].as_array().cloned().unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter(|t| t["done"].is_null() != done)
        .map(|mut t| {
            t["ref"] = json!(format!("list:{}", t["uid"].as_str().unwrap_or_default()));
            t["from"] = json!("list");
            t
        })
        .collect())
}

/// What a notes page is the notes of: its name; None when that's gone from the catalogue.
fn names(st: &Store, pages: &[page::Page]) -> Result<Vec<Option<String>>> {
    let targets: Vec<String> = pages.iter().map(|p| p.target.clone()).collect();
    let known = fieldsets::resolve(st, &targets)?;
    pages
        .iter()
        .map(|p| {
            if let Some(Py::Dict(d)) = known.get(&p.target) {
                return Ok(Some(at(d, "name").to_str()));
            }
            let number = p.target.get(1..).and_then(|n| n.parse::<i64>().ok());
            Ok(match (p.target.get(..1), number) {
                (Some("x"), Some(id)) => file(st, id)?,
                (Some("m" | "c" | "v" | "e" | "r"), Some(_)) => None,
                _ => Some(p.title.clone()),
            })
        })
        .collect()
}

fn file(st: &Store, id: i64) -> Result<Option<String>> {
    if !fusion_resources::schema::SCHEMA.present(st)? {
        return Ok(None);
    }
    Ok(db::one(
        st,
        "SELECT COALESCE(NULLIF(title, ''), name, '') AS name FROM resources WHERE id = ?",
        &[Py::Int(id.into())],
    )?
    .map(|r| at(&r, "name").to_str()))
}

/// Checkboxes in notes pages, the latest changed page first.
fn noted(st: &Store, done: bool) -> Result<Vec<Value>> {
    let pages = page::all(st)?;
    let names = names(st, &pages)?;
    let mut out = Vec::new();
    for (p, name) in pages.iter().zip(names) {
        let Some(name) = name else { continue };
        for c in p.checks.iter().filter(|c| c.done == done) {
            out.push(json!({
                "ref": format!("notes:{}:{}", p.target, c.block),
                "from": "notes",
                "text": c.text,
                "due": null,
                // (a box doesn't say when it was ticked: when its page last changed)
                "done": done.then_some(p.updated),
                "person": null,
                "quote": null,
                "source": {
                    "title": if name.is_empty() { "Notes" } else { &name },
                    "href": format!("/notes/{}", p.target),
                    "at": p.updated,
                },
            }));
        }
    }
    Ok(out)
}

/// What the owner said they'd do for people; `sure`: what they wrote or kept, else what was only found.
fn said(st: &Store, w: &Who, today: Day, done: bool, sure: bool) -> Result<Vec<Value>> {
    Ok(brief::yours(st, w, today, done)?
        .into_iter()
        .filter(|i| done || (i["source"] == "owner") == sure)
        .map(|i| {
            let person = i["person"].as_str().unwrap_or_default();
            let source = if i["recording"].is_null() {
                json!({
                    "title": person,
                    "href": format!("/catch-up/{}", encoded(person)),
                    "at": i["said"],
                })
            } else {
                let t = i["t"].as_f64().unwrap_or_default().max(0.0);
                json!({
                    "title": i["title"],
                    "href": format!("/file/{}?t={}", i["recording"], t as i64),
                    "at": i["said"],
                    "recording": i["recording"],
                    "t": i["t"],
                    "duration": i["duration"],
                })
            };
            let mut line = json!({
                "ref": format!("talk:{}", i["id"]),
                "from": "talk",
                "text": i["text"],
                "due": i["due"],
                "done": if done { i["done"].clone() } else { Value::Null },
                "person": person,
                "quote": i["quote"],
                "source": source,
            });
            if !i["written"].is_null() {
                line["written"] = i["written"].clone();
            }
            line
        })
        .collect())
}

/// A name as part of an address.
fn encoded(name: &str) -> String {
    name.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The soonest due first, then what has no day; otherwise as they came.
fn by_day(a: &Value, b: &Value) -> Ordering {
    match (a["due"].as_str(), b["due"].as_str()) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Everything there is to do: `todos`, on the list (with `done`, the ticked-off ones after them), and `suggested`,
/// what Fusion found that the owner hasn't answered. `waiting`: letters nobody has read for it yet.
pub fn everything(st: &Store, w: &Who, today: Day, done: bool) -> Result<Value> {
    let mut open = listed(st, false)?;
    open.extend(said(st, w, today, false, true)?);
    open.extend(mail::items(st, w, today, "kept")?);
    open.extend(noted(st, false)?);
    open.sort_by(by_day);
    let n = open.len();
    if done {
        let mut past = listed(st, true)?;
        past.extend(said(st, w, today, true, true)?);
        past.extend(mail::items(st, w, today, "done")?);
        past.extend(noted(st, true)?);
        past.sort_by(|a, b| {
            let at = |v: &Value| v["done"].as_f64().unwrap_or_default();
            at(b).total_cmp(&at(a))
        });
        past.truncate(DONE_SHOWN);
        open.extend(past);
    }
    let mut suggested = said(st, w, today, false, false)?;
    suggested.extend(mail::items(st, w, today, "found")?);
    suggested.sort_by(by_day);
    Ok(json!({
        "today": today.text(),
        "todos": open,
        "open": n,
        "suggested": suggested,
        "waiting": mail::waiting(st, w, today)?,
        "me_known": !w.me.is_empty(),
    }))
}

/// What a person says of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Say {
    /// Done, or to do again.
    Done(bool),
    /// A suggestion put on the list, or taken off it again.
    Keep(bool),
    /// Not something to do, or that taken back.
    No(bool),
}

/// Says it where the line is kept. The notes page changed, when it was one.
pub fn say(st: &Store, which: &str, say: Say) -> Result<Option<String>> {
    let unknown = || db::lookup_error("no such to-do");
    let (place, id) = which.split_once(':').ok_or_else(unknown)?;
    let number = || id.parse::<i64>().map_err(|_| unknown());
    match (place, say) {
        ("list", Say::Done(on)) => {
            let mut d = Dict::new();
            db::set(&mut d, "done", Py::Bool(on));
            todos::change(st, id, &d)?;
        }
        ("notes", Say::Done(on)) => {
            let (target, block) = id.split_once(':').ok_or_else(unknown)?;
            page::tick(st, target, block, on)?;
            return Ok(Some(target.to_string()));
        }
        ("talk", _) => {
            let state = |s: &str| Some(s.to_string());
            let c = match say {
                Say::Done(on) => Change {
                    state: state(if on { "done" } else { "open" }),
                    ..Change::default()
                },
                // (taken back, it's a suggestion again)
                Say::Keep(on) => Change {
                    state: state("open"),
                    keep: Some(on),
                    ..Change::default()
                },
                Say::No(on) => Change {
                    state: state(if on { "no" } else { "open" }),
                    ..Change::default()
                },
            };
            talk::change(st, number()?, &c)?;
        }
        ("email", _) => {
            // (ticked by mistake, it's on the list: that's where it was ticked)
            let state = match say {
                Say::Done(true) => "done",
                Say::Done(false) | Say::Keep(true) => "kept",
                Say::Keep(false) | Say::No(false) => "found",
                Say::No(true) => "no",
            };
            mail::set(st, number()?, state)?;
        }
        ("list" | "notes", _) => {
            return Err(db::value_error("this is on your list already"));
        }
        _ => return Err(unknown()),
    }
    Ok(None)
}

/// `{done}`, `{keep}` or `{no}`: true, or false to take it back.
pub fn said_in(b: &Map<String, Value>) -> Result<Say> {
    let on = |k: &str| b.get(k).and_then(Value::as_bool);
    match (on("done"), on("keep"), on("no")) {
        (Some(d), None, None) => Ok(Say::Done(d)),
        (None, Some(k), None) => Ok(Say::Keep(k)),
        (None, None, Some(n)) => Ok(Say::No(n)),
        _ => Err(db::value_error(
            "say one of done, keep or no: true or false",
        )),
    }
}
