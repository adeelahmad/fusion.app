//! What a model answered, checked by rules: only what the agent may do, about things it was shown, with days and times
//! that make sense. The rest is dropped, so a model that's wrong does little.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The most of each at a time.
const TODOS: usize = 10;
const EVENTS: usize = 5;
const DRAFTS: usize = 5;
const TAGS: usize = 20;

/// One thing to do. `about`: what it came from, `{title, href}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Act {
    Todo {
        text: String,
        /// `2027-01-31`, or empty.
        due: String,
    },
    Note {
        text: String,
    },
    Draft {
        /// The email it answers.
        about: Option<i64>,
        /// Who that's from, to say it.
        who: String,
        to: String,
        subject: String,
        text: String,
    },
    Event {
        title: String,
        start: String,
        end: String,
        place: String,
    },
    Tag {
        resource: i64,
        name: String,
        tag: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub title: String,
    pub message: String,
    pub acts: Vec<Act>,
}

fn text(v: &Value, k: &str, most: usize) -> String {
    let t = v[k].as_str().unwrap_or("").trim();
    // (small models write these for "nothing")
    if ["none", "null", "n/a", "empty", "-", "nothing"]
        .iter()
        .any(|n| t.eq_ignore_ascii_case(n))
    {
        return String::new();
    }
    t.chars().take(most).collect()
}

fn rows<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}

/// A mark as the model wrote it: `e1`, `[e1]`, `E1`.
fn thing<'a>(seen: &'a Map<String, Value>, v: &Value) -> Option<&'a Value> {
    let mark = v["about"]
        .as_str()?
        .trim()
        .trim_matches(['[', ']'])
        .to_lowercase();
    seen.get(&mark)
}

fn day(s: &str) -> Option<NaiveDate> {
    fusion_calendar::zone::day(s.get(..10)?)
}

/// `09:30`, also from `9:30`.
fn clock(s: &str) -> Option<String> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.get(..2)?.parse().ok()?);
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

/// A model's answer as what will be done. `seen`: the things it was shown, by their marks.
pub fn read(v: &Value, may: &[String], seen: &Map<String, Value>, today: NaiveDate) -> Plan {
    let can = |p: &str| may.iter().any(|m| m == p);
    let mut acts = Vec::new();
    let mut said: Vec<String> = Vec::new();
    if can("todo") {
        for t in rows(v, "todos") {
            let words = text(t, "text", 300).replace('\n', " ");
            if words.is_empty() || said.contains(&words.to_lowercase()) {
                continue;
            }
            said.push(words.to_lowercase());
            // (a day long gone, or years off, was misread)
            let due = day(&text(t, "due", 40))
                .filter(|d| (-31..=1100).contains(&(*d - today).num_days()))
                .map(|d| d.to_string())
                .unwrap_or_default();
            acts.push(Act::Todo { text: words, due });
        }
        acts.truncate(TODOS);
    }
    if can("event") {
        let mut n = 0;
        for e in rows(v, "events") {
            let title = text(e, "title", 200).replace('\n', " ");
            let Some(d) =
                day(&text(e, "day", 40)).filter(|d| (0..=1100).contains(&(*d - today).num_days()))
            else {
                continue;
            };
            if title.is_empty() || n == EVENTS {
                continue;
            }
            n += 1;
            let (start, end) = match (clock(&text(e, "start", 8)), clock(&text(e, "end", 8))) {
                (Some(a), Some(b)) if b > a => (format!("{d}T{a}"), format!("{d}T{b}")),
                (Some(a), _) => (format!("{d}T{a}"), String::new()),
                _ => (d.to_string(), d.to_string()),
            };
            acts.push(Act::Event {
                title,
                start,
                end,
                place: text(e, "place", 200),
            });
        }
    }
    if can("draft") {
        let mut n = 0;
        for d in rows(v, "drafts") {
            let words = text(d, "text", 8000);
            if words.is_empty() || n == DRAFTS {
                continue;
            }
            let about = thing(seen, d).filter(|t| t["kind"] == "email");
            // an address is only one it was shown: a made-up one would go to a stranger
            let to = text(d, "to", 200);
            let known = seen.values().any(|t| {
                t["address"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&to))
            });
            n += 1;
            acts.push(Act::Draft {
                about: about.and_then(|t| t["id"].as_i64()),
                who: about.map_or_else(
                    || to.clone(),
                    |t| t["who"].as_str().unwrap_or("").to_string(),
                ),
                to: if known { to } else { String::new() },
                subject: text(d, "subject", 300).replace('\n', " "),
                text: words,
            });
        }
    }
    if can("tag") {
        let mut n = 0;
        for t in rows(v, "tags") {
            let tag = text(t, "tag", 40).trim_start_matches('#').to_lowercase();
            let Some((about, resource)) =
                thing(seen, t).and_then(|x| Some((x, x["resource"].as_i64()?)))
            else {
                continue;
            };
            if tag.is_empty() || tag.contains(['\n', ',']) || n == TAGS {
                continue;
            }
            n += 1;
            acts.push(Act::Tag {
                resource,
                name: about["title"].as_str().unwrap_or("").to_string(),
                tag,
            });
        }
    }
    if can("note") {
        let words = text(v, "note", 40_000);
        if !words.is_empty() {
            acts.push(Act::Note { text: words });
        }
    }
    let mut title = text(v, "title", 120).replace('\n', " ");
    let message = text(v, "message", 4000);
    if title.is_empty() && !message.is_empty() {
        title = crate::settings::first_line(&message);
    }
    if title.is_empty() && !acts.is_empty() {
        title = count(&acts);
    }
    Plan {
        title,
        message,
        acts,
    }
}

impl Plan {
    pub fn nothing(&self) -> bool {
        self.title.is_empty() && self.acts.is_empty()
    }

    /// All of it in words, to say yes or no to.
    pub fn text(&self, today: NaiveDate) -> String {
        let mut out = String::new();
        if !self.message.is_empty() {
            out.push_str(&self.message);
            out.push_str("\n\n");
        }
        out.push_str("If you say yes, it will:");
        for a in &self.acts {
            out.push_str("\n- ");
            out.push_str(&a.whole(today));
        }
        out
    }
}

/// `Friday`, `2 January`, `2 January 2028`.
fn said(d: &str, today: NaiveDate) -> String {
    let Some(at) = day(d) else {
        return d.to_string();
    };
    let time = d
        .get(11..16)
        .map(|t| format!(" at {t}"))
        .unwrap_or_default();
    let words = match (at - today).num_days() {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        2..=6 => at.format("%A").to_string(),
        _ if at.year() == today.year() || (at - today).num_days().abs() < 200 => {
            at.format("%-d %B").to_string()
        }
        _ => at.format("%-d %B %Y").to_string(),
    };
    words + &time
}

impl Act {
    /// What it's called in an agent's history.
    pub fn kind(&self) -> &'static str {
        match self {
            Act::Todo { .. } => "todo",
            Act::Note { .. } => "note",
            Act::Draft { .. } => "draft",
            Act::Event { .. } => "event",
            Act::Tag { .. } => "tag",
        }
    }

    /// [`Act::words`], and for a letter or a note all of what it says.
    pub fn whole(&self, today: NaiveDate) -> String {
        match self {
            Act::Draft { text, .. } | Act::Note { text } => {
                format!("{}:\n  {}", self.words(today), text.replace('\n', "\n  "))
            }
            _ => self.words(today),
        }
    }

    /// What it does, in a line.
    pub fn words(&self, today: NaiveDate) -> String {
        match self {
            Act::Todo { text, due } if due.is_empty() => format!("Add a to-do: {text}"),
            Act::Todo { text, due } => format!("Add a to-do for {}: {text}", said(due, today)),
            Act::Note { .. } => "Write a note".into(),
            Act::Draft { about, who, .. } => match (about, who.is_empty()) {
                (Some(_), false) => format!("Draft an answer to {who}"),
                (Some(_), true) => "Draft an answer".into(),
                (None, false) => format!("Draft an email to {who}"),
                (None, true) => "Draft an email".into(),
            },
            Act::Event {
                title,
                start,
                place,
                ..
            } => format!(
                "Put on your calendar {}: {title}{}",
                said(start, today),
                if place.is_empty() {
                    String::new()
                } else {
                    format!(", {place}")
                }
            ),
            Act::Tag { name, tag, .. } => format!("Tag {name} “{tag}”"),
        }
    }
}

/// `2 to-dos and a draft`.
pub fn count(acts: &[Act]) -> String {
    let n = |f: fn(&Act) -> bool| acts.iter().filter(|a| f(a)).count();
    let all = [
        (n(|a| matches!(a, Act::Todo { .. })), "to-do", "to-dos"),
        (n(|a| matches!(a, Act::Event { .. })), "event", "events"),
        (n(|a| matches!(a, Act::Draft { .. })), "draft", "drafts"),
        (n(|a| matches!(a, Act::Note { .. })), "note", "notes"),
        (n(|a| matches!(a, Act::Tag { .. })), "tag", "tags"),
    ];
    let mut words: Vec<String> = all
        .iter()
        .filter(|x| x.0 > 0)
        .map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many }))
        .collect();
    let last = words.pop().unwrap_or_default();
    if words.is_empty() {
        last
    } else {
        format!("{} and {last}", words.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn seen() -> Map<String, Value> {
        let v = json!({
            "e1": {"kind": "email", "id": 12, "title": "Water bill", "who": "City Water", "address": "bills@water.example"},
            "d1": {"kind": "document", "id": 5, "resource": 5, "title": "Lease.pdf"},
        });
        v.as_object().unwrap().clone()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 30).unwrap()
    }

    fn all() -> Vec<String> {
        crate::settings::POWERS
            .iter()
            .map(|p| p.0.to_string())
            .collect()
    }

    #[test]
    fn a_good_answer() {
        let v = json!({
            "title": "One bill came in", "message": "City Water wants 84.20 by Friday.",
            "todos": [{"text": "Pay City Water 84.20", "due": "2027-01-01"}, {"text": "pay city water 84.20"}],
            "events": [{"title": "Boiler service", "day": "2027-01-05", "start": "9:30", "end": "", "place": "Home"}],
            "drafts": [{"text": "Thanks, I'll pay it on Friday.", "about": "[E1]"}],
            "tags": [{"tag": "#Lease", "about": "d1"}], "note": "- paid"
        });
        let p = read(&v, &all(), &seen(), today());
        let words: Vec<String> = p.acts.iter().map(|a| a.words(today())).collect();
        assert_eq!(
            words,
            [
                "Add a to-do for Friday: Pay City Water 84.20",
                "Put on your calendar Tuesday at 09:30: Boiler service, Home",
                "Draft an answer to City Water",
                "Tag Lease.pdf “lease”",
                "Write a note",
            ]
        );
        assert_eq!(
            count(&p.acts),
            "1 to-do, 1 event, 1 draft, 1 note and 1 tag"
        );
        assert!(
            p.text(today()).contains("Thanks, I'll pay it on Friday."),
            "a draft is read before it's said yes to"
        );
        let back: Plan = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn what_makes_no_sense_is_dropped() {
        let v = json!({
            "title": "None", "message": "",
            "todos": [{"text": "", "due": "2027-01-01"}, {"text": "Call Ann", "due": "soon"}, {"text": "Renew", "due": "1999-01-01"}],
            "events": [{"title": "Dinner", "day": "Friday"}, {"title": "Old", "day": "2026-01-01"}, {"day": "2027-01-01"}],
            "drafts": [{"text": "Hello", "about": "e9", "to": "stranger@example.com"}, {"text": "Hi", "to": "Bills@water.example"}, {"about": "e1"}],
            "tags": [{"tag": "x", "about": "e1"}, {"tag": "", "about": "d1"}, "lease"],
        });
        let p = read(&v, &all(), &seen(), today());
        let to: Vec<(&str, Option<i64>)> = p
            .acts
            .iter()
            .filter_map(|a| match a {
                Act::Draft { to, about, .. } => Some((to.as_str(), *about)),
                _ => None,
            })
            .collect();
        assert_eq!(
            to,
            [("", None), ("Bills@water.example", None)],
            "never to an address nobody showed it"
        );
        assert_eq!(p.acts.len(), 4, "{:?}", p.acts);
        assert!(
            p.acts
                .iter()
                .all(|a| !matches!(a, Act::Todo { due, .. } if !due.is_empty()))
        );
        assert_eq!(p.title, "2 to-dos and 2 drafts");
    }

    #[test]
    fn only_what_it_may() {
        let v = json!({"title": "Hi", "message": "", "todos": [{"text": "Pay"}], "note": "x", "drafts": [{"text": "y"}]});
        let p = read(&v, &["tell".into()], &seen(), today());
        assert_eq!((p.acts.len(), p.nothing()), (0, false));
        assert!(read(&json!({}), &all(), &seen(), today()).nothing());
        assert!(read(&json!("sorry"), &all(), &seen(), today()).nothing());
        let many: Vec<Value> = (0..50).map(|n| json!({"text": format!("t{n}")})).collect();
        assert_eq!(
            read(&json!({"todos": many}), &all(), &seen(), today())
                .acts
                .len(),
            TODOS
        );
    }
}
