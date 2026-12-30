//! A document, read: its format, its metadata and its parts. Every reader gives the same shape, so the nodes after
//! it (text, split, to PDF) don't care what the file was.

use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value, json};

/// What a document file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    Odt,
    Odp,
    Ods,
    Epub,
    Markdown,
    Html,
    Text,
    Csv,
    /// Word 97-2003.
    Doc,
    /// PowerPoint 97-2003.
    Ppt,
    Rtf,
    Xps,
    /// A Visio drawing.
    Visio,
    /// A chat exported from an app (`chats`).
    Chat,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Docx => "docx",
            Format::Pptx => "pptx",
            Format::Xlsx => "xlsx",
            Format::Odt => "odt",
            Format::Odp => "odp",
            Format::Ods => "ods",
            Format::Epub => "epub",
            Format::Markdown => "markdown",
            Format::Html => "html",
            Format::Text => "text",
            Format::Csv => "csv",
            Format::Doc => "doc",
            Format::Ppt => "ppt",
            Format::Rtf => "rtf",
            Format::Xps => "xps",
            Format::Visio => "visio",
            Format::Chat => "chat",
        }
    }

    /// What a part of this format is called.
    pub fn part_kind(self) -> PartKind {
        match self {
            Format::Pdf | Format::Xps | Format::Visio => PartKind::Page,
            Format::Pptx | Format::Odp | Format::Ppt => PartKind::Slide,
            Format::Xlsx | Format::Ods => PartKind::Sheet,
            Format::Epub => PartKind::Chapter,
            _ => PartKind::Section,
        }
    }
}

/// Which formats a file name and its first bytes say it is; `None` for one Fusion can't read (with why).
pub fn format_of(path: &Path) -> Result<Format, ReadError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let head = head_of(path);
    if head.starts_with(b"%PDF") {
        return Ok(Format::Pdf);
    }
    let f = match ext.as_str() {
        "pdf" => Format::Pdf,
        "docx" | "docm" | "dotx" | "dotm" => Format::Docx,
        "pptx" | "pptm" | "ppsx" | "potx" => Format::Pptx,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "xla" | "xlam" => Format::Xlsx,
        "odt" | "ott" => Format::Odt,
        "odp" | "otp" => Format::Odp,
        "ods" | "ots" => Format::Ods,
        "epub" => Format::Epub,
        "md" | "markdown" | "mdown" | "mkd" => Format::Markdown,
        "html" | "htm" | "xhtml" | "mhtml" | "mht" | "webarchive" => Format::Html,
        "csv" | "tsv" => Format::Csv,
        "txt" | "text" | "log" | "" => Format::Text,
        "doc" | "dot" => Format::Doc,
        "ppt" | "pps" => Format::Ppt,
        "rtf" => Format::Rtf,
        "xps" | "oxps" => Format::Xps,
        "vsdx" | "vsdm" => Format::Visio,
        "json" if fusion_resources::model::is_chat(&head) => Format::Chat,
        other => {
            if looks_like_text(&head) {
                Format::Text
            } else {
                return Err(ReadError::unsupported(format!(
                    "Fusion doesn't read .{other} documents yet"
                )));
            }
        }
    };
    Ok(f)
}

fn head_of(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; 1024];
    match fusion_crypt::door::open(path).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => {
            buf.truncate(n);
            buf
        }
        Err(_) => Vec::new(),
    }
}

fn looks_like_text(head: &[u8]) -> bool {
    !head.is_empty() && !head.contains(&0) && std::str::from_utf8(head).is_ok()
}

/// What a part is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PartKind {
    Page,
    Slide,
    Sheet,
    Chapter,
    Section,
}

impl PartKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PartKind::Page => "page",
            PartKind::Slide => "slide",
            PartKind::Sheet => "sheet",
            PartKind::Chapter => "chapter",
            PartKind::Section => "section",
        }
    }
}

/// One part of a document: a page of a PDF, a slide, a sheet, an EPUB chapter, or the text under a heading.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Part {
    /// Its number, from 1 (a PDF's page number, a slide's, a section's place).
    pub n: i64,
    /// Its heading, slide title, sheet or chapter name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A heading's level (1 to 6); 0 when it has none.
    #[serde(skip_serializing_if = "is_zero")]
    pub level: u8,
    pub text: String,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// A document's own metadata (PDF info and XMP, Office `core.xml`, OPF, front matter, `<meta>`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Meta {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Vec<String>,
    pub language: Option<String>,
    /// Seconds since 1970.
    pub created: Option<f64>,
    pub modified: Option<f64>,
    /// Its pages (PDF), slides or sheets.
    pub pages: Option<i64>,
    /// The rest the file says, under its own names (producer, publisher, description...).
    pub extra: Map<String, Value>,
}

/// A document, read.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Doc {
    pub format: Format,
    pub meta: Meta,
    pub parts: Vec<Part>,
}

impl Doc {
    /// What its parts are called.
    pub fn part_kind(&self) -> PartKind {
        self.format.part_kind()
    }

    /// All its text, part after part.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for p in &self.parts {
            if p.text.trim().is_empty() && p.title.is_none() {
                continue;
            }
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            if let Some(t) = &p.title
                && !p.text.starts_with(t.as_str())
            {
                out.push_str(t);
                out.push('\n');
            }
            out.push_str(p.text.trim_end());
        }
        out
    }

    /// Words in it.
    pub fn words(&self) -> usize {
        self.parts
            .iter()
            .map(|p| p.text.split_whitespace().count())
            .sum()
    }

    /// Its metadata as the facts `doc.meta` keeps: the canonical keys (title, author, created...) and a `document`
    /// namespace with the rest.
    pub fn facts(&self) -> Value {
        let m = &self.meta;
        let mut out = Map::new();
        if let Some(t) = m.title.as_ref().filter(|t| !t.trim().is_empty()) {
            out.insert("title".into(), json!(t.trim()));
        }
        if let Some(a) = m.author.as_ref().filter(|a| !a.trim().is_empty()) {
            out.insert("author".into(), json!(a.trim()));
        }
        if let Some(c) = m.created {
            out.insert("dated".into(), json!(c));
        }
        if let Some(l) = m.language.as_ref().filter(|l| !l.is_empty()) {
            out.insert("language".into(), json!(l));
        }
        let mut doc = Map::new();
        doc.insert("format".into(), json!(self.format.as_str()));
        let pages = m.pages.unwrap_or(self.parts.len() as i64);
        doc.insert(format!("{}s", self.part_kind().as_str()), json!(pages));
        doc.insert("words".into(), json!(self.words()));
        if let Some(s) = m.subject.as_ref().filter(|s| !s.is_empty()) {
            doc.insert("subject".into(), json!(s));
        }
        if !m.keywords.is_empty() {
            doc.insert("keywords".into(), json!(m.keywords));
        }
        if let Some(c) = m.created {
            doc.insert("created".into(), json!(c));
        }
        if let Some(c) = m.modified {
            doc.insert("modified".into(), json!(c));
        }
        for (k, v) in &m.extra {
            doc.entry(k.clone()).or_insert_with(|| v.clone());
        }
        out.insert("document".into(), Value::Object(doc));
        Value::Object(out)
    }
}

/// Why a document couldn't be read.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadError {
    pub message: String,
    /// It never will be (a format not read, a broken or locked file); otherwise trying again may help.
    pub permanent: bool,
    /// A short kind for the run page (`unsupported`, `broken`, `locked`, `too big`, `unreadable`).
    pub kind: &'static str,
}

impl ReadError {
    pub fn unsupported(m: impl Into<String>) -> ReadError {
        ReadError {
            message: m.into(),
            permanent: true,
            kind: "unsupported",
        }
    }

    pub fn broken(m: impl Into<String>) -> ReadError {
        ReadError {
            message: m.into(),
            permanent: true,
            kind: "broken",
        }
    }

    pub fn locked(m: impl Into<String>) -> ReadError {
        ReadError {
            message: m.into(),
            permanent: true,
            kind: "locked",
        }
    }

    pub fn too_big(m: impl Into<String>) -> ReadError {
        ReadError {
            message: m.into(),
            permanent: true,
            kind: "too big",
        }
    }

    pub fn io(path: &Path, e: &std::io::Error) -> ReadError {
        ReadError {
            message: format!("can't read {}: {e}", path.display()),
            permanent: false,
            kind: "unreadable",
        }
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ReadError {}

/// Limits that keep a small file from taking all memory (zip bombs, endless text).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most bytes read out of one entry of a zip (Office, OpenDocument, EPUB).
    pub entry_bytes: u64,
    /// The most bytes read out of all entries of one zip.
    pub zip_bytes: u64,
    /// The most characters of text kept from one document.
    pub text_chars: usize,
    /// The most rows read from one sheet.
    pub sheet_rows: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            entry_bytes: 256 << 20,
            zip_bytes: 1 << 30,
            text_chars: 64 << 20,
            sheet_rows: 200_000,
        }
    }
}

/// Reads a document file.
pub fn read(path: &Path) -> Result<Doc, ReadError> {
    read_with(path, &Limits::default())
}

/// Reads a document file within limits.
pub fn read_with(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let format = format_of(path)?;
    let mut doc =
        match format {
            Format::Pdf => crate::pdf::read(path)?,
            Format::Docx => crate::office::docx(path, limits)?,
            Format::Pptx => crate::office::pptx(path, limits)?,
            Format::Odt => crate::office::odf(path, limits, Format::Odt)?,
            Format::Odp => crate::office::odf(path, limits, Format::Odp)?,
            Format::Xlsx | Format::Ods => crate::sheet::read(path, limits, format)?,
            Format::Epub => crate::epub::read(path, limits)?,
            Format::Markdown => {
                let text = crate::plain::decode(&bytes(path)?).0;
                crate::markup::markdown(&text)
            }
            Format::Html => {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                crate::markup::html(&crate::webpages::html_of(&bytes(path)?, &ext)?)
            }
            Format::Text => {
                let raw = bytes(path)?;
                match crate::chats::whatsapp(&crate::plain::decode(&raw).0) {
                    Some(chat) => crate::chats::doc(&[chat.named(path)]),
                    None => crate::plain::read(&raw, format),
                }
            }
            Format::Csv => crate::plain::read(&bytes(path)?, format),
            Format::Doc => crate::older::word(&bytes(path)?)?,
            Format::Ppt => crate::older::slides(&bytes(path)?)?,
            Format::Xps => crate::pages::xps(path, limits)?,
            Format::Visio => crate::pages::visio(path, limits)?,
            Format::Rtf => {
                let raw = bytes(path)?;
                if !raw.trim_ascii_start().starts_with(b"{\\rtf") {
                    return Err(ReadError::broken(
                        "this isn't an RTF file, whatever its name says",
                    ));
                }
                crate::older::rtf(&raw)
            }
            Format::Chat => {
                let text = crate::plain::decode(&bytes(path)?).0;
                let chats = crate::chats::kept(&text)
                    .map(|c| vec![c])
                    .or_else(|| crate::chats::telegram(&text));
                crate::chats::doc(&chats.ok_or_else(|| {
                    ReadError::broken("this chat has no messages Fusion can read")
                })?)
            }
        };
    cap(&mut doc, limits.text_chars);
    if doc.meta.title.is_none() {
        doc.meta.title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.replace(['_'], " "))
            .filter(|_| format != Format::Pdf);
    }
    Ok(doc)
}

fn bytes(path: &Path) -> Result<Vec<u8>, ReadError> {
    let meta = std::fs::metadata(path).map_err(|e| ReadError::io(path, &e))?;
    if meta.len() > 512 << 20 {
        return Err(ReadError::too_big(format!(
            "{} is {} MB: text files over 512 MB aren't read",
            path.display(),
            meta.len() >> 20
        )));
    }
    std::fs::read(path).map_err(|e| ReadError::io(path, &e))
}

/// Keeps at most `max` characters of text in all, the rest of the parts left empty (and said so in `extra`).
fn cap(doc: &mut Doc, max: usize) {
    let mut left = max;
    let mut cut = false;
    for p in &mut doc.parts {
        let n = p.text.chars().count();
        if n <= left {
            left -= n;
        } else {
            let keep: String = p.text.chars().take(left).collect();
            p.text = keep;
            left = 0;
            cut = true;
        }
    }
    if cut {
        doc.meta.extra.insert("cut_at_chars".into(), json!(max));
    }
}

/// Text tidied: no runs of blank lines, no trailing spaces.
pub fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

/// Sections from a run of (heading level, heading, text) blocks: one part per heading with the text under it; text
/// before the first heading is a part of its own with no title.
pub fn sections(blocks: Vec<Block>) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut cur = Part::default();
    let mut body = String::new();
    let mut started = false;
    for b in blocks {
        match b {
            Block::Heading(level, title) => {
                if started || !body.trim().is_empty() {
                    cur.text = tidy(&body);
                    parts.push(cur);
                }
                cur = Part {
                    title: Some(title.trim().to_string()).filter(|t| !t.is_empty()),
                    level,
                    ..Part::default()
                };
                body = String::new();
                started = true;
            }
            Block::Para(t) => {
                if !t.trim().is_empty() {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(&t);
                }
            }
        }
    }
    if started || !body.trim().is_empty() {
        cur.text = tidy(&body);
        parts.push(cur);
    }
    for (i, p) in parts.iter_mut().enumerate() {
        p.n = i as i64 + 1;
    }
    parts
}

/// A block of a flowing document.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Para(String),
}

/// ISO 8601 (`2026-12-04`, `2026-12-04T10:00:00Z`, `+05:00`) as seconds since 1970.
pub fn iso_seconds(s: &str) -> Option<f64> {
    let s = s.trim();
    let (date, rest) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let mo: i64 = d.next().map_or(Some(1), |v| v.parse().ok())?;
    let da: i64 = d.next().map_or(Some(1), |v| v.parse().ok())?;
    let (time, zone) = match rest.find(['Z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let mut t = time.split(':');
    let h: i64 = t
        .next()
        .filter(|v| !v.is_empty())
        .map_or(Some(0), |v| v.parse().ok())?;
    let mi: i64 = t.next().map_or(Some(0), |v| v.parse().ok())?;
    let se: f64 = t.next().map_or(Some(0.0), |v| v.parse().ok())?;
    let off = zone_seconds(zone)?;
    Some(civil(y, mo, da, h, mi, se) - off as f64)
}

/// `Z`, `+05:00`, `-0800`, or nothing: the offset in seconds.
pub fn zone_seconds(z: &str) -> Option<i64> {
    let z = z.trim().replace('\'', "");
    if z.is_empty() || z == "Z" {
        return Some(0);
    }
    let sign = match z.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = z[1..].chars().filter(char::is_ascii_digit).collect();
    let h: i64 = digits.get(..2)?.parse().ok()?;
    let m: i64 = digits.get(2..4).map_or(Some(0), |v| v.parse().ok())?;
    Some(sign * (h * 3600 + m * 60))
}

/// Seconds since 1970 of a UTC date and time (days from civil, Howard Hinnant's algorithm).
pub fn civil(y: i64, m: i64, d: i64, h: i64, mi: i64, s: f64) -> f64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (days * 86_400 + h * 3600 + mi * 60) as f64 + s
}
