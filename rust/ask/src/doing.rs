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
        "For that ({}), tell me {}.",
        about.trim_end_matches('.'),
        missing.join(", and ")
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
}
