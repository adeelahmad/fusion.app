//! A question to the catalogue as a CSV file: its columns as the question names them.

use fusion_catalogue::Store;
use fusion_reads::db;
use fusion_reads::graph::csv_row;
use pycompat::{Dict, Py};

use crate::Ctx;
use crate::out::Go;

/// Seconds since 1970 as a date anything reads.
pub const DAY: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', {}, 'unixepoch')";

/// `{day:m.dated}` in a question, spelled out.
fn spelled(sql: &str) -> String {
    let mut out = String::new();
    let mut rest = sql;
    while let Some((before, after)) = rest.split_once("{day:") {
        out.push_str(before);
        let (col, more) = after.split_once('}').unwrap_or((after, ""));
        out.push_str(&DAY.replace("{}", col));
        rest = more;
    }
    out + rest
}

pub fn has(st: &Store, table: &str) -> bool {
    db::one(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?",
        &[fusion_reads::py::s(table)],
    )
    .ok()
    .flatten()
    .is_some()
}

pub fn all(st: &Store, sql: &str, args: &[Py]) -> Go<Vec<Dict>> {
    Ok(db::all(st, &spelled(sql), args)?)
}

pub fn text(d: &Dict, k: &str) -> String {
    match db::at(d, k) {
        Py::Bytes(_) | Py::None => String::new(),
        v => v.to_str(),
    }
}

pub fn int(d: &Dict, k: &str) -> Option<i64> {
    db::i(db::at(d, k))
}

pub fn num(d: &Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(db::at(d, k))
}

pub fn row<const N: usize>(cells: [impl AsRef<str>; N]) -> Vec<String> {
    cells.iter().map(|c| c.as_ref().to_string()).collect()
}

/// Rows as a CSV file. It begins with a mark that says it's UTF-8, or Excel shows é as Ã©.
pub fn csv(rows: &[Vec<String>]) -> String {
    let mut out = String::from("\u{feff}");
    for r in rows {
        out.push_str(&csv_row(r));
    }
    out
}

/// A question's answer as `rel`, unless there's nothing. A column called `file` has a name in Fusion (`m3`) and gets
/// where that is in the export. Says how many rows it has.
pub fn table(c: &mut Ctx, rel: &str, sql: &str, args: &[Py]) -> Go<usize> {
    let rows = all(&c.st, sql, args)?;
    let Some(first) = rows.first() else {
        return Ok(0);
    };
    let names: Vec<String> = first.iter().map(|(k, _)| k.to_str()).collect();
    let mut out = vec![names.clone()];
    for r in &rows {
        out.push(
            names
                .iter()
                .map(|n| {
                    let v = text(r, n);
                    if n == "file" { c.place(&v) } else { v }
                })
                .collect(),
        );
    }
    c.out.put(rel, csv(&out))?;
    Ok(rows.len())
}
