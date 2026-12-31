//! iCalendar as events: what each says, and every time it happens. The parsing, the repeats and Outlook's and other
//! programs' names for time zones are calcard's; what's here picks the fields people use and keeps it bounded, because
//! a calendar is whatever its address gave.

use std::collections::BTreeMap;
use std::sync::Arc;

use calcard::common::timezone::Tz as AnyTz;
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarFrequency, ICalendarProperty,
    ICalendarRecurrenceRule, ICalendarValue,
};
use calcard::{Entry, Parser};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::zone::{self, Tz};

/// The most of a calendar read, and the most times one event is worked out for.
pub const MOST_BYTES: usize = 32 << 20;
const MOST_TIMES: usize = 20_000;
/// Repeats are worked out this many years ahead.
const AHEAD: i32 = 6;
const NOTES: usize = 4000;
const LINE: usize = 500;
const PEOPLE: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    pub name: String,
    pub email: String,
    /// accepted | declined | tentative | '' (hasn't said)
    pub said: String,
}

/// What an event says, the same each time it happens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct What {
    pub uid: String,
    pub title: String,
    pub place: String,
    pub notes: String,
    /// Where to join: a call's address, or the event's own page.
    pub link: Option<String>,
    pub organizer: String,
    /// Their address.
    pub asker: String,
    pub guests: Vec<Guest>,
    pub repeats: bool,
    /// Marked as not taking the time up.
    pub free: bool,
    /// Its reminders, in minutes before it starts.
    pub remind: Vec<i32>,
}

/// One time it happens.
#[derive(Clone, Debug, PartialEq)]
pub struct Time {
    pub what: Arc<What>,
    /// Seconds since 1970.
    pub start: i64,
    pub end: i64,
    /// Which time of an event that repeats this is: when it would have started, had nobody moved it.
    pub at: i64,
    pub all_day: bool,
    /// The first and last days it's on, here.
    pub first: NaiveDate,
    pub last: NaiveDate,
}

/// A calendar read: every time anything in it happens, in order.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub name: String,
    pub times: Vec<Time>,
    /// Events another service has yet to hear of a change to, and why not ([`crate::items::state`]).
    pub(crate) waiting: std::collections::HashMap<String, String>,
    /// The longest event, in days, so looking between two days knows how far back to start.
    longest: i64,
}

fn clip(s: &str, most: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(most) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// One line, with no line breaks or runs of spaces.
fn line(s: &str) -> String {
    clip(&s.split_whitespace().collect::<Vec<_>>().join(" "), LINE)
}

fn text<'a>(c: &'a ICalendarComponent, p: &ICalendarProperty) -> &'a str {
    c.property(p)
        .and_then(|e| e.values.first())
        .and_then(ICalendarValue::as_text)
        .unwrap_or("")
}

/// Notes as words: some programs put a web page in them.
fn words(s: &str) -> String {
    if !(s.contains("</") || s.contains("<br") || s.contains("&nbsp;")) {
        return clip(s, NOTES);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[i + 1..i + j].trim_start_matches('/').to_lowercase();
        if ["br", "p", "div", "li", "tr", "h"]
            .iter()
            .any(|t| tag.starts_with(t))
            && !out.ends_with('\n')
        {
            out.push('\n');
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    clip(&out, NOTES)
}

/// Services a call is joined at.
const CALLS: [&str; 10] = [
    "meet.google.com",
    "zoom.us",
    "zoom.com",
    "teams.microsoft.com",
    "teams.live.com",
    "webex.com",
    "whereby.com",
    "meet.jit.si",
    "facetime.apple.com",
    "chime.aws",
];

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |x| x.1);
    let end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
    &rest[..end]
}

/// The first web address in a text that a call is joined at.
fn call(s: &str) -> Option<String> {
    s.match_indices("https://")
        .map(|(i, _)| {
            let rest = &s[i..];
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']')
                })
                .unwrap_or(rest.len());
            rest[..end].trim_end_matches(['.', ',', ';'])
        })
        .find(|u| {
            let h = host(u).to_lowercase();
            CALLS
                .iter()
                .any(|c| h == *c || h.strip_suffix(c).is_some_and(|x| x.ends_with('.')))
        })
        .map(str::to_string)
}

fn address(s: &str) -> String {
    let s = s.trim();
    let bare = match s.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("mailto:") => &s[7..],
        _ => s,
    };
    if bare.contains('@') {
        bare.to_lowercase()
    } else {
        String::new()
    }
}

fn param(e: &calcard::icalendar::ICalendarEntry, name: &str) -> String {
    e.params
        .iter()
        .find(|p| p.name.as_str().eq_ignore_ascii_case(name))
        .and_then(|p| p.value.as_text())
        .unwrap_or("")
        .to_string()
}

pub(crate) fn guest(e: &calcard::icalendar::ICalendarEntry) -> Guest {
    let email = address(
        e.values
            .first()
            .and_then(ICalendarValue::as_text)
            .unwrap_or(""),
    );
    let name = line(&param(e, "CN"));
    Guest {
        name: if name.is_empty() { email.clone() } else { name },
        said: match param(e, "PARTSTAT").to_uppercase().as_str() {
            "ACCEPTED" => "accepted",
            "DECLINED" => "declined",
            "TENTATIVE" => "tentative",
            _ => "",
        }
        .into(),
        email,
    }
}

fn what(c: &ICalendarComponent, repeats: bool, remind: Vec<i32>) -> What {
    let notes = words(text(c, &ICalendarProperty::Description));
    let place = line(text(c, &ICalendarProperty::Location));
    let named = |p: &ICalendarProperty| {
        Some(text(c, p).trim())
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string)
    };
    let link = named(&ICalendarProperty::Conference)
        .or_else(|| {
            c.entries
                .iter()
                .filter(|e| matches!(e.name, ICalendarProperty::Other(_)))
                .find_map(|e| call(e.values.first()?.as_text()?))
        })
        .or_else(|| call(&place))
        .or_else(|| call(text(c, &ICalendarProperty::Description)))
        .or_else(|| named(&ICalendarProperty::Url));
    let title = line(text(c, &ICalendarProperty::Summary));
    What {
        uid: text(c, &ICalendarProperty::Uid).to_string(),
        title: if title.is_empty() {
            "Busy".into()
        } else {
            title
        },
        place,
        notes,
        link,
        organizer: c
            .property(&ICalendarProperty::Organizer)
            .map(guest)
            .map(|g| g.name)
            .unwrap_or_default(),
        asker: c
            .property(&ICalendarProperty::Organizer)
            .map(guest)
            .map(|g| g.email.to_lowercase())
            .unwrap_or_default(),
        guests: c
            .entries
            .iter()
            .filter(|e| e.name == ICalendarProperty::Attendee)
            .take(PEOPLE)
            .map(guest)
            .collect(),
        repeats,
        free: text(c, &ICalendarProperty::Transp).eq_ignore_ascii_case("TRANSPARENT"),
        remind,
    }
}

/// The minutes before an event each of its reminders is.
fn reminders(all: &ICalendar, c: &ICalendarComponent) -> Vec<i32> {
    let mut out: Vec<i32> = c
        .component_ids
        .iter()
        .filter_map(|i| all.components.get(*i as usize))
        .filter(|a| a.component_type == ICalendarComponentType::VAlarm)
        .filter_map(|a| a.property(&ICalendarProperty::Trigger))
        .filter(|e| !param(e, "RELATED").eq_ignore_ascii_case("END"))
        .filter_map(|e| match e.values.first()? {
            ICalendarValue::Duration(d) => i32::try_from(-d.as_seconds() / 60).ok(),
            _ => None,
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Which time of its event one that was moved is.
fn moved_from(all: &ICalendar, c: &ICalendarComponent, z: Tz) -> Option<i64> {
    let e = c.property(&ICalendarProperty::RecurrenceId)?;
    let d = e.values.first()?.as_partial_date_time()?;
    if !d.has_time() {
        let day =
            NaiveDate::from_ymd_opt(i32::from(d.year?), u32::from(d.month?), u32::from(d.day?))?;
        return Some(zone::start_of(z, day));
    }
    let named = param(e, "TZID");
    let zone = all
        .timezones()
        .filter_map(ICalendarComponent::timezone)
        .find(|(n, _)| *n == named)
        .map(|(_, z)| z)
        .or_else(|| crate::text::zone_named(&named).map(AnyTz::Tz))
        .unwrap_or(AnyTz::Tz(z));
    Some(d.to_date_time_with_tz(zone)?.timestamp())
}

fn cancelled(c: &ICalendarComponent) -> bool {
    text(c, &ICalendarProperty::Status).eq_ignore_ascii_case("CANCELLED")
}

/// It's on days, not at times.
fn on_days(c: &ICalendarComponent) -> bool {
    [ICalendarProperty::Dtstart, ICalendarProperty::RecurrenceId]
        .iter()
        .find_map(|p| c.property(p)?.values.first()?.as_partial_date_time())
        .is_some_and(|d| !d.has_time())
}

/// How many times a rule could happen from its first year to the last one looked at: calcard's limit counts from the
/// first, and one with no end would never finish.
fn bound(c: &ICalendarComponent, until: i32) -> usize {
    let year = c
        .property(&ICalendarProperty::Dtstart)
        .and_then(|e| e.values.first()?.as_partial_date_time()?.year)
        .map_or(until, i32::from);
    let years = usize::try_from(until - year + 1).unwrap_or(1).clamp(1, 200);
    let Some(ICalendarValue::RecurrenceRule(r)) = c
        .property(&ICalendarProperty::Rrule)
        .and_then(|e| e.values.first())
    else {
        return MOST_TIMES;
    };
    let r: &ICalendarRecurrenceRule = r;
    let n = |v: usize| v.max(1);
    let days = n(r.bymonthday.len()).max(r.byday.len() * 5);
    let each = match r.freq {
        ICalendarFrequency::Yearly => n(r.bymonth.len()) * days.max(r.byyearday.len()),
        ICalendarFrequency::Monthly => 12 * days,
        ICalendarFrequency::Weekly => 53 * n(r.byday.len()),
        ICalendarFrequency::Daily => 366,
        _ => MOST_TIMES,
    };
    let times = n(r.byhour.len()) * n(r.byminute.len());
    (years * each)
        .saturating_mul(times)
        .saturating_add(10)
        .min(MOST_TIMES)
}

/// Some of a calendar's events by themselves, with its time zones; what each of them was.
fn part<'a>(
    all: &ICalendar,
    of: &[&'a ICalendarComponent],
) -> (ICalendar, BTreeMap<u32, &'a ICalendarComponent>) {
    let mut out = ICalendar::default();
    // (calcard puts a zone after the first child, so there has to be one)
    let mut top = ICalendarComponent::new(ICalendarComponentType::VCalendar);
    top.component_ids.push(1);
    out.components.push(top);
    let mut which = BTreeMap::new();
    for (n, c) in of.iter().enumerate() {
        let id = n as u32 + 1;
        if n > 0 {
            out.components[0].component_ids.push(id);
        }
        let mut one = ICalendarComponent::new(c.component_type.clone());
        // An occurrence that was moved is matched to its place by its day, and by a count of changes too, which most
        // programs raise for that occurrence alone: without the count it's found.
        one.entries = c
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.name,
                    ICalendarProperty::Dtstart
                        | ICalendarProperty::Dtend
                        | ICalendarProperty::Duration
                        | ICalendarProperty::Rrule
                        | ICalendarProperty::Rdate
                        | ICalendarProperty::Exdate
                        | ICalendarProperty::RecurrenceId
                )
            })
            .cloned()
            .collect();
        out.components.push(one);
        which.insert(id, *c);
    }
    out.copy_timezones(all);
    (out, which)
}

struct Reading<'a> {
    all: &'a ICalendar,
    z: Tz,
    until: i64,
    out: Vec<Time>,
}

impl Reading<'_> {
    fn take(&mut self, of: &[&ICalendarComponent], days: bool, limit: usize) {
        if of.is_empty() {
            return;
        }
        let repeats = of.iter().any(|c| c.is_recurrent());
        let (part, which) = part(self.all, of);
        // (a day has no time zone: worked out where no midnight is ever skipped)
        let zone = if days { Tz::UTC } else { self.z };
        let got = part.expand_dates(AnyTz::Tz(zone), limit);
        let mut said: BTreeMap<u32, (Arc<What>, Option<i64>)> = BTreeMap::new();
        for e in got.events {
            let Some(c) = which.get(&e.comp_id).filter(|c| !cancelled(c)) else {
                continue;
            };
            let (start, end) = if days {
                (e.start.naive_utc().and_utc().timestamp(), 0)
            } else {
                e.timestamps()
            };
            if start > self.until || start < -2_200_000_000 {
                continue;
            }
            let time = if days {
                let first = e.start.naive_local().date();
                let end = e
                    .clone()
                    .try_into_date_time()
                    .map_or(first, |e| e.end.naive_local().date());
                // (it ends on the day after the last one it's on)
                let last = if end > first {
                    zone::less(end, 1)
                } else {
                    first
                };
                Time {
                    what: Arc::default(),
                    start: zone::start_of(self.z, first),
                    end: zone::start_of(self.z, zone::plus(last, 1)),
                    at: zone::start_of(self.z, first),
                    all_day: true,
                    first,
                    last,
                }
            } else {
                // (with no word of when it ends it's a moment; calcard gives it the rest of the day)
                let ends = [ICalendarProperty::Dtend, ICalendarProperty::Duration]
                    .iter()
                    .any(|p| c.has_property(p));
                let end = if ends { end.max(start) } else { start };
                let first = zone::local(self.z, start).date();
                // (one that ends at midnight isn't on the next day)
                let last = zone::local(self.z, (end - 1).max(start)).date();
                Time {
                    what: Arc::default(),
                    start,
                    end,
                    at: start,
                    all_day: false,
                    first,
                    last,
                }
            };
            let (what, from) = said
                .entry(e.comp_id)
                .or_insert_with(|| {
                    (
                        Arc::new(what(c, repeats, reminders(self.all, c))),
                        moved_from(self.all, c, self.z),
                    )
                })
                .clone();
            let at = from.unwrap_or(time.at);
            self.out.push(Time { what, at, ..time });
        }
    }
}

/// Everything in a text that is a calendar; None when it isn't one.
pub fn read(raw: &str, z: Tz) -> Option<Book> {
    let mut book = Book::default();
    let mut any = false;
    let today = zone::today(z);
    let until_year = today.year() + AHEAD;
    let until = zone::now() + i64::from(AHEAD) * 366 * 86_400;
    for all in calendars(raw) {
        any = true;
        if book.name.is_empty()
            && let Some(top) = all.components.first()
        {
            book.name = line(
                top.entries
                    .iter()
                    .filter(|e| {
                        e.name == ICalendarProperty::Name
                            || matches!(&e.name, ICalendarProperty::Other(n) if n.eq_ignore_ascii_case("X-WR-CALNAME"))
                    })
                    .find_map(|e| e.values.first()?.as_text())
                    .unwrap_or(""),
            );
        }
        // what happens once is worked out together; what repeats by itself, with the times that were moved
        let mut once: [Vec<&ICalendarComponent>; 2] = [Vec::new(), Vec::new()];
        let mut groups: BTreeMap<&str, Vec<&ICalendarComponent>> = BTreeMap::new();
        let mut alone = Vec::new();
        for c in &all.components {
            if c.component_type != ICalendarComponentType::VEvent {
                continue;
            }
            if !c.is_recurrent_or_override() {
                once[usize::from(on_days(c))].push(c);
            } else if let Some(uid) = c.uid() {
                groups.entry(uid).or_default().push(c);
            } else {
                alone.push(vec![c]);
            }
        }
        let mut r = Reading {
            all: &all,
            z,
            until,
            out: Vec::new(),
        };
        r.take(&once[0], false, 0);
        r.take(&once[1], true, 0);
        for g in groups.into_values().chain(alone) {
            let days = g
                .iter()
                .find(|c| c.is_recurrent())
                .or(g.first())
                .is_some_and(|c| on_days(c));
            let limit = g.iter().map(|c| bound(c, until_year)).min().unwrap_or(1);
            r.take(&g, days, limit);
        }
        book.times.append(&mut r.out);
    }
    if !any {
        return None;
    }
    book.times.sort_by_key(|t| (t.start, t.end));
    book.longest = book
        .times
        .iter()
        .map(|t| (t.last - t.first).num_days())
        .max()
        .unwrap_or(0);
    Some(book)
}

/// The iCalendar parts of a text.
pub(crate) fn calendars(raw: &str) -> Vec<ICalendar> {
    let mut p = Parser::new(raw);
    let mut out = Vec::new();
    // (every turn takes some of the text; bounded all the same)
    for _ in 0..200_000 {
        match p.entry() {
            Entry::ICalendar(c)
                if c.components
                    .first()
                    .is_some_and(|c| c.component_type == ICalendarComponentType::VCalendar) =>
            {
                out.push(c);
            }
            Entry::Eof => break,
            _ => {}
        }
    }
    out
}

impl Book {
    /// What's on from one day to another, both counted.
    pub fn between(&self, from: NaiveDate, to: NaiveDate) -> impl Iterator<Item = &Time> {
        // (two days more: a start is a moment, and days start at different ones)
        let early = zone::less(from, u64::try_from(self.longest).unwrap_or(0) + 2)
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp();
        let i = self.times.partition_point(|t| t.start < early);
        let late = zone::plus(to, 2)
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp();
        self.times[i..]
            .iter()
            .take_while(move |t| t.start < late)
            .filter(move |t| t.first <= to && t.last >= from)
    }
}
