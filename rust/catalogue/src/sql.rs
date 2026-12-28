//! Python's sqlite3 module as the catalogue code uses it, over rusqlite.
//!
//! - Transactions: the legacy control of Python 3.11 (isolation_level ""): `BEGIN` before an INSERT,
//!   UPDATE, DELETE or REPLACE (the first word after whitespace and comments) when none is open,
//!   nothing before anything else (a WITH ... INSERT runs on its own); a statement that fails leaves
//!   the transaction open; `executemany` begins one even for no rows; `executescript` commits first.
//! - Errors: the class from SQLite's result code as CPython maps it, and the module's own checks
//!   (a NUL in the SQL, a second statement, the number and the types of the parameters).
//! - Rows: `dict(row)` of an sqlite3.Row: each distinct name in order, with the value of the first
//!   column whose name matches it ignoring ASCII case.

use std::sync::Arc;
use std::time::Duration;

use fusion_config::{PyError, Result};
use num_traits::ToPrimitive;
use pycompat::{Dict, Py};
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use rusqlite::{Batch, Connection, OpenFlags, Statement};

/// An open connection, with Python's view of it.
pub struct Conn {
    pub raw: Connection,
}

/// One row as the cursor gives it.
#[derive(Debug, Clone)]
pub struct Row {
    pub names: Arc<[String]>,
    pub values: Vec<Py>,
}

/// What a statement did: `cursor.rowcount` (-1 for what isn't DML) and `cursor.lastrowid`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Done {
    pub rowcount: i64,
    pub lastrowid: i64,
}

/// The parameters of a statement: a sequence (`?`) or a dict (`:name`).
pub enum Params<'a> {
    Seq(&'a [Py]),
    Named(&'a [(&'a str, Py)]),
}

impl Row {
    /// `row[name]`: the first column with this name, ASCII case ignored.
    pub fn get(&self, name: &str) -> &Py {
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .map_or(&Py::None, |i| &self.values[i])
    }

    /// `dict(row)`.
    pub fn dict(&self) -> Dict {
        let mut d = Dict::new();
        for n in self.names.iter() {
            let key = Py::Str(n.clone());
            if d.get(&key).is_none() {
                d.insert(key, self.get(n).clone());
            }
        }
        d
    }
}

/// CPython's `get_exception_class`: the sqlite3 exception for an SQLite result code.
fn class_of(code: i32) -> &'static str {
    match code & 0xff {
        2 | 12 => "sqlite3.InternalError",
        1 | 3 | 4 | 5 | 6 | 8 | 9 | 10 | 13 | 14 | 15 | 16 | 17 => "sqlite3.OperationalError",
        11 => "sqlite3.DatabaseError",
        18 => "sqlite3.DataError",
        19 | 20 => "sqlite3.IntegrityError",
        21 | 25 => "sqlite3.InterfaceError",
        _ => "sqlite3.DatabaseError",
    }
}

pub fn programming(message: impl Into<String>) -> PyError {
    PyError::new("sqlite3.ProgrammingError", message)
}

pub fn operational(message: impl Into<String>) -> PyError {
    PyError::new("sqlite3.OperationalError", message)
}

/// A rusqlite error as the sqlite3 exception Python raises for it.
pub fn error(e: rusqlite::Error) -> PyError {
    match e {
        rusqlite::Error::SqliteFailure(f, msg) => {
            let text =
                msg.unwrap_or_else(|| rusqlite::ffi::code_to_str(f.extended_code).to_string());
            PyError::new(class_of(f.extended_code), text)
        }
        rusqlite::Error::MultipleStatement => {
            programming("You can only execute one statement at a time.")
        }
        rusqlite::Error::SqlInputError { error, msg, .. } => {
            PyError::new(class_of(error.extended_code), msg)
        }
        rusqlite::Error::UserFunctionError(_) => {
            operational("user-defined function raised exception")
        }
        other => operational(other.to_string()),
    }
}

/// The first word of the SQL after whitespace and comments (CPython's `lstrip_sql`), upper-cased.
fn first_word(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\x0c' | b'\n' | b'\r' => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i += 2;
            }
            _ => break,
        }
    }
    let rest = sql.get(i.min(sql.len())..).unwrap_or("");
    rest.chars()
        .take(7)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Python's `is_dml`: an INSERT, UPDATE, DELETE or REPLACE.
pub fn is_dml(sql: &str) -> bool {
    let w = first_word(sql);
    ["INSERT", "UPDATE", "DELETE", "REPLACE"]
        .iter()
        .any(|k| w.starts_with(k))
}

/// A Python value as an SQLite parameter (sqlite3's own adaptations).
fn bind_value(v: &Py, i: usize) -> Result<Value> {
    Ok(match v {
        Py::None => Value::Null,
        Py::Bool(b) => Value::Integer(i64::from(*b)),
        Py::Int(n) => Value::Integer(n.to_i64().ok_or_else(|| {
            PyError::new(
                "OverflowError",
                "Python int too large to convert to SQLite INTEGER",
            )
        })?),
        Py::Float(f) => Value::Real(*f),
        Py::Str(s) => Value::Text(s.clone()),
        Py::Bytes(b) => Value::Blob(b.clone()),
        Py::Date(d) => Value::Text(d.iso()),
        Py::DateTime(t) => Value::Text(t.iso(' ')),
        other => {
            return Err(programming(format!(
                "Error binding parameter {i}: type '{}' is not supported",
                other.type_name()
            )));
        }
    })
}

/// A column's value as Python gets it.
fn column(v: ValueRef<'_>, name: &str) -> Result<Py> {
    Ok(match v {
        ValueRef::Null => Py::None,
        ValueRef::Integer(i) => Py::Int(i.into()),
        ValueRef::Real(f) => Py::Float(f),
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(s) => Py::Str(s.to_string()),
            Err(_) => {
                return Err(operational(format!(
                    "Could not decode to UTF-8 column '{name}' with text '{}'",
                    String::from_utf8_lossy(t)
                )));
            }
        },
        ValueRef::Blob(b) => Py::Bytes(b.to_vec()),
    })
}

fn bind(stmt: &mut Statement<'_>, params: &Params<'_>) -> Result<()> {
    let wanted = stmt.parameter_count();
    match params {
        Params::Seq(values) => {
            if values.len() != wanted {
                return Err(programming(format!(
                    "Incorrect number of bindings supplied. The current statement uses {wanted}, \
                     and there are {} supplied.",
                    values.len()
                )));
            }
            for (i, v) in values.iter().enumerate() {
                let value = bind_value(v, i + 1)?;
                stmt.raw_bind_parameter(i + 1, ToSqlOutput::Owned(value))
                    .map_err(error)?;
            }
        }
        Params::Named(pairs) => {
            for i in 1..=wanted {
                let Some(name) = stmt.parameter_name(i).map(str::to_string) else {
                    return Err(programming(format!(
                        "Binding {i} has no name, but you supplied a dictionary (which has only names)."
                    )));
                };
                let bare = name.get(1..).unwrap_or("");
                let Some((_, v)) = pairs.iter().find(|(k, _)| *k == bare) else {
                    return Err(programming(format!(
                        "You did not supply a value for binding parameter {name}."
                    )));
                };
                let value = bind_value(v, i)?;
                stmt.raw_bind_parameter(i, ToSqlOutput::Owned(value))
                    .map_err(error)?;
            }
        }
    }
    Ok(())
}

/// The statement's column names (`cursor.description`).
fn names(stmt: &Statement<'_>) -> Arc<[String]> {
    stmt.column_names()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .into()
}

impl Conn {
    /// `sqlite3.connect(path, timeout=...)` (a URI when `uri`).
    pub fn open(path: &str, timeout: f64, uri: bool) -> Result<Conn> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if uri {
            flags |= OpenFlags::SQLITE_OPEN_URI;
        }
        let raw = fusion_db::open_with_flags(path, flags).map_err(error)?;
        raw.busy_timeout(Duration::from_millis((timeout * 1000.0).max(0.0) as u64))
            .map_err(error)?;
        Ok(Conn { raw })
    }

    /// Attaches another database as `name`, plain or locked.
    pub fn attach(&self, path: &str, name: &str) -> Result<()> {
        fusion_db::attach(&self.raw, path, name).map_err(error)
    }

    pub fn in_transaction(&self) -> bool {
        !self.raw.is_autocommit()
    }

    /// The first statement of `sql`, checked as Python checks it; None when there is none.
    fn prepare<'c>(&'c self, sql: &str) -> Result<Option<Statement<'c>>> {
        if sql.contains('\0') {
            return Err(programming("the query contains a null character"));
        }
        let mut batch = Batch::new(&self.raw, sql);
        let Some(first) = batch.next().map_err(error)? else {
            return Ok(None);
        };
        match batch.next() {
            Ok(None) => Ok(Some(first)),
            _ => Err(programming("You can only execute one statement at a time.")),
        }
    }

    fn begin_if_dml(&self, sql: &str) -> Result<bool> {
        let dml = is_dml(sql);
        if dml && self.raw.is_autocommit() {
            self.raw.execute_batch("BEGIN ").map_err(error)?;
        }
        Ok(dml)
    }

    /// `execute(sql, params)` and the rows it gives: all of them, or only the first (`limit`).
    pub fn run(
        &self,
        sql: &str,
        params: Params<'_>,
        limit: Option<usize>,
    ) -> Result<(Vec<Row>, Done)> {
        let Some(mut stmt) = self.prepare(sql)? else {
            return Ok((
                Vec::new(),
                Done {
                    rowcount: -1,
                    lastrowid: self.raw.last_insert_rowid(),
                },
            ));
        };
        let dml = self.begin_if_dml(sql)?;
        bind(&mut stmt, &params)?;
        let cols = names(&stmt);
        let mut out = Vec::new();
        {
            // (execute() steps once whatever is fetched: a DML statement runs to its end)
            let mut rows = stmt.raw_query();
            let mut stepped = false;
            loop {
                if stepped && limit.is_some_and(|n| out.len() >= n) {
                    break;
                }
                stepped = true;
                let Some(r) = rows.next().map_err(error)? else {
                    break;
                };
                if limit.is_some_and(|n| out.len() >= n) {
                    break;
                }
                let mut values = Vec::with_capacity(cols.len());
                for (i, name) in cols.iter().enumerate() {
                    values.push(column(r.get_ref(i).map_err(error)?, name)?);
                }
                out.push(Row {
                    names: cols.clone(),
                    values,
                });
            }
        }
        let done = Done {
            rowcount: if dml { self.raw.changes() as i64 } else { -1 },
            lastrowid: self.raw.last_insert_rowid(),
        };
        Ok((out, done))
    }

    /// `execute(sql, params)` for what it does.
    pub fn execute(&self, sql: &str, params: &[Py]) -> Result<Done> {
        self.run(sql, Params::Seq(params), Some(0)).map(|(_, d)| d)
    }

    /// `execute(sql, params).fetchall()`.
    pub fn all(&self, sql: &str, params: &[Py]) -> Result<Vec<Row>> {
        self.run(sql, Params::Seq(params), None).map(|(r, _)| r)
    }

    /// `execute(sql, params).fetchone()`.
    pub fn first(&self, sql: &str, params: &[Py]) -> Result<Option<Row>> {
        self.run(sql, Params::Seq(params), Some(1))
            .map(|(r, _)| r.into_iter().next())
    }

    /// `executemany(sql, rows)`: a transaction begun for DML even when there are no rows; the rows
    /// before one that fails stay written.
    pub fn executemany(&self, sql: &str, rows: &[Vec<Py>]) -> Result<Done> {
        let Some(mut stmt) = self.prepare(sql)? else {
            return Ok(Done {
                rowcount: -1,
                lastrowid: self.raw.last_insert_rowid(),
            });
        };
        if stmt.readonly() {
            return Err(programming(
                "executemany() can only execute DML statements.",
            ));
        }
        let dml = self.begin_if_dml(sql)?;
        let mut count = 0i64;
        for params in rows {
            bind(&mut stmt, &Params::Seq(params))?;
            let mut it = stmt.raw_query();
            if it.next().map_err(error)?.is_some() {
                return Err(programming(
                    "executemany() can only execute DML statements.",
                ));
            }
            drop(it);
            if dml {
                count += self.raw.changes() as i64;
            }
        }
        Ok(Done {
            rowcount: if dml { count } else { -1 },
            lastrowid: self.raw.last_insert_rowid(),
        })
    }

    /// `executescript(script)`: what was open committed first, then each statement on its own.
    pub fn executescript(&self, script: &str) -> Result<()> {
        if self.in_transaction() {
            self.raw.execute_batch("COMMIT").map_err(error)?;
        }
        let mut batch = Batch::new(&self.raw, script);
        while let Some(mut stmt) = batch.next().map_err(error)? {
            let mut rows = stmt.raw_query();
            while rows.next().map_err(error)?.is_some() {}
        }
        Ok(())
    }

    /// `commit()`: only when a transaction is open.
    pub fn commit(&self) -> Result<()> {
        if self.in_transaction() {
            self.raw.execute_batch("COMMIT").map_err(error)?;
        }
        Ok(())
    }

    /// `rollback()`: only when a transaction is open.
    pub fn rollback(&self) -> Result<()> {
        if self.in_transaction() {
            self.raw.execute_batch("ROLLBACK").map_err(error)?;
        }
        Ok(())
    }
}

/// `[dict(r) for r in rows]`.
pub fn dicts(rows: Vec<Row>) -> Vec<Dict> {
    rows.iter().map(Row::dict).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(i: i64) -> Py {
        Py::Int(i.into())
    }

    #[test]
    fn rows_as_python_dicts() {
        let c = Conn::open(":memory:", 5.0, false).unwrap();
        let rows = c
            .all(
                "SELECT 1 AS A, 2 AS a, 3 AS x, 4 AS X, 5 AS \"\u{e4}\", 6 AS \"\u{c4}\", 7 AS x",
                &[],
            )
            .unwrap();
        // each name once, in order; its value the first column of that name, ASCII case ignored
        let d = rows[0].dict();
        let got: Vec<(String, Py)> = d.iter().map(|(k, v)| (k.to_str(), v.clone())).collect();
        let want = [
            ("A", 1),
            ("a", 1),
            ("x", 3),
            ("X", 3),
            ("\u{e4}", 5),
            ("\u{c4}", 6),
        ];
        assert_eq!(
            got,
            want.iter()
                .map(|(k, v)| ((*k).to_string(), int(*v)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn which_statements_begin_a_transaction() {
        assert!(is_dml("  /* c */ insert INTO t VALUES (1)"));
        assert!(is_dml("-- c\nREPLACE INTO t VALUES (1)"));
        assert!(!is_dml(
            "WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x"
        ));
        assert!(!is_dml("SELECT 1"));
        assert!(!is_dml("CREATE TABLE u(a)"));
    }

    #[test]
    fn transactions_and_errors_as_python() {
        let c = Conn::open(":memory:", 5.0, false).unwrap();
        c.execute("CREATE TABLE t(a, b TEXT NOT NULL)", &[])
            .unwrap();
        assert!(!c.in_transaction());
        let e = c
            .execute("INSERT INTO t VALUES (?, 'x')", &[Py::List(vec![])])
            .unwrap_err();
        assert_eq!(
            (e.kind, c.in_transaction()),
            ("sqlite3.ProgrammingError", true)
        );
        c.rollback().unwrap();
        let e = c.execute("INSERT INTO nope VALUES (1)", &[]).unwrap_err();
        assert_eq!(
            (e.kind, c.in_transaction()),
            ("sqlite3.OperationalError", false)
        );
        c.executemany("UPDATE t SET a = ?", &[]).unwrap();
        assert!(c.in_transaction());
        c.rollback().unwrap();
        let e = c
            .executemany(
                "INSERT INTO t VALUES (?, ?)",
                &[vec![int(1), Py::Str("a".into())], vec![int(2), Py::None]],
            )
            .unwrap_err();
        assert_eq!(e.kind, "sqlite3.IntegrityError");
        assert_eq!(
            c.first("SELECT COUNT(*) AS n FROM t", &[])
                .unwrap()
                .unwrap()
                .values[0],
            int(1)
        );
        c.rollback().unwrap();
        c.execute(
            "WITH x AS (SELECT 1) INSERT INTO t SELECT 1, 'z' FROM x",
            &[],
        )
        .unwrap();
        assert!(!c.in_transaction());
        assert_eq!(
            c.first("SELECT 1; SELECT 2", &[]).unwrap_err().kind,
            "sqlite3.ProgrammingError"
        );
        assert!(c.all("", &[]).unwrap().is_empty() && c.all("-- x", &[]).unwrap().is_empty());
        let r = c
            .first("SELECT 1 AS A, 2 AS a, 3 AS x, 4 AS X", &[])
            .unwrap()
            .unwrap();
        assert_eq!(
            pycompat::Py::Dict(r.dict()).repr(),
            "{'A': 1, 'a': 1, 'x': 3, 'X': 3}"
        );
    }
}

/// A REAL as SQLite 3.45 turns it into text (`CAST(x AS TEXT)`, `x || ''`; its `%!.15g`): 15
/// significant digits rounded half up, trailing zeros dropped but a digit after the point kept,
/// exponent form below 1e-4 and from 1e15. The SQLite the app bundles (3.54) writes up to 17
/// digits; where the original keeps such a text (the seed of a replicated row's uid), the port
/// writes it this way, as the reference platform's Python does.
pub fn real_text(x: f64) -> String {
    if x.is_nan() {
        return String::new();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Inf" } else { "-Inf" }.into();
    }
    if x == 0.0 {
        return "0.0".into();
    }
    let sci = format!("{:.40e}", x.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut exp: i32 = exp.parse().unwrap_or(0);
    let all: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).collect();
    let mut d: Vec<u8> = all[..15].to_vec();
    if all[15] >= b'5' {
        let mut i = 14;
        loop {
            if d[i] < b'9' {
                d[i] += 1;
                break;
            }
            d[i] = b'0';
            if i == 0 {
                d.insert(0, b'1');
                d.pop();
                exp += 1;
                break;
            }
            i -= 1;
        }
    }
    while d.len() > 1 && d.last() == Some(&b'0') {
        d.pop();
    }
    let digits: String = d.iter().map(|c| *c as char).collect();
    let neg = if x < 0.0 { "-" } else { "" };
    if !(-4..15).contains(&exp) {
        let rest = if digits.len() > 1 { &digits[1..] } else { "0" };
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{neg}{}.{rest}e{sign}{:02}", &digits[..1], exp.abs())
    } else if exp >= 0 {
        let e = exp as usize;
        let int: String = (0..=e)
            .map(|i| digits.as_bytes().get(i).map_or('0', |c| *c as char))
            .collect();
        let frac = digits.get(e + 1..).unwrap_or("");
        format!("{neg}{int}.{}", if frac.is_empty() { "0" } else { frac })
    } else {
        format!("{neg}0.{}{digits}", "0".repeat((-exp - 1) as usize))
    }
}

#[cfg(test)]
mod real_text_tests {
    use super::real_text;

    #[test]
    fn as_sqlite_3_45_writes_them() {
        for (x, want) in [
            (1e15, "1.0e+15"),
            (1e16, "1.0e+16"),
            (1.5e-5, "1.5e-05"),
            (0.0001, "0.0001"),
            (0.000_123_456_789_012_345_67, "0.000123456789012346"),
            (123_456_789_012_345_678.0, "1.23456789012346e+17"),
            (-2.5, "-2.5"),
            (100.0, "100.0"),
            (0.0, "0.0"),
            (-0.0, "0.0"),
            (1e100, "1.0e+100"),
            (f64::MAX, "1.79769313486232e+308"),
            (5e-324, "4.94065645841247e-324"),
            (999_999_999_999_999.9, "1.0e+15"),
            (0.1 + 0.2, "0.3"),
            (1_700_000_000.0, "1700000000.0"),
            (1_764_477_123.456_789_5, "1764477123.45679"),
        ] {
            assert_eq!(real_text(x), want, "{x:?}");
        }
    }
}
