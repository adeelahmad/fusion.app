//! People are the hub: an email's senders and recipients point to the same person record as voices and faces (a
//! `voices` row, which the graph's person entities point to), never a second identity system.
//!
//! The catalogue extension `fusion_mail`:
//! - `mail_addresses`: each address seen, the name it went by last, and the person it is: `named` by the user, or
//!   `matched` by Fusion when its display name is exactly a person's name; `unlinked` when the user said it isn't
//!   them (never matched again).
//! - `mail_people`: who was in each email, and in which header.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Column, Extension, Schema, Step as SchemaStep};
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::parse::Email;

pub const KEY: &str = "fusion_mail";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS mail_addresses (
  address TEXT PRIMARY KEY,           -- lower case
  name TEXT,                          -- the display name it went by last
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL,  -- the person
  how TEXT,                           -- named (by the user) | matched (by name) | unlinked (the user said no)
  messages INTEGER NOT NULL DEFAULT 0,
  first_seen REAL, last_seen REAL);
CREATE INDEX IF NOT EXISTS mail_addresses_voice ON mail_addresses(voice_id);
CREATE TABLE IF NOT EXISTS mail_people (
  resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  address TEXT NOT NULL,
  role TEXT NOT NULL,                 -- from | to | cc | bcc | reply_to
  PRIMARY KEY (resource_id, address, role));
CREATE INDEX IF NOT EXISTS mail_people_address ON mail_people(address);
"#;

/// v2: the Inbox (ADR-122): every message an account took, relevant or held back, with what the rules said; a
/// relevant one (or one the user imported) has its resource. A held-back message is only this row and its file.
const V2: &str = r#"
CREATE TABLE IF NOT EXISTS mail_inbox (
  id INTEGER PRIMARY KEY,
  account TEXT NOT NULL,              -- the account's id ('' for an email that came another way)
  path TEXT NOT NULL UNIQUE,          -- the message's file
  url TEXT,                           -- imap://user@host/mailbox;UIDVALIDITY=v/;UID=u
  size INTEGER,
  message_id TEXT, subject TEXT, from_address TEXT, from_name TEXT, dated REAL,
  attachments TEXT,                   -- JSON [{name, mime, size}]
  bulk INTEGER NOT NULL DEFAULT 0,
  relevant INTEGER NOT NULL,          -- 1: the rules took it in; 0: held back
  reasons TEXT,                       -- JSON: why, in plain words
  resource_id INTEGER REFERENCES resources(id) ON DELETE SET NULL,
  at REAL);
CREATE INDEX IF NOT EXISTS mail_inbox_dated ON mail_inbox(relevant, dated);
CREATE INDEX IF NOT EXISTS mail_inbox_resource ON mail_inbox(resource_id);
"#;

/// v4: conversations ([`crate::threads`]): each message id seen (a message's own, and the ones it answers) and the
/// thread it's in.
const V4: &str = r#"
CREATE TABLE IF NOT EXISTS mail_threads (
  message_id TEXT PRIMARY KEY,        -- without its < >
  thread INTEGER NOT NULL);           -- the first message's mail_inbox.id
CREATE INDEX IF NOT EXISTS mail_threads_thread ON mail_threads(thread);
CREATE INDEX IF NOT EXISTS mail_inbox_message ON mail_inbox(message_id);
"#;

const V5: &str = "CREATE INDEX IF NOT EXISTS mail_inbox_thread ON mail_inbox(thread);";

/// v6: the whole mailbox (ADR-196). `mail_folders`: an account's folders as last seen; `mail_places`: which folders each
/// message is in (a Gmail message has several; a `uid` below 0 is a move that the server hasn't confirmed);
/// `mail_ops`: what the person did that the server hasn't been told yet; `mail_drafts`: letters being written, waiting
/// to go, and gone; `mail_words`: every message's words.
const V6: &str = r#"
CREATE TABLE IF NOT EXISTS mail_folders (
  account TEXT NOT NULL,
  name TEXT NOT NULL,                 -- as the server names it
  shown TEXT NOT NULL,                -- in plain letters
  role TEXT,                          -- inbox | sent | drafts | archive | all | junk | trash | flagged (NULL: their own)
  uid_validity INTEGER, uid_next INTEGER, messages INTEGER, unseen INTEGER,
  waiting INTEGER NOT NULL DEFAULT 0, -- messages there that aren't here yet
  looked REAL, looked_all REAL,
  PRIMARY KEY (account, name));
CREATE TABLE IF NOT EXISTS mail_places (
  account TEXT NOT NULL,
  folder TEXT NOT NULL,
  uid_validity INTEGER NOT NULL,
  uid INTEGER NOT NULL,
  inbox_id INTEGER,                   -- the message (NULL: left on the server: too big, or not from a sender allowed)
  PRIMARY KEY (account, folder, uid_validity, uid));
CREATE INDEX IF NOT EXISTS mail_places_message ON mail_places(inbox_id);
CREATE TABLE IF NOT EXISTS mail_ops (
  id INTEGER PRIMARY KEY,
  account TEXT NOT NULL,
  inbox_id INTEGER NOT NULL,
  what TEXT NOT NULL,                 -- read | unread | star | unstar | move | delete | append
  folder TEXT NOT NULL,               -- where the message is
  uid_validity INTEGER, uid INTEGER,  -- (NULL: found by its Message-ID)
  target TEXT,                        -- where it goes (move)
  at REAL NOT NULL, tries INTEGER NOT NULL DEFAULT 0, doing INTEGER NOT NULL DEFAULT 0, error TEXT);
CREATE INDEX IF NOT EXISTS mail_ops_message ON mail_ops(inbox_id);
CREATE TABLE IF NOT EXISTS mail_drafts (
  id INTEGER PRIMARY KEY,
  account TEXT NOT NULL,
  mode TEXT NOT NULL,                 -- new | reply | all | forward | draft
  about INTEGER,                      -- the message it answers, forwards or carries on (mail_inbox.id)
  to_list TEXT NOT NULL DEFAULT '', cc_list TEXT NOT NULL DEFAULT '', bcc_list TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  html TEXT NOT NULL DEFAULT '', text TEXT NOT NULL DEFAULT '',
  quoted TEXT NOT NULL DEFAULT '',    -- the message below it (HTML), sent under what was written
  files TEXT NOT NULL DEFAULT '[]',   -- JSON [{name, mime, size, path}]
  state TEXT NOT NULL DEFAULT 'draft',-- draft | waiting | sending | sent | failed | unsure
  send_at REAL, error TEXT, message_id TEXT,
  sent_id INTEGER,                    -- the sent message (mail_inbox.id)
  created REAL NOT NULL, updated REAL NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS mail_words USING fts5(
  subject, people, body, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');
"#;

const V7: &str = r#"
CREATE INDEX IF NOT EXISTS mail_inbox_unread ON mail_inbox(seen) WHERE seen = 0;
CREATE INDEX IF NOT EXISTS mail_inbox_words ON mail_inbox(indexed) WHERE indexed IS NULL;
"#;

const V10: &str = r#"
CREATE INDEX IF NOT EXISTS mail_inbox_nudge ON mail_inbox(nudge) WHERE nudge IS NOT NULL;
CREATE INDEX IF NOT EXISTS mail_inbox_muted ON mail_inbox(thread) WHERE muted = 1;
"#;

const STEPS: &[SchemaStep] = &[
    SchemaStep {
        version: 1,
        sql: V1,
        tolerate: false,
    },
    SchemaStep {
        version: 2,
        sql: V2,
        tolerate: false,
    },
    SchemaStep {
        version: 3,
        sql: "",
        tolerate: false,
    },
    SchemaStep {
        version: 4,
        sql: V4,
        tolerate: false,
    },
    // (v4's column is there only once its step is done)
    SchemaStep {
        version: 5,
        sql: V5,
        tolerate: false,
    },
    SchemaStep {
        version: 6,
        sql: V6,
        tolerate: false,
    },
    SchemaStep {
        version: 7,
        sql: V7,
        tolerate: false,
    },
    // ("important" is a column: ADR-199)
    SchemaStep {
        version: 8,
        sql: "",
        tolerate: false,
    },
    // (ADR-204: columns; the index of the few that have one comes once they're there)
    SchemaStep {
        version: 9,
        sql: "",
        tolerate: false,
    },
    SchemaStep {
        version: 10,
        sql: V10,
        tolerate: false,
    },
];

/// v3: when the user said to leave a held-back message out (To review stops asking about it). v4: its thread. v6: read
/// (NULL: from before this was kept, so read), starred, back in the Inbox at, its first words, who it's to, when it
/// left the server, and whether its words are in `mail_words`. v8: whether it's important (NULL: not looked at yet), why
/// (a JSON list, in plain words) and who said so: `rules`, `you`, or `again` (the rules changed: to be looked at again).
/// v9: muted (its conversation's answers skip the inbox), looked at by the rules at, back in the inbox when nobody has
/// answered by, and the code in it to type somewhere; on a draft, how many days to wait for an answer.
const COLUMNS: &[Column] = &[
    (3, "mail_inbox", "left_out", "REAL"),
    (4, "mail_inbox", "thread", "INTEGER"),
    (6, "mail_inbox", "seen", "INTEGER"),
    (6, "mail_inbox", "starred", "INTEGER NOT NULL DEFAULT 0"),
    (6, "mail_inbox", "snoozed", "REAL"),
    (6, "mail_inbox", "snippet", "TEXT"),
    (6, "mail_inbox", "people", "TEXT"),
    (6, "mail_inbox", "gone", "REAL"),
    (6, "mail_inbox", "indexed", "INTEGER"),
    (8, "mail_inbox", "important", "INTEGER"),
    (8, "mail_inbox", "important_why", "TEXT"),
    (8, "mail_inbox", "important_by", "TEXT"),
    (9, "mail_inbox", "muted", "INTEGER"),
    (9, "mail_inbox", "ruled", "REAL"),
    (9, "mail_inbox", "nudge", "REAL"),
    (9, "mail_inbox", "code", "TEXT"),
    (9, "mail_drafts", "remind", "INTEGER"),
];

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: STEPS,
    columns: COLUMNS,
};

pub const TABLES: [&str; 9] = [
    "mail_addresses",
    "mail_people",
    "mail_inbox",
    "mail_threads",
    "mail_folders",
    "mail_places",
    "mail_ops",
    "mail_drafts",
    "mail_words",
];

pub const EXTENSION: Extension = Extension {
    name: "fusion_mail",
    marker: KEY,
    ensure: ensure_for_salvage,
};

/// What the program does as it starts: salvage learns the extension. Touches no file.
pub fn register() {
    fusion_catalogue::extend::register(EXTENSION);
}

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The tables made (after fusion-resources', whose `resources` they point at): the version.
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_resources::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// Who was in this email, kept (replacing what was kept for it before); each address's name and count brought up to
/// date, and an address not yet linked to anyone linked to the person whose name is exactly its display name. The
/// people it names, as `[{address, name, person, role}]`.
pub fn record(st: &Store, resource_id: i64, email: &Email) -> Result<Vec<Value>> {
    ensure(st)?;
    let t = email.date.map_or_else(now, |d| d as f64);
    db::exec(
        st,
        "DELETE FROM mail_people WHERE resource_id = ?",
        &[int(resource_id)],
    )?;
    let everyone = email.everyone();
    for (role, who) in &everyone {
        db::exec(
            st,
            "INSERT OR IGNORE INTO mail_people(resource_id, address, role) VALUES (?, ?, ?)",
            &[int(resource_id), text(&who.address), text(role)],
        )?;
        db::exec(
            st,
            "INSERT INTO mail_addresses(address, name, first_seen, last_seen) VALUES (?, ?, ?, ?) \
             ON CONFLICT(address) DO UPDATE SET name = COALESCE(excluded.name, name), \
             first_seen = MIN(COALESCE(first_seen, excluded.first_seen), excluded.first_seen), \
             last_seen = MAX(COALESCE(last_seen, excluded.last_seen), excluded.last_seen)",
            &[
                text(&who.address),
                who.name.as_deref().map_or(Py::None, text),
                Py::Float(t),
                Py::Float(t),
            ],
        )?;
        db::exec(
            st,
            "UPDATE mail_addresses SET messages = \
             (SELECT COUNT(DISTINCT resource_id) FROM mail_people WHERE address = ?) WHERE address = ?",
            &[text(&who.address), text(&who.address)],
        )?;
        if let Some(name) = &who.name {
            db::exec(
                st,
                "UPDATE mail_addresses SET voice_id = (SELECT id FROM voices WHERE name = ? COLLATE NOCASE), \
                 how = 'matched' WHERE address = ? AND how IS NULL AND voice_id IS NULL \
                 AND (SELECT COUNT(*) FROM voices WHERE name = ? COLLATE NOCASE) = 1",
                &[text(name), text(&who.address), text(name)],
            )?;
        }
    }
    db::commit(st)?;
    let mut out = Vec::new();
    for (role, who) in everyone {
        let person = db::one(
            st,
            "SELECT v.name AS person FROM mail_addresses a JOIN voices v ON v.id = a.voice_id WHERE a.address = ?",
            &[text(&who.address)],
        )?
        .map(|r| db::at(&r, "person").to_str())
        .filter(|s| !s.is_empty());
        out.push(json!({"address": who.address, "name": who.name, "person": person, "role": role}));
    }
    Ok(out)
}

/// The person `name` (made when there's none by that name yet), as faces name people.
fn person(st: &Store, name: &str) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PyError::new("ValueError", "a name is needed"));
    }
    if let Some(r) = db::one(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[text(name)],
    )? && let Some(id) = db::i(db::at(&r, "id"))
    {
        return Ok(id);
    }
    let t = now();
    db::exec(
        st,
        "INSERT INTO voices(name, created, updated) VALUES (?, ?, ?)",
        &[text(name), Py::Float(t), Py::Float(t)],
    )?;
    db::i(&db::scalar(
        st,
        "SELECT id FROM voices WHERE name = ?",
        &[text(name)],
    )?)
    .ok_or_else(|| PyError::new("RuntimeError", "the person wasn't made"))
}

/// The address is this person (`Some(name)`), or isn't the person it was linked to (`None`: never matched again).
pub fn link(st: &Store, address: &str, name: Option<&str>) -> Result<Value> {
    ensure(st)?;
    let address = address.trim().to_ascii_lowercase();
    if db::one(
        st,
        "SELECT 1 FROM mail_addresses WHERE address = ?",
        &[text(&address)],
    )?
    .is_none()
    {
        return Err(PyError::new(
            "KeyError",
            format!("no email from or to {address} has been taken in yet"),
        ));
    }
    let out = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => {
            let vid = person(st, n)?;
            db::exec(
                st,
                "UPDATE mail_addresses SET voice_id = ?, how = 'named' WHERE address = ?",
                &[int(vid), text(&address)],
            )?;
            json!({"address": address, "person": n, "voice_id": vid})
        }
        None => {
            db::exec(
                st,
                "UPDATE mail_addresses SET voice_id = NULL, how = 'unlinked' WHERE address = ?",
                &[text(&address)],
            )?;
            json!({"address": address, "person": null})
        }
    };
    db::commit(st)?;
    Ok(out)
}

/// The addresses seen, most mail first: `[{address, name, person, voice_id, how, messages, first_seen, last_seen}]`.
/// `q` matches the address, the name or the person's name; `person` only that person's.
pub fn list(st: &Store, q: Option<&str>, person: Option<i64>, limit: i64) -> Result<Vec<Value>> {
    ensure(st)?;
    let like = format!("%{}%", q.unwrap_or_default().trim());
    let rows = db::all(
        st,
        "SELECT a.address, a.name, a.voice_id, a.how, a.messages, a.first_seen, a.last_seen, v.name AS person \
         FROM mail_addresses a LEFT JOIN voices v ON v.id = a.voice_id \
         WHERE (a.address LIKE ?1 OR COALESCE(a.name, '') LIKE ?1 OR COALESCE(v.name, '') LIKE ?1) \
         AND (?2 IS NULL OR a.voice_id = ?2) ORDER BY a.messages DESC, a.address LIMIT ?3",
        &[
            text(&like),
            person.map_or(Py::None, int),
            int(limit.clamp(1, 1000)),
        ],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let s = |k: &str| match db::at(r, k) {
                Py::Str(t) if !t.is_empty() => json!(t),
                _ => Value::Null,
            };
            let f =
                |k: &str| fusion_reads::py::number(db::at(r, k)).map_or(Value::Null, |x| json!(x));
            json!({
                "address": s("address"), "name": s("name"), "person": s("person"),
                "voice_id": db::i(db::at(r, "voice_id")), "how": s("how"),
                "messages": db::i(db::at(r, "messages")).unwrap_or(0),
                "first_seen": f("first_seen"), "last_seen": f("last_seen"),
            })
        })
        .collect())
}

/// The emails a person is in (newest first): resource ids.
pub fn emails_of(st: &Store, voice_id: i64, limit: i64) -> Result<Vec<i64>> {
    ensure(st)?;
    let rows = db::all(
        st,
        "SELECT DISTINCT p.resource_id AS id FROM mail_people p JOIN mail_addresses a ON a.address = p.address \
         WHERE a.voice_id = ? ORDER BY p.resource_id DESC LIMIT ?",
        &[int(voice_id), int(limit.clamp(1, 10_000))],
    )?;
    Ok(rows.iter().filter_map(|r| db::i(db::at(r, "id"))).collect())
}
