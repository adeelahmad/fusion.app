//! Rows and what travels between the dataset steps (ADR-030: the row's canonical form, its digest and a version's
//! digest are one-way doors: frozen versions, their exports and Hub commits name them).
//!
//! - A **row** is `{kind, input, output, data, pii}`: its kind (`pair`, `passage`, ...), its input and output text
//!   (masked), `data` (an object: the schema's other fields, such as the masked context it was made from, its topics,
//!   the judge's scores) and `pii` (every mask in it: field, position in characters, type, rule, how, the mask). Its
//!   **digest** is the lower-case hex SHA-256 of its canonical JSON: all five keys always there, keys sorted by their
//!   UTF-8 bytes, no spaces, strings escaped as serde_json escapes them (fusion-flow's `memo::canonical`, as the memo
//!   key's). Where a row came from is kept beside it (`dataset_provenance`), not in it, so the same content made twice
//!   is one row.
//! - A **version's digest**: the SHA-256 of `fusion-dataset-version/1\n` followed by one line `<row digest>\t<split>\n`
//!   per kept row, the lines sorted. The same rows in the same splits give the same digest, whatever order they came
//!   in, in any version of any dataset.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::mask::MaskSpan;

/// The first line of what a version's digest is taken over.
pub const VERSION_HEADER: &str = "fusion-dataset-version/1\n";

/// The splits, as Hugging Face names them.
pub const SPLITS: [&str; 3] = ["train", "validation", "test"];

/// A row: what a dataset holds, after masking.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub kind: String,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub output: String,
    /// An object (empty when there's nothing else).
    #[serde(default = "empty_object")]
    pub data: Value,
    #[serde(default)]
    pub pii: Vec<MaskSpan>,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

impl Row {
    pub fn new(kind: &str, input: String, output: String) -> Row {
        Row {
            kind: kind.to_string(),
            input,
            output,
            data: empty_object(),
            pii: Vec::new(),
        }
    }

    /// The row as JSON, all five keys there (`data` an object, `pii` a list).
    pub fn to_value(&self) -> Value {
        let data = if self.data.is_object() {
            self.data.clone()
        } else {
            empty_object()
        };
        json!({
            "kind": self.kind,
            "input": self.input,
            "output": self.output,
            "data": data,
            "pii": serde_json::to_value(&self.pii).unwrap_or_else(|_| json!([])),
        })
    }

    /// Its canonical JSON (what its digest is taken over).
    pub fn canonical(&self) -> String {
        fusion_flow::memo::canonical(&self.to_value())
    }

    /// The lower-case hex SHA-256 of its canonical JSON.
    pub fn digest(&self) -> String {
        fusion_flow::memo::sha256_hex(self.canonical().as_bytes())
    }

    /// A row from its JSON (an export's line, a stored row): the five keys, nothing else looked at.
    pub fn from_value(v: &Value) -> Result<Row, String> {
        let o = v.as_object().ok_or("a row is a JSON object")?;
        let text = |k: &str| -> Result<String, String> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.clone()),
                Some(_) => Err(format!("a row's {k} is text")),
            }
        };
        let kind = text("kind")?;
        if kind.is_empty() {
            return Err("a row has a kind".into());
        }
        let data = match o.get("data") {
            None | Some(Value::Null) => empty_object(),
            Some(d @ Value::Object(_)) => d.clone(),
            Some(_) => return Err("a row's data is an object".into()),
        };
        let pii = match o.get("pii") {
            None | Some(Value::Null) => Vec::new(),
            Some(p) => {
                serde_json::from_value(p.clone()).map_err(|e| format!("a row's pii: {e}"))?
            }
        };
        Ok(Row {
            kind,
            input: text("input")?,
            output: text("output")?,
            data,
            pii,
        })
    }
}

/// Where an example came from in its resource: its lines and times (a recording's), and the passage it was made from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct At {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idx0: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idx1: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passage: Option<usize>,
}

/// What made an example: the steps it went through (`kind@version`, in order) and the models they called (by step).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub models: BTreeMap<String, String>,
}

impl Trace {
    pub fn step(&mut self, s: &str) {
        if !self.steps.iter().any(|x| x == s) {
            self.steps.push(s.to_string());
        }
    }
}

/// An example as the steps pass it on (the `Examples` port): its row and digest, where it came from, what made it,
/// and once it's in a dataset, which, in which version and split.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Example {
    pub row: Row,
    pub digest: String,
    #[serde(default)]
    pub at: At,
    #[serde(default)]
    pub trace: Trace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
}

impl Example {
    pub fn new(row: Row, at: At, trace: Trace, dataset: Option<String>) -> Example {
        let digest = row.digest();
        Example {
            row,
            digest,
            at,
            trace,
            dataset,
            split: None,
            version: None,
        }
    }

    /// The digest worked out again after the row changed.
    pub fn refresh(&mut self) {
        self.digest = self.row.digest();
    }
}

/// Examples from a port's value (a list; anything that isn't an example is an error).
pub fn examples_of(v: &Value) -> Result<Vec<Example>, String> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(xs) => xs
            .iter()
            .map(|x| {
                let mut e: Example = serde_json::from_value(x.clone())
                    .map_err(|e| format!("not an example: {e}"))?;
                // (a digest that doesn't match its row is worked out again: the row is the truth)
                e.refresh();
                Ok(e)
            })
            .collect(),
        _ => Err("examples come as a list".into()),
    }
}

pub fn examples_value(xs: &[Example]) -> Value {
    serde_json::to_value(xs).unwrap_or_else(|_| json!([]))
}

/// A line of a recording as the dataset steps carry it: who said it as a role (`me`, `other 1`...), never a name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub idx: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t1: Option<f64>,
    pub who: String,
    pub text: String,
}

impl Line {
    pub fn is_me(&self) -> bool {
        self.who == "me"
    }

    /// The role as a passage writes it at a line's start: `Me`, `Other 1`.
    pub fn label(&self) -> String {
        if self.is_me() {
            "Me".into()
        } else {
            let mut c = self.who.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => "Someone".into(),
            }
        }
    }
}

/// A topic a selection was found to be about.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TopicHit {
    pub name: String,
    /// Keyword hits (keywords), or the model's confidence 0-100 (model).
    pub score: i64,
    pub by: String,
}

/// What `data.select` picks from a resource (the `Selection` port): a recording's lines, the owner's marked `me`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Selection {
    pub kind: String,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub me_lines: usize,
    #[serde(default)]
    pub others: usize,
    /// What `data.topics` found it to be about.
    #[serde(default)]
    pub topics: Vec<TopicHit>,
}

/// A passage (the `Passages` port): text of a few lines with their roles, where it is in its resource, and once
/// masked, its masks and the dataset whose pseudonyms they are.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    pub n: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idx0: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idx1: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t1: Option<f64>,
    /// Characters the owner said in it.
    #[serde(default)]
    pub me_chars: usize,
    #[serde(default)]
    pub masked: bool,
    #[serde(default)]
    pub pii: Vec<MaskSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    /// The heading a document's chunk sits under (`text.chunk`, ADR-090): `Setup › Install`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    /// Where a document's chunk is in its text, in characters (`text.chunk`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[usize; 2]>,
    /// The genre and audience the data made from it is written for (`data.ga`, ADR-090): `{genre, audience}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ga: Option<Value>,
}

impl Passage {
    pub fn at(&self) -> At {
        At {
            idx0: self.idx0,
            idx1: self.idx1,
            t0: self.t0,
            t1: self.t1,
            passage: Some(self.n),
        }
    }
}

pub fn passages_of(v: &Value) -> Result<Vec<Passage>, String> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(xs) => xs
            .iter()
            .map(|x| serde_json::from_value(x.clone()).map_err(|e| format!("not a passage: {e}")))
            .collect(),
        _ => Err("passages come as a list".into()),
    }
}

pub fn to_value<T: Serialize>(x: &T) -> Value {
    serde_json::to_value(x).unwrap_or(Value::Null)
}

/// A version's digest over its kept rows' (digest, split).
pub fn version_digest(kept: &[(String, String)]) -> String {
    let mut lines: Vec<String> = kept.iter().map(|(d, s)| format!("{d}\t{s}\n")).collect();
    lines.sort();
    let mut text = String::from(VERSION_HEADER);
    for l in lines {
        text.push_str(&l);
    }
    fusion_flow::memo::sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> MaskSpan {
        MaskSpan {
            field: "output".into(),
            start: 4,
            end: 19,
            kind: "person".into(),
            rule: "graph.person".into(),
            how: "pseudonym".into(),
            mask: "[PERSON_3f2a9c]".into(),
        }
    }

    #[test]
    fn the_canonical_row_and_its_digest() {
        let mut r = Row::new(
            "pair",
            "What did we decide?".into(),
            "Ask [PERSON_3f2a9c] for a quote.".into(),
        );
        r.data = json!({"topics": ["Work and tech"], "context": "Me: é \"q\"\n"});
        r.pii = vec![span()];
        assert_eq!(
            r.canonical(),
            "{\"data\":{\"context\":\"Me: é \\\"q\\\"\\n\",\"topics\":[\"Work and tech\"]},\"input\":\"What did we decide?\",\
             \"kind\":\"pair\",\"output\":\"Ask [PERSON_3f2a9c] for a quote.\",\"pii\":[{\"end\":19,\"field\":\"output\",\
             \"how\":\"pseudonym\",\"mask\":\"[PERSON_3f2a9c]\",\"rule\":\"graph.person\",\"start\":4,\"type\":\"person\"}]}"
        );
        // worked out apart (Python: hashlib.sha256(json.dumps(row, sort_keys=True, separators=(",", ":"),
        // ensure_ascii=False).encode()).hexdigest())
        assert_eq!(
            r.digest(),
            "c1138d2d7e56d650e9cef07695b887e65b00e50c4c64d2e5394f92a027bcb8c9"
        );
        assert_eq!(Row::from_value(&r.to_value()), Ok(r.clone()));
        let mut moved = r.clone();
        moved.data = json!({"topics": ["Work and tech"], "context": "Me: é \"q\"\n"});
        assert_eq!(
            moved.digest(),
            r.digest(),
            "keys in another order: the same row"
        );
        moved.output.push('!');
        assert_ne!(moved.digest(), r.digest());
        assert!(Row::from_value(&json!({"input": "x"})).is_err());
        assert!(Row::from_value(&json!({"kind": "pair", "data": []})).is_err());
    }

    #[test]
    fn a_version_digest_ignores_order() {
        let a = vec![
            ("b".to_string(), "train".to_string()),
            ("a".to_string(), "test".to_string()),
        ];
        let b = vec![
            ("a".to_string(), "test".to_string()),
            ("b".to_string(), "train".to_string()),
        ];
        assert_eq!(version_digest(&a), version_digest(&b));
        // worked out apart: hashlib.sha256(b"fusion-dataset-version/1\na\ttest\nb\ttrain\n").hexdigest()
        assert_eq!(
            version_digest(&a),
            "3e1e9952348b4aa70396fec1b34dc1e15c98b42bfef73e2c0c36e7dc1cb618a8"
        );
        let c = vec![
            ("a".to_string(), "train".to_string()),
            ("b".to_string(), "train".to_string()),
        ];
        assert_ne!(
            version_digest(&a),
            version_digest(&c),
            "a split is part of it"
        );
        assert_eq!(
            version_digest(&[]),
            fusion_flow::memo::sha256_hex(VERSION_HEADER.as_bytes())
        );
    }

    #[test]
    fn examples_carry_their_digest() {
        let e = Example::new(
            Row::new("pair", "q".into(), "a".into()),
            At::default(),
            Trace::default(),
            None,
        );
        let mut v = to_value(&vec![e.clone()]);
        v[0]["digest"] = json!("wrong");
        let back = examples_of(&v).unwrap_or_default();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].digest, e.digest);
        assert!(examples_of(&json!({"x": 1})).is_err());
    }
}
