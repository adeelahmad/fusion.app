//! What the search box understands, told to the page (ADR-141): the operators with examples, the Tools bar's choices,
//! the Advanced search form's fields, and the form made into a search. One place, so the page, the help and the search
//! can't disagree.

use fusion_reads::rules as rl;
use serde_json::{Value, json};

/// The tabs over the results, in order: (id, label). `web` is only there when web results are on.
pub const TABS: [(&str, &str); 7] = [
    ("all", "All"),
    ("recordings", "Recordings"),
    ("videos", "Videos"),
    ("pictures", "Pictures"),
    ("documents", "Documents"),
    ("email", "Email"),
    ("people", "People"),
];

/// How recent: (id, label, the age as a rule says it).
pub const WHEN: [(&str, &str, &str); 5] = [
    ("hour", "Past hour", "1h"),
    ("day", "Past 24 hours", "1d"),
    ("week", "Past week", "7d"),
    ("month", "Past month", "31d"),
    ("year", "Past year", "366d"),
];

/// (name as typed, how it's written, what it does, a group)
const OPERATORS: [(&str, &str, &str, &str); 29] = [
    (
        "\"\"",
        "\"annual budget\"",
        "These words together, in this order",
        "words",
    ),
    (
        "-",
        "budget -draft",
        "Without this word (works on any operator too: -type:email)",
        "words",
    ),
    (
        "OR",
        "london OR paris",
        "Either word; use brackets to group",
        "words",
    ),
    (
        "*",
        "\"the * of rent\"",
        "Up to five words in the gap",
        "words",
    ),
    (
        "AROUND",
        "rent AROUND(3) london",
        "Two words at most this many words apart",
        "words",
    ),
    (
        "intitle:",
        "intitle:budget",
        "In the title or the file's name",
        "where",
    ),
    (
        "allintitle:",
        "allintitle: annual budget",
        "All of these in the title",
        "where",
    ),
    (
        "intext:",
        "intext:invoice",
        "In what was said or written, not the title",
        "where",
    ),
    (
        "allintext:",
        "allintext: paid invoice",
        "All of these in the text",
        "where",
    ),
    (
        "inurl:",
        "inurl:2024",
        "In the file's path or the page's address",
        "where",
    ),
    (
        "folder:",
        "folder:Work",
        "In a folder with this in its name",
        "where",
    ),
    (
        "site:",
        "site:example.com",
        "Web pages from this site, and email from addresses there",
        "where",
    ),
    (
        "in:",
        "in:\"Family videos\"",
        "In one of your collections",
        "where",
    ),
    (
        "type:",
        "type:video",
        "recording, video, picture, document, page or email",
        "kind",
    ),
    (
        "filetype:",
        "filetype:pdf",
        "Files that end in this",
        "kind",
    ),
    ("lang:", "lang:urdu", "In this language", "kind"),
    ("tag:", "tag:receipts", "With one of your tags", "kind"),
    ("is:", "is:edited", "edited, partial, translated", "kind"),
    (
        "person:",
        "person:Ali",
        "Someone heard, seen or tagged in it, or that it's about",
        "people",
    ),
    (
        "speaker:",
        "speaker:Ali",
        "Someone who speaks in the recording",
        "people",
    ),
    (
        "from:",
        "from:sara",
        "Who sent an email (a date here means since that day)",
        "people",
    ),
    ("to:", "to:ali", "Who an email went to", "people"),
    (
        "subject:",
        "subject:invoice",
        "In an email's subject",
        "people",
    ),
    (
        "after:",
        "after:2024-03",
        "Dated on or after this day, month or year",
        "when",
    ),
    ("before:", "before:2024", "Dated before it", "when"),
    (
        "..",
        "2019..2023",
        "Between two years; also date:, duration: and size:",
        "when",
    ),
    (
        "duration:",
        "duration:5m..10m",
        "Length; duration>1h works too",
        "size",
    ),
    ("size:", "size>50MB", "File size", "size"),
    (
        "related:",
        "related:x12",
        "Files like this one (its id)",
        "where",
    ),
];

fn labelled(list: &[(&str, &str)]) -> Vec<Value> {
    list.iter()
        .map(|(id, label)| json!({"id": id, "label": label}))
        .collect()
}

/// `GET /api/search/language`.
pub fn describe() -> Value {
    let types = [
        ("", "Any kind"),
        ("recording", "Recordings"),
        ("video", "Videos"),
        ("picture", "Pictures"),
        ("document", "Documents"),
        ("page", "Web pages"),
        ("email", "Email"),
    ];
    let mut when = vec![json!({"id": "", "label": "Any time"})];
    when.extend(
        WHEN.iter()
            .map(|(id, label, _)| json!({"id": id, "label": label})),
    );
    when.push(json!({"id": "custom", "label": "Custom range", "params": ["from", "to"]}));
    json!({
        "tabs": labelled(&TABS),
        "operators": OPERATORS.iter().map(|(name, example, about, group)| json!({
            "name": name, "example": example, "about": about, "group": group,
        })).collect::<Vec<_>>(),
        "tools": [
            {"param": "when", "label": "Time", "choices": when},
            {"param": "exact", "label": "Results", "choices": labelled(&[("", "All results"), ("1", "Exact words only")])},
            {"param": "sort", "label": "Sort by", "choices": labelled(&[("", "Best match"), ("newest", "Newest"), ("oldest", "Oldest"), ("added", "Just added"), ("largest", "Largest"), ("smallest", "Smallest"), ("longest", "Longest"), ("shortest", "Shortest"), ("name", "Name")])},
            {"param": "type", "label": "Kind", "choices": labelled(&types)},
            {"param": "person", "label": "Person", "complete": "person:"},
            {"param": "lang", "label": "Language", "complete": "lang:"},
            {"param": "length", "label": "Length", "choices": [
                {"id": "", "label": "Any length"},
                {"id": "short", "label": "Under 4 minutes", "set": {"max": "4"}},
                {"id": "medium", "label": "4 to 20 minutes", "set": {"min": "4", "max": "20"}},
                {"id": "long", "label": "Over 20 minutes", "set": {"min": "20"}},
            ]},
            {"param": "collection", "label": "Collection", "complete": "in:"},
            {"param": "tag", "label": "Tag", "complete": "tag:"},
            {"param": "folder", "label": "Folder", "complete": "folder:"},
        ],
        "advanced": [
            {"param": "all", "label": "All these words", "example": "budget london"},
            {"param": "phrase", "label": "This exact word or phrase", "example": "annual budget"},
            {"param": "any", "label": "Any of these words", "example": "rent lease"},
            {"param": "none", "label": "None of these words", "example": "draft"},
            {"param": "low", "label": "Years from", "example": "2019"},
            {"param": "high", "label": "Years to", "example": "2023"},
            {"param": "where", "label": "Words appear", "choices": labelled(&[
                ("", "Anywhere"), ("title", "In the title"), ("text", "In what was said or written"), ("path", "In the path or address")])},
            {"param": "person", "label": "Person", "complete": "person:"},
            {"param": "type", "label": "Kind", "choices": labelled(&types)},
            {"param": "filetype", "label": "File type", "example": "pdf"},
            {"param": "lang", "label": "Language", "complete": "lang:"},
            {"param": "folder", "label": "Folder", "complete": "folder:"},
            {"param": "site", "label": "Site or email domain", "example": "example.com"},
            {"param": "collection", "label": "Collection", "complete": "in:"},
            {"param": "tag", "label": "Tag", "complete": "tag:"},
            {"param": "sender", "label": "Email from", "example": "sara"},
            {"param": "min", "label": "At least this many minutes", "example": "5"},
            {"param": "max", "label": "At most this many minutes", "example": "60"},
        ],
    })
}

/// The operators whose name starts with this, for the box's suggestions: (name, what it does).
pub fn starting(text: &str) -> Vec<(&'static str, &'static str)> {
    let low = text.to_lowercase();
    OPERATORS
        .iter()
        .filter(|(name, ..)| name.ends_with(':') && name.starts_with(&low))
        .map(|(name, _, about, _)| (*name, *about))
        .collect()
}

fn quoted(v: &str) -> String {
    let v = v.trim().replace('"', "");
    if v.contains(char::is_whitespace) || v.contains(['(', ')']) {
        format!("\"{v}\"")
    } else {
        v
    }
}

/// The Advanced search form as a search: `get` gives a field's text ('' when it's empty).
pub fn compose(get: impl Fn(&str) -> String) -> String {
    let text = |k: &str| get(k).trim().to_string();
    let lead = match text("where").as_str() {
        "title" => "intitle:",
        "text" => "intext:",
        "path" => "inurl:",
        _ => "",
    };
    // the words as typed, a phrase kept together
    let pieces = |k: &str| -> Vec<String> {
        rl::typed(&text(k))
            .into_iter()
            .map(|t| t.text.trim_start_matches(['-', '+']).to_string())
            .filter(|t| {
                !matches!(
                    t.as_str(),
                    "" | "(" | ")" | "|" | "&" | "!" | "OR" | "AND" | "NOT"
                )
            })
            .collect()
    };
    let mut out: Vec<String> = pieces("all").iter().map(|w| format!("{lead}{w}")).collect();
    let phrase = text("phrase").replace('"', "");
    if !phrase.trim().is_empty() {
        out.push(format!("{lead}\"{}\"", phrase.trim()));
    }
    let any: Vec<String> = pieces("any").iter().map(|w| format!("{lead}{w}")).collect();
    match &any[..] {
        [] => {}
        [one] => out.push(one.clone()),
        many => out.push(format!("({})", many.join(" OR "))),
    }
    out.extend(pieces("none").iter().map(|w| format!("-{lead}{w}")));
    match (text("low"), text("high")) {
        (a, b) if a.is_empty() && b.is_empty() => {}
        (a, b) => out.push(format!("date:{}..{}", quoted(&a), quoted(&b))),
    }
    for (k, op) in [
        ("person", "person"),
        ("type", "type"),
        ("filetype", "filetype"),
        ("lang", "lang"),
        ("folder", "folder"),
        ("site", "site"),
        ("collection", "in"),
        ("tag", "tag"),
        ("sender", "sender"),
    ] {
        let v = text(k);
        if !v.is_empty() {
            out.push(format!("{op}:{}", quoted(&v)));
        }
    }
    for (k, op) in [("min", ">="), ("max", "<=")] {
        if let Ok(n) = text(k).parse::<f64>()
            && n > 0.0
        {
            out.push(format!("duration{op}{n}m"));
        }
    }
    out.join(" ")
}

/// Google's operators the web understands too; every other one is about the archive, and never leaves it.
const ON_THE_WEB: [&str; 6] = [
    "site",
    "intitle",
    "inurl",
    "intext",
    "filetype",
    "allintitle",
];

/// The part of a search that may be asked of the web: the words as typed and the web's own operators. What names
/// something in the archive (a person, a folder, a collection, a tag, a date range) is left out.
pub fn for_the_web(q: &str) -> String {
    let kept: Vec<String> = rl::typed(q)
        .into_iter()
        .filter(|t| {
            t.field.as_ref().is_none_or(|(name, op, value)| {
                op == ":"
                    && ON_THE_WEB.contains(&name.as_str())
                    && (name != "site" || value.contains('.'))
            })
        })
        .map(|t| t.text)
        .collect();
    // brackets, OR and AND only make sense with words left on both sides
    let word = |t: &String| {
        !matches!(
            t.as_str(),
            "(" | ")" | "OR" | "AND" | "NOT" | "|" | "||" | "&" | "&&" | "!"
        )
    };
    if !kept.iter().any(word) {
        return String::new();
    }
    let mut out: Vec<String> = Vec::new();
    for (i, t) in kept.iter().enumerate() {
        let joins = matches!(t.as_str(), "OR" | "AND" | "|" | "||" | "&" | "&&");
        if joins
            && (out.last().is_none_or(|l| !word(l) && l != ")")
                || kept.get(i + 1).is_none_or(|n| !word(n) && n != "("))
        {
            continue;
        }
        out.push(t.clone());
    }
    out.join(" ").replace("( )", "").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(fields: &[(&str, &str)]) -> String {
        compose(|k| {
            fields
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
                .unwrap_or_default()
        })
    }

    #[test]
    fn the_form_as_a_search() {
        assert_eq!(form(&[]), "");
        assert_eq!(
            form(&[
                ("all", "budget london"),
                ("phrase", "annual report"),
                ("any", "rent lease"),
                ("none", "draft"),
                ("low", "2019"),
                ("high", "2023"),
                ("person", "Ali Khan"),
                ("type", "document"),
                ("min", "5"),
            ]),
            "budget london \"annual report\" (rent OR lease) -draft date:2019..2023 person:\"Ali Khan\" type:document \
             duration>=5m"
        );
        assert_eq!(
            form(&[
                ("all", "annual budget"),
                ("none", "old"),
                ("where", "title")
            ]),
            "intitle:annual intitle:budget -intitle:old"
        );
        assert_eq!(form(&[("low", "2019")]), "date:2019..");
    }

    #[test]
    fn every_operator_shown_is_understood() {
        for (name, example, ..) in OPERATORS {
            let (rule, _) = rl::parse_search(example);
            let text = pycompat::json_dumps(&rule, false).unwrap_or_default();
            assert!(rl::is_boolean(example), "{name}: {example}");
            assert!(
                name == "related:" || !text.contains("field."),
                "{example} isn't understood: {text}"
            );
        }
    }

    #[test]
    fn only_the_typed_words_go_to_the_web() {
        assert_eq!(for_the_web("solar panel cost"), "solar panel cost");
        assert_eq!(
            for_the_web(
                "\"solar panels\" -used site:example.com person:Ali in:Family tag:home folder:Work after:2024"
            ),
            "\"solar panels\" -used site:example.com"
        );
        assert_eq!(for_the_web("person:Ali OR solar"), "solar");
        assert_eq!(for_the_web("(person:Ali OR speaker:Sara) solar"), "solar");
        assert_eq!(
            for_the_web("(solar OR wind) power"),
            "( solar OR wind ) power"
        );
        assert_eq!(for_the_web("person:Ali in:Family"), "");
        assert_eq!(for_the_web("related:x12"), "");
    }
}
