//! The default flow: `email`, for each new email (one a watched account fetched, one dropped in a watched folder, or
//! one attached to another): its facts and attachments, its text for search by words and by meaning, the facts and questions in it (`text.facts`, v3, ADR-118), its language and the names it says (v4, ADR-121), the people in it, whose document it is when it is one (v5, ADR-148), and the dates it says (v6, ADR-222). Run by hand over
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
        "version": 6,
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
            {"id": "names", "step": "text.names", "title": "Find names (people, places)"},
            {"id": "papers", "step": "people.papers", "title": "Suggest whose document it is"},
            {"id": "dates", "step": "text.dates", "title": "Dates and times said"}
        ],
        "edges": [
            {"from": "text.text", "to": "meaning.after"},
            {"from": "meaning.passages", "to": "facts.after"},
            {"from": "text.text", "to": "language.after"},
            {"from": "text.text", "to": "names.after"},
            {"from": "text.text", "to": "papers.after"},
            {"from": "text.text", "to": "dates.after"}
        ],
        "layout": {"nodes": {"parse": {"x": 0, "y": 0}, "text": {"x": 260, "y": 0}, "people": {"x": 520, "y": 0},
                             "meaning": {"x": 520, "y": 140},
                             "facts": {"x": 780, "y": 140},
                             "language": {"x": 780, "y": 0}, "names": {"x": 1040, "y": 140},
                             "papers": {"x": 1040, "y": 0}, "dates": {"x": 520, "y": 280}}}
    })
}

/// The id of the flow for old mail in one file.
pub const MAILBOX: &str = "mailbox";

/// `mailbox`: a mailbox file (an mbox from Gmail's Takeout, Thunderbird or Apple Mail) split into its emails, each of
/// which goes on to `email`.
pub fn mailbox_json() -> Value {
    json!({
        "format": 1,
        "id": MAILBOX,
        "version": 1,
        "title": "Old mail (.mbox files)",
        "enabled": true,
        "triggers": ["resource.added", "manual"],
        "takes": {"op": "kind", "any": ["mailbox"]},
        "nodes": [{"id": "split", "step": "email.split", "title": "Take the emails out"}],
        "edges": [],
        "layout": {"nodes": {"split": {"x": 0, "y": 0}}}
    })
}

/// The flows this crate brings (the app puts them in beside the built-in ones).
pub fn flows() -> Vec<Flow> {
    [email_json(), mailbox_json()]
        .iter()
        .filter_map(|j| match Flow::from_json(&j.to_string()) {
            Ok(f) => Some(f),
            Err(p) => {
                fusion_reads::logs::warning(&format!("mail: a built-in flow doesn't read: {p:?}"));
                None
            }
        })
        .collect()
}
