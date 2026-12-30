//! An event out of a line someone types: "Lunch with Ruth Friday 1pm at the Red Lion". By rules, on this computer; what
//! isn't a day, a time, a length, a repeat or a place is what the event is called.

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Weekday};
use serde_json::{Value, json};

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn weekday(w: &str) -> Option<Weekday> {
    Some(match w {
        "monday" | "mon" | "mondays" => Weekday::Mon,
        "tuesday" | "tue" | "tues" | "tuesdays" => Weekday::Tue,
        "wednesday" | "wed" | "weds" | "wednesdays" => Weekday::Wed,
        "thursday" | "thu" | "thur" | "thurs" | "thursdays" => Weekday::Thu,
        "friday" | "fri" | "fridays" => Weekday::Fri,
        "saturday" | "sat" | "saturdays" => Weekday::Sat,
        "sunday" | "sun" | "sundays" => Weekday::Sun,
        _ => return None,
    })
}

/// "january", "jan"; "may" and "march" are words too, so whoever asks looks for a number beside it.
fn month(w: &str) -> Option<u32> {
    if w.len() < 3 {
        return None;
    }
    let k = MONTHS.iter().position(|m| {
        *m == w || w.len() == 3 && m.starts_with(w) || w == "sept" && m.starts_with(w)
    })?;
    u32::try_from(k + 1).ok()
}

fn count(w: &str) -> Option<i64> {
    let words = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    match w {
        "a" | "an" => Some(1),
        _ => words
            .iter()
            .position(|x| *x == w)
            .and_then(|n| i64::try_from(n).ok())
            .or_else(|| w.parse().ok().filter(|n| (0..1000).contains(n))),
    }
}

/// "15", "15th".
fn nth(w: &str) -> Option<u32> {
    let d = w
        .strip_suffix("st")
        .or_else(|| w.strip_suffix("nd"))
        .or_else(|| w.strip_suffix("rd"))
        .or_else(|| w.strip_suffix("th"))
        .unwrap_or(w);
    d.parse().ok().filter(|n| (1..=31).contains(n))
}

/// A time as it's written, and whether it says which half of the day it's in.
#[derive(Clone, Copy)]
struct Clock {
    h: u32,
    m: u32,
    /// 'a', 'p', '2' (24-hour), or '?' for a bare number.
    half: char,
}

fn clock(w: &str) -> Option<Clock> {
    match w {
        "noon" | "midday" => {
            return Some(Clock {
                h: 12,
                m: 0,
                half: '2',
            });
        }
        "midnight" => {
            return Some(Clock {
                h: 0,
                m: 0,
                half: '2',
            });
        }
        _ => {}
    }
    let (n, half) = [("a.m", 'a'), ("p.m", 'p'), ("am", 'a'), ("pm", 'p')]
        .iter()
        .find_map(|(s, h)| Some((w.strip_suffix(s)?, *h)))
        .unwrap_or((w, '?'));
    let (h, m) = match n.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => (h, m.parse::<u32>().ok()?),
        Some(_) => return None,
        None => (n, 0),
    };
    if h.is_empty() || h.len() > 2 || !h.bytes().all(|b| b.is_ascii_digit()) || m > 59 {
        return None;
    }
    let two = h.len() == 2 && h.starts_with('0');
    let h: u32 = h.parse().ok()?;
    let half = if half == '?' && n.contains(':') && (h > 12 || h == 0 || two) {
        '2'
    } else {
        half
    };
    let ok = if matches!(half, 'a' | 'p') {
        (1..=12).contains(&h)
    } else {
        h < 24
    };
    ok.then_some(Clock { h, m, half })
}

impl Clock {
    /// Whether it can be nothing but a time: "1pm", "13:30", "9:15", "noon".
    fn sure(self, w: &str) -> bool {
        self.half != '?' || w.contains(':')
    }

    /// The hour of the day. A bare 1 to 6 is in the afternoon, 7 to 11 in the morning.
    fn time(self) -> Option<NaiveTime> {
        let h = match (self.half, self.h) {
            ('a', 12) => 0,
            ('p', h) if h < 12 => h + 12,
            ('?', h @ 1..=6) => h + 12,
            (_, h) => h,
        };
        NaiveTime::from_hms_opt(h, self.m, 0)
    }
}

/// Two times: "1-2pm", "from 9 to 11". What the last says of its half counts for the first.
fn pair(mut a: Clock, mut b: Clock) -> Option<(NaiveTime, NaiveTime)> {
    if a.half == '?' && matches!(b.half, 'a' | 'p') {
        // (11-1pm is from the morning)
        a.half = if b.half == 'p' && a.h % 12 > b.h % 12 {
            'a'
        } else {
            b.half
        };
    }
    let from = a.time()?;
    if b.half == '?' && b.time()? <= from && b.h < 12 {
        b.half = if b.h + 12 > 23 { '2' } else { 'p' };
    }
    Some((from, b.time()?))
}

struct Line<'a> {
    words: Vec<&'a str>,
    low: Vec<String>,
    used: Vec<bool>,
}

impl Line<'_> {
    fn at(&self, i: usize) -> &str {
        match self.used.get(i) {
            Some(false) => &self.low[i],
            _ => "",
        }
    }

    fn take(&mut self, from: usize, n: usize) {
        for u in self.used.iter_mut().skip(from).take(n) {
            *u = true;
        }
    }

    /// Takes the little words that lead to what was taken.
    fn lead(&mut self, from: usize, which: &[&str]) {
        if from > 0 && which.contains(&self.at(from - 1)) {
            self.take(from - 1, 1);
        }
    }

    fn len(&self) -> usize {
        self.words.len()
    }
}

/// The first such day after `from`, or `from` itself.
fn coming(from: NaiveDate, w: Weekday) -> NaiveDate {
    let n = (w.num_days_from_monday() + 7 - from.weekday().num_days_from_monday()) % 7;
    from + Days::new(u64::from(n))
}

/// A day and month with no year is the next one there is.
fn dated(today: NaiveDate, y: Option<i32>, m: u32, d: u32) -> Option<NaiveDate> {
    if let Some(y) = y {
        return NaiveDate::from_ymd_opt(if y < 100 { y + 2000 } else { y }, m, d);
    }
    (0..5)
        .filter_map(|n| NaiveDate::from_ymd_opt(today.year() + n, m, d))
        .find(|x| *x >= today)
}

fn year(w: &str) -> Option<i32> {
    w.parse()
        .ok()
        .filter(|y| w.len() == 4 && (1970..=2200).contains(y))
}

fn repeats(l: &mut Line, day: &mut Option<Weekday>) -> &'static str {
    for i in 0..l.len() {
        let one = match l.at(i) {
            "daily" => "daily",
            "weekly" => "weekly",
            "fortnightly" | "biweekly" => "fortnightly",
            "monthly" => "monthly",
            "yearly" | "annually" => "yearly",
            _ => "",
        };
        if !one.is_empty() {
            l.take(i, 1);
            return one;
        }
        if !matches!(l.at(i), "every" | "each") {
            continue;
        }
        let next = l.at(i + 1).to_string();
        let (kind, n) = match next.as_str() {
            "day" => ("daily", 2),
            "weekday" => ("weekdays", 2),
            "week" => ("weekly", 2),
            "fortnight" => ("fortnightly", 2),
            "month" => ("monthly", 2),
            "year" => ("yearly", 2),
            "other" | "second" if l.at(i + 2) == "week" => ("fortnightly", 3),
            "two" | "2" if l.at(i + 2) == "weeks" => ("fortnightly", 3),
            "other" | "second" if weekday(l.at(i + 2)).is_some() => {
                *day = weekday(l.at(i + 2));
                ("fortnightly", 3)
            }
            w if weekday(w).is_some() => {
                *day = weekday(w);
                ("weekly", 2)
            }
            _ => continue,
        };
        l.take(i, n);
        return kind;
    }
    ""
}

/// The day said, and how many words said it.
fn day(l: &Line, i: usize, today: NaiveDate) -> Option<(NaiveDate, usize)> {
    let plus = |n: u64| today.checked_add_days(Days::new(n));
    let (a, b, c) = (l.at(i), l.at(i + 1), l.at(i + 2));
    match a {
        "today" | "tonight" => return Some((today, 1)),
        "tomorrow" | "tmrw" => return Some((plus(1)?, 1)),
        "next" if b == "week" => return Some((coming(plus(1)?, Weekday::Mon), 2)),
        "next" if b == "month" => return Some((today.with_day(1)? + Months::new(1), 2)),
        // next Friday: the one of the week after this one
        "next" => return Some((coming(coming(plus(1)?, Weekday::Mon), weekday(b)?), 2)),
        "this" => return Some((coming(today, weekday(b)?), 2)),
        "in" => {
            let n = u64::try_from(count(b)?).ok()?;
            return match c {
                "day" | "days" => Some((plus(n)?, 3)),
                "week" | "weeks" => Some((plus(7 * n)?, 3)),
                "month" | "months" => Some((
                    today.checked_add_months(Months::new(u32::try_from(n).ok()?))?,
                    3,
                )),
                _ => None,
            };
        }
        _ => {}
    }
    if let Some(w) = weekday(a) {
        // (on a Friday, Friday is the next one; "Friday 15 January" is that day)
        return Some((coming(plus(1)?, w), 1));
    }
    if let Ok(d) = NaiveDate::parse_from_str(a, "%Y-%m-%d") {
        return Some((d, 1));
    }
    if let Some(d) = a
        .split('/')
        .map(|p| p.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()
        && let [d, m, ..] = d[..]
        && d <= 31
    {
        // (15/1 and 1/15 can each be one day only; 3/4 is the third of April)
        let y = a.split('/').nth(2).and_then(|y| y.parse().ok());
        return Some((dated(today, y, m, d).or_else(|| dated(today, y, d, m))?, 1));
    }
    let long =
        |y: Option<i32>, m, d, n| Some((dated(today, y, m, d)?, n + usize::from(y.is_some())));
    // 15 January, 15th of January, January 15; each with a year or without
    if let Some(d) = nth(a) {
        if let Some(m) = month(b) {
            return long(year(c), m, d, 2);
        }
        if b == "of" {
            return long(year(l.at(i + 3)), month(c)?, d, 3);
        }
        // the 15th
        if a.ends_with("th") || a.ends_with("st") || a.ends_with("nd") || a.ends_with("rd") {
            let here = today.with_day(d).filter(|x| *x >= today);
            let next = || (1..4).find_map(|n| (today.with_day(1)? + Months::new(n)).with_day(d));
            return Some((here.or_else(next)?, 1));
        }
    }
    if let Some(m) = month(a) {
        return long(year(c), m, nth(b)?, 2);
    }
    None
}

/// "for 2 hours", "for 1.5 hours", "for 45 min": minutes.
fn long(l: &Line, i: usize) -> Option<(i64, usize)> {
    if l.at(i) != "for" {
        return None;
    }
    let (n, unit) = (l.at(i + 1), l.at(i + 2));
    if n == "half" && matches!(unit, "an" | "a") && l.at(i + 3) == "hour" {
        return Some((30, 4));
    }
    let hours = matches!(unit, "hour" | "hours" | "hr" | "hrs" | "h");
    if hours && n.contains('.') {
        let h: f64 = n.parse().ok().filter(|h| (0.0..=24.0).contains(h))?;
        return Some(((h * 60.0).round() as i64, 3));
    }
    if let Some((c, u)) = n.find(|c: char| !c.is_ascii_digit()).map(|k| n.split_at(k)) {
        let c = c.parse::<i64>().ok();
        match (c, u) {
            (Some(c), "h" | "hr" | "hrs") => return Some((c * 60, 2)),
            (Some(c), "m" | "min" | "mins") => return Some((c, 2)),
            _ => {}
        }
    }
    let n = count(n)?;
    match unit {
        _ if hours => Some((n * 60, 3)),
        "minutes" | "minute" | "min" | "mins" => Some((n, 3)),
        "days" | "day" => Some((n * 1440, 3)),
        _ => None,
    }
}

fn times(l: &mut Line) -> Option<(NaiveTime, Option<NaiveTime>)> {
    for i in 0..l.len() {
        let w = l.at(i).to_string();
        if w.is_empty() {
            continue;
        }
        let led = i > 0 && matches!(l.at(i - 1), "at" | "from" | "@");
        // 1-2pm, 9:00–10:30
        if let Some((a, b)) = w.split_once(['-', '–'])
            && let (Some(x), Some(y)) = (clock(a), clock(b))
            && (led || x.sure(a) || y.sure(b))
        {
            l.take(i, 1);
            l.lead(i, &["at", "from", "@"]);
            let (a, b) = pair(x, y)?;
            return Some((a, Some(b)));
        }
        let Some(x) = clock(&w) else {
            continue;
        };
        // 1 pm
        let (x, n) = match l.at(i + 1) {
            h @ ("am" | "pm") if (1..=12).contains(&x.h) => (
                Clock {
                    half: if h == "am" { 'a' } else { 'p' },
                    ..x
                },
                2,
            ),
            _ => (x, 1),
        };
        let to = matches!(l.at(i + n), "to" | "until" | "till" | "-" | "–");
        let (y, m) = match clock(l.at(i + n + 1)).filter(|_| to) {
            Some(y) => match l.at(i + n + 2) {
                h @ ("am" | "pm") => (
                    Some(Clock {
                        half: if h == "am" { 'a' } else { 'p' },
                        ..y
                    }),
                    3,
                ),
                _ => (Some(y), 2),
            },
            None => (None, 0),
        };
        let sure =
            led || n == 2 || x.sure(&w) || m == 3 || y.is_some_and(|y| y.sure(l.at(i + n + 1)));
        if !sure {
            continue;
        }
        l.take(i, n + m);
        l.lead(i, &["at", "from", "@"]);
        return match y {
            Some(y) => pair(x, y).map(|(a, b)| (a, Some(b))),
            None => Some((x.time()?, None)),
        };
    }
    None
}

/// What a line says, as an event's form has it: `{title, start, end, place, repeats}`. `now`: the time where the owner
/// is; `on`: the day they're looking at, for a line that says none.
pub fn event(line: &str, now: NaiveDateTime, on: Option<NaiveDate>) -> Value {
    let words: Vec<&str> = line.split_whitespace().collect();
    let low: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_matches([',', ';', '.', '(', ')', '!'])
                .to_lowercase()
        })
        .collect();
    let mut l = Line {
        used: vec![false; words.len()],
        words,
        low,
    };
    let today = now.date();
    let mut each = None;
    let kind = repeats(&mut l, &mut each);
    let tonight = (0..l.len()).any(|i| l.at(i) == "tonight");
    let clocks = times(&mut l);
    let mut length = None;
    for i in 0..l.len() {
        if let Some((n, k)) = long(&l, i) {
            length = Some(n);
            l.take(i, k);
            break;
        }
    }
    let mut first = None;
    let mut last = None;
    for i in 0..l.len() {
        let Some((mut d, mut n)) = day(&l, i, today) else {
            continue;
        };
        // "Friday 15 January", "Friday the 15th"
        let skip = usize::from(l.at(i + n) == "the");
        if weekday(l.at(i)).is_some()
            && let Some((e, m)) = day(&l, i + n + skip, today)
            && (l.at(i + n + skip).starts_with(|c: char| c.is_ascii_digit())
                || nth(l.at(i + n + skip)).is_some()
                || month(l.at(i + n + skip)).is_some())
        {
            (d, n) = (e, n + skip + m);
        }
        // "3 March to 6 March", "Friday to Sunday"
        if matches!(l.at(i + n), "to" | "until" | "till" | "-" | "–")
            && clocks.is_none()
            && let Some((e, m)) = day(&l, i + n + 1, today)
        {
            last = (0..60)
                .step_by(7)
                .map(|w| e + Days::new(w))
                .find(|e| *e >= d);
            n += 1 + m;
        }
        first = Some(d);
        l.take(i, n);
        l.lead(i, &["the"]);
        l.lead(i, &["on", "from", "starting", "this"]);
        break;
    }
    // a time today that's gone by is tomorrow's; "Friday 6pm" said on a Friday morning is today
    let time = clocks
        .map(|c| c.0)
        .or(NaiveTime::from_hms_opt(19, 0, 0).filter(|_| tonight));
    let start = first
        .or_else(|| each.map(|w| coming(today, w)))
        .unwrap_or_else(|| match (on, time) {
            (Some(d), _) => d,
            (None, Some(t)) if t <= now.time() => today + Days::new(1),
            _ => today,
        });
    // the place: what follows "at", up to something else that was understood
    let mut place = String::new();
    let mut title_end = l.len();
    if let Some(i) = (1..l.len()).rev().find(|i| l.at(*i) == "at") {
        let to = (i + 1..l.len()).find(|k| l.used[*k]).unwrap_or(l.len());
        let left = (0..i).any(|k| !l.used[k]);
        if to > i + 1 && left {
            place = l.words[i + 1..to]
                .join(" ")
                .trim_end_matches([',', '.'])
                .to_string();
            l.take(i, to - i);
        }
        title_end = title_end.min(l.len());
    }
    let mut title: Vec<&str> = (0..title_end)
        .filter(|i| !l.used[*i])
        .map(|i| l.words[i])
        .collect();
    // (left over from what was taken: "Dinner on")
    while title.len() > 1
        && title
            .last()
            .is_some_and(|w| matches!(w.to_lowercase().as_str(), "on" | "at" | "from" | "," | "-"))
    {
        title.pop();
    }
    let title = title.join(" ");
    let title = title.trim_matches([',', ' ']);
    let mut cs = title.chars();
    let title: String = cs
        .next()
        .map(|c| c.to_uppercase().chain(cs).collect())
        .unwrap_or_default();
    let (from, to) = match time {
        Some(t) => {
            let from = start.and_time(t);
            let to = match (clocks.and_then(|c| c.1), length) {
                (Some(e), _) if e > t => start.and_time(e),
                // (10pm to 1am ends the day after)
                (Some(e), _) => (start + Days::new(1)).and_time(e),
                (None, Some(n)) => from + TimeDelta::minutes(n.clamp(1, 60 * 24 * 60)),
                (None, None) => from + TimeDelta::hours(1),
            };
            let f = |t: NaiveDateTime| t.format("%Y-%m-%dT%H:%M").to_string();
            (f(from), f(to))
        }
        None => {
            let days = length.map_or(0, |n| (n / 1440 - 1).max(0));
            let end = last.unwrap_or(start + Days::new(u64::try_from(days).unwrap_or(0)));
            (start.to_string(), end.to_string())
        }
    };
    json!({"title": title, "start": from, "end": to, "place": place, "repeats": kind})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(line: &str) -> String {
        // a Wednesday, ten in the morning
        let now = NaiveDate::from_ymd_opt(2026, 12, 30)
            .unwrap()
            .and_hms_opt(10, 0, 0)
            .unwrap();
        let v = event(line, now, None);
        let s = |k: &str| v[k].as_str().unwrap().to_string();
        let mut out = format!("{} | {}..{}", s("title"), s("start"), s("end"));
        for k in ["place", "repeats"] {
            if !s(k).is_empty() {
                out += &format!(" | {}", s(k));
            }
        }
        out
    }

    #[test]
    fn lines_people_type() {
        for (line, is) in [
            (
                "Lunch with Ruth Friday 1pm",
                "Lunch with Ruth | 2027-01-01T13:00..2027-01-01T14:00",
            ),
            (
                "lunch with Ruth on Friday at 1 at the Red Lion",
                "Lunch with Ruth | 2027-01-01T13:00..2027-01-01T14:00 | the Red Lion",
            ),
            (
                "Dentist tomorrow 9:15",
                "Dentist | 2026-12-31T09:15..2026-12-31T10:15",
            ),
            (
                "Standup 9-9:30am every weekday",
                "Standup | 2026-12-31T09:00..2026-12-31T09:30 | weekdays",
            ),
            (
                "Choir every Tuesday 7pm to 9pm",
                "Choir | 2027-01-05T19:00..2027-01-05T21:00 | weekly",
            ),
            (
                "Holiday 3 March to 10 March",
                "Holiday | 2027-03-03..2027-03-10",
            ),
            (
                "Anna’s birthday 15 January every year",
                "Anna’s birthday | 2027-01-15..2027-01-15 | yearly",
            ),
            (
                "Party Saturday 9pm - 1am",
                "Party | 2027-01-02T21:00..2027-01-03T01:00",
            ),
            (
                "Call the bank at noon",
                "Call the bank | 2026-12-30T12:00..2026-12-30T13:00",
            ),
            (
                "Call the bank at 9",
                "Call the bank | 2026-12-31T09:00..2026-12-31T10:00",
            ),
            (
                "Train to York next Friday 07:45 for 2 hours",
                "Train to York | 2027-01-08T07:45..2027-01-08T09:45",
            ),
            (
                "Meet 5 people from 11 to 1 on 2027-02-01",
                "Meet 5 people | 2027-02-01T11:00..2027-02-01T13:00",
            ),
            (
                "Dinner tonight",
                "Dinner | 2026-12-30T19:00..2026-12-30T20:00",
            ),
            (
                "Trip in 2 weeks for 3 days",
                "Trip | 2027-01-13..2027-01-15",
            ),
            (
                "Rent due the 1st monthly",
                "Rent due | 2027-01-01..2027-01-01 | monthly",
            ),
            (
                "Swim Friday 15 January 6 pm for 45 min",
                "Swim | 2027-01-15T18:00..2027-01-15T18:45",
            ),
            (
                "Review chapter 4",
                "Review chapter 4 | 2026-12-30..2026-12-30",
            ),
            (
                "Exam 15/2 14:00",
                "Exam | 2027-02-15T14:00..2027-02-15T15:00",
            ),
            ("Exam March 3 2028", "Exam | 2028-03-03..2028-03-03"),
            ("Friday", " | 2027-01-01..2027-01-01"),
            (
                "March for peace",
                "March for peace | 2026-12-30..2026-12-30",
            ),
            ("", " | 2026-12-30..2026-12-30"),
        ] {
            assert_eq!(said(line), is, "{line}");
        }
    }

    #[test]
    fn anything_at_all_is_a_line() {
        let now = NaiveDate::from_ymd_opt(2027, 1, 31)
            .unwrap()
            .and_hms_opt(23, 59, 0)
            .unwrap();
        for a in [
            "at",
            "at at",
            "every",
            "for",
            "in",
            "31/31",
            "99:99",
            "0am",
            "in 999 months",
            "next",
            "31st",
            "for 999 days",
            "-",
            "–-–",
            "é at 1pm–",
            "1-",
            "29 feb",
        ] {
            let v = event(a, now, None);
            assert!(
                crate::change::fresh("x", &v, chrono_tz::Europe::London).is_ok()
                    || v["title"] == "",
                "{a}: {v}"
            );
        }
    }
}
