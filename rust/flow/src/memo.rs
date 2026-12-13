//! Memo keys (§7): `sha256(step | version | canonical params | input digests | shard)`. The same bytes
//! and params never run twice, even under another path. Changing this recipe re-runs all cached work
//! (a one-way door): the golden test below holds it still.
//!
//! - `step`: the step's kind; `version`: its version, in decimal.
//! - `canonical params`: the node's params without those equal to their default
//!   ([`crate::params::without_defaults`]), as canonical JSON.
//! - `input digests`: canonical JSON of an object: `"@resource"` (always) to the resource's content,
//!   `sha256:<file sha256>` or else `ck:<content_key>` (a resource with neither isn't memoized), and
//!   each input port fed by edges to `json:<sha256 of the canonical JSON of its value>`. Ports bound to
//!   the resource are what `@resource` stands for. Upstream values should name content by its digests,
//!   not by row ids, for keys to match across copies.
//! - `shard`: the shard's key (`""` for the whole), last, so nothing in it can be mistaken for a field.
//!
//! Canonical JSON: object keys sorted by their UTF-8 bytes, no spaces, strings escaped as serde_json
//! escapes them, numbers as written (serde_json's own text for them).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MemoKey(pub String);

impl fmt::Display for MemoKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl MemoKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                if let Some(x) = m.get(k) {
                    write_canonical(x, out);
                }
            }
            out.push('}');
        }
        Value::Array(xs) => {
            out.push('[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// `v` as canonical JSON.
pub fn canonical(v: &Value) -> String {
    let mut out = String::new();
    write_canonical(v, &mut out);
    out
}

/// The digest of a value carried by an edge: `json:<sha256 of its canonical JSON>`.
pub fn value_digest(v: &Value) -> String {
    format!("json:{}", sha256_hex(canonical(v).as_bytes()))
}

/// The memo key. `params` are the node's params without defaults; `inputs` maps `@resource` and each
/// edge-fed input port to its digest.
pub fn key(
    step: &str,
    version: u32,
    params: &Value,
    inputs: &BTreeMap<String, String>,
    shard: &str,
) -> MemoKey {
    let digests = Value::Object(
        inputs
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect(),
    );
    let text = format!(
        "{step}|{version}|{}|{}|{shard}",
        canonical(params),
        canonical(&digests)
    );
    MemoKey(sha256_hex(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_json() {
        let v = json!({"b": [1, 2.5, "x\"y"], "a": {"d": null, "c": true}, "é": "ü"});
        assert_eq!(
            canonical(&v),
            r#"{"a":{"c":true,"d":null},"b":[1,2.5,"x\"y"],"é":"ü"}"#
        );
    }

    /// The recipe, pinned: python3 -c 'import hashlib; print(hashlib.sha256(
    /// b"image.ocr|2|{\"langs\":[\"en\",\"ur\"],\"threshold\":0.5}|{\"@resource\":\"sha256:ab12\",\"prev\":\"json:ff00\"}|frames=000000-000255"
    /// ).hexdigest())'
    #[test]
    fn golden_key() {
        let inputs = BTreeMap::from([
            ("prev".to_string(), "json:ff00".to_string()),
            ("@resource".to_string(), "sha256:ab12".to_string()),
        ]);
        let k = key(
            "image.ocr",
            2,
            &json!({"threshold": 0.5, "langs": ["en", "ur"]}),
            &inputs,
            "frames=000000-000255",
        );
        assert_eq!(k.0, GOLDEN);
        assert_eq!(
            value_digest(&json!({"b": 1, "a": 2})),
            format!("json:{}", sha256_hex(br#"{"a":2,"b":1}"#))
        );
    }

    const GOLDEN: &str = "ce7ce52358849571e4bf5f8606003bfc4ca1c36fea294457ee5882d2e3160781";
}
