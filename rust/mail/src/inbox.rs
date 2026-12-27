//! The Inbox (ADR-122): every message the watched accounts took, with what the relevance rules said
//! ([`crate::relevance`]). Relevant mail is a resource (searchable, in collections, datasets and the graph); the rest is
//! held back: its file and its row here, shown dimmed in the Inbox until the user imports it.
//!
//! Email catalogued before the Inbox came is added to it as it's first listed ([`backfill`]).

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::parse::{self, Email};
use crate::people;
use crate::relevance::{self, Known, Verdict};

/// What the Inbox shows: the relevant mail, everything, only what was held back, or what of that waits for the user
/// (from a person, not a mailing, and not left out yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    Relevant,
    All,
    Held,
    Waiting,
}

impl Show {
    pub fn parse(s: Option<&str>) -> std::result::Result<Show, String> {
        match s.map(str::trim).unwrap_or("relevant") {
            "" | "relevant" => Ok(Show::Relevant),
            "all" => Ok(Show::All),
            "held" => Ok(Show::Held),
            "waiting" => Ok(Show::Waiting),
            other => Err(format!(
                "show: relevant, all, held or waiting, not {other:?}"
            )),
        }
    }
}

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

/// A message's row: where it is and what it is.
pub struct Row<'a> {
    pub account: &'a str,
    pub path: &'a str,
    pub url: Option<&'a str>,
    pub size: Option<i64>,
    pub email: Option<&'a Email>,
    pub verdict: &'a Verdict,
    pub resource_id: Option<i64>,
}

fn attachments_json(e: &Email) -> String {
    let list: Vec<Value> = e
        .attachments
        .iter()
        .map(|a| {
            json!({"name": a.name, "mime": a.mime, "size": a.data.len(),
                   "meaningful": relevance::meaningful(a).is_some()})
        })
        .collect();
    Value::Array(list).to_string()
}

/// The message kept (or brought up to date, found by its file): its row's id.
pub fn record(st: &Store, r: &Row<'_>) -> Result<i64> {
    people::ensure(st)?;
    let e = r.email;
    let from = e.and_then(|e| e.from.first());
    db::exec(
        st,
        "INSERT INTO mail_inbox(account, path, url, size, message_id, subject, from_address, from_name, dated, \
         attachments, bulk, relevant, reasons, resource_id, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(path) DO UPDATE SET relevant = excluded.relevant, reasons = excluded.reasons, \
         resource_id = COALESCE(excluded.resource_id, resource_id)",
        &[
            text(r.account),
            text(r.path),
            opt(r.url),
            r.size.map_or(Py::None, int),
            opt(e.and_then(|e| e.message_id.as_deref())),
            opt(e.and_then(|e| e.subject.as_deref())),
            opt(from.map(|w| w.address.as_str())),
            opt(from.and_then(|w| w.name.as_deref())),
            e.and_then(|e| e.date)
                .map_or(Py::None, |d| Py::Float(d as f64)),
            e.map_or(Py::None, |e| text(&attachments_json(e))),
            int(i64::from(e.is_some_and(|e| e.bulk))),
            int(i64::from(r.verdict.relevant)),
            text(&serde_json::to_string(&r.verdict.reasons).unwrap_or_default()),
            r.resource_id.map_or(Py::None, int),
            Py::Float(now()),
        ],
    )?;
    db::commit(st)?;
    db::i(&db::scalar(
        st,
        "SELECT id FROM mail_inbox WHERE path = ?",
        &[text(r.path)],
    )?)
    .ok_or_else(|| PyError::new("RuntimeError", "the message wasn't kept"))
}

/// The message's resource, now that it has one.
pub fn imported(st: &Store, id: i64, resource_id: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE mail_inbox SET resource_id = ? WHERE id = ?",
        &[int(resource_id), int(id)],
    )?;
    db::commit(st)
}

/// Email resources catalogued before the Inbox (or dropped in a watched folder) added to it, `limit` at a time:
/// how many were added. Each is judged as new mail is, and keeps its resource.
pub fn backfill(st: &Store, limit: i64) -> Result<usize> {
    people::ensure(st)?;
    let rows = db::all(
        st,
        "SELECT r.id, r.path, r.url, r.size, r.watch_path FROM resources r WHERE r.kind = 'email' \
         AND r.path IS NOT NULL AND r.parent_id IS NULL \
         AND NOT EXISTS (SELECT 1 FROM mail_inbox i WHERE i.path = r.path) ORDER BY r.id DESC LIMIT ?",
        &[int(limit.clamp(1, 5000))],
    )?;
    if rows.is_empty() {
        return Ok(0);
    }
    let known = Known::cached(st)?;
    let mut n = 0;
    for r in rows {
        let path = db::at(&r, "path").to_str();
        let account = db::at(&r, "watch_path")
            .to_str()
            .strip_prefix("imap:")
            .unwrap_or_default()
            .to_string();
        let email = std::fs::read(&path)
            .ok()
            .and_then(|b| parse::parse(&b).ok());
        let verdict = match &email {
            Some(e) => relevance::judge(e, &known, ""),
            None => Verdict {
                relevant: false,
                reasons: vec!["its file can't be read as an email".into()],
            },
        };
        let url = match db::at(&r, "url") {
            Py::Str(u) => Some(u.clone()),
            _ => None,
        };
        record(
            st,
            &Row {
                account: &account,
                path: &path,
                url: url.as_deref(),
                size: db::i(db::at(&r, "size")),
                email: email.as_ref(),
                verdict: &verdict,
                resource_id: db::i(db::at(&r, "id")),
            },
        )?;
        n += 1;
    }
    Ok(n)
}

fn row_json(st: &Store, r: &pycompat::Dict) -> Result<Value> {
    let s = |k: &str| match db::at(r, k) {
        Py::Str(t) if !t.is_empty() => json!(t),
        _ => Value::Null,
    };
    let parsed = |k: &str| match db::at(r, k) {
        Py::Str(t) => serde_json::from_str::<Value>(t).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let rid = db::i(db::at(r, "resource_id"));
    let people: Vec<Value> = match rid {
        Some(id) => fusion_resources::people::of_resource(st, fusion_resources::Ref::Resource(id))?
            .iter()
            .map(|p| match p {
                Py::Dict(d) => json!(db::at(d, "name").to_str()),
                _ => Value::Null,
            })
            .collect(),
        None => Vec::new(),
    };
    Ok(json!({
        "id": db::i(db::at(r, "id")),
        "account": s("account"),
        "subject": s("subject"),
        "from": {"address": s("from_address"), "name": s("from_name")},
        "dated": fusion_reads::py::number(db::at(r, "dated")),
        "attachments": parsed("attachments"),
        "bulk": db::i(db::at(r, "bulk")).unwrap_or(0) == 1,
        "relevant": db::i(db::at(r, "relevant")).unwrap_or(0) == 1,
        "reasons": parsed("reasons"),
        "resource_id": rid,
        "ref": rid.map(|i| format!("x{i}")),
        "people": people,
        "size": db::i(db::at(r, "size")),
    }))
}

/// A page of the Inbox, newest first: `{total, relevant, held, items}`. `q` looks in the subject and the sender;
/// `resource` finds the message that is that email resource.
pub fn list(
    st: &Store,
    show: Show,
    q: Option<&str>,
    account: Option<&str>,
    resource: Option<i64>,
    offset: i64,
    limit: i64,
) -> Result<Value> {
    people::ensure(st)?;
    let like = format!("%{}%", q.unwrap_or_default().trim());
    let account = account.map(str::trim).filter(|a| !a.is_empty());
    let shown = match show {
        Show::Relevant => "(relevant = 1 OR resource_id IS NOT NULL)",
        Show::All => "1",
        Show::Held => "(relevant = 0 AND resource_id IS NULL)",
        Show::Waiting => "(relevant = 0 AND resource_id IS NULL AND bulk = 0 AND left_out IS NULL)",
    };
    let filter = "(COALESCE(subject, '') LIKE ?1 OR COALESCE(from_address, '') LIKE ?1 \
                  OR COALESCE(from_name, '') LIKE ?1) AND (?2 IS NULL OR account = ?2) \
                  AND (?5 IS NULL OR resource_id = ?5)";
    let args = [
        text(&like),
        opt(account),
        Py::None,
        Py::None,
        resource.map_or(Py::None, int),
    ];
    let count = |extra: &str| -> Result<i64> {
        Ok(db::i(&db::scalar(
            st,
            &format!("SELECT COUNT(*) FROM mail_inbox WHERE {filter} AND {extra}"),
            &args,
        )?)
        .unwrap_or(0))
    };
    let total = count(shown)?;
    let relevant = count("(relevant = 1 OR resource_id IS NOT NULL)")?;
    let held = count("(relevant = 0 AND resource_id IS NULL)")?;
    let mut page_args = args.to_vec();
    page_args[2] = int(limit.clamp(1, 500));
    page_args[3] = int(offset.max(0));
    let rows = db::all(
        st,
        &format!(
            "SELECT * FROM mail_inbox WHERE {filter} AND {shown} \
             ORDER BY COALESCE(dated, at) DESC, id DESC LIMIT ?3 OFFSET ?4"
        ),
        &page_args,
    )?;
    let items = rows
        .iter()
        .map(|r| row_json(st, r))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"total": total, "relevant": relevant, "held": held, "items": items}))
}

/// A held-back message left out for good (To review stops asking about it), or asked about again.
pub fn leave_out(st: &Store, id: i64, out: bool) -> Result<()> {
    row(st, id)?;
    let when = if out { Py::Float(now()) } else { Py::None };
    db::exec(
        st,
        "UPDATE mail_inbox SET left_out = ? WHERE id = ?",
        &[when, int(id)],
    )?;
    Ok(())
}

/// A row as it's kept.
pub fn row(st: &Store, id: i64) -> Result<pycompat::Dict> {
    people::ensure(st)?;
    db::one(st, "SELECT * FROM mail_inbox WHERE id = ?", &[int(id)])?
        .ok_or_else(|| PyError::new("KeyError", format!("no message {id} in the Inbox")))
}

/// The longest body shown, in characters.
const BODY_SHOWN: usize = 200_000;

/// One message to read: its row, and the message itself (headers, body, attachments).
pub fn get(st: &Store, id: i64) -> Result<Value> {
    let r = row(st, id)?;
    let mut out = row_json(st, &r)?;
    let path = db::at(&r, "path").to_str();
    let message = match std::fs::read(&path).ok().map(|b| parse::parse(&b)) {
        Some(Ok(e)) => {
            let who = |l: &[parse::Who]| l.iter().map(parse::Who::display).collect::<Vec<_>>();
            let body: String = e.body.chars().take(BODY_SHOWN).collect();
            json!({
                "subject": e.subject, "from": who(&e.from), "to": who(&e.to), "cc": who(&e.cc),
                "date": e.date_text, "body": body, "cut": e.body.chars().count() > BODY_SHOWN,
            })
        }
        Some(Err(_)) => json!({"error": "This file can't be read as an email."}),
        None => json!({"error": "The message's file is no longer there."}),
    };
    if let Some(o) = out.as_object_mut() {
        o.insert("message".into(), message);
    }
    Ok(out)
}
