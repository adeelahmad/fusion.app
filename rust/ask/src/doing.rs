//! Things to do, with Fusion's own small model (ADR-154). It can't weigh dozens of tools or write their calls
//! reliably, so each step is one small question it gets right: which of a few actions is meant (when their meanings
//! are too close to tell), and what the person said for each part of the one picked. The rest is decided here: what
//! it made up is dropped, what's missing is asked for, and nothing is said to be done that wasn't.

use serde_json::{Map, Value, json};

use crate::assist::Choice;

/// How the model is asked which action is meant.
const PICK: &str =
    "You choose the command that does what a person asks. Answer with the command's number only.";
/// How it's asked for an action's arguments.
const FILL: &str = "You fill in the parts of a command from what a person says. Answer with one JSON object and nothing else. Put in only what they said, in their own words, and leave out every part they didn't mention.";
/// How it tells what came of it.
const TELL: &str = "You did something in Fusion, a person's own app, for them. Tell them in one or two short sentences what was done or found, only from the result. Don't offer anything else.";
/// What an answer that offers actions starts with.
const OFFER: &str = "I can do one of these. Which do you mean?";

fn numbered(choices: &[Choice]) -> String {
    choices
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{}. {}", i + 1, c.about))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The messages that ask which of these is meant. `none`: none of them may be.
pub fn pick(choices: &[Choice], asked: &str, none: bool) -> Vec<Value> {
    let shot = |list: &str, said: &str| json!({"role": "user", "content": format!("Commands:\n{list}\n\nThe person says: \"{said}\"")});
    let zero = if none {
        "\n0. None of these: it asks about something people said or wrote"
    } else {
        ""
    };
    let mut out = vec![
        json!({"role": "system", "content": PICK}),
        shot(
            &format!(
                "1. List the tags\n2. Add tags to a file\n3. Take tags off a file\n4. Delete a collection{zero}"
            ),
            "get rid of the tag old",
        ),
        json!({"role": "assistant", "content": "3"}),
        shot(
            &format!(
                "1. Free space on the disk\n2. What Fusion keeps on this disk, and how much\n3. Make a backup now{zero}"
            ),
            "how full is my disk",
        ),
        json!({"role": "assistant", "content": "2"}),
    ];
    if none {
        out.push(shot(
            &format!("1. What AI costs\n2. Budgets\n3. Write down a promise{zero}"),
            "what did Nora say about the price of the boat",
        ));
        out.push(json!({"role": "assistant", "content": "0"}));
    }
    out.push(shot(&format!("{}{zero}", numbered(choices)), asked));
    out
}

/// The number a reply gives: the choice it picked.
pub fn picked<'c>(reply: &str, choices: &'c [Choice]) -> Option<&'c Choice> {
    let n: String = reply
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    choices.get(n.parse::<usize>().ok()?.checked_sub(1)?)
}

/// The answer that offers a few actions, for the person to pick one: by its number, or its words.
pub fn offer(choices: &[Choice]) -> String {
    format!("{OFFER}\n\n{}", numbered(choices))
}

const COUNTS: [(&str, usize); 10] = [
    ("first", 1),
    ("second", 2),
    ("third", 3),
    ("fourth", 4),
    ("fifth", 5),
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("last", usize::MAX),
];

/// Whether a question isn't about what this look in the app shows: it names somebody or something the action neither
/// says nor was given ("the budget for Kestrel" and the list of AI budgets; then the action is no answer at all:
/// `Some(false)`), or none of its words are the action's (it still may be, if the files don't say: `Some(true)`).
pub(crate) fn about_more(asked: &str, action: &str, args: &Value) -> Option<bool> {
    /// Said of days, and of what Fusion runs on and holds: no name of the person's own.
    const COMMON: [&str; 38] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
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
        "fusion",
        "mac",
        "computer",
        "computers",
        "machine",
        "memory",
        "ram",
        "model",
        "models",
        "workflows",
        "videos",
        "pictures",
        "recordings",
        "voices",
        "collections",
        "labels",
        "files",
        "friends",
        "anything",
    ];
    /// Relations a person is asked about by.
    const KIN: [&str; 14] = [
        "brother",
        "sister",
        "mother",
        "father",
        "mum",
        "mom",
        "dad",
        "wife",
        "husband",
        "son",
        "daughter",
        "aunt",
        "uncle",
        "neighbour",
    ];
    let split = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_string)
            .collect()
    };
    let (does, given) = (split(action), split(&args.to_string()));
    let same = |t: &str, w: &str| {
        let start: String = w
            .chars()
            .take(w.chars().count().saturating_sub(2).max(4))
            .collect();
        t == w || t.starts_with(&start) && start.len() > 3
    };
    let known = |w: &str| COMMON.contains(&w) || does.iter().any(|t| same(t, w));
    let names: Vec<String> = asked
        .split_whitespace()
        .skip(1)
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .map(|w| {
            w.strip_suffix("'s")
                .or_else(|| w.strip_suffix("’s"))
                .unwrap_or(w)
        })
        // (AI, PDF: said of many things)
        .filter(|w| {
            w.starts_with(char::is_uppercase) && w.contains(char::is_lowercase)
                // (F28, QX7R2L)
                || w.contains(|c: char| c.is_ascii_digit()) && w.contains(char::is_alphabetic)
        })
        .map(str::to_lowercase)
        .collect();
    // (what a small model puts in the arguments is the question's own words: only a name says they're right)
    let known =
        |w: &str| known(w) || names.iter().any(|n| n == w) && given.iter().any(|t| same(t, w));
    let words = crate::research::main_words(asked);
    // ("my brother's number": in a list of everybody's numbers a small model finds one for him too)
    let kin = words
        .iter()
        .any(|w| KIN.contains(&w.as_str()) && !known(w) && !does.iter().any(|t| t == "family"));
    if kin || names.iter().any(|w| !known(w)) {
        return Some(false);
    }
    // (many things have a number, a name and a date: those say nothing of which)
    let told = |w: &String| !matches!(w.as_str(), "number" | "name" | "date") && known(w);
    (words.len() > 1 && !words.iter().any(told)).then_some(true)
}

fn said_by(m: &Value) -> Option<(bool, String)> {
    let role = m["role"].as_str()?;
    if !matches!(role, "user" | "assistant") || crate::outside::is_result(m) {
        return None;
    }
    let t = crate::llm::text_of(&m["content"]);
    let t = t.trim();
    (!t.is_empty() && !t.starts_with("[used ")).then(|| (role == "user", t.to_string()))
}

/// The chat without the times this very question was asked, and what it was told then.
pub(crate) fn besides(history: &[Value], now: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut again = false;
    for m in history {
        if m["role"] == "user" {
            again = said_by(m).is_some_and(|(_, q)| q.eq_ignore_ascii_case(now.trim()));
        }
        if !again {
            out.push(m.clone());
        }
    }
    out
}

/// What a short question goes on about: the questions before it, back to the last one that says enough by itself.
pub(crate) fn topic(history: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, q) in history.iter().rev().filter_map(said_by).filter(|m| m.0) {
        let enough = crate::research::main_words(&q).len() > 1;
        out.push(q.chars().take(200).collect());
        if enough || out.len() == 3 {
            break;
        }
    }
    out.reverse();
    out
}

/// What was said in this chat about these words, the newest of it, short. `now`, the question being asked, was asked
/// before when it's in there: that answer didn't do.
pub(crate) fn earlier(history: &[Value], words: &[String], now: &str) -> Option<String> {
    let all: Vec<(bool, String)> = history.iter().filter_map(said_by).collect();
    let about = |t: &str| {
        let t = t.to_lowercase();
        let has: Vec<&String> = words.iter().filter(|w| t.contains(w.as_str())).collect();
        !has.is_empty()
            && (has.len() * 2 >= words.len()
                || has.iter().any(|w| w.contains(|c: char| c.is_ascii_digit())))
    };
    let cut = |t: &str, n: usize| t.chars().take(n).collect::<String>();
    let mut out: Vec<String> = Vec::new();
    let mut room = 1200usize;
    // (a question goes with its answer)
    for two in all.windows(2).rev().filter(|w| w[0].0 && !w[1].0) {
        let (q, a) = (&two[0].1, &two[1].1);
        if q.trim().eq_ignore_ascii_case(now.trim()) || !about(&format!("{q} {a}")) {
            continue;
        }
        let said = format!("Asked: {}\nAnswered: {}", cut(q, 300), cut(a, 500));
        let n = said.chars().count();
        if n > room {
            break;
        }
        room -= n;
        out.push(said);
    }
    out.reverse();
    (!out.is_empty()).then(|| out.join("\n\n"))
}

/// What's said to Fusion that no file has anything to do with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Talk {
    /// A greeting, thanks, or what it can do.
    Hello,
    /// Something to write.
    Write,
}

pub(crate) fn small_talk(q: &str) -> Option<Talk> {
    /// All of a greeting's words.
    const GREETING: [&str; 40] = [
        "hello",
        "hi",
        "hey",
        "hiya",
        "thanks",
        "thank",
        "you",
        "thx",
        "cheers",
        "bye",
        "goodbye",
        "good",
        "morning",
        "afternoon",
        "evening",
        "night",
        "ok",
        "okay",
        "great",
        "perfect",
        "nice",
        "cool",
        "yes",
        "no",
        "please",
        "sorry",
        "hallo",
        "danke",
        "hola",
        "gracias",
        "bonjour",
        "merci",
        "ciao",
        "grazie",
        "salam",
        "shukriya",
        "namaste",
        "there",
        "very",
        "much",
    ];
    const ABOUT: [&str; 7] = [
        "what can you do",
        "who are you",
        "what are you",
        "how are you",
        "how can you help",
        "what do you do",
        "help",
    ];
    const WRITES: [&str; 12] = [
        "write",
        "draft",
        "translate",
        "rewrite",
        "rephrase",
        "correct",
        "proofread",
        "suggest",
        "compose",
        "invent",
        "tell me a joke",
        "give me ideas",
    ];
    let low = q.trim().to_lowercase();
    let words: Vec<&str> = low
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let plain = words.join(" ");
    if words.is_empty() {
        // (a smiley)
        (!q.is_ascii()).then_some(Talk::Hello)
    } else if words.iter().all(|w| GREETING.contains(w)) || ABOUT.contains(&plain.as_str()) {
        Some(Talk::Hello)
    } else {
        WRITES
            .iter()
            .any(|w| plain.strip_prefix(w).is_some_and(|r| r.starts_with(' ')))
            .then_some(Talk::Write)
    }
}

/// What Fusion can do, told as it is: a small model asked about itself makes it up. `acts` is off where it only answers
/// (a chat bot, another app).
pub(crate) fn can_do(q: &str, acts: bool) -> Option<&'static str> {
    const ASKED: [&str; 6] = [
        "what can you do",
        "how can you help",
        "what do you do",
        "who are you",
        "what are you",
        "help",
    ];
    let q = q.trim().trim_end_matches(['?', '!', '.']).to_lowercase();
    if !ASKED.contains(&q.as_str()) {
        return None;
    }
    if !acts {
        return Some(
            "I’m Fusion’s assistant. Here I answer from your files, emails, notes, recordings and chats, and say which \
             ones an answer came from: “When does my lease end?” I can also write a letter, a reply or a translation. \
             To add or change something, ask in Fusion itself.",
        );
    }
    Some(
        "I’m Fusion’s assistant, on your own computer. I can:\n\n\
         - **Answer from what you have**: files, emails, notes, recordings and chats. “When does my lease end?”\n\
         - **Do things here**: “Add a to-do to call the plumber on Friday.” You can undo most things, and I ask \
         first when you can’t\n\
         - **Write**: a letter, a reply, a translation\n\n\
         I say which files an answer came from, so you can check it.",
    )
}

/// Something to be done, asked where Fusion only answers (a chat bot, another app): looked for in the files, it would
/// be answered with whatever they say of varnish.
pub(crate) fn only_answers(q: &str) -> Option<&'static str> {
    const DOES: [&str; 13] = [
        "add",
        "delete",
        "remove",
        "rename",
        "remind me",
        "cancel",
        "schedule",
        "move",
        "put",
        "turn on",
        "turn off",
        "mark",
        "send",
    ];
    let low = q.trim().to_lowercase();
    let low = low.strip_prefix("please ").unwrap_or(&low);
    let does = DOES
        .iter()
        .any(|w| low.strip_prefix(w).is_some_and(|r| r.starts_with(' ')));
    (does && !low.ends_with('?')).then_some(
        "I only answer questions here, so nothing was changed. Ask for that in Fusion itself, under Chats.",
    )
}

/// A question about the world, not about the person or somebody they know: with nothing in their files, the model may
/// say what it knows itself.
pub(crate) fn of_the_world(q: &str) -> bool {
    const STARTS: [&str; 16] = [
        "what is a ",
        "what is an ",
        "what is the ",
        "what are ",
        "what does ",
        "what causes ",
        "how do ",
        "how does ",
        "how to ",
        "how can ",
        "why do ",
        "why does ",
        "why is ",
        "why are ",
        "explain ",
        "define ",
    ];
    const OURS: [&str; 10] = [
        "i", "my", "me", "mine", "we", "our", "ours", "us", "he", "she",
    ];
    let low = q
        .trim()
        .to_lowercase()
        .replace("what's", "what is")
        .replace("what’s", "what is");
    STARTS.iter().any(|s| low.starts_with(s))
        && !low
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| OURS.contains(&w))
}

/// "How many documents do I have?": the kinds of file to count, and what one is called. The numbers are kept: a small
/// model picks some other count and says it as if it were this one.
pub(crate) fn how_many(q: &str) -> Option<(&'static [&'static str], &'static str)> {
    let low = q.trim().trim_end_matches(['?', '.']).to_lowercase();
    let what = low.strip_prefix("how many ")?;
    let what = [" do i have", " have i got", " are there", " are here"]
        .iter()
        .find_map(|end| {
            let whole = what
                .strip_suffix(" in fusion")
                .or(what.strip_suffix(" here"));
            whole.unwrap_or(what).strip_suffix(end)
        })?;
    Some(match what {
        "files" | "things" => (&[], "file"),
        "documents" | "docs" => (&["document"], "document"),
        "photos" | "pictures" | "images" => (&["image"], "picture"),
        "videos" => (&["video"], "video"),
        "web pages" | "webpages" => (&["webpage"], "web page"),
        _ => return None,
    })
}

/// 12345 as "12,345".
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "Summarise the Kestrel project" is about what the files say of it; "summarise this" is about what's open.
pub(crate) fn sums_up(q: &str) -> bool {
    let low = q.trim().to_lowercase();
    let Some((first, rest)) = low.split_once(' ') else {
        return false;
    };
    let this = [
        "this",
        "these",
        "that",
        "it",
        "file",
        "recording",
        "page",
        "chat",
        "selected",
    ];
    matches!(first, "summarise" | "summarize")
        && !crate::research::main_words(rest).is_empty()
        && !rest
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| this.contains(&w) || w.parse::<u64>().is_ok())
}

/// What Fusion's own model reads for [`small_talk`].
pub(crate) fn talk(q: &str, before: Vec<Value>) -> Vec<Value> {
    let mut out = vec![
        json!({"role": "system", "content": "You are Fusion's assistant, on the person's own computer. \
        You answer questions from their files, notes, email, recordings and photos, and say where each answer comes from. \
        You do things in the app when asked: add to-dos and calendar events, write notes and email drafts, find and \
        sort files. In a greeting or thanks, reply with one short sentence. Asked to write something, write only that. \
        Reply in the language of the message. Never say that you did something, and make nothing up about the person."}),
    ];
    out.extend(before);
    out.push(json!({"role": "user", "content": q}));
    out
}

/// The questions before this one and their answers, the last `n` of them, short, without what tools returned.
pub(crate) fn last_turns(history: &[Value], n: usize) -> Vec<Value> {
    let all: Vec<(bool, String)> = history.iter().filter_map(said_by).collect();
    let mut out: Vec<Value> = Vec::new();
    let cut = |t: &str, n: usize| t.chars().take(n).collect::<String>();
    for two in all.windows(2).rev().filter(|w| w[0].0 && !w[1].0).take(n) {
        out.push(json!({"role": "assistant", "content": cut(&two[1].1, 500)}));
        out.push(json!({"role": "user", "content": cut(&two[0].1, 300)}));
    }
    out.reverse();
    out
}

/// Which offered action a reply to [`offer`] picks: (its words, what was asked in the first place).
pub fn taken(history: &[Value], reply: &str) -> Option<(String, String)> {
    let text = |m: &Value| crate::llm::text_of(&m["content"]).to_string();
    let at = history.iter().rposition(|m| m["role"] == "assistant")?;
    let last = text(&history[at]);
    let list: Vec<&str> = last
        .strip_prefix(OFFER)?
        .lines()
        .filter_map(|l| l.split_once(". ").map(|(_, w)| w.trim()))
        .collect();
    let said = reply.trim().trim_end_matches(['.', '!']).to_lowercase();
    let words: Vec<&str> = said.split_whitespace().collect();
    let by_words = list.iter().find(|w| w.to_lowercase() == said);
    let by_number = || {
        // ("2", "the second one", "number 3 please": a longer reply is a new request)
        if words.len() > 4 {
            return None;
        }
        let n = words.iter().find_map(|w| {
            w.parse::<usize>()
                .ok()
                .or_else(|| COUNTS.iter().find(|(c, _)| c == w).map(|c| c.1))
        })?;
        list.get(n.min(list.len()).checked_sub(1)?)
    };
    let pick = by_words.or_else(by_number)?;
    let asked = history[..at]
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .map(text)?;
    Some(((*pick).to_string(), asked))
}

fn props(spec: &Value) -> Option<&Map<String, Value>> {
    spec.pointer("/function/parameters/properties")?.as_object()
}

fn needed(spec: &Value) -> Vec<&str> {
    spec.pointer("/function/parameters/required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// What a part of an action is, in words.
fn part(p: &Value) -> String {
    let kind = match p["enum"].as_array() {
        Some(e) => format!(
            "one of {}",
            e.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => match p["type"].as_str() {
            Some("integer" | "number") => "a number".into(),
            Some("boolean") => "true or false".into(),
            Some("array") => "a list".into(),
            _ => String::new(),
        },
    };
    match (p["description"].as_str(), kind.is_empty()) {
        (Some(d), true) => d.to_string(),
        (Some(d), false) => format!("{d} ({kind})"),
        (None, true) => "words".into(),
        (None, false) => kind,
    }
}

/// The messages that ask for the action's arguments. `days` says what day it is.
pub fn fill(spec: &Value, days: &str, asked: &str) -> Vec<Value> {
    let need = needed(spec);
    let parts: Vec<String> = props(spec)
        .into_iter()
        .flatten()
        .filter(|(_, p)| p["type"] != "object")
        .map(|(k, p)| {
            let n = if need.contains(&k.as_str()) {
                " (needed)"
            } else {
                ""
            };
            format!("- {k}{n}: {}", part(p))
        })
        .collect();
    let about = spec["function"]["description"].as_str().unwrap_or_default();
    vec![
        json!({"role": "system", "content": format!("{FILL} {days}")}),
        json!({"role": "user", "content": format!(
            "The command: {about}\nIts parts:\n{}\n\nThe person says: \"{asked}\"", parts.join("\n"))}),
    ]
}

/// The first JSON object in a reply (it may be in a code block, or have words around it).
fn object(reply: &str) -> Option<Map<String, Value>> {
    let from = reply.find('{')?;
    serde_json::Deserializer::from_str(&reply[from..])
        .into_iter::<Value>()
        .next()?
        .ok()?
        .as_object()
        .cloned()
}

fn plain(t: &str) -> Vec<String> {
    t.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Words that say when: a date is only taken from a request that has one of them, or a number.
const WHEN: [&str; 30] = [
    "today",
    "tomorrow",
    "yesterday",
    "tonight",
    "week",
    "month",
    "year",
    "day",
    "weekend",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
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
    "morning",
    "evening",
];

fn is_date(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && b[..4].iter().all(u8::is_ascii_digit)
}

/// One argument as the action takes it, or None: it isn't of its kind, or the person didn't say it.
fn kept(name: &str, p: &Value, v: &Value, said: &[String], needed: bool) -> Option<Value> {
    // ("recording 7" is 7)
    let number = |t: &str| {
        let t = t.trim().to_lowercase();
        let t = [
            "recordings",
            "recording",
            "files",
            "file",
            "number",
            "videos",
            "video",
        ]
        .iter()
        .fold(t.as_str(), |t, w| {
            t.strip_prefix(w).unwrap_or(t).trim_start()
        });
        t.trim_start_matches('#').parse::<f64>().ok()
    };
    let has_number = |n: f64| {
        said.iter().any(|w| {
            // ("r12" says 12)
            w.trim_start_matches(char::is_alphabetic).parse::<f64>() == Ok(n)
                || COUNTS.iter().any(|(c, k)| c == w && *k as f64 == n)
        })
    };
    let words = |t: &str| {
        let t = t.trim();
        if t.is_empty() {
            return None;
        }
        // ("recording 8" is m8 where any file will do)
        if let Some(n) = t
            .strip_prefix(['m', 'r', 'x'])
            .filter(|n| n.parse::<u32>().is_ok())
            && !said.iter().any(|w| w == t)
        {
            return said.iter().any(|w| w == n).then(|| format!("m{n}"));
        }
        let ok = if is_date(t) {
            said.iter()
                .any(|w| WHEN.contains(&w.as_str()) || w.starts_with(|c: char| c.is_ascii_digit()))
        } else {
            plain(t).iter().any(|w| said.contains(w))
        };
        ok.then(|| t.to_string())
    };
    if let Some(of) = p["enum"].as_array() {
        let v = v.as_str()?.trim().to_lowercase();
        return of.iter().find(|e| e.as_str() == Some(v.as_str())).cloned();
    }
    match p["type"].as_str() {
        Some("integer" | "number") => {
            let n = v.as_f64().or_else(|| number(v.as_str()?))?;
            has_number(n).then(|| {
                if n.fract() == 0.0 {
                    json!(n as i64)
                } else {
                    json!(n)
                }
            })
        }
        Some("boolean") => {
            let b = v
                .as_bool()
                .or_else(|| v.as_str()?.trim().to_lowercase().parse().ok())?;
            // (a switch nobody mentioned may come back too)
            let start: String = name.chars().take(4).collect();
            (needed || said.iter().any(|w| w.starts_with(&start))).then_some(json!(b))
        }
        Some("array") => {
            let one = |v: &Value| match v {
                Value::String(t) => words(t).map(|t| match number(&t) {
                    Some(n) if n.fract() == 0.0 => json!(n as i64),
                    _ => json!(t),
                }),
                Value::Number(n) => n.as_f64().filter(|n| has_number(*n)).map(|_| v.clone()),
                _ => None,
            };
            let all: Vec<Value> = match v {
                Value::Array(a) => a.iter().filter_map(one).collect(),
                v => one(v).into_iter().collect(),
            };
            (!all.is_empty()).then_some(Value::Array(all))
        }
        Some("object") => None,
        _ => match v {
            // (the whole request again, for something nobody has to say, says nothing)
            Value::String(t) if !needed && said.len() > 3 && plain(t).len() + 1 >= said.len() => {
                None
            }
            // (a file is r12 or 12, not what's in it)
            Value::String(t)
                if name == "resource"
                    && !t
                        .trim()
                        .trim_start_matches(['r', 'x'])
                        .chars()
                        .all(|c| c.is_ascii_digit()) =>
            {
                None
            }
            Value::String(t) => words(t).map(|t| {
                let id = name == "id" || name.ends_with("_id");
                match number(&t) {
                    Some(n) if id && n.fract() == 0.0 => json!((n as i64).to_string()),
                    _ => json!(t),
                }
            }),
            Value::Number(n) => n
                .as_f64()
                .filter(|n| has_number(*n))
                .map(|_| json!(n.to_string())),
            _ => None,
        },
    }
}

/// "Ann is Omar's mother": (Ann, Omar, mother).
fn kin(asked: &str) -> Option<(&str, &str, &str)> {
    let (other, rest) = asked
        .trim()
        .trim_end_matches(['.', '!'])
        .split_once(" is ")?;
    let (person, word) = rest
        .split_once("'s ")
        .or_else(|| rest.split_once("\u{2019}s "))?;
    let short = |t: &str| !t.trim().is_empty() && t.split_whitespace().count() <= 3;
    (short(other) && short(person) && short(word))
        .then(|| (other.trim(), person.trim(), word.trim()))
}

/// The arguments a reply to [`fill`] gives, with only what the action takes and the person said; Err: what's needed
/// and wasn't said, in words.
pub fn arguments(spec: &Value, reply: &str, asked: &str) -> Result<Value, Vec<String>> {
    checked(spec, object(reply).unwrap_or_default(), asked, true)
}

/// The same for parts a model wrote. `whole`: the request asks for this one thing, so what the model left out may
/// still be found in it.
pub fn checked(
    spec: &Value,
    mut got: Map<String, Value>,
    asked: &str,
    whole: bool,
) -> Result<Value, Vec<String>> {
    let none = Map::new();
    let props = props(spec).unwrap_or(&none);
    // (it may wrap them: {"command": {...}})
    if !got.keys().any(|k| props.contains_key(k))
        && let Some(inner) = got.values().find_map(Value::as_object).cloned()
    {
        got = inner;
    }
    let need = needed(spec);
    let said = plain(asked);
    let mut out = Map::new();
    for (k, v) in &got {
        if let Some(p) = props.get(k)
            && let Some(v) = kept(k, p, v, &said, need.contains(&k.as_str()))
        {
            out.insert(k.clone(), v);
        }
    }
    if whole {
        rescued(spec, &need, &said, asked, &mut out);
    }
    let missing: Vec<String> = need
        .iter()
        .filter(|n| !out.contains_key(**n))
        .map(|n| match props[*n]["description"].as_str() {
            Some(d) if !d.starts_with("its ") => d.to_string(),
            Some(_) => "which one, by its name or number".into(),
            None => n.replace('_', " "),
        })
        .collect();
    if missing.is_empty() {
        Ok(Value::Object(out))
    } else {
        Err(missing)
    }
}

/// What the request plainly says and the model may have missed or bent, for a request that asks for one thing.
fn rescued(
    spec: &Value,
    need: &[&str],
    said: &[String],
    asked: &str,
    out: &mut Map<String, Value>,
) {
    // (what to look for is all they said: a small model leaves out what matters)
    if need.contains(&"q") {
        out.insert("q".into(), json!(asked));
    }
    let named = |k: &str| {
        props(spec)
            .and_then(|p| p.get(k)?.get("description")?.as_str())
            .is_some_and(|d| d.starts_with("its name"))
    };
    // ("recording 5" says which, whether or not the model saw it)
    for k in ["id", "file_id", "target"] {
        if need.contains(&k)
            // (a name is fine for what has one)
            && out.get(k).is_none_or(|v| {
                !named(k)
                    && (k == "target" || v.as_str().is_some_and(|v| v.parse::<i64>().is_err()))
            })
            && let Some(n) = said
                .windows(2)
                .find(|w| matches!(w[0].as_str(), "recording" | "file" | "video"))
                .and_then(|w| w[1].parse::<i64>().ok())
        {
            // (where any file will do, m12 is a recording)
            let id = if k == "target" {
                format!("m{n}")
            } else {
                n.to_string()
            };
            out.insert(k.into(), json!(id));
        }
    }
    // ("Ann is Omar's mother": whose mother she is mustn't be the wrong way round)
    if need.contains(&"person")
        && need.contains(&"word")
        && let Some((other, person, word)) = kin(asked)
    {
        for (k, v) in [("other", other), ("person", person), ("word", word)] {
            out.insert(k.into(), json!(v));
        }
    }
    // (words to keep are kept as they were written, after a colon)
    if need.contains(&"text")
        && let Some((_, words)) = asked.split_once(": ")
        && !words.trim().is_empty()
    {
        out.insert("text".into(), json!(words.trim()));
    }
}

/// The answer that asks for what's missing.
pub fn ask_for(about: &str, missing: &[String]) -> String {
    format!(
        "Nothing is done yet. For that ({}), I need to know: {}. Ask again and say which.",
        about.trim_end_matches('.'),
        missing.join(", ")
    )
}

/// The messages that have it tell what came of the action.
pub fn tell(asked: &str, about: &str, result: &str, language: &str) -> Vec<Value> {
    vec![
        json!({"role": "system", "content": format!("{TELL} Write in {language}.")}),
        json!({"role": "user", "content": format!("They asked: {asked}\nWhat ran: {about}\nThe result:\n{result}")}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, about: &str) -> Choice {
        Choice {
            name: name.into(),
            about: about.into(),
            args: None,
            reads: false,
        }
    }

    fn spec(props: Value, required: Value) -> Value {
        json!({"type": "function", "function": {"name": "x", "description": "Do x.",
            "parameters": {"type": "object", "properties": props, "required": required}}})
    }

    #[test]
    fn words_to_keep_are_kept_whole() {
        let s = spec(
            json!({"text": {"type": "string"}, "id": {"type": "string"}, "starred": {"type": "boolean"}}),
            json!(["id", "text"]),
        );
        let a = arguments(
            &s,
            r#"{"id": "11", "text": "leave a note about the invoice", "starred": true}"#,
            "leave a note on recording 11: ask about the invoice",
        );
        assert_eq!(a, Ok(json!({"id": "11", "text": "ask about the invoice"})));
    }

    #[test]
    fn which_recording_it_is() {
        let s = spec(json!({"id": {"type": "string"}}), json!(["id"]));
        let asked = "the transcript of recording 5 is bad, redo it";
        for reply in [
            "{}",
            r#"{"id": "recording 5"}"#,
            r#"{"id": "transcript of a recording"}"#,
        ] {
            if let Ok(a) = arguments(&s, reply, asked) {
                assert_eq!(a["id"], "5", "{reply}");
            } else {
                panic!("{reply}");
            }
        }
        let s = spec(json!({"target": {"type": "string"}}), json!(["target"]));
        for reply in ["{}", r#"{"target": "8"}"#, r#"{"target": "recording 8"}"#] {
            assert_eq!(
                arguments(&s, reply, "tag recording 8"),
                Ok(json!({"target": "m8"})),
                "{reply}"
            );
        }
        assert_eq!(
            arguments(&s, r#"{"target": "x8"}"#, "tag x8"),
            Ok(json!({"target": "x8"}))
        );
        let s = spec(
            json!({"ids": {"type": "array", "items": {}}, "state": {"type": "string"}}),
            json!(["ids"]),
        );
        assert_eq!(
            arguments(
                &s,
                r#"{"ids": ["recording 7"], "state": "put recording 7 in it"}"#,
                "put recording 7 in it"
            ),
            Ok(json!({"ids": [7]}))
        );
    }

    #[test]
    fn whose_brother_he_is() {
        let s = spec(
            json!({"person": {"type": "string"}, "other": {"type": "string"}, "word": {"type": "string"}}),
            json!(["person", "other", "word"]),
        );
        let reply = r#"{"person": "Hamza", "other": "Bilal", "word": "brother"}"#;
        assert_eq!(
            arguments(&s, reply, "Hamza is Bilal's brother"),
            Ok(json!({"other": "Hamza", "person": "Bilal", "word": "brother"}))
        );
    }

    #[test]
    fn what_to_look_for_is_what_they_said() {
        let s = spec(json!({"q": {"type": "string"}}), json!(["q"]));
        assert_eq!(
            arguments(&s, "{}", "videos of a horse"),
            Ok(json!({"q": "videos of a horse"}))
        );
    }

    #[test]
    fn a_choice_by_its_number() {
        let l = [c("a", "Do a"), c("b", "Do b")];
        assert_eq!(picked("2", &l).map(|c| c.name.as_str()), Some("b"));
        assert_eq!(
            picked("The number: 1.", &l).map(|c| c.name.as_str()),
            Some("a")
        );
        assert!(
            picked("0", &l).is_none() && picked("9", &l).is_none() && picked("none", &l).is_none()
        );
    }

    #[test]
    fn an_offer_and_its_answers() {
        let history = |last: &str| {
            vec![
                json!({"role": "user", "content": "make some room"}),
                json!({"role": "assistant", "content": last}),
            ]
        };
        let h = history(&offer(&[
            c("a", "Free space"),
            c("b", "Show the space used"),
        ]));
        let of = |reply: &str| taken(&h, reply).map(|t| t.0);
        for r in [
            "2",
            "the second one",
            "Show the space used",
            "number 2 please",
            "the last one",
        ] {
            assert_eq!(of(r).as_deref(), Some("Show the space used"), "{r}");
        }
        assert_eq!(
            taken(&h, "1").map(|t| t.1).as_deref(),
            Some("make some room")
        );
        assert!(of("what did Ali say about the 2 boats").is_none());
        assert!(taken(&history("It's done."), "2").is_none());
    }

    #[test]
    fn only_what_was_said_is_kept() {
        let s = spec(
            json!({"id": {"type": "string"}, "name": {"type": "string"}, "starred": {"type": "boolean"},
                   "kind": {"type": "string", "enum": ["note", "promise"]}, "limit": {"type": "integer"},
                   "due": {"type": "string"}, "add": {"type": "array", "items": {}}, "options": {"type": "object"}}),
            json!(["id"]),
        );
        let got = arguments(
            &s,
            "```json\n{\"id\": \"Road trips\", \"name\": \"words\", \"starred\": false, \"kind\": \"promise or note\", \
             \"limit\": 20, \"due\": \"2026-12-27\", \"add\": \"trips\", \"options\": {\"a\": 1}, \"other\": 1}\n```",
            "do it to the Road trips collection",
        );
        assert_eq!(got, Ok(json!({"id": "Road trips", "add": ["trips"]})));
        // a number may be a word, or part of a file's address; a date needs a word that says when
        let got = arguments(
            &s,
            r#"{"command": {"id": 12, "limit": "3", "due": "2027-01-01"}}"#,
            "the third one for r12 by Friday",
        );
        assert_eq!(
            got,
            Ok(json!({"id": "12", "limit": 3, "due": "2027-01-01"}))
        );
        assert_eq!(arguments(&s, "sure", "do it"), Err(vec!["id".to_string()]));
    }

    #[test]
    fn the_parts_are_told_plainly() {
        let s = spec(
            json!({"id": {"type": "string", "description": "its name or id"}, "how": {"type": "string", "enum": ["a", "b"]}}),
            json!(["id"]),
        );
        let m = fill(&s, "Today is Monday 2026-12-28.", "go");
        let t = m[1]["content"].as_str().unwrap_or_default();
        assert!(
            t.contains("- id (needed): its name or id") && t.contains("- how: one of a, b"),
            "{t}"
        );
        assert!(ask_for("Rename a collection", &["its new name".into()]).contains("its new name"));
    }

    #[test]
    fn what_a_chat_is_about() {
        let m = |role: &str, t: &str| json!({"role": role, "content": t});
        let h = [
            m("user", "Who serviced the boiler this year?"),
            m("assistant", "Peter Lund."),
            m("user", "When was that?"),
            m("assistant", "On 14 October."),
        ];
        assert_eq!(
            topic(&h),
            ["Who serviced the boiler this year?", "When was that?"]
        );
        assert!(topic(&[]).is_empty());
        assert_eq!(last_turns(&h, 2).len(), 4);
        assert_eq!(last_turns(&h, 1)[0]["content"], "When was that?");
        let said = earlier(&h, &["boiler".into()], "Who was it?").unwrap();
        assert_eq!(
            said,
            "Asked: Who serviced the boiler this year?\nAnswered: Peter Lund."
        );
        assert_eq!(besides(&h, "when was that? "), h[..2]);
        assert_eq!(earlier(&h, &["rent".into()], ""), None);
        assert_eq!(
            earlier(&h, &["boiler".into()], "who serviced the boiler this year?"),
            None
        );
        assert_eq!(
            earlier(&h, &["boiler".into(), "cost".into(), "much".into()], ""),
            None
        );
        assert_eq!(
            how_many("How many documents do I have?").map(|k| k.1),
            Some("document")
        );
        assert_eq!(thousands(1_045_029), "1,045,029");
        assert!(how_many("how many files are there in Fusion?").is_some());
        assert!(how_many("How many people does Meeting Room A seat?").is_none());
        assert!(sums_up("Summarise the Kestrel project"));
        assert!(!sums_up("Summarise this recording") && !sums_up("summarize file 12"));
        assert!(can_do("What can you do?", true).is_some());
        assert!(can_do("What can you do with a lease", true).is_none());
        for q in [
            "What is the capital of France?",
            "what’s the boiling point of water",
        ] {
            assert!(of_the_world(q), "{q}");
        }
        for q in [
            "What is my rent?",
            "Who is Carla Moreau?",
            "How do I reset our boiler?",
        ] {
            assert!(!of_the_world(q), "{q}");
        }
        for q in [
            "hello",
            "Thanks!",
            "thank you very much",
            "What can you do?",
        ] {
            assert_eq!(small_talk(q), Some(Talk::Hello), "{q}");
        }
        assert_eq!(small_talk("🙂"), Some(Talk::Hello));
        assert!(can_do("Help!", false).is_some_and(|t| t.contains("in Fusion itself")));
        assert!(can_do("help", true).is_some_and(|t| t.contains("Do things here")));
        assert!(only_answers("Please add a to-do to buy tar on Monday").is_some());
        for q in [
            "Add up the bills?",
            "additional costs",
            "Which rent did I move?",
        ] {
            assert_eq!(only_answers(q), None, "{q}");
        }
        assert_eq!(
            small_talk("Write a birthday wish for Ann"),
            Some(Talk::Write)
        );
        for q in ["", "rent", "What can you do about the rent?", "good boats"] {
            assert_eq!(small_talk(q), None, "{q}");
        }
        assert!(
            super::about_more(
                "What does the code F28 mean?",
                "meaning_index How much can be searched by meaning.",
                &json!({})
            )
            .is_some()
        );
    }

    #[test]
    fn a_question_about_something_the_app_has_no_name_for() {
        let about_more = |q: &str, a: &str, args: &Value| super::about_more(q, a, args).is_some();
        let (budgets, none) = ("budgets The budgets the person set.", json!({}));
        assert!(about_more(
            "What is the budget for Kestrel now?",
            budgets,
            &none
        ));
        assert!(!about_more(
            "What are my AI budgets in March?",
            budgets,
            &none
        ));
        assert!(!about_more(
            "What is Anna's number?",
            "contacts",
            &json!({"q": "Anna"})
        ));
        let tones = "writing_tones The tones and prompt templates of the iPhone keyboard's pencil.";
        assert!(about_more(
            "when do I have to write the user guide by",
            "documents_of",
            &none
        ));
        assert!(about_more(
            "What's the number of the water meter?",
            tones,
            &none
        ));
        assert!(!about_more("how busy is this machine", "memory", &none));
        let filed = "documents_of Documents filed under people, each with its fields. Hidden numbers are never given.";
        assert!(about_more(
            "What's the number of the water meter?",
            filed,
            &json!({"person": "water meter"})
        ));
        let contacts = "contacts The people and companies you know, with their phone numbers.";
        assert!(about_more(
            "What is my brother's phone number?",
            contacts,
            &none
        ));
        assert!(!about_more(
            "What is Anna's phone number?",
            contacts,
            &json!({"q": "Anna"})
        ));
    }

    #[test]
    fn the_question_before_without_what_tools_said() {
        let h = [
            json!({"role": "user", "content": "When does the lease end?"}),
            json!({"role": "assistant", "content": "\n[used search_everything {}]"}),
            json!({"role": "user", "content": "Result of a tool:\nmuch text"}),
            json!({"role": "assistant", "content": "On 31 January 2028 [x14]."}),
        ];
        let two = last_turns(&h, 1);
        assert_eq!(two[0]["content"], "When does the lease end?");
        assert_eq!(two[1]["content"], "On 31 January 2028 [x14].");
        assert!(last_turns(&h[..1], 1).is_empty());
    }
}
