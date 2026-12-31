//! Whether what a model wrote about a text is in that text. Small models mix facts up: from "Nora opened at seven" and
//! "The sailing club…" comes "Nora sailed at seven", every word of it in the text and the whole of it wrong. So each
//! clause is held against the one sentence it's closest to: a word that stands elsewhere in the text, but not there, says
//! two facts were mixed; a number, a name or a currency that's nowhere in it was made up; other new words are only
//! another way to say it, until most of a sentence is new.

use std::collections::HashSet;
use std::sync::LazyLock;

/// How much of a sentence may be new words before it's the writer's own.
const NEW: f64 = 0.5;
/// Words that say little by themselves, in English.
static LITTLE: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "the a an and or but so if then than that this these those there here it its he she they we you i me him her them us \
     my your his their our is are was were be been being am do does did done have has had will would can could should \
     shall must may might need needs needed to of in on at by for from with about as into over after before up out off \
     not no yes also just very more most some any all both each who which what when where why how because while still \
     already now today too own per via get gets got make makes made go goes going went say says said like such other \
     during since until within next last time someone somebody everyone it'll i'll i'm i've we'll we've we're they're \
     you're they'll she'll he'll she'd he'd i'd"
        .split_whitespace()
        .collect()
});
const NUMBERS: [&str; 21] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
];
const TENS: [&str; 7] = [
    "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const CURRENCY: [char; 6] = ['$', '€', '£', '¥', '₹', '₩'];

/// A sentence of a text, without the marks its line starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    pub text: String,
    pub heading: bool,
    /// A box to tick at the start of its line: ticked or not.
    pub ticked: Option<bool>,
    /// In a list.
    pub listed: bool,
    /// The first line, standing apart with nothing at its end: what the text is called.
    pub title: bool,
}

const MONEY: [&str; 6] = ["euro", "euros", "dollar", "dollars", "pounds", "yen"];

/// (May and March are words as well)
const DAYS: [&str; 17] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "January",
    "February",
    "April",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A line without the bold words that name its part ("**Price.** We settled on 29").
pub fn without_lead(s: &str) -> &str {
    s.strip_prefix("**")
        .and_then(|rest| rest.split_once("**"))
        .filter(|(lead, after)| lead.ends_with(['.', ':']) && !after.trim().is_empty())
        .map_or(s, |(_, after)| after.trim())
}

/// A first line with nothing at its end and a gap after it.
fn title(text: &str) -> Option<&str> {
    let mut lines = text.trim().lines();
    let first = lines.next()?.trim();
    let apart = lines.next()?.trim().is_empty() && lines.next().is_some();
    (apart && !first.ends_with(['.', '!', '?', ':'])).then_some(first)
}

/// Where a line's own words start, past "- ", "3. ", "> " and "## ", and what those marks say.
pub fn start(line: &str) -> (&str, bool, Option<bool>) {
    let mut l = line.trim();
    let (mut heading, mut ticked) = (false, None);
    loop {
        let was = l;
        if let Some(rest) = ["- ", "* ", "• ", "+ ", "> ", "– "]
            .iter()
            .find_map(|m| l.strip_prefix(m))
        {
            l = rest.trim_start();
        }
        for (m, t) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
            if let Some(rest) = l.strip_prefix(m) {
                ticked = Some(t);
                l = rest.trim_start();
            }
        }
        let hashes = l.trim_start_matches('#');
        if hashes.len() < l.len() && hashes.starts_with(' ') {
            heading = true;
            l = hashes.trim_start();
        }
        let digits = l.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() < l.len()
            && l.len() - digits.len() <= 3
            && let Some(rest) = digits
                .strip_prefix(". ")
                .or_else(|| digits.strip_prefix(") "))
        {
            l = rest.trim_start();
        }
        if l == was {
            return (l, heading, ticked);
        }
    }
}

/// Whether a full stop here ends a word cut short ("Mr.", "J."), not a sentence.
fn cut_short(before: &str) -> bool {
    let word = before
        .trim_end_matches('.')
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or_default();
    (word.chars().count() == 1 && word.chars().all(char::is_uppercase))
        || [
            "mr", "mrs", "ms", "dr", "st", "prof", "approx", "e.g", "i.e", "vs", "nr", "bzw",
            "z.b", "sr", "sra", "mme",
        ]
        .contains(&word.to_lowercase().as_str())
}

/// The sentences of one line, as they stand in it.
pub fn of_line(l: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut it = l.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let end = i + c.len_utf8();
        let next = it.peek().map(|(_, n)| *n);
        let whole = matches!(c, '。' | '！' | '？' | '۔' | '।')
            || (matches!(c, '.' | '!' | '?' | '…' | '؟') && next.is_none_or(char::is_whitespace));
        if whole && !(c == '.' && next.is_some() && cut_short(&l[from..i])) {
            out.push(l[from..end].trim());
            from = end;
        }
    }
    out.push(l[from..].trim());
    out.retain(|s| s.chars().any(char::is_alphanumeric));
    out
}

pub fn sentences(text: &str) -> Vec<Sentence> {
    let title = title(text);
    text.lines()
        .flat_map(|l| {
            let whole = l.trim();
            let (l, heading, ticked) = start(l);
            let listed = l.len() < whole.len() && !heading;
            of_line(l).into_iter().map(move |s| Sentence {
                text: s.to_string(),
                heading,
                ticked,
                listed,
                title: title == Some(s),
            })
        })
        .collect()
}

/// What a sentence says, as far as it's compared: its numbers, and its words that say something.
#[derive(Debug, Default)]
struct Said {
    numbers: HashSet<String>,
    words: Vec<String>,
}

/// "May 25th" and "in May" are of the month, and "I may go" isn't: the month as a word of its own.
fn with_may(s: &str) -> String {
    let w: Vec<&str> = s.split(' ').collect();
    let day = |i: Option<usize>| {
        i.and_then(|i| w.get(i)).is_some_and(|x| {
            x.starts_with(|c: char| c.is_ascii_digit())
                || ["in", "of", "by", "until", "before", "after"].contains(x)
        })
    };
    let one = |(i, x): (usize, &&str)| match x.strip_prefix("May") {
        Some(end)
            if !end.starts_with(char::is_alphabetic)
                && (day(i.checked_sub(1)) || day(Some(i + 1))) =>
        {
            format!("maymonth{end}")
        }
        _ => (*x).to_string(),
    };
    w.iter().enumerate().map(one).collect::<Vec<_>>().join(" ")
}

fn said(s: &str) -> Said {
    let mut out = Said::default();
    let s = with_may(s).replace('’', "'").to_lowercase();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let from = i;
        let next = |i: usize, f: fn(char) -> bool| chars.get(i + 1).copied().is_some_and(f);
        if c.is_numeric() {
            while i < chars.len()
                && (chars[i].is_numeric()
                    || (matches!(chars[i], '.' | ',' | ':') && next(i, char::is_numeric)))
            {
                i += 1;
            }
            let n: String = chars[from..i]
                .iter()
                .filter(|c| !matches!(c, '.' | ','))
                .collect();
            out.numbers.insert(n);
            // ("12th": the letters behind it say nothing)
            while i < chars.len() && chars[i].is_alphabetic() {
                i += 1;
            }
        } else if c.is_alphabetic() {
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || !(chars[i].is_whitespace()
                        || chars[i].is_ascii_punctuation()
                        || "“”„«»—–…،؟。、，".contains(chars[i]))
                    || (chars[i] == '\'' && next(i, char::is_alphabetic)))
            {
                i += 1;
            }
            let w: String = chars[from..i].iter().collect();
            let w = w.trim_end_matches("'s").trim_end_matches("n't");
            if let Some(n) = number(w) {
                out.numbers.insert(n);
            } else if w.chars().count() > 2 && !LITTLE.contains(w) {
                out.words.push(w.to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

fn number(w: &str) -> Option<String> {
    if let Some(n) = NUMBERS.iter().position(|x| *x == w) {
        return Some(n.to_string());
    }
    if let Some(n) = TENS.iter().position(|x| *x == w) {
        return Some(((n + 3) * 10).to_string());
    }
    match w {
        "once" => Some("1".into()),
        "twice" => Some("2".into()),
        "hundred" => Some("100".into()),
        _ => None,
    }
}

/// The same word, its ending aside: sail and sailing, harbour and harbor.
fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (la, lb) = (a.chars().count(), b.chars().count());
    let k = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    k >= 3 && 20 * k >= 13 * la.min(lb) && la.max(lb) - k <= 4
}

/// The clauses of a sentence, each of which can come from another place.
fn clauses(s: &str) -> Vec<String> {
    let mut t = format!("{s} ");
    for c in [", ", "; ", ": "] {
        t = t.replace(c, "\n");
    }
    for w in ["and", "but", "so", "while", "who", "which"] {
        t = t.replace(&format!(" {w} "), "\n");
    }
    t.lines()
        .map(str::to_string)
        .filter(|c| !c.trim().is_empty())
        .collect()
}

/// The words round a letter: a greeting, thanks, regards. They say nothing about anything.
fn polite(s: &str) -> bool {
    let s = s
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    [
        "subject:",
        "dear ",
        "hi ",
        "hello",
        "hi,",
        "good morning",
        "i hope this ",
        "best regards",
        "kind regards",
        "regards",
        "best wishes",
        "best,",
        "yours ",
        "sincerely",
        "many thanks",
        "thank you",
        "thanks",
        "please let me know",
        "let me know",
        "cheers",
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

/// Whether a clause goes on about whoever the one before it was about.
fn no_subject(c: &str) -> bool {
    let first = c.split_whitespace().next().unwrap_or_default();
    [
        "would", "will", "has", "have", "had", "is", "are", "was", "were", "wants", "needs", "can",
        "could", "should", "must", "plans", "asked", "asks", "said", "says", "won't", "isn't",
        "hasn't",
    ]
    .contains(&first)
}

/// Whether a sentence is about whoever the one before it was about: "It had two cranes."
fn on_from_before(s: &str) -> bool {
    let first = s
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    ["it", "he", "she", "they", "this", "we", "i"].contains(&first.as_str())
}

/// Verbs whose past isn't their own word with "ed" behind it.
const PAST: [(&str, &str); 20] = [
    ("bought", "buy"),
    ("brought", "bring"),
    ("built", "build"),
    ("came", "come"),
    ("chose", "choose"),
    ("did", "do"),
    ("found", "find"),
    ("gave", "give"),
    ("got", "get"),
    ("made", "make"),
    ("met", "meet"),
    ("paid", "pay"),
    ("rang", "ring"),
    ("sent", "send"),
    ("sold", "sell"),
    ("spoke", "speak"),
    ("told", "tell"),
    ("took", "take"),
    ("went", "go"),
    ("wrote", "write"),
];

/// "John asked the council" of "John said he'd ask the council": what's still to be done, told as done.
fn done_too_soon(written: &str, source: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.replace('’', "'")
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '\'')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let old = words(source);
    let to_come = |verb: &str| {
        // ("Order at least 50", "so order at least 50")
        old.first().is_some_and(|w| w == verb)
            || old.windows(2).any(|w| {
                w[1] == verb
                    && (matches!(
                        w[0].as_str(),
                        "will"
                            | "to"
                            | "so"
                            | "please"
                            | "should"
                            | "must"
                            | "can"
                            | "shall"
                            | "would"
                    ) || w[0].ends_with("'ll")
                        || w[0].ends_with("'d"))
            })
    };
    let new = words(written);
    new.iter().enumerate().any(|(i, w)| {
        let before = i.checked_sub(1).map_or("", |j| new[j].as_str());
        if matches!(before, "be" | "get" | "to") || old.contains(w) {
            return false;
        }
        match PAST.iter().find(|(past, _)| past == w) {
            Some((_, verb)) => to_come(verb),
            None => w.strip_suffix("ed").is_some_and(|stem| {
                stem.len() > 1
                    && (to_come(stem)
                        || to_come(&format!("{stem}e"))
                        || to_come(&half_doubled(stem)))
            }),
        }
    })
}

/// "No green mugs were ordered" of a sentence that says no such thing, or "Rosa is sure" of "Rosa isn't sure".
fn turned_round(written: &str, sources: &[&str]) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.replace('’', "'")
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '\'')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let no = |w: &String| {
        w.ends_with("n't")
            || [
                "no", "not", "never", "none", "nobody", "nothing", "without", "neither", "cannot",
                "nor", "missed", "missing",
            ]
            .contains(&w.as_str())
    };
    let new = words(written);
    let old: Vec<Vec<String>> = sources.iter().map(|s| words(s)).collect();
    if new.iter().any(no) {
        // (what somebody forgot or lacks can be said with a no)
        let lacks = |w: &String| {
            [
                "only", "forgot", "still", "yet", "un", "too", "stopped", "less", "few", "refused",
                "lost",
            ]
            .contains(&w.as_str())
                || w.starts_with("un")
        };
        return !old.iter().flatten().any(|w| no(w) || lacks(w));
    }
    let [one] = old.as_slice() else {
        return false;
    };
    one.iter().enumerate().any(|(i, w)| {
        no(w)
            && one[i + 1..]
                .iter()
                .find(|w| w.chars().count() > 2 && !LITTLE.contains(w.as_str()))
                .is_some_and(|w| new.contains(w))
            && !new.iter().any(|w| w.starts_with("un"))
    })
}

/// "The organist needs to tell the organist": a word said more often than all it was made from says it.
fn over_again(written: &Said, sources: &[&Said]) -> bool {
    let times = |s: &Said, w: &str| s.words.iter().filter(|x| *x == w).count();
    written.words.iter().any(|w| {
        let n = times(written, w);
        w.chars().count() > 3 && n > 1 && n > sources.iter().map(|s| times(s, w)).sum::<usize>()
    })
}

/// Whether a clause says something: "which is fine", not "in the end".
fn tells(c: &str) -> bool {
    let w: Vec<&str> = c.split_whitespace().collect();
    w.len() > 2
        && w.iter().any(|w| {
            [
                "is", "are", "was", "were", "be", "been", "has", "have", "had", "will", "would",
                "can", "should",
            ]
            .contains(w)
        })
}

/// "plann" of planned is plan, "carri" of carried is carry.
fn half_doubled(stem: &str) -> String {
    if let Some(s) = stem.strip_suffix('i') {
        return format!("{s}y");
    }
    let mut c = stem.chars().rev();
    if c.next() == c.next() {
        stem[..stem.len() - stem.chars().next_back().map_or(0, char::len_utf8)].to_string()
    } else {
        stem.to_string()
    }
}

/// What a sentence somebody wrote about a text is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Is {
    /// In the text, maybe in other words: the sentences it says again.
    There(Vec<usize>),
    /// It gets the text wrong (facts mixed, or a number or name that isn't there): the sentences it was made from.
    Wrong(Vec<usize>),
    /// Mostly the writer's own words.
    Own,
}

/// A text to hold sentences against.
pub struct Source {
    pub sentences: Vec<Sentence>,
    said: Vec<Said>,
    numbers: HashSet<String>,
    currency: bool,
    /// Names can be told by their capital: not in German, nor in an alphabet without them.
    names: bool,
    english: bool,
    /// Words are written apart, so they can be compared at all.
    apart: bool,
}

impl Source {
    pub fn new(text: &str) -> Source {
        let sentences = sentences(text);
        let said: Vec<Said> = sentences.iter().map(|s| said(&s.text)).collect();
        let tag = fusion_reads::lang::detect(text)
            .map(|l| l.tag)
            .unwrap_or_default();
        let is = |l: &str| tag == l || tag.starts_with(&format!("{l}-"));
        Source {
            numbers: said
                .iter()
                .flat_map(|s| s.numbers.iter().cloned())
                .collect(),
            currency: text.contains(CURRENCY),
            names: !is("de"),
            english: tag.is_empty() || is("en"),
            // (Chinese, Japanese, Thai, Lao, Burmese and Khmer aren't)
            apart: !text.contains(|c: char| {
                matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{e00}'..='\u{eff}'
                    | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
            }),
            sentences,
            said,
        }
    }

    fn anywhere(&self, w: &str) -> usize {
        self.said
            .iter()
            .filter(|s| s.words.iter().any(|x| same(w, x)))
            .count()
    }

    /// A number, a currency or a name that isn't in the text.
    pub fn made_up(&self, s: &str) -> bool {
        let numbers = said(s).numbers;
        // (one, two and a list's numbers are ways to write)
        let number = numbers
            .iter()
            .any(|n| !self.numbers.contains(n) && !matches!(n.as_str(), "1" | "2"));
        number || self.new_money(s) || self.new_day(s) || self.new_name(s)
    }

    /// "95 euros" of a text that only says 95.
    fn new_money(&self, s: &str) -> bool {
        let named = |w: &String| self.english && MONEY.contains(&w.as_str());
        !self.currency
            && (s.contains(CURRENCY)
                || said(s)
                    .words
                    .iter()
                    .any(|w| named(w) && self.anywhere(w) == 0))
    }

    /// A day or a month the text doesn't say.
    fn new_day(&self, s: &str) -> bool {
        self.english
            && s.split(|c: char| !c.is_alphanumeric())
                .filter(|w| DAYS.contains(w))
                .any(|w| self.anywhere(&w.to_lowercase()) == 0)
    }

    fn new_name(&self, s: &str) -> bool {
        if !self.names || !self.apart {
            return false;
        }
        let words: Vec<&str> = s.split_whitespace().collect();
        // a title has capitals all over
        let big = |w: &str| {
            w.trim_start_matches(|c: char| !c.is_alphanumeric())
                .starts_with(char::is_uppercase)
        };
        if words.len() > 1 && words.iter().filter(|w| big(w)).count() * 10 > words.len() * 6 {
            return false;
        }
        words.windows(2).any(|w| {
            let starts = w[0].ends_with(['.', ':', '!', '?', '"', '“', '*', '-', '–']);
            let name = w[1].trim_matches(|c: char| !c.is_alphanumeric());
            !starts
                && w[1].starts_with(char::is_uppercase)
                && name.chars().count() > 2
                && said(name).words.iter().any(|n| self.anywhere(n) == 0)
        })
    }

    /// What `s` is. `strictly`: a sentence made of two of the text's is wrong as well, since a small model that joins
    /// facts often joins them wrongly.
    pub fn check(&self, s: &str, strictly: bool) -> Is {
        if !self.apart {
            return if self.made_up(s) {
                Is::Own
            } else {
                Is::There(Vec::new())
            };
        }
        let (mut mixed, mut new, mut all) = (0usize, 0usize, 0usize);
        let mut from = Vec::new();
        // a small model speaks of whoever wrote the text as somebody else
        if self.english
            && ["the user", "the author", "the writer", "the speaker"]
                .iter()
                .any(|w| s.to_lowercase().contains(w))
            && self.anywhere("user")
                + self.anywhere("author")
                + self.anywhere("writer")
                + self.anywhere("speaker")
                == 0
        {
            mixed += 1;
        }
        let mut fresh = false;
        for (nth, raw) in clauses(s).iter().enumerate() {
            let carried = nth > 0 && self.english && no_subject(raw);
            let c = said(raw);
            all += c.words.len() + c.numbers.len();
            let hits = |s: &Said| {
                c.words
                    .iter()
                    .filter(|w| s.words.iter().any(|x| same(w, x)))
                    .count()
                    + c.numbers.intersection(&s.numbers).count()
            };
            let mut best = (0, None);
            for (i, s) in self.said.iter().enumerate() {
                let n = hits(s);
                if n > best.0 {
                    best = (n, Some(i));
                }
            }
            if let Some(i) = best.1
                && !from.contains(&i)
            {
                // "Daniel bought the tickets and would like to see the museum": who would, in the text?
                if carried
                    && !on_from_before(&self.sentences[i].text)
                    && let Some(j) = from.last()
                    && !self.said[*j]
                        .words
                        .iter()
                        .take(1)
                        .any(|w| self.said[i].words.contains(w))
                {
                    mixed += 1;
                }
                from.push(i);
            }
            let there = best.1.map(|i| &self.said[i]);
            let new_before = new;
            for w in &c.words {
                if there.is_some_and(|t| t.words.iter().any(|x| same(w, x))) {
                    continue;
                }
                match self.anywhere(w) {
                    0 => new += 1,
                    // (in another language the little words aren't known: they're short, or in many sentences)
                    n if self.english || (n == 1 && w.chars().count() > 3) => mixed += 1,
                    _ => {}
                }
            }
            if self.english
                && !c.words.is_empty()
                && new - new_before == c.words.len()
                && tells(raw)
            {
                fresh = true;
            }
            mixed += c
                .numbers
                .iter()
                .filter(|n| {
                    self.numbers.contains(*n) && there.is_none_or(|t| !t.numbers.contains(*n))
                })
                .count();
        }
        let texts: Vec<&str> = from
            .iter()
            .map(|i| self.sentences[*i].text.as_str())
            .collect();
        let whose: Vec<&Said> = from.iter().map(|i| &self.said[*i]).collect();
        let slipped = self.english
            && !from.is_empty()
            && (texts.iter().any(|t| done_too_soon(s, t))
                || turned_round(s, &texts)
                || over_again(&said(s), &whose)
                || fresh);
        let joined = strictly && (from.len() > 1 || (new > 1 && !from.is_empty()));
        if slipped || joined || mixed > 0 || self.made_up(s) {
            from.sort_unstable();
            return if from.is_empty() {
                Is::Own
            } else {
                Is::Wrong(from)
            };
        }
        if all > 0 && new as f64 > NEW * all as f64 {
            return Is::Own;
        }
        Is::There(from)
    }
}

/// What came of a text held against another.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub text: String,
    /// Sentences of it that aren't in the other, as they stand in `text`.
    pub own: Vec<String>,
    /// How many were wrong, and are the other text's own sentences now.
    pub swapped: usize,
}

/// The source's own sentences `from`, those that haven't been put back yet.
fn put_back(
    source: &Source,
    from: Vec<usize>,
    told: &HashSet<usize>,
    used: &mut HashSet<usize>,
    kept: &mut Vec<String>,
) {
    for i in from {
        let one = &source.sentences[i];
        if used.insert(i) && !told.contains(&i) && !one.heading && !one.title {
            let mut words = without_lead(&one.text).to_string();
            if words.ends_with(char::is_alphanumeric) {
                words.push('.');
            }
            kept.push(words);
        }
    }
}

/// What's done about a sentence that's wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// It's named as the writer's own.
    Named,
    /// The source's own sentences take its place.
    PutRight,
    /// So they do, and one that joins two of them is wrong as well: for summaries, where that's most of what's wrong.
    PutRightStrictly,
}

/// `written` with what it gets wrong put right by the source's own sentences, or named as the writer's own, and what's new in it named. `turned`: whether a sentence says that what's still to be done was done, or the
/// other way round, of the source's sentences it was made from.
pub fn checked(
    source: &Source,
    written: &str,
    wrong: Wrong,
    turned: &dyn Fn(&str, &[usize]) -> bool,
) -> Checked {
    let swap = wrong != Wrong::Named;
    let strictly = wrong == Wrong::PutRightStrictly;
    let letter = source.sentences.iter().any(|s| polite(&s.text));
    let mut out = Checked::default();
    let mut used: HashSet<usize> = HashSet::new();
    // (those said well enough already)
    let mut told: HashSet<usize> = HashSet::new();
    let mut lines = Vec::new();
    for line in written.lines() {
        let (words, heading, _) = start(line);
        // (a line of a table's dashes says nothing, and the table is lost without it)
        if heading || !words.contains(char::is_alphanumeric) {
            lines.push(line.to_string());
            continue;
        }
        let marks = line.trim_end().strip_suffix(words).unwrap_or_default();
        let mut kept: Vec<String> = Vec::new();
        for s in of_line(words) {
            // ("[Your name]" is a gap, not a line)
            if s.starts_with('[') && s.trim_end_matches(['.', ',']).ends_with(']') {
                continue;
            }
            // (a text that isn't a letter doesn't become one)
            if swap && polite(s) && !letter {
                continue;
            }
            if !swap && polite(s) && !source.made_up(s) {
                kept.push(s.to_string());
                continue;
            }
            let is = match source.check(s, strictly) {
                Is::There(from) if turned(s, &from) => Is::Wrong(from),
                // (what the source's own words have said already isn't said again)
                Is::There(from) if swap && from.iter().any(|i| used.contains(i)) => {
                    put_back(source, from, &told, &mut used, &mut kept);
                    continue;
                }
                is => is,
            };
            match is {
                Is::There(from) => {
                    let n = |t: &str| t.chars().count();
                    for i in from {
                        if n(s) * 10 >= n(&source.sentences[i].text) * 6 {
                            told.insert(i);
                        }
                    }
                    kept.push(s.to_string());
                }
                Is::Wrong(from) if swap => {
                    out.swapped += 1;
                    put_back(source, from, &told, &mut used, &mut kept);
                }
                Is::Wrong(_) | Is::Own => {
                    out.own.push(s.to_string());
                    kept.push(s.to_string());
                }
            }
        }
        if strictly && !marks.trim().is_empty() {
            // (a point each)
            lines.extend(kept.iter().map(|k| format!("{marks}{k}")));
        } else if !kept.is_empty() {
            lines.push(format!("{marks}{}", kept.join(" ")));
        }
    }
    out.text = lines.join("\n").trim().to_string();
    out
}

/// `text` as it goes in the note, its writer's own sentences marked as that.
pub fn marked(text: &str, own: &[String]) -> String {
    let n: usize = text.lines().map(|l| of_line(start(l).0).len()).sum();
    if own.is_empty() {
        return text.to_string();
    }
    let table = |l: &str| l.trim_start().starts_with('|');
    let whole = if own.len() >= n {
        "*The AI’s idea, not from this note:*"
    } else if text
        .lines()
        .any(|l| table(l) && own.iter().any(|o| l.contains(o.as_str())))
    {
        // (words behind a row would break the table)
        "*Partly the AI’s idea, not from this note:*"
    } else {
        ""
    };
    if !whole.is_empty() {
        // (a table, a list or a second paragraph keeps its shape under it)
        let gap = if text.contains('\n') || start(text).0 != text.trim() || table(text) {
            "\n\n"
        } else {
            " "
        };
        return format!("{whole}{gap}{text}");
    }
    let mut out = String::new();
    let mut rest = text;
    for s in own {
        if let Some(at) = rest.find(s.as_str()) {
            out.push_str(&rest[..at]);
            out.push_str(&format!("{s} *(the AI’s)*"));
            rest = &rest[at + s.len()..];
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "Sailing club committee, 12 May\n\nNora opened at seven. There is 1,240 left after the new sails, which \
                        were paid for last week. Mr. Hill said he'd ask the council whether we need a permit.\n\n## Money\n\n\
                        - [ ] The summer party was fun last year, about sixty people came.\n- [x] Paid 9.50 for tea";

    #[test]
    fn sentences_as_people_write_them() {
        let s = sentences(NOTE);
        let t: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(t[1], "Nora opened at seven.");
        assert!(t[3].starts_with("Mr. Hill said"), "{t:?}");
        assert!(s[4].heading && t[4] == "Money");
        assert_eq!((s[5].ticked, s[6].ticked), (Some(false), Some(true)));
        assert!(s[5].listed && !s[1].listed);
        assert_eq!(t[6], "Paid 9.50 for tea");
        assert_eq!(start("1871 was dry"), ("1871 was dry", false, None));
    }

    #[test]
    fn mixed_up_facts_are_told_from_other_words() {
        let n = Source::new(NOTE);
        for right in [
            "Nora opened at 7.",
            "The summer party was fun, with 60 people attending.",
            "There's 1240 left after the sails were paid for.",
            "Mr. Hill will ask the council if a permit is needed.",
        ] {
            assert!(matches!(n.check(right, false), Is::There(_)), "{right}");
        }
        for wrong in [
            "Nora sailed at seven.",
            "Mr. Hill asked about a permit for the summer party.",
            "There is $1,240 left after the new sails.",
            "There is 1,300 left after the new sails.",
            "Mr. Hill asked the council whether we need a permit.",
            "There is 1,240 euros left after the new sails.",
            "Mr. Hill said he'd ask the council whether the council needs a permit.",
            "The sails were not paid for.",
            "Nora opened at seven and is now fixed.",
            "Date: Friday, 12 May. The committee of the sailing club.",
            "Nora opened at seven with Priscilla.",
            "The user will ask the council whether a permit is needed.",
            "Nora opened at seven and would ask the council about a permit.",
        ] {
            assert!(matches!(n.check(wrong, false), Is::Wrong(_)), "{wrong}");
        }
        assert_eq!(
            n.check(
                "Everybody was delighted and hoped for a warm autumn.",
                false
            ),
            Is::Own
        );
    }

    #[test]
    fn what_is_wrong_gives_way_and_what_is_new_is_named() {
        let n = Source::new(NOTE);
        let said = "* Nora sailed at seven.\n* The party was fun last year.\n* A warm autumn would delight everybody.";
        let c = checked(&n, said, Wrong::PutRight, &|_, _| false);
        assert_eq!(c.swapped, 1);
        assert_eq!(c.own, ["A warm autumn would delight everybody."]);
        assert_eq!(
            c.text,
            "* Nora opened at seven.\n* The party was fun last year.\n* A warm autumn would delight everybody."
        );
        assert!(marked(&c.text, &c.own).ends_with("everybody. *(the AI’s)*"));
        let c = checked(&n, "Nora sailed at seven.", Wrong::Named, &|_, _| false);
        assert_eq!((c.swapped, c.own.len()), (0, 1));
        assert!(marked(&c.text, &c.own).starts_with("*The AI’s idea"));
        let table = "| Who | What |\n| --- | --- |\n| Kim | Bakes |";
        let own = ["| Who | What |".to_string(), "| Kim | Bakes |".to_string()];
        assert!(
            marked(table, &own).contains(":*\n\n| Who"),
            "{}",
            marked(table, &own)
        );
        assert!(marked(table, &own[1..]).starts_with("*Partly the AI’s idea"));
        // "asked" of what he'd still ask
        let c = checked(
            &n,
            "Mr. Hill asked the council about a permit.",
            Wrong::PutRight,
            &|_, from| from == [3],
        );
        assert!(
            c.text.starts_with("Mr. Hill said he'd ask") && c.swapped == 1,
            "{c:?}"
        );
        // a summary doesn't join two facts, and each point is one
        let two = "- Nora opened at seven and Mr. Hill said he'd ask about a permit.\n- Dear all,";
        assert_eq!(checked(&n, two, Wrong::PutRight, &|_, _| false).swapped, 0);
        assert_eq!(
            checked(&n, two, Wrong::PutRightStrictly, &|_, _| false).text,
            "- Nora opened at seven.\n- Mr. Hill said he'd ask the council whether we need a permit."
        );
        assert!(turned_round(
            "Rosa is sure about it",
            &["Rosa isn't sure about it"]
        ));
        assert!(!turned_round(
            "Rosa isn't sure",
            &["Rosa isn't sure about it"]
        ));
        let of = |s: &str| super::said(s).words;
        assert!(
            of("Closed on May 25th").contains(&"maymonth".to_string())
                && of("It may rain").len() == 1
        );
        // what was put back isn't said a second time
        let twice = "Nora sailed at seven. Nora opened at 7, and the party was fun.";
        assert_eq!(
            checked(&n, twice, Wrong::PutRight, &|_, _| false).text,
            "Nora opened at seven. The summer party was fun last year, about sixty people came."
        );
        for (new, old, soon) in [
            ("Ben sent the form", "Ben will send the form", true),
            ("She planned the trip", "She has to plan the trip", true),
            (
                "The hall needs to be booked",
                "I have to book the hall",
                false,
            ),
            (
                "Ben wrote to them",
                "Ben wrote to them and will write again",
                false,
            ),
        ] {
            assert_eq!(done_too_soon(new, old), soon, "{new}");
        }
        assert_eq!(without_lead("**Price.** We settled."), "We settled.");
        assert!(n.sentences[0].title && !n.sentences[1].title);
    }

    #[test]
    fn other_languages_are_held_against_themselves() {
        let es = "Marta va a llamar al pintor esta semana. Tenemos que cambiar la cerradura del portal antes de mayo. El \
                  ascensor ya está arreglado y costó 900 euros.";
        let n = Source::new(es);
        assert!(matches!(
            n.check("Marta va a llamar al pintor.", false),
            Is::There(_)
        ));
        assert!(matches!(
            n.check("Marta va a cambiar la cerradura del ascensor.", false),
            Is::Wrong(_)
        ));
        let de = Source::new(
            "Anna schickt dem Kunden bis Mittwoch das Angebot. Der Umsatz lag bei 12.000 Euro.",
        );
        assert!(matches!(
            de.check("Anna schickt bis Mittwoch das Angebot.", false),
            Is::There(_)
        ));
        assert!(matches!(
            de.check("Der Umsatz lag bei 15.000 Euro.", false),
            Is::Wrong(_)
        ));
        let zh = Source::new("明天要给医生打电话。会议在三号。");
        assert!(matches!(
            zh.check("明天给医生打电话。", false),
            Is::There(_)
        ));
    }
}
