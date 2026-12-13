//! The run filters' values (pytts/select.py): sizes (`500k`, `1.5G`), durations (`90s`, `2h30m`,
//! `1:30:00`) and dates (`2024-03-01`, `today`, `30d`), read as select.py reads them: Python's Unicode
//! digits and whitespace, and its error texts. settings checks them when it loads.

use pycompat::datetime as pydt;
use pycompat::{Py, decimal_value, float_from_str, is_space, str_repr};

use crate::{PyError, Result};

const UNITS: [(&str, f64); 30] = [
    ("s", 1.0),
    ("sec", 1.0),
    ("secs", 1.0),
    ("second", 1.0),
    ("seconds", 1.0),
    ("m", 60.0),
    ("min", 60.0),
    ("mins", 60.0),
    ("minute", 60.0),
    ("minutes", 60.0),
    ("h", 3600.0),
    ("hr", 3600.0),
    ("hrs", 3600.0),
    ("hour", 3600.0),
    ("hours", 3600.0),
    ("d", 86400.0),
    ("day", 86400.0),
    ("days", 86400.0),
    ("w", 604_800.0),
    ("wk", 604_800.0),
    ("week", 604_800.0),
    ("weeks", 604_800.0),
    ("mo", 2_629_746.0),
    ("mon", 2_629_746.0),
    ("month", 2_629_746.0),
    ("months", 2_629_746.0),
    ("y", 31_556_952.0),
    ("yr", 31_556_952.0),
    ("year", 31_556_952.0),
    ("years", 31_556_952.0),
];

const SIZES: [(&str, f64); 14] = [
    ("", 1.0),
    ("b", 1.0),
    ("k", 1e3),
    ("kb", 1e3),
    ("m", 1e6),
    ("mb", 1e6),
    ("g", 1e9),
    ("gb", 1e9),
    ("t", 1e12),
    ("tb", 1e12),
    ("kib", 1024.0),
    ("mib", 1_048_576.0),
    ("gib", 1_073_741_824.0),
    ("tib", 1_099_511_627_776.0),
];

fn unit(name: &str) -> Option<f64> {
    UNITS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

fn digit_or_dot(c: char) -> bool {
    c == '.' || decimal_value(c).is_some()
}

fn value_error(text: String) -> PyError {
    PyError::new("ValueError", text)
}

/// `float(text)` of digits select.py's patterns matched.
fn number(text: &str) -> Result<f64> {
    float_from_str(text).map_err(value_error)
}

/// `parse_size`: bytes (k/M/G are powers of 1000).
pub fn parse_size(v: &Py) -> Result<pycompat::Py> {
    let text = v.to_str();
    let chars: Vec<char> = text.chars().collect();
    let bad = || {
        value_error(format!(
            "size {}: use e.g. 500k, 20MB, 1.5G",
            str_repr(&text)
        ))
    };
    // \s*([\d.]+)\s*([a-zA-Z]*)\s*
    let mut i = chars.iter().take_while(|c| is_space(**c)).count();
    let digits_start = i;
    i += chars[i..].iter().take_while(|c| digit_or_dot(**c)).count();
    if i == digits_start {
        return Err(bad());
    }
    let digits: String = chars[digits_start..i].iter().collect();
    i += chars[i..].iter().take_while(|c| is_space(**c)).count();
    let letters_start = i;
    i += chars[i..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    let letters: String = chars[letters_start..i]
        .iter()
        .collect::<String>()
        .to_lowercase();
    i += chars[i..].iter().take_while(|c| is_space(**c)).count();
    let factor = SIZES.iter().find(|(n, _)| *n == letters).map(|(_, f)| *f);
    let (true, Some(factor)) = (i == chars.len(), factor) else {
        return Err(bad());
    };
    pycompat::int_from_float(number(&digits)? * factor)
        .map(Py::Int)
        .map_err(|e| PyError::parse(&e, "ValueError"))
}

/// `\d+(:\d{1,2}){1,2}(\.\d+)?`, the clock form of a duration.
fn clock(t: &[char]) -> bool {
    let digit = |c: &char| decimal_value(*c).is_some();
    let mut i = t.iter().take_while(|c| digit(c)).count();
    if i == 0 {
        return false;
    }
    let mut groups = 0;
    while groups < 2 && t.get(i) == Some(&':') {
        let n = t[i + 1..].iter().take(3).take_while(|c| digit(c)).count();
        if !(1..=2).contains(&n) {
            return false;
        }
        i += 1 + n;
        groups += 1;
    }
    if groups == 0 {
        return false;
    }
    if t.get(i) == Some(&'.') {
        let n = t[i + 1..].iter().take_while(|c| digit(c)).count();
        if n == 0 {
            return false;
        }
        i += 1 + n;
    }
    i == t.len()
}

/// `parse_seconds`: seconds; bare numbers are in `default_unit`.
pub fn parse_seconds(v: &Py, default_unit: &str) -> Result<f64> {
    let original = v.to_str();
    let t: String = pycompat::lower(pycompat::strip(&original));
    let chars: Vec<char> = t.chars().collect();
    if clock(&chars) {
        let mut total = 0.0;
        for (i, part) in t.split(':').rev().enumerate() {
            total += number(part)? * 60f64.powi(i as i32);
        }
        return Ok(total);
    }
    if !chars.is_empty() && chars.iter().all(|c| digit_or_dot(*c)) {
        return Ok(number(&t)? * unit(default_unit).unwrap_or(1.0));
    }
    // re.findall(r"([\d.]+)\s*([a-z]+)", t), and what re.sub of the same pattern leaves
    let mut pieces: Vec<(String, String)> = Vec::new();
    let mut rest = String::new();
    let mut i = 0;
    while i < chars.len() {
        let a = chars[i..].iter().take_while(|c| digit_or_dot(**c)).count();
        if a > 0 {
            let b = chars[i + a..].iter().take_while(|c| is_space(**c)).count();
            let l = chars[i + a + b..]
                .iter()
                .take_while(|c| c.is_ascii_lowercase())
                .count();
            if l > 0 {
                pieces.push((
                    chars[i..i + a].iter().collect(),
                    chars[i + a + b..i + a + b + l].iter().collect(),
                ));
                i += a + b + l;
                continue;
            }
        }
        rest.push(chars[i]);
        i += 1;
    }
    if pieces.is_empty() || !pycompat::strip(&rest).is_empty() {
        return Err(value_error(format!(
            "duration {}: use e.g. 90s, 5m, 1.5h, 2h30m, 1:30:00",
            str_repr(&original)
        )));
    }
    let mut total = 0.0;
    for (n, u) in pieces {
        let Some(factor) = unit(&u) else {
            return Err(value_error(format!(
                "duration {}: unknown unit {}",
                str_repr(&original),
                str_repr(&u)
            )));
        };
        total += number(&n)? * factor;
    }
    Ok(total)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `datetime.fromisoformat` of what parse_when's patterns matched: `YYYY-MM-DD[ HH:MM[:SS]]`, ASCII
/// digits only, checked as datetime checks it.
fn fromisoformat(t: &str) -> Result<()> {
    let invalid = || value_error(format!("Invalid isoformat string: {}", str_repr(t)));
    let b = t.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Result<u32> {
        let part = t.get(r).ok_or_else(invalid)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().map_err(|_| invalid())
        } else {
            Err(invalid())
        }
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return Err(invalid());
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let time = &t[10..];
    if !time.is_empty() {
        let tb = time.as_bytes();
        let ok = (tb.len() == 6 || tb.len() == 9)
            && tb[0] == b' '
            && tb[3] == b':'
            && (tb.len() == 6 || tb[6] == b':');
        if !ok {
            return Err(invalid());
        }
        let hour = digits(11..13)?;
        let minute = digits(14..16)?;
        let second = if tb.len() == 9 { digits(17..19)? } else { 0 };
        if year == 0 {
            return Err(value_error(format!("year {year} is out of range")));
        }
        check_date(year, month, day)?;
        if hour > 23 {
            return Err(value_error("hour must be in 0..23".into()));
        }
        if minute > 59 {
            return Err(value_error("minute must be in 0..59".into()));
        }
        if second > 59 {
            return Err(value_error("second must be in 0..59".into()));
        }
        return Ok(());
    }
    if year == 0 {
        return Err(value_error(format!("year {year} is out of range")));
    }
    check_date(year, month, day)
}

fn check_date(year: u32, month: u32, day: u32) -> Result<()> {
    if !(1..=12).contains(&month) {
        return Err(value_error("month must be in 1..12".into()));
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err(value_error("day is out of range for month".into()));
    }
    Ok(())
}

/// Whether `t` is `\d{4}-\d{2}-\d{2}([ t]\d{1,2}:\d{2}(:\d{2})?)?` (Unicode digits).
fn date_pattern(t: &[char]) -> bool {
    let d = |i: usize| t.get(i).is_some_and(|c| decimal_value(*c).is_some());
    if t.len() < 10
        || !(0..4).all(d)
        || t[4] != '-'
        || !(5..7).all(d)
        || t[7] != '-'
        || !(8..10).all(d)
    {
        return false;
    }
    if t.len() == 10 {
        return true;
    }
    if t[10] != ' ' && t[10] != 't' {
        return false;
    }
    let hour = (11..13).take_while(|&i| d(i)).count();
    let at = 11 + hour;
    if hour == 0 || t.get(at) != Some(&':') || !d(at + 1) || !d(at + 2) {
        return false;
    }
    let end = at + 3;
    end == t.len() || (t.len() == end + 3 && t[end] == ':' && d(end + 1) && d(end + 2))
}

/// `parse_when` as far as it can fail: ValueError for a date it can't read. (The epoch seconds it
/// works out, in local time, come with the selection port.)
pub fn check_when(v: &Py) -> Result<()> {
    let original = v.to_str();
    let t = pycompat::strip(&original);
    let low = pycompat::lower(t);
    if matches!(low.as_str(), "today" | "yesterday" | "now") {
        return Ok(());
    }
    let chars: Vec<char> = low.chars().collect();
    let d = |i: usize| chars.get(i).is_some_and(|c| decimal_value(*c).is_some());
    if date_pattern(&chars) {
        return fromisoformat(&t.replace('t', "T").replace('T', " "));
    }
    if chars.len() == 7 && (0..4).all(d) && chars[4] == '-' && d(5) && d(6) {
        return fromisoformat(&format!("{t}-01"));
    }
    if chars.len() == 4 && (0..4).all(d) {
        let year = pycompat::int_from_str(&low).map_err(value_error)?;
        if year < 1.into() || year > 9999.into() {
            return Err(value_error(format!("year {year} is out of range")));
        }
        return Ok(());
    }
    parse_seconds(&Py::Str(t.to_string()), "d").map(|_| ()).map_err(|_| {
        value_error(format!(
            "date {}: use e.g. 2024-03-01, '2024-03-01 14:30', today, or an age like 30d / 6mo / 1y",
            str_repr(&original)
        ))
    })
}

fn dt_error(e: String) -> PyError {
    match e.split_once(": ") {
        Some(("ValueError", m)) => value_error(m.to_string()),
        Some(("OverflowError", m)) => PyError::new("OverflowError", m),
        _ => value_error(e),
    }
}

/// `parse_when(text, now)`: a point in time in seconds since the epoch: `2024-03-01`,
/// `2024-03-01 14:30`, `2024-03-01T14:30:00`, `today`, `yesterday`, `now`, or an age like `30d`
/// (that long ago). Local time.
pub fn parse_when(v: &Py, now: f64) -> Result<f64> {
    check_when(v)?;
    let original = v.to_str();
    let t = pycompat::strip(&original);
    let low = pycompat::lower(t);
    let at = |m: pydt::Moment| m.timestamp().map_err(dt_error);
    let midnight = || {
        pydt::fromtimestamp(now)
            .map(|m| m.midnight())
            .map_err(dt_error)
    };
    match low.as_str() {
        "today" => return at(midnight()?),
        "yesterday" => return at(midnight()?.add_days(-1)),
        "now" => return Ok(now),
        _ => {}
    }
    let chars: Vec<char> = low.chars().collect();
    let d = |i: usize| chars.get(i).is_some_and(|c| decimal_value(*c).is_some());
    if date_pattern(&chars) {
        return at(pydt::fromisoformat(&t.replace('t', "T").replace('T', " ")).map_err(dt_error)?);
    }
    if chars.len() == 7 && (0..4).all(d) && chars[4] == '-' && d(5) && d(6) {
        return at(pydt::fromisoformat(&format!("{t}-01")).map_err(dt_error)?);
    }
    if chars.len() == 4 && (0..4).all(d) {
        let year = pycompat::int_from_str(&low).map_err(value_error)?;
        let year: i64 = year
            .to_string()
            .parse()
            .map_err(|_| value_error(format!("year {year} is out of range")))?;
        return at(pydt::date_checked(year, 1, 1).map_err(dt_error)?);
    }
    Ok(now - parse_seconds(&Py::Str(t.to_string()), "d")?)
}

/// `Filters(cfg)` as far as it can fail: each limit that is set must read.
pub fn check(get: impl Fn(&str) -> Py) -> Result<()> {
    if get("within").truthy() {
        parse_seconds(&get("within"), "d")?;
    }
    if get("after").truthy() {
        check_when(&get("after"))?;
    }
    if get("before").truthy() {
        check_when(&get("before"))?;
    }
    for name in ["min_size", "max_size"] {
        if get(name).truthy() {
            parse_size(&get(name))?;
        }
    }
    for name in ["min_duration", "max_duration"] {
        if get(name).truthy() {
            parse_seconds(&get(name), "s")?;
        }
    }
    Ok(())
}

/// select.parse_media_date: a container's creation tag (`2023-05-02T10:11:12.000000Z`,
/// `2023-05-02 10:11:12`, `2023`) as seconds since the epoch; local time when it names no zone.
/// None when it isn't a date.
pub fn parse_media_date(value: &Py) -> Option<f64> {
    if !value.truthy() {
        return None;
    }
    let s = pycompat::strip(&value.to_str()).to_string();
    let iso = if !s.contains('T') && s.contains(' ') {
        s.replace('Z', "+00:00").replacen(' ', "T", 1)
    } else {
        s.replace('Z', "+00:00")
    };
    if let Ok(t) = pydt::fromisoformat(&iso).and_then(|m| m.timestamp()) {
        return Some(t);
    }
    // re.match(r"(\d{4})(?:[-:/](\d{2}))?(?:[-:/](\d{2}))?", s), \d being any decimal digit
    let t: Vec<char> = s.chars().collect();
    let number = |from: usize, n: usize| -> Option<i64> {
        let mut v = 0i64;
        for k in 0..n {
            v = v * 10 + i64::from(decimal_value(*t.get(from + k)?)?);
        }
        Some(v)
    };
    let year = number(0, 4)?;
    let mut at = 4;
    let mut part = || {
        let found = t
            .get(at)
            .filter(|c| matches!(c, '-' | ':' | '/'))
            .and_then(|_| number(at + 1, 2));
        if found.is_some() {
            at += 3;
        }
        found
    };
    let month = part().unwrap_or(1);
    let day = part().unwrap_or(1);
    pydt::date_checked(year, month, day)
        .and_then(|m| m.timestamp())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Py {
        Py::Str(t.into())
    }

    #[test]
    fn filters_as_select_reads_them() {
        assert_eq!(
            parse_size(&s("1.5G")).unwrap(),
            Py::Int(1_500_000_000.into())
        );
        assert_eq!(
            parse_size(&s(" 2 GiB ")).unwrap(),
            Py::Int(2_147_483_648u64.into())
        );
        assert!(parse_size(&s("lots")).is_err() && parse_size(&s("1.2.3k")).is_err());
        assert_eq!(parse_seconds(&s("1:30:00"), "s").unwrap(), 5400.0);
        assert_eq!(parse_seconds(&s("2h30m"), "s").unwrap(), 9000.0);
        assert_eq!(parse_seconds(&s("7"), "d").unwrap(), 604_800.0);
        assert!(
            parse_seconds(&s("forever"), "s").is_err()
                && parse_seconds(&s("5 parsecs"), "s").is_err()
        );
        assert!(check_when(&s("2024-01-31")).is_ok() && check_when(&s("30d")).is_ok());
        assert_eq!(
            check_when(&s("2024-02-30")).unwrap_err().message,
            "day is out of range for month"
        );
        assert!(check_when(&s("2024-01-31 9:30")).is_err() && check_when(&s("x")).is_err());
    }
}
