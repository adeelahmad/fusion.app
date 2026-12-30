//! pytts/rules.py: which recordings belong to a collection, as conditions on anything the
//! catalogue holds, combined with all / any / not and line(...) groups; stored as JSON, written as
//! text, and compiled to one SQL condition over `media m LEFT JOIN results r`. Also the search box's
//! boolean language (`parse_search`).
//!
//! Rules are [`Py`] trees as the JSON holds them. Regular expressions are Python's (pycompat::re).

use std::collections::HashMap;
use std::sync::LazyLock;

use fusion_catalogue::Store;
use pycompat::{Dict, Py, re, str_repr};

use crate::py::{dict, get, get_or_none, has, list, number, py_float, py_int, s};

/// A rule that can't be used; `where_` says which part (e.g. 'all.2.any.0'), `at` the column in
/// text. `kind` is RuleError, or the ValueError / TypeError the original lets through.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleError {
    pub kind: &'static str,
    pub message: String,
    pub where_: String,
    pub at: Option<usize>,
}

impl RuleError {
    pub fn new(message: impl Into<String>) -> RuleError {
        RuleError {
            kind: "RuleError",
            message: message.into(),
            where_: String::new(),
            at: None,
        }
    }

    pub fn at_part(message: impl Into<String>, where_: &str) -> RuleError {
        RuleError {
            where_: where_.to_string(),
            ..RuleError::new(message)
        }
    }

    /// A Python exception the original doesn't turn into a RuleError ("ValueError: ...").
    fn python(e: String) -> RuleError {
        let (kind, message) = match e.split_once(": ") {
            Some(("TypeError", m)) => ("TypeError", m.to_string()),
            Some(("OverflowError", m)) => ("OverflowError", m.to_string()),
            Some(("ValueError", m)) => ("ValueError", m.to_string()),
            _ => ("ValueError", e),
        };
        RuleError {
            kind,
            message,
            where_: String::new(),
            at: None,
        }
    }
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type R<T> = Result<T, RuleError>;

// --------------------------------------------------------------------------- fields

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub label: String,
    /// text | number | duration | size | date | bool | words | json
    pub typ: &'static str,
    /// The value expression (line fields: over segments `s`, voices `lv`).
    pub sql: String,
    pub group: &'static str,
    pub help: &'static str,
    /// What was said: true for a recording when a line matches.
    pub line: bool,
    /// The full-text column for has / has any ("" = transcript and translation, "*" = everything).
    pub fts: Option<&'static str>,
    /// Many values per recording: an EXISTS template, the value is `x`, the condition `{cond}`.
    pub many: &'static str,
    /// SQL listing the values in the catalogue (for pickers).
    pub values: String,
    /// What a bare number means (duration: minutes, size: MB).
    pub unit: &'static str,
}

pub const SAID: &str = "What was said";
pub const REC: &str = "Recording";
pub const RESULT: &str = "Transcription";
pub const PEOPLE: &str = "People";
pub const MORE: &str = "More";
pub const MINE: &str = "Your metadata";

struct F {
    name: &'static str,
    label: &'static str,
    typ: &'static str,
    sql: &'static str,
    group: &'static str,
    help: &'static str,
    line: bool,
    fts: Option<&'static str>,
    many: &'static str,
    values: &'static str,
    unit: &'static str,
}

const BASE: F = F {
    name: "",
    label: "",
    typ: "text",
    sql: "",
    group: "",
    help: "",
    line: false,
    fts: None,
    many: "",
    values: "",
    unit: "",
};

const VOICES: &str = "SELECT DISTINCT name FROM voices ORDER BY auto, name";

static TABLE: [F; 42] = [
    F {
        name: "transcript",
        label: "Transcript",
        sql: "s.text",
        group: SAID,
        help: "a line of the transcript",
        line: true,
        fts: Some("text"),
        ..BASE
    },
    F {
        name: "translation",
        label: "Translation",
        sql: "COALESCE(s.translation, '')",
        group: SAID,
        help: "a line's English translation",
        line: true,
        fts: Some("translation"),
        ..BASE
    },
    F {
        name: "said",
        label: "Transcript or translation",
        sql: "(s.text || ' ' || COALESCE(s.translation, ''))",
        group: SAID,
        help: "a line, in either",
        line: true,
        fts: Some(""),
        ..BASE
    },
    F {
        name: "speaker",
        label: "Speaker of the line",
        sql: "COALESCE(lv.name, s.speaker, '')",
        group: SAID,
        help: "who said the line (a named voice, or a label like S1)",
        line: true,
        values: VOICES,
        ..BASE
    },
    F {
        name: "line_language",
        label: "Language of the line",
        sql: "COALESCE(s.language, '')",
        group: SAID,
        line: true,
        values: "SELECT DISTINCT language FROM segments WHERE language IS NOT NULL ORDER BY 1",
        ..BASE
    },
    F {
        name: "time",
        label: "Time in the recording",
        typ: "duration",
        sql: "s.t0",
        group: SAID,
        help: "when the line is said (5m = five minutes in)",
        line: true,
        unit: "minutes",
        ..BASE
    },
    F {
        name: "name",
        label: "File name",
        sql: "m.name",
        group: REC,
        ..BASE
    },
    F {
        name: "folder",
        label: "Folder",
        sql: "m.dir",
        group: REC,
        values: "SELECT dir FROM media GROUP BY dir ORDER BY COUNT(*) DESC LIMIT 60",
        ..BASE
    },
    F {
        name: "path",
        label: "Full path",
        sql: "m.path",
        group: REC,
        ..BASE
    },
    F {
        name: "format",
        label: "Format",
        sql: "COALESCE(m.ext, '')",
        group: REC,
        help: "file extension, e.g. m4a",
        values: "SELECT DISTINCT ext FROM media WHERE ext != '' ORDER BY 1",
        ..BASE
    },
    F {
        name: "date",
        label: "Recorded",
        typ: "date",
        sql: "m.dated",
        group: REC,
        help: "when it was recorded (its own date tag, else the file's date)",
        ..BASE
    },
    F {
        name: "added",
        label: "Found by Fusion",
        typ: "date",
        sql: "m.first_seen",
        group: REC,
        ..BASE
    },
    F {
        name: "modified",
        label: "File modified",
        typ: "date",
        sql: "(m.mtime_ns / 1e9)",
        group: REC,
        ..BASE
    },
    F {
        name: "duration",
        label: "Length",
        typ: "duration",
        sql: "m.duration",
        group: REC,
        help: "10m, 1h30m, 1:30:00; a bare number is minutes",
        unit: "minutes",
        ..BASE
    },
    F {
        name: "size",
        label: "File size",
        typ: "size",
        sql: "m.size",
        group: REC,
        help: "20MB, 1.5G; a bare number is MB",
        unit: "MB",
        ..BASE
    },
    F {
        name: "video",
        label: "Has video",
        typ: "bool",
        sql: "COALESCE(m.has_video, 0)",
        group: REC,
        ..BASE
    },
    F {
        name: "tags",
        label: "Container tags",
        sql: "COALESCE(m.tags, '')",
        group: REC,
        help: "title, artist, comment... as written in the file (tags.title for one)",
        ..BASE
    },
    F {
        name: "title",
        label: "Title",
        sql: "COALESCE(m.title, '')",
        group: MINE,
        help: "the title you gave it",
        ..BASE
    },
    F {
        name: "description",
        label: "Description",
        sql: "COALESCE(m.description, '')",
        group: MINE,
        ..BASE
    },
    F {
        name: "notes",
        label: "Notes",
        sql: "(COALESCE(m.notes, '') || ' ' || COALESCE((SELECT group_concat(n.text, ' ') FROM notes n WHERE n.media_id = m.id), ''))",
        group: MINE,
        help: "your notes on it and on its lines",
        ..BASE
    },
    F {
        name: "search",
        label: "Words anywhere",
        typ: "words",
        sql: "",
        group: MINE,
        help: "transcript, translation, title, notes, your fields, AI notes, earlier versions (fast, by the word index)",
        fts: Some("*"),
        ..BASE
    },
    F {
        name: "anything",
        label: "Anything",
        sql: "(m.name || ' ' || COALESCE(m.title, '') || ' ' || COALESCE(m.description, '') || ' ' || COALESCE(m.notes, '') || ' ' || COALESCE(r.transcript, '') || ' ' || COALESCE(r.translation, '') || ' ' || COALESCE((SELECT group_concat(x.text, ' ') FROM extra_fts x WHERE x.media_id = m.id), ''))",
        group: MINE,
        help: "transcript, translation, metadata, your fields and notes, AI notes, earlier versions",
        ..BASE
    },
    F {
        name: "status",
        label: "Status",
        sql: "CASE WHEN EXISTS (SELECT 1 FROM processing w WHERE w.path = m.path) THEN 'in progress' ELSE COALESCE(r.kind, 'unprocessed') END",
        group: RESULT,
        help: "ok (completed), in progress (queued or being transcribed), failed, skipped, no speech, english, unprocessed",
        values: "SELECT 'in progress' UNION SELECT DISTINCT COALESCE(kind, 'unprocessed') FROM results ORDER BY 1",
        ..BASE
    },
    F {
        name: "language",
        label: "Language",
        sql: "COALESCE(r.language, '')",
        group: RESULT,
        values: "SELECT DISTINCT language FROM results WHERE language IS NOT NULL ORDER BY 1",
        ..BASE
    },
    F {
        name: "transcribed",
        label: "Transcribed",
        typ: "date",
        sql: "r.updated",
        group: RESULT,
        help: "when Fusion last processed it",
        ..BASE
    },
    F {
        name: "edited",
        label: "Edited by hand",
        typ: "bool",
        sql: "(r.edited IS NOT NULL)",
        group: RESULT,
        ..BASE
    },
    F {
        name: "partial",
        label: "Transcribed in part",
        typ: "bool",
        sql: "(r.kind = 'ok' AND json_valid(r.settings) \
              AND (COALESCE(json_array_length(r.settings, '$.voice_rules.applied'), 0) > 0 \
                   OR COALESCE(json_extract(r.settings, '$.voice_rules.lines_left_out'), 0) > 0) \
              AND json_extract(r.settings, '$.filled_gaps') IS NULL)",
        group: RESULT,
        help: "voice rules left some speakers' parts out; Transcribe the rest fills them in",
        ..BASE
    },
    F {
        name: "translated",
        label: "Translated",
        typ: "bool",
        sql: "(COALESCE(r.translation, '') != '')",
        group: RESULT,
        ..BASE
    },
    F {
        name: "lines",
        label: "Lines",
        typ: "number",
        sql: "(SELECT COUNT(*) FROM segments x WHERE x.media_id = m.id)",
        group: RESULT,
        ..BASE
    },
    F {
        name: "words",
        label: "Words",
        typ: "number",
        sql: "(CASE WHEN COALESCE(r.transcript, '') = '' THEN 0 ELSE length(r.transcript) - length(replace(r.transcript, ' ', '')) + 1 END)",
        group: RESULT,
        help: "words in the transcript",
        ..BASE
    },
    F {
        name: "urdu_share",
        label: "Urdu share",
        typ: "number",
        sql: "ROUND(r.urdu_share * 100, 1)",
        group: RESULT,
        help: "percent of Roman Urdu words",
        ..BASE
    },
    F {
        name: "model",
        label: "Model",
        sql: "COALESCE(r.model, '')",
        group: RESULT,
        help: "the whisper model used",
        values: "SELECT DISTINCT model FROM results WHERE model IS NOT NULL ORDER BY 1",
        ..BASE
    },
    F {
        name: "voice",
        label: "Person in it",
        sql: "xv.name",
        group: PEOPLE,
        help: "a named voice heard in the recording",
        many: "EXISTS (SELECT 1 FROM speakers xs JOIN voices xv ON xv.id = xs.voice_id WHERE xs.media_id = m.id AND {cond})",
        values: VOICES,
        ..BASE
    },
    F {
        name: "speakers",
        label: "Speakers",
        typ: "number",
        sql: "(SELECT COUNT(*) FROM speakers x WHERE x.media_id = m.id)",
        group: PEOPLE,
        help: "how many people speak",
        ..BASE
    },
    F {
        name: "ai_notes",
        label: "AI notes",
        sql: "COALESCE(xd.content, '')",
        group: MORE,
        help: "summaries and notes made for the recording",
        many: "EXISTS (SELECT 1 FROM ai_docs xd WHERE xd.media_id = m.id AND {cond})",
        ..BASE
    },
    F {
        name: "collection",
        label: "In collection",
        sql: "xc.name",
        group: MORE,
        many: "EXISTS (SELECT 1 FROM collection_members xm JOIN collections xc ON xc.id = xm.collection_id WHERE xm.media_id = m.id AND {cond})",
        values: "SELECT name FROM collections ORDER BY name COLLATE NOCASE",
        ..BASE
    },
    F {
        name: "views",
        label: "Views",
        typ: "number",
        sql: "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')",
        group: MORE,
        help: "times its page was opened (with activity on)",
        ..BASE
    },
    F {
        name: "viewed",
        label: "Last viewed",
        typ: "date",
        sql: "(SELECT MAX(a.at) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')",
        group: MORE,
        help: "when its page was last opened",
        ..BASE
    },
    F {
        name: "codec",
        label: "Audio codec",
        sql: "COALESCE(m.codec, '')",
        group: MORE,
        ..BASE
    },
    F {
        name: "sample_rate",
        label: "Sample rate",
        typ: "number",
        sql: "m.sample_rate",
        group: MORE,
        help: "Hz",
        ..BASE
    },
    F {
        name: "bit_rate",
        label: "Bit rate",
        typ: "number",
        sql: "(m.bit_rate / 1000.0)",
        group: MORE,
        help: "kbit/s",
        ..BASE
    },
    F {
        name: "channels",
        label: "Channels",
        sql: "COALESCE(m.channels, '')",
        group: MORE,
        ..BASE
    },
];

/// The fields, in the original's order.
pub static FIELDS: LazyLock<Vec<Field>> = LazyLock::new(|| {
    TABLE
        .iter()
        .filter(|f| !f.name.is_empty())
        .map(|f| Field {
            name: f.name.into(),
            label: f.label.into(),
            typ: f.typ,
            sql: f.sql.into(),
            group: f.group,
            help: f.help,
            line: f.line,
            fts: f.fts,
            many: f.many,
            values: f.values.into(),
            unit: f.unit,
        })
        .collect()
});

fn field_named(name: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.name == name)
}

pub fn is_field(name: &str) -> bool {
    field_named(name).is_some()
}

const ALIASES: [(&str, &str); 17] = [
    ("text", "transcript"),
    ("said_or_translated", "said"),
    ("person", "voice"),
    ("people", "voice"),
    ("who", "speaker"),
    ("file", "name"),
    ("filename", "name"),
    ("dir", "folder"),
    ("ext", "format"),
    ("length", "duration"),
    ("recorded", "date"),
    ("kind", "status"),
    ("lang", "language"),
    ("note", "notes"),
    ("ai", "ai_notes"),
    ("summary", "ai_notes"),
    ("in", "collection"),
];

/// Measurements and settings kept as JSON: quality.snr_db > 15, tags.title contains interview.
pub const JSON_COLUMNS: [(&str, &str); 8] = [
    ("quality", "r.quality"),
    ("speech", "r.speech"),
    ("restore", "r.restore"),
    ("timings", "r.timings"),
    ("settings", "r.settings"),
    ("outputs", "r.outputs"),
    ("tags", "m.tags"),
    ("archive", "m.archive"),
];

fn alias(key: &str) -> &str {
    ALIASES
        .iter()
        .find(|(a, _)| *a == key)
        .map_or(key, |(_, b)| b)
}

/// `get_field(name)`.
pub fn get_field(name: &Py) -> R<Field> {
    let raw_text = if name.truthy() {
        name.to_str()
    } else {
        String::new()
    };
    let raw = pycompat::strip(&raw_text).to_string();
    let key = raw.to_lowercase();
    let key = alias(&key);
    if let Some(f) = field_named(key) {
        return Ok(f.clone());
    }
    if let Some((head, rest)) = raw.split_once('.') {
        let head_l = head.to_lowercase();
        if (head_l == "field" || head_l == "fields") && !pycompat::strip(rest).is_empty() {
            // one of your fields; tags lists stay JSON (so "contains" finds a tag), other values unquoted
            let label = pycompat::strip(rest).to_string();
            let name = label.replace('\'', "''");
            return Ok(Field {
                name: raw.clone(),
                label,
                typ: "json",
                sql: format!(
                    "(SELECT CASE WHEN json_valid(fv.value) AND json_type(fv.value) NOT IN ('array', 'object') THEN json_extract(fv.value, '$') ELSE fv.value END FROM field_values fv JOIN fields f ON f.id = fv.field_id WHERE fv.media_id = m.id AND f.name = '{name}' COLLATE NOCASE)"
                ),
                group: MINE,
                help: "",
                line: false,
                fts: None,
                many: "",
                values: format!(
                    "SELECT DISTINCT CASE WHEN json_valid(fv.value) AND json_type(fv.value) NOT IN ('array', 'object') THEN json_extract(fv.value, '$') ELSE fv.value END FROM field_values fv JOIN fields f ON f.id = fv.field_id WHERE f.name = '{name}' COLLATE NOCASE LIMIT 60"
                ),
                unit: "",
            });
        }
        if let Some((_, col)) = JSON_COLUMNS.iter().find(|(h, _)| *h == head_l)
            && pycompat::re!(r"[A-Za-z0-9_][A-Za-z0-9_.\-]*")
                .fullmatch(rest)
                .is_some()
        {
            let path = format!(
                "$.{}",
                rest.split('.')
                    .map(|p| format!("\"{p}\""))
                    .collect::<Vec<_>>()
                    .join(".")
            );
            return Ok(Field {
                name: raw.clone(),
                label: raw.clone(),
                typ: "json",
                sql: format!("json_extract({col}, '{path}')"),
                group: MORE,
                help: "",
                line: false,
                fts: None,
                many: "",
                values: String::new(),
                unit: "",
            });
        }
    }
    Err(RuleError::new(format!(
        "unknown field {}: {} (or field.<your field>, quality.<key>, tags.<key>, ...)",
        str_repr(&raw),
        FIELDS
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

// --------------------------------------------------------------------------- operators

pub const TEXT_OPS: [&str; 15] = [
    "contains",
    "not contains",
    "matches",
    "not matches",
    "has",
    "has any",
    "not has",
    "is",
    "is not",
    "in",
    "not in",
    "starts with",
    "ends with",
    "is empty",
    "is set",
];
pub const NUMBER_OPS: [&str; 9] = [
    "=", "!=", ">", ">=", "<", "<=", "between", "is empty", "is set",
];
pub const DATE_OPS: [&str; 9] = [
    "on",
    "after",
    "before",
    "until",
    "between",
    "within",
    "not within",
    "is empty",
    "is set",
];
pub const BOOL_OPS: [&str; 2] = ["is true", "is false"];
pub const WORDS_OPS: [&str; 4] = ["has", "has any", "not has", "not has any"];

/// `OPS_BY_TYPE[t]`.
pub fn ops_by_type(t: &str) -> Vec<&'static str> {
    match t {
        "words" => WORDS_OPS.to_vec(),
        "text" => TEXT_OPS.to_vec(),
        "number" | "duration" | "size" => NUMBER_OPS.to_vec(),
        "date" => DATE_OPS.to_vec(),
        "bool" => BOOL_OPS.to_vec(),
        "json" => {
            let mut v = TEXT_OPS.to_vec();
            v.extend(NUMBER_OPS.iter().filter(|o| !TEXT_OPS.contains(o)));
            v
        }
        _ => Vec::new(),
    }
}

pub fn op_label(op: &str) -> &'static str {
    match op {
        "contains" => "contains",
        "not contains" => "doesn't contain",
        "matches" => "matches the pattern",
        "not matches" => "doesn't match the pattern",
        "has" => "has the words",
        "has any" => "has any of the words",
        "not has" => "doesn't have the words",
        "is" => "is",
        "is not" => "isn't",
        "in" => "is one of",
        "not in" => "is none of",
        "starts with" => "starts with",
        "ends with" => "ends with",
        "is empty" => "is empty",
        "is set" => "isn't empty",
        "=" => "=",
        "!=" => "≠",
        ">" => ">",
        ">=" => "≥",
        "<" => "<",
        "<=" => "≤",
        "between" => "between",
        "on" => "on",
        "after" => "on or after",
        "before" => "before",
        "until" => "up to and on",
        "within" => "in the last",
        "not within" => "not in the last",
        "is true" => "yes",
        "is false" => "no",
        "not has any" => "has none of the words",
        _ => "",
    }
}

pub const NO_VALUE: [&str; 4] = ["is empty", "is set", "is true", "is false"];

fn no_value(op: &str) -> bool {
    NO_VALUE.contains(&op)
}

/// `NEGATIVE.get(op)`: the positive form of a negative operator.
pub fn negative(op: &str) -> Option<&'static str> {
    match op {
        "not contains" => Some("contains"),
        "not matches" => Some("matches"),
        "not has" => Some("has"),
        "is not" => Some("is"),
        "not in" => Some("in"),
        _ => None,
    }
}

fn op_alias(o: &str) -> &str {
    match o {
        "~" => "matches",
        "!~" => "not matches",
        "==" => "is",
        "=~" => "matches",
        "regex" => "matches",
        "not regex" => "not matches",
        "equals" => "is",
        "not equals" => "is not",
        "since" => "after",
        "older than" => "not within",
        "includes" => "contains",
        "doesn't contain" => "not contains",
        "has all" => "has",
        "any of" => "has any",
        "one of" => "in",
        "none of" => "not in",
        "not has any" => "not has any",
        other => other,
    }
}

/// `_op(op, f)`: the operator in its own spelling, checked against the field's type.
pub fn op_of(op: &Py, f: &Field) -> R<String> {
    let text = if op.truthy() {
        op.to_str()
    } else {
        String::new()
    };
    let o = pycompat::split_words(&text.to_lowercase()).join(" ");
    let mut o = op_alias(&o).to_string();
    let t = f.typ;
    if matches!(t, "number" | "duration" | "size" | "json") && (o == "is" || o == "is not") {
        o = if o == "is" { "=" } else { "!=" }.into();
    }
    if t == "text" && (o == "=" || o == "!=") {
        o = if o == "=" { "is" } else { "is not" }.into();
    }
    if t == "date" {
        o = match o.as_str() {
            ">" | ">=" => "after",
            "<" => "before",
            "<=" => "until",
            "=" | "is" => "on",
            other => other,
        }
        .to_string();
    }
    if t == "bool" && matches!(o.as_str(), "is" | "=" | "is not" | "!=") {
        return Err(RuleError::new(format!(
            "{}: use 'is true' / 'is false' (or just '{}' / 'not {}')",
            f.name, f.name, f.name
        )));
    }
    let mut allowed = ops_by_type(t);
    if t == "text" || t == "json" {
        allowed.push("not has any");
    }
    if !allowed.contains(&o.as_str()) {
        return Err(RuleError::new(format!(
            "{} can't use {}: {}",
            f.name,
            op.repr(),
            ops_by_type(t).join(", ")
        )));
    }
    Ok(o)
}

// --------------------------------------------------------------------------- values

pub fn seconds(v: &Py, unit: &str) -> R<f64> {
    if let Some(x) = number(v) {
        return Ok(x * if unit == "minutes" { 60.0 } else { 1.0 });
    }
    fusion_config::filters::parse_seconds(
        &Py::Str(v.to_str()),
        if unit == "minutes" { "m" } else { "s" },
    )
    .map_err(|e| RuleError::python(format!("{}: {}", e.kind, e.message)))
}

pub fn bytes(v: &Py) -> R<f64> {
    if let Some(x) = number(v) {
        return Ok(x * 1e6);
    }
    let raw = v.to_str();
    let t = pycompat::strip(&raw);
    if pycompat::re!(r"[\d.]+").fullmatch(t).is_some() {
        return py_float(&Py::Str(t.into()))
            .map(|x| x * 1e6)
            .map_err(RuleError::python);
    }
    match fusion_config::filters::parse_size(&Py::Str(t.into())) {
        Ok(n) => py_float(&n).map_err(RuleError::python),
        Err(e) => Err(RuleError::python(format!("{}: {}", e.kind, e.message))),
    }
}

fn num(v: &Py) -> R<f64> {
    py_float(v).map_err(|_| RuleError::new(format!("{} isn't a number", v.repr())))
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// `_span(v)`: a date as [start, end): a day, a month (2024-05), a year (2024), an exact time, or
/// today / yesterday / 30d.
pub fn span(v: &Py) -> R<(f64, f64)> {
    let raw = v.to_str();
    let t = pycompat::strip(&raw).to_string();
    let start = fusion_config::filters::parse_when(&Py::Str(t.clone()), now())
        .map_err(|e| RuleError::new(e.message))?;
    let d = pycompat::datetime::fromtimestamp(start).map_err(RuleError::python)?;
    let ts = |m: pycompat::datetime::Moment| m.timestamp().map_err(RuleError::python);
    let end = if pycompat::re!(r"\d{4}").fullmatch(&t).is_some() {
        let next = pycompat::datetime::Moment {
            year: d.year + 1,
            ..d
        };
        if next.year > 9999 {
            return Err(RuleError::python(
                "ValueError: year 10000 is out of range".into(),
            ));
        }
        ts(next)?
    } else if pycompat::re!(r"\d{4}-\d{2}").fullmatch(&t).is_some() {
        ts(pycompat::datetime::Moment {
            year: d.year + i64::from(d.month == 12),
            month: d.month % 12 + 1,
            ..d
        })?
    } else if pycompat::re!(r"\d{4}-\d{2}-\d{2}").fullmatch(&t).is_some()
        || matches!(t.to_lowercase().as_str(), "today" | "yesterday")
    {
        ts(d.add_days(1))?
    } else {
        return Ok((start, start + 1.0));
    };
    Ok((start, end))
}

pub fn age(v: &Py) -> R<f64> {
    fusion_config::filters::parse_seconds(&Py::Str(v.to_str()), "d")
        .map_err(|_| RuleError::new(format!("{}: use an age like 30d, 2w, 6mo, 1y", v.repr())))
}

/// `_list(v)`: a list's items, or the parts of a text between commas and line breaks.
pub fn list_of(v: &Py) -> R<Vec<String>> {
    let out: Vec<String> = match v {
        Py::List(items) | Py::Tuple(items) => items.iter().map(Py::to_str).collect(),
        other => {
            let t = if other.truthy() {
                other.to_str()
            } else {
                String::new()
            };
            pycompat::re!(r"[,\n]")
                .split_plain(&t)
                .into_iter()
                .map(|x| pycompat::strip(&x).to_string())
                .collect()
        }
    };
    let out: Vec<String> = out.into_iter().filter(|x| !x.is_empty()).collect();
    if out.is_empty() {
        return Err(RuleError::new("give at least one value"));
    }
    Ok(out)
}

/// `_pair(v)`.
pub fn pair(v: &Py) -> R<(Py, Py)> {
    if let Py::List(items) | Py::Tuple(items) = v
        && items.len() == 2
    {
        return Ok((items[0].clone(), items[1].clone()));
    }
    let t = if v.truthy() {
        v.to_str()
    } else {
        String::new()
    };
    let parts = pycompat::re!(r"\s*(?:,|\band\b|\.\.|–)\s*").split_plain(pycompat::strip(&t));
    if parts.len() == 2 && parts.iter().all(|p| !p.is_empty()) {
        return Ok((s(parts[0].clone()), s(parts[1].clone())));
    }
    Err(RuleError::new(format!(
        "between needs two values (e.g. [5m, 30m]), not {}",
        v.repr()
    )))
}

/// `_pattern(v)`: a regular expression that compiles.
fn pattern(v: &Py) -> R<String> {
    let p = match v {
        Py::None => String::new(),
        other => other.to_str(),
    };
    if p.is_empty() {
        return Err(RuleError::new("an empty pattern matches everything"));
    }
    if let Err(e) = re::compile(&p, 0) {
        return Err(RuleError::new(format!("pattern /{p}/: {e}")));
    }
    Ok(p)
}

/// `terms(v)`: words and "quoted phrases" -> [(text, is_phrase)].
pub fn terms(v: &Py) -> R<Vec<(String, bool)>> {
    let text = if v.truthy() {
        v.to_str()
    } else {
        String::new()
    };
    let mut out = Vec::new();
    for m in pycompat::re!(r#""([^"]*)"|(\S+)"#).find_iter(&text) {
        if let Some(g) = m.group(1) {
            if !pycompat::strip(g).is_empty() {
                out.push((pycompat::split_words(g).join(" "), true));
            }
        } else {
            let w = m
                .group(2)
                .unwrap_or_default()
                .trim_matches(|c| c == '\'' || c == '*');
            if !w.is_empty() {
                out.push((w.to_string(), false));
            }
        }
    }
    if out.is_empty() {
        return Err(RuleError::new("give at least one word"));
    }
    Ok(out)
}

pub fn fts_term(text: &str, phrase: bool, column: Option<&str>) -> String {
    let q = format!(
        "\"{}\"{}",
        text.replace('"', "\"\""),
        if phrase { "" } else { "*" }
    );
    match column {
        Some(c) if !c.is_empty() => format!("{c} : {q}"),
        _ => q,
    }
}

/// A whole full-text query for one word or phrase, in either spelling of its dotted letters
/// ([`pycompat::other_spelling`]).
pub fn fts_either(text: &str, phrase: bool) -> String {
    let q = fts_term(text, phrase, None);
    match pycompat::other_spelling(text) {
        Some(o) => format!("{q} OR {}", fts_term(&o, phrase, None)),
        None => q,
    }
}

/// Words within `within` words of each other, as the full-text index asks it.
pub fn near_fts(value: &Py, within: i64) -> R<String> {
    let parts: Vec<String> = terms(value)?
        .iter()
        .map(|(t, p)| fts_term(t, *p, None))
        .collect();
    Ok(format!(
        "NEAR({}, {})",
        parts.join(" "),
        within.clamp(0, 1000)
    ))
}

// --------------------------------------------------------------------------- compiling to SQL

pub const LINE_FROM: &str = "FROM segments s LEFT JOIN speakers lsp ON lsp.media_id = s.media_id AND lsp.label = s.speaker LEFT JOIN voices lv ON lv.id = lsp.voice_id WHERE s.media_id = m.id";

#[derive(Debug, Clone, Default)]
pub struct Compiled {
    pub sql: String,
    pub args: Vec<Py>,
    /// Other collections it reads (refresh those first).
    pub collections: Vec<Py>,
}

pub struct Compiler {
    pub fts: bool,
    pub now: f64,
    pub args: Vec<Py>,
    pub collections: Vec<Py>,
    /// word -> recordings with it spelled otherwise (Sonic).
    pub near: HashMap<String, Vec<i64>>,
}

impl Compiler {
    pub fn new(fts: bool, now_: Option<f64>, near: Option<&HashMap<String, Vec<i64>>>) -> Compiler {
        Compiler {
            fts,
            now: now_.unwrap_or_else(now),
            args: Vec::new(),
            collections: Vec::new(),
            near: near
                .map(|n| {
                    n.iter()
                        .map(|(k, v)| (k.to_lowercase(), v.clone()))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn compile(mut self, node: &Py) -> R<Compiled> {
        let sql = if node.truthy() {
            self.node(node, "file", "")?
        } else {
            "1".to_string()
        };
        Ok(Compiled {
            sql,
            args: self.args,
            collections: self.collections,
        })
    }

    pub fn node(&mut self, node: &Py, scope: &str, where_: &str) -> R<String> {
        let Py::Dict(_) = node else {
            return Err(RuleError::at_part(
                "expected a condition or a group",
                where_,
            ));
        };
        for (key, glue, none) in [("all", " AND ", "1"), ("any", " OR ", "0")] {
            if let Some(kids) = get(node, key) {
                let Py::List(kids) = kids else {
                    return Err(RuleError::at_part(format!("'{key}' takes a list"), where_));
                };
                let mut parts = Vec::new();
                for (i, k) in kids.iter().enumerate() {
                    let w = format!("{where_}.{key}.{i}");
                    parts.push(self.node(k, scope, w.trim_start_matches('.'))?);
                }
                return Ok(if parts.is_empty() {
                    none.to_string()
                } else {
                    format!("({})", parts.join(glue))
                });
            }
        }
        if let Some(inner) = get(node, "not") {
            let w = format!("{where_}.not");
            return Ok(format!(
                "(NOT {})",
                self.node(inner, scope, w.trim_start_matches('.'))?
            ));
        }
        if let Some(inner) = get(node, "line") {
            if scope == "line" {
                return Err(RuleError::at_part(
                    "line(...) can't be inside another line(...)",
                    where_,
                ));
            }
            let w = format!("{where_}.line");
            let cond = self.node(inner, "line", w.trim_start_matches('.'))?;
            return lines(&cond, get_or_none(node, "min"), where_);
        }
        if has(node, "field") {
            return self.cond(node, scope).map_err(|e| {
                if e.kind == "RuleError" {
                    RuleError::at_part(e.message, where_)
                } else {
                    e
                }
            });
        }
        Err(RuleError::at_part(
            "expected all / any / not / line, or a field",
            where_,
        ))
    }

    /// The search box's own conditions (ADR-141), which aren't fields of the rule builder: words near each other, and
    /// recordings already looked up (`ids`).
    fn search_cond(&mut self, c: &Py) -> R<Option<String>> {
        let name = get_or_none(c, "field");
        if *name == s("among") {
            let ids = get_or_none(c, "value");
            self.args
                .push(s(pycompat::json_dumps(ids, true).unwrap_or_default()));
            return Ok(Some("(m.id IN (SELECT value FROM json_each(?)))".into()));
        }
        if *name != s("around") {
            return Ok(None);
        }
        let value = get_or_none(c, "value");
        if !self.fts {
            return self.fts_all("has", value).map(Some);
        }
        let q = near_fts(value, py_int(get_or_none(c, "within")).unwrap_or(0))?;
        self.args.push(s(q.clone()));
        self.args.push(s(q));
        Ok(Some(
            "(m.id IN (SELECT s.media_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE \
             segments_fts MATCH ? UNION SELECT CAST(media_id AS INTEGER) FROM extra_fts WHERE extra_fts MATCH ?))"
                .into(),
        ))
    }

    pub fn cond(&mut self, c: &Py, scope: &str) -> R<String> {
        if let Some(sql) = self.search_cond(c)? {
            return Ok(sql);
        }
        let f = get_field(get_or_none(c, "field"))?;
        let default = s(if f.typ != "bool" { "is set" } else { "is true" });
        let op = op_of(get(c, "op").unwrap_or(&default), &f)?;
        let value = get_or_none(c, "value").clone();
        if !no_value(&op) && crate::py::blank(&value) {
            return Err(RuleError::new(format!("{} {op}: what value?", f.name)));
        }
        if f.name == "collection" && (op == "is" || op == "in") {
            if op == "is" {
                self.collections.push(value.clone());
            } else {
                self.collections.extend(list_of(&value)?.into_iter().map(s));
            }
        } else if f.name == "collection" {
            self.collections.push(s("*"));
        }
        if f.fts == Some("*") {
            if !WORDS_OPS.contains(&op.as_str()) {
                return Err(RuleError::new(format!(
                    "words anywhere: has, has any, not has (not {op})"
                )));
            }
            let pos = self.fts_all(if op.contains("any") { "has any" } else { "has" }, &value)?;
            return Ok(if op.starts_with("not") {
                format!("(NOT {pos})")
            } else {
                pos
            });
        }
        let neg = negative(&op).or(if op == "not has any" {
            Some("has any")
        } else {
            None
        });
        if f.line && scope == "file" {
            if WORDS_OPS.contains(&op.as_str()) && self.fts && f.fts.is_some() {
                let pos = self.fts_file(
                    &f,
                    if op.contains("any") { "has any" } else { "has" },
                    &value,
                    get_or_none(c, "min"),
                )?;
                return Ok(if op.starts_with("not") {
                    format!("(NOT {pos})")
                } else {
                    pos
                });
            }
            if let Some(n) = neg {
                // "transcript doesn't contain x": no line contains it
                let e = self.expr(&f, n, &value, c)?;
                return Ok(format!("(NOT {})", lines(&e, &Py::None, "")?));
            }
            let e = self.expr(&f, &op, &value, c)?;
            return lines(&e, get_or_none(c, "min"), "");
        }
        if !f.many.is_empty() {
            if let Some(n) = neg {
                let e = self.expr(&f, n, &value, c)?;
                return Ok(format!("(NOT {})", f.many.replace("{cond}", &e)));
            }
            if op == "is empty" {
                let e = self.expr(&f, "is set", &Py::None, c)?;
                return Ok(format!("(NOT {})", f.many.replace("{cond}", &e)));
            }
            let e = self.expr(&f, &op, &value, c)?;
            return Ok(f.many.replace("{cond}", &e));
        }
        if let Some(n) = neg
            && op != "is not"
            && op != "not in"
        {
            return Ok(format!("(NOT {})", self.expr(&f, n, &value, c)?));
        }
        self.expr(&f, &op, &value, c)
    }

    /// Words anywhere about a recording: its lines (transcript and translation) and everything else
    /// indexed.
    fn fts_all(&mut self, op: &str, value: &Py) -> R<String> {
        let ts = terms(value)?;
        if !self.fts {
            let hay = "LOWER(m.name || ' ' || COALESCE(m.title, '') || ' ' || COALESCE(m.description, '') || ' ' || COALESCE(m.notes, '') || ' ' || COALESCE(r.transcript, '') || ' ' || COALESCE(r.translation, ''))";
            let mut parts = Vec::new();
            for (t, _) in &ts {
                self.args.push(s(format!("%{}%", t.to_lowercase())));
                parts.push(format!("{hay} LIKE ?"));
            }
            return Ok(format!(
                "({})",
                parts.join(if op == "has any" { " OR " } else { " AND " })
            ));
        }
        let sub = "SELECT s.media_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts MATCH ? UNION SELECT CAST(media_id AS INTEGER) FROM extra_fts WHERE extra_fts MATCH ?";
        let near = |args: &mut Vec<Py>, t: &str, p: bool| -> String {
            let ids = if p {
                None
            } else {
                self.near.get(&t.to_lowercase())
            };
            match ids {
                Some(ids) if !ids.is_empty() => {
                    let v = Py::List(ids.iter().map(|&i| crate::py::int(i)).collect());
                    // INFALLIBLE: a list of ints dumps
                    args.push(s(pycompat::json_dumps(&v, true).unwrap_or_default()));
                    " OR m.id IN (SELECT value FROM json_each(?))".into()
                }
                _ => String::new(),
            }
        };
        if op == "has any" {
            let q = ts
                .iter()
                .map(|(t, p)| fts_term(t, *p, None))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut args = std::mem::take(&mut self.args);
            args.push(s(q.clone()));
            args.push(s(q));
            let mut out = format!("(m.id IN ({sub})");
            for (t, p) in &ts {
                out += &near(&mut args, t, *p);
            }
            self.args = args;
            return Ok(out + ")");
        }
        let mut args = std::mem::take(&mut self.args);
        let mut parts = Vec::new();
        for (t, p) in &ts {
            let q = fts_term(t, *p, None);
            args.push(s(q.clone()));
            args.push(s(q));
            parts.push(format!("(m.id IN ({sub}){})", near(&mut args, t, *p)));
        }
        self.args = args;
        Ok(format!("({})", parts.join(" AND ")))
    }

    /// has / has any over the full-text index (fast); `has` wants every word somewhere in the
    /// recording.
    fn fts_file(&mut self, f: &Field, op: &str, value: &Py, minimum: &Py) -> R<String> {
        let col = f.fts.filter(|c| !c.is_empty());
        let ts = terms(value)?;
        let sub = "SELECT s.media_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts MATCH ?";
        if minimum.truthy() {
            let n = py_int(minimum).map_err(RuleError::python)?;
            if n > 1 {
                // lines that each have the words
                self.args.push(s(ts
                    .iter()
                    .map(|(t, p)| fts_term(t, *p, col))
                    .collect::<Vec<_>>()
                    .join(if op == "has any" { " OR " } else { " AND " })));
                return Ok(format!(
                    "((SELECT COUNT(*) FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts MATCH ? AND s.media_id = m.id) >= {n})"
                ));
            }
        }
        if op == "has any" {
            self.args.push(s(ts
                .iter()
                .map(|(t, p)| fts_term(t, *p, col))
                .collect::<Vec<_>>()
                .join(" OR ")));
            return Ok(format!("m.id IN ({sub})"));
        }
        let mut parts = Vec::new();
        for (t, p) in &ts {
            self.args.push(s(fts_term(t, *p, col)));
            parts.push(format!("m.id IN ({sub})"));
        }
        Ok(format!("({})", parts.join(" AND ")))
    }

    /// The positive condition on the field's value expression (one line, one recording, one row).
    fn expr(&mut self, f: &Field, op: &str, value: &Py, c: &Py) -> R<String> {
        let x = f.sql.clone();
        let t = f.typ;
        if op == "is empty" || op == "is set" {
            let empty = format!("({x} IS NULL OR CAST({x} AS TEXT) = '')");
            return Ok(if op == "is empty" {
                empty
            } else {
                format!("(NOT {empty})")
            });
        }
        if t == "bool" {
            return Ok(format!(
                "(COALESCE({x}, 0) {} 0)",
                if op == "is true" { "!=" } else { "=" }
            ));
        }
        if t == "date" {
            if op == "within" || op == "not within" {
                let a = age(value)?;
                self.args.push(Py::Float(self.now - a));
                return Ok(format!(
                    "({x} {} ?)",
                    if op == "within" { ">=" } else { "<" }
                ));
            }
            if op == "between" {
                let (lo, hi) = pair(value)?;
                let a = span(&lo)?.0;
                let b = span(&hi)?.1;
                self.args.push(Py::Float(a));
                self.args.push(Py::Float(b));
                return Ok(format!("({x} >= ? AND {x} < ?)"));
            }
            let (start, end) = span(value)?;
            if op == "on" {
                self.args.push(Py::Float(start));
                self.args.push(Py::Float(end));
                return Ok(format!("({x} >= ? AND {x} < ?)"));
            }
            self.args
                .push(Py::Float(if op == "after" || op == "before" {
                    start
                } else {
                    end
                }));
            return Ok(format!(
                "({x} {} ?)",
                if op == "after" { ">=" } else { "<" }
            ));
        }
        let numeric = matches!(op, "=" | "!=" | ">" | ">=" | "<" | "<=" | "between");
        // a field of your own that holds dates, kept as year-month-day: due < 2027-06-01
        let day = |v: &Py| {
            pycompat::re!(r"\d{4}-\d{2}(-\d{2})?")
                .fullmatch(&v.to_str())
                .is_some()
        };
        if t == "json" && numeric {
            let dated = format!("CAST({x} AS TEXT) GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]*'");
            if op == "between" {
                if let Ok((lo, hi)) = pair(value)
                    && day(&lo)
                    && day(&hi)
                {
                    self.args.push(s(lo.to_str()));
                    self.args.push(s(hi.to_str()));
                    return Ok(format!("({dated} AND CAST({x} AS TEXT) BETWEEN ? AND ?)"));
                }
            } else if day(value) {
                self.args.push(s(value.to_str()));
                return Ok(format!("({dated} AND CAST({x} AS TEXT) {op} ?)"));
            }
        }
        if matches!(t, "number" | "duration" | "size") || (t == "json" && numeric) {
            let conv = |v: &Py| -> R<f64> {
                match t {
                    "duration" => seconds(v, f.unit),
                    "size" => bytes(v),
                    _ => num(v),
                }
            };
            let wrap = |e: RuleError| -> RuleError {
                if e.kind == "RuleError" || e.kind == "ValueError" {
                    RuleError::new(format!("{}: {}", f.name, e.message))
                } else {
                    e
                }
            };
            if op == "between" {
                let (lo, hi) = pair(value).map_err(wrap)?;
                let a = conv(&lo).map_err(wrap)?;
                let b = conv(&hi).map_err(wrap)?;
                self.args.push(Py::Float(a));
                self.args.push(Py::Float(b));
                return Ok(format!("(CAST({x} AS REAL) BETWEEN ? AND ?)"));
            }
            let v = conv(value).map_err(wrap)?;
            self.args.push(Py::Float(v));
            if (op == "=" || op == "!=") && (t == "duration" || t == "size") {
                // lengths and sizes are never exact: within 1 %
                let tol = v.abs() * 0.01;
                self.args.push(Py::Float(if 1.0 > tol { 1.0 } else { tol }));
                return Ok(format!(
                    "({}abs(CAST({x} AS REAL) - ?) <= ?)",
                    if op == "!=" { "NOT " } else { "" }
                ));
            }
            return Ok(format!("(CAST({x} AS REAL) {op} ?)"));
        }
        // text (and json read as text)
        let x = if t == "json" {
            format!("CAST({x} AS TEXT)")
        } else {
            x
        };
        match op {
            "contains" => {
                self.args.push(s(value.to_str()));
                Ok(format!("(instr(lower({x}), lower(?)) > 0)"))
            }
            "is" | "is not" => {
                self.args.push(s(value.to_str()));
                Ok(format!(
                    "(lower({x}) {} lower(?))",
                    if op == "is" { "=" } else { "!=" }
                ))
            }
            "in" | "not in" => {
                let vals = list_of(value)?;
                let marks = vec!["lower(?)"; vals.len()].join(", ");
                self.args.extend(vals.into_iter().map(s));
                Ok(format!(
                    "(lower({x}) {} ({marks}))",
                    if op == "in" { "IN" } else { "NOT IN" }
                ))
            }
            "starts with" | "ends with" => {
                let v = value.to_str().to_lowercase();
                let n = v.chars().count() as i64;
                if op == "starts with" {
                    self.args.push(crate::py::int(n));
                } else {
                    self.args.push(crate::py::int(-n));
                }
                self.args.push(s(v));
                Ok(format!(
                    "(substr(lower({x}), {}) = ?)",
                    if op == "starts with" { "1, ?" } else { "?" }
                ))
            }
            "matches" => {
                let p = pattern(value)?;
                self.args.push(s(p));
                self.args
                    .push(crate::py::int(if get_or_none(c, "case").truthy() {
                        0
                    } else {
                        1
                    }));
                Ok(format!("(pytts_re(?, {x}, ?) = 1)"))
            }
            "has" | "has any" => {
                let ts = terms(value)?;
                if f.line && f.fts.is_some() && self.fts {
                    // one line, through the index
                    let col = f.fts.filter(|c| !c.is_empty());
                    self.args.push(s(ts
                        .iter()
                        .map(|(w, p)| fts_term(w, *p, col))
                        .collect::<Vec<_>>()
                        .join(if op == "has any" { " OR " } else { " AND " })));
                    return Ok(
                        "(s.id IN (SELECT rowid FROM segments_fts WHERE segments_fts MATCH ?))"
                            .into(),
                    );
                }
                let mut parts = Vec::new();
                for (w, phrase) in &ts {
                    // whole words (prefix), as the index would
                    self.args.push(s(format!(
                        r"(?<!\w){}{}",
                        re::escape(w),
                        if *phrase { "" } else { r"\w*" }
                    )));
                    self.args.push(crate::py::int(1));
                    parts.push(format!("(pytts_re(?, {x}, ?) = 1)"));
                }
                Ok(format!(
                    "({})",
                    parts.join(if op == "has any" { " OR " } else { " AND " })
                ))
            }
            _ => Err(RuleError::new(format!(
                "{} can't use {}",
                f.name,
                str_repr(op)
            ))),
        }
    }
}

fn lines(cond: &str, minimum: &Py, where_: &str) -> R<String> {
    let given = if minimum.truthy() {
        minimum.clone()
    } else {
        crate::py::int(1)
    };
    let n = py_int(&given).map_err(|_| {
        RuleError::at_part(
            format!("'at least' takes a number, not {}", minimum.repr()),
            where_,
        )
    })?;
    if n > 1 {
        return Ok(format!("((SELECT COUNT(*) {LINE_FROM} AND {cond}) >= {n})"));
    }
    Ok(format!("EXISTS (SELECT 1 {LINE_FROM} AND {cond})"))
}

/// The rule as SQL. near: for words anywhere, the recordings Sonic found them in spelled another
/// way (they count as having the word).
pub fn compile_rule(
    node: &Py,
    fts: bool,
    now_: Option<f64>,
    near: Option<&HashMap<String, Vec<i64>>>,
) -> R<Compiled> {
    Compiler::new(fts, now_, near).compile(node)
}

/// The rule, if it compiles (else RuleError saying where); a text rule is parsed first.
pub fn check(node: &Py) -> R<Py> {
    let node = match node {
        Py::None => return Ok(Py::None),
        Py::Str(t) => parse(t)?,
        other => other.clone(),
    };
    compile_rule(&node, true, None, None)?;
    Ok(node)
}

/// A condition on one line that's true for the lines that made a recording match (the positive
/// conditions on what was said, any of them): to show why it's in.
pub fn line_hint(node: &Py, fts: bool) -> R<Option<Compiled>> {
    let mut conds: Vec<Py> = Vec::new();
    fn walk(n: &Py, negated: bool, conds: &mut Vec<Py>) {
        let Py::Dict(_) = n else {
            return;
        };
        for key in ["all", "any"] {
            if let Some(Py::List(kids)) = get(n, key) {
                for k in kids {
                    walk(k, negated, conds);
                }
            }
        }
        if let Some(inner) = get(n, "not") {
            walk(inner, !negated, conds);
        }
        if let Some(l) = get(n, "line")
            && !negated
        {
            conds.push(dict([("line", l.clone())]));
        }
        if has(n, "field") && !negated {
            let Ok(f) = get_field(get_or_none(n, "field")) else {
                return;
            };
            let Ok(op) = op_of(get(n, "op").unwrap_or(&s("")), &f) else {
                return;
            };
            if f.line && negative(&op).is_none() && op != "is empty" && op != "not has any" {
                conds.push(n.clone());
            } else if f.fts == Some("*") && (op == "has" || op == "has any") {
                conds.push(dict([
                    ("field", s("said")),
                    ("op", s("has any")),
                    ("value", get_or_none(n, "value").clone()),
                ]));
            }
        }
    }
    walk(node, false, &mut conds);
    if conds.is_empty() {
        return Ok(None);
    }
    let mut comp = Compiler::new(fts, None, None);
    let mut parts = Vec::new();
    for c in &conds {
        parts.push(match get(c, "line") {
            Some(l) => comp.node(l, "line", "")?,
            None => comp.cond(c, "line")?,
        });
    }
    Ok(Some(Compiled {
        sql: format!("({})", parts.join(" OR ")),
        args: comp.args,
        collections: Vec::new(),
    }))
}

// --------------------------------------------------------------------------- text form

pub const KEYWORDS: [&str; 28] = [
    "and", "or", "not", "line", "in", "contains", "has", "any", "is", "empty", "set", "true",
    "false", "starts", "ends", "with", "matches", "before", "after", "since", "until", "on",
    "within", "between", "at", "least", "lines", "times",
];

fn keyword(w: &str) -> bool {
    KEYWORDS.contains(&w)
}

enum Value {
    Text(String),
    Pattern(String, String),
}

struct Parser {
    s: String,
    c: Vec<char>,
    /// Byte offset of each character, and of the end.
    off: Vec<usize>,
    i: usize,
}

impl Parser {
    fn new(text: &str) -> Parser {
        let c: Vec<char> = text.chars().collect();
        let mut off: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
        off.push(text.len());
        Parser {
            s: text.to_string(),
            c,
            off,
            i: 0,
        }
    }

    fn char_at(&self, byte: usize) -> usize {
        self.off.partition_point(|&b| b < byte)
    }

    /// `pattern.match(s, i)`: the end of a match starting here.
    fn matched(&self, rx: &re::Re) -> Option<(usize, String)> {
        let m = rx.search_from(&self.s, self.off[self.i])?;
        if m.start != self.off[self.i] {
            return None;
        }
        Some((self.char_at(m.end), m.as_str().to_string()))
    }

    fn ws(&mut self) {
        while self.i < self.c.len() && pycompat::is_space(self.c[self.i]) {
            self.i += 1;
        }
    }

    fn eof(&mut self) -> bool {
        self.ws();
        self.i >= self.c.len()
    }

    fn rest(&self, n: usize) -> String {
        self.c[self.i..(self.i + n).min(self.c.len())]
            .iter()
            .collect()
    }

    fn err(&self, msg: &str) -> RuleError {
        let message = if self.i < self.c.len() {
            format!("{msg} (at {}: {})", self.i + 1, str_repr(&self.rest(24)))
        } else {
            format!("{msg} (at the end)")
        };
        RuleError {
            at: Some(self.i),
            ..RuleError::new(message)
        }
    }

    fn starts(&self, text: &str) -> bool {
        let t: Vec<char> = text.chars().collect();
        self.c[self.i..].starts_with(&t)
    }

    fn peek_word(&mut self) -> String {
        self.ws();
        self.matched(pycompat::re!(r"[A-Za-z_][\w.\-']*"))
            .map(|(_, w)| w)
            .unwrap_or_default()
    }

    fn kw(&mut self, words: &[&str]) -> bool {
        let save = self.i;
        for w in words {
            self.ws();
            match self.matched(pycompat::re!(r"[A-Za-z']+")) {
                Some((end, found)) if found.to_lowercase() == *w => self.i = end,
                _ => {
                    self.i = save;
                    return false;
                }
            }
        }
        true
    }

    fn sym(&mut self, ch: &str) -> bool {
        self.ws();
        if self.starts(ch) {
            self.i += ch.chars().count();
            return true;
        }
        false
    }

    fn expect(&mut self, ch: &str) -> R<()> {
        if !self.sym(ch) {
            return Err(self.err(&format!("expected {}", str_repr(ch))));
        }
        Ok(())
    }

    fn rule(&mut self) -> R<Py> {
        let node = self.any_()?;
        if !self.eof() {
            return Err(self.err("expected 'and', 'or' or the end"));
        }
        Ok(node)
    }

    fn any_(&mut self) -> R<Py> {
        let mut kids = vec![self.all_()?];
        while self.kw(&["or"]) {
            kids.push(self.all_()?);
        }
        Ok(if kids.len() == 1 {
            kids.remove(0)
        } else {
            dict([("any", list(kids))])
        })
    }

    fn all_(&mut self) -> R<Py> {
        let mut kids = vec![self.unary()?];
        while self.kw(&["and"]) {
            kids.push(self.unary()?);
        }
        Ok(if kids.len() == 1 {
            kids.remove(0)
        } else {
            dict([("all", list(kids))])
        })
    }

    fn unary(&mut self) -> R<Py> {
        if self.kw(&["not"]) {
            return Ok(dict([("not", self.unary()?)]));
        }
        if self.sym("(") {
            let node = self.any_()?;
            self.expect(")")?;
            return Ok(node);
        }
        let save = self.i;
        if self.kw(&["line"]) && self.sym("(") {
            let mut node = dict([("line", self.any_()?)]);
            self.expect(")")?;
            if let Some(n) = self.at_least()? {
                crate::py::set(&mut node, "min", crate::py::int(n));
            }
            return Ok(node);
        }
        self.i = save;
        self.condition()
    }

    fn at_least(&mut self) -> R<Option<i64>> {
        if self.kw(&["at", "least"]) {
            self.ws();
            let Some((end, digits)) = self.matched(pycompat::re!(r"\d+")) else {
                return Err(self.err("'at least' needs a number"));
            };
            self.i = end;
            let _ = self.kw(&["lines"])
                || self.kw(&["times"])
                || self.kw(&["line"])
                || self.kw(&["time"]);
            let n = py_int(&s(digits)).map_err(RuleError::python)?;
            return Ok(Some(n));
        }
        Ok(None)
    }

    fn condition(&mut self) -> R<Py> {
        self.ws();
        let start = self.i;
        let name = self.peek_word();
        let low = name.to_lowercase();
        if name.is_empty() || (keyword(&low) && low != "in") {
            return Err(self.err("expected a field (transcript, speaker, duration, date, ...)"));
        }
        self.i += name.chars().count();
        let f = get_field(&s(name.clone())).map_err(|e| RuleError {
            at: Some(start),
            ..RuleError::new(e.message)
        })?;
        let shown = if is_field(&f.name) {
            f.name.clone()
        } else {
            name.clone()
        };
        let ended = self.eof() || self.starts(")") || {
            let w = self.peek_word().to_lowercase();
            w == "and" || w == "or"
        };
        if ended {
            if f.typ == "bool" {
                return Ok(dict([("field", s(shown)), ("op", s("is true"))]));
            }
            return Err(self.err(&format!(
                "what about {name}? (e.g. {name} contains ..., {name} ~ /.../)"
            )));
        }
        let op = self.operator()?;
        let mut node = dict([("field", s(shown)), ("op", s(op.clone()))]);
        if !no_value(&op) {
            if op == "between" {
                let lo = self.value(false)?;
                if !(self.kw(&["and"]) || self.sym(",")) {
                    return Err(self.err("between ... and ..."));
                }
                let hi = self.value(false)?;
                crate::py::set(&mut node, "value", list(vec![text_of(lo), text_of(hi)]));
            } else if op == "in" || op == "not in" {
                let items = self.list_()?;
                crate::py::set(&mut node, "value", crate::py::strs(&items));
            } else if WORDS_OPS.contains(&op.as_str()) {
                let w = self.words()?;
                crate::py::set(&mut node, "value", s(w));
            } else {
                let regex = op == "matches" || op == "not matches";
                match self.value(regex)? {
                    Value::Pattern(p, flags) => {
                        crate::py::set(&mut node, "value", s(p));
                        if flags.contains('c') {
                            crate::py::set(&mut node, "case", Py::Bool(true));
                        }
                    }
                    Value::Text(t) => crate::py::set(&mut node, "value", s(t)),
                }
            }
        }
        if let Some(n) = self.at_least()? {
            crate::py::set(&mut node, "min", crate::py::int(n));
        }
        let word = self.peek_word();
        let wl = word.to_lowercase();
        if !word.is_empty() && wl != "and" && wl != "or" && !self.eof() {
            return Err(self.err("put a value of several words in quotes"));
        }
        Ok(node)
    }

    /// The words after has / has any: up to and / or / ) / 'at least' / the end; "quoted" = a phrase.
    fn words(&mut self) -> R<String> {
        let mut out: Vec<String> = Vec::new();
        loop {
            self.ws();
            if self.i >= self.c.len() || self.c[self.i] == ')' {
                break;
            }
            let w = self.peek_word().to_lowercase();
            if w == "and"
                || w == "or"
                || (w == "at"
                    && self
                        .matched(pycompat::re!(r"at\s+least\b", re::IGNORECASE))
                        .is_some())
            {
                break;
            }
            if self.c[self.i] == '"' || self.c[self.i] == '\'' {
                let v = text_of(self.value(false)?);
                out.push(format!("\"{}\"", v.to_str()));
            } else {
                let Some((end, w)) = self.matched(pycompat::re!(r"[^\s()]+")) else {
                    break;
                };
                self.i = end;
                out.push(w);
            }
        }
        if out.is_empty() {
            return Err(self.err("which words?"));
        }
        Ok(out.join(" "))
    }

    fn operator(&mut self) -> R<String> {
        self.ws();
        for (sym_, op) in [
            ("!~", "not matches"),
            ("=~", "matches"),
            ("~", "matches"),
            (">=", ">="),
            ("<=", "<="),
            ("!=", "!="),
            ("==", "is"),
            ("=", "is"),
            (">", ">"),
            ("<", "<"),
        ] {
            if self.starts(sym_) {
                self.i += sym_.chars().count();
                return Ok(op.into());
            }
        }
        let neg = self.kw(&["not"]) || self.kw(&["doesn't"]) || self.kw(&["does", "not"]);
        let phrases: [(&[&str], &str); 18] = [
            (&["contains"], "contains"),
            (&["contain"], "contains"),
            (&["matches"], "matches"),
            (&["match"], "matches"),
            (&["has", "any"], "has any"),
            (&["has"], "has"),
            (&["have", "any"], "has any"),
            (&["have"], "has"),
            (&["starts", "with"], "starts with"),
            (&["ends", "with"], "ends with"),
            (&["in"], "in"),
            (&["before"], "before"),
            (&["after"], "after"),
            (&["since"], "after"),
            (&["until"], "until"),
            (&["on"], "on"),
            (&["within"], "within"),
            (&["between"], "between"),
        ];
        if !neg && self.kw(&["is"]) {
            if self.kw(&["not"]) {
                for (w, op) in [
                    ("empty", "is set"),
                    ("set", "is empty"),
                    ("true", "is false"),
                    ("false", "is true"),
                ] {
                    if self.kw(&[w]) {
                        return Ok(op.into());
                    }
                }
                return Ok("is not".into());
            }
            for w in ["empty", "set", "true", "false"] {
                if self.kw(&[w]) {
                    return Ok(format!("is {w}"));
                }
            }
            return Ok("is".into());
        }
        for (words, op) in phrases.iter() {
            if self.kw(words) {
                if !neg {
                    return Ok((*op).into());
                }
                let neg_op = match *op {
                    "contains" => Some("not contains"),
                    "matches" => Some("not matches"),
                    "has" => Some("not has"),
                    "has any" => Some("not has any"),
                    "in" => Some("not in"),
                    "within" => Some("not within"),
                    _ => None,
                };
                let Some(n) = neg_op else {
                    return Err(self.err(&format!(
                        "'not {op}' isn't available: put not before the condition"
                    )));
                };
                return Ok(n.into());
            }
        }
        Err(self.err("expected an operator (contains, ~, has, is, =, >, <, in, before, after, within, between, ...)"))
    }

    fn value(&mut self, regex: bool) -> R<Value> {
        self.ws();
        let i = self.i;
        if i >= self.c.len() {
            return Err(self.err("expected a value"));
        }
        let c = &self.c;
        if regex && c[i] == '/' {
            let mut j = i + 1;
            let mut buf = String::new();
            while j < c.len() && c[j] != '/' {
                if c[j] == '\\' && j + 1 < c.len() && c[j + 1] == '/' {
                    buf.push('/');
                    j += 2;
                    continue;
                }
                buf.push(c[j]);
                j += 1;
            }
            if j >= c.len() {
                return Err(self.err("a /pattern/ needs its closing /"));
            }
            let mut k = j + 1;
            while k < c.len() && c[k].is_ascii_lowercase() {
                k += 1;
            }
            let flags: String = c[j + 1..k].iter().collect();
            self.i = k;
            return Ok(Value::Pattern(buf, flags));
        }
        if c[i] == '"' || c[i] == '\'' {
            let q = c[i];
            let mut j = i + 1;
            let mut buf = String::new();
            while j < c.len() && c[j] != q {
                if c[j] == '\\' && j + 1 < c.len() {
                    buf.push(c[j + 1]);
                    j += 2;
                    continue;
                }
                buf.push(c[j]);
                j += 1;
            }
            if j >= c.len() {
                return Err(self.err("missing closing quote"));
            }
            self.i = j + 1;
            return Ok(Value::Text(buf));
        }
        let Some((end, v)) = self.matched(pycompat::re!(r"[^\s()\[\],]+")) else {
            return Err(self.err("expected a value"));
        };
        self.i = end;
        Ok(Value::Text(v))
    }

    fn list_(&mut self) -> R<Vec<String>> {
        if self.sym("[") || self.sym("(") {
            let close = if self.c[self.i - 1] == '[' { "]" } else { ")" };
            let mut out = Vec::new();
            loop {
                out.push(text_of(self.value(false)?).to_str());
                if self.sym(close) {
                    return Ok(out);
                }
                self.expect(",")?;
            }
        }
        let mut out = vec![text_of(self.value(false)?).to_str()];
        while self.sym(",") {
            out.push(text_of(self.value(false)?).to_str());
        }
        Ok(out)
    }
}

/// `str(value)` of a parsed value (a pattern as Python's tuple repr).
fn text_of(v: Value) -> Py {
    match v {
        Value::Text(t) => s(t),
        Value::Pattern(p, f) => Py::Tuple(vec![s(p), s(f)]),
    }
}

/// Text -> rule (None for empty text). RuleError with the position.
pub fn parse(text: &str) -> R<Py> {
    if pycompat::strip(text).is_empty() {
        return Ok(Py::None);
    }
    Parser::new(text).rule()
}

fn quote(v: &Py) -> String {
    let t = v.to_str();
    if !t.is_empty()
        && pycompat::re!(r#"[^\s()\[\],"'/=<>!~]+"#)
            .fullmatch(&t)
            .is_some()
        && !keyword(&t.to_lowercase())
    {
        return t;
    }
    format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Rule -> text that parse() reads back.
pub fn to_text(node: &Py) -> R<String> {
    if !node.truthy() {
        return Ok(String::new());
    }
    fn go(n: &Py, parent: &str) -> R<String> {
        if has(n, "all") || has(n, "any") {
            let key = if has(n, "all") { "all" } else { "any" };
            let kids = get_or_none(n, key);
            let items: Vec<Py> = match kids {
                Py::List(v) | Py::Tuple(v) => v.clone(),
                _ => Vec::new(),
            };
            if !kids.truthy() {
                return Ok(if key == "any" {
                    "(not line(transcript is set and transcript is empty))".into()
                } else {
                    "duration is set or duration is empty".into()
                });
            }
            if items.len() == 1 {
                return go(&items[0], parent);
            }
            let mut parts = Vec::new();
            for k in &items {
                parts.push(go(k, key)?);
            }
            let out = parts.join(if key == "all" { " and " } else { " or " });
            return Ok(if parent == "not" || (parent == "all" && key == "any") {
                format!("({out})")
            } else {
                out
            });
        }
        if let Some(inner) = get(n, "not") {
            return Ok(format!("not {}", go(inner, "not")?));
        }
        let min = |n: &Py| -> R<Option<i64>> {
            let m = get_or_none(n, "min");
            if !m.truthy() {
                return Ok(None);
            }
            let k = py_int(m).map_err(RuleError::python)?;
            Ok((k > 1).then_some(k))
        };
        if let Some(l) = get(n, "line") {
            let mut out = format!("line({})", go(l, "line")?);
            if let Some(k) = min(n)? {
                out += &format!(" at least {k} lines");
            }
            return Ok(out);
        }
        let f = get(n, "field").cloned().unwrap_or(s(""));
        let raw_op = get(n, "op").cloned().unwrap_or(s(""));
        let v = get_or_none(n, "value");
        let (fld, op) = match get_field(&f).and_then(|fld| op_of(&raw_op, &fld).map(|o| (fld, o))) {
            Ok((fld, o)) => (Some(fld), o),
            Err(_) => (None, raw_op.to_str()),
        };
        let fs = f.to_str();
        if let Some(fld) = &fld
            && fld.typ == "bool"
        {
            return Ok(if op == "is true" {
                fs
            } else {
                format!("not {fs}")
            });
        }
        let mut text = if no_value(&op) {
            format!("{fs} {op}")
        } else if op == "matches" || op == "not matches" {
            let sym_ = if op == "matches" { "~" } else { "!~" };
            format!(
                "{fs} {sym_} /{}/{}",
                v.to_str().replace('/', "\\/"),
                if get_or_none(n, "case").truthy() {
                    "c"
                } else {
                    ""
                }
            )
        } else if op == "between" {
            let (lo, hi) = pair(v)?;
            format!("{fs} between {} and {}", quote(&lo), quote(&hi))
        } else if op == "in" || op == "not in" {
            let items: Vec<String> = list_of(v)?.into_iter().map(|x| quote(&s(x))).collect();
            format!("{fs} {op} [{}]", items.join(", "))
        } else if WORDS_OPS.contains(&op.as_str()) {
            let words: Vec<String> = terms(v)?
                .into_iter()
                .map(|(t, phrase)| {
                    if phrase || keyword(&t.to_lowercase()) {
                        format!("\"{t}\"")
                    } else {
                        t
                    }
                })
                .collect();
            format!("{fs} {op} {}", words.join(" "))
        } else {
            format!("{fs} {op} {}", quote(v))
        };
        if let Some(k) = min(n)? {
            text += &format!(" at least {k} lines");
        }
        Ok(text)
    }
    go(node, "")
}

/// Flatten nested all/all and any/any, drop one-item groups (for comparing rules).
pub fn normalize(node: &Py) -> Py {
    if !node.truthy() {
        return Py::None;
    }
    if has(node, "all") || has(node, "any") {
        let key = if has(node, "all") { "all" } else { "any" };
        let mut kids: Vec<Py> = Vec::new();
        if let Py::List(items) = get_or_none(node, key) {
            for k in items {
                let k = normalize(k);
                if let Py::None = k {
                    continue;
                }
                match get(&k, key) {
                    Some(Py::List(inner)) => kids.extend(inner.iter().cloned()),
                    _ => kids.push(k),
                }
            }
        }
        return if kids.len() == 1 {
            kids.remove(0)
        } else {
            dict([(key, list(kids))])
        };
    }
    if let Some(inner) = get(node, "not") {
        return dict([("not", normalize(inner))]);
    }
    if let Some(l) = get(node, "line") {
        let mut out = dict([("line", normalize(l))]);
        let m = get_or_none(node, "min");
        if m.truthy()
            && let Ok(k) = py_int(m)
            && k > 1
        {
            crate::py::set(&mut out, "min", crate::py::int(k));
        }
        return out;
    }
    let mut out = Dict::new();
    for k in ["field", "op", "value", "case", "min"] {
        if let Some(v) = get(node, k)
            && *v != Py::None
            && *v != Py::Bool(false)
        {
            out.insert(s(k), v.clone());
        }
    }
    if let Some(m) = out.get_str("min")
        && (*m == crate::py::int(1) || *m == s("1"))
    {
        out.remove_str("min");
    }
    Py::Dict(out)
}

fn value_kind(f: &Field, op: &str) -> Py {
    if no_value(op) {
        return Py::None;
    }
    s(match op {
        "in" | "not in" => "list".to_string(),
        "matches" | "not matches" => "pattern".into(),
        "between" => format!("{}-range", f.typ),
        "within" | "not within" => "age".into(),
        _ if f.typ == "words" => "text".into(),
        _ => f.typ.into(),
    })
}

/// Fields and their operators, for a rule builder.
pub fn describe_fields(values: Option<&HashMap<String, Vec<String>>>) -> Py {
    list(
        FIELDS
            .iter()
            .map(|f| {
                dict([
                    ("name", s(f.name.clone())),
                    ("label", s(f.label.clone())),
                    ("type", s(f.typ)),
                    ("group", s(f.group)),
                    ("help", s(f.help)),
                    ("line", Py::Bool(f.line)),
                    ("unit", s(f.unit)),
                    (
                        "ops",
                        list(
                            ops_by_type(f.typ)
                                .into_iter()
                                .map(|o| {
                                    dict([
                                        ("op", s(o)),
                                        ("label", s(op_label(o))),
                                        ("value", value_kind(f, o)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    (
                        "values",
                        crate::py::strs(
                            values
                                .and_then(|v| v.get(&f.name))
                                .map(Vec::as_slice)
                                .unwrap_or(&[]),
                        ),
                    ),
                ])
            })
            .collect(),
    )
}

/// The values each field has in the catalogue (for pickers), at most 80 each.
pub fn known_values(store: &Store) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for f in FIELDS.iter() {
        if f.values.is_empty() {
            continue;
        }
        let vals = store
            .with(|db| db.all(&f.values, &[]))
            .map(|rows| {
                rows.iter()
                    .filter(|r| !matches!(&r.values[0], Py::None) && r.values[0] != s(""))
                    .map(|r| r.values[0].to_str())
                    .take(80)
                    .collect()
            })
            .unwrap_or_default();
        out.insert(f.name.clone(), vals);
    }
    out
}

pub fn dumps(node: &Py) -> Option<String> {
    match node {
        Py::None => None,
        n => pycompat::json_dumps(n, false).ok(),
    }
}

pub fn loads(text: Option<&str>) -> Py {
    match text {
        Some(t) if !t.is_empty() => pycompat::json_loads(t).unwrap_or(Py::None),
        _ => Py::None,
    }
}

/// `VIEW_BUCKETS` of catalog.py: (label, at least, at most).
pub const VIEW_BUCKETS: [(&str, i64, Option<i64>); 5] = [
    ("not viewed yet", 0, Some(0)),
    ("viewed once", 1, Some(1)),
    ("2-5 views", 2, Some(5)),
    ("6-20 views", 6, Some(20)),
    ("more than 20 views", 21, None),
];

/// What `from_search` takes.
#[derive(Default)]
pub struct SearchAsk<'a> {
    pub q: &'a str,
    /// The facets picked: (name, values), in order.
    pub filters: Vec<(String, Vec<Py>)>,
    pub date_from: &'a str,
    pub date_to: &'a str,
    pub min_minutes: Option<f64>,
    pub max_minutes: Option<f64>,
}

fn cond3(field: &str, op: &str, value: Py) -> Py {
    dict([("field", s(field)), ("op", s(op)), ("value", value)])
}

fn one_or(key: &str, mut items: Vec<Py>) -> Py {
    if items.len() == 1 {
        items.remove(0)
    } else {
        dict([(key, list(items))])
    }
}

/// A search's rule as a collection keeps it: words near each other are all of the words (the rule builder has no
/// "near").
fn kept_rule(node: &Py, skipped: &mut Vec<String>) -> Py {
    let Py::Dict(d) = node else {
        return node.clone();
    };
    if *get_or_none(node, "field") == s("around") {
        let what = "words near each other (kept as all of the words)".to_string();
        if !skipped.contains(&what) {
            skipped.push(what);
        }
        return cond3("search", "has", get_or_none(node, "value").clone());
    }
    let mut out = Py::Dict(d.clone());
    for k in ["all", "any"] {
        if let Some(Py::List(items)) = get(node, k) {
            let kids = items.iter().map(|x| kept_rule(x, skipped)).collect();
            crate::py::set(&mut out, k, list(kids));
        }
    }
    if let Some(inner) = get(node, "not") {
        let inner = kept_rule(inner, skipped);
        crate::py::set(&mut out, "not", inner);
    }
    out
}

/// The rule for a search (words, facets, ranges); and the parts it can't say (left out).
pub fn from_search(a: &SearchAsk<'_>) -> (Py, Vec<String>) {
    let mut conds: Vec<Py> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    if !pycompat::strip(a.q).is_empty() {
        let (node, _) = parse_search(a.q);
        if node.truthy() {
            conds.push(kept_rule(&for_recordings(&node), &mut skipped));
        }
    }
    for (name, vals) in &a.filters {
        let vals: Vec<Py> = vals
            .iter()
            .filter(|v| !matches!(v, Py::None) && **v != s(""))
            .cloned()
            .collect();
        if vals.is_empty() {
            continue;
        }
        let facet = match name.as_str() {
            "kind" => Some("status"),
            "language" => Some("language"),
            "folder" => Some("folder"),
            "format" => Some("format"),
            _ => None,
        };
        if let Some(field) = facet {
            conds.push(if vals.len() == 1 {
                cond3(field, "is", vals[0].clone())
            } else {
                cond3(field, "in", list(vals.clone()))
            });
        } else if name == "voice" || name == "collection" {
            for v in &vals {
                conds.push(cond3(name, "is", v.clone()));
            }
        } else if name == "year" || name == "month" {
            conds.push(if vals.len() == 1 {
                cond3("date", "on", vals[0].clone())
            } else {
                dict([(
                    "any",
                    list(
                        vals.iter()
                            .map(|v| cond3("date", "on", v.clone()))
                            .collect(),
                    ),
                )])
            });
        } else if name == "length" {
            let mut alts = Vec::new();
            for v in &vals {
                let (lo, hi) = match v.to_str().as_str() {
                    "< 1 min" => (None, Some(1)),
                    "1-5 min" => (Some(1), Some(5)),
                    "5-15 min" => (Some(5), Some(15)),
                    "15-60 min" => (Some(15), Some(60)),
                    "> 1 h" => (Some(60), None),
                    _ => (None, None),
                };
                let mut part = Vec::new();
                if let Some(lo) = lo {
                    part.push(cond3("duration", ">=", s(format!("{lo}m"))));
                }
                if let Some(hi) = hi {
                    part.push(cond3("duration", "<", s(format!("{hi}m"))));
                }
                if !part.is_empty() {
                    alts.push(one_or("all", part));
                }
            }
            if !alts.is_empty() {
                conds.push(one_or("any", alts));
            }
        } else if name == "views" {
            let mut alts = Vec::new();
            for v in &vals {
                let Some((_, lo, hi)) = VIEW_BUCKETS.iter().find(|(b, _, _)| s(*b) == *v) else {
                    continue;
                };
                let mut part = vec![cond3("views", ">=", crate::py::int(*lo))];
                if let Some(hi) = hi {
                    part.push(cond3("views", "<=", crate::py::int(*hi)));
                }
                alts.push(one_or("all", part));
            }
            if !alts.is_empty() {
                conds.push(one_or("any", alts));
            }
        } else if name == "media" {
            if let Some(v) = vals.first() {
                conds.push(dict([
                    ("field", s("video")),
                    (
                        "op",
                        s(if *v == s("video") {
                            "is true"
                        } else {
                            "is false"
                        }),
                    ),
                ]));
            }
        } else if name == "edited" {
            conds.push(dict([("field", s("edited")), ("op", s("is true"))]));
        } else if name == "ai" {
            conds.push(dict([("field", s("ai_notes")), ("op", s("is set"))]));
        } else {
            skipped.push(name.clone());
        }
    }
    if !a.date_from.is_empty() {
        conds.push(cond3("date", "after", s(a.date_from)));
    }
    if !a.date_to.is_empty() {
        conds.push(cond3("date", "until", s(a.date_to)));
    }
    if let Some(m) = a.min_minutes {
        conds.push(cond3(
            "duration",
            ">=",
            s(format!("{}m", pycompat::format_g(m))),
        ));
    }
    if let Some(m) = a.max_minutes {
        conds.push(cond3(
            "duration",
            "<=",
            s(format!("{}m", pycompat::format_g(m))),
        ));
    }
    if conds.is_empty() {
        return (Py::None, skipped);
    }
    (one_or("all", conds), skipped)
}

// --------------------------------------------------------------------------- the search box

pub const SEARCH_HELP: &str = "words: all of them, anywhere about a recording (prefix-matched; \"a phrase\"), or a file name or path as typed. AND, OR, NOT (or & | ! and -word), ( ) to group. Fields: speaker:Ali said:budget title: notes: folder: name: path: lang: status: (completed, \"in progress\", failed) in:<collection> year:2024 after:2024-03 before: duration>10m size<50MB words>500 speakers>=3 views>5 viewed>2026-01 is:edited is:partial has:notes, and your own fields (venue:Lahore, budget>1000). Google's ways work too: intitle: intext: inurl: filetype:, allintitle:, a AROUND(3) b, \"a * b\", 2019..2023, duration:5m..10m.";

/// What only the search box asks (ADR-141): the kind of file (`type:`), a web page's or an email address's site
/// (`site:`), your tags (`tag:`), and an email's `from:`, `to:` and `subject:`. The search over every kind of file
/// answers them all; a search of recordings alone reads them with [`for_recordings`].
pub const TYPE: &str = "file_type";
pub const SITE: &str = "site";
pub const TAG: &str = "your_tag";
pub const SENDER: &str = "sender";
pub const RECIPIENT: &str = "recipient";
pub const SUBJECT: &str = "subject";
/// Someone heard, seen, tagged or noted in a file, whichever way.
pub const PERSON: &str = "person";

/// The kinds of file `type:` names: recording, video, picture, document, page (a web page) or email.
pub fn file_type(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_lowercase().as_str() {
        "recording" | "recordings" | "audio" | "sound" | "sounds" => "recording",
        "video" | "videos" => "video",
        "picture" | "pictures" | "image" | "images" | "photo" | "photos" => "picture",
        "document" | "documents" | "doc" | "docs" | "file" | "files" => "document",
        "page" | "pages" | "webpage" | "web" | "link" => "page",
        "email" | "emails" | "mail" => "email",
        _ => return None,
    })
}

/// A rule from the search box as recordings can answer it: `type:` is whether it has a picture, `tag:` its tags, and
/// what no recording has (a sender, a site) holds for none.
pub fn for_recordings(node: &Py) -> Py {
    let Py::Dict(d) = node else {
        return node.clone();
    };
    let mut out = Py::Dict(d.clone());
    for k in ["all", "any"] {
        if let Some(Py::List(items)) = get(node, k) {
            crate::py::set(
                &mut out,
                k,
                list(items.iter().map(for_recordings).collect()),
            );
        }
    }
    if let Some(inner) = get(node, "not") {
        crate::py::set(&mut out, "not", for_recordings(inner));
    }
    let value = get_or_none(node, "value");
    let none = || dict([("any", list(Vec::new()))]);
    match get_or_none(node, "field") {
        Py::Str(f) if f == TYPE => match file_type(&value.to_str()) {
            Some("recording") => dict([("field", s("video")), ("op", s("is false"))]),
            Some("video") => dict([("field", s("video")), ("op", s("is true"))]),
            _ => none(),
        },
        Py::Str(f) if f == TAG => cond3("tags", "contains", value.clone()),
        Py::Str(f) if f == PERSON => cond3("voice", "is", value.clone()),
        Py::Str(f) if [SITE, SENDER, RECIPIENT, SUBJECT].contains(&f.as_str()) => none(),
        _ => out,
    }
}

fn search_field(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "speaker" | "voice" | "who" => ("voice", "is"),
        "said" => ("said", "has"),
        "transcript" => ("transcript", "has"),
        "translation" => ("translation", "has"),
        "title" | "intitle" => ("title", "contains"),
        "intext" => ("transcript", "has"),
        "description" => ("description", "contains"),
        "notes" | "note" => ("notes", "contains"),
        "folder" | "dir" => ("folder", "contains"),
        "file" | "name" => ("name", "contains"),
        "path" | "inurl" => ("path", "contains"),
        "language" | "lang" => ("language", "is"),
        "status" => ("status", "is"),
        "collection" | "in" => ("collection", "is"),
        "format" | "ext" | "filetype" => ("format", "is"),
        "ai" | "summary" => ("ai_notes", "contains"),
        "tags" => ("tags", "contains"),
        // (what a recording doesn't have: see `for_recordings`)
        "type" => (TYPE, "is"),
        "site" => (SITE, "is"),
        "tag" => (TAG, "is"),
        "person" => (PERSON, "is"),
        "sender" => (SENDER, "contains"),
        "recipient" => (RECIPIENT, "contains"),
        "subject" => (SUBJECT, "contains"),
        "model" => ("model", "is"),
        "codec" => ("codec", "is"),
        _ => return None,
    })
}

fn date_term(name: &str) -> Option<&'static str> {
    Some(match name {
        "date" | "recorded" => "date",
        "added" => "added",
        "modified" => "modified",
        "transcribed" => "transcribed",
        "viewed" => "viewed",
        _ => return None,
    })
}

fn number_term(name: &str) -> Option<&'static str> {
    Some(match name {
        "duration" | "length" => "duration",
        "size" => "size",
        "lines" => "lines",
        "words" => "words",
        "speakers" => "speakers",
        "urdu" => "urdu_share",
        "views" => "views",
        _ => return None,
    })
}

/// status:completed and the other words the search page shows for a status.
fn status_word(w: &str) -> Option<&'static str> {
    Some(match w {
        "completed" | "complete" | "done" | "transcribed" => "ok",
        "progress" | "in-progress" | "inprogress" | "queued" | "transcribing" | "running" => {
            "in progress"
        }
        "nospeech" | "no-speech" => "no speech",
        "new" | "untranscribed" => "unprocessed",
        "music" => "background",
        _ => return None,
    })
}

fn flag_term(w: &str) -> Option<Py> {
    let (field, op) = match w {
        "edited" => ("edited", "is true"),
        "partial" | "partly" => ("partial", "is true"),
        "translated" | "translation" => ("translated", "is true"),
        "video" => ("video", "is true"),
        "audio" => ("video", "is false"),
        "notes" => ("notes", "is set"),
        "title" => ("title", "is set"),
        "description" => ("description", "is set"),
        "ai" | "summary" => ("ai_notes", "is set"),
        _ => return None,
    };
    Some(dict([("field", s(field)), ("op", s(op))]))
}

fn token_rx() -> &'static re::Re {
    pycompat::re!(r#"\s*(\(|\)|"[^"]*"?|&&|\|\||[!&|]|[^\s()"]+(?:"[^"]*"?)?)"#)
}

fn field_term_rx() -> &'static re::Re {
    pycompat::re!(r"([A-Za-z_][\w.]*)(>=|<=|!=|>|<|=|:)(.+)", re::DOTALL)
}

/// One piece of a search as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    pub text: String,
    /// `name`, `:` (or `>=`...) and the value, when it's a field's term.
    pub field: Option<(String, String, String)>,
}

/// A search as typed, piece by piece: words, phrases, brackets and field terms (`-` stays in front of its piece).
pub fn typed(q: &str) -> Vec<Typed> {
    token_rx()
        .findall(q)
        .into_iter()
        .map(|g| g.into_iter().next().unwrap_or_default())
        .filter(|t| !pycompat::strip(t).is_empty())
        .map(|text| {
            let field = field_term_rx()
                .fullmatch(text.trim_start_matches(['-', '+']))
                .map(|m| {
                    (
                        m.group(1).unwrap_or_default().to_lowercase(),
                        m.group(2).unwrap_or_default().to_string(),
                        m.group(3).unwrap_or_default().trim_matches('"').to_string(),
                    )
                })
                .filter(|f| !matches!(f.0.as_str(), "http" | "https" | "ftp" | "mailto"));
            Typed { text, field }
        })
        .collect()
}

/// Anything but one plain word: operators, groups, fields, exclusions, phrases, several words.
pub fn is_boolean(q: &str) -> bool {
    let q = pycompat::strip(q);
    !q.is_empty()
        && (pycompat::re!(r"[^\W_][\w'.\-]*").fullmatch(q).is_none() || years(q).is_some())
}

/// The search uses the boolean language (not just words).
pub fn has_operators(q: &str) -> bool {
    let q = pycompat::strip(q);
    if pycompat::re!(r#"[()|&!"]|(^|\s)[-+][^\s\d]|\b(AND|OR|NOT)\b"#).is_match(q) {
        return true;
    }
    pycompat::split_words(q)
        .iter()
        .any(|t| field_term_rx().fullmatch(t).is_some())
}

fn kind(t: Option<&str>) -> Option<&'static str> {
    match t.unwrap_or("").to_uppercase().as_str() {
        "AND" | "&" | "&&" => Some("AND"),
        "OR" | "|" | "||" => Some("OR"),
        "NOT" | "!" => Some("NOT"),
        _ => None,
    }
}

/// Around the parts of a token that [`parse_search`] made of words near each other (never typed).
const NEAR_MARK: char = '\u{1}';

/// `2019..2023`: two years, in order.
fn years(t: &str) -> Option<(i64, i64)> {
    let (a, b) = t.split_once("..")?;
    let year = |x: &str| {
        (x.len() == 4 && x.bytes().all(|c| c.is_ascii_digit()))
            .then(|| x.parse::<i64>().ok())
            .flatten()
            .filter(|y| (1800..2200).contains(y))
    };
    let (a, b) = (year(a)?, year(b)?);
    Some((a.min(b), a.max(b)))
}

/// Google's ways of asking for words, made into the search box's own: `allintitle: a b` is `intitle:a intitle:b` (and
/// allintext, allinurl), `a AROUND(3) b` and `"a * b"` are words near each other.
fn googled(toks: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(toks.len());
    let mut all: Option<&'static str> = None;
    let mut i = 0;
    let plain = |t: &str| {
        !matches!(t, "(" | ")") && kind(Some(t)).is_none() && field_term_rx().fullmatch(t).is_none()
    };
    while i < toks.len() {
        let t = &toks[i];
        let low = t.to_lowercase();
        if let Some((head, rest)) = low.split_once(':')
            && let Some(name) = match head {
                "allintitle" => Some("intitle"),
                "allintext" => Some("intext"),
                "allinurl" => Some("inurl"),
                _ => None,
            }
        {
            all = Some(name);
            if !rest.is_empty() {
                out.push(format!("{name}:{}", &t[head.len() + 1..]));
            }
            i += 1;
            continue;
        }
        if t == "AROUND"
            && let [open, n, close, next, ..] = &toks[i + 1..]
            && open == "("
            && close == ")"
            && let Ok(n) = n.parse::<u16>()
            && plain(next)
            && let Some(before) = out.last().filter(|b| plain(b)).cloned()
        {
            out.pop();
            out.push(format!("{NEAR_MARK}{n}{NEAR_MARK}{before} {next}"));
            i += 5;
            continue;
        }
        if let Some(inner) = t.strip_prefix('"')
            && let inner = inner.trim_end_matches('"')
            && inner.split_whitespace().any(|w| w == "*")
        {
            let parts: Vec<String> = inner
                .split(" * ")
                .map(|p| p.replace('*', " "))
                .map(|p| pycompat::split_words(&p).join(" "))
                .filter(|p| !p.is_empty())
                .collect();
            match &parts[..] {
                [] => {}
                [one] => out.push(format!("\"{one}\"")),
                many => out.push(format!(
                    "{NEAR_MARK}{WILD}{NEAR_MARK}{}",
                    many.iter()
                        .map(|p| format!("\"{p}\""))
                        .collect::<Vec<_>>()
                        .join(" ")
                )),
            }
            i += 1;
            continue;
        }
        match all.filter(|_| plain(t)) {
            Some(name) if t.starts_with('-') => out.push(format!("-{name}:{}", &t[1..])),
            Some(name) => out.push(format!("{name}:{t}")),
            None => out.push(t.clone()),
        }
        i += 1;
    }
    out
}

/// How many words `*` in a phrase may stand for.
const WILD: i64 = 5;

struct Search {
    toks: Vec<String>,
    i: usize,
    pos: Vec<String>,
}

impl Search {
    fn peek(&self, k: usize) -> Option<&str> {
        self.toks.get(self.i + k).map(String::as_str)
    }

    fn operand_at(&self, k: usize) -> bool {
        match self.peek(k) {
            Some(t) => t != ")" && !matches!(kind(Some(t)), Some("AND" | "OR")),
            None => false,
        }
    }

    fn or_(&mut self) -> Py {
        let mut items = vec![self.and_()];
        while kind(self.peek(0)) == Some("OR") && self.operand_at(1) {
            self.i += 1;
            items.push(self.and_());
        }
        let items: Vec<Py> = items
            .into_iter()
            .filter(|x| !matches!(x, Py::None))
            .collect();
        if items.is_empty() {
            Py::None
        } else {
            one_or("any", items)
        }
    }

    fn and_(&mut self) -> Py {
        let mut items = Vec::new();
        while let Some(t) = self.peek(0) {
            if t == ")" || (kind(Some(t)) == Some("OR") && self.operand_at(1)) {
                break;
            }
            if kind(Some(t)) == Some("AND") && self.operand_at(1) && !items.is_empty() {
                self.i += 1;
            }
            let x = self.unary(false);
            if !matches!(x, Py::None) {
                items.push(x);
            }
        }
        if items.is_empty() {
            Py::None
        } else {
            one_or("all", items)
        }
    }

    fn unary(&mut self, negated: bool) -> Py {
        let t = self.peek(0).unwrap_or("").to_string();
        if kind(Some(&t)) == Some("NOT") && self.operand_at(1) {
            self.i += 1;
            let inner = self.unary(!negated);
            return if matches!(inner, Py::None) {
                Py::None
            } else {
                dict([("not", inner)])
            };
        }
        let n = t.chars().count();
        if n > 1 && t.starts_with('-') && pycompat::re!(r"-[\d.,:]+").fullmatch(&t).is_none() {
            self.toks[self.i] = t[1..].to_string();
            let inner = self.unary(!negated);
            return if matches!(inner, Py::None) {
                Py::None
            } else {
                dict([("not", inner)])
            };
        }
        if n > 1 && t.starts_with('+') {
            self.toks[self.i] = t[1..].to_string();
            return self.unary(negated);
        }
        if t == "(" {
            self.i += 1;
            let node = self.or_();
            if self.peek(0) == Some(")") {
                self.i += 1;
            }
            return node;
        }
        self.i += 1;
        self.term(&t, negated)
    }

    fn word(&mut self, t: &str, negated: bool) -> Py {
        // words near each other (`a AROUND(3) b`, `"a * b"`), put together by `parse_search`
        if let Some((within, words)) = t
            .strip_prefix(NEAR_MARK)
            .and_then(|x| x.split_once(NEAR_MARK))
        {
            if !negated {
                self.pos.extend(
                    terms(&s(words))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(w, phrase)| if phrase { format!("\"{w}\"") } else { w }),
                );
            }
            return dict([
                ("field", s("around")),
                ("op", s("has")),
                ("value", s(words)),
                ("within", crate::py::int(within.parse().unwrap_or(0))),
            ]);
        }
        // 2019..2023: the years recorded
        if let Some((a, b)) = years(t) {
            return one_or(
                "all",
                vec![
                    cond3("date", "after", s(format!("{a}-01-01"))),
                    cond3("date", "before", s(format!("{}-01-01", b + 1))),
                ],
            );
        }
        let mut w = if t.starts_with('"') {
            t.to_string()
        } else {
            t.trim_matches('*').to_string()
        };
        if w.starts_with('"') && !(w.chars().count() > 1 && w.ends_with('"')) {
            w.push('"');
        }
        if !pycompat::re!(r"\w").is_match(&w) {
            return Py::None; // punctuation: nothing to look for
        }
        if !negated {
            self.pos.push(w.clone());
        }
        cond3("search", "has", s(w))
    }

    fn term(&mut self, t: &str, negated: bool) -> Py {
        let Some(m) = field_term_rx().fullmatch(t) else {
            return self.word(t, negated);
        };
        let g1 = m.group(1).unwrap_or_default().to_string();
        if pycompat::re!(r"https?|ftp|mailto", re::IGNORECASE)
            .fullmatch(&g1)
            .is_some()
        {
            return self.word(t, negated);
        }
        let name = g1.to_lowercase();
        let op = m.group(2).unwrap_or_default().to_string();
        let raw = m.group(3).unwrap_or_default().to_string();
        let val = if raw.chars().count() > 1 && raw.starts_with('"') && raw.ends_with('"') {
            raw[1..raw.len() - 1].to_string()
        } else {
            raw.trim_matches('"').to_string()
        };
        if pycompat::strip(&val).is_empty() {
            return self.word(t, negated);
        }
        if op == "!=" {
            let inner = self.term(
                &format!(
                    "{g1}{}{raw}",
                    if search_field(&name).is_some() {
                        ":"
                    } else {
                        "="
                    }
                ),
                true,
            );
            return if matches!(inner, Py::None) {
                Py::None
            } else {
                dict([("not", inner)])
            };
        }
        if (name == "is" || name == "has")
            && op == ":"
            && let Some(flag) = flag_term(&val.to_lowercase())
        {
            return flag;
        }
        if name == "year" && pycompat::re!(r"\d{4}").fullmatch(&val).is_some() {
            let y = py_int(&s(val.clone())).unwrap_or(0);
            let (lo, hi) = match op.as_str() {
                ":" | "=" => (Some(y), Some(y + 1)),
                ">" => (Some(y + 1), None),
                ">=" => (Some(y), None),
                "<" => (None, Some(y)),
                _ => (None, Some(y + 1)),
            };
            let mut parts = Vec::new();
            if let Some(lo) = lo.filter(|&v| v != 0) {
                parts.push(cond3("date", "after", s(format!("{lo}-01-01"))));
            }
            if let Some(hi) = hi.filter(|&v| v != 0) {
                parts.push(cond3("date", "before", s(format!("{hi}-01-01"))));
            }
            return one_or("all", parts);
        }
        // from:2024-03 is a date; from:ali is who an email came from (and to:)
        if op == ":"
            && (name == "from" || name == "to")
            && fusion_config::filters::parse_when(&s(val.clone()), now()).is_err()
        {
            let field = if name == "from" { SENDER } else { RECIPIENT };
            return cond3(field, "contains", s(val));
        }
        if op == ":"
            && let Some((lo, hi)) = val.split_once("..")
            && !(lo.is_empty() && hi.is_empty())
        {
            // duration:5m..10m, size:1MB..5MB, date:2023-05..2024 (either end may be left open)
            let bounds = date_term(&name)
                .map(|f| (f, "after", "until"))
                .or_else(|| number_term(&name).map(|f| (f, ">=", "<=")));
            if let Some((field, from, to)) = bounds {
                let mut parts = Vec::new();
                if !lo.is_empty() {
                    parts.push(cond3(field, from, s(lo)));
                }
                if !hi.is_empty() {
                    parts.push(cond3(field, to, s(hi)));
                }
                return one_or("all", parts);
            }
        }
        if matches!(name.as_str(), "after" | "since" | "from") && op == ":" {
            return cond3("date", "after", s(val));
        }
        if matches!(name.as_str(), "before" | "until" | "to") && op == ":" {
            return cond3(
                "date",
                if name == "before" { "before" } else { "until" },
                s(val),
            );
        }
        if let Some(field) = date_term(&name) {
            let o = match op.as_str() {
                ":" | "=" => "on",
                ">" | ">=" => "after",
                "<" => "before",
                _ => "until",
            };
            return cond3(field, o, s(val));
        }
        if let Some(field) = number_term(&name) {
            let o = if op == ":" || op == "=" {
                "="
            } else {
                op.as_str()
            };
            return cond3(field, o, s(val));
        }
        if op == ":" && (name == "status" || name == "kind") {
            let low = val.to_lowercase();
            return cond3(
                "status",
                "is",
                s(status_word(&low).map_or(low.clone(), str::to_string)),
            );
        }
        if op == ":"
            && let Some((field, how)) = search_field(&name)
            && !(field == TYPE && file_type(&val).is_none())
            && !(field == SITE && !val.contains('.'))
        {
            if how == "has" {
                let v = if pycompat::re!(r"\s").is_match(&val) {
                    format!("\"{val}\"")
                } else {
                    val.clone()
                };
                if !negated {
                    self.pos.push(v.clone());
                }
                return cond3(field, "has", s(v));
            }
            return cond3(field, how, s(val));
        }
        let mut name = name;
        if name.starts_with("field.") || name.starts_with("fields.") {
            name = name
                .split_once('.')
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
        }
        if name.is_empty() || pycompat::re!(r"\d+").fullmatch(&name).is_some() {
            return self.word(t, negated);
        }
        if op == ":" {
            return cond3(&format!("field.{name}"), "contains", s(val)); // one of your fields
        }
        cond3(
            &format!("field.{name}"),
            if op == "=" { "=" } else { op.as_str() },
            s(val),
        )
    }
}

/// 'budget AND (lahore OR karachi) -draft speaker:Ali duration>10m' -> (the rule, the words that
/// rank and mark). A missing ) is closed for you; a stray ) is skipped.
pub fn parse_search(q: &str) -> (Py, Vec<String>) {
    let toks: Vec<String> = token_rx()
        .findall(q)
        .into_iter()
        .map(|g| g.into_iter().next().unwrap_or_default())
        .filter(|t| !pycompat::strip(t).is_empty())
        .collect();
    let mut p = Search {
        toks: googled(toks),
        i: 0,
        pos: Vec::new(),
    };
    let mut nodes = Vec::new();
    while p.i < p.toks.len() {
        if p.toks[p.i] == ")" {
            p.i += 1;
            continue;
        }
        let n = p.or_();
        if !matches!(n, Py::None) {
            nodes.push(n);
        }
    }
    if nodes.is_empty() {
        return (Py::None, p.pos);
    }
    (one_or("all", nodes), p.pos)
}

/// The names of your fields a search uses (field.<name>).
pub fn custom_fields_in(node: &Py) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(n: &Py, out: &mut Vec<String>) {
        let Py::Dict(_) = n else {
            return;
        };
        for k in ["all", "any"] {
            if let Some(Py::List(items)) = get(n, k) {
                for x in items {
                    walk(x, out);
                }
            }
        }
        if let Some(inner) = get(n, "not") {
            walk(inner, out);
        }
        let f = get_or_none(n, "field");
        let f = if f.truthy() {
            f.to_str()
        } else {
            String::new()
        };
        if f.to_lowercase().starts_with("field.") {
            out.push(
                f.split_once('.')
                    .map(|(_, b)| b.to_string())
                    .unwrap_or_default(),
            );
        }
    }
    walk(node, &mut out);
    out
}

/// field.<name> conditions for fields that don't exist become words ('venue:Lahore' -> Lahore,
/// anywhere).
pub fn replace_unknown_fields(node: &Py, known: &[String]) -> (Py, Vec<String>) {
    let have: Vec<String> = known.iter().map(|k| k.to_lowercase()).collect();
    let mut missing = Vec::new();
    fn walk(n: &Py, have: &[String], missing: &mut Vec<String>) -> Py {
        let Py::Dict(d) = n else {
            return n.clone();
        };
        let mut out = Py::Dict(d.clone());
        for k in ["all", "any"] {
            if let Some(Py::List(items)) = get(n, k) {
                let items = items.iter().map(|x| walk(x, have, missing)).collect();
                crate::py::set(&mut out, k, list(items));
            }
        }
        if let Some(inner) = get(n, "not") {
            let w = walk(inner, have, missing);
            crate::py::set(&mut out, "not", w);
        }
        let f = get_or_none(n, "field");
        let f = if f.truthy() {
            f.to_str()
        } else {
            String::new()
        };
        if f.to_lowercase().starts_with("field.") {
            let name = f
                .split_once('.')
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            if !have.contains(&name.to_lowercase()) {
                missing.push(name.clone());
                let v = get_or_none(n, "value");
                let v = if v.truthy() {
                    v.to_str()
                } else {
                    String::new()
                };
                let v = pycompat::strip(&v).to_string();
                let word = if v.contains(' ') {
                    format!("\"{v}\"")
                } else {
                    v
                };
                return cond3(
                    "search",
                    "has",
                    s(if word.is_empty() { name } else { word }),
                );
            }
        }
        out
    }
    let out = walk(node, &have, &mut missing);
    (out, missing)
}

/// The words a search looks for (not under a NOT): they rank the results and mark the lines shown.
pub fn positive_words(node: &Py) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(n: &Py, negated: bool, out: &mut Vec<String>) {
        let Py::Dict(_) = n else {
            return;
        };
        for k in ["all", "any"] {
            if let Some(Py::List(items)) = get(n, k) {
                for x in items {
                    walk(x, negated, out);
                }
            }
        }
        if let Some(inner) = get(n, "not") {
            walk(inner, !negated, out);
        }
        let field = get_or_none(n, "field");
        let op = get_or_none(n, "op");
        let value = get_or_none(n, "value");
        if !negated
            && ["search", "said", "transcript", "translation", "around"]
                .iter()
                .any(|f| *field == s(*f))
            && (*op == s("has") || *op == s("has any"))
            && value.truthy()
        {
            out.push(value.to_str());
        }
    }
    walk(node, false, &mut out);
    out
}

/// The words of a search, without its operators and fields (what's left when the expression can't
/// be used).
pub fn plain_words(q: &str) -> String {
    pycompat::re!(r#""[^"]+"|[^\s()"!|&]+"#)
        .find_iter(q)
        .iter()
        .map(|m| m.as_str().to_string())
        .filter(|w| kind(Some(w)).is_none() && pycompat::re!(r"\w").is_match(w))
        .map(|w| w.trim_start_matches(['-', '+']).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The positive words as one FTS query (any of them): for ranking and marking matches.
pub fn search_fts(words: &[String]) -> String {
    let mut parts = Vec::new();
    for w in words {
        if let Ok(ts) = terms(&s(w.clone())) {
            parts.extend(ts.iter().map(|(t, p)| fts_term(t, *p, None)));
        }
    }
    parts.join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_rules_read_and_write_back() {
        let node = parse("transcript ~ /party|launch/ and (duration > 10m or voice = Ali) and not folder contains Archive and line(speaker = Ali and transcript has payment)").unwrap();
        let text = to_text(&node).unwrap();
        assert_eq!(
            text,
            "transcript ~ /party|launch/ and (duration > 10m or voice is Ali) and not folder contains Archive and line(speaker is Ali and transcript has payment)"
        );
        assert_eq!(normalize(&parse(&text).unwrap()), normalize(&node));
        let c = compile_rule(&node, true, Some(1_800_000_000.0), None).unwrap();
        assert!(c.sql.starts_with("(EXISTS (SELECT 1 FROM segments s"));
        assert_eq!(
            parse("duration >").unwrap_err().message,
            "expected a value (at the end)"
        );
    }

    #[test]
    fn search_box() {
        let (node, pos) =
            parse_search("party AND (lahore OR karachi) -holiday speaker:Ali duration>10m");
        assert_eq!(pos, ["party", "lahore", "karachi"]);
        assert_eq!(
            pycompat::json_dumps(&node, false).unwrap(),
            r#"{"all": [{"field": "search", "op": "has", "value": "party"}, {"any": [{"field": "search", "op": "has", "value": "lahore"}, {"field": "search", "op": "has", "value": "karachi"}]}, {"not": {"field": "search", "op": "has", "value": "holiday"}}, {"field": "voice", "op": "is", "value": "Ali"}, {"field": "duration", "op": ">", "value": "10m"}]}"#
        );
        assert_eq!(plain_words("a AND -b (c)"), "a b c");
        assert!(has_operators("x:y") && !has_operators("plain words"));
    }

    fn said(q: &str) -> String {
        pycompat::json_dumps(&parse_search(q).0, false).unwrap()
    }

    #[test]
    fn googles_operators() {
        assert_eq!(
            said("intitle:budget filetype:pdf site:example.com"),
            r#"{"all": [{"field": "title", "op": "contains", "value": "budget"}, {"field": "format", "op": "is", "value": "pdf"}, {"field": "site", "op": "is", "value": "example.com"}]}"#
        );
        assert_eq!(
            said("allintitle: annual budget"),
            said("intitle:annual intitle:budget")
        );
        assert_eq!(
            said("allintitle:annual budget"),
            said("intitle:annual intitle:budget")
        );
        assert_eq!(
            parse_search("rent AROUND(3) lahore"),
            (
                dict([
                    ("field", s("around")),
                    ("op", s("has")),
                    ("value", s("rent lahore")),
                    ("within", crate::py::int(3)),
                ]),
                vec!["rent".into(), "lahore".into()]
            )
        );
        assert!(said("\"the * of rent\"").contains(r#""within": 5"#));
        // around with nothing to be near is a word
        assert!(said("around the house").contains(r#""value": "around""#));
        assert_eq!(
            said("2019..2023"),
            said("after:2019-01-01 before:2024-01-01")
        );
        assert!(is_boolean("2019..2023") && !is_boolean("v1.2"));
        assert_eq!(said("duration:5m..10m"), said("duration>=5m duration<=10m"));
        assert_eq!(said("date:2023-05.."), said("after:2023-05"));
        // a date is a date, anyone else is who an email came from
        assert_eq!(said("from:2024-03"), said("after:2024-03"));
        assert!(said("from:ali to:sara").contains(r#""field": "sender""#));
        // a kind of file, or one of your own fields
        assert!(said("type:pictures").contains(TYPE));
        assert!(said("type:Lecture").contains("field.type"));
        assert!(said("site:Lahore").contains("field.site"));
        assert!(said("-site:example.com").starts_with(r#"{"not""#));
    }

    #[test]
    fn a_rule_recordings_can_answer() {
        let rec =
            |q: &str| pycompat::json_dumps(&for_recordings(&parse_search(q).0), false).unwrap();
        assert_eq!(rec("type:video"), r#"{"field": "video", "op": "is true"}"#);
        assert_eq!(rec("type:picture"), r#"{"any": []}"#);
        assert_eq!(rec("-from:ali"), r#"{"not": {"any": []}}"#);
        assert_eq!(rec("person:Ali"), rec("speaker:Ali"));
        for q in [
            "rent AROUND(3) lahore",
            "tag:family type:video person:Ali subject:x -site:a.com",
            "\"a * b\" 2019..2023",
            "allintext: rent lahore",
        ] {
            compile_rule(&for_recordings(&parse_search(q).0), true, None, None).unwrap();
            compile_rule(&for_recordings(&parse_search(q).0), false, None, None).unwrap();
        }
        let (rule, skipped) = from_search(&SearchAsk {
            q: "rent AROUND(3) lahore",
            ..SearchAsk::default()
        });
        assert_eq!(skipped.len(), 1);
        assert!(check(&rule).is_ok());
        assert!(
            !pycompat::json_dumps(&rule, false)
                .unwrap()
                .contains("around")
        );
    }
}
