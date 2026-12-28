//! Outlook's `.msg` (MS-OXMSG): one message in an OLE compound file, read into the same [`Email`] an `.eml` gives, so
//! every email node takes it. Its internet headers are used when it kept them (they carry the ids conversations need);
//! else its own properties: subject, sender, recipients, when it was sent. The body is its plain text, or its HTML as
//! text. An email attached as an Outlook item (not as a file) is left out, counted in [`Email::dropped`].

use std::io::{Cursor, Read};

use crate::parse::{self, Attachment, Email, MAX_ATTACHMENTS, NotEmail, Who};

/// What an OLE compound file starts with.
const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
/// The most one property is read, in bytes.
const MOST: u64 = 200 * 1024 * 1024;

type File<'a> = cfb::CompoundFile<Cursor<&'a [u8]>>;

/// Whether these bytes may be a `.msg`.
pub fn is_msg(raw: &[u8]) -> bool {
    raw.starts_with(&MAGIC)
}

fn stream(f: &mut File<'_>, path: &str) -> Option<Vec<u8>> {
    if !f.is_stream(path) {
        return None;
    }
    let mut out = Vec::new();
    f.open_stream(path)
        .ok()?
        .take(MOST)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// A text property under `at` (`""`: the message itself): Unicode, or the older 8-bit form.
fn text(f: &mut File<'_>, at: &str, id: &str) -> Option<String> {
    let s = if let Some(b) = stream(f, &format!("{at}/__substg1.0_{id}001F")) {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes(*p))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        eight_bit(&stream(f, &format!("{at}/__substg1.0_{id}001E"))?)
    };
    let s = s.trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// UTF-8 when it is, else Latin-1 (the file doesn't always say which).
fn eight_bit(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|c| char::from(*c)).collect(),
    }
}

/// A fixed-size property (8 bytes) from `at`'s property list, whose entries start after `header` bytes.
fn fixed(props: &[u8], header: usize, id: u16) -> Option<[u8; 8]> {
    props
        .get(header..)?
        .as_chunks::<16>()
        .0
        .iter()
        .find_map(|e| {
            (u16::from_le_bytes([e[2], e[3]]) == id).then(|| {
                let mut v = [0; 8];
                v.copy_from_slice(&e[8..16]);
                v
            })
        })
}

/// A Windows FILETIME as seconds since 1970.
fn when(v: [u8; 8]) -> Option<i64> {
    let t = i64::try_from(u64::from_le_bytes(v) / 10_000_000).ok()? - 11_644_473_600;
    (t > 0).then_some(t)
}

fn who(address: Option<String>, name: Option<String>) -> Option<Who> {
    let address = address
        .map(|a| a.trim_matches(['<', '>', '\'']).to_ascii_lowercase())
        .filter(|a| a.contains('@') && !a.starts_with('/'))?;
    let name = name
        .map(|n| n.trim_matches(['"', '\'']).trim().to_string())
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(&address));
    Some(Who { address, name })
}

fn children(f: &File<'_>, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = f
        .read_root_storage()
        .filter(|e| e.is_storage() && e.name().starts_with(prefix))
        .map(|e| format!("/{}", e.name()))
        .collect();
    out.sort();
    out
}

/// One `.msg` read.
pub fn parse(raw: &[u8]) -> Result<Email, NotEmail> {
    let mut f = cfb::CompoundFile::open(Cursor::new(raw)).map_err(|_| NotEmail)?;
    let props = stream(&mut f, "/__properties_version1.0").ok_or(NotEmail)?;
    // the internet headers, when the message came over the internet
    let mut e = text(&mut f, "", "007D")
        .and_then(|h| parse::parse_eml(format!("{}\r\n\r\n", h.trim()).as_bytes()).ok())
        .unwrap_or_default();
    if let Some(s) = text(&mut f, "", "0037") {
        e.subject = Some(s);
    }
    if e.from.is_empty() {
        let address = text(&mut f, "", "5D01")
            .or_else(|| text(&mut f, "", "5D02"))
            .or_else(|| text(&mut f, "", "0C1F"));
        let name = text(&mut f, "", "0C1A").or_else(|| text(&mut f, "", "0042"));
        e.from.extend(who(address, name));
    }
    if e.to.is_empty() && e.cc.is_empty() {
        for r in children(&f, "__recip_version1.0_") {
            let address = text(&mut f, &r, "39FE").or_else(|| text(&mut f, &r, "3003"));
            let name = text(&mut f, &r, "3001");
            let kind = stream(&mut f, &format!("{r}/__properties_version1.0"))
                .and_then(|p| fixed(&p, 8, 0x0C15))
                .map_or(1, |v| v[0]);
            let Some(w) = who(address, name) else {
                continue;
            };
            match kind {
                2 => e.cc.push(w),
                3 => e.bcc.push(w),
                _ => e.to.push(w),
            }
        }
    }
    if e.date.is_none()
        && let Some(t) = fixed(&props, 32, 0x0039)
            .or_else(|| fixed(&props, 32, 0x0E06))
            .and_then(when)
    {
        e.date = Some(t);
        e.date_text = Some(mail_parser::DateTime::from_timestamp(t).to_rfc3339());
    }
    let bare = |s: String| s.trim_matches(['<', '>']).to_string();
    if e.message_id.is_none() {
        e.message_id = text(&mut f, "", "1035").map(bare);
    }
    if e.in_reply_to.is_empty() {
        e.in_reply_to = text(&mut f, "", "1042").map(bare).into_iter().collect();
    }
    if e.references.is_empty() {
        e.references = text(&mut f, "", "1039")
            .map(|r| r.split_whitespace().map(|i| bare(i.to_string())).collect())
            .unwrap_or_default();
    }
    e.body = text(&mut f, "", "1000")
        .or_else(|| {
            let html = stream(&mut f, "/__substg1.0_10130102")
                .map(|b| eight_bit(&b))
                .or_else(|| text(&mut f, "", "1013"))?;
            Some(mail_parser::decoders::html::html_to_text(&html))
        })
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .trim()
        .to_string();
    if e.subject.is_none() && e.from.is_empty() && e.to.is_empty() && e.body.is_empty() {
        return Err(NotEmail);
    }
    for a in children(&f, "__attach_version1.0_") {
        // a picture the HTML body shows isn't a document
        let hidden = stream(&mut f, &format!("{a}/__properties_version1.0"))
            .and_then(|p| fixed(&p, 8, 0x7FFE))
            .is_some_and(|v| v[0] == 1);
        let declared = text(&mut f, &a, "3707").or_else(|| text(&mut f, &a, "3704"));
        let mime = text(&mut f, &a, "370E").map(|m| m.to_ascii_lowercase());
        let inline = text(&mut f, &a, "3712").is_some()
            && mime.as_deref().is_some_and(|m| m.starts_with("image/"));
        if hidden || inline {
            continue;
        }
        let data = stream(&mut f, &format!("{a}/__substg1.0_37010102"));
        let Some(data) = data.filter(|_| e.attachments.len() < MAX_ATTACHMENTS) else {
            e.dropped += 1;
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let name = declared
            .as_deref()
            .and_then(parse::safe_name)
            .unwrap_or_else(|| format!("attachment-{}", e.attachments.len() + 1));
        let mime = mime
            .or_else(|| fusion_reads::mime::guess_type(&name))
            .unwrap_or_else(|| "application/octet-stream".into());
        e.attachments.push(Attachment {
            name,
            declared,
            mime,
            data,
        });
    }
    Ok(e)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    fn put(c: &mut cfb::CompoundFile<Cursor<Vec<u8>>>, path: &str, data: &[u8]) {
        c.create_stream(path).unwrap().write_all(data).unwrap();
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn entry(id: u16, kind: u16, v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(kind.to_le_bytes());
        out.extend(id.to_le_bytes());
        out.extend([0; 4]);
        out.extend(v.to_le_bytes());
        out
    }

    /// An invented Outlook message, as Outlook lays one out.
    pub(crate) fn sample() -> Vec<u8> {
        let mut c = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        let mut props = vec![0; 32];
        props.extend(entry(
            0x0039,
            0x0040,
            (1_790_000_000 + 11_644_473_600) * 10_000_000,
        ));
        put(&mut c, "/__properties_version1.0", &props);
        put(&mut c, "/__substg1.0_0037001F", &wide("Café plans"));
        put(&mut c, "/__substg1.0_0C1A001F", &wide("Ada Lovelace"));
        put(&mut c, "/__substg1.0_5D01001F", &wide("Ada@Example.com"));
        put(
            &mut c,
            "/__substg1.0_1035001F",
            &wide("<msg-1@example.com>"),
        );
        put(
            &mut c,
            "/__substg1.0_1000001F",
            &wide("See the plan.\r\nAda\0"),
        );
        for (i, (to, kind)) in [("bob@example.com", 1), ("carol@example.com", 2)]
            .iter()
            .enumerate()
        {
            let at = format!("/__recip_version1.0_#0000000{i}");
            c.create_storage(&at).unwrap();
            let mut p = vec![0; 8];
            p.extend(entry(0x0C15, 3, *kind));
            put(&mut c, &format!("{at}/__properties_version1.0"), &p);
            put(&mut c, &format!("{at}/__substg1.0_39FE001F"), &wide(to));
        }
        let at = "/__attach_version1.0_#00000000";
        c.create_storage(at).unwrap();
        put(
            &mut c,
            &format!("{at}/__substg1.0_3707001F"),
            &wide("../plan.pdf"),
        );
        put(
            &mut c,
            &format!("{at}/__substg1.0_37010102"),
            b"%PDF-1.4 invented",
        );
        c.into_inner().into_inner()
    }

    #[test]
    fn an_outlook_message_reads_as_an_email() {
        let raw = sample();
        assert!(is_msg(&raw));
        let e = crate::parse::parse(&raw).unwrap();
        assert_eq!(e.subject.as_deref(), Some("Café plans"));
        assert_eq!(e.from[0].display(), "Ada Lovelace <ada@example.com>");
        assert_eq!(e.to[0].address, "bob@example.com");
        assert_eq!(e.cc[0].address, "carol@example.com");
        assert_eq!(e.date, Some(1_790_000_000));
        assert_eq!(e.message_id.as_deref(), Some("msg-1@example.com"));
        assert_eq!(e.body, "See the plan.\nAda");
        assert_eq!(e.attachments.len(), 1);
        assert_eq!(e.attachments[0].name, "plan.pdf");
        assert_eq!(e.attachments[0].mime, "application/pdf");
    }

    #[test]
    fn another_ole_file_is_not_an_email() {
        let mut c = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut c, "/WordDocument", b"x");
        assert!(crate::parse::parse(&c.into_inner().into_inner()).is_err());
    }
}
