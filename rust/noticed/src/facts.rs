//! One file read by rules: what it says that could matter beside what another file says. English, for now; a
//! recording in another language is read in its English translation.
//!
//! A fact is its kind, what it says (JSON) and the words it rests on. The rules would rather miss one than make one up:
//! a trip needs a booking's words and a written date, an allergy a food Fusion knows, a bill its total.

use std::sync::LazyLock;

use fusion_catchup::when::{Day, count, due};
use fusion_papers::dates;
use regex::Regex;
use serde_json::{Value, json};

use crate::foods;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Recording,
    Email,
    Document,
    Picture,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Recording => "recording",
            Kind::Email => "email",
            Kind::Document => "document",
            Kind::Picture => "picture",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Line {
    pub t0: Option<f64>,
    pub page: Option<i64>,
    /// The speaker's label in a recording.
    pub label: Option<String>,
    /// The speaker's name, when they have one.
    pub by: Option<String>,
    pub text: String,
}

/// A file as the rules read it.
#[derive(Debug, Clone)]
pub struct Page {
    pub kind: Kind,
    /// Its name or an email's subject.
    pub title: String,
    /// The day it's from, for "next Saturday".
    pub day: Option<Day>,
    /// Who sent an email.
    pub from: Option<String>,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub kind: &'static str,
    pub data: Value,
    pub quote: String,
    pub label: Option<String>,
    pub t0: Option<f64>,
    pub page: Option<i64>,
}

impl Fact {
    fn at(kind: &'static str, l: &Line, quote: &str, data: Value) -> Fact {
        Fact {
            kind,
            data,
            quote: clip(quote),
            label: l.label.clone(),
            t0: l.t0,
            page: l.page,
        }
    }
}

type Pattern = LazyLock<Option<Regex>>;

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: Pattern = LazyLock::new(|| Regex::new($text).ok());
    };
}

fn is(p: &Pattern, t: &str) -> bool {
    p.as_ref().is_some_and(|r| r.is_match(t))
}

fn part<'a>(p: &Pattern, t: &'a str, n: usize) -> Option<&'a str> {
    p.as_ref()?.captures(t)?.get(n).map(|m| m.as_str())
}

// trips
pattern!(
    TRAVEL,
    r"(?i)\b(?:flights?|boarding|itinerary|e-?tickets?|train|ferry|cruise|hotel|airline|airport|outbound|inbound|passengers?)\b"
);
pattern!(
    BOOKED,
    r"(?i)\b(?:booking|booked|reservation|confirm(?:ed|ation)|e-?tickets?|itinerary|boarding pass)\b"
);
pattern!(
    OUT,
    r"(?i)\b(?:depart(?:s|ure|ing)?|outbound|outward|going out|leav(?:e|es|ing)|check-? ?in)\b"
);
pattern!(
    BACK,
    r"(?i)\b(?:return(?:s|ing)?|inbound|coming (?:back|home)|check-? ?out)\b"
);
pattern!(
    WHOLE_DAY,
    r"(?i)\b(?:\d{4}-\d{2}-\d{2}|\d{1,2}(?:st|nd|rd|th)? (?:of )?(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?,? \d{4}|(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.? \d{1,2}(?:st|nd|rd|th)?,? \d{4}|\d{1,2}/\d{1,2}/\d{4})\b"
);
pattern!(
    PLACE,
    r"\b(?:[Tt]o|TO|→) ([A-Z][\p{L}'’-]+(?: [A-Z][\p{L}'’-]+)?)"
);
pattern!(
    GOING,
    r"(?i)^\s*(?:passengers?|travell?ers?|guests?|who['’]?s (?:going|travelling)|names?)\b[^:]{0,20}:\s*(.*)$"
);
pattern!(
    PERSON,
    r"^(?:(?:Mr|Mrs|Ms|Miss|Dr|Master)\.? )?([A-Z][\p{L}'’-]+(?: [A-Z][\p{L}'’-]+){1,3})\b"
);
pattern!(
    MONTHS_LEFT,
    r"(?i)\bpassports?\b[^.]{0,120}?\b(?:valid|validity)\b[^.]{0,60}?\b(\d{1,2}|one|two|three|four|five|six) months?\b"
);
// gatherings
pattern!(
    GATHER,
    r"(?i)\b(party|birthday|dinner|lunch|barbecue|barbeque|bbq|picnic|wedding|potluck|sleepover|iftar|brunch|get-together)\b"
);
// what someone can't have
pattern!(
    ALLERGIC,
    r"(?i)\b([\p{L}'’-]+?)(?:['’]s|['’]m|['’]re| is| am| are)(?: \w+){0,2}? (?:allergic|intolerant) to ([^.;!?]+)"
);
pattern!(
    CANT_EAT,
    r"(?i)\b([\p{L}-]+) (?:can['’]?t|cannot|can not|mustn['’]t|must not|isn['’]t allowed to|doesn['’]t|don['’]t) (?:even )?(?:eat|have) ([^.;!?]+)"
);
pattern!(
    HAS_ALLERGY,
    r"(?i)\b([\p{L}-]+)(?:['’]s got| has(?: got)?|['’]ve got| have(?: got)?) an? (?:\w+ )?([\p{L}]+(?: [\p{L}]+)?) allergy\b"
);
pattern!(
    COELIAC,
    r"(?i)\b([\p{L}-]+)(?:['’]s| is|['’]m| am) (?:a )?(?:coeliac|celiac)\b"
);
pattern!(
    OVER_IT,
    r"(?i)\b(?:used to|grew out of|no longer|not allergic|isn['’]t allergic|any ?more)\b"
);
// recipes
pattern!(
    RECIPE,
    r"(?i)\b(?:ingredients|recipe|serves \d|you(?:['’]ll| will) need)\b"
);
pattern!(
    QUANTITY,
    r"(?i)^\W{0,4}(?:(?:\d+(?:[.,/]\d+)?|[½¼¾⅓⅔]|a|an|one|two|three|four|half an?)\s*(?:g|kg|ml|l|oz|lb|tbsp|tsp|cups?|tablespoons?|teaspoons?|handfuls?(?: of)?|pinch(?: of)?|tins?(?: of)?|large|medium|small|eggs?|cloves?|carrots?)\b)"
);
// money
pattern!(
    MONEY,
    r"(?i)(?:(£|\$|€|₹|\bRs\.? ?)\s?(\d[\d,]*(?:\.\d{1,2})?)|\b(\d[\d,]*(?:\.\d{1,2})?)\s?(pounds|dollars|euros|rupees|quid|bucks)\b)"
);
pattern!(
    BILL,
    r"(?i)\b(?:invoice|bill|amount due|payment due|statement of account)\b"
);
pattern!(QUOTE, r"(?i)\b(?:quote|quotation|estimate)\b");
pattern!(
    TOTAL,
    r"(?i)\b(?:total|amount due|balance due|to pay|please pay|now due)\b"
);
pattern!(
    PAY_BY,
    r"(?i)\b(?:due|pay(?:able|ment)?(?: \w+){0,3} by|by)\b"
);

#[cfg(test)]
pub(crate) fn compiled() -> bool {
    [
        &TRAVEL,
        &BOOKED,
        &OUT,
        &BACK,
        &WHOLE_DAY,
        &PLACE,
        &GOING,
        &PERSON,
        &MONTHS_LEFT,
        &GATHER,
        &ALLERGIC,
        &CANT_EAT,
        &HAS_ALLERGY,
        &COELIAC,
        &OVER_IT,
        &RECIPE,
        &QUANTITY,
        &MONEY,
        &BILL,
        &QUOTE,
        &TOTAL,
        &PAY_BY,
    ]
    .iter()
    .all(|p| p.is_some())
}

/// Words kept short enough to read beside others.
fn clip(t: &str) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= 220 {
        return t;
    }
    t.chars().take(219).collect::<String>() + "…"
}

/// The days written out in a line, each only when its year is there too.
fn days(line: &str) -> Vec<Day> {
    let Some(r) = WHOLE_DAY.as_ref() else {
        return Vec::new();
    };
    r.find_iter(line)
        .filter_map(|m| dates::parse(&m.as_str().replace(" of ", " ")))
        .filter_map(|(d, _)| Day::parse(&d))
        .collect()
}

/// The day a line names: written out, or as said ("next Saturday") from the day the file is from.
fn day(line: &str, from: Option<Day>) -> Option<Day> {
    days(line).first().copied().or_else(|| due(line, from?))
}

fn sentences(t: &str) -> Vec<&str> {
    fusion_catchup::cues::sentences(t)
}

/// Everything in a file worth keeping.
pub fn find(p: &Page) -> Vec<Fact> {
    let mut out = Vec::new();
    if p.kind != Kind::Recording {
        trip(p, &mut out);
        bill(p, &mut out);
        recipe(p, &mut out);
        gathering_written(p, &mut out);
    } else {
        gathering_said(p, &mut out);
    }
    prices(p, &mut out);
    avoid(p, &mut out);
    out
}

fn trip(p: &Page, out: &mut Vec<Fact>) {
    let whole: String = std::iter::once(p.title.as_str())
        .chain(p.lines.iter().map(|l| l.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    for l in &p.lines {
        if let Some(n) = part(&MONTHS_LEFT, &l.text, 1).and_then(count) {
            let s = sentences(&l.text)
                .into_iter()
                .find(|s| is(&MONTHS_LEFT, s))
                .unwrap_or(&l.text);
            out.push(Fact::at("rule", l, s, json!({"months": n})));
            break;
        }
    }
    if !is(&TRAVEL, &whole) || !is(&BOOKED, &whole) {
        return;
    }
    let first = |r: &Pattern| {
        p.lines
            .iter()
            .filter(|l| is(r, &l.text))
            .find_map(|l| Some((l, *days(&l.text).first()?)))
    };
    let Some((line, start)) = first(&OUT).or_else(|| {
        p.lines
            .iter()
            .find_map(|l| Some((l, *days(&l.text).first()?)))
    }) else {
        return;
    };
    let end = first(&BACK).map_or(start, |(_, d)| d);
    if end < start || end.0 - start.0 > 366 {
        return;
    }
    let place = part(&PLACE, &line.text, 1).or_else(|| part(&PLACE, &p.title, 1));
    let mut who: Vec<String> = Vec::new();
    for (k, l) in p.lines.iter().enumerate() {
        let Some(rest) = part(&GOING, &l.text, 1) else {
            continue;
        };
        let names = |t: &str| -> Vec<String> {
            t.split([',', ';', '&'])
                .flat_map(|x| x.split(" and "))
                .filter_map(|x| {
                    part(
                        &PERSON,
                        x.trim().trim_start_matches(['-', '•', '*', ' ']),
                        1,
                    )
                })
                .map(str::to_string)
                .collect()
        };
        who = names(rest);
        if rest.trim().is_empty() {
            who = p
                .lines
                .iter()
                .skip(k + 1)
                .take(12)
                .map(|l| names(&l.text))
                .take_while(|n| !n.is_empty())
                .flatten()
                .collect();
        }
        if !who.is_empty() {
            break;
        }
    }
    out.push(Fact::at(
        "trip",
        line,
        &line.text,
        json!({"from": start.text(), "to": end.text(), "place": place, "who": who}),
    ));
}

/// The lines of a gathering's file: who's coming and what there'll be are looked for in them.
fn near(lines: &[Line]) -> Value {
    Value::Array(
        lines
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .take(60)
            .map(|l| json!({"text": clip(&l.text), "t": l.t0, "page": l.page, "label": l.label}))
            .collect(),
    )
}

/// What a gathering is, so that "Theo's birthday" and "the party" are one.
fn topic(word: &str) -> &'static str {
    match word.to_lowercase().as_str() {
        "party" | "birthday" | "sleepover" | "get-together" => "party",
        "barbecue" | "barbeque" | "bbq" | "picnic" => "barbecue",
        "lunch" | "brunch" => "lunch",
        "wedding" => "wedding",
        "iftar" => "iftar",
        _ => "dinner",
    }
}

fn gathering_written(p: &Page, out: &mut Vec<Fact>) {
    if out.iter().any(|f| f.kind == "trip") {
        return;
    }
    let in_title = part(&GATHER, &p.title, 1);
    let hit = p.lines.iter().position(|l| is(&GATHER, &l.text));
    let (Some(word), Some(first)) = (
        in_title.or_else(|| hit.and_then(|k| part(&GATHER, &p.lines[k].text, 1))),
        p.lines.first(),
    ) else {
        return;
    };
    // a long letter that mentions a dinner isn't its plan
    if in_title.is_none() && (p.lines.len() > 40 || hit.is_none_or(|k| k > 6)) {
        return;
    }
    let l = hit.and_then(|k| p.lines.get(k)).unwrap_or(first);
    let on = day(&l.text, p.day)
        .or_else(|| day(&p.title, p.day))
        .or_else(|| p.lines.iter().find_map(|l| day(&l.text, p.day)));
    out.push(Fact::at(
        "gathering",
        l,
        &l.text,
        json!({"topic": topic(word), "day": on.map(Day::text), "near": near(&p.lines)}),
    ));
}

fn gathering_said(p: &Page, out: &mut Vec<Fact>) {
    let mut seen: Vec<(&str, Option<Day>)> = Vec::new();
    for (k, l) in p.lines.iter().enumerate() {
        for s in sentences(&l.text) {
            let Some(word) = part(&GATHER, s, 1) else {
                continue;
            };
            let what = topic(word);
            let on = p.day.and_then(|d| due(s, d));
            if seen.contains(&(what, on)) {
                continue;
            }
            seen.push((what, on));
            // what was said around a day; around no day, only the sentence itself is about it
            let around = if on.is_some() {
                near(&p.lines[k.saturating_sub(2)..(k + 7).min(p.lines.len())])
            } else {
                near(&[Line {
                    text: s.to_string(),
                    ..l.clone()
                }])
            };
            out.push(Fact::at(
                "gathering",
                l,
                s,
                json!({"topic": what, "day": on.map(Day::text), "near": around}),
            ));
        }
    }
}

/// Words that start a sentence or stand in for a name.
const NOT_NAMES: &str = " i he she they we it you who that this there and but so because if my our your his her their \
    the a an one everyone nobody someone anyone please thank thanks yes no oh well also then now just he's she's \
    they're one-thing kids children people some most many ";

fn pronoun(w: &str) -> bool {
    NOT_NAMES.contains(&format!(" {} ", w.to_lowercase()))
}

pattern!(NAME, r"\b([A-Z][\p{Ll}'’-]{1,20})\b");

/// Whom "he" or "she" is: the last name said before, in this line or the four before it.
fn meant(lines: &[Line], k: usize, before: &str) -> Option<String> {
    let last = |t: &str, start: bool| {
        NAME.as_ref()?
            .captures_iter(t)
            .filter_map(|c| c.get(1))
            // a capital that only starts a sentence says nothing
            .filter(|m| start || m.start() > 0)
            .map(|m| {
                m.as_str()
                    .trim_end_matches("'s")
                    .trim_end_matches("’s")
                    .to_string()
            })
            .filter(|n| !pronoun(n) && !DAYS.contains(&n.as_str()))
            .last()
    };
    last(before, true).or_else(|| {
        (1..=4)
            .filter_map(|d| k.checked_sub(d).and_then(|i| lines.get(i)))
            .find_map(|l| last(&l.text, false))
    })
}

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn avoid(p: &Page, out: &mut Vec<Fact>) {
    let mut seen: Vec<(String, &str)> = Vec::new();
    for (k, l) in p.lines.iter().enumerate() {
        for s in sentences(&l.text) {
            if s.ends_with('?') || is(&OVER_IT, s) {
                continue;
            }
            for (r, fixed) in [
                (&ALLERGIC, None),
                (&CANT_EAT, None),
                (&HAS_ALLERGY, None),
                (&COELIAC, Some("gluten")),
            ] {
                let Some(c) = r.as_ref().and_then(|r| r.captures(s)) else {
                    continue;
                };
                let (Some(whole), Some(subject)) = (c.get(0), c.get(1)) else {
                    continue;
                };
                let what = fixed.unwrap_or_else(|| c.get(2).map_or("", |m| m.as_str()));
                let w = subject
                    .as_str()
                    .trim_end_matches("'s")
                    .trim_end_matches("’s");
                let who = if ["i", "i've", "i’ve"].contains(&w.to_lowercase().as_str()) {
                    l.by.clone().or_else(|| p.from.clone())
                } else if pronoun(w) || !w.starts_with(char::is_uppercase) {
                    meant(&p.lines, k, &s[..whole.start()])
                } else {
                    Some(w.to_string())
                };
                let Some(who) = who else { continue };
                for f in foods::named(what) {
                    if !seen.iter().any(|(n, x)| *n == who && *x == f.name) {
                        seen.push((who.clone(), f.name));
                        out.push(Fact::at("avoid", l, s, json!({"who": who, "food": f.name})));
                    }
                }
            }
        }
    }
}

fn recipe(p: &Page, out: &mut Vec<Fact>) {
    let amounts: Vec<&Line> = p.lines.iter().filter(|l| is(&QUANTITY, &l.text)).collect();
    let said = is(&RECIPE, &p.title) || p.lines.iter().any(|l| is(&RECIPE, &l.text));
    if amounts.len() < if said { 2 } else { 4 } {
        return;
    }
    let named = |t: &str| {
        t.rsplit_once('.')
            .filter(|(_, e)| e.len() <= 4 && !e.contains(' '))
            .map_or(t, |(s, _)| s)
            .to_string()
    };
    let title = p
        .lines
        .iter()
        .take(2)
        .map(|l| l.text.trim())
        .find(|t| (2..=60).contains(&t.chars().count()) && !is(&QUANTITY, t) && !t.ends_with('.'))
        .map_or_else(|| named(&p.title), |t| t.trim_end_matches(':').to_string());
    let Some(first) = amounts.first() else { return };
    out.push(Fact::at(
        "recipe",
        first,
        &title,
        json!({"title": title, "file": named(&p.title),
               "lines": amounts.iter().map(|l| json!({"text": clip(&l.text), "page": l.page})).collect::<Vec<_>>()}),
    ));
}

/// The sums in a text: how much, and in what.
fn sums(t: &str) -> Vec<(f64, &'static str)> {
    let Some(r) = MONEY.as_ref() else {
        return Vec::new();
    };
    r.captures_iter(t)
        .filter_map(|c| {
            let n = c.get(2).or_else(|| c.get(3))?.as_str().replace(',', "");
            let cur = c
                .get(1)
                .or_else(|| c.get(4))?
                .as_str()
                .trim()
                .to_lowercase();
            let cur = match cur.trim_end_matches('.') {
                "£" | "pounds" | "quid" => "£",
                "$" | "dollars" | "bucks" => "$",
                "€" | "euros" => "€",
                _ => "Rs ",
            };
            Some((n.parse().ok()?, cur))
        })
        .collect()
}

/// Words a price or bill is about: a mail's or a talk's, without the ones every one has.
fn about(texts: &[&str]) -> Vec<String> {
    const USUAL: &str = " invoice bill total amount due pound dollar euro payment pay paid price cost quote date \
        number please thank hello dear regard kind work all like right okay yeah that's it's i'll we'll money bank \
        account vat tax street road london whole includ extra not would could really thing going need want ";
    let mut out: Vec<String> = Vec::new();
    for t in texts {
        for w in fusion_catchup::cues::meat(t) {
            if w.chars().count() > 3
                && !w.starts_with(|c: char| c.is_ascii_digit())
                && !USUAL.contains(&format!(" {w} "))
                && !out.contains(&w)
                && out.len() < 60
            {
                out.push(w);
            }
        }
    }
    out
}

fn bill(p: &Page, out: &mut Vec<Fact>) {
    let named = is(&BILL, &p.title);
    if !named && !p.lines.iter().take(12).any(|l| is(&BILL, &l.text)) {
        return;
    }
    let mut best: Option<(&Line, f64, &str)> = None;
    for (k, l) in p.lines.iter().enumerate() {
        if !is(&TOTAL, &l.text) {
            continue;
        }
        // the total beside its word, or on the line under it
        let found = sums(&l.text);
        let found = if found.is_empty() {
            p.lines.get(k + 1).map_or(Vec::new(), |n| sums(&n.text))
        } else {
            found
        };
        for (n, cur) in found {
            if best.is_none_or(|(_, b, _)| n > b) {
                best = Some((l, n, cur));
            }
        }
    }
    let Some((l, n, cur)) = best else { return };
    let by = p
        .lines
        .iter()
        .filter(|l| is(&PAY_BY, &l.text))
        .find_map(|l| days(&l.text).first().copied());
    let texts: Vec<&str> = std::iter::once(p.title.as_str())
        .chain(p.lines.iter().take(40).map(|l| l.text.as_str()))
        .collect();
    out.push(Fact::at(
        "bill",
        l,
        &l.text,
        json!({"amount": n, "currency": cur, "from": p.from, "by": by.map(Day::text), "about": about(&texts)}),
    ));
}

/// Sums said in a talk, or written in an estimate.
fn prices(p: &Page, out: &mut Vec<Fact>) {
    let written = p.kind != Kind::Recording;
    if written
        && (out.iter().any(|f| f.kind == "bill")
            || !(is(&QUOTE, &p.title) || p.lines.iter().take(12).any(|l| is(&QUOTE, &l.text))))
    {
        return;
    }
    for (k, l) in p.lines.iter().enumerate() {
        if written && !is(&TOTAL, &l.text) {
            continue;
        }
        for s in sentences(&l.text) {
            for (n, cur) in sums(s) {
                if n < 20.0 {
                    continue;
                }
                let a = k.saturating_sub(3);
                let b = (k + 4).min(p.lines.len());
                let texts: Vec<&str> = if written {
                    p.lines.iter().take(40).map(|l| l.text.as_str()).collect()
                } else {
                    p.lines[a..b].iter().map(|l| l.text.as_str()).collect()
                };
                out.push(Fact::at(
                    "price",
                    l,
                    s,
                    json!({"amount": n, "currency": cur, "from": p.from, "about": about(&texts)}),
                ));
            }
        }
    }
}
