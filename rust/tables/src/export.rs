//! What's on the screen as a file to take away: CSV, JSON, a line of JSON for each row, SQLite, or a page of its own that
//! opens in any browser and needs nothing else.

use std::io::{BufWriter, Write};
use std::path::Path;

use rusqlite::types::Value as Cell;
use serde_json::{Map, Value, json};

use crate::browse::sql_of;
use crate::source::{Args, Source, shown};
use crate::{Ask, Error, Result, quoted};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    Lines,
    Sqlite,
    Page,
}

impl Format {
    pub fn of(name: &str) -> Option<Format> {
        Some(match name {
            "csv" => Format::Csv,
            "json" => Format::Json,
            "ndjson" | "jsonl" => Format::Lines,
            "sqlite" | "db" => Format::Sqlite,
            "html" | "page" => Format::Page,
            _ => return None,
        })
    }

    pub fn ending(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Lines => "ndjson",
            Format::Sqlite => "db",
            Format::Page => "html",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Csv => "text/csv; charset=utf-8",
            Format::Json => "application/json",
            Format::Lines => "application/x-ndjson",
            Format::Sqlite => "application/vnd.sqlite3",
            Format::Page => "text/html; charset=utf-8",
        }
    }
}

/// What's written out: a table as it's filtered and sorted, or the answer to a query.
pub enum What<'a> {
    Table(&'a Ask),
    Query(&'a str, &'a Map<String, Value>),
}

/// What a page says about itself.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub title: String,
    pub text: String,
    /// Where the rows are from, and what others may do with them.
    pub source: String,
    pub licence: String,
}

/// A page holds its rows itself, so it can't have more than a browser is comfortable with.
pub const PAGE_ROWS: usize = 50_000;

/// A cell that a spreadsheet would run as a formula is written so that it shows as what it says.
fn plain(t: String) -> String {
    let formula = t.starts_with(['=', '@', '\t', '\r'])
        || (t.starts_with(['+', '-']) && t.parse::<f64>().is_err());
    if formula { format!("'{t}") } else { t }
}

/// Writes it to `to` (a new file) and says how many rows there are.
pub fn write(
    s: &Source,
    what: &What<'_>,
    format: Format,
    about: &About,
    to: &Path,
) -> Result<usize> {
    let (sql, args, outside, name) = match what {
        What::Table(a) => {
            let t = s.table(&a.table)?;
            let (sql, args) = sql_of(&t, a)?;
            (sql, Args::Placed(args), false, t.name)
        }
        What::Query(q, p) => (
            (*q).to_string(),
            Args::Named((*p).clone()),
            true,
            "answer".to_string(),
        ),
    };
    let mut n = 0;
    match format {
        Format::Csv => {
            let mut out = csv::Writer::from_path(to).map_err(|e| Error(e.to_string()))?;
            let bad = |e: csv::Error| Error(e.to_string());
            let columns = s.run(&sql, &args, outside, &mut |c, r| {
                if n == 0 {
                    out.write_record(c).map_err(bad)?;
                }
                n += 1;
                out.write_record(r.iter().map(|v| match shown(v) {
                    Value::Null => String::new(),
                    Value::String(t) => plain(t),
                    v => v.to_string(),
                }))
                .map_err(bad)?;
                Ok(true)
            })?;
            if n == 0 {
                out.write_record(&columns).map_err(bad)?;
            }
            out.flush()?;
        }
        Format::Json | Format::Lines => {
            let mut out = BufWriter::new(std::fs::File::create(to)?);
            let list = format == Format::Json;
            if list {
                out.write_all(b"[")?;
            }
            s.run(&sql, &args, outside, &mut |c, r| {
                if list {
                    out.write_all(if n == 0 { b"\n" } else { b",\n" })?;
                }
                n += 1;
                let row: Map<String, Value> = c.iter().cloned().zip(r.iter().map(shown)).collect();
                serde_json::to_writer(&mut out, &row).map_err(|e| Error(e.to_string()))?;
                if !list {
                    out.write_all(b"\n")?;
                }
                Ok(true)
            })?;
            if list {
                out.write_all(b"\n]\n")?;
            }
            out.flush()?;
        }
        Format::Sqlite => {
            let mut db = fusion_db::open_plain(to)?;
            let tx = db.transaction()?;
            let mut held: Vec<Vec<Cell>> = Vec::new();
            let mut made = false;
            let mut put = |c: &[String], rows: &mut Vec<Vec<Cell>>| -> Result<()> {
                if !made {
                    made = true;
                    let list: Vec<String> = c.iter().map(|c| quoted(c)).collect();
                    tx.execute_batch(&format!(
                        "CREATE TABLE {} ({})",
                        quoted(&name),
                        list.join(", ")
                    ))?;
                }
                let mut st = tx.prepare_cached(&format!(
                    "INSERT INTO {} VALUES ({})",
                    quoted(&name),
                    vec!["?"; c.len()].join(", ")
                ))?;
                for r in rows.drain(..) {
                    st.execute(rusqlite::params_from_iter(r))?;
                }
                Ok(())
            };
            let columns = s.run(&sql, &args, outside, &mut |c, r| {
                n += 1;
                held.push(r);
                if held.len() >= 1000 {
                    put(c, &mut held)?;
                }
                Ok(true)
            })?;
            put(&columns, &mut held)?;
            tx.commit()?;
        }
        Format::Page => {
            let mut rows: Vec<Vec<Value>> = Vec::new();
            let mut cut = false;
            let columns = s.run(&sql, &args, outside, &mut |_, r| {
                cut = rows.len() == PAGE_ROWS;
                if !cut {
                    rows.push(r.iter().map(shown).collect());
                }
                Ok(!cut)
            })?;
            if cut {
                return Err(Error(format!(
                    "A page holds {PAGE_ROWS} rows at most. Filter the table first, or save it as CSV or SQLite."
                )));
            }
            n = rows.len();
            std::fs::write(to, page(about, &columns, &rows))?;
        }
    }
    Ok(n)
}

fn escaped(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(a: &About, columns: &[String], rows: &[Vec<Value>]) -> String {
    // (`<` never closes the script it's in)
    let data = json!({"columns": columns, "rows": rows})
        .to_string()
        .replace('<', "\\u003c");
    let line = |label: &str, t: &str| {
        if t.trim().is_empty() {
            String::new()
        } else {
            format!("<span>{label}: {}</span>", escaped(t.trim()))
        }
    };
    let text = if a.text.trim().is_empty() {
        String::new()
    } else {
        format!("<p>{}</p>", escaped(a.text.trim()))
    };
    include_str!("page.html")
        .replace("{{title}}", &escaped(&a.title))
        .replace("{{text}}", &text)
        .replace("{{source}}", &line("Source", &a.source))
        .replace("{{licence}}", &line("Licence", &a.licence))
        .replace("{{data}}", &data)
}
