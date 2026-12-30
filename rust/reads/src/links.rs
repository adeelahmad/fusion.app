//! Anything links to anything (ADR-197). One place that knows how each kind of thing is written as a reference (`x12`,
//! `todo:4`), which page it opens, everywhere the owner can write a link, and so what any thing is linked with, read
//! both ways.
//!
//! A link is one of three things, and they read the same to a person:
//! - a mention, `[@Anna Lee](/graph/node/v5)`, in anything written: a comment, a to-do, a note on a home. It is kept in
//!   those words and nowhere else, so it can't go out of step with them ([`WRITTEN`]);
//! - a link in a page of notes, which the editor writes down as it saves (`page_links`);
//! - a pair linked by hand on a thing's page, kept once in `thing_links` (the catalogue extension `fusion_links`, made
//!   with the first one).
//!
//! A new kind of thing is a line in [`KINDS`] and its name in [`names`]. A new place to write is a line in [`WRITTEN`].

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, set};
use crate::py::{dict, int, s, str_or_empty};

// ------------------------------------------------------------------------------------------------ references and pages

/// What follows a kind's prefix.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Id {
    Number,
    Day,
    Words,
}

/// A kind of thing: how its reference begins, the page it opens (the id goes at the end), and what its id is.
struct Kind {
    prefix: &'static str,
    page: &'static str,
    id: Id,
    /// Other addresses that open the same thing, tried after `page`.
    also: &'static [&'static str],
}

const fn kind(
    prefix: &'static str,
    page: &'static str,
    id: Id,
    also: &'static [&'static str],
) -> Kind {
    Kind {
        prefix,
        page,
        id,
        also,
    }
}

/// Everything that can be linked to. `web/src/mention/refs.ts` has the same table.
const KINDS: [Kind; 18] = [
    kind("m", "/file/", Id::Number, &["/resource/m", "/notes/m"]),
    kind("x", "/resource/x", Id::Number, &["/notes/x"]),
    kind("v", "/graph/node/v", Id::Number, &["/notes/v"]),
    kind("e", "/graph/node/e", Id::Number, &["/notes/e"]),
    kind("c", "/collections/", Id::Number, &["/notes/c"]),
    kind("h", "/homes/", Id::Number, &[]),
    kind("d", "/datasets/", Id::Number, &[]),
    kind("tag:", "/tags/", Id::Words, &[]),
    kind("flow:", "/workflows/", Id::Words, &[]),
    kind("day:", "/day/", Id::Day, &[]),
    kind("todo:", "/todos/", Id::Number, &[]),
    // someone's birthday, or another day to remember (ADR-193)
    kind("date:", "/birthdays/", Id::Number, &[]),
    // a company in the contacts; a person's contact is the person (ADR-203)
    kind("contact:", "/contacts/k", Id::Number, &[]),
    // an email that isn't a file of its own; one that is, is that file (ADR-196)
    kind("mail:", "/inbox?id=", Id::Number, &[]),
    // (ADR-194)
    kind("folder:", "/files?folder=", Id::Number, &[]),
    // (ADR-220)
    kind("chat:", "/chats/", Id::Number, &[]),
    // an event of a calendar, by the short of its own name everywhere (ADR-202)
    kind("event:", "/calendar?event=", Id::Words, &[]),
    // a link of the graph: a page of notes can name it, but it opens nothing
    kind("r", "", Id::Number, &[]),
];

fn id_ok(id: &str, what: Id) -> bool {
    match what {
        Id::Number => {
            id.len() <= 18
                && !id.starts_with('0')
                && !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
        }
        Id::Day => {
            let b = id.as_bytes();
            b.len() == 10
                && b.iter().enumerate().all(|(i, c)| match i {
                    4 | 7 => *c == b'-',
                    _ => c.is_ascii_digit(),
                })
        }
        Id::Words => {
            !id.is_empty()
                && id.chars().count() <= 201
                && !id.contains('\n')
                && !id.starts_with(char::is_whitespace)
        }
    }
}

fn parts(r: &str) -> Option<(&'static Kind, &str)> {
    KINDS.iter().find_map(|k| {
        let id = r.strip_prefix(k.prefix)?;
        id_ok(id, k.id).then_some((k, id))
    })
}

/// Whether this names something: a recording (`m12`), a file (`x3`), a tag (`tag:to read`)...
pub fn is_ref(r: &str) -> bool {
    parts(r).is_some()
}

/// The page it opens, as a mention of it is written: `[@Anna Lee](/graph/node/v5)`.
pub fn path_of(r: &str) -> Option<String> {
    let (k, id) = parts(r)?;
    (!k.page.is_empty()).then(|| format!("{}{}", k.page, db::quote(id)))
}

/// `to%20read` as it was: the other way from [`db::quote`].
fn unquoted(t: &str) -> Option<String> {
    let mut out = Vec::with_capacity(t.len());
    let mut b = t.bytes();
    while let Some(c) = b.next() {
        out.push(if c == b'%' {
            let hex = |c: Option<u8>| {
                char::from(c?)
                    .to_digit(16)
                    .and_then(|n| u8::try_from(n).ok())
            };
            hex(b.next())? * 16 + hex(b.next())?
        } else {
            c
        });
    }
    String::from_utf8(out).ok()
}

/// What an address opens: `/file/12?t=30` is `m12`.
pub fn ref_of(path: &str) -> Option<String> {
    let path = path.split('#').next()?;
    let bare = path.split('?').next()?;
    KINDS.iter().find_map(|k| {
        std::iter::once(&k.page).chain(k.also).find_map(|page| {
            // (a page whose id is in its query keeps it)
            let id = if page.contains('?') {
                path.strip_prefix(*page)?.split('&').next()?
            } else if page.is_empty() {
                return None;
            } else {
                bare.strip_prefix(*page)?
            };
            let id = unquoted(id)?;
            id_ok(&id, k.id).then(|| format!("{}{id}", k.prefix))
        })
    })
}

/// The things mentioned in what's written, in order, each once: `[@Anna](/graph/node/v5)`, and an email's
/// `<a href="/graph/node/v5">`.
pub fn mentioned(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in text.match_indices('/') {
        let before = &text[..i];
        let end = if before.ends_with("](") {
            text[i..].find([')', ' ', '\n'])
        } else if before.ends_with("href=\"") {
            text[i..].find('"')
        } else {
            continue;
        };
        if let Some(r) = end.and_then(|e| ref_of(&text[i..i + e]))
            && !out.contains(&r)
        {
            out.push(r);
        }
    }
    out
}

/// What a mention of any of `refs` looks like in what's written, up to where its address ends.
fn needles(refs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for (k, id) in refs.iter().filter_map(|r| parts(r)) {
        for page in std::iter::once(&k.page)
            .chain(k.also)
            .filter(|p| !p.is_empty())
        {
            let path = format!("{page}{}", db::quote(id));
            let ends = if page.contains('?') {
                ["&", "#"]
            } else {
                ["?", "#"]
            };
            out.push(format!("]({path})"));
            out.push(format!("href=\"{path}\""));
            for e in ends {
                out.push(format!("]({path}{e}"));
                out.push(format!("href=\"{path}{e}"));
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------ where people write

/// A place the owner writes: the tables it needs, and its rows as `ref` (what was written on), `href` (where it opens,
/// when that's more than the thing's own page), `text` and `at`. `what` is what such writing is called.
struct Written {
    what: &'static str,
    needs: &'static [&'static str],
    sql: &'static str,
}

const WRITTEN: [Written; 14] = [
    // (a caption: a video's own, or what the person set on a picture)
    Written {
        what: "caption",
        needs: &["media"],
        sql: "SELECT 'm' || id AS ref, '/file/' || id AS href, description AS text, 0 AS at FROM media",
    },
    Written {
        what: "caption",
        needs: &["resource_facts"],
        sql: "SELECT 'x' || resource_id AS ref, NULL AS href, json_extract(data, '$.description') AS text, at \
              FROM resource_facts WHERE source = 'user' AND instr(data, '](/') > 0",
    },
    Written {
        what: "comment",
        needs: &["notes"],
        sql: "SELECT 'm' || media_id AS ref, '/file/' || media_id || CASE WHEN t > 0 THEN '?t=' || CAST(t AS INTEGER) \
              ELSE '' END AS href, text, COALESCE(updated, created) AS at FROM notes",
    },
    Written {
        what: "comment",
        needs: &["media"],
        sql: "SELECT 'm' || id AS ref, '/file/' || id AS href, notes AS text, 0 AS at FROM media",
    },
    Written {
        what: "comment",
        needs: &["resource_comments", "resource_highlights"],
        sql: "SELECT 'x' || h.resource_id AS ref, '/resource/x' || h.resource_id || '?highlight=' || h.id AS href, \
              c.text, COALESCE(c.updated, c.created) AS at FROM resource_comments c \
              JOIN resource_highlights h ON h.id = c.highlight_id",
    },
    Written {
        what: "to-do",
        needs: &["todos"],
        sql: "SELECT 'todo:' || id AS ref, NULL AS href, text, updated AS at FROM todos WHERE deleted IS NULL",
    },
    Written {
        what: "note",
        needs: &["homes"],
        sql: "SELECT 'h' || id AS ref, NULL AS href, note AS text, COALESCE(updated, created) AS at FROM homes",
    },
    Written {
        what: "description",
        needs: &["collections"],
        sql: "SELECT 'c' || id AS ref, NULL AS href, description AS text, COALESCE(updated, created) AS at \
              FROM collections",
    },
    Written {
        what: "note",
        needs: &["papers"],
        sql: "SELECT 'x' || resource_id AS ref, NULL AS href, note AS text, updated AS at FROM papers \
              WHERE state = 'filed'",
    },
    Written {
        what: "promise",
        needs: &["catchup_items"],
        sql: "SELECT 'v' || voice_id AS ref, NULL AS href, text, due AS at FROM catchup_items \
              WHERE source = 'owner' AND voice_id IS NOT NULL",
    },
    Written {
        what: "note",
        needs: &["kg_entities"],
        sql: "SELECT CASE WHEN voice_id IS NULL THEN 'e' || id ELSE 'v' || voice_id END AS ref, NULL AS href, \
              notes AS text, updated AS at FROM kg_entities",
    },
    Written {
        what: "note",
        needs: &["person_dates"],
        sql: "SELECT 'date:' || id AS ref, NULL AS href, note AS text, 0 AS at FROM person_dates",
    },
    Written {
        what: "event",
        needs: &["calendar_events"],
        sql: "SELECT 'event:' || id AS ref, '/calendar?day=' || day || '&event=' || id AS href, notes AS text, \
              start AS at FROM calendar_events",
    },
    // (what was sent has the name alone; what was written, kept here, has the link)
    Written {
        what: "email",
        needs: &["mail_drafts"],
        sql: "SELECT 'mail:' || sent_id AS ref, NULL AS href, html AS text, updated AS at FROM mail_drafts \
              WHERE sent_id IS NOT NULL",
    },
];

pub(crate) fn table(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[s(name)],
    )?
    .is_some())
}

fn there(st: &Store, w: &Written) -> Result<bool> {
    for t in w.needs {
        if !table(st, t)? {
            return Ok(false);
        }
    }
    Ok(true)
}

// ------------------------------------------------------------------------------------------------ linked by hand

/// The meta key a catalogue with links made by hand has.
pub const KEY: &str = "fusion_links";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS thing_links (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  a TEXT NOT NULL, b TEXT NOT NULL,      -- two references (x12, v5, todo:4); a link has no direction
  created REAL NOT NULL,
  UNIQUE (a, b));
CREATE INDEX IF NOT EXISTS thing_links_b ON thing_links(b);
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
    name: "fusion_links",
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

// ------------------------------------------------------------------------------------------------ one thing, many names

fn number(r: &str, prefix: &str) -> Option<i64> {
    r.strip_prefix(prefix)?.parse().ok()
}

/// The one reference a thing goes by here: a name in the graph that is a person is the person, an email kept as a file
/// is the file, a recording's file is the recording.
fn canon(st: &Store, r: &str) -> Result<String> {
    let mut r = r.to_string();
    if let Some(id) = number(&r, "mail:")
        && table(st, "mail_inbox")?
        && let Some(x) = one_id(
            st,
            "SELECT resource_id AS id FROM mail_inbox WHERE id = ?",
            id,
        )?
    {
        r = format!("x{x}");
    }
    if let Some(id) = number(&r, "x")
        && table(st, "resources")?
        && let Some(m) = one_id(st, "SELECT media_id AS id FROM resources WHERE id = ?", id)?
    {
        return Ok(format!("m{m}"));
    }
    if let Some(id) = number(&r, "e") {
        // joined with another name since: the one that was kept
        let mut id = id;
        for _ in 0..10 {
            if one_id(st, "SELECT id FROM kg_entities WHERE id = ?", id)?.is_some() {
                break;
            }
            let Some(kept) = one_id(
                st,
                "SELECT kept AS id FROM kg_merges WHERE undone IS NULL AND json_valid(data) AND \
                 json_extract(data, '$.entity.id') = ? ORDER BY id DESC LIMIT 1",
                id,
            )?
            else {
                break;
            };
            id = kept;
        }
        return Ok(
            match one_id(
                st,
                "SELECT voice_id AS id FROM kg_entities WHERE id = ?",
                id,
            )? {
                Some(v) => format!("v{v}"),
                None => format!("e{id}"),
            },
        );
    }
    Ok(r)
}

fn one_id(st: &Store, sql: &str, id: i64) -> Result<Option<i64>> {
    Ok(db::one(st, sql, &[int(id)])?.and_then(|r| db::i(at(&r, "id"))))
}

/// Every reference that means this thing, itself first.
fn same(st: &Store, r: &str) -> Result<Vec<String>> {
    let mut out = vec![r.to_string()];
    let mut more = |prefix: &str, sql: &str, id: i64| -> Result<()> {
        for row in db::all(st, sql, &[int(id)])? {
            if let Some(n) = db::i(at(&row, "id")) {
                let r = format!("{prefix}{n}");
                if !out.contains(&r) {
                    out.push(r);
                }
            }
        }
        Ok(())
    };
    if let Some(id) = number(r, "v") {
        more("e", "SELECT id FROM kg_entities WHERE voice_id = ?", id)?;
    }
    if let Some(id) = number(r, "m")
        && table(st, "resources")?
    {
        more("x", "SELECT id FROM resources WHERE media_id = ?", id)?;
    }
    if let Some(id) = number(r, "x")
        && table(st, "mail_inbox")?
    {
        more(
            "mail:",
            "SELECT id FROM mail_inbox WHERE resource_id = ?",
            id,
        )?;
    }
    let names: Vec<i64> = out.iter().filter_map(|r| number(r, "e")).collect();
    for id in names {
        for row in db::all(
            st,
            "SELECT json_extract(data, '$.entity.id') AS id FROM kg_merges WHERE kept = ? AND undone IS NULL \
             AND json_valid(data)",
            &[int(id)],
        )? {
            if let Some(n) = db::i(at(&row, "id")) {
                out.push(format!("e{n}"));
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ what they're called

/// The names of the kinds [`crate::fieldsets::resolve`] doesn't have among its own: homes, datasets, to-dos, days...
pub(crate) fn names(st: &Store, refs: &[String], out: &mut IndexMap<String, Py>) -> Result<()> {
    let mut by: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for r in refs {
        let Some((k, id)) = parts(r) else { continue };
        if out.contains_key(r) {
            continue;
        }
        let href = path_of(r).unwrap_or_default();
        match k.prefix {
            "event:" => {
                let row = if table(st, "calendar_events")? {
                    db::one(
                        st,
                        "SELECT title FROM calendar_events WHERE id = ?",
                        &[s(id)],
                    )?
                } else {
                    None
                };
                if let Some(e) = row {
                    let name = crate::pages::plain(&str_or_empty(at(&e, "title")));
                    out.insert(r.clone(), named(r, "event", s(name), href));
                }
            }
            "tag:" | "flow:" | "day:" => {
                let what = match k.prefix {
                    "tag:" => "tag",
                    "flow:" => "workflow",
                    _ => "day",
                };
                out.insert(r.clone(), named(r, what, s(id), href));
            }
            p => {
                if let Ok(n) = id.parse() {
                    by.entry(p).or_default().push(n);
                }
            }
        }
    }
    for (prefix, needs, what, sql) in [
        ("h", "homes", "home", "SELECT id, name FROM homes WHERE id"),
        (
            "d",
            "datasets",
            "dataset",
            "SELECT id, title AS name FROM datasets WHERE id",
        ),
        (
            "todo:",
            "todos",
            "todo",
            "SELECT id, text AS name FROM todos WHERE deleted IS NULL AND id",
        ),
        (
            "date:",
            "person_dates",
            "date",
            "SELECT d.id, CASE WHEN d.kind = 'birthday' THEN COALESCE(v.name, d.name, 'Someone') || '’s birthday' \
             WHEN d.kind = 'anniversary' THEN COALESCE(v.name, 'Someone') || '’s anniversary' \
             ELSE COALESCE(NULLIF(d.name, ''), 'A day to remember') || COALESCE(' (' || v.name || ')', '') END AS name FROM person_dates d \
             LEFT JOIN voices v ON v.id = d.voice_id WHERE d.id",
        ),
        (
            "contact:",
            "contact_cards",
            "contact",
            "SELECT id, name FROM contact_cards WHERE gone IS NULL AND id",
        ),
        (
            "mail:",
            "mail_inbox",
            "mail",
            "SELECT id, COALESCE(NULLIF(subject, ''), 'Email with no subject') AS name FROM mail_inbox WHERE id",
        ),
        (
            "chat:",
            "chats",
            "chat",
            "SELECT id, COALESCE(NULLIF(title, ''), 'A chat') AS name FROM chats WHERE id",
        ),
        (
            "folder:",
            "files_folders",
            "folder",
            "SELECT id, path AS name FROM files_folders WHERE id",
        ),
    ] {
        let Some(ids) = by.get(prefix) else { continue };
        if !table(st, needs)? {
            continue;
        }
        for row in db::all(
            st,
            &format!("{sql} IN (SELECT value FROM json_each(?))"),
            &[s(db::ids_json(ids))],
        )? {
            let r = format!("{prefix}{}", at(&row, "id").to_str());
            let mut name = crate::pages::plain(&str_or_empty(at(&row, "name")));
            if prefix == "folder:" {
                name = name
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
            }
            let href = path_of(&r).unwrap_or_default();
            out.insert(r.clone(), named(&r, what, s(name), href));
        }
    }
    Ok(())
}

fn named(r: &str, kind: &str, name: Py, href: String) -> Py {
    dict([
        ("ref", s(r)),
        ("kind", s(kind)),
        ("name", name),
        ("href", s(href)),
    ])
}

// ------------------------------------------------------------------------------------------------ what's linked with it

/// The most things listed.
const MOST: usize = 200;

/// Another thing this one is linked with, as it was come upon.
#[derive(Default)]
struct Link {
    href: Option<String>,
    /// What it's written in: a comment, a to-do (none: linked by hand, or only mentioned here).
    what: Option<&'static str>,
    said: String,
    /// It links here; else only this thing links to it.
    from: bool,
    /// Linked by hand, so it can be taken off by hand.
    mine: bool,
}

/// Everything linked with this, each thing once: what mentions it, the latest first, then what was linked by hand, then
/// what it mentions itself. Numbers kept hidden (ADR-148) aren't in the words shown.
pub fn of(st: &Store, r: &str) -> Result<Py> {
    if path_of(r).is_none() {
        return Err(db::value_error(
            "of: what to look at, such as x12 (a file), v5 (a person) or todo:4",
        ));
    }
    let me = canon(st, r)?;
    let mine = same(st, &me)?;
    let refs = s(pycompat::json_dumps(&crate::py::strs(&mine), false).unwrap_or_default());
    let mut found: IndexMap<String, Link> = IndexMap::new();
    let mut add = |other: &str, l: Link| -> Result<()> {
        let other = canon(st, other)?;
        if other == me || mine.contains(&other) {
            return Ok(());
        }
        let was = found.entry(other).or_default();
        was.mine |= l.mine;
        was.from |= l.from;
        if was.what.is_none() && l.what.is_some() {
            (was.href, was.what, was.said) = (l.href, l.what, l.said);
        }
        Ok(())
    };

    // what's written on other things
    let looks =
        s(pycompat::json_dumps(&crate::py::strs(&needles(&mine)), false).unwrap_or_default());
    let mut written = Vec::new();
    for w in &WRITTEN {
        if !there(st, w)? {
            continue;
        }
        for row in db::all(
            st,
            &format!(
                "SELECT * FROM ({}) w WHERE instr(w.text, '/') > 0 AND EXISTS \
                 (SELECT 1 FROM json_each(?) j WHERE instr(w.text, j.value) > 0) ORDER BY w.at DESC LIMIT {MOST}",
                w.sql
            ),
            std::slice::from_ref(&looks),
        )? {
            written.push((
                crate::py::number(at(&row, "at")).unwrap_or_default(),
                w.what,
                row,
            ));
        }
    }
    written.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, what, row) in written {
        add(
            &at(&row, "ref").to_str(),
            Link {
                href: Some(str_or_empty(at(&row, "href"))).filter(|h| !h.is_empty()),
                what: Some(what),
                said: said(&at(&row, "text").to_str()),
                from: true,
                mine: false,
            },
        )?;
    }
    // pages of notes, whatever they are the notes of
    for row in db::all(
        st,
        "SELECT l.target, p.title FROM page_links l LEFT JOIN pages p ON p.target = l.target \
         WHERE l.ref IN (SELECT value FROM json_each(?)) ORDER BY p.updated DESC, l.target LIMIT 200",
        std::slice::from_ref(&refs),
    )? {
        let target = at(&row, "target").to_str();
        add(
            &target,
            Link {
                href: Some(format!("/notes/{target}")),
                what: Some("notes"),
                said: said(&str_or_empty(at(&row, "title"))),
                from: true,
                mine: false,
            },
        )?;
    }
    if SCHEMA.present(st)? {
        for row in db::all(
            st,
            "SELECT CASE WHEN a IN (SELECT value FROM json_each(?1)) THEN b ELSE a END AS other FROM thing_links \
             WHERE a IN (SELECT value FROM json_each(?1)) OR b IN (SELECT value FROM json_each(?1)) \
             ORDER BY created DESC, id DESC LIMIT 200",
            std::slice::from_ref(&refs),
        )? {
            add(
                &at(&row, "other").to_str(),
                Link {
                    mine: true,
                    ..Link::default()
                },
            )?;
        }
    }
    // what's written on this one
    for w in &WRITTEN {
        if !there(st, w)? {
            continue;
        }
        for row in db::all(
            st,
            &format!(
                "SELECT text FROM ({}) w WHERE w.ref IN (SELECT value FROM json_each(?)) AND instr(w.text, '/') > 0 \
                 LIMIT {MOST}",
                w.sql
            ),
            std::slice::from_ref(&refs),
        )? {
            for other in mentioned(&at(&row, "text").to_str()) {
                add(&other, Link::default())?;
            }
        }
    }
    for row in db::all(
        st,
        "SELECT ref FROM page_links WHERE target IN (SELECT value FROM json_each(?)) ORDER BY rowid LIMIT 200",
        std::slice::from_ref(&refs),
    )? {
        add(&at(&row, "ref").to_str(), Link::default())?;
    }

    let others: Vec<String> = found.keys().cloned().collect();
    let names = crate::fieldsets::resolve(st, &others)?;
    let mut links = Vec::new();
    for (other, l) in found {
        // what's gone since isn't shown; the link stays, so it's there again when the thing is
        let Some(Py::Dict(n)) = names.get(&other) else {
            continue;
        };
        let mut d = n.clone();
        let name = shown(&str_or_empty(at(&d, "name")));
        set(&mut d, "name", s(name));
        if let Some(h) = l.href {
            set(&mut d, "href", s(h));
        }
        if at(&d, "href").truthy() {
            set(&mut d, "what", l.what.map_or(Py::None, s));
            set(&mut d, "said", s(l.said));
            set(&mut d, "from", Py::Bool(l.from));
            set(&mut d, "mine", Py::Bool(l.mine));
            links.push(Py::Dict(d));
        }
        if links.len() == MOST {
            break;
        }
    }
    Ok(dict([("of", s(me)), ("links", Py::List(links))]))
}

fn shown(t: &str) -> String {
    fusion_config::screen::text(t).unwrap_or_else(|| t.to_string())
}

/// An email's words, without its tags.
fn words_of(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    for (i, piece) in html.split('<').enumerate() {
        let words = match piece.split_once('>') {
            Some((tag, rest)) if i > 0 => {
                // (a new line is a space; a link or bold in a word isn't)
                let name = tag.trim_start_matches('/');
                let name = name.split([' ', '/']).next().unwrap_or_default();
                if matches!(name, "p" | "div" | "br" | "li") {
                    out.push(' ');
                }
                rest
            }
            _ => piece,
        };
        out.push_str(words);
    }
    for (code, c) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&amp;", "&"),
    ] {
        out = out.replace(code, c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn said(text: &str) -> String {
    // (screened whole: a number cut short is still a number)
    shown(&if text.contains("href=\"/") {
        words_of(text)
    } else {
        crate::pages::plain(text)
    })
    .chars()
    .take(160)
    .collect()
}

// ------------------------------------------------------------------------------------------------ linking by hand

/// The two things a link is between, in the order they're kept; both must be there.
fn pair(st: &Store, d: &Dict) -> Result<(String, String)> {
    let one = |k: &str| -> Result<String> {
        let r = str_or_empty(at(d, k)).trim().to_string();
        // (an address is as good as a reference: it's what a person copies)
        let r = if r.starts_with('/') {
            ref_of(&r).unwrap_or(r)
        } else {
            r
        };
        if path_of(&r).is_none() {
            return Err(db::value_error(format!(
                "{k}: what to link, such as x12 (a file), v5 (a person) or todo:4"
            )));
        }
        canon(st, &r)
    };
    let (a, b) = (one("a")?, one("b")?);
    if a == b {
        return Err(db::value_error(
            "These are the same thing. Pick something else to link.",
        ));
    }
    Ok(if a < b { (a, b) } else { (b, a) })
}

/// Links two things: `{a, b}`. Linked already, they stay so. Both, by name.
pub fn link(st: &Store, d: &Dict) -> Result<Py> {
    let (a, b) = pair(st, d)?;
    let names = crate::fieldsets::resolve(st, &[a.clone(), b.clone()])?;
    let named = |r: &str| {
        names
            .get(r)
            .cloned()
            .ok_or_else(|| db::lookup_error(format!("{r} isn't in Fusion any more")))
    };
    let (na, nb) = (named(&a)?, named(&b)?);
    SCHEMA.ensure(st)?;
    db::exec(
        st,
        "INSERT OR IGNORE INTO thing_links(a, b, created) VALUES (?, ?, ?)",
        &[s(a), s(b), Py::Float(crate::graph::now())],
    )?;
    db::commit(st)?;
    Ok(dict([("linked", Py::Bool(true)), ("a", na), ("b", nb)]))
}

/// Takes a link made by hand off again. What's written stays: a mention goes when its words do.
pub fn unlink(st: &Store, d: &Dict) -> Result<Py> {
    let (a, b) = pair(st, d)?;
    if SCHEMA.present(st)? {
        for a in same(st, &a)? {
            for b in same(st, &b)? {
                db::exec(
                    st,
                    "DELETE FROM thing_links WHERE (a = ?1 AND b = ?2) OR (a = ?2 AND b = ?1)",
                    &[s(a.clone()), s(b)],
                )?;
            }
        }
        db::commit(st)?;
    }
    Ok(dict([
        ("linked", Py::Bool(false)),
        ("a", s(a)),
        ("b", s(b)),
    ]))
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
