//! An event's iCalendar text, changed line by line. What Fusion doesn't know (another program's own lines, its
//! reminders, a conference) goes back to where it came from exactly as it was: only the lines that change are written.

use std::str::FromStr;

use calcard::common::timezone::Tz as AnyTz;
use chrono::{Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};

use crate::zone::{self, Tz};

/// A component (`VCALENDAR`, `VEVENT`…): its lines, whole ones, and what's in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub name: String,
    pub lines: Vec<String>,
    pub parts: Vec<Part>,
}

/// Where a line's value starts: after the first `:` that isn't in quotes.
fn colon(l: &str) -> Option<usize> {
    let mut quoted = false;
    l.char_indices()
        .find(|(_, c)| {
            quoted ^= *c == '"';
            *c == ':' && !quoted
        })
        .map(|(i, _)| i)
}

pub fn name(l: &str) -> &str {
    l.split([':', ';']).next().unwrap_or_default()
}

pub fn value(l: &str) -> &str {
    colon(l).map_or("", |i| &l[i + 1..])
}

/// A parameter of a line, without its quotes.
pub fn param<'a>(l: &'a str, which: &str) -> Option<&'a str> {
    let head = &l[..colon(l)?];
    let mut quoted = false;
    head.split(|c: char| {
        quoted ^= c == '"';
        c == ';' && !quoted
    })
    .skip(1)
    .filter_map(|p| p.split_once('='))
    .find(|(k, _)| k.eq_ignore_ascii_case(which))
    .map(|(_, v)| v.trim_matches('"'))
}

/// A line with one of its parameters set, and the rest as they were.
pub fn with_param(l: &str, which: &str, to: &str) -> String {
    let Some(i) = colon(l) else {
        return l.to_string();
    };
    let mut quoted = false;
    let mut out: Vec<String> = l[..i]
        .split(|c: char| {
            quoted ^= c == '"';
            c == ';' && !quoted
        })
        .filter(|p| {
            !p.split_once('=')
                .is_some_and(|(k, _)| k.eq_ignore_ascii_case(which))
        })
        .map(str::to_string)
        .collect();
    out.push(format!("{which}={to}"));
    format!("{}{}", out.join(";"), &l[i..])
}

/// Text as iCalendar writes it.
pub fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\n")
        .replace('\n', "\\n")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// The other way.
pub fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (c, c == '\\') {
            (_, true) => match it.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(x) => out.push(x),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

/// A line of iCalendar, broken at 75 bytes as the format asks.
pub fn put(out: &mut String, l: &str) {
    let mut n = 0;
    for c in l.chars() {
        if n + c.len_utf8() > 74 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(c);
        n += c.len_utf8();
    }
    out.push_str("\r\n");
}

/// The first calendar in a text; None when there isn't a whole one.
pub fn parse(raw: &str) -> Option<Part> {
    let mut lines: Vec<String> = Vec::new();
    for l in raw.trim_start_matches('\u{feff}').split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        match (l.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ if l.is_empty() => {}
            _ => lines.push(l.to_string()),
        }
    }
    let mut open: Vec<Part> = Vec::new();
    for l in lines {
        if name(&l).eq_ignore_ascii_case("BEGIN") {
            if open.len() > 8 {
                return None;
            }
            open.push(Part {
                name: value(&l).trim().to_uppercase(),
                ..Part::default()
            });
        } else if name(&l).eq_ignore_ascii_case("END") {
            let done = open.pop()?;
            match open.last_mut() {
                Some(up) => up.parts.push(done),
                None if done.name == "VCALENDAR" => return Some(done),
                None => {}
            }
        } else if let Some(p) = open.last_mut() {
            p.lines.push(l);
        }
    }
    None
}

impl Part {
    pub fn new(name: &str) -> Part {
        Part {
            name: name.into(),
            ..Part::default()
        }
    }

    fn print(&self, out: &mut String) {
        put(out, &format!("BEGIN:{}", self.name));
        for l in &self.lines {
            put(out, l);
        }
        for p in &self.parts {
            p.print(out);
        }
        put(out, &format!("END:{}", self.name));
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        self.print(&mut out);
        out
    }

    pub fn line(&self, which: &str) -> Option<&str> {
        let is = |l: &&String| name(l).eq_ignore_ascii_case(which);
        self.lines.iter().find(is).map(String::as_str)
    }

    pub fn all<'a>(&'a self, which: &'a str) -> impl Iterator<Item = &'a str> {
        self.lines
            .iter()
            .filter(move |l| name(l).eq_ignore_ascii_case(which))
            .map(String::as_str)
    }

    /// The words of a text line.
    pub fn words(&self, which: &str) -> String {
        self.line(which)
            .map(|l| unesc(value(l)))
            .unwrap_or_default()
    }

    pub fn drop(&mut self, which: &str) {
        self.lines.retain(|l| !name(l).eq_ignore_ascii_case(which));
    }

    /// Puts a line where the first of its name was; with nothing, takes it away.
    pub fn set(&mut self, which: &str, to: Option<String>) {
        let at = self
            .lines
            .iter()
            .position(|l| name(l).eq_ignore_ascii_case(which));
        self.drop(which);
        if let Some(l) = to {
            self.lines
                .insert(at.unwrap_or(self.lines.len()).min(self.lines.len()), l);
        }
    }

    /// A text line, or none when there are no words.
    pub fn say(&mut self, which: &str, words: &str) {
        self.set(
            which,
            (!words.is_empty()).then(|| format!("{which}:{}", esc(words))),
        );
    }
}

/// The time zone a line names, as iCalendar or Outlook writes it.
pub fn zone_named(tzid: &str) -> Option<Tz> {
    match AnyTz::from_str(tzid).ok()?.to_resolved()? {
        AnyTz::Tz(z) => Some(z),
        _ => None,
    }
}

/// The moment a day or a time written in a calendar is, seconds since 1970; a day is its start here.
pub fn moment(value: &str, tzid: Option<&str>, here: Tz) -> Option<i64> {
    let v = value.trim();
    if v.len() == 8 {
        return Some(zone::start_of(
            here,
            NaiveDate::parse_from_str(v, "%Y%m%d").ok()?,
        ));
    }
    let t = naive(v)?;
    if v.ends_with(['Z', 'z']) {
        return Some(t.and_utc().timestamp());
    }
    Some(zone::moment(tzid.and_then(zone_named).unwrap_or(here), t))
}

fn naive(v: &str) -> Option<NaiveDateTime> {
    let bare = v.trim_end_matches(['Z', 'z']);
    ["%Y%m%dT%H%M%S", "%Y%m%dT%H%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(bare, f).ok())
}

/// [`moment`] of a whole line.
pub fn moment_of(l: &str, here: Tz) -> Option<i64> {
    moment(value(l), param(l, "TZID"), here)
}

/// A day or a time written in a calendar, so much later.
pub fn later(value: &str, by: chrono::TimeDelta) -> Option<String> {
    let v = value.trim();
    if v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        let days = u64::try_from(by.num_days().abs()).unwrap_or(0);
        let to = if by.num_seconds() < 0 {
            zone::less(d, days)
        } else {
            zone::plus(d, days)
        };
        return Some(to.format("%Y%m%d").to_string());
    }
    let z = if v.ends_with(['Z', 'z']) { "Z" } else { "" };
    Some(format!("{}{z}", (naive(v)? + by).format("%Y%m%dT%H%M%S")))
}

/// How an event writes its times: as days, or in a time zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Days,
    In(Tz),
}

/// The form of an event's own start. A time in UTC, or in a zone nobody knows the name of, is written where the owner is.
pub fn form(event: &Part, here: Tz) -> Form {
    let Some(l) = event.line("DTSTART") else {
        return Form::In(here);
    };
    if value(l).trim().len() == 8 {
        return Form::Days;
    }
    Form::In(param(l, "TZID").and_then(zone_named).unwrap_or(here))
}

/// A line for a moment: `DTSTART;TZID=Europe/London:20270104T090000`.
pub fn when(which: &str, f: Form, here: Tz, t: i64) -> String {
    match f {
        Form::Days => format!(
            "{which};VALUE=DATE:{}",
            zone::local(here, t).format("%Y%m%d")
        ),
        Form::In(Tz::UTC) => format!(
            "{which}:{}",
            zone::local(Tz::UTC, t).format("%Y%m%dT%H%M%SZ")
        ),
        Form::In(z) => format!(
            "{which};TZID={}:{}",
            z.name(),
            zone::local(z, t).format("%Y%m%dT%H%M%S")
        ),
    }
}

fn offset(z: Tz, t: i64) -> i64 {
    zone::local(z, t).and_utc().timestamp() - t
}

fn hhmm(secs: i64) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let m = secs.abs() / 60;
    format!("{sign}{:02}{:02}", m / 60, m % 60)
}

/// The `VTIMEZONE` a calendar that uses a zone has to have: how its clocks change, from the year of `t` on.
fn zone_part(z: Tz, t: i64) -> Part {
    let mut out = Part::new("VTIMEZONE");
    out.lines.push(format!("TZID:{}", z.name()));
    let year = zone::local(z, t).year();
    let from = Utc
        .with_ymd_and_hms(year, 1, 1, 0, 0, 0)
        .single()
        .map_or(t, |d| d.timestamp());
    let mut at = from;
    let mut changes = Vec::new();
    while at < from + 366 * 86_400 {
        let next = at + 86_400;
        if offset(z, at) != offset(z, next) {
            // (the second the clocks change)
            let (mut a, mut b) = (at, next);
            while b - a > 1 {
                let m = a + (b - a) / 2;
                if offset(z, m) == offset(z, at) {
                    a = m;
                } else {
                    b = m;
                }
            }
            changes.push((b, offset(z, at), offset(z, next)));
        }
        at = next;
    }
    if changes.is_empty() {
        let o = hhmm(offset(z, from));
        let mut p = Part::new("STANDARD");
        p.lines = vec![
            "DTSTART:19700101T000000".into(),
            format!("TZOFFSETFROM:{o}"),
            format!("TZOFFSETTO:{o}"),
        ];
        out.parts.push(p);
    }
    for (b, was, is) in changes.into_iter().take(2) {
        // (written in the time the clocks showed before they changed)
        let Some(l) = chrono::DateTime::from_timestamp(b + was, 0).map(|d| d.naive_utc()) else {
            continue;
        };
        let last = zone::plus(l.date(), 7).month() != l.month();
        let nth = if last {
            -1
        } else {
            (i64::from(l.day()) - 1) / 7 + 1
        };
        let day = &l.weekday().to_string().to_uppercase()[..2];
        let mut p = Part::new(if is > was { "DAYLIGHT" } else { "STANDARD" });
        p.lines = vec![
            format!("DTSTART:{}", l.format("%Y%m%dT%H%M%S")),
            format!("TZOFFSETFROM:{}", hhmm(was)),
            format!("TZOFFSETTO:{}", hhmm(is)),
            format!("RRULE:FREQ=YEARLY;BYMONTH={};BYDAY={nth}{day}", l.month()),
        ];
        out.parts.push(p);
    }
    out
}

/// Sees that every zone the events name has its `VTIMEZONE`.
pub fn zones(all: &mut Part) {
    let mut want: Vec<(Tz, i64)> = Vec::new();
    for e in all.parts.iter().filter(|p| p.name == "VEVENT") {
        for l in &e.lines {
            if let Some(z) = param(l, "TZID").and_then(|t| Tz::from_str(t).ok())
                && z != Tz::UTC
                && !want.iter().any(|w| w.0 == z)
            {
                want.push((z, moment_of(l, z).unwrap_or(0)));
            }
        }
    }
    for (z, t) in want {
        let there = all
            .parts
            .iter()
            .any(|p| p.name == "VTIMEZONE" && p.words("TZID") == z.name());
        if !there {
            all.parts.insert(0, zone_part(z, t));
        }
    }
}
