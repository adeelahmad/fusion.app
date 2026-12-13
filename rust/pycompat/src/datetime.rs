//! `datetime.datetime.fromisoformat` (Python 3.11's C implementation) and `.timestamp()`: naive
//! times are local time (the TZ variable, else /etc/localtime, as the C library reads it), found
//! the way CPython's `local_to_seconds` finds them.

use chrono::{Datelike, Local, TimeZone, Timelike};

use crate::num::ratio_pow10;

/// A datetime as fromisoformat made it: checked, with its UTC offset (microseconds) when it has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub micro: i64,
    pub offset_us: Option<i64>,
}

const DAYS_BEFORE_MONTH: [i64; 13] = [0, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

pub fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 0001-01-01 (day 1), C's integer division as CPython uses it.
pub fn ymd_to_ord(year: i64, month: i64, day: i64) -> i64 {
    let y = year - 1;
    let before_year = y * 365 + y / 4 - y / 100 + y / 400;
    let m = month.clamp(0, 12) as usize;
    let before_month = DAYS_BEFORE_MONTH[m] + i64::from(month > 2 && is_leap(year));
    before_year + before_month + day
}

pub fn ord_to_ymd(ordinal: i64) -> (i64, i64, i64) {
    const DI400Y: i64 = 146097;
    const DI100Y: i64 = 36524;
    const DI4Y: i64 = 1461;
    let o = ordinal - 1;
    let n400 = o / DI400Y;
    let mut n = o % DI400Y;
    let mut year = n400 * 400 + 1;
    let n100 = n / DI100Y;
    n %= DI100Y;
    let n4 = n / DI4Y;
    n %= DI4Y;
    let n1 = n / 365;
    n %= 365;
    year += n100 * 100 + n4 * 4 + n1;
    if n1 == 4 || n100 == 4 {
        return (year - 1, 12, 31);
    }
    let leap = n1 == 3 && (n4 != 24 || n100 == 3);
    let mut month = (n + 50) >> 5;
    let m = month.clamp(0, 12) as usize;
    let mut preceding = DAYS_BEFORE_MONTH[m] + i64::from(month > 2 && leap);
    if preceding > n {
        month -= 1;
        preceding -= days_in_month(year, month);
    }
    (year, month, n - preceding + 1)
}

fn digits(b: &[u8], at: usize, n: usize) -> Option<i64> {
    let mut v = 0i64;
    for k in 0..n {
        let c = *b.get(at + k)?;
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + i64::from(c - b'0');
    }
    Some(v)
}

/// `_find_isoformat_datetime_separator` (byte positions; past the end reads as NUL).
fn separator(b: &[u8]) -> usize {
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let len = b.len();
    if len == 7 {
        return 7;
    }
    if at(4) == b'-' {
        if at(5) == b'W' {
            if len < 8 {
                return usize::MAX;
            }
            if len > 8 && at(8) == b'-' {
                if len == 9 {
                    return usize::MAX;
                }
                if len > 10 && at(10).is_ascii_digit() {
                    return 8;
                }
                return 10;
            }
            return 8;
        }
        return 10;
    }
    if at(4) == b'W' {
        let mut idx = 7;
        while idx < len && at(idx).is_ascii_digit() {
            idx += 1;
        }
        if idx < 9 {
            return idx;
        }
        return if idx % 2 == 0 { 7 } else { 8 };
    }
    8
}

fn iso_to_ymd(year: i64, week: i64, day: i64) -> Option<(i64, i64, i64)> {
    if week <= 0 || week >= 53 {
        let first_weekday = (ymd_to_ord(year, 1, 1) + 6) % 7;
        if !(week == 53 && (first_weekday == 3 || (first_weekday == 2 && is_leap(year)))) {
            return None;
        }
    }
    if day <= 0 || day >= 8 {
        return None;
    }
    let first_day = ymd_to_ord(year, 1, 1);
    let first_weekday = (first_day + 6) % 7;
    let mut monday = first_day - first_weekday;
    if first_weekday > 3 {
        monday += 7;
    }
    Some(ord_to_ymd(monday + (week - 1) * 7 + day - 1))
}

/// `parse_isoformat_date` on the bytes before the separator.
fn date(b: &[u8], len: usize) -> Option<(i64, i64, i64)> {
    let at = |i: usize| if i < b.len() { b[i] } else { 0 };
    let year = digits(b, 0, 4)?;
    let mut p = 4;
    let sep = at(p) == b'-';
    if sep {
        p += 1;
    }
    if at(p) == b'W' {
        p += 1;
        let week = digits(b, p, 2)?;
        p += 2;
        let mut day = 1;
        if p < len {
            if sep {
                if at(p) != b'-' {
                    return None;
                }
                p += 1;
            }
            day = digits(b, p, 1)?;
        }
        return iso_to_ymd(year, week, day);
    }
    let month = digits(b, p, 2)?;
    p += 2;
    if sep {
        if at(p) != b'-' {
            return None;
        }
        p += 1;
    }
    let day = digits(b, p, 2)?;
    Some((year, month, day))
}

/// `parse_hh_mm_ss_ff` over b[from..end]: Err for a bad time, Ok(true) when something follows it.
fn hh_mm_ss_ff(b: &[u8], from: usize, end: usize, out: &mut [i64; 4]) -> Result<bool, ()> {
    *out = [0; 4];
    let at = |i: usize| if i < b.len() { b[i] } else { 0 };
    let mut p = from;
    let mut has_sep = true;
    let mut fraction = false;
    for (i, part) in out.iter_mut().take(3).enumerate() {
        *part = digits(b, p, 2).ok_or(())?;
        p += 2;
        let c = at(p);
        p += 1;
        if i == 0 {
            has_sep = c == b':';
        }
        if p >= end {
            return Ok(c != 0);
        } else if has_sep && c == b':' {
            continue;
        } else if c == b'.' || c == b',' {
            fraction = true;
            break;
        } else if !has_sep {
            p -= 1;
        } else {
            return Err(());
        }
    }
    // (three parts without a fraction: what's left is read as the fraction, as CPython does)
    let _ = fraction;
    let remains = end.saturating_sub(p);
    let take = remains.min(6);
    let mut us = digits(b, p, take).ok_or(())?;
    p += take;
    if take < 6 {
        us *= [100000, 10000, 1000, 100, 10][take.saturating_sub(1).min(4)];
        if take == 0 {
            us = 0;
        }
    }
    out[3] = us;
    while at(p).is_ascii_digit() {
        p += 1;
    }
    Ok(at(p) != 0)
}

/// `parse_isoformat_time` on b[from..]: (h, m, s, us, Some((offset seconds, offset us)) or None).
#[expect(
    clippy::type_complexity,
    reason = "the C function's out-parameters, as one value"
)]
fn time(b: &[u8], from: usize) -> Option<([i64; 4], Option<(i64, i64)>)> {
    let end = b.len();
    let mut tz = from;
    loop {
        let c = if tz < b.len() { b[tz] } else { 0 };
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tz += 1;
        if tz >= end {
            break;
        }
    }
    let mut hms = [0i64; 4];
    let more = hh_mm_ss_ff(b, from, tz, &mut hms).ok()?;
    if tz >= end {
        return if more { None } else { Some((hms, None)) };
    }
    if b[tz] == b'Z' {
        return if tz + 1 == end {
            Some((hms, Some((0, 0))))
        } else {
            None
        };
    }
    let sign = if b[tz] == b'-' { -1 } else { 1 };
    let mut off = [0i64; 4];
    let rest = hh_mm_ss_ff(b, tz + 1, end, &mut off);
    let seconds = sign * (off[0] * 3600 + off[1] * 60 + off[2]);
    match rest {
        Ok(false) => Some((hms, Some((seconds, sign * off[3])))),
        _ => None,
    }
}

/// `datetime.fromisoformat(s)`; the error is `"ValueError: ..."`.
pub fn fromisoformat(s: &str) -> Result<Moment, String> {
    let invalid = || {
        format!(
            "ValueError: Invalid isoformat string: {}",
            crate::text::str_repr(s)
        )
    };
    if s.chars().count() < 7 {
        return Err(invalid());
    }
    let b = s.as_bytes();
    let sep = separator(b);
    if sep == usize::MAX {
        return Err(invalid());
    }
    let (year, month, day) = date(b, sep).ok_or_else(invalid)?;
    let mut hms = [0i64; 4];
    let mut offset = None;
    if b.len() > sep {
        // the separator is any one character
        let width = s
            .get(sep..)
            .and_then(|t| t.chars().next())
            .map_or(1, char::len_utf8);
        let (t, tz) = time(b, sep + width).ok_or_else(invalid)?;
        hms = t;
        offset = tz;
    }
    let offset_us = match offset {
        None => None,
        // tzinfo_from_isoformat_results: no seconds off is UTC, whatever the microseconds
        Some((0, _)) => Some(0),
        Some((secs, us)) => {
            let total = secs * 1_000_000 + us;
            if total <= -86_400_000_000 || total >= 86_400_000_000 {
                return Err("ValueError: offset must be a timedelta strictly between \
                            -timedelta(hours=24) and timedelta(hours=24)."
                    .into());
            }
            Some(total)
        }
    };
    let Moment { .. } = date_checked(year, month, day)?;
    let [hour, minute, second, micro] = hms;
    if hour > 23 {
        return Err("ValueError: hour must be in 0..23".into());
    }
    if minute > 59 {
        return Err("ValueError: minute must be in 0..59".into());
    }
    if second > 59 {
        return Err("ValueError: second must be in 0..59".into());
    }
    Ok(Moment {
        year,
        month,
        day,
        hour,
        minute,
        second,
        micro,
        offset_us,
    })
}

const EPOCH: i64 = 719_163 * 86_400;

fn utc_seconds(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    ymd_to_ord(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
}

/// `local(u)` of CPython: the local wall time of the instant u (seconds from 0001-01-01), as seconds;
/// a wall time outside the years 1 to 9999 is CPython's ValueError.
fn local(u: i64) -> Result<i64, String> {
    let t = Local
        .timestamp_opt(u - EPOCH, 0)
        .single()
        .ok_or_else(|| "OverflowError: timestamp out of range for platform time_t".to_string())?;
    let n = t.naive_local();
    let year = i64::from(n.year());
    if !(1..=9999).contains(&year) {
        return Err(format!("ValueError: year {year} is out of range"));
    }
    Ok(utc_seconds(
        year,
        i64::from(n.month()),
        i64::from(n.day()),
        i64::from(n.hour()),
        i64::from(n.minute()),
        i64::from(n.second()),
    ))
}

/// CPython's `local_to_seconds` with fold 0: the instant a local wall time names.
pub fn local_to_seconds(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> Result<i64, String> {
    const FOLD: i64 = 24 * 3600;
    let t = utc_seconds(year, month, day, hour, minute, second);
    let a = local(t)? - t;
    let u1 = t - a;
    let t1 = local(u1)?;
    let b = if t1 == t {
        let u2 = u1 - FOLD;
        let b2 = local(u2)? - u2;
        if a == b2 {
            return Ok(u1);
        }
        b2
    } else {
        t1 - u1
    };
    let u2 = t - b;
    let t2 = local(u2)?;
    if t2 == t {
        return Ok(u2);
    }
    if t1 == t {
        return Ok(u1);
    }
    Ok(u1.max(u2))
}

impl Moment {
    /// `.timestamp()`: Err `"ValueError: ..."` when finding a local time leaves the years 1 to 9999.
    pub fn timestamp(&self) -> Result<f64, String> {
        let (y, mo, d, h, mi, s) = (
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
        );
        Ok(match self.offset_us {
            Some(off) => {
                let secs = utc_seconds(y, mo, d, h, mi, s) - EPOCH;
                let us = i128::from(secs) * 1_000_000 + i128::from(self.micro) - i128::from(off);
                ratio_pow10(us, 6)
            }
            None => {
                let secs = local_to_seconds(y, mo, d, h, mi, s)? - EPOCH;
                secs as f64 + self.micro as f64 / 1e6
            }
        })
    }
}

/// `datetime(year, month, day)` checked as the constructor checks it: Err `"ValueError: ..."`.
pub fn date_checked(year: i64, month: i64, day: i64) -> Result<Moment, String> {
    if !(1..=9999).contains(&year) {
        return Err(format!("ValueError: year {year} is out of range"));
    }
    if !(1..=12).contains(&month) {
        return Err("ValueError: month must be in 1..12".into());
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err("ValueError: day is out of range for month".into());
    }
    Ok(Moment {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
        micro: 0,
        offset_us: None,
    })
}

/// `time.strftime(fmt, time.localtime(t))` for %Y %m %d %H %M %S (and %%), t whole seconds.
pub fn local_strftime(fmt: &str, t: f64) -> String {
    let secs = t.floor() as i64;
    let Some(when) = Local.timestamp_opt(secs, 0).single() else {
        return fmt.into();
    };
    naive_strftime(fmt, &when.naive_local())
}

/// `time.strftime(fmt, time.gmtime(t))` for the same fields, in UTC.
pub fn utc_strftime(fmt: &str, t: f64) -> String {
    match chrono::DateTime::from_timestamp(t.floor() as i64, 0) {
        Some(when) => naive_strftime(fmt, &when.naive_utc()),
        None => fmt.into(),
    }
}

fn naive_strftime(fmt: &str, n: &chrono::NaiveDateTime) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => out.push_str(&n.year().to_string()),
            Some('m') => out.push_str(&format!("{:02}", n.month())),
            Some('d') => out.push_str(&format!("{:02}", n.day())),
            Some('H') => out.push_str(&format!("{:02}", n.hour())),
            Some('M') => out.push_str(&format!("{:02}", n.minute())),
            Some('S') => out.push_str(&format!("{:02}", n.second())),
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

/// `datetime.fromtimestamp(t)`: the local wall time of an instant, naive; the microseconds rounded
/// half to even as CPython rounds them.
pub fn fromtimestamp(t: f64) -> Result<Moment, String> {
    if !t.is_finite() {
        return Err("ValueError: Invalid value NaN (not a number)".into());
    }
    let mut whole = t.trunc();
    let mut us = ((t - whole) * 1e6).round_ties_even();
    if us >= 1e6 {
        us -= 1e6;
        whole += 1.0;
    } else if us < 0.0 {
        us += 1e6;
        whole -= 1.0;
    }
    let wall = local(whole as i64 + EPOCH)?;
    let days = wall.div_euclid(86_400);
    let secs = wall.rem_euclid(86_400);
    let (year, month, day) = ord_to_ymd(days);
    Ok(Moment {
        year,
        month,
        day,
        hour: secs / 3600,
        minute: secs % 3600 / 60,
        second: secs % 60,
        micro: us as i64,
        offset_us: None,
    })
}

impl Moment {
    /// `self + timedelta(days=days)` of a naive datetime (the wall time kept).
    pub fn add_days(&self, days: i64) -> Moment {
        let (year, month, day) = ord_to_ymd(ymd_to_ord(self.year, self.month, self.day) + days);
        Moment {
            year,
            month,
            day,
            ..*self
        }
    }

    /// `.replace(hour=0, minute=0, second=0, microsecond=0)`.
    pub fn midnight(&self) -> Moment {
        Moment {
            hour: 0,
            minute: 0,
            second: 0,
            micro: 0,
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_strings_as_python_reads_them() {
        let m = fromisoformat("2023-05-02T10:11:12.000000+00:00").unwrap();
        assert_eq!(m.timestamp().unwrap(), 1683022272.0);
        let m = fromisoformat("2023-05-02T10:11:12.5-02:30").unwrap();
        assert_eq!(m.offset_us, Some(-9_000_000_000));
        assert_eq!(fromisoformat("20230502").unwrap().day, 2);
        assert_eq!(fromisoformat("2023-W01-1").unwrap().day, 2);
        assert!(fromisoformat("2023-05").is_err());
        assert!(fromisoformat("2023").is_err());
        assert!(fromisoformat("202305021").is_err());
        assert!(fromisoformat("2023-05-02T25:00").is_err());
        assert!(fromisoformat("2023-05-02Tx").is_err());
        assert_eq!(fromisoformat("2023-05-02é10:11").unwrap().minute, 11);
        assert_eq!(ord_to_ymd(ymd_to_ord(2024, 2, 29)), (2024, 2, 29));
    }
}
