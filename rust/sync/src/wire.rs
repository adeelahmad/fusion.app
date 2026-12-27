//! What the parts hold. A kind or a field this version doesn't know is passed over, so newer devices may add some.

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::Result;

/// The dictionary: a JSON list of its entries, deleted ones too (fusion-dictionary's own form).
pub const DICTIONARY: &str = "dictionary";
/// Clips by the day they were last copied ([`Clip`], one a line); the key is the day's number since 1970.
pub const CLIPS: &str = "clips";
/// A clip that's too big for its line: a picture or a long text. The key is the clip's id.
pub const CLIP_FILE: &str = "clip-file";
/// Clips deleted by hand ([`Gone`], one a line).
pub const GONE: &str = "gone";
/// Files and their words ([`File`], one a line).
pub const FILES: &str = "files";
/// What those files mean, for search by meaning ([`Meaning`]).
pub const MEANING: &str = "meaning";

/// `index.fsy`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub device: Device,
    /// Goes up by one each time it's written.
    pub n: u64,
    /// When (milliseconds since 1970).
    pub at: i64,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    /// What its owner calls it (`Study Mac`).
    pub name: String,
    /// The space it's of (`default`, `work`): only the same spaces share.
    pub space: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub kind: String,
    pub key: String,
    /// The file it's in, without `.fsy`.
    pub name: String,
    /// The sealed file's size.
    pub bytes: u64,
}

/// Something copied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub id: String,
    /// text, link, picture or files.
    pub kind: String,
    /// The text, or a picture's words; with `file`, only its start.
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app_name: String,
    pub made: i64,
    pub last: i64,
    pub mime: String,
    /// The content is a [`CLIP_FILE`] part.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gone {
    pub id: String,
    pub at: i64,
}

/// A recording, a document, a picture, an email: what search shows of it, and its words.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct File {
    /// `m12` or `x40`, on its own device.
    #[serde(rename = "ref")]
    pub id: String,
    /// recording, video, picture, document, page or email.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Where it is on its own device.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dated: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    pub text: Vec<Passage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Passage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub who: String,
    pub text: String,
}

/// Vectors of passages, each number kept in one byte (only their direction matters). On disk: this as one line of
/// JSON, then the bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meaning {
    /// The embedding model (`fastembed:google/embeddinggemma-2`): only the same one can search them.
    pub model: String,
    pub dims: usize,
    pub rows: Vec<Place>,
    #[serde(skip)]
    pub vectors: Vec<i8>,
}

/// Which file, and where in it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i64>,
}

impl Meaning {
    /// Adds a vector; one of another length than the rest is left out.
    pub fn push(&mut self, place: Place, v: &[f32]) {
        let most = v.iter().fold(0f32, |m, x| m.max(x.abs()));
        if self.rows.is_empty() {
            self.dims = v.len();
        }
        if v.is_empty() || v.len() != self.dims || !(most.is_finite() && most > 0.0) {
            return;
        }
        self.rows.push(place);
        self.vectors
            .extend(v.iter().map(|x| (x / most * 127.0).round() as i8));
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        let mut out = line(self)?;
        out.extend(self.vectors.iter().map(|x| x.cast_unsigned()));
        Ok(out)
    }

    pub fn read(b: &[u8]) -> Result<Meaning> {
        let bad = || "A part of the search by meaning isn't whole.".to_string();
        let at = b.iter().position(|x| *x == b'\n').ok_or_else(bad)?;
        let mut m: Meaning = serde_json::from_slice(&b[..at]).map_err(|_| bad())?;
        let v = &b[at + 1..];
        if Some(v.len()) != m.rows.len().checked_mul(m.dims) {
            return Err(bad());
        }
        m.vectors = v.iter().map(|x| x.cast_signed()).collect();
        Ok(m)
    }
}

fn line(v: &impl Serialize) -> Result<Vec<u8>> {
    let mut b = serde_json::to_vec(v).map_err(|e| format!("A part couldn't be written: {e}"))?;
    b.push(b'\n');
    Ok(b)
}

/// One a line.
pub fn write_lines<T: Serialize>(items: &[T]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for i in items {
        out.extend(line(i)?);
    }
    Ok(out)
}

/// A line that isn't one (a newer version's) is passed over.
pub fn read_lines<T: DeserializeOwned>(b: &[u8]) -> Vec<T> {
    b.split(|x| *x == b'\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_slice(l).ok())
        .collect()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn meaning_comes_back_as_it_went() {
        let mut m = Meaning {
            model: "fastembed:x".into(),
            ..Meaning::default()
        };
        let at = |id: &str| Place {
            id: id.into(),
            ..Place::default()
        };
        m.push(at("m1"), &[0.6, -0.8]);
        m.push(at("m2"), &[1.0, 2.0, 3.0]); // another length
        m.push(at("m3"), &[0.0, 0.0]);
        assert_eq!((m.rows.len(), m.vectors.clone()), (1, vec![95, -127]));
        let b = m.write().unwrap();
        assert_eq!(Meaning::read(&b).unwrap(), m);
        assert!(Meaning::read(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn a_line_from_a_newer_version_is_passed_over() {
        let got: Vec<Gone> =
            read_lines(b"{\"id\":\"a\",\"at\":1,\"why\":\"x\"}\n[1]\n{\"id\":\"b\",\"at\":2}\n");
        assert_eq!(got.len(), 2);
    }
}
