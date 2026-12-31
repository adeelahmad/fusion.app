//! Quick answers, worked out here: sums (`15% of 240`, `(3+4)*2^3`), dates (`90 days from today`, `days until 25 Dec`,
//! `14 Aug 2027`) and everyday measures (`5 km in miles`). Nothing is said for words that aren't one of these.

/// `(the answer, how the question was read)`.
pub type Answer = (String, String);

pub fn answer(q: &str, today: Day) -> Option<Answer> {
    let q = q.trim().trim_end_matches(['=', '?']).trim();
    if q.is_empty() || q.len() > 120 {
        return None;
    }
    let low = q.to_lowercase();
    sum(&low)
        .or_else(|| measure(&low))
        .or_else(|| dates(&low, today))
        .or_else(|| clock(&low, fusion_calendar::zone::now()))
}

/// "time in Tokyo": what the clocks there say now.
fn clock(q: &str, now: i64) -> Option<Answer> {
    use fusion_calendar::zone;
    let q = q
        .strip_prefix("what is the ")
        .or_else(|| q.strip_prefix("what's the "))
        .unwrap_or(q);
    let q = q.strip_prefix("current ").unwrap_or(q);
    let city = ["time in ", "time is it in ", "what time is it in "]
        .iter()
        .find_map(|s| q.strip_prefix(s))?;
    let z = zone::of_city(city)?;
    let there = zone::local(z, now);
    let name = z.name().rsplit('/').next()?.replace('_', " ");
    Some((
        there.format("%H:%M").to_string(),
        format!("{}, the time in {name}", there.format("%A %-d %B")),
    ))
}

#[cfg(test)]
mod clock_tests {
    #[test]
    fn what_the_clocks_say_there() {
        let at = |q| super::clock(q, 1_798_656_000);
        let there = |t: &str, d: &str| Some((t.to_string(), d.to_string()));
        let want = there("03:40", "Thursday 31 December, the time in Tokyo");
        assert_eq!(at("time in tokyo"), want);
        assert_eq!(at("what time is it in tokyo"), want);
        assert_eq!(
            at("time in san francisco").map(|a| a.0),
            Some("10:40".into())
        );
        assert_eq!(at("time in the garden"), None);
    }
}

// ------------------------------------------------------------------------------------------------ sums

/// Twelve digits at most, no trailing zeros, thousands apart.
fn shown(x: f64) -> Option<String> {
    if !x.is_finite() || x.abs() >= 1e15 {
        return None;
    }
    let x = if x == 0.0 { 0.0 } else { x };
    let digits = x.abs().log10().floor().max(0.0) as usize + 1;
    let mut t = format!("{x:.*}", 12_usize.saturating_sub(digits).min(8));
    if t.contains('.') {
        t = t.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if t == "0" && x != 0.0 {
        return Some(format!("{x:e}"));
    }
    let (sign, t) = t.strip_prefix('-').map_or(("", t.as_str()), |r| ("−", r));
    let (whole, part) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    Some(match part {
        Some(p) => format!("{sign}{out}.{p}"),
        None => format!("{sign}{out}"),
    })
}

fn sum(q: &str) -> Option<Answer> {
    let t = q
        .replace(['×', '·'], "*")
        .replace('÷', "/")
        .replace('−', "-")
        .replace("% of ", "%*")
        .replace(" plus ", "+")
        .replace(" minus ", "-")
        .replace(" times ", "*")
        .replace(" divided by ", "/")
        .replace(" x ", "*");
    // a sum has a number and a sign between two things: "2026" and "14-08" alone aren't one
    if !t
        .chars()
        .all(|c| c.is_ascii_digit() || " .,+-*/^%()".contains(c))
        || !t.chars().any(|c| "+*/^%".contains(c)) && !t.contains(" - ") && !t.contains('(')
        || !t.chars().any(|c| c.is_ascii_digit())
    {
        return None;
    }
    // (3/4/2027 is a date as people write it)
    if t.matches('/').count() == 2 && t.chars().all(|c| c.is_ascii_digit() || c == '/') {
        return None;
    }
    let chars: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Sum {
        c: &chars,
        at: 0,
        deep: 0,
    };
    let x = p.add()?;
    (p.at == chars.len()).then_some(())?;
    Some((shown(x)?, q.to_string()))
}

struct Sum<'a> {
    c: &'a [char],
    at: usize,
    deep: usize,
}

impl Sum<'_> {
    fn take(&mut self, c: char) -> bool {
        let yes = self.c.get(self.at) == Some(&c);
        self.at += usize::from(yes);
        yes
    }

    fn add(&mut self) -> Option<f64> {
        let mut x = self.times()?.0;
        loop {
            let sign = if self.take('+') {
                1.0
            } else if self.take('-') {
                -1.0
            } else {
                return Some(x);
            };
            // 200 + 15% is 230, as on a pocket calculator
            let (y, percent) = self.times()?;
            x += sign * if percent { x * y } else { y };
        }
    }

    /// The value, and whether it's a percentage on its own.
    fn times(&mut self) -> Option<(f64, bool)> {
        let (mut x, mut percent) = self.power()?;
        loop {
            if self.take('*') {
                x *= self.power()?.0;
            } else if self.take('/') {
                x /= self.power()?.0;
            } else {
                return Some((x, percent));
            }
            percent = false;
        }
    }

    fn power(&mut self) -> Option<(f64, bool)> {
        self.deep += 1;
        if self.deep > 60 {
            return None;
        }
        let sign = if self.take('-') { -1.0 } else { 1.0 };
        let mut x = if self.take('(') {
            let x = self.add()?;
            self.take(')').then_some(x)?
        } else {
            self.number()?
        };
        let percent = self.take('%');
        if percent {
            x /= 100.0;
        }
        if self.take('^') {
            x = x.powf(self.power()?.0);
        }
        self.deep -= 1;
        Some((sign * x, percent))
    }

    fn number(&mut self) -> Option<f64> {
        let from = self.at;
        while self
            .c
            .get(self.at)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        {
            self.at += 1;
        }
        let t: String = self.c[from..self.at]
            .iter()
            .filter(|c| **c != ',')
            .collect();
        t.parse().ok()
    }
}

// ------------------------------------------------------------------------------------------------ measures

/// A unit's names, what it measures, and how much of the base unit it is.
const UNITS: &[(&[&str], &str, f64)] = &[
    (&["mm", "millimetre", "millimeter"], "length", 0.001),
    (&["cm", "centimetre", "centimeter"], "length", 0.01),
    (&["m", "metre", "meter"], "length", 1.0),
    (&["km", "kilometre", "kilometer"], "length", 1000.0),
    (&["in", "inch", "inches"], "length", 0.0254),
    (&["ft", "foot", "feet"], "length", 0.3048),
    (&["yd", "yard"], "length", 0.9144),
    (&["mi", "mile"], "length", 1609.344),
    (&["g", "gram"], "weight", 0.001),
    (&["kg", "kilo", "kilogram"], "weight", 1.0),
    (&["oz", "ounce"], "weight", 0.028_349_523_125),
    (&["lb", "lbs", "pound"], "weight", 0.453_592_37),
    (&["ml", "millilitre", "milliliter"], "volume", 0.001),
    (&["l", "litre", "liter"], "volume", 1.0),
    (&["cup", "cups"], "volume", 0.25),
    (&["second", "sec"], "time", 1.0),
    (&["minute", "min"], "time", 60.0),
    (&["hour", "hr"], "time", 3600.0),
    (&["day"], "time", 86_400.0),
    (&["week"], "time", 604_800.0),
    (&["kb"], "size", 1e3),
    (&["mb"], "size", 1e6),
    (&["gb"], "size", 1e9),
    (&["tb"], "size", 1e12),
];

fn unit(name: &str) -> Option<&'static (&'static [&'static str], &'static str, f64)> {
    let one = name.strip_suffix('s').unwrap_or(name);
    UNITS
        .iter()
        .find(|(names, ..)| names.contains(&name) || (one.len() > 1 && names.contains(&one)))
}

fn measure(q: &str) -> Option<Answer> {
    let (from, to) = q.split_once(" in ").or_else(|| q.split_once(" to "))?;
    let from = from.trim();
    let at = from.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-')))?;
    let n: f64 = from[..at].replace(',', "").parse().ok()?;
    let (name, to) = (from[at..].trim(), to.trim());
    let degrees = |t: &str| match t.trim_start_matches('°').trim_start_matches("degrees ") {
        "c" | "celsius" => Some('C'),
        "f" | "fahrenheit" => Some('F'),
        _ => None,
    };
    if let (Some(a), Some(b)) = (degrees(name), degrees(to)) {
        let x = match (a, b) {
            ('C', 'F') => n * 9.0 / 5.0 + 32.0,
            ('F', 'C') => (n - 32.0) * 5.0 / 9.0,
            _ => n,
        };
        return Some((
            format!("{} °{b}", shown((x * 10.0).round() / 10.0)?),
            q.to_string(),
        ));
    }
    let (a, b) = (unit(name)?, unit(to)?);
    (a.1 == b.1).then_some(())?;
    let x = n * a.2 / b.2;
    // four digits are plenty for a mile; a whole number stays whole
    let places = (3 - x.abs().log10().floor() as i32).clamp(0, 6);
    let k = 10f64.powi(places);
    Some((
        format!("{} {to}", shown((x * k).round() / k)?),
        q.to_string(),
    ))
}

// ------------------------------------------------------------------------------------------------ dates

/// A day, as days since 1 January 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(pub i64);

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
const WEEK: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn days_in(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Day {
    pub fn of(y: i64, m: i64, d: i64) -> Option<Day> {
        if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || d < 1 || d > days_in(y, m) {
            return None;
        }
        // (Howard Hinnant's days_from_civil: the year starts in March)
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let of_era = y - era * 400;
        let of_year = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        Some(Day(era * 146_097 + of_era * 365 + of_era / 4
            - of_era / 100
            + of_year
            - 719_468))
    }

    pub fn ymd(self) -> (i64, i64, i64) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let e = z - era * 146_097;
        let y = (e - e / 1460 + e / 36_524 - e / 146_096) / 365;
        let of_year = e - (365 * y + y / 4 - y / 100);
        let p = (5 * of_year + 2) / 153;
        let d = of_year - (153 * p + 2) / 5 + 1;
        let m = if p < 10 { p + 3 } else { p - 9 };
        (y + era * 400 + i64::from(m <= 2), m, d)
    }

    /// `2026-12-27`.
    pub fn parse(t: &str) -> Option<Day> {
        let mut p = t.trim().splitn(3, '-').map(|x| x.parse::<i64>().ok());
        Day::of(p.next()??, p.next()??, p.next()??)
    }

    /// 0 Monday to 6 Sunday.
    fn weekday(self) -> i64 {
        (self.0 + 3).rem_euclid(7)
    }

    fn months(self, n: i64) -> Option<Day> {
        let (y, m, d) = self.ymd();
        let all = y * 12 + m - 1 + n;
        let (y, m) = (all.div_euclid(12), all.rem_euclid(12) + 1);
        Day::of(y, m, d.min(days_in(y, m)))
    }

    fn said(self) -> String {
        let (y, m, d) = self.ymd();
        format!(
            "{} {d} {} {y}",
            WEEK[self.weekday() as usize],
            MONTHS[m as usize - 1]
        )
    }

    /// The day after.
    pub fn next(self) -> Day {
        Day(self.0 + 1)
    }

    /// The day as it's said, and how far it is from `today`.
    pub fn words(self, today: Day) -> (String, String) {
        (self.said(), self.away(today))
    }

    /// How far from `today`, in words.
    fn away(self, today: Day) -> String {
        let n = self.0 - today.0;
        match n {
            0 => "today".into(),
            1 => "tomorrow".into(),
            -1 => "yesterday".into(),
            _ => format!(
                "{} days {}",
                n.abs(),
                if n > 0 { "from now" } else { "ago" }
            ),
        }
    }
}

fn month(name: &str) -> Option<i64> {
    let n = name.trim_matches(['.', ',']);
    let is = |m: &&str| {
        let m = m.to_lowercase();
        m == n || (n.len() == 3 && m.starts_with(n)) || (n == "sept" && m == "september")
    };
    // (the whole name or its short one: "marc 2" may be somebody's)
    Some(MONTHS.iter().position(is)? as i64 + 1)
}

/// A day as people write it: today, friday, 25 dec, dec 25 2027, 2027-08-14. One without a year is the next one.
pub fn day(t: &str, today: Day) -> Option<Day> {
    let t = t.trim();
    match t {
        "today" | "now" => return Some(today),
        "tomorrow" => return Some(Day(today.0 + 1)),
        "yesterday" => return Some(Day(today.0 - 1)),
        "christmas" => return day("25 dec", today),
        "new year" | "new year's day" => return day("1 jan", today),
        _ => {}
    }
    if let Some(d) = Day::parse(t) {
        return Some(d);
    }
    let name = t
        .strip_prefix("next ")
        .or_else(|| t.strip_prefix("this "))
        .unwrap_or(t);
    if name.len() >= 3
        && let Some(i) = WEEK.iter().position(|w| w.to_lowercase().starts_with(name))
    {
        let on = (i as i64 - today.weekday() + 6).rem_euclid(7) + 1;
        return Some(Day(today.0 + on));
    }
    let parts: Vec<&str> = t
        .split([' ', ','])
        .filter(|p| !p.is_empty() && *p != "of")
        .collect();
    let number = |p: &str| {
        p.trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .parse::<i64>()
            .ok()
            .filter(|_| p.len() <= 4)
    };
    let (d, m) = match parts.as_slice() {
        [a, b, ..] if month(b).is_some() => (number(a)?, month(b)?),
        [a, b, ..] => (number(b)?, month(a)?),
        _ => return None,
    };
    match parts.as_slice() {
        [_, _, y] => Day::of(y.parse().ok()?, m, d),
        [_, _] => {
            let (y, ..) = today.ymd();
            // the next one: 29 February may be some years away
            (y..y + 9)
                .filter_map(|y| Day::of(y, m, d))
                .find(|x| *x >= today)
        }
        _ => None,
    }
}

/// `3 weeks`: how many, of what.
fn span(t: &str) -> Option<(i64, char)> {
    let (n, what) = t.trim().split_once(' ')?;
    let n = match n {
        "a" | "an" | "one" => 1,
        n => n.parse::<i64>().ok().filter(|n| *n < 100_000)?,
    };
    match what.trim().trim_end_matches('s') {
        "day" => Some((n, 'd')),
        "week" => Some((n * 7, 'd')),
        "month" => Some((n, 'm')),
        "year" => Some((n * 12, 'm')),
        _ => None,
    }
}

fn moved(from: Day, (n, what): (i64, char), sign: i64) -> Option<Day> {
    if what == 'd' {
        Some(Day(from.0 + sign * n))
    } else {
        from.months(sign * n)
    }
}

fn dates(q: &str, today: Day) -> Option<Answer> {
    let q = q
        .strip_prefix("what day is ")
        .or_else(|| q.strip_prefix("when is "))
        .unwrap_or(q);
    let q = q.strip_prefix("how many ").unwrap_or(q);
    let day_of = |t: &str| day(t, today);
    let is = |d: Day| Some((d.said(), d.away(today)));
    for (lead, unit) in [("days", 1), ("weeks", 7)] {
        if let Some(rest) = q.strip_prefix(lead).map(str::trim_start) {
            let (a, b) = if let Some(t) = rest
                .strip_prefix("until ")
                .or_else(|| rest.strip_prefix("till "))
                .or_else(|| rest.strip_prefix("to "))
            {
                (today, day_of(t)?)
            } else if let Some(t) = rest.strip_prefix("since ") {
                (past(t, today)?, today)
            } else if let Some((a, b)) = rest
                .strip_prefix("between ")
                .and_then(|t| t.split_once(" and "))
            {
                (day_of(a)?, day_of(b)?)
            } else {
                return None;
            };
            let n = (b.0 - a.0).abs();
            let (whole, left) = (n / unit, n % unit);
            let mut t = format!(
                "{whole} {}",
                if whole == 1 {
                    &lead[..lead.len() - 1]
                } else {
                    lead
                }
            );
            if left > 0 {
                t.push_str(&format!(
                    " and {left} day{}",
                    if left == 1 { "" } else { "s" }
                ));
            }
            return Some((t, format!("{} to {}", a.said(), b.said())));
        }
    }
    if let Some(t) = q.strip_prefix("in ") {
        return is(moved(today, span(t)?, 1)?);
    }
    if let Some(t) = q.strip_suffix(" ago") {
        return is(moved(today, span(t)?, -1)?);
    }
    for (between, sign) in [(" from ", 1), (" after ", 1), (" before ", -1)] {
        if let Some((n, from)) = q.split_once(between) {
            return is(moved(day_of(from)?, span(n)?, sign)?);
        }
    }
    for (between, sign) in [(" + ", 1), (" plus ", 1), (" - ", -1), (" minus ", -1)] {
        if let Some((from, n)) = q.split_once(between) {
            return is(moved(day_of(from)?, span(n)?, sign)?);
        }
    }
    // a day by itself, when it's written as one ("may" and "sun" are words too)
    (q.contains(|c: char| c.is_ascii_digit()) || q.starts_with("next ")).then_some(())?;
    is(day_of(q)?)
}

/// The day `t` was, the last one when no year is said.
fn past(t: &str, today: Day) -> Option<Day> {
    let d = day(t, today)?;
    if d <= today {
        return Some(d);
    }
    d.months(-12)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(q: &str) -> String {
        answer(q, Day::of(2026, 12, 27).unwrap_or(Day(0)))
            .map(|a| a.0)
            .unwrap_or_default()
    }

    #[test]
    fn sums() {
        for (q, a) in [
            ("2+2", "4"),
            ("15% of 240", "36"),
            ("200 + 15%", "230"),
            ("(3 + 4) * 2^3 =", "56"),
            ("0.1+0.2", "0.3"),
            ("1,200 × 12", "14,400"),
            ("10 / 4", "2.5"),
            ("7 - 9", "−2"),
            ("-3 * -3", "9"),
            ("5 times 12", "60"),
            ("1/3", "0.33333333"),
        ] {
            assert_eq!(said(q), a, "{q}");
        }
        for q in [
            "2026", "14-08", "3/4/2027", "1/0", "budget", "5 *", "((((", "555-1234", "c++", "50%",
        ] {
            let got = said(q);
            assert!(got.is_empty() || q == "50%", "{q}: {got}");
        }
        assert_eq!(said(&"(".repeat(100)), "");
    }

    #[test]
    fn measures() {
        for (q, a) in [
            ("5 km in miles", "3.107 miles"),
            ("100 c to f", "212 °F"),
            ("2 hours in minutes", "120 minutes"),
            ("10 lbs to kg", "4.536 kg"),
            ("6 feet in cm", "182.9 cm"),
        ] {
            assert_eq!(said(q), a, "{q}");
        }
        assert_eq!(said("5 km in kg"), "");
        assert_eq!(said("meeting in lahore"), "");
    }

    #[test]
    fn days() {
        for (q, a) in [
            ("today + 90 days", "Saturday 27 March 2027"),
            ("90 days from today", "Saturday 27 March 2027"),
            ("in 3 weeks", "Sunday 17 January 2027"),
            ("2 weeks ago", "Sunday 13 December 2026"),
            ("a month from 31 jan 2027", "Sunday 28 February 2027"),
            ("days until 1 jan", "5 days"),
            ("days since 25 dec", "2 days"),
            ("weeks until 25 dec 2027", "51 weeks and 6 days"),
            ("what day is 14 aug 2027?", "Saturday 14 August 2027"),
            ("next friday", "Friday 1 January 2027"),
            ("2027-02-28", "Sunday 28 February 2027"),
            ("days between 1 jan 2027 and 1 mar 2027", "59 days"),
        ] {
            assert_eq!(said(q), a, "{q}");
        }
        for q in [
            "may",
            "sun",
            "in lahore",
            "notes from ali",
            "31 feb 2027",
            "marc 2",
        ] {
            assert_eq!(said(q), "", "{q}");
        }
        for n in [-700_000, -1, 0, 59, 20_000, 1_000_000] {
            let (y, m, d) = Day(n).ymd();
            assert_eq!(Day::of(y, m, d), Some(Day(n)));
        }
    }
}
