//! The facts of a briefing, from where Fusion keeps them. Each part is asked for by itself: one that can't be read is
//! left out and written in the log, and the rest is said all the same.

use std::collections::BTreeMap;
use std::sync::Arc;

use fusion_calendar::store as calendars;
use fusion_calendar::zone::{self, Tz};
use fusion_catalogue::Store;
use fusion_catchup::when::Day;
use fusion_config::Result;
use fusion_reads::api::Api;
use fusion_reads::db::{self, at, i};
use pycompat::Py;
use serde_json::Value;

use crate::choices::{Choices, When};

/// Something on, said without its calendar's fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub id: String,
    pub title: String,
    /// Days from the briefing's own: 0 is today.
    pub ahead: i64,
    /// Minutes after midnight; None when it's on all day.
    pub start: Option<u32>,
    pub end: Option<u32>,
    /// Seconds since 1970, to see what overlaps.
    pub from: i64,
    pub to: i64,
    /// It began before this day, or goes on after it: the last day it's on, in days from the briefing's own.
    pub last: i64,
    pub place: String,
    pub link: Option<String>,
    pub with: Vec<String>,
    pub over: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Todo {
    pub text: String,
    /// Days from today; negative is late.
    pub due: Option<i64>,
    pub href: String,
    /// Its `ref`, to tick it off.
    pub id: String,
    pub person: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Letter {
    pub from: String,
    pub about: String,
    pub href: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Date {
    pub person: String,
    /// Birthday, Anniversary, or its own name.
    pub what: String,
    pub ahead: i64,
    pub turns: Option<i64>,
    pub href: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paper {
    pub title: String,
    pub person: Option<String>,
    pub kind: String,
    /// Days until it runs out.
    pub left: i64,
    pub href: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct New {
    pub title: String,
    pub site: String,
    pub href: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recording {
    pub name: String,
    pub seconds: f64,
    pub href: String,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The owner's own first name.
    pub name: String,
    pub day: Day0,
    /// Minutes after midnight, now.
    pub now: u32,
    /// There's a calendar to look in, so "nothing on" means something.
    pub calendars: bool,
    pub events: Vec<Event>,
    pub todos: Vec<Todo>,
    /// Asked of the owner in email, not on the list yet.
    pub asked: Vec<Todo>,
    pub done: Vec<Todo>,
    pub letters: Vec<Letter>,
    pub dates: Vec<Date>,
    pub papers: Vec<Paper>,
    pub noticed: Vec<String>,
    pub news: Vec<New>,
    pub recordings: Vec<Recording>,
    /// Who was heard in them, the most first.
    pub heard: Vec<String>,
    /// What came in, by kind, with how many: document, image, video, email.
    pub came: BTreeMap<String, usize>,
}

/// The briefing's own day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Day0(pub Day);

impl Default for Day0 {
    fn default() -> Day0 {
        Day0(Day(0))
    }
}

fn part<T: Default>(what: &str, r: std::result::Result<T, String>) -> T {
    r.unwrap_or_else(|e| {
        fusion_reads::logs::warning(&format!("briefing: {what} left out: {e}"));
        T::default()
    })
}

fn words<T>(r: Result<T>) -> std::result::Result<T, String> {
    r.map_err(|e| e.message)
}

fn has(st: &Store, table: &str) -> Result<bool> {
    Ok(db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[Py::Str(table.into())],
    )?
    .is_some())
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn minute(z: Tz, t: i64) -> u32 {
    use chrono::Timelike;
    let l = zone::local(z, t);
    l.hour() * 60 + l.minute()
}

fn events(
    home: &std::path::Path,
    z: Tz,
    today: Day,
    days: u64,
    me: &[String],
    names: &[String],
) -> std::result::Result<Vec<Event>, String> {
    let from = zone::day(&today.text()).ok_or("no such day")?;
    let now = zone::now();
    let ahead = |d: chrono::NaiveDate| (d - from).num_days();
    let mine = |g: &fusion_calendar::read::Guest| {
        me.iter().any(|m| m.eq_ignore_ascii_case(&g.email))
            || names.iter().any(|n| n.eq_ignore_ascii_case(&g.name))
    };
    Ok(calendars::on(home, z, from, zone::plus(from, days), me)?
        .into_iter()
        .map(|e| {
            let t = &e.time;
            let w = &t.what;
            Event {
                id: e.key(),
                title: w.title.clone(),
                ahead: ahead(t.first),
                start: (!t.all_day).then(|| minute(z, t.start)),
                end: (!t.all_day && t.end > t.start).then(|| minute(z, t.end)),
                from: t.start,
                to: t.end,
                last: ahead(t.last),
                place: if w.place.contains("://") {
                    String::new()
                } else {
                    w.place.clone()
                },
                link: w.link.clone(),
                // (an address isn't a name; and a hall full of people isn't company)
                with: if w.guests.len() > 12 {
                    Vec::new()
                } else {
                    w.guests
                        .iter()
                        .filter(|g| !mine(g) && !g.name.contains('@') && g.said != "declined")
                        .map(|g| g.name.clone())
                        .collect()
                },
                over: t.end <= now,
            }
        })
        .collect())
}

fn todo(v: &Value, today: Day) -> Todo {
    let href = v["source"]["href"]
        .as_str()
        .map_or_else(|| "/todos".to_string(), str::to_string);
    Todo {
        text: text(v, "text"),
        due: v["due"]
            .as_str()
            .and_then(Day::parse)
            .map(|d| d.0 - today.0),
        href,
        id: text(v, "ref"),
        person: v["person"].as_str().map(str::to_string),
    }
}

/// Letters from people the owner knows, not sent to a crowd, the newest first; one of each conversation.
fn letters(st: &Store, since: f64, me: &[String]) -> Result<Vec<Letter>> {
    if !has(st, "mail_inbox")? || !has(st, "mail_addresses")? {
        return Ok(Vec::new());
    }
    let mut seen = std::collections::HashSet::new();
    Ok(db::all(
        st,
        &format!(
            "SELECT i.id, i.subject, i.from_address, v.name AS person FROM mail_inbox i \
             JOIN mail_addresses a ON a.address = lower(i.from_address) JOIN voices v ON v.id = a.voice_id \
             WHERE i.dated >= ? AND i.bulk = 0 AND i.relevant = 1 AND {} ORDER BY i.dated DESC LIMIT 200",
            fusion_calendar::invites::received(st)?
        ),
        &[Py::Float(since)],
    )?
    .iter()
    .filter(|r| {
        let from = at(r, "from_address").to_str();
        !me.iter().any(|m| m.eq_ignore_ascii_case(&from))
    })
    .map(|r| {
        let s = |k: &str| match at(r, k) {
            Py::Str(t) => t.clone(),
            _ => String::new(),
        };
        let mut about = s("subject").trim().to_string();
        while let Some(rest) = ["re:", "fw:", "fwd:", "aw:"].iter().find_map(|p| {
            about
                .get(..p.len())
                .filter(|h| h.eq_ignore_ascii_case(p))
                .map(|_| about[p.len()..].trim().to_string())
        }) {
            about = rest;
        }
        Letter {
            from: s("person"),
            about,
            // (in Email, where it can be answered)
            href: i(at(r, "id")).map_or_else(|| "/inbox".into(), |id| format!("/inbox?id={id}")),
        }
    })
    .filter(|l| seen.insert((l.from.clone(), l.about.to_lowercase())))
    .collect())
}

/// Documents about to run out, on the days it's worth saying: a month, two weeks, a week, three days and a day before,
/// and on the day.
fn papers(st: &Store) -> Result<Vec<Paper>> {
    const SAID: [i64; 6] = [30, 14, 7, 3, 1, 0];
    Ok(fusion_papers::store::list(
        st,
        &fusion_papers::store::Filter {
            state: Some("filed".into()),
            due: true,
            ..Default::default()
        },
    )?
    .into_iter()
    .map(Value::Object)
    .filter_map(|p| {
        let left = p["days_left"].as_i64()?;
        SAID.contains(&left).then(|| Paper {
            title: text(&p, "title"),
            person: match p["people"].as_array().map(Vec::as_slice) {
                Some([one]) => one.as_str().map(str::to_string),
                _ => None,
            },
            kind: text(&p, "type_name"),
            left,
            href: "/papers".into(),
        })
    })
    .collect())
}

fn news(st: &Store, home: &std::path::Path, since: f64) -> Result<Vec<New>> {
    // (the Feeds page lists them, those only read there too; what was read already isn't new)
    if has(st, "feed_posts")? {
        return Ok(db::all(
            st,
            "SELECT id, title, site FROM feed_posts WHERE came >= ? AND read IS NULL ORDER BY dated DESC LIMIT 200",
            &[Py::Float(since)],
        )?
        .iter()
        .map(|r| New {
            title: at(r, "title").to_str(),
            site: at(r, "site").to_str(),
            href: format!("/feeds?post={}", i(at(r, "id")).unwrap_or(0)),
        })
        .collect());
    }
    if !has(st, "resources")? {
        return Ok(Vec::new());
    }
    let folder = format!(
        "{}{}",
        home.join("feeds").display(),
        std::path::MAIN_SEPARATOR
    );
    Ok(db::all(
        st,
        "SELECT id, COALESCE(NULLIF(title, ''), name) AS title, path FROM resources \
         WHERE first_seen >= ?1 AND parent_id IS NULL AND state = 'ok' AND substr(path, 1, length(?2)) = ?2 \
         ORDER BY COALESCE(dated, first_seen) DESC LIMIT 200",
        &[Py::Float(since), Py::Str(folder.clone())],
    )?
    .iter()
    .map(|r| {
        let path = at(r, "path").to_str();
        New {
            title: fusion_reads::notify::stem(&at(r, "title").to_str()),
            site: path
                .get(folder.len()..)
                .and_then(|p| p.split(std::path::MAIN_SEPARATOR).next())
                .unwrap_or("")
                .to_string(),
            href: format!("/resource/x{}", i(at(r, "id")).unwrap_or(0)),
        }
    })
    .collect())
}

/// What happened between two moments.
fn day(
    st: &Store,
    home: &std::path::Path,
    f: &mut Facts,
    from: f64,
    to: f64,
    names: &[String],
) -> Result<()> {
    let d = pycompat::to_json(&fusion_reads::day::day(st, from, to)?);
    let list = |k: &str| d[k].as_array().cloned().unwrap_or_default();
    f.recordings = list("recordings")
        .iter()
        .map(|r| Recording {
            name: fusion_reads::notify::stem(&text(r, "name")),
            seconds: r["duration"].as_f64().unwrap_or(0.0),
            href: text(r, "href"),
        })
        .collect();
    f.heard = list("people")
        .iter()
        .map(|p| text(p, "name"))
        .filter(|n| !names.iter().any(|m| m.eq_ignore_ascii_case(n)))
        .take(3)
        .collect();
    // (what the followed sites brought is said by itself, and so is what Fusion made)
    let feeds = home.join("feeds").display().to_string();
    for r in db::all(
        st,
        "SELECT kind, COUNT(*) AS n FROM resources WHERE first_seen >= ?1 AND first_seen < ?2 AND media_id IS NULL \
         AND parent_id IS NULL AND state = 'ok' AND kind != 'mailbox' AND COALESCE(origin, '') != 'made' \
         AND COALESCE(substr(path, 1, length(?3)), '') != ?3 GROUP BY kind",
        &[Py::Float(from), Py::Float(to), Py::Str(feeds)],
    )? {
        let n = usize::try_from(i(at(&r, "n")).unwrap_or(0)).unwrap_or(0);
        f.came.insert(at(&r, "kind").to_str(), n);
    }
    // (every email that came, not only those kept as files)
    if has(st, "mail_inbox")? {
        let n = db::one(
            st,
            &format!(
                "SELECT COUNT(*) AS n FROM mail_inbox i WHERE i.dated >= ?1 AND i.dated < ?2 AND {}",
                fusion_calendar::invites::received(st)?
            ),
            &[Py::Float(from), Py::Float(to)],
        )?
        .and_then(|r| i(at(&r, "n")))
        .unwrap_or(0);
        f.came
            .insert("email".into(), usize::try_from(n).unwrap_or(0));
    }
    Ok(())
}

/// Everything a briefing could say, for one part of the day. `me`: the owner's email addresses.
pub fn facts(
    api: &Arc<Api>,
    home: &std::path::Path,
    when: When,
    c: &Choices,
    me: &[String],
) -> Result<Facts> {
    let st = api.store()?;
    let z = zone::here();
    let today = fusion_catchup::store::today(&st)?;
    let names = fusion_datasets::source::owner_names(&*api.cfg()?);
    let mut f = Facts {
        name: names
            .first()
            .and_then(|n| n.split_whitespace().next())
            .unwrap_or("")
            .to_string(),
        day: Day0(today),
        now: minute(z, zone::now()),
        ..Facts::default()
    };
    let (from, to) = fusion_reads::day::bounds(&st, &today.text())?;
    // a morning looks back to the evening before
    let since = match when {
        When::Morning => from - 6.0 * 3600.0,
        When::Evening => from,
    };
    if c.has("calendar") {
        f.events = part("the calendar", events(home, z, today, 7, me, &names));
        f.calendars = !f.events.is_empty()
            || part("the calendar", calendars::list(home))
                .iter()
                .any(|c| c.on && c.brought());
    }
    if c.has("todos") || c.has("email") {
        let who = fusion_catchup::brief::who(&st, &names)?;
        let v = part(
            "to-dos",
            words(fusion_todos::gather::everything(
                &st,
                &who,
                today,
                when == When::Evening,
            )),
        );
        let all = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        if c.has("todos") {
            for t in all("todos") {
                if t["done"].is_null() {
                    f.todos.push(todo(&t, today));
                } else if t["done"].as_f64().is_some_and(|d| d >= from) && t["from"] != "notes" {
                    // (a box in a note doesn't say when it was ticked)
                    f.done.push(todo(&t, today));
                }
            }
        }
        if c.has("email") {
            f.asked = all("suggested")
                .iter()
                .filter(|t| {
                    t["from"] == "email" && t["source"]["at"].as_f64().is_some_and(|d| d >= since)
                })
                .map(|t| todo(t, today))
                .collect();
        }
    }
    if c.has("email") {
        f.letters = part("email", words(letters(&st, since, me)));
    }
    if c.has("birthdays") {
        f.dates = part(
            "birthdays",
            words(fusion_papers::days::list(
                &st,
                &fusion_papers::days::Filter {
                    days: Some(7),
                    ..Default::default()
                },
            )),
        )
        .iter()
        .map(|d| Date {
            person: text(d, "person"),
            what: text(d, "title"),
            ahead: d["in_days"].as_i64().unwrap_or(0),
            turns: d["turns"].as_i64(),
            href: format!("/birthdays/{}", d["id"]),
        })
        .collect();
    }
    if c.has("papers") && when == When::Morning {
        f.papers = part("documents", words(papers(&st)));
        f.noticed = part(
            "worth knowing",
            words(fusion_noticed::api::list(api)).map(|(all, said, _)| -> Vec<String> {
                all.iter()
                    .filter(|n| n.sure && said.get(&n.key).is_none_or(|s| s == "open"))
                    .map(|n| n.title.clone())
                    .collect()
            }),
        );
    }
    if c.has("news") {
        f.news = part("what you follow", words(news(&st, home, since)));
    }
    if c.has("day")
        && when == When::Evening
        && let Err(e) = day(&st, home, &mut f, from, to, &names)
    {
        fusion_reads::logs::warning(&format!("briefing: the day left out: {}", e.message));
    }
    Ok(f)
}
