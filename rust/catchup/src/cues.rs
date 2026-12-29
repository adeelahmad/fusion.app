//! What people say they'll do for each other, and what is going on in their lives, found in a conversation's lines by
//! rules: no model, nothing leaves the computer, and nothing is said that isn't in the words. Every find is a line and
//! its sentence, quoted as said.
//!
//! - **Said:** "I'll send you the photos on Friday", "main kal bhej dunga". The verb must be one people keep for each
//!   other (send, call, bring, pay…), or the sentence must say for whom or by when.
//! - **Agreed to:** "Could you send me the address?", then "Sure" from the other person.
//! - **News:** something of theirs worth asking about later (an exam, an operation, a trip, someone ill), said by them.
//!
//! The rules would rather miss one than bring up small talk: a page of false promises is worse than none. English is
//! read in the line or in its translation; Roman Urdu, Urdu, Hindi and Punjabi by their future endings.

use std::sync::LazyLock;

use regex::Regex;

use crate::when::{Day, Pattern, due, has, pattern};

/// A line of a conversation: who (their place among the speakers) and what.
#[derive(Debug, Clone, Default)]
pub struct Said {
    pub idx: i64,
    pub t0: Option<f64>,
    pub who: usize,
    pub text: String,
    /// Its English translation, when it has one.
    pub english: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Promise,
    News,
}

/// How a find's `text` reads, so that names can take the place of "you" and "me" when it's shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// In the words of the one who will do it: "send you the photos".
    Said,
    /// In the words of the one who asked: "send me the photos".
    Asked,
    /// As it is (a sentence in another language, or a model's own words).
    Plain,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::Said => "said",
            Shape::Asked => "asked",
            Shape::Plain => "plain",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: Kind,
    /// Its place in the lines given.
    pub line: usize,
    /// Who will do it, or whose news it is.
    pub from: usize,
    /// Whom it's for: the one spoken to, when that's clear.
    pub to: Option<usize>,
    pub text: String,
    pub shape: Shape,
    /// The sentence, as said.
    pub quote: String,
    pub due: Option<Day>,
    /// What the news is of ([`THINGS`]), or the verb of a promise.
    pub topic: String,
}

/// Verbs people keep for each other: enough alone.
const STRONG: &str = "send|call|ring|phone|text|message|email|e-mail|bring|pay|lend|return|transfer|book|forward|\
                      introduce|share|deliver|remind|invite|drop|pick|order|print|whatsapp|repay|fix|sign|collect|post";
/// Verbs that need a "for you", a "by Friday" or a promise beside them.
const WEAK: &str = "get|take|do|make|come|go|look|put|talk|speak|read|show|check|find|ask|plan|help|meet|give|write|\
                    finish|cook|visit|arrange|organise|organize|set|teach|review|join|cover|draft|prepare|reply|\
                    answer|follow|confirm|cancel|schedule|buy|sort|drive|upload|let";
const FILLER: &str = "(?:(?:definitely|also|just|then|certainly|personally|go and|go|try to|try and|make sure to|\
                      make sure I|be sure to|remember to|have to|gladly|happily|quickly) )*";

static COMMIT: Pattern = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(I(?:['’]?ll| will| shall)|I(?:['’]?m| am) (?:going to|gonna)|let me|I promise (?:to|I(?:['’]?ll| will))|I can|we(?:['’]ll| will)) {FILLER}(({STRONG}|{WEAK})\b(?:[^,;:]*))"
    ))
    .ok()
});
static REQUEST: Pattern = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?:\b(?:can|could|will|would) you (?:please |maybe |just |also )*|\bplease |\b(?:don['’]?t forget|remember) to |\bmake sure you )(({STRONG}|{WEAK})\b(?:[^,;:?]*))"
    ))
    .ok()
});
pattern!(
    THERE,
    r"(?i)^(?:drive|take|meet|visit|join) you\b (?:to|at|from|in|on|there|home)\b"
);
pattern!(FOR_YOU, r"(?i)\b(?:you|your|yours)\b");
pattern!(
    PROMISED,
    r"(?i)\b(?:promise|definitely|make sure|don['’]?t worry|for sure|certainly)\b"
);
// said of someone else's words, supposed, or not meant: "he said I'll call", "I don't think I'll", "I was like"
pattern!(
    NOT_MEANT,
    r"(?i)(?:\b(?:said|says|told|tell|thought|think|wish|doubt|imagine|suppose|like|whether|unless|if|when|once|every time|until|hope|don['’]?t know)(?: that)?(?: \w+)?,? *|\bnot )$"
);
// "I'll tell you what", "I'll give you that", "I'll come to that": ways of talking, not promises
pattern!(
    IDIOM,
    r"(?i)^(?:give you (?:that|an example|one example)|come (?:back )?to (?:that|this|it)|get (?:back )?to (?:that|this|it)\b|get (?:it|that)$|take (?:it|that|this)$|put it (?:this|that) way|show you what I mean|go (?:first|ahead|now|with)|look at (?:it|that) (?:this|that) way|ask you (?:something|a question|this)|check (?:it )?(?:now|real quick)|do (?:it|that|this)$|make (?:it|this) (?:quick|short|brief)|bring (?:it|that|this) up|call it|let (?:it|that|them|him|her) |read (?:it|this|that) (?:out|to you)|talk about|speak (?:about|to that)|pick (?:it|this|that)$|share my screen|let you (?:go|finish|speak|talk|decide|continue|in on)|have)"
);
pattern!(
    NOW,
    r"(?i)\b(?:right now|now|for a (?:second|minute|sec)|right back|in a (?:second|minute|sec))\b"
);
pattern!(
    YES,
    r"(?i)^\W*(?:oh |ah |um |uh |hmm,? )*(?:yes|yeah|yep|yup|sure|of course|ok|okay|no problem|no worries|will do|absolutely|definitely|certainly|gladly|got it|haan|han|haanji|ji|jee|theek|thik|zaroor|zarur|bilkul|acha|achha|done|consider it done|i will|i['’]ll)\b|^\W*(?:ہاں|جی|ٹھیک|ضرور|بالکل|हाँ|हां|जी|ठीक|ज़रूर|जरूर|ਹਾਂ|ਜੀ|ਠੀਕ|ਜ਼ਰੂਰ)"
);
pattern!(
    BUT_NO,
    r"(?i)\b(?:can['’]?t|cannot|won['’]?t|couldn['’]?t|not (?:sure|possible|now)|unfortunately|already (?:did|sent|done)|but)\b"
);
// asked for at the table, not for later
pattern!(
    HERE,
    r"(?i)^(?:pass|hold|repeat|speak|look at (?:this|that)|give me a (?:second|minute|sec|hand)|come here|go (?:on|ahead)|let me|do me|put (?:it|that) down|check (?:this|that)$|show me$|read (?:this|that|it)|help me understand|talk|get (?:this|that|it)$|make sense|take a (?:look|seat)|call (?:it|that|this)\b|pick up$)"
);

// the future, first person: Roman Urdu and Punjabi (dunga, karun ga, bhej doongi, lawanga), then each script
pattern!(
    WILL_ROMAN,
    r"(?i)\b(?:[a-z]{1,8}?(?:u|oo|un|oon|aun|aoon|aoun)\s?g[ai]|[a-z]{1,8}?aa?n\s?g[ai])\b"
);
// words that only end the same way
pattern!(
    NOT_WILL,
    r"(?i)\b(?:manga|mangi|ganga|nanga|nangi|ranga|tanga|danga|changa|changi|panga|langa)\b"
);
pattern!(
    WILL_SCRIPTS,
    r"[وؤ](?:ں|ن)\s?گ[ای]|[ूऊ][ंँ]?\s?ग[ाी]|ਾਂਗ[ਾੀ]|ਵਾਂਗ[ਾੀ]|ਆਂਗ[ਾੀ]"
);
pattern!(
    KEEP_ROMAN,
    r"(?i)\b(?:bhej|bhaij|call|phone|fon|msg|message|bata|bta|dass|pooch|puch|puchh|send|pay|wapas|wapis|paise|paisay|le aa|la d|le kar|leke|lekar|mil|email|whatsapp|book|share|chhor|chor|dila|dilwa|karwa|krwa)[a-z]*\b"
);
pattern!(
    KEEP_SCRIPTS,
    r"بھیج|کال|فون|بتا|پوچھ|واپس|پیسے|لے آ|لا د|میسج|भेज|कॉल|फ़ोन|फोन|बता|पूछ|वापस|पैसे|ले आ|ला दू|मैसेज|ਭੇਜ|ਕਾਲ|ਫੋਨ|ਫ਼ੋਨ|ਦੱਸ|ਪੁੱਛ|ਵਾਪਸ|ਪੈਸੇ|ਲੈ ਆ"
);
pattern!(
    NOT_LOCAL,
    r"(?i)\b(?:nahi|nahin|nai|nhi|nahee|agar|je|shayad|kya|kyun|kaise)\b|نہیں|اگر|شاید|नहीं|अगर|शायद|ਨਹੀਂ|ਜੇ |ਸ਼ਾਇਦ"
);

/// Something in someone's life, and how to ask after it once it has been (`{w}`: whose, "their daughter's").
pub struct Thing {
    pub key: &'static str,
    /// As it's shown: "exam".
    pub name: &'static str,
    pub after: &'static str,
    words: &'static str,
}

/// In this order: the first that is said is the one.
pub const THINGS: [Thing; 19] = [
    Thing {
        key: "results",
        name: "results",
        after: "Did {w} results come?",
        words: r"(?:test |exam |blood test |scan |biopsy )?results?",
    },
    Thing {
        key: "driving",
        name: "driving test",
        after: "How did {w} driving test go?",
        words: r"driving test",
    },
    Thing {
        key: "exam",
        name: "exam",
        after: "How did {w} exam go?",
        words: r"(?:\w+ )?(?:exams?|finals)",
    },
    Thing {
        key: "interview",
        name: "interview",
        after: "How did {w} interview go?",
        words: r"(?:job |second |final )?interview",
    },
    Thing {
        key: "operation",
        name: "operation",
        after: "How did {w} operation go?",
        words: r"(?:\w+ )?(?:surgery|operation)",
    },
    Thing {
        key: "appointment",
        name: "appointment",
        after: "How did {w} appointment go?",
        words: r"(?:hospital|doctor['’]?s?|dentist|clinic) appointment|appointment",
    },
    Thing {
        key: "wedding",
        name: "wedding",
        after: "How was {w} wedding?",
        words: r"wedding|nikah|walima",
    },
    Thing {
        key: "engagement",
        name: "engagement",
        after: "How was {w} engagement?",
        words: r"engagement",
    },
    Thing {
        key: "graduation",
        name: "graduation",
        after: "How was {w} graduation?",
        words: r"graduation",
    },
    Thing {
        key: "birthday",
        name: "birthday",
        after: "How was {w} birthday?",
        words: r"birthday",
    },
    Thing {
        key: "anniversary",
        name: "anniversary",
        after: "How was {w} anniversary?",
        words: r"anniversary",
    },
    Thing {
        key: "trip",
        name: "trip",
        after: "How was {w} trip?",
        words: r"(?:\w+ )?(?:trip|holiday|vacation)",
    },
    Thing {
        key: "flight",
        name: "flight",
        after: "How was {w} flight?",
        words: r"flight",
    },
    Thing {
        key: "job",
        name: "new job",
        after: "How is {w} new job going?",
        words: r"new job|first day at work",
    },
    Thing {
        key: "home",
        name: "new home",
        after: "How is {w} new home?",
        words: r"new (?:house|home|flat|apartment|place)",
    },
    Thing {
        key: "visa",
        name: "visa",
        after: "Any news on {w} visa?",
        words: r"visa",
    },
    Thing {
        key: "presentation",
        name: "presentation",
        after: "How did {w} presentation go?",
        words: r"(?:big )?presentation|audition|recital",
    },
    Thing {
        key: "match",
        name: "match",
        after: "How did {w} match go?",
        words: r"(?:\w+ )?(?:match|tournament|marathon)",
    },
    Thing {
        key: "funeral",
        name: "funeral",
        after: "How are they since {w} funeral?",
        words: r"funeral|janaza",
    },
];

pub fn thing(key: &str) -> Option<&'static Thing> {
    THINGS.iter().find(|t| t.key == key)
}

const FAMILY: &str = "mum|mom|mother|dad|father|wife|husband|partner|son|daughter|brother|sister|kid|kids|baby|\
                      grandmother|grandfather|grandma|grandpa|nan|uncle|aunt|cousin|niece|nephew|friend|dog|cat|boy|girl|parents";

static MINE: LazyLock<Vec<Option<Regex>>> = LazyLock::new(|| {
    THINGS
        .iter()
        .map(|t| {
            Regex::new(&format!(
                r"(?i)\b(?:(?:my|our) (?:(?:\w+ )?(\w+)['’]s? )?(?:{w})|(?:I(?:['’]?ve| have)(?: got)?|I(?:['’]?m| am) (?:having|getting|starting|going (?:on|for)|taking|moving (?:in)?to)) (?:my |an? |the |our |some )?(?:{w}))\b",
                w = t.words
            ))
            .ok()
        })
        .collect()
});
static FAMILY_HAS: LazyLock<Vec<Option<Regex>>> = LazyLock::new(|| {
    THINGS
        .iter()
        .map(|t| {
            Regex::new(&format!(
                r"(?i)\bmy (?:\w+ )?({FAMILY}) (?:has|is (?:having|getting|starting|going (?:on|for)))(?: got)? (?:his |her |their |an? |the )?(?:{w})\b",
                w = t.words
            ))
            .ok()
        })
        .collect()
});
static ILL: Pattern = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\bmy (?:\w+ )?({FAMILY})(?:['’]s| is|['’]s been| has been| was| are) (?:\w+ )?(?:ill|sick|unwell|not (?:\w+ )?well|in (?:the )?hospital|poorly|in intensive care|recovering)\b"
    ))
    .ok()
});
pattern!(
    ILL_ME,
    r"(?i)\bI(?:['’]?m| am|['’]?ve been| have been) (?:\w+ )?(?:ill|sick|unwell|in (?:the )?hospital)\b(?: (of))?"
);
pattern!(
    ILL_LOCAL,
    r"(?i)\b(?:mer[aeiy]|sad[aeiy]|hamar[aeiy]) (ammi|amma|mummy|walida|abbu|abba|abu|walid|bet[aiy]|bhai|behan|bhen|biwi|dost|nani|nana|dadi|dada)\b.{0,24}\b(?:beemar|bimar|bemar|hospital|haspatal|tabiyat|tabiat)"
);
static LOCAL_THING: Pattern = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:mer[aeiy]|sad[aeiy]|hamar[aeiy]) (?:(ammi|amma|mummy|walida|abbu|abba|abu|walid|bet[aiy]|bhai|behan|bhen|biwi|dost) k[aei] )?(exam|exams|paper|papers|imtihan|interview|operation|shaadi|shadi|result|birthday|salgirah|flight|visa)\b",
    )
    .ok()
});
// over already, as it was told: there's nothing left to ask
pattern!(
    OVER,
    r"(?i)\b(?:was|were|went|had|last (?:week|month|year|night)|yesterday|ago|used to|passed|finished|done|cancelled|canceled|tha|thi|thay|gaya|gayi|hogaya|ho gaya)\b"
);

#[cfg(test)]
pub(crate) fn compiled() -> bool {
    let one = [
        &COMMIT,
        &REQUEST,
        &FOR_YOU,
        &THERE,
        &PROMISED,
        &NOT_MEANT,
        &IDIOM,
        &NOW,
        &YES,
        &BUT_NO,
        &HERE,
        &WILL_ROMAN,
        &WILL_SCRIPTS,
        &NOT_WILL,
        &KEEP_ROMAN,
        &KEEP_SCRIPTS,
        &NOT_LOCAL,
        &ILL,
        &ILL_ME,
        &ILL_LOCAL,
        &LOCAL_THING,
        &OVER,
    ];
    one.iter().all(|p| p.is_some())
        && MINE.iter().chain(FAMILY_HAS.iter()).all(Option::is_some)
        && crate::when::patterns().iter().all(|p| p.is_some())
}

fn relative(w: &str) -> String {
    match w.to_lowercase().as_str() {
        "ammi" | "amma" | "mummy" | "walida" | "mum" | "mom" => "mother",
        "abbu" | "abba" | "abu" | "walid" | "dad" => "father",
        "beta" => "son",
        "beti" | "bety" => "daughter",
        "bhai" => "brother",
        "behan" | "bhen" => "sister",
        "biwi" => "wife",
        "dost" => "friend",
        "nani" | "dadi" | "grandma" | "nan" => "grandmother",
        "nana" | "dada" | "grandpa" => "grandfather",
        other => return other.to_string(),
    }
    .to_string()
}

/// A line's sentences.
pub fn sentences(t: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut a = 0;
    let chars: Vec<(usize, char)> = t.char_indices().collect();
    for (k, &(b, c)) in chars.iter().enumerate() {
        let end = b + c.len_utf8();
        let last = chars.get(k + 1).is_none_or(|(_, n)| n.is_whitespace());
        if matches!(c, '?' | '!' | '؟' | '۔' | '।' | '\n') || (c == '.' && last) || c == '…' {
            out.push(&t[a..end]);
            a = end;
        }
    }
    out.push(&t[a..]);
    out.into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

pattern!(
    CUT,
    r"(?i)(?:\s*[.!?…]+$|\s+(?:because|cause|cuz|so that|so you|so we|then|and then|and I|and we|but|if|when I|as soon as|okay|ok|right|alright|yeah|I think|though|anyway)\b.*$|\s+-.*$)"
);

/// What's to be done, from the verb on, without the reasons that follow; None when too little is left to mean anything.
fn short(t: &str) -> Option<String> {
    let cut = CUT
        .as_ref()
        .map_or_else(|| t.into(), |r| r.replace(t.trim(), ""));
    let t = cut.trim().trim_end_matches(['.', '!', '?', ',', ' ']);
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.is_empty() || t.chars().count() > 400 {
        return None;
    }
    let mut out = words.iter().take(16).copied().collect::<Vec<_>>().join(" ");
    if words.len() > 16 {
        out.push('…');
    }
    Some(out)
}

fn verb_of(list: &str, v: &str) -> bool {
    list.split('|').any(|x| x.trim().eq_ignore_ascii_case(v))
}

/// A promise in one English sentence: (what, verb).
fn committed(s: &str) -> Option<(String, String)> {
    let c = COMMIT.as_ref()?.captures(s)?;
    let (all, opener, rest, verb) = (
        c.get(0)?,
        c.get(1)?.as_str(),
        c.get(2)?.as_str(),
        c.get(3)?.as_str(),
    );
    let before = &s[..all.start()];
    if has(&NOT_MEANT, before) || has(&IDIOM, rest) || has(&NOW, rest) {
        return None;
    }
    let opener = opener.to_lowercase();
    if s.ends_with('?') && (opener == "let me" || opener.contains("can")) {
        return None;
    }
    // "let me" and "I can" offer more than they promise, and "let me check" is said while checking
    let mut n = if verb_of(STRONG, verb) { 2 } else { 0 };
    n += i32::from(has(&FOR_YOU, rest));
    // a lift, or being there: "I'll drive you to the hospital"
    n += i32::from(has(&THERE, rest));
    n += 2 * i32::from(has(&PROMISED, all.as_str()) || has(&PROMISED, s));
    n += i32::from(due(s, Day(0)).is_some());
    if opener == "let me" || opener == "i can" || opener.starts_with("we") {
        n -= 1;
    }
    // "let you know" alone is a promise too
    if rest.to_lowercase().starts_with("let you know") {
        n += 1;
    }
    if n < 2 {
        return None;
    }
    let what = short(rest)?;
    // "I'll send it": what is unclear, but the quote beside it says; one word ("I'll call") needs a day
    if what.split_whitespace().count() < 2 && due(s, Day(0)).is_none() && !has(&PROMISED, s) {
        return None;
    }
    Some((what, verb.to_lowercase()))
}

/// Something asked for in one English sentence: (what, verb).
fn requested(s: &str) -> Option<(String, String)> {
    let c = REQUEST.as_ref()?.captures(s)?;
    let (all, rest, verb) = (c.get(0)?, c.get(1)?.as_str(), c.get(2)?.as_str());
    if has(&NOT_MEANT, &s[..all.start()]) || has(&HERE, rest) || has(&NOW, rest) {
        return None;
    }
    if !verb_of(STRONG, verb)
        && due(s, Day(0)).is_none()
        && !all.as_str().to_lowercase().contains("forget")
    {
        return None;
    }
    let what = short(rest)?;
    (what.split_whitespace().count() >= 2).then(|| (what, verb.to_lowercase()))
}

/// A promise in a sentence of Urdu, Hindi or Punjabi, in Latin letters or its own.
fn committed_local(s: &str) -> bool {
    if s.split_whitespace().count() < 2 || s.ends_with(['?', '؟']) || has(&NOT_LOCAL, s) {
        return false;
    }
    let will = has(&WILL_SCRIPTS, s) || (has(&WILL_ROMAN, s) && !has(&NOT_WILL, s));
    will && (has(&KEEP_ROMAN, s) || has(&KEEP_SCRIPTS, s) || due(s, Day(0)).is_some())
}

/// The news in one sentence: (what it is of, whose and what: "their daughter’s exam").
fn news(s: &str) -> Option<(String, String)> {
    let person =
        |w: Option<regex::Match>| w.map(|m| m.as_str().to_string()).filter(|w| !w.is_empty());
    let ill = |w: &str| ("ill".to_string(), format!("their {}", relative(w)));
    if let Some(c) = ILL.as_ref().and_then(|r| r.captures(s)) {
        return Some(ill(c.get(1)?.as_str()));
    }
    if let Some(c) = ILL_LOCAL.as_ref().and_then(|r| r.captures(s)) {
        return Some(ill(c.get(1)?.as_str()));
    }
    // "sick of it" isn't ill
    if let Some(c) = ILL_ME.as_ref().and_then(|r| r.captures(s))
        && c.get(1).is_none()
    {
        return Some(("ill".into(), "they".into()));
    }
    if has(&OVER, s) || s.ends_with('?') {
        return None;
    }
    for (k, t) in THINGS.iter().enumerate() {
        let hit = [MINE.get(k), FAMILY_HAS.get(k)]
            .into_iter()
            .flatten()
            .find_map(|r| r.as_ref().and_then(|r| r.captures(s)));
        if let Some(c) = hit {
            let whose = person(c.get(1))
                .map_or("their".to_string(), |w| format!("their {}’s", relative(&w)));
            return Some((t.key.into(), format!("{whose} {}", t.name)));
        }
    }
    let c = LOCAL_THING.as_ref()?.captures(s)?;
    let key = match c.get(2)?.as_str().to_lowercase().as_str() {
        "exam" | "exams" | "paper" | "papers" | "imtihan" => "exam",
        "shaadi" | "shadi" => "wedding",
        "result" => "results",
        "salgirah" | "birthday" => "birthday",
        "interview" => "interview",
        "operation" => "operation",
        "flight" => "flight",
        _ => "visa",
    };
    let whose =
        person(c.get(1)).map_or("their".to_string(), |w| format!("their {}’s", relative(&w)));
    Some((key.into(), format!("{whose} {}", thing(key)?.name)))
}

/// Whom a speaker is talking to: the only other one, or whoever else spoke last just before, else whoever answers.
fn spoken_to(lines: &[Said], at: usize, speakers: usize) -> Option<usize> {
    let me = lines.get(at)?.who;
    if speakers == 2 {
        return Some(1 - me.min(1));
    }
    let near = |k: usize| lines.get(k).map(|l| l.who).filter(|w| *w != me);
    (1..=2)
        .find_map(|d| at.checked_sub(d).and_then(near))
        .or_else(|| (1..=2).find_map(|d| near(at + d)))
}

/// Everything in a conversation's lines worth keeping, in order. `speakers`: how many there are; `day`: when it was.
pub fn find(lines: &[Said], speakers: usize, day: Option<Day>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    if speakers < 2 {
        return out;
    }
    let when = |s: &str| day.and_then(|d| due(s, d));
    for (k, l) in lines.iter().enumerate() {
        let said = sentences(&l.text);
        let english: Vec<&str> = l.english.as_deref().map(sentences).unwrap_or_default();
        let own = english.is_empty();
        let mut kept = false;
        for s in if own { &said } else { &english } {
            // a translation's sentence is quoted with the line it was said in
            let quote = if own {
                (*s).to_string()
            } else {
                l.text.trim().to_string()
            };
            if let Some((text, topic)) = committed(s) {
                out.push(Found {
                    kind: Kind::Promise,
                    line: k,
                    from: l.who,
                    to: spoken_to(lines, k, speakers),
                    text,
                    shape: Shape::Said,
                    quote: quote.clone(),
                    due: when(s),
                    topic,
                });
                kept = true;
            } else if let Some((text, topic)) = requested(s)
                && let Some(yes) = lines.iter().skip(k + 1).take(2).find(|x| x.who != l.who)
                && [Some(yes.text.as_str()), yes.english.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|a| has(&YES, a) && !has(&BUT_NO, a))
            {
                out.push(Found {
                    kind: Kind::Promise,
                    line: k,
                    from: yes.who,
                    to: Some(l.who),
                    text,
                    shape: Shape::Asked,
                    quote: format!(
                        "{quote} — {}",
                        sentences(&yes.text).first().copied().unwrap_or("")
                    ),
                    due: when(s).or_else(|| when(&yes.text)),
                    topic,
                });
                kept = true;
            }
            if let Some((topic, text)) = news(s) {
                out.push(Found {
                    kind: Kind::News,
                    line: k,
                    from: l.who,
                    to: None,
                    text,
                    shape: Shape::Plain,
                    quote,
                    due: when(s),
                    topic,
                });
                kept = true;
            }
        }
        if !kept {
            for s in &said {
                if committed_local(s) {
                    out.push(Found {
                        kind: Kind::Promise,
                        line: k,
                        from: l.who,
                        to: spoken_to(lines, k, speakers),
                        text: s.trim_end_matches(['.', '۔', '।', '!']).to_string(),
                        shape: Shape::Plain,
                        quote: (*s).to_string(),
                        due: when(s),
                        topic: String::new(),
                    });
                } else if !own && let Some((topic, text)) = news(s) {
                    out.push(Found {
                        kind: Kind::News,
                        line: k,
                        from: l.who,
                        to: None,
                        text,
                        shape: Shape::Plain,
                        quote: (*s).to_string(),
                        due: when(s),
                        topic,
                    });
                }
            }
        }
    }
    // the same thing said twice in a conversation is one: the last, which has the newest day
    let mut one: Vec<Found> = Vec::new();
    for f in out {
        let same = |g: &Found| {
            g.kind == f.kind
                && g.from == f.from
                && match f.kind {
                    Kind::News => g.text == f.text,
                    Kind::Promise => {
                        !f.topic.is_empty() && g.topic == f.topic && alike(&g.text, &f.text)
                    }
                }
        };
        if let Some(p) = one.iter().position(same) {
            let old = one.remove(p);
            one.push(Found {
                due: f.due.or(old.due),
                ..f
            });
        } else {
            one.push(f);
        }
    }
    one
}

/// What one letter says there is to do for the owner: what they promise in one of theirs (`mine`), or what they're asked
/// in one to them. `text`: the letter without the older ones it quotes; `day`: when it was sent.
pub fn in_letter(text: &str, mine: bool, day: Option<Day>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for s in sentences(&unwrapped(text)) {
        let hit = if mine { committed(s) } else { requested(s) };
        let Some((what, topic)) = hit else {
            continue;
        };
        // asked twice in one letter is asked once
        if out
            .iter()
            .any(|f| f.topic == topic && alike(&f.text, &what))
        {
            continue;
        }
        out.push(Found {
            kind: Kind::Promise,
            line: 0,
            from: usize::from(!mine),
            to: Some(usize::from(mine)),
            text: what,
            shape: if mine { Shape::Said } else { Shape::Asked },
            quote: s.to_string(),
            due: day.and_then(|d| due(s, d)),
            topic,
        });
    }
    out
}

/// A letter's lines as they were written: a program that sends it breaks long ones, in the middle of a sentence.
/// Its signature (after a line that's only "--") is left out.
fn unwrapped(text: &str) -> String {
    const BROKEN: usize = 50;
    let mut out = String::new();
    let mut last = 0;
    for l in text.lines() {
        let l = l.trim();
        if l == "--" {
            break;
        }
        if !out.is_empty() {
            out.push(if last >= BROKEN && !l.is_empty() {
                ' '
            } else {
                '\n'
            });
        }
        out.push_str(l);
        last = l.chars().count();
    }
    out
}

const COMMON: &str = "the|a|an|you|your|me|my|it|that|this|to|for|on|in|at|of|with|and|them|their|him|her|his|some|by|\
                      tomorrow|today|tonight|monday|tuesday|wednesday|thursday|friday|saturday|sunday|next|week|\
                      weekend|over|up|back|when|get|send|sent|call|called|bring|brought|share|shared|one|will|just|\
                      about|from|then|so|now|here|there|know|again|soon|later|after|before|before|yes|okay";

/// The words that say what a thing is, without endings: "the photos from Lahore" is photo, lahore.
pub fn meat(t: &str) -> Vec<String> {
    t.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2 && !COMMON.split('|').any(|c| c.trim() == *w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (meat(a), meat(b));
    if a.is_empty() || b.is_empty() {
        return a.is_empty() && b.is_empty();
    }
    a.iter().any(|w| b.contains(w))
}

/// A verb's past, for the ones whose doing people report ("I sent it"); None for the rest.
pub fn past(verb: &str) -> Option<&'static str> {
    Some(match verb {
        "send" => "sent",
        "bring" => "brought",
        "pay" => "paid",
        "lend" => "lent",
        "buy" => "bought",
        "book" => "booked",
        "forward" => "forwarded",
        "share" => "shared",
        "order" => "ordered",
        "fix" => "fixed",
        "return" => "returned",
        "transfer" => "transferred",
        "email" => "emailed",
        "print" => "printed",
        "drop" => "dropped",
        "pick" => "picked",
        "find" => "found",
        "write" => "wrote",
        "finish" => "finished",
        "check" => "checked",
        "ask" => "asked",
        "give" => "gave",
        "introduce" => "introduced",
        "make" => "made",
        "get" => "got",
        "sign" => "signed",
        "collect" => "collected",
        "post" => "posted",
        "review" => "reviewed",
        _ => return None,
    })
}

/// Whether a later line says that what was promised (`verb`, `text`) has been done: the verb in the past and one of
/// the same things. Only ever a hint: the owner says when it's done.
pub fn seems_done(line: &str, verb: &str, text: &str) -> bool {
    let Some(past) = past(verb) else {
        return false;
    };
    let l = line.to_lowercase().replace('’', "'");
    let words: Vec<&str> = l
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .collect();
    if !words.contains(&past)
        || ["not", "haven't", "hasn't", "didn't", "never"]
            .iter()
            .any(|n| words.contains(n))
    {
        return false;
    }
    let (a, b) = (meat(text), meat(&l));
    !a.is_empty() && a.iter().any(|w| b.contains(w))
}
