//! What Fusion found in a file of the vault, taken out of its databases while the vault is locked, and put back when
//! it's open (ADR-226). So a search, an AI or a page has nothing to find, and nothing to be careful about.
//!
//! [`take`] follows the tables' own links: every row that would go with the file if it were forgotten, the rows of
//! tables that name it without a link (`media_id`, `resource_id`, `target` and `ref`), what was found in this file
//! alone (names and their links in the graph), and what a step remembers of it. They come back as they were, under a
//! new id where a newer row has theirs. The rows other things point to by number ([`STAY`]) stay, with nothing in them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use base64::Engine as _;
use fusion_config::{PyError, Result};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, Transaction, params_from_iter};
use serde_json::{Map, Value, json};

/// What a locked file is called in lists.
pub const NAME: &str = "In the vault";

/// Tables whose rows stay, with only these columns left: other rows and pages know them by their number.
const STAY: [(&str, &[&str]); 7] = [
    ("media", &["id", "path", "dir", "first_seen", "updated"]),
    (
        "resources",
        &[
            "id",
            "uid",
            "kind",
            "origin",
            "media_id",
            "parent_id",
            "path",
            "state",
            "first_seen",
            "updated",
        ],
    ),
    (
        "results",
        &[
            "media_id",
            "run_id",
            "kind",
            "status",
            "updated",
            "outputs_at",
            "names_at",
        ],
    ),
    (
        "notes",
        &[
            "id",
            "media_id",
            "idx",
            "t",
            "created",
            "updated",
            "highlight_id",
        ],
    ),
    (
        "highlights",
        &[
            "id", "media_id", "idx0", "off0", "idx1", "off1", "created", "updated",
        ],
    ),
    (
        "ai_docs",
        &["id", "media_id", "kind", "created", "collection_id"],
    ),
    (
        "chats",
        &["id", "media_id", "created", "updated", "collection_id"],
    ),
];
/// Tables that are left alone: the vault's own, and what happened when.
const LEFT: [&str; 3] = ["vault", "activity", "sqlite_sequence"];

fn sql(e: rusqlite::Error) -> PyError {
    PyError::new("OperationalError", e.to_string())
}

/// A link from a column to another table's.
struct Link {
    column: String,
    to: String,
    to_column: String,
    /// The row goes when what it points to goes (otherwise the column is emptied).
    goes: bool,
}

struct Table {
    name: String,
    /// What tells its rows apart.
    key: Vec<String>,
    columns: Vec<(String, bool, String)>, // (its name, never empty, its type)
    /// The column that's its rows' own number.
    number: Option<String>,
    links: Vec<Link>,
}

fn q(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn tables(con: &Connection) -> rusqlite::Result<Vec<Table>> {
    let names: Vec<(String, String)> = con
        .prepare("SELECT name, COALESCE(sql, '') FROM sqlite_master WHERE type = 'table'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let made_up: Vec<String> = names
        .iter()
        .filter(|(_, s)| s.to_uppercase().starts_with("CREATE VIRTUAL"))
        .map(|(n, _)| format!("{n}_"))
        .collect();
    let mut out = Vec::new();
    for (name, text) in &names {
        if text.to_uppercase().starts_with("CREATE VIRTUAL")
            || made_up.iter().any(|m| name.starts_with(m.as_str()))
            || LEFT.contains(&name.as_str())
        {
            continue;
        }
        let rows: Vec<(String, String, bool, i64)> = con
            .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info(?)")?
            .query_map([name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut firsts: Vec<(i64, String)> = rows
            .iter()
            .filter(|r| r.3 > 0)
            .map(|r| (r.3, r.0.clone()))
            .collect();
        firsts.sort();
        let no_rowid = text.to_uppercase().contains("WITHOUT ROWID");
        let number = match &firsts[..] {
            [(_, c)] if !no_rowid => rows
                .iter()
                .find(|r| r.0 == *c && r.1.eq_ignore_ascii_case("INTEGER"))
                .map(|r| r.0.clone()),
            _ => None,
        };
        let mut links: Vec<Link> = con
            .prepare("SELECT \"from\", \"table\", COALESCE(\"to\", ''), on_delete FROM pragma_foreign_key_list(?)")?
            .query_map([name], |r| {
                Ok(Link {
                    column: r.get(0)?,
                    to: r.get(1)?,
                    to_column: r.get(2)?,
                    goes: r.get::<_, String>(3)? == "CASCADE",
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for l in &mut links {
            if l.to_column.is_empty() {
                l.to_column = "id".into();
            }
        }
        for (column, to) in [("media_id", "media"), ("resource_id", "resources")] {
            if rows.iter().any(|r| r.0 == column) && !links.iter().any(|l| l.column == column) {
                links.push(Link {
                    column: column.into(),
                    to: to.into(),
                    to_column: "id".into(),
                    goes: true,
                });
            }
        }
        out.push(Table {
            key: if no_rowid {
                firsts.into_iter().map(|f| f.1).collect()
            } else {
                vec!["rowid".into()]
            },
            name: name.clone(),
            columns: rows.into_iter().map(|r| (r.0, r.2, r.1)).collect(),
            number,
            links,
        });
    }
    Ok(out)
}

fn plain(v: ValueRef<'_>) -> Value {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        // (as its bits: a number written out and read again could be another one)
        ValueRef::Real(f) => json!({"f": f.to_bits().to_string()}),
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(t) => json!(t),
            Err(_) => json!({"t": b64(t)}),
        },
        ValueRef::Blob(b) => json!({"b": b64(b)}),
    }
}

fn back(v: &Value) -> Sql {
    let bytes = |v: &Value| {
        v.as_str()
            .and_then(|t| base64::engine::general_purpose::STANDARD.decode(t).ok())
            .unwrap_or_default()
    };
    match v {
        Value::Number(n) => n.as_i64().map_or(Sql::Null, Sql::Integer),
        Value::String(t) => Sql::Text(t.clone()),
        Value::Object(o) => match (o.get("f"), o.get("b"), o.get("t")) {
            (Some(f), ..) => f
                .as_str()
                .and_then(|t| t.parse().ok())
                .map_or(Sql::Null, |b| Sql::Real(f64::from_bits(b))),
            (_, Some(b), _) => Sql::Blob(bytes(b)),
            (.., Some(t)) => Sql::Text(String::from_utf8_lossy(&bytes(t)).into_owned()),
            _ => Sql::Null,
        },
        _ => Sql::Null,
    }
}

/// The rows that go: each table's, in the order the tables were come to.
#[derive(Default)]
struct Rows {
    of: BTreeMap<usize, BTreeSet<Vec<String>>>,
    order: Vec<usize>,
}

impl Rows {
    fn add(&mut self, table: usize, key: Vec<Value>) -> bool {
        if !self.order.contains(&table) {
            self.order.push(table);
        }
        self.of
            .entry(table)
            .or_default()
            .insert(key.iter().map(Value::to_string).collect())
    }

    fn keys(&self, table: usize) -> Vec<Vec<Value>> {
        self.of
            .get(&table)
            .into_iter()
            .flatten()
            .map(|k| {
                k.iter()
                    .map(|t| serde_json::from_str(t).unwrap_or(Value::Null))
                    .collect()
            })
            .collect()
    }

    fn has(&self, table: usize, key: &[Value]) -> bool {
        let key: Vec<String> = key.iter().map(Value::to_string).collect();
        self.of.get(&table).is_some_and(|k| k.contains(&key))
    }
}

/// The files, by their numbers: recordings, and files of other kinds.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub media: Vec<i64>,
    pub resources: Vec<i64>,
}

fn matching(t: &Table) -> String {
    t.key
        .iter()
        .map(|k| format!("{} IS ?", if k == "rowid" { k.clone() } else { q(k) }))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn listed(t: &Table) -> String {
    t.key
        .iter()
        .map(|k| if k == "rowid" { k.clone() } else { q(k) })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The keys of the rows of `t` where `column` is one of `values`.
fn found(
    con: &Connection,
    t: &Table,
    column: &str,
    values: &[Value],
) -> rusqlite::Result<Vec<Vec<Value>>> {
    // (at once: a table without an index is then read through only once)
    let wanted: BTreeSet<String> = values
        .iter()
        .filter(|v| !v.is_null())
        .map(Value::to_string)
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = format!("[{}]", wanted.into_iter().collect::<Vec<_>>().join(","));
    con.prepare(&format!(
        "SELECT {} FROM {} WHERE {} IN (SELECT value FROM json_each(?))",
        listed(t),
        q(&t.name),
        q(column)
    ))?
    .query_map([wanted], |r| {
        (0..t.key.len())
            .map(|i| r.get_ref(i).map(plain))
            .collect::<rusqlite::Result<_>>()
    })?
    .collect()
}

/// The values of one column in these rows.
fn values(
    con: &Connection,
    t: &Table,
    column: &str,
    keys: &[Vec<Value>],
) -> rusqlite::Result<Vec<Value>> {
    let mut st = con.prepare(&format!(
        "SELECT {} FROM {} WHERE {}",
        q(column),
        q(&t.name),
        matching(t)
    ))?;
    keys.iter()
        .map(|k| {
            st.query_row(params_from_iter(k.iter().map(back)), |r| {
                r.get_ref(0).map(plain)
            })
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(Value::Null),
                e => Err(e),
            })
        })
        .collect()
}

/// Everything there is of the file.
fn walk(con: &Connection, all: &[Table], roots: &Roots) -> rusqlite::Result<Rows> {
    let at = |name: &str| all.iter().position(|t| t.name == name);
    let mut out = Rows::default();
    let mut tokens = Vec::new();
    // (a database without the files themselves still names them by number)
    let mut named: HashMap<&str, Vec<Value>> = HashMap::new();
    for (name, ids) in [("media", &roots.media), ("resources", &roots.resources)] {
        let ids: Vec<Value> = ids.iter().map(|n| json!(n)).collect();
        if let Some(t) = at(name) {
            for k in found(con, &all[t], "id", &ids)? {
                out.add(t, k);
            }
        }
        named.insert(name, ids);
    }
    let mut looked: HashMap<(usize, usize), usize> = HashMap::new();
    loop {
        let mut more = false;
        for (n, t) in all.iter().enumerate() {
            for (l, link) in t.links.iter().enumerate().filter(|(_, l)| l.goes) {
                let from = match at(&link.to) {
                    Some(to) => {
                        let keys = out.keys(to);
                        if looked.insert((n, l), keys.len()) == Some(keys.len()) {
                            continue;
                        }
                        values(con, &all[to], &link.to_column, &keys)?
                    }
                    None => named.get(link.to.as_str()).cloned().unwrap_or_default(),
                };
                for k in found(con, t, &link.column, &from)? {
                    more |= out.add(n, k);
                }
            }
        }
        // named in words (`m12`, `x7`)
        let mut now = Vec::new();
        for (name, letter) in [("media", 'm'), ("resources", 'x')] {
            if let Some(t) = at(name) {
                for id in values(con, &all[t], "id", &out.keys(t))? {
                    now.push(json!(format!("{letter}{id}")));
                }
            }
        }
        if now.len() > tokens.len() {
            tokens = now;
            for (n, t) in all.iter().enumerate() {
                for c in t
                    .columns
                    .iter()
                    .filter(|c| matches!(c.0.as_str(), "target" | "ref"))
                {
                    if t.links.iter().any(|l| l.column == c.0) {
                        continue;
                    }
                    for k in found(con, t, &c.0, &tokens)? {
                        more |= out.add(n, k);
                    }
                }
            }
        }
        more |= only_here(con, all, &mut out)?;
        if !more {
            return Ok(out);
        }
    }
}

/// Adds what is known from this file alone: names in the graph nobody vouched for with their links, and what steps
/// remember.
fn only_here(con: &Connection, all: &[Table], rows: &mut Rows) -> rusqlite::Result<bool> {
    let at = |name: &str| all.iter().position(|t| t.name == name);
    let has = |t: usize, c: &str| all[t].columns.iter().any(|x| x.0 == c);
    let mut more = false;
    if let (Some(ev), Some(ent)) = (at("kg_evidence"), at("kg_entities")) {
        let mine = rows.keys(ev);
        for (table, column) in [
            ("kg_relations", "relation_id"),
            ("kg_entities", "entity_id"),
        ] {
            let Some(t) = at(table) else { continue };
            if !has(ev, column) {
                continue;
            }
            let ids: BTreeSet<i64> = values(con, &all[ev], column, &mine)?
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            for id in ids {
                let others = found(con, &all[ev], column, &[json!(id)])?
                    .iter()
                    .any(|k| !rows.has(ev, k));
                let vouched = if t == ent {
                    con.query_row(
                        "SELECT COALESCE(origin, '') IN ('user', 'metadata', 'review') OR COALESCE(kept, 0) != 0 OR \
                         voice_id IS NOT NULL FROM kg_entities WHERE id = ?",
                        [id],
                        |r| r.get(0),
                    )
                } else {
                    con.query_row(
                        "SELECT COALESCE(origin, '') = 'user' FROM kg_relations WHERE id = ?",
                        [id],
                        |r| r.get(0),
                    )
                };
                let elsewhere = t == ent && named_elsewhere(con, all, rows, id)?;
                if !others && !elsewhere && !vouched.unwrap_or(true) {
                    more |= rows.add(t, vec![json!(id)]);
                }
            }
        }
    }
    if let (Some(memo), Some(made)) = (at("flow_memo"), at("derivatives")) {
        let mut keys = values(con, &all[made], "memo", &rows.keys(made))?;
        if let Some(c) = at("flow_commits") {
            keys.extend(values(con, &all[c], "memo", &rows.keys(c))?);
        }
        let theirs = of_others(con, all, rows, made, "memo", &keys)?;
        keys.retain(|k| k.as_str().is_some_and(|k| !theirs.contains(k)));
        for r in found(con, &all[memo], "key", &keys)? {
            more |= rows.add(memo, r);
        }
    }
    Ok(more)
}

/// Which of these texts another file's rows have in this column too.
fn of_others(
    con: &Connection,
    all: &[Table],
    rows: &Rows,
    table: usize,
    column: &str,
    texts: &[Value],
) -> rusqlite::Result<BTreeSet<String>> {
    let theirs: Vec<Vec<Value>> = found(con, &all[table], column, texts)?
        .into_iter()
        .filter(|k| !rows.has(table, k))
        .collect();
    Ok(values(con, &all[table], column, &theirs)?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect())
}

/// Whether another file names it too: a document, or something said about it.
fn named_elsewhere(
    con: &Connection,
    all: &[Table],
    rows: &Rows,
    id: i64,
) -> rusqlite::Result<bool> {
    let at = |name: &str| all.iter().position(|t| t.name == name);
    if let Some(t) = at("kg_claims") {
        for c in ["subject_id", "object_id"] {
            if found(con, &all[t], c, &[json!(id)])?
                .iter()
                .any(|k| !rows.has(t, k))
            {
                return Ok(true);
            }
        }
    }
    if let Some(t) = at("kg_resource_evidence") {
        let key: Option<String> = con
            .query_row("SELECT key FROM kg_entities WHERE id = ?", [id], |r| {
                r.get(0)
            })
            .unwrap_or(None);
        if let Some(k) = key {
            return Ok(found(con, &all[t], "entity_key", &[json!(k)])?
                .iter()
                .any(|k| !rows.has(t, k)));
        }
    }
    Ok(false)
}

fn row(con: &Connection, t: &Table, key: &[Value]) -> rusqlite::Result<Option<Map<String, Value>>> {
    let columns: Vec<String> = t.columns.iter().map(|c| q(&c.0)).collect();
    con.query_row(
        &format!(
            "SELECT {} FROM {} WHERE {}",
            columns.join(", "),
            q(&t.name),
            matching(t)
        ),
        params_from_iter(key.iter().map(back)),
        |r| {
            t.columns
                .iter()
                .enumerate()
                .map(|(i, c)| Ok((c.0.clone(), plain(r.get_ref(i)?))))
                .collect()
        },
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        e => Err(e),
    })
}

/// The file, and every file that's part of it (an email's attachments, a recording's own row).
pub fn whole(con: &Connection, roots: &Roots) -> Result<Roots> {
    let go = || -> rusqlite::Result<Roots> {
        let all = tables(con)?;
        let rows = walk(con, &all, roots)?;
        let ids = |name: &str| -> rusqlite::Result<Vec<i64>> {
            match all.iter().position(|t| t.name == name) {
                Some(t) => Ok(values(con, &all[t], "id", &rows.keys(t))?
                    .iter()
                    .filter_map(Value::as_i64)
                    .collect()),
                None => Ok(Vec::new()),
            }
        };
        Ok(Roots {
            media: ids("media")?,
            resources: ids("resources")?,
        })
    };
    go().map_err(sql)
}

/// The files Fusion made from this one that no other file has too, below the store of what it made.
pub fn made(con: &Connection, roots: &Roots) -> Result<Vec<String>> {
    let go = || -> rusqlite::Result<Vec<String>> {
        let all = tables(con)?;
        let rows = walk(con, &all, roots)?;
        let Some(t) = all.iter().position(|t| t.name == "derivatives") else {
            return Ok(Vec::new());
        };
        let files = values(con, &all[t], "file", &rows.keys(t))?;
        let theirs = of_others(con, &all, &rows, t, "file", &files)?;
        let mine: BTreeSet<String> = files
            .iter()
            .filter_map(|f| f.as_str().map(str::to_string))
            .filter(|f| !theirs.contains(f))
            .collect();
        Ok(mine.into_iter().collect())
    };
    go().map_err(sql)
}

/// The words a search looks through that are kept by themselves (`extra_fts`): titles, notes, chapters.
const LOOSE: [&str; 5] = ["text", "kind", "ref", "label", "media_id"];

fn loose(con: &Connection, roots: &Roots) -> rusqlite::Result<Vec<(i64, Vec<Value>)>> {
    if !con
        .prepare("SELECT 1 FROM sqlite_master WHERE name = 'extra_fts'")?
        .exists([])?
    {
        return Ok(Vec::new());
    }
    con.prepare(&format!(
        "SELECT rowid, {} FROM extra_fts WHERE media_id IN (SELECT value FROM json_each(?))",
        LOOSE.join(", ")
    ))?
    .query_map([json!(roots.media).to_string()], |r| {
        Ok((
            r.get(0)?,
            (1..=LOOSE.len())
                .map(|i| r.get_ref(i).map(plain))
                .collect::<rusqlite::Result<_>>()?,
        ))
    })?
    .collect()
}

/// What the databases have of a file, for [`give`]. Changes nothing.
pub fn read(con: &Connection, roots: &Roots) -> Result<Value> {
    let go = || -> rusqlite::Result<Value> {
        let all = tables(con)?;
        let rows = walk(con, &all, roots)?;
        let mut kept = Vec::new();
        let mut pointed = Vec::new();
        for n in &rows.order {
            let t = &all[*n];
            let mut these = Vec::new();
            for k in rows.keys(*n) {
                if let Some(r) = row(con, t, &k)? {
                    these.push(r);
                }
            }
            kept.push(json!({"table": t.name, "rows": these}));
            if STAY.iter().any(|s| s.0 == t.name) {
                continue;
            }
            // what points to a row that goes, and is emptied by that
            for (m, other) in all.iter().enumerate() {
                for l in other.links.iter().filter(|l| !l.goes && l.to == t.name) {
                    let to = values(con, t, &l.to_column, &rows.keys(*n))?;
                    for v in to {
                        for k in found(con, other, &l.column, std::slice::from_ref(&v))? {
                            if !rows.has(m, &k) {
                                pointed.push(json!({"table": other.name, "key": k, "column": l.column, "to": t.name, "was": v}));
                            }
                        }
                    }
                }
            }
        }
        let words: Vec<Vec<Value>> = loose(con, roots)?.into_iter().map(|r| r.1).collect();
        Ok(
            json!({"media": roots.media, "resources": roots.resources, "tables": kept, "pointed": pointed, "words": words}),
        )
    };
    go().map_err(sql)
}

/// Takes it all out: what [`read`] gave is safely kept somewhere else.
pub fn take(tx: &Transaction<'_>, roots: &Roots) -> Result<()> {
    let go = || -> rusqlite::Result<()> {
        together(tx)?;
        let all = tables(tx)?;
        clear(tx, &all, &walk(tx, &all, roots)?, roots)?;
        for (name, keep) in STAY {
            let Some(t) = all.iter().position(|t| t.name == name) else {
                continue;
            };
            let rows = walk(tx, &all, roots)?;
            let set: Vec<String> = all[t]
                .columns
                .iter()
                .filter(|c| !keep.contains(&c.0.as_str()))
                .map(|(c, never_empty, kind)| {
                    let v = match (c.as_str(), *never_empty) {
                        ("name", _) if matches!(name, "media" | "resources") => format!("'{NAME}'"),
                        (_, false) => "NULL".to_string(),
                        (_, true) => match kind.to_uppercase().as_str() {
                            "INTEGER" | "REAL" => "0",
                            "BLOB" => "x''",
                            _ => "''",
                        }
                        .to_string(),
                    };
                    format!("{} = {v}", q(c))
                })
                .collect();
            if set.is_empty() {
                continue;
            }
            let mut st = tx.prepare(&format!(
                "UPDATE {} SET {} WHERE {}",
                q(name),
                set.join(", "),
                matching(&all[t])
            ))?;
            for k in rows.keys(t) {
                st.execute(params_from_iter(k.iter().map(back)))?;
            }
        }
        Ok(())
    };
    go().map_err(sql)
}

/// Deletes the rows that go.
fn clear(tx: &Transaction<'_>, all: &[Table], rows: &Rows, roots: &Roots) -> rusqlite::Result<()> {
    for (id, _) in loose(tx, roots)? {
        tx.execute("DELETE FROM extra_fts WHERE rowid = ?", [id])?;
    }
    // (the ones that point to others first, so each is deleted for itself)
    for n in rows.order.iter().rev() {
        let t = &all[*n];
        if STAY.iter().any(|s| s.0 == t.name) {
            continue;
        }
        let mut st = tx.prepare(&format!("DELETE FROM {} WHERE {}", q(&t.name), matching(t)))?;
        for k in rows.keys(*n) {
            st.execute(params_from_iter(k.iter().map(back)))?;
        }
    }
    Ok(())
}

/// The number of the row that has what must be this one's alone.
fn same(con: &Connection, t: &Table, r: &Map<String, Value>) -> rusqlite::Result<Option<i64>> {
    let alone: Vec<String> = con
        .prepare("SELECT name FROM pragma_index_list(?) WHERE \"unique\" = 1")?
        .query_map([&t.name], |x| x.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for index in alone {
        let columns: Vec<Option<String>> = con
            .prepare("SELECT name FROM pragma_index_info(?)")?
            .query_map([&index], |x| x.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let Some(columns) = columns.into_iter().collect::<Option<Vec<String>>>() else {
            continue;
        };
        let is: Vec<String> = columns.iter().map(|c| format!("{} = ?", q(c))).collect();
        let found = con.query_row(
            &format!(
                "SELECT rowid FROM {} WHERE {}",
                q(&t.name),
                is.join(" AND ")
            ),
            params_from_iter(columns.iter().map(|c| r.get(c).map_or(Sql::Null, back))),
            |x| x.get(0),
        );
        match found {
            Ok(id) => return Ok(Some(id)),
            Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// The name in the graph that's this one, found again in another file meanwhile. (Nothing makes them one but the graph.)
fn again(con: &Connection, r: &Map<String, Value>) -> rusqlite::Result<Option<i64>> {
    let is = |c: &str| r.get(c).map_or(Sql::Null, back);
    con.query_row(
        "SELECT MIN(id) FROM kg_entities WHERE key = ? AND type = ?",
        [is("key"), is("type")],
        |x| x.get(0),
    )
}

/// Links between rows are looked at when it's all done, not at each row.
fn together(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("PRAGMA defer_foreign_keys = ON")
}

/// What others point to comes first, so they're told its number if that's a new one.
fn in_order(kept: &mut Vec<Value>, all: &[Table]) {
    let mut left = std::mem::take(kept);
    while !left.is_empty() {
        let waits = |k: &Value| {
            all.iter().find(|t| k["table"] == *t.name).is_some_and(|t| {
                t.links
                    .iter()
                    .any(|l| l.to != t.name && left.iter().any(|o| o["table"] == *l.to))
            })
        };
        // (two that point to each other: one of them has to be first)
        let next = left.iter().position(|k| !waits(k)).unwrap_or(0);
        kept.push(left.remove(next));
    }
}

/// Puts back what [`read`] gave. A file that was forgotten meanwhile stays so. False: it was.
pub fn give(tx: &Transaction<'_>, from: &Value) -> Result<bool> {
    let go = || -> rusqlite::Result<bool> {
        together(tx)?;
        let all = tables(tx)?;
        let at = |name: &str| all.iter().position(|t| t.name == name);
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let ids = |v: &Value| list(v).iter().filter_map(Value::as_i64).collect::<Vec<_>>();
        let roots = &Roots {
            media: ids(&from["media"]),
            resources: ids(&from["resources"]),
        };
        for (name, ids) in [("media", &from["media"]), ("resources", &from["resources"])] {
            if let Some(t) = at(name)
                && !list(ids).is_empty()
                && found(tx, &all[t], "id", &list(ids))?.is_empty()
            {
                return Ok(false);
            }
        }
        // (something looked at the empty rows meanwhile, and noted what it made of them)
        clear(tx, &all, &walk(tx, &all, roots)?, roots)?;
        let mut kept = list(&from["tables"]);
        in_order(&mut kept, &all);
        // (the graph's own note of what it has read comes last: every line put back says it's out of date)
        kept.sort_by_key(|t| t["table"] == "kg_files");
        let mut moved: HashMap<(String, i64), i64> = HashMap::new();
        for k in &kept {
            let name = k["table"].as_str().unwrap_or_default();
            let Some(t) = at(name).map(|t| &all[t]) else {
                continue;
            };
            let stays = STAY.iter().find(|s| s.0 == name);
            let mut rows = list(&k["rows"]);
            if let Some(n) = &t.number {
                rows.sort_by_key(|r| r[n].as_i64());
            }
            for r in rows {
                let Some(mut r) = r.as_object().cloned() else {
                    continue;
                };
                // (a column a newer Fusion dropped)
                r.retain(|c, _| t.columns.iter().any(|x| x.0 == *c));
                for l in &t.links {
                    if let Some(v) = r.get_mut(&l.column)
                        && let Some(id) = v.as_i64()
                        && let Some(now) = moved.get(&(l.to.clone(), id))
                    {
                        *v = json!(now);
                    }
                }
                let own = t
                    .number
                    .as_ref()
                    .and_then(|n| r.get(n))
                    .and_then(Value::as_i64);
                if let (Some(_), Some(n), Some(id)) = (stays, &t.number, own) {
                    // (where it is may have changed: the home moved)
                    let set: Vec<(&String, &Value)> = r
                        .iter()
                        .filter(|(c, _)| *c != n && !matches!(c.as_str(), "path" | "dir"))
                        .collect();
                    let text: Vec<String> =
                        set.iter().map(|(c, _)| format!("{} = ?", q(c))).collect();
                    let done = tx.execute(
                        &format!(
                            "UPDATE {} SET {} WHERE {} = ?",
                            q(name),
                            text.join(", "),
                            q(n)
                        ),
                        params_from_iter(
                            set.iter().map(|(_, v)| back(v)).chain([Sql::Integer(id)]),
                        ),
                    )?;
                    if done > 0 {
                        continue;
                    }
                }
                if name == "kg_entities"
                    && let (Some(id), Some(now)) = (own, again(tx, &r)?)
                {
                    moved.insert((name.to_string(), id), now);
                    continue;
                }
                let linked = t
                    .number
                    .as_ref()
                    .is_some_and(|n| t.links.iter().any(|l| l.column == *n));
                let fresh = match (&t.number, own) {
                    (Some(n), Some(id)) if !linked => {
                        let taken = !found(tx, t, n, &[json!(id)])?.is_empty();
                        if taken {
                            r.remove(n);
                        }
                        taken.then_some(id)
                    }
                    _ => None,
                };
                // (the file's own rows are as they were; a name the graph found again elsewhere stays, and is this one)
                let mine = t
                    .links
                    .iter()
                    .any(|l| l.goes && STAY.iter().any(|s| s.0 == l.to));
                let columns: Vec<String> = r.keys().map(|c| q(c)).collect();
                let done = tx.execute(
                    &format!(
                        "INSERT OR {} INTO {}({}) VALUES ({})",
                        if mine { "REPLACE" } else { "IGNORE" },
                        q(name),
                        columns.join(", "),
                        vec!["?"; columns.len()].join(", ")
                    ),
                    params_from_iter(r.values().map(back)),
                )?;
                if done == 0 {
                    if let (Some(id), Some(now)) = (own, same(tx, t, &r)?) {
                        moved.insert((name.to_string(), id), now);
                    }
                } else if let Some(id) = fresh {
                    moved.insert((name.to_string(), id), tx.last_insert_rowid());
                }
            }
        }
        for p in list(&from["pointed"]) {
            let text = |k: &str| p[k].as_str().unwrap_or_default().to_string();
            let Some(t) = at(&text("table")).map(|t| &all[t]) else {
                continue;
            };
            let was = &p["was"];
            let now = was
                .as_i64()
                .and_then(|id| moved.get(&(text("to"), id)))
                .map_or_else(|| was.clone(), |n| json!(n));
            let key: Vec<Value> = list(&p["key"]);
            tx.execute(
                &format!(
                    "UPDATE {} SET {c} = ? WHERE {} AND {c} IS NULL",
                    q(&t.name),
                    matching(t),
                    c = q(&text("column"))
                ),
                params_from_iter(std::iter::once(back(&now)).chain(key.iter().map(back))),
            )?;
        }
        for w in list(&from["words"]) {
            tx.execute(
                &format!(
                    "INSERT INTO extra_fts({}) VALUES (?, ?, ?, ?, ?)",
                    LOOSE.join(", ")
                ),
                params_from_iter(list(&w).iter().map(back)),
            )?;
        }
        Ok(true)
    };
    go().map_err(sql)
}
