//! A page saved, and its earlier versions.
//!
//! The editor sends the whole page a moment after each change. Two windows (or a computer and a phone) may have it open
//! at once, so what comes is brought together with what's kept, never written over it. Every ten minutes of writing the
//! page as it was is kept as a version; the older they are, the fewer are kept.

use std::io::{Read, Write};
use std::sync::Arc;

use base64::Engine;
use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::db::{self, at, i};
use fusion_reads::py::{int, s, str_or_empty};
use pycompat::Py;
use serde_json::{Value, json};

use crate::{SCHEMA, ydoc};

/// A version is kept when the last one is this old.
const APART: f64 = 600.0;
const DAY: f64 = 86_400.0;
/// The most versions a page has.
const MOST: usize = 150;

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

pub(crate) fn text_of(d: &pycompat::Dict, k: &str) -> String {
    str_or_empty(at(d, k))
}

pub(crate) fn num(d: &pycompat::Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(at(d, k))
}

fn bytes(d: &pycompat::Dict, k: &str) -> Vec<u8> {
    match at(d, k) {
        Py::Bytes(b) => b.clone(),
        _ => Vec::new(),
    }
}

pub(crate) fn new_id() -> String {
    (0..16)
        .map(|_| char::from_digit(fastrand::u32(0..16), 16).unwrap_or('0'))
        .collect()
}

fn small(state: &[u8]) -> Result<Vec<u8>> {
    let mut w = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    w.write_all(state)
        .and_then(|()| w.finish())
        .map_err(|e| db::value_error(e.to_string()))
}

fn whole(kept: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(kept)
        .take(fusion_reads::pages::MAX_STATE as u64 * 2)
        .read_to_end(&mut out)
        .map_err(|e| db::value_error(format!("This version can't be read: {e}")))?;
    Ok(out)
}

/// What a page is now.
pub struct Now {
    pub state: Vec<u8>,
    pub title: String,
    pub text: String,
    pub doc_id: String,
    pub updated: f64,
}

pub fn now(st: &Store, target: &str) -> Result<Option<Now>> {
    Ok(db::one(
        st,
        "SELECT state, title, text, doc_id, updated FROM pages WHERE target = ?",
        &[s(target)],
    )?
    .map(|r| Now {
        state: bytes(&r, "state"),
        title: text_of(&r, "title"),
        text: text_of(&r, "text"),
        doc_id: text_of(&r, "doc_id"),
        updated: num(&r, "updated").unwrap_or_default(),
    }))
}

/// Keeps the page as it is as a version: when the last is ten minutes old, or `always`.
pub fn keep(st: &Store, target: &str, p: &Now, always: bool) -> Result<()> {
    if p.state.is_empty() {
        return Ok(());
    }
    SCHEMA.ensure(st)?;
    let last = db::one(
        st,
        "SELECT at FROM page_versions WHERE target = ? ORDER BY at DESC LIMIT 1",
        &[s(target)],
    )?
    .and_then(|r| num(&r, "at"));
    // (the same moment twice is the same page)
    if last.is_some_and(|t| t >= p.updated || (!always && clock::time() - t < APART)) {
        return Ok(());
    }
    db::exec(
        st,
        "INSERT INTO page_versions(target, at, title, text, state) VALUES (?, ?, ?, ?, ?)",
        &[
            s(target),
            Py::Float(p.updated),
            s(p.title.clone()),
            s(p.text.clone()),
            Py::Bytes(small(&p.state)?),
        ],
    )?;
    thin(st, target)?;
    db::commit(st)
}

/// Every version of the last day, then the last of each day for two months, then of each month.
fn thin(st: &Store, target: &str) -> Result<()> {
    let now = clock::time();
    let mut seen = std::collections::HashSet::new();
    let mut drop = Vec::new();
    for (n, r) in db::all(
        st,
        "SELECT id, at FROM page_versions WHERE target = ? ORDER BY at DESC",
        &[s(target)],
    )?
    .iter()
    .enumerate()
    {
        let (id, t) = (i(at(r, "id")).unwrap_or(0), num(r, "at").unwrap_or(0.0));
        let of = match now - t {
            a if a < DAY => (0, id),
            a if a < 60.0 * DAY => (1, (t / DAY) as i64),
            _ => (2, (t / (30.0 * DAY)) as i64),
        };
        if !seen.insert(of) || n >= MOST {
            drop.push(vec![int(id)]);
        }
    }
    if !drop.is_empty() {
        db::many(st, "DELETE FROM page_versions WHERE id = ?", &drop)?;
    }
    Ok(())
}

/// What came with a save.
pub struct Sent {
    pub state: Option<Vec<u8>>,
    pub ch: fusion_reads::pages::Changes,
    /// The document it's a copy of: another one's changes don't belong in this page any more.
    pub doc_id: String,
}

/// Says the page isn't the one that's open there any more.
pub const REOPEN: &str =
    "This page was changed back in another window. It opens again as it is now.";

/// Saves it. The state again, when others had written something the sender hasn't seen.
pub fn save(st: &Arc<Store>, target: &str, sent: Sent) -> Result<Option<Vec<u8>>> {
    fusion_reads::pages::get(st, target)?; // made if it wasn't, and a target that has pages
    let mut again = None;
    if let Some(state) = &sent.state {
        if state.len() > fusion_reads::pages::MAX_STATE {
            return Err(db::value_error(format!(
                "a page can be at most {} MB",
                fusion_reads::pages::MAX_STATE / (1024 * 1024)
            )));
        }
        if let Some(p) = now(st, target)? {
            keep(st, target, &p, false)?;
        }
        again = st.with(|c| {
            let rows = c.all(
                "SELECT state, doc_id FROM pages WHERE target = ?",
                &[s(target)],
            )?;
            let row = rows.first().map(|r| r.values.clone()).unwrap_or_default();
            if !sent.doc_id.is_empty() && row.get(1).is_some_and(|d| d.to_str() != sent.doc_id) {
                return Err(db::value_error(REOPEN));
            }
            let had = match row.first() {
                Some(Py::Bytes(b)) => b.clone(),
                _ => Vec::new(),
            };
            let (both, behind) = ydoc::together(&had, state)?;
            c.execute(
                "UPDATE pages SET state = ? WHERE target = ?",
                &[Py::Bytes(both.clone()), s(target)],
            )?;
            c.commit()?;
            Ok(behind.then_some(both))
        })?;
    }
    fusion_reads::pages::put(st, target, &sent.ch)?;
    Ok(again)
}

/// A page's earlier versions, the latest first.
pub fn versions(st: &Store, target: &str) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"versions": []}));
    }
    let v: Vec<Value> = db::all(
        st,
        "SELECT id, at, title, text FROM page_versions WHERE target = ? ORDER BY at DESC",
        &[s(target)],
    )?
    .iter()
    .map(|r| {
        json!({"id": i(at(r, "id")), "at": num(r, "at"), "title": text_of(r, "title"),
            "words": text_of(r, "text").split_whitespace().count()})
    })
    .collect();
    Ok(json!({"versions": v}))
}

fn version(st: &Store, target: &str, id: i64) -> Result<Now> {
    let gone = || db::lookup_error("This version isn't kept any more.");
    if !SCHEMA.present(st)? {
        return Err(gone());
    }
    let r = db::one(
        st,
        "SELECT at, title, text, state FROM page_versions WHERE id = ? AND target = ?",
        &[int(id), s(target)],
    )?
    .ok_or_else(gone)?;
    Ok(Now {
        state: whole(&bytes(&r, "state"))?,
        title: text_of(&r, "title"),
        text: text_of(&r, "text"),
        doc_id: String::new(),
        updated: num(&r, "at").unwrap_or_default(),
    })
}

/// One version, as Markdown to read.
pub fn read(st: &Store, target: &str, id: i64) -> Result<Value> {
    struct Plain;
    impl ydoc::Places for Plain {
        fn link(&mut self, href: &str) -> String {
            fusion_notes::md::dest(href)
        }
        fn shown(&mut self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn blob(&mut self, key: &str, _: &str) -> Option<String> {
            Some(format!("/api/page-blobs/{}", db::quote(key)))
        }
    }
    let v = version(st, target, id)?;
    Ok(
        json!({"id": id, "at": v.updated, "title": v.title, "markdown": ydoc::markdown(&v.state, &mut Plain)?}),
    )
}

/// The page as a version had it. What it says now is kept as a version first.
pub fn restore(st: &Store, target: &str, id: i64) -> Result<()> {
    let v = version(st, target, id)?;
    if let Some(p) = now(st, target)? {
        keep(st, target, &p, true)?;
    }
    become_(st, target, &v.state, &v.title, &v.text)
}

/// Another page in this one's place: open editors open it again, and what they hadn't sent isn't mixed in.
pub fn become_(st: &Store, target: &str, state: &[u8], title: &str, text: &str) -> Result<()> {
    fusion_reads::pages::get(st, target)?;
    db::exec(
        st,
        "UPDATE pages SET state = ?, title = ?, text = ?, doc_id = ?, updated = ? WHERE target = ?",
        &[
            if state.is_empty() {
                Py::None
            } else {
                Py::Bytes(state.to_vec())
            },
            s(title),
            s(text),
            s(new_id()),
            Py::Float(clock::time()),
            s(target),
        ],
    )?;
    db::commit(st)
}

pub(crate) fn decode(t: &str) -> Result<Vec<u8>> {
    b64()
        .decode(t.as_bytes())
        .map_err(|_| db::value_error("state: the page's Yjs state, base64"))
}

pub(crate) fn encode(b: &[u8]) -> String {
    b64().encode(b)
}
