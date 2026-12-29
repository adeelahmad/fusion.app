//! What a small model needs to turn a request into calls in one go (ADR-183): the few actions it may mean, a line
//! each, and a reply of one call a line. The model that was taught Ask's calls learned from messages written here, so
//! a change of wording here means teaching it again: [`WORDING`] goes up, and a model taught another wording isn't
//! asked this way.

use serde_json::{Map, Value, json};

/// Which wording a taught model learned.
pub const WORDING: u32 = 1;

const SYSTEM: &str = "You turn what a person asks Fusion, their own app, into calls. Write one call a line, in the order to do them, as its name and a JSON object of its parts, for example:\ntag_add {\"add\": [\"work\"], \"target\": \"m4\"}\nPut in only what they said, in their own words, and leave out every part they didn't mention. Parts marked ! are needed, but leave one out when they didn't say it. Recording 4 is 4, or m4 where a target or a file is asked for. Write only: none, when they ask about something people said or wrote, just chat, or want what no call does.";

/// One reply of the model.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Nothing to do: a question about the archive, or something Fusion doesn't do.
    None,
    /// These, in order: names and what it wrote for their parts.
    Calls(Vec<(String, Map<String, Value>)>),
}

/// The words before the first full stop, colon or note to a larger model, at most about 90 letters.
fn short(about: &str) -> String {
    let end = [". ", ": ", "; ", " (can be undone", " ["]
        .iter()
        .filter_map(|e| about.find(e))
        .min()
        .unwrap_or(about.len());
    let mut out: String = about[..end].trim_end_matches('.').to_string();
    if out.chars().count() > 90 {
        out = out.chars().take(90).collect();
        if let Some(at) = out.rfind(' ') {
            out.truncate(at);
        }
        if out.matches('(').count() > out.matches(')').count()
            && let Some(at) = out.rfind(" (")
        {
            out.truncate(at);
        }
    }
    out
}

/// An action on one line: `tag_add(add!: list, target!): Tag a file`.
fn line(spec: &Value) -> String {
    let f = &spec["function"];
    let need: Vec<&str> = f["parameters"]["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut parts: Vec<(bool, String)> = f["parameters"]["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, p)| p["type"] != "object")
        .map(|(k, p)| {
            let needed = need.contains(&k.as_str());
            let kind = match (p["enum"].as_array(), p["type"].as_str()) {
                (Some(e), _) => {
                    let of: Vec<&str> = e.iter().filter_map(Value::as_str).take(8).collect();
                    format!(": {}", of.join("/"))
                }
                (None, Some("array")) => ": list".into(),
                (None, Some("integer" | "number")) => ": number".into(),
                (None, Some("boolean")) => ": true/false".into(),
                _ => String::new(),
            };
            (
                needed,
                format!("{k}{}{kind}", if needed { "!" } else { "" }),
            )
        })
        .collect();
    // (what's needed first; a long tail of filters tells it nothing)
    parts.sort_by_key(|p| !p.0);
    let parts: Vec<String> = parts.into_iter().take(7).map(|p| p.1).collect();
    format!(
        "{}({}): {}",
        f["name"].as_str().unwrap_or_default(),
        parts.join(", "),
        short(f["description"].as_str().unwrap_or_default())
    )
}

/// The messages that ask for the calls. `specs`: the actions it may mean, best first; `days`: what day it is.
pub fn ask(specs: &[Value], days: &str, asked: &str) -> Vec<Value> {
    let lines: Vec<String> = specs.iter().map(line).collect();
    vec![
        json!({"role": "system", "content": SYSTEM}),
        json!({"role": "user", "content": format!(
            "{days}\nCalls:\n{}\n\nThe person says: {}", lines.join("\n"), asked.trim())}),
    ]
}

/// The reply that makes these calls: what the model is taught to write.
pub fn write(calls: &[(String, Value)]) -> String {
    if calls.is_empty() {
        return "none".into();
    }
    calls
        .iter()
        .map(|(n, a)| format!("{n} {a}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a reply asks for. Only the calls that were offered count, at most eight.
pub fn read(reply: &str, offered: &[Value]) -> Reply {
    let names: Vec<&str> = offered
        .iter()
        .filter_map(|s| s["function"]["name"].as_str())
        .collect();
    let mut out: Vec<(String, Map<String, Value>)> = Vec::new();
    for l in reply.lines() {
        let l = l
            .trim()
            .trim_start_matches(|c: char| c.is_ascii_digit() || " .-*`".contains(c));
        let end = l
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(l.len());
        let name = &l[..end];
        if !names.contains(&name) {
            continue;
        }
        let parts = l[end..]
            .find('{')
            .and_then(|at| {
                serde_json::Deserializer::from_str(&l[end + at..])
                    .into_iter::<Value>()
                    .next()
            })
            .and_then(Result::ok)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let call = (name.to_string(), parts);
        // (a small model may go round in circles)
        if out.len() < 8 && !out.contains(&call) {
            out.push(call);
        }
    }
    if out.is_empty() {
        Reply::None
    } else {
        Reply::Calls(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, about: &str, props: Value, need: Value) -> Value {
        json!({"type": "function", "function": {"name": name, "description": about,
            "parameters": {"type": "object", "properties": props, "required": need}}})
    }

    #[test]
    fn an_action_is_one_line() {
        let s = spec(
            "note",
            "Write a note (words): more about it. [changes something]",
            json!({"q": {"type": "integer"}, "add": {"type": "array"}, "o": {"type": "object"},
                   "kind": {"type": "string", "enum": ["a", "b"]}, "on": {"type": "boolean"}}),
            json!(["add"]),
        );
        assert_eq!(
            line(&s),
            "note(add!: list, q: number, kind: a/b, on: true/false): Write a note (words)"
        );
    }

    #[test]
    fn calls_are_read_as_they_were_written() {
        let offered = [
            spec("tag_add", "", json!({}), json!([])),
            spec("pause", "", json!({}), json!([])),
        ];
        let calls = vec![
            (
                "tag_add".to_string(),
                json!({"add": ["a {b}"], "target": "m4"}),
            ),
            ("pause".to_string(), json!({})),
        ];
        let Reply::Calls(got) = read(&write(&calls), &offered) else {
            panic!("no calls");
        };
        let got: Vec<(String, Value)> = got
            .into_iter()
            .map(|(n, a)| (n, Value::Object(a)))
            .collect();
        assert_eq!(got, calls);
        assert_eq!(read(&write(&[]), &offered), Reply::None);
        // numbered, in a code block, twice, one that wasn't offered, and one cut short
        let r = "```\n1. pause {}\n2. pause {}\ndelete_all {}\ntag_add {\"add\": [\"x\"\n```";
        assert_eq!(
            read(r, &offered),
            Reply::Calls(vec![
                ("pause".into(), Map::new()),
                ("tag_add".into(), Map::new())
            ])
        );
        assert_eq!(read("I would pause it.", &offered), Reply::None);
    }
}
