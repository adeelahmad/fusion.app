//! `doc.records` (derive): a table's rows as records, one JSON object each: spreadsheets and CSV by their column
//! names, JSON lists and JSON Lines as they are. Kept as a JSON Lines file, for datasets, models and exports.
//!
//! `doc.embedded` (derive): the files kept inside a PDF (an invoice's data, a portfolio's documents), each an item
//! of its own.

use std::path::Path;

use calamine::{Reader, open_workbook_auto_from_rs};
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewResource, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use fusion_resources::model::kind_of_path;
use fusion_steps::meta::file_of;
use serde_json::{Map, Value, json};

use crate::read::{Format, ReadError, format_of};
use crate::steps::step_error;

/// The records of one table (a sheet, a CSV, a JSON file).
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
    /// Rows there were past the most taken.
    pub cut: bool,
}

/// Column names from a header row: empty ones by their place, repeated ones numbered.
fn columns(header: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, h) in header.iter().enumerate() {
        let base = match h.trim() {
            "" => format!("column {}", i + 1),
            h => h.to_string(),
        };
        let mut name = base.clone();
        let mut n = 1;
        while out.contains(&name) {
            n += 1;
            name = format!("{base} ({n})");
        }
        out.push(name);
    }
    out
}

fn table(name: Option<String>, mut rows: impl Iterator<Item = Vec<Value>>, most: usize) -> Table {
    let words = |r: &[Value]| -> Vec<String> {
        r.iter()
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                v => v.to_string(),
            })
            .collect()
    };
    let empty = |r: &[Value]| r.iter().all(|v| v.is_null() || v.as_str() == Some(""));
    let mut head = Vec::new();
    for r in rows.by_ref() {
        // (a title above the table has one filled cell; the header is the first row with more, or the only one)
        if !empty(&r) {
            head = words(&r);
            break;
        }
    }
    let mut cols = columns(&head);
    let mut out = Vec::new();
    let mut cut = false;
    for r in rows {
        if empty(&r) {
            continue;
        }
        if out.len() >= most {
            cut = true;
            break;
        }
        while cols.len() < r.len() {
            cols.push(format!("column {}", cols.len() + 1));
        }
        let mut m = Map::new();
        for (c, v) in cols.iter().zip(r) {
            if !v.is_null() && v.as_str() != Some("") {
                m.insert(c.clone(), v);
            }
        }
        out.push(Value::Object(m));
    }
    Table {
        name,
        columns: cols,
        rows: out,
        cut,
    }
}

/// CSV's rows (RFC 4180, and semicolons or tabs where the first line has more of them).
pub fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or_default();
    let sep = [',', ';', '\t']
        .into_iter()
        .rev()
        .max_by_key(|c| first.matches(*c).count())
        .unwrap_or(',');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                it.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            c if quoted => cell.push(c),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c if c == sep => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

fn json_table(text: &str, most: usize) -> Result<Table, ReadError> {
    let mut rows: Vec<Value> = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(a)) => a,
        // an object around one list ({"rows": [...]}) is that list
        Ok(Value::Object(o)) => match o.values().filter(|v| v.is_array()).count() {
            1 => o
                .values()
                .find_map(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            _ => vec![Value::Object(o)],
        },
        Ok(_) => {
            return Err(ReadError::unsupported(
                "this JSON file has no records in it",
            ));
        }
        Err(_) => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .enumerate()
            .map(|(i, l)| {
                serde_json::from_str(l).map_err(|e| {
                    ReadError::broken(format!("line {} isn't a JSON record: {e}", i + 1))
                })
            })
            .collect::<Result<_, _>>()?,
    };
    let cut = rows.len() > most;
    rows.truncate(most);
    let mut columns: Vec<String> = Vec::new();
    for r in &rows {
        for k in r.as_object().into_iter().flat_map(|o| o.keys()) {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
    }
    Ok(Table {
        name: None,
        columns,
        rows,
        cut,
    })
}

/// A file's tables.
pub fn tables(path: &Path, most: usize) -> Result<Vec<Table>, ReadError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let raw = || fusion_crypt::door::read(path).map_err(|e| ReadError::io(path, &e));
    if matches!(ext.as_str(), "json" | "jsonl" | "ndjson") {
        return Ok(vec![json_table(&crate::plain::decode(&raw()?).0, most)?]);
    }
    match format_of(path)? {
        Format::Csv => {
            let rows = csv_rows(&crate::plain::decode(&raw()?).0);
            let rows = rows
                .into_iter()
                .map(|r| r.into_iter().map(Value::String).collect());
            Ok(vec![table(None, rows, most)])
        }
        Format::Xlsx | Format::Ods => {
            let mut wb = open_workbook_auto_from_rs(std::io::Cursor::new(raw()?))
                .map_err(|e| ReadError::broken(format!("the spreadsheet doesn't read: {e}")))?;
            let mut out = Vec::new();
            for name in wb.sheet_names() {
                let Ok(range) = wb.worksheet_range(&name) else {
                    continue;
                };
                let t = table(
                    Some(name),
                    range.rows().map(|r| r.iter().map(value).collect()),
                    most,
                );
                if !t.rows.is_empty() {
                    out.push(t);
                }
            }
            Ok(out)
        }
        _ => Err(ReadError::unsupported(
            "records come from spreadsheets, CSV and JSON files",
        )),
    }
}

fn value(d: &calamine::Data) -> Value {
    match d {
        calamine::Data::Empty => Value::Null,
        calamine::Data::Bool(b) => json!(b),
        calamine::Data::Int(i) => json!(i),
        calamine::Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => json!(*f as i64),
        calamine::Data::Float(f) => json!(f),
        other => json!(crate::sheet::cell(other)),
    }
}

/// `doc.records`.
pub struct Records {
    spec: StepSpec,
}

impl Records {
    pub fn new() -> Records {
        Records {
            spec: StepSpec::new("doc.records", 1, Class::Cpu)
                .title("Rows as records")
                .doc(
                    "Reads a spreadsheet, CSV or JSON file as records: each row with its columns' names. Kept as a \
                     JSON Lines file, for datasets, models and exports.",
                )
                .group("take-in/document")
                .role(Role::Derive)
                .output(Port::new("records", PortType::Json).doc("the rows, each an object"))
                .accepts(Predicate::Kind {
                    any: vec!["document".into(), "other".into()],
                })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "rows": {"type": "integer", "minimum": 1, "maximum": 1_000_000, "default": 100_000,
                                 "title": "At most", "description": "Rows taken from each sheet."},
                        "sheet": {"type": "string", "title": "Sheet", "description": "One sheet by its name. Empty: all."}
                    }
                })),
        }
    }
}

impl Default for Records {
    fn default() -> Records {
        Records::new()
    }
}

#[async_trait::async_trait]
impl Step for Records {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this item has no file to read").with_kind("no file")
        })?;
        let most = ctx
            .params
            .get("rows")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(100_000);
        let sheet = ctx
            .params
            .get("sheet")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let mut found = tokio::task::spawn_blocking(move || tables(&path, most))
            .await
            .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
            .map_err(step_error)?;
        if let Some(s) = &sheet {
            found.retain(|t| t.name.as_ref().is_some_and(|n| &n.to_lowercase() == s));
            if found.is_empty() {
                return Err(StepError::permanent(
                    "this file has no sheet of that name with rows in it",
                ));
            }
        }
        let many = found.len() > 1;
        let mut lines = String::new();
        let mut rows = Vec::new();
        let mut about = Vec::new();
        for t in found {
            about.push(
                json!({"name": t.name, "columns": t.columns, "rows": t.rows.len(), "cut": t.cut}),
            );
            for mut r in t.rows {
                if many && let (Value::Object(m), Some(n)) = (&mut r, &t.name) {
                    m.entry("sheet").or_insert_with(|| json!(n));
                }
                lines.push_str(&r.to_string());
                lines.push('\n');
                rows.push(r);
            }
        }
        let file = ctx.work_dir.join("records.jsonl");
        std::fs::create_dir_all(&ctx.work_dir)
            .and_then(|()| std::fs::write(&file, &lines))
            .map_err(|e| StepError::transient(format!("can't write the records: {e}")))?;
        Ok(StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "records".into(),
                key: "rows".into(),
                file: Some(file),
                mime: Some("application/x-ndjson".into()),
                data: Some(json!({"tables": about, "rows": rows.len()})),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        }
        .value("records", Value::Array(rows)))
    }
}

/// `doc.embedded`.
pub struct Embedded {
    spec: StepSpec,
}

impl Embedded {
    pub fn new() -> Embedded {
        Embedded {
            spec: StepSpec::new("doc.embedded", 1, Class::Cpu)
                .title("Files inside a PDF")
                .doc(
                    "Takes out the files kept inside a PDF, such as an invoice's data or a portfolio's documents: \
                     each becomes an item of its own.",
                )
                .group("take-in/document")
                .role(Role::Derive)
                .output(Port::new("files", PortType::Json).doc("the files found (name, kind, size)"))
                .accepts(Predicate::Kind {
                    any: vec!["document".into()],
                }),
        }
    }
}

impl Default for Embedded {
    fn default() -> Embedded {
        Embedded::new()
    }
}

#[async_trait::async_trait]
impl Step for Embedded {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this document has no file to read").with_kind("no file")
        })?;
        let dir = ctx.work_dir.clone();
        let work = move || -> Result<Vec<(NewResource, Value)>, ReadError> {
            if !matches!(format_of(&path), Ok(Format::Pdf)) {
                return Ok(Vec::new());
            }
            let raw = std::fs::read(&path).map_err(|e| ReadError::io(&path, &e))?;
            // (most PDFs hold none, and one that doesn't open is told of by `doc.text`)
            let files = match raw.windows(14).any(|w| w == b"/EmbeddedFiles")
                || raw.windows(7).any(|w| w == b"/ObjStm")
            {
                true => anytopdf_pdf::read_embedded_files(&raw).unwrap_or_default(),
                false => Vec::new(),
            };
            let mut out = Vec::new();
            for (i, f) in files.into_iter().take(500).enumerate() {
                let name = crate::archives::file_name(&f.name);
                let to = dir.join(format!("in-{i:03}"));
                let file = to.join(&name);
                std::fs::create_dir_all(&to)
                    .and_then(|()| std::fs::write(&file, &f.bytes))
                    .map_err(|e| ReadError::io(&file, &e))?;
                let kind = kind_of_path(&file).as_str();
                let about = json!({"name": name, "kind": kind, "size": f.bytes.len()});
                out.push((
                    NewResource {
                        kind: kind.to_string(),
                        part: Some(format!("embedded:{i}")),
                        path: Some(file),
                        name: Some(name.clone()),
                        mime: fusion_reads::mime::guess_type(&name),
                        facts: Some(json!({"title": name})),
                    },
                    about,
                ));
            }
            Ok(out)
        };
        let found = tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
            .map_err(step_error)?;
        let (children, listed): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        Ok(StepOutputs {
            children,
            ..StepOutputs::default()
        }
        .value("files", json!(listed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_know_their_columns() {
        let rows =
            csv_rows("name;paid;note\r\nAda;10;\"said \"\"yes\"\"; twice\"\r\n;;\r\nBob;;\r\n");
        let t = table(
            None,
            rows.into_iter()
                .map(|r| r.into_iter().map(Value::String).collect()),
            10,
        );
        assert_eq!(t.columns, ["name", "paid", "note"]);
        assert_eq!(
            t.rows,
            [
                json!({"name": "Ada", "paid": "10", "note": "said \"yes\"; twice"}),
                json!({"name": "Bob"})
            ]
        );
        assert_eq!(
            columns(&["a".into(), "".into(), "a".into()]),
            ["a", "column 2", "a (2)"]
        );
    }

    #[test]
    fn json_lists_and_lines() {
        for text in [
            r#"[{"a": 1}, {"b": 2}]"#,
            r#"{"count": 2, "rows": [{"a": 1}, {"b": 2}]}"#,
            "{\"a\": 1}\n{\"b\": 2}\n",
        ] {
            let t = json_table(text, 10).unwrap();
            assert_eq!(t.columns, ["a", "b"], "{text}");
            assert_eq!(t.rows.len(), 2);
        }
        assert!(
            json_table("{\"a\": 1}\nnope", 10)
                .unwrap_err()
                .message
                .contains("line 2")
        );
        assert!(json_table("[1, 2, 3]", 2).unwrap().cut);
    }
}
