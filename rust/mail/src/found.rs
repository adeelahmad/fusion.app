//! Each question of an email answered by itself (ADR-221): the files that fit it best, what a small model said over one
//! of them checked against that very file, and the letter put together from the answers that held.
//!
//! A small model given an email's four questions and six files at once answers some, drops others and mixes this year's
//! papers with last year's. Given one question and one file, it says what the file says, or that it doesn't.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use pycompat::Py;
use regex::Regex;

use crate::answer::Asked;
use crate::asks::Question;

/// The most files tried for one question.
pub const TRIES: usize = 3;
/// What the model says when a file doesn't hold the answer.
pub const NONE: &str = "NOT FOUND";
/// How much a file that answers the email's other questions counts for this one.
const NEAR: f64 = 0.35;
/// Files whose fit differs by less than this are as good as each other: then the newer is right.
const SAME: f64 = 0.85;
/// A word in this many files says nothing about any of them.
const COMMON: i64 = 2000;

macro_rules! re {
    ($name:ident, $p:expr) => {
        static $name: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new($p).ok());
    };
}

re!(NUMBER, r"\d+(?:[.,:/-]\d+)*");
re!(NAME, r"\p{Lu}[\p{L}\p{N}_'-]+");
re!(
    NOT_SAID,
    r"(?i)not found|\b(?:doesn't|does not|don't|do not|isn't|is not|aren't|are not|not) (?:say|mention|mentioned|specif\w*|provided?|given|stated|known)\b|\bno (?:mention|information)\b"
);
re!(
    WHAT_IS,
    r"(?i)^(?:what|who|which)(?:['’]s| is| are| was| were) (.+?)\??$"
);
// the questions a number, or a time or a day, answers
re!(
    HOW_MUCH,
    r"(?i)\bhow (?:much|many|long|often|far|old|big)\b|\bwhat (?:time|date)\b"
);
re!(WHEN, r"(?i)^when\b|\b(?:what|which) (?:day|date)\b");
re!(DAY_ASKED, r"(?i)\bday\b");
re!(
    DAY,
    r"(?i)\b(?:(?:mon|tues|wednes|thurs|fri|satur|sun)days?|today|tomorrow|(?:jan|febr)uary|march|april|may|june|july|august|(?:septem|octo|novem|decem)ber|every (?:day|week|month)|week(?:day|end)s?|\d+[/.-]\d+)\b"
);
re!(
    COUNTED,
    r"(?i)\d|\b(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|half|quarter|fifteen|twenty|thirty|forty|fifty|sixty|hundred|thousand|once|twice|every|each|daily|weekly|monthly|yearly|morning|evening|night|noon|midnight|free|nothing|none|always|never)\b"
);
re!(
    THING,
    r"(?i)^(?:which|what) (\S+(?: \S+)??) (?:you|we|i|the|he|she|they|it|do|does|did|is|are|was|were|has|have|had|can|should|will)\b"
);
re!(
    COUNT_IT,
    r"(?i)^how (?:many|much|long|far|old|big)\b.* (?:is|does|will|did) (?:it|the \S+)\b[^?]*\??$"
);
re!(YOU, r"(?i)\byou(?:r|rs|rself)?\b");
re!(WE, r"(?i)\bwe\b");
re!(YEAR, r"\b(?:19|20)\d\d\b");

/// Words of a question that say nothing about where its answer is.
const LITTLE: &[&str] = &[
    "about", "again", "ago", "all", "also", "and", "any", "are", "been", "but", "can", "could",
    "did", "does", "doing", "done", "for", "from", "get", "got", "had", "has", "have", "hello",
    "her", "here", "him", "his", "how", "its", "know", "last", "long", "many", "may", "might",
    "more", "most", "much", "must", "need", "needs", "new", "next", "not", "now", "off", "one",
    "our", "out", "please", "shall", "she", "should", "some", "tell", "than", "thank", "thanks",
    "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "two",
    "use", "very", "was", "were", "what", "when", "where", "which", "who", "whom", "whose", "why",
    "will", "with", "would", "you", "your",
];

/// A passage as it's handed to the model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passage {
    pub title: String,
    pub text: String,
    /// It's somebody else's page from the web: a file or an email of the person's own is likelier to say it.
    pub web: bool,
}

/// The beginning of a word, the same for "service", "serviced" and "services".
fn stem(w: &str) -> String {
    let long = |rest: &str| rest.chars().count() >= 3;
    let mut s = w;
    for end in ["ings", "ing", "ies", "ied", "ed", "es", "s", "e", "y"] {
        if let Some(rest) = w.strip_suffix(end)
            && long(rest)
        {
            s = rest;
            break;
        }
    }
    let mut back = s.chars().rev();
    match (back.next(), back.next()) {
        (Some(a), Some(b)) if a == b && s.chars().count() > 3 && !a.is_ascii_digit() => {
            s[..s.len() - a.len_utf8()].to_string()
        }
        _ => s.to_string(),
    }
}

/// The words of a text that count, by their beginnings, each with the word it was.
fn words(t: &str) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    t.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            (w.chars().count() > 2 || w.chars().any(|c| c.is_ascii_digit() || !c.is_ascii()))
                && !LITTLE.contains(w)
        })
        .map(|w| (stem(w), w.to_string()))
        .filter(|(s, _)| seen.insert(s.clone()))
        .collect()
}

fn stems(t: &str) -> HashSet<String> {
    words(t).into_iter().map(|w| w.0).collect()
}

/// A text without what it only asks: an email that asks the same thing doesn't answer it.
fn told(t: &str) -> String {
    t.split_inclusive(['.', '!', '?', '؟', '？', '\n'])
        .filter(|s| !s.trim_end().ends_with(['?', '؟', '？']))
        .collect()
}

/// How much each word of the questions tells files apart: a rare one much, one that's everywhere nothing.
pub fn weights(st: &Store, questions: &[Question], subject: &str) -> Result<HashMap<String, f64>> {
    let mut out = HashMap::new();
    let all = questions
        .iter()
        .flat_map(|q| words(&q.text))
        .chain(words(subject));
    for (s, w) in all {
        if out.contains_key(&s) {
            continue;
        }
        let mut n = 0;
        for table in ["mail_words", "resource_fts"] {
            let there = db::one(
                st,
                "SELECT 1 AS n FROM sqlite_master WHERE name = ?",
                &[Py::Str(table.into())],
            )?;
            if there.is_none() {
                continue;
            }
            let row = db::one(
                st,
                &format!(
                    "SELECT count(*) AS n FROM (SELECT 1 FROM {table} WHERE {table} MATCH ? LIMIT {COMMON})"
                ),
                &[Py::Str(format!("\"{w}\""))],
            )?;
            n += row.and_then(|r| db::i(db::at(&r, "n"))).unwrap_or(0);
        }
        out.insert(s, (1.0 + COMMON as f64 / (1.0 + n as f64)).ln());
    }
    Ok(out)
}

/// The passages that fit each question, best first (by their places in `passages`).
pub fn picked(
    questions: &[Question],
    subject: &str,
    passages: &[Passage],
    weights: &HashMap<String, f64>,
) -> Vec<Vec<usize>> {
    let weigh = |s: &String| weights.get(s).copied().unwrap_or(1.0);
    let about = stems(subject);
    let read: Vec<(HashSet<String>, f64)> = passages
        .iter()
        .map(|p| {
            let body = told(&p.text);
            // (hardly a word in it: nothing to answer with)
            let thin = if words(&body).len() < 4 {
                0.4
            } else if p.web {
                0.5
            } else {
                1.0
            };
            (stems(&format!("{} {body}", p.title)), thin)
        })
        .collect();
    let fit: Vec<Vec<f64>> = questions
        .iter()
        .map(|q| {
            let asked = stems(&q.text);
            read.iter()
                .map(|(said, thin)| {
                    let own: f64 = asked.intersection(said).map(weigh).sum();
                    let also: f64 = about
                        .iter()
                        .filter(|s| !asked.contains(*s) && said.contains(*s))
                        .map(weigh)
                        .sum();
                    (own + also / 2.0) * thin
                })
                .collect()
        })
        .collect();
    let year = |i: usize| {
        let p = &passages[i];
        YEAR.as_ref()
            .and_then(|r| r.find_iter(&p.text).map(|m| m.as_str().to_string()).max())
            .unwrap_or_default()
    };
    (0..questions.len())
        .map(|q| {
            let others = (questions.len() - 1).max(1) as f64;
            let score: Vec<f64> = (0..passages.len())
                .map(|p| {
                    let near: f64 = (0..questions.len())
                        .filter(|o| *o != q)
                        .map(|o| fit[o][p])
                        .sum();
                    fit[q][p] + NEAR * near / others
                })
                .collect();
            let mut order: Vec<usize> = (0..passages.len()).filter(|p| score[*p] > 0.0).collect();
            order.sort_by(|a, b| {
                score[*b]
                    .partial_cmp(&score[*a])
                    .unwrap_or(Ordering::Equal)
                    .then(a.cmp(b))
            });
            // two papers of one kind: the later year's before the earlier's
            for i in 1..order.len() {
                let (a, b) = (order[i - 1], order[i]);
                let (ya, yb) = (year(a), year(b));
                if score[b] >= SAME * score[a] && !ya.is_empty() && yb > ya {
                    order.swap(i - 1, i);
                }
            }
            order
        })
        .collect()
}

fn first_name(n: &str) -> &str {
    n.split_whitespace().next().unwrap_or_default()
}

/// What the model is told, for one question over one file. `closer`: a file that answered the email's other questions is
/// read again for one it seemed not to answer, as it may say it in other words.
pub fn how(a: &Asked, closer: bool) -> String {
    let me = match first_name(&a.me) {
        "" => "the person",
        n => n,
    };
    let other = if closer {
        " The file may say it in other words (a tablet is a medicine, a length is how long)."
    } else {
        ""
    };
    let nothing = if closer {
        "says nothing about it"
    } else {
        "doesn't say it"
    };
    let language = if a.body.is_ascii() || crate::asks::english(&a.body) {
        ""
    } else {
        " Write in the language of the question."
    };
    format!(
        "Somebody asks {me} a question. Answer it for {me} in one short sentence, using only what their file below says.{other} \
         Say the exact date, time, amount, name or number from the file.{language} If the file {nothing}, answer only: {NONE}"
    )
}

/// The file and the question, as the model reads them.
pub fn material(a: &Asked, q: &Question, p: &Passage) -> String {
    format!(
        "FILE: {}\n{}\n\nQuestion, about {}: {}",
        p.title,
        p.text.trim(),
        a.subject,
        q.text
    )
}

/// A text as it's compared: small letters, straight quotes, "14th" as "14".
fn even(t: &str) -> String {
    re!(ORDINAL, r"(\d)(?:st|nd|rd|th)\b");
    let t = t.to_lowercase().replace('’', "'");
    ORDINAL
        .as_ref()
        .map_or_else(|| t.clone(), |r| r.replace_all(&t, "$1").into())
}

/// Whether a text has this number, whole: "140" isn't in "1,140", but "95" is in "95.00".
fn has_number(t: &str, n: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let joins = |c: char| matches!(c, '.' | ',' | ':' | '/');
    t.match_indices(n).any(|(i, _)| {
        let mut before = t[..i].chars().rev();
        let mut after = t[i + n.len()..].chars();
        let begins = match before.next() {
            Some(c) if joins(c) => !digit(before.next()),
            c => !digit(c),
        };
        let ends = match after.next() {
            Some(',' | ':') => !digit(after.next()),
            c => !digit(c),
        };
        begins && ends
    })
}

/// What the model said, when the file says it: every number and name in it stands in the file (or in the question), and
/// most of its other words do too. None when it found nothing, or made it up.
pub fn held(a: &Asked, q: &Question, p: &Passage, said: &str) -> Option<String> {
    let said = shorter(said);
    if said.is_empty() || NOT_SAID.as_ref()?.is_match(&said.replace('’', "'")) {
        return None;
    }
    let (file, asked) = (even(&format!("{}\n{}", p.title, p.text)), even(&q.text));
    let mut fact = false;
    for m in NUMBER.as_ref()?.find_iter(&even(&said)) {
        if !has_number(&file, m.as_str()) {
            return None;
        }
        fact = true;
    }
    let me = even(&a.me);
    for m in NAME.as_ref()?.find_iter(&said) {
        let before = said[..m.start()].trim_end();
        // (a sentence's first word has a capital whatever it is)
        let first = before.is_empty() || before.ends_with(['.', '!', '?']);
        let w = even(m.as_str());
        let w = w.trim_end_matches("'s");
        if first || asked.contains(w) || me.contains(w) || w.starts_with("i'") {
            continue;
        }
        if !file.contains(w) {
            return None;
        }
        fact = true;
    }
    // (a "no" that no "no" of the file's stands behind is a guess)
    if !fits(&q.text, &said) || (denies(&said) && !denies(&file)) {
        return None;
    }
    if !fact {
        let known = stems(&q.text);
        let new: Vec<String> = words(&said)
            .into_iter()
            .map(|w| w.0)
            .filter(|w| !known.contains(w))
            .collect();
        let there = stems(&file);
        if new.iter().filter(|w| there.contains(*w)).count() * 2 < new.len() {
            return None;
        }
    }
    Some(said)
}

/// Whether an answer is of the kind the question asks for: "When is bin day?" isn't answered by a shop's opening hours.
fn fits(ask: &str, said: &str) -> bool {
    let is = |r: &LazyLock<Option<Regex>>, t: &str| r.as_ref().is_some_and(|r| r.is_match(t));
    if is(&WHEN, ask) {
        let day = is(&DAY, said);
        return day || (!is(&DAY_ASKED, ask) && is(&COUNTED, said));
    }
    !is(&HOW_MUCH, ask) || is(&COUNTED, said)
}

/// An answer's first two sentences, on one line, without a cut one at its end.
fn shorter(said: &str) -> String {
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut ends = said.char_indices().filter_map(|(i, c)| {
        let next = i + c.len_utf8();
        let title = ["Mr", "Mrs", "Ms", "Dr", "St"]
            .iter()
            .any(|t| said[..i].ends_with(t));
        (matches!(c, '.' | '!' | '?')
            && !title
            && said[next..].chars().next().is_none_or(char::is_whitespace))
        .then_some(next)
    });
    let one = ends.next();
    match ends.next().or(one) {
        Some(end) => said[..end].to_string(),
        None => said,
    }
}

/// An answer as a sentence of the letter: "MX-40977" to "What's the policy number?" is "The policy number is MX-40977."
fn sentence(q: &Question, said: &str) -> String {
    let said = ours(q, said.trim());
    let bare = said.trim_end_matches('.');
    let verb = bare.split_whitespace().any(|w| {
        let w = w.to_lowercase();
        crate::asks::IS_IT.split('|').any(|x| x == w)
    });
    // ("The projector needs a mini-HDMI cable" is whole already: it says what was asked)
    let asked = stems(&q.text);
    let counted = COUNT_IT.as_ref().is_some_and(|r| r.is_match(&q.text));
    let whole = !counted && words(bare).iter().any(|w| asked.contains(&w.0));
    let bare = if verb || whole || bare.split_whitespace().count() > 6 {
        None
    } else {
        Some(bare)
    };
    let part = |r: &LazyLock<Option<Regex>>| {
        r.as_ref()
            .and_then(|r| r.captures(&q.text))
            .and_then(|c| c.get(1))
            .map(|m| turned(m.as_str()))
    };
    let s = match bare {
        Some(b) => {
            if counted {
                format!("It's {b}")
            } else if let Some(t) = part(&WHAT_IS) {
                let t = t.trim_end_matches(" called");
                format!("{} is {b}", crate::asks::capital(t))
            } else if let Some(t) = part(&THING).filter(|t| !helps(t)) {
                format!("The {t} is {b}")
            } else {
                crate::asks::capital(b)
            }
        }
        None => crate::asks::capital(&said),
    };
    if s.ends_with(['.', '!', '?', '"', '”']) {
        s
    } else {
        format!("{s}.")
    }
}

/// Whether words begin with a helping verb ("do they need"): not a thing's name.
fn helps(t: &str) -> bool {
    let first = t.split(' ').next().unwrap_or_default().to_lowercase();
    crate::asks::IS_IT.split('|').any(|x| x == first)
}

/// Whether an answer only says no. A file read again for what it seemed not to say doesn't say no either.
pub fn denies(said: &str) -> bool {
    re!(NO, r"(?i)\b(?:no|not|none|never|nothing|cannot)\b|n['’]t\b");
    NO.as_ref().is_some_and(|r| r.is_match(said))
}

/// An answer told to the person ("You will need 40 minutes") as they say it to the other ("I will need 40 minutes").
fn ours(q: &Question, said: &str) -> String {
    let is = |r: &LazyLock<Option<Regex>>, t: &str| r.as_ref().is_some_and(|r| r.is_match(t));
    let me = if is(&YOU, &q.text) {
        "I"
    } else if is(&WE, &q.text) && q.text.to_lowercase().starts_with("did we ") {
        "we"
    } else {
        return said.to_string();
    };
    let mut out: Vec<String> = Vec::new();
    for w in said.split(' ') {
        let bare = w.trim_end_matches([',', '.', '!']);
        let rest = &w[bare.len()..];
        let new = match bare.to_lowercase().as_str() {
            "you" => me,
            "you're" | "you’re" if me == "I" => "I'm",
            "you've" | "you’ve" if me == "I" => "I've",
            "your" if me == "I" => "my",
            "your" => "our",
            "are" if me == "I" && out.last().is_some_and(|l| l == "I") => "am",
            _ => bare,
        };
        out.push(format!("{new}{rest}"));
    }
    out.join(" ")
}

/// "your talk" as the one who answers says it: "my talk".
fn turned(t: &str) -> String {
    t.split_whitespace()
        .map(|w| match w.to_lowercase().as_str() {
            "your" => "my",
            "yours" => "mine",
            "my" => "your",
            "you" => "I",
            _ => w,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What came of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The answer, and the number of the passage that says it (from 1).
    Said(String, usize),
    /// No file says it.
    Nothing,
    /// Only the person can say.
    Theirs,
}

/// Whether it's an office's address and not a person's: `Swim School <hello@…>` has no first name to greet.
fn office(from: &str) -> bool {
    const OFFICES: [&str; 28] = [
        "accounts",
        "admin",
        "billing",
        "bills",
        "booking",
        "bookings",
        "claims",
        "contact",
        "customer",
        "desk",
        "enquiries",
        "grants",
        "hello",
        "help",
        "info",
        "mail",
        "members",
        "news",
        "office",
        "orders",
        "post",
        "reception",
        "registry",
        "renewals",
        "rent",
        "service",
        "support",
        "team",
    ];
    from.rsplit_once('<')
        .map_or(from, |(_, a)| a)
        .split_once('@')
        .is_some_and(|(who, _)| {
            who.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| OFFICES.contains(&w))
        })
}

/// The greeting, on its own line.
pub fn hello(a: &Asked) -> String {
    match first_name(&a.from) {
        n if n.is_empty() || n.contains('@') || office(&a.from) => "Hello,\n\n".to_string(),
        n => format!("Hi {n},\n\n"),
    }
}

re!(
    ORDER,
    r"(?i)^(?:please )?(?:tell|ask|say|let|thank|explain|offer|remind|apologi[sz]e|answer|reply|write|decline|accept|agree|invite|suggest|mention|give|send|confirm)\b(?:\s+(?:her|him|them|to|that|know))*\s*"
);

re!(
    ASKS_FOR,
    r"(?i)^(?:what|which|when|where|who|whose|why|how|if|whether|about)\b"
);

/// Whether the person says what the answer should do ("tell her the plumber can come") instead of what it should say.
pub fn orders(say: &str) -> bool {
    ORDER.as_ref().is_some_and(|r| r.is_match(say.trim()))
}

/// What the model is told to turn "tell her the plumber can come" into "The plumber can come".
pub fn how_said(a: &Asked) -> String {
    let me = match first_name(&a.me) {
        "" => "the person",
        n => n,
    };
    let them = match first_name(&a.from) {
        "" => "somebody",
        n => n,
    };
    format!(
        "{me} says what to write to {them}. Write it as {me} would say it to {them}, in one short sentence. Add nothing: \
         no greeting, no facts of your own. An example. \"tell him I'm late and thank him for the book\" becomes: \
         \"I'm late, and thank you for the book.\""
    )
}

/// What the person said as it stands in the letter: `said` is a model's sentence for it, kept when it adds nothing.
pub fn said_back(say: &str, said: Option<&str>) -> String {
    let stop = |t: &str| {
        let t = crate::asks::capital(t.trim());
        if t.is_empty() || t.ends_with(['.', '!', '?', '؟', '？', '।', '。']) {
            t
        } else {
            format!("{t}.")
        }
    };
    let own = || {
        let rest = ORDER
            .as_ref()
            .map_or_else(|| say.trim().into(), |r| r.replace(say.trim(), ""));
        // ("tell her what boiler it is": there's nothing to say yet)
        if ASKS_FOR.as_ref().is_some_and(|r| r.is_match(&rest)) {
            format!("[to confirm: {}]", say.trim().replace(['[', ']'], ""))
        } else {
            stop(&rest)
        }
    };
    let Some(said) = said else {
        return stop(say);
    };
    let said = shorter(said.trim().trim_matches('"'));
    let (from, to) = (even(say), even(&said));
    let there = stems(say);
    let new = words(&said);
    let kept = new.iter().filter(|w| there.contains(&w.0)).count();
    let numbers = NUMBER.as_ref().is_some_and(|r| {
        r.find_iter(&to).all(|m| has_number(&from, m.as_str()))
            && r.find_iter(&from).all(|m| has_number(&to, m.as_str()))
    });
    if said.is_empty() || !numbers || kept * 3 < new.len() * 2 {
        own()
    } else {
        stop(&said)
    }
}

/// Whether what the person wants said already answers a question: it speaks of the same thing. Told what to do, it
/// doesn't: "tell her what the boiler is" still has the boiler to find.
pub fn answers(say: &str, q: &Question, theirs: usize) -> bool {
    if q.theirs && theirs == 1 {
        return !say.is_empty();
    }
    let said = stems(say);
    (q.theirs || !orders(say)) && stems(&q.text).iter().any(|w| said.contains(w))
}

/// How one question's answer stands in the letter; nothing when `before` says it already.
pub fn line(q: &Question, f: &Found, before: &str) -> String {
    let ask = q.text.replace(['[', ']'], "");
    match f {
        Found::Said(s, n) => {
            let s = sentence(q, s);
            if before.contains(s.as_str()) {
                String::new()
            } else {
                match s.strip_suffix('.') {
                    Some(b) => format!("{b} [{n}]. "),
                    None => format!("{s} [{n}] "),
                }
            }
        }
        Found::Nothing => {
            // ("What is your signature on the sheet?" was "we need your signature on the sheet")
            let ask = match ask.strip_prefix("What is your ") {
                Some(t) => format!("your {}", t.trim_end_matches('?')),
                None => ask,
            };
            format!("[to confirm: not found in your files: {ask}] ")
        }
        Found::Theirs => format!("[to confirm: {ask}] "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(t: &str) -> Question {
        Question {
            text: t.into(),
            theirs: false,
        }
    }

    fn p(title: &str, text: &str) -> Passage {
        Passage {
            title: title.into(),
            text: text.into(),
            web: false,
        }
    }

    #[test]
    fn an_office_has_no_first_name() {
        let from = |f: &str| {
            hello(&Asked {
                from: f.into(),
                ..a()
            })
        };
        assert_eq!(from("Swim School <hello@swim.example>"), "Hello,\n\n");
        assert_eq!(from("Nordhav <claims@nordhav.example>"), "Hello,\n\n");
        assert_eq!(from("Paul Brandt <paul@brandt.example>"), "Hi Paul,\n\n");
    }

    fn a() -> Asked {
        Asked {
            me: "Dora Field".into(),
            from: "Bar Miller".into(),
            subject: "The boat".into(),
            body: "When was the boat painted?".into(),
            ..Asked::default()
        }
    }

    #[test]
    fn the_file_that_fits_comes_first() {
        let files = [
            p(
                "The boat",
                "Did you hear about the boat? When was the boat painted?",
            ),
            p(
                "Boat work 2024",
                "The hull was painted on 3 May 2024. Paid 120.",
            ),
            p(
                "Boat work 2025",
                "The hull was painted on 9 May 2025. Paid 140.",
            ),
            p("Lunch", "See you at one on Sunday, bring the good knives."),
        ];
        let qs = [q("When was the boat painted?"), q("What did it cost?")];
        let got = picked(&qs, "The boat", &files, &HashMap::new());
        assert_eq!(got[0][0], 2, "{got:?}");
        // "it" is the boat: the file that answers the other question
        assert_eq!(got[1][0], 2, "{got:?}");
        assert!(!got[0].contains(&3));
        assert_eq!(picked(&[], "x", &files, &HashMap::new()).len(), 0);
    }

    #[test]
    fn only_what_the_file_says_is_kept() {
        let f = p(
            "Boat work",
            "Painted on 9 May 2025 by Ferris & Co, blue above the line.\nPaid 1,140.00 by card.",
        );
        let t = |ask: &str, said: &str| held(&a(), &q(ask), &f, said);
        assert!(t("When was it painted?", "It was painted on May 9th, 2025.").is_some());
        assert!(t("When was it painted?", "It was painted on May 19, 2025.").is_none());
        assert!(t("Who painted it?", "The boat was painted by Ferris.").is_some());
        assert!(t("Who painted it?", "The boat was painted by Hallam.").is_none());
        assert!(t("Who painted it?", "Dora painted it herself with friends.").is_none());
        assert!(t("What did it cost?", "It cost 1,140.00.").is_some());
        assert!(t("What did it cost?", "It cost 140.").is_none());
        assert!(t("What colour is it?", "It is blue above the line.").is_some());
        assert!(t("Does it leak?", "The boat does not leak below the line.").is_none());
        assert!(t("What colour is it?", "NOT FOUND").is_none());
        assert!(t("What colour is it?", "The file does not mention it.").is_none());
        assert!(t("What colour is it?", "  ").is_none());
        assert_eq!(
            t("Who painted it?", "By Ferris.\nOn 9 May. And then a cut").as_deref(),
            Some("By Ferris. On 9 May.")
        );
    }

    #[test]
    fn an_answer_is_of_the_kind_asked_for() {
        assert!(!fits("When is bin day?", "The shop is open until 20:00."));
        assert!(fits("When is bin day?", "It's on Tuesday morning."));
        assert!(fits("When does it leave?", "It leaves at 7:15."));
        assert!(!fits("How much is it?", "It is with Ferris."));
        assert!(fits("How often does he eat?", "He eats twice a day."));
        assert!(fits("Who has it?", "Ferris has it."));
    }

    #[test]
    fn an_answer_is_said_by_the_person() {
        let t = |ask: &str, said: &str| sentence(&q(ask), said);
        assert_eq!(
            t("Which boiler you have?", "Greenstar 30i"),
            "The boiler is Greenstar 30i."
        );
        assert_eq!(
            t("What do they need to bring?", "Indoor shoes"),
            "Indoor shoes."
        );
        assert_eq!(t("How many metres is it?", "18 metres."), "It's 18 metres.");
        assert_eq!(
            t("What's the headteacher called?", "Mrs Lowe"),
            "The headteacher is Mrs Lowe."
        );
        assert_eq!(
            t("How long will you need?", "You will need 40 minutes."),
            "I will need 40 minutes."
        );
        assert_eq!(
            t(
                "What is your talk's title?",
                "Your title is long, you are right."
            ),
            "My title is long, I am right."
        );
        assert_eq!(
            t("Did we order it?", "Yes, you ordered it."),
            "Yes, we ordered it."
        );
        assert_eq!(
            t("How do we turn it on?", "You press the switch."),
            "You press the switch."
        );
    }

    #[test]
    fn what_the_person_says_is_said_in_their_words() {
        assert_eq!(said_back("yes, seven is fine", None), "Yes, seven is fine.");
        assert!(orders("tell her the plumber can come") && !orders("the plumber can come"));
        let t = |said: &str| said_back("tell her the plumber can come at 5", Some(said));
        assert_eq!(t("The plumber can come at 5"), "The plumber can come at 5.");
        assert_eq!(
            t("The plumber can come at 6."),
            "The plumber can come at 5."
        );
        assert_eq!(
            t("Leo has swimming lessons on Friday at 5 and the plumber says hello."),
            "The plumber can come at 5."
        );
        assert_eq!(
            said_back(
                "tell her what boiler it is",
                Some("Your new kitchen looks lovely.")
            ),
            "[to confirm: tell her what boiler it is]"
        );
        let mine = Question {
            text: "Are you free on Friday?".into(),
            theirs: true,
        };
        assert!(answers("no", &mine, 1) && !answers("no", &mine, 2));
        assert!(answers("Friday works", &mine, 2));
        assert!(answers(
            "the boat is blue",
            &q("What colour is the boat?"),
            0
        ));
        assert!(!answers(
            "tell her the boat's colour",
            &q("What colour is the boat?"),
            0
        ));
        assert!(!answers("", &mine, 1));
    }

    #[test]
    fn the_letter_says_what_was_found_and_what_was_not() {
        let mut text = hello(&a());
        for (ask, f) in [
            ("What's the policy number?", Found::Said("MX-1".into(), 2)),
            ("What is your talk?", Found::Said("Hedges.".into(), 1)),
            (
                "When was it painted?",
                Found::Said("It was painted on 9 May.".into(), 1),
            ),
            (
                "What day was it?",
                Found::Said("It was painted on 9 May.".into(), 1),
            ),
            ("Who has the oars?", Found::Nothing),
            ("Are you free on Friday?", Found::Theirs),
        ] {
            let l = line(&q(ask), &f, &crate::answer::plain(&text));
            text.push_str(&l);
        }
        assert_eq!(
            text.trim_end(),
            "Hi Bar,\n\nThe policy number is MX-1 [2]. My talk is Hedges [1]. It was painted on 9 May [1]. \
             [to confirm: not found in your files: Who has the oars?] [to confirm: Are you free on Friday?]"
        );
    }
}
