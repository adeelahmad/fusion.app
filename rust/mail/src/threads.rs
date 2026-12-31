//! Conversations: messages that answer each other are one thread, by the ids their headers carry (`Message-ID`,
//! `In-Reply-To`, `References`), whichever account or old mailbox each came from and in whatever order they came. A
//! message that joins two threads makes them one. Held-back mail is part of its thread too: the answer to an email
//! you kept is there to read even when the rules held it back.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use pycompat::Py;

use crate::parse::Email;

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

/// The most ids one message brings (a long list of References is cut to its newest).
const MOST_IDS: usize = 200;

/// The ids a message belongs with: its own, the one it answers and the ones before it.
fn ids(e: &Email) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in e
        .message_id
        .iter()
        .chain(e.in_reply_to.iter())
        .chain(e.references.iter().rev())
    {
        let id = id.trim().trim_matches(['<', '>']);
        if !id.is_empty() && id.len() <= 512 && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
        if out.len() == MOST_IDS {
            break;
        }
    }
    out
}

/// The Inbox's message `row` put in its thread (the thread's number is the first message's row).
pub fn place(st: &Store, row: i64, e: Option<&Email>) -> Result<i64> {
    let ids = e.map(ids).unwrap_or_default();
    let mut found: Vec<i64> = Vec::new();
    for id in &ids {
        if let Some(t) = db::one(
            st,
            "SELECT thread FROM mail_threads WHERE message_id = ?",
            &[text(id)],
        )?
        .and_then(|r| db::i(db::at(&r, "thread")))
            && !found.contains(&t)
        {
            found.push(t);
        }
    }
    let thread = found.iter().copied().min().unwrap_or(row);
    for other in found.iter().filter(|t| **t != thread) {
        for table in ["mail_threads", "mail_inbox"] {
            db::exec(
                st,
                &format!("UPDATE {table} SET thread = ? WHERE thread = ?"),
                &[int(thread), int(*other)],
            )?;
        }
    }
    for id in &ids {
        db::exec(
            st,
            "INSERT INTO mail_threads(message_id, thread) VALUES (?, ?) \
             ON CONFLICT(message_id) DO UPDATE SET thread = excluded.thread",
            &[text(id), int(thread)],
        )?;
    }
    db::exec(
        st,
        "UPDATE mail_inbox SET thread = ? WHERE id = ?",
        &[int(thread), int(row)],
    )?;
    Ok(thread)
}

/// Messages kept before threads were, put in theirs, `limit` at a time: how many were.
pub fn backfill(st: &Store, limit: i64) -> Result<usize> {
    crate::people::ensure(st)?;
    let rows = db::all(
        st,
        "SELECT id, path FROM mail_inbox WHERE thread IS NULL ORDER BY id LIMIT ?",
        &[int(limit.clamp(1, 5000))],
    )?;
    for r in &rows {
        let email = fusion_crypt::door::read(std::path::Path::new(&db::at(r, "path").to_str()))
            .ok()
            .and_then(|b| crate::parse::parse(&b).ok());
        if let Some(id) = db::i(db::at(r, "id")) {
            place(st, id, email.as_ref())?;
        }
    }
    if !rows.is_empty() {
        db::commit(st)?;
    }
    Ok(rows.len())
}

/// A message without the older ones it quotes: lines starting with `>`, and everything from "On … wrote:", an
/// Outlook "From: … Sent: …" block or "-----Original Message-----" on. The whole of it when that leaves nothing.
pub fn without_quotes(body: &str) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        let next = lines.get(i + 1).map_or("", |n| n.trim());
        let wrote = |s: &str| s.ends_with("wrote:") || s.ends_with("wrote :");
        let intro = t.starts_with("On ")
            && (wrote(t) || (t.len() < 200 && !next.is_empty() && wrote(next)))
            && lines[i + 1..]
                .iter()
                .find(|n| !n.trim().is_empty() && !wrote(n.trim()))
                .is_some_and(|n| n.trim_start().starts_with('>') || i > 0);
        let outlook = t.starts_with("From: ")
            && lines[i + 1..]
                .iter()
                .take(3)
                .any(|n| n.trim_start().starts_with("Sent: "));
        let original = t.trim_matches(['-', ' ']) == "Original Message" && t.starts_with("--");
        if intro || outlook || original {
            break;
        }
        if t.starts_with('>') {
            continue;
        }
        out.push(l);
    }
    let kept = out.join("\n").trim().to_string();
    if kept.is_empty() {
        body.trim().to_string()
    } else {
        kept
    }
}

/// Whether something was left out of what [`without_quotes`] kept, other than space at the ends of lines.
pub fn quotes(body: &str, own: &str) -> bool {
    let bare = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    bare(own) < bare(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_mail_is_left_out() {
        assert_eq!(
            without_quotes(
                "Yes, noon works.\n\nOn Mon, 5 Oct 2026 at 09:30, Ada <ada@example.com>\nwrote:\n> Noon?\n> Ada"
            ),
            "Yes, noon works."
        );
        assert_eq!(
            without_quotes("Fine.\r\n\r\nFrom: Ada\r\nSent: Monday\r\nTo: Bob\r\nNoon?"),
            "Fine."
        );
        assert_eq!(without_quotes("Ok\n-----Original Message-----\nold"), "Ok");
        assert_eq!(without_quotes("> only quotes"), "> only quotes");
        assert_eq!(
            without_quotes("On Monday I went home.\nIt rained."),
            "On Monday I went home.\nIt rained."
        );
    }

    #[test]
    fn space_left_out_is_not_a_quote() {
        let own = |b: &str| quotes(b, &without_quotes(b));
        assert!(!own("Hi,  \r\n\r\nSee you then.\r\n\r\n"));
        assert!(own("Yes.\n\nOn Mon, Ann wrote:\n> Coming?\n"));
    }
}
