//! Days, as said: "tomorrow", "by Friday", "agle hafte", "on the 5th", from the day it was said on. Days only, in the
//! owner's own calendar; no time zones (the caller gives the day a recording was made on, where the owner lives).

use std::sync::LazyLock;

use regex::Regex;

/// A day: days since 1 January 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(pub i64);

impl Day {
    /// The day of a year, month and day (Howard Hinnant's `days_from_civil`); None for a day no calendar has.
    pub fn of(y: i64, m: i64, d: i64) -> Option<Day> {
        if !(1..=12).contains(&m) || d < 1 || d > days_in(y, m) {
            return None;
        }
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(Day(era * 146_097 + doe - 719_468))
    }

    /// `2026-12-27`.
    pub fn parse(s: &str) -> Option<Day> {
        let mut p = s.trim().splitn(3, '-').map(|x| x.parse::<i64>().ok());
        Day::of(p.next()??, p.next()??, p.next()??)
    }

    pub fn ymd(self) -> (i64, i64, i64) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (yoe + era * 400 + i64::from(m <= 2), m, d)
    }

    pub fn text(self) -> String {
        let (y, m, d) = self.ymd();
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// 0 Monday to 6 Sunday.
    pub fn weekday(self) -> i64 {
        (self.0 + 3).rem_euclid(7)
    }
}

fn days_in(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn month_end(d: Day, ahead: i64) -> Option<Day> {
    let (y, m, _) = d.ymd();
    let k = y * 12 + (m - 1) + ahead;
    let (y, m) = (k.div_euclid(12), k.rem_euclid(12) + 1);
    Day::of(y, m, days_in(y, m))
}

pub(crate) type Pattern = LazyLock<Option<Regex>>;

/// A fixed pattern (the tests compile each: a bad one never matches rather than stopping anything).
macro_rules! pattern {
    ($name:ident, $text:expr) => {
        pub(crate) static $name: $crate::when::Pattern =
            std::sync::LazyLock::new(|| regex::Regex::new($text).ok());
    };
}
pub(crate) use pattern;

pub(crate) fn has(p: &Pattern, t: &str) -> bool {
    p.as_ref().is_some_and(|r| r.is_match(t))
}

pattern!(
    TODAY,
    r"(?i)\b(?:today|tonight|this (?:afternoon|evening)|aaj|aj raat|in an hour)\b|آج|आज|ਅੱਜ"
);
pattern!(
    AFTER_TOMORROW,
    r"(?i)\b(?:day after tomorrow|parson|parso)\b|پرسوں|परसों|ਪਰਸੋਂ"
);
// "kal" is yesterday too: only read as tomorrow, because only what is still to come is asked about
pattern!(
    TOMORROW,
    r"(?i)\b(?:tomorrow|tmrw|kal|kall)\b|(?:^|\s)کل(?:\s|$)|(?:^|\s)कल(?:\s|$)|ਕੱਲ੍ਹ|ਕੱਲ"
);
pattern!(
    WEEKDAY,
    r"(?i)\b(?:(next|this|on|by|before|until)\s+)?(monday|tuesday|wednesday|thursday|friday|saturday|sunday|jumma|juma|jummah|jumerat|itwar)\b"
);
pattern!(
    WEEKEND,
    r"(?i)\b(?:this|at the|on the|over the|by the) weekend\b"
);
pattern!(
    NEXT_WEEK,
    r"(?i)\b(?:next week|agle hafte|agle haftay|agley hafte)\b|اگلے ہفتے|अगले हफ़?्ते"
);
pattern!(
    END_WEEK,
    r"(?i)\b(?:end of (?:the|this) week|later this week|this week)\b"
);
pattern!(
    END_MONTH,
    r"(?i)\b(?:end of (?:the|this) month|later this month|this month)\b"
);
pattern!(
    NEXT_MONTH,
    r"(?i)\b(?:next month|agle mahine|agle maheene)\b|اگلے مہینے|अगले महीने"
);
pattern!(
    IN_SOME,
    r"(?i)\b(?:in|within) (a|an|one|two|three|four|five|six|a couple of|a few|\d{1,2}) (day|week|month)s?\b"
);
// "a week on Saturday", "three weeks today", "Friday week", "a fortnight today"
pattern!(
    WEEKS_ON,
    r"(?i)\b(a|one|two|three|four|five|six|\d{1,2}) (week|fortnight)s? (?:(?:on|from|this|next) )?(today|tomorrow|monday|tuesday|wednesday|thursday|friday|saturday|sunday)\b"
);
pattern!(
    WEEKDAY_WEEK,
    r"(?i)\b(tomorrow|monday|tuesday|wednesday|thursday|friday|saturday|sunday) (week|fortnight)\b"
);
pattern!(
    MONTH_DAY,
    r"(?i)\b(?:(\d{1,2})(?:st|nd|rd|th)?(?: of)? (january|february|march|april|may|june|july|august|september|october|november|december)|(january|february|march|april|may|june|july|august|september|october|november|december) (?:the )?(\d{1,2})(?:st|nd|rd|th)?)\b"
);
pattern!(
    ON_THE,
    r"(?i)\b(?:on|by|before) the (\d{1,2})(?:st|nd|rd|th)\b"
);

#[cfg(test)]
pub(crate) fn patterns() -> Vec<&'static Pattern> {
    vec![
        &TODAY,
        &AFTER_TOMORROW,
        &TOMORROW,
        &WEEKDAY,
        &WEEKEND,
        &NEXT_WEEK,
        &END_WEEK,
        &END_MONTH,
        &NEXT_MONTH,
        &IN_SOME,
        &WEEKS_ON,
        &WEEKDAY_WEEK,
        &MONTH_DAY,
        &ON_THE,
    ]
}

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

fn weekday_of(name: &str) -> Option<i64> {
    Some(match name.to_lowercase().as_str() {
        "monday" => 0,
        "tuesday" => 1,
        "wednesday" => 2,
        "thursday" | "jumerat" => 3,
        "friday" | "jumma" | "juma" | "jummah" => 4,
        "saturday" => 5,
        "sunday" | "itwar" => 6,
        _ => return None,
    })
}

/// A number as said: "a", "three", "10".
pub fn count(word: &str) -> Option<i64> {
    Some(match word.to_lowercase().as_str() {
        "a" | "an" | "one" => 1,
        "two" | "a couple of" => 2,
        "three" | "a few" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        n => n.parse::<i64>().ok()?,
    })
}

/// The day `text` says something is to happen, said on `from`; None when it names none. A stretch ("next week") is
/// its last day: nothing is late before it is over.
pub fn due(text: &str, from: Day) -> Option<Day> {
    if let Some(c) = MONTH_DAY.as_ref().and_then(|r| r.captures(text)) {
        let g = |i: usize| c.get(i).map(|m| m.as_str().to_lowercase());
        let d = g(1).or_else(|| g(4))?.parse::<i64>().ok()?;
        let name = g(2).or_else(|| g(3))?;
        let m = MONTHS.iter().position(|x| *x == name)? as i64 + 1;
        let (y, _, _) = from.ymd();
        return [Day::of(y, m, d), Day::of(y + 1, m, d)]
            .into_iter()
            .flatten()
            .find(|x| *x >= from);
    }
    // the day named, then the weeks on top of it
    let on = |name: &str| match name.to_lowercase().as_str() {
        "today" => Some(0),
        "tomorrow" => Some(1),
        n => weekday_of(n).map(|w| match (w - from.weekday()).rem_euclid(7) {
            0 => 7,
            d => d,
        }),
    };
    let weeks = |unit: &str| {
        if unit.eq_ignore_ascii_case("fortnight") {
            14
        } else {
            7
        }
    };
    if let Some(c) = WEEKS_ON.as_ref().and_then(|r| r.captures(text)) {
        let n = count(c.get(1)?.as_str())?;
        return Some(Day(from.0
            + on(c.get(3)?.as_str())?
            + n * weeks(c.get(2)?.as_str())));
    }
    if let Some(c) = WEEKDAY_WEEK.as_ref().and_then(|r| r.captures(text)) {
        return Some(Day(from.0
            + on(c.get(1)?.as_str())?
            + weeks(c.get(2)?.as_str())));
    }
    if has(&AFTER_TOMORROW, text) {
        return Some(Day(from.0 + 2));
    }
    if has(&TOMORROW, text) {
        return Some(Day(from.0 + 1));
    }
    if let Some(c) = WEEKDAY.as_ref().and_then(|r| r.captures(text)) {
        let want = weekday_of(c.get(2)?.as_str())?;
        let mut ahead = (want - from.weekday()).rem_euclid(7);
        if ahead == 0 {
            ahead = 7;
        }
        // "next Friday", said on a Wednesday, is the week after's
        let next = c
            .get(1)
            .is_some_and(|m| m.as_str().eq_ignore_ascii_case("next"));
        if next && ahead <= 6 - from.weekday() {
            ahead += 7;
        }
        return Some(Day(from.0 + ahead));
    }
    if let Some(c) = ON_THE.as_ref().and_then(|r| r.captures(text)) {
        let d = c.get(1)?.as_str().parse::<i64>().ok()?;
        let (y, m, _) = from.ymd();
        let (y2, m2) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        return [Day::of(y, m, d), Day::of(y2, m2, d)]
            .into_iter()
            .flatten()
            .find(|x| *x >= from);
    }
    if let Some(c) = IN_SOME.as_ref().and_then(|r| r.captures(text)) {
        let n = count(c.get(1)?.as_str())?;
        let unit = match c.get(2)?.as_str().to_lowercase().as_str() {
            "day" => 1,
            "week" => 7,
            _ => 30,
        };
        return Some(Day(from.0 + n * unit));
    }
    if has(&TODAY, text) {
        return Some(from);
    }
    let sunday = from.0 + 6 - from.weekday();
    if has(&NEXT_WEEK, text) {
        return Some(Day(sunday + 7));
    }
    if has(&WEEKEND, text) || has(&END_WEEK, text) {
        return Some(Day(sunday));
    }
    if has(&NEXT_MONTH, text) {
        return month_end(from, 1);
    }
    if has(&END_MONTH, text) {
        return month_end(from, 0);
    }
    None
}
