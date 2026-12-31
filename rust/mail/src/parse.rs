//! One RFC 5322 message read with mail-parser (encoded words, charsets, nested multiparts, HTML bodies turned into
//! text): its headers as Fusion keeps them, the body as text, and its attachments with names that are safe to use as
//! file names. Ported from anytopdf-builtin's `email.rs` (sniffing, safe attachment names), with the people kept as
//! addresses and names apart, so they can be linked to Fusion's people.

use mail_parser::{Address, HeaderValue, Message, MessageParser, MimeHeaders, PartType};
use serde::Serialize;

/// Attachments beyond this many in one message are left out (counted in [`Email::dropped`]).
pub const MAX_ATTACHMENTS: usize = 256;
/// The longest attachment file name kept, in characters.
const MAX_NAME: usize = 120;

/// Someone in a message's headers: the address (lower case) and the display name, when it has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Who {
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Who {
    /// `Name <address>`, or the address.
    pub fn display(&self) -> String {
        match &self.name {
            Some(n) => format!("{n} <{}>", self.address),
            None => self.address.clone(),
        }
    }
}

/// A message, as Fusion keeps it.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Email {
    pub subject: Option<String>,
    pub from: Vec<Who>,
    pub to: Vec<Who>,
    pub cc: Vec<Who>,
    pub bcc: Vec<Who>,
    pub reply_to: Vec<Who>,
    /// The `Date` header, in seconds since 1970 (UTC).
    pub date: Option<i64>,
    /// The same, as RFC 3339.
    pub date_text: Option<String>,
    pub message_id: Option<String>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub list_id: Option<String>,
    /// The plain body; an HTML-only body turned into text.
    #[serde(skip)]
    pub body: String,
    #[serde(skip)]
    pub attachments: Vec<Attachment>,
    /// Attachments over [`MAX_ATTACHMENTS`], left out.
    pub dropped: usize,
    /// Sent to many at once: a mailing list or a bulk sender (`List-Unsubscribe`, `Precedence: bulk|list|junk`,
    /// `Auto-Submitted`), as newsletters and notices are.
    #[serde(skip)]
    pub bulk: bool,
}

/// An attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// A safe file name: no folders, no control characters, not hidden, at most 120 characters.
    pub name: String,
    /// The name the message gave it, as it gave it (untrusted).
    pub declared: Option<String>,
    /// `type/subtype`, lower case.
    pub mime: String,
    pub data: Vec<u8>,
}

/// Why a message isn't one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotEmail;

impl std::fmt::Display for NotEmail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this isn't an email message (no From, To, Subject, Date or Message-ID header)")
    }
}

impl std::error::Error for NotEmail {}

/// One message read: an RFC 5322 one (`.eml`), or Outlook's `.msg`.
pub fn parse(raw: &[u8]) -> Result<Email, NotEmail> {
    if crate::msg::is_msg(raw) {
        crate::msg::parse(raw)
    } else {
        parse_eml(raw)
    }
}

/// An RFC 5322 message read.
pub(crate) fn parse_eml(raw: &[u8]) -> Result<Email, NotEmail> {
    let m = MessageParser::default()
        .parse(raw)
        .filter(|m| {
            m.from().is_some()
                || m.to().is_some()
                || m.subject().is_some()
                || m.date().is_some()
                || m.message_id().is_some()
        })
        .ok_or(NotEmail)?;
    let body = body_of(&m);
    let (attachments, dropped) = attachments_of(&m);
    Ok(Email {
        subject: m
            .subject()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        from: people(m.from()),
        to: people(m.to()),
        cc: people(m.cc()),
        bcc: people(m.bcc()),
        reply_to: people(m.reply_to()),
        date: m.date().map(mail_parser::DateTime::to_timestamp),
        date_text: m.date().map(mail_parser::DateTime::to_rfc3339),
        message_id: m.message_id().map(str::to_string),
        in_reply_to: texts(m.in_reply_to()),
        references: texts(m.references()),
        list_id: m
            .header_raw("List-Id")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        bulk: is_bulk(&m),
        body,
        attachments,
        dropped,
    })
}

/// What a message looks like, for showing it as it was written.
#[derive(Default)]
pub struct Look {
    /// Its HTML as it came (untrusted: [`crate::html::clean`] before it's shown); None: it's plain words.
    pub html: Option<String>,
    /// The pictures the HTML shows by Content-ID.
    pub inline: Vec<crate::html::Inline>,
    /// Where a mailing list says to go to leave it: a web page, or an address to write to.
    pub leave_page: Option<String>,
    pub leave_address: Option<String>,
}

/// A message's HTML and what it shows; nothing for Outlook's `.msg`, whose words are plain here.
pub fn look(raw: &[u8]) -> Look {
    if crate::msg::is_msg(raw) {
        return Look::default();
    }
    let Some(m) = MessageParser::default().parse(raw) else {
        return Look::default();
    };
    let html = m
        .html_bodies()
        .any(|p| matches!(p.body, mail_parser::PartType::Html(_)))
        .then(|| {
            // (a message can have several HTML parts, one after the other, with pictures between)
            (0..m.html_body_count().min(32))
                .filter_map(|i| m.body_html(i))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|h| !h.trim().is_empty());
    let inline = m
        .attachments()
        .filter_map(|p| {
            let id = p.content_id()?.trim().trim_matches(['<', '>']).to_string();
            Some(crate::html::Inline {
                id,
                mime: p
                    .content_type()
                    .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or_default()))
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
                data: p.contents().to_vec(),
            })
        })
        .collect();
    let mut look = Look {
        html,
        inline,
        ..Look::default()
    };
    for one in m
        .header_raw("List-Unsubscribe")
        .unwrap_or_default()
        .split(',')
    {
        let one = one.trim().trim_matches(['<', '>']).to_string();
        let low = one.to_ascii_lowercase();
        if low.starts_with("https://") && look.leave_page.is_none() {
            look.leave_page = Some(one);
        } else if low.starts_with("mailto:") && look.leave_address.is_none() {
            look.leave_address = Some(one);
        }
    }
    look
}

fn is_bulk(m: &Message<'_>) -> bool {
    let has = |h: &str| m.header_raw(h).is_some_and(|v| !v.trim().is_empty());
    let precedence = m
        .header_raw("Precedence")
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let auto = m
        .header_raw("Auto-Submitted")
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| !v.is_empty() && v != "no");
    has("List-Id")
        || has("List-Unsubscribe")
        || matches!(precedence.as_str(), "bulk" | "list" | "junk")
        || auto
}

/// Text sent as `format=flowed` (RFC 3676) with its paragraphs whole: a line that ends in a space goes on in the next
/// one, when both are quoted as deep. The line over a signature is `-- `, which goes on nowhere.
fn flowed(text: &str) -> String {
    let deep = |l: &str| l.len() - l.trim_start_matches('>').len();
    let mut out = String::with_capacity(text.len());
    let mut before: Option<usize> = None;
    for line in text.lines() {
        let d = deep(line);
        // (a space put before a line that would read as something else isn't the writer's)
        let own = line[d..].strip_prefix(' ').unwrap_or(&line[d..]);
        if before == Some(d) && own != "-- " {
            out.push_str(own);
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&line[..d]);
            if d > 0 && !own.is_empty() {
                out.push(' ');
            }
            out.push_str(own);
        }
        before = (own.ends_with(' ') && own != "-- ").then_some(d);
    }
    out
}

fn body_of(m: &Message<'_>) -> String {
    // (asked for its plain words, a mail that has only HTML gives them with the ends of its lines lost)
    let written = m
        .text_part(0)
        .is_some_and(|p| matches!(p.body, PartType::Text(_)));
    let text = m
        .body_text(0)
        .filter(|_| written)
        .map(|t| {
            let flows = m.text_part(0).is_some_and(|p| {
                p.content_type()
                    .and_then(|c| c.attribute("format"))
                    .is_some_and(|f| f.eq_ignore_ascii_case("flowed"))
            });
            if flows {
                flowed(&t).trim().to_string()
            } else {
                t.trim().to_string()
            }
        })
        .unwrap_or_default();
    if !text.is_empty() {
        return text;
    }
    m.body_html(0)
        .map(|h| crate::html::to_text(&h))
        .unwrap_or_default()
}

fn attachments_of(m: &Message<'_>) -> (Vec<Attachment>, usize) {
    let mut out = Vec::new();
    let mut dropped = 0;
    for part in m.attachments() {
        // inline parts with a Content-ID are what the HTML body shows (logos, signatures), not documents
        let inline = part.content_id().is_some()
            && part
                .content_disposition()
                .is_none_or(|d| !d.is_attachment());
        if inline || part.contents().is_empty() {
            continue;
        }
        if out.len() == MAX_ATTACHMENTS {
            dropped += 1;
            continue;
        }
        let mime = part
            .content_type()
            .map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.ctype(), sub),
                None => ct.ctype().to_string(),
            })
            .unwrap_or_else(|| {
                if part.is_message() {
                    "message/rfc822".into()
                } else {
                    "application/octet-stream".into()
                }
            })
            .to_ascii_lowercase();
        let declared = part
            .attachment_name()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        let n = out.len() + 1;
        // (a forwarded email is called what it's about)
        let inner = part
            .message()
            .filter(|_| declared.is_none())
            .and_then(|m| safe_name(&format!("{}.eml", m.subject()?.trim())))
            .filter(|n| n != "eml");
        let name = declared
            .as_deref()
            .and_then(safe_name)
            .or(inner)
            .unwrap_or_else(|| match extension_for(&mime, part.is_message()) {
                Some(ext) => format!("attachment-{n}.{ext}"),
                None => format!("attachment-{n}"),
            });
        out.push(Attachment {
            name,
            declared,
            mime,
            data: part.contents().to_vec(),
        });
    }
    (out, dropped)
}

/// A declared file name made safe to write: its last path part, without control characters or a leading dot, at
/// most [`MAX_NAME`] characters (the extension kept); None when nothing is left.
pub fn safe_name(declared: &str) -> Option<String> {
    let last = declared
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect::<String>();
    let name = last.trim().trim_start_matches('.').trim();
    if name.is_empty() {
        return None;
    }
    if name.chars().count() <= MAX_NAME {
        return Some(name.to_string());
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.chars().count() <= 10 => (s, Some(e)),
        _ => (name, None),
    };
    let room = MAX_NAME - ext.map_or(0, |e| e.chars().count() + 1);
    let stem: String = stem.chars().take(room).collect();
    Some(match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    })
}

fn people(a: Option<&Address<'_>>) -> Vec<Who> {
    let mut out: Vec<Who> = Vec::new();
    for x in a.into_iter().flat_map(|a| a.iter()) {
        let Some(address) = x
            .address()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.contains('@'))
        else {
            continue;
        };
        let name = x
            .name()
            .map(|n| n.trim().trim_matches(['"', '\'']).trim().to_string())
            .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(&address));
        if !out.iter().any(|w| w.address == address) {
            out.push(Who { address, name });
        }
    }
    out
}

fn texts(v: &HeaderValue<'_>) -> Vec<String> {
    match v {
        HeaderValue::Text(t) => vec![t.trim().to_string()],
        HeaderValue::TextList(l) => l.iter().map(|t| t.trim().to_string()).collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .filter(|t| !t.is_empty())
    .collect()
}

fn extension_for(mime: &str, is_message: bool) -> Option<&'static str> {
    if is_message {
        return Some("eml");
    }
    Some(match mime {
        "application/pdf" => "pdf",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/tiff" => "tiff",
        "image/heic" => "heic",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/markdown" => "md",
        "text/calendar" => "ics",
        "text/csv" => "csv",
        "message/rfc822" => "eml",
        "application/zip" => "zip",
        _ => return None,
    })
}

impl Email {
    /// Everyone in it, each once, with the header they're in (`from`, `to`, `cc`, `bcc`, `reply_to`).
    pub fn everyone(&self) -> Vec<(&'static str, &Who)> {
        let mut out: Vec<(&'static str, &Who)> = Vec::new();
        for (role, list) in [
            ("from", &self.from),
            ("to", &self.to),
            ("cc", &self.cc),
            ("bcc", &self.bcc),
            ("reply_to", &self.reply_to),
        ] {
            for w in list {
                out.push((role, w));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTIPART: &[u8] = b"From: \"Ada Lovelace\" <Ada@Example.com>\r\n\
To: bob@example.com, Carol <carol@example.com>\r\n\
Cc: Undisclosed:;\r\n\
Subject: =?UTF-8?Q?Caf=C3=A9_invoice?=\r\n\
Date: Mon, 5 Oct 2026 09:30:00 +0000\r\n\
Message-ID: <abc@example.com>\r\n\
In-Reply-To: <prev@example.com>\r\n\
References: <first@example.com> <prev@example.com>\r\n\
List-Id: Invoices <invoices.example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Total due: 42 EUR\r\n\
--b1\r\n\
Content-Type: text/plain; name=\"notes.txt\"\r\n\
Content-Disposition: attachment; filename=\"../../.notes.txt\"\r\n\
\r\n\
attached notes\r\n\
--b1\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo>\r\n\
Content-Disposition: inline\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--b1--\r\n";

    #[test]
    fn headers_people_body_and_real_attachments() {
        let e = parse(MULTIPART).unwrap();
        assert_eq!(e.subject.as_deref(), Some("Café invoice"));
        assert_eq!(
            e.from,
            [Who {
                address: "ada@example.com".into(),
                name: Some("Ada Lovelace".into())
            }]
        );
        assert_eq!(e.to.len(), 2);
        assert_eq!(e.to[1].display(), "Carol <carol@example.com>");
        assert!(e.cc.is_empty());
        assert_eq!(e.date, Some(1_791_192_600));
        assert_eq!(e.date_text.as_deref(), Some("2026-10-05T09:30:00Z"));
        assert_eq!(e.message_id.as_deref(), Some("abc@example.com"));
        assert_eq!(e.in_reply_to, ["prev@example.com"]);
        assert_eq!(e.references, ["first@example.com", "prev@example.com"]);
        assert_eq!(
            e.list_id.as_deref(),
            Some("Invoices <invoices.example.com>")
        );
        assert_eq!(e.body, "Total due: 42 EUR");
        assert_eq!(e.attachments.len(), 1, "{:?}", e.attachments);
        assert_eq!(e.attachments[0].name, "notes.txt");
        assert_eq!(
            e.attachments[0].declared.as_deref(),
            Some("../../.notes.txt")
        );
        assert_eq!(e.attachments[0].data, b"attached notes");
        assert_eq!(e.everyone().len(), 3);
    }

    #[test]
    fn html_only_body_is_text() {
        let raw = b"From: a@example.com\r\nSubject: hi\r\nContent-Type: text/html\r\n\r\n\
<html><style>p{}</style><body><p>Hello <b>there</b></p></body></html>\r\n";
        let e = parse(raw).unwrap();
        assert!(e.body.contains("Hello there"), "{:?}", e.body);
        assert!(!e.body.contains('<'));
    }

    #[test]
    fn unnamed_attachments_get_typed_names() {
        let raw = b"From: a@example.com\r\nSubject: fwd\r\n\
Content-Type: multipart/mixed; boundary=x\r\n\r\n\
--x\r\nContent-Type: text/plain\r\n\r\nsee attached\r\n\
--x\r\nContent-Type: audio/mpeg\r\nContent-Disposition: attachment\r\n\r\nID3\r\n\
--x\r\nContent-Type: message/rfc822\r\n\r\nFrom: b@example.com\r\nSubject: inner\r\n\r\ninner body\r\n\
--x--\r\n";
        let e = parse(raw).unwrap();
        let names: Vec<&str> = e.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["attachment-1.mp3", "inner.eml"]);
        let inner = parse(&e.attachments[1].data).unwrap();
        assert_eq!(inner.subject.as_deref(), Some("inner"));
    }

    #[test]
    fn not_email() {
        assert!(parse(b"").is_err());
        assert!(parse(b"\x00\x01\x02 binary").is_err());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("..\\..\\x.pdf").as_deref(), Some("x.pdf"));
        assert_eq!(safe_name("/etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(safe_name("a\u{0}b?.txt").as_deref(), Some("ab.txt"));
        assert_eq!(safe_name("...").as_deref(), None);
        assert_eq!(safe_name("dir/").as_deref(), None);
        let long = format!("{}.pdf", "x".repeat(300));
        let s = safe_name(&long).unwrap();
        assert_eq!(s.chars().count(), MAX_NAME);
        assert!(s.ends_with(".pdf"));
    }

    #[test]
    fn japanese_and_russian_mail_reads_right() {
        let raw = b"From: ken@example.com\r\nSubject: =?ISO-2022-JP?B?GyRCJDMkcyRLJEEkTxsoQg==?=\r\nMIME-Version: 1.0\r\n\
            Content-Type: text/plain; charset=ISO-2022-JP\r\n\r\n\x1b$B$3$s$K$A$O\x1b(B\r\n";
        let e = parse(raw).unwrap();
        assert_eq!(e.subject.as_deref(), Some("こんにちは"));
        assert_eq!(e.body.trim(), "こんにちは");
        let raw = b"From: ivan@example.com\r\nSubject: x\r\nContent-Type: text/plain; charset=koi8-r\r\n\r\n\xf0\xd2\xc9\xd7\xc5\xd4\r\n";
        assert_eq!(parse(raw).unwrap().body.trim(), "Привет");
    }

    #[test]
    fn an_html_only_bill_keeps_its_words_apart() {
        let raw = b"From: a@example.com\r\nSubject: bill\r\nContent-Type: text/html\r\n\r\n\
<table><tr><td>Water</td><td>412.50</td></tr><tr><td>Due</td><td>3 Feb</td></tr></table><div>Thanks</div><div>Shop</div>\r\n";
        let body = parse(raw).unwrap().body;
        let lines: Vec<String> = body
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(lines, ["Water 412.50", "Due 3 Feb", "Thanks", "Shop"]);
    }

    #[test]
    fn flowed_text_has_whole_paragraphs() {
        let raw = b"From: a@example.com\r\nSubject: x\r\nContent-Type: text/plain; charset=utf-8; format=flowed\r\n\r\n\
Hello Helen, this is a long \r\nline that goes on.\r\n\r\nSecond.\r\n> quoted and \r\n> longer\r\n>> deeper \r\nmine\r\n-- \r\nTom\r\n";
        assert_eq!(
            parse(raw).unwrap().body,
            "Hello Helen, this is a long line that goes on.\n\nSecond.\n> quoted and longer\n>> deeper \nmine\n-- \nTom"
        );
    }
}
