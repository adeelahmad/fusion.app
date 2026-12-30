//! Times as exports write them, in seconds since 1970. 0: not said, or not in a way that can be read.

use serde_json::Value;

/// A number of seconds or milliseconds, or an ISO time.
pub fn secs(v: &Value) -> f64 {
    let n = match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => match s.trim().parse::<f64>() {
            Ok(n) => n,
            Err(_) => return fusion_notes::when::of_iso(s).map_or(0.0, |t| t as f64),
        },
        _ => 0.0,
    };
    if !n.is_finite() || n <= 0.0 {
        0.0
    } else if n > 1e14 {
        n / 1e6
    } else if n > 1e11 {
        n / 1e3
    } else {
        n
    }
}

/// How months start in the languages Google writes its pages in, lower case. The longer ones first where one starts
/// like another.
const MONTHS: [&[&str]; 12] = [
    &["jan", "ene", "gen"],
    &["feb", "fév", "fev"],
    &["mar", "mär", "mrt"],
    &["apr", "avr", "abr"],
    &["may", "mai", "maj", "mei", "mag"],
    &["jun", "juin", "giu"],
    &["jul", "juil", "lug"],
    &["aug", "aoû", "ago"],
    &["sep", "set"],
    &["oct", "okt", "ott", "out"],
    &["nov"],
    &["dec", "déc", "dez", "dic"],
];

fn month(w: &str) -> Option<i64> {
    let w = w.to_lowercase();
    if !w.chars().next()?.is_alphabetic() {
        return None;
    }
    MONTHS
        .iter()
        .position(|m| m.iter().any(|m| w.starts_with(m)))
        .map(|i| i as i64 + 1)
}

/// Seconds east of Greenwich.
fn zone(w: &str) -> Option<i64> {
    let u = w.to_uppercase();
    let h = |h: f64| Some((h * 3600.0) as i64);
    if let Some(rest) = u
        .strip_prefix("GMT")
        .or_else(|| u.strip_prefix("UTC"))
        .filter(|r| !r.is_empty())
    {
        let sign = match rest.chars().next()? {
            '+' => 1.0,
            '-' | '−' => -1.0,
            _ => return None,
        };
        let rest: String = rest.chars().skip(1).collect();
        let (a, b) = match rest.split_once(':') {
            Some((a, b)) => (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?),
            None => (rest.parse::<f64>().ok()?, 0.0),
        };
        return h(sign * (a + b / 60.0));
    }
    h(match u.as_str() {
        "UTC" | "GMT" | "WET" | "Z" => 0.0,
        "BST" | "WEST" | "CET" | "MEZ" | "WAT" => 1.0,
        "CEST" | "MESZ" | "EET" | "CAT" | "SAST" => 2.0,
        "EEST" | "MSK" | "EAT" | "TRT" => 3.0,
        "SGT" | "HKT" | "AWST" => 8.0,
        "JST" | "KST" => 9.0,
        "ACST" => 9.5,
        "AEST" => 10.0,
        "ACDT" => 10.5,
        "AEDT" => 11.0,
        "NZST" => 12.0,
        "NZDT" => 13.0,
        "EST" | "CDT" => -5.0,
        "EDT" | "AST" => -4.0,
        "CST" | "MDT" => -6.0,
        "MST" | "PDT" => -7.0,
        "PST" | "AKDT" => -8.0,
        "AKST" => -9.0,
        "HST" => -10.0,
        "BRT" | "ART" => -3.0,
        _ => return None,
    })
}

/// A line that says a day and a time to the second: `Dec 3, 2025, 10:00:00 AM AEDT`, `3 Dec 2025, 10:00:00 GMT`,
/// `03.12.2025, 10:00:00 MEZ`. Some(0) when it is one and its day can't be told.
pub fn line(t: &str) -> Option<f64> {
    let t = t.trim();
    if t.chars().count() > 60 {
        return None;
    }
    let words: Vec<&str> = t
        .split(|c: char| c.is_whitespace() || c == ',' || c == '\u{202f}')
        .filter(|w| !w.is_empty())
        .collect();
    let clock = words.iter().position(|w| {
        let p: Vec<&str> = w.split(':').collect();
        p.len() == 3
            && p.iter()
                .all(|p| (1..=2).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
    })?;
    let c: Vec<i64> = words[clock]
        .split(':')
        .filter_map(|p| p.parse().ok())
        .collect();
    let (mut h, mi, s) = (*c.first()?, *c.get(1)?, *c.get(2)?);
    let mut off = 0;
    for w in &words[clock + 1..] {
        match w.to_lowercase().replace('.', "").as_str() {
            "am" => h %= 12,
            "pm" => h = h % 12 + 12,
            _ => off = zone(w).unwrap_or(off),
        }
    }
    let day = &words[..clock];
    let nums: Vec<(i64, bool)> = day
        .iter()
        .flat_map(|w| w.split(['.', '/', '-']))
        .filter(|w| !w.is_empty() && w.len() <= 4 && w.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|w| w.parse().ok().map(|n| (n, w.len() == 4)))
        .collect();
    let y = nums.iter().find(|n| n.1)?.0;
    let small: Vec<i64> = nums.iter().filter(|n| !n.1).map(|n| n.0).collect();
    let first = nums.first().is_some_and(|n| n.1);
    let slashes = day.iter().any(|w| w.contains('/'));
    let (mo, d) = match (day.iter().find_map(|w| month(w)), small.as_slice()) {
        (Some(m), [d, ..]) => (m, *d),
        (None, [m, d]) if first => (*m, *d),
        (None, [d, m]) if !slashes || *d > 12 => (*m, *d),
        // 03/12: which one is the month can't be told, unless one can't be
        (None, [m, d]) if *d > 12 => (*m, *d),
        _ => return Some(0.0),
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return Some(0.0);
    }
    Some((fusion_notes::when::civil(y, mo, d, h, mi, s) - off) as f64)
}
