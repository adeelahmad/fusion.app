//! pytts/graph.py, building the graph: one recording's names read from its lines (lines.mentions,
//! capitalised names, your named voices, names the graph already knows), DBpedia (what a name is,
//! its resource) and its metadata (its date, place, subjects, tags, the people of its
//! description); each link keeps where it was heard. Kept up as transcripts change (catch_up), with
//! failed reads tried again later.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result, Settings};
use indexmap::IndexMap;
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

use crate::db::{self, at, i, set};
use crate::dbpedia::key;
use crate::graph::{ensure, int_str, now, pstr};
use crate::graph_edit::{merge, relation};
use crate::graph_names as names;
use crate::py::{dict, int, s, str_or_empty};
use crate::words::Words;

const TITLES: [&str; 11] = [
    "mr", "mrs", "ms", "dr", "prof", "sir", "st", "jr", "sr", "madam", "miss",
];
const CONNECT: [&str; 14] = [
    "of", "the", "de", "ul", "bin", "bint", "al", "e", "van", "von", "da", "di", "le", "la",
];
const LINKABLE: [&str; 6] = [
    "Location",
    "Organization",
    "Event",
    "Product",
    "Other",
    "Concept",
];
const MONTH_ABBR: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// A read that failed is tried again 10 minutes, an hour and 6 hours after.
pub const RETRY_READS: [f64; 3] = [600.0, 3600.0, 6.0 * 3600.0];

fn kind_type(kind: &str) -> Option<&'static str> {
    match kind {
        "person" | "family" => Some("Person"),
        "place" => Some("Location"),
        "event" => Some("Event"),
        "date" => Some("Date"),
        _ => None,
    }
}

fn month_num(m: &str) -> Option<i64> {
    Some(match m {
        "january" | "jan" => 1,
        "february" | "feb" => 2,
        "march" | "mar" => 3,
        "april" | "apr" => 4,
        "may" => 5,
        "june" | "jun" => 6,
        "july" | "jul" => 7,
        "august" | "aug" => 8,
        "september" | "sep" | "sept" => 9,
        "october" | "oct" => 10,
        "november" | "nov" => 11,
        "december" | "dec" => 12,
        _ => return None,
    })
}

fn weekday(w: &str) -> Option<i64> {
    Some(match w {
        "monday" | "peer" | "pir" | "somvar" => 0,
        "tuesday" | "mangal" => 1,
        "wednesday" | "budh" => 2,
        "thursday" | "jumeraat" | "jumerat" => 3,
        "friday" | "jumma" | "juma" => 4,
        "saturday" => 5,
        "sunday" | "itwar" | "itwaar" | "ithwar" => 6,
        _ => return None,
    })
}

fn number_word(w: &str) -> Option<i64> {
    Some(match w {
        "ek" => 1,
        "do" => 2,
        "teen" => 3,
        "char" | "chaar" => 4,
        "panch" | "paanch" => 5,
        "chay" | "chhe" | "chhay" => 6,
        "saat" => 7,
        "aath" => 8,
        "nau" => 9,
        "das" => 10,
        "gyarah" | "gyara" => 11,
        "barah" | "baara" | "bara" => 12,
        "terah" | "tera" => 13,
        "chaudah" | "chauda" => 14,
        "pandrah" | "pandra" => 15,
        "solah" | "sola" => 16,
        "satrah" | "satra" => 17,
        "atharah" | "athara" => 18,
        "unnees" | "unees" => 19,
        "bees" => 20,
        "ikkees" => 21,
        "baees" | "bais" => 22,
        "teyees" | "teis" => 23,
        "chaubees" | "chobees" => 24,
        "pachees" | "pachis" => 25,
        "chabbees" | "chabees" => 26,
        "sattaees" | "sattais" => 27,
        "atthaees" | "athais" => 28,
        "untees" | "unatees" => 29,
        "tees" => 30,
        "iktees" | "ikattees" => 31,
        _ => return None,
    })
}

// --------------------------------------------------------------------------- dates

type Ymd = (i64, i64, i64);

/// `_day(y, m, d)`: the date, or None when there's no such day.
fn day(y: i64, m: i64, d: i64) -> Option<Ymd> {
    let ok = (1..=9999).contains(&y)
        && (1..=12).contains(&m)
        && d >= 1
        && d <= pycompat::datetime::days_in_month(y, m);
    ok.then_some((y, m, d))
}

fn iso(d: Ymd) -> String {
    format!("{:04}-{:02}-{:02}", d.0, d.1, d.2)
}

fn add_days(d: Ymd, n: i64) -> Ymd {
    pycompat::datetime::ord_to_ymd(pycompat::datetime::ymd_to_ord(d.0, d.1, d.2) + n)
}

fn months(d: Ymd, n: i64) -> (i64, i64) {
    let k = d.0 * 12 + (d.1 - 1) + n;
    (k.div_euclid(12), k.rem_euclid(12) + 1)
}

/// The local date of an instant (`datetime.fromtimestamp(t).date()`).
fn local_date(t: f64) -> Result<Ymd> {
    let m = pycompat::datetime::fromtimestamp(t).map_err(|e| match e.split_once(": ") {
        Some(("OverflowError", m)) => PyError::new("OverflowError", m),
        Some((_, m)) => PyError::new("ValueError", m),
        None => PyError::new("ValueError", e.clone()),
    })?;
    Ok((m.year, m.month, m.day))
}

fn num(g: Option<&str>) -> Result<i64> {
    int_str(g.unwrap_or(""))
}

/// `resolve_date(text, base)`: a date as said, as ISO (YYYY-MM-DD, or YYYY-MM / YYYY), against the
/// recording's own date for "Friday", "tomorrow", "pandrah tareekh", "agle mahine".
pub fn resolve_date(text: &str, base: Option<f64>) -> Result<Option<String>> {
    let t =
        pycompat::re!(r"\s+").sub_with(&pycompat::lower(pycompat::strip(text)), 0, |_| " ".into());
    let b = match base.filter(|x| *x != 0.0) {
        Some(x) => Some(local_date(x)?),
        None => None,
    };
    if let Some(m) = pycompat::re!(r"(\d{4})-(\d{2})-(\d{2})").fullmatch(&t) {
        return Ok(day(num(m.group(1))?, num(m.group(2))?, num(m.group(3))?).map(iso));
    }
    if let Some(m) = pycompat::re!(r"(\d{1,2})[/.-](\d{1,2})[/.-](\d{2,4})").fullmatch(&t) {
        let mut y = num(m.group(3))?;
        if y < 100 {
            y += 2000;
        }
        let (x1, x2) = (num(m.group(1))?, num(m.group(2))?);
        return Ok(day(y, x2, x1).or_else(|| day(y, x1, x2)).map(iso));
    }
    if let Some(m) =
        pycompat::re!(r"(\d{1,2})(?:st|nd|rd|th)? (?:of )?([a-z]+)(?:,? (\d{4}))?").fullmatch(&t)
        && let Some(mo) = month_num(m.group(2).unwrap_or(""))
    {
        let y = match m.group(3) {
            Some(g) => Some(int_str(g)?),
            None => b.map(|d| d.0),
        };
        return Ok(match y.filter(|y| *y != 0) {
            Some(y) => day(y, mo, num(m.group(1))?).map(iso),
            None => None,
        });
    }
    if let Some(m) =
        pycompat::re!(r"([a-z]+) (\d{1,2})(?:st|nd|rd|th)?(?:,? (\d{4}))?").fullmatch(&t)
        && let Some(mo) = month_num(m.group(1).unwrap_or(""))
    {
        let y = match m.group(3) {
            Some(g) => Some(int_str(g)?),
            None => b.map(|d| d.0),
        };
        return Ok(match y.filter(|y| *y != 0) {
            Some(y) => day(y, mo, num(m.group(2))?).map(iso),
            None => None,
        });
    }
    if let Some(m) = pycompat::re!(r"([a-z]+)(?: (\d{4}))?").fullmatch(&t)
        && let Some(mo) = month_num(m.group(1).unwrap_or(""))
        && (m.group(2).is_some() || b.is_some())
    {
        let y = match (m.group(2), b) {
            (Some(g), _) => int_str(g)?,
            (None, Some(d)) => d.0,
            (None, None) => 0,
        };
        return Ok(Some(format!("{y:04}-{mo:02}")));
    }
    let Some(b) = b else { return Ok(None) };
    match t.as_str() {
        "today" | "aaj" | "tonight" | "aaj raat" => return Ok(Some(iso(b))),
        "tomorrow" => return Ok(Some(iso(add_days(b, 1)))),
        "yesterday" => return Ok(Some(iso(add_days(b, -1)))),
        _ => {}
    }
    if let Some(w) = weekday(&t) {
        let wd = (pycompat::datetime::ymd_to_ord(b.0, b.1, b.2) + 6).rem_euclid(7);
        return Ok(Some(iso(add_days(b, (w - wd).rem_euclid(7)))));
    }
    if let Some(m) = pycompat::re!(r"(\w+) tareekh").fullmatch(&t) {
        let g = m.group(1).unwrap_or("");
        let n = match number_word(g) {
            Some(n) => n,
            None if pycompat::str_is_digit(g) => int_str(g)?,
            None => 0,
        };
        if (1..=31).contains(&n) {
            let (y, mo) = if n >= b.2 { (b.0, b.1) } else { months(b, 1) };
            return Ok(day(y, mo, n).map(iso));
        }
    }
    if let Some(m) =
        pycompat::re!(r"(agle|next|pichle|last|is|this) (mahine|month|saal|year)").fullmatch(&t)
    {
        let step = match m.group(1) {
            Some("agle" | "next") => 1,
            Some("pichle" | "last") => -1,
            _ => 0,
        };
        if matches!(m.group(2), Some("mahine" | "month")) {
            let (y, mo) = months(b, step);
            return Ok(Some(format!("{y:04}-{mo:02}")));
        }
        return Ok(Some(format!("{:04}", b.0 + step)));
    }
    Ok(None)
}

/// `date_name(iso)`: "3 Mar 2024", "Mar 2024", else as given.
pub fn date_name(iso: &str) -> String {
    let n = iso.chars().count();
    let parsed = match n {
        10 => pycompat::datetime::fromisoformat(iso)
            .ok()
            .map(|m| (m, true)),
        7 => pycompat::datetime::fromisoformat(&format!("{iso}-01"))
            .ok()
            .map(|m| (m, false)),
        _ => None,
    };
    match parsed {
        Some((m, true)) if m.hour == 0 && m.minute == 0 => {
            format!(
                "{} {} {}",
                m.day,
                MONTH_ABBR[(m.month - 1) as usize],
                m.year
            )
        }
        Some((m, false)) => format!("{} {}", MONTH_ABBR[(m.month - 1) as usize], m.year),
        _ => iso.to_string(),
    }
}

// --------------------------------------------------------------------------- names in a line

fn tok_start(c: char) -> bool {
    pycompat::is_word(c) && !pycompat::is_decimal(c) && c != '_'
}

/// `_TOK.finditer`: `[^\W\d_][\w'’-]*`, as character spans.
fn tok_spans(ch: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < ch.len() {
        if tok_start(ch[k]) {
            let a = k;
            k += 1;
            while k < ch.len() && (pycompat::is_word(ch[k]) || matches!(ch[k], '\'' | '’' | '-'))
            {
                k += 1;
            }
            out.push((a, k));
        } else {
            k += 1;
        }
    }
    out
}

/// `re.finditer(r"\w+", text)` as character spans.
fn word_spans(ch: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < ch.len() {
        if pycompat::is_word(ch[k]) {
            let a = k;
            while k < ch.len() && pycompat::is_word(ch[k]) {
                k += 1;
            }
            out.push((a, k));
        } else {
            k += 1;
        }
    }
    out
}

fn first_upper(w: &str) -> bool {
    w.chars()
        .next()
        .is_some_and(|c| pycompat::is_upper_str(&c.to_string()))
}

fn trim_set<'a>(w: &'a str, set: &str) -> &'a str {
    w.trim_matches(|c| set.contains(c))
}

/// `str.islower()`: a cased character, and every cased one lower case.
fn is_lower_str(w: &str) -> bool {
    let mut cased = false;
    for c in w.chars() {
        if c.is_uppercase() || pycompat::is_titlecase(c) {
            return false;
        }
        if c.is_lowercase() {
            cased = true;
        }
    }
    cased
}

/// Which letters of a text are in one of these places.
fn spots(len: usize, taken: &[(usize, usize)]) -> Vec<bool> {
    let mut out = vec![false; len];
    for &(a, b) in taken {
        let (a, b) = (a.min(len), b.min(len));
        out[a..b.max(a)].fill(true);
    }
    out
}

/// Whether a line ends in it.
fn new_line(ch: &[char]) -> bool {
    ch.contains(&'\n')
}

/// Whether nothing else is on the line (documents have lines; what a person said is one).
fn fills_line(ch: &[char], a: usize, b: usize) -> bool {
    let blank = |c: &&char| **c != '\n' && !c.is_whitespace();
    ch[..a]
        .iter()
        .rev()
        .take_while(|c| **c != '\n')
        .find(blank)
        .is_none()
        && ch[b.min(ch.len())..]
            .iter()
            .take_while(|c| **c != '\n')
            .find(blank)
            .is_none()
}

/// `capitalised(text, taken, stop)`: runs of capitalised words ('of', 'the', 'bin'... inside them),
/// not one word at a sentence's start, not stop words, not where something else was found.
pub fn capitalised(
    text: &str,
    taken: &[(usize, usize)],
    stop: &Words,
) -> Vec<(usize, usize, String)> {
    let ch: Vec<char> = text.chars().collect();
    let sub = |a: usize, b: usize| -> String {
        ch[a.min(ch.len())..b.min(ch.len()).max(a.min(ch.len()))]
            .iter()
            .collect()
    };
    let toks: Vec<(usize, usize, String)> = tok_spans(&ch)
        .into_iter()
        .map(|(a, b)| (a, b, sub(a, b)))
        .collect();
    let busy = spots(ch.len(), taken);
    let free = |a: usize, b: usize| !busy[a.min(busy.len())..b.min(busy.len())].contains(&true);
    let lines = new_line(&ch);
    let letters = ch
        .iter()
        .position(|c| !pycompat::is_space(*c))
        .unwrap_or(ch.len());
    let mut out = Vec::new();
    let mut k = 0;
    while k < toks.len() {
        let (a0, b0, w) = (&toks[k].0, &toks[k].1, &toks[k].2);
        let mut a = *a0;
        // glued to a number, it's part of a code ("21JAN27" on a ticket), not a name
        let glued = a > 0 && pycompat::is_decimal(ch[a - 1]);
        if glued || !first_upper(w) || trim_set(w, "'’-").chars().count() < 2 {
            k += 1;
            continue;
        }
        let (mut j, mut end) = (k, *b0);
        while j + 1 < toks.len() {
            let (a2, b2, w2) = (&toks[j + 1].0, &toks[j + 1].1, &toks[j + 1].2);
            if !pycompat::strip(&sub(end, *a2)).is_empty() {
                break; // punctuation between: a name ends there
            }
            if new_line(&ch[end..*a2]) && fills_line(&ch, *a0, end) {
                break; // a heading, or a name on a line of its own; a name wrapped by a full line goes on
            }
            if !free(*a2, *b2) {
                break; // something else was found there ("Naila Thailand": the place is Thailand)
            }
            let low = pycompat::lower(w2);
            if first_upper(w2) && !TITLES.contains(&trim_set(&low, ".")) {
                j += 1;
                end = *b2;
                continue;
            }
            if CONNECT.contains(&low.as_str())
                && j + 2 < toks.len()
                && first_upper(&toks[j + 2].2)
                && pycompat::strip(&sub(*b2, toks[j + 2].0)).is_empty()
            {
                end = toks[j + 2].1;
                j += 2;
                continue;
            }
            break;
        }
        // everyday words at a run's ends aren't part of the name ("Woh Office" -> "Office", "Ali Kaha" -> "Ali")
        let stopped = |q: usize| stop.contains(trim_set(&pycompat::lower(&toks[q].2), "'’"));
        let (mut first, mut last) = (k, j);
        while first < last && stopped(first) {
            first += 1;
        }
        while last > first && stopped(last) {
            last -= 1;
        }
        if first != k {
            a = toks[first].0;
        }
        if last != j {
            end = toks[last].1;
        }
        let mut name: String = sub(a, end).trim_end_matches(['\'', '’', '-']).to_string();
        if name.ends_with("'s") || name.ends_with("’s") {
            let n = name.chars().count();
            name = name.chars().take(n - 2).collect();
        }
        if let Some(m) = pycompat::re!(
            r"(?:(?:mr|mrs|ms|dr|prof|sir|madam|miss)\.?\s+)+",
            pycompat::re::IGNORECASE
        )
        .match_start(&name)
        {
            let le = m.span_chars().1;
            if le < name.chars().count() {
                a += le;
                name = name.chars().skip(le).collect();
            }
        }
        let words = pycompat::split_words(&name);
        // (what's right before it is enough: a page can be one line of millions of letters)
        let before = sub(a.saturating_sub(200), a);
        let start = a <= letters
            || (lines && fills_line(&ch, a, a + name.chars().count()))
            || (pycompat::re!(r"[.!?…:]\s*$").search(&before).is_some()
                && pycompat::re!(
                    r"\b(?:mr|mrs|ms|dr|prof|st|sr|jr)\.\s*$",
                    pycompat::re::IGNORECASE
                )
                .search(&before)
                .is_none());
        if words
            .iter()
            .all(|x| TITLES.contains(&trim_set(&pycompat::lower(x), ".")))
        {
            k = j + 1;
            continue;
        }
        let n = name.chars().count();
        if !(start && words.len() == 1)
            && !words
                .iter()
                .all(|x| stop.contains(trim_set(&pycompat::lower(x), "'’")))
            && free(a, a + n)
            && n >= 2
        {
            out.push((a, a + n, name));
        }
        k = j + 1;
    }
    out
}

/// A name found in a line (or by DBpedia Spotlight).
#[derive(Debug, Clone)]
struct Found {
    a: usize,
    b: usize,
    name: String,
    typ: String,
    how: &'static str,
    uri: Option<Py>,
    origin: Option<&'static str>,
    /// What the names model made of it (graph_names), for a name whose type only it says.
    sure: Option<names::Sure>,
}

/// What builds share: the people (named voices), the names the graph knows, bans, stop words,
/// whether DBpedia is used.
pub struct Context {
    pub people: HashMap<String, (i64, String)>,
    pub known: HashMap<String, (i64, String, String)>,
    /// Known names only because rules found them in more than one recording (not kept, linked, read by AI or
    /// reviewed): matched only where they are written with a capital, so a common word ("zara") that once got
    /// in doesn't come back from every line that says it.
    pub weak: HashSet<String>,
    /// What the name review (graph_review, ADR-096) decided: a name that isn't one, or the type a name has.
    pub reviewed: HashMap<String, crate::graph_review::Verdict>,
    pub bans: HashSet<String>,
    pub stop: Words,
    pub people_names: Vec<String>,
    pub known_words: usize,
    pub link_down: bool,
    /// The settings DBpedia is reached with (None: no DBpedia).
    pub dbp: Option<Arc<Settings>>,
}

impl Context {
    fn new(
        people: HashMap<String, (i64, String)>,
        known: HashMap<String, (i64, String, String)>,
        bans: HashSet<String>,
        stop: Words,
        dbp: Option<Arc<Settings>>,
    ) -> Context {
        let mut names: Vec<String> = people
            .values()
            .map(|(_, n)| n.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        names.sort();
        names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        let known_words = known
            .keys()
            .map(|k| k.split_whitespace().count())
            .max()
            .unwrap_or(0);
        Context {
            people,
            known,
            weak: HashSet::new(),
            reviewed: HashMap::new(),
            bans,
            stop,
            people_names: names,
            known_words,
            link_down: false,
            dbp,
        }
    }

    /// `dbp.mode` (off when there's none).
    fn mode(&self) -> String {
        match &self.dbp {
            None => "off".into(),
            Some(cfg) => crate::dbpedia::with(cfg, |d| Ok(d.mode().to_string()))
                .ok()
                .flatten()
                .unwrap_or_else(|| "off".into()),
        }
    }
}

/// `context(store, dbp)`.
pub fn context(st: &Store, dbp: Option<Arc<Settings>>) -> Result<Context> {
    ensure(st)?;
    let mut people: HashMap<String, (i64, String)> = HashMap::new();
    for v in db::all(
        st,
        &format!(
            "SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0{}",
            fusion_catalogue::people::told_apart(st)?
        ),
        &[],
    )? {
        let name = str_or_empty(at(&v, "name"));
        let k = key(&name);
        if !k.is_empty() {
            people.insert(k, (i(at(&v, "id")).unwrap_or(0), name));
        }
    }
    for a in db::all(
        st,
        "SELECT a.key, e.voice_id, v.name FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id \
         JOIN voices v ON v.id = e.voice_id WHERE COALESCE(v.auto, 0) = 0",
        &[],
    )? {
        people
            .entry(str_or_empty(at(&a, "key")))
            .or_insert_with(|| {
                (
                    i(at(&a, "voice_id")).unwrap_or(0),
                    str_or_empty(at(&a, "name")),
                )
            });
    }
    let mut known: HashMap<String, (i64, String, String)> = HashMap::new();
    let mut weak: HashSet<String> = HashSet::new();
    for e in db::all(
        st,
        "SELECT id, name, type, key, (kept = 1 OR uri IS NOT NULL OR origin IN ('llm', 'review')) AS strong \
         FROM kg_entities WHERE hidden = 0 AND voice_id IS NULL \
         AND type NOT IN ('Date') AND (kept = 1 OR uri IS NOT NULL OR origin = 'llm' OR \
         id IN (SELECT entity_id FROM kg_evidence GROUP BY entity_id HAVING COUNT(DISTINCT media_id) > 1))",
        &[],
    )? {
        if !at(&e, "strong").truthy() {
            weak.insert(str_or_empty(at(&e, "key")));
        }
        known.insert(
            str_or_empty(at(&e, "key")),
            (
                i(at(&e, "id")).unwrap_or(0),
                str_or_empty(at(&e, "name")),
                pstr(at(&e, "type")),
            ),
        );
    }
    let bans: HashSet<String> = db::all(st, "SELECT key FROM kg_bans", &[])?
        .iter()
        .map(|r| str_or_empty(at(r, "key")))
        .collect();
    let reviewed = crate::graph_review::verdicts(st)?;
    for (k, v) in &reviewed {
        if v.keep {
            weak.remove(k);
        } else {
            known.remove(k);
        }
    }
    let mut ctx = Context::new(people, known, bans, crate::stopwords::words("graph"), dbp);
    ctx.weak = weak;
    ctx.reviewed = reviewed;
    Ok(ctx)
}

fn found_in_line(text: &str, ctx: &Context, read: Option<names::Line<'_>>) -> Vec<Found> {
    let ch: Vec<char> = text.chars().collect();
    let mut found: Vec<Found> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let months: Vec<&str> = crate::lines::MONTHS.split('|').collect();
    for m in crate::lines::mentions(text, &ctx.people_names) {
        let g = |k: &str| crate::py::get_or_none(&m, k).clone();
        let kind = pstr(&g("kind"));
        let (a, b) = (
            i(&g("start")).unwrap_or(0) as usize,
            i(&g("end")).unwrap_or(0) as usize,
        );
        if matches!(
            kind.as_str(),
            "number" | "money" | "phone" | "email" | "link" | "time"
        ) {
            taken.push((a, b));
            continue;
        }
        let Some(typ) = kind_type(&kind) else {
            continue;
        };
        let mut name = pstr(&g("text"));
        if typ == "Date" && months.contains(&pycompat::lower(&name).as_str()) && !first_upper(&name)
        {
            continue; // "may", "mar": a word, not a month
        }
        if matches!(typ, "Person" | "Location" | "Event") && is_lower_str(&name) {
            name = pycompat::title(&name);
        }
        found.push(Found {
            a,
            b,
            name,
            typ: typ.into(),
            how: if kind == "family" {
                "family"
            } else {
                "mention"
            },
            uri: None,
            origin: None,
            sure: None,
        });
        taken.push((a, b));
    }
    if !ctx.known.is_empty() {
        // names the graph already knows (looked up a few words at a time)
        let toks = word_spans(&ch);
        let mut busy = spots(ch.len(), &taken);
        let mut k = 0;
        while k < toks.len() {
            let mut hit_n = 0;
            let most = ctx.known_words.min(toks.len() - k);
            for n in (1..=most).rev() {
                let (a, b) = (toks[k].0, toks[k + n - 1].1);
                if busy[a..b].contains(&true) {
                    continue;
                }
                let sub: String = ch[a..b].iter().collect();
                let k = key(&sub);
                if let Some(hit) = ctx.known.get(&k)
                    && sub.chars().count() >= 3
                    && !(ctx.weak.contains(&k) && is_lower_str(&sub))
                    && !ctx.stop.contains(&k)
                    && !(ctx.weak.contains(&k) && read.is_some_and(|r| !r.again(a, b)))
                {
                    found.push(Found {
                        a,
                        b,
                        name: sub,
                        typ: hit.2.clone(),
                        how: "mention",
                        uri: None,
                        origin: None,
                        sure: read.filter(|_| hit.2 == "Other").map(|r| r.of(a, b)),
                    });
                    taken.push((a, b));
                    busy[a..b].fill(true);
                    hit_n = n;
                    break;
                }
            }
            k += if hit_n > 0 { hit_n } else { 1 };
        }
    }
    let mut add = |a: usize, b: usize, name: String, sure: Option<names::Sure>| {
        found.push(Found {
            a,
            b,
            name,
            typ: "Other".into(),
            how: "mention",
            uri: None,
            origin: None,
            sure,
        });
    };
    let picked = capitalised(text, &taken, &ctx.stop);
    let Some(read) = read else {
        for (a, b, name) in picked {
            add(a, b, name, None);
        }
        found.sort_by_key(|f| f.a);
        return found;
    };
    let words = tok_spans(&ch);
    // (a name's own end: "Anna's" is Anna)
    let bare = |a: usize, b: usize| {
        let w: String = ch[a..b].iter().collect();
        let end = ["'s", "’s"].iter().find_map(|x| w.strip_suffix(x));
        let kept = end.unwrap_or(&w).trim_end_matches(['\'', '’', '-']);
        a + kept.chars().count()
    };
    for (a, b, _) in picked {
        let within: Vec<(usize, usize)> = words
            .iter()
            .filter(|w| w.0 < b && a < w.1)
            .map(|w| (w.0.max(a), w.1.min(b)))
            .collect();
        if let Some((a, b)) = read.cut(&within) {
            add(a, b, ch[a..b].iter().collect(), Some(read.of(a, b)));
            taken.push((a, b));
        }
    }
    let shown: Vec<(usize, usize, bool, bool)> = words
        .iter()
        .enumerate()
        .map(|(k, &(a, b))| {
            let b = bare(a, b);
            let joined = k > 0 && {
                let before = words[k - 1].1;
                a == before + 1 && ch[before] == ' '
            };
            let glued = a > 0 && pycompat::is_decimal(ch[a - 1]);
            (a, b, ch[a].is_uppercase() && !glued, joined)
        })
        .collect();
    for (a, b) in read.alone(&shown) {
        if !taken.iter().any(|&(x, y)| a < y && x < b) {
            add(a, b, ch[a..b].iter().collect(), Some(read.of(a, b)));
        }
    }
    found.sort_by_key(|f| f.a);
    found
}

/// Each name whose type only the names model says gets the one it is most, over everywhere the file says it.
fn type_names<'a>(found: impl Iterator<Item = &'a mut Found>) {
    let mut found: Vec<&mut Found> = found.filter(|f| f.sure.is_some()).collect();
    let mut sums: HashMap<String, names::Sure> = HashMap::new();
    for f in &found {
        let sum = sums.entry(key(&f.name)).or_default();
        for (x, y) in sum.iter_mut().zip(f.sure.unwrap_or_default()) {
            *x += y;
        }
    }
    for f in &mut found {
        if let Some(sum) = sums.get(&key(&f.name)) {
            f.typ = names::kind(sum).into();
        }
    }
}

// --------------------------------------------------------------------------- a recording's metadata

struct Meta {
    name: String,
    typ: &'static str,
    value: Option<String>,
    how: String,
    quote: String,
}

impl Meta {
    fn to_py(&self) -> Py {
        let mut d = Dict::new();
        set(&mut d, "name", s(self.name.clone()));
        set(&mut d, "type", s(self.typ));
        if let Some(v) = &self.value {
            set(&mut d, "value", s(v.clone()));
        }
        set(&mut d, "how", s(self.how.clone()));
        set(&mut d, "quote", s(self.quote.clone()));
        Py::Dict(d)
    }
}

fn place_field(text: &str) -> bool {
    pycompat::re!(
        r"place|location|venue|city|country|where|town|village|address|area|region",
        pycompat::re::IGNORECASE
    )
    .search(text)
    .is_some()
}

/// `_metadata(store, media_id, m)`: names in the recording's metadata.
fn metadata(st: &Store, media_id: i64, m: &Dict) -> Result<Vec<Meta>> {
    let mut out: Vec<Meta> = Vec::new();
    let dated = at(m, "dated");
    if dated.truthy() {
        let d = iso(local_date(crate::py::number(dated).unwrap_or(0.0))?);
        out.push(Meta {
            name: date_name(&d),
            typ: "Date",
            value: Some(d.clone()),
            how: "recorded on".into(),
            quote: format!("Recorded {d}"),
        });
    }
    let desc = at(m, "descriptive");
    let text = if desc.truthy() {
        pstr(desc)
    } else {
        "{}".into()
    };
    let d = pycompat::json_loads(&text).unwrap_or(Py::Dict(Dict::new()));
    let field = |k: &str| -> Vec<Py> {
        match crate::py::get_or_none(&d, k) {
            Py::List(v) => v.clone(),
            _ => Vec::new(),
        }
    };
    for p in field("people") {
        let name = crate::py::get_or_none(&p, "name");
        if matches!(p, Py::Dict(_)) && name.truthy() {
            let role = crate::py::get_or_none(&p, "role");
            let how = match role.str_value() {
                Some(r @ ("creator" | "contributor")) => r.to_string(),
                _ => "about".into(),
            };
            let shown = if role.truthy() {
                pstr(role)
            } else {
                "person".into()
            };
            out.push(Meta {
                name: pstr(name),
                typ: "Person",
                value: None,
                how,
                quote: format!("{}: {}", pycompat::capitalize(&shown), pstr(name)),
            });
        }
    }
    for sub in field("subjects") {
        if let Py::Str(t) = &sub {
            let t = pycompat::strip(t);
            if !t.is_empty() {
                out.push(Meta {
                    name: t.into(),
                    typ: "Concept",
                    value: None,
                    how: "about".into(),
                    quote: format!("Subject: {t}"),
                });
            }
        }
    }
    for x in field("dcterms") {
        let term = crate::py::get_or_none(&x, "term").clone();
        let v = crate::py::get_or_none(&x, "value");
        let value = pycompat::strip(&if v.truthy() { pstr(v) } else { String::new() }).to_string();
        if value.is_empty() {
            continue;
        }
        match term.str_value() {
            Some(t @ ("spatial" | "coverage")) => out.push(Meta {
                name: value.clone(),
                typ: "Location",
                value: None,
                how: "recorded at".into(),
                quote: format!("dcterms:{t}: {value}"),
            }),
            Some("subject") => out.push(Meta {
                name: value.clone(),
                typ: "Concept",
                value: None,
                how: "about".into(),
                quote: format!("dcterms:subject: {value}"),
            }),
            Some(t @ ("created" | "date")) => {
                if let Some(d) = resolve_date(&value, None)? {
                    out.push(Meta {
                        name: date_name(&d),
                        typ: "Date",
                        value: Some(d),
                        how: "recorded on".into(),
                        quote: format!("dcterms:{t}: {value}"),
                    });
                }
            }
            _ => {}
        }
    }
    for f in db::all(
        st,
        "SELECT f.name, f.label, f.type, v.value FROM field_values v JOIN fields f ON \
         f.id = v.field_id WHERE v.media_id = ?",
        &[int(media_id)],
    )? {
        let raw = at(&f, "value").clone();
        let val = match &raw {
            Py::Str(t) => pycompat::json_loads(t).unwrap_or(raw.clone()),
            other => other.clone(),
        };
        let label = if at(&f, "label").truthy() {
            pstr(at(&f, "label"))
        } else {
            pstr(at(&f, "name"))
        };
        let vals = match val {
            Py::List(v) => v,
            other => vec![other],
        };
        let ftype = pstr(at(&f, "type"));
        for v in vals {
            // (None, "", True, False): 0 and 1 compare equal to False and True, so they go too
            if matches!(v, Py::None | Py::Bool(_))
                || v.str_value() == Some("")
                || v == Py::Bool(true)
                || v == Py::Bool(false)
            {
                continue;
            }
            let v = pycompat::strip(&pstr(&v)).to_string();
            match ftype.as_str() {
                "person" => out.push(Meta {
                    name: v.clone(),
                    typ: "Person",
                    value: None,
                    how: "about".into(),
                    quote: format!("{label}: {v}"),
                }),
                "date" => {
                    let head: String = v.chars().take(10).collect();
                    if let Some(d) = resolve_date(&head, None)? {
                        out.push(Meta {
                            name: date_name(&d),
                            typ: "Date",
                            value: Some(d),
                            how: "dated".into(),
                            quote: format!("{label}: {v}"),
                        });
                    }
                }
                "tags" => out.push(Meta {
                    name: v.clone(),
                    typ: "Concept",
                    value: None,
                    how: "about".into(),
                    quote: format!("{label}: {v}"),
                }),
                "text" | "choice" if place_field(&format!("{} {label}", pstr(at(&f, "name")))) => {
                    out.push(Meta {
                        name: v.clone(),
                        typ: "Location",
                        value: None,
                        how: "recorded at".into(),
                        quote: format!("{label}: {v}"),
                    })
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

fn digest(segs: &[Dict], meta: &Py) -> String {
    let mut h = Sha1::new();
    for sg in segs {
        let speaker = at(sg, "speaker");
        let sp = if speaker.truthy() {
            pstr(speaker)
        } else {
            String::new()
        };
        h.update(format!("{}|{sp}|{}\n", pstr(at(sg, "idx")), pstr(at(sg, "text"))).as_bytes());
    }
    let text = pycompat::json_dumps_opts(
        meta,
        &pycompat::JsonOpts {
            sort_keys: true,
            ..pycompat::JsonOpts::default()
        },
    )
    .unwrap_or_default();
    h.update(text.as_bytes());
    h.finalize()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>()[..20]
        .to_string()
}

// --------------------------------------------------------------------------- names to entities

pub(crate) struct Resolver<'a> {
    st: &'a Store,
    ctx: &'a Context,
    cache: HashMap<(String, String, String), i64>,
    created: Vec<i64>,
}

impl<'a> Resolver<'a> {
    /// `_Resolver(store, ctx)`.
    pub(crate) fn new(st: &'a Store, ctx: &'a Context) -> Resolver<'a> {
        Resolver {
            st,
            ctx,
            cache: HashMap::new(),
            created: Vec::new(),
        }
    }

    /// The type to look a found name up by. What the model says it is never makes a second thing of a name the graph
    /// has a type for already: that one is meant.
    fn type_for<'f>(&self, f: &'f Found) -> Result<&'f str> {
        if f.sure.is_none() || f.typ == "Other" {
            return Ok(&f.typ);
        }
        let known = db::one(
            self.st,
            "SELECT 1 FROM kg_entities WHERE key = ? AND type NOT IN ('Other', 'Concept', 'Date', ?) LIMIT 1",
            &[
                s(key(f.name.trim_matches(|c| " '\"’,.;:-".contains(c)))),
                s(f.typ.clone()),
            ],
        )?;
        Ok(if known.is_some() { "Other" } else { &f.typ })
    }

    pub(crate) fn entity(
        &mut self,
        name: &str,
        typ: &str,
        value: Option<&str>,
        uri: Option<&Py>,
        origin: &str,
        media_id: Option<i64>,
    ) -> Result<Option<i64>> {
        let st = self.st;
        let name = pycompat::re!(r"\s+").sub_with(name, 0, |_| " ".into());
        let name = name.trim_matches(|c| " '\"’,.;:-".contains(c)).to_string();
        let k = if typ == "Date" {
            match value.filter(|v| !v.is_empty()) {
                Some(v) => format!("date {v}"),
                None => format!(
                    "date {}{}",
                    key(&name),
                    media_id
                        .filter(|m| *m != 0)
                        .map_or(String::new(), |m| format!(" @{m}"))
                ),
            }
        } else {
            key(&name)
        };
        let verdict = self.ctx.reviewed.get(&k);
        if verdict.is_some_and(|v| !v.keep) && typ != "Date" {
            return Ok(None); // the review said it isn't a name
        }
        let reviewed_type = verdict.and_then(|v| v.typ.clone());
        let typ = match &reviewed_type {
            Some(rt) if typ != "Date" && typ != "Person" => rt.as_str(),
            _ => typ,
        };
        if k.is_empty()
            || self.ctx.bans.contains(&k)
            || (typ != "Date"
                && (k.chars().count() < 2
                    || self.ctx.stop.contains(&k)
                    || pycompat::str_is_digit(&k)))
        {
            return Ok(None);
        }
        let uri_s = uri.filter(|u| u.truthy()).map(pstr).unwrap_or_default();
        let ck = (
            k.clone(),
            if typ == "Date" {
                "Date".to_string()
            } else {
                String::new()
            },
            uri_s.clone(),
        );
        if let Some(e) = self.cache.get(&ck) {
            return Ok(Some(*e));
        }
        let mut eid: Option<i64> = None;
        if typ == "Person"
            && let Some((vid, vname)) = self.ctx.people.get(&k).cloned()
        {
            let row = db::one(
                st,
                "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
                &[int(vid)],
            )?;
            eid = match row.and_then(|r| i(at(&r, "id"))) {
                Some(e) => Some(e),
                None => {
                    let e = self.new_entity(
                        &vname,
                        "Person",
                        &key(&vname),
                        None,
                        None,
                        origin,
                        Some(vid),
                    )?;
                    if key(&vname) != k {
                        self.alias(e, &name, "said")?;
                    }
                    Some(e)
                }
            };
        }
        if eid.is_none() && !uri_s.is_empty() {
            eid = db::one(
                st,
                "SELECT id FROM kg_entities WHERE uri = ? ORDER BY id LIMIT 1",
                &[s(uri_s.clone())],
            )?
            .and_then(|r| i(at(&r, "id")));
        }
        if eid.is_none() {
            let rows = db::all(
                st,
                "SELECT id, type, voice_id FROM kg_entities WHERE key = ? UNION \
                 SELECT e.id, e.type, e.voice_id FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id \
                 WHERE a.key = ?",
                &[s(k.clone()), s(k.clone())],
            )?;
            let rows: Vec<&Dict> = rows
                .iter()
                .filter(|r| (pstr(at(r, "type")) == "Date") == (typ == "Date"))
                .collect();
            let loose_t = |t: &str| t == "Other" || t == "Concept";
            let same: Vec<&&Dict> = rows.iter().filter(|r| pstr(at(r, "type")) == typ).collect();
            let loose: Vec<&&Dict> = rows
                .iter()
                .filter(|r| loose_t(&pstr(at(r, "type"))) || loose_t(typ))
                .collect();
            let pick = if !same.is_empty() { same } else { loose };
            if let Some(best) = pick.iter().min_by_key(|r| {
                (
                    matches!(at(r, "voice_id"), Py::None),
                    i(at(r, "id")).unwrap_or(0),
                )
            }) {
                let e = i(at(best, "id")).unwrap_or(0);
                eid = Some(e);
                if !loose_t(typ) {
                    // a name first seen untyped gets its type
                    db::exec(
                        st,
                        "UPDATE kg_entities SET type = ?, updated = ? WHERE id = ? AND type IN ('Other', 'Concept') \
                         AND kept = 0",
                        &[s(typ), Py::Float(now()), int(e)],
                    )?;
                }
            }
        }
        let eid = match eid {
            Some(e) => e,
            None => {
                let shown = match value.filter(|v| typ == "Date" && !v.is_empty()) {
                    Some(v) => date_name(v),
                    None => name.clone(),
                };
                let e = self.new_entity(
                    &shown,
                    typ,
                    &k,
                    value,
                    (!uri_s.is_empty()).then_some(uri_s.as_str()),
                    origin,
                    None,
                )?;
                if typ == "Date"
                    && value.is_some_and(|v| !v.is_empty())
                    && key(&name) != key(&shown)
                {
                    self.alias(e, &name, "said")?;
                }
                e
            }
        };
        self.cache.insert(ck, eid);
        Ok(Some(eid))
    }

    #[expect(clippy::too_many_arguments, reason = "the original's _new(...)")]
    pub(crate) fn new_entity(
        &mut self,
        name: &str,
        typ: &str,
        k: &str,
        value: Option<&str>,
        uri: Option<&str>,
        origin: &str,
        voice_id: Option<i64>,
    ) -> Result<i64> {
        let t = now();
        let cur = db::exec(
            self.st,
            "INSERT INTO kg_entities(name, type, key, value, uri, voice_id, origin, created, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                s(name),
                s(typ),
                s(k),
                value.map_or(Py::None, s),
                uri.map_or(Py::None, s),
                voice_id.map_or(Py::None, int),
                s(origin),
                Py::Float(t),
                Py::Float(t),
            ],
        )?;
        self.created.push(cur.lastrowid);
        Ok(cur.lastrowid)
    }

    pub(crate) fn alias(&self, eid: i64, alias: &str, origin: &str) -> Result<()> {
        let k = key(alias);
        if !k.is_empty() {
            db::exec(
                self.st,
                "INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
                &[int(eid), s(alias), s(k), s(origin)],
            )?;
        }
        Ok(())
    }
}

/// The most pieces of a resource's text read for names.
pub const RESOURCE_PIECES: i64 = 4000;
/// A longer text is read in pieces of this many characters.
const PIECE: usize = 8000;
/// The most characters read for names in one file, about 1,500 pages: a saved page or an export can hold far more, and
/// everything else waits for it.
const NAMES_CHARS: usize = 4_000_000;

/// The names a document, an email or a web page says (ADR-121): its text read as a recording's lines are (the names
/// the graph knows, your named voices, capitalised names; dates left out: a document has no clock to pin them to),
/// each kept in `kg_resource_evidence` with the piece of text and where in it. Done again from scratch each time:
/// how many names it found, and how many of them are people.
pub fn build_resource(st: &Store, resource_id: i64, ctx: &Context) -> Result<(i64, i64)> {
    ensure(st)?;
    let pieces = db::all(
        st,
        "SELECT id, page, t0, text FROM resource_text WHERE resource_id = ? AND kind IN \
         ('page', 'body', 'subject', 'cell', 'ocr') ORDER BY COALESCE(page, 0), id LIMIT ?",
        &[int(resource_id), int(RESOURCE_PIECES)],
    )?;
    // (read before anything is written: a long text would keep everybody else from writing meanwhile)
    // (each text with the row it's in and where in that row it starts, in characters)
    let mut texts: Vec<String> = Vec::new();
    let mut of: Vec<(usize, usize)> = Vec::new();
    let mut left = NAMES_CHARS;
    'rows: for (k, p) in pieces.iter().enumerate() {
        let mut from = 0;
        for part in crate::text::pieces(&str_or_empty(at(p, "text")), PIECE) {
            let n = part.chars().count();
            if n > left {
                crate::logs::info(&format!(
                    "names: file {resource_id} is very long, so only its first {NAMES_CHARS} characters are read for names"
                ));
                break 'rows;
            }
            texts.push(part.to_string());
            of.push((k, from));
            from += n;
            left -= n;
        }
    }
    let read = names::read(&texts);
    let mut lines: Vec<Vec<Found>> = texts
        .iter()
        .enumerate()
        .map(|(k, text)| found_in_line(text, ctx, read.as_ref().map(|r| r.line(k))))
        .collect();
    type_names(lines.iter_mut().flatten());
    db::exec(
        st,
        "DELETE FROM kg_resource_evidence WHERE resource_id = ? AND origin = 'rules'",
        &[int(resource_id)],
    )?;
    let mut res = Resolver::new(st, ctx);
    let mut keys: HashMap<i64, (String, String)> = HashMap::new();
    let mut rows: Vec<Vec<Py>> = Vec::new();
    let mut people = 0;
    let t = now();
    for (&(k, from), found) in of.iter().zip(&lines) {
        let p = &pieces[k];
        for f in found {
            if f.typ == "Date" {
                continue;
            }
            let typ = res.type_for(f)?;
            let Some(eid) = res.entity(&f.name, typ, None, f.uri.as_ref(), "rules", None)? else {
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(v) = keys.entry(eid) {
                let row = db::one(
                    st,
                    "SELECT key, type FROM kg_entities WHERE id = ?",
                    &[int(eid)],
                )?;
                let Some(row) = row else { continue };
                v.insert((str_or_empty(at(&row, "key")), pstr(at(&row, "type"))));
            }
            let Some((k, typ)) = keys.get(&eid) else {
                continue;
            };
            people += i64::from(typ == "Person");
            rows.push(vec![
                int(resource_id),
                at(p, "id").clone(),
                s(k.clone()),
                s(typ.clone()),
                Py::None,
                int((from + f.a) as i64),
                int((from + f.b) as i64),
                at(p, "t0").clone(),
                at(p, "page").clone(),
                s(f.name.clone()),
                s("rules"),
                s(f.how),
                Py::Float(t),
            ]);
        }
    }
    db::many(
        st,
        "INSERT INTO kg_resource_evidence(resource_id, text_id, entity_key, entity_type, relation, a, b, t0, page, \
         quote, origin, how, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &rows,
    )?;
    db::commit(st)?;
    Ok((rows.len() as i64, people))
}

/// `_tidy(store, entity_ids)`: entities left with nothing that says them (and none of yours) go,
/// with their relations; relations from rules left without evidence go.
pub fn tidy(st: &Store, entity_ids: &HashSet<i64>) -> Result<i64> {
    let mut ids: Vec<i64> = entity_ids.iter().copied().collect();
    ids.sort_unstable();
    let mut gone = 0;
    // names documents, mail and pages say are kept too (ADR-121; by key: the documents' table outlives the graph's)
    let in_documents = if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'kg_resource_evidence'",
        &[],
    )?
    .is_some()
    {
        " AND NOT EXISTS (SELECT 1 FROM kg_resource_evidence x WHERE x.entity_key = e.key)"
    } else {
        ""
    };
    for part in ids.chunks(500) {
        let rows = db::all(
            st,
            &format!(
                "SELECT e.id FROM kg_entities e WHERE e.id IN ({}) AND e.kept = 0 AND e.voice_id IS NULL AND \
                 COALESCE(e.notes, '') = '' AND NOT EXISTS (SELECT 1 FROM kg_evidence v WHERE v.entity_id = e.id){}",
                crate::graph::qs(part.len()),
                in_documents
            ),
            &db::ints(part),
        )?;
        if !rows.is_empty() {
            let dead: Vec<Py> = rows.iter().map(|r| at(r, "id").clone()).collect();
            db::exec(
                st,
                &format!(
                    "DELETE FROM kg_entities WHERE id IN ({})",
                    crate::graph::qs(dead.len())
                ),
                &dead,
            )?;
            gone += dead.len() as i64;
        }
    }
    db::exec(
        st,
        "DELETE FROM kg_relations WHERE origin IN ('rules', 'llm') AND NOT EXISTS \
         (SELECT 1 FROM kg_evidence v WHERE v.relation_id = kg_relations.id)",
        &[],
    )?;
    Ok(gone)
}

/// `_spot_lines(dbp, segs)`: Spotlight over the lines in pieces of about 3000 characters:
/// (line, offset) -> the spot.
fn spot_lines(cfg: &Settings, segs: &[Dict]) -> Result<IndexMap<(i64, usize), Dict>> {
    let mut out: IndexMap<(i64, usize), Dict> = IndexMap::new();
    let mut send = |lines: &[&Dict]| -> Result<()> {
        let mut starts: Vec<(usize, i64, usize)> = Vec::new();
        let mut text: Vec<String> = Vec::new();
        let mut at_ = 0;
        for sg in lines {
            let t = str_or_empty(at(sg, "text"));
            let n = t.chars().count();
            starts.push((at_, i(at(sg, "idx")).unwrap_or(0), n));
            text.push(t);
            at_ += n + 1;
        }
        let spots = crate::dbpedia::with(cfg, |d| d.spot(&text.join("\n")))?.unwrap_or_default();
        for sp in spots {
            let off = i(at(&sp, "offset")).unwrap_or(0).max(0) as usize;
            let surface = str_or_empty(at(&sp, "surface")).chars().count();
            for &(a0, idx, n) in &starts {
                if a0 <= off && off < a0 + n + 1 {
                    if off - a0 + surface <= n {
                        out.insert((idx, off - a0), sp.clone());
                    }
                    break;
                }
            }
        }
        Ok(())
    };
    let mut piece: Vec<&Dict> = Vec::new();
    let mut size = 0;
    for sg in segs {
        let n = str_or_empty(at(sg, "text")).chars().count();
        if !piece.is_empty() && size + n > 3000 {
            send(&piece)?;
            piece.clear();
            size = 0;
        }
        piece.push(sg);
        size += n + 1;
    }
    if !piece.is_empty() {
        send(&piece)?;
    }
    Ok(out)
}

fn is_link_down(e: &PyError) -> bool {
    e.kind == "LinkDown"
}

/// `build_file(store, media_id, ctx, force)`: one recording's graph from words and rules (and
/// DBpedia, and its metadata): what rules found there before is replaced; what AI found and your
/// edits stay.
pub fn build_file(st: &Arc<Store>, media_id: i64, ctx: &mut Context, force: bool) -> Result<Py> {
    let Some(m) = db::one(
        st,
        "SELECT m.id, m.name, m.title, m.dated, m.descriptive, r.language FROM media m LEFT JOIN \
         results r ON r.media_id = m.id WHERE m.id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    let segs = db::all(
        st,
        "SELECT idx, t0, t1, speaker, text FROM segments WHERE media_id = ? ORDER BY idx",
        &[int(media_id)],
    )?;
    let meta = metadata(st, media_id, &m)?;
    let mut people: Vec<&String> = ctx.people.keys().collect();
    people.sort();
    let rules_dg = digest(
        &segs,
        &dict([
            ("meta", Py::List(meta.iter().map(Meta::to_py).collect())),
            (
                "people",
                Py::List(people.iter().map(|p| s((*p).clone())).collect()),
            ),
            ("bans", int(ctx.bans.len() as i64)),
        ]),
    );
    let mut dg = if names::on() {
        format!("{rules_dg} {}", names::READING)
    } else {
        rules_dg.clone()
    };
    let have = db::one(
        st,
        "SELECT digest, dirty FROM kg_files WHERE media_id = ?",
        &[int(media_id)],
    )?;
    if have
        .as_ref()
        .is_some_and(|h| at(h, "digest").str_value() == Some(dg.as_str()))
        && !force
    {
        db::exec(
            st,
            "UPDATE kg_files SET dirty = 0 WHERE media_id = ?",
            &[int(media_id)],
        )?;
        db::commit(st)?;
        return Ok(dict([
            ("media_id", int(media_id)),
            ("skipped", Py::Bool(true)),
        ]));
    }
    let before: HashSet<i64> = db::all(
        st,
        "SELECT DISTINCT entity_id FROM kg_evidence WHERE media_id = ? AND entity_id IS NOT NULL",
        &[int(media_id)],
    )?
    .iter()
    .filter_map(|r| i(at(r, "entity_id")))
    .collect();
    let read = names::read(
        &segs
            .iter()
            .map(|sg| str_or_empty(at(sg, "text")))
            .collect::<Vec<_>>(),
    );
    if read.is_none() {
        dg = rules_dg; // (read again when the model can be)
    }
    let mut found: Vec<(usize, Found)> = Vec::new(); // (the line's position in segs, what it names)
    for (k, sg) in segs.iter().enumerate() {
        let said = str_or_empty(at(sg, "text"));
        let note = said.trim();
        if note.len() > 1 && note.starts_with('*') && note.ends_with('*') {
            continue; // *Gunshot*: the model's own note about a sound, nobody said it
        }
        for f in found_in_line(&said, ctx, read.as_ref().map(|r| r.line(k))) {
            found.push((k, f));
        }
    }
    type_names(found.iter_mut().map(|(_, f)| f));
    let by_idx: HashMap<i64, usize> = segs
        .iter()
        .enumerate()
        .map(|(k, sg)| (i(at(sg, "idx")).unwrap_or(0), k))
        .collect();
    let mode = ctx.mode();
    if mode == "text" && !ctx.link_down && !segs.is_empty() {
        let spots = match &ctx.dbp {
            Some(cfg) => match spot_lines(cfg, &segs) {
                Ok(x) => x,
                Err(e) if is_link_down(&e) => {
                    ctx.link_down = true;
                    IndexMap::new()
                }
                Err(e) => return Err(e),
            },
            None => IndexMap::new(),
        };
        let seen: Vec<(i64, usize, usize)> = found
            .iter()
            .map(|(k, f)| (i(at(&segs[*k], "idx")).unwrap_or(0), f.a, f.b))
            .collect();
        for ((idx, a), sp) in spots {
            let Some(&k) = by_idx.get(&idx) else { continue };
            let surface = str_or_empty(at(&sp, "surface"));
            let b = a + surface.chars().count();
            let sp_type = at(&sp, "type").clone();
            if seen.iter().any(|&(x, p, q)| x == idx && a < q && p < b) {
                // a name the rules found too: the link and type
                for (k2, f) in found.iter_mut() {
                    if *k2 == k && f.a < b && a < f.b {
                        if f.uri.is_none() {
                            f.uri = Some(at(&sp, "uri").clone());
                        }
                        if f.typ == "Other" && sp_type.truthy() {
                            f.typ = pstr(&sp_type);
                        }
                    }
                }
                continue;
            }
            if !first_upper(&surface) || ctx.stop.contains(&key(&surface)) {
                // a common word ("budget"; Roman Urdu "zara", "dete", "jao" that Spotlight takes for places): not a
                // name. Names are written with a capital; the ones in lower case the rules know are found above.
                continue;
            }
            found.push((
                k,
                Found {
                    a,
                    b,
                    name: surface,
                    typ: if sp_type.truthy() {
                        pstr(&sp_type)
                    } else {
                        "Concept".into()
                    },
                    how: "mention",
                    uri: Some(at(&sp, "uri").clone()),
                    origin: Some("dbpedia"),
                    sure: None,
                },
            ));
        }
    }
    db::exec(
        st,
        "DELETE FROM kg_evidence WHERE media_id = ? AND origin IN ('rules', 'dbpedia', 'metadata')",
        &[int(media_id)],
    )?;
    let t = now();
    let mut rows: Vec<Vec<Py>> = Vec::new();
    let mut per_line: IndexMap<i64, Vec<i64>> = IndexMap::new();
    let dated = crate::py::number(at(&m, "dated")).filter(|x| *x != 0.0);
    let mut res = Resolver {
        st,
        ctx: &*ctx,
        cache: HashMap::new(),
        created: Vec::new(),
    };
    for (k, f) in &found {
        let sg = &segs[*k];
        let value = if f.typ == "Date" {
            resolve_date(&f.name, dated)?
        } else {
            None
        };
        if f.typ == "Date"
            && value.is_none()
            && !pycompat::re!(r"\d|tareekh", pycompat::re::IGNORECASE).is_match(&f.name)
        {
            continue; // "agle hafte", "kal": a when that can't be pinned down isn't a date to link
        }
        let origin = f.origin.unwrap_or("rules");
        let typ = res.type_for(f)?;
        let Some(eid) = res.entity(
            &f.name,
            typ,
            value.as_deref(),
            f.uri.as_ref(),
            origin,
            Some(media_id),
        )?
        else {
            continue;
        };
        let text = str_or_empty(at(sg, "text"));
        let (t0, t1) = (at(sg, "t0"), at(sg, "t1"));
        let tt = match (crate::py::number(t0), crate::py::number(t1)) {
            (Some(a0), Some(a1))
                if !matches!(t0, Py::None) && !matches!(t1, Py::None) && !text.is_empty() =>
            {
                let n = text.chars().count().max(1) as f64;
                Py::Float(pycompat::round_float(a0 + (a1 - a0) * f.a as f64 / n, 3))
            }
            _ => t0.clone(),
        };
        let idx = i(at(sg, "idx")).unwrap_or(0);
        rows.push(vec![
            int(media_id),
            int(eid),
            Py::None,
            int(idx),
            int(f.a as i64),
            int(f.b as i64),
            tt,
            s(f.name.clone()),
            at(sg, "speaker").clone(),
            s(origin),
            s(f.how),
            Py::Float(t),
        ]);
        let line = per_line.entry(idx).or_default();
        if !line.contains(&eid) {
            line.push(eid);
        }
    }
    for x in &meta {
        if let Some(eid) = res.entity(
            &x.name,
            x.typ,
            x.value.as_deref(),
            None,
            "metadata",
            Some(media_id),
        )? {
            rows.push(vec![
                int(media_id),
                int(eid),
                Py::None,
                int(-1),
                Py::None,
                Py::None,
                Py::None,
                s(x.quote.clone()),
                Py::None,
                s("metadata"),
                s(x.how.clone()),
                Py::Float(t),
            ]);
        }
    }
    let created = res.created.len();
    db::many(
        st,
        "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &rows,
    )?;
    // things named together in a line: "mentioned with"
    let mut rel_rows: Vec<Vec<Py>> = Vec::new();
    for (idx, ents) in &per_line {
        let ents: Vec<i64> = ents.iter().take(6).copied().collect();
        let sg = &segs[by_idx[idx]];
        let quote: String = str_or_empty(at(sg, "text")).chars().take(280).collect();
        for x in 0..ents.len() {
            for y in x + 1..ents.len() {
                let rid = relation(st, ents[x], ents[y], "mentioned with", "rules", None, true)?;
                rel_rows.push(vec![
                    int(media_id),
                    Py::None,
                    int(rid),
                    int(*idx),
                    Py::None,
                    Py::None,
                    at(sg, "t0").clone(),
                    s(quote.clone()),
                    at(sg, "speaker").clone(),
                    s("rules"),
                    s("together"),
                    Py::Float(t),
                ]);
            }
        }
    }
    db::many(
        st,
        "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &rel_rows,
    )?;
    let gone = tidy(st, &before)?;
    let ents: HashSet<i64> = rows.iter().filter_map(|r| i(&r[1])).collect();
    db::exec(
        st,
        "INSERT INTO kg_files(media_id, digest, built, entities, relations, dirty, error) VALUES (?, ?, ?, ?, ?, 0, NULL) \
         ON CONFLICT(media_id) DO UPDATE SET digest = excluded.digest, built = excluded.built, entities = excluded.entities, \
         relations = excluded.relations, dirty = 0, error = NULL, tries = NULL, error_at = NULL",
        &[
            int(media_id),
            s(dg),
            Py::Float(t),
            int(ents.len() as i64),
            int(rel_rows.len() as i64),
        ],
    )?;
    db::commit(st)?;
    let mut linked = 0;
    if matches!(mode.as_str(), "names" | "text") && !ctx.link_down {
        let ids: Vec<i64> = rows.iter().filter_map(|r| i(&r[1])).collect();
        linked = link_pending(st, ctx, Some(&ids), 200)?;
    }
    Ok(dict([
        ("media_id", int(media_id)),
        ("entities", int(ents.len() as i64)),
        ("relations", int(rel_rows.len() as i64)),
        ("removed", int(gone)),
        ("linked", int(linked)),
        ("new", int(created as i64)),
    ]))
}

/// `link_pending(store, dbp, entity_ids, ctx, limit)`: entities not yet tried against DBpedia,
/// linked when one resource is called exactly that and its type fits (a first name of a person
/// isn't: it's someone you know). Asked first, written after.
pub fn link_pending(
    st: &Store,
    ctx: &mut Context,
    entity_ids: Option<&[i64]>,
    limit: i64,
) -> Result<i64> {
    let Some(cfg) = ctx.dbp.clone() else {
        return Ok(0);
    };
    if ctx.mode() == "off" {
        return Ok(0);
    }
    let mut wh =
        "link_state IS NULL AND uri IS NULL AND voice_id IS NULL AND kept = 0 AND type != 'Date'"
            .to_string();
    let mut args: Vec<Py> = Vec::new();
    if let Some(ids) = entity_ids {
        let mut ids: Vec<i64> = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(0);
        }
        wh.push_str(" AND id IN (SELECT value FROM json_each(?))");
        args.push(s(db::ids_json(&ids)));
    }
    args.push(int(limit));
    let rows = db::all(
        st,
        &format!("SELECT id, name, type FROM kg_entities WHERE {wh} LIMIT ?"),
        &args,
    )?;
    let mut answers: Vec<(Dict, Option<Dict>, &str)> = Vec::new();
    for e in rows {
        let (name, typ) = (str_or_empty(at(&e, "name")), pstr(at(&e, "type")));
        if typ == "Person" && pycompat::split_words(&name).len() < 2 {
            answers.push((e, None, "personal"));
            continue;
        }
        let hint = (LINKABLE.contains(&typ.as_str()) || typ == "Person").then_some(typ.as_str());
        match crate::dbpedia::with(&cfg, |d| d.best(&name, hint)) {
            Ok(best) => {
                let best = best.flatten();
                let state = if best.is_some() { "linked" } else { "unlinked" };
                answers.push((e, best, state));
            }
            Err(err) if is_link_down(&err) => {
                ctx.link_down = true;
                break;
            }
            Err(err) => return Err(err),
        }
    }
    let mut linked = 0;
    let mut same: Vec<(i64, i64)> = Vec::new();
    for (e, best, state) in answers {
        let id = i(at(&e, "id")).unwrap_or(0);
        if db::one(
            st,
            "SELECT 1 FROM kg_entities WHERE id = ? AND link_state IS NULL",
            &[int(id)],
        )?
        .is_none()
        {
            continue; // changed meanwhile (merged, removed, linked by hand)
        }
        let Some(best) = best else {
            db::exec(
                st,
                "UPDATE kg_entities SET link_state = ? WHERE id = ?",
                &[s(state), int(id)],
            )?;
            continue;
        };
        let uri = at(&best, "uri").clone();
        let other = db::one(
            st,
            "SELECT id FROM kg_entities WHERE uri = ? AND id != ? ORDER BY id LIMIT 1",
            &[uri.clone(), int(id)],
        )?;
        let et = pstr(at(&e, "type"));
        let bt = at(&best, "type");
        let typ = if (et == "Other" || et == "Concept") && bt.truthy() {
            bt.clone()
        } else {
            s(et)
        };
        let classes: Vec<Py> = match at(&best, "classes") {
            Py::List(v) => v.clone(),
            _ => Vec::new(),
        };
        let comment = at(&best, "comment");
        db::exec(
            st,
            "UPDATE kg_entities SET uri = ?, uri_types = ?, type = ?, link_state = 'linked', \
             link_score = ?, description = COALESCE(description, ?), updated = ? WHERE id = ?",
            &[
                uri,
                s(crate::py::join(",", &classes)?),
                typ,
                Py::Float(1.0),
                if comment.truthy() {
                    comment.clone()
                } else {
                    Py::None
                },
                Py::Float(now()),
                int(id),
            ],
        )?;
        linked += 1;
        if let Some(o) = other.and_then(|r| i(at(&r, "id"))) {
            same.push((o, id));
        }
    }
    db::commit(st)?;
    for (keep, gone) in same {
        // the same resource under another name: one entity
        if db::one(st, "SELECT 1 FROM kg_entities WHERE id = ?", &[int(gone)])?.is_some() {
            merge(st, keep, &[gone], "same DBpedia resource")?;
        }
    }
    Ok(linked)
}

/// `stale(store, limit)`: recordings with a transcript whose graph is missing or out of date, and
/// ones whose read failed once their wait is over.
pub fn stale(st: &Store, limit: i64) -> Result<Vec<i64>> {
    ensure(st)?;
    let [w1, w2, w3] = RETRY_READS;
    Ok(db::all(
        st,
        &format!(
            "SELECT m.id FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id \
             WHERE r.kind IN ('ok', 'english') AND m.id NOT IN {} AND (k.media_id IS NULL OR k.dirty = 1 OR (k.error IS NOT NULL AND \
             COALESCE(k.tries, 1) <= ? AND COALESCE(k.error_at, 0) < ? - CASE COALESCE(k.tries, 1) WHEN 1 THEN ? \
             WHEN 2 THEN ? ELSE ? END)) AND \
             EXISTS (SELECT 1 FROM segments s WHERE s.media_id = m.id) ORDER BY k.error IS NOT NULL, m.id LIMIT ?",
            fusion_catalogue::MUSIC
        ),
        &[
            int(RETRY_READS.len() as i64),
            Py::Float(now()),
            Py::Float(w1),
            Py::Float(w2),
            Py::Float(w3),
            int(limit),
        ],
    )?
    .iter()
    .filter_map(|r| i(at(r, "id")))
    .collect())
}

/// Once the names model is here, the recordings read without it (by an older Fusion, or while it couldn't be
/// downloaded) are read again with it: what the rules alone took for names goes, what the person kept stays.
fn read_again(st: &Store) -> Result<()> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if !names::here() || ASKED.swap(true, Ordering::Relaxed) {
        return Ok(());
    }
    db::exec(
        st,
        "UPDATE kg_files SET dirty = 1 WHERE dirty = 0 AND digest NOT LIKE ?",
        &[s(format!("% {}", names::READING))],
    )?;
    db::commit(st)
}

/// `_people_changed(store)`: voices named (or renamed) since the last build: the recordings that
/// say those names are built again.
fn people_changed(st: &Store) -> Result<()> {
    let mut names: Vec<String> = db::all(
        st,
        &format!(
            "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0{}",
            fusion_catalogue::people::told_apart(st)?
        ),
        &[],
    )?
    .iter()
    .map(|r| str_or_empty(at(r, "name")))
    .collect();
    names.sort();
    let sig: String = Sha1::digest(names.join("\n").as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>()[..16]
        .to_string();
    let row = db::one(st, "SELECT value FROM kg_meta WHERE key = 'people'", &[])?;
    if row
        .as_ref()
        .is_some_and(|r| at(r, "value").str_value() == Some(sig.as_str()))
    {
        return Ok(());
    }
    if row.is_some() {
        let old_row = db::one(
            st,
            "SELECT value FROM kg_meta WHERE key = 'people_names'",
            &[],
        )?;
        let old_text = old_row
            .map(|r| at(&r, "value").clone())
            .filter(Py::truthy)
            .map_or("[]".into(), |v| pstr(&v));
        let old: HashSet<String> = match pycompat::json_loads(&old_text) {
            Ok(Py::List(v)) => v.iter().map(pstr).collect(),
            _ => HashSet::new(),
        };
        let mut new: Vec<&String> = names.iter().filter(|n| !old.contains(*n)).collect();
        new.sort();
        new.dedup();
        for n in new {
            let ch: Vec<char> = n.chars().collect();
            let words: Vec<String> = word_spans(&ch)
                .into_iter()
                .map(|(a, b)| ch[a..b].iter().collect::<String>())
                .filter(|w: &String| w.chars().count() > 1)
                .collect();
            if words.is_empty() {
                continue;
            }
            let q = words
                .iter()
                .map(|w| format!("\"{w}\""))
                .collect::<Vec<_>>()
                .join(" ");
            if db::exec(
                st,
                "UPDATE kg_files SET dirty = 1 WHERE media_id IN (SELECT s.media_id FROM segments_fts f JOIN \
                 segments s ON s.id = f.rowid WHERE segments_fts MATCH ?)",
                &[s(q)],
            )
            .is_err()
            {
                db::exec(st, "UPDATE kg_files SET dirty = 1", &[])?;
            }
        }
    }
    db::exec(
        st,
        "INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('people', ?)",
        &[s(sig)],
    )?;
    db::exec(
        st,
        "INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('people_names', ?)",
        &[s(db::dumps(&crate::py::strs(&names)))],
    )?;
    db::commit(st)
}

/// `catch_up(store, cfg, dbp, limit, ids, force, progress)`: the graphs that are missing or out of
/// date (or the ones given) built, then what's still unlinked linked.
pub fn catch_up(
    st: &Arc<Store>,
    dbp: Option<Arc<Settings>>,
    limit: i64,
    ids: Option<Vec<i64>>,
    force: bool,
    progress: Option<&dyn Fn(Py)>,
) -> Result<Py> {
    ensure(st)?;
    let ids = match ids {
        Some(v) => v,
        None => {
            people_changed(st)?;
            if names::go_on() {
                read_again(st)?;
                stale(st, limit)?
            } else {
                Vec::new() // (the names model is on its way: a minute later, once, instead of twice)
            }
        }
    };
    let outcome = |built: i64, unchanged: i64, failed: i64, linked: i64, down: bool| {
        dict([
            ("built", int(built)),
            ("unchanged", int(unchanged)),
            ("failed", int(failed)),
            ("linked", int(linked)),
            ("dbpedia_down", Py::Bool(down)),
        ])
    };
    if ids.is_empty() {
        // nothing to build: only what's still to link
        let mut quiet = Context::new(
            HashMap::new(),
            HashMap::new(),
            HashSet::new(),
            Words::new(),
            dbp,
        );
        if quiet.mode() == "off"
            || db::one(
                st,
                "SELECT 1 FROM kg_entities WHERE link_state IS NULL AND uri IS NULL AND voice_id IS NULL AND kept = 0 \
                 AND type != 'Date' LIMIT 1",
                &[],
            )?
            .is_none()
        {
            return Ok(outcome(0, 0, 0, 0, false));
        }
        let linked = link_pending(st, &mut quiet, None, 50)?;
        return Ok(outcome(0, 0, 0, linked, quiet.link_down));
    }
    let mut ctx = context(st, dbp)?;
    let (mut done, mut skipped, mut failed) = (0, 0, 0);
    for (k, mid) in ids.iter().enumerate() {
        match build_file(st, *mid, &mut ctx, force) {
            Ok(r) => {
                if crate::py::get_or_none(&r, "skipped").truthy() {
                    skipped += 1;
                } else {
                    done += 1;
                }
            }
            Err(e) if matches!(e.kind, "LookupError" | "KeyError" | "IndexError") => continue,
            Err(e) => {
                // one recording's trouble doesn't stop the rest
                failed += 1;
                let _ = st.with(|d| d.rollback());
                let cls = e.kind.rsplit('.').next().unwrap_or(e.kind);
                db::exec(
                    st,
                    "INSERT INTO kg_files(media_id, error, dirty, tries, error_at) VALUES (?, ?, 0, 1, ?) ON CONFLICT(media_id) \
                     DO UPDATE SET error = excluded.error, dirty = 0, error_at = excluded.error_at, \
                     tries = CASE WHEN kg_files.error IS NULL THEN 1 ELSE COALESCE(kg_files.tries, 1) + 1 END",
                    &[
                        int(*mid),
                        s(format!("{cls}: {}", e.message)),
                        Py::Float(now()),
                    ],
                )?;
                db::commit(st)?;
            }
        }
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("done", int(k as i64 + 1)),
                ("total", int(ids.len() as i64)),
            ]));
        }
    }
    let mut linked = 0;
    if ctx.mode() != "off" && !ctx.link_down {
        linked = link_pending(st, &mut ctx, None, 50)?;
    }
    Ok(outcome(done, skipped, failed, linked, ctx.link_down))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_as_said() {
        let base = Some(1_709_407_800.0); // 2024-03-02 or -03 depending on the zone
        assert_eq!(resolve_date("2024-02-30", None).unwrap(), None);
        assert_eq!(
            resolve_date("12/04/24", None).unwrap(),
            Some("2024-04-12".into())
        );
        assert_eq!(
            resolve_date("15th of June 2024", None).unwrap(),
            Some("2024-06-15".into())
        );
        assert_eq!(resolve_date("June 15", None).unwrap(), None);
        assert_eq!(
            resolve_date("july 2024", None).unwrap(),
            Some("2024-07".into())
        );
        assert!(resolve_date("pandrah tareekh", base).unwrap().is_some());
        assert_eq!(date_name("2024-03-03"), "3 Mar 2024");
        assert_eq!(date_name("2024-07"), "Jul 2024");
        assert_eq!(date_name("x"), "x");
    }

    #[test]
    fn names_as_the_model_reads_them() {
        let text = "Sara met Coming Anna's friend in Old Brenton. Budget is up.";
        let st = Context::new(
            HashMap::new(),
            HashMap::new(),
            HashSet::new(),
            Words::new(),
            None,
        );
        let sure: Vec<names::Sure> = text
            .chars()
            .enumerate()
            .map(|(k, _)| match k {
                0..4 | 16..20 => [0.95, 0.0, 0.0, 0.0],
                33..44 => [0.0, 0.3, 0.6, 0.0],
                _ => [0.0; 4],
            })
            .collect();
        let read = names::Read::of_lines(0.5, vec![sure]);
        let mut found = found_in_line(text, &st, Some(read.line(0)));
        type_names(found.iter_mut());
        let got: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.name.as_str(), f.typ.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("Sara", "Person"),
                ("Anna", "Person"),
                ("Old Brenton", "Location")
            ]
        );
    }

    #[test]
    fn capitalised_names() {
        let stop = Words::new();
        let got: Vec<String> = capitalised(
            "We met Sara Khan bin Qasim in Lahore. Then home.",
            &[],
            &stop,
        )
        .into_iter()
        .map(|x| x.2)
        .collect();
        assert_eq!(got, vec!["Sara Khan bin Qasim", "Lahore"]);
        let got: Vec<String> = capitalised("Dr. Ali's car", &[], &stop)
            .into_iter()
            .map(|x| x.2)
            .collect();
        assert!(got.is_empty() || got == vec!["Ali"]);
        let got: Vec<String> = capitalised("the flight is 21JAN27 to Lisbon", &[], &stop)
            .into_iter()
            .map(|x| x.2)
            .collect();
        assert_eq!(got, vec!["Lisbon"]);
    }

    #[test]
    fn a_page_of_one_long_line_is_read_in_a_moment() {
        let text = "The harbour was quiet, said Clara Holm. ".repeat(8000);
        let t = std::time::Instant::now();
        let names = capitalised(&text, &[], &Words::new());
        assert_eq!(names.len(), 8000);
        assert!(names.iter().all(|n| n.2 == "Clara Holm"));
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }

    #[test]
    fn a_heading_isnt_part_of_the_name_under_it() {
        let stop = Words::new();
        let names = |t: &str| -> Vec<String> {
            capitalised(t, &[], &stop)
                .into_iter()
                .map(|x| x.2)
                .collect()
        };
        assert_eq!(
            names("Garden plan\n\nDelivery\nJohn Bar delivers the soil."),
            vec!["John Bar"]
        );
        assert_eq!(
            names("Signed by\nJohn Bar\nMelbourne Office"),
            vec!["John Bar", "Melbourne Office"]
        );
        // a line that ran out in the middle of a name
        assert_eq!(
            names("The soil comes from John\nBar on Monday morning."),
            vec!["John\nBar", "Monday"]
        );
    }

    /// The whole build on a catalogue (GRAPH_DB; rust/tools/graph_build_parity.py builds the same
    /// copy with the Python and compares the tables).
    #[test]
    #[ignore = "needs GRAPH_DB"]
    fn build_a_catalogue() {
        let Ok(path) = std::env::var("GRAPH_DB") else {
            return;
        };
        let st = Arc::new(
            Store::new(&path)
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{}", e.message)),
        );
        let ids: Vec<i64> = db::all(&st, "SELECT id FROM media ORDER BY id", &[])
            .unwrap_or_default()
            .iter()
            .filter_map(|r| i(at(r, "id")))
            .collect();
        let out = catch_up(&st, None, 25, Some(ids), true, None)
            .unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message));
        println!("{}", db::dumps(&out));
    }
}
