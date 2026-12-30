//! Changes to an event, wherever it's kept: all of it, one time of one that repeats, or that time and every one after.
//! Each is a pure change of its iCalendar text ([`crate::text`]), so one made while the computer was offline can be made
//! again on whatever the other calendar has by then: what was changed elsewhere stays, unless it's the same thing.

use chrono::{Datelike, NaiveDateTime, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::own::{self, Own, REPEATS};
use crate::text::{self, Form, Part};
use crate::zone::{self, Tz};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Op {
    /// What was asked. `at`: only the time that would start then; without it, every time. In `body`, `from` is the
    /// start of the time that was looked at: what it moved by, the rest do too.
    Set { at: Option<i64>, body: Value },
    /// Not at that time.
    Skip { at: i64 },
    /// Not from that time on.
    End { at: i64 },
    /// The owner's answer to an invitation: accepted, declined or tentative. `me`: the owner's own addresses.
    Answer {
        at: Option<i64>,
        said: String,
        me: Vec<String>,
    },
    /// The whole event as it was: an Undo.
    Whole { ics: String },
}

const GONE: &str = "That event can't be read.";
pub const ANSWERS: [&str; 3] = ["accepted", "declined", "tentative"];

/// An event's text to change. A zone only its own calendar explains is named as the world does, where that's known.
fn open(ics: &str) -> Option<Part> {
    let mut all = text::parse(ics)?;
    let mut odd: Vec<(String, Tz)> = Vec::new();
    for e in all.parts.iter().filter(|p| p.name == "VEVENT") {
        for id in e.lines.iter().filter_map(|l| text::param(l, "TZID")) {
            if text::zone_named(id).is_none() && !odd.iter().any(|o| o.0 == id) {
                let known = crate::read::calendars(ics)
                    .iter()
                    .flat_map(|c| {
                        c.timezones()
                            .filter_map(|t| t.timezone())
                            .collect::<Vec<_>>()
                    })
                    .find(|(n, _)| *n == id)
                    .and_then(|(_, z)| match z {
                        calcard::common::timezone::Tz::Tz(z) => Some(z),
                        _ => None,
                    });
                odd.extend(known.map(|z| (id.to_string(), z)));
            }
        }
    }
    for e in all.parts.iter_mut().filter(|p| p.name == "VEVENT") {
        for l in &mut e.lines {
            let to = text::param(l, "TZID").and_then(|t| odd.iter().find(|o| o.0 == t));
            if let Some((_, z)) = to {
                *l = text::with_param(l, "TZID", z.name());
            }
        }
    }
    Some(all)
}

/// The event itself, not a time of it that was moved.
pub(crate) fn main_of(all: &Part) -> Option<usize> {
    let mut events = all
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.name == "VEVENT");
    events
        .clone()
        .find(|(_, p)| p.line("RECURRENCE-ID").is_none())
        .or_else(|| events.next())
        .map(|(i, _)| i)
}

/// Which time of the event this is, when it's one that was moved.
pub(crate) fn which(p: &Part, z: Tz) -> Option<i64> {
    text::moment_of(p.line("RECURRENCE-ID")?, z)
}

fn local(z: Tz, t: i64) -> String {
    zone::local(z, t).format("%Y-%m-%dT%H:%M").to_string()
}

/// `PT1H30M`, in seconds.
pub(crate) fn duration(s: &str) -> Option<i64> {
    let s = s.trim();
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, s.trim_start_matches('+')),
    };
    let mut n = 0i64;
    let mut out = 0i64;
    for c in s.strip_prefix('P')?.chars() {
        let each = match c {
            '0'..='9' => {
                n = n.checked_mul(10)?.checked_add(i64::from(c as u8 - b'0'))?;
                continue;
            }
            'T' => continue,
            'W' => 7 * 86_400,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        out = out.checked_add(n.checked_mul(each)?)?;
        n = 0;
    }
    Some(sign * out)
}

/// The moments an event starts and ends as it's written, and whether it's on days.
pub(crate) fn span(e: &Part, z: Tz) -> Option<(i64, i64, bool)> {
    let l = e.line("DTSTART")?;
    let start = text::moment_of(l, z)?;
    let days = text::form(e, z) == Form::Days;
    let end = e
        .line("DTEND")
        .and_then(|l| text::moment_of(l, z))
        .or_else(|| Some(start + duration(text::value(e.line("DURATION")?))?))
        .unwrap_or(start);
    Some((start, end.max(start), days))
}

fn weekday(d: Weekday) -> String {
    d.to_string()[..2].to_uppercase()
}

/// An event as its form shows it. The rule as one of [`REPEATS`] when it is one.
pub fn own_of(e: &Part, z: Tz) -> Option<Own> {
    let (start, end, days) = span(e, z)?;
    let mut o = Own {
        title: e.words("SUMMARY"),
        place: e.words("LOCATION"),
        notes: e.words("DESCRIPTION"),
        link: e
            .line("URL")
            .map(|l| text::value(l).trim().to_string())
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .unwrap_or_default(),
        free: e.words("TRANSP").eq_ignore_ascii_case("TRANSPARENT"),
        remind: reminders(e),
        guests: crate::guests::of(e),
        ..Own::default()
    };
    if days {
        let first = zone::local(z, start).date();
        // (written as the day after the last)
        let last = zone::local(z, (end - 1).max(start)).date();
        (o.start, o.end) = (first.to_string(), last.to_string());
    } else {
        (o.start, o.end) = (local(z, start), local(z, end));
    }
    if let Some(l) = e.line("RRULE") {
        let mut rest = Vec::new();
        for p in text::value(l).to_uppercase().split(';') {
            match p.split_once('=') {
                Some(("UNTIL", v)) => {
                    o.until = text::moment(v, None, z)
                        .map(|t| zone::local(z, t).date().to_string())
                        .unwrap_or_default();
                }
                Some(("COUNT", v)) => o.count = v.parse().unwrap_or(0),
                // (what goes without saying)
                Some(("INTERVAL", "1") | ("WKST", _)) | None => {}
                Some(_) => rest.push(p.to_string()),
            }
        }
        // the day it starts on, said again, is no news; as the event itself writes it
        let there = match text::form(e, z) {
            Form::In(own) => zone::local(own, start),
            Form::Days => zone::local(z, start),
        };
        let has = |k: &str| rest.iter().any(|p| p == k);
        let mut plain = rest.clone();
        if has("FREQ=WEEKLY") {
            plain.retain(|p| *p != format!("BYDAY={}", weekday(there.weekday())));
        }
        if has("FREQ=MONTHLY") {
            plain.retain(|p| *p != format!("BYMONTHDAY={}", there.day()));
        }
        if has("FREQ=YEARLY") && has(&format!("BYMONTH={}", there.month())) {
            plain.retain(|p| {
                *p != format!("BYMONTH={}", there.month())
                    && *p != format!("BYMONTHDAY={}", there.day())
            });
        }
        let same = |r: &str| {
            let mut a: Vec<&str> = r.split(';').collect();
            let mut b: Vec<&str> = plain.iter().map(String::as_str).collect();
            a.sort_unstable();
            b.sort_unstable();
            a == b
        };
        match REPEATS[1..].iter().find(|r| same(own::rule_of(r))) {
            Some(r) => o.repeats = (*r).into(),
            None => (o.repeats, o.rule) = ("custom".into(), rest.join(";")),
        }
    }
    Some(o)
}

/// The minutes before an event each of its reminders is.
pub(crate) fn reminders(e: &Part) -> Vec<i32> {
    let mut out: Vec<i32> = e
        .parts
        .iter()
        .filter(|p| p.name == "VALARM")
        .filter_map(|p| p.line("TRIGGER"))
        .filter(|l| !text::param(l, "RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END")))
        .filter_map(|l| duration(text::value(l)))
        .filter_map(|s| i32::try_from(-s / 60).ok())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn remind(e: &mut Part, all: &[i32]) {
    // (an alarm at a set moment, or one by email, isn't one of these: it stays)
    e.parts.retain(|p| {
        p.name != "VALARM"
            || p.words("ACTION").eq_ignore_ascii_case("EMAIL")
            || p.line("TRIGGER")
                .is_none_or(|l| duration(text::value(l)).is_none())
    });
    for m in all {
        let mut p = Part::new("VALARM");
        let sign = if *m >= 0 { "-" } else { "" };
        p.lines = vec![
            "ACTION:DISPLAY".into(),
            "DESCRIPTION:Reminder".into(),
            format!("TRIGGER:{sign}PT{}M", m.unsigned_abs()),
        ];
        e.parts.push(p);
    }
}

/// The start or the end asked for, as a moment.
fn asked(z: Tz, s: &str) -> Option<i64> {
    own::at(s)
        .map(|t| zone::moment(z, t))
        .or_else(|| Some(zone::start_of(z, zone::day(s)?)))
}

fn until(o: &Own, f: Form, z: Tz) -> String {
    if o.count > 0 {
        return format!(";COUNT={}", o.count);
    }
    match zone::day(&o.until) {
        Some(d) if f == Form::Days => format!(";UNTIL={}", d.format("%Y%m%d")),
        Some(d) => zone::local(Tz::UTC, zone::start_of(z, zone::plus(d, 1)) - 1)
            .format(";UNTIL=%Y%m%dT%H%M%SZ")
            .to_string(),
        None => String::new(),
    }
}

/// Writes what's different between two states of an event.
fn write(e: &mut Part, was: &Own, is: &Own, z: Tz, repeats: bool) -> Result<(), String> {
    if is.title != was.title {
        e.say("SUMMARY", &is.title);
    }
    if is.place != was.place {
        e.say("LOCATION", &is.place);
        // (where another program thought it was, on its map)
        e.lines.retain(|l| {
            !text::name(l)
                .to_uppercase()
                .starts_with("X-APPLE-STRUCTURED-LOCATION")
        });
        e.drop("GEO");
    }
    if is.notes != was.notes {
        e.say("DESCRIPTION", &is.notes);
        e.drop("X-ALT-DESC");
    }
    if is.link != was.link {
        let to = is.link.replace(char::is_whitespace, "");
        e.set("URL", (!to.is_empty()).then(|| format!("URL:{to}")));
    }
    if is.free != was.free {
        let to = if is.free { "TRANSPARENT" } else { "OPAQUE" };
        e.set("TRANSP", Some(format!("TRANSP:{to}")));
    }
    if is.remind != was.remind {
        remind(e, &is.remind);
    }
    let mut f = text::form(e, z);
    if (&is.start, &is.end) != (&was.start, &was.end) {
        let bad = "start: a day like 2026-12-29, or a day and a time like 2026-12-29T09:30";
        let (start, end) = (
            asked(z, &is.start).ok_or(bad)?,
            asked(z, &is.end).ok_or(bad)?,
        );
        f = match (is.all_day(), f) {
            (true, _) => Form::Days,
            (false, Form::Days) => Form::In(z),
            (false, f) => f,
        };
        let end = if f == Form::Days {
            let last = zone::day(&is.end).ok_or(bad)?;
            zone::start_of(z, zone::plus(last, 1))
        } else {
            end
        };
        e.set("DTSTART", Some(text::when("DTSTART", f, z, start)));
        e.set("DTEND", Some(text::when("DTEND", f, z, end)));
        e.drop("DURATION");
        // (what the owner asks people to; an event of someone else's is theirs to ask about)
        if !is.organizer.is_empty() && is.start != was.start {
            crate::guests::ask_again(e);
        }
    }
    if is.guests != was.guests || (!is.organizer.is_empty() && !is.guests.is_empty()) {
        crate::guests::write(e, &is.guests, &is.organizer)?;
    }
    let of = |o: &Own| (o.repeats.clone(), o.rule.clone(), o.until.clone(), o.count);
    if repeats && of(is) != of(was) {
        let rule = if is.repeats == "custom" {
            is.rule.as_str()
        } else {
            own::rule_of(&is.repeats)
        };
        let line = (!rule.is_empty()).then(|| format!("RRULE:{rule}{}", until(is, f, z)));
        if line.is_none() {
            e.drop("EXDATE");
            e.drop("RDATE");
        }
        e.set("RRULE", line);
    }
    Ok(())
}

/// A rule's days, moved with the event: one on Tuesdays that moves a day is on Wednesdays.
fn turned(rule: &str, was: NaiveDateTime, is: NaiveDateTime) -> String {
    const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let by = (is.date() - was.date()).num_days();
    let one = |p: &str| match p.split_once('=') {
        Some(("BYDAY", v)) => {
            let days: Vec<String> = v
                .split(',')
                .map(|d| {
                    let (n, day) = d.split_at(d.len().saturating_sub(2));
                    let i = DAYS.iter().position(|x| *x == day).unwrap_or(0) as i64;
                    let to = DAYS[(i + by).rem_euclid(7) as usize];
                    let nth = if n.is_empty() {
                        String::new()
                    } else if n.starts_with('-') && zone::plus(is.date(), 7).month() != is.month() {
                        "-1".into()
                    } else {
                        ((is.day() - 1) / 7 + 1).to_string()
                    };
                    format!("{nth}{to}")
                })
                .collect();
            format!("BYDAY={}", days.join(","))
        }
        Some(("BYMONTHDAY", v)) if !v.contains(',') => format!("BYMONTHDAY={}", is.day()),
        Some(("BYMONTH", v)) if !v.contains(',') => format!("BYMONTH={}", is.month()),
        _ => p.to_string(),
    };
    rule.split(';').map(one).collect::<Vec<_>>().join(";")
}

/// The event was changed now, for the calendars that have it.
fn stamp(e: &mut Part, more: bool) {
    let now = zone::local(Tz::UTC, zone::now()).format("%Y%m%dT%H%M%SZ");
    e.set("DTSTAMP", Some(format!("DTSTAMP:{now}")));
    e.set("LAST-MODIFIED", Some(format!("LAST-MODIFIED:{now}")));
    if more {
        let n = e
            .line("SEQUENCE")
            .and_then(|l| text::value(l).trim().parse::<i64>().ok())
            .unwrap_or(0);
        e.set("SEQUENCE", Some(format!("SEQUENCE:{}", n + 1)));
    }
}

/// One time of an event that repeats, by itself.
pub(crate) fn single(e: &Part, at: i64, z: Tz) -> Option<Part> {
    let (start, end, days) = span(e, z)?;
    let f = text::form(e, z);
    let mut one = e.clone();
    for l in ["RRULE", "RDATE", "EXDATE", "EXRULE", "DURATION"] {
        one.drop(l);
    }
    let to = if days {
        let n = (zone::local(z, end).date() - zone::local(z, start).date()).num_days();
        zone::start_of(
            z,
            zone::plus(zone::local(z, at).date(), u64::try_from(n).unwrap_or(1)),
        )
    } else {
        at + end - start
    };
    one.set("DTSTART", Some(text::when("DTSTART", f, z, at)));
    one.set("DTEND", Some(text::when("DTEND", f, z, to)));
    one.lines.push(text::when("RECURRENCE-ID", f, z, at));
    Some(one)
}

/// What a change of one time asks of the event as a whole: the same move, from where it starts.
fn moved(o: &Own, b: &Value) -> Value {
    let mut b = b.clone();
    let said = |k: &str| b[k].as_str().map(|s| s.trim().replace(' ', "T"));
    let (Some(from), Some(start)) = (said("from"), said("start")) else {
        return b;
    };
    let ends = said("end").filter(|e| !e.is_empty());
    let noon = |s: &str| own::at(s).or_else(|| zone::day(s)?.and_hms_opt(0, 0, 0));
    let (Some(f), Some(s), Some(mine)) = (noon(&from), noon(&start), noon(&o.start)) else {
        return b;
    };
    let long = ends.as_deref().and_then(noon).map(|e| e - s);
    let days = start.len() == 10;
    let to = if days || o.all_day() {
        // (from days to times, or the other way: the time is the one asked for)
        (mine.date() + (s.date() - f.date())).and_time(s.time())
    } else {
        mine + (s - f)
    };
    let write = |t: NaiveDateTime| {
        if days {
            t.date().to_string()
        } else {
            t.format("%Y-%m-%dT%H:%M").to_string()
        }
    };
    b["start"] = json!(write(to));
    if let Some(l) = long {
        b["end"] = json!(write(to + l));
    }
    b
}

fn set(all: &mut Part, at: Option<i64>, body: &Value, z: Tz) -> Result<(), String> {
    let i = main_of(all).ok_or(GONE)?;
    let e = all.parts[i].clone();
    if let Some(t) = at {
        let k = match all
            .parts
            .iter()
            .position(|p| p.name == "VEVENT" && which(p, z) == Some(t))
        {
            Some(k) => k,
            None => {
                all.parts.push(single(&e, t, z).ok_or(GONE)?);
                all.parts.len() - 1
            }
        };
        let one = &mut all.parts[k];
        let was = own_of(one, z).ok_or(GONE)?;
        let is = was.clone().with(body)?;
        write(one, &was, &is, z, false)?;
        stamp(one, true);
        return Ok(());
    }
    let was = own_of(&e, z).ok_or(GONE)?;
    let is = was.clone().with(&moved(&was, body))?;
    let main = &mut all.parts[i];
    write(main, &was, &is, z, true)?;
    let naive = |o: &Own| own::at(&o.start).or_else(|| zone::day(&o.start)?.and_hms_opt(0, 0, 0));
    if let (Some(a), Some(b)) = (naive(&was), naive(&is))
        && a != b
        && !was.repeats.is_empty()
        && !is.repeats.is_empty()
    {
        let by = b - a;
        let kept = (&was.repeats, &was.rule) == (&is.repeats, &is.rule);
        if kept
            && a.date() != b.date()
            && is.repeats != "weekdays"
            && let Some(l) = main.line("RRULE").map(str::to_string)
        {
            // (its days as the event writes them, in its own zone)
            main.set(
                "RRULE",
                Some(format!("RRULE:{}", turned(text::value(&l), a, b))),
            );
        }
        let shape = was.all_day() == is.all_day();
        let f = text::form(main, z);
        let shifted = |l: &str| -> Option<String> {
            let to = text::value(l)
                .split(',')
                .map(|v| if shape { text::later(v, by) } else { None })
                .collect::<Option<Vec<_>>>();
            match to {
                Some(to) => Some(format!(
                    "{}:{}",
                    &l[..l.len() - text::value(l).len() - 1],
                    to.join(",")
                )),
                // (days that are times now, or times that are days)
                None => {
                    let t = text::moment_of(l, z)?;
                    let day = zone::local(z, t).date();
                    Some(text::when(
                        text::name(l),
                        f,
                        z,
                        zone::moment(z, day.and_time(b.time())),
                    ))
                }
            }
        };
        for l in &mut main.lines {
            if text::name(l).eq_ignore_ascii_case("EXDATE")
                && let Some(to) = shifted(l)
            {
                *l = to;
            }
        }
        for p in &mut all.parts {
            if let Some(to) = p.line("RECURRENCE-ID").and_then(shifted) {
                p.set("RECURRENCE-ID", Some(to));
            }
        }
    }
    if is.repeats.is_empty() && !was.repeats.is_empty() {
        all.parts
            .retain(|p| p.name != "VEVENT" || p.line("RECURRENCE-ID").is_none());
    }
    if let Some(i) = main_of(all) {
        stamp(&mut all.parts[i], true);
    }
    Ok(())
}

/// An event's text after a change.
pub fn apply(ics: &str, op: &Op, z: Tz) -> Result<String, String> {
    let mut all = open(ics).ok_or(GONE)?;
    let i = main_of(&all).ok_or(GONE)?;
    match op {
        Op::Whole { ics } => return Ok(ics.clone()),
        Op::Set { at, body } => set(&mut all, *at, body, z)?,
        Op::Skip { at } => {
            all.parts
                .retain(|p| p.name != "VEVENT" || which(p, z) != Some(*at));
            let i = main_of(&all).ok_or(GONE)?;
            let e = &mut all.parts[i];
            let f = text::form(e, z);
            e.lines.push(text::when("EXDATE", f, z, *at));
            stamp(e, true);
        }
        Op::End { at } => {
            all.parts
                .retain(|p| p.name != "VEVENT" || which(p, z).is_none_or(|t| t < *at));
            let i = main_of(&all).ok_or(GONE)?;
            let e = &mut all.parts[i];
            let f = text::form(e, z);
            let last = if f == Form::Days {
                zone::less(zone::local(z, *at).date(), 1)
                    .format("%Y%m%d")
                    .to_string()
            } else {
                zone::local(Tz::UTC, at - 1)
                    .format("%Y%m%dT%H%M%SZ")
                    .to_string()
            };
            let l = e.line("RRULE").ok_or(GONE)?;
            let mut rule: Vec<String> = text::value(l)
                .split(';')
                .filter(|p| {
                    let p = p.to_uppercase();
                    !p.starts_with("UNTIL=") && !p.starts_with("COUNT=")
                })
                .map(str::to_string)
                .collect();
            rule.push(format!("UNTIL={last}"));
            e.set("RRULE", Some(format!("RRULE:{}", rule.join(";"))));
            stamp(e, true);
        }
        Op::Answer { at, said, me } => {
            if !ANSWERS.contains(&said.as_str()) {
                return Err("said: accepted, declined or tentative".into());
            }
            let which = match at {
                None => (0..all.parts.len())
                    .filter(|k| all.parts[*k].name == "VEVENT")
                    .collect(),
                Some(t) => match all.parts.iter().position(|p| which(p, z) == Some(*t)) {
                    Some(k) => vec![k],
                    None => {
                        let one = single(&all.parts[i], *t, z).ok_or(GONE)?;
                        all.parts.push(one);
                        vec![all.parts.len() - 1]
                    }
                },
            };
            let mut any = false;
            for k in which {
                for l in &mut all.parts[k].lines {
                    if text::name(l).eq_ignore_ascii_case("ATTENDEE") && is_me(l, me) {
                        *l = text::with_param(l, "PARTSTAT", &said.to_uppercase());
                        *l = text::with_param(l, "RSVP", "FALSE");
                        any = true;
                    }
                }
                // (an answer isn't a change of the event: its count of changes is the organiser's)
                stamp(&mut all.parts[k], false);
            }
            if !any {
                return Err("You aren't on this event's list of people.".into());
            }
        }
    }
    text::zones(&mut all);
    Ok(all.text())
}

fn is_me(l: &str, me: &[String]) -> bool {
    let bare = |s: &str| {
        let s = s.trim().to_lowercase();
        s.strip_prefix("mailto:").unwrap_or(&s).to_string()
    };
    let who = [
        bare(text::value(l)),
        text::param(l, "EMAIL").map(bare).unwrap_or_default(),
    ];
    me.iter().any(|m| {
        let m = bare(m);
        !m.is_empty() && who.contains(&m)
    })
}

fn bare(uid: &str) -> Part {
    let mut all = Part::new("VCALENDAR");
    all.lines = vec![
        "VERSION:2.0".into(),
        "PRODID:-//Fusion//Calendar//EN".into(),
        "CALSCALE:GREGORIAN".into(),
    ];
    let mut e = Part::new("VEVENT");
    e.lines.push(format!("UID:{uid}"));
    all.parts.push(e);
    all
}

/// A new event, from its form.
pub fn fresh(uid: &str, body: &Value, z: Tz) -> Result<String, String> {
    let is = Own::default().with(body)?;
    from_own(uid, &is, z)
}

/// An event as [`Own`] says it, as text.
pub fn from_own(uid: &str, is: &Own, z: Tz) -> Result<String, String> {
    let mut all = bare(uid);
    let e = &mut all.parts[0];
    // (nothing there is the same as what's asked, so each line that says something is written)
    write(e, &Own::default(), is, z, true)?;
    if !is.repeats.is_empty() {
        let f = text::form(e, z);
        for d in is.skip.iter().filter_map(|d| zone::day(d)) {
            let at = match own::at(&is.start) {
                Some(t) => zone::moment(z, d.and_time(t.time())),
                None => zone::start_of(z, d),
            };
            e.lines.push(text::when("EXDATE", f, z, at));
        }
    }
    let now = zone::local(Tz::UTC, zone::now()).format("%Y%m%dT%H%M%SZ");
    e.lines.push(format!("CREATED:{now}"));
    stamp(e, false);
    text::zones(&mut all);
    Ok(all.text())
}

/// An event from one of its times on, as a new one.
pub fn after(ics: &str, uid: &str, at: i64, body: &Value, z: Tz) -> Result<String, String> {
    let mut all = open(ics).ok_or(GONE)?;
    let i = main_of(&all).ok_or(GONE)?;
    let main = all.parts[i].clone();
    let done = crate::read::read(ics, z)
        .map(|b| b.times.iter().filter(|t| t.at < at).count())
        .unwrap_or(0);
    let mut next = single(&main, at, z).ok_or(GONE)?;
    next.drop("RECURRENCE-ID");
    for l in &main.lines {
        let keep = match text::name(l).to_uppercase().as_str() {
            "RRULE" => {
                let rule: Vec<String> = text::value(l)
                    .split(';')
                    .map(|p| match p.to_uppercase().strip_prefix("COUNT=") {
                        Some(n) => {
                            let n = n.parse::<usize>().unwrap_or(1);
                            format!("COUNT={}", n.saturating_sub(done).max(1))
                        }
                        None => p.to_string(),
                    })
                    .collect();
                Some(format!("RRULE:{}", rule.join(";")))
            }
            "EXDATE" => text::moment_of(l, z)
                .filter(|t| *t >= at)
                .map(|_| l.clone()),
            _ => None,
        };
        next.lines.extend(keep);
    }
    all.parts[i] = next;
    all.parts
        .retain(|p| p.name != "VEVENT" || which(p, z).is_none_or(|t| t >= at));
    for p in all.parts.iter_mut().filter(|p| p.name == "VEVENT") {
        p.set("UID", Some(format!("UID:{uid}")));
        p.drop("SEQUENCE");
    }
    set(&mut all, None, body, z)?;
    text::zones(&mut all);
    Ok(all.text())
}

/// What the event's form shows: the whole event, or one of its times as it is.
pub fn fields(ics: &str, at: Option<i64>, z: Tz) -> Option<Own> {
    let all = open(ics)?;
    let main = &all.parts[main_of(&all)?];
    let whole = own_of(main, z)?;
    let Some(t) = at.filter(|_| !whole.repeats.is_empty()) else {
        return Some(whole);
    };
    let one = match all.parts.iter().find(|p| which(p, z) == Some(t)) {
        Some(p) => own_of(p, z)?,
        None => own_of(&single(main, t, z)?, z)?,
    };
    Some(Own {
        repeats: whole.repeats,
        rule: whole.rule,
        until: whole.until,
        count: whole.count,
        ..one
    })
}

/// The unique name an event has everywhere.
pub fn uid(ics: &str) -> Option<String> {
    let all = text::parse(ics)?;
    let l = all.parts[main_of(&all)?].line("UID")?;
    Some(text::unesc(text::value(l)).trim().to_string()).filter(|u| !u.is_empty())
}

/// Whether anything is left of an event after what was taken off it.
pub fn happens(ics: &str, z: Tz) -> bool {
    crate::read::read(ics, z).is_some_and(|b| !b.times.is_empty())
}
