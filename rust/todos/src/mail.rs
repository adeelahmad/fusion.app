//! What email leaves the owner to do: something a person they know asks of them, or something they promise in a letter
//! of their own. Found by Catch up's rules (`fusion_catchup::cues`), so nothing leaves the computer. Each letter is
//! read once; who it's for is looked up as the list is shown, so naming an address later puts it right.
//!
//! A letter to a crowd, one from a company or one from an address that's nobody in People asks nothing of the owner.

use std::collections::HashMap;

use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_catalogue::{Store, clock};
use fusion_catchup::brief::{Who, in_words};
use fusion_catchup::cues;
use fusion_catchup::when::Day;
use fusion_config::Result;
use fusion_reads::db::{self, at};
use pycompat::{Dict, Py};
use serde_json::{Value, json};

/// The meta key a catalogue with these has.
pub const KEY: &str = "fusion_todo_mail";
/// Read again when this changes.
const RULES: i64 = 1;
/// How long a letter's asks stay in front, in days, after it came or after the day it names.
const FRESH: i64 = 45;
/// To more people than this, it's a notice.
const CROWD: i64 = 4;
/// How many letters one look reads.
const AT_ONCE: usize = 500;

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS todo_mail (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,  -- the email
  mine INTEGER NOT NULL,           -- 1: the owner promised it; 0: they were asked
  text TEXT NOT NULL,              -- what, in the words of the letter
  quote TEXT NOT NULL,             -- the sentence
  due TEXT,                        -- YYYY-MM-DD, when it names a day
  state TEXT NOT NULL DEFAULT 'found', -- found | kept (on the list) | done | no
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS todo_mail_resource ON todo_mail(resource_id);
CREATE TABLE IF NOT EXISTS todo_mail_reads (
  resource_id INTEGER PRIMARY KEY REFERENCES resources(id) ON DELETE CASCADE,
  rules INTEGER NOT NULL,          -- which rules read it
  at REAL NOT NULL);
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
    name: "fusion_todo_mail",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st)
}

/// The files' tables, then these (writers call this before they write).
fn ensure(st: &Store) -> Result<()> {
    fusion_resources::schema::ensure(st)?;
    SCHEMA.ensure(st).map(|_| ())
}

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

fn num(r: &Dict, k: &str) -> Option<i64> {
    db::i(at(r, k))
}

fn text(r: &Dict, k: &str) -> String {
    match at(r, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

/// Whether this catalogue has email with the people in it.
fn has_mail(st: &Store) -> Result<bool> {
    let n = db::one(
        st,
        "SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name IN \
         ('mail_people', 'mail_addresses', 'resources', 'resource_text')",
        &[],
    )?;
    Ok(n.and_then(|r| num(&r, "n")) == Some(4))
}

/// Email of the last weeks from someone in People that these rules haven't read, the newest first. None until the
/// owner's own voice is known: before that, who asks whom isn't.
fn unread(st: &Store, w: &Who, today: Day) -> Result<Vec<Dict>> {
    if w.me.is_empty() || !has_mail(st)? {
        return Ok(Vec::new());
    }
    let read = if SCHEMA.present(st)? {
        format!("AND r.id NOT IN (SELECT resource_id FROM todo_mail_reads WHERE rules = {RULES})")
    } else {
        String::new()
    };
    db::all(
        st,
        &format!(
            "SELECT r.id, date(r.dated, 'unixepoch', 'localtime') AS day FROM resources r \
             WHERE r.kind = 'email' AND r.state = 'ok' AND date(r.dated, 'unixepoch', 'localtime') >= ? {read} \
             AND EXISTS (SELECT 1 FROM resource_text x WHERE x.resource_id = r.id AND x.kind = 'body') \
             AND EXISTS (SELECT 1 FROM mail_people p JOIN mail_addresses a ON a.address = p.address \
             WHERE p.resource_id = r.id AND p.role = 'from' AND a.voice_id IS NOT NULL \
             AND COALESCE(a.how, '') != 'unlinked') ORDER BY r.dated DESC"
        ),
        &[Py::Str(Day(today.0 - FRESH).text())],
    )
}

/// How many letters weren't read yet.
pub fn waiting(st: &Store, w: &Who, today: Day) -> Result<usize> {
    Ok(unread(st, w, today)?.len())
}

/// Who a letter is between, when it's one that can leave the owner something to do.
struct Letter {
    /// From the owner.
    mine: bool,
    /// The other person's name.
    with: String,
}

/// Letters between the owner and someone they know, by the email's id.
fn letters(st: &Store, w: &Who, ids: &[i64]) -> Result<HashMap<i64, Letter>> {
    let mut by: HashMap<i64, Vec<Dict>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT p.resource_id AS id, p.role, COALESCE(NULLIF(a.name, ''), p.address) AS called, CASE WHEN COALESCE(a.how, '') = 'unlinked' THEN NULL ELSE a.voice_id END AS voice \
         FROM mail_people p LEFT JOIN mail_addresses a ON a.address = p.address \
         WHERE p.resource_id IN (SELECT value FROM json_each(?)) ORDER BY p.rowid",
        &[Py::Str(json!(ids).to_string())],
    )? {
        if let Some(id) = num(&r, "id") {
            by.entry(id).or_default().push(r);
        }
    }
    let name = |r: &Dict| {
        num(r, "voice")
            .filter(|v| !w.me.contains(v))
            .and_then(|v| w.names.get(&v))
            .cloned()
    };
    Ok(by
        .into_iter()
        .filter_map(|(id, people)| {
            let from = people.iter().find(|r| text(r, "role") == "from")?;
            let to: Vec<&Dict> = people
                .iter()
                .filter(|r| matches!(text(r, "role").as_str(), "to" | "cc"))
                .collect();
            if to.len() as i64 > CROWD {
                return None;
            }
            let mine = num(from, "voice").is_some_and(|v| w.me.contains(&v));
            let with = if mine {
                // (whoever they wrote to, in People or not)
                let first = to.first().map(|r| text(r, "called"));
                to.into_iter().find_map(name).or(first)?
            } else {
                name(from)?
            };
            Some((id, Letter { mine, with }))
        })
        .collect())
}

/// The letters not read yet, read: how many, and how many things to do were found. What the owner said of one stays.
pub fn read(st: &Store, w: &Who, today: Day) -> Result<(usize, usize)> {
    let list = unread(st, w, today)?;
    if list.is_empty() {
        return Ok((0, 0));
    }
    ensure(st)?;
    let list = &list[..list.len().min(AT_ONCE)];
    let ids: Vec<i64> = list.iter().filter_map(|r| num(r, "id")).collect();
    let between = letters(st, w, &ids)?;
    let mut found = 0;
    for r in list {
        let Some(id) = num(r, "id") else { continue };
        // (a notice to many has nothing for the owner, and is read all the same)
        let Some(l) = between.get(&id) else {
            put(st, id, false, &[])?;
            continue;
        };
        let mut asks = Vec::new();
        let body = db::all(
            st,
            "SELECT text FROM resource_text WHERE resource_id = ? AND kind = 'body' ORDER BY id",
            &[int(id)],
        )?;
        for b in &body {
            let own = fusion_mail::threads::without_quotes(&text(b, "text"));
            asks.extend(cues::in_letter(&own, l.mine, Day::parse(&text(r, "day"))));
        }
        found += put(st, id, l.mine, &asks)?;
    }
    Ok((list.len(), found))
}

fn put(st: &Store, id: i64, mine: bool, asks: &[cues::Found]) -> Result<usize> {
    let known: Vec<String> = db::all(
        st,
        "SELECT quote FROM todo_mail WHERE resource_id = ? AND state != 'found'",
        &[int(id)],
    )?
    .iter()
    .map(|r| text(r, "quote"))
    .collect();
    let now = Py::Float(clock::time());
    db::exec(
        st,
        "DELETE FROM todo_mail WHERE resource_id = ? AND state = 'found'",
        &[int(id)],
    )?;
    let mut n = 0;
    for a in asks.iter().filter(|a| !known.contains(&a.quote)) {
        db::exec(
            st,
            "INSERT INTO todo_mail(resource_id, mine, text, quote, due, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &[
                int(id),
                int(mine.into()),
                Py::Str(a.text.clone()),
                Py::Str(a.quote.clone()),
                a.due.map_or(Py::None, |d| Py::Str(d.text())),
                now.clone(),
                now.clone(),
            ],
        )?;
        n += 1;
    }
    db::exec(
        st,
        "INSERT INTO todo_mail_reads(resource_id, rules, at) VALUES (?, ?, ?) \
         ON CONFLICT(resource_id) DO UPDATE SET rules = excluded.rules, at = excluded.at",
        &[int(id), int(RULES), now],
    )?;
    db::commit(st)?;
    Ok(n)
}

/// What's in this state (`found`, `kept`, `done`), as lines of the list.
pub fn items(st: &Store, w: &Who, today: Day, state: &str) -> Result<Vec<Value>> {
    if !SCHEMA.present(st)? || !has_mail(st)? {
        return Ok(Vec::new());
    }
    let rows = db::all(
        st,
        "SELECT t.*, date(r.dated, 'unixepoch', 'localtime') AS day, COALESCE(NULLIF(r.title, ''), r.name) AS title, \
         r.dated FROM todo_mail t JOIN resources r ON r.id = t.resource_id WHERE t.state = ? AND r.state = 'ok' \
         ORDER BY t.due IS NULL, t.due, r.dated DESC, t.id LIMIT 400",
        &[Py::Str(state.into())],
    )?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| num(r, "resource_id")).collect();
    let between = letters(st, w, &ids)?;
    let mut out = Vec::new();
    for r in &rows {
        let due = Day::parse(&text(r, "due"));
        let last = due.or_else(|| Day::parse(&text(r, "day"))).unwrap_or(today);
        if state == "found" && today.0 - last.0 > FRESH {
            continue;
        }
        let resource = num(r, "resource_id").unwrap_or_default();
        let l = between.get(&resource);
        // found, but no longer from anyone the owner knows: what's kept stays as it was written
        if l.is_none() && state == "found" {
            continue;
        }
        let with = l.map(|l| l.with.as_str());
        let mine = num(r, "mine") == Some(1);
        out.push(json!({
            "ref": format!("email:{}", num(r, "id").unwrap_or_default()),
            "from": "email",
            "text": in_words(&text(r, "text"), !mine, due.is_some(), with.unwrap_or("them")),
            "due": due.map(Day::text),
            "done": if state == "done" { pycompat::to_json(at(r, "updated")) } else { Value::Null },
            "person": with,
            "quote": text(r, "quote"),
            "source": {
                "title": text(r, "title"),
                "href": format!("/resource/x{resource}"),
                "at": pycompat::to_json(at(r, "dated")),
            },
        }));
    }
    Ok(out)
}

pub fn set(st: &Store, id: i64, state: &str) -> Result<()> {
    let there = SCHEMA.present(st)?
        && db::one(st, "SELECT 1 FROM todo_mail WHERE id = ?", &[int(id)])?.is_some();
    if !there {
        return Err(db::lookup_error(
            "that isn't here any more: its email was deleted or read again",
        ));
    }
    db::exec(
        st,
        "UPDATE todo_mail SET state = ?, updated = ? WHERE id = ?",
        &[Py::Str(state.into()), Py::Float(clock::time()), int(id)],
    )?;
    db::commit(st)
}
