//! Where tables come from, and the guard on what a query may do.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{Value as Cell, ValueRef};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::{Error, Page, Result, library, quoted};

/// How long a query may take.
pub const PATIENCE: Duration = Duration::from_secs(20);
/// The longest text or blob a query may make.
const LONGEST: i32 = 64 << 20;

/// One sheet of a spreadsheet, or a CSV: rows are JSON objects by column.
pub struct Sheet {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Part of what names a row.
    pub key: bool,
    /// The table and column its values are found in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Table {
    pub name: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub about: String,
    pub columns: Vec<Column>,
}

pub struct Source {
    conn: Connection,
    /// SQL from outside is running.
    guarded: Arc<AtomicBool>,
    until: Arc<Mutex<Option<Instant>>>,
    /// How long a query may take.
    patience: std::cell::Cell<Duration>,
    /// The library's tables; empty for a file.
    known: Vec<Table>,
}

/// What a query from outside may touch.
struct Guard {
    /// The library: the tables it shows, and the views behind them, whose names nobody can guess.
    library: Option<(HashSet<String>, HashSet<String>)>,
    /// The catalogue's tables those views are made of.
    under: HashSet<String>,
}

impl Guard {
    fn allows(&self, c: &AuthContext<'_>) -> bool {
        match c.action {
            AuthAction::Select | AuthAction::Recursive => true,
            AuthAction::Function { function_name } => {
                let f = function_name.to_ascii_lowercase();
                // (they load code or change how SQLite works)
                !matches!(f.as_str(), "load_extension" | "fts3_tokenizer")
                    && !f.starts_with("sqlcipher")
            }
            AuthAction::Read {
                table_name,
                column_name,
            } => match &self.library {
                None => true,
                Some((shown, behind)) => {
                    // SQLite says which view is reading by the name it has in the query. A query can call a part of
                    // its own anything (`WITH recordings AS (…)`), so only the hidden names count.
                    c.accessor.is_some_and(|a| behind.contains(a))
                        || matches!(table_name, "json_each" | "json_tree")
                        // (once more for a table no column of is needed, without saying who asks: `count(*)` over a
                        // view. All it can tell is how many rows there are)
                        || (column_name.is_empty() && self.under.contains(table_name))
                        || (c.database_name == Some("temp")
                            && (shown.contains(table_name) || behind.contains(table_name)))
                }
            },
            _ => false,
        }
    }
}

impl Source {
    fn new(mut conn: Connection, known: Vec<Table>, behind: HashSet<String>) -> Result<Source> {
        let guarded = Arc::new(AtomicBool::new(false));
        let until: Arc<Mutex<Option<Instant>>> = Arc::default();
        let guard = Guard {
            library: (!known.is_empty())
                .then(|| (known.iter().map(|t| t.name.clone()).collect(), behind)),
            under: library::under(),
        };
        let on = guarded.clone();
        conn.authorizer(Some(move |c: AuthContext<'_>| {
            if !on.load(Ordering::SeqCst) || guard.allows(&c) {
                Authorization::Allow
            } else {
                Authorization::Deny
            }
        }))?;
        let end = until.clone();
        conn.progress_handler(
            10_000,
            Some(move || {
                end.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some_and(|t| Instant::now() > t)
            }),
        )?;
        conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, LONGEST)?;
        // what a stranger's file has in its views and triggers can't call anything that isn't harmless
        conn.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;")?;
        Ok(Source {
            conn,
            guarded,
            until,
            patience: std::cell::Cell::new(PATIENCE),
            known,
        })
    }

    /// How long a query may take, from now on.
    pub fn set_patience(&self, d: Duration) {
        self.patience.set(d);
    }

    /// A SQLite file, opened to be read only.
    pub fn file(path: &Path) -> Result<Source> {
        let conn = fusion_db::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // (says now when it isn't one)
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
        Source::new(conn, Vec::new(), HashSet::new())
    }

    /// A SQLite file's bytes, opened in memory: a locked one, without a readable copy on the disk.
    pub fn bytes(mut raw: Vec<u8>) -> Result<Source> {
        // (one that wrote ahead says so in its header, and memory can't: its last pages were never in this file)
        if let Some(ahead) = raw.get_mut(18..20)
            && ahead == [2, 2]
        {
            ahead.fill(1);
        }
        let mut conn = fusion_db::open_plain(":memory:")?;
        conn.deserialize_read_exact("main", raw.as_slice(), raw.len(), true)?;
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
        Source::new(conn, Vec::new(), HashSet::new())
    }

    /// The library (the catalogue at `path`) as [`library::shown`] shows it. `mask` hides what the person keeps hidden.
    pub fn library(path: &Path, mask: fn(&str) -> Option<String>) -> Result<Source> {
        let conn = fusion_db::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let (known, behind) = library::shown(&conn, mask)?;
        Source::new(conn, known, behind)
    }

    /// Sheets put in a database in memory, numbers as numbers.
    pub fn sheets(sheets: &[Sheet]) -> Result<Source> {
        let mut conn = fusion_db::open_plain(":memory:")?;
        let mut taken = HashSet::new();
        for (n, s) in sheets.iter().enumerate() {
            let base = match s.name.trim() {
                "" => format!("sheet {}", n + 1),
                t if t.to_lowercase().starts_with("sqlite_") => format!("_{t}"),
                t => t.to_string(),
            };
            let mut name = base.clone();
            let mut k = 1;
            while !taken.insert(name.to_lowercase()) {
                k += 1;
                name = format!("{base} ({k})");
            }
            fill(&mut conn, &name, &s.columns, &s.rows)?;
        }
        Source::new(conn, Vec::new(), HashSet::new())
    }

    /// The tables, the library's in its own order, a file's by name.
    pub fn tables(&self) -> Result<Vec<Table>> {
        if !self.known.is_empty() {
            return Ok(self.known.clone());
        }
        let mut names = self.conn.prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY name COLLATE NOCASE",
        )?;
        let names: Vec<String> = names
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        // what a full-text index keeps for itself isn't anyone's table
        let mut inner = HashSet::new();
        for n in &names {
            let sql: String = self
                .conn
                .query_row(
                    "SELECT coalesce(sql, '') FROM sqlite_master WHERE name = ? AND type = 'table'",
                    [n],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            let sql = sql.to_lowercase();
            if sql.starts_with("create virtual table") && sql.contains("fts") {
                for end in [
                    "data", "idx", "content", "docsize", "config", "segments", "segdir", "stat",
                ] {
                    inner.insert(format!("{n}_{end}"));
                }
            }
        }
        // (one that can't be read, from a program Fusion hasn't, doesn't hide the others)
        Ok(names
            .into_iter()
            .filter(|n| !inner.contains(n))
            .filter_map(|n| self.columns(&n).ok().map(|c| (n, c)))
            .map(|(name, columns)| Table {
                name,
                about: String::new(),
                columns,
            })
            .collect())
    }

    fn columns(&self, table: &str) -> Result<Vec<Column>> {
        let mut st = self.conn.prepare(
            "SELECT i.name, i.type, i.pk, f.\"table\", f.\"to\" FROM pragma_table_info(?1) i LEFT JOIN \
             (SELECT \"from\", \"table\", \"to\" FROM pragma_foreign_key_list(?1) GROUP BY \"from\") f \
             ON f.\"from\" = i.name COLLATE NOCASE ORDER BY i.cid",
        )?;
        let mut out: Vec<Column> = st
            .query_map([table], |r| {
                let to: Option<String> = r.get(3)?;
                let at: Option<String> = r.get(4)?;
                Ok(Column {
                    name: r.get(0)?,
                    kind: r.get(1)?,
                    key: r.get::<_, i64>(2)? > 0,
                    links: to.map(|t| (t, at.unwrap_or_default())),
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        for c in &mut out {
            // (a link that doesn't say to which column goes to the other table's key)
            if let Some((to, at)) = &mut c.links
                && at.is_empty()
            {
                *at = self
                    .conn
                    .query_row(
                        "SELECT name FROM pragma_table_info(?) WHERE pk > 0",
                        [to.as_str()],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "rowid".to_string());
            }
        }
        Ok(out)
    }

    pub fn table(&self, name: &str) -> Result<Table> {
        self.tables()?
            .into_iter()
            .find(|t| t.name == name)
            .ok_or_else(|| Error(format!("There's no table called {name} here.")))
    }

    /// Runs SQL Fusion wrote, or, `outside`, SQL from a person or a model: `each` is given the columns' names and a row at a
    /// time, and says whether to go on.
    pub(crate) fn run(
        &self,
        sql: &str,
        args: &Args,
        outside: bool,
        each: &mut Each<'_>,
    ) -> Result<Vec<String>> {
        let _on = On::new(self, outside);
        let mut st = self.conn.prepare(sql)?;
        if outside && (!st.readonly() || st.is_explain() != 0 || st.column_count() == 0) {
            return Err(Error(
                "Queries here can only read: write one that starts with SELECT or WITH.".into(),
            ));
        }
        let columns = named(st.column_names().collect());
        let mut rows = match args {
            Args::Placed(v) => st.query(params_from_iter(v.iter()))?,
            Args::Named(m) => {
                for i in 1..=st.parameter_count() {
                    let name = st.parameter_name(i).unwrap_or("").to_string();
                    let v = name.get(1..).and_then(|n| m.get(n)).ok_or_else(|| {
                        Error(match name.get(1..) {
                            Some(n) => format!("Give {n} a value."),
                            None => "Name what's to be filled in, like :year.".into(),
                        })
                    })?;
                    st.raw_bind_parameter(i, cell(v))?;
                }
                st.raw_query()
            }
        };
        while let Some(r) = rows.next()? {
            let cells = (0..columns.len())
                .map(|i| r.get_ref(i).map(Cell::from_ref))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if !each(&columns, cells)? {
                break;
            }
        }
        Ok(columns)
    }

    /// The answer to a query someone wrote: `params` fills its `:names`, and at most `most` rows come back.
    pub fn query(&self, sql: &str, params: &Map<String, Value>, most: usize) -> Result<Page> {
        let (mut rows, mut cut) = (Vec::new(), false);
        let mut held = 0;
        let columns = self.run(sql, &Args::Named(params.clone()), true, &mut |_, r| {
            cut = rows.len() >= most || held > 32 << 20;
            if !cut {
                let r: Vec<Value> = r.iter().map(shown).collect();
                held += r
                    .iter()
                    .map(|v| v.as_str().map_or(8, str::len))
                    .sum::<usize>();
                rows.push(r);
            }
            Ok(!cut)
        })?;
        Ok(Page {
            columns,
            rows,
            cut,
            ..Page::default()
        })
    }

    /// The names a query leaves to be filled in, without their colon.
    pub fn blanks(&self, sql: &str) -> Result<Vec<String>> {
        let _on = On::new(self, true);
        let st = self.conn.prepare(sql)?;
        Ok((1..=st.parameter_count())
            .filter_map(|i| st.parameter_name(i))
            .map(|n| n.trim_start_matches([':', '@', '$', '?']).to_string())
            .collect())
    }
}

/// While a query runs: the guard is up (for one from outside), and the clock goes.
struct On<'a>(&'a Source);

impl On<'_> {
    fn new(s: &Source, outside: bool) -> On<'_> {
        s.guarded.store(outside, Ordering::SeqCst);
        *s.until.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Instant::now() + s.patience.get());
        On(s)
    }
}

impl Drop for On<'_> {
    fn drop(&mut self) {
        self.0.guarded.store(false, Ordering::SeqCst);
        *self.0.until.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// What takes a query's rows, one at a time: false is enough.
pub(crate) type Each<'a> = dyn FnMut(&[String], Vec<Cell>) -> Result<bool> + 'a;

pub(crate) enum Args {
    Placed(Vec<Cell>),
    Named(Map<String, Value>),
}

/// Every column with a name of its own.
fn named(names: Vec<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        let mut name = n.to_string();
        let mut k = 1;
        while out.contains(&name) {
            k += 1;
            name = format!("{n} ({k})");
        }
        out.push(name);
    }
    out
}

/// A JSON value as SQLite keeps it.
pub(crate) fn cell(v: &Value) -> Cell {
    match v {
        Value::Null => Cell::Null,
        Value::Bool(b) => Cell::Integer(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map(Cell::Integer)
            .unwrap_or_else(|| Cell::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => Cell::Text(s.clone()),
        v => Cell::Text(v.to_string()),
    }
}

/// What SQLite keeps as JSON: bytes as how many there are.
pub(crate) fn shown(c: &Cell) -> Value {
    match c {
        Cell::Null => Value::Null,
        Cell::Integer(i) => json!(i),
        Cell::Real(f) => json!(f),
        Cell::Text(t) => json!(t),
        Cell::Blob(b) => json!(format!("[{} bytes]", b.len())),
    }
}

trait FromRef {
    fn from_ref(v: ValueRef<'_>) -> Cell;
}

impl FromRef for Cell {
    fn from_ref(v: ValueRef<'_>) -> Cell {
        match v {
            ValueRef::Null => Cell::Null,
            ValueRef::Integer(i) => Cell::Integer(i),
            ValueRef::Real(f) => Cell::Real(f),
            ValueRef::Text(t) => Cell::Text(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(b) => Cell::Blob(b.to_vec()),
        }
    }
}

/// Whether text is a number and nothing else: not a phone number, a postcode or a long id, which would lose their zeros
/// or their end.
fn number(t: &str) -> Option<Cell> {
    let digits = t.strip_prefix('-').unwrap_or(t);
    let plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if !plain
        || !digits.starts_with(|c: char| c.is_ascii_digit())
        || digits.ends_with('.')
        || (digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0."))
        || digits.len() > 15
    {
        return None;
    }
    t.parse::<i64>()
        .map(Cell::Integer)
        .or_else(|_| t.parse::<f64>().map(Cell::Real))
        .ok()
}

/// A table made of rows. A column is numbers when every value in it is one.
pub(crate) fn fill(
    conn: &mut Connection,
    name: &str,
    columns: &[String],
    rows: &[Value],
) -> Result<()> {
    if columns.is_empty() {
        return Ok(());
    }
    // (SQLite's columns are the same whatever their case)
    let mut taken = HashSet::new();
    let made: Vec<(String, bool)> = columns
        .iter()
        .map(|c| {
            let mut n = c.clone();
            let mut k = 1;
            while !taken.insert(n.to_lowercase()) {
                k += 1;
                n = format!("{c} ({k})");
            }
            let mut some = false;
            let all = rows.iter().all(|r| match &r[c.as_str()] {
                Value::Null => true,
                Value::Number(_) => {
                    some = true;
                    true
                }
                Value::String(s) if s.trim().is_empty() => true,
                Value::String(s) => {
                    some = true;
                    number(s.trim()).is_some()
                }
                _ => false,
            });
            (n, all && some)
        })
        .collect();
    let list: Vec<String> = made
        .iter()
        .map(|(n, num)| format!("{}{}", quoted(n), if *num { " NUMERIC" } else { " TEXT" }))
        .collect();
    let tx = conn.transaction()?;
    tx.execute_batch(&format!(
        "CREATE TABLE {} ({})",
        quoted(name),
        list.join(", ")
    ))?;
    {
        let mut st = tx.prepare(&format!(
            "INSERT INTO {} VALUES ({})",
            quoted(name),
            vec!["?"; columns.len()].join(", ")
        ))?;
        for r in rows {
            let cells = columns
                .iter()
                .zip(&made)
                .map(|(c, (_, num))| match &r[c.as_str()] {
                    Value::String(s) if s.trim().is_empty() => Cell::Null,
                    Value::String(s) if *num => {
                        number(s.trim()).unwrap_or_else(|| Cell::Text(s.clone()))
                    }
                    v => cell(v),
                });
            st.execute(params_from_iter(cells))?;
        }
    }
    tx.commit()?;
    Ok(())
}
