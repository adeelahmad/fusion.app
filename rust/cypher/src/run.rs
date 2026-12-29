//! Clauses over rows. A pattern starts where the fewest things fit and goes link by link; each part of a `WHERE` is
//! asked as soon as what it's about is known.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::parse::{Clause, Expr, Give, Lit, NodePat, Op, Pattern, Quantity, Query, Short, Way};
use crate::{Answer, Error, Graph, Limits, Linked, Result, Shown, kind};

/// Rows held at once.
const MOST: usize = 1_000_000;
/// Characters in a text and things in a list.
const LONGEST: usize = 10_000_000;
/// Links in a path whose pattern doesn't say.
const FARTHEST: usize = 30;

#[derive(Debug, Clone)]
pub(crate) enum V {
    /// Not known yet: a name whose part of the pattern hasn't been found.
    Unset,
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(Rc<str>),
    List(Rc<Vec<V>>),
    Map(Rc<Vec<(String, V)>>),
    Node(u32),
    Rel(u32),
    /// Things, and the links between them.
    Path(Rc<(Vec<u32>, Vec<u32>)>),
}

type Row = Vec<V>;
type Found<'f> = &'f mut dyn FnMut(&mut Row) -> Result<bool>;

fn text(t: impl AsRef<str>) -> V {
    V::Text(Rc::from(t.as_ref()))
}

fn list(v: Vec<V>) -> V {
    V::List(Rc::new(v))
}

fn of(v: &Value) -> V {
    match v {
        Value::Null => V::Null,
        Value::Bool(b) => V::Bool(*b),
        Value::Number(n) => n
            .as_i64()
            .map(V::Int)
            .or_else(|| n.as_f64().map(V::Float))
            .unwrap_or(V::Null),
        Value::String(t) => text(t),
        Value::Array(a) => list(a.iter().map(of).collect()),
        Value::Object(o) => V::Map(Rc::new(o.iter().map(|(k, v)| (k.clone(), of(v))).collect())),
    }
}

fn number(v: &V) -> Option<f64> {
    match v {
        V::Int(n) => Some(*n as f64),
        V::Float(n) => Some(*n),
        _ => None,
    }
}

/// `None`: there's no telling, as one of them is nothing.
fn equal(a: &V, b: &V) -> Option<bool> {
    Some(match (a, b) {
        (V::Null | V::Unset, _) | (_, V::Null | V::Unset) => return None,
        (V::Bool(a), V::Bool(b)) => a == b,
        (V::Int(a), V::Int(b)) => a == b,
        (V::Text(a), V::Text(b)) => a == b,
        (V::Node(a), V::Node(b)) | (V::Rel(a), V::Rel(b)) => a == b,
        (V::Path(a), V::Path(b)) => a == b,
        (V::List(a), V::List(b)) => {
            if a.len() != b.len() {
                return Some(false);
            }
            let mut unsure = false;
            for (a, b) in a.iter().zip(b.iter()) {
                match equal(a, b) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            if unsure {
                return None;
            }
            true
        }
        (V::Map(_), V::Map(_)) => key(a) == key(b),
        _ => match (number(a), number(b)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        },
    })
}

/// The same for the same value, for grouping and `DISTINCT`.
fn key(v: &V) -> String {
    match v {
        V::Unset | V::Null => "n".into(),
        V::Bool(b) => format!("b{b}"),
        V::Int(n) => format!("i{n}"),
        V::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => format!("i{}", *f as i64),
        V::Float(f) => format!("f{f}"),
        V::Text(t) => format!("t{}:{t}", t.len()),
        V::List(l) => format!("l[{}]", l.iter().map(key).collect::<Vec<_>>().join(",")),
        V::Map(m) => {
            let mut m: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{}:{k}{}", k.len(), key(v)))
                .collect();
            m.sort();
            format!("m{{{}}}", m.join(","))
        }
        V::Node(n) => format!("N{n}"),
        V::Rel(n) => format!("R{n}"),
        V::Path(p) => format!("P{p:?}"),
    }
}

fn keys(r: &[V]) -> String {
    r.iter().map(key).collect::<Vec<_>>().join("\u{1}")
}

/// The order of things that `ORDER BY`, `min` and `max` use: nothing comes last.
fn order(a: &V, b: &V) -> Ordering {
    fn rank(v: &V) -> u8 {
        match v {
            V::Map(_) => 0,
            V::Node(_) => 1,
            V::Rel(_) => 2,
            V::List(_) => 3,
            V::Path(_) => 4,
            V::Text(_) => 5,
            V::Bool(_) => 6,
            V::Int(_) | V::Float(_) => 7,
            V::Null | V::Unset => 8,
        }
    }
    match (a, b) {
        (V::Text(a), V::Text(b)) => a.cmp(b),
        (V::Bool(a), V::Bool(b)) => a.cmp(b),
        (V::Int(a), V::Int(b)) => a.cmp(b),
        (V::Node(a), V::Node(b)) | (V::Rel(a), V::Rel(b)) => a.cmp(b),
        (V::List(a), V::List(b)) => a
            .iter()
            .zip(b.iter())
            .map(|(a, b)| order(a, b))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len())),
        _ => match (number(a), number(b)) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            _ => rank(a).cmp(&rank(b)),
        },
    }
}

fn truth(v: &V) -> Result<Option<bool>> {
    match v {
        V::Bool(b) => Ok(Some(*b)),
        V::Null => Ok(None),
        _ => Err(Error(
            "Something here should be true or false, and is neither.".into(),
        )),
    }
}

fn maybe(b: Option<bool>) -> V {
    b.map_or(V::Null, V::Bool)
}

/// The names there are, their values, and what's behind them.
#[derive(Clone, Copy)]
struct Env<'a> {
    names: &'a [String],
    row: &'a [V],
    behind: Option<&'a Env<'a>>,
    /// The rows counted together.
    group: Option<(&'a [String], &'a [&'a Row])>,
}

impl<'a> Env<'a> {
    fn new(names: &'a [String], row: &'a [V]) -> Env<'a> {
        Env {
            names,
            row,
            behind: None,
            group: None,
        }
    }

    fn get(&self, name: &str) -> Option<&V> {
        self.names
            .iter()
            .rposition(|n| n == name)
            .and_then(|i| self.row.get(i))
            .or_else(|| self.behind.and_then(|b| b.get(name)))
    }

    /// Every name with what it is, for a pattern inside an expression.
    fn all(&self) -> (Vec<String>, Row) {
        let (mut names, mut row) = self.behind.map(Env::all).unwrap_or_default();
        for (n, v) in self.names.iter().zip(self.row) {
            if let Some(i) = names.iter().position(|x| x == n) {
                row[i] = v.clone();
            } else {
                names.push(n.clone());
                row.push(v.clone());
            }
        }
        (names, row)
    }
}

const TOGETHER: [&str; 9] = [
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "collect",
    "stdev",
    "percentilecont",
    "median",
];

/// What's in an expression, asked of each part of it until one says yes.
fn any(e: &Expr, f: &mut dyn FnMut(&Expr) -> bool) -> bool {
    if f(e) {
        return true;
    }
    let mut o = |e: &Option<Box<Expr>>| e.as_ref().is_some_and(|e| any(e, f));
    match e {
        Expr::Slice(a, b, c) => o(b) || o(c) || any(a, f),
        Expr::Case(a, w, b) => o(a) || o(b) || w.iter().any(|(a, b)| any(a, f) || any(b, f)),
        Expr::Each {
            list, keep, give, ..
        } => o(keep) || o(give) || any(list, f),
        Expr::There { patterns, keep, .. } => {
            o(keep)
                || patterns.iter().any(|p| {
                    p.nodes
                        .iter()
                        .any(|n| n.props.iter().any(|(_, e)| any(e, f)))
                        || p.rels
                            .iter()
                            .any(|r| r.props.iter().any(|(_, e)| any(e, f)))
                })
        }
        Expr::Lit(_) | Expr::Var(_) | Expr::Param(_) => false,
        Expr::Prop(a, _)
        | Expr::Labels(a, _)
        | Expr::Not(a)
        | Expr::Minus(a)
        | Expr::IsNull(a, _) => any(a, f),
        Expr::At(a, b) | Expr::Two(_, a, b) => any(a, f) || any(b, f),
        Expr::List(l) => l.iter().any(|e| any(e, f)),
        Expr::Map(m) => m.iter().any(|(_, e)| any(e, f)),
        Expr::Call { args, .. } => args.iter().any(|e| any(e, f)),
        Expr::Of { list, test, .. } => any(list, f) || any(test, f),
    }
}

fn together(e: &Expr) -> bool {
    any(e, &mut |e| {
        matches!(e, Expr::Call { name, args, .. }
            if TOGETHER.contains(&name.as_str()) && (args.len() < 2 || name == "percentilecont"))
    })
}

/// The names of `known` an expression is about. One of its own (`x` in `[x IN …]`) may be counted too: then it's only
/// asked later than it could be.
fn about(e: &Expr, known: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut add = |n: &str| {
        if let Some(i) = known.iter().rposition(|k| k == n)
            && !out.contains(&i)
        {
            out.push(i);
        }
    };
    any(e, &mut |e| {
        match e {
            Expr::Var(v) => add(v),
            Expr::There { patterns, .. } => {
                for p in patterns {
                    p.nodes
                        .iter()
                        .filter_map(|n| n.var.as_deref())
                        .for_each(&mut add);
                    p.rels
                        .iter()
                        .filter_map(|r| r.var.as_deref())
                        .for_each(&mut add);
                }
            }
            _ => {}
        }
        false
    });
    out
}

fn parts(e: Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::Two(Op::And, a, b) => {
            parts(*a, out);
            parts(*b, out);
        }
        e => out.push(e),
    }
}

/// Of its things, its links and its path.
type Slots = (Vec<Option<usize>>, Vec<Option<usize>>, Option<usize>);

/// A `MATCH` made ready: where each name is in the row.
struct Ready {
    patterns: Vec<Pattern>,
    /// Of each pattern.
    slots: Vec<Slots>,
    kinds: Vec<Vec<Vec<String>>>,
    names: Vec<String>,
    /// Parts of the `WHERE`, with the slots each is about.
    tests: Vec<(Expr, Vec<usize>)>,
}

struct Run<'a> {
    g: &'a Graph,
    params: &'a Map<String, Value>,
    l: &'a Limits<'a>,
    until: Instant,
    steps: Cell<u32>,
    regexes: RefCell<HashMap<String, regex::Regex>>,
}

pub(crate) fn run(
    g: &Graph,
    q: &Query,
    params: &Map<String, Value>,
    l: &Limits<'_>,
) -> Result<Answer> {
    let r = Run {
        g,
        params,
        l,
        until: Instant::now() + l.patience,
        steps: Cell::new(0),
        regexes: RefCell::default(),
    };
    let (names, mut rows) = r.query(q)?;
    let mut a = Answer {
        columns: names,
        rows: Vec::new(),
        cut: rows.len() > l.rows,
        nodes: Vec::new(),
        links: Vec::new(),
    };
    rows.truncate(l.rows);
    let mut seen = (HashSet::new(), HashSet::new());
    a.rows = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| r.shown(v, &mut a.nodes, &mut a.links, &mut seen))
                .collect()
        })
        .collect();
    Ok(a)
}

type Seen = (HashSet<u32>, HashSet<u32>);

impl Run<'_> {
    fn tick(&self) -> Result<()> {
        let n = self.steps.get().wrapping_add(1);
        self.steps.set(n);
        if n.is_multiple_of(4096) && Instant::now() > self.until {
            return Err(Error(
                "This took too long, so Fusion stopped it. Say what kind of thing is meant, such as (p:Person), or keep a path short, such as [*..3].".into(),
            ));
        }
        Ok(())
    }

    fn room(&self, n: usize) -> Result<()> {
        if n > MOST {
            return Err(Error(
                "This makes over a million rows on the way. Add a WHERE, or link the parts of the pattern.".into(),
            ));
        }
        Ok(())
    }

    fn name_of(&self, n: u32) -> String {
        let n = &self.g.nodes()[n as usize];
        ["name", "title", "subject", "text"]
            .iter()
            .find_map(|k| {
                n.props
                    .get(*k)
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
            })
            .unwrap_or(&n.id)
            .to_string()
    }

    fn shown(
        &self,
        v: &V,
        nodes: &mut Vec<Shown>,
        links: &mut Vec<Linked>,
        seen: &mut Seen,
    ) -> Value {
        match v {
            V::Unset | V::Null => Value::Null,
            V::Bool(b) => json!(b),
            V::Int(n) => json!(n),
            V::Float(f) => json!(f),
            V::Text(t) => json!(&**t),
            V::List(l) => l
                .iter()
                .map(|v| self.shown(v, nodes, links, seen))
                .collect(),
            V::Map(m) => Value::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), self.shown(v, nodes, links, seen)))
                    .collect(),
            ),
            V::Node(n) => {
                let x = &self.g.nodes()[*n as usize];
                let name = self.name_of(*n);
                if seen.0.insert(*n) {
                    nodes.push(Shown {
                        id: x.id.clone(),
                        name: name.clone(),
                        labels: x.labels.clone(),
                    });
                }
                json!({"node": x.id, "name": name, "label": x.labels.first()})
            }
            V::Rel(r) => {
                let x = &self.g.rels()[*r as usize];
                // (a link is drawn between two things, so both are in the answer)
                self.shown(&V::Node(x.from), nodes, links, seen);
                self.shown(&V::Node(x.to), nodes, links, seen);
                let id = |n: u32| self.g.nodes()[n as usize].id.clone();
                let (from, to) = (id(x.from), id(x.to));
                if seen.1.insert(*r) {
                    links.push(Linked {
                        from: from.clone(),
                        to: to.clone(),
                        kind: x.kind.clone(),
                    });
                }
                json!({"link": x.kind, "from": from, "to": to})
            }
            V::Path(p) => {
                let mut out = Vec::new();
                for (i, n) in p.0.iter().enumerate() {
                    out.push(self.shown(&V::Node(*n), nodes, links, seen));
                    if let Some(r) = p.1.get(i) {
                        out.push(self.shown(&V::Rel(*r), nodes, links, seen));
                    }
                }
                Value::Array(out)
            }
        }
    }

    // ------------------------------------------------------------------------------------------------- clauses

    fn query(&self, q: &Query) -> Result<(Vec<String>, Vec<Row>)> {
        let (mut names, mut rows) = (Vec::new(), vec![Vec::new()]);
        for (i, c) in q.clauses.iter().enumerate() {
            (names, rows) = match c {
                Clause::Match {
                    optional,
                    patterns,
                    keep,
                } => {
                    // (`… LIMIT 10` straight after needs no more than ten)
                    let enough = match q.clauses.get(i + 1) {
                        Some(Clause::Return(g) | Clause::With(g))
                            if !g.distinct
                                && g.order.is_empty()
                                && g.keep.is_none()
                                && !g.items.iter().any(|i| together(&i.expr)) =>
                        {
                            match &g.limit {
                                Some(_) => Some(self.amount(&g.limit)?.saturating_add(
                                    g.skip.as_ref().map_or(Ok(0), |_| self.amount(&g.skip))?,
                                )),
                                None if matches!(q.clauses[i + 1], Clause::Return(_))
                                    && g.skip.is_none()
                                    && q.then.is_none() =>
                                {
                                    Some(self.l.rows + 1)
                                }
                                None => None,
                            }
                        }
                        _ => None,
                    };
                    self.matching(names, rows, *optional, patterns, keep.as_ref(), enough)?
                }
                Clause::Unwind(e, name) => {
                    let mut out = Vec::new();
                    for row in &rows {
                        let v = self.eval(e, &Env::new(&names, row))?;
                        let all = match v {
                            V::Null => continue,
                            V::List(l) => l,
                            v => Rc::new(vec![v]),
                        };
                        self.room(out.len() + all.len())?;
                        for v in all.iter() {
                            let mut r = row.clone();
                            r.push(v.clone());
                            out.push(r);
                        }
                    }
                    let mut names = names;
                    names.push(name.clone());
                    (names, out)
                }
                Clause::With(g) | Clause::Return(g) => self.give(g, &names, &rows)?,
                Clause::Call(name, take, keep) => {
                    self.call(name, take, keep.as_ref(), names, rows)?
                }
            };
        }
        if let Some((all, next)) = &q.then {
            let (other, more) = self.query(next)?;
            if other.len() != names.len() {
                return Err(Error("Both sides of a UNION need the same columns.".into()));
            }
            self.room(rows.len() + more.len())?;
            rows.extend(more);
            if !all {
                let mut seen = HashSet::new();
                rows.retain(|r| seen.insert(keys(r)));
            }
        }
        Ok((names, rows))
    }

    fn amount(&self, e: &Option<Expr>) -> Result<usize> {
        let Some(e) = e else { return Ok(usize::MAX) };
        match self.eval(e, &Env::new(&[], &[]))? {
            V::Int(n) if n >= 0 => Ok(usize::try_from(n).unwrap_or(usize::MAX)),
            _ => Err(Error("LIMIT and SKIP need a whole number.".into())),
        }
    }

    fn call(
        &self,
        name: &str,
        take: &[(String, String)],
        keep: Option<&Expr>,
        mut names: Vec<String>,
        rows: Vec<Row>,
    ) -> Result<(Vec<String>, Vec<Row>)> {
        let Some(called) = (self.l.call)(&name.to_lowercase(), self.g) else {
            return Err(Error(format!(
                "There's no {name}() here. CALL knows {}.",
                self.l.known.join(", ")
            )));
        };
        let has = |c: &str| {
            if c.eq_ignore_ascii_case("node") {
                Some(0)
            } else {
                called
                    .columns
                    .iter()
                    .position(|k| k.eq_ignore_ascii_case(c))
                    .map(|i| i + 1)
            }
        };
        let all: Vec<(String, String)> = std::iter::once("node")
            .chain(called.columns.iter().copied())
            .map(|c| (c.to_string(), c.to_string()))
            .collect();
        let take = if take.is_empty() { &all[..] } else { take };
        let mut at = Vec::new();
        for (from, to) in take {
            at.push(has(from).ok_or_else(|| {
                let c: Vec<&str> = all.iter().map(|c| c.0.as_str()).collect();
                Error(format!("{name}() gives {}, and no {from}.", c.join(", ")))
            })?);
            names.push(to.clone());
        }
        let mut out = Vec::new();
        for row in &rows {
            for (n, more) in &called.rows {
                self.tick()?;
                let mut r = row.clone();
                r.extend(at.iter().map(|&i| match i {
                    0 => V::Node(*n),
                    i => more.get(i - 1).map_or(V::Null, of),
                }));
                if let Some(k) = keep
                    && truth(&self.eval(k, &Env::new(&names, &r))?)? != Some(true)
                {
                    continue;
                }
                out.push(r);
                self.room(out.len())?;
            }
        }
        Ok((names, out))
    }

    fn give(&self, g: &Give, names: &[String], rows: &[Row]) -> Result<(Vec<String>, Vec<Row>)> {
        let mut out_names: Vec<String> = if g.star { names.to_vec() } else { Vec::new() };
        let kept = out_names.len();
        if g.star && names.is_empty() {
            return Err(Error("There's nothing for * to give yet.".into()));
        }
        for i in &g.items {
            if out_names.contains(&i.name) {
                return Err(Error(format!(
                    "Two columns are called {}. Name one with AS.",
                    i.name
                )));
            }
            out_names.push(i.name.clone());
        }
        let counted: Vec<bool> = g.items.iter().map(|i| together(&i.expr)).collect();
        let grouped = counted.contains(&true) || g.order.iter().any(|(e, _)| together(e));
        // what each row came from: one row, or the rows counted together
        let mut from: Vec<Vec<&Row>> = Vec::new();
        let mut out: Vec<Row> = Vec::new();
        if grouped {
            let mut at: HashMap<String, usize> = HashMap::new();
            for row in rows {
                self.tick()?;
                let env = Env::new(names, row);
                let mut k: Row = row[..kept].to_vec();
                for (i, c) in g.items.iter().zip(&counted) {
                    k.push(if *c {
                        V::Unset
                    } else {
                        self.eval(&i.expr, &env)?
                    });
                }
                let n = *at.entry(keys(&k)).or_insert_with(|| {
                    out.push(k);
                    from.push(Vec::new());
                    out.len() - 1
                });
                from[n].push(row);
            }
            if rows.is_empty() && kept == 0 && counted.iter().all(|c| *c) {
                out.push(vec![V::Unset; g.items.len()]);
                from.push(Vec::new());
            }
            let nothing: Row = vec![V::Null; names.len()];
            for (r, all) in out.iter_mut().zip(&from) {
                for (j, i) in g.items.iter().enumerate().filter(|(j, _)| counted[*j]) {
                    let env = Env {
                        group: Some((names, all)),
                        ..Env::new(names, all.first().copied().unwrap_or(&nothing))
                    };
                    r[kept + j] = self.eval(&i.expr, &env)?;
                }
            }
        } else {
            for row in rows {
                self.tick()?;
                let env = Env::new(names, row);
                let mut r: Row = row[..kept].to_vec();
                for i in &g.items {
                    r.push(self.eval(&i.expr, &env)?);
                }
                out.push(r);
                if !g.order.is_empty() {
                    from.push(vec![row]);
                }
            }
        }
        let mut at: Vec<usize> = (0..out.len()).collect();
        if g.distinct {
            let mut seen = HashSet::new();
            at.retain(|&i| seen.insert(keys(&out[i])));
        }
        if !g.order.is_empty() {
            let nothing: Row = vec![V::Null; names.len()];
            let mut by: HashMap<usize, Row> = HashMap::new();
            for &i in &at {
                self.tick()?;
                let behind = Env::new(names, from[i].first().copied().unwrap_or(&nothing));
                let env = Env {
                    behind: Some(&behind),
                    group: grouped.then_some((names, &from[i][..])),
                    ..Env::new(&out_names, &out[i])
                };
                let k = g
                    .order
                    .iter()
                    .map(|(e, _)| self.eval(e, &env))
                    .collect::<Result<Row>>()?;
                by.insert(i, k);
            }
            at.sort_by(|a, b| {
                by[a]
                    .iter()
                    .zip(&by[b])
                    .zip(&g.order)
                    .map(|((a, b), (_, down))| if *down { order(b, a) } else { order(a, b) })
                    .find(|o| o.is_ne())
                    .unwrap_or(Ordering::Equal)
            });
        }
        let skip = g.skip.as_ref().map_or(Ok(0), |_| self.amount(&g.skip))?;
        let limit = self.amount(&g.limit)?;
        let mut last = Vec::new();
        for i in at.into_iter().skip(skip).take(limit) {
            let row = std::mem::take(&mut out[i]);
            if let Some(k) = &g.keep
                && truth(&self.eval(k, &Env::new(&out_names, &row))?)? != Some(true)
            {
                continue;
            }
            last.push(row);
        }
        Ok((out_names, last))
    }

    // ------------------------------------------------------------------------------------------------- patterns

    fn ready(&self, mut names: Vec<String>, patterns: &[Pattern], keep: Option<&Expr>) -> Ready {
        let mut slot = |v: &Option<String>| {
            v.as_ref().map(|v| {
                names.iter().rposition(|n| n == v).unwrap_or_else(|| {
                    names.push(v.clone());
                    names.len() - 1
                })
            })
        };
        let slots = patterns
            .iter()
            .map(|p| {
                (
                    p.nodes.iter().map(|n| slot(&n.var)).collect(),
                    p.rels.iter().map(|r| slot(&r.var)).collect(),
                    slot(&p.path),
                )
            })
            .collect();
        let kinds = patterns
            .iter()
            .map(|p| {
                p.rels
                    .iter()
                    .map(|r| r.kinds.iter().map(|k| kind(k)).collect())
                    .collect()
            })
            .collect();
        let mut tests = Vec::new();
        if let Some(k) = keep {
            parts(k.clone(), &mut tests);
        }
        let tests = tests
            .into_iter()
            .map(|e| {
                let a = about(&e, &names);
                (e, a)
            })
            .collect();
        Ready {
            patterns: patterns.to_vec(),
            slots,
            kinds,
            names,
            tests,
        }
    }

    fn matching(
        &self,
        names: Vec<String>,
        rows: Vec<Row>,
        optional: bool,
        patterns: &[Pattern],
        keep: Option<&Expr>,
        enough: Option<usize>,
    ) -> Result<(Vec<String>, Vec<Row>)> {
        let known = names.len();
        let m = self.ready(names, patterns, keep);
        let mut out: Vec<Row> = Vec::new();
        for row in rows {
            if enough.is_some_and(|n| out.len() >= n) {
                break;
            }
            let mut r = row;
            r.resize(m.names.len(), V::Unset);
            let before = out.len();
            self.find(&m, known, &mut r, &mut |r| {
                out.push(r.clone());
                self.room(out.len())?;
                Ok(enough.is_none_or(|n| out.len() < n))
            })?;
            if optional && out.len() == before {
                r.truncate(known);
                r.resize(m.names.len(), V::Null);
                out.push(r);
            }
        }
        Ok((m.names, out))
    }

    /// Every way the patterns fit, given to `found` until it says that's enough.
    fn find(&self, m: &Ready, known: usize, row: &mut Row, found: Found<'_>) -> Result<bool> {
        // what's about nothing in the patterns is asked once
        for (e, a) in &m.tests {
            if a.iter().all(|&s| s < known) && !self.holds(m, e, row)? {
                return Ok(true);
            }
        }
        let left: Vec<usize> = (0..m.patterns.len()).collect();
        self.next(m, &left, row, &mut Vec::new(), found)
    }

    fn holds(&self, m: &Ready, e: &Expr, row: &Row) -> Result<bool> {
        Ok(truth(&self.eval(e, &Env::new(&m.names, row))?)? == Some(true))
    }

    /// Puts a value in its slot and asks what can be asked now. `None`: it can't be.
    fn bind(&self, m: &Ready, slot: Option<usize>, v: V, row: &mut Row) -> Result<Option<bool>> {
        let Some(s) = slot else {
            return Ok(Some(false));
        };
        if !matches!(row[s], V::Unset) {
            return Ok((equal(&row[s], &v) == Some(true)).then_some(false));
        }
        row[s] = v;
        for (e, a) in &m.tests {
            if a.contains(&s)
                && a.iter().all(|&i| !matches!(row[i], V::Unset))
                && !self.holds(m, e, row)?
            {
                row[s] = V::Unset;
                return Ok(None);
            }
        }
        Ok(Some(true))
    }

    fn fits(&self, m: &Ready, p: &NodePat, n: u32, row: &Row) -> Result<bool> {
        let x = &self.g.nodes()[n as usize];
        if !p.labels.iter().all(|any| {
            any.iter()
                .any(|l| x.labels.iter().any(|k| k.eq_ignore_ascii_case(l)))
        }) {
            return Ok(false);
        }
        self.props(m, &p.props, &x.props, row)
    }

    fn props(
        &self,
        m: &Ready,
        want: &[(String, Expr)],
        has: &Map<String, Value>,
        row: &Row,
    ) -> Result<bool> {
        for (k, e) in want {
            if equal(&prop(has, k), &self.eval(e, &Env::new(&m.names, row))?) != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What a thing could be, and about how many that is to look at.
    fn could(
        &self,
        m: &Ready,
        p: &NodePat,
        slot: Option<usize>,
        row: &Row,
    ) -> (Option<Vec<u32>>, usize) {
        match slot.map(|s| &row[s]) {
            Some(V::Node(n)) => return (Some(vec![*n]), 0),
            Some(V::Unset) | None => {}
            // (nothing, from an OPTIONAL MATCH before)
            Some(_) => return (Some(Vec::new()), 0),
        }
        let mut best: Option<Vec<u32>> = None;
        for any in &p.labels {
            let mut all: Vec<u32> = any
                .iter()
                .filter_map(|l| self.g.by_label.get(&l.to_lowercase()))
                .flatten()
                .copied()
                .collect();
            if any.len() > 1 {
                all.sort_unstable();
                all.dedup();
            }
            if best.as_ref().is_none_or(|b| all.len() < b.len()) {
                best = Some(all);
            }
        }
        let n = best.as_ref().map_or(self.g.nodes().len(), Vec::len);
        let few = !p.props.is_empty()
            || slot.is_some_and(|s| {
                m.tests
                    .iter()
                    .any(|(e, a)| *a == [s] && matches!(e, Expr::Two(Op::Eq | Op::In, ..)))
            });
        (best, if few { n / 100 + 1 } else { n + 1 })
    }

    fn next(
        &self,
        m: &Ready,
        left: &[usize],
        row: &mut Row,
        used: &mut Vec<u32>,
        found: Found<'_>,
    ) -> Result<bool> {
        if left.is_empty() {
            return found(row);
        }
        let mut best = (usize::MAX, 0, 0);
        for &p in left {
            for (i, n) in m.patterns[p].nodes.iter().enumerate() {
                let cost = self.could(m, n, m.slots[p].0[i], row).1;
                if cost < best.0 {
                    best = (cost, p, i);
                }
            }
        }
        let (_, p, start) = best;
        let rest: Vec<usize> = left.iter().copied().filter(|x| *x != p).collect();
        let pat = &m.patterns[p];
        let slot = m.slots[p].0[start];
        let could = self.could(m, &pat.nodes[start], slot, row).0;
        let all = could.unwrap_or_else(|| (0..self.g.nodes().len() as u32).collect());
        for n in all {
            self.tick()?;
            if !self.fits(m, &pat.nodes[start], n, row)? {
                continue;
            }
            let Some(new) = self.bind(m, slot, V::Node(n), row)? else {
                continue;
            };
            let mut walk = Walk {
                m,
                p,
                start,
                nodes: vec![Vec::new(); pat.nodes.len()],
                rels: vec![Vec::new(); pat.rels.len()],
                rest: &rest,
            };
            walk.nodes[start] = vec![n];
            let go = if pat.short == Short::No {
                self.walk(&mut walk, 0, row, used, found)?
            } else {
                self.shortest(&mut walk, n, row, used, found)?
            };
            if new && let Some(s) = slot {
                row[s] = V::Unset;
            }
            if !go {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The `k`th link from where the walk began: to the right as far as there is, then to the left.
    fn walk(
        &self,
        w: &mut Walk<'_>,
        k: usize,
        row: &mut Row,
        used: &mut Vec<u32>,
        found: Found<'_>,
    ) -> Result<bool> {
        let pat = &w.m.patterns[w.p];
        let right = pat.rels.len() - w.start;
        if k == pat.rels.len() {
            return self.whole(w, row, used, found);
        }
        // the link, where it's from and to, and whether it's read forwards
        let (r, from, to, on) = if k < right {
            (w.start + k, w.start + k, w.start + k + 1, true)
        } else {
            let r = w.start - 1 - (k - right);
            (r, r + 1, r, false)
        };
        let Some(&at) = w.nodes[from].last() else {
            return Ok(true);
        };
        let (min, max) = pat.rels[r]
            .hops
            .map_or((1, 1), |(a, b)| (a, b.unwrap_or(FARTHEST).min(FARTHEST)));
        let hops = Hops {
            r,
            to,
            on,
            min,
            max,
            many: pat.rels[r].hops.is_some(),
        };
        self.hop(w, k, &hops, at, &mut Vec::new(), row, used, found)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one step of a walk that goes back"
    )]
    fn hop(
        &self,
        w: &mut Walk<'_>,
        k: usize,
        h: &Hops,
        at: u32,
        gone: &mut Vec<u32>,
        row: &mut Row,
        used: &mut Vec<u32>,
        found: Found<'_>,
    ) -> Result<bool> {
        self.tick()?;
        let pat = &w.m.patterns[w.p];
        if gone.len() >= h.min && self.fits(w.m, &pat.nodes[h.to], at, row)? {
            let mut links = gone.clone();
            if !h.on {
                links.reverse();
            }
            let v = if h.many {
                list(links.iter().map(|r| V::Rel(*r)).collect())
            } else {
                V::Rel(links[0])
            };
            let slots = &w.m.slots[w.p];
            let (rs, ns) = (slots.1[h.r], slots.0[h.to]);
            if let Some(a) = self.bind(w.m, rs, v, row)? {
                if let Some(b) = self.bind(w.m, ns, V::Node(at), row)? {
                    w.rels[h.r] = links;
                    w.nodes[h.to] = vec![at];
                    let go = self.walk(w, k + 1, row, used, found)?;
                    if b && let Some(s) = ns {
                        row[s] = V::Unset;
                    }
                    if !go {
                        return Ok(false);
                    }
                }
                if a && let Some(s) = rs {
                    row[s] = V::Unset;
                }
            }
        }
        if gone.len() >= h.max {
            return Ok(true);
        }
        for (r, to) in self.around(at, turned(pat.rels[h.r].way, h.on)) {
            self.tick()?;
            if used.contains(&r) || !self.link_fits(w, h.r, r, row)? {
                continue;
            }
            used.push(r);
            gone.push(r);
            let go = self.hop(w, k, h, to, gone, row, used, found)?;
            gone.pop();
            used.pop();
            if !go {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn link_fits(&self, w: &Walk<'_>, at: usize, r: u32, row: &Row) -> Result<bool> {
        let x = &self.g.rels()[r as usize];
        let kinds = &w.m.kinds[w.p][at];
        if !kinds.is_empty() && !kinds.contains(&x.kind) {
            return Ok(false);
        }
        self.props(w.m, &w.m.patterns[w.p].rels[at].props, &x.props, row)
    }

    /// The links at a thing, and where each goes.
    fn around(&self, n: u32, way: Way) -> impl Iterator<Item = (u32, u32)> + '_ {
        let g = self.g;
        let out = (way != Way::Into).then(|| &g.out[n as usize]);
        let into = (way != Way::Out).then(|| &g.into[n as usize]);
        let out = out
            .into_iter()
            .flatten()
            .map(move |&r| (r, g.rels()[r as usize].to));
        let into = into
            .into_iter()
            .flatten()
            .map(move |&r| (r, g.rels()[r as usize].from));
        // (a link to itself is in both)
        out.chain(into.filter(move |(_, from)| way == Way::Into || *from != n))
    }

    /// A pattern is there whole: its path gets its name, and the next pattern its turn.
    fn whole(
        &self,
        w: &Walk<'_>,
        row: &mut Row,
        used: &mut Vec<u32>,
        found: Found<'_>,
    ) -> Result<bool> {
        let slot = w.m.slots[w.p].2;
        let mut new = false;
        if slot.is_some() {
            let links: Vec<u32> = w.rels.iter().flatten().copied().collect();
            let Some(&first) = w.nodes[0].first() else {
                return Ok(true);
            };
            let mut nodes = vec![first];
            for r in &links {
                let x = &self.g.rels()[*r as usize];
                let at = nodes[nodes.len() - 1];
                nodes.push(if x.from == at { x.to } else { x.from });
            }
            match self.bind(w.m, slot, V::Path(Rc::new((nodes, links))), row)? {
                None => return Ok(true),
                Some(n) => new = n,
            }
        }
        let go = self.next(w.m, w.rest, row, used, found)?;
        if new && let Some(s) = slot {
            row[s] = V::Unset;
        }
        Ok(go)
    }

    fn shortest(
        &self,
        w: &mut Walk<'_>,
        from: u32,
        row: &mut Row,
        used: &mut Vec<u32>,
        found: Found<'_>,
    ) -> Result<bool> {
        let pat = &w.m.patterns[w.p];
        let on = w.start == 0;
        let end = 1 - w.start;
        let rel = &pat.rels[0];
        let (min, max) = rel
            .hops
            .map_or((1, 1), |(a, b)| (a, b.unwrap_or(usize::MAX)));
        let (ns, rs) = (w.m.slots[w.p].0[end], w.m.slots[w.p].1[0]);
        let only = match ns.map(|s| &row[s]) {
            Some(V::Node(n)) => Some(*n),
            Some(V::Unset) | None => None,
            Some(_) => return Ok(true),
        };
        // how far each thing is, and by which links it's reached that soon
        let mut far: HashMap<u32, (usize, Vec<(u32, u32)>)> =
            HashMap::from([(from, (0, Vec::new()))]);
        let mut reached = vec![from];
        let mut queue = VecDeque::from([from]);
        while let Some(at) = queue.pop_front() {
            let d = far[&at].0;
            if d >= max || only.is_some_and(|o| far.get(&o).is_some_and(|f| f.0 <= d)) {
                break;
            }
            for (r, to) in self.around(at, turned(rel.way, on)) {
                self.tick()?;
                if !self.link_fits(w, 0, r, row)? {
                    continue;
                }
                match far.get_mut(&to) {
                    None => {
                        far.insert(to, (d + 1, vec![(r, at)]));
                        reached.push(to);
                        queue.push_back(to);
                    }
                    Some(f) if f.0 == d + 1 && pat.short == Short::All => f.1.push((r, at)),
                    Some(_) => {}
                }
            }
        }
        for to in reached {
            if far[&to].0 < min
                || only.is_some_and(|o| o != to)
                || !self.fits(w.m, &pat.nodes[end], to, row)?
            {
                continue;
            }
            // back from the end, by every way there is
            let mut open: Vec<(u32, Vec<u32>)> = vec![(to, Vec::new())];
            while let Some((at, links)) = open.pop() {
                self.tick()?;
                let (d, by) = &far[&at];
                if *d > 0 {
                    for (r, back) in by {
                        let mut l = links.clone();
                        l.push(*r);
                        open.push((*back, l));
                    }
                    self.room(open.len())?;
                    continue;
                }
                let mut links = links;
                if on {
                    links.reverse();
                }
                let v = list(links.iter().map(|r| V::Rel(*r)).collect());
                let Some(a) = self.bind(w.m, rs, v, row)? else {
                    continue;
                };
                let mut go = true;
                if let Some(b) = self.bind(w.m, ns, V::Node(to), row)? {
                    w.rels[0] = links;
                    w.nodes[end] = vec![to];
                    go = self.whole(w, row, used, found)?;
                    if b && let Some(s) = ns {
                        row[s] = V::Unset;
                    }
                }
                if a && let Some(s) = rs {
                    row[s] = V::Unset;
                }
                if !go {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    // ------------------------------------------------------------------------------------------------- expressions

    fn eval(&self, e: &Expr, env: &Env<'_>) -> Result<V> {
        Ok(match e {
            Expr::Lit(l) => match l {
                Lit::Null => V::Null,
                Lit::Bool(b) => V::Bool(*b),
                Lit::Int(n) => V::Int(*n),
                Lit::Float(n) => V::Float(*n),
                Lit::Text(t) => text(t),
            },
            Expr::Var(n) => match env.get(n) {
                Some(V::Unset) | None => {
                    return Err(Error(format!(
                        "{n} isn't the name of anything at that point of the query."
                    )));
                }
                Some(v) => v.clone(),
            },
            Expr::Param(p) => match self.params.get(p) {
                Some(v) => of(v),
                None => return Err(Error(format!("${p} needs a value."))),
            },
            Expr::Prop(a, k) => match self.eval(a, env)? {
                V::Node(n) => {
                    let n = &self.g.nodes()[n as usize];
                    prop(&n.props, k)
                }
                V::Rel(r) => prop(&self.g.rels()[r as usize].props, k),
                V::Map(m) => m
                    .iter()
                    .find(|(x, _)| x == k)
                    .map_or(V::Null, |(_, v)| v.clone()),
                V::Null => V::Null,
                _ => return Err(Error(format!("Only things, links and maps have a .{k}."))),
            },
            Expr::At(a, i) => match (self.eval(a, env)?, self.eval(i, env)?) {
                (V::Null, _) | (_, V::Null) => V::Null,
                (V::List(l), V::Int(i)) => {
                    let i = if i < 0 { i + l.len() as i64 } else { i };
                    usize::try_from(i)
                        .ok()
                        .and_then(|i| l.get(i))
                        .cloned()
                        .unwrap_or(V::Null)
                }
                (V::Map(m), V::Text(k)) => m
                    .iter()
                    .find(|(x, _)| **x == *k)
                    .map_or(V::Null, |(_, v)| v.clone()),
                (V::Node(n), V::Text(k)) => prop(&self.g.nodes()[n as usize].props, &k),
                (V::Rel(r), V::Text(k)) => prop(&self.g.rels()[r as usize].props, &k),
                _ => {
                    return Err(Error(
                        "[ ] takes a number for a list, or a name in quotes for a thing.".into(),
                    ));
                }
            },
            Expr::Slice(a, b, c) => {
                let V::List(l) = self.eval(a, env)? else {
                    return Ok(V::Null);
                };
                let end = |e: &Option<Box<Expr>>, or: usize| -> Result<Option<usize>> {
                    Ok(match e {
                        None => Some(or),
                        Some(e) => match self.eval(e, env)? {
                            V::Int(i) if i < 0 => Some((i + l.len() as i64).max(0) as usize),
                            V::Int(i) => Some((i as usize).min(l.len())),
                            _ => None,
                        },
                    })
                };
                match (end(b, 0)?, end(c, l.len())?) {
                    (Some(b), Some(c)) => list(l.get(b..c.max(b)).unwrap_or_default().to_vec()),
                    _ => V::Null,
                }
            }
            Expr::Labels(a, want) => match self.eval(a, env)? {
                V::Node(n) => {
                    let has = &self.g.nodes()[n as usize].labels;
                    V::Bool(want.iter().all(|any| {
                        any.iter()
                            .any(|l| has.iter().any(|h| h.eq_ignore_ascii_case(l)))
                    }))
                }
                V::Rel(r) => {
                    let k = &self.g.rels()[r as usize].kind;
                    V::Bool(want.iter().all(|any| any.iter().any(|l| kind(l) == *k)))
                }
                _ => V::Null,
            },
            Expr::List(l) => list(l.iter().map(|e| self.eval(e, env)).collect::<Result<_>>()?),
            Expr::Map(m) => V::Map(Rc::new(
                m.iter()
                    .map(|(k, e)| Ok((k.clone(), self.eval(e, env)?)))
                    .collect::<Result<_>>()?,
            )),
            Expr::Not(a) => maybe(truth(&self.eval(a, env)?)?.map(|b| !b)),
            Expr::Minus(a) => match self.eval(a, env)? {
                V::Int(n) => n.checked_neg().map_or(V::Null, V::Int),
                V::Float(n) => V::Float(-n),
                V::Null => V::Null,
                _ => return Err(Error("Only a number can have a minus.".into())),
            },
            Expr::IsNull(a, not) => V::Bool(matches!(self.eval(a, env)?, V::Null) != *not),
            Expr::Two(op, a, b) => self.two(*op, a, b, env)?,
            Expr::Case(of, when, other) => {
                let of = of.as_ref().map(|e| self.eval(e, env)).transpose()?;
                for (a, b) in when {
                    let a = self.eval(a, env)?;
                    let yes = match &of {
                        Some(o) => equal(o, &a) == Some(true),
                        None => truth(&a)? == Some(true),
                    };
                    if yes {
                        return self.eval(b, env);
                    }
                }
                other.as_ref().map_or(Ok(V::Null), |e| self.eval(e, env))?
            }
            Expr::Each {
                var,
                list: l,
                keep,
                give,
            } => {
                let l = match self.eval(l, env)? {
                    V::List(l) => l,
                    V::Null => return Ok(V::Null),
                    _ => return Err(Error("After IN there should be a list.".into())),
                };
                let name = [var.clone()];
                let mut out = Vec::new();
                for v in l.iter() {
                    self.tick()?;
                    let row = [v.clone()];
                    let env = Env {
                        behind: Some(env),
                        group: env.group,
                        ..Env::new(&name, &row)
                    };
                    if let Some(k) = keep
                        && truth(&self.eval(k, &env)?)? != Some(true)
                    {
                        continue;
                    }
                    out.push(match give {
                        Some(g) => self.eval(g, &env)?,
                        None => v.clone(),
                    });
                }
                list(out)
            }
            Expr::Of {
                how,
                var,
                list: l,
                test,
            } => {
                let l = match self.eval(l, env)? {
                    V::List(l) => l,
                    V::Null => return Ok(V::Null),
                    _ => return Err(Error("After IN there should be a list.".into())),
                };
                let name = [var.clone()];
                let (mut yes, mut unsure) = (0, 0);
                for v in l.iter() {
                    self.tick()?;
                    let row = [v.clone()];
                    let env = Env {
                        behind: Some(env),
                        ..Env::new(&name, &row)
                    };
                    match truth(&self.eval(test, &env)?)? {
                        Some(true) => yes += 1,
                        None => unsure += 1,
                        Some(false) => {}
                    }
                }
                let no = l.len() - yes - unsure;
                maybe(match how {
                    Quantity::All if no > 0 => Some(false),
                    Quantity::Any if yes > 0 => Some(true),
                    Quantity::None if yes > 0 => Some(false),
                    Quantity::Single if yes > 1 => Some(false),
                    _ if unsure > 0 => None,
                    Quantity::All | Quantity::None => Some(true),
                    Quantity::Any => Some(false),
                    Quantity::Single => Some(yes == 1),
                })
            }
            Expr::There {
                patterns,
                keep,
                count,
            } => {
                let (names, mut row) = env.all();
                let known = names.len();
                let m = self.ready(names, patterns, keep.as_deref());
                row.resize(m.names.len(), V::Unset);
                let mut n = 0i64;
                self.find(&m, known, &mut row, &mut |_| {
                    n += 1;
                    Ok(*count)
                })?;
                if *count { V::Int(n) } else { V::Bool(n > 0) }
            }
            Expr::Call {
                name,
                distinct,
                star,
                args,
            } => {
                if TOGETHER.contains(&name.as_str()) && (args.len() < 2 || name == "percentilecont")
                {
                    return self.counted(name, *distinct, *star, args, env);
                }
                let v = args
                    .iter()
                    .map(|a| self.eval(a, env))
                    .collect::<Result<Vec<_>>>()?;
                self.function(name, &v)?
            }
        })
    }

    fn two(&self, op: Op, a: &Expr, b: &Expr, env: &Env<'_>) -> Result<V> {
        // (what's said first can settle it)
        if matches!(op, Op::And | Op::Or) {
            let stop = op == Op::Or;
            let a = truth(&self.eval(a, env)?)?;
            if a == Some(stop) {
                return Ok(V::Bool(stop));
            }
            let b = truth(&self.eval(b, env)?)?;
            return Ok(if b == Some(stop) {
                V::Bool(stop)
            } else if a.is_none() || b.is_none() {
                V::Null
            } else {
                V::Bool(!stop)
            });
        }
        let (a, b) = (self.eval(a, env)?, self.eval(b, env)?);
        let sized = |n: usize| {
            if n > LONGEST {
                Err(Error("This makes a text or a list that's too long.".into()))
            } else {
                Ok(())
            }
        };
        Ok(match op {
            Op::And | Op::Or => V::Null,
            Op::Xor => match (truth(&a)?, truth(&b)?) {
                (Some(a), Some(b)) => V::Bool(a != b),
                _ => V::Null,
            },
            Op::Eq => maybe(equal(&a, &b)),
            Op::Ne => maybe(equal(&a, &b).map(|e| !e)),
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let same = matches!(
                    (&a, &b),
                    (V::Text(_), V::Text(_)) | (V::Bool(_), V::Bool(_)) | (V::List(_), V::List(_))
                ) || (number(&a).is_some() && number(&b).is_some());
                if !same {
                    return Ok(V::Null);
                }
                let o = order(&a, &b);
                V::Bool(match op {
                    Op::Lt => o.is_lt(),
                    Op::Le => o.is_le(),
                    Op::Gt => o.is_gt(),
                    _ => o.is_ge(),
                })
            }
            Op::Starts | Op::Ends | Op::Contains | Op::Matches => {
                let (V::Text(a), V::Text(b)) = (&a, &b) else {
                    return Ok(V::Null);
                };
                V::Bool(match op {
                    Op::Starts => a.starts_with(&**b),
                    Op::Ends => a.ends_with(&**b),
                    Op::Contains => a.contains(&**b),
                    _ => {
                        let mut known = self.regexes.borrow_mut();
                        if !known.contains_key(&**b) {
                            // (all of it has to fit, as in Cypher)
                            let r = regex::Regex::new(&format!("^(?:{b})$")).map_err(|_| {
                                Error(format!("“{b}” isn't a pattern Fusion can read."))
                            })?;
                            known.insert(b.to_string(), r);
                        }
                        known[&**b].is_match(a)
                    }
                })
            }
            Op::In => match (&a, &b) {
                (_, V::Null) => V::Null,
                (_, V::List(l)) => {
                    let mut unsure = false;
                    for v in l.iter() {
                        match equal(&a, v) {
                            Some(true) => return Ok(V::Bool(true)),
                            None => unsure = true,
                            Some(false) => {}
                        }
                    }
                    if unsure { V::Null } else { V::Bool(false) }
                }
                _ => {
                    return Err(Error(
                        "After IN there should be a list, such as ['a', 'b'].".into(),
                    ));
                }
            },
            Op::Add => match (&a, &b) {
                (V::List(x), V::List(y)) => {
                    sized(x.len() + y.len())?;
                    list(x.iter().chain(y.iter()).cloned().collect())
                }
                (V::List(x), y) => {
                    sized(x.len() + 1)?;
                    list(x.iter().cloned().chain([y.clone()]).collect())
                }
                (x, V::List(y)) => {
                    sized(y.len() + 1)?;
                    list([x.clone()].into_iter().chain(y.iter().cloned()).collect())
                }
                (V::Null, _) | (_, V::Null) => V::Null,
                (V::Text(_), _) | (_, V::Text(_)) => {
                    let t = format!("{}{}", self.written(&a), self.written(&b));
                    sized(t.len())?;
                    text(t)
                }
                _ => sum(op, &a, &b)?,
            },
            Op::Sub | Op::Mul | Op::Div | Op::Rem | Op::Pow => sum(op, &a, &b)?,
        })
    }

    /// A value as text.
    fn written(&self, v: &V) -> String {
        match v {
            V::Text(t) => t.to_string(),
            V::Int(n) => n.to_string(),
            V::Float(f) => f.to_string(),
            V::Bool(b) => b.to_string(),
            V::Node(n) => self.name_of(*n),
            V::Rel(r) => self.g.rels()[*r as usize].kind.clone(),
            v => self
                .shown(v, &mut Vec::new(), &mut Vec::new(), &mut Seen::default())
                .to_string(),
        }
    }

    fn counted(
        &self,
        name: &str,
        distinct: bool,
        star: bool,
        args: &[Expr],
        env: &Env<'_>,
    ) -> Result<V> {
        let Some((names, rows)) = env.group else {
            return Err(Error(format!(
                "{name}() can be in RETURN, WITH or ORDER BY, not here."
            )));
        };
        if star {
            return Ok(V::Int(rows.len() as i64));
        }
        let Some(e) = args.first() else {
            return Err(Error(format!("{name}() needs to know of what.")));
        };
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for r in rows {
            self.tick()?;
            let v = self.eval(e, &Env::new(names, r))?;
            if !matches!(v, V::Null) && (!distinct || seen.insert(key(&v))) {
                all.push(v);
            }
        }
        let numbers = || {
            all.iter()
                .map(|v| number(v).ok_or_else(|| Error(format!("{name}() needs numbers."))))
                .collect::<Result<Vec<f64>>>()
        };
        let mean = |n: &[f64]| n.iter().sum::<f64>() / n.len() as f64;
        Ok(match name {
            "count" => V::Int(all.len() as i64),
            "collect" => list(all),
            "min" => all.into_iter().min_by(order).unwrap_or(V::Null),
            "max" => all.into_iter().max_by(order).unwrap_or(V::Null),
            "sum" => {
                let whole = all.iter().try_fold(0i64, |a, v| match v {
                    V::Int(n) => a.checked_add(*n),
                    _ => None,
                });
                match whole {
                    Some(n) => V::Int(n),
                    None => V::Float(numbers()?.iter().sum()),
                }
            }
            _ => {
                let mut n = numbers()?;
                if n.is_empty() {
                    return Ok(V::Null);
                }
                match name {
                    "avg" => V::Float(mean(&n)),
                    "stdev" if n.len() < 2 => V::Float(0.0),
                    "stdev" => {
                        let m = mean(&n);
                        V::Float(
                            (n.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n.len() - 1) as f64)
                                .sqrt(),
                        )
                    }
                    _ => {
                        let p = match args.get(1) {
                            Some(e) => number(&self.eval(e, env)?)
                                .filter(|p| (0.0..=1.0).contains(p))
                                .ok_or_else(|| {
                                    Error("percentileCont needs a number from 0 to 1.".into())
                                })?,
                            None => 0.5,
                        };
                        n.sort_by(f64::total_cmp);
                        let at = p * (n.len() - 1) as f64;
                        let (a, b) = (n[at.floor() as usize], n[at.ceil() as usize]);
                        V::Float(a + (b - a) * at.fract())
                    }
                }
            }
        })
    }

    fn function(&self, name: &str, v: &[V]) -> Result<V> {
        let wants = |n: usize| -> Result<()> {
            if v.len() == n {
                Ok(())
            } else {
                Err(Error(format!(
                    "{name}() takes {n} value{}.",
                    if n == 1 { "" } else { "s" }
                )))
            }
        };
        match name {
            "coalesce" => {
                return Ok(v
                    .iter()
                    .find(|v| !matches!(v, V::Null))
                    .cloned()
                    .unwrap_or(V::Null));
            }
            "range" => {
                let n = |i: usize| match v.get(i) {
                    Some(V::Int(n)) => Ok(*n),
                    _ => Err(Error(
                        "range() takes whole numbers: from, to and a step.".into(),
                    )),
                };
                let (a, b, step) = (n(0)?, n(1)?, if v.len() > 2 { n(2)? } else { 1 });
                if step == 0 {
                    return Err(Error("The step of range() can't be 0.".into()));
                }
                let mut out = Vec::new();
                let mut i = a;
                while (step > 0 && i <= b) || (step < 0 && i >= b) {
                    out.push(V::Int(i));
                    self.room(out.len())?;
                    match i.checked_add(step) {
                        Some(n) => i = n,
                        None => break,
                    }
                }
                return Ok(list(out));
            }
            _ => {}
        }
        let known = [
            "id",
            "elementid",
            "labels",
            "type",
            "properties",
            "keys",
            "nodes",
            "relationships",
            "length",
            "size",
            "head",
            "last",
            "tail",
            "reverse",
            "tolower",
            "lower",
            "toupper",
            "upper",
            "trim",
            "tostring",
            "tointeger",
            "tofloat",
            "toboolean",
            "abs",
            "ceil",
            "floor",
            "round",
            "sqrt",
            "sign",
            "degree",
            "startnode",
            "endnode",
            "replace",
            "split",
            "substring",
            "left",
            "right",
        ];
        if !known.contains(&name) {
            return Err(Error(format!("There's no {name}() here.")));
        }
        if matches!(v.first(), Some(V::Null)) {
            return Ok(V::Null);
        }
        let a = v
            .first()
            .ok_or_else(|| Error(format!("{name}() needs a value.")))?;
        let bad = || Error(format!("{name}() can't take that kind of value."));
        match name {
            "replace" => {
                wants(3)?;
                let (V::Text(a), V::Text(b), V::Text(c)) = (a, &v[1], &v[2]) else {
                    return Ok(V::Null);
                };
                if a.len().saturating_mul(c.len() + 1) > LONGEST {
                    return Err(Error("This makes a text that's too long.".into()));
                }
                return Ok(text(a.replace(&**b, c)));
            }
            "split" => {
                wants(2)?;
                let (V::Text(a), V::Text(b)) = (a, &v[1]) else {
                    return Ok(V::Null);
                };
                return Ok(list(a.split(&**b).map(text).collect()));
            }
            "substring" | "left" | "right" => {
                let V::Text(a) = a else { return Err(bad()) };
                let n = |i: usize| match v.get(i) {
                    Some(V::Int(n)) if *n >= 0 => Ok(*n as usize),
                    _ => Err(Error(format!(
                        "{name}() needs a whole number after the text."
                    ))),
                };
                let len = a.chars().count();
                let (from, many) = match name {
                    "left" => (0, n(1)?),
                    "right" => (len.saturating_sub(n(1)?), len),
                    _ => (n(1)?, if v.len() > 2 { n(2)? } else { len }),
                };
                return Ok(text(a.chars().skip(from).take(many).collect::<String>()));
            }
            "round" if v.len() == 2 => {
                let (Some(x), V::Int(p)) = (number(a), &v[1]) else {
                    return Err(bad());
                };
                let k = 10f64.powi((*p).clamp(0, 15) as i32);
                return Ok(V::Float((x * k).round() / k));
            }
            _ => wants(1)?,
        }
        let rels = |l: &[u32]| list(l.iter().map(|r| V::Rel(*r)).collect());
        let float = |f: fn(f64) -> f64| number(a).map(|n| V::Float(f(n))).ok_or_else(bad);
        Ok(match (name, a) {
            ("id" | "elementid", V::Node(n)) => text(&self.g.nodes()[*n as usize].id),
            ("id" | "elementid", V::Rel(r)) => V::Int(i64::from(*r)),
            ("labels", V::Node(n)) => list(
                self.g.nodes()[*n as usize]
                    .labels
                    .iter()
                    .map(text)
                    .collect(),
            ),
            ("type", V::Rel(r)) => text(&self.g.rels()[*r as usize].kind),
            ("startnode", V::Rel(r)) => V::Node(self.g.rels()[*r as usize].from),
            ("endnode", V::Rel(r)) => V::Node(self.g.rels()[*r as usize].to),
            ("degree", V::Node(n)) => V::Int(self.around(*n, Way::Both).count() as i64),
            ("properties", V::Node(n)) => {
                of(&Value::Object(self.g.nodes()[*n as usize].props.clone()))
            }
            ("properties", V::Rel(r)) => {
                of(&Value::Object(self.g.rels()[*r as usize].props.clone()))
            }
            ("properties", V::Map(_)) => a.clone(),
            ("keys", V::Node(n)) => {
                let p = &self.g.nodes()[*n as usize].props;
                list(
                    p.iter()
                        .filter(|(_, v)| !v.is_null())
                        .map(|(k, _)| text(k))
                        .collect(),
                )
            }
            ("keys", V::Rel(r)) => {
                list(self.g.rels()[*r as usize].props.keys().map(text).collect())
            }
            ("keys", V::Map(m)) => list(m.iter().map(|(k, _)| text(k)).collect()),
            ("nodes", V::Path(p)) => list(p.0.iter().map(|n| V::Node(*n)).collect()),
            ("relationships", V::Path(p)) => rels(&p.1),
            ("length", V::Path(p)) => V::Int(p.1.len() as i64),
            ("length" | "size", V::List(l)) => V::Int(l.len() as i64),
            ("length" | "size", V::Text(t)) => V::Int(t.chars().count() as i64),
            ("head", V::List(l)) => l.first().cloned().unwrap_or(V::Null),
            ("last", V::List(l)) => l.last().cloned().unwrap_or(V::Null),
            ("tail", V::List(l)) => list(l.iter().skip(1).cloned().collect()),
            ("reverse", V::List(l)) => list(l.iter().rev().cloned().collect()),
            ("reverse", V::Text(t)) => text(t.chars().rev().collect::<String>()),
            ("tolower" | "lower", V::Text(t)) => text(t.to_lowercase()),
            ("toupper" | "upper", V::Text(t)) => text(t.to_uppercase()),
            ("trim", V::Text(t)) => text(t.trim()),
            ("tostring", v) => text(self.written(v)),
            ("tointeger", V::Int(_)) | ("tofloat", V::Float(_)) | ("toboolean", V::Bool(_)) => {
                a.clone()
            }
            ("tointeger", V::Float(f)) => V::Int(*f as i64),
            ("tointeger", V::Text(t)) => t
                .trim()
                .parse::<f64>()
                .map_or(V::Null, |f| V::Int(f as i64)),
            ("tofloat", V::Int(n)) => V::Float(*n as f64),
            ("tofloat", V::Text(t)) => t.trim().parse().map_or(V::Null, V::Float),
            ("toboolean", V::Text(t)) => t.trim().to_lowercase().parse().map_or(V::Null, V::Bool),
            ("abs", V::Int(n)) => n.checked_abs().map_or(V::Null, V::Int),
            ("sign", _) => V::Int(
                number(a)
                    .map(|n| if n > 0.0 { 1 } else { -i64::from(n < 0.0) })
                    .ok_or_else(bad)?,
            ),
            ("abs", _) => float(f64::abs)?,
            ("ceil", _) => float(f64::ceil)?,
            ("floor", _) => float(f64::floor)?,
            ("round", _) => float(f64::round)?,
            ("sqrt", _) => float(f64::sqrt)?,
            _ => return Err(bad()),
        })
    }
}

/// Where a walk through one pattern is.
struct Walk<'a> {
    m: &'a Ready,
    p: usize,
    start: usize,
    /// The thing at each place, once it's there.
    nodes: Vec<Vec<u32>>,
    rels: Vec<Vec<u32>>,
    rest: &'a [usize],
}

/// One link of a pattern, or a run of them.
struct Hops {
    r: usize,
    to: usize,
    on: bool,
    min: usize,
    max: usize,
    many: bool,
}

/// A direction read from the other end.
fn turned(way: Way, on: bool) -> Way {
    match (way, on) {
        (Way::Out, false) => Way::Into,
        (Way::Into, false) => Way::Out,
        (w, _) => w,
    }
}

fn prop(has: &Map<String, Value>, k: &str) -> V {
    has.get(k)
        .or_else(|| {
            has.iter()
                .find(|(x, _)| x.eq_ignore_ascii_case(k))
                .map(|(_, v)| v)
        })
        .map_or(V::Null, of)
}

fn sum(op: Op, a: &V, b: &V) -> Result<V> {
    if matches!(a, V::Null) || matches!(b, V::Null) {
        return Ok(V::Null);
    }
    let large = || Error("A number got too large.".into());
    if let (V::Int(a), V::Int(b)) = (a, b) {
        match op {
            Op::Add => return a.checked_add(*b).map(V::Int).ok_or_else(large),
            Op::Sub => return a.checked_sub(*b).map(V::Int).ok_or_else(large),
            Op::Mul => return a.checked_mul(*b).map(V::Int).ok_or_else(large),
            Op::Div | Op::Rem if *b == 0 => return Err(Error("Something is divided by 0.".into())),
            Op::Div => return a.checked_div(*b).map(V::Int).ok_or_else(large),
            Op::Rem => return a.checked_rem(*b).map(V::Int).ok_or_else(large),
            _ => {}
        }
    }
    let (Some(a), Some(b)) = (number(a), number(b)) else {
        return Err(Error("Sums need numbers.".into()));
    };
    Ok(V::Float(match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        Op::Div => a / b,
        Op::Rem => a % b,
        _ => a.powf(b),
    }))
}
