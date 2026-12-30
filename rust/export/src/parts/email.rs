//! Email as mbox files, a folder of an account in each: what Thunderbird, Apple Mail and Gmail's own export use.
//!
//! A message is written once, byte for byte as it arrived (but for its line ends, and `>` before a line that would look
//! like the start of the next one). One that's in several folders goes in the first, with all of them named in
//! `X-Gmail-Labels`, as Gmail's export says it; read and starred go in `Status` and `X-Status`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use fusion_crypt::door;
use fusion_mail::{boxes, settings};
use serde_json::Value;

use crate::files::tame;
use crate::out::{Go, slashed};
use crate::parts::people::slash;
use crate::{Ctx, sql};

/// A folder by its name on the server, and what it's for.
struct Folder {
    shown: String,
    role: String,
}

/// Which of a message's folders it goes in: the lowest.
fn rank(role: &str) -> u8 {
    match role {
        "inbox" => 0,
        "sent" => 1,
        "" => 2,
        "drafts" => 3,
        "archive" => 4,
        "flagged" => 5,
        "junk" => 7,
        "trash" => 8,
        _ => 6, // (all mail)
    }
}

/// `Mon Jan  5 10:00:00 2026`, in UTC.
fn mailed(at: f64) -> String {
    let secs = at.max(0.0) as i64;
    let iso = fusion_xmp::iso_utc(secs as f64); // 2026-01-05T10:00:00Z
    let part = |a: usize, b: usize| iso.get(a..b).unwrap_or("00");
    let month = part(5, 7).parse::<usize>().unwrap_or(1).clamp(1, 12) - 1;
    let day = part(8, 10).parse::<u32>().unwrap_or(1);
    let days = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {} {day:2} {} {}",
        days[(secs / 86_400 % 7) as usize],
        months[month],
        part(11, 19),
        part(0, 4)
    )
}

/// Words in a header: as they are, or encoded when they aren't plain letters.
fn header(t: &str) -> String {
    let t = t.replace(['\r', '\n'], " ");
    if t.is_ascii() {
        return t;
    }
    let mut out = Vec::new();
    let mut piece = String::new();
    for c in t.chars() {
        if piece.len() + c.len_utf8() > 42 {
            out.push(std::mem::take(&mut piece));
        }
        piece.push(c);
    }
    out.push(piece);
    out.iter()
        .map(|p| {
            let b = base64::engine::general_purpose::STANDARD.encode(p);
            format!("=?UTF-8?B?{b}?=")
        })
        .collect::<Vec<_>>()
        .join("\r\n ")
        .replace("\r\n", "\n")
}

/// A message as an mbox has it.
fn boxed(raw: &[u8], from: &str, at: f64, more: &[(&str, String)]) -> Vec<u8> {
    let from: String = from.chars().filter(|c| c.is_ascii_graphic()).collect();
    let from = if from.is_empty() {
        "MAILER-DAEMON"
    } else {
        &from
    };
    let mut out = Vec::with_capacity(raw.len() + 256);
    out.extend_from_slice(format!("From {from} {}\n", mailed(at)).as_bytes());
    for (k, v) in more.iter().filter(|(_, v)| !v.is_empty()) {
        out.extend_from_slice(format!("{k}: {v}\n").as_bytes());
    }
    // (saved out of another mbox, it may still have that one's first line)
    let mut lines = raw.split_inclusive(|b| *b == b'\n').peekable();
    if lines.peek().is_some_and(|l| l.starts_with(b"From ")) {
        lines.next();
    }
    for l in lines {
        let quotes = l.iter().take_while(|b| **b == b'>').count();
        if l[quotes..].starts_with(b"From ") {
            out.push(b'>');
        }
        match l.strip_suffix(b"\r\n") {
            Some(l) => {
                out.extend_from_slice(l);
                out.push(b'\n');
            }
            None => out.extend_from_slice(l),
        }
    }
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    out.push(b'\n');
    out
}

struct Message {
    path: String,
    size: u64,
    from: String,
    name: String,
    at: f64,
    subject: String,
    seen: bool,
    starred: bool,
    folders: Vec<String>,
}

pub fn email(c: &mut Ctx) -> Go<usize> {
    if !c.has_table("mail_inbox") {
        return Ok(0);
    }
    let accounts: BTreeMap<String, String> = settings::load(&c.home)
        .accounts
        .into_iter()
        .map(|a| {
            let name = if a.user.is_empty() { a.title } else { a.user };
            (a.id, name)
        })
        .collect();
    let named = |id: &str| match accounts.get(id).filter(|n| !n.is_empty()) {
        Some(n) => n.clone(),
        None if id.is_empty() || id.starts_with("mbox-") => "Brought in from files".into(),
        None => id.to_string(),
    };
    let mut folders: BTreeMap<(String, String), Folder> = BTreeMap::new();
    let mut places: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    if c.has_table("mail_places") {
        for r in sql::all(
            &c.st,
            "SELECT account, name, shown, role FROM mail_folders",
            &[],
        )? {
            folders.insert(
                (sql::text(&r, "account"), sql::text(&r, "name")),
                Folder {
                    shown: sql::text(&r, "shown"),
                    role: sql::text(&r, "role"),
                },
            );
        }
        for r in sql::all(
            &c.st,
            "SELECT DISTINCT inbox_id, folder FROM mail_places WHERE inbox_id IS NOT NULL",
            &[],
        )? {
            if let Some(i) = sql::int(&r, "inbox_id") {
                places.entry(i).or_default().push(sql::text(&r, "folder"));
            }
        }
    }
    let role = |account: &str, name: &str| -> String {
        match folders.get(&(account.to_string(), name.to_string())) {
            Some(f) => f.role.clone(),
            None if name.eq_ignore_ascii_case("inbox") => "inbox".into(),
            None => String::new(),
        }
    };
    let shown = |account: &str, name: &str| -> String {
        if name.eq_ignore_ascii_case("inbox") {
            return "Inbox".into();
        }
        folders
            .get(&(account.to_string(), name.to_string()))
            .map(|f| f.shown.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.to_string())
    };
    // (columns that came later: an older library may not have them)
    let columns: Vec<String> = sql::all(
        &c.st,
        "SELECT name FROM pragma_table_info('mail_inbox')",
        &[],
    )?
    .iter()
    .map(|r| sql::text(r, "name"))
    .collect();
    let column = |n: &str, or: &str| {
        if columns.iter().any(|c| c == n) {
            n.to_string()
        } else {
            format!("{or} AS {n}")
        }
    };
    let mut all: BTreeMap<(String, String), Vec<Message>> = BTreeMap::new();
    for r in sql::all(
        &c.st,
        &format!(
            "SELECT id, account, path, url, size, subject, from_address, from_name, dated, at, {}, {} FROM mail_inbox \
             ORDER BY dated, id",
            column("seen", "1"),
            column("starred", "0")
        ),
        &[],
    )? {
        let account = sql::text(&r, "account");
        let mut at = sql::int(&r, "id")
            .and_then(|i| places.remove(&i))
            .unwrap_or_default();
        if at.is_empty() {
            at.extend(boxes::of_url(&sql::text(&r, "url")).map(|(f, _, _)| f));
        }
        if at.is_empty() {
            at.push("INBOX".into());
        }
        at.sort_by_key(|f| rank(&role(&account, f)));
        let at: Vec<String> = at.iter().map(|f| shown(&account, f)).collect();
        all.entry((named(&account), at[0].clone()))
            .or_default()
            .push(Message {
                path: sql::text(&r, "path"),
                size: sql::int(&r, "size")
                    .and_then(|n| u64::try_from(n).ok())
                    .unwrap_or(0),
                from: sql::text(&r, "from_address"),
                name: sql::text(&r, "from_name"),
                at: sql::num(&r, "dated")
                    .or_else(|| sql::num(&r, "at"))
                    .unwrap_or(0.0),
                subject: sql::text(&r, "subject"),
                // (NULL: from before this was kept, so read)
                seen: sql::int(&r, "seen") != Some(0),
                starred: sql::int(&r, "starred") == Some(1),
                folders: at,
            });
    }
    let mut rows = vec![sql::row([
        "account", "folders", "date", "from", "address", "subject", "read", "starred", "file",
    ])];
    let mut n = 0;
    for ((account, folder), messages) in &all {
        let rel = place(account, folder);
        let rel = c.out.free(&rel);
        let mut to = c.out.start(&rel)?;
        for m in messages {
            c.go()?;
            c.step(m.size);
            let raw = match door::read(Path::new(&m.path)) {
                Ok(b) => b,
                Err(e) => {
                    c.out.miss(
                        format!("The email {:?} from {}", m.subject, m.from),
                        format!("Its file couldn't be read: {e}"),
                    );
                    continue;
                }
            };
            let mut labels = m.folders.clone();
            labels.push(if m.seen { "Opened" } else { "Unread" }.into());
            if m.starred {
                labels.push("Starred".into());
            }
            to.add(boxed(
                &raw,
                &m.from,
                m.at,
                &[
                    ("Status", if m.seen { "RO" } else { "O" }.into()),
                    ("X-Status", if m.starred { "F" } else { "" }.into()),
                    ("X-Gmail-Labels", header(&labels.join(","))),
                ],
            ))?;
            rows.push(vec![
                account.clone(),
                m.folders.join("; "),
                fusion_xmp::iso_utc(m.at),
                m.name.clone(),
                m.from.clone(),
                m.subject.clone(),
                if m.seen { "yes" } else { "no" }.into(),
                if m.starred { "yes" } else { "" }.into(),
                slashed(&rel),
            ]);
            n += 1;
        }
        c.out.finish(to)?;
    }
    if n > 0 {
        c.out.put("Email/email.csv", sql::csv(&rows))?;
    }
    if c.has_table("mail_drafts") {
        n += drafts(c, &named)?;
    }
    Ok(n)
}

fn place(account: &str, folder: &str) -> PathBuf {
    Path::new("Email")
        .join(tame(&slash(account)))
        .join(format!("{}.mbox", tame(&slash(folder))))
}

/// Letters that weren't sent yet.
fn drafts(c: &mut Ctx, named: &dyn Fn(&str) -> String) -> Go<usize> {
    let mut all: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for r in sql::all(
        &c.st,
        "SELECT id, account, to_list, cc_list, bcc_list, subject, html, text, quoted, files, updated FROM mail_drafts \
         WHERE state != 'sent' ORDER BY updated",
        &[],
    )? {
        let of = |k: &str| sql::text(&r, k);
        let account = named(&of("account"));
        let at = sql::num(&r, "updated").unwrap_or(0.0);
        const LINE: &str = "=_fusion_export_part";
        let coded = |b: &[u8]| -> String {
            let t = base64::engine::general_purpose::STANDARD.encode(b);
            t.as_bytes()
                .chunks(76)
                .map(|l| format!("{}\n", String::from_utf8_lossy(l)))
                .collect()
        };
        let words = if of("html").trim().is_empty() && of("quoted").is_empty() {
            format!(
                "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: base64\n\n{}",
                coded(of("text").as_bytes())
            )
        } else {
            let html = format!("{}{}", of("html"), of("quoted"));
            format!(
                "Content-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: base64\n\n{}",
                coded(html.as_bytes())
            )
        };
        let mut raw = String::new();
        for (k, v) in [
            ("From", account.clone()),
            ("To", of("to_list")),
            ("Cc", of("cc_list")),
            ("Bcc", of("bcc_list")),
            ("Subject", of("subject")),
        ] {
            if !v.is_empty() {
                raw.push_str(&format!("{k}: {}\n", header(&v)));
            }
        }
        raw.push_str("MIME-Version: 1.0\nX-Unsent: 1\n");
        raw.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{LINE}\"\n\n--{LINE}\n{words}"
        ));
        let files: Value = serde_json::from_str(&of("files")).unwrap_or(Value::Null);
        for f in files.as_array().into_iter().flatten() {
            let text = |k: &str| {
                f[k].as_str()
                    .unwrap_or_default()
                    .replace(['\r', '\n', '"'], " ")
            };
            // (a name of Fusion's own making: never a path)
            let file = tame(
                &f["file"]
                    .as_str()
                    .unwrap_or_default()
                    .replace(['/', '\\'], "_"),
            );
            let at = c
                .home
                .join(settings::DIR)
                .join("drafts")
                .join(of("id"))
                .join(file);
            match door::read(&at) {
                Ok(b) => raw.push_str(&format!(
                    "--{LINE}\nContent-Type: {}\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment; \
                     filename=\"{}\"\n\n{}",
                    if text("mime").is_empty() { "application/octet-stream".into() } else { text("mime") },
                    header(&text("name")),
                    coded(&b)
                )),
                Err(e) => c.out.miss(
                    format!("{}, attached to the draft {:?}", text("name"), of("subject")),
                    format!("It couldn't be read: {e}"),
                ),
            }
        }
        raw.push_str(&format!("--{LINE}--\n"));
        all.entry(account).or_default().push(boxed(
            raw.as_bytes(),
            "",
            at,
            &[("Status", "RO".into())],
        ));
    }
    let mut n = 0;
    for (account, letters) in all {
        n += letters.len();
        c.out
            .put(place(&account, "Not sent yet"), letters.concat())?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_whole_and_starts_only_once() {
        let raw = b"Subject: hi\r\n\r\nFrom here on\r\n>From there\r\nend";
        let b = boxed(
            raw,
            "ana@example.org",
            1_767_607_200.0,
            &[("Status", "RO".into()), ("X-Status", String::new())],
        );
        assert_eq!(
            String::from_utf8(b).unwrap(),
            "From ana@example.org Mon Jan  5 10:00:00 2026\nStatus: RO\nSubject: hi\n\n>From here on\n>>From there\nend\n\n"
        );
    }

    #[test]
    fn words_that_arent_plain_letters_are_encoded() {
        assert_eq!(header("Inbox,Opened"), "Inbox,Opened");
        assert_eq!(header("Büro"), "=?UTF-8?B?QsO8cm8=?=");
        assert!(header(&"é".repeat(60)).lines().all(|l| l.len() < 76));
        assert!(!header("a\nBcc: x").contains('\n'));
    }
}
