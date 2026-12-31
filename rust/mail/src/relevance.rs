//! Whether an email is worth taking in (ADR-122): rules, before anything enters the catalogue or the graph. An email
//! is relevant when it has
//!
//! - a meaningful attachment: a PDF or another document (Word, OpenDocument, spreadsheets, slides, RTF, CSV, ePub),
//!   a voice recording or other audio, a video, or a photo (a picture of 200 KB or more: logos and signatures are
//!   smaller), or
//! - someone you know in it: an address linked to a person (sender, or a recipient besides the account itself), or
//! - (unless it's bulk mail: a list, a newsletter, an automatic notice) a person's name or a name from the graph
//!   (people, places, organisations and the rest, not hidden) in its subject or body.
//!
//! Everything else is held back: kept on disk and shown dimmed in the Inbox, but not a resource and not in the graph,
//! until the user imports it. The words are matched whole and without case; names shorter than 3 letters (people) or
//! 4 (graph names) are left out, as are graph names that are one lower-case word (common words).
//!
//! A cheap-model classifier can come later as another judge with the same [`Verdict`].

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use pycompat::Py;
use serde::Serialize;

use crate::parse::{Attachment, Email};

/// Pictures this big or bigger count as photos, not as a logo or a signature.
pub const PHOTO_BYTES: usize = 200 * 1024;
/// How much of the body is looked at for names.
const BODY_CHARS: usize = 20_000;
/// The longest name looked for, in words.
const MAX_WORDS: usize = 5;
/// The graph's and people's names are read again after this long (seconds).
const FRESH_FOR: f64 = 300.0;

/// What the rules said: relevant or not, and why, in plain words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Verdict {
    pub relevant: bool,
    pub reasons: Vec<String>,
}

/// The names the rules look for, read off the catalogue.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// People's names, folded (lower case, words joined by one space).
    pub people: HashSet<String>,
    /// Graph names, folded.
    pub terms: HashSet<String>,
    /// Addresses linked to a person: address → the person's name.
    pub addresses: std::collections::HashMap<String, String>,
}

/// Lower case letters and digits, words joined by one space.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.extend(c.to_lowercase());
        } else {
            space = true;
        }
    }
    out
}

fn table_there(st: &Store, name: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[Py::Str(name.into())],
    )?
    .is_some())
}

impl Known {
    /// Read off the catalogue now.
    pub fn read(st: &Store) -> Result<Known> {
        let mut k = Known::default();
        for r in db::all(
            st,
            &format!(
                "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0{}",
                fusion_catalogue::people::told_apart(st)?
            ),
            &[],
        )? {
            let n = fold(&db::at(&r, "name").to_str());
            if n.chars().count() >= 3 {
                k.people.insert(n);
            }
        }
        if table_there(st, "kg_entities")? {
            for r in db::all(
                st,
                "SELECT name FROM kg_entities WHERE COALESCE(hidden, 0) = 0",
                &[],
            )? {
                let raw = db::at(&r, "name").to_str();
                let n = fold(&raw);
                let one_lower_word = !n.contains(' ') && !raw.chars().any(char::is_uppercase);
                if n.chars().count() >= 4 && !one_lower_word {
                    k.terms.insert(n);
                }
            }
        }
        if table_there(st, "mail_addresses")? {
            for r in db::all(
                st,
                "SELECT a.address, v.name FROM mail_addresses a JOIN voices v ON v.id = a.voice_id \
                 WHERE COALESCE(a.how, '') != 'unlinked'",
                &[],
            )? {
                k.addresses.insert(
                    db::at(&r, "address").to_str().to_ascii_lowercase(),
                    db::at(&r, "name").to_str(),
                );
            }
        }
        Ok(k)
    }

    /// Read off the catalogue, or as read in the last 5 minutes.
    pub fn cached(st: &Store) -> Result<Known> {
        static CACHE: LazyLock<Mutex<Option<(f64, Known)>>> = LazyLock::new(|| Mutex::new(None));
        let now = fusion_catalogue::clock::time();
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, k)) = c.as_ref()
            && now - at < FRESH_FOR
        {
            return Ok(k.clone());
        }
        let k = Known::read(st)?;
        *c = Some((now, k.clone()));
        Ok(k)
    }
}

/// What kind of meaningful attachment this is, if it is one.
pub fn meaningful(a: &Attachment) -> Option<&'static str> {
    let mime = a.mime.as_str();
    let ext = a
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    const DOCS: [&str; 18] = [
        "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt",
        "pptx", "odp", "pages", "numbers", "key", "epub",
    ];
    const AUDIO: [&str; 9] = [
        "mp3", "m4a", "wav", "ogg", "opus", "flac", "aac", "amr", "aiff",
    ];
    const VIDEO: [&str; 8] = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "3gp", "mpg"];
    // (a forwarded email is as good as what's in it)
    if mime == "message/rfc822" || ext == "eml" {
        return crate::parse::parse(&a.data)
            .ok()
            .filter(|e| {
                e.attachments
                    .iter()
                    .any(|x| !x.name.ends_with(".eml") && meaningful(x).is_some())
            })
            .map(|_| "an email with a file in it");
    }
    if mime == "application/pdf" || ext == "pdf" {
        return Some("a PDF");
    }
    if mime.starts_with("audio/") || AUDIO.contains(&ext.as_str()) {
        return Some("a recording");
    }
    if mime.starts_with("video/") || VIDEO.contains(&ext.as_str()) {
        return Some("a video");
    }
    let doc_mime = mime == "application/msword"
        || mime == "application/rtf"
        || mime == "text/rtf"
        || mime == "text/csv"
        || mime == "application/epub+zip"
        || mime.starts_with("application/vnd.openxmlformats-officedocument.")
        || mime.starts_with("application/vnd.oasis.opendocument.")
        || mime.starts_with("application/vnd.ms-")
        || mime.starts_with("application/vnd.apple.");
    // a .txt or .md is a document only when it's named so (not a body part)
    if doc_mime || (DOCS.contains(&ext.as_str()) && a.declared.is_some()) {
        return Some("a document");
    }
    if mime.starts_with("image/") && a.data.len() >= PHOTO_BYTES {
        return Some("a photo");
    }
    None
}

/// The names in `text` that are in `names` (folded), longest first, each once.
fn found_in(text: &str, names: &HashSet<String>, out: &mut Vec<String>) {
    if names.is_empty() {
        return;
    }
    let folded = fold(text);
    let words: Vec<&str> = folded.split(' ').filter(|w| !w.is_empty()).collect();
    for n in (1..=MAX_WORDS).rev() {
        for w in words.windows(n) {
            let candidate = w.join(" ");
            if names.contains(&candidate) && !out.iter().any(|o| o.contains(&candidate)) {
                out.push(candidate);
            }
        }
    }
}

fn title_case(folded: &str) -> String {
    folded
        .split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [first @ .., last] if first.len() <= 2 => format!("{} and {last}", first.join(", ")),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// The rules over one email. `own` is the account's own address (not counted as someone you know).
pub fn judge(email: &Email, known: &Known, own: &str) -> Verdict {
    let mut reasons = Vec::new();
    let mut kinds: Vec<(&str, &str)> = Vec::new();
    for a in &email.attachments {
        if let Some(k) = meaningful(a) {
            kinds.push((k, a.name.as_str()));
        }
    }
    if let Some((k, name)) = kinds.first() {
        reasons.push(if kinds.len() == 1 {
            format!("{k} attached ({name})")
        } else {
            format!("{} attachments, among them {k} ({name})", kinds.len())
        });
    }
    let own = own.trim().to_ascii_lowercase();
    let mut who: Vec<String> = Vec::new();
    for (_, w) in email.everyone() {
        if w.address == own {
            continue;
        }
        if let Some(p) = known.addresses.get(&w.address)
            && !who.contains(p)
        {
            who.push(p.clone());
        }
    }
    if !who.is_empty() {
        reasons.push(format!("with {} (people you know)", list(&who)));
    }
    if !email.bulk {
        // someone known whose address isn't linked yet: their whole name, as the email writes it
        let mut named: Vec<String> = Vec::new();
        for (_, w) in email.everyone() {
            let name = fold(w.name.as_deref().unwrap_or_default());
            if w.address != own
                && known.people.contains(&name)
                && !who.iter().any(|x| fold(x) == name)
            {
                let name = title_case(&name);
                if !named.contains(&name) {
                    named.push(name);
                }
            }
        }
        if !named.is_empty() {
            reasons.push(format!(
                "with {} (by name: link the address to them)",
                list(&named)
            ));
            who.extend(named);
        }
        let body: String = email.body.chars().take(BODY_CHARS).collect();
        let text = format!("{}\n{}", email.subject.as_deref().unwrap_or_default(), body);
        let mut people = Vec::new();
        found_in(&text, &known.people, &mut people);
        people.retain(|p| !who.iter().any(|w| fold(w) == *p));
        if !people.is_empty() {
            let names: Vec<String> = people.iter().map(|p| title_case(p)).collect();
            reasons.push(format!("mentions {}", list(&names)));
        }
        let mut terms = Vec::new();
        found_in(&text, &known.terms, &mut terms);
        terms.retain(|t| !people.contains(t) && !who.iter().any(|w| fold(w) == *t));
        if !terms.is_empty() {
            let names: Vec<String> = terms.iter().map(|t| title_case(t)).collect();
            reasons.push(format!("mentions {} (in your graph)", list(&names)));
        }
    }
    let relevant = !reasons.is_empty();
    if !relevant {
        reasons.push(if email.bulk {
            "bulk mail (a list or newsletter) with nothing attached and no one you know in it"
                .into()
        } else {
            if email.attachments.is_empty() {
                "nothing attached, and no one or nothing you know in it".into()
            } else {
                "no document, recording or video attached, and no one or nothing you know in it"
                    .into()
            }
        });
    }
    Verdict { relevant, reasons }
}
