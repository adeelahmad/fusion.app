//! What a search in plain words asks for beside its words: "big videos from last month about boats" is videos, large ones,
//! in a stretch of days, and the word "boats". It's turned into the operators the search box has anyway, so the page can show
//! each as a chip, and taking one off searches for the words as typed instead.
//!
//! Rules, no model: the same words are always read the same way, at once and for nothing. A word is only read as a kind of file
//! where a kind stands (at the start, after "find my big…"), a month or a year only after "in", "from" or the like, and a
//! name only when it's someone the owner has named. Anything else stays a word to look for.

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};

/// A piece of the search that was read as something other than words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// As typed.
    pub said: String,
    /// As an operator, '' for an order.
    pub operator: String,
    /// For the chip.
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plain {
    /// Words left to look for.
    pub words: Vec<String>,
    pub pieces: Vec<Piece>,
    /// The order asked for ("biggest", "latest"), as `sort=` takes it.
    pub sort: &'static str,
}

impl Plain {
    /// As a search with operators.
    pub fn query(&self) -> String {
        self.but(usize::MAX)
    }

    /// The same with one piece put back as words.
    pub fn but(&self, i: usize) -> String {
        let pieces = self.pieces.iter().enumerate().filter_map(|(j, p)| {
            let t = if i == j { &p.said } else { &p.operator };
            (!t.is_empty()).then_some(t.as_str())
        });
        self.words
            .iter()
            .map(String::as_str)
            .chain(pieces)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Kinds of file by what people call them: (words, operator, chip).
const KINDS: [(&[&str], &str, &str); 14] = [
    (
        &["videos", "video", "movies", "clips"],
        "type:video",
        "Videos",
    ),
    (
        &["photos", "photo", "pictures", "picture", "images", "pics"],
        "type:picture",
        "Pictures",
    ),
    (
        &["recordings", "recording", "audio"],
        "type:recording",
        "Recordings",
    ),
    (&["emails", "email", "mails"], "type:email", "Email"),
    (&["documents", "docs"], "type:document", "Documents"),
    (&["webpages", "bookmarks"], "type:page", "Web pages"),
    (&["pdfs", "pdf"], "filetype:pdf", "PDF"),
    (
        &["spreadsheets", "spreadsheet"],
        "(filetype:xlsx OR filetype:csv OR filetype:ods OR filetype:xls)",
        "Spreadsheets",
    ),
    (
        &["presentations", "slides"],
        "(filetype:pptx OR filetype:odp OR filetype:key)",
        "Presentations",
    ),
    (&["docx"], "filetype:docx", "Word files"),
    (&["mp3s", "mp3"], "filetype:mp3", "MP3"),
    (
        &["jpgs", "jpegs"],
        "(filetype:jpg OR filetype:jpeg)",
        "JPEG",
    ),
    (&["pngs"], "filetype:png", "PNG"),
    (
        &["screenshots"],
        "type:picture intitle:screenshot",
        "Screenshots",
    ),
];
/// What may stand before a kind without being looked for.
const LEAD: [&str; 22] = [
    "show", "me", "find", "get", "list", "search", "for", "all", "any", "the", "my", "our", "of",
    "some", "every", "please", "where", "are", "is", "a", "an", "see",
];
/// What stands between the pieces.
const JOINS: [&str; 26] = [
    "about",
    "of",
    "on",
    "that",
    "which",
    "who",
    "where",
    "with",
    "from",
    "in",
    "mention",
    "mentions",
    "mentioning",
    "say",
    "says",
    "saying",
    "containing",
    "contain",
    "called",
    "named",
    "and",
    "are",
    "is",
    "were",
    "was",
    "the",
];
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
const NUMBERS: [&str; 12] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve",
];

fn number(w: &str) -> Option<f64> {
    if let Some(i) = NUMBERS.iter().position(|n| *n == w) {
        return Some(i as f64 + 1.0);
    }
    w.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0 && *n < 1e7)
}

fn month(w: &str) -> Option<u32> {
    let i = MONTHS.iter().position(|m| {
        *m == w || (w.len() == 3 && m.starts_with(w)) || (w == "sept" && *m == "september")
    })?;
    u32::try_from(i + 1).ok()
}

fn year(w: &str) -> Option<i32> {
    w.parse::<i32>()
        .ok()
        .filter(|y| w.len() == 4 && (1900..2100).contains(y))
}

fn weekday(w: &str) -> Option<Weekday> {
    Some(match w {
        "monday" => Weekday::Mon,
        "tuesday" => Weekday::Tue,
        "wednesday" => Weekday::Wed,
        "thursday" => Weekday::Thu,
        "friday" => Weekday::Fri,
        "saturday" => Weekday::Sat,
        "sunday" => Weekday::Sun,
        _ => return None,
    })
}

/// Some days: the first and the last.
type Span = (NaiveDate, NaiveDate);

fn whole_month(y: i32, m: u32) -> Option<Span> {
    let a = NaiveDate::from_ymd_opt(y, m, 1)?;
    Some((a, a.checked_add_months(Months::new(1))?.pred_opt()?))
}

fn whole_year(y: i32) -> Option<Span> {
    Some((
        NaiveDate::from_ymd_opt(y, 1, 1)?,
        NaiveDate::from_ymd_opt(y, 12, 31)?,
    ))
}

/// Days at the start of these words, and how many words that took. `after`: a preposition stands before them.
fn days(w: &[&str], after: bool, today: NaiveDate) -> Option<(Span, usize)> {
    let back = |n: u64| today.checked_sub_days(Days::new(n));
    let monday = back(u64::from(today.weekday().num_days_from_monday()))?;
    let at = |i: usize| w.get(i).copied().unwrap_or("");
    Some(match (at(0), at(1)) {
        ("today", _) => ((today, today), 1),
        ("yesterday", _) => ((back(1)?, back(1)?), 1),
        ("this", "week") => ((monday, today), 2),
        ("this", "month") => ((today.with_day(1)?, today), 2),
        ("this", "year") => ((today.with_day(1)?.with_month(1)?, today), 2),
        ("last" | "previous", "week") => (
            (monday.checked_sub_days(Days::new(7))?, monday.pred_opt()?),
            2,
        ),
        ("last" | "previous", "month") => {
            let m = today.with_day(1)?.pred_opt()?;
            (whole_month(m.year(), m.month())?, 2)
        }
        ("last" | "previous", "year") => (whole_year(today.year() - 1)?, 2),
        ("last" | "past", n) if number(n).is_some() || matches!(n, "few" | "couple") => {
            let few = matches!(n, "few" | "couple");
            let skip = usize::from(few && at(2) == "of");
            // ("the last few days" is a week's worth)
            let n = if few { 3.0 } else { number(n)? } as u64;
            let from = match at(2 + skip) {
                "day" | "days" => back(if few { 6 } else { n })?,
                "week" | "weeks" => back(n * 7)?,
                "month" | "months" => {
                    today.checked_sub_months(Months::new(u32::try_from(n).ok()?))?
                }
                "year" | "years" => {
                    today.checked_sub_months(Months::new(u32::try_from(n * 12).ok()?))?
                }
                _ => return None,
            };
            ((from, today), 3 + skip)
        }
        ("last", d) if weekday(d).is_some() => {
            let gap = (today.weekday().num_days_from_monday() + 7
                - weekday(d)?.num_days_from_monday())
                % 7;
            let on = back(u64::from(if gap == 0 { 7 } else { gap }))?;
            ((on, on), 2)
        }
        ("last", m) if month(m).is_some() => {
            let m = month(m)?;
            (
                whole_month(today.year() - i32::from(m >= today.month()), m)?,
                2,
            )
        }
        (d, _) if after && weekday(d).is_some() => {
            let gap = (today.weekday().num_days_from_monday() + 7
                - weekday(d)?.num_days_from_monday())
                % 7;
            let on = back(u64::from(gap))?;
            ((on, on), 1)
        }
        // "3 march 2024", "march 3", "march 2024", "march": the last one there was
        (a, b) if after => {
            let day = |w: &str| {
                w.find(char::is_alphabetic)
                    .filter(|i| matches!(&w[*i..], "st" | "nd" | "rd" | "th"))
                    .map_or(w, |i| &w[..i])
                    .parse::<u32>()
                    .ok()
                    .filter(|d| (1..=31).contains(d))
            };
            let (d, m, n) = match (day(a), month(b), month(a), day(b)) {
                (Some(d), Some(m), ..) => (Some(d), m, 2),
                (_, _, Some(m), Some(d)) if year(b).is_none() => (Some(d), m, 2),
                (_, _, Some(m), _) => (None, m, 1),
                _ => return Some((whole_year(year(a)?)?, 1)),
            };
            let (y, n) = match year(at(n)) {
                Some(y) => (y, n + 1),
                None => {
                    let start = NaiveDate::from_ymd_opt(today.year(), m, d.unwrap_or(1))?;
                    (today.year() - i32::from(start > today), n)
                }
            };
            match d {
                Some(d) => {
                    let on = NaiveDate::from_ymd_opt(y, m, d)?;
                    ((on, on), n)
                }
                None => (whole_month(y, m)?, n),
            }
        }
        _ => return None,
    })
}

const SIDES: [&str; 7] = ["in", "from", "during", "on", "since", "before", "after"];

fn when(w: &[&str], today: NaiveDate) -> Option<(Piece, usize)> {
    let mut i = 0;
    let side = SIDES.iter().find(|s| w.first() == Some(*s)).copied();
    i += usize::from(side.is_some());
    i += usize::from(w.get(i) == Some(&"the"));
    let ((a, b), n) = days(w.get(i..)?, side.is_some(), today)?;
    let say = |d: NaiveDate| d.format("%-d %B %Y").to_string();
    let (operator, label) = match side {
        Some("since") => (format!("after:{a}"), format!("Since {}", say(a))),
        Some("after") => {
            let b = b.succ_opt()?;
            (format!("after:{b}"), format!("Since {}", say(b)))
        }
        Some("before") => (format!("before:{a}"), format!("Before {}", say(a))),
        _ if a == b => (format!("date:{a}"), say(a)),
        _ => {
            let label = if whole_year(a.year()) == Some((a, b)) {
                a.year().to_string()
            } else if whole_month(a.year(), a.month()) == Some((a, b)) {
                a.format("%B %Y").to_string()
            } else {
                format!("{} to {}", say(a), say(b))
            };
            (format!("date:{a}..{b}"), label)
        }
    };
    Some((
        Piece {
            said: w[..i + n].join(" "),
            operator,
            label,
        },
        i + n,
    ))
}

/// "longer than 10 minutes", "over 50 MB".
fn measure(w: &[&str]) -> Option<(Piece, usize)> {
    let mut i = 0;
    let more = match *w.first()? {
        "longer" | "bigger" | "larger" | "more" | "over" | "above" => true,
        "shorter" | "smaller" | "less" | "under" | "below" => false,
        _ => return None,
    };
    i += 1;
    i += usize::from(w.get(i) == Some(&"than"));
    let first = *w.get(i)?;
    // ("50mb" in one word too)
    let cut = first
        .find(|c: char| c.is_alphabetic())
        .filter(|c| *c > 0 && first.is_char_boundary(*c));
    let (n, unit) = match (number(first), cut) {
        (Some(n), _) => {
            i += 1;
            (n, *w.get(i)?)
        }
        (None, Some(c)) => (number(&first[..c])?, &first[c..]),
        _ if matches!(first, "a" | "an") => {
            i += 1;
            (1.0, *w.get(i)?)
        }
        _ => return None,
    };
    let (field, short, long) = match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => ("duration", "s", "seconds"),
        "m" | "min" | "mins" | "minute" | "minutes" => ("duration", "m", "minutes"),
        "h" | "hr" | "hrs" | "hour" | "hours" => ("duration", "h", "hours"),
        "kb" | "kilobytes" => ("size", "KB", "KB"),
        "mb" | "megabytes" | "meg" | "megs" => ("size", "MB", "MB"),
        "gb" | "gigabytes" | "gig" | "gigs" => ("size", "GB", "GB"),
        _ => return None,
    };
    let long = if n == 1.0 {
        long.trim_end_matches('s')
    } else {
        long
    };
    Some((
        Piece {
            said: w[..=i].join(" "),
            operator: format!("{field}{}{n}{short}", if more { '>' } else { '<' }),
            label: format!("{} {n} {long}", if more { "Over" } else { "Under" }),
        },
        i + 1,
    ))
}

/// A word before a kind that says which of them: (operator, chip, order).
fn which(w: &str, kind: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let video = kind == "type:video";
    Some(match w {
        "big" | "large" | "huge" if video => ("size>200MB", "Over 200 MB", ""),
        "big" | "large" | "huge" => ("size>10MB", "Over 10 MB", ""),
        "small" | "tiny" if video => ("size<20MB", "Under 20 MB", ""),
        "small" | "tiny" => ("size<1MB", "Under 1 MB", ""),
        "long" => ("duration>20m", "Over 20 minutes", ""),
        "short" => ("duration<4m", "Under 4 minutes", ""),
        "biggest" | "largest" => ("", "Largest first", "largest"),
        "smallest" => ("", "Smallest first", "smallest"),
        "longest" => ("", "Longest first", "longest"),
        "shortest" => ("", "Shortest first", "shortest"),
        "latest" | "newest" | "recent" | "last" => ("", "Newest first", "newest"),
        "oldest" | "first" | "earliest" => ("", "Oldest first", "oldest"),
        _ => return None,
    })
}

/// Someone the owner has named, at the start of these words: by their whole name, or a first name only one person has.
fn who<'a>(w: &[&str], people: &'a [String]) -> Option<(&'a str, usize)> {
    let mut best: Option<(&str, usize)> = None;
    for p in people {
        let low = p.to_lowercase();
        let parts: Vec<&str> = low.split_whitespace().collect();
        if !parts.is_empty() && w.starts_with(&parts) && best.is_none_or(|b| b.1 < parts.len()) {
            best = Some((p, parts.len()));
        }
    }
    best.or_else(|| {
        let first = w.first()?;
        let mut named = people
            .iter()
            .filter(|p| p.to_lowercase().split_whitespace().next() == Some(first));
        let one = named.next()?;
        named.next().is_none().then_some((one.as_str(), 1))
    })
}

fn quoted(v: &str) -> String {
    let v = v.replace('"', "");
    if v.contains(char::is_whitespace) {
        format!("\"{v}\"")
    } else {
        v
    }
}

/// What plain words ask for. None when they're only words to look for.
pub fn read(q: &str, today: NaiveDate, people: &[String]) -> Option<Plain> {
    let low = q.to_lowercase();
    let typed: Vec<&str> = low
        .split_whitespace()
        .map(|w| w.trim_matches([',', '.', '?', '!', ';']))
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = Plain::default();
    let mut words: Vec<&str> = Vec::new();
    // a kind, with what says which of them, stands first
    let mut i = 0;
    while i < typed.len() && LEAD.contains(&typed[i]) {
        i += 1;
    }
    let from = i;
    let mut kind = "";
    let mut j = i;
    while typed.get(j).is_some_and(|w| which(w, "").is_some()) {
        j += 1;
    }
    if let Some((names, operator, label)) = typed
        .get(j)
        .and_then(|w| KINDS.iter().find(|k| k.0.contains(w)))
    {
        // ("video call" is a thing to look for; "videos of the call" isn't)
        let one = !names[0].eq(typed[j]) && !typed[j].ends_with('s');
        let alone = typed.get(j + 1).is_none_or(|n| {
            JOINS.contains(n)
                || SIDES.contains(n)
                || when(&typed[j + 1..], today).is_some()
                || measure(&typed[j + 1..]).is_some()
                || *n == "files"
                || *n == "by"
        });
        if !one || alone {
            kind = operator;
            for w in &typed[from..j] {
                if let Some((operator, label, sort)) = which(w, kind) {
                    if !sort.is_empty() {
                        out.sort = sort;
                    }
                    out.pieces.push(Piece {
                        said: (*w).into(),
                        operator: operator.into(),
                        label: label.into(),
                    });
                }
            }
            let files = usize::from(typed.get(j + 1) == Some(&"files"));
            out.pieces.push(Piece {
                said: typed[j..=j + files].join(" "),
                operator: (*operator).into(),
                label: (*label).into(),
            });
            i = j + 1 + files;
        }
    }
    if kind.is_empty() {
        i = 0;
    }
    while i < typed.len() {
        let rest = &typed[i..];
        if let Some((p, n)) = measure(rest).or_else(|| when(rest, today)) {
            out.pieces.push(p);
            i += n;
            continue;
        }
        // "with Wren", "from Wren": only beside a kind, or it may well be a line from a song
        let by = match rest[0] {
            "with" | "of" | "from" | "by" | "to" if !kind.is_empty() => Some(rest[0]),
            _ => None,
        };
        if let Some(by) = by
            && let Some((name, n)) = who(&rest[1..], people)
        {
            let email = kind == "type:email";
            let (op, label) = match by {
                "from" | "by" if email => ("from", "From"),
                "to" if email => ("to", "To"),
                "by" => ("speaker", "Said by"),
                _ => ("person", "With"),
            };
            out.pieces.push(Piece {
                said: rest[..=n].join(" "),
                operator: format!("{op}:{}", quoted(name)),
                label: format!("{label} {name}"),
            });
            i += n + 1;
            continue;
        }
        words.push(rest[0]);
        i += 1;
    }
    if out.pieces.is_empty() {
        return None;
    }
    // what only joined the pieces goes with them
    while words.first().is_some_and(|w| {
        JOINS.contains(w) || SIDES.contains(w) || (LEAD.contains(w) && kind.is_empty())
    }) {
        words.remove(0);
    }
    while words.last().is_some_and(|w| JOINS.contains(w)) {
        words.pop();
    }
    out.words = words.iter().map(|w| (*w).to_string()).collect();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tuesday 29 December 2026.
    fn asks(q: &str) -> String {
        let people = ["Wren Hartley", "Ash", "Finch Moss", "Finch Dale"].map(String::from);
        let p = read(
            q,
            NaiveDate::from_ymd_opt(2026, 12, 29).expect("a day"),
            &people,
        );
        p.map_or_else(
            || "-".into(),
            |p| {
                if p.sort.is_empty() {
                    p.query()
                } else {
                    format!("{} [{}]", p.query(), p.sort)
                }
            },
        )
    }

    #[test]
    fn plain_words_as_operators() {
        for (q, want) in [
            (
                "big videos from last month",
                "size>200MB type:video date:2026-11-01..2026-11-30",
            ),
            (
                "show me all my photos of the lighthouse from 2024",
                "lighthouse type:picture date:2024-01-01..2024-12-31",
            ),
            (
                "recordings with Wren about the boat",
                "boat type:recording person:\"Wren Hartley\"",
            ),
            (
                "emails from ash since march",
                "type:email from:Ash after:2026-03-01",
            ),
            (
                "recordings by wren hartley last week",
                "type:recording speaker:\"Wren Hartley\" date:2026-12-21..2026-12-27",
            ),
            ("longest recordings", "type:recording [longest]"),
            ("pdf files bigger than 50 MB", "filetype:pdf size>50MB"),
            ("videos under 5 minutes", "type:video duration<5m"),
            ("invoice yesterday", "invoice date:2026-12-28"),
            (
                "the rent in the last 3 months",
                "rent date:2026-09-29..2026-12-29",
            ),
            ("photos on 3 May 2025", "type:picture date:2025-05-03"),
            ("photos before christmas", "christmas type:picture"),
            ("videos over 1gb", "type:video size>1GB"),
            ("recordings last tuesday", "type:recording date:2026-12-22"),
            ("photos", "type:picture"),
            // (docs/user/search.md shows these)
            (
                "big videos from last month about boats",
                "boats size>200MB type:video date:2026-11-01..2026-11-30",
            ),
            (
                "emails from march 2024",
                "type:email date:2024-03-01..2024-03-31",
            ),
            (
                "screenshots in 2023",
                "type:picture intitle:screenshot date:2023-01-01..2023-12-31",
            ),
            (
                "recordings longer than an hour",
                "type:recording duration>1h",
            ),
            ("photos over 50 MB", "type:picture size>50MB"),
            ("latest emails", "type:email [newest]"),
            ("oldest photos", "type:picture [oldest]"),
            ("biggest documents", "type:document [largest]"),
        ] {
            assert_eq!(asks(q), want, "{q}");
        }
    }

    #[test]
    fn words_stay_words() {
        for q in [
            "annual budget",
            "video call with ash",
            "march of the penguins",
            "the 2024 budget",
            "finch",
            "may",
            "image processing",
            "email server",
            "last christmas",
            "second floor",
            "a letter from finch",
            "",
        ] {
            assert_eq!(asks(q), "-", "{q}");
        }
        // (two people are called Finch: whichever is meant, it's a word)
        assert_eq!(asks("photos of finch"), "finch type:picture");
    }

    #[test]
    fn a_piece_can_be_put_back() {
        let p = read(
            "big videos from last month",
            NaiveDate::from_ymd_opt(2026, 12, 29).expect("a day"),
            &[],
        )
        .expect("read");
        assert_eq!(
            p.pieces
                .iter()
                .map(|p| p.label.as_str())
                .collect::<Vec<_>>(),
            ["Over 200 MB", "Videos", "November 2026"]
        );
        assert_eq!(p.but(2), "size>200MB type:video from last month");
    }
}
