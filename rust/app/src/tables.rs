//! Examples from a table (`doc.records`' reader): a spreadsheet, CSV or JSON file of the library looked at, and its
//! rows put into a dataset's draft, the columns the person picked as what is asked and the answer. Each example says
//! which file it came from.

use std::path::PathBuf;
use std::sync::Arc;

use fusion_config::PyError;
use fusion_datasets::rows::Row;
use fusion_datasets::{edit, store};
use fusion_documents::records::{Table, tables};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::get_or_none;
use fusion_resources::model::Ref;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::dictionary::answer;

fn fail(kind: &'static str, message: &str) -> PyError {
    PyError::new(kind, message)
}

/// Rows taken from one sheet.
const MOST: usize = 50_000;

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    match route {
        "GET /api/resources/{id}/table" => Some(look(api, req)),
        "POST /api/datasets/{id}/table" => Some(take(api, req)),
        _ => None,
    }
}

/// The file of a resource on this computer: its number, its name and where it is.
pub(crate) fn file(api: &Arc<Api>, which: &str) -> Result<(i64, PathBuf), PyError> {
    let st = api.store()?;
    let here = fusion_resources::schema::here(&st)?;
    let found = fusion_resources::read::resolve(&st, &here, Ref::parse(which)?)?;
    let none = || fail("LookupError", "There's no such file in your library.");
    let id = found.resource_id.ok_or_else(none)?;
    let row = fusion_reads::db::one(
        &st,
        "SELECT path FROM resources WHERE id = ?",
        &[Py::Int(id.into())],
    )?
    .map(Py::Dict)
    .ok_or_else(none)?;
    match get_or_none(&row, "path") {
        Py::Str(p) if std::path::Path::new(p).is_file() => Ok((id, PathBuf::from(p))),
        _ => Err(fail(
            "FileNotFoundError",
            "This file isn't on this computer right now. Connect its disk, or bring it back from where it's kept, and try again.",
        )),
    }
}

fn read(path: &std::path::Path) -> Result<Vec<Table>, PyError> {
    tables(path, MOST).map_err(|e| fail("ValueError", &e.to_string()))
}

/// `GET /api/resources/{id}/table`: its sheets, their columns, and the first rows of each.
fn look(api: &Arc<Api>, req: &Request) -> Result<Reply, PyError> {
    let (_, path) = file(api, req.param("id"))?;
    let show = usize::try_from(req.int_query("rows", 5)?.clamp(0, 100)).unwrap_or(5);
    let sheets: Vec<Value> = read(&path)?
        .iter()
        .map(|t| {
            json!({"name": t.name, "columns": t.columns, "rows": t.rows.len(), "cut": t.cut,
                   "first": t.rows.iter().take(show).collect::<Vec<_>>()})
        })
        .collect();
    Ok(answer(&json!({"sheets": sheets})))
}

/// What a cell reads as.
fn words(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(v) => v.to_string(),
    }
}

/// `text` with each `{Column}` filled from the row; None when every column it names is empty there. Braces around
/// anything that isn't a column stay as they are.
pub fn fill(text: &str, row: &Map<String, Value>, columns: &[String]) -> Option<String> {
    let (mut out, mut rest) = (String::new(), text);
    let (mut named, mut full) = (0, 0);
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        // the longest name first: a column's own name may hold a brace
        let hit = columns
            .iter()
            .filter(|c| {
                after
                    .strip_prefix(c.as_str())
                    .is_some_and(|r| r.starts_with('}'))
            })
            .max_by_key(|c| c.len());
        match hit {
            Some(c) => {
                let w = words(row.get(c));
                named += 1;
                full += usize::from(!w.is_empty());
                out.push_str(&w);
                rest = &after[c.len() + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let out = out.trim().to_string();
    (!out.is_empty() && (named == 0 || full > 0)).then_some(out)
}

/// A column's bare name means that column (what the assistant sends); anything else is text for `fill`.
fn template(text: &str, columns: &[String]) -> String {
    let named = |c: &&String| c.trim() == text;
    let alike = |c: &&String| c.trim().to_lowercase() == text.to_lowercase();
    match columns
        .iter()
        .find(named)
        .or_else(|| columns.iter().find(alike))
    {
        Some(c) => format!("{{{c}}}"),
        None => text.to_string(),
    }
}

/// `POST /api/datasets/{id}/table` (`{resource, sheet?, input, output, kind?, state?}`): `input` and `output` are
/// a column's name, or text with `{Column}` in it. A row without both is left out, and counted.
fn take(api: &Arc<Api>, req: &Request) -> Result<Reply, PyError> {
    let b: Value = serde_json::from_slice(&req.body)
        .map_err(|_| fail("ValueError", "The request isn't JSON."))?;
    let text = |k: &str| b[k].as_str().map(str::trim).unwrap_or("");
    let (input, output) = (text("input"), text("output"));
    if input.is_empty() || output.is_empty() {
        return Err(fail(
            "ValueError",
            "Pick a column for what is asked, and one for the answer.",
        ));
    }
    let which = req.param("id");
    let d = store::find(&*api.store()?, which)?
        .ok_or_else(|| fail("LookupError", "There's no such dataset."))?;
    let (rid, path) = file(api, text("resource"))?;
    let sheet = text("sheet");
    let found = read(&path)?;
    let t = if sheet.is_empty() {
        found.first()
    } else {
        found.iter().find(|t| t.name.as_deref() == Some(sheet))
    }
    .ok_or_else(|| {
        fail(
            "LookupError",
            "This file has no sheet of that name with rows in it.",
        )
    })?;
    let kind = match text("kind") {
        "" => "pair",
        k => k,
    };
    let (input, output) = (template(input, &t.columns), template(output, &t.columns));
    let mut rows = Vec::new();
    for r in &t.rows {
        let Some(r) = r.as_object() else { continue };
        let filled = fill(&input, r, &t.columns).zip(fill(&output, r, &t.columns));
        if let Some((i, o)) = filled {
            rows.push((Row::new(kind, i, o), None));
        }
    }
    let empty = t.rows.len() - rows.len();
    if rows.is_empty() {
        return Err(fail(
            "ValueError",
            "No row has something in both. Pick other columns.",
        ));
    }
    let state = match text("state") {
        "" => store::KEPT,
        s => s,
    };
    let s = edit::add_from(&*api.store()?, &d, rows, "import", None, state, rid)?;
    Ok(answer(
        &json!({"version": s.version, "added": s.added, "already": s.members.len() - s.added, "empty": empty}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fill_the_text() {
        let columns: Vec<String> = ["Q", "Bed {m2}", "Note"].map(String::from).to_vec();
        let row = json!({"Q": " When? ", "Bed {m2}": 4, "Note": null});
        let row = row.as_object().cloned().unwrap_or_default();
        let f = |t: &str| fill(t, &row, &columns);
        assert_eq!(f("{Q}").as_deref(), Some("When?"));
        assert_eq!(
            f("{Q} ({Bed {m2}} m², {other})").as_deref(),
            Some("When? (4 m², {other})")
        );
        assert_eq!(f("Note: {Note}"), None, "nothing in the only column named");
        assert_eq!(f("always the same").as_deref(), Some("always the same"));
    }
    #[test]
    fn a_bare_column_name_is_that_column() {
        let columns: Vec<String> = ["Question", "Bed {m2}"].map(String::from).to_vec();
        assert_eq!(template("Question", &columns), "{Question}");
        assert_eq!(template("question", &columns), "{Question}");
        assert_eq!(template("Bed {m2}", &columns), "{Bed {m2}}");
        assert_eq!(template("Q: {Question}", &columns), "Q: {Question}");
        assert_eq!(template("always the same", &columns), "always the same");
    }
}
