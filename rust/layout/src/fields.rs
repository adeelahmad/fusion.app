//! Fields (`doc.fields`): a form's or a letter's keys and values ("Invoice date: 3 March 2026"), its ticked and
//! empty boxes, and the pairs docling linked itself.
//!
//! Where they come from, most sure first:
//! 1. docling's key/value and form items (`pairs`), 0.9;
//! 2. check boxes the layout model saw (`checkbox_selected`, `checkbox_unselected`): the line beside the box is
//!    the key, `yes` or `no` the value, 0.8;
//! 3. lines read as `Key: value` (the PDF's text layer, or OCR's lines for a scan), outside tables, 0.7; several
//!    on one line are split where the next key starts;
//! 4. on a page with no lines (a scan docling read itself), its text regions read the same way, 0.6;
//! 5. a line that is only `Key:`, with its value to the right on the same row or on the line below it, 0.5.
//!
//! A key is 1 to 6 words and at most 40 characters, has a letter and doesn't end in a digit (so `10:30` and
//! `https://...` aren't keys); a value is at most 200 characters.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::model::{Layout, Line};

/// One field found.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub value: String,
    pub page: i64,
    pub bbox: Option<[f64; 4]>,
    /// pair, checkbox, line, region, label
    pub source: &'static str,
    pub confidence: f64,
}

impl Field {
    pub fn to_json(&self) -> Value {
        json!({"key": self.key, "value": self.value, "page": self.page, "box": self.bbox,
               "source": self.source, "confidence": self.confidence})
    }
}

const MAX_KEY_WORDS: usize = 6;
const MAX_KEY_CHARS: usize = 40;
const MAX_VALUE_CHARS: usize = 200;

/// Whether `k` can be a key.
pub fn key_ok(k: &str) -> bool {
    let k = k.trim();
    let words = k.split_whitespace().count();
    (1..=MAX_KEY_WORDS).contains(&words)
        && k.chars().count() <= MAX_KEY_CHARS
        && k.chars().any(char::is_alphabetic)
        && !k.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '!' | '?' | ',' | ';'))
        && !k.to_ascii_lowercase().starts_with("http")
        // a sentence before a colon ("as follows:") has more lower-case words than a label has
        && !(words > 3 && k.split_whitespace().skip(1).all(|w| w.chars().next().is_some_and(char::is_lowercase)))
}

fn value_ok(v: &str) -> bool {
    v.chars().count() <= MAX_VALUE_CHARS && !v.starts_with("//")
}

fn capital(w: &str) -> bool {
    w.chars()
        .find(|c| c.is_alphanumeric())
        .is_some_and(|c| !c.is_lowercase())
}

/// The `(key, value)` pairs in one line. `("Name", "")` is a key waiting for its value.
pub fn split_line(text: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    // the words ending a key: "date:" (not "10:30", where the colon is inside the word)
    let colons: Vec<usize> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.ends_with(':') && w.len() > 1)
        .map(|(i, _)| i)
        .collect();
    if colons.is_empty() {
        return Vec::new();
    }
    // where each key starts: the first from the line's start, the others back to their first capital word
    let mut starts = vec![0usize];
    for (j, &c) in colons.iter().enumerate().skip(1) {
        let prev = colons[j - 1];
        let mut s = c;
        while s > prev + 1 && !capital(words[s]) && s + MAX_KEY_WORDS > c + 1 {
            s -= 1;
        }
        starts.push(s);
    }
    let mut out = Vec::new();
    for (i, &c) in colons.iter().enumerate() {
        let start = starts[i];
        let key = words[start..=c].join(" ");
        let key = key.trim_end_matches(':').trim().to_string();
        let end = colons
            .iter()
            .enumerate()
            .skip(i + 1)
            .find(|(j, _)| starts[*j] > c)
            .map_or(words.len(), |(j, _)| starts[j]);
        let value = words[c + 1..end].join(" ");
        if key_ok(&key) && value_ok(&value) {
            out.push((key, value));
        }
    }
    out
}

fn inside(b: &[f64; 4], outer: &[f64; 4]) -> bool {
    let (cx, cy) = (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    cx >= outer[0] && cx <= outer[0] + outer[2] && cy >= outer[1] && cy <= outer[1] + outer[3]
}

fn same_row(a: &[f64; 4], b: &[f64; 4]) -> bool {
    let top = a[1].max(b[1]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    bottom - top > 0.5 * a[3].min(b[3])
}

/// The value for a lone `Key:` line: to its right on the same row, else the line just below it.
fn value_for(line: &Line, lines: &[&Line]) -> Option<String> {
    let b = &line.bbox;
    let right = lines
        .iter()
        .filter(|l| l.page == line.page && !std::ptr::eq(**l, line))
        .filter(|l| same_row(&l.bbox, b) && l.bbox[0] >= b[0] + b[2] - 0.005)
        .min_by(|x, y| x.bbox[0].total_cmp(&y.bbox[0]));
    let below = || {
        lines
            .iter()
            .filter(|l| l.page == line.page && !std::ptr::eq(**l, line))
            .filter(|l| {
                let gap = l.bbox[1] - (b[1] + b[3]);
                gap >= -0.002 && gap <= 1.5 * b[3].max(0.005) && (l.bbox[0] - b[0]).abs() < 0.1
            })
            .min_by(|x, y| x.bbox[1].total_cmp(&y.bbox[1]))
    };
    let next = right.or_else(below)?;
    let text = next.text.trim();
    (!text.is_empty() && split_line(text).is_empty() && value_ok(text)).then(|| text.to_string())
}

/// The fields in a layout; `ocr` lines (a scan's, from Read scanned pages) are read beside the layout's own.
pub fn fields(layout: &Layout, ocr: &[Line]) -> Vec<Field> {
    let mut out = Vec::new();
    for p in &layout.pairs {
        out.push(Field {
            key: p.key.clone(),
            value: p.value.clone(),
            page: p.page,
            bbox: p.bbox,
            source: "pair",
            confidence: 0.9,
        });
    }
    for r in &layout.regions {
        let value = match r.label.as_str() {
            "checkbox_selected" => "yes",
            "checkbox_unselected" => "no",
            _ => continue,
        };
        let key = r.text.trim().trim_end_matches(':').trim();
        if key.is_empty() {
            continue;
        }
        out.push(Field {
            key: key.chars().take(MAX_KEY_CHARS * 2).collect(),
            value: value.into(),
            page: r.page,
            bbox: Some(r.bbox),
            source: "checkbox",
            confidence: 0.8,
        });
    }
    // lines outside tables (a table's "Total: 95.90" is the table's)
    let tables: Vec<(i64, [f64; 4])> = layout
        .regions
        .iter()
        .filter(|r| matches!(r.label.as_str(), "table" | "document_index"))
        .map(|r| (r.page, r.bbox))
        .chain(layout.tables.iter().map(|t| (t.page, t.bbox)))
        .collect();
    let lines: Vec<&Line> = layout
        .lines
        .iter()
        .chain(ocr.iter())
        .filter(|l| {
            !tables
                .iter()
                .any(|(p, b)| *p == l.page && inside(&l.bbox, b))
        })
        .collect();
    // a page with no lines of its own (a scan docling read by OCR, with no Read scanned pages before): its text
    // regions, each read as one line
    let with_lines: HashSet<i64> = lines.iter().map(|l| l.page).collect();
    let from_regions: Vec<Line> = layout
        .regions
        .iter()
        .filter(|r| !with_lines.contains(&r.page) && !r.furniture)
        .filter(|r| {
            matches!(
                r.label.as_str(),
                "text" | "list_item" | "key_value_region" | "form"
            )
        })
        .map(|r| Line {
            page: r.page,
            text: r.text.clone(),
            bbox: r.bbox,
        })
        .collect();
    for r in &from_regions {
        for (key, value) in split_line(&r.text) {
            if !value.is_empty() {
                out.push(Field {
                    key,
                    value,
                    page: r.page,
                    bbox: Some(r.bbox),
                    source: "region",
                    confidence: 0.6,
                });
            }
        }
    }
    for line in &lines {
        for (key, value) in split_line(&line.text) {
            if value.is_empty() {
                if let Some(v) = value_for(line, &lines) {
                    out.push(Field {
                        key,
                        value: v,
                        page: line.page,
                        bbox: Some(line.bbox),
                        source: "label",
                        confidence: 0.5,
                    });
                }
                continue;
            }
            out.push(Field {
                key,
                value,
                page: line.page,
                bbox: Some(line.bbox),
                source: "line",
                confidence: 0.7,
            });
        }
    }
    let mut seen = HashSet::new();
    out.retain(|f| seen.insert((f.page, f.key.to_lowercase(), f.value.to_lowercase())));
    out
}

/// OCR's pages (`doc.ocr`'s `pages`: `[{n, lines: [{text, box}]}]`) as lines.
pub fn ocr_lines(pages: Option<&Value>) -> Vec<Line> {
    let mut out = Vec::new();
    for p in pages.and_then(Value::as_array).into_iter().flatten() {
        let n = p.get("n").and_then(Value::as_i64).unwrap_or(1);
        for l in p
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = l.get("text").and_then(Value::as_str).unwrap_or("").trim();
            let b: Vec<f64> = l
                .get("box")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default();
            if text.is_empty() || b.len() != 4 {
                continue;
            }
            out.push(Line {
                page: n,
                text: text.to_string(),
                bbox: [b[0], b[1], b[2], b[3]],
            });
        }
    }
    out
}
