//! Which actions a request in plain words means: no tool list can hold every action (a small model reads a dozen, a
//! large one works better with fewer), so the ones nearest to what was asked go first. Words only: no model, no
//! network, the same answer every time.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::{Action, Page, all, pages};

/// An action found, and how near it is (0 to about 1 for each way of looking; over 1 when a phrase fits too).
#[derive(Debug, Clone, Copy)]
pub struct Found {
    pub action: &'static Action,
    pub score: f64,
    /// How much of its nearest phrase was said (0 to 1).
    pub said: f64,
}

/// Words that say nothing about what's wanted.
const QUIET: [&str; 62] = [
    "a", "an", "the", "my", "me", "i", "i'm", "im", "you", "your", "it", "its", "is", "are", "am",
    "be", "to", "of", "in", "on", "at", "for", "and", "or", "with", "from", "by", "please", "can",
    "could", "would", "will", "should", "do", "does", "did", "this", "that", "these", "those",
    "them", "some", "any", "all", "just", "now", "so", "then", "fusion", "want", "need", "like",
    "have", "has", "was", "were", "as", "about", "into", "if", "hey", "there",
];

/// Different words for one thing, brought to one.
fn same_as(w: &str) -> &str {
    match w {
        "photo" | "photograph" | "image" | "pic" => "picture",
        "movie" | "film" | "clip" => "video",
        "pdf" | "doc" | "paper" => "document",
        "show" | "list" | "display" | "see" | "view" => "show",
        "delete" | "drop" | "erase" | "trash" | "bin" | "discard" | "rid" | "throw" => "delete",
        "remove" | "take" => "remove",
        "make" | "create" | "new" | "build" => "make",
        "begin" | "start" | "launch" => "start",
        "halt" | "stop" | "cancel" | "abort" | "end" => "stop",
        "resume" | "continue" | "unpause" => "resume",
        "enable" | "activate" => "on",
        "disable" | "deactivate" => "off",
        "ram" => "memory",
        "mail" | "gmail" => "email",
        "conversation" | "meeting" | "call" => "recording",
        "flow" | "automation" => "workflow",
        "computer" | "machine" | "laptop" | "mac" | "pc" => "computer",
        "speaker" => "voice",
        "summary" | "summarize" | "summarise" | "recap" => "summary",
        "find" | "search" | "look" => "find",
        "cost" | "spent" | "spend" | "spending" | "money" => "spend",
        "song" | "tune" => "music",
        "room" | "disk" | "drive" => "space",
        "budget" | "limit" => "limit",
        w => w,
    }
}

/// A word without its ending, near enough.
fn stem(w: &str) -> String {
    let mut w = w.to_string();
    for (end, least) in [("ing", 6), ("ies", 5), ("ed", 5), ("es", 5), ("s", 4)] {
        if w.len() >= least && w.ends_with(end) && !w.ends_with("ss") {
            w.truncate(w.len() - end.len());
            if end == "ies" {
                w.push('y');
            }
            break;
        }
    }
    if w.len() >= 5 && w.ends_with('e') {
        w.pop();
    }
    w
}

/// The words that matter in a text, in order.
fn words(t: &str) -> Vec<String> {
    t.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\'').trim_end_matches("'s"))
        .filter(|w| !w.is_empty() && !QUIET.contains(w))
        .map(|w| {
            let one = same_as(w);
            let s = if one == w { stem(w) } else { stem(one) };
            // the stem may be one of the words with a twin ("photos" -> "photo" -> "picture")
            let twin = same_as(&s);
            if twin == s { s } else { stem(twin) }
        })
        .collect()
}

struct Doc {
    action: &'static Action,
    name: HashSet<String>,
    about: HashSet<String>,
    phrases: Vec<HashSet<String>>,
}

struct Index {
    docs: Vec<Doc>,
    /// How telling a word is: in few actions, much; in many, little.
    weight: HashMap<String, f64>,
    most: f64,
}

static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let docs: Vec<Doc> = all()
        .map(|a| Doc {
            action: a,
            name: words(&a.name.replace('_', " ")).into_iter().collect(),
            about: words(&format!("{} {}", a.area, a.summary))
                .into_iter()
                .collect(),
            phrases: a
                .say
                .split('|')
                .map(|p| words(p).into_iter().collect::<HashSet<_>>())
                .filter(|p| !p.is_empty())
                .collect(),
        })
        .collect();
    let mut seen: HashMap<String, f64> = HashMap::new();
    for d in &docs {
        let mut of: HashSet<&String> = d.name.iter().chain(&d.about).collect();
        of.extend(d.phrases.iter().flatten());
        for w in of {
            *seen.entry(w.clone()).or_default() += 1.0;
        }
    }
    let n = docs.len() as f64;
    let weight: HashMap<String, f64> = seen
        .into_iter()
        .map(|(w, c)| (w, (1.0 + n / c).ln()))
        .collect();
    Index {
        docs,
        weight,
        most: (1.0 + n).ln(),
    }
});

/// The actions nearest to what was asked, best first, at most `most`.
pub fn closest(asked: &str, most: usize) -> Vec<Found> {
    let ix = &*INDEX;
    let said: HashSet<String> = words(asked).into_iter().collect();
    if said.is_empty() {
        return Vec::new();
    }
    let w = |x: &String| ix.weight.get(x).copied().unwrap_or(ix.most);
    // (a word no action knows is a name or a subject: it doesn't count against one)
    let known: f64 = said
        .iter()
        .filter(|x| ix.weight.contains_key(*x))
        .map(w)
        .sum::<f64>()
        .max(1.0);
    let part = |of: &HashSet<String>| said.intersection(of).map(w).sum::<f64>();
    let mut out: Vec<Found> = ix
        .docs
        .iter()
        .map(|d| {
            let mut phrase = 0.0f64;
            let mut covered = 0.0f64;
            for p in &d.phrases {
                let hit = part(p);
                let whole: f64 = p.iter().map(w).sum();
                let (a, b) = (hit / whole.max(0.1), hit / known);
                if a + b > 0.0 {
                    phrase = phrase.max(2.0 * a * b / (a + b));
                }
                covered = covered.max(a);
            }
            let name: f64 = d.name.iter().map(w).sum();
            let hit = part(&d.name);
            let (a, b) = (hit / name.max(0.1), hit / known);
            let named = if a + b > 0.0 {
                2.0 * a * b / (a + b)
            } else {
                0.0
            };
            let about = part(&d.about) / known;
            Found {
                action: d.action,
                score: phrase + 0.7 * named + 0.5 * about,
                said: covered,
            }
        })
        .filter(|f| f.score > 0.0)
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.action.name.cmp(b.action.name))
    });
    out.truncate(most);
    out
}

/// The pages nearest to what was asked for, best first, at most `most`: the name counts most, then what can be done
/// there.
pub fn closest_pages(asked: &str, most: usize) -> Vec<&'static Page> {
    let bare = |t: &str| t.to_lowercase().replace(" page", "").trim().to_string();
    let wanted = bare(asked);
    let said: HashSet<String> = words(asked).into_iter().collect();
    let mut out: Vec<(f64, &Page)> = pages()
        .iter()
        .map(|p| {
            let name: HashSet<String> = words(&format!("{} {}", p.label, p.also))
                .into_iter()
                .collect();
            let rest: HashSet<String> = words(&format!("{} {}", p.about, p.words))
                .into_iter()
                .collect();
            let hit = said.intersection(&name).count() as f64;
            let exact = f64::from(
                p.label.to_lowercase() == wanted
                    || p.also.to_lowercase() == wanted
                    || p.href == asked.trim(),
            );
            let points = 10.0 * exact
                + 3.0 * hit / name.len().max(1) as f64
                + said.intersection(&rest).count() as f64;
            (points, p)
        })
        .filter(|(n, _)| *n > 0.0)
        .collect();
    out.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(a.1.href.len().cmp(&b.1.href.len()))
    });
    out.into_iter().take(most).map(|(_, p)| p).collect()
}

/// What questions about the archive sound like, for telling them from things to do.
const QUESTIONS: [&str; 22] = [
    "what did they say about it",
    "what did somebody say",
    "what was decided",
    "who said that",
    "who mentioned it",
    "when did we last talk about it",
    "how much did it cost in the end",
    "how much was the quote",
    "why did they decide that",
    "what was somebody worried about",
    "what did somebody promise",
    "what was the name of the place we talked about",
    "did anyone mention it",
    "did we ever discuss it",
    "which recording talks about it",
    "which meeting was about it",
    "what do people think about it",
    "what are the arguments for and against",
    "what happened with it",
    "where did they say they would go",
    "how did the meeting go",
    "tell me what somebody said",
];

/// How much the words count beside the meaning, and how near a question may be for a request to be one (both
/// measured on asks.txt, ADR-154).
const WORDS: f64 = 0.1;
const QUESTION: f64 = 0.03;
/// How far ahead of the next one the nearest action is when it's surely the one meant.
const CLEAR: f64 = 0.04;
/// How much an order adds to what changes something.
const ORDER: f64 = 0.05;

/// Every text whose meaning is compared with a request's: each action's few words and ways to say it, then the
/// questions (None).
pub fn texts() -> Vec<(Option<&'static Action>, String)> {
    let mut out = Vec::new();
    for a in all() {
        out.push((Some(a), a.short()));
        out.extend(
            a.say
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| (Some(a), s.to_string())),
        );
    }
    out.extend(QUESTIONS.iter().map(|q| (None, (*q).to_string())));
    out
}

/// What a request comes to, by its meaning and its words.
#[derive(Debug, Clone)]
pub struct Meant {
    /// The actions nearest to it, best first.
    pub near: Vec<Found>,
    /// It asks about what the archive says, not for something to be done.
    pub question: bool,
    /// The first is well ahead of the others.
    pub clear: bool,
}

/// Whether it asks to be told something ("which folders...", "do I have..."), so that nothing should change for it.
/// English only: in another language it's just not known.
pub fn asks(said: &str) -> bool {
    let said: Vec<String> = said
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(2)
        .map(str::to_string)
        .collect();
    match said.first().map(String::as_str) {
        Some(
            "what" | "whats" | "which" | "who" | "whom" | "whose" | "where" | "when" | "why"
            | "how" | "is" | "are" | "was" | "were" | "did" | "does" | "has" | "have",
        ) => true,
        // ("do the transcription again" is for something to be done)
        Some("do") => matches!(
            said.get(1).map(String::as_str),
            Some("i" | "we" | "you" | "they" | "any" | "my" | "people")
        ),
        _ => false,
    }
}

/// The words people start with when they want something changed ("tag", "put", "stop"), from the actions' own phrases.
static ORDERS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    crate::all()
        .filter(|a| a.risk != crate::Risk::Read)
        .flat_map(|a| a.say.split('|'))
        .filter(|p| !asks(p))
        .filter_map(|p| p.split_whitespace().next())
        .map(str::to_lowercase)
        .filter(|w| {
            w.len() > 2
                && !matches!(
                    w.as_str(),
                    "the" | "this" | "that" | "that's" | "her" | "they"
                )
        })
        .collect()
});

/// Whether it starts as an order does ("tag recording 2 ...").
fn orders(said: &str) -> bool {
    let first = said.trim().to_lowercase();
    let first = first.strip_prefix("please ").unwrap_or(&first);
    first
        .split_whitespace()
        .next()
        .is_some_and(|w| ORDERS.contains(w))
}

/// What a request means, given how near its meaning is (cosine) to each of [`texts`], in their order. `reads`: only
/// actions that change nothing.
pub fn meant(asked: &str, near: &[f32], most: usize, reads: bool) -> Meant {
    let texts = texts();
    let mut best: Vec<(f64, &'static Action)> = Vec::new();
    let mut question = f64::MIN;
    for ((a, _), n) in texts.iter().zip(near) {
        let n = f64::from(*n);
        match a {
            None => question = question.max(n),
            // (an action's texts follow each other)
            Some(a) => match best.last_mut() {
                Some((m, b)) if b.name == a.name => *m = m.max(n),
                _ => best.push((n, a)),
            },
        }
    }
    if reads {
        best.retain(|b| b.1.risk == crate::Risk::Read);
    }
    // (an order is more likely for what changes something: "add ... to the folders you watch")
    let order = orders(asked);
    let raw = best.iter().map(|b| b.0).fold(f64::MIN, f64::max);
    let said = closest(asked, 12);
    let top = said.first().map_or(1.0, |f| f.score.max(1e-9));
    let mut found: Vec<Found> = best
        .into_iter()
        .map(|(n, action)| {
            let by_words = said.iter().find(|f| f.action.name == action.name);
            Found {
                action,
                score: n
                    + by_words.map_or(0.0, |f| WORDS * f.score / top)
                    + if order && action.risk != crate::Risk::Read {
                        ORDER
                    } else {
                        0.0
                    },
                said: by_words.map_or(0.0, |f| f.said),
            }
        })
        .collect();
    found.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.action.name.cmp(b.action.name))
    });
    found.truncate(most.max(2));
    let clear = found.len() < 2 || found[0].score - found[1].score >= CLEAR;
    Meant {
        near: found,
        question: question > raw - QUESTION && !order,
        clear,
    }
}

/// The page asked for by "open ...", "go to ..." or "take me to ...", when one has that name.
pub fn page_asked(asked: &str) -> Option<&'static Page> {
    let asked = asked
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_lowercase();
    let asked = ["please ", "can you ", "could you "]
        .iter()
        .fold(asked.as_str(), |a, p| a.strip_prefix(p).unwrap_or(a));
    let name = ["open ", "go to ", "take me to ", "bring up "]
        .iter()
        .find_map(|p| asked.strip_prefix(p))
        .or_else(|| {
            asked
                .strip_prefix("show me ")
                .filter(|r| r.ends_with(" page"))
        })?;
    let wanted: HashSet<String> = words(name).into_iter().filter(|w| w != "page").collect();
    // (the one whose name says the least besides: "workflows" is Workflows, not Compare workflows)
    closest_pages(name, 5)
        .into_iter()
        .flat_map(|p| [(&p.label, p), (&p.also, p)])
        .filter_map(|(name, p)| {
            let name: HashSet<String> = words(name).into_iter().collect();
            (!wanted.is_empty() && wanted.is_subset(&name)).then_some((name.len(), p))
        })
        .min_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}
