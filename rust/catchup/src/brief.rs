//! What to know before you see someone, and whom it's time to see: read from the catalogue each time, nothing stored.
//!
//! A conversation counts as yours with someone when both of you are heard in it (email you are both on counts too).
//! Until Fusion knows which voice is yours, nothing can be yours or theirs: the page asks first.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

use fusion_catalogue::{MUSIC, Store};
use fusion_config::Result;
use regex::Regex;
use serde_json::{Value, json};

use crate::cues::{past, seems_done, thing};
use crate::schema;
use crate::store::{Obj, all, i, num, person, real, t, text};
use crate::when::Day;

/// How long something said stays in front, in days, when no day was named; and how long after the day that was.
const FRESH: i64 = 90;
/// How long after it was to happen something in their life is still worth asking about.
const ASK: i64 = 45;
/// A gap is long when it's over twice the usual one, and at least this many days.
const AWAY: i64 = 14;
/// Someone not heard from in this long isn't brought up unless the owner asked for it: there may be a reason.
const GONE: i64 = 365;
/// The days you were in touch needed before there's a usual gap.
const ENOUGH: usize = 4;

/// Who's who: the owner's voices, and every named person's.
pub struct Who {
    pub me: Vec<i64>,
    pub names: BTreeMap<i64, String>,
}

pub fn who(st: &Store, owner_names: &[String]) -> Result<Who> {
    let me = fusion_datasets::source::owner_voices(st, owner_names)?;
    let names = all(
        st,
        "SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0",
        &[],
    )?
    .iter()
    .filter_map(|r| Some((num(r, "id")?, text(r, "name").to_string())))
    .collect();
    Ok(Who { me, names })
}

fn marks(ids: &[i64]) -> String {
    // numbers from the catalogue, so they can be written in
    ids.iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A time the owner and someone were in touch.
#[derive(Debug, Clone)]
struct Touch {
    day: Day,
    at: f64,
    /// The recording; None for an email.
    media: Option<i64>,
    resource: Option<i64>,
}

/// Everyone's times in touch with the owner, oldest first.
fn touches(st: &Store, me: &[i64], only: Option<i64>) -> Result<HashMap<i64, Vec<Touch>>> {
    let mut out: HashMap<i64, Vec<Touch>> = HashMap::new();
    if me.is_empty() {
        return Ok(out);
    }
    let one = |c: &str| only.map_or(String::new(), |v| format!("AND {c} = {v}"));
    let mine = marks(me);
    let mut sql = format!(
        "SELECT DISTINCT sp.voice_id AS v, m.id AS media, NULL AS res, m.dated AS at, \
         date(m.dated, 'unixepoch', 'localtime') AS d FROM speakers sp JOIN media m ON m.id = sp.media_id \
         WHERE sp.voice_id NOT IN ({mine}) {} AND m.dated IS NOT NULL AND m.id NOT IN {MUSIC} \
         AND EXISTS (SELECT 1 FROM speakers o WHERE o.media_id = m.id AND o.voice_id IN ({mine}))",
        one("sp.voice_id")
    );
    let mail = all(
        st,
        "SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name IN ('mail_people', 'mail_addresses', 'resources')",
        &[],
    )?;
    if mail.first().and_then(|r| num(r, "n")) == Some(3) {
        // email from them, or to them from the owner: a list both are on isn't being in touch
        sql.push_str(&format!(
            " UNION SELECT DISTINCT a.voice_id, NULL, r.id, r.dated, date(r.dated, 'unixepoch', 'localtime') \
             FROM mail_people p JOIN mail_addresses a ON a.address = p.address JOIN resources r ON r.id = p.resource_id \
             WHERE a.voice_id IS NOT NULL AND a.voice_id NOT IN ({mine}) {} AND COALESCE(a.how, '') != 'unlinked' \
             AND r.dated IS NOT NULL AND (p.role = 'from' OR (p.role = 'to' AND EXISTS (SELECT 1 FROM mail_people q \
             JOIN mail_addresses b ON b.address = q.address WHERE q.resource_id = r.id AND q.role = 'from' \
             AND b.voice_id IN ({mine}))))",
            one("a.voice_id")
        ));
    }
    sql.push_str(" ORDER BY 4");
    for r in all(st, &sql, &[])? {
        if let (Some(v), Some(at), Some(day)) =
            (num(&r, "v"), real(&r, "at"), Day::parse(text(&r, "d")))
        {
            out.entry(v).or_default().push(Touch {
                day,
                at,
                media: num(&r, "media"),
                resource: num(&r, "res"),
            });
        }
    }
    Ok(out)
}

/// The usual days between times in touch (the middle one of the last dozen gaps); None before there are enough.
pub fn usual(days: &[Day]) -> Option<i64> {
    let days: Vec<i64> = days
        .iter()
        .map(|d| d.0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if days.len() < ENOUGH {
        return None;
    }
    let mut gaps: Vec<i64> = days
        .windows(2)
        .map(|w| w[1] - w[0])
        .rev()
        .take(12)
        .collect();
    gaps.sort_unstable();
    gaps.get(gaps.len() / 2).copied()
}

/// Whether it's been a while, for someone last in touch `since` days ago. `every`: what the owner asked for (0 never).
pub fn been_long(since: i64, usual: Option<i64>, every: Option<i64>) -> bool {
    match (every, usual) {
        (Some(0), _) => false,
        (Some(e), _) => since > e,
        (None, Some(u)) => since > AWAY.max(2 * u) && since <= GONE,
        (None, None) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Mine,
    Theirs,
}

const ITEMS: &str = "SELECT c.*, sf.voice_id AS from_voice, st.voice_id AS to_voice, m.dated AS said_at, \
                     date(m.dated, 'unixepoch', 'localtime') AS said_day, \
                     COALESCE(NULLIF(m.title, ''), m.name) AS title, m.duration AS duration \
                     FROM catchup_items c LEFT JOIN media m ON m.id = c.media_id \
                     LEFT JOIN speakers sf ON sf.media_id = c.media_id AND sf.label = c.label \
                     LEFT JOIN speakers st ON st.media_id = c.media_id AND st.label = c.to_label";

/// Whom an item is about, and which side of it the owner is on; None when it isn't between the owner and anyone.
fn about(o: &Obj, me: &[i64]) -> Option<(i64, Option<Side>)> {
    if let Some(v) = num(o, "voice_id") {
        return Some((
            v,
            match text(o, "side") {
                "mine" => Some(Side::Mine),
                "theirs" => Some(Side::Theirs),
                _ => None,
            },
        ));
    }
    let (from, to) = (num(o, "from_voice")?, num(o, "to_voice"));
    if text(o, "kind") == "news" {
        return (!me.contains(&from)).then_some((from, None));
    }
    let to = to?;
    match (me.contains(&from), me.contains(&to)) {
        (true, false) => Some((to, Some(Side::Mine))),
        (false, true) => Some((from, Some(Side::Theirs))),
        _ => None,
    }
}

/// The day it was said (or written down).
fn said_day(o: &Obj, today: Day) -> Day {
    Day::parse(text(o, "said_day")).unwrap_or(today)
}

/// Whether it's still in front of the owner today.
fn fresh(o: &Obj, today: Day) -> bool {
    if text(o, "source") == "owner" {
        return true;
    }
    let last = Day::parse(text(o, "due"))
        .unwrap_or(Day(0))
        .max(said_day(o, today));
    let stay = if text(o, "kind") == "news" {
        ASK
    } else {
        FRESH
    };
    today.0 - last.0 <= stay
}

#[cfg(test)]
pub(crate) fn undated(t: &str) -> Option<String> {
    Some(DAY_LAST.as_ref()?.replace(t, "").into_owned())
}

/// Words changed for others, one at a time; the third is what it becomes once a name has been said.
fn swap(t: &str, pairs: &[(&str, &str, &str)]) -> String {
    let mut out = String::with_capacity(t.len() + 16);
    let mut named = false;
    let mut word = String::new();
    // the space ends the last word
    for c in t.chars().chain([' ']) {
        // "you're" and "it's" are words of their own
        if c.is_alphanumeric() || c == '\'' || c == '’' {
            word.push(c);
            continue;
        }
        let k = word.to_lowercase();
        match pairs.iter().find(|(a, _, _)| *a == k) {
            Some((_, first, then)) => {
                out.push_str(if named { then } else { first });
                named = named || first != then;
            }
            None => out.push_str(&word),
        }
        word.clear();
        out.push(c);
    }
    out.trim_end().to_string()
}

/// The day at the end of what was promised: the page shows the day itself, and "tomorrow" is wrong by the next one.
static DAY_LAST: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[\s,]+(?:(?:on|by|before|this|next|until|for) )?(?:tomorrow|today|tonight|(?:mon|tues|wednes|thurs|fri|satur|sun)day|(?:(?:the )?end of |later )?(?:this|next|the) (?:week|weekend|month|year)|later today)(?: (?:morning|afternoon|evening|night))?$",
    )
    .ok()
});

fn capital(t: &str) -> String {
    let mut c = t.chars();
    c.next().map_or(String::new(), |f| {
        f.to_uppercase().collect::<String>() + c.as_str()
    })
}

/// A promise in words of the page: the owner is "you", the other person has their name, then "them".
fn phrase(o: &Obj, side: Option<Side>, name: &str) -> String {
    let whole = text(o, "text");
    let short = match DAY_LAST.as_ref() {
        Some(r) if !text(o, "due").is_empty() && text(o, "shape") != "plain" => {
            r.replace(whole, "")
        }
        _ => whole.into(),
    };
    // "call tomorrow" is more than "call"
    let t = if short.split_whitespace().count() > 1 {
        short.as_ref()
    } else {
        whole
    };
    let whose = format!("{name}’s");
    let (n, w) = (name, whose.as_str());
    let out = match (text(o, "shape"), side) {
        ("said", Some(Side::Mine)) => swap(
            t,
            &[
                ("you", n, "them"),
                ("your", w, "their"),
                ("yours", w, "theirs"),
                ("yourself", "themselves", "themselves"),
                ("my", "your", "your"),
                ("me", "you", "you"),
                ("mine", "yours", "yours"),
            ],
        ),
        ("asked", Some(Side::Mine)) => swap(
            t,
            &[("me", n, "them"), ("my", w, "their"), ("mine", w, "theirs")],
        ),
        ("said", Some(Side::Theirs)) => swap(
            t,
            &[
                ("my", "their", "their"),
                ("me", "them", "them"),
                ("mine", "theirs", "theirs"),
                ("myself", "themselves", "themselves"),
            ],
        ),
        ("asked", Some(Side::Theirs)) => swap(
            t,
            &[
                ("me", "you", "you"),
                ("my", "your", "your"),
                ("mine", "yours", "yours"),
                ("you", "them", "them"),
                ("your", "their", "their"),
            ],
        ),
        _ => t.to_string(),
    };
    capital(&out)
}

/// Something the owner is to do for someone, as a line of a list: "Send Maya the photos". `asked`: the words are the
/// other person's, else the owner's; `dated`: its day is kept beside it, so the words needn't say it.
pub fn in_words(what: &str, asked: bool, dated: bool, name: &str) -> String {
    let mut o = Obj::new();
    o.insert("text".into(), what.into());
    o.insert("shape".into(), if asked { "asked" } else { "said" }.into());
    o.insert("due".into(), if dated { "yes" } else { "" }.into());
    phrase(&o, Some(Side::Mine), name)
}

/// Everything the owner is to do for people, soonest first, each with whom it's for (`person`): what they said they'd
/// do, and what they wrote down themselves or kept (`source` is `owner`). `done`: what's ticked off instead, the
/// latest first.
pub fn yours(st: &Store, w: &Who, today: Day, done: bool) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let sql = if done {
        format!(
            "{ITEMS} WHERE c.state = 'done' AND c.kind = 'promise' ORDER BY c.updated DESC LIMIT 400"
        )
    } else {
        format!("{ITEMS} WHERE c.state = 'open' AND c.kind = 'promise'")
    };
    let mut list: Vec<(Obj, &str)> = all(st, &sql, &[])?
        .into_iter()
        .filter(|o| done || fresh(o, today))
        .filter_map(|o| match about(&o, &w.me)? {
            (v, Some(Side::Mine)) => Some((o, w.names.get(&v)?.as_str())),
            _ => None,
        })
        .collect();
    if !done {
        list.sort_by(|a, b| order(&a.0, &b.0));
    }
    Ok(list
        .iter()
        .map(|(o, name)| {
            let mut j = item_json(o, Some(Side::Mine), name, today);
            j["person"] = json!(name);
            if done {
                j["done"] = o.get("updated").cloned().unwrap_or_default();
            }
            j
        })
        .collect())
}

/// How to ask after something: before its day what it is, after it how it went.
fn question(o: &Obj, today: Day) -> String {
    let (what, topic) = (text(o, "text"), text(o, "topic"));
    if topic == "ill" {
        return if what == "they" {
            "Are they feeling better?".into()
        } else {
            format!("How is {what} now?")
        };
    }
    let Some(t) = thing(topic) else {
        return capital(what);
    };
    if Day::parse(text(o, "due")).is_some_and(|d| d >= today) {
        return format!("{} is coming up", capital(what));
    }
    // "their daughter's exam" is whose, then what
    let whose = what.strip_suffix(t.name).unwrap_or("their ").trim();
    t.after
        .replace("{w}", if whose.is_empty() { "their" } else { whose })
}

fn item_json(o: &Obj, side: Option<Side>, name: &str, today: Day) -> Value {
    let due = Day::parse(text(o, "due"));
    let words = if text(o, "kind") == "news" {
        question(o, today)
    } else {
        phrase(o, side, name)
    };
    // (what mentions something reads plainly everywhere; the page has its links, ADR-197)
    let plain = fusion_reads::pages::plain(&words);
    let written = (plain != words).then_some(words);
    let mut out = json!({
        "id": o.get("id"),
        "kind": text(o, "kind"),
        "side": side.map(|s| if s == Side::Mine { "mine" } else { "theirs" }),
        "text": plain,
        "quote": o.get("quote"),
        "due": due.map(Day::text),
        "late": due.is_some_and(|d| d < today) && text(o, "kind") == "promise",
        "recording": o.get("media_id"),
        "line": o.get("idx"),
        "t": o.get("t0"),
        "title": o.get("title"),
        "duration": o.get("duration"),
        "said": o.get("said_at").filter(|v| !v.is_null()).or_else(|| o.get("created")),
        "source": o.get("source"),
        "state": o.get("state"),
    });
    if let Some(w) = written {
        out["written"] = w.into();
    }
    out
}

/// Soonest first, what has no day after what has, newest said first.
fn order(a: &Obj, b: &Obj) -> std::cmp::Ordering {
    let k = |o: &Obj| Day::parse(text(o, "due")).map_or(i64::MAX, |d| d.0);
    k(a).cmp(&k(b)).then_with(|| {
        real(b, "said_at")
            .unwrap_or(f64::MAX)
            .total_cmp(&real(a, "said_at").unwrap_or(f64::MAX))
    })
}

/// The same news told in several conversations is one: the newest.
fn told_once(v: Vec<Obj>) -> Vec<Obj> {
    let mut v = v;
    v.sort_by(|a, b| {
        real(b, "said_at")
            .unwrap_or(0.0)
            .total_cmp(&real(a, "said_at").unwrap_or(0.0))
    });
    let mut seen = BTreeSet::new();
    v.retain(|o| seen.insert(text(o, "text").to_string()));
    v
}

#[derive(Default)]
struct Open {
    mine: Vec<Obj>,
    theirs: Vec<Obj>,
    news: Vec<Obj>,
    notes: Vec<Obj>,
    /// Said too long ago to be in front.
    older: usize,
}

fn open(
    st: &Store,
    me: &[i64],
    today: Day,
    only: Option<i64>,
    older: bool,
) -> Result<HashMap<i64, Open>> {
    let mut out: HashMap<i64, Open> = HashMap::new();
    if !schema::here(st)? {
        return Ok(out);
    }
    for o in all(st, &format!("{ITEMS} WHERE c.state = 'open'"), &[])? {
        let Some((v, side)) = about(&o, me) else {
            continue;
        };
        if only.is_some_and(|x| x != v) {
            continue;
        }
        let p = out.entry(v).or_default();
        if !older && !fresh(&o, today) {
            p.older += 1;
            continue;
        }
        match (text(&o, "kind"), side) {
            ("news", _) => p.news.push(o),
            ("note", _) => p.notes.push(o),
            (_, Some(Side::Mine)) => p.mine.push(o),
            (_, Some(Side::Theirs)) => p.theirs.push(o),
            _ => {}
        }
    }
    for p in out.values_mut() {
        p.news = told_once(std::mem::take(&mut p.news));
        p.mine.sort_by(order);
        p.theirs.sort_by(order);
        p.news.sort_by(order);
    }
    Ok(out)
}

fn every(st: &Store) -> Result<HashMap<i64, i64>> {
    if !schema::here(st)? {
        return Ok(HashMap::new());
    }
    Ok(all(st, "SELECT voice_id, every FROM catchup_people", &[])?
        .iter()
        .filter_map(|r| Some((num(r, "voice_id")?, num(r, "every")?)))
        .collect())
}

/// Everyone the owner talks with, those with something to keep, ask or say first. `why`: keep (you said you would),
/// ask (something in their life), while (it's been longer than usual), owed (they said they would), or none.
pub fn everyone(st: &Store, w: &Who, today: Day) -> Result<Value> {
    let touched = touches(st, &w.me, None)?;
    let mut opened = open(st, &w.me, today, None, false)?;
    let often = every(st)?;
    let mut rows: Vec<(u8, i64, i64, Value)> = Vec::new();
    for (&v, name) in &w.names {
        if w.me.contains(&v) {
            continue;
        }
        let ts = touched.get(&v).map(Vec::as_slice).unwrap_or_default();
        let o = opened.remove(&v).unwrap_or_default();
        if ts.is_empty()
            && o.mine.is_empty()
            && o.theirs.is_empty()
            && o.notes.is_empty()
            && !often.contains_key(&v)
        {
            continue;
        }
        let days: Vec<Day> = ts.iter().map(|t| t.day).collect();
        let last = ts.last();
        let since = last.map(|t| (today.0 - t.day.0).max(0));
        let normal = usual(&days);
        let ev = often.get(&v).copied();
        let long = since.is_some_and(|s| been_long(s, normal, ev));
        let quiet = ev == Some(0);
        let (rank, why, first) = if quiet {
            (4, None, None)
        } else if let Some(x) = o.mine.first() {
            (
                0,
                Some("keep"),
                Some(item_json(x, Some(Side::Mine), name, today)),
            )
        } else if let Some(x) = o.news.first() {
            (1, Some("ask"), Some(item_json(x, None, name, today)))
        } else if long {
            (2, Some("while"), None)
        } else if let Some(x) = o.theirs.first() {
            (
                3,
                Some("owed"),
                Some(item_json(x, Some(Side::Theirs), name, today)),
            )
        } else {
            (4, None, None)
        };
        let soon = first
            .as_ref()
            .and_then(|x| x["due"].as_str())
            .and_then(Day::parse)
            .map_or(i64::MAX, |d| d.0);
        rows.push((
            rank,
            if rank == 2 { -since.unwrap_or(0) } else { soon },
            since.unwrap_or(i64::MAX),
            json!({
                "id": v, "name": name, "why": why, "first": first, "last": last.map(|t| t.at), "since": since,
                "usual": normal, "every": ev, "long": long, "times": days.iter().collect::<BTreeSet<_>>().len(),
                "mine": o.mine.len(), "theirs": o.theirs.len(), "news": o.news.len(),
            }),
        ));
    }
    rows.sort_by_key(|a| (a.0, a.1, a.2));
    Ok(Value::Array(rows.into_iter().map(|r| r.3).collect()))
}

/// A later line where whoever promised says it's done, when there is one: only a hint.
fn done_hint(st: &Store, o: &Obj, by: &[i64], shared: &[i64]) -> Result<Option<Value>> {
    let (verb, media) = (text(o, "topic"), num(o, "media_id"));
    let (Some(p), Some(media), Some(at)) = (past(verb), media, real(o, "said_at")) else {
        return Ok(None);
    };
    if shared.is_empty() || by.is_empty() {
        return Ok(None);
    }
    let rows = all(
        st,
        &format!(
            "SELECT s.text, s.translation, s.idx, s.t0, s.media_id, m.dated FROM segments s \
             JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker JOIN media m ON m.id = s.media_id \
             WHERE sp.voice_id IN ({}) AND s.media_id IN ({}) AND (m.dated > ? OR (s.media_id = ? AND s.idx > ?)) \
             AND (s.text LIKE ? OR s.translation LIKE ?) ORDER BY m.dated, s.idx LIMIT 200",
            marks(by),
            marks(shared)
        ),
        &[
            pycompat::Py::Float(at),
            i(media),
            i(num(o, "idx").unwrap_or(0)),
            t(&format!("%{p}%")),
            t(&format!("%{p}%")),
        ],
    )?;
    Ok(rows
        .iter()
        .find(|r| ["text", "translation"].iter().any(|k| seems_done(text(r, k), verb, text(o, "text"))))
        .map(|r| {
            json!({"quote": text(r, "text"), "recording": r.get("media_id"), "line": r.get("idx"), "t": r.get("t0"),
                   "said": r.get("dated")})
        }))
}

/// One person's catch-up. `older`: what was said too long ago to be in front, too.
pub fn person_json(st: &Store, w: &Who, name: &str, today: Day, older: bool) -> Result<Value> {
    let (v, name) = person(st, name)?;
    let ts = touches(st, &w.me, Some(v))?.remove(&v).unwrap_or_default();
    let mut o = open(st, &w.me, today, Some(v), older)?
        .remove(&v)
        .unwrap_or_default();
    let shared: Vec<i64> = ts.iter().filter_map(|t| t.media).collect();
    let days: Vec<Day> = ts.iter().map(|t| t.day).collect();
    let ev = every(st)?.get(&v).copied();
    let normal = usual(&days);
    let since = ts.last().map(|t| (today.0 - t.day.0).max(0));
    let side = |list: &mut Vec<Obj>, s: Side, by: &[i64]| -> Result<Vec<Value>> {
        std::mem::take(list)
            .iter()
            .map(|x| {
                let mut j = item_json(x, Some(s), &name, today);
                j["maybe_done"] = done_hint(st, x, by, &shared)?.unwrap_or(Value::Null);
                Ok(j)
            })
            .collect()
    };
    let mine = side(&mut o.mine, Side::Mine, &w.me)?;
    let theirs = side(&mut o.theirs, Side::Theirs, &[v])?;
    let done: Vec<Value> = if schema::here(st)? {
        all(
            st,
            &format!("{ITEMS} WHERE c.state = 'done' ORDER BY c.updated DESC LIMIT 400"),
            &[],
        )?
        .iter()
        .filter_map(|x| {
            about(x, &w.me)
                .filter(|(p, _)| *p == v)
                .map(|(_, s)| item_json(x, s, &name, today))
        })
        .take(10)
        .collect()
    } else {
        Vec::new()
    };
    let mut talks = Vec::new();
    for x in ts.iter().rev().take(4) {
        let (sql, id) = match (x.media, x.resource) {
            (Some(m), _) => (
                "SELECT COALESCE(NULLIF(title, ''), name) AS title, duration FROM media WHERE id = ?",
                m,
            ),
            (None, Some(r)) => (
                "SELECT COALESCE(NULLIF(title, ''), name) AS title, NULL AS duration FROM resources WHERE id = ?",
                r,
            ),
            _ => continue,
        };
        let r = all(st, sql, &[i(id)])?
            .into_iter()
            .next()
            .unwrap_or_default();
        talks.push(json!({
            "recording": x.media, "email": x.media.is_none().then_some(x.resource).flatten().map(|r| format!("x{r}")),
            "title": r.get("title"), "duration": r.get("duration"), "at": x.at,
            "about": x.media.map(|m| topics(st, m, &name)).transpose()?.unwrap_or_default(),
        }));
    }
    Ok(json!({
        "id": v, "name": name, "today": today.text(), "me": w.me.contains(&v),
        "last": ts.last().map(|t| t.at), "since": since, "usual": normal, "every": ev,
        "long": since.is_some_and(|s| been_long(s, normal, ev)),
        "times": days.iter().collect::<BTreeSet<_>>().len(),
        "mine": mine, "theirs": theirs,
        "news": o.news.iter().map(|x| item_json(x, None, &name, today)).collect::<Vec<_>>(),
        "notes": o.notes.iter().map(|x| item_json(x, None, &name, today)).collect::<Vec<_>>(),
        "done": done, "talks": talks, "older": o.older,
    }))
}

/// The latest conversations with someone, newest first.
pub fn latest(st: &Store, w: &Who, name: &str, n: usize) -> Result<Vec<i64>> {
    let (v, _) = person(st, name)?;
    let ts = touches(st, &w.me, Some(v))?.remove(&v).unwrap_or_default();
    Ok(ts.iter().rev().filter_map(|t| t.media).take(n).collect())
}

/// What a conversation was about: the places, things and people named in it most.
fn topics(st: &Store, media: i64, name: &str) -> Result<Vec<Value>> {
    let has = all(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = 'kg_evidence'",
        &[],
    )?;
    if has.is_empty() {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT e.id, e.name, e.type, COUNT(*) AS n FROM kg_evidence k JOIN kg_entities e ON e.id = k.entity_id \
         WHERE k.media_id = ? AND e.hidden = 0 AND e.voice_id IS NULL AND e.type != 'Date' AND e.name != ? \
         GROUP BY e.id ORDER BY n DESC, e.name LIMIT 6",
        &[i(media), t(name)],
    )?
    .iter()
    .map(|r| json!({"id": r.get("id"), "name": r.get("name"), "type": r.get("type")}))
    .collect())
}

/// Who may be the owner, when nobody said: the named people heard in most conversations.
pub fn maybe_me(st: &Store) -> Result<Vec<Value>> {
    Ok(all(
        st,
        &format!(
            "SELECT v.name, COUNT(DISTINCT sp.media_id) AS n FROM voices v JOIN speakers sp ON sp.voice_id = v.id \
             WHERE COALESCE(v.auto, 0) = 0 AND sp.media_id NOT IN {MUSIC} GROUP BY v.id ORDER BY n DESC, v.name LIMIT 8"
        ),
        &[],
    )?
    .iter()
    .map(|r| json!({"name": r.get("name"), "recordings": r.get("n")}))
    .collect())
}
