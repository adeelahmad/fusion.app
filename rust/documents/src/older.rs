//! Word 97-2003 (`.doc`), PowerPoint 97-2003 (`.ppt`) and RTF, read for their text: the formats people's older files
//! are in. No layout, pictures or comments; a `.doc` with a password is said to be locked.

use std::io::{Cursor, Read};

use serde_json::json;

use crate::read::{Doc, Format, Meta, Part, ReadError, tidy};

type File<'a> = cfb::CompoundFile<Cursor<&'a [u8]>>;

fn open<'a>(raw: &'a [u8], now: &str) -> Result<File<'a>, ReadError> {
    cfb::CompoundFile::open(Cursor::new(raw)).map_err(|e| {
        ReadError::broken(format!(
            "this isn't a readable Office 97-2003 file ({e}): open it in the app it was made with and save it as {now}"
        ))
    })
}

fn stream(f: &mut File<'_>, name: &str) -> Option<Vec<u8>> {
    if !f.is_stream(name) {
        return None;
    }
    let mut out = Vec::new();
    f.open_stream(name).ok()?.read_to_end(&mut out).ok()?;
    Some(out)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    let v = b.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_le_bytes([v[0], v[1], v[2], v[3]])).ok()
}

/// Windows-1252 (what the 8-bit pieces are in).
fn cp1252(b: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(b).0.into_owned()
}

fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Title, author and subject from the file's summary (MS-OLEPS).
fn summary(f: &mut File<'_>) -> Meta {
    let mut m = Meta::default();
    let Some(b) = stream(f, "/\u{5}SummaryInformation") else {
        return m;
    };
    let read = || -> Option<Vec<(usize, String)>> {
        let at = u32_at(&b, 44)?;
        let count = u32_at(&b, at + 4)?.min(100);
        let mut out = Vec::new();
        for i in 0..count {
            let (Some(id), Some(off)) = (u32_at(&b, at + 8 + i * 8), u32_at(&b, at + 12 + i * 8))
            else {
                continue;
            };
            let p = at + off;
            if u32_at(&b, p) == Some(30)
                && let Some(len) = u32_at(&b, p + 4)
                && let Some(s) = b.get(p + 8..p + 8 + len.min(4096))
            {
                let s = match std::str::from_utf8(s) {
                    Ok(s) => s.to_string(),
                    Err(_) => cp1252(s),
                };
                let s = s.trim_end_matches('\0').trim().to_string();
                if !s.is_empty() {
                    out.push((id, s));
                }
            }
        }
        Some(out)
    };
    for (id, s) in read().unwrap_or_default() {
        match id {
            2 => m.title = Some(s),
            3 => m.subject = Some(s),
            4 => m.author = Some(s),
            _ => {}
        }
    }
    m
}

/// Word's control characters as text: paragraph and cell ends, page breaks, and fields (`HYPERLINK "…"`) by what they
/// show.
fn plain(raw: &str) -> String {
    let mut out = String::new();
    // inside a field, before its separator: the instruction, not shown
    let mut fields: Vec<bool> = Vec::new();
    for c in raw.chars() {
        match c {
            '\u{13}' => fields.push(false),
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = true;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.iter().any(|shown| !shown) => {}
            '\r' | '\u{b}' | '\u{c}' => out.push('\n'),
            '\u{7}' => out.push('\t'),
            '\u{1e}' => out.push('-'),
            '\u{1f}' => {}
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// A Word 97-2003 document's text, put together from its pieces (MS-DOC 2.4.1).
pub fn word(raw: &[u8]) -> Result<Doc, ReadError> {
    if raw.starts_with(b"{\\rtf") {
        return Ok(rtf(raw));
    }
    let mut f = open(raw, ".docx")?;
    let broken = || ReadError::broken("this Word 97-2003 file is damaged: its text can't be found");
    let main = stream(&mut f, "/WordDocument").ok_or_else(|| {
        ReadError::unsupported("this .doc isn't a Word 97-2003 document: save it as .docx")
    })?;
    let flags = u16_at(&main, 10).ok_or_else(broken)?;
    if flags & 0x0100 != 0 {
        return Err(ReadError::locked("the document is locked with a password"));
    }
    let table = stream(
        &mut f,
        if flags & 0x0200 != 0 {
            "/1Table"
        } else {
            "/0Table"
        },
    )
    .ok_or_else(broken)?;
    let chars = u32_at(&main, 0x4c).ok_or_else(broken)?;
    let clx = u32_at(&main, 0x1a2).ok_or_else(broken)?;
    let clx_len = u32_at(&main, 0x1a6).ok_or_else(broken)?;
    let b = clx
        .checked_add(clx_len)
        .and_then(|end| table.get(clx..end))
        .ok_or_else(broken)?;
    let mut at = 0;
    while b.get(at) == Some(&1) {
        at += 3 + usize::from(u16_at(b, at + 1).ok_or_else(broken)?);
    }
    if b.get(at) != Some(&2) {
        return Err(broken());
    }
    let len = u32_at(b, at + 1).ok_or_else(broken)?;
    let pieces = b
        .get(at + 5..(at + 5).saturating_add(len).min(b.len()))
        .ok_or_else(broken)?;
    let n = pieces.len().saturating_sub(4) / 12;
    let mut text = String::new();
    for i in 0..n {
        let start = u32_at(pieces, i * 4).ok_or_else(broken)?;
        let end = u32_at(pieces, i * 4 + 4).ok_or_else(broken)?.min(chars);
        if end <= start {
            continue;
        }
        let fc = u32_at(pieces, (n + 1) * 4 + i * 8 + 2).ok_or_else(broken)?;
        let count = end - start;
        let bytes = |from: usize, len: usize| main.get(from..from.checked_add(len)?);
        if fc & 0x4000_0000 != 0 {
            let from = (fc & 0x3fff_ffff) / 2;
            text.push_str(&cp1252(bytes(from, count).ok_or_else(broken)?));
        } else {
            text.push_str(&utf16(bytes(fc, count * 2).ok_or_else(broken)?));
        }
    }
    Ok(one(Format::Doc, summary(&mut f), &plain(&text)))
}

fn one(format: Format, meta: Meta, text: &str) -> Doc {
    Doc {
        format,
        meta,
        parts: vec![Part {
            n: 1,
            title: None,
            level: 0,
            text: tidy(text),
        }],
    }
}

/// A PowerPoint 97-2003 file's text, a part a slide that has some (MS-PPT: the text atoms in order; the slides' own
/// containers when the text is there, else the outline kept beside them).
pub fn slides(raw: &[u8]) -> Result<Doc, ReadError> {
    let mut f = open(raw, ".pptx")?;
    let b = stream(&mut f, "/PowerPoint Document").ok_or_else(|| {
        ReadError::unsupported("this .ppt isn't a PowerPoint 97-2003 file: save it as .pptx")
    })?;
    let mut outline: Vec<String> = Vec::new();
    let mut own: Vec<String> = Vec::new();
    atoms(&b, 0, None, &mut outline, &mut own);
    let mut parts: Vec<String> = Vec::new();
    for i in 0..outline.len().max(own.len()) {
        let mut t = outline.get(i).cloned().unwrap_or_default();
        if let Some(o) = own.get(i) {
            t.push_str(o);
        }
        parts.push(tidy(&t.replace(['\r', '\u{b}'], "\n")));
    }
    if parts.is_empty() {
        return Err(ReadError::broken(
            "no text was found in this PowerPoint 97-2003 file",
        ));
    }
    let mut meta = summary(&mut f);
    meta.pages = Some(parts.len() as i64);
    Ok(Doc {
        format: Format::Ppt,
        meta,
        parts: parts
            .into_iter()
            .enumerate()
            .map(|(i, text)| Part {
                n: i as i64 + 1,
                title: text
                    .lines()
                    .next()
                    .filter(|l| l.chars().count() <= 120)
                    .map(str::to_string),
                level: 1,
                text,
            })
            .collect(),
    })
}

/// Which list a text atom belongs to: the outline (SlideListWithText) or a slide's own drawing.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Outline,
    Slide,
}

fn atoms(
    b: &[u8],
    depth: usize,
    place: Option<Place>,
    outline: &mut Vec<String>,
    own: &mut Vec<String>,
) {
    let mut at = 0;
    while at + 8 <= b.len() && depth < 24 {
        let (Some(head), Some(kind), Some(len)) =
            (u16_at(b, at), u16_at(b, at + 2), u32_at(b, at + 4))
        else {
            return;
        };
        let end = (at + 8).saturating_add(len).min(b.len());
        let body = &b[at + 8..end];
        match kind {
            // a slide in the outline
            1011 if place == Some(Place::Outline) => outline.push(String::new()),
            4000 | 4008 => {
                let t = if kind == 4000 {
                    utf16(body)
                } else {
                    cp1252(body)
                };
                let to = match place {
                    Some(Place::Outline) => outline.last_mut(),
                    Some(Place::Slide) => own.last_mut(),
                    None => None,
                };
                if let Some(to) = to {
                    to.push_str(&t);
                    to.push('\n');
                }
            }
            // the slides' outline (instance 0; masters and notes are 1 and 2)
            4080 if head >> 4 == 0 => {
                atoms(body, depth + 1, Some(Place::Outline), outline, own);
            }
            4080 => {}
            1006 => {
                own.push(String::new());
                atoms(body, depth + 1, Some(Place::Slide), outline, own);
            }
            // masters and notes
            1016 | 1008 | 4041 => {}
            _ if head & 0x000f == 0x000f => atoms(body, depth + 1, place, outline, own),
            _ => {}
        }
        at = end;
    }
}

/// Groups of an RTF file whose words aren't the document's.
const SKIPPED: [&str; 24] = [
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "generator",
    "themedata",
    "colorschememapping",
    "datastore",
    "latentstyles",
    "xmlnstbl",
    "fldinst",
];

/// An RTF file's text.
pub fn rtf(raw: &[u8]) -> Doc {
    let mut out = String::new();
    let mut bytes: Vec<u8> = Vec::new();
    let mut enc = encoding_rs::WINDOWS_1252;
    let mut title = None;
    // (skipping, how many characters stand in for a \u, a group kept apart: its text's start)
    let mut stack: Vec<(bool, usize)> = Vec::new();
    let (mut skip, mut uc) = (false, 1usize);
    let mut to_skip = 0usize;
    let mut high: Option<u16> = None;
    let mut i = 0;
    let flush = |bytes: &mut Vec<u8>, out: &mut String, enc: &'static encoding_rs::Encoding| {
        if !bytes.is_empty() {
            out.push_str(&enc.decode(bytes).0);
            bytes.clear();
        }
    };
    while i < raw.len() {
        let c = raw[i];
        i += 1;
        match c {
            b'{' => {
                flush(&mut bytes, &mut out, enc);
                stack.push((skip, uc));
                to_skip = 0;
            }
            b'}' => {
                flush(&mut bytes, &mut out, enc);
                (skip, uc) = stack.pop().unwrap_or((false, 1));
                to_skip = 0;
            }
            b'\\' => {
                let Some(&n) = raw.get(i) else { break };
                if !n.is_ascii_alphabetic() {
                    i += 1;
                    match n {
                        b'\'' => {
                            let v = raw
                                .get(i..i + 2)
                                .and_then(|h| std::str::from_utf8(h).ok())
                                .and_then(|h| u8::from_str_radix(h, 16).ok());
                            i += 2;
                            if to_skip > 0 {
                                to_skip -= 1;
                            } else if let Some(v) = v.filter(|_| !skip) {
                                bytes.push(v);
                            }
                        }
                        b'*' => skip = true,
                        b'~' if !skip => bytes.push(b' '),
                        b'_' if !skip => bytes.push(b'-'),
                        b'\\' | b'{' | b'}' if !skip => bytes.push(n),
                        b'\n' | b'\r' if !skip => bytes.push(b'\n'),
                        _ => {}
                    }
                    continue;
                }
                let start = i;
                while raw.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    i += 1;
                }
                let word = std::str::from_utf8(&raw[start..i]).unwrap_or_default();
                let num = i;
                if raw.get(i) == Some(&b'-') {
                    i += 1;
                }
                while raw.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                let arg = std::str::from_utf8(&raw[num..i])
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok());
                if raw.get(i) == Some(&b' ') {
                    i += 1;
                }
                if SKIPPED.contains(&word) {
                    if word == "info" {
                        title = rtf_title(&raw[start..]);
                    }
                    skip = true;
                }
                match word {
                    "ansicpg" => {
                        if let Some(e) = arg.and_then(|n| {
                            encoding_rs::Encoding::for_label(format!("windows-{n}").as_bytes())
                        }) {
                            enc = e;
                        }
                    }
                    "bin" => {
                        i = i.saturating_add(arg.and_then(|n| usize::try_from(n).ok()).unwrap_or(0))
                    }
                    "uc" => uc = arg.and_then(|n| usize::try_from(n).ok()).unwrap_or(1),
                    "u" if !skip => {
                        flush(&mut bytes, &mut out, enc);
                        let v = arg.unwrap_or(63);
                        let unit = u16::try_from(if v < 0 { v + 65_536 } else { v }).unwrap_or(63);
                        match (high.take(), unit) {
                            (_, 0xd800..=0xdbff) => high = Some(unit),
                            (Some(h), 0xdc00..=0xdfff) => {
                                out.push_str(&String::from_utf16_lossy(&[h, unit]));
                            }
                            _ => out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}')),
                        }
                        to_skip = uc;
                    }
                    "par" | "line" | "row" | "sect" | "page" if !skip => bytes.push(b'\n'),
                    "tab" | "cell" if !skip => bytes.push(b'\t'),
                    "emdash" if !skip => bytes.extend(b"\x97"),
                    "endash" if !skip => bytes.extend(b"\x96"),
                    "lquote" | "rquote" if !skip => bytes.push(b'\''),
                    "ldblquote" | "rdblquote" if !skip => bytes.push(b'"'),
                    "bullet" if !skip => bytes.extend(b"\x95"),
                    _ => {}
                }
            }
            b'\r' | b'\n' => {}
            _ if to_skip > 0 => to_skip -= 1,
            _ if !skip => bytes.push(c),
            _ => {}
        }
    }
    flush(&mut bytes, &mut out, enc);
    let mut meta = Meta {
        title,
        ..Meta::default()
    };
    meta.extra.insert("encoding".into(), json!(enc.name()));
    one(Format::Rtf, meta, &out)
}

/// `{\info{\title My notes}…`.
fn rtf_title(info: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(&info[..info.len().min(4096)]).into_owned();
    let t = s.split_once("{\\title ")?.1.split_once('}')?.0.trim();
    (!t.is_empty() && !t.contains('\\')).then(|| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rtf_text_without_its_tables() {
        let raw = br"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}}{\info{\title Lease}}{\*\generator X;}\f0 Rent \'a3 500\par
{\field{\*\fldinst HYPERLINK x}{\fldrslt the site}} \u8364?20 {\b bold} \{x\}\par}";
        let d = rtf(raw);
        assert_eq!(
            d.parts[0].text,
            "Rent \u{a3} 500\nthe site \u{20ac}20 bold {x}"
        );
        assert_eq!(d.meta.title.as_deref(), Some("Lease"));
    }

    fn file(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut c = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        for (n, d) in streams {
            c.create_stream(n).unwrap().write_all(d).unwrap();
        }
        c.into_inner().into_inner()
    }

    #[test]
    fn a_word_97_documents_pieces() {
        // two pieces: 8-bit, then UTF-16
        let mut main = vec![0u8; 0x400];
        main[10..12].copy_from_slice(&0x0200u16.to_le_bytes());
        let first = b"Dear Ada,\rsee \x13 HYPERLINK \"x\" \x14here\x15.\r";
        let second: Vec<u8> = "Caf\u{e9} گھر\r"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let (a, b) = (
            first.len() as u32,
            first.len() as u32 + second.len() as u32 / 2,
        );
        main[0x4c..0x50].copy_from_slice(&b.to_le_bytes());
        let at1 = main.len() as u32;
        main.extend(first);
        let at2 = main.len() as u32;
        main.extend(&second);
        let mut pieces = Vec::new();
        for cp in [0, a, b] {
            pieces.extend(cp.to_le_bytes());
        }
        for fc in [(at1 * 2) | 0x4000_0000, at2] {
            pieces.extend([0, 0]);
            pieces.extend(fc.to_le_bytes());
            pieces.extend([0, 0]);
        }
        let mut table = vec![1, 2, 0, 9, 9, 2];
        table.extend((pieces.len() as u32).to_le_bytes());
        table.extend(pieces);
        main[0x1a6..0x1aa].copy_from_slice(&(table.len() as u32).to_le_bytes());
        let d = word(&file(&[
            ("/WordDocument", main.clone()),
            ("/1Table", table.clone()),
        ]))
        .unwrap();
        assert_eq!(d.parts[0].text, "Dear Ada,\nsee here.\nCaf\u{e9} گھر");
        main[11] |= 1;
        let locked = word(&file(&[("/WordDocument", main), ("/1Table", table)])).unwrap_err();
        assert_eq!(locked.kind, "locked");
    }

    fn atom(head: u16, kind: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(head.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn a_powerpoint_97s_slides() {
        let outline = [
            atom(0, 1011, &[0; 20]),
            atom(0, 4008, b"Plan\rBuy land"),
            atom(0, 1011, &[0; 20]),
            atom(
                0,
                4000,
                &"Thanks"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            ),
        ]
        .concat();
        let doc = [
            atom(0x0f, 1000, &atom(0x0f, 4080, &outline)),
            atom(0x1f, 4080, &atom(0, 4008, b"master")),
        ]
        .concat();
        let d = slides(&file(&[("/PowerPoint Document", doc)])).unwrap();
        assert_eq!(d.parts.len(), 2);
        assert_eq!(d.parts[0].text, "Plan\nBuy land");
        assert_eq!(d.parts[1].title.as_deref(), Some("Thanks"));
    }
}
