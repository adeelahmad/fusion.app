//! A table's rows, a page at a time: sorted, searched, filtered, and counted by their values.

use rusqlite::types::Value as Cell;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::source::{Args, Source, Table, shown};
use crate::{Error, Result, quoted};

/// The most rows a page has.
pub const MOST: usize = 1000;
/// A cell longer than this is cut in a list. The row itself has all of it.
const CELL: usize = 600;
/// The values counted for a column.
const VALUES: usize = 25;
/// How many rows say whether counting a column's values is worth offering.
const SAMPLE: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Test {
    Is,
    Not,
    Has,
    HasNot,
    Starts,
    More,
    AtLeast,
    Less,
    AtMost,
    Empty,
    Filled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub column: String,
    pub test: Test,
    #[serde(default)]
    pub value: Value,
}

/// What's asked of a table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub table: String,
    /// Words anywhere in a row.
    pub q: String,
    pub filters: Vec<Filter>,
    pub sort: Option<String>,
    pub desc: bool,
    /// The columns whose values are counted.
    pub facets: Vec<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Facet {
    pub column: String,
    /// A value, and how many rows have it.
    pub values: Vec<(Value, i64)>,
    /// There are more values than these.
    pub more: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Page {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// Rows that match, whatever page they're on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    /// There are more rows than these.
    pub cut: bool,
    pub facets: Vec<Facet>,
    /// Columns worth counting.
    pub suggested: Vec<String>,
}

/// What a person typed, as the number it reads as and as words.
fn both(v: &Value) -> (Cell, Option<Cell>) {
    let text = match v {
        Value::String(s) => s.trim().to_string(),
        v => v.to_string(),
    };
    let n = text
        .parse::<i64>()
        .map(Cell::Integer)
        .or_else(|_| text.parse::<f64>().map(Cell::Real))
        .ok();
    (Cell::Text(text), n)
}

/// `WHERE …` for what's asked, and what fills it.
fn matching(t: &Table, a: &Ask) -> Result<(String, Vec<Cell>)> {
    let (mut all, mut args) = (Vec::new(), Vec::new());
    for f in &a.filters {
        let c = quoted(&t.column(&f.column)?.name);
        let (text, n) = both(&f.value);
        let mut one = |sql: String, v: Vec<Cell>| {
            all.push(sql);
            args.extend(v);
        };
        let like = |v: &Cell| match v {
            Cell::Text(t) => Cell::Text(t.to_lowercase()),
            v => v.clone(),
        };
        match f.test {
            Test::Is if f.value.is_null() => one(format!("{c} IS NULL"), vec![]),
            Test::Not if f.value.is_null() => one(format!("{c} IS NOT NULL"), vec![]),
            Test::Is => match n {
                Some(n) => one(format!("({c} = ? OR {c} = ?)"), vec![n, text]),
                None => one(format!("{c} = ? COLLATE NOCASE"), vec![text]),
            },
            Test::Not => match n {
                Some(n) => one(
                    format!("({c} IS NULL OR ({c} <> ? AND {c} <> ?))"),
                    vec![n, text],
                ),
                None => one(
                    format!("({c} IS NULL OR {c} <> ? COLLATE NOCASE)"),
                    vec![text],
                ),
            },
            Test::Has => one(format!("instr(lower({c}), ?) > 0"), vec![like(&text)]),
            Test::HasNot => one(
                format!("({c} IS NULL OR instr(lower({c}), ?) = 0)"),
                vec![like(&text)],
            ),
            Test::Starts => one(format!("instr(lower({c}), ?) = 1"), vec![like(&text)]),
            Test::More | Test::AtLeast | Test::Less | Test::AtMost => {
                let op = match f.test {
                    Test::More => ">",
                    Test::AtLeast => ">=",
                    Test::Less => "<",
                    _ => "<=",
                };
                // (in SQLite any text is more than any number)
                let kind = if n.is_some() { "IN" } else { "NOT IN" };
                one(
                    format!("({c} {op} ? AND typeof({c}) {kind} ('integer', 'real'))"),
                    vec![n.unwrap_or(text)],
                );
            }
            Test::Empty => one(format!("({c} IS NULL OR {c} = '')"), vec![]),
            Test::Filled => one(format!("({c} IS NOT NULL AND {c} <> '')"), vec![]),
        }
    }
    // each word somewhere in the row
    for w in a.q.split_whitespace() {
        let any: Vec<String> = t
            .columns
            .iter()
            .map(|c| format!("instr(lower({}), ?) > 0", quoted(&c.name)))
            .collect();
        all.push(format!("({})", any.join(" OR ")));
        args.extend(vec![Cell::Text(w.to_lowercase()); any.len()]);
    }
    let sql = if all.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", all.join(" AND "))
    };
    Ok((sql, args))
}

impl Table {
    pub(crate) fn column(&self, name: &str) -> Result<&crate::Column> {
        self.columns
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| Error(format!("{} has no column called {name}.", self.name)))
    }
}

/// The query behind what's asked, without its page, and what fills it: what an export writes too.
pub(crate) fn sql_of(t: &Table, a: &Ask) -> Result<(String, Vec<Cell>)> {
    let list: Vec<String> = t.columns.iter().map(|c| quoted(&c.name)).collect();
    let (wh, args) = matching(t, a)?;
    let mut sql = format!("SELECT {} FROM {}{wh}", list.join(", "), quoted(&t.name));
    if let Some(s) = &a.sort {
        let c = quoted(&t.column(s)?.name);
        // (rows with nothing there come last, whichever way)
        sql.push_str(&format!(
            " ORDER BY {c} IS NULL, {c} {}",
            if a.desc { "DESC" } else { "ASC" }
        ));
    }
    Ok((sql, args))
}

fn cut(v: Value) -> Value {
    match v {
        Value::String(s) if s.len() > CELL => {
            let mut at = CELL;
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            json!(format!("{}…", &s[..at]))
        }
        v => v,
    }
}

impl Source {
    /// A table's rows as asked.
    pub fn page(&self, a: &Ask) -> Result<Page> {
        let t = self.table(&a.table)?;
        let (sql, args) = sql_of(&t, a)?;
        let limit = match a.limit {
            0 => 100,
            n => n.min(MOST),
        };
        let mut p = Page::default();
        p.columns = self.run(
            &format!("{sql} LIMIT {} OFFSET {}", limit + 1, a.offset),
            &Args::Placed(args.clone()),
            false,
            &mut |_, r| {
                p.cut = p.rows.len() == limit;
                if !p.cut {
                    p.rows.push(r.iter().map(|c| cut(shown(c))).collect());
                }
                Ok(!p.cut)
            },
        )?;
        let (wh, _) = matching(&t, a)?;
        let from = format!("FROM {}{wh}", quoted(&t.name));
        // (a table too long to count in time is still shown)
        p.total = self.one(&format!("SELECT count(*) {from}"), &args).ok();
        for c in &a.facets {
            let c = &t.column(c)?.name;
            let mut f = Facet {
                column: c.clone(),
                values: Vec::new(),
                more: false,
            };
            self.run(
                &format!(
                    "SELECT {0}, count(*) AS n {from} GROUP BY 1 ORDER BY n DESC, 1 LIMIT {1}",
                    quoted(c),
                    VALUES + 1
                ),
                &Args::Placed(args.clone()),
                false,
                &mut |_, r| {
                    f.more = f.values.len() == VALUES;
                    if !f.more {
                        let n = match r.get(1) {
                            Some(Cell::Integer(n)) => *n,
                            _ => 0,
                        };
                        f.values.push((r.first().map(shown).unwrap_or_default(), n));
                    }
                    Ok(!f.more)
                },
            )?;
            p.facets.push(f);
        }
        p.suggested = self.worth_counting(&t).unwrap_or_default();
        Ok(p)
    }

    /// Columns with a few values that come again and again.
    fn worth_counting(&self, t: &Table) -> Result<Vec<String>> {
        let list: Vec<String> = t
            .columns
            .iter()
            .map(|c| {
                let c = quoted(&c.name);
                format!("count(DISTINCT {c}), count({c}), max(length({c}))")
            })
            .collect();
        let inner: Vec<String> = t.columns.iter().map(|c| quoted(&c.name)).collect();
        let mut out = Vec::new();
        self.run(
            &format!(
                "SELECT {} FROM (SELECT {} FROM {} LIMIT {SAMPLE})",
                list.join(", "),
                inner.join(", "),
                quoted(&t.name)
            ),
            &Args::Placed(Vec::new()),
            false,
            &mut |_, r| {
                let n = |i: usize| match r.get(i) {
                    Some(Cell::Integer(n)) => *n,
                    _ => 0,
                };
                for (i, c) in t.columns.iter().enumerate() {
                    let (kinds, filled, long) = (n(i * 3), n(i * 3 + 1), n(i * 3 + 2));
                    if (2..=30).contains(&kinds) && filled >= kinds * 2 && long <= 60 {
                        out.push(c.name.clone());
                    }
                }
                Ok(false)
            },
        )?;
        Ok(out)
    }

    /// One number.
    pub(crate) fn one(&self, sql: &str, args: &[Cell]) -> Result<i64> {
        let mut n = 0;
        self.run(sql, &Args::Placed(args.to_vec()), false, &mut |_, r| {
            if let Some(Cell::Integer(i)) = r.first() {
                n = *i;
            }
            Ok(false)
        })?;
        Ok(n)
    }

    /// How many rows a table has.
    pub fn count(&self, table: &str) -> Result<i64> {
        self.one(&format!("SELECT count(*) FROM {}", quoted(table)), &[])
    }

    /// One row, whole, by where it is in the page that was asked for.
    pub fn row(&self, a: &Ask) -> Result<Vec<(String, Value)>> {
        let t = self.table(&a.table)?;
        let (sql, args) = sql_of(&t, a)?;
        let mut out = Vec::new();
        self.run(
            &format!("{sql} LIMIT 1 OFFSET {}", a.offset),
            &Args::Placed(args),
            false,
            &mut |c, r| {
                out = c.iter().cloned().zip(r.iter().map(shown)).collect();
                Ok(false)
            },
        )?;
        if out.is_empty() {
            return Err(Error("This row isn't here any more.".into()));
        }
        Ok(out)
    }
}
