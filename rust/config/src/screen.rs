//! What stays on this computer (ADR-148): the numbers the owner keeps hidden (a passport, an ID, a bank account), left
//! out of anything on its way to an AI service, a connected app, Telegram or a dataset. `fusion_papers::hidden` knows
//! them and gives the functions as the app starts; the crates that send ask here, so none of them needs to know
//! papers. With nothing given (tests, tools) every text passes as it is.

use std::sync::RwLock;

use pycompat::{Dict, Py};
use serde_json::Value;

/// The three questions, as fusion-papers answers them.
#[derive(Clone, Copy)]
pub struct Screen {
    /// The text without its hidden numbers; None: it holds none.
    pub mask: fn(&str) -> Option<String>,
    /// Whether it holds one the owner keeps hidden (not merely a number after a label).
    pub holds: fn(&str) -> bool,
    /// Whether this file's pictures show one.
    pub stays: fn(i64) -> bool,
}

static SCREEN: RwLock<Option<Screen>> = RwLock::new(None);

pub fn set(s: Screen) {
    if let Ok(mut g) = SCREEN.write() {
        *g = Some(s);
    }
}

fn get() -> Option<Screen> {
    *SCREEN.read().unwrap_or_else(|e| e.into_inner())
}

/// Longer than this without a space is a picture or a sound as text, never words.
const BLOB: usize = 4096;

fn words(t: &str) -> bool {
    t.len() < BLOB || t.as_bytes()[..BLOB].contains(&b' ')
}

/// The text without its hidden numbers; None: nothing to leave out.
pub fn text(t: &str) -> Option<String> {
    let s = get()?;
    if words(t) { (s.mask)(t) } else { None }
}

/// [`text`], for one that's owned.
pub fn clean(t: String) -> String {
    text(&t).unwrap_or(t)
}

pub fn holds(t: &str) -> bool {
    get().is_some_and(|s| words(t) && (s.holds)(t))
}

/// Whether the pictures of the file being worked on stay on this computer.
pub fn stays(resource_id: i64) -> bool {
    resource_id > 0 && get().is_some_and(|s| (s.stays)(resource_id))
}

/// Every text in a JSON value, cleaned in place; whether anything was left out. JSON kept as text (a tool's answer,
/// its arguments) stays JSON: a number is only ever replaced inside its own string.
pub fn json(v: &mut Value) -> bool {
    match v {
        Value::String(s) => match text(s) {
            Some(t) => {
                *s = t;
                true
            }
            None => false,
        },
        // counted, not `any`: that stops at the first number and leaves the rest
        Value::Array(a) => a.iter_mut().filter_map(|v| json(v).then_some(())).count() > 0,
        Value::Object(o) => o.values_mut().filter_map(|v| json(v).then_some(())).count() > 0,
        _ => false,
    }
}

/// The same for the values Python-shaped requests are built from.
pub fn py(v: &Py) -> Py {
    match v {
        Py::Str(s) => text(s).map_or_else(|| v.clone(), Py::Str),
        Py::List(a) => Py::List(a.iter().map(py).collect()),
        Py::Tuple(a) => Py::Tuple(a.iter().map(py).collect()),
        Py::Dict(d) => {
            let mut out = Dict::new();
            for (k, x) in d.iter() {
                out.insert(k.clone(), py(x));
            }
            Py::Dict(out)
        }
        other => other.clone(),
    }
}

/// What a request with a picture of such a document is refused with.
pub const PICTURE: &str = "this file is a document with hidden numbers, so its picture isn't sent to an AI service: \
                           pick a model on this computer, or stop hiding them on the document";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_text_is_cleaned_wherever_it_sits() {
        // (a word no other test of this crate says: what's set here is the whole program's)
        set(Screen {
            mask: |t| t.contains("QX71").then(|| t.replace("QX71", "[hidden]")),
            holds: |t| t.contains("QX71"),
            stays: |id| id == 71,
        });
        let mut v = json!({"content": [{"type": "text", "text": "No: QX71"}], "n": 71, "args": "{\"q\": \"QX71\"}"});
        assert!(json(&mut v));
        assert_eq!(
            v,
            json!({"content": [{"type": "text", "text": "No: [hidden]"}], "n": 71, "args": "{\"q\": \"[hidden]\"}"})
        );
        assert!(!json(&mut json!(["nothing here", null, true])));
        let mut all = json!([["QX71", "QX71"], {"a": "QX71", "b": "QX71"}]);
        assert!(json(&mut all) && !all.to_string().contains("QX71"), "{all}");
        let mut d = Dict::new();
        d.insert(
            Py::Str("content".into()),
            Py::List(vec![Py::Str("QX71".into()), Py::Int(1.into())]),
        );
        let out = pycompat::to_json(&py(&Py::Dict(d)));
        assert_eq!(out, json!({"content": ["[hidden]", 1]}));
        assert!(holds("a QX71") && !holds("a"));
        assert!(stays(71) && !stays(0) && !stays(72));
        // a picture as text is left as it is
        let blob = "QX71".repeat(BLOB);
        assert_eq!(text(&blob), None);
    }
}
