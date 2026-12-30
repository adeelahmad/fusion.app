//! A note's words changed from outside its editor (the assistant, an app connected over MCP, a script): some words for
//! others, or all of them. What the note said is kept first, as a version of its page or of its file.

use std::path::Path;
use std::sync::Arc;

use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_files::roots::Roots;
use fusion_notes::md;
use fusion_reads::db;
use fusion_reads::py::s;
use pycompat::Py;

use crate::tree::Note;
use crate::{files, save, ydoc};

/// Between a page's own words and those added to it from outside.
const ADDED: char = '\u{1e}';

/// What to change: `find` for `with`, once or everywhere.
pub struct Swap<'a> {
    pub find: &'a str,
    pub with: &'a str,
    pub every: bool,
}

/// Where the note was kept, so whoever changed it can say how to go back.
pub enum Kept {
    Page,
    File,
}

impl Kept {
    pub fn name(&self) -> &'static str {
        match self {
            Kept::Page => "page",
            Kept::File => "file",
        }
    }
}

fn how_many(n: usize, every: bool) -> Result<()> {
    match n {
        0 => Err(db::value_error(
            "Those words aren't in the note. Give them as they stand there, from one paragraph.",
        )),
        1 => Ok(()),
        _ if every => Ok(()),
        n => Err(db::value_error(format!(
            "Those words are in the note {n} times. Give more of the words around them, or say every: true to change them all."
        ))),
    }
}

/// Words copied out of Markdown, as they read on the page: without the marks at a line's start and around words.
fn unmarked(t: &str) -> String {
    let mut l = t.trim_start();
    for mark in ["- [ ] ", "- [x] ", "- ", "> "] {
        if let Some(x) = l.strip_prefix(mark) {
            l = x;
            break;
        }
    }
    let hashes = l.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') {
        l = &l[hashes + 1..];
    }
    let l = l.replace("**", "").replace("~~", "").replace('`', "");
    let mut out = String::new();
    let mut it = l.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && it.peek().is_some_and(char::is_ascii_punctuation) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Changes some of a note's words. How many times, and where what it said is kept.
pub fn swap(
    st: &Arc<Store>,
    home: &Path,
    roots: &Roots,
    n: &Note,
    w: &Swap,
) -> Result<(usize, Kept)> {
    if w.find.trim().is_empty() {
        return Err(db::value_error("find: the words to change"));
    }
    let target = n.name();
    if let Some(p) = save::now(st, &target)?.filter(|p| !n.sha.is_empty() && !p.state.is_empty()) {
        let tried = in_page(st, &target, &p, w)?;
        let done = if tried == 0 {
            let (find, with) = (unmarked(w.find), unmarked(w.with));
            if find.trim().is_empty() || find == w.find {
                0
            } else {
                let w = Swap {
                    find: &find,
                    with: &with,
                    every: w.every,
                };
                in_page(st, &target, &p, &w)?
            }
        } else {
            tried
        };
        how_many(done, w.every)?;
        return Ok((done, Kept::Page));
    }
    // (words added since are in the page's text, and the rest in the file)
    let page = save::now(st, &target)?;
    let body = files::body(n)?;
    let added = page.as_ref().map_or("", |p| tail(&p.text));
    let safe = md::escape(w.find);
    let find = if body.contains(w.find) || added.contains(w.find) {
        w.find
    } else {
        &safe
    };
    let times = body.matches(find).count() + added.matches(find).count();
    how_many(times, w.every)?;
    if body.contains(find) {
        files::put_words(st, home, roots, n, &body.replace(find, w.with))?;
    }
    if added.contains(find) {
        set_text(st, &target, &added.replace(find, w.with))?;
    }
    Ok((times, Kept::File))
}

/// What was added from outside, with the marks between.
fn tail(text: &str) -> &str {
    text.find(ADDED).map_or("", |i| &text[i..])
}

fn set_text(st: &Store, target: &str, text: &str) -> Result<()> {
    db::exec(
        st,
        "UPDATE pages SET text = ?, updated = ? WHERE target = ?",
        &[s(text), Py::Float(clock::time()), s(target)],
    )?;
    db::commit(st)
}

/// In the page, by the edits an editor would make, so one that's open takes them in. How many there are; nothing is
/// changed when that's none, or more than one and not every one is meant.
fn in_page(st: &Store, target: &str, p: &save::Now, w: &Swap) -> Result<usize> {
    let added = tail(&p.text).matches(w.find).count();
    let there = ydoc::count(&p.state, w.find)? + added;
    if there == 0 || (there > 1 && !w.every) {
        return Ok(there);
    }
    save::keep(st, target, p, true)?;
    st.with(|c| {
        // (read again: an editor may have saved since)
        let rows = c.all(
            "SELECT state, text FROM pages WHERE target = ?",
            &[s(target)],
        )?;
        let row = rows.first().map(|r| r.values.clone()).unwrap_or_default();
        let Some(Py::Bytes(state)) = row.first() else {
            return Ok(());
        };
        let text = match row.get(1) {
            Some(Py::Str(t)) => t.to_string(),
            _ => String::new(),
        };
        c.execute(
            "UPDATE pages SET state = ?, text = ?, updated = ? WHERE target = ?",
            &[
                Py::Bytes(ydoc::swapped(state, w.find, w.with)?),
                s(text.replace(w.find, w.with)),
                Py::Float(clock::time()),
                s(target),
            ],
        )?;
        c.commit()
    })?;
    Ok(there)
}

/// All of a note's words, anew (Markdown). A drawing has no words to write it from, so a note with one is left alone.
pub fn anew(st: &Arc<Store>, home: &Path, roots: &Roots, n: &Note, text: &str) -> Result<Kept> {
    let target = n.name();
    let page = save::now(st, &target)?;
    let kept = match &page {
        Some(p) if !n.sha.is_empty() && !p.state.is_empty() => {
            if ydoc::drawn(&p.state)? {
                return Err(db::value_error(
                    "This note has a drawing, which writing it anew would lose. Change some of its words instead (find and with).",
                ));
            }
            save::keep(st, &target, p, true)?;
            files::write_out(st, home, n)?;
            Kept::Page
        }
        _ => Kept::File,
    };
    let n = crate::tree::get(st, &target)?;
    files::put_words(st, home, roots, &n, text)?;
    if page.is_some() {
        save::become_(st, &target, &[], &n.title, "")?;
        crate::tree::set(st, n.id, "sha", Py::None)?;
    }
    Ok(kept)
}
