//! The default flow: `email`, for each new email (one a watched account fetched, one dropped in a watched folder, or
//! one attached to another): its facts and attachments, its text for search by words and by meaning, the facts and questions in it (`text.facts`, v3, ADR-118), its language and the names it says (v4, ADR-121), and the people in it. Run by hand over
//! older ones.

use fusion_flow::Flow;
use serde_json::{Value, json};

/// Its id.
pub const EMAIL: &str = "email";

/// The flow's JSON.
pub fn email_json() -> Value {
    json!({
        "format": 1,
        "id": EMAIL,
        "version": 4,
        "title": "Email (watched accounts and .eml files)",
        "enabled": true,
        "triggers": ["resource.added", "manual"],
        "takes": {"op": "kind", "any": ["email"]},
        "nodes": [
            {"id": "parse", "step": "email.parse", "title": "Read the email"},
            {"id": "text", "step": "email.text", "title": "Email text"},
            {"id": "people", "step": "email.people", "title": "People in the email"},
            {"id": "meaning", "step": "text.embed", "title": "Index text by meaning"},
            {"id": "facts", "step": "text.facts", "title": "Facts and questions"},
            {"id": "language", "step": "lang.detect", "title": "Find the language"},
            {"id": "names", "step": "text.names", "title": "Find names (people, places)"}
        ],
        "edges": [
            {"from": "text.text", "to": "meaning.after"},
            {"from": "meaning.passages", "to": "facts.after"},
            {"from": "text.text", "to": "language.after"},
            {"from": "text.text", "to": "names.after"}
        ],
        "layout": {"nodes": {"parse": {"x": 0, "y": 0}, "text": {"x": 260, "y": 0}, "people": {"x": 520, "y": 0},
                             "meaning": {"x": 520, "y": 140},
                             "facts": {"x": 780, "y": 140},
                             "language": {"x": 780, "y": 0}, "names": {"x": 1040, "y": 140}}}
    })
}

/// The flows this crate brings (the app puts them in beside the built-in ones).
pub fn flows() -> Vec<Flow> {
    match Flow::from_json(&email_json().to_string()) {
        Ok(f) => vec![f],
        Err(p) => {
            fusion_reads::logs::warning(&format!("mail: the email flow doesn't read: {p:?}"));
            Vec::new()
        }
    }
}
