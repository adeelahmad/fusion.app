//! Tables (`doc.tables`): each table the layout found, as rows, CSV and Markdown.

use serde_json::{Value, json};

use crate::model::{Layout, Table};
use crate::order::table_markdown;

/// A table as CSV (RFC 4180: quoted where a cell has a comma, a quote or a line break).
pub fn csv(t: &Table) -> String {
    let cols = t.rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = String::new();
    for row in &t.rows {
        let mut cells: Vec<String> = row
            .iter()
            .map(|c| {
                if c.contains([',', '"', '\n', '\r']) {
                    format!("\"{}\"", c.replace('"', "\"\""))
                } else {
                    c.clone()
                }
            })
            .collect();
        cells.resize(cols, String::new());
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

/// What a table is called in a list: its caption, else its first row.
pub fn name(t: &Table, n: usize) -> String {
    let size = format!(
        "{} x {}",
        t.rows.len(),
        t.rows.iter().map(Vec::len).max().unwrap_or(0)
    );
    let first = t
        .rows
        .first()
        .map(|r| {
            r.iter()
                .filter(|c| !c.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let what = if !t.caption.is_empty() {
        t.caption.clone()
    } else if !first.is_empty() {
        first
    } else {
        format!("Table {n}")
    };
    let what: String = what.chars().take(120).collect();
    format!("{what} ({size})")
}

/// The tables with something in them, each as `{n, page, box, caption, label, header_rows, rows, csv, markdown}`.
pub fn tables(layout: &Layout) -> Vec<Value> {
    layout
        .tables
        .iter()
        .filter(|t| t.rows.iter().flatten().any(|c| !c.is_empty()))
        .enumerate()
        .map(|(i, t)| {
            json!({
                "n": i + 1,
                "page": t.page,
                "box": t.bbox,
                "caption": t.caption,
                "label": name(t, i + 1),
                "header_rows": t.header_rows,
                "rows": t.rows,
                "csv": csv(t),
                "markdown": table_markdown(t),
            })
        })
        .collect()
}
