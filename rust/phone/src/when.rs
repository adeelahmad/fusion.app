//! Dates and lengths in words, as the app shows them.

/// The time now, and how far local time is from UTC at any moment (the device knows; both in seconds).
#[derive(Clone, Copy)]
pub struct Clock {
    pub now: i64,
    pub offset: fn(i64) -> i64,
}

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
const DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// Days since 1970-01-01 as (year, month from 0, day): Howard Hinnant's civil_from_days.
fn civil(days: i64) -> (i64, usize, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = (mp + 2) % 12;
    let y = yoe + era * 400 + i64::from(m < 2);
    (
        y,
        usize::try_from(m).unwrap_or(0),
        doy - (153 * mp + 2) / 5 + 1,
    )
}

impl Clock {
    fn local(&self, at: f64) -> i64 {
        // (whole seconds are plenty)
        let at = at.floor() as i64;
        at + (self.offset)(at)
    }

    /// `20 May 2024`.
    pub fn day(&self, at: f64) -> String {
        let (y, m, d) = civil(self.local(at).div_euclid(86400));
        format!("{d} {} {y}", MONTHS[m])
    }

    /// The day it's in, from midnight to midnight, where the device is.
    pub fn day_of(&self, at: f64) -> (i64, i64) {
        let from = self.local(at).div_euclid(86400) * 86400 - (self.offset)(at.floor() as i64);
        (from, from + 86400)
    }

    /// `14:05`.
    pub fn time(&self, at: f64) -> String {
        let s = self.local(at).rem_euclid(86400);
        format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
    }

    /// `Monday`.
    pub fn weekday(&self, at: f64) -> &'static str {
        let days = self.local(at).div_euclid(86400).rem_euclid(7);
        DAYS[usize::try_from(days).unwrap_or(0)]
    }

    /// `2024-05-20 20.13`: for a file's name.
    pub fn stamp(&self, at: f64) -> String {
        let local = self.local(at);
        let (y, m, d) = civil(local.div_euclid(86400));
        let s = local.rem_euclid(86400);
        format!(
            "{y}-{:02}-{d:02} {:02}.{:02}",
            m + 1,
            s / 3600,
            s % 3600 / 60
        )
    }

    /// `2024-05-20 20.13.05`: when a photo was taken, for its name.
    pub fn second(&self, at: f64) -> String {
        format!("{}.{:02}", self.stamp(at), self.local(at).rem_euclid(60))
    }

    /// Today, or so many days from now, as `2027-01-31`.
    pub fn date(&self, days: i64) -> String {
        let (y, m, d) = civil(self.local(self.now as f64).div_euclid(86400) + days);
        format!("{y}-{:02}-{d:02}", m + 1)
    }

    /// A day given as `2027-01-31`, in words, and whether it has passed.
    pub fn due(&self, day: &str) -> (String, bool) {
        let shown = if day == self.date(0) {
            "Today".into()
        } else if day == self.date(1) {
            "Tomorrow".into()
        } else if day == self.date(-1) {
            "Yesterday".into()
        } else {
            spelled(day)
        };
        (shown, !day.is_empty() && *day < *self.date(0))
    }

    /// `Today, 14:05`, else the day.
    pub fn moment(&self, at: f64) -> String {
        let (local, now) = (self.local(at), self.local(self.now as f64));
        let time = self.time(at);
        match now.div_euclid(86400) - local.div_euclid(86400) {
            0 => format!("Today, {time}"),
            1 => format!("Yesterday, {time}"),
            _ => self.day(at),
        }
    }
}

/// A day given as `2027-01-31`, in words.
pub fn spelled(day: &str) -> String {
    let mut parts = day.split('-').map(|p| p.parse::<usize>().unwrap_or(0));
    let (y, m, d) = (parts.next(), parts.next(), parts.next());
    match (y, m.and_then(|m| MONTHS.get(m.wrapping_sub(1))), d) {
        (Some(y), Some(m), Some(d)) => format!("{d} {m} {y}"),
        _ => day.into(),
    }
}

/// The day of these, and its weekday: `4 January 2027`, `Monday`.
pub fn day_and_weekday(y: i64, m: i64, d: i64) -> (String, &'static str) {
    // (days since 1970-01-01: Howard Hinnant's days_from_civil)
    let (yy, mm) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let (era, yoe) = (yy.div_euclid(400), yy.rem_euclid(400));
    let doy = (153 * mm + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let weekday = usize::try_from(days.rem_euclid(7)).unwrap_or(0);
    (spelled(&format!("{y}-{m}-{d}")), DAYS[weekday])
}

/// A length or a place in a recording: `02:38`, `1:02:38`.
pub fn length(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// `41 min`, `3 hours`.
pub fn talk(seconds: f64) -> String {
    let m = (seconds / 60.0).round() as u64;
    match m {
        0 => "under a minute".into(),
        1..=119 => format!("{m} min"),
        _ => format!("{} hours", (m + 30) / 60),
    }
}

/// `1 page`, `4 pages`.
pub fn count(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_lengths_in_words() {
        let c = Clock {
            now: 1_716_200_000, // 20 May 2024, 10:13 UTC
            offset: |_| 10 * 3600,
        };
        assert_eq!(c.day(1_716_200_000.0), "20 May 2024");
        assert_eq!(c.weekday(1_716_200_000.0), "Monday");
        assert_eq!(c.moment(1_716_200_000.0), "Today, 20:13");
        assert_eq!(c.moment(1_716_200_000.0 - 86400.0), "Yesterday, 20:13");
        assert_eq!(c.stamp(1_716_200_000.0), "2024-05-20 20.13");
        assert_eq!(c.day_of(1_716_200_000.0), (1_716_127_200, 1_716_213_600));
        // past midnight where the device is
        assert_eq!(c.day(1_716_213_600.0 + 60.0), "21 May 2024");
        assert_eq!(c.day(1_709_200_000.0), "29 February 2024");
        assert_eq!(c.day(-86400.0 * 400.0), "27 November 1968");
        assert_eq!(length(158.4), "02:38");
        assert_eq!(length(3758.0), "1:02:38");
        assert_eq!(talk(2460.0), "41 min");
        assert_eq!(count(1, "page"), "1 page");
    }
}
