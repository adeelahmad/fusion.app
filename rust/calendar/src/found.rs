//! A day a file says ("the school play is on 12 June at 6pm"), made into an event by rules: the sentence is its name,
//! the time and the place come from it, and its notes keep the words and a link to the file.

use chrono::{Datelike, NaiveDate, NaiveTime};
use serde_json::{Value, json};

use crate::words;

/// The longest name a sentence gives.
const NAME: usize = 60;

/// The day that's meant: `2027-06-12`, or for `--06-12`, where no year was said, the first one from `from` on.
pub fn day(said: &str, from: NaiveDate) -> Option<NaiveDate> {
    let Some(rest) = said.strip_prefix("--") else {
        return said.parse().ok();
    };
    let (m, d) = rest.split_once('-')?;
    let (m, d) = (m.parse().ok()?, d.parse().ok()?);
    // (29 February comes within eight years)
    (0..=8)
        .filter_map(|n| NaiveDate::from_ymd_opt(from.year() + n, m, d))
        .find(|x| *x >= from)
}

/// The sentence of `text` that says `label`: what's before it and after it.
fn sentence<'a>(text: &'a str, label: &str) -> Option<(&'a str, &'a str)> {
    if label.is_empty() {
        return None;
    }
    let (before, after) = text.split_once(label)?;
    // (a full stop after one letter or "Dr" isn't the end of a sentence)
    let ends = |s: &str, i: usize| {
        let c = s[i..].chars().next();
        let last = s[..i].rsplit(char::is_whitespace).next().unwrap_or("");
        let short = c == Some('.')
            && (last.chars().count() < 2
                || matches!(last, "Dr" | "Mr" | "Mrs" | "Ms" | "St" | "No"));
        let open = s[i..].chars().nth(1).is_none_or(char::is_whitespace);
        matches!(c, Some('.' | '!' | '?' | ';' | '•' | '|')) && open && !short
    };
    let a = before
        .char_indices()
        .rev()
        .find(|(i, _)| ends(before, *i))
        .map_or(0, |(i, c)| i + c.len_utf8());
    // ("on 12 Jan. at 9" goes on)
    let b = after
        .char_indices()
        .find(|(i, c)| {
            let next = after[*i..].chars().skip(1).find(|c| !c.is_whitespace());
            match *i {
                0 => matches!(c, '.' | '!' | '?' | ';') && next.is_none_or(char::is_uppercase),
                i => ends(after, i),
            }
        })
        .map_or(after.len(), |(i, _)| i);
    Some((&before[a..], &after[..b]))
}

/// Words that say nothing at the end, or at the start, of a name.
const LAST: [&str; 27] = [
    "is", "are", "was", "be", "will", "it", "its", "it's", "on", "at", "by", "from", "for", "to",
    "in", "of", "the", "a", "and", "or", "before", "until", "due", "starts", "starting", "this",
    "held",
];
const FIRST: [&str; 17] = [
    "and", "so", "but", "then", "ok", "okay", "yes", "yeah", "well", "um", "uh", "that", "is",
    "on", "at", "by", "of",
];

fn name(said: &str) -> String {
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let mut w: Vec<&str> = said.split_whitespace().collect();
    while w
        .last()
        .is_some_and(|x| bare(x).is_empty() || LAST.contains(&bare(x).as_str()))
    {
        w.pop();
    }
    let skip = w
        .iter()
        .take_while(|x| bare(x).is_empty() || FIRST.contains(&bare(x).as_str()))
        .count();
    let all = w[skip..].join(" ");
    let all = all.trim_matches([',', ':', ';', '-', '–', '.', '"', '“', '”', ' ']);
    let mut cs = all.chars();
    cs.next()
        .map(|c| c.to_uppercase().chain(cs).collect())
        .unwrap_or_default()
}

/// The words of it that fit, whole.
fn cut(s: &str) -> String {
    let mut out = String::new();
    for w in s.split_whitespace() {
        if out.chars().count() + w.chars().count() >= NAME {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    format!("{}…", out.trim_end_matches([',', ';', ':']))
}

/// The event, as `POST /api/calendar/events` takes it. `label` is the date as it was said, `text` the words around it,
/// `file` what the file is called and `path` its page. A sentence too long for a name gives way to the file's own, except
/// in what was `heard`, whose files are seldom named for what they say.
pub fn event(on: NaiveDate, label: &str, text: &str, file: &str, path: &str, heard: bool) -> Value {
    let (before, after) = sentence(text, label).unwrap_or(("", ""));
    // (read as a line that was typed, with the date plainly written)
    let line = format!("{before} {on} {after}");
    let read = words::event(&line, on.and_time(NaiveTime::MIN), Some(on));
    let part = |k: &str| read[k].as_str().unwrap_or("").to_string();
    let (start, end) = (part("start"), part("end"));
    let same = start.starts_with(&on.to_string());
    let clock = start.get(10..).unwrap_or("").to_string();
    let (start, end) = match (same, clock.is_empty()) {
        (true, _) => (start, end),
        // (another day was read out of the words around it: only the time counts)
        (false, true) => (on.to_string(), on.to_string()),
        (false, false) => (format!("{on}{clock}"), String::new()),
    };
    let said = name(&part("title"));
    let long = said.chars().count() > NAME;
    let file = file.trim();
    let title = if said.chars().filter(|c| c.is_alphabetic()).count() < 3 || (long && !heard) {
        if file.is_empty() {
            said
        } else {
            file.to_string()
        }
    } else if long {
        cut(&said)
    } else {
        said
    };
    let link = file.replace(['[', ']'], " ");
    let link = if link.trim().is_empty() {
        "The file"
    } else {
        link.trim()
    };
    let mut form = json!({"title": if title.is_empty() { "Something on this day" } else { &title }, "start": start,
        "place": part("place"), "notes": format!("“{}”\n\n[@{link}]({path})", text.trim())});
    if !end.is_empty() {
        form["end"] = json!(end);
    }
    form
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(label: &str, text: &str, heard: bool) -> String {
        let on = NaiveDate::from_ymd_opt(2027, 6, 12).unwrap();
        let e = event(on, label, text, "Letter from school", "/resource/x3", heard);
        let get = |k: &str| e[k].as_str().unwrap_or("").to_string();
        [get("title"), get("start"), get("end"), get("place")].join(" | ")
    }

    #[test]
    fn a_sentence_is_an_event() {
        for (label, text, is) in [
            (
                "12 June 2027",
                "Dear all. The school play is on 12 June 2027 at 6pm at the Town Hall. Tickets are free.",
                "The school play | 2027-06-12T18:00 | 2027-06-12T19:00 | the Town Hall",
            ),
            (
                "12th of June",
                "yeah so the dentist is on Saturday 12th of June at 9:30",
                "The dentist | 2027-06-12T09:30 | 2027-06-12T10:30 | ",
            ),
            (
                "tomorrow",
                "Let's meet tomorrow at 3pm",
                "Let's meet | 2027-06-12T15:00 | 2027-06-12T16:00 | ",
            ),
            (
                "12 June",
                "The camp runs from 12 June to 14 June",
                "The camp runs | 2027-06-12 | 2027-06-14 | ",
            ),
            (
                "12/06/2027",
                "Due: 12/06/2027",
                "Letter from school | 2027-06-12 | 2027-06-12 | ",
            ),
            (
                "12 June",
                "See Dr. Lee on 12 June. Bring the form by 1 May.",
                "See Dr. Lee | 2027-06-12 | 2027-06-12 | ",
            ),
            (
                "12 Jun",
                "Choir practice on 12 Jun. at 7pm",
                "Choir practice | 2027-06-12T19:00 | 2027-06-12T20:00 | ",
            ),
            (
                "12 June",
                "We have been told that everybody who has paid the whole amount before then will be let in on 12 June",
                "Letter from school | 2027-06-12 | 2027-06-12 | ",
            ),
        ] {
            assert_eq!(said(label, text, false), is, "{text}");
        }
        let long = said(
            "12 June",
            "I told them the people who are bringing the chairs and all the tables are coming on 12 June",
            true,
        );
        assert!(
            long.starts_with("I told them the people who are bringing the chairs and all…"),
            "{long}"
        );
        // (a date the words don't have, and words that would break a link)
        let on = NaiveDate::from_ymd_opt(2027, 6, 12).unwrap();
        let e = event(on, "x", "", "", "/file/2", true);
        assert_eq!(e["title"], "Something on this day");
        let e = event(on, "12 June", "Tea on 12 June", "a [b] c", "/file/2", true);
        assert_eq!(e["notes"], "“Tea on 12 June”\n\n[@a  b  c](/file/2)");
    }

    #[test]
    fn a_day_without_a_year_is_the_next_one() {
        let from = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let is = |s: &str| day(s, from).map(|d| d.to_string());
        assert_eq!(is("--06-12").as_deref(), Some("2027-06-12"));
        assert_eq!(is("--07-01").as_deref(), Some("2026-07-01"));
        assert_eq!(is("--02-29").as_deref(), Some("2028-02-29"));
        assert_eq!(is("2020-01-02").as_deref(), Some("2020-01-02"));
        assert_eq!(is("15:30"), None);
        assert_eq!(is("2027-06"), None);
    }
}
