//! pytts/sqlconsole.py: read-only SQL over the catalogue, for the System page. Three locks, each
//! enough on its own: the file opened read-only, an authorizer that lets through only reading (no
//! writes, schema changes, ATTACH, PRAGMA, transactions or extensions), and a progress handler that
//! stops a query running too long. At most `max_rows` rows come back.

use std::time::Instant;

use fusion_config::path::{PurePath, resolve};
use fusion_config::{Env, PyError, Result};
use pycompat::{Dict, Py};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

use crate::sql::Conn;
use crate::store::{int, text};

pub const MAX_ROWS: i64 = 1000;
pub const TIMEOUT: f64 = 5.0;

/// Functions that write, sleep or reach outside the database.
const DENY_FUNCTIONS: [&str; 8] = [
    "load_extension",
    "readfile",
    "writefile",
    "edit",
    "fts3_tokenizer",
    "zipfile",
    "sqlar_compress",
    "sqlar_uncompress",
];

fn authorize(ctx: AuthContext<'_>) -> Authorization {
    match ctx.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => {
            Authorization::Allow
        }
        AuthAction::Function { function_name } => {
            if DENY_FUNCTIONS.contains(&pycompat::lower(function_name).as_str()) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }
        _ => Authorization::Deny,
    }
}

fn value_error(msg: impl Into<String>) -> PyError {
    PyError::new("ValueError", msg)
}

fn read_only(db_path: &str) -> Result<Conn> {
    let path = resolve(
        &PurePath::new(db_path)
            .expanduser(&Env::only(&["HOME"]))?
            .to_string(),
    )?;
    Conn::open(&format!("file:{path}?mode=ro"), 2.0, true)
}

/// `run(db_path, query, max_rows, timeout)`: {columns, rows, truncated, ms}; ValueError with
/// SQLite's words when the query is refused or fails.
pub fn run(db_path: &str, query: &str, max_rows: i64, timeout: f64) -> Result<Dict> {
    let q = pycompat::strip(pycompat::strip(query).trim_end_matches(';')).to_string();
    if q.is_empty() {
        return Err(value_error(
            "write a query, e.g. SELECT name, type FROM kg_entities LIMIT 20",
        ));
    }
    if q.contains(';') {
        return Err(value_error("one statement at a time"));
    }
    let mut conn = read_only(db_path)?;
    conn.raw
        .authorizer(Some(authorize))
        .map_err(crate::sql::error)?;
    let start = Instant::now();
    conn.raw
        .progress_handler(20000, Some(move || start.elapsed().as_secs_f64() > timeout))
        .map_err(crate::sql::error)?;
    let ms = || int((start.elapsed().as_secs_f64() * 1000.0).round_ties_even() as i64);
    let failed = |e: PyError| -> PyError {
        if e.kind == "sqlite3.OperationalError" {
            if e.message.contains("interrupted") {
                return value_error(format!(
                    "stopped after {} seconds: narrow it down or add a LIMIT",
                    pycompat::format_g(timeout)
                ));
            }
            return value_error(e.message);
        }
        if e.kind.starts_with("sqlite3.") && e.kind != "sqlite3.InterfaceError" {
            if e.message.contains("not authorized") || e.message.contains("prohibited") {
                return value_error("read-only: only SELECT (and WITH ... SELECT) runs here");
            }
            return value_error(e.message);
        }
        e
    };
    // the rows up to one past max_rows: one more there is "truncated"
    let limit = usize::try_from(max_rows.max(0))
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let (rows, _) = conn
        .run(&q, crate::sql::Params::Seq(&[]), Some(limit))
        .map_err(failed)?;
    let columns = match rows.first() {
        Some(r) => r.names.iter().map(|n| text(n)).collect(),
        None => columns_of(&conn, &q).map_err(failed)?,
    };
    let truncated = rows.len() as i64 > max_rows.max(0) && !rows.is_empty();
    let keep = if truncated {
        max_rows.max(0) as usize
    } else {
        rows.len()
    };
    let out: Vec<Py> = rows
        .into_iter()
        .take(keep)
        .map(|r| {
            Py::List(
                r.values
                    .into_iter()
                    .map(|v| match v {
                        Py::Bytes(b) => Py::Str(format!("<{} bytes>", b.len())),
                        other => other,
                    })
                    .collect(),
            )
        })
        .collect();
    Ok(crate::dict! {
        "columns" => Py::List(columns), "rows" => Py::List(out), "truncated" => Py::Bool(truncated), "ms" => ms(),
    })
}

/// The column names of a query that gave no rows (`cursor.description`).
fn columns_of(conn: &Conn, q: &str) -> Result<Vec<Py>> {
    let stmt = conn.raw.prepare(q).map_err(crate::sql::error)?;
    Ok(stmt.column_names().map(text).collect())
}

/// `tables(db_path)`: the tables and views (not the full-text ones) and their columns.
pub fn tables(db_path: &str) -> Result<Vec<Dict>> {
    let conn = read_only(db_path)?;
    let mut out = Vec::new();
    for r in conn.all(
        "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE \
         'sqlite_%' AND name NOT LIKE '%_fts%' ORDER BY name",
        &[],
    )? {
        let name = r.values[0].to_str();
        let cols: Vec<Py> = conn
            .all(&format!("PRAGMA table_info(\"{name}\")"), &[])?
            .into_iter()
            .map(|c| c.values[1].clone())
            .collect();
        out.push(crate::dict! {"name" => Py::Str(name), "columns" => Py::List(cols)});
    }
    Ok(out)
}
