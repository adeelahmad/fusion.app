//! Days and times where this computer is.

use chrono::{DateTime, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
pub use chrono_tz::Tz;

/// The time zone this computer is in (`TZ` when it's set, as every other clock here takes it).
pub fn here() -> Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|t| t.trim_start_matches(':').parse().ok())
        .or_else(|| iana_time_zone::get_timezone().ok()?.parse().ok())
        .unwrap_or(Tz::UTC)
}

/// The moment a day and a time are, in seconds since 1970. A time the clocks skip is the first one after it.
pub fn moment(z: Tz, at: NaiveDateTime) -> i64 {
    for ahead in 0..=6 {
        let t = at + chrono::TimeDelta::minutes(30 * ahead);
        if let Some(t) = z.from_local_datetime(&t).earliest() {
            return t.timestamp();
        }
    }
    at.and_utc().timestamp()
}

/// When a day starts.
pub fn start_of(z: Tz, day: NaiveDate) -> i64 {
    moment(z, day.and_time(NaiveTime::MIN))
}

/// The day and time a moment is.
pub fn local(z: Tz, t: i64) -> NaiveDateTime {
    DateTime::<Utc>::from_timestamp(t, 0)
        .unwrap_or_default()
        .with_timezone(&z)
        .naive_local()
}

pub fn now() -> i64 {
    Utc::now().timestamp()
}

/// Today, here.
pub fn today(z: Tz) -> NaiveDate {
    local(z, now()).date()
}

pub fn plus(d: NaiveDate, days: u64) -> NaiveDate {
    d.checked_add_days(Days::new(days)).unwrap_or(d)
}

pub fn less(d: NaiveDate, days: u64) -> NaiveDate {
    d.checked_sub_days(Days::new(days)).unwrap_or(d)
}

/// `2026-12-29`.
pub fn day(s: &str) -> Option<NaiveDate> {
    (s.len() == 10)
        .then(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .flatten()
}

/// The zone a city's clocks go by, when zones are called after it: "tokyo", "new york". Some big cities are only
/// said of another's.
pub fn of_city(city: &str) -> Option<Tz> {
    const LIKE: [(&str, &str); 12] = [
        ("san francisco", "los angeles"),
        ("seattle", "los angeles"),
        ("washington", "new york"),
        ("boston", "new york"),
        ("miami", "new york"),
        ("california", "los angeles"),
        ("beijing", "shanghai"),
        ("munich", "berlin"),
        ("hamburg", "berlin"),
        ("barcelona", "madrid"),
        ("milan", "rome"),
        ("edinburgh", "london"),
    ];
    let low = city.trim().to_lowercase();
    let low = LIKE
        .iter()
        .find(|(c, _)| *c == low)
        .map_or(low.as_str(), |(_, z)| z);
    chrono_tz::TZ_VARIANTS.iter().copied().find(|z| {
        z.name()
            .split_once('/')
            .and_then(|(area, rest)| (area != "Etc").then(|| rest.rsplit('/').next()))
            .flatten()
            .is_some_and(|c| c.replace('_', " ").to_lowercase() == low)
    })
}
