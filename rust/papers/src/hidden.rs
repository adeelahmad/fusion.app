//! Sensitive values: a passport, an ID or an account number. Every read and write of one is here (agreed with the
//! encryption unit, ADR-147: it encrypts the whole catalogue, so nothing is sealed twice).
//!
//! They are:
//! - shown only when the owner asks ([`shown`]), one paper at a time;
//! - never in a log, an activity entry, a suggestion's reason or an error;
//! - masked ([`mask`]) in what goes to an AI service that isn't on this computer, to a connected AI app, and in
//!   exports, wherever the words came from: the paper's own text, an email, a conversation. The one export that has
//!   them is everything at once, by the owner to a place of theirs ([`taken_away`]).
//!
//! The mask knows the values the owner keeps, and the numbers that follow a label such as "passport no" even in a
//! file nobody has filed yet. A field the owner stops hiding is theirs to send: the mask leaves it alone.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use pycompat::Py;
use regex::Regex;

use crate::store::{Obj, all, i, num, objs, t, text};
use crate::{cues, mrz, schema};

/// What stands where a value was.
pub const MASK: &str = "[hidden]";
/// Fewer letters and digits than this could be anything ("1234"): not looked for in other text.
const SHORTEST: usize = 6;

/// A field's value written, hidden or not.
pub(crate) fn write(db: &mut Db, field_id: i64, value: &str) -> Result<()> {
    db.execute(
        "UPDATE paper_fields SET value = ? WHERE id = ?",
        &[t(value), i(field_id)],
    )?;
    CHANGED.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// A paper's values, hidden ones too, for the owner: `(field id, value)`.
pub(crate) fn shown(st: &Store, resource_id: i64) -> Result<Vec<(i64, String)>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT id, value FROM paper_fields WHERE resource_id = ? ORDER BY pos, id",
        &[i(resource_id)],
    )?
    .iter()
    .filter_map(|r| Some((num(r, "id")?, text(r, "value").to_string())))
    .collect())
}

/// A paper's fields as the owner takes them away in an export of everything: `(label, value, hidden)`, nothing masked.
/// They're told so before it starts (ADR-219).
pub fn taken_away(st: &Store, resource_id: i64) -> Result<Vec<(String, String, bool)>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT label, value, secret FROM paper_fields WHERE resource_id = ? ORDER BY pos, id",
        &[i(resource_id)],
    )?
    .iter()
    .map(|r| {
        (
            text(r, "label").to_string(),
            text(r, "value").to_string(),
            num(r, "secret") == Some(1),
        )
    })
    .collect())
}

/// Something changed a hidden value (or stopped hiding it): the mask is read again.
pub(crate) fn changed() {
    CHANGED.fetch_add(1, Ordering::SeqCst);
}

static CHANGED: AtomicU64 = AtomicU64::new(0);

/// How the catalogue in use is found.
pub type Open = Arc<dyn Fn() -> Option<Arc<Store>> + Send + Sync>;
static OPEN: RwLock<Option<Open>> = RwLock::new(None);

/// The app says which catalogue is in use (once, as it starts); the mask then guards what leaves.
pub fn set_store(open: Open) {
    if let Ok(mut g) = OPEN.write() {
        *g = Some(open);
    }
}

struct Known {
    at: Instant,
    change: u64,
    store: usize,
    hidden: Option<Regex>,
    allowed: Vec<String>,
    /// Papers with something hidden: their pictures stay here too.
    papers: Vec<i64>,
}

static KNOWN: Mutex<Option<Arc<Known>>> = Mutex::new(None);
/// Another process or namespace may have changed them.
const FRESH: Duration = Duration::from_secs(10);

fn squeeze(v: &str) -> String {
    v.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect()
}

/// One pattern for every value, however it's spaced or dashed.
fn pattern(values: &[String]) -> Option<Regex> {
    let mut parts: Vec<String> = values
        .iter()
        .map(|v| squeeze(v))
        .filter(|v| v.chars().count() >= SHORTEST)
        .map(|v| {
            v.chars()
                .map(|c| regex::escape(&c.to_string()))
                .collect::<Vec<_>>()
                .join(r"[\s./\-]?")
        })
        .collect();
    parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
    parts.dedup();
    if parts.is_empty() {
        return None;
    }
    regex::RegexBuilder::new(&format!("(?i)(?:{})", parts.join("|")))
        .size_limit(64 << 20)
        .build()
        .ok()
}

fn read(st: &Store) -> Result<(Vec<Obj>, Vec<i64>)> {
    if !schema::here(st)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let rows = st.with(|db| {
        objs(
            db,
            "SELECT resource_id, value, secret FROM paper_fields WHERE secret = 1 OR kind = 'id'",
            &[] as &[Py],
        )
    })?;
    let mut papers: Vec<i64> = rows
        .iter()
        .filter(|r| num(r, "secret") == Some(1))
        .filter_map(|r| num(r, "resource_id"))
        .collect();
    papers.sort_unstable();
    papers.dedup();
    Ok((rows, papers))
}

/// None when no catalogue was given (a test, a tool): the labels alone are masked then.
fn known() -> Option<Arc<Known>> {
    let open = OPEN.read().ok()?.clone()?;
    let st = open()?;
    let (change, store) = (CHANGED.load(Ordering::SeqCst), Arc::as_ptr(&st) as usize);
    let mut g = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = g.as_ref()
        && k.change == change
        && k.store == store
        && k.at.elapsed() < FRESH
    {
        return Some(Arc::clone(k));
    }
    let (rows, papers) = match read(&st) {
        Ok(r) => r,
        Err(_) => {
            // what was known still guards; the catalogue is read again next time
            fusion_reads::logs::warning(
                "papers: the hidden values couldn't be read; the ones known before are still masked",
            );
            return g.clone();
        }
    };
    let of = |secret: i64| -> Vec<String> {
        rows.iter()
            .filter(|r| num(r, "secret") == Some(secret))
            .map(|r| text(r, "value").to_string())
            .collect()
    };
    let hidden = of(1);
    let k = Arc::new(Known {
        at: Instant::now(),
        change,
        store,
        hidden: pattern(&hidden),
        allowed: of(0)
            .iter()
            .map(|v| squeeze(v))
            .filter(|v| !hidden.iter().any(|h| squeeze(h) == *v))
            .collect(),
        papers,
    });
    *g = Some(Arc::clone(&k));
    Some(k)
}

fn alone(text: &str, a: usize, b: usize) -> bool {
    let inside = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !inside(text[..a].chars().next_back()) && !inside(text[b..].chars().next())
}

/// Cheap to say no to: nothing here can hold an identifying number.
static DIGITS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]").ok());

static CODED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[A-Z0-9<]{28,46}").ok());

/// `text` with every sensitive value as [`MASK`]; None when it holds none.
pub fn mask(text: &str) -> Option<String> {
    cover(text, true)
}

/// `text` for the owner's own phone, with only what they keep hidden as [`MASK`]: a passport's lines and the values of
/// filed papers. A number after a label in any other file is theirs to read there.
pub fn mask_kept(text: &str) -> Option<String> {
    cover(text, false)
}

fn cover(text: &str, labels: bool) -> Option<String> {
    if text.len() < SHORTEST || !DIGITS.as_ref().is_some_and(|d| d.is_match(text)) {
        return None;
    }
    let known = known();
    let mut cut: Vec<std::ops::Range<usize>> = Vec::new();
    if let Some(r) = known.as_ref().and_then(|k| k.hidden.as_ref()) {
        cut.extend(
            r.find_iter(text)
                .map(|m| m.range())
                .filter(|m| alone(text, m.start, m.end)),
        );
    }
    let allowed = |v: &str| {
        known
            .as_ref()
            .is_some_and(|k| k.allowed.iter().any(|a| *a == squeeze(v)))
    };
    if labels {
        cut.extend(
            cues::labelled(text)
                .into_iter()
                .filter(|m| !allowed(&text[m.clone()])),
        );
    }
    // a passport's machine-readable lines hold its number, a birth date and a name in one word; read off a picture
    // they may have spaces, and in a tool's answer their line ends are written out
    if text.contains('<') {
        let mut from = 0;
        for l in text.split_inclusive('\n') {
            let line = l.trim_end_matches(['\n', '\r']);
            if line.matches('<').count() >= 2 && mrz::line(line).is_some() {
                cut.push(from..from + line.len());
            }
            from += l.len();
        }
        if let Some(r) = CODED.as_ref() {
            cut.extend(
                r.find_iter(text)
                    .filter(|m| m.as_str().matches('<').count() >= 2)
                    .map(|m| m.range()),
            );
        }
    }
    if cut.is_empty() {
        return None;
    }
    cut.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in cut {
        if r.start < at {
            if r.end > at {
                at = r.end;
            }
            continue;
        }
        out.push_str(&text[at..r.start]);
        out.push_str(MASK);
        at = r.end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// Whether a text holds a value the owner keeps hidden.
pub fn holds(text: &str) -> bool {
    known().is_some_and(|k| {
        k.hidden
            .as_ref()
            .is_some_and(|r| r.find_iter(text).any(|m| alone(text, m.start(), m.end())))
    })
}

/// The mask given to everything that sends something out (`fusion_config::screen`).
pub const SCREEN: fusion_config::screen::Screen =
    fusion_config::screen::Screen { mask, holds, stays };

/// Whether this file's pictures stay on this computer: it's a paper with something hidden, and a picture can't be
/// masked.
pub fn stays(resource_id: i64) -> bool {
    known().is_some_and(|k| k.papers.binary_search(&resource_id).is_ok())
}
