//! pytts/pages.py: a page of notes on anything (a recording, a collection, a person, a name in the
//! graph), written in BlockSuite: the browser sends the Yjs state when it changes (kept as it
//! comes), with its words, title, view and links; attachments are kept by key, apart from pages.

use base64::Engine;
use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, set};
use crate::py::{dict, int, s};

pub const MAX_STATE: usize = 32 * 1024 * 1024;
pub const MAX_BLOB: usize = 64 * 1024 * 1024;

fn key_ok(key: &str) -> bool {
    pycompat::re!(r"^[A-Za-z0-9_\-=.]{1,160}$")
        .match_start(key)
        .is_some()
}

fn check_target(target: &str) -> Result<()> {
    // a resource of Fusion's own (x12, plan P16): its page of notes, under what Fusion curated
    if pycompat::re!(r"^x[1-9][0-9]*$").is_match(target) {
        return Ok(());
    }
    let (scope, _) = crate::fieldsets::parse(target)?;
    if scope == "link" {
        return Err(db::value_error("links don't have pages of notes"));
    }
    Ok(())
}

fn hex16() -> String {
    (0..16)
        .map(|_| char::from_digit(fastrand::u32(0..16), 16).unwrap_or('0'))
        .collect()
}

/// The page (its state as base64, or null when it hasn't been written yet), and the pages that
/// link here.
pub fn get(st: &Store, target: &str) -> Result<Py> {
    check_target(target)?;
    let mut row = db::one(st, "SELECT * FROM pages WHERE target = ?", &[s(target)])?;
    if row.is_none() {
        let t = clock::time();
        db::exec(
            st,
            "INSERT OR IGNORE INTO pages(target, doc_id, created, updated) VALUES (?, ?, ?, ?)",
            &[s(target), s(hex16()), Py::Float(t), Py::Float(t)],
        )?;
        db::commit(st)?;
        row = db::one(st, "SELECT * FROM pages WHERE target = ?", &[s(target)])?;
    }
    let row = row.unwrap_or_default();
    let or = |k: &str, d: &str| {
        let v = at(&row, k);
        if v.truthy() { v.clone() } else { s(d) }
    };
    let state = match at(&row, "state") {
        Py::Bytes(b) if !b.is_empty() => s(base64::engine::general_purpose::STANDARD.encode(b)),
        _ => Py::None,
    };
    let text = crate::py::str_or_empty(at(&row, "text"));
    let words = pycompat::split_words(&text).len();
    let mut out = dict([
        ("target", s(target)),
        ("doc_id", at(&row, "doc_id").clone()),
        ("mode", or("mode", "page")),
        ("title", or("title", "")),
        ("state", state),
        ("updated", at(&row, "updated").clone()),
        ("words", int(words as i64)),
        ("linked_from", Py::List(linked_from(st, target)?)),
    ]);
    let added: Vec<&str> = text.split(ADDED).skip(1).collect();
    if !added.is_empty()
        && let Py::Dict(d) = &mut out
    {
        set(d, "added", crate::py::strs(&added));
    }
    Ok(out)
}

/// Between a page's words and each note added to it from outside its editor (sent with a file, ADR-152): the page
/// is the editor's own format, so the note waits in the words, where search finds it, until the editor next opens
/// the page, writes it in and saves the words without the mark.
const ADDED: char = '\u{1e}';

/// Adds a note to a page without its editor.
pub fn add_note(st: &Store, target: &str, note: &str) -> Result<()> {
    let note = pycompat::strip(note).replace(ADDED, " ");
    if note.is_empty() {
        return Err(db::value_error("an empty note"));
    }
    get(st, target)?; // made if it wasn't
    db::exec(
        st,
        "UPDATE pages SET text = COALESCE(text, '') || ? || ?, updated = ? WHERE target = ?",
        &[
            s(ADDED.to_string()),
            s(note),
            Py::Float(clock::time()),
            s(target),
        ],
    )?;
    db::commit(st)
}

/// What a page holds now (any of: state, words, title, view, links).
pub struct Changes {
    pub state: Option<Py>,
    pub text: Option<Py>,
    pub title: Option<Py>,
    pub mode: Option<Py>,
    pub links: Option<Py>,
}

/// Keep the page as the browser has it now.
pub fn put(st: &Store, target: &str, ch: &Changes) -> Result<Py> {
    check_target(target)?;
    get(st, target)?; // made if it wasn't
    let mut sets: Vec<(&str, Py)> = vec![("updated", Py::Float(clock::time()))];
    if let Some(state) = ch.state.as_ref().filter(|v| !matches!(v, Py::None)) {
        let bad = || db::value_error("state: the page's Yjs state, base64");
        let Py::Str(text) = state else {
            return Err(fusion_config::PyError::new(
                "TypeError",
                format!(
                    "argument should be a bytes-like object or ASCII string, not '{}'",
                    state.type_name()
                ),
            ));
        };
        let raw = base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map_err(|_| bad())?;
        if raw.len() > MAX_STATE {
            return Err(db::value_error(format!(
                "a page can be at most {} MB",
                MAX_STATE / (1024 * 1024)
            )));
        }
        sets.push(("state", Py::Bytes(raw)));
    }
    if let Some(t) = ch.text.as_ref().filter(|v| !matches!(v, Py::None)) {
        sets.push((
            "text",
            s(t.to_str().chars().take(2_000_000).collect::<String>()),
        ));
    }
    if let Some(t) = ch.title.as_ref().filter(|v| !matches!(v, Py::None)) {
        sets.push((
            "title",
            s(pycompat::strip(&t.to_str())
                .chars()
                .take(300)
                .collect::<String>()),
        ));
    }
    if let Some(m) = ch.mode.as_ref().filter(|v| !matches!(v, Py::None)) {
        if *m != s("page") && *m != s("edgeless") {
            return Err(db::value_error("mode: page or edgeless"));
        }
        sets.push(("mode", m.clone()));
    }
    let cols = sets
        .iter()
        .map(|(k, _)| format!("{k} = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut args: Vec<Py> = sets.iter().map(|(_, v)| v.clone()).collect();
    args.push(s(target));
    db::exec(
        st,
        &format!("UPDATE pages SET {cols} WHERE target = ?"),
        &args,
    )?;
    if let Some(links) = ch.links.as_ref().filter(|v| !matches!(v, Py::None)) {
        let mut refs: Vec<String> = Vec::new();
        for x in crate::py::iter_or_empty(Some(links))? {
            let r = x.to_str();
            if !refs.contains(&r) {
                refs.push(r);
            }
        }
        let refs: Vec<String> = refs
            .into_iter()
            .filter(|r| crate::fieldsets::parse(r).is_ok() && is_target(r) && r != target)
            .take(2000)
            .collect();
        db::exec(st, "DELETE FROM page_links WHERE target = ?", &[s(target)])?;
        let rows: Vec<Vec<Py>> = refs.into_iter().map(|r| vec![s(target), s(r)]).collect();
        db::many(
            st,
            "INSERT OR IGNORE INTO page_links(target, ref, how) VALUES (?, ?, 'link')",
            &rows,
        )?;
    }
    let touched = sets.iter().any(|(k, _)| *k == "text" || *k == "title");
    if target.starts_with('m') && touched {
        let id = crate::api::to_int(&target[1..])?;
        db::exec(
            st,
            "UPDATE media SET extra_at = NULL WHERE id = ?",
            &[int(id)],
        )?;
    }
    db::commit(st)?;
    let mut saved: Vec<&str> = sets
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| *k != "updated")
        .collect();
    saved.sort_unstable();
    Ok(dict([
        ("target", s(target)),
        ("saved", crate::py::strs(&saved)),
    ]))
}

/// `FS.TARGET.match(r)`: exactly a target (no spaces around).
fn is_target(r: &str) -> bool {
    pycompat::re!(r"^([mcver])([1-9][0-9]*)$")
        .match_start(r)
        .is_some()
}

/// The pages whose notes link to this (with what they're the notes of).
pub fn linked_from(st: &Store, r: &str) -> Result<Vec<Py>> {
    let rows = db::all(
        st,
        "SELECT l.target, p.title FROM page_links l LEFT JOIN pages p ON p.target = l.target WHERE l.ref = ? \
         ORDER BY l.target LIMIT 200",
        &[s(r)],
    )?;
    let targets: Vec<String> = rows.iter().map(|x| at(x, "target").to_str()).collect();
    let names = crate::fieldsets::resolve(st, &targets)?;
    Ok(rows
        .iter()
        .map(|x| {
            let t = at(x, "target").to_str();
            let mut d = match names.get(&t) {
                Some(Py::Dict(n)) => n.clone(),
                _ => {
                    let mut n = Dict::new();
                    set(&mut n, "ref", s(t.clone()));
                    set(&mut n, "name", s(t.clone()));
                    set(&mut n, "href", Py::None);
                    n
                }
            };
            set(
                &mut d,
                "page_title",
                s(crate::py::str_or_empty(at(x, "title"))),
            );
            Py::Dict(d)
        })
        .collect())
}

/// Pages whose words or title have this, for Cmd-K.
pub fn search(st: &Store, q: &str, limit: i64) -> Result<Vec<Py>> {
    let q = pycompat::strip(q);
    let like = format!("%{q}%");
    let rows = db::all(
        st,
        "SELECT target, title, substr(text, max(1, instr(lower(text), lower(?)) - 40), 120) AS bit \
         FROM pages WHERE text LIKE ? OR title LIKE ? ORDER BY updated DESC LIMIT ?",
        &[s(q), s(like.clone()), s(like), int(limit)],
    )?;
    let targets: Vec<String> = rows.iter().map(|x| at(x, "target").to_str()).collect();
    let names = crate::fieldsets::resolve(st, &targets)?;
    Ok(rows
        .iter()
        .map(|x| {
            let t = at(x, "target").to_str();
            let bit = crate::py::str_or_empty(at(x, "bit"));
            let bit = pycompat::re!(r"\s+").sub_with(&bit, 0, |_| " ".into());
            dict([
                ("target", s(t.clone())),
                ("title", s(crate::py::str_or_empty(at(x, "title")))),
                ("bit", s(pycompat::strip(&bit))),
                ("of", names.get(&t).cloned().unwrap_or(Py::None)),
            ])
        })
        .collect())
}

pub fn put_blob(st: &Store, key: &str, data: &[u8], mime: &str) -> Result<String> {
    if !key_ok(key) {
        return Err(db::value_error(
            "an attachment's key is letters, digits, - _ = .",
        ));
    }
    if data.len() > MAX_BLOB {
        return Err(db::value_error(format!(
            "an attachment can be at most {} MB",
            MAX_BLOB / (1024 * 1024)
        )));
    }
    let mime = if mime.is_empty() {
        "application/octet-stream"
    } else {
        mime
    };
    db::exec(
        st,
        "INSERT OR REPLACE INTO page_blobs(key, mime, size, data, created) VALUES (?, ?, ?, ?, ?)",
        &[
            s(key),
            s(mime.chars().take(120).collect::<String>()),
            int(data.len() as i64),
            Py::Bytes(data.to_vec()),
            Py::Float(clock::time()),
        ],
    )?;
    db::commit(st)?;
    Ok(key.to_string())
}

pub fn get_blob(st: &Store, key: &str) -> Result<Option<Dict>> {
    if !key_ok(key) {
        return Err(db::value_error(
            "an attachment's key is letters, digits, - _ = .",
        ));
    }
    db::one(
        st,
        "SELECT key, mime, size, data FROM page_blobs WHERE key = ?",
        &[s(key)],
    )
}

pub fn delete_blob(st: &Store, key: &str) -> Result<()> {
    db::exec(st, "DELETE FROM page_blobs WHERE key = ?", &[s(key)])?;
    db::commit(st)
}

pub fn blob_keys(st: &Store) -> Result<Vec<Py>> {
    Ok(
        db::all(st, "SELECT key FROM page_blobs ORDER BY created", &[])?
            .iter()
            .map(|r| at(r, "key").clone())
            .collect(),
    )
}
