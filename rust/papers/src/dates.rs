//! Days as documents write them, read as YYYY-MM-DD.

use std::sync::LazyLock;

use regex::Regex;

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// How other languages' months start, where it isn't as in English: Spanish, French, German, Italian, Portuguese.
const ELSEWHERE: [(u32, &[&str]); 11] = [
    (1, &["ene", "gen"]),
    (2, &["fév", "fev", "feb"]),
    (3, &["mär", "mrz"]),
    (4, &["abr", "avr"]),
    (5, &["mai", "mag"]),
    (6, &["jui", "giu"]),
    (7, &["lug"]),
    (8, &["ago", "aoû", "aou"]),
    (9, &["set"]),
    (10, &["okt", "ott", "out"]),
    (12, &["dic", "déc", "dez"]),
];

#[expect(clippy::expect_used, reason = "patterns written here, tested")]
fn re(p: &str) -> Regex {
    Regex::new(p).expect("a pattern that compiles")
}

static YMD: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\D{0,3}(\d{4})[-/. ](\d{1,2})[-/. ](\d{1,2})\b"));
static NUM: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\D{0,3}(\d{1,2})[-/. ](\d{1,2})[-/. ](\d{4}|\d{2})\b"));
static DMY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^\D{0,3}(\d{1,2})(?:st|nd|rd|th)?[-/. ]*(?:(?:de|of|di) +)?(\p{L}{3,10})[\p{L}/. ,'-]*?(\d{4}|\d{2})\b",
    )
});
static MDY: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(?:[a-z]{3,9}, *)?([a-z]{3,9})\.? +(\d{1,2})(?:st|nd|rd|th)?,? +(\d{4})\b")
});

fn month(word: &str) -> Option<u32> {
    let word = word.to_lowercase();
    // June and July start alike in French
    if word.starts_with("juil") {
        return Some(7);
    }
    let w: String = word.chars().take(3).collect();
    MONTHS
        .iter()
        .position(|m| *m == w)
        .map(|i| i as u32 + 1)
        .or_else(|| {
            ELSEWHERE
                .iter()
                .find(|(_, of)| of.contains(&w.as_str()))
                .map(|(m, _)| *m)
        })
}

fn days_in(y: i64, m: u32) -> u32 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

fn iso(y: i64, m: u32, d: u32) -> Option<String> {
    ((1900..=2150).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days_in(y, m))
        .then(|| format!("{y:04}-{m:02}-{d:02}"))
}

/// A year of two digits: documents are about living people and the years just ahead.
fn year(text: &str) -> Option<i64> {
    let y: i64 = text.parse().ok()?;
    Some(match text.len() {
        2 if y <= 60 => 2000 + y,
        2 => 1900 + y,
        _ => y,
    })
}

/// The day a text starts with, and whether it can only be that day (03/04/2027 can be two: read as 3 April, unsure).
pub fn parse(text: &str) -> Option<(String, bool)> {
    let t = text.trim();
    if let Some(c) = YMD.captures(t) {
        return Some((
            iso(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)?,
            true,
        ));
    }
    if let Some(c) = NUM.captures(t) {
        let (a, b, y): (u32, u32, i64) = (c[1].parse().ok()?, c[2].parse().ok()?, year(&c[3])?);
        return if a > 12 || a == b {
            Some((iso(y, b, a)?, true))
        } else if b > 12 {
            Some((iso(y, a, b)?, true))
        } else {
            Some((iso(y, b, a)?, false))
        };
    }
    if let Some(c) = DMY.captures(t)
        && let Some(m) = month(&c[2])
    {
        return Some((iso(year(&c[3])?, m, c[1].parse().ok()?)?, true));
    }
    let c = MDY.captures(t)?;
    Some((
        iso(c[3].parse().ok()?, month(&c[1])?, c[2].parse().ok()?)?,
        true,
    ))
}

/// Days from civil 1970-01-01 of a YYYY-MM-DD, to count between two.
pub fn number(day: &str) -> Option<i64> {
    let mut p = day.splitn(3, '-');
    let (y, m, d): (i64, i64, i64) = (
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
    );
    if !(1..=12).contains(&m) || d < 1 || d > i64::from(days_in(y, m as u32)) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}
