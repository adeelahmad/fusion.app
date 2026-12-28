//! The machine-readable lines of passports (two of 44) and ID cards (three of 30), as ICAO 9303 lays them out. Their
//! check digits say whether they were read right, so what they give is sure.

/// What the lines say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mrz {
    /// `P` a passport, `V` a visa, else an ID card.
    pub what: char,
    pub surname: String,
    pub given: String,
    pub number: String,
    pub country: String,
    pub born: Option<String>,
    pub expires: Option<String>,
}

fn value(c: char) -> Option<u32> {
    match c {
        '<' => Some(0),
        '0'..='9' => c.to_digit(10),
        'A'..='Z' => Some(c as u32 - 'A' as u32 + 10),
        _ => None,
    }
}

/// Whether `check` is the check digit of `field`.
fn checks(field: &str, check: char) -> bool {
    let mut sum = 0;
    for (i, c) in field.chars().enumerate() {
        let Some(v) = value(c) else { return false };
        sum += v * [7, 3, 1][i % 3];
    }
    value(check) == Some(sum % 10)
}

fn at(line: &str, from: usize, to: usize) -> &str {
    line.get(from..to).unwrap_or("")
}

fn one(line: &str, i: usize) -> char {
    line.chars().nth(i).unwrap_or(' ')
}

/// YYMMDD: a birth is behind us, an expiry is at most about 50 years ahead.
fn day(six: &str, birth: bool, today: &str) -> Option<String> {
    let yy: i64 = six.get(..2)?.parse().ok()?;
    let now: i64 = today.get(..4)?.parse().ok()?;
    let mut y = 2000 + yy;
    if (birth && y > now) || (!birth && y > now + 50) {
        y -= 100;
    }
    let text = format!("{y:04}-{}-{}", six.get(2..4)?, six.get(4..6)?);
    crate::dates::number(&text).map(|_| text)
}

fn names(part: &str) -> (String, String) {
    let clean = |s: &str| {
        s.split('<')
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    match part.trim_end_matches('<').split_once("<<") {
        Some((a, b)) => (clean(a), clean(b)),
        None => (clean(part), String::new()),
    }
}

/// A line that can only be one of these: long, and all capitals, digits and `<`.
pub fn line(text: &str) -> Option<String> {
    let t: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '«' || c == '‹' { '<' } else { c })
        .collect();
    ((28..=46).contains(&t.len()) && t.contains('<') && t.chars().all(|c| value(c).is_some()))
        .then_some(t)
}

fn padded(l: &str, n: usize) -> String {
    let mut l: String = l.chars().take(n).collect();
    while l.len() < n {
        l.push('<');
    }
    l
}

/// The first passport or card the text holds whose number's check digit is right.
pub fn find(text: &str, today: &str) -> Option<Mrz> {
    let lines: Vec<String> = text.lines().filter_map(line).collect();
    for w in lines.windows(2) {
        let [a, b] = w else { continue };
        if (40..=46).contains(&a.len()) && matches!(one(a, 0), 'P' | 'V') && b.len() >= 28 {
            let b = padded(b, 44);
            if !checks(at(&b, 0, 9), one(&b, 9)) {
                continue;
            }
            let (surname, given) = names(at(a, 5, a.len()));
            let of = |f: usize, birth| {
                checks(at(&b, f, f + 6), one(&b, f + 6))
                    .then(|| day(at(&b, f, f + 6), birth, today))
                    .flatten()
            };
            return Some(Mrz {
                what: one(a, 0),
                surname,
                given,
                number: at(&b, 0, 9).replace('<', ""),
                country: at(a, 2, 5).replace('<', ""),
                born: of(13, true),
                expires: of(21, false),
            });
        }
    }
    for w in lines.windows(3) {
        let [a, b, c] = w else { continue };
        if a.len() <= 32 && matches!(one(a, 0), 'I' | 'A' | 'C') {
            let (a, b) = (padded(a, 30), padded(b, 30));
            if !checks(at(&a, 5, 14), one(&a, 14)) {
                continue;
            }
            let (surname, given) = names(c);
            let of = |f: usize, birth| {
                checks(at(&b, f, f + 6), one(&b, f + 6))
                    .then(|| day(at(&b, f, f + 6), birth, today))
                    .flatten()
            };
            return Some(Mrz {
                what: 'I',
                surname,
                given,
                number: at(&a, 5, 14).replace('<', ""),
                country: at(&a, 2, 5).replace('<', ""),
                born: of(0, true),
                expires: of(8, false),
            });
        }
    }
    None
}
