//! The mailbox as a mail client shows it (ADR-196): every folder of an account, which messages are in it, and what
//! the person does with them. A message is one row of `mail_inbox` and one file however many folders it's in; its
//! places are `mail_places`.
//!
//! What the person does is done here at once and written down in `mail_ops` for [`crate::hands`] to tell the server, so
//! it works with no connection too. A message that was moved has a place with a `uid` below 0 until the server's own
//! list says where it is.

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::imap::Folder;
use crate::parse::{self, Email};
use crate::settings::{Account, MailSettings};
use crate::{people, search, threads};

/// The most done at once.
pub const MOST_AT_ONCE: usize = 5000;
/// The first words kept for the list, in characters.
const SNIPPET: usize = 180;
/// How much of a message its words are looked for in.
const WORDS: usize = 200_000;

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn opt(s: Option<&str>) -> Py {
    s.map_or(Py::None, text)
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn get_i(r: &Dict, k: &str) -> Option<i64> {
    db::i(db::at(r, k))
}

fn get_s(r: &Dict, k: &str) -> Option<String> {
    match db::at(r, k) {
        Py::Str(s) if !s.is_empty() => Some(s.to_string()),
        _ => None,
    }
}

fn get_f(r: &Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(db::at(r, k))
}

fn count(st: &Store, sql: &str, args: &[Py]) -> Result<i64> {
    Ok(db::i(&db::scalar(st, sql, args)?).unwrap_or(0))
}

// ------------------------------------------------------------------------------------------------ folders

/// What a folder is for, by its name, when the server doesn't say.
pub fn role_by_name(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("INBOX") {
        return Some("inbox");
    }
    let last = name
        .rsplit(['/', '.'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    Some(match last.as_str() {
        "sent" | "sent items" | "sent mail" | "sent messages" => "sent",
        "drafts" | "draft" => "drafts",
        "trash" | "bin" | "deleted items" | "deleted messages" | "deleted" => "trash",
        "junk" | "spam" | "junk e-mail" | "junk email" | "junk mail" | "bulk mail" => "junk",
        "archive" | "archives" => "archive",
        "all mail" => "all",
        _ => return None,
    })
}

/// The account's folders kept as the server lists them. One that's gone is forgotten with its places; its messages
/// stay.
pub fn keep_folders(st: &Store, account: &str, list: &[Folder]) -> Result<()> {
    people::ensure(st)?;
    let said: HashSet<&str> = list.iter().filter_map(|f| f.special).collect();
    for f in list {
        let role = if f.name.eq_ignore_ascii_case("INBOX") {
            Some("inbox")
        } else {
            // (a name says what a folder is for only when no folder is said to be for that)
            f.special
                .or_else(|| role_by_name(&f.shown).filter(|r| !said.contains(r)))
        };
        db::exec(
            st,
            "INSERT INTO mail_folders(account, name, shown, role) VALUES (?, ?, ?, ?) \
             ON CONFLICT(account, name) DO UPDATE SET shown = excluded.shown, role = excluded.role",
            &[text(account), text(&f.name), text(&f.shown), opt(role)],
        )?;
    }
    for r in db::all(
        st,
        "SELECT name FROM mail_folders WHERE account = ?1 AND NOT EXISTS \
         (SELECT 1 FROM mail_places p WHERE p.account = ?1 AND p.folder = mail_folders.name AND p.uid < 0)",
        &[text(account)],
    )? {
        let name = db::at(&r, "name").to_str();
        if !list.iter().any(|f| f.name == name) {
            for sql in [
                "DELETE FROM mail_places WHERE account = ? AND folder = ?",
                "DELETE FROM mail_folders WHERE account = ? AND name = ?",
            ] {
                db::exec(st, sql, &[text(account), text(&name)])?;
            }
        }
    }
    db::commit(st)
}

/// The folder known, by its name.
fn know(st: &Store, account: &str, name: &str) -> Result<()> {
    db::exec(
        st,
        "INSERT OR IGNORE INTO mail_folders(account, name, shown, role) VALUES (?, ?, ?, ?)",
        &[
            text(account),
            text(name),
            text(&crate::imap::utf7(name)),
            opt(role_by_name(name)),
        ],
    )?;
    Ok(())
}

/// The account's folder for this, made here when it has none yet (the server makes it with the first message put
/// there). Archiving goes to All Mail on Gmail.
pub fn folder_for(st: &Store, account: &str, role: &str) -> Result<String> {
    let roles: &[&str] = if role == "archive" {
        &["all", "archive"]
    } else {
        &[role]
    };
    for r in roles {
        if let Some(f) = db::one(
            st,
            "SELECT name FROM mail_folders WHERE account = ? AND role = ? ORDER BY length(name), name LIMIT 1",
            &[text(account), text(r)],
        )? {
            return Ok(db::at(&f, "name").to_str());
        }
    }
    let (name, role) = match role {
        "inbox" => ("INBOX", "inbox"),
        "sent" => ("Sent", "sent"),
        "drafts" => ("Drafts", "drafts"),
        "trash" => ("Trash", "trash"),
        "junk" => ("Junk", "junk"),
        _ => ("Archive", "archive"),
    };
    db::exec(
        st,
        "INSERT OR REPLACE INTO mail_folders(account, name, shown, role) VALUES (?, ?, ?, ?)",
        &[text(account), text(name), text(name), text(role)],
    )?;
    Ok(name.to_string())
}

// ------------------------------------------------------------------------------------------------ places

/// The message is in this folder, as the server says (`uid` above 0).
pub fn place(
    st: &Store,
    id: i64,
    account: &str,
    folder: &str,
    validity: u32,
    uid: u32,
) -> Result<()> {
    know(st, account, folder)?;
    db::exec(
        st,
        "INSERT OR REPLACE INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES (?, ?, ?, ?, ?)",
        &[
            text(account),
            text(folder),
            int(validity.into()),
            int(uid.into()),
            int(id),
        ],
    )?;
    db::exec(
        st,
        "DELETE FROM mail_places WHERE account = ? AND folder = ? AND inbox_id = ? AND uid < 0",
        &[text(account), text(folder), int(id)],
    )?;
    db::exec(
        st,
        "UPDATE mail_inbox SET gone = NULL WHERE id = ? AND gone IS NOT NULL",
        &[int(id)],
    )?;
    Ok(())
}

/// A message left on the server (too big, or from a sender the account doesn't take): not asked for again.
pub fn leave_there(st: &Store, account: &str, folder: &str, validity: u32, uid: u32) -> Result<()> {
    db::exec(
        st,
        "INSERT OR REPLACE INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES (?, ?, ?, ?, NULL)",
        &[
            text(account),
            text(folder),
            int(validity.into()),
            int(uid.into()),
        ],
    )?;
    Ok(())
}

/// Here, and the server doesn't know yet.
fn place_for_now(st: &Store, id: i64, account: &str, folder: &str) -> Result<()> {
    let there = db::one(
        st,
        "SELECT 1 FROM mail_places WHERE account = ? AND folder = ? AND inbox_id = ?",
        &[text(account), text(folder), int(id)],
    )?;
    if there.is_none() {
        know(st, account, folder)?;
        db::exec(
            st,
            "INSERT OR REPLACE INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES (?, ?, 0, ?, ?)",
            &[text(account), text(folder), int(-id), int(id)],
        )?;
    }
    Ok(())
}

/// The folder and UID in an address `imap://user@host/folder;UIDVALIDITY=v/;UID=u`.
pub fn of_url(url: &str) -> Option<(String, u32, u32)> {
    let (_, rest) = url.strip_prefix("imap://")?.split_once('/')?;
    let (folder, rest) = rest.rsplit_once(";UIDVALIDITY=")?;
    let (v, u) = rest.split_once("/;UID=")?;
    Some((folder.to_string(), v.parse().ok()?, u.parse().ok()?))
}

/// One of a message's places.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spot {
    account: String,
    folder: String,
    role: Option<String>,
    validity: i64,
    uid: i64,
}

fn spots(st: &Store, id: i64) -> Result<Vec<Spot>> {
    Ok(db::all(
        st,
        "SELECT p.account, p.folder, f.role, p.uid_validity, p.uid FROM mail_places p \
         LEFT JOIN mail_folders f ON f.account = p.account AND f.name = p.folder \
         WHERE p.inbox_id = ? ORDER BY COALESCE(f.role, '') = 'inbox' DESC, p.folder",
        &[int(id)],
    )?
    .iter()
    .map(|r| Spot {
        account: db::at(r, "account").to_str(),
        folder: db::at(r, "folder").to_str(),
        role: get_s(r, "role"),
        validity: get_i(r, "uid_validity").unwrap_or(0),
        uid: get_i(r, "uid").unwrap_or(0),
    })
    .collect())
}

/// The folders a message is in: `[{folder, role}]`.
pub fn places(st: &Store, id: i64) -> Result<Value> {
    Ok(spots(st, id)?
        .iter()
        .map(|s| json!({"folder": s.folder, "role": s.role}))
        .collect())
}

/// Whether the message is one the person sent (it's in a Sent folder).
pub fn is_sent(st: &Store, id: i64) -> Result<bool> {
    Ok(spots(st, id)?
        .iter()
        .any(|s| s.role.as_deref() == Some("sent")))
}

/// Whether the person has written to this address.
pub fn sent_to(st: &Store, address: &str) -> Result<bool> {
    people::ensure(st)?;
    let a = address.trim().to_lowercase();
    if a.is_empty() {
        return Ok(false);
    }
    let a = a
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    Ok(db::one(
        st,
        "SELECT 1 FROM mail_inbox i JOIN mail_places p ON p.inbox_id = i.id \
         JOIN mail_folders f ON f.account = p.account AND f.name = p.folder \
         WHERE f.role = 'sent' AND (lower(i.people) LIKE ? ESCAPE '\\' \
         OR ', ' || lower(i.people) || ',' LIKE ? ESCAPE '\\') LIMIT 1",
        // (`Ada <ada@example.com>` or `ada@example.com`, never the end of a longer address)
        &[text(&format!("%<{a}>%")), text(&format!("%, {a},%"))],
    )?
    .is_some())
}

// ------------------------------------------------------------------------------------------------ words

/// The first words of a message, on one line.
pub fn snippet(e: &Email) -> String {
    let own = threads::without_quotes(&e.body);
    let mut out = String::new();
    for w in own.split_whitespace() {
        // (long addresses say nothing in a list)
        if w.len() > 60 && w.contains("://") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
        if out.chars().count() > SNIPPET {
            break;
        }
    }
    out.chars().take(SNIPPET).collect()
}

/// Who the message is to, as it's searched and shown.
fn to_people(e: &Email) -> String {
    e.to.iter()
        .chain(&e.cc)
        .chain(&e.bcc)
        .map(parse::Who::display)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The message's first words, who it's to and all its words kept.
pub fn index(st: &Store, id: i64, e: Option<&Email>) -> Result<()> {
    if let Some(e) = e {
        let from: Vec<String> = e.from.iter().map(parse::Who::display).collect();
        let to = to_people(e);
        let body: String = e.body.chars().take(WORDS).collect();
        let files: Vec<&str> = e.attachments.iter().map(|a| a.name.as_str()).collect();
        db::exec(
            st,
            "INSERT OR REPLACE INTO mail_words(rowid, subject, people, body) VALUES (?, ?, ?, ?)",
            &[
                int(id),
                opt(e.subject.as_deref()),
                text(&format!("{} {to}", from.join(" "))),
                text(&format!("{body}\n{}", files.join("\n"))),
            ],
        )?;
        db::exec(
            st,
            "UPDATE mail_inbox SET snippet = ?, people = ?, code = ? WHERE id = ?",
            &[
                text(&snippet(e)),
                text(&to),
                opt(crate::codes::find(e).as_deref()),
                int(id),
            ],
        )?;
    }
    db::exec(
        st,
        "UPDATE mail_inbox SET indexed = 1 WHERE id = ?",
        &[int(id)],
    )?;
    Ok(())
}

/// Mail from before this was kept, `limit` at a time, newest first: its words, and the folder its address says. How
/// many were done.
pub fn catch_up(st: &Store, limit: i64) -> Result<usize> {
    people::ensure(st)?;
    let rows = db::all(
        st,
        "SELECT id, path, url, account FROM mail_inbox WHERE indexed IS NULL ORDER BY id DESC LIMIT ?",
        &[int(limit.clamp(1, 5000))],
    )?;
    for r in &rows {
        let Some(id) = get_i(r, "id") else { continue };
        let email = fusion_crypt::door::read(db::at(r, "path").to_str())
            .ok()
            .and_then(|b| parse::parse(&b).ok());
        index(st, id, email.as_ref())?;
        if let (Some(a), Some((folder, v, u))) = (
            get_s(r, "account"),
            get_s(r, "url").and_then(|u| of_url(&u)),
        ) {
            place(st, id, &a, &folder, v, u)?;
        }
    }
    if !rows.is_empty() {
        db::commit(st)?;
    }
    Ok(rows.len())
}

/// The word index made again when it's empty and shouldn't be (a repaired catalogue has the rows but not the index).
pub fn check_words(st: &Store) -> Result<()> {
    people::ensure(st)?;
    if db::one(
        st,
        "SELECT 1 FROM mail_inbox WHERE indexed = 1 LIMIT 1",
        &[],
    )?
    .is_some()
        && db::one(st, "SELECT rowid FROM mail_words LIMIT 1", &[])?.is_none()
        && db::one(
            st,
            "SELECT 1 FROM mail_inbox WHERE indexed = 1 AND snippet IS NOT NULL LIMIT 1",
            &[],
        )?
        .is_some()
    {
        db::exec(st, "UPDATE mail_inbox SET indexed = NULL", &[])?;
        db::commit(st)?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ the list

/// What's asked for.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    /// `inbox`, `starred`, `snoozed`, `sent`, `drafts`, `archive` (all mail but spam and the bin), `spam`, `trash`,
    /// `folder` (with `folder`), or `anywhere`.
    pub view: String,
    pub folder: Option<String>,
    pub account: Option<String>,
    pub q: Option<String>,
    /// `primary` (from people) or `mailings` (lists and notices); None: both.
    pub tab: Option<String>,
    /// The reader's clock, seconds east of UTC.
    pub off: i64,
    pub offset: i64,
    pub limit: i64,
}

pub const VIEWS: [&str; 11] = [
    "inbox",
    "important",
    "starred",
    "snoozed",
    "sent",
    "drafts",
    "archive",
    "spam",
    "trash",
    "folder",
    "anywhere",
];

/// The view a word names (`in:bin`), or the folder of that name.
fn view_of(st: &Store, place: &str) -> Result<(String, Option<String>)> {
    let low = place.to_lowercase();
    let v = match low.as_str() {
        "inbox" | "important" | "starred" | "snoozed" | "sent" | "drafts" | "archive" | "spam"
        | "trash" | "anywhere" => low.as_str(),
        "junk" => "spam",
        "bin" | "deleted" => "trash",
        "all" | "everything" => "archive",
        "draft" => "drafts",
        _ => {
            let f = db::one(
                st,
                "SELECT name FROM mail_folders WHERE shown = ?1 COLLATE NOCASE OR name = ?1 COLLATE NOCASE \
                 OR shown LIKE '%/' || ?1 ORDER BY length(name) LIMIT 1",
                &[text(place)],
            )?;
            let name = f.map_or_else(|| place.to_string(), |r| db::at(&r, "name").to_str());
            return Ok(("folder".into(), Some(name)));
        }
    };
    Ok((v.to_string(), None))
}

struct Cond {
    sql: Vec<String>,
    args: Vec<Py>,
}

impl Cond {
    /// In (or not in) a folder for one of these.
    fn role(&mut self, not: bool, roles: &[&str], account: Option<&str>) {
        let list: Vec<String> = roles.iter().map(|r| format!("'{r}'")).collect();
        let mut sql = format!(
            "i.id {}IN (SELECT p.inbox_id FROM mail_places p JOIN mail_folders f ON f.account = p.account \
             AND f.name = p.folder WHERE f.role IN ({}) AND p.inbox_id IS NOT NULL",
            if not { "NOT " } else { "" },
            list.join(", ")
        );
        if let Some(a) = account {
            sql.push_str(" AND p.account = ?");
            self.args.push(text(a));
        }
        sql.push(')');
        self.sql.push(sql);
    }
}

/// Sent, nobody has answered, and the day the person said to be reminded has come (`?`: now).
const UNANSWERED: &str = "i.nudge <= ? AND i.gone IS NULL AND NOT EXISTS (SELECT 1 FROM mail_inbox b \
     WHERE b.thread = i.thread AND b.id <> i.id AND b.bulk = 0 \
     AND COALESCE(b.dated, b.at) > COALESCE(i.dated, i.at))";

fn condition(st: &Store, a: &Asked) -> Result<(Cond, String)> {
    let t = now();
    let q = search::read(a.q.as_deref().unwrap_or_default(), t, a.off);
    let (view, folder) = match &q.place {
        Some(p) => view_of(st, p)?,
        None => (a.view.clone(), a.folder.clone()),
    };
    let account = a.account.as_deref().filter(|x| !x.is_empty());
    let mut c = Cond {
        sql: Vec::new(),
        args: Vec::new(),
    };
    match view.as_str() {
        "inbox" => {
            c.role(false, &["inbox"], account);
            let here = c.sql.pop().unwrap_or_default();
            c.args.extend([Py::Float(t), Py::Float(t)]);
            let own = if let Some(x) = account {
                c.args.push(text(x));
                " AND i.account = ?"
            } else {
                ""
            };
            c.sql.push(format!(
                "(({here} AND (i.snoozed IS NULL OR i.snoozed <= ?)) OR ({UNANSWERED}{own}))"
            ));
        }
        "sent" => c.role(false, &["sent"], account),
        "drafts" => c.role(false, &["drafts"], account),
        "spam" => c.role(false, &["junk"], account),
        "trash" => c.role(false, &["trash"], account),
        "folder" => {
            let mut sql = "i.id IN (SELECT inbox_id FROM mail_places WHERE folder = ? \
                           AND inbox_id IS NOT NULL"
                .to_string();
            c.args.push(text(folder.as_deref().unwrap_or_default()));
            if let Some(x) = account {
                sql.push_str(" AND account = ?");
                c.args.push(text(x));
            }
            sql.push(')');
            c.sql.push(sql);
        }
        other => {
            c.sql.push("i.gone IS NULL".into());
            if other != "anywhere" {
                c.role(true, &["junk", "trash", "drafts"], None);
            }
            if other == "important" {
                c.sql.push("i.important = 1".into());
            }
            if other == "starred" {
                c.sql.push("i.starred = 1".into());
            }
            if other == "snoozed" {
                c.sql.push("i.snoozed > ?".into());
                c.args.push(Py::Float(t));
            }
            if let Some(x) = account {
                c.sql.push(
                    "(i.account = ? OR i.id IN (SELECT inbox_id FROM mail_places WHERE account = ? \
                     AND inbox_id IS NOT NULL))"
                        .into(),
                );
                c.args.extend([text(x), text(x)]);
            }
        }
    }
    match a.tab.as_deref() {
        Some("primary") => c.sql.push("i.bulk = 0".into()),
        Some("mailings") => c.sql.push("i.bulk = 1".into()),
        _ => {}
    }
    for p in q.parts {
        c.sql.push(p.sql);
        c.args.extend(p.args);
    }
    Ok((c, view))
}

/// When a message counts as having come at `t`: its date (never past the day after it came, whatever it says), when it
/// was to come back, or when it was time to say that nobody answered.
fn came(t: f64) -> String {
    format!(
        "MAX(MIN(COALESCE(i.dated, i.at), COALESCE(i.at, i.dated) + 86400), COALESCE(i.snoozed, 0), \
         CASE WHEN i.nudge <= {t:.3} THEN i.nudge ELSE 0 END)"
    )
}

/// A page of conversations, newest first: `{total, items}`. An item is a conversation with a message in the view.
pub fn list(st: &Store, a: &Asked, mine: &HashSet<String>) -> Result<Value> {
    people::ensure(st)?;
    let (c, view) = condition(st, a)?;
    let cond = c.sql.join(" AND ");
    let total = count(
        st,
        &format!("SELECT COUNT(DISTINCT COALESCE(i.thread, -i.id)) FROM mail_inbox i WHERE {cond}"),
        &c.args,
    )?;
    let mut args = c.args.clone();
    args.extend([int(a.limit.clamp(1, 200)), int(a.offset.max(0))]);
    let rows = db::all(
        st,
        &format!(
            "SELECT COALESCE(i.thread, -i.id) AS t, MAX({}) AS came, group_concat(i.id) AS ids \
             FROM mail_inbox i WHERE {cond} GROUP BY t ORDER BY came DESC, t DESC LIMIT ? OFFSET ?",
            came(now())
        ),
        &args,
    )?;
    let mut items = Vec::new();
    for r in &rows {
        let Some(t) = get_i(r, "t") else { continue };
        let ids: Vec<i64> = db::at(r, "ids")
            .to_str()
            .split(',')
            .filter_map(|x| x.parse().ok())
            .collect();
        items.push(conversation(st, t, &ids, &view, mine, get_f(r, "came"))?);
    }
    Ok(json!({"total": total, "view": view, "items": items}))
}

/// The messages of a conversation, oldest first, each with the roles of the folders it's in. Spam and the bin's are
/// left out unless they're what's looked at, and so is what left the server.
pub fn messages(st: &Store, t: i64, view: &str) -> Result<Vec<(Dict, Vec<String>)>> {
    let (cond, arg) = if t < 0 {
        ("i.id = ?", -t)
    } else {
        ("i.thread = ?", t)
    };
    let rows = db::all(
        st,
        &format!(
            "SELECT i.*, (SELECT group_concat(COALESCE(f.role, 'folder')) FROM mail_places p JOIN mail_folders f \
             ON f.account = p.account AND f.name = p.folder WHERE p.inbox_id = i.id) AS roles \
             FROM mail_inbox i WHERE {cond} ORDER BY COALESCE(i.dated, i.at), i.id LIMIT 500"
        ),
        &[int(arg)],
    )?;
    let mut seen: HashSet<String> = HashSet::new();
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let roles: Vec<String> = db::at(&r, "roles")
                .to_str()
                .split(',')
                .filter(|s| !s.is_empty() && *s != "None")
                .map(str::to_string)
                .collect();
            let is = |x: &str| roles.iter().any(|r| r == x);
            let shown = match view {
                "spam" => is("junk"),
                "trash" => is("trash"),
                "anywhere" => true,
                _ => !is("junk") && !is("trash") && matches!(db::at(&r, "gone"), Py::None),
            };
            // (the same message taken twice is shown once)
            let first = get_s(&r, "message_id").is_none_or(|m| seen.insert(m));
            (shown && first).then_some((r, roles))
        })
        .collect())
}

fn conversation(
    st: &Store,
    t: i64,
    ids: &[i64],
    view: &str,
    mine: &HashSet<String>,
    came: Option<f64>,
) -> Result<Value> {
    let all = messages(st, t, view)?;
    let newest = all
        .iter()
        .rev()
        .find(|(r, _)| get_i(r, "id").is_some_and(|i| ids.contains(&i)))
        .or(all.last());
    let Some((last, _)) = newest else {
        return Ok(
            json!({"thread": t, "id": ids.first(), "ids": ids, "from": [], "count": 0,
                         "unread": false, "starred": false, "important": false, "attachments": []}),
        );
    };
    let unread = |r: &Dict| get_i(r, "seen") == Some(0);
    let mut from: Vec<Value> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for (r, roles) in &all {
        let address = get_s(r, "from_address").unwrap_or_default();
        let me = mine.contains(&address);
        match from
            .iter_mut()
            .find(|f| f["address"].as_str() == Some(address.as_str()))
        {
            Some(f) => {
                if unread(r) {
                    f["unread"] = json!(true);
                }
            }
            None => from.push(json!({
                "address": address, "name": get_s(r, "from_name"), "me": me, "unread": unread(r),
                "draft": roles.iter().any(|x| x == "drafts"),
            })),
        }
        let list: Vec<Value> = get_s(r, "attachments")
            .and_then(|a| serde_json::from_str(&a).ok())
            .unwrap_or_default();
        for (n, mut a) in list.into_iter().enumerate() {
            if let Some(o) = a.as_object_mut() {
                o.insert("id".into(), json!(get_i(r, "id")));
                o.insert("n".into(), json!(n + 1));
            }
            files.push(a);
        }
    }
    let snoozed = all
        .iter()
        .filter_map(|(r, _)| get_f(r, "snoozed"))
        .fold(None, |m: Option<f64>, s| Some(m.map_or(s, |m| m.max(s))));
    let time = now();
    let sent_last = all
        .iter()
        .rev()
        .find(|(r, _)| get_i(r, "bulk") != Some(1))
        .and_then(|(r, _)| get_f(r, "nudge"));
    Ok(json!({
        "thread": t,
        "id": get_i(last, "id"),
        "ids": ids,
        "account": get_s(last, "account"),
        "subject": all.iter().find_map(|(r, _)| get_s(r, "subject")),
        "snippet": get_s(last, "snippet"),
        "from": from,
        "to": get_s(last, "people"),
        "count": all.len(),
        "unread": all.iter().any(|(r, _)| unread(r)),
        "starred": all.iter().any(|(r, _)| get_i(r, "starred") == Some(1)),
        "important": all.iter().any(|(r, _)| get_i(r, "important") == Some(1)),
        "important_why": all
            .iter()
            .rev()
            .filter(|(r, _)| get_i(r, "important") == Some(1))
            .find_map(|(r, _)| serde_json::from_str::<Value>(&get_s(r, "important_why")?).ok()),
        "dated": came.or(get_f(last, "dated")),
        "snoozed": snoozed.filter(|s| *s > now()),
        "attachments": files,
        "bulk": get_i(last, "bulk") == Some(1),
        "saved": all.iter().any(|(r, _)| get_i(r, "resource_id").is_some()),
        "muted": all.iter().any(|(r, _)| get_i(r, "muted") == Some(1)),
        // (the day it was sent, when nobody has answered and it's time to say so)
        "unanswered": sent_last.filter(|n| *n <= time).and_then(|_| get_f(last, "dated")),
        // (a code is no use the day after)
        "code": all
            .iter()
            .rev()
            .filter(|(r, _)| get_f(r, "dated").is_some_and(|d| time - d < CODE_LASTS))
            .find_map(|(r, _)| get_s(r, "code")),
    }))
}

/// How long a code to type somewhere is shown, in seconds.
pub(crate) const CODE_LASTS: f64 = 3600.0;

/// How many conversations a kept search finds that aren't read yet.
fn unread_of(st: &Store, q: &str) -> Result<i64> {
    let (c, _) = condition(
        st,
        &Asked {
            view: "archive".into(),
            q: Some(q.into()),
            ..Asked::default()
        },
    )?;
    count(
        st,
        &format!(
            "SELECT COUNT(DISTINCT COALESCE(i.thread, -i.id)) FROM mail_inbox i WHERE i.seen = 0 AND {}",
            c.sql.join(" AND ")
        ),
        &c.args,
    )
}

/// Whether this message is one a query finds, wherever it is.
pub(crate) fn is_found(st: &Store, id: i64, q: &str) -> Result<bool> {
    let q = search::read(q, now(), 0);
    let mut sql = "SELECT 1 FROM mail_inbox i WHERE i.id = ?".to_string();
    let mut args = vec![int(id)];
    for p in q.parts {
        sql.push_str(" AND ");
        sql.push_str(&p.sql);
        args.extend(p.args);
    }
    Ok(db::one(st, &sql, &args)?.is_some())
}

/// The folders, with how many messages are unread and how many are still to come from the server, and the counts the
/// page shows beside its views.
pub fn overview(st: &Store, searches: &[crate::settings::Search]) -> Result<Value> {
    people::ensure(st)?;
    let folders = db::all(
        st,
        "SELECT f.account, f.name, f.shown, f.role, f.waiting, f.messages, u.n AS unread FROM mail_folders f \
         LEFT JOIN (SELECT p.account, p.folder, COUNT(*) AS n FROM mail_inbox i JOIN mail_places p \
         ON p.inbox_id = i.id WHERE i.seen = 0 AND i.gone IS NULL AND (i.snoozed IS NULL OR i.snoozed <= ?) \
         GROUP BY p.account, p.folder) u \
         ON u.account = f.account AND u.folder = f.name ORDER BY f.account, f.shown COLLATE NOCASE",
        &[Py::Float(now())],
    )?;
    let list: Vec<Value> = folders
        .iter()
        .map(|r| {
            json!({"account": get_s(r, "account"), "name": get_s(r, "name"), "shown": get_s(r, "shown"),
                   "role": get_s(r, "role"), "unread": get_i(r, "unread").unwrap_or(0),
                   "waiting": get_i(r, "waiting").unwrap_or(0), "messages": get_i(r, "messages")})
        })
        .collect();
    let inbox = |tab: &str| -> Result<i64> {
        let (c, _) = condition(
            st,
            &Asked {
                view: "inbox".into(),
                tab: Some(tab.into()),
                q: Some("is:unread".into()),
                ..Asked::default()
            },
        )?;
        count(
            st,
            &format!(
                "SELECT COUNT(DISTINCT COALESCE(i.thread, -i.id)) FROM mail_inbox i WHERE {}",
                c.sql.join(" AND ")
            ),
            &c.args,
        )
    };
    let drafts = |states: &str| {
        count(
            st,
            &format!(
                "SELECT COUNT(*) FROM mail_drafts WHERE state IN ({states}) AND NOT ({})",
                crate::compose::UNTOUCHED
            ),
            &[],
        )
    };
    let kept = searches
        .iter()
        .map(|s| Ok(json!({"id": s.id, "name": s.name, "q": s.q, "unread": unread_of(st, &s.q)?})))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "folders": list,
        "searches": kept,
        "unread": {"primary": inbox("primary")?, "mailings": inbox("mailings")?},
        "snoozed": count(st, "SELECT COUNT(*) FROM mail_inbox WHERE snoozed > ?", &[Py::Float(now())])?,
        "drafts": drafts("'draft'")?,
        "outgoing": drafts("'waiting', 'sending'")?,
        "unsent": drafts("'failed', 'unsure'")?,
        "to_tell": count(st, "SELECT COUNT(*) FROM mail_ops", &[])?,
        "refused": db::all(
            st,
            "SELECT DISTINCT error FROM mail_ops WHERE error IS NOT NULL AND tries > 2 LIMIT 3",
            &[],
        )?
        .iter()
        .filter_map(|r| get_s(r, "error"))
        .collect::<Vec<_>>(),
    }))
}

// ------------------------------------------------------------------------------------------------ doing things

/// What the person does with messages.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    Read(bool),
    Star(bool),
    Archive,
    Trash,
    Spam,
    /// Back in the Inbox.
    Inbox,
    /// To this folder, from this one (else from the Inbox, or wherever it is).
    Move {
        to: String,
        from: Option<String>,
    },
    /// Out of the Inbox until then (None: back now).
    Snooze(Option<f64>),
    /// Gone for good: only what's in the bin or in spam.
    Delete,
    /// Out of the Inbox, and its conversation's answers skip it from now on (false: they don't any more).
    Mute(bool),
}

/// The accounts that are set up, which are the ones there's a server to tell.
struct Hand<'a> {
    st: &'a Store,
    set: &'a MailSettings,
    told: HashSet<String>,
}

impl Hand<'_> {
    fn connected(&self, account: &str) -> bool {
        self.set.accounts.iter().any(|a| a.id == account)
    }

    fn tell(&mut self, id: i64, s: &Spot, what: &str, target: Option<&str>) -> Result<()> {
        if !self.connected(&s.account) {
            return Ok(());
        }
        let real = s.uid > 0;
        db::exec(
            self.st,
            "INSERT INTO mail_ops(account, inbox_id, what, folder, uid_validity, uid, target, at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                text(&s.account),
                int(id),
                text(what),
                text(&s.folder),
                if real { int(s.validity) } else { Py::None },
                if real { int(s.uid) } else { Py::None },
                opt(target),
                Py::Float(now()),
            ],
        )?;
        self.told.insert(s.account.clone());
        Ok(())
    }

    fn mark(&mut self, id: i64, column: &str, on: bool, words: [&str; 2]) -> Result<()> {
        let now_on = count(
            self.st,
            &format!("SELECT COALESCE({column}, 1) FROM mail_inbox WHERE id = ?"),
            &[int(id)],
        )? == 1;
        if now_on == on {
            return Ok(());
        }
        db::exec(
            self.st,
            &format!("UPDATE mail_inbox SET {column} = ? WHERE id = ?"),
            &[int(on.into()), int(id)],
        )?;
        // (one that waited and says the opposite now says nothing: the server has it as it is)
        let undone = db::exec(
            self.st,
            "DELETE FROM mail_ops WHERE inbox_id = ? AND what = ? AND doing = 0 AND tries = 0",
            &[int(id), text(words[usize::from(on)])],
        )?;
        if undone.rowcount > 0 {
            return Ok(());
        }
        let list = spots(self.st, id)?;
        // (Gmail's labels are one message: marked once)
        let once = list.iter().any(|s| s.role.as_deref() == Some("all"));
        for s in list.iter().take(if once { 1 } else { usize::MAX }) {
            self.tell(id, s, words[usize::from(!on)], None)?;
        }
        Ok(())
    }

    /// From one place to another folder of the same account.
    fn put(&mut self, id: i64, s: &Spot, to: &str) -> Result<()> {
        if s.folder == to {
            return Ok(());
        }
        // a move that hasn't been told yet is changed, or taken back
        let waiting = db::one(
            self.st,
            "SELECT id, folder, uid_validity, uid FROM mail_ops WHERE inbox_id = ? AND what = 'move' \
             AND target = ? AND account = ? AND doing = 0 AND tries = 0 ORDER BY id DESC LIMIT 1",
            &[int(id), text(&s.folder), text(&s.account)],
        )?
        .filter(|_| s.uid < 0);
        db::exec(
            self.st,
            "DELETE FROM mail_places WHERE account = ? AND folder = ? AND uid_validity = ? AND uid = ?",
            &[
                text(&s.account),
                text(&s.folder),
                int(s.validity),
                int(s.uid),
            ],
        )?;
        match waiting {
            Some(op) if db::at(&op, "folder").to_str() == to => {
                db::exec(
                    self.st,
                    "DELETE FROM mail_ops WHERE id = ?",
                    &[db::at(&op, "id").clone()],
                )?;
                match (get_i(&op, "uid_validity"), get_i(&op, "uid")) {
                    (Some(v), Some(u)) => db::exec(
                        self.st,
                        "INSERT OR REPLACE INTO mail_places(account, folder, uid_validity, uid, inbox_id) \
                         VALUES (?, ?, ?, ?, ?)",
                        &[text(&s.account), text(to), int(v), int(u), int(id)],
                    )
                    .map(|_| ())?,
                    _ => place_for_now(self.st, id, &s.account, to)?,
                }
            }
            Some(op) => {
                db::exec(
                    self.st,
                    "UPDATE mail_ops SET target = ? WHERE id = ?",
                    &[text(to), db::at(&op, "id").clone()],
                )?;
                place_for_now(self.st, id, &s.account, to)?;
            }
            None => {
                self.tell(id, s, "move", Some(to))?;
                place_for_now(self.st, id, &s.account, to)?;
            }
        }
        Ok(())
    }

    /// Out of everywhere and into the bin or spam (`role`).
    fn throw(&mut self, id: i64, role: &str) -> Result<()> {
        self.set(id, "nudge", Py::None)?;
        let list = spots(self.st, id)?;
        if list.is_empty() {
            // an old message with no folder (from a mailbox file): only here
            let account = get_s(&one(self.st, id)?, "account").unwrap_or_default();
            let to = folder_for(self.st, &account, role)?;
            return place_for_now(self.st, id, &account, &to);
        }
        let gmail = list.iter().find(|s| s.role.as_deref() == Some("all"));
        if let Some(s) = gmail.cloned() {
            let to = folder_for(self.st, &s.account, role)?;
            self.put(id, &s, &to)?;
            for other in list.iter().filter(|o| **o != s && o.folder != to) {
                self.forget(other)?;
            }
            return Ok(());
        }
        for s in &list {
            let to = folder_for(self.st, &s.account, role)?;
            self.put(id, s, &to)?;
        }
        Ok(())
    }

    fn forget(&self, s: &Spot) -> Result<()> {
        db::exec(
            self.st,
            "DELETE FROM mail_places WHERE account = ? AND folder = ? AND uid_validity = ? AND uid = ?",
            &[
                text(&s.account),
                text(&s.folder),
                int(s.validity),
                int(s.uid),
            ],
        )?;
        Ok(())
    }

    fn one(&mut self, id: i64, d: &Do) -> Result<()> {
        match d {
            Do::Read(on) => self.mark(id, "seen", *on, ["read", "unread"]),
            Do::Star(on) => self.mark(id, "starred", *on, ["star", "unstar"]),
            Do::Archive => {
                for s in spots(self.st, id)? {
                    if s.role.as_deref() == Some("inbox") {
                        let to = folder_for(self.st, &s.account, "archive")?;
                        self.put(id, &s, &to)?;
                    }
                }
                self.set(id, "nudge", Py::None)?;
                self.snooze(id, None)
            }
            Do::Trash => self.throw(id, "trash"),
            Do::Spam => self.throw(id, "junk"),
            Do::Inbox => {
                self.snooze(id, None)?;
                let list = spots(self.st, id)?;
                if list.iter().any(|s| s.role.as_deref() == Some("inbox")) {
                    return Ok(());
                }
                let away = |s: &&Spot| matches!(s.role.as_deref(), Some("trash" | "junk"));
                let Some(s) = list.iter().find(away).or(list.first()) else {
                    return Ok(());
                };
                let to = folder_for(self.st, &s.account, "inbox")?;
                self.put(id, s, &to)
            }
            Do::Move { to, from } => {
                let list = spots(self.st, id)?;
                let s = from
                    .as_ref()
                    .and_then(|f| list.iter().find(|s| s.folder == *f))
                    .or(list.first());
                match s {
                    Some(s) => self.put(id, s, to),
                    None => Ok(()),
                }
            }
            Do::Snooze(until) => {
                // (one that's here because nobody answered is asked about later instead)
                if get_f(&one(self.st, id)?, "nudge").is_some() {
                    return self.set(id, "nudge", until.map_or(Py::None, Py::Float));
                }
                self.snooze(id, *until)
            }
            Do::Mute(on) => {
                self.set(id, "muted", if *on { int(1) } else { Py::None })?;
                if *on {
                    return self.one(id, &Do::Archive);
                }
                Ok(())
            }
            Do::Delete => self.delete(id),
        }
    }

    fn snooze(&self, id: i64, until: Option<f64>) -> Result<()> {
        self.set(id, "snoozed", until.map_or(Py::None, Py::Float))
    }

    fn set(&self, id: i64, column: &str, v: Py) -> Result<()> {
        db::exec(
            self.st,
            &format!("UPDATE mail_inbox SET {column} = ? WHERE id = ?"),
            &[v, int(id)],
        )?;
        Ok(())
    }

    /// For good, on the server and here. A message in the library stays in the library.
    fn delete(&mut self, id: i64) -> Result<()> {
        let there = spots(self.st, id)?
            .iter()
            .any(|s| matches!(s.role.as_deref(), Some("trash" | "junk")));
        if there { self.gone(id) } else { Ok(()) }
    }

    fn gone(&mut self, id: i64) -> Result<()> {
        let row = one(self.st, id)?;
        let list = spots(self.st, id)?;
        let mid = get_s(&row, "message_id");
        for s in &list {
            self.tell(id, s, "delete", mid.as_deref())?;
            self.forget(s)?;
        }
        if get_i(&row, "resource_id").is_some() {
            db::exec(
                self.st,
                "UPDATE mail_inbox SET gone = ? WHERE id = ?",
                &[Py::Float(now()), int(id)],
            )?;
            return Ok(());
        }
        let path = db::at(&row, "path").to_str();
        db::exec(
            self.st,
            "DELETE FROM mail_words WHERE rowid = ?",
            &[int(id)],
        )?;
        db::exec(self.st, "DELETE FROM mail_inbox WHERE id = ?", &[int(id)])?;
        if let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            fusion_reads::logs::warning(&format!("mail: {path} can't be deleted: {e}"));
        }
        Ok(())
    }
}

fn one(st: &Store, id: i64) -> Result<Dict> {
    crate::inbox::row(st, id)
}

/// The messages of these conversations that `d` is about: archiving takes the whole conversation, a star its newest
/// message.
fn whole(st: &Store, ids: &[i64], d: &Do) -> Result<Vec<i64>> {
    let mut out: Vec<i64> = Vec::new();
    let mut done: HashSet<i64> = HashSet::new();
    for id in ids {
        let r = one(st, *id)?;
        let t = get_i(&r, "thread").unwrap_or(-id);
        if !done.insert(t) {
            continue;
        }
        let here = spots(st, *id)?;
        let is = |x: &str| here.iter().any(|s| s.role.as_deref() == Some(x));
        let view = if is("junk") {
            "spam"
        } else if is("trash") {
            "trash"
        } else {
            "archive"
        };
        let all: Vec<(i64, bool, Vec<String>)> = messages(st, t, view)?
            .iter()
            .filter_map(|(r, roles)| {
                Some((
                    get_i(r, "id")?,
                    get_i(r, "starred") == Some(1),
                    roles.clone(),
                ))
            })
            .collect();
        let sent = |roles: &[String]| {
            roles.iter().any(|r| r == "sent") && !roles.iter().any(|r| r == "inbox")
        };
        if matches!(d, Do::Archive) {
            // (a sent one waiting for an answer is in the inbox too: done with)
            out.extend(
                db::all(
                    st,
                    "SELECT id FROM mail_inbox WHERE nudge IS NOT NULL AND thread = ?",
                    &[int(t)],
                )?
                .iter()
                .filter_map(|r| get_i(r, "id"))
                .filter(|i| all.iter().any(|x| x.0 == *i && sent(&x.2))),
            );
        }
        match d {
            Do::Star(true) | Do::Read(false) => {
                // (the newest that came in: marking your own answer unread says nothing)
                let pick = all.iter().rev().find(|(_, _, r)| !sent(r)).or(all.last());
                out.extend(pick.map(|x| x.0));
            }
            Do::Star(false) => out.extend(all.iter().filter(|x| x.1).map(|x| x.0)),
            Do::Spam | Do::Inbox | Do::Move { .. } | Do::Archive => {
                out.extend(all.iter().filter(|x| !sent(&x.2)).map(|x| x.0));
            }
            _ => out.extend(all.iter().map(|x| x.0)),
        }
    }
    Ok(out)
}

/// How a message stood, to put it back.
fn stood(st: &Store, id: i64) -> Result<Value> {
    let r = one(st, id)?;
    let folders: Vec<String> = spots(st, id)?.into_iter().map(|s| s.folder).collect();
    Ok(
        json!({"id": id, "folders": folders, "read": get_i(&r, "seen").unwrap_or(1) == 1,
              "starred": get_i(&r, "starred") == Some(1), "snoozed": get_f(&r, "snoozed"),
              "nudge": get_f(&r, "nudge"), "muted": get_i(&r, "muted") == Some(1)}),
    )
}

/// `d` done to these messages (`conversations`: to all of each one's conversation it's about). What was done and how
/// to take it back: `{done, undo}`, and the accounts whose server is to be told.
pub fn act(
    st: &Store,
    set: &MailSettings,
    ids: &[i64],
    conversations: bool,
    d: &Do,
) -> Result<(Value, HashSet<String>)> {
    people::ensure(st)?;
    if ids.len() > MOST_AT_ONCE {
        return Err(PyError::new(
            "ValueError",
            format!("at most {MOST_AT_ONCE} messages at once"),
        ));
    }
    let ids = if conversations {
        whole(st, ids, d)?
    } else {
        for id in ids {
            one(st, *id)?;
        }
        ids.to_vec()
    };
    let mut undo = Vec::new();
    let mut h = Hand {
        st,
        set,
        told: HashSet::new(),
    };
    for id in &ids {
        if *d != Do::Delete {
            undo.push(stood(st, *id)?);
        }
        h.one(*id, d)?;
    }
    db::commit(st)?;
    Ok((json!({"done": ids.len(), "undo": undo}), h.told))
}

/// Messages put back as [`stood`] says they were.
pub fn undo(st: &Store, set: &MailSettings, was: &[Value]) -> Result<(Value, HashSet<String>)> {
    people::ensure(st)?;
    let mut h = Hand {
        st,
        set,
        told: HashSet::new(),
    };
    let mut done = 0;
    for w in was.iter().take(MOST_AT_ONCE) {
        let Some(id) = w["id"].as_i64() else { continue };
        if one(st, id).is_err() {
            continue;
        }
        h.one(id, &Do::Read(w["read"].as_bool().unwrap_or(true)))?;
        h.one(id, &Do::Star(w["starred"].as_bool().unwrap_or(false)))?;
        h.snooze(id, w["snoozed"].as_f64())?;
        h.set(id, "nudge", w["nudge"].as_f64().map_or(Py::None, Py::Float))?;
        let muted = w["muted"].as_bool() == Some(true);
        h.set(id, "muted", if muted { int(1) } else { Py::None })?;
        let before: Vec<String> = w["folders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect();
        let here = spots(st, id)?;
        let left: Vec<&String> = before
            .iter()
            .filter(|f| !here.iter().any(|s| s.folder == **f))
            .collect();
        let came: Vec<&Spot> = here
            .iter()
            .filter(|s| !before.contains(&s.folder))
            .collect();
        // (back to the Inbox first: `stood` lists it first)
        if let Some(back) = left.first() {
            if let Some(s) = came.first().copied().or(here.first()) {
                h.put(id, s, back)?;
            }
        } else if before.is_empty() {
            for s in came {
                h.forget(s)?;
            }
        }
        done += 1;
    }
    db::commit(st)?;
    Ok((json!({"done": done}), h.told))
}

/// A draft from the mailbox that was carried on here and sent: taken away on the server too.
pub fn drop_draft(st: &Store, set: &MailSettings, id: i64) -> Result<HashSet<String>> {
    let mut h = Hand {
        st,
        set,
        told: HashSet::new(),
    };
    let is_draft = spots(st, id)?
        .iter()
        .any(|s| s.role.as_deref() == Some("drafts"));
    if is_draft {
        h.gone(id)?;
        db::commit(st)?;
    }
    Ok(h.told)
}

/// A message sent from here, in its account's Sent folder; `append`: its server doesn't put it there itself.
pub fn sent(st: &Store, a: &Account, id: i64, append: bool) -> Result<()> {
    let folder = folder_for(st, &a.id, "sent")?;
    place_for_now(st, id, &a.id, &folder)?;
    if append {
        db::exec(
            st,
            "INSERT INTO mail_ops(account, inbox_id, what, folder, at) VALUES (?, ?, 'append', ?, ?)",
            &[text(&a.id), int(id), text(&folder), Py::Float(now())],
        )?;
    }
    db::commit(st)
}

/// The messages of a view, for doing something to all of it (emptying the bin).
pub fn all_of(st: &Store, a: &Asked) -> Result<Vec<i64>> {
    people::ensure(st)?;
    let (c, _) = condition(st, a)?;
    let mut args = c.args;
    args.push(int(MOST_AT_ONCE as i64));
    Ok(db::all(
        st,
        &format!(
            "SELECT id FROM (SELECT i.id AS id, COALESCE(i.dated, i.at) AS t FROM mail_inbox i WHERE {} \
             ORDER BY t DESC, i.id DESC LIMIT ?) ORDER BY t, id",
            c.sql.join(" AND ")
        ),
        &args,
    )?
    .iter()
    .filter_map(|r| get_i(r, "id"))
    .collect())
}

/// The account's own addresses, lower case.
pub fn mine(set: &MailSettings) -> HashSet<String> {
    set.accounts
        .iter()
        .map(|a: &Account| a.user.trim().to_lowercase())
        .filter(|u| u.contains('@'))
        .collect()
}

/// `Ada <ada@example.com>, "L, Bob" <bob@example.com>` cut between people.
fn cut(list: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut quoted, mut kept) = (false, false);
    for c in list.chars() {
        if c == '"' && !kept {
            quoted = !quoted;
        }
        if c == ',' && !quoted {
            out.push(String::new());
        } else if let Some(one) = out.last_mut() {
            one.push(c);
        }
        kept = c == '\\' && !kept;
    }
    out.iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The name and address in `Ada <ada@example.com>`.
fn halves(who: &str) -> Option<(String, String)> {
    let (name, address) = match who.rsplit_once('<') {
        Some((n, a)) => (n.trim().trim_matches('"').trim(), a.trim_end_matches('>')),
        None => ("", who),
    };
    let address = address.trim().to_lowercase();
    (address.contains('@') && !address.contains(char::is_whitespace))
        .then(|| (name.replace("\\\"", "\""), address))
}

/// Who to write to, for what's typed: those the person has written to first, then those who write most. Lists and
/// machines (`noreply`) are left out.
pub fn contacts(st: &Store, q: &str, mine: &HashSet<String>, limit: usize) -> Result<Value> {
    people::ensure(st)?;
    let q = q.trim().to_lowercase();
    let like = format!("%{}%", q.replace(['%', '_'], ""));
    let mut found: std::collections::HashMap<String, (String, f64)> = Default::default();
    let mut add = |name: &str, address: &str, worth: f64| {
        let machine = crate::answer::MACHINES
            .iter()
            .any(|m| address.starts_with(m));
        let hit = q.is_empty()
            || address.starts_with(&q)
            || address.split('@').nth(1).is_some_and(|d| d.starts_with(&q))
            || name
                .to_lowercase()
                .split_whitespace()
                .any(|w| w.starts_with(&q))
            || name.to_lowercase().starts_with(&q);
        if machine || !hit || mine.contains(address) {
            return;
        }
        let f = found.entry(address.to_string()).or_default();
        f.1 += worth;
        if f.0.is_empty() {
            f.0 = name.to_string();
        }
    };
    let written = db::all(
        st,
        "SELECT i.people FROM mail_inbox i WHERE i.id IN (SELECT p.inbox_id FROM mail_places p JOIN mail_folders f \
         ON f.account = p.account AND f.name = p.folder WHERE f.role = 'sent') AND lower(i.people) LIKE ? \
         ORDER BY i.dated DESC LIMIT 500",
        &[text(&like)],
    )?;
    for r in &written {
        for w in cut(&get_s(r, "people").unwrap_or_default()) {
            if let Some((n, a)) = halves(&w) {
                add(&n, &a, 50.0);
            }
        }
    }
    for r in db::all(
        st,
        "SELECT from_address AS address, MAX(from_name) AS name, COUNT(*) AS n FROM mail_inbox \
         WHERE bulk = 0 AND from_address IS NOT NULL AND (lower(from_address) LIKE ?1 OR lower(from_name) LIKE ?1) \
         GROUP BY from_address ORDER BY n DESC LIMIT 200",
        &[text(&like)],
    )? {
        let address = get_s(&r, "address").unwrap_or_default().to_lowercase();
        let n = get_i(&r, "n").unwrap_or(0).min(40);
        add(&get_s(&r, "name").unwrap_or_default(), &address, n as f64);
    }
    // the person's own contacts (ADR-203), whether or not they've written before
    if !db::all(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = 'contact_values'",
        &[],
    )?
    .is_empty()
    {
        for r in db::all(
            st,
            "SELECT v.value AS address, COALESCE(p.name, c.name) AS name FROM contact_values v \
             JOIN contact_cards c ON c.id = v.card_id LEFT JOIN voices p ON p.id = c.voice_id \
             WHERE v.kind = 'email' AND c.gone IS NULL AND (v.value LIKE ?1 OR lower(COALESCE(p.name, c.name)) LIKE ?1) \
             ORDER BY name LIMIT 200",
            &[text(&like)],
        )? {
            let address = get_s(&r, "address").unwrap_or_default();
            add(&get_s(&r, "name").unwrap_or_default(), &address, 25.0);
        }
    }
    let mut list: Vec<(String, (String, f64))> = found.into_iter().collect();
    list.sort_by(|a, b| b.1.1.total_cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(limit);
    Ok(
        json!({"people": list.iter().map(|(a, (n, _))| json!({"address": a, "name": n})).collect::<Vec<_>>()}),
    )
}
