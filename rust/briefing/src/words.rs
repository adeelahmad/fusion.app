//! A briefing in words. Every sentence is put together here from what was gathered, so it says no more than that: a
//! time is the event's, a name is the letter's. It's written to be heard, so times are said as people say them, and
//! each line says whom or what it's about before anything else.

use serde_json::{Value, json};

use fusion_catchup::when::Day;

use crate::choices::{Choices, When};
use crate::gather::{Date, Event, Facts, Paper, Todo};

/// Words said in a minute.
const A_MINUTE: usize = 150;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub say: String,
    /// To look at it: a name, a word beside it, its time, and where it opens.
    pub text: String,
    pub sub: String,
    pub time: String,
    pub href: String,
    /// A to-do's `ref`, to tick it off here.
    pub todo: Option<String>,
    /// A call's address.
    pub join: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub id: &'static str,
    pub title: &'static str,
    pub lead: String,
    pub lines: Vec<Line>,
    /// How many more there are than the lines say.
    pub more: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Briefing {
    pub when: When,
    pub day: Day,
    pub title: String,
    pub hello: String,
    pub sections: Vec<Section>,
    pub bye: String,
}

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn date(d: Day) -> String {
    let (_, m, n) = d.ymd();
    format!("{n} {}", MONTHS[(m - 1).clamp(0, 11) as usize])
}

fn weekday(d: Day) -> &'static str {
    DAYS[d.weekday().clamp(0, 6) as usize]
}

/// `9:30`, as it's shown.
fn shown(m: u32) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// `9:30 this morning`, or `in the morning` on another day.
fn clock(m: u32, today: bool) -> String {
    let (h, n) = (m / 60, m % 60);
    if (h, n) == (12, 0) {
        return "noon".into();
    }
    if (h, n) == (0, 0) {
        return "midnight".into();
    }
    let part = match (h, today) {
        (0..=3, _) => "at night",
        (4..=11, true) => "this morning",
        (4..=11, false) => "in the morning",
        (12..=17, true) => "this afternoon",
        (12..=17, false) => "in the afternoon",
        (18..=20, true) => "this evening",
        (_, true) => "tonight",
        (18..=20, false) => "in the evening",
        (_, false) => "at night",
    };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}:{n:02} {part}")
}

/// A number as it's said at the start of a sentence, or in it.
fn number(n: usize) -> String {
    const N: [&str; 13] = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven", "twelve",
    ];
    N.get(n).map_or_else(|| n.to_string(), ToString::to_string)
}

fn many(n: usize, one: &str, more: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { more })
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// `Ann, Tom and Maya`.
fn and(v: &[String]) -> String {
    match v {
        [] => String::new(),
        [a] => a.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// Some of a list, and how many more there are: `Ann, Tom and four others`.
fn few(v: &[String], most: usize, others: &str) -> String {
    if v.len() <= most + 1 {
        return and(v);
    }
    let mut some = v[..most].to_vec();
    some.push(format!("{} {others}", number(v.len() - most)));
    and(&some)
}

/// A link (`[@Ann](/people/Ann)`, as @ writes one) as its words, without the address.
fn unlinked(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((before, words, after)) = link(rest) {
        out.push_str(before);
        out.push_str(words.trim_start_matches('@'));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// What's before the first link of a line, its words, and what's after it.
fn link(s: &str) -> Option<(&str, &str, &str)> {
    let (head, tail) = s.split_once("](")?;
    let (before, words) = head.rsplit_once('[')?;
    let (_, after) = tail.split_once(')')?;
    Some((before, words, after))
}

/// Something others wrote, ready to be said: one line, no signs that are read out, not too long.
pub(crate) fn said(s: &str, most: usize) -> String {
    let mut out = String::new();
    for w in unlinked(s).split_whitespace() {
        // (an address isn't read out)
        if w.contains("://") || w.starts_with("www.") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(w.chars().map(|c| match c {
            '_' | '|' | '<' | '>' | '*' | '#' | '[' | ']' | '{' | '}' | '~' | '`' => ' ',
            c if c.is_control() => ' ',
            c => c,
        }));
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = out.trim_end_matches(['.', ',', ';', ':', ' ', '-', '–']);
    if out.chars().count() <= most {
        return out.to_string();
    }
    let cut: String = out.chars().take(most).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |x| x.0);
    cut.trim_end_matches([',', ';', ':', ' ', '-', '–'])
        .to_string()
}

/// A sentence: it ends with a stop, unless it ends already.
fn stop(s: &str) -> String {
    if s.is_empty() || s.ends_with(['.', '!', '?', '…', '؟', '۔']) {
        s.to_string()
    } else {
        format!("{s}.")
    }
}

/// The day something is on, from the briefing's own.
fn on_day(day: Day, ahead: i64) -> String {
    match ahead {
        0 => "today".into(),
        1 => "tomorrow".into(),
        2..=6 => format!("on {}", weekday(Day(day.0 + ahead))),
        _ => format!("on {}", date(Day(day.0 + ahead))),
    }
}

fn event(e: &Event, day: Day, today: bool, named_day: bool) -> Line {
    let title = said(&e.title, 90);
    let mut say = String::new();
    if named_day {
        say.push_str(&capital(&on_day(day, e.ahead.max(0))));
        say.push_str(", ");
    }
    match e.start.filter(|_| e.ahead >= 0) {
        Some(m) => {
            let at = clock(m, today);
            if named_day {
                say.push_str(&format!("{title} at {at}"));
            } else {
                say.push_str(&format!("At {at}, {title}"));
            }
        }
        None if e.last > e.ahead.max(0) => {
            let until = on_day(day, e.last);
            let until = until.strip_prefix("on ").unwrap_or(&until);
            say.push_str(&format!("{title}, until {until}"));
        }
        None if named_day => say.push_str(&title),
        None => say.push_str(&format!("{title}, all day")),
    }
    if !e.with.is_empty() {
        say.push_str(&format!(", with {}", few(&e.with, 3, "others")));
    }
    let place = said(&e.place, 80);
    if !place.is_empty() {
        say.push_str(&format!(". It's at {place}"));
    }
    let mut sub = Vec::new();
    if !e.with.is_empty() {
        sub.push(few(&e.with, 3, "others"));
    }
    if !e.place.is_empty() {
        sub.push(e.place.clone());
    }
    Line {
        say: stop(&say),
        text: e.title.clone(),
        sub: sub.join(" · "),
        time: match (e.start, e.end) {
            _ if e.ahead < 0 => String::new(),
            (Some(a), Some(b)) => format!("{} – {}", shown(a), shown(b)),
            (Some(a), None) => shown(a),
            _ => String::new(),
        },
        href: format!("/calendar?day={}", Day(day.0 + e.ahead.max(0)).text()),
        todo: None,
        join: e.link.clone(),
    }
}

/// Two things at once: the first pair.
fn clash(events: &[&Event]) -> Option<String> {
    let timed: Vec<&&Event> = events.iter().filter(|e| e.start.is_some()).collect();
    timed.windows(2).find_map(|w| {
        (w[1].from < w[0].to).then(|| {
            format!(
                "{} and {} are at the same time.",
                said(&w[0].title, 60),
                said(&w[1].title, 60)
            )
        })
    })
}

fn todo(t: &Todo, sub: String, say: Option<String>) -> Line {
    let text = said(&t.text, 140);
    Line {
        say: say.unwrap_or_else(|| stop(&capital(&text))),
        text: t.text.clone(),
        sub,
        href: t.href.clone(),
        todo: Some(t.id.clone()),
        ..Line::default()
    }
}

fn ordinal(n: i64) -> String {
    let end = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

fn birthday(d: &Date, day: Day) -> Line {
    let whose = format!("{}'s", d.person);
    let when = on_day(day, d.ahead);
    let what = match (d.what.as_str(), d.turns) {
        ("Birthday", Some(n)) => format!("{} birthday", ordinal(n)),
        ("Birthday", None) => "birthday".into(),
        ("Anniversary", Some(n)) => format!("{} anniversary", ordinal(n)),
        ("Anniversary", None) => "anniversary".into(),
        (other, _) => other.to_string(),
    };
    Line {
        say: match d.ahead {
            0 => format!("Today is {whose} {what}."),
            1 => format!("Tomorrow is {whose} {what}."),
            _ => format!("{whose} {what} is {when}."),
        },
        text: d.person.clone(),
        sub: format!("{}, {when}", capital(&what)),
        href: d.href.clone(),
        ..Line::default()
    }
}

fn paper(p: &Paper, day: Day) -> Line {
    let kind = p.kind.to_lowercase();
    let what = match (&p.person, kind.is_empty()) {
        (Some(w), false) => format!("{w}'s {kind}"),
        _ => said(&p.title, 80),
    };
    let when = match p.left {
        0 => "today".into(),
        1 => "tomorrow".into(),
        n if n <= 7 => format!("in {} days, {}", number(n as usize), on_day(day, n)),
        n => format!("in {n} days, on {}", date(Day(day.0 + n))),
    };
    Line {
        say: format!("{} runs out {when}.", capital(&what)),
        text: p.title.clone(),
        sub: format!("Runs out {}", date(Day(day.0 + p.left))),
        href: p.href.clone(),
        ..Line::default()
    }
}

fn section_todos(f: &Facts, when: When, most: usize) -> Option<Section> {
    let day = f.day.0;
    let of = |k: &dyn Fn(i64) -> bool| -> Vec<&Todo> {
        f.todos.iter().filter(|t| t.due.is_some_and(k)).collect()
    };
    let late = of(&|d| d < 0);
    let today = of(&|d| d == 0);
    let other: Vec<&Todo> = f.todos.iter().filter(|t| t.due.is_none()).collect();
    let mut lines = Vec::new();
    // (late since long ago isn't news every morning: the newest late ones are said, the rest counted)
    let mut late_said: Vec<&&Todo> = late.iter().rev().collect();
    late_said.truncate(most);
    let ago = |t: &Todo| {
        let n = -t.due.unwrap_or(0);
        if n == 1 {
            "Due yesterday".to_string()
        } else {
            format!("Due {}", date(Day(day.0 - n)))
        }
    };
    let mut lead = match (today.len(), late.len(), when) {
        (0, 0, When::Morning) if other.is_empty() => return None,
        (0, 0, When::Morning) => "Nothing on your list is due today.".to_string(),
        (0, 0, When::Evening) => return None,
        (0, l, _) => format!(
            "{} on your list {} late.",
            capital(&many(l, "thing", "things")),
            if l == 1 { "is" } else { "are" }
        ),
        (t, 0, When::Morning) => format!(
            "{} on your list {} due today.",
            capital(&many(t, "thing", "things")),
            if t == 1 { "is" } else { "are" }
        ),
        (t, 0, When::Evening) => format!(
            "{} due today {} still open.",
            capital(&many(t, "thing", "things")),
            if t == 1 { "is" } else { "are" }
        ),
        (t, l, _) => format!(
            "{} on your list {} due today, and {} late.",
            capital(&many(t, "thing", "things")),
            if t == 1 { "is" } else { "are" },
            if l == 1 {
                "one is".into()
            } else {
                format!("{} are", number(l))
            },
        ),
    };
    for t in today.iter().take(most) {
        lines.push(todo(t, "Due today".into(), None));
    }
    for (n, t) in late_said.iter().enumerate() {
        let text = said(&t.text, 140);
        let say = (n == 0 && !today.is_empty()).then(|| format!("And late, {}", stop(&text)));
        lines.push(todo(t, ago(t), say));
    }
    let mut left = (today.len() + late.len()).saturating_sub(lines.len());
    if when == When::Morning && lines.len() < most && !other.is_empty() {
        let room = (most - lines.len()).min(3);
        for (n, t) in other.iter().take(room).enumerate() {
            let text = said(&t.text, 140);
            let say = (n == 0).then(|| {
                if today.is_empty() && late.is_empty() {
                    format!("When you have a moment, {}", stop(&text))
                } else {
                    format!("With no day on it, {}", stop(&text))
                }
            });
            lines.push(todo(t, String::new(), say));
        }
        left += other.len().saturating_sub(room);
    }
    if left > 0 && when == When::Morning {
        lead = format!("{lead} I'll name a few.");
    }
    Some(Section {
        id: "todos",
        title: if when == When::Morning {
            "To do"
        } else {
            "Still open"
        },
        lead,
        lines,
        more: left,
    })
}

fn section_email(f: &Facts, when: When, most: usize) -> Option<Section> {
    let day = f.day.0;
    let mut lines: Vec<Line> = f
        .letters
        .iter()
        .take(most)
        .map(|l| {
            let about = said(&l.about, 100);
            Line {
                say: if about.is_empty() {
                    format!("{} wrote.", l.from)
                } else {
                    format!("{}, about {}", l.from, stop(&about))
                },
                text: l.from.clone(),
                sub: l.about.clone(),
                href: l.href.clone(),
                ..Line::default()
            }
        })
        .collect();
    let more = f.letters.len().saturating_sub(lines.len());
    for t in f.asked.iter().take(most.min(3)) {
        let who = t.person.clone().unwrap_or_default();
        lines.push(Line {
            say: format!(
                "It looks like something is asked of you. {}",
                stop(&said(&t.text, 140))
            ),
            text: t.text.clone(),
            sub: match (who.is_empty(), t.due) {
                (false, Some(d)) => format!("{who}, {}", on_day(day, d)),
                (false, None) => format!("Asked by {who}"),
                _ => String::new(),
            },
            href: t.href.clone(),
            ..Line::default()
        });
    }
    if lines.is_empty() {
        return None;
    }
    let people: std::collections::BTreeSet<&str> =
        f.letters.iter().map(|l| l.from.as_str()).collect();
    let n = people.len();
    let since = if when == When::Morning {
        "since yesterday evening"
    } else {
        "today"
    };
    Some(Section {
        id: "email",
        title: "Email",
        lead: if n == 0 {
            String::new()
        } else {
            format!(
                "{} you know wrote to you {since}.",
                capital(&many(n, "person", "people"))
            )
        },
        lines,
        more,
    })
}

fn section_news(f: &Facts, most: usize) -> Option<Section> {
    if f.news.is_empty() {
        return None;
    }
    // one of each site first, so a busy one doesn't take all the room
    let mut seen = std::collections::HashSet::new();
    let (mut first, rest): (Vec<_>, Vec<_>) = f.news.iter().partition(|n| seen.insert(&n.site));
    first.extend(rest);
    let lines: Vec<Line> = first
        .iter()
        .take(most.min(8))
        .map(|n| Line {
            say: if n.site.is_empty() {
                stop(&said(&n.title, 140))
            } else {
                format!("From {}, {}", said(&n.site, 60), stop(&said(&n.title, 140)))
            },
            text: n.title.clone(),
            sub: n.site.clone(),
            href: n.href.clone(),
            ..Line::default()
        })
        .collect();
    Some(Section {
        id: "news",
        title: "What you follow",
        lead: format!(
            "{} new from what you follow.",
            capital(&many(f.news.len(), "thing is", "things are"))
        ),
        more: f.news.len().saturating_sub(lines.len()),
        lines,
    })
}

fn section_day(f: &Facts, most: usize) -> Option<Section> {
    let mut lines = Vec::new();
    let was: Vec<&Event> = f
        .events
        .iter()
        .filter(|e| e.ahead <= 0 && e.over && e.start.is_some())
        .collect();
    if !was.is_empty() {
        let names: Vec<String> = was.iter().map(|e| said(&e.title, 60)).collect();
        lines.push(Line {
            say: format!(
                "You had {} on. {}",
                many(was.len(), "thing", "things"),
                stop(&few(&names, most, "more"))
            ),
            text: few(
                &was.iter().map(|e| e.title.clone()).collect::<Vec<_>>(),
                most,
                "more",
            ),
            sub: "In your calendar".into(),
            href: format!("/calendar?day={}", f.day.0.text()),
            ..Line::default()
        });
    }
    if !f.recordings.is_empty() {
        let secs: f64 = f.recordings.iter().map(|r| r.seconds).sum();
        let mins = (secs / 60.0).round() as usize;
        let long = match (mins / 60, mins % 60) {
            (0, 0) => String::new(),
            (0, m) => format!(", {} in all", many(m, "minute", "minutes")),
            (h, 0) => format!(", {} in all", many(h, "hour", "hours")),
            (h, m) => format!(
                ", {} and {} in all",
                many(h, "hour", "hours"),
                many(m, "minute", "minutes")
            ),
        };
        let heard = if f.heard.is_empty() {
            String::new()
        } else {
            format!(" {} came up.", and(&f.heard))
        };
        let n = f.recordings.len();
        lines.push(Line {
            say: format!(
                "{} {} in Fusion{long}.{heard}",
                capital(&many(n, "recording", "recordings")),
                if n == 1 { "is" } else { "are" }
            ),
            text: capital(&many(n, "recording", "recordings")),
            sub: few(
                &f.recordings
                    .iter()
                    .map(|r| r.name.clone())
                    .collect::<Vec<_>>(),
                2,
                "more",
            ),
            href: match f.recordings.as_slice() {
                [one] => one.href.clone(),
                _ => "/day".into(),
            },
            ..Line::default()
        });
    }
    let n = |k: &str| f.came.get(k).copied().unwrap_or(0);
    let kinds: Vec<String> = [
        ("image", "picture", "pictures"),
        ("video", "video", "videos"),
        ("document", "document", "documents"),
        ("email", "email", "emails"),
    ]
    .iter()
    .filter(|(k, _, _)| n(k) > 0)
    .map(|(k, one, more)| many(n(k), one, more))
    .collect();
    if !kinds.is_empty() {
        lines.push(Line {
            say: format!("{} came in.", capital(&and(&kinds))),
            text: capital(&and(&kinds)),
            sub: "Came in".into(),
            href: "/day".into(),
            ..Line::default()
        });
    }
    (!lines.is_empty()).then_some(Section {
        id: "day",
        title: "Your day",
        lead: String::new(),
        lines,
        more: 0,
    })
}

fn section_done(f: &Facts, most: usize) -> Option<Section> {
    if f.done.is_empty() {
        return None;
    }
    let n = f.done.len();
    Some(Section {
        id: "done",
        title: "Done",
        lead: format!("You ticked off {} today.", many(n, "thing", "things")),
        lines: f
            .done
            .iter()
            .take(most)
            .map(|t| Line {
                todo: None,
                ..todo(t, String::new(), None)
            })
            .collect(),
        more: n.saturating_sub(most),
    })
}

fn section_today(f: &Facts, most: usize) -> Option<Section> {
    let day = f.day.0;
    let on: Vec<&Event> = f
        .events
        .iter()
        .filter(|e| e.ahead <= 0 && !e.over)
        .collect();
    let timed: Vec<&Event> = on
        .iter()
        .copied()
        .filter(|e| e.start.is_some() && e.ahead == 0)
        .collect();
    if on.is_empty() {
        let over = f.events.iter().any(|e| e.ahead <= 0);
        return f.calendars.then(|| Section {
            id: "calendar",
            title: "Today",
            lead: if over {
                "Nothing more is in your calendar today.".into()
            } else {
                "Your calendar is clear today.".into()
            },
            ..Section::default()
        });
    }
    let started = timed
        .first()
        .is_some_and(|e| e.start.is_some_and(|m| m <= f.now));
    let mut lead = match (timed.len(), timed.first().and_then(|e| e.start)) {
        (0, _) => String::new(),
        (1, _) => "You have one thing on today.".into(),
        (n, Some(m)) if !started => format!(
            "You have {} things on today, the first at {}.",
            number(n),
            clock(m, true)
        ),
        (n, _) => format!("You have {} things on today.", number(n)),
    };
    if let Some(c) = clash(&timed) {
        lead = format!("{lead} {c}");
    }
    let shown = most.max(3) * 2;
    Some(Section {
        id: "calendar",
        title: "Today",
        lead,
        lines: on
            .iter()
            .take(shown)
            .map(|e| event(e, day, true, false))
            .collect(),
        more: on.len().saturating_sub(shown),
    })
}

fn section_tomorrow(f: &Facts, most: usize) -> Option<Section> {
    let day = f.day.0;
    let on: Vec<&Event> = f
        .events
        .iter()
        .filter(|e| e.ahead == 1 || (e.ahead < 1 && e.last >= 1 && e.start.is_none()))
        .collect();
    let due: Vec<&Todo> = f.todos.iter().filter(|t| t.due == Some(1)).collect();
    if on.is_empty() && due.is_empty() {
        return f.calendars.then(|| Section {
            id: "tomorrow",
            title: "Tomorrow",
            lead: "Your calendar is clear tomorrow.".into(),
            ..Section::default()
        });
    }
    let timed: Vec<&Event> = on.iter().copied().filter(|e| e.start.is_some()).collect();
    let mut lead = match timed.first().and_then(|e| e.start) {
        Some(m) if timed.len() > 1 => format!(
            "Tomorrow you have {} things on, the first at {}.",
            number(timed.len()),
            clock(m, false)
        ),
        _ => "Tomorrow.".into(),
    };
    if let Some(c) = clash(&timed) {
        lead = format!("{lead} {c}");
    }
    let shown = most.max(3) * 2;
    let mut lines: Vec<Line> = on
        .iter()
        .take(shown)
        .map(|e| event(e, day, false, false))
        .collect();
    for (n, t) in due.iter().take(most).enumerate() {
        let say = (n == 0).then(|| format!("Due tomorrow, {}", stop(&said(&t.text, 140))));
        lines.push(todo(t, "Due tomorrow".into(), say));
    }
    Some(Section {
        id: "tomorrow",
        title: "Tomorrow",
        lead,
        lines,
        more: on.len().saturating_sub(shown) + due.len().saturating_sub(most),
    })
}

fn section_week(f: &Facts, most: usize) -> Option<Section> {
    let day = f.day.0;
    let on: Vec<&Event> = f
        .events
        .iter()
        .filter(|e| (2..=7).contains(&e.ahead))
        .collect();
    let due: Vec<&Todo> = f
        .todos
        .iter()
        .filter(|t| t.due.is_some_and(|d| (2..=7).contains(&d)))
        .collect();
    if on.is_empty() && due.is_empty() {
        return None;
    }
    let mut lines: Vec<Line> = on
        .iter()
        .take(most)
        .map(|e| {
            let l = event(e, day, false, true);
            Line {
                time: [capital(weekday(Day(day.0 + e.ahead))), l.time.clone()]
                    .join(" ")
                    .trim()
                    .to_string(),
                ..l
            }
        })
        .collect();
    for t in due.iter().take(most.min(5)) {
        let when = on_day(day, t.due.unwrap_or(0));
        lines.push(todo(
            t,
            format!("Due {when}"),
            Some(format!("Due {when}, {}", stop(&said(&t.text, 140)))),
        ));
    }
    Some(Section {
        id: "week",
        title: "The week ahead",
        lead: "Later this week.".into(),
        more: (on.len() + due.len()).saturating_sub(lines.len()),
        lines,
    })
}

fn section_dates(f: &Facts, when: When) -> Option<Section> {
    let lines: Vec<Line> = f
        .dates
        .iter()
        .filter(|d| when == When::Evening || matches!(d.ahead, 0..=3 | 7))
        .filter(|d| when == When::Morning || d.ahead > 0)
        .map(|d| birthday(d, f.day.0))
        .collect();
    (!lines.is_empty()).then_some(Section {
        id: "birthdays",
        title: "Birthdays",
        lead: String::new(),
        lines,
        more: 0,
    })
}

fn section_papers(f: &Facts, most: usize) -> Option<Section> {
    let mut lines: Vec<Line> = f
        .papers
        .iter()
        .take(most)
        .map(|p| paper(p, f.day.0))
        .collect();
    lines.extend(f.noticed.iter().take(most.min(3)).map(|n| Line {
        say: stop(&said(n, 200)),
        text: n.clone(),
        href: "/noticed".into(),
        ..Line::default()
    }));
    (!lines.is_empty()).then_some(Section {
        id: "papers",
        title: "Worth knowing",
        lead: "Worth knowing.".into(),
        lines,
        more: 0,
    })
}

/// The briefing.
pub fn tell(f: &Facts, when: When, c: &Choices) -> Briefing {
    let day = f.day.0;
    let most = c.most();
    let sections: Vec<Section> = match when {
        When::Morning => vec![
            section_today(f, most),
            section_dates(f, when),
            section_todos(f, when, most),
            section_email(f, when, most),
            section_papers(f, most),
            section_news(f, most),
        ],
        When::Evening => vec![
            section_day(f, most),
            section_done(f, most),
            section_email(f, when, most),
            section_news(f, most),
            section_todos(f, when, most),
            section_tomorrow(f, most),
            section_dates(f, when),
            section_week(f, most),
        ],
    }
    .into_iter()
    .flatten()
    .filter(|s| match s.id {
        "tomorrow" => c.has("calendar") || c.has("todos"),
        id => c.has(id) || matches!(id, "done" | "week"),
    })
    .collect();
    let quiet = sections.iter().all(|s| s.lines.is_empty());
    let name = if f.name.is_empty() {
        String::new()
    } else {
        format!(", {}", f.name)
    };
    let on = format!("{}, {}", weekday(day), date(day));
    let (hello, bye) = match when {
        When::Morning => (
            format!("Good morning{name}. It's {on}."),
            if quiet {
                "Nothing needs you today. Enjoy it."
            } else {
                "That's your morning. Have a good day."
            },
        ),
        // (looked at before the evening has come)
        When::Evening if (12 * 60..17 * 60).contains(&f.now) => (
            format!(
                "Good afternoon{name}. Here's how {} has gone so far, and what's next.",
                weekday(day)
            ),
            if quiet {
                "It's a quiet day, and nothing is waiting."
            } else {
                "That's everything so far."
            },
        ),
        When::Evening => (
            format!(
                "Good evening{name}. Here's how {} went, and what's next.",
                weekday(day)
            ),
            if quiet {
                "It was a quiet day, and nothing is waiting. Good night."
            } else {
                "That's everything. Good night."
            },
        ),
    };
    Briefing {
        when,
        day,
        title: format!(
            "{} briefing, {on}",
            if when == When::Morning {
                "Morning"
            } else {
                "Evening"
            }
        ),
        hello,
        sections,
        bye: bye.into(),
    }
}

impl Section {
    fn say(&self) -> String {
        let mut out: Vec<&str> = vec![self.lead.as_str()];
        out.extend(self.lines.iter().map(|l| l.say.as_str()));
        let mut out = out
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if self.more > 0 {
            out.push_str(&format!(
                " There {} more in Fusion.",
                if self.more == 1 {
                    "is one".into()
                } else {
                    format!("are {}", number(self.more))
                }
            ));
        }
        out
    }
}

impl Briefing {
    /// As one voice says it, a paragraph for each part.
    pub fn text(&self) -> String {
        let mut out = vec![self.hello.clone()];
        out.extend(self.sections.iter().map(Section::say));
        out.push(self.bye.clone());
        out.retain(|p| !p.is_empty());
        out.join("\n\n")
    }

    /// As two voices say it, taking turns: `Name: words`.
    pub fn script(&self, a: &str, b: &str) -> String {
        let mut out = vec![format!("{a}: {}", self.hello)];
        let mut turn = 1;
        for s in &self.sections {
            let who = |t: usize| if t.is_multiple_of(2) { a } else { b };
            // a long part is shared: one starts it, the other goes on
            if s.lines.len() > 3 && !s.lead.is_empty() {
                out.push(format!("{}: {}", who(turn), s.lead));
                turn += 1;
                let rest = Section {
                    lead: String::new(),
                    ..s.clone()
                };
                out.push(format!("{}: {}", who(turn), rest.say()));
            } else {
                out.push(format!("{}: {}", who(turn), s.say()));
            }
            turn += 1;
        }
        out.push(format!(
            "{}: {}",
            if turn.is_multiple_of(2) { a } else { b },
            self.bye
        ));
        out.join("\n")
    }

    /// About how long it takes to hear, in seconds.
    pub fn seconds(&self, pace: f64) -> u64 {
        let words = self.text().split_whitespace().count();
        (words as f64 * 60.0 / A_MINUTE as f64 / pace.clamp(0.5, 2.0)).round() as u64
    }

    /// In a few words, for a notification: how many things are on and to do, none of them named.
    pub fn short(&self) -> String {
        let n = |id: &str| {
            self.sections
                .iter()
                .find(|s| s.id == id)
                .map_or(0, |s| s.lines.len() + s.more)
        };
        let mut parts = Vec::new();
        let (on, word) = match self.when {
            When::Morning => (n("calendar"), "on today"),
            When::Evening => (n("tomorrow"), "tomorrow"),
        };
        if on > 0 {
            parts.push(format!("{} {word}", many(on, "thing", "things")));
        }
        if n("todos") > 0 {
            parts.push(format!("{} to do", number(n("todos"))));
        }
        if n("email") > 0 {
            parts.push(format!(
                "{} from people you know",
                many(n("email"), "email", "emails")
            ));
        }
        if parts.is_empty() {
            "A quiet one.".into()
        } else {
            format!("{}.", capital(&and(&parts)))
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "when": self.when.name(),
            "day": self.day.text(),
            "title": self.title,
            "hello": self.hello,
            "bye": self.bye,
            "short": self.short(),
            "sections": self.sections.iter().map(|s| json!({
                "id": s.id, "title": s.title, "lead": s.lead, "more": s.more,
                "items": s.lines.iter().map(|l| json!({
                    "text": l.text, "sub": l.sub, "time": l.time, "href": l.href, "say": l.say,
                    "todo": l.todo, "join": l.join,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "text": self.text(),
        })
    }
}
