//! Old mail in one file: an mbox (what Gmail's Takeout, Thunderbird and Apple Mail export) read message by message,
//! never whole in memory, and each message taken in as a watched account's mail is: judged by the relevance rules
//! ([`crate::relevance`]), kept in the Inbox, and catalogued as an email resource when it's worth keeping (or all of
//! them, when asked).
//!
//! Each message's file is `<home>/mail/mbox-x<id>/spool/<checksum>.eml`, beside the accounts' own, so the backups
//! carry it (ADR-122). A message already in the Inbox (the same Message-ID, or the same bytes) isn't taken twice, so
//! running it again over a file that grew takes only what's new.

use std::io::{self, BufRead, Read};
use std::path::Path;

use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::{dict, s};
use pycompat::Py;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{inbox, parse, people, relevance, watch};

/// The longest line read in one go; a longer one (a message on one line) is put together from pieces.
const LINE: u64 = 1 << 20;
/// A message bigger than this is left out, counted.
pub const MAX_MESSAGE: usize = 150 * 1024 * 1024;

/// One message of the file.
pub struct Message {
    /// Its place in the file, from 1.
    pub n: u64,
    /// How far into the file its end is, in bytes.
    pub end: u64,
    /// None: bigger than [`MAX_MESSAGE`].
    pub raw: Option<Vec<u8>>,
}

/// A line that starts a message: `From someone Mon Jan  5 10:00:00 2026`.
fn starts_message(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"From ") else {
        return false;
    };
    rest.windows(5).any(|w| {
        w[0].is_ascii_digit()
            && w[1].is_ascii_digit()
            && w[2] == b':'
            && w[3].is_ascii_digit()
            && w[4].is_ascii_digit()
    })
}

/// A body line kept from looking like a new message: `>From `, `>>From `.
fn is_quoted_from(line: &[u8]) -> bool {
    let bare = line.iter().take_while(|b| **b == b'>').count();
    bare > 0 && line[bare..].starts_with(b"From ")
}

fn blank(line: &[u8]) -> bool {
    matches!(line, b"\n" | b"\r\n")
}

/// The file's messages, one at a time.
pub struct Reader<R> {
    from: R,
    at: u64,
    n: u64,
    /// Inside a message (its `From ` line read).
    open: bool,
    done: bool,
}

impl<R: BufRead> Reader<R> {
    /// Refuses a file that doesn't start as an mbox does.
    pub fn new(from: R) -> io::Result<Reader<R>> {
        let mut r = Reader {
            from,
            at: 0,
            n: 0,
            open: false,
            done: false,
        };
        let mut line = Vec::new();
        loop {
            line.clear();
            if r.line(&mut line)? == 0 {
                r.done = true;
                return Ok(r);
            }
            if blank(&line) {
                continue;
            }
            if starts_message(&line) {
                r.open = true;
                return Ok(r);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "this isn't a mailbox file (an mbox starts with a line such as \"From ada@example.com Mon Jan  5 10:00:00 2026\")",
            ));
        }
    }

    fn line(&mut self, into: &mut Vec<u8>) -> io::Result<usize> {
        let n = (&mut self.from).take(LINE).read_until(b'\n', into)?;
        self.at += n as u64;
        Ok(n)
    }

    /// The next message; None at the end.
    pub fn next_message(&mut self) -> io::Result<Option<Message>> {
        if self.done || !self.open {
            return Ok(None);
        }
        let mut raw = Vec::new();
        let mut too_big = false;
        let mut line = Vec::new();
        let (mut after_blank, mut line_start) = (false, true);
        let end;
        loop {
            line.clear();
            let before = self.at;
            if self.line(&mut line)? == 0 {
                self.done = true;
                end = before;
                break;
            }
            if line_start && after_blank && starts_message(&line) {
                end = before;
                break;
            }
            let text = if line_start && is_quoted_from(&line) {
                &line[1..]
            } else {
                &line[..]
            };
            if raw.len() + text.len() > MAX_MESSAGE {
                too_big = true;
                raw = Vec::new();
            }
            if !too_big {
                raw.extend_from_slice(text);
            }
            after_blank = line_start && blank(&line);
            line_start = line.ends_with(b"\n");
        }
        self.n += 1;
        Ok(Some(Message {
            n: self.n,
            end,
            raw: (!too_big).then_some(raw),
        }))
    }
}

/// A message its program had thrown away: Gmail's Spam and Trash labels, Thunderbird's deleted ones (kept in the file
/// until the folder is compacted).
fn thrown_away(raw: &[u8]) -> bool {
    let head = raw
        .windows(2)
        .position(|w| w == b"\n\n")
        .or_else(|| raw.windows(4).position(|w| w == b"\r\n\r\n"))
        .unwrap_or(raw.len())
        .min(64 * 1024);
    let head = String::from_utf8_lossy(&raw[..head]);
    let value = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
    };
    if let Some(labels) = value("X-Gmail-Labels")
        && labels
            .split(',')
            .any(|l| matches!(l.trim().trim_matches('"'), "Spam" | "Trash" | "Bin"))
    {
        return true;
    }
    value("X-Mozilla-Status")
        .and_then(|v| u32::from_str_radix(&v, 16).ok())
        .is_some_and(|v| v & 0x0008 != 0)
}

/// What a mailbox file gave.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub messages: u64,
    /// Emails that are part of the library now.
    pub taken: u64,
    /// Kept in the Inbox, held back.
    pub held: u64,
    /// Here already.
    pub had: u64,
    /// In its program's spam or bin.
    pub thrown_away: u64,
    /// Too big, or not an email.
    pub unread: u64,
}

impl Report {
    pub fn json(&self) -> Value {
        json!({"messages": self.messages, "taken": self.taken, "held": self.held, "had": self.had,
               "thrown_away": self.thrown_away, "unread": self.unread})
    }
}

/// The folder a mailbox's messages are kept in, and what the Inbox calls it (its `account`).
pub fn account_of(resource_id: i64) -> String {
    format!("mbox-x{resource_id}")
}

/// What to do with the messages.
pub struct Take<'a> {
    pub api: &'a Api,
    pub resource_id: i64,
    /// Every message becomes part of the library, not only what the rules say is worth it.
    pub all: bool,
    /// Skip the messages before this place in the file (a run stopped halfway goes on from there).
    pub after: u64,
    /// Called now and then with the messages done and the bytes read; false stops.
    pub going: &'a dyn Fn(u64, u64) -> bool,
}

/// The mailbox at `path` taken in.
pub fn take(path: &Path, t: &Take<'_>) -> Result<Report, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut reader = Reader::new(io::BufReader::with_capacity(1 << 18, file)).map_err(says)?;
    let st = t
        .api
        .store()
        .map_err(|e| format!("the catalogue: {}", e.message))?;
    let wrong = |e: fusion_config::PyError| format!("the catalogue: {}", e.message);
    people::ensure(&st).map_err(wrong)?;
    let account = account_of(t.resource_id);
    let spool = fusion_reads::api::home(t.api)
        .join(crate::settings::DIR)
        .join(&account)
        .join("spool");
    std::fs::create_dir_all(&spool).map_err(|e| format!("make {}: {e}", spool.display()))?;
    let mut report = Report::default();
    while let Some(m) = reader.next_message().map_err(says)? {
        if m.n <= t.after {
            continue;
        }
        if !(t.going)(m.n - 1, m.end) {
            return Err("stopped".into());
        }
        report.messages += 1;
        let Some(raw) = m.raw else {
            report.unread += 1;
            continue;
        };
        if thrown_away(&raw) {
            report.thrown_away += 1;
            continue;
        }
        let Ok(email) = parse::parse(&raw) else {
            report.unread += 1;
            continue;
        };
        let name = format!("{:x}", Sha256::digest(&raw));
        let file = spool.join(format!("{}.eml", &name[..24]));
        let kept = file.to_string_lossy().into_owned();
        if let Some((row, resource)) =
            inbox::known(&st, &kept, email.message_id.as_deref()).map_err(wrong)?
        {
            if t.all && resource.is_none() {
                watch::import(t.api, row)?;
                report.taken += 1;
            } else {
                report.had += 1;
            }
            continue;
        }
        // written whole or not at all: a file here is a message
        let part = spool.join(format!(".{name}.part"));
        fusion_crypt::door::write(&part, raw.as_slice())
            .and_then(|_| std::fs::rename(&part, &file))
            .map_err(|e| format!("write {}: {e}", file.display()))?;
        let known = relevance::Known::cached(&st).map_err(wrong)?;
        let verdict = relevance::judge(&email, &known, "");
        let url = format!("mbox:x{}#{}", t.resource_id, m.n);
        let id = if verdict.relevant || t.all {
            Some(watch::catalogue_path(t.api, &file, &url, None)?)
        } else {
            None
        };
        inbox::record(
            &st,
            &inbox::Row {
                account: &account,
                path: &kept,
                url: Some(&url),
                size: i64::try_from(raw.len()).ok(),
                email: Some(&email),
                verdict: &verdict,
                resource_id: id,
            },
        )
        .map_err(|e| format!("the Inbox: {}", e.message))?;
        match id {
            Some(id) => {
                report.taken += 1;
                t.api.publish(&dict([
                    ("type", s("resource.added")),
                    ("resource_id", Py::Int(id.into())),
                ]));
            }
            None => report.held += 1,
        }
    }
    Ok(report)
}

fn says(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::InvalidData => e.to_string(),
        _ => format!("read the mailbox: {e}"),
    }
}

/// How many of the mailbox's messages the Inbox has.
pub fn count(st: &fusion_catalogue::Store, resource_id: i64) -> fusion_config::Result<i64> {
    people::ensure(st)?;
    Ok(db::i(&db::scalar(
        st,
        "SELECT COUNT(*) FROM mail_inbox WHERE account = ?",
        &[Py::Str(account_of(resource_id).as_str().into())],
    )?)
    .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(raw: &[u8]) -> Vec<String> {
        let mut r = Reader::new(raw).unwrap();
        let mut out = Vec::new();
        while let Some(m) = r.next_message().unwrap() {
            out.push(String::from_utf8(m.raw.unwrap()).unwrap());
        }
        out
    }

    #[test]
    fn messages_are_split_at_their_from_lines_only() {
        let raw = b"From ada@example.com Mon Jan  5 10:00:00 2026\nSubject: One\n\nFrom here on it's text.\n\n\
From the start, at noon.\n>From quoted\n>>From twice\n\nFrom 17 Tue Jan 06 09:00:00 +0000 2026\r\nSubject: Two\r\n\r\nBye\r\n";
        let m = all(raw);
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(m[0].starts_with("Subject: One\n\nFrom here on"), "{m:?}");
        assert!(m[0].contains("\nFrom quoted\n>From twice\n"), "{m:?}");
        assert_eq!(m[1], "Subject: Two\r\n\r\nBye\r\n");
    }

    #[test]
    fn a_line_longer_than_a_read_is_one_line() {
        let long = "x".repeat(LINE as usize + 10);
        let raw = format!(
            "From a@b.c Mon Jan  5 10:00:00 2026\nSubject: Long\n\n{long}From 10:00\n\nFrom a@b.c Mon Jan  5 10:00:00 2026\nSubject: Next\n\n."
        );
        let m = all(raw.as_bytes());
        assert_eq!(m.len(), 2);
        assert!(m[0].contains(&long));
    }

    #[test]
    fn another_kind_of_file_is_refused_and_an_empty_one_is_no_mail() {
        assert!(Reader::new(&b"%PDF-1.4\n"[..]).is_err());
        assert!(all(b"").is_empty());
    }

    #[test]
    fn spam_and_deleted_mail_is_known() {
        assert!(thrown_away(
            b"X-Gmail-Labels: Archived,Spam\nSubject: x\n\nhi"
        ));
        assert!(!thrown_away(
            b"X-Gmail-Labels: Inbox,Important\nSubject: x\n\nX-Gmail-Labels: Spam"
        ));
        assert!(thrown_away(b"X-Mozilla-Status: 0009\r\n\r\nhi"));
        assert!(!thrown_away(b"X-Mozilla-Status: 0001\r\n\r\nhi"));
    }
}
