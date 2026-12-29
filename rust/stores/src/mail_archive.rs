//! Every email goes into the backups (ADR-122), whether the relevance rules took it in or held it back: each account's
//! messages under `<home>/mail/<account>/spool` (and the ones parked in `failed`). The archived copy carries what
//! Fusion knows about it as `X-Fusion-…` headers at its top, so the file says it outside Fusion too: its resource
//! (`x12`) or that it was held back, why, the people it's about or who are in it, the account and the Inbox row. The
//! message on disk is never changed (its checksum stays the catalogue's); only the copy in the backup carries them.
//! Values that aren't plain ASCII are written as RFC 2047 encoded words.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use rusqlite::{Connection, OptionalExtension};

/// What Fusion knows about one message, read off the catalogue.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Known {
    pub inbox_id: Option<i64>,
    pub resource_id: Option<i64>,
    pub relevant: Option<bool>,
    pub reasons: Vec<String>,
    pub people: Vec<String>,
}

fn table_there(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// An Inbox row's inbox id, resource id, relevance and reasons.
type InboxRow = (Option<i64>, Option<i64>, Option<i64>, Option<String>);

/// What the catalogue says about the message at `path` (nothing when it doesn't know it, or has no Inbox yet).
pub fn known(con: &Connection, path: &str) -> Known {
    let mut k = Known::default();
    let by_path = |sql: &str| -> Option<InboxRow> {
        con.query_row(sql, [path], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .ok()
        .flatten()
    };
    if table_there(con, "mail_inbox")
        && let Some((id, rid, relevant, reasons)) =
            by_path("SELECT id, resource_id, relevant, reasons FROM mail_inbox WHERE path = ?1")
    {
        k.inbox_id = id;
        k.resource_id = rid;
        k.relevant = relevant.map(|r| r == 1);
        k.reasons = reasons
            .and_then(|r| serde_json_list(&r))
            .unwrap_or_default();
    }
    if k.resource_id.is_none()
        && table_there(con, "resources")
        && let Some((rid, _, _, _)) =
            by_path("SELECT id, NULL, NULL, NULL FROM resources WHERE path = ?1")
    {
        k.resource_id = rid;
    }
    if let Some(rid) = k.resource_id {
        let mut names: Vec<String> = Vec::new();
        let mut add = |sql: &str| {
            if let Ok(mut st) = con.prepare(sql)
                && let Ok(rows) = st.query_map([rid], |r| r.get::<_, String>(0))
            {
                for n in rows.flatten() {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
        };
        if table_there(con, "resource_people") {
            add(
                "SELECT v.name FROM resource_people p JOIN voices v ON v.id = p.voice_id WHERE p.resource_id = ?1 ORDER BY v.name",
            );
        }
        if table_there(con, "mail_people") && table_there(con, "mail_addresses") {
            add(
                "SELECT DISTINCT v.name FROM mail_people mp JOIN mail_addresses a ON a.address = mp.address \
                 JOIN voices v ON v.id = a.voice_id WHERE mp.resource_id = ?1 ORDER BY v.name",
            );
        }
        k.people = names;
    }
    k
}

/// A JSON list of strings (the Inbox's reasons), without a JSON crate: pycompat reads it.
fn serde_json_list(raw: &str) -> Option<Vec<String>> {
    match pycompat::json_loads(raw).ok()? {
        pycompat::Py::List(v) => Some(v.iter().map(pycompat::Py::to_str).collect()),
        _ => None,
    }
}

/// A header value as it may be written: plain ASCII as it is (control characters dropped), anything else as one
/// encoded word.
pub fn header_value(v: &str) -> String {
    let clean: String = v.chars().filter(|c| !c.is_control()).collect();
    if clean.is_ascii() {
        clean
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(clean.as_bytes())
        )
    }
}

/// The `X-Fusion-…` headers for a message of `account`.
pub fn headers(account: &str, k: &Known) -> String {
    let mut out = String::from("X-Fusion-Archived: yes\r\n");
    let mut put = |name: &str, value: &str| {
        if !value.trim().is_empty() {
            out.push_str(&format!("X-Fusion-{name}: {}\r\n", header_value(value)));
        }
    };
    put("Account", account);
    if let Some(r) = k.resource_id {
        put("Resource", &format!("x{r}"));
    }
    if let Some(i) = k.inbox_id {
        put("Inbox", &i.to_string());
    }
    match (k.relevant, k.resource_id) {
        (_, Some(_)) => put("Status", "taken in"),
        (Some(false), None) => put("Status", "held back"),
        _ => {}
    }
    if !k.reasons.is_empty() {
        put("Why", &k.reasons.join("; "));
    }
    if !k.people.is_empty() {
        put("People", &k.people.join(", "));
    }
    out
}

/// The archived copy of `src` written to `dest`: the headers, then the message byte for byte.
pub fn write_copy(src: &Path, dest: &Path, head: &str) -> std::io::Result<()> {
    let body = fusion_crypt::door::read(src)?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut data = Vec::with_capacity(head.len() + body.len());
    data.extend_from_slice(head.as_bytes());
    data.extend_from_slice(&body);
    std::fs::write(dest, data)?;
    if let Ok(m) = std::fs::metadata(src)
        && let Ok(t) = m.modified()
        && let Ok(f) = std::fs::File::options().write(true).open(dest)
    {
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(t));
    }
    Ok(())
}

/// Every message kept for the accounts: `(account, file)`, in order.
pub fn messages(home: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(accounts) = std::fs::read_dir(home.join("mail")) else {
        return out;
    };
    let mut accounts: Vec<PathBuf> = accounts
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    accounts.sort();
    for a in accounts {
        let account = a
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for sub in ["spool", "failed"] {
            let Ok(files) = std::fs::read_dir(a.join(sub)) else {
                continue;
            };
            let mut files: Vec<PathBuf> = files
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "eml"))
                .collect();
            files.sort();
            out.extend(files.into_iter().map(|f| (account.clone(), f)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_say_what_fusion_knows_and_encode_what_isnt_ascii() {
        let k = Known {
            inbox_id: Some(7),
            resource_id: Some(12),
            relevant: Some(true),
            reasons: vec!["a PDF attached (letter.pdf)".into()],
            people: vec!["Ahad".into(), "Zoë".into()],
        };
        let h = headers("home", &k);
        assert_eq!(
            h,
            "X-Fusion-Archived: yes\r\nX-Fusion-Account: home\r\nX-Fusion-Resource: x12\r\nX-Fusion-Inbox: 7\r\n\
X-Fusion-Status: taken in\r\nX-Fusion-Why: a PDF attached (letter.pdf)\r\nX-Fusion-People: =?UTF-8?B?QWhhZCwgWm/Dqw==?=\r\n"
        );
        let held = headers(
            "home",
            &Known {
                relevant: Some(false),
                ..Known::default()
            },
        );
        assert!(held.contains("X-Fusion-Status: held back\r\n"));
        assert_eq!(header_value("a\r\nb"), "ab");
    }

    #[test]
    fn the_catalogue_names_the_resource_its_people_and_the_inbox_row() {
        let con = Connection::open_in_memory().unwrap();
        con.execute_batch(
            "CREATE TABLE voices(id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE resources(id INTEGER PRIMARY KEY, path TEXT);
             CREATE TABLE resource_people(resource_id INTEGER, voice_id INTEGER, relation TEXT);
             CREATE TABLE mail_inbox(id INTEGER PRIMARY KEY, path TEXT, resource_id INTEGER, relevant INTEGER, reasons TEXT);
             INSERT INTO voices VALUES (1, 'Ahad');
             INSERT INTO resources VALUES (12, '/m/a.eml');
             INSERT INTO resource_people VALUES (12, 1, 'about');
             INSERT INTO mail_inbox VALUES (3, '/m/a.eml', 12, 1, '[\"a PDF attached (x.pdf)\"]');
             INSERT INTO mail_inbox VALUES (4, '/m/b.eml', NULL, 0, '[\"nothing attached\"]');",
        )
        .unwrap();
        let a = known(&con, "/m/a.eml");
        assert_eq!(
            (a.inbox_id, a.resource_id, a.people.clone()),
            (Some(3), Some(12), vec!["Ahad".to_string()])
        );
        assert_eq!(a.reasons, ["a PDF attached (x.pdf)"]);
        let b = known(&con, "/m/b.eml");
        assert_eq!((b.resource_id, b.relevant), (None, Some(false)));
        assert_eq!(known(&con, "/m/c.eml"), Known::default());
    }

    #[test]
    fn the_copy_is_the_headers_then_the_message_untouched() {
        let base = std::env::temp_dir().join(format!("fusion-mail-archive-{}", std::process::id()));
        let src = base.join("in.eml");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(&src, b"From: a@example.com\r\n\r\nhi\r\n").unwrap();
        let dest = base.join("out/in.eml");
        write_copy(&src, &dest, "X-Fusion-Archived: yes\r\n").unwrap();
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"X-Fusion-Archived: yes\r\nFrom: a@example.com\r\n\r\nhi\r\n"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"From: a@example.com\r\n\r\nhi\r\n"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
