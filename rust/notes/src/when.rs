//! Dates as notes apps write them.

/// Seconds since 1970 of a UTC date and time (days from civil, Howard Hinnant's algorithm).
pub fn civil(y: i64, m: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400 + h * 3600 + mi * 60 + s
}

/// `2026-12-28T22:41:59Z`.
pub fn iso(t: i64) -> String {
    let (days, left) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        left / 3600,
        left / 60 % 60,
        left % 60
    )
}

fn right(y: i64, m: i64, d: i64, h: i64, mi: i64, s: i64) -> bool {
    (1..=9999).contains(&y)
        && (1..=12).contains(&m)
        && (1..=31).contains(&d)
        && (0..24).contains(&h)
        && (0..60).contains(&mi)
        && (0..=60).contains(&s)
}

/// `2024-01-04`, `2024-01-04T15:00:00Z`, `2024-01-04 15:00`, `2024-01-04T15-00-00Z`, `…+02:00`.
pub fn of_iso(t: &str) -> Option<i64> {
    let t = t.trim();
    let (date, rest) = (t.get(..10)?, &t[10..]);
    let mut d = date.split('-').map(|n| n.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    if rest.is_empty() {
        return right(y, m, day, 0, 0, 0).then(|| civil(y, m, day, 0, 0, 0));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    let mut n: Vec<i64> = Vec::new();
    let mut at = 0;
    let b = rest.as_bytes();
    while n.len() < 3 && at + 2 <= b.len() && b[at..at + 2].iter().all(u8::is_ascii_digit) {
        n.push(rest[at..at + 2].parse().ok()?);
        at += 2;
        if n.len() < 3 && b.get(at).is_some_and(|c| b":-_/".contains(c)) {
            at += 1;
        }
    }
    let (h, mi, s) = (
        *n.first()?,
        n.get(1).copied().unwrap_or(0),
        n.get(2).copied().unwrap_or(0),
    );
    let mut zone = rest.get(at..).unwrap_or_default().trim();
    if let Some(frac) = zone.strip_prefix('.') {
        zone = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let off = match zone.as_bytes().first() {
        Some(c @ (b'+' | b'-')) => {
            let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
            let h: i64 = digits.get(..2)?.parse().ok()?;
            let m: i64 = digits.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0);
            (h * 3600 + m * 60) * if *c == b'-' { -1 } else { 1 }
        }
        _ => 0,
    };
    right(y, m, day, h, mi, s).then(|| civil(y, m, day, h, mi, s) - off)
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

/// A date as Notion shows it: `January 4, 2024 3:00 PM`, `January 4, 2024`, `2024/01/04 15:00`, `04/01/2024` isn't read
/// (nobody can tell its day from its month). Its seconds, and whether it says a time.
pub fn of_words(t: &str) -> Option<(i64, bool)> {
    let t = t.trim().trim_start_matches('@').trim();
    if let Some(n) = of_iso(&t.replace('/', "-")) {
        return Some((n, t.len() > 10));
    }
    let words: Vec<&str> = t
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    let month = |w: &str| {
        let w = w.to_lowercase();
        let w = w.trim_end_matches('.');
        MONTHS
            .iter()
            .position(|m| *m == w || w == "sept" && *m == "september" || m.get(..3) == Some(w))
            .map(|i| i as i64 + 1)
    };
    let (m, d, y) = match (month(words.first()?), month(words.get(1)?)) {
        (Some(m), _) => (m, words.get(1)?.parse().ok()?, words.get(2)?.parse().ok()?),
        (None, Some(m)) => (m, words.first()?.parse().ok()?, words.get(2)?.parse().ok()?),
        _ => return None,
    };
    let (mut h, mut mi, mut timed) = (0, 0, false);
    match words.get(3) {
        None => {}
        Some(clock) => {
            let (a, b) = clock.split_once(':')?;
            (h, mi, timed) = (a.parse().ok()?, b.get(..2)?.parse().ok()?, true);
            match words.get(4).map(|w| w.to_lowercase()).as_deref() {
                Some("pm") if h < 12 => h += 12,
                Some("am") if h == 12 => h = 0,
                _ => {}
            }
        }
    }
    right(y, m, d, h, mi, 0).then(|| (civil(y, m, d, h, mi, 0), timed))
}

/// A field's date as it's kept: `2024-01-04` or `2024-01-04T15:00`; two of them when it has an end.
pub fn field(t: &str) -> Option<serde_json::Value> {
    let one = |t: &str| {
        of_words(t).map(|(n, timed)| {
            let s = iso(n);
            s[..if timed { 16 } else { 10 }].to_string()
        })
    };
    match t.split_once('→') {
        None => one(t).map(Into::into),
        Some((a, b)) => Some(serde_json::json!([one(a)?, one(b)?])),
    }
}
