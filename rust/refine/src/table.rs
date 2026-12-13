//! A dataset version as a table, and a table back as rows (ADR-056). Pure: no catalogue, no OpenRefine.
//!
//! - **Out:** one line a member: `row` (the row's digest: how an edited line finds the row it came from), `kind`,
//!   `split`, `state`, `input`, `output`, a `data.<key>` column for every top-level key of `data` that holds text,
//!   a number or true/false (so OpenRefine's facets and clustering reach them), and `data` (the rest of `data` as
//!   JSON, empty when there's no rest). The masks (`pii`) stay behind: the masked text is in the table, the spans
//!   are worked out again on the way back.
//! - **Back:** every line is a row of the new version. A line whose `row` names a row of the version opened starts
//!   from it (its kind, split, state); a line without one is a new row (kind, input and output needed). Columns the
//!   owner added go into `data` as text. A row's masks: a field left as it was keeps its spans; a field that changed
//!   is masked again (names, numbers, addresses put back by hand are masked again; masks already there are kept and
//!   listed), so nothing unmasked gets into a dataset through an edit.

use std::collections::{BTreeSet, HashMap};

use fusion_datasets::mask::MaskSpan;
use fusion_datasets::rows::{Row, SPLITS};
use fusion_datasets::store::{DROPPED, KEPT, REVIEW};
use serde_json::{Map, Value};

/// The column naming the row a line came from.
pub const ROW: &str = "row";
/// The columns every table has, in order (then the `data.<key>` columns, then `data`).
pub const FIXED: [&str; 6] = [ROW, "kind", "split", "state", "input", "output"];
/// The column with the rest of `data`, as JSON.
pub const DATA: &str = "data";
/// The prefix of a column holding one key of `data`.
pub const DATA_PREFIX: &str = "data.";

/// A member of a version, as the table needs it (from `fusion_datasets::store::members`' JSON).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub digest: String,
    pub kind: String,
    pub split: String,
    pub state: String,
    pub input: String,
    pub output: String,
    pub data: Map<String, Value>,
    pub pii: Vec<MaskSpan>,
}

impl Member {
    /// From a member's JSON as the datasets store gives it.
    pub fn from_json(v: &Value) -> Member {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Member {
            digest: s("digest"),
            kind: s("kind"),
            split: s("split"),
            state: s("state"),
            input: s("input"),
            output: s("output"),
            data: v
                .get("data")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            pii: v
                .get("pii")
                .cloned()
                .and_then(|p| serde_json::from_value(p).ok())
                .unwrap_or_default(),
        }
    }

    /// Its row (what its digest is taken over).
    pub fn row(&self) -> Row {
        Row {
            kind: self.kind.clone(),
            input: self.input.clone(),
            output: self.output.clone(),
            data: Value::Object(self.data.clone()),
            pii: self.pii.clone(),
        }
    }
}

fn scalar(v: &Value) -> bool {
    matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

fn cell_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The `data` keys that get a column of their own: those holding a scalar in every row that has them (a key with an
/// object or a list anywhere stays in `data`), in the order first seen.
pub fn data_columns(members: &[Member]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    let mut not: BTreeSet<String> = BTreeSet::new();
    for m in members {
        for (k, v) in &m.data {
            if v.is_null() {
                continue;
            }
            if !scalar(v) {
                not.insert(k.clone());
            } else if !order.contains(k) {
                order.push(k.clone());
            }
        }
    }
    order.retain(|k| !not.contains(k));
    order
}

/// The table: its header, then a line a member.
pub fn to_csv(members: &[Member]) -> Result<String, String> {
    let keys = data_columns(members);
    let mut w = csv::WriterBuilder::new()
        .quote_style(csv::QuoteStyle::Necessary)
        .from_writer(Vec::new());
    let mut header: Vec<String> = FIXED.iter().map(|s| s.to_string()).collect();
    header.extend(keys.iter().map(|k| format!("{DATA_PREFIX}{k}")));
    header.push(DATA.into());
    w.write_record(&header).map_err(|e| e.to_string())?;
    for m in members {
        let mut line = vec![
            m.digest.clone(),
            m.kind.clone(),
            m.split.clone(),
            m.state.clone(),
            m.input.clone(),
            m.output.clone(),
        ];
        let mut rest = m.data.clone();
        for k in &keys {
            line.push(rest.remove(k).map(|v| cell_of(&v)).unwrap_or_default());
        }
        line.push(if rest.is_empty() {
            String::new()
        } else {
            Value::Object(rest).to_string()
        });
        w.write_record(&line).map_err(|e| e.to_string())?;
    }
    let bytes = w.into_inner().map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// A line of the table brought back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    /// The row it came from (its digest), when it names one of the version's.
    pub from: Option<String>,
    pub kind: String,
    pub split: String,
    pub state: String,
    pub input: String,
    pub output: String,
    pub data: Map<String, Value>,
}

/// A cell typed as the row's value was: a number stays a number, true/false a boolean, when the cell still reads so.
fn typed(cell: &str, was: Option<&Value>) -> Value {
    match was {
        Some(Value::Number(_)) => {
            if let Ok(n) = cell.trim().parse::<i64>() {
                return Value::from(n);
            }
            if let Some(n) = cell
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
            {
                return Value::Number(n);
            }
            Value::String(cell.to_string())
        }
        Some(Value::Bool(_)) => match cell.trim().to_ascii_lowercase().as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(cell.to_string()),
        },
        _ => Value::String(cell.to_string()),
    }
}

/// The table read back (`originals` by digest: the version's members). Errors name the line.
pub fn from_csv(text: &str, originals: &HashMap<String, Member>) -> Result<Vec<Edited>, String> {
    let mut r = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(text.as_bytes());
    let header: Vec<String> = r
        .headers()
        .map_err(|e| format!("the table's header: {e}"))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let at = |name: &str| header.iter().position(|h| h == name);
    let (Some(ci), Some(co)) = (at("input"), at("output")) else {
        return Err(
            "the table needs its input and output columns (renamed or removed in OpenRefine?)"
                .into(),
        );
    };
    let (c_row, c_kind, c_split, c_state, c_data) =
        (at(ROW), at("kind"), at("split"), at("state"), at(DATA));
    let mut out = Vec::new();
    for (n, rec) in r.records().enumerate() {
        let line = n + 2;
        let rec = rec.map_err(|e| format!("line {line}: {e}"))?;
        let cell = |c: Option<usize>| c.and_then(|c| rec.get(c)).unwrap_or("").to_string();
        let from = Some(cell(c_row).trim().to_string()).filter(|s| !s.is_empty());
        let orig = from.as_ref().and_then(|d| originals.get(d));
        let from = orig.map(|o| o.digest.clone());
        let mut kind = cell(c_kind).trim().to_string();
        if kind.is_empty() {
            kind = orig.map(|o| o.kind.clone()).unwrap_or_default();
        }
        if kind.is_empty() {
            return Err(format!(
                "line {line}: a new row needs its kind (pair, passage, ...)"
            ));
        }
        let mut split = cell(c_split).trim().to_ascii_lowercase();
        if split.is_empty() {
            split = orig.map_or_else(|| "train".to_string(), |o| o.split.clone());
        }
        if !SPLITS.contains(&split.as_str()) {
            return Err(format!(
                "line {line}: split '{split}' isn't one of train, validation, test"
            ));
        }
        let mut state = cell(c_state).trim().to_ascii_lowercase();
        if state.is_empty() {
            state = orig.map_or_else(|| KEPT.to_string(), |o| o.state.clone());
        }
        if ![KEPT, REVIEW, DROPPED].contains(&state.as_str()) {
            return Err(format!(
                "line {line}: state '{state}' isn't one of kept, review, dropped"
            ));
        }
        // data: the `data` column's JSON (or the row's own rest when the column's gone), then the key columns
        let mut data = match c_data {
            Some(_) => {
                let raw = cell(c_data);
                if raw.trim().is_empty() {
                    Map::new()
                } else {
                    match serde_json::from_str::<Value>(&raw) {
                        Ok(Value::Object(m)) => m,
                        Ok(_) | Err(_) => {
                            return Err(format!(
                                "line {line}: the data column isn't a JSON object"
                            ));
                        }
                    }
                }
            }
            None => orig
                .map(|o| {
                    o.data
                        .iter()
                        .filter(|(_, v)| !scalar(v))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default(),
        };
        for (c, h) in header.iter().enumerate() {
            if FIXED.contains(&h.as_str()) || h == DATA || h.is_empty() {
                continue;
            }
            let v = rec.get(c).unwrap_or("");
            let key = h.strip_prefix(DATA_PREFIX).unwrap_or(h);
            if v.is_empty() {
                data.remove(key);
                continue;
            }
            let was = orig.and_then(|o| o.data.get(key));
            data.insert(key.to_string(), typed(v, was));
        }
        out.push(Edited {
            from,
            kind,
            split,
            state,
            input: cell(Some(ci)),
            output: cell(Some(co)),
            data,
        });
    }
    Ok(out)
}

/// Masks text in a field: (the masked text, every mask's span), as `fusion_datasets::mask::Masker::mask` does.
pub type MaskFn<'a> = dyn Fn(&str, &str) -> (String, Vec<MaskSpan>) + 'a;

/// The row a line makes: fields left as they were keep their masks' spans, fields that changed are masked again.
/// Whether anything was masked that wasn't before comes back too (the count of new masks).
pub fn rebuild(e: &Edited, orig: Option<&Member>, mask: &MaskFn<'_>) -> (Row, usize) {
    let spans_of = |field: &str| -> Vec<MaskSpan> {
        orig.map(|o| o.pii.iter().filter(|s| s.field == field).cloned().collect())
            .unwrap_or_default()
    };
    let mut pii: Vec<MaskSpan> = Vec::new();
    let mut fresh = 0usize;
    let mut field = |name: &str, now: &str, was: Option<&str>| -> String {
        if was == Some(now) {
            pii.extend(spans_of(name));
            return now.to_string();
        }
        let (masked, spans) = mask(name, now);
        fresh += spans.iter().filter(|s| s.rule != "mask").count();
        pii.extend(spans);
        masked
    };
    let input = field("input", &e.input, orig.map(|o| o.input.as_str()));
    let output = field("output", &e.output, orig.map(|o| o.output.as_str()));
    let mut data = e.data.clone();
    for (k, v) in data.iter_mut() {
        if let Value::String(s) = v {
            let name = format!("{DATA_PREFIX}{k}");
            let was = orig
                .and_then(|o| o.data.get(k))
                .and_then(Value::as_str)
                .map(str::to_string);
            *s = field(&name, s, was.as_deref());
        }
    }
    // spans of data keys that aren't strings (or were nested) carry over when their value didn't change
    if let Some(o) = orig {
        for s in &o.pii {
            if let Some(k) = s.field.strip_prefix(DATA_PREFIX) {
                let still = data
                    .get(k)
                    .is_some_and(|v| !v.is_string() && o.data.get(k) == Some(v));
                if still {
                    pii.push(s.clone());
                }
            }
        }
    }
    pii.sort_by(|a, b| (a.field.as_str(), a.start).cmp(&(b.field.as_str(), b.start)));
    pii.dedup();
    (
        Row {
            kind: e.kind.clone(),
            input,
            output,
            data: Value::Object(data),
            pii,
        },
        fresh,
    )
}

/// Rows a script gave back (`[{row, kind, split, state, input, output, data}]`), read as table lines are: `row`
/// names the row it came from; missing fields come from that row.
pub fn from_json(
    rows: &[Value],
    originals: &HashMap<String, Member>,
) -> Result<Vec<Edited>, String> {
    let mut out = Vec::new();
    for (n, v) in rows.iter().enumerate() {
        let at = n + 1;
        let o = v
            .as_object()
            .ok_or_else(|| format!("row {at}: a row is an object"))?;
        let s = |k: &str| -> Result<Option<String>, String> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(x)) => Ok(Some(x.clone())),
                Some(_) => Err(format!("row {at}: {k} is text")),
            }
        };
        let orig = s(ROW)?
            .or(s("digest")?)
            .and_then(|d| originals.get(d.trim()));
        let kind = s("kind")?
            .filter(|k| !k.trim().is_empty())
            .or_else(|| orig.map(|o| o.kind.clone()))
            .ok_or_else(|| format!("row {at}: a new row needs its kind"))?;
        let split = s("split")?
            .map(|x| x.trim().to_ascii_lowercase())
            .or_else(|| orig.map(|o| o.split.clone()))
            .unwrap_or_else(|| "train".into());
        if !SPLITS.contains(&split.as_str()) {
            return Err(format!(
                "row {at}: split '{split}' isn't one of train, validation, test"
            ));
        }
        let state = s("state")?
            .map(|x| x.trim().to_ascii_lowercase())
            .or_else(|| orig.map(|o| o.state.clone()))
            .unwrap_or_else(|| KEPT.into());
        if ![KEPT, REVIEW, DROPPED].contains(&state.as_str()) {
            return Err(format!(
                "row {at}: state '{state}' isn't one of kept, review, dropped"
            ));
        }
        let data = match o.get("data") {
            None => orig.map(|o| o.data.clone()).unwrap_or_default(),
            Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(format!("row {at}: data is an object")),
        };
        out.push(Edited {
            from: orig.map(|o| o.digest.clone()),
            kind,
            split,
            state,
            input: s("input")?
                .or_else(|| orig.map(|o| o.input.clone()))
                .unwrap_or_default(),
            output: s("output")?
                .or_else(|| orig.map(|o| o.output.clone()))
                .unwrap_or_default(),
            data,
        });
    }
    Ok(out)
}

/// A member as a script sees it (no masks' spans: they're worked out again).
pub fn to_json(m: &Member) -> Value {
    serde_json::json!({
        ROW: m.digest, "kind": m.kind, "split": m.split, "state": m.state,
        "input": m.input, "output": m.output, "data": m.data,
    })
}
