//! Every setting as pytts/settings.py defines it: name, type, default, and what the settings page
//! shows (label, section, help, choices, limits, flags), with the module's other lists. Written from
//! settings.py itself by rust/tools/settings_table.py, so the two hold the same data.

use std::collections::HashMap;
use std::sync::LazyLock;

use pycompat::{Py, from_json};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int,
    Float,
    /// `List[str]`
    List,
    /// `list` (structured: repair_tools, peer_remotes)
    Items,
    Text,
}

pub struct Field {
    pub name: String,
    pub kind: Kind,
    /// None for `db`, whose default is the catalogue beside the settings.
    pub default: Option<Py>,
    /// The settings page's entry after `type` and `default`: label, group, help, type, choices...
    pub page: Map<String, Value>,
}

pub struct Table {
    pub fields: Vec<Field>,
    index: HashMap<String, usize>,
    pub group_order: Vec<String>,
    pub labels: HashMap<String, String>,
    pub model_aliases: Vec<(String, String)>,
    pub existing: Vec<String>,
    pub same_recording: Vec<String>,
    pub diarize: Vec<String>,
    pub devices: Vec<String>,
    pub denoisers: Vec<String>,
    pub output_kinds: Vec<String>,
    pub secret_fields: Vec<String>,
    pub whisper_built: Vec<String>,
    pub watch_presets: Vec<String>,
    pub date_fields: Vec<String>,
}

impl Table {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.index.get(name).map(|&i| &self.fields[i])
    }

    pub fn position(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    pub fn is_secret(&self, name: &str) -> bool {
        self.secret_fields.iter().any(|s| s == name)
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn kind(name: &str) -> Kind {
    match name {
        "bool" => Kind::Bool,
        "int" => Kind::Int,
        "float" => Kind::Float,
        "list" => Kind::List,
        "items" => Kind::Items,
        _ => Kind::Text,
    }
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    // INFALLIBLE: table.json is compiled in, written by settings_table.py and read by this crate's tests.
    let doc: Value = serde_json::from_str(include_str!("../table.json")).unwrap_or(Value::Null);
    let mut fields = Vec::new();
    for f in doc["fields"].as_array().into_iter().flatten() {
        let mut page = f.as_object().cloned().unwrap_or_default();
        let name = page
            .shift_remove("name")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        let kind = kind(
            page.shift_remove("kind")
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let default = page
            .shift_remove("default")
            .filter(|d| !d.is_null())
            .map(|d| from_json(&d));
        fields.push(Field {
            name,
            kind,
            default,
            page,
        });
    }
    let index = fields
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.clone(), i))
        .collect();
    let labels = doc["labels"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let model_aliases = doc["model_aliases"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Table {
        fields,
        index,
        group_order: strings(&doc["group_order"]),
        labels,
        model_aliases,
        existing: strings(&doc["existing"]),
        same_recording: strings(&doc["same_recording"]),
        diarize: strings(&doc["diarize"]),
        devices: strings(&doc["devices"]),
        denoisers: strings(&doc["denoisers"]),
        output_kinds: strings(&doc["output_kinds"]),
        secret_fields: strings(&doc["secret_fields"]),
        whisper_built: strings(&doc["whisper_built"]),
        watch_presets: strings(&doc["watch_presets"]),
        date_fields: strings(&doc["date_fields"]),
    }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_reads() {
        let t = &*TABLE;
        assert_eq!(t.fields.len(), 159); // Python's Settings has 159 fields
        assert_eq!(t.field("workers").map(|f| f.kind), Some(Kind::Int));
        assert!(t.field("db").is_some_and(|f| f.default.is_none()));
        assert_eq!(t.output_kinds, ["txt", "srt", "json", "dialog"]);
        assert!(t.is_secret("ai_api_key") && !t.labels.is_empty() && !t.watch_presets.is_empty());
    }
}
