//! What an email asks, one thing at a time (ADR-221): "What's the policy number and when does it run out?" is two
//! questions, and each is looked up and answered by itself. A small model given both at once answers one.

use std::sync::LazyLock;

use regex::Regex;

/// The most things of one email looked up.
pub const MOST: usize = 8;

/// One thing an email asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// As a question of its own.
    pub text: String,
    /// It asks what the person will do or wants ("Are you free on Thursday?"): no file can say.
    pub theirs: bool,
}

const ASKING: &str =
    r"what['’]?s|what|when['’]?s|when|where['’]?s|where|which|who['’]?s|who|whose|whom|why|how";
pub(crate) const IS_IT: &str =
    r"is|are|was|were|do|does|did|has|have|had|can|could|will|would|shall|should|may|am";

macro_rules! re {
    ($name:ident, $($p:tt)*) => {
        static $name: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(&format!($($p)*)).ok());
    };
}

// where one question ends and the next begins
re!(
    CUT,
    r"(?i)(?:\s*[,;:–—]\s*(?:and\s+|or\s+|but\s+|also\s+)*|\s+(?:and|or|but)\s+(?:also\s+)?)(?:(?:{ASKING})\b|(?:{IS_IT})\s+(?:the|a|an|it|its|there|that|this|he|she|they|we|you|i|any|your|my|our|their)\b)"
);
re!(CUT_LIST, r"(?i)\s*,\s*(?:and\s+)?|\s+and\s+");
// "Could you tell me …", "I need …": what follows is what's asked
re!(
    TELL,
    r"(?i)^(?:.*?\b)?(?:(?:tell|give|send|remind|show|email|text) (?:me|us)(?: again)?(?: with| of| about)?|let (?:me|us) know|(?:i|we)(?:['’]d)? (?:just |only |also )*(?:need|want|would like|like) (?:to know\b)?|(?:do|did|does) (?:you|anyone|anybody) (?:also |still |happen to )*(?:know|remember|recall)|(?:is|are|was|were|['’]s) (?:asking|wondering)|(?:i|we) (?:wonder|was wondering))\s*[:,]?\s*(?:please\s*)?"
);
re!(HELPS, r"(?i)\b(?:{IS_IT})\b");
re!(ALSO, r"(?i)^(?:also|and|or|but|so|then|oh|ps)[,:]?\s+");
re!(FIRST, r"(?i)\b(?:{ASKING})\b");
re!(
    OWN,
    r"(?i)^(?:are (?:you|we|you two|you both|you all)\b|(?:can|could|will|would|shall|should|may|might) (?:you|we|i)\b|do (?:you|we) (?:want|need|fancy|mind|like|feel|agree|think|have time)\b|would it\b|(?:what|which|when|where|how) (?:day |time |date )?(?:suits|works|would you|do you want|do you think|shall|should|about)\b)"
);
re!(
    HELLO,
    r"(?i)^(?:(?:hi|hello|hey|dear|morning|good (?:morning|afternoon|evening))\b[^,!.?\n]{{0,40}}[,!.]+\s*)+"
);

fn find(re: &LazyLock<Option<Regex>>, s: &str) -> Option<(usize, usize)> {
    re.as_ref()?.find(s).map(|m| (m.start(), m.end()))
}

/// What `body` asks, in its order. What it only tells isn't there.
pub fn questions(body: &str) -> Vec<Question> {
    let mut out: Vec<Question> = Vec::new();
    for s in sentences(body) {
        let s = &s[find(&HELLO, s).map_or(0, |m| m.1)..];
        let asked = s.trim_end().ends_with(['?', '؟', '？']);
        let told = find(&TELL, s);
        if !asked && told.is_none() {
            continue;
        }
        let mut rest = s.trim_end_matches(['?', '؟', '？', '.', '!', ' ', '\n']);
        // "Hi! Two things: what time …": what stands before the first question isn't one
        let mut first = true;
        let mut parts: Vec<&str> = Vec::new();
        while let Some((from, to)) = find(&CUT, rest) {
            let whole = &rest[from..to];
            let lead = whole.len()
                - whole
                    .trim_start_matches([',', ';', ':', '–', '—', ' '])
                    .len();
            let joined = ["and ", "or ", "but ", "also "];
            let mut at = from + lead;
            while let Some(j) = joined.iter().find(|j| {
                rest.get(at..at + j.len())
                    .is_some_and(|x| x.eq_ignore_ascii_case(j))
            }) {
                at += j.len();
            }
            parts.push(&rest[..from]);
            rest = &rest[at..];
        }
        parts.push(rest);
        // ("Two quick things about the trip: what time …", "Helen, do you know …")
        if parts.len() > 1 && told_nothing(parts[0]) {
            parts.remove(0);
        }
        for p in parts {
            for q in one(p.trim(), asked, first) {
                let q = whole(q, out.last());
                if out.len() < MOST && !out.contains(&q) {
                    out.push(q);
                }
            }
            first = false;
        }
    }
    out
}

/// Whether a text asks in English.
pub(crate) fn english(body: &str) -> bool {
    find(&FIRST, body).is_some()
}

/// Whether words before the first question ask nothing themselves.
fn told_nothing(p: &str) -> bool {
    find(&TELL, p).is_none() && find(&FIRST, p).is_none() && !begins_yes_no(p.trim())
}

/// "What does the cat eat" and "How often?": the second asks how often the cat eats.
fn whole(q: Question, before: Option<&Question>) -> Question {
    let few = q.text.split_whitespace().count() <= 2 && find(&FIRST, &q.text).is_some();
    let rest = before
        .filter(|_| few)
        .and_then(|b| find(&HELPS, &b.text).map(|m| &b.text[m.0..]));
    match rest {
        Some(r) => Question {
            text: format!("{} {}", q.text.trim_end_matches('?'), r.trim_start()),
            ..q
        },
        None => q,
    }
}

fn one(p: &str, asked: bool, first: bool) -> Vec<Question> {
    let p = &p[find(&ALSO, p).map_or(0, |m| m.1)..];
    let told = find(&TELL, p);
    let said = told.map_or(p, |m| p[m.1..].trim());
    if said.is_empty() {
        return Vec::new();
    }
    let ask = |t: &str| Question {
        text: format!("{}?", capital(t.trim())),
        theirs: find(&OWN, t.trim()).is_some(),
    };
    // from its question word on: "The plumber is asking which boiler you have"
    if let Some((at, _)) = find(&FIRST, said)
        && (told.is_some() || at == 0 || asked)
        && find(&OWN, said).is_none()
    {
        let before = said[..at].trim_end_matches([' ', ',', ':']);
        let mut all: Vec<Question> = Vec::new();
        if told.is_some() && !before.is_empty() {
            all.extend(things(before));
        }
        // a yes or no question with "which" inside it stays whole: "Is that the one which leaks?"
        let whole = at > 0 && told.is_none() && begins_yes_no(said);
        all.push(ask(if whole { said } else { &said[at..] }));
        return all;
    }
    if told.is_some() {
        return things(said);
    }
    if asked && (begins_yes_no(said) || first) {
        return vec![ask(said)];
    }
    // the rest of a list that began with a question word: "…, last year's income"
    if first { Vec::new() } else { things(said) }
}

fn begins_yes_no(s: &str) -> bool {
    let w = s
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    IS_IT.split('|').any(|x| x == w)
}

/// When something's wanted, or why, isn't a thing that's asked for: "tell me by Wednesday, I need to order the fish".
fn aside(s: &str) -> bool {
    const BEGINS: [&str; 19] = [
        "by", "to", "before", "on", "until", "till", "at", "as", "so", "because", "if", "when",
        "i", "i'll", "i'm", "we", "we'll", "we're", "then",
    ];
    let w = s.split_whitespace().next().unwrap_or_default();
    BEGINS.contains(&w.to_lowercase().replace('’', "'").as_str())
}

/// "your comments by 11 January" is "your comments".
fn no_day(s: &str) -> &str {
    s.find(" by ")
        .map_or(s, |i| s[..i].trim_end_matches([',', ' ']))
}

/// What only the person has: "your comments".
fn opinion(s: &str) -> bool {
    const OF_THEIRS: [&str; 8] = [
        "comments", "comment", "thoughts", "opinion", "view", "views", "feedback", "answer",
    ];
    let mut w = s.split_whitespace();
    w.next().is_some_and(|y| y.eq_ignore_ascii_case("your"))
        && w.last().is_some_and(|l| {
            OF_THEIRS.contains(&l.trim_end_matches(['.', ',']).to_lowercase().as_str())
        })
}

/// Things asked for by name: "your tax reference and last year's income".
fn things(s: &str) -> Vec<Question> {
    let parts: Vec<&str> = CUT_LIST
        .as_ref()
        .map_or_else(|| vec![s], |r| r.split(s).collect());
    parts
        .into_iter()
        .map(str::trim)
        .filter(|t| t.chars().count() > 2 && !aside(t))
        .map(no_day)
        .map(|t| Question {
            text: if opinion(t) {
                capital(t)
            } else if begins_yes_no(t) || find(&FIRST, t).is_some_and(|m| m.0 == 0) {
                format!("{}?", capital(t))
            } else {
                format!("What is {t}?")
            },
            theirs: opinion(t),
        })
        .collect()
}

pub(crate) fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| {
        f.to_uppercase().collect::<String>() + c.as_str()
    })
}

/// Sentences, and each line by itself (but a line cut in the middle of a sentence goes on in the next).
fn sentences(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut it = body.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|x| x.1);
        let end = match c {
            '.' | '!' | '?' | '؟' | '？' => next.is_none_or(char::is_whitespace),
            '\n' => next.is_none_or(|n| {
                n == '\n' || n.is_uppercase() || matches!(n, '-' | '*' | '1'..='9')
            }),
            _ => false,
        };
        if end {
            out.push(body[from..i + c.len_utf8()].trim());
            from = i + c.len_utf8();
        }
    }
    out.push(body[from..].trim());
    out.retain(|s| s.chars().any(char::is_alphanumeric));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(body: &str) -> Vec<String> {
        questions(body)
            .into_iter()
            .map(|q| format!("{}{}", if q.theirs { "* " } else { "" }, q.text))
            .collect()
    }

    #[test]
    fn each_thing_is_asked_by_itself() {
        assert_eq!(
            all(
                "Hi Dora,\n\nWhat's the policy number and when does it run out? Who is the insurer?\nThanks, Sam"
            ),
            [
                "What's the policy number?",
                "When does it run out?",
                "Who is the insurer?"
            ]
        );
        assert_eq!(
            all("What does the dog eat and how often?"),
            ["What does the dog eat?", "How often does the dog eat?"]
        );
        assert_eq!(
            all("The plumber is asking which boiler you have."),
            ["Which boiler you have?"]
        );
    }

    #[test]
    fn what_only_the_person_can_say_is_theirs() {
        assert_eq!(
            all("Are you two free on Thursday? Do you need a microphone? What time is the talk?"),
            [
                "* Are you two free on Thursday?",
                "* Do you need a microphone?",
                "What time is the talk?"
            ]
        );
    }

    #[test]
    fn an_email_that_only_tells_asks_nothing() {
        assert!(all("Hi Dora,\nThe parcel came this morning. It's in the hall.\nSam").is_empty());
        assert!(all("").is_empty());
        assert_eq!(
            all(
                "Are you free on Saturday for lunch? Tell me by Wednesday, I need to order the fish."
            ),
            ["* Are you free on Saturday for lunch?"]
        );
        assert_eq!(
            all("Can you send me your comments by 11 January? Ida has the numbers."),
            ["* Your comments"]
        );
        assert!(questions(&"What is it called? Where is that? ".repeat(9)).len() <= MOST);
    }
}
