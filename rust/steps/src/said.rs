//! `text.dates` (ADR-222): the dates and times a file says, by rules on this computer: in a recording's lines, and in
//! the text of a document, an email, a web page or a picture. "12 June 2024", "2024-06-12", "June 12th", "3:30 pm";
//! and, in a recording whose own day is known, "tomorrow" and "last Friday", worked out from it. Each waits on Review
//! until the person confirms it; the day a file was made is another thing (its metadata), and isn't touched.

use std::sync::{Arc, LazyLock};

use fusion_catalogue::Store;
use fusion_catchup::when::Day;
use fusion_flow::step::{Class, Inputs, NewDerivative, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_reads::db;
use pycompat::Py;
use regex::{Captures, Regex};
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Dates::new())]
}

/// The most dates kept of one file: a year's bank statement says enough of them.
const MOST: usize = 300;
/// A longer text is read in pieces of this many characters.
const PIECE: usize = 8000;

type Pattern = LazyLock<Option<Regex>>;

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: Pattern = LazyLock::new(|| Regex::new($text).ok());
    };
}

const MONTH: &str = "jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sept?(?:ember)?|\
                     oct(?:ober)?|nov(?:ember)?|dec(?:ember)?";

pattern!(ISO, r"\b((?:1[89]|20)\d\d)-(\d\d)-(\d\d)(?:\b|T)");
pattern!(
    DAY_MONTH,
    &format!(
        r"(?i)\b(\d{{1,2}})(?:st|nd|rd|th)?(?:\s+of)?[\s-]+({MONTH})\b\.?(?:[\s,-]+((?:1[89]|20)\d\d)\b)?"
    )
);
pattern!(
    MONTH_DAY,
    &format!(
        r"(?i)\b({MONTH})\b\.?\s+(?:the\s+)?(\d{{1,2}})(?:st|nd|rd|th)?\b(?:[\s,]+((?:1[89]|20)\d\d)\b)?"
    )
);
pattern!(
    MONTH_YEAR,
    &format!(r"(?i)\b({MONTH})\b\.?,?\s+((?:1[89]|20)\d\d)\b")
);
pattern!(
    NUMBERS,
    r"\b(\d{1,2})([/.])(\d{1,2})([/.])((?:1[89]|20)\d\d)\b"
);
// 21JAN27, as tickets and bookings write it
pattern!(
    TICKET,
    r"(?i)\b(\d{1,2})(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)(\d\d)\b"
);
pattern!(
    CLOCK,
    r"(?i)(?:\b|T)(?:(\d{1,2})(?:[:.](\d\d))?\s?([ap])\.?m\b\.?|([01]?\d|2[0-3]):([0-5]\d)(?::[0-5]\d)?\b)"
);
pattern!(
    NEAR,
    r"(?i)\b(?:(day after tomorrow)|(day before yesterday)|(tomorrow)|(yesterday|last night)|(today|tonight|this morning|this afternoon|this evening)|(last|next|this|on) (monday|tuesday|wednesday|thursday|friday|saturday|sunday))\b"
);

/// A date or a time read in a text.
#[derive(Debug, Clone, PartialEq)]
pub struct Date {
    /// `2024-06-12`; `--06-12` with no year said; `2024-06`; `15:30`.
    pub value: String,
    /// As it's written.
    pub label: String,
    pub confidence: f64,
    at: usize,
}

fn month_of(name: &str) -> Option<i64> {
    let m = name.get(..3)?.to_lowercase();
    [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|x| *x == m)
    .and_then(|i| i64::try_from(i + 1).ok())
}

fn number(c: &Captures<'_>, i: usize) -> Option<i64> {
    c.get(i)?.as_str().parse().ok()
}

/// The day, where a calendar has it (29 February with no year does).
fn day(y: Option<i64>, m: i64, d: i64) -> Option<String> {
    Day::of(y.unwrap_or(2000), m, d)?;
    Some(match y {
        Some(y) => format!("{y:04}-{m:02}-{d:02}"),
        None => format!("--{m:02}-{d:02}"),
    })
}

/// "may 12" may be a wish: the month is only read with a small letter where it can't be the verb or a name.
fn a_month(word: &str) -> bool {
    !matches!(word, "may" | "mar" | "march" | "dec" | "jan" | "sep")
}

fn clock(c: &Captures<'_>) -> Option<String> {
    if let (Some(h), Some(half)) = (number(c, 1), c.get(3)) {
        let m = number(c, 2).unwrap_or(0);
        if !(1..=12).contains(&h) || m > 59 {
            return None;
        }
        let pm = half.as_str().eq_ignore_ascii_case("p");
        return Some(format!("{:02}:{m:02}", h % 12 + if pm { 12 } else { 0 }));
    }
    Some(format!("{:02}:{:02}", number(c, 4)?, number(c, 5)?))
}

fn near(c: &Captures<'_>, from: Day) -> Option<Day> {
    let on = |i: usize| c.get(i).is_some();
    let ahead = if on(1) {
        2
    } else if on(2) {
        -2
    } else if on(3) {
        1
    } else if on(4) {
        -1
    } else if on(5) {
        0
    } else {
        let want = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
            .iter()
            .position(|d| {
                c.get(7)
                    .is_some_and(|m| m.as_str().to_lowercase().starts_with(d))
            })
            .and_then(|i| i64::try_from(i).ok())?;
        let to = (want - from.weekday()).rem_euclid(7);
        match c.get(6)?.as_str().to_lowercase().as_str() {
            "last" => to - 7,
            // (today's own name is a week from now)
            _ if to == 0 => 7,
            _ => to,
        }
    };
    Some(Day(from.0 + ahead))
}

/// The dates and times in a text, in its order. `from`: the day it was said, for "tomorrow" and the like.
pub fn dates(text: &str, from: Option<Day>) -> Vec<Date> {
    let mut out: Vec<Date> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut find = |p: &Pattern, read: &dyn Fn(&Captures<'_>) -> Option<(String, f64)>| {
        for c in p.iter().flat_map(|r| r.captures_iter(text)) {
            let Some(m) = c.get(0) else { continue };
            // (what one pattern read, another doesn't read again)
            if taken.iter().any(|(a, b)| m.start() < *b && *a < m.end()) {
                continue;
            }
            if let Some((value, confidence)) = read(&c) {
                // (the T between a date and its time, 2024-06-12T10:00, is neither's)
                let ours = |c: char| matches!(c, 'T' | 't' | ' ' | ',');
                let label = m.as_str().trim_end_matches(['T', ' ', ',']);
                let at = m.end() - m.as_str().trim_start_matches(ours).len();
                taken.push((at, m.start() + label.len()));
                out.push(Date {
                    value,
                    label: label.trim_start_matches(ours).to_string(),
                    confidence,
                    at,
                });
            }
        }
    };
    let year = |y: Option<i64>| if y.is_some() { 0.95 } else { 0.8 };
    find(&ISO, &|c| {
        Some((day(number(c, 1), number(c, 2)?, number(c, 3)?)?, 0.95))
    });
    find(&NUMBERS, &|c| {
        // 5/6/2024 is June in most of the world and May in America: read as day first, and less sure
        if c.get(2)?.as_str() != c.get(4)?.as_str() {
            return None;
        }
        let (a, b, y) = (number(c, 1)?, number(c, 3)?, number(c, 5));
        if b > 12 {
            return Some((day(y, a, b)?, 0.9));
        }
        Some((day(y, b, a)?, if a > 12 || a == b { 0.9 } else { 0.6 }))
    });
    find(&DAY_MONTH, &|c| {
        let y = number(c, 3);
        Some((
            day(y, month_of(c.get(2)?.as_str())?, number(c, 1)?)?,
            year(y),
        ))
    });
    find(&MONTH_DAY, &|c| {
        let (m, y) = (c.get(1)?.as_str(), number(c, 3));
        if y.is_none() && !a_month(m) {
            return None;
        }
        Some((day(y, month_of(m)?, number(c, 2)?)?, year(y)))
    });
    find(&MONTH_YEAR, &|c| {
        let m = c.get(1)?.as_str();
        a_month(m).then_some(())?;
        Some((format!("{:04}-{:02}", number(c, 2)?, month_of(m)?), 0.8))
    });
    find(&TICKET, &|c| {
        let y = number(c, 3).map(|y| 2000 + y);
        Some((day(y, month_of(c.get(2)?.as_str())?, number(c, 1)?)?, 0.9))
    });
    find(&CLOCK, &|c| {
        // (1:30 h in a recipe is how long, not when)
        let after = text.get(c.get(0)?.end()..)?;
        // (02:45.8 is how far a player has got)
        let mut next = after.chars();
        let part = next.next() == Some('.') && next.next().is_some_and(|x| x.is_ascii_digit());
        (!part).then_some(())?;
        let after = after.trim_start();
        let long = after
            .split(|x: char| !x.is_alphanumeric())
            .next()
            .is_some_and(|w| ["h", "hr", "hrs", "hours", "min", "mins", "minutes"].contains(&w));
        (!long).then_some(())?;
        Some((clock(c)?, 0.9))
    });
    if let Some(from) = from {
        find(&NEAR, &|c| Some((near(c, from)?.text(), 0.6)));
    }
    out.sort_by_key(|d| d.at);
    out
}

/// The words around a date, so the person can tell what it's about.
fn quote(text: &str, d: &Date) -> String {
    const AROUND: usize = 80;
    let edge = |i: usize| {
        (0..=i.min(text.len()))
            .rev()
            .find(|i| text.is_char_boundary(*i))
    };
    let end = (d.at + d.label.len() + AROUND).min(text.len());
    let a = edge(d.at.saturating_sub(AROUND)).unwrap_or(0);
    let b = edge(end).unwrap_or(text.len());
    // whole words only
    let a = if a == 0 {
        0
    } else {
        text[a..d.at].find(char::is_whitespace).map_or(a, |i| a + i)
    };
    let b = if b == text.len() {
        b
    } else {
        text[d.at..b]
            .rfind(char::is_whitespace)
            .map_or(b, |i| d.at + i)
            .max(d.at + d.label.len())
    };
    // (a heading above it, or the next paragraph, isn't what it was said in; an email's lines end in \r\n)
    let said = d.at + d.label.len();
    let empty = |s: &str, from: usize| {
        let gap = s[from + 1..].find(|c: char| !matches!(c, ' ' | '\t' | '\r'));
        gap.is_some_and(|g| s[from + 1 + g..].starts_with('\n'))
    };
    let lines = |s: &str| -> Vec<usize> {
        s.match_indices('\n')
            .map(|(i, _)| i)
            .filter(|i| empty(s, *i))
            .collect()
    };
    let a = lines(&text[a..d.at]).last().map_or(a, |i| a + i);
    let b = lines(&text[said..b]).first().map_or(b, |i| said + i);
    text[a..b].split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One date said over and over in a file is one find, at the first place.
fn keep(out: &mut Vec<Value>, d: &Date, text: &str, place: &Value) {
    if out.len() >= MOST || out.iter().any(|o| o["value"] == json!(d.value)) {
        return;
    }
    let mut item = json!({"label": d.label, "value": d.value, "topic": "dates", "confidence": d.confidence,
                          "quote": quote(text, d)});
    if let (Some(i), Some(p)) = (item.as_object_mut(), place.as_object()) {
        i.extend(p.clone());
    }
    out.push(item);
}

/// Every date and time a file says, as result items.
pub fn of_file(st: &Store, resource: i64, media: Option<i64>) -> fusion_config::Result<Vec<Value>> {
    let mut out = Vec::new();
    if let Some(m) = media {
        let id = [Py::Int(m.into())];
        let from = db::one(
            st,
            "SELECT date(dated, 'unixepoch', 'localtime') AS d FROM media WHERE id = ?",
            &id,
        )?
        .and_then(|r| Day::parse(&db::at(&r, "d").to_str()));
        for r in db::all(
            st,
            "SELECT t0, t1, speaker, text, translation FROM segments WHERE media_id = ? ORDER BY idx",
            &id,
        )? {
            let said = db::at(&r, "text").to_str();
            let place = json!({"t0": fusion_reads::py::number(db::at(&r, "t0")),
                               "t1": fusion_reads::py::number(db::at(&r, "t1")),
                               "speaker": db::at(&r, "speaker").str_value()});
            let mut found = dates(&said, from);
            let mut text = said;
            // (a line in another language is read in its translation)
            if found.is_empty()
                && let Some(t) = db::at(&r, "translation").str_value()
            {
                found = dates(t, from);
                text = t.to_string();
            }
            for d in &found {
                keep(&mut out, d, &text, &place);
            }
        }
    }
    for r in db::all(
        st,
        &format!(
            "SELECT page, t0, text FROM resource_text WHERE resource_id = ? AND kind IN ({}) \
             ORDER BY COALESCE(page, 0), COALESCE(t0, 0), id",
            fusion_resources::language::TEXT_KINDS
        ),
        &[Py::Int(resource.into())],
    )? {
        let text = db::at(&r, "text").to_str();
        let place = json!({"page": db::i(db::at(&r, "page")), "t0": fusion_reads::py::number(db::at(&r, "t0"))});
        for part in fusion_reads::text::pieces(&text, PIECE) {
            if out.len() >= MOST {
                return Ok(out);
            }
            for d in dates(part, None) {
                keep(&mut out, &d, part, &place);
            }
        }
    }
    Ok(out)
}

/// `text.dates`.
pub struct Dates {
    spec: StepSpec,
}

impl Dates {
    fn new() -> Dates {
        Dates {
            spec: StepSpec::new("text.dates", 1, Class::Cpu)
                .title("Dates and times said")
                .doc(
                    "Finds the dates and times a file says, with the words around them: in a recording's lines, or in \
                     the text of a document, an email, a web page or a picture (put it after the nodes that read the \
                     text). “Tomorrow” and “last Friday” are worked out from the day a recording was made. Rules on \
                     this computer read it, in English and in numbers: no model, nothing to download. Each date waits \
                     on Review until you confirm it.",
                )
                .group("understand/text")
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that write the text: this runs once they're done"),
                )
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("[{label, value: an ISO date or time, confidence, quote, t0, t1, page}]"),
                )
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Dates {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("text.dates runs only in the app").with_kind("host")
        })?;
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let (id, media) = (ctx.resource.id, ctx.resource.media_id);
        let items = blocking(&ctx, move || {
            of_file(&st, id, media).map_err(|e| StepError::transient(e.message))
        })
        .await?;
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "dates-said".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        (ctx.progress)(1.0);
        Ok(out.value("detections", Value::Array(items)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(t: &str) -> Vec<String> {
        // a Wednesday
        dates(t, Day::of(2024, 6, 12))
            .into_iter()
            .map(|d| d.value)
            .collect()
    }

    #[test]
    fn dates_as_people_write_them() {
        for (text, want) in [
            ("on 12 June 2024 at 3:30 pm", vec!["2024-06-12", "15:30"]),
            ("June 12th, 2024", vec!["2024-06-12"]),
            ("the 1st of March", vec!["--03-01"]),
            ("due 2024-02-29T10:00", vec!["2024-02-29", "10:00"]),
            ("2023-02-29", vec![]),
            ("25/12/2023 or 12/25/2023", vec!["2023-12-25", "2023-12-25"]),
            ("5/6/2024", vec!["2024-06-05"]),
            ("since September 2019", vec!["2019-09"]),
            ("Sept. 3", vec!["--09-03"]),
            ("12 am, 12 pm and 15:45", vec!["00:00", "12:00", "15:45"]),
            ("see you tomorrow", vec!["2024-06-13"]),
            (
                "last Friday, on Monday, next wednesday",
                vec!["2024-06-07", "2024-06-17", "2024-06-19"],
            ),
            ("the day before yesterday", vec!["2024-06-10"]),
            ("MEL 21JAN27 23:15 -> DOH", vec!["2027-01-21", "23:15"]),
            // none of these is a date
            ("prove 1:30 h, or 2:15 hours", vec![]),
            ("40mar27", vec![]),
            ("00:19.1 of 02:45.8", vec![]),
            ("you may 2 times", vec![]),
            ("version 1.2.3, 45.60, ratio 16:9", vec![]),
            ("they march 10 miles", vec![]),
        ] {
            assert_eq!(said(text), want, "{text}");
        }
        assert!(dates("see you tomorrow", None).is_empty());
    }

    #[test]
    fn the_words_around_a_date_are_whole() {
        let t = format!(
            "{} é the lease ends on 12 June 2024 and {}",
            "word ".repeat(40),
            "after ".repeat(40)
        );
        let d = dates(&t, None).remove(0);
        let q = quote(&t, &d);
        assert!(
            q.contains("the lease ends on 12 June 2024 and after"),
            "{q}"
        );
        assert!(q.starts_with("word") && q.ends_with("after"), "{q}");
        assert_eq!(
            quote("12 June 2024", &dates("12 June 2024", None)[0]),
            "12 June 2024"
        );
        // a greeting, a heading and the next paragraph are left out, in an email's lines too
        for gap in ["\n\n", "\r\n\r\n", "\n \n"] {
            let t = format!(
                "Dear Ada,{gap}The play is on 12 June 2024 at 6pm.\nCome early.{gap}Hill School"
            );
            assert_eq!(
                quote(&t, &dates(&t, None)[0]),
                "The play is on 12 June 2024 at 6pm. Come early."
            );
        }
    }

    #[test]
    fn the_same_date_is_one_find() {
        let (mut out, t) = (Vec::new(), "12 June 2024, again 2024-06-12");
        for d in dates(t, None) {
            keep(&mut out, &d, t, &json!({"page": 3}));
        }
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["page"], 3);
    }
}
