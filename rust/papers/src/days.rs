//! People's birthdays, and other days worth remembering (ADR-193): what the owner writes down, how long it is until
//! the next one, and telling of it in time. A birthday read on a document is only ever asked about; nothing is worked
//! out from a face or a voice.

use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use regex::Regex;
use serde_json::{Value, json};

use crate::store::{
    Obj, all, i, in_txn, line, lookup_error, now, num, opt_t, t, text, today, value_error,
};
use crate::{dates, schema};

pub const KINDS: [(&str, &str); 3] = [
    ("birthday", "Birthday"),
    ("anniversary", "Anniversary"),
    ("other", ""),
];
/// How many days before it's told, unless the owner says.
pub const BEFORE: i64 = 7;
const LONGEST_NOTE: usize = 2000;

#[expect(clippy::expect_used, reason = "patterns written here, tested")]
fn re(p: &str) -> Regex {
    Regex::new(p).expect("a pattern that compiles")
}

static BARE: LazyLock<Regex> = LazyLock::new(|| re(r"^--(\d{1,2})-(\d{1,2})$"));
static HAS_YEAR: LazyLock<Regex> = LazyLock::new(|| re(r"\d{4}|[-/.]\d{1,2}[-/.]\d{2}\s*$"));

/// A day as the owner writes it: 1990-04-03, 3 April 1990, or without its year (3 April, 3/4, --04-03).
pub fn parse(given: &str) -> Option<(Option<i64>, i64, i64)> {
    let s = given.trim();
    let split = |d: &str| {
        let mut p = d.splitn(3, '-').map(str::parse::<i64>);
        Some((p.next()?.ok()?, p.next()?.ok()?, p.next()?.ok()?))
    };
    if let Some(c) = BARE.captures(s) {
        let (_, m, d) = split(&dates::parse(&format!("2000-{}-{}", &c[1], &c[2]))?.0)?;
        return Some((None, m, d));
    }
    if HAS_YEAR.is_match(s) {
        let (y, m, d) = split(&dates::parse(s)?.0)?;
        return Some((Some(y), m, d));
    }
    // a leap year, so 29 February is a day
    let (_, m, d) = [
        format!("{s} 2000"),
        format!("{s}, 2000"),
        format!("{s}/2000"),
    ]
    .iter()
    .find_map(|x| dates::parse(x))
    .and_then(|(d, _)| split(&d))?;
    Some((None, m, d))
}

/// Who and when in one line, as people say it: "Omar Rivers, 3 April 1990".
pub fn said(given: &str) -> Option<(String, String)> {
    let words: Vec<&str> = given.split_whitespace().collect();
    // the longest end that is a day: "Omar 3 April 1990", not "Omar 3 April" and a year
    (1..words.len()).find_map(|k| {
        let date = words[k..].join(" ");
        parse(date.trim_start_matches("on "))?;
        let who = words[..k].join(" ");
        let who = who.trim_end_matches([',', ':', '-', '–', ' ']).to_string();
        (!who.is_empty()).then_some((who, date.trim_start_matches("on ").to_string()))
    })
}

/// The next time a month and day come round, from `today`: 29 February is kept on the 28th in other years.
fn next(today: &str, month: i64, day: i64) -> Option<(String, i64, i64)> {
    let now = dates::number(today)?;
    let year: i64 = today.get(..4)?.parse().ok()?;
    (year..=year + 1).find_map(|y| {
        let at = |d: i64| format!("{y:04}-{month:02}-{d:02}");
        let (s, n) = dates::number(&at(day))
            .map(|n| (at(day), n))
            .or_else(|| Some((at(day - 1), dates::number(&at(day - 1))?)))?;
        (n >= now).then_some((s, n - now, y))
    })
}

fn title(r: &Obj) -> String {
    match text(r, "kind") {
        "birthday" => "Birthday".into(),
        "anniversary" => "Anniversary".into(),
        _ => text(r, "name").to_string(),
    }
}

const COLUMNS: &str = "SELECT d.id, d.voice_id, v.name AS person, d.kind, d.name, d.year, d.month, d.day, d.note, d.remind, \
     d.told, d.by, d.created, d.updated FROM person_dates d JOIN voices v ON v.id = d.voice_id";

fn shown(r: &Obj, today: &str) -> Value {
    let n = |k: &str| num(r, k).unwrap_or(0);
    let (m, d) = (n("month"), n("day"));
    let year = num(r, "year");
    let at = next(today, m, d);
    json!({
        "id": r["id"], "ref": format!("date:{}", n("id")), "person": r["person"], "kind": r["kind"], "name": r["name"],
        "title": title(r), "date": year.map_or(format!("--{m:02}-{d:02}"), |y| format!("{y:04}-{m:02}-{d:02}")),
        "year": r["year"], "month": m, "day": d, "note": r["note"], "remind": r["remind"], "by": r["by"],
        "next": at.as_ref().map(|a| &a.0), "in_days": at.as_ref().map(|a| a.1),
        "turns": year.zip(at.as_ref()).map(|(y, a)| a.2 - y).filter(|y| *y > 0),
    })
}

/// Which days to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub person: Option<String>,
    pub q: Option<String>,
    /// Only those within this many days.
    pub days: Option<i64>,
}

/// The days written down, the nearest first.
pub fn list(st: &Store, f: &Filter) -> Result<Vec<Value>> {
    if !schema::here_own(st)? {
        return Ok(Vec::new());
    }
    let day = today(st)?;
    let q = f.q.as_deref().unwrap_or("").to_lowercase();
    let mut out: Vec<Value> = all(
        st,
        &format!("{COLUMNS} ORDER BY v.name COLLATE NOCASE, d.id"),
        &[],
    )?
    .iter()
    .map(|r| shown(r, &day))
    .filter(|v| {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_lowercase();
        let hay = format!("{} {} {}", s("person"), s("title"), s("note"));
        f.person
            .as_deref()
            .is_none_or(|p| s("person") == p.trim().to_lowercase())
            && f.days
                .is_none_or(|n| v["in_days"].as_i64().is_some_and(|d| d <= n))
            && q.split_whitespace().all(|w| hay.contains(w))
    })
    .collect();
    out.sort_by_key(|v| v["in_days"].as_i64().unwrap_or(i64::MAX));
    Ok(out)
}

pub fn get(st: &Store, id: i64) -> Result<Value> {
    let gone = || lookup_error("that day isn't written down any more");
    if !schema::here_own(st)? {
        return Err(gone());
    }
    let day = today(st)?;
    all(st, &format!("{COLUMNS} WHERE d.id = ?"), &[i(id)])?
        .first()
        .map(|r| shown(r, &day))
        .ok_or_else(gone)
}

/// Birthdays read on documents that are one person's, whose birthday isn't written down and wasn't said no to.
pub fn suggested(st: &Store, person: Option<&str>) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let not = if schema::here_own(st)? {
        "AND NOT EXISTS (SELECT 1 FROM person_dates d WHERE d.voice_id = v.id AND d.kind = 'birthday') \
         AND NOT EXISTS (SELECT 1 FROM person_date_answers a WHERE a.voice_id = v.id AND a.day = f.value)"
    } else {
        ""
    };
    let rows = all(
        st,
        &format!(
            "SELECT v.name AS person, f.value AS date, 'x' || p.resource_id AS ref, \
             COALESCE(p.title, r.title, r.name) AS title, p.type \
             FROM paper_fields f JOIN papers p ON p.resource_id = f.resource_id JOIN resources r ON r.id = p.resource_id \
             JOIN resource_people w ON w.resource_id = p.resource_id JOIN voices v ON v.id = w.voice_id \
             WHERE p.state = 'filed' AND f.key = 'born' AND f.secret = 0 AND f.value != '' \
             AND (SELECT COUNT(*) FROM resource_people o WHERE o.resource_id = p.resource_id) = 1 {not} \
             ORDER BY v.name COLLATE NOCASE, f.sure DESC, p.updated DESC"
        ),
        &[],
    )?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        let who = text(&r, "person");
        if out.iter().any(|o| o["person"] == who)
            || person.is_some_and(|p| p.trim().to_lowercase() != who.to_lowercase())
            || dates::number(text(&r, "date")).is_none()
        {
            continue;
        }
        out.push(json!({"person": who, "date": r["date"], "from": {"ref": r["ref"], "title": r["title"]}}));
    }
    Ok(out)
}

/// A day as the owner gives it; what isn't given stays.
#[derive(Debug, Clone, Default)]
pub struct Put {
    pub person: Option<String>,
    pub kind: Option<String>,
    pub name: Option<String>,
    pub date: Option<String>,
    pub note: Option<String>,
    pub remind: Option<i64>,
    /// It was read on a document, and the owner said yes.
    pub paper: bool,
}

/// A day written down (no `id`; a birthday a person has already is changed) or changed. Its id.
pub fn save(st: &Store, id: Option<i64>, p: &Put) -> Result<i64> {
    let was = id.map(|id| get(st, id)).transpose()?;
    let old = |k: &str| was.as_ref().and_then(|w| w[k].as_str()).map(str::to_string);
    let person = match p
        .person
        .as_deref()
        .map(|n| line("a name", n, 120))
        .transpose()?
    {
        Some(n) if !n.is_empty() => n,
        Some(_) => return Err(value_error("whose day is it? Give their name")),
        None => old("person").ok_or_else(|| value_error("whose day is it? Give their name"))?,
    };
    let mut kind = p
        .kind
        .clone()
        .or_else(|| old("kind"))
        .unwrap_or_else(|| "birthday".into());
    let mut name = match &p.name {
        Some(n) => line("what day it is", n, 60)?,
        None => old("name").unwrap_or_default(),
    };
    if let Some((k, _)) = KINDS
        .iter()
        .find(|(_, n)| !n.is_empty() && n.eq_ignore_ascii_case(&name))
    {
        kind = (*k).into();
    }
    if !KINDS.iter().any(|(k, _)| *k == kind) {
        return Err(value_error("a day is a birthday, an anniversary or other"));
    }
    if kind != "other" {
        name.clear();
    } else if name.is_empty() {
        return Err(value_error("what day is it? Give it a name"));
    }
    let given = p.date.clone().or_else(|| old("date")).unwrap_or_default();
    let (year, month, day) = parse(&given).ok_or_else(|| {
        value_error("write the day as 3 April 1990, or 3 April when you don't know the year")
    })?;
    let now_day = today(st)?;
    if let Some(y) = year
        && kind == "birthday"
        && format!("{y:04}-{month:02}-{day:02}") > now_day
    {
        return Err(value_error(
            "that birthday is in the future: check the year",
        ));
    }
    if p.note
        .as_deref()
        .is_some_and(|n| n.chars().count() > LONGEST_NOTE)
    {
        return Err(value_error(format!(
            "the note: keep it under {LONGEST_NOTE} characters"
        )));
    }
    if p.remind.is_some_and(|n| !(-1..=365).contains(&n)) {
        return Err(value_error(
            "how many days before: 0 to 365, or -1 not to be told",
        ));
    }
    schema::ensure(st)?;
    let voice = fusion_resources::people::person(st, &person)?;
    let there = all(
        st,
        "SELECT id FROM person_dates WHERE voice_id = ? AND kind = ? AND name = ? COLLATE NOCASE",
        &[i(voice), t(&kind), t(&name)],
    )?
    .first()
    .and_then(|r| num(r, "id"));
    if let (Some(a), Some(b)) = (id, there)
        && a != b
    {
        return Err(value_error(format!("{person} has that day already")));
    }
    let note = p.note.as_deref().map(str::trim);
    in_txn(st, |db| {
        let at = Py::Float(now());
        if let Some(id) = id.or(there) {
            db.execute(
                "UPDATE person_dates SET voice_id = ?, kind = ?, name = ?, \
                 told = CASE WHEN month = ? AND day = ? THEN told END, \
                 year = ?, month = ?, day = ?, remind = COALESCE(?, remind), updated = ? WHERE id = ?",
                &[
                    i(voice),
                    t(&kind),
                    t(&name),
                    i(month),
                    i(day),
                    year.map_or(Py::None, i),
                    i(month),
                    i(day),
                    p.remind.map_or(Py::None, i),
                    at,
                    i(id),
                ],
            )?;
            if let Some(n) = note {
                db.execute(
                    "UPDATE person_dates SET note = ? WHERE id = ?",
                    &[opt_t(Some(n).filter(|n| !n.is_empty())), i(id)],
                )?;
            }
            return Ok(id);
        }
        db.execute(
            "INSERT INTO person_dates(voice_id, kind, name, year, month, day, note, remind, by, created, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                i(voice),
                t(&kind),
                t(&name),
                year.map_or(Py::None, i),
                i(month),
                i(day),
                opt_t(note.filter(|n| !n.is_empty())),
                i(p.remind.unwrap_or(BEFORE)),
                t(if p.paper { "paper" } else { "you" }),
                at.clone(),
                at,
            ],
        )?;
        crate::store::objs(db, "SELECT last_insert_rowid() AS id", &[])?
            .first()
            .and_then(|r| num(r, "id"))
            .ok_or_else(|| {
                fusion_config::PyError::new("RuntimeError", "it wasn't saved: try again")
            })
    })
}

/// A day taken away; what it was, so it can be put back.
pub fn drop(st: &Store, id: i64) -> Result<Value> {
    let was = get(st, id)?;
    in_txn(st, |db| {
        db.execute("DELETE FROM person_dates WHERE id = ?", &[i(id)])?;
        Ok(())
    })?;
    Ok(was)
}

/// A birthday read on a document isn't theirs: not asked again.
pub fn never(st: &Store, person: &str, day: &str) -> Result<()> {
    let voice = all(
        st,
        "SELECT id FROM voices WHERE name = ? COLLATE NOCASE ORDER BY id LIMIT 1",
        &[t(person.trim())],
    )?
    .first()
    .and_then(|r| num(r, "id"))
    .ok_or_else(|| lookup_error("nobody in People is called that"))?;
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT OR IGNORE INTO person_date_answers(voice_id, day, at) VALUES (?, ?, ?)",
            &[i(voice), t(day.trim()), Py::Float(now())],
        )?;
        Ok(())
    })
}

fn owners(name: &str) -> String {
    format!("{name}{}", if name.ends_with('s') { "’" } else { "’s" })
}

/// What a day says in a line: "Omar’s birthday is in 5 days", and more: "On 3 April. Omar turns 12."
fn words(v: &Value) -> (String, String) {
    let s = |k: &str| v[k].as_str().unwrap_or("");
    let left = v["in_days"].as_i64().unwrap_or(0);
    let what = if s("kind") == "other" {
        s("title").to_string()
    } else {
        s("title").to_lowercase()
    };
    let when = match left {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n => format!("in {n} days"),
    };
    let more = match (s("kind"), v["turns"].as_i64()) {
        ("birthday", Some(n)) => format!("{} turns {n}.", s("person")),
        (_, Some(1)) => "1 year.".to_string(),
        (_, Some(n)) => format!("{n} years."),
        _ => String::new(),
    };
    (format!("{} {what} is {when}", owners(s("person"))), more)
}

/// What's due to be told and hasn't been, now marked as told: `{title, body, link}` for each. Once some days before,
/// and once on the day.
pub fn due(st: &Store) -> Result<Vec<Value>> {
    if !schema::here_own(st)? {
        return Ok(Vec::new());
    }
    let day = today(st)?;
    let mut out = Vec::new();
    for r in all(
        st,
        &format!("{COLUMNS} WHERE d.remind >= 0 ORDER BY d.id"),
        &[],
    )? {
        let v = shown(&r, &day);
        let (Some(left), Some(at)) = (v["in_days"].as_i64(), v["next"].as_str()) else {
            continue;
        };
        if left > num(&r, "remind").unwrap_or(BEFORE) {
            continue;
        }
        let mark = format!("{at} {}", if left == 0 { "day" } else { "before" });
        if text(&r, "told") == mark {
            continue;
        }
        let id = num(&r, "id").unwrap_or(0);
        in_txn(st, |db| {
            db.execute(
                "UPDATE person_dates SET told = ? WHERE id = ?",
                &[t(&mark), i(id)],
            )?;
            Ok(())
        })?;
        let (title, body) = words(&v);
        out.push(json!({"title": title, "body": body, "link": format!("/birthdays/{id}"), "key": format!("date:{id}")}));
    }
    Ok(out)
}

/// Looks through the days every half hour, from eight in the morning, and tells of those due in the bell.
pub fn start(api: std::sync::Arc<fusion_reads::api::Api>) {
    let started = std::thread::Builder::new()
        .name("birthdays".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                if let Err(e) = tell(&api) {
                    fusion_reads::logs::info(&format!("birthdays: not looked at: {}", e.message));
                }
                std::thread::sleep(std::time::Duration::from_secs(29 * 60));
            }
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!("birthdays aren't told of: {e}"));
    }
}

fn tell(api: &std::sync::Arc<fusion_reads::api::Api>) -> Result<()> {
    let st = api.store()?;
    let hour = all(
        &st,
        "SELECT CAST(strftime('%H', ?, 'unixepoch', 'localtime') AS INTEGER) AS h",
        &[Py::Float(now())],
    )?
    .first()
    .and_then(|r| num(r, "h"))
    .unwrap_or(0);
    if hour < 8 {
        return Ok(());
    }
    for v in due(&st)? {
        fusion_reads::notify::post(&fusion_reads::api::home(api), "birthday", &v.to_string());
    }
    Ok(())
}
