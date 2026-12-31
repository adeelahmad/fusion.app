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
        // the 3rd of every month
        if kind == "monthly" && i > 1 && nth(l.at(i - 2)).is_some() {
            l.lead(i, &["of"]);
        }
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

/// The days a line says, in its order, each as its first and its last: "tomorrow" is one day, "this week" goes on to
/// Sunday.
pub fn days(line: &str, today: NaiveDate) -> Vec<(NaiveDate, NaiveDate)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let l = Line {
        used: vec![false; words.len()],
        low: words
            .iter()
            .map(|w| {
                let w = w
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase();
                let whose = w.strip_suffix("'s").or_else(|| w.strip_suffix("’s"));
                whose.map_or(w.clone(), str::to_string)
            })
            .collect(),
        words,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < l.len() {
        let (a, b) = (l.at(i), l.at(i + 1));
        let found = match (a, b) {
            ("this", "week") => Some(((today, coming(today, Weekday::Sun)), 2)),
            ("next", "week") => {
                let from = coming(today + Days::new(1), Weekday::Mon);
                Some(((from, from + Days::new(6)), 2))
            }
            ("this" | "the", "weekend") => {
                let sun = coming(today, Weekday::Sun);
                Some(((coming(today, Weekday::Sat).min(sun), sun), 2))
            }
            // ("in 2 days" is one; "in May" says a month, and "a sun" is no Sunday)
            _ if a.len() < 4 && weekday(a).is_some() => None,
            _ => day(&l, i, today).map(|(d, n)| ((d, d), n)),
        };
        match found {
            Some((d, n)) => {
                out.push(d);
                i += n;
            }
            None => i += 1,
        }
    }
    out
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
    // ("dinner at 7" is in the evening, "breakfast at 6" in the morning)
    let says = |all: &[&str]| l.low.iter().any(|w| all.contains(&w.as_str()));
    let part = if says(&["breakfast", "morning"]) {
        'a'
    } else if says(&[
        "dinner", "supper", "drinks", "party", "evening", "tonight", "pub", "cinema", "theatre",
        "concert", "gig",
    ]) {
        'p'
    } else {
        '?'
    };
    let figure = l.low.iter().any(|w| {
        clock(w).is_some_and(|c| c.sure(w)) && w.starts_with(|c: char| c.is_ascii_digit())
    });
    for i in 0..l.len() {
        let w = l.at(i).to_string();
        if w.is_empty() {
            continue;
        }
        let led = i > 0 && matches!(l.at(i - 1), "at" | "from" | "@");
        // (midnight mass 23:30: the figures say when)
        if figure && !led && matches!(w.as_str(), "noon" | "midday" | "midnight") {
            continue;
        }
        // 1-2pm, 9:00–10:30, 10-11.30
        if let Some((a, b)) = w.split_once(['-', '–'])
            && let (Some(x), Some(y)) = (clock(a), clock(b))
            && (led || x.sure(a) || y.sure(b) || y.m > 0 && x.h < y.h)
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
            None => {
                let mut x = x;
                // 7 in the evening
                let mut half = part;
                if l.at(i + n) == "in" && l.at(i + n + 1) == "the" {
                    half = match l.at(i + n + 2) {
                        "morning" => 'a',
                        "afternoon" | "evening" => 'p',
                        _ => '?',
                    };
                    if half != '?' {
                        l.take(i + n, 3);
                    }
                }
                if x.half == '?' && (1..=11).contains(&x.h) && half != '?' {
                    x.half = half;
                }
                Some((x.time()?, None))
            }
        };
    }
    None
}

/// The hour in words or a number: "three", "3".
fn hour(w: &str) -> Option<i64> {
    match w {
        "eleven" => Some(11),
        "twelve" => Some(12),
        "a" | "an" => None,
        _ => count(w).filter(|n| (1..=12).contains(n)),
    }
}

/// Which day of the month a weekday is: "first", "2nd", "last".
fn which(w: &str) -> Option<i32> {
    Some(match w {
        "first" | "1st" => 1,
        "second" | "2nd" => 2,
        "third" | "3rd" => 3,
        "fourth" | "4th" => 4,
        "last" => -1,
        _ => return None,
    })
}

fn short(w: Weekday) -> &'static str {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][w.num_days_from_monday() as usize]
}

/// That weekday of the first month it's still to come in.
fn of_month(today: NaiveDate, n: i32, w: Weekday) -> Option<NaiveDate> {
    (0..3).find_map(|k| {
        let first = today.with_day(1)? + Months::new(k);
        let d = if n > 0 {
            coming(first, w) + Days::new(7 * u64::from(n.unsigned_abs() - 1))
        } else {
            let next = first + Months::new(1);
            coming(next - Days::new(7), w)
        };
        (d >= today).then_some(d)
    })
}

/// The ways people write a time, a stretch of days or a length, each put as the rest of this file reads it: "half past
/// three" is "3:30", "3-5 Feb" is "3 Feb to 5 Feb", "14h" is "14:00", "an hour and a half" is "90 minutes".
fn plain(line: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for w in line.split_whitespace() {
        // Mon/Thu, "Mon, Wed": each day a word of its own
        let days: Vec<&str> = w.trim_end_matches(',').split(['/', '&', '+']).collect();
        if days.len() > 1 && days.iter().all(|d| weekday(&d.to_lowercase()).is_some()) {
            for (k, d) in days.iter().enumerate() {
                if k > 0 {
                    all.push("and".into());
                }
                all.push((*d).into());
            }
        } else {
            all.push(w.into());
        }
    }
    let low: Vec<String> = all
        .iter()
        .map(|w| {
            w.trim_matches([',', ';', '.', '(', ')', '!'])
                .to_lowercase()
        })
        .collect();
    let at = |i: usize| low.get(i).map_or("", String::as_str);
    let digits = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let before = if i > 0 { at(i - 1) } else { "" };
        let (w, a, b) = (at(i), at(i + 1), at(i + 2));
        // half past three, quarter to nine, ten past 4, a quarter past
        let k = usize::from(w == "a" && a == "quarter");
        let n = match at(i + k) {
            "half" => Some(30),
            "quarter" => Some(15),
            w => count(w).filter(|n| k == 0 && matches!(n, 5 | 10 | 20)),
        };
        if let Some(n) = n
            && matches!(at(i + k + 1), "past" | "to")
            && (at(i + k + 1) == "past" || n < 30)
            && (n % 15 == 0 || before == "at")
            && let Some(h) = hour(at(i + k + 2))
        {
            let (h, m) = if at(i + k + 1) == "past" {
                (h, n)
            } else {
                (if h == 1 { 12 } else { h - 1 }, 60 - n)
            };
            out.push(format!("{h}:{m:02}"));
            i += k + 3;
            continue;
        }
        if matches!(a, "o'clock" | "o’clock" | "oclock")
            && let Some(h) = hour(w)
        {
            out.push(format!("{h}:00"));
            i += 2;
            continue;
        }
        // for an hour and a half, for 2 and a half hours
        if before == "for" {
            if matches!(w, "an" | "one" | "1")
                && a == "hour"
                && b == "and"
                && at(i + 3) == "a"
                && at(i + 4) == "half"
            {
                out.extend(["90".into(), "minutes".into()]);
                i += 5;
                continue;
            }
            if let Some(n) = count(w)
                && a == "and"
                && b == "a"
                && at(i + 3) == "half"
                && at(i + 4) == "hours"
            {
                out.extend([(n * 60 + 30).to_string(), "minutes".into()]);
                i += 5;
                continue;
            }
            // 1h30, 1h30m
            if let Some((h, m)) = w.split_once('h')
                && let m = m.trim_end_matches("min").trim_end_matches('m')
                && digits(m)
                && let (Ok(h), Ok(m)) = (h.parse::<i64>(), m.parse::<i64>())
                && h < 24
                && m < 60
            {
                out.extend([(h * 60 + m).to_string(), "minutes".into()]);
                i += 1;
                continue;
            }
        } else if !matches!(before, "in" | "every")
            && let Some((h, m)) = w.split_once('h')
            && digits(h)
            && (m.is_empty() || digits(m) && m.len() == 2)
            && h.parse::<u32>().is_ok_and(|h| h < 24)
        {
            // 14h, 14h30
            out.push(format!("{h:0>2}:{:0>2}", m));
            i += 1;
            continue;
        }
        if let Some(h) = w.strip_suffix("ish").map(|h| h.trim_end_matches('-'))
            && clock(h).is_some()
        {
            out.push(if h.contains([':', 'a', 'p']) {
                h.into()
            } else {
                format!("{h}:00")
            });
            i += 1;
            continue;
        }
        // 1.2.2027
        if w.split('.').count() == 3 && w.split('.').all(digits) && w.len() >= 6 {
            out.push(w.replace('.', "/"));
            i += 1;
            continue;
        }
        // 3-5 Feb, 3 - 5 Feb, 3 to 5 February 2027, Feb 3-5
        let two = w
            .split_once(['-', '–'])
            .map(|(x, y)| (x, y, 1))
            .or_else(|| matches!(a, "-" | "–" | "to").then_some((w, b, 3)));
        if let Some((x, y, k)) = two
            && let (Some(d), Some(e)) = (nth(x), nth(y))
            && d < e
        {
            let after = month(at(i + k)).is_some();
            let year = if after { year(at(i + k + 1)) } else { None };
            let named = month(before).is_some() && (i < 2 || nth(at(i - 2)).is_none());
            if after || named {
                let m = if after { at(i + k) } else { before };
                let y = year.map(|y| y.to_string());
                if after {
                    out.extend([d.to_string(), m.into()]);
                } else {
                    out.push(d.to_string());
                }
                out.extend(y.clone());
                out.extend(["to".into(), e.to_string(), m.into()]);
                out.extend(y.clone());
                i += k + usize::from(after) + usize::from(y.is_some());
                continue;
            }
        }
        // till late says nothing a calendar can keep
        if matches!(w, "till" | "until" | "til") && a == "late" {
            i += 2;
            continue;
        }
        if w == "@" && i > 0 && clock(a).is_none() {
            out.push("at".into());
            i += 1;
            continue;
        }
        // Friday 4, at the end of the line: a time
        if i + 1 == all.len()
            && digits(w)
            && (weekday(before).is_some() || matches!(before, "today" | "tomorrow" | "tmrw"))
            && w.parse::<u32>().is_ok_and(|h| (1..=12).contains(&h))
        {
            out.push("at".into());
        }
        out.push(all[i].clone());
        i += 1;
    }
    out
}

/// "in 30 minutes", "in an hour", "in half an hour": how many minutes from now, and how many words said it.
fn soon(l: &Line, i: usize) -> Option<(i64, usize)> {
    if l.at(i) != "in" {
        return None;
    }
    if l.at(i + 1) == "half" && matches!(l.at(i + 2), "an" | "a") && l.at(i + 3) == "hour" {
        return Some((30, 4));
    }
    let (n, unit) = match l.at(i + 1) {
        w if w.ends_with("min") || w.ends_with("mins") => {
            return Some((
                w.trim_end_matches("mins")
                    .trim_end_matches("min")
                    .parse()
                    .ok()?,
                2,
            ));
        }
        w => (count(w)?, l.at(i + 2)),
    };
    match unit {
        "minute" | "minutes" | "min" | "mins" => Some((n, 3)),
        "hour" | "hours" | "hr" | "hrs" => Some((n * 60, 3)),
        _ => None,
    }
}

/// The days of the week named one after another: "Monday, Wednesday and Friday"; and how many words named them.
fn named(l: &Line, from: usize) -> (Vec<Weekday>, usize) {
    let mut days = Vec::new();
    let mut i = from;
    while let Some(w) = weekday(l.at(i)) {
        days.push(w);
        i += 1;
        if l.at(i) == "and" && weekday(l.at(i + 1)).is_some() {
            i += 1;
        }
    }
    (days, i - from)
}

/// The days a rule is on: what its first day is looked for by.
enum Round {
    Days(Vec<Weekday>),
    Nth(i32, Weekday),
    /// Every so many, from the day that's said.
    From,
}

impl Round {
    fn first(&self, from: NaiveDate) -> Option<NaiveDate> {
        match self {
            Round::Days(all) => all.iter().map(|w| coming(from, *w)).min(),
            Round::Nth(n, w) => of_month(from, *n, *w),
            Round::From => None,
        }
    }
}

/// How it repeats when no one word says it: days of the week, a weekday of the month, every so many.
fn rule(l: &mut Line) -> Option<(String, Round)> {
    let weekly = |days: &[Weekday]| {
        let by: Vec<&str> = days.iter().map(|w| short(*w)).collect();
        Some((
            format!("FREQ=WEEKLY;BYDAY={}", by.join(",")),
            Round::Days(days.to_vec()),
        ))
    };
    let timed = l.low.iter().any(|w| clock(w).is_some_and(|c| c.sure(w)));
    for i in 0..l.len() {
        let every = matches!(l.at(i), "every" | "each");
        // every first Thursday, the last Friday of every month
        let k = i + usize::from(every);
        if let (Some(n), Some(w)) = (which(l.at(k)), weekday(l.at(k + 1))) {
            let tail = match (l.at(k + 2), l.at(k + 3), l.at(k + 4)) {
                ("of", "every" | "each" | "the", "month") => 3,
                ("monthly", ..) => 1,
                ("every" | "each", "month", _) => 2,
                _ if every && l.at(k) != "second" => 0,
                _ => continue,
            };
            l.take(i, k - i + 2 + tail);
            l.lead(i, &["the"]);
            l.lead(i, &["on"]);
            return Some((
                format!("FREQ=MONTHLY;BYDAY={n}{}", short(w)),
                Round::Nth(n, w),
            ));
        }
        // every day except Sunday
        if every && l.at(i + 1) == "day" && matches!(l.at(i + 2), "except" | "but") {
            let (not, n) = named(l, i + 3);
            if n > 0 {
                let all = [
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                    Weekday::Sat,
                    Weekday::Sun,
                ];
                let days: Vec<Weekday> = all.into_iter().filter(|w| !not.contains(w)).collect();
                l.take(i, 3 + n);
                return weekly(&days);
            }
        }
        if every && l.at(i + 1) == "weekend" {
            l.take(i, 2);
            return weekly(&[Weekday::Sat, Weekday::Sun]);
        }
        // every Monday and Thursday; Mon and Thu 6pm ("Monday and Tuesday" alone may be two days away)
        let (days, n) = named(l, k);
        if days.len() > 1 && (every || timed) {
            l.take(i, k - i + n);
            l.lead(i, &["on"]);
            return weekly(&days);
        }
        // every 3 weeks, every 10 days
        if every
            && let Some(n) = count(l.at(i + 1)).filter(|n| (2..100).contains(n))
            && let Some(unit) = match l.at(i + 2) {
                "days" => Some("DAILY"),
                "weeks" if n > 2 => Some("WEEKLY"),
                "months" => Some("MONTHLY"),
                "years" => Some("YEARLY"),
                _ => None,
            }
        {
            l.take(i, 3);
            // (on the day that's said, or today)
            return Some((format!("FREQ={unit};INTERVAL={n}"), Round::From));
        }
    }
    None
}

/// What a line says, as an event's form has it: `{title, start, end, place, repeats}`. `now`: the time where the owner
/// is; `on`: the day they're looking at, for a line that says none.
pub fn event(line: &str, now: NaiveDateTime, on: Option<NaiveDate>) -> Value {
    let written = plain(line);
    let words: Vec<&str> = written.iter().map(String::as_str).collect();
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
    let own = rule(&mut l);
    let kind = if own.is_some() {
        "custom"
    } else {
        repeats(&mut l, &mut each)
    };
    let mut until = None;
    if !kind.is_empty() {
        for i in 0..l.len() {
            if matches!(l.at(i), "until" | "till")
                && let Some((d, n)) = day(&l, i + 1, today)
            {
                until = Some(d);
                l.take(i, n + 1);
                break;
            }
        }
    }
    let mut from_now = None;
    for i in 0..l.len() {
        if let Some((n, k)) = soon(&l, i) {
            from_now = Some(now + TimeDelta::minutes(n));
            l.take(i, k);
            break;
        }
    }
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
        l.lead(i, &["on", "from", "starting", "this", "by"]);
        break;
    }
    // a time today that's gone by is tomorrow's; "Friday 6pm" said on a Friday morning is today
    let time = clocks
        .map(|c| c.0)
        .or_else(|| from_now.map(|t| t.time()))
        .or(NaiveTime::from_hms_opt(19, 0, 0).filter(|_| tonight));
    let start = first
        .or_else(|| from_now.map(|t| t.date()))
        .or_else(|| {
            // (this week's, unless its time today has gone by)
            let gone = time.is_some_and(|t| t <= now.time());
            let round = match (&own, each) {
                (Some((_, r)), _) => r,
                (None, Some(w)) => &Round::Days(vec![w]),
                _ => return None,
            };
            let d = round.first(today)?;
            if gone && d == today {
                round.first(today + Days::new(1))
            } else {
                Some(d)
            }
        })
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
    let mut out =
        json!({"title": title, "start": from, "end": to, "place": place, "repeats": kind});
    if let Some((r, _)) = own {
        out["rule"] = json!(r);
    }
    if let Some(d) = until {
        out["until"] = json!(d.to_string());
    }
    out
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
        for k in ["place", "repeats", "rule", "until"] {
            if let Some(x) = v[k].as_str().filter(|x| !x.is_empty()) {
                out += &format!(" | {x}");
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
    fn other_ways_people_put_it() {
        for (line, is) in [
            (
                "Kick-off 8 Jan 10-11.30",
                "Kick-off | 2027-01-08T10:00..2027-01-08T11:30",
            ),
            (
                "Coffee w/ Tom @ Bean House tmrw 4",
                "Coffee w/ Tom | 2026-12-31T16:00..2026-12-31T17:00 | Bean House",
            ),
            (
                "Book club first Thursday of every month 8pm",
                "Book club | 2027-01-07T20:00..2027-01-07T21:00 | custom | FREQ=MONTHLY;BYDAY=1TH",
            ),
            (
                "Payday the last Friday of the month",
                "Payday | 2027-01-29..2027-01-29 | custom | FREQ=MONTHLY;BYDAY=-1FR",
            ),
            ("Holiday 20-27 July", "Holiday | 2027-07-20..2027-07-27"),
            (
                "Conference 3-5 Feb in Bergen",
                "Conference in Bergen | 2027-02-03..2027-02-05",
            ),
            ("Camp Aug 3-5 2027", "Camp | 2027-08-03..2027-08-05"),
            (
                "Call Marcus in 30 minutes",
                "Call Marcus | 2026-12-30T10:30..2026-12-30T11:30",
            ),
            (
                "Call Marcus in an hour",
                "Call Marcus | 2026-12-30T11:00..2026-12-30T12:00",
            ),
            (
                "Dinner at Grace's on 2 January at 7",
                "Dinner | 2027-01-02T19:00..2027-01-02T20:00 | Grace's",
            ),
            (
                "Run at 7 in the evening on Friday",
                "Run | 2027-01-01T19:00..2027-01-01T20:00",
            ),
            (
                "Haircut next Wednesday at half past three",
                "Haircut | 2027-01-06T15:30..2027-01-06T16:30",
            ),
            (
                "Vet 1 Feb 2027 at quarter to nine",
                "Vet | 2027-02-01T08:45..2027-02-01T09:45",
            ),
            (
                "Yoga every Monday and Thursday at 6pm",
                "Yoga | 2026-12-31T18:00..2026-12-31T19:00 | custom | FREQ=WEEKLY;BYDAY=MO,TH",
            ),
            (
                "Yoga Mon/Wed/Fri 6pm until 31 March",
                "Yoga | 2026-12-30T18:00..2026-12-30T19:00 | custom | FREQ=WEEKLY;BYDAY=MO,WE,FR | 2027-03-31",
            ),
            (
                "Choir every Tuesday 7pm until 30 June",
                "Choir | 2027-01-05T19:00..2027-01-05T20:00 | weekly | 2027-06-30",
            ),
            (
                "Gym every day except Sunday 7am",
                "Gym | 2026-12-31T07:00..2026-12-31T08:00 | custom | FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR,SA",
            ),
            (
                "Water the ferns every 3 weeks",
                "Water the ferns | 2026-12-30..2026-12-30 | custom | FREQ=WEEKLY;INTERVAL=3",
            ),
            (
                "Vet 1.2.2027 11:00",
                "Vet | 2027-02-01T11:00..2027-02-01T12:00",
            ),
            (
                "New Year's Eve party tomorrow 9pm till late",
                "New Year's Eve party | 2026-12-31T21:00..2026-12-31T22:00",
            ),
            (
                "Meeting at 14h",
                "Meeting | 2026-12-30T14:00..2026-12-30T15:00",
            ),
            (
                "Drinks 5ish Friday",
                "Drinks | 2027-01-01T17:00..2027-01-01T18:00",
            ),
            (
                "Rent 3rd of every month",
                "Rent | 2027-01-03..2027-01-03 | monthly",
            ),
            ("Pay tax by 31 January", "Pay tax | 2027-01-31..2027-01-31"),
            (
                "Midnight mass 24 December 23:30",
                "Midnight mass | 2027-12-24T23:30..2027-12-25T00:30",
            ),
            (
                "Physio Friday 1pm for an hour and a half",
                "Physio | 2027-01-01T13:00..2027-01-01T14:30",
            ),
            (
                "Physio Friday 1pm for 1h30",
                "Physio | 2027-01-01T13:00..2027-01-01T14:30",
            ),
            ("Read 1984 on Sunday", "Read 1984 | 2027-01-03..2027-01-03"),
            (
                "Call 555-0199 at 3pm",
                "Call 555-0199 | 2026-12-30T15:00..2026-12-30T16:00",
            ),
            (
                "Tidy Mum and Dad's half of the garage",
                "Tidy Mum and Dad's half of the garage | 2026-12-30..2026-12-30",
            ),
            (
                "Back to back 3 to 5 reviews",
                "Back to back 3 to 5 reviews | 2026-12-30..2026-12-30",
            ),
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

#[cfg(test)]
mod days_tests {
    use super::*;

    #[test]
    fn days_as_people_say_them() {
        let wed = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        for (line, want) in [
            ("buy varnish on Friday", "2027-01-01"),
            ("dinner with Greta tomorrow at 19:00", "2026-12-31"),
            ("what's on tomorrow?", "2026-12-31"),
            ("what is Friday's plan", "2027-01-01"),
            ("this week", "2026-12-30 2027-01-03"),
            ("next week?", "2027-01-04 2027-01-10"),
            ("the weekend", "2027-01-02 2027-01-03"),
            ("on 5 January and 7 January", "2027-01-05, 2027-01-07"),
            ("in 2 days", "2027-01-01"),
            ("the sun may shine", ""),
        ] {
            let said: Vec<String> = days(line, wed)
                .iter()
                .map(|(a, b)| match a == b {
                    true => a.to_string(),
                    false => format!("{a} {b}"),
                })
                .collect();
            assert_eq!(said.join(", "), want, "{line}");
        }
    }
}
