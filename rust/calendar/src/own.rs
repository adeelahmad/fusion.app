//! Events of the owner's own: written in Fusion, kept in `<home>/calendars/own.json`, and given as iCalendar to
//! anything that asks (so they can leave with one file).

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::zone::{self, Tz};

/// How often one happens again.
pub const REPEATS: [&str; 7] = [
    "",
    "daily",
    "weekdays",
    "weekly",
    "fortnightly",
    "monthly",
    "yearly",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    pub id: String,
    pub title: String,
    /// `2026-12-29`, or `2026-12-29T09:30`.
    pub start: String,
    /// The same shape: the last day (counted), or when it ends.
    pub end: String,
    pub place: String,
    pub notes: String,
    pub link: String,
    /// One of [`REPEATS`].
    pub repeats: String,
    /// The last day it happens.
    pub until: String,
    /// Days it was taken off, one by one.
    pub skip: Vec<String>,
    pub changed: f64,
}

fn at(s: &str) -> Option<NaiveDateTime> {
    ["%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
}

impl Own {
    pub fn all_day(&self) -> bool {
        self.start.len() == 10
    }

    /// What was asked, over what's there; what's wrong with it, in words.
    pub fn with(mut self, b: &Value) -> Result<Own, String> {
        let said = |k: &str| b[k].as_str().map(str::trim);
        if let Some(t) = said("title") {
            self.title = t.chars().take(300).collect();
        }
        if self.title.is_empty() {
            return Err("title: what the event is".into());
        }
        for (k, to) in [
            ("place", &mut self.place),
            ("notes", &mut self.notes),
            ("link", &mut self.link),
        ] {
            if let Some(v) = b[k].as_str() {
                *to = v.trim().chars().take(4000).collect();
            }
        }
        if !(self.link.is_empty()
            || self.link.starts_with("https://")
            || self.link.starts_with("http://"))
        {
            return Err("link: a web address, starting with https://".into());
        }
        let moved = said("start").is_some_and(|s| s != self.start);
        // (moved, and no word of when it ends: it stays as long as it was)
        let long = match (at(&self.start), at(&self.end)) {
            (Some(a), Some(b)) => (b - a).max(chrono::TimeDelta::zero()),
            _ => chrono::TimeDelta::hours(1),
        };
        if let Some(s) = said("start") {
            self.start = s.replace(' ', "T").chars().take(16).collect();
        }
        if let Some(s) = said("end") {
            self.end = s.replace(' ', "T").chars().take(16).collect();
        } else if moved {
            self.end = String::new();
        }
        if self.all_day() {
            let first = zone::day(&self.start)
                .ok_or("start: a day like 2026-12-29, or a day and a time like 2026-12-29T09:30")?;
            let last = match self.end.get(..10) {
                Some(d) => zone::day(d).ok_or("end: a day like 2026-12-30")?,
                None => first,
            };
            if last < first {
                return Err("It ends before it starts.".into());
            }
            self.end = last.to_string();
        } else {
            let from = at(&self.start)
                .ok_or("start: a day like 2026-12-29, or a day and a time like 2026-12-29T09:30")?;
            let to = if self.end.is_empty() {
                from + long
            } else {
                at(&self.end).ok_or("end: a day and a time like 2026-12-29T10:30")?
            };
            if to < from {
                return Err("It ends before it starts.".into());
            }
            self.end = to.format("%Y-%m-%dT%H:%M").to_string();
        }
        if let Some(r) = said("repeats") {
            let r = if r == "never" { "" } else { r };
            if !REPEATS.contains(&r) {
                return Err(
                    "repeats: never, daily, weekdays, weekly, fortnightly, monthly or yearly"
                        .into(),
                );
            }
            self.repeats = r.into();
        }
        if let Some(u) = said("until") {
            if !u.is_empty() && zone::day(u).is_none() {
                return Err("until: the last day it happens, like 2027-06-30".into());
            }
            self.until = u.into();
        }
        Ok(self)
    }
}

/// Text as iCalendar writes it.
fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\n")
        .replace('\n', "\\n")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// A line of iCalendar, broken at 75 bytes as the format asks.
fn put(out: &mut String, l: &str) {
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

/// Events as an `.ics` file.
pub fn ics(all: &[Own], z: Tz) -> String {
    let mut out = String::new();
    put(&mut out, "BEGIN:VCALENDAR");
    put(&mut out, "VERSION:2.0");
    put(&mut out, "PRODID:-//Fusion//Calendar//EN");
    put(&mut out, "X-WR-CALNAME:Fusion");
    for e in all {
        let days = e.all_day();
        let stamp = |s: &str| s.replace(['-', ':'], "");
        let when = |name: &str, s: &str| {
            if days {
                format!("{name};VALUE=DATE:{}", stamp(s))
            } else if z == Tz::UTC {
                format!("{name}:{}00Z", stamp(s))
            } else {
                format!("{name};TZID={}:{}00", z.name(), stamp(s))
            }
        };
        put(&mut out, "BEGIN:VEVENT");
        put(&mut out, &format!("UID:{}@fusion", e.id));
        let changed = zone::local(Tz::UTC, e.changed as i64);
        put(
            &mut out,
            &changed.format("DTSTAMP:%Y%m%dT%H%M%SZ").to_string(),
        );
        put(&mut out, &when("DTSTART", &e.start));
        let end = match zone::day(&e.end) {
            Some(d) if days => zone::plus(d, 1).to_string(),
            _ => e.end.clone(),
        };
        put(&mut out, &when("DTEND", &end));
        put(&mut out, &format!("SUMMARY:{}", esc(&e.title)));
        for (k, v) in [("LOCATION", &e.place), ("DESCRIPTION", &e.notes)] {
            if !v.is_empty() {
                put(&mut out, &format!("{k}:{}", esc(v)));
            }
        }
        if !e.link.is_empty() {
            put(
                &mut out,
                &format!("URL:{}", e.link.replace(char::is_whitespace, "")),
            );
        }
        let rule = match e.repeats.as_str() {
            "daily" => "FREQ=DAILY",
            "weekdays" => "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
            "weekly" => "FREQ=WEEKLY",
            "fortnightly" => "FREQ=WEEKLY;INTERVAL=2",
            "monthly" => "FREQ=MONTHLY",
            "yearly" => "FREQ=YEARLY",
            _ => "",
        };
        if !rule.is_empty() {
            let until = match zone::day(&e.until) {
                Some(d) if days => format!(";UNTIL={}", d.format("%Y%m%d")),
                Some(d) => {
                    let end = zone::start_of(z, zone::plus(d, 1)) - 1;
                    zone::local(Tz::UTC, end)
                        .format(";UNTIL=%Y%m%dT%H%M%SZ")
                        .to_string()
                }
                None => String::new(),
            };
            put(&mut out, &format!("RRULE:{rule}{until}"));
            for d in &e.skip {
                let at = if days {
                    d.clone()
                } else {
                    format!("{d}{}", e.start.get(10..).unwrap_or("T00:00"))
                };
                put(&mut out, &when("EXDATE", &at));
            }
        }
        put(&mut out, "END:VEVENT");
    }
    put(&mut out, "END:VCALENDAR");
    out
}
