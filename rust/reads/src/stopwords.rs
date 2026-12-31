//! pytts/stopwords.py: the little words left out of word clouds, of the words a search must find,
//! and of the names the knowledge graph picks out. English and Roman Urdu built in, the user's added
//! (stopwords_add, and the older wordcloud_stopwords), built-in ones counted after all taken back
//! (stopwords_keep), and where they apply (stopwords_use: search, clouds, graph).

use std::collections::BTreeSet;
use std::sync::RwLock;

use fusion_config::settings::Settings;
use pycompat::{Dict, Py};

use crate::words::{NOT_NAMES_UR, STOP_EN, STOP_UR, STOPWORDS, Words, norm};

pub const USES: [&str; 3] = ["search", "clouds", "graph"];

struct State {
    add: Words,
    keep: Words,
    used: Vec<String>,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

fn with<T>(f: impl FnOnce(&State) -> T) -> T {
    let g = STATE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match g.as_ref() {
        Some(s) => f(s),
        None => f(&State {
            add: Words::new(),
            keep: Words::new(),
            used: USES.iter().map(|u| u.to_string()).collect(),
        }),
    }
}

/// `str.strip("'\"")`.
fn strip_quotes(s: &str) -> &str {
    s.trim_matches(|c| c == '\'' || c == '"')
}

/// `_split(text)`: a list's items, or the words of a text (spaces, commas, semicolons between),
/// normalised, each once.
pub fn split(text: &Py) -> Vec<String> {
    let items: Vec<String> = match text {
        Py::List(v) | Py::Tuple(v) => v.iter().map(Py::to_str).collect(),
        other => {
            let t = if other.truthy() {
                other.to_str()
            } else {
                String::new()
            };
            pycompat::re!(r"[\s,;]+").split_plain(&t)
        }
    };
    let mut out: Vec<String> = Vec::new();
    for w in items {
        let w = norm(strip_quotes(pycompat::strip(&w)));
        if !w.is_empty() && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// `getattr(cfg, name)`: every one of these is a setting, so its default never applies.
fn setting(cfg: &Settings, name: &str) -> Py {
    cfg.get(name).clone()
}

/// Take the lists from the settings (at start and whenever the settings change).
pub fn configure(cfg: &Settings) {
    let mut add = split(&setting(cfg, "stopwords_add"));
    add.extend(split(&setting(cfg, "wordcloud_stopwords")));
    let keep = split(&setting(cfg, "stopwords_keep"));
    let used = split(&setting(cfg, "stopwords_use"))
        .into_iter()
        .filter(|u| USES.contains(&u.as_str()))
        .collect();
    *STATE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(State {
        add: add.into_iter().collect(),
        keep: keep.into_iter().collect(),
        used,
    });
}

/// The stop words for one use (empty when they're switched off for it).
pub fn words(used_for: &str) -> Words {
    with(|s| {
        if !s.used.iter().any(|u| u == used_for) {
            return Words::new();
        }
        let graph = used_for == "graph";
        STOPWORDS
            .union(&s.add)
            .chain(NOT_NAMES_UR.iter().filter(|_| graph))
            .filter(|w| !s.keep.contains(*w))
            .cloned()
            .collect()
    })
}

pub fn is_stop(word: &str, used_for: &str) -> bool {
    let w = norm(word);
    let stop = words(used_for);
    stop.contains(&w) || w.split('\'').next().is_some_and(|h| stop.contains(h))
}

fn sorted(words: &Words) -> Py {
    let set: BTreeSet<&String> = words.iter().collect();
    Py::List(set.into_iter().map(|w| Py::Str(w.clone())).collect())
}

fn key(k: &str) -> Py {
    Py::Str(k.into())
}

pub fn view(cfg: &Settings) -> Py {
    configure(cfg);
    with(|s| {
        let mut d = Dict::new();
        d.insert(key("english"), sorted(&STOP_EN));
        d.insert(key("roman_urdu"), sorted(&STOP_UR));
        d.insert(key("not_names"), sorted(&NOT_NAMES_UR));
        d.insert(key("add"), sorted(&s.add));
        d.insert(key("keep"), sorted(&s.keep));
        d.insert(
            key("use"),
            Py::List(
                USES.iter()
                    .filter(|u| s.used.iter().any(|x| x == *u))
                    .map(|u| key(u))
                    .collect(),
            ),
        );
        d.insert(key("uses"), Py::List(USES.iter().map(|u| key(u)).collect()));
        Py::Dict(d)
    })
}

/// The settings to save for an edit: whole lists (add, keep, use) or single words (leave_out: one
/// more stop word; count: a stop word to count after all).
pub fn changes(
    cfg: &Settings,
    add: Option<&Py>,
    keep: Option<&Py>,
    used: Option<&Py>,
    leave_out: Option<&Py>,
    count: Option<&Py>,
) -> Dict {
    let mut cur_add = split(&setting(cfg, "stopwords_add"));
    cur_add.extend(split(&setting(cfg, "wordcloud_stopwords")));
    let cur_keep = split(&setting(cfg, "stopwords_keep"));
    let mut new_add = add.map_or(cur_add, split);
    let mut new_keep = keep.map_or(cur_keep, split);
    let empty = Py::Str(String::new());
    let truthy = |v: Option<&Py>| match v {
        Some(v) if v.truthy() => v.clone(),
        _ => empty.clone(),
    };
    for w in split(&truthy(leave_out)) {
        if let Some(i) = new_keep.iter().position(|x| *x == w) {
            new_keep.remove(i);
        }
        if !STOPWORDS.contains(&w) && !new_add.contains(&w) {
            new_add.push(w);
        }
    }
    for w in split(&truthy(count)) {
        if let Some(i) = new_add.iter().position(|x| *x == w) {
            new_add.remove(i);
        }
        if (STOPWORDS.contains(&w) || NOT_NAMES_UR.contains(&w)) && !new_keep.contains(&w) {
            new_keep.push(w);
        }
    }
    let mut out = Dict::new();
    out.insert(key("stopwords_add"), Py::Str(new_add.join(", ")));
    out.insert(key("stopwords_keep"), Py::Str(new_keep.join(", ")));
    out.insert(key("wordcloud_stopwords"), Py::Str(String::new()));
    if let Some(u) = used {
        let kept: Vec<String> = split(u)
            .into_iter()
            .filter(|x| USES.contains(&x.as_str()))
            .collect();
        out.insert(key("stopwords_use"), Py::Str(kept.join(", ")));
    }
    out
}

/// A search's plain words without its stop words, when that leaves something to look for.
pub fn drop_from_query(words_: &[String]) -> Vec<String> {
    let stop = words("search");
    if stop.is_empty() || words_.len() < 2 {
        return words_.to_vec();
    }
    let kept: Vec<String> = words_
        .iter()
        .filter(|w| !stop.contains(&norm(w)))
        .cloned()
        .collect();
    if kept.is_empty() {
        words_.to_vec()
    } else {
        kept
    }
}

/// The words a question starts with (English, Roman Urdu, Hindi and Punjabi).
const ASKING: [&str; 26] = [
    "who", "whom", "whose", "what", "when", "where", "why", "which", "how", "kya", "kab", "kahan",
    "kidhar", "kaun", "kon", "kis", "kyun", "kyon", "kaise", "kitna", "kitne", "kitni", "kithe",
    "kadon", "kiwen", "kinna",
];
/// Words that ask only as the first of several.
const MAYBE: [&str; 22] = [
    "did",
    "does",
    "do",
    "is",
    "are",
    "was",
    "were",
    "can",
    "could",
    "should",
    "has",
    "have",
    "had",
    "will",
    "would",
    "tell",
    "explain",
    "summarise",
    "summarize",
    "describe",
    "compare",
    "list",
];
/// Words that ask wherever they stand.
const ANYWHERE: [&str; 40] = [
    "kab",
    "kahan",
    "kidhar",
    "kaun",
    "kyun",
    "kyon",
    "kaise",
    "kitna",
    "kitne",
    "kitni",
    "kithe",
    "kadon",
    "kiwen",
    "kinna",
    "کیا",
    "کب",
    "کہاں",
    "کدھر",
    "کون",
    "کیوں",
    "کیسے",
    "کتنا",
    "کتنے",
    "کتنی",
    "کتھے",
    "کدوں",
    "کیویں",
    "کنا",
    "क्या",
    "कब",
    "कहाँ",
    "कहां",
    "कौन",
    "क्यों",
    "कैसे",
    "कितना",
    "कितने",
    "ਕਦੋਂ",
    "ਕਿੱਥੇ",
    "ਕੌਣ",
];

/// Whether what was typed asks something, rather than names something to find.
pub fn asks(q: &str) -> bool {
    let q = q.trim();
    if q.ends_with(['?', '؟', '？']) {
        return q.split_whitespace().count() > 1;
    }
    let words: Vec<String> = q
        .split_whitespace()
        // (an operator isn't part of the question)
        .filter(|w| !w.contains(':') && !w.starts_with('-'))
        .map(|w| {
            w.trim_matches(|c: char| c.is_ascii_punctuation())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let Some(first) = words.first() else {
        return false;
    };
    let first = first.split(['\'', '’']).next().unwrap_or(first);
    words.len() >= 3
        && (ASKING.contains(&first) || words.iter().any(|w| ANYWHERE.contains(&w.as_str())))
        || words.len() >= 4 && MAYBE.contains(&first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_and_searches() {
        for q in [
            "when did we sign the lease",
            "what is the rent?",
            "who's coming to the party",
            "did Sara send the invoice",
            "party kab hai",
            "کرایہ کتنا ہے",
            "how much was the caterer type:email",
        ] {
            assert!(asks(q), "{q}");
        }
        for q in [
            "",
            "lease",
            "?",
            "budget 2019..2023",
            "will smith",
            "who type:email",
            "annual report pdf",
        ] {
            assert!(!asks(q), "{q}");
        }
    }
}
