//! JSONPath as Step Functions reads it (Jayway's dialect, the subset ASL documents use).
//!
//! - Roots: `$` (the state's input or result), `$$` (the context object), `$name` (a variable, JSONPath `Assign`).
//! - Steps: `.name`, `['name']` / `["name"]`, `[n]` (negative from the end), `[*]` / `.*`, `[a:b:c]` slices,
//!   `[0,2]` / `['a','b']` unions, `..name` / `..*` / `..[n]` recursive descent, and `[?(<filter>)]` filters with
//!   `@` paths, `== != < <= > >=`, `&&`, `||`, `!`, brackets and literals (numbers, quoted texts, true, false, null).
//! - A *definite* path (names and indexes only) gives one value, and fails when nothing is there; any other path gives
//!   the list of what it matched (possibly empty), as Jayway does.
//! - A *reference path* (`ResultPath`) is a definite path over `$` without negative indexes.

use serde_json::{Map, Value};

/// Where a path starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    /// `$`
    Doc,
    /// `$$`
    Context,
    /// `$name`
    Var(String),
}

/// One step of a path.
#[derive(Clone, Debug, PartialEq)]
pub enum Seg {
    Child(String),
    Index(i64),
    Wild,
    Slice(Option<i64>, Option<i64>, Option<i64>),
    Union(Vec<Seg>),
    /// `..` followed by a step: that step applied to the node and every node under it.
    Descend(Box<Seg>),
    Filter(Box<Expr>),
}

/// A filter's test.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Or(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cmp(Operand, Op, Operand),
    Exists(Operand),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// `@...`, relative to the element tested.
    At(Vec<Seg>),
    /// `$...`, from the document.
    Abs(Vec<Seg>),
    Lit(Value),
}

/// A parsed path.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub root: Root,
    pub segs: Vec<Seg>,
    pub text: String,
}

/// What a path may start from.
#[derive(Clone, Copy)]
pub struct Roots<'a> {
    pub doc: &'a Value,
    pub ctx: &'a Value,
    pub vars: &'a Map<String, Value>,
}

/// Whether a text is a variable's name: a letter or `_`, then letters, digits and `_`.
pub fn var_name_ok(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s.len() <= 80
}

impl Path {
    /// Reads a path; the error says what's wrong with it.
    pub fn parse(text: &str) -> Result<Path, String> {
        let t = text.trim();
        let mut p = Parser {
            s: t.as_bytes(),
            i: 0,
        };
        let root = if t.starts_with("$$") {
            p.i = 2;
            Root::Context
        } else if t.starts_with('$') {
            p.i = 1;
            let name = p.ident();
            if name.is_empty() {
                Root::Doc
            } else {
                Root::Var(name)
            }
        } else {
            return Err(format!("the path '{text}' doesn't start with $"));
        };
        let segs = p
            .segs(false)
            .map_err(|e| format!("the path '{text}': {e}"))?;
        if p.i < p.s.len() {
            return Err(format!(
                "the path '{text}': unexpected '{}'",
                String::from_utf8_lossy(&p.s[p.i..])
            ));
        }
        Ok(Path {
            root,
            segs,
            text: t.to_string(),
        })
    }

    /// Names and indexes only: one value, not a list.
    pub fn definite(&self) -> bool {
        self.segs
            .iter()
            .all(|s| matches!(s, Seg::Child(_) | Seg::Index(_)))
    }

    /// A path `ResultPath` may name: `$`, then names and indexes from 0.
    pub fn is_reference(&self) -> bool {
        self.root == Root::Doc
            && self.segs.iter().all(|s| match s {
                Seg::Child(_) => true,
                Seg::Index(i) => *i >= 0,
                _ => false,
            })
    }

    /// Every value it matches.
    pub fn select<'a>(&self, roots: Roots<'a>) -> Result<Vec<&'a Value>, String> {
        let start: &'a Value = match &self.root {
            Root::Doc => roots.doc,
            Root::Context => roots.ctx,
            Root::Var(n) => roots
                .vars
                .get(n)
                .ok_or_else(|| format!("there's no variable ${n}"))?,
        };
        Ok(walk(vec![start], &self.segs, roots.doc))
    }

    /// Its value: the one value of a definite path (an error when nothing is there), else the list of matches.
    pub fn value(&self, roots: Roots<'_>) -> Result<Value, String> {
        let got = self.select(roots)?;
        if self.definite() {
            got.first().map(|v| (*v).clone()).ok_or_else(|| {
                format!(
                    "the JSONPath '{}' could not be found in the input",
                    self.text
                )
            })
        } else {
            Ok(Value::Array(got.into_iter().cloned().collect()))
        }
    }
}

fn walk<'a>(mut nodes: Vec<&'a Value>, segs: &[Seg], doc: &'a Value) -> Vec<&'a Value> {
    for seg in segs {
        let mut next = Vec::new();
        for n in nodes {
            apply(seg, n, doc, &mut next);
        }
        nodes = next;
    }
    nodes
}

fn index_of(len: usize, i: i64) -> Option<usize> {
    let len = i64::try_from(len).ok()?;
    let i = if i < 0 { len + i } else { i };
    (0..len)
        .contains(&i)
        .then(|| usize::try_from(i).ok())
        .flatten()
}

fn apply<'a>(seg: &Seg, n: &'a Value, doc: &'a Value, out: &mut Vec<&'a Value>) {
    match seg {
        Seg::Child(name) => {
            if let Some(v) = n.as_object().and_then(|o| o.get(name)) {
                out.push(v);
            }
        }
        Seg::Index(i) => {
            if let Some(a) = n.as_array()
                && let Some(k) = index_of(a.len(), *i)
            {
                out.push(&a[k]);
            }
        }
        Seg::Wild => match n {
            Value::Array(a) => out.extend(a.iter()),
            Value::Object(o) => out.extend(o.values()),
            _ => {}
        },
        Seg::Slice(a, b, c) => {
            if let Some(arr) = n.as_array() {
                for k in slice(arr.len(), *a, *b, *c) {
                    out.push(&arr[k]);
                }
            }
        }
        Seg::Union(parts) => {
            for p in parts {
                apply(p, n, doc, out);
            }
        }
        Seg::Descend(inner) => {
            let mut all = Vec::new();
            descend(n, &mut all);
            for d in all {
                apply(inner, d, doc, out);
            }
        }
        Seg::Filter(e) => match n {
            Value::Array(a) => out.extend(a.iter().filter(|el| test(e, el, doc))),
            Value::Object(o) => out.extend(o.values().filter(|el| test(e, el, doc))),
            _ => {}
        },
    }
}

fn descend<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(n);
    match n {
        Value::Array(a) => a.iter().for_each(|v| descend(v, out)),
        Value::Object(o) => o.values().for_each(|v| descend(v, out)),
        _ => {}
    }
}

fn slice(len: usize, a: Option<i64>, b: Option<i64>, c: Option<i64>) -> Vec<usize> {
    let n = i64::try_from(len).unwrap_or(i64::MAX);
    let step = c.unwrap_or(1);
    if step == 0 {
        return Vec::new();
    }
    let norm = |x: i64| if x < 0 { (n + x).max(0) } else { x.min(n) };
    let mut out = Vec::new();
    if step > 0 {
        let (mut i, end) = (norm(a.unwrap_or(0)), norm(b.unwrap_or(n)));
        while i < end {
            out.push(i);
            i += step;
        }
    } else {
        let start = a.map_or(n - 1, |x| if x < 0 { n + x } else { x.min(n - 1) });
        let end = b.map_or(-1, |x| if x < 0 { (n + x).max(-1) } else { x });
        let mut i = start;
        while i > end {
            if i >= 0 {
                out.push(i);
            }
            i += step;
        }
    }
    out.into_iter()
        .filter_map(|i| usize::try_from(i).ok())
        .collect()
}

fn operand<'a>(o: &'a Operand, el: &'a Value, doc: &'a Value) -> Option<&'a Value> {
    match o {
        Operand::Lit(v) => Some(v),
        Operand::At(segs) => walk(vec![el], segs, doc).into_iter().next(),
        Operand::Abs(segs) => walk(vec![doc], segs, doc).into_iter().next(),
    }
}

fn test(e: &Expr, el: &Value, doc: &Value) -> bool {
    match e {
        Expr::Or(a, b) => test(a, el, doc) || test(b, el, doc),
        Expr::And(a, b) => test(a, el, doc) && test(b, el, doc),
        Expr::Not(a) => !test(a, el, doc),
        Expr::Exists(o) => operand(o, el, doc).is_some(),
        Expr::Cmp(a, op, b) => {
            let (Some(x), Some(y)) = (operand(a, el, doc), operand(b, el, doc)) else {
                return false;
            };
            compare(x, *op, y)
        }
    }
}

fn compare(x: &Value, op: Op, y: &Value) -> bool {
    use std::cmp::Ordering;
    let ord = match (x, y) {
        (Value::Number(a), Value::Number(b)) => a
            .as_f64()
            .zip(b.as_f64())
            .and_then(|(a, b)| a.partial_cmp(&b)),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        _ => {
            return match op {
                Op::Eq => x == y,
                Op::Ne => x != y,
                _ => false,
            };
        }
    };
    let Some(ord) = ord else { return false };
    match op {
        Op::Eq => ord == Ordering::Equal,
        Op::Ne => ord != Ordering::Equal,
        Op::Lt => ord == Ordering::Less,
        Op::Le => ord != Ordering::Greater,
        Op::Gt => ord == Ordering::Greater,
        Op::Ge => ord != Ordering::Less,
    }
}

struct Parser<'s> {
    s: &'s [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn at(&self, lit: &str) -> bool {
        self.s[self.i..].starts_with(lit.as_bytes())
    }

    fn ws(&mut self) {
        while self.peek().is_some_and(|c| c == b' ') {
            self.i += 1;
        }
    }

    fn ident(&mut self) -> String {
        let start = self.i;
        while let Some(c) = self.peek() {
            // names may hold anything but the path's own marks (Jayway's dot-notation is as loose)
            if c == b'.'
                || c == b'['
                || c == b' '
                || c == b')'
                || c == b'='
                || c == b'!'
                || c == b'<'
                || c == b'>'
                || c == b'&'
                || c == b'|'
                || c == b','
                || c == b']'
            {
                break;
            }
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }

    /// Steps until the end, or (in a filter) until something that isn't a step.
    fn segs(&mut self, in_filter: bool) -> Result<Vec<Seg>, String> {
        let mut out = Vec::new();
        loop {
            if self.at("..") {
                self.i += 2;
                let inner = if self.peek() == Some(b'[') {
                    self.bracket()?
                } else if self.peek() == Some(b'*') {
                    self.i += 1;
                    Seg::Wild
                } else {
                    let n = self.ident();
                    if n.is_empty() {
                        return Err("nothing after '..'".into());
                    }
                    Seg::Child(n)
                };
                out.push(Seg::Descend(Box::new(inner)));
            } else if self.peek() == Some(b'.') {
                self.i += 1;
                if self.peek() == Some(b'*') {
                    self.i += 1;
                    out.push(Seg::Wild);
                } else {
                    let n = self.ident();
                    if n.is_empty() {
                        return Err("a name is missing after '.'".into());
                    }
                    out.push(Seg::Child(n));
                }
            } else if self.peek() == Some(b'[') {
                out.push(self.bracket()?);
            } else {
                let _ = in_filter;
                return Ok(out);
            }
        }
    }

    fn quoted(&mut self) -> Result<String, String> {
        let q = self.peek().ok_or("a quote is missing")?;
        self.i += 1;
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None => return Err("a quoted name isn't closed".into()),
                Some(b'\\') => {
                    self.i += 1;
                    if let Some(c) = self.peek() {
                        out.push(c);
                        self.i += 1;
                    }
                }
                Some(c) if c == q => {
                    self.i += 1;
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn int(&mut self) -> Option<i64> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let t = std::str::from_utf8(&self.s[start..self.i]).ok()?;
        if t.is_empty() || t == "-" {
            self.i = start;
            return None;
        }
        t.parse().ok()
    }

    fn bracket(&mut self) -> Result<Seg, String> {
        self.i += 1; // [
        self.ws();
        let seg = if self.at("?(") {
            self.i += 2;
            let e = self.or()?;
            self.ws();
            if self.peek() != Some(b')') {
                return Err("a filter isn't closed with ')'".into());
            }
            self.i += 1;
            Seg::Filter(Box::new(e))
        } else if self.peek() == Some(b'*') {
            self.i += 1;
            Seg::Wild
        } else {
            let mut parts = Vec::new();
            loop {
                self.ws();
                let part = match self.peek() {
                    Some(b'\'' | b'"') => Seg::Child(self.quoted()?),
                    _ => {
                        let a = self.int();
                        self.ws();
                        if self.peek() == Some(b':') {
                            self.i += 1;
                            let b = self.int();
                            let c = if self.peek() == Some(b':') {
                                self.i += 1;
                                self.int()
                            } else {
                                None
                            };
                            Seg::Slice(a, b, c)
                        } else {
                            Seg::Index(a.ok_or("expected a number, a quoted name, * or ?( in [ ]")?)
                        }
                    }
                };
                parts.push(part);
                self.ws();
                if self.peek() == Some(b',') {
                    self.i += 1;
                } else {
                    break;
                }
            }
            if parts.len() == 1 {
                parts.remove(0)
            } else {
                Seg::Union(parts)
            }
        };
        self.ws();
        if self.peek() != Some(b']') {
            return Err("a '[' isn't closed".into());
        }
        self.i += 1;
        Ok(seg)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut e = self.and()?;
        loop {
            self.ws();
            if self.at("||") {
                self.i += 2;
                e = Expr::Or(Box::new(e), Box::new(self.and()?));
            } else {
                return Ok(e);
            }
        }
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut e = self.unary()?;
        loop {
            self.ws();
            if self.at("&&") {
                self.i += 2;
                e = Expr::And(Box::new(e), Box::new(self.unary()?));
            } else {
                return Ok(e);
            }
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        self.ws();
        if self.peek() == Some(b'!') && !self.at("!=") {
            self.i += 1;
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.peek() == Some(b'(') {
            self.i += 1;
            let e = self.or()?;
            self.ws();
            if self.peek() != Some(b')') {
                return Err("a '(' isn't closed".into());
            }
            self.i += 1;
            return Ok(e);
        }
        let a = self.operand()?;
        self.ws();
        let op = [
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<=", Op::Le),
            (">=", Op::Ge),
            ("<", Op::Lt),
            (">", Op::Gt),
        ]
        .into_iter()
        .find(|(t, _)| self.at(t));
        match op {
            Some((t, op)) => {
                self.i += t.len();
                self.ws();
                let b = self.operand()?;
                Ok(Expr::Cmp(a, op, b))
            }
            None => Ok(Expr::Exists(a)),
        }
    }

    fn operand(&mut self) -> Result<Operand, String> {
        self.ws();
        match self.peek() {
            Some(b'@') => {
                self.i += 1;
                Ok(Operand::At(self.segs(true)?))
            }
            Some(b'$') => {
                self.i += 1;
                Ok(Operand::Abs(self.segs(true)?))
            }
            Some(b'\'' | b'"') => Ok(Operand::Lit(Value::String(self.quoted()?))),
            _ => {
                let start = self.i;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+'))
                {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.s[start..self.i]).unwrap_or_default();
                serde_json::from_str::<Value>(t)
                    .map(Operand::Lit)
                    .map_err(|_| format!("'{t}' isn't a value a filter can compare"))
            }
        }
    }
}

/// Puts `value` at a reference path in `doc`, making the objects on the way (`ResultPath`). An error when something
/// on the way is there but isn't an object (or a long enough list, for an index).
pub fn set(doc: &mut Value, path: &Path, value: Value) -> Result<(), String> {
    if !path.is_reference() {
        return Err(format!("'{}' isn't a reference path", path.text));
    }
    let mut at = doc;
    for (k, seg) in path.segs.iter().enumerate() {
        let last = k + 1 == path.segs.len();
        match seg {
            Seg::Child(name) => {
                if at.is_null() {
                    *at = Value::Object(Map::new());
                }
                let Value::Object(o) = at else {
                    return Err(format!(
                        "unable to apply ResultPath '{}': '{name}' is under a value that isn't an object",
                        path.text
                    ));
                };
                if last {
                    o.insert(name.clone(), value);
                    return Ok(());
                }
                at = o.entry(name.clone()).or_insert(Value::Null);
            }
            Seg::Index(i) => {
                let Value::Array(a) = at else {
                    return Err(format!(
                        "unable to apply ResultPath '{}': [{i}] is under a value that isn't a list",
                        path.text
                    ));
                };
                let Some(slot) = usize::try_from(*i).ok().and_then(|k| a.get_mut(k)) else {
                    return Err(format!(
                        "unable to apply ResultPath '{}': the list has no [{i}]",
                        path.text
                    ));
                };
                if last {
                    *slot = value;
                    return Ok(());
                }
                at = slot;
            }
            _ => return Err(format!("'{}' isn't a reference path", path.text)),
        }
    }
    *at = value;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn eval(path: &str, doc: &Value) -> Result<Value, String> {
        let ctx = json!({"Execution": {"Id": "x"}});
        let mut vars = Map::new();
        vars.insert("count".into(), json!(3));
        vars.insert("who".into(), json!({"name": "Sara"}));
        Path::parse(path)?.value(Roots {
            doc,
            ctx: &ctx,
            vars: &vars,
        })
    }

    #[test]
    fn the_paths_asl_uses() -> Result<(), String> {
        let d = json!({"store": {"book": [
            {"title": "A", "price": 8.95, "isbn": "1"},
            {"title": "B", "price": 12.99},
            {"title": "C", "price": 22.99, "isbn": "3"}],
            "bicycle": {"color": "red", "price": 19.95}}, "a-b": 1, "list": [1, 2, 3, 4, 5]});
        assert_eq!(eval("$", &d)?, d);
        assert_eq!(eval("$.store.bicycle.color", &d)?, json!("red"));
        assert_eq!(eval("$['store']['bicycle']['color']", &d)?, json!("red"));
        assert_eq!(eval("$.a-b", &d)?, json!(1));
        assert_eq!(eval("$.store.book[0].title", &d)?, json!("A"));
        assert_eq!(eval("$.store.book[-1].title", &d)?, json!("C"));
        assert_eq!(eval("$.store.book[*].title", &d)?, json!(["A", "B", "C"]));
        assert_eq!(eval("$..price", &d)?, json!([8.95, 12.99, 22.99, 19.95]));
        assert_eq!(eval("$.store.book[0,2].title", &d)?, json!(["A", "C"]));
        assert_eq!(eval("$.list[1:3]", &d)?, json!([2, 3]));
        assert_eq!(eval("$.list[::-2]", &d)?, json!([5, 3, 1]));
        assert_eq!(eval("$.list[-2:]", &d)?, json!([4, 5]));
        assert_eq!(
            eval("$.store.book[?(@.price < 10)].title", &d)?,
            json!(["A"])
        );
        assert_eq!(
            eval("$.store.book[?(@.isbn)].title", &d)?,
            json!(["A", "C"])
        );
        assert_eq!(
            eval("$.store.book[?(@.price > 10 && @.title != 'C')].title", &d)?,
            json!(["B"])
        );
        assert_eq!(
            eval("$.store.book[?(!@.isbn || @.title == \"C\")].title", &d)?,
            json!(["B", "C"])
        );
        assert_eq!(eval("$$.Execution.Id", &d)?, json!("x"));
        assert_eq!(eval("$count", &d)?, json!(3));
        assert_eq!(eval("$who.name", &d)?, json!("Sara"));
        assert!(eval("$.nope", &d).is_err());
        assert_eq!(eval("$.nope[*]", &d)?, json!([]));
        assert!(eval("$nobody", &d).is_err());
        assert!(Path::parse("store").is_err());
        assert!(Path::parse("$.a[").is_err());
        assert!(Path::parse("$.a[?(@.x ==)]").is_err());
        Ok(())
    }

    #[test]
    fn result_paths_set_and_make_the_way() -> Result<(), String> {
        let mut d = json!({"a": 1, "l": [0, {"x": 1}]});
        set(&mut d, &Path::parse("$.b.c")?, json!(2))?;
        set(&mut d, &Path::parse("$.l[1].y")?, json!(3))?;
        assert_eq!(
            d,
            json!({"a": 1, "l": [0, {"x": 1, "y": 3}], "b": {"c": 2}})
        );
        assert!(set(&mut d, &Path::parse("$.a.b")?, json!(1)).is_err());
        assert!(set(&mut d, &Path::parse("$.l[5]")?, json!(1)).is_err());
        assert!(!Path::parse("$.l[*]")?.is_reference());
        assert!(!Path::parse("$$.x")?.is_reference());
        set(&mut d, &Path::parse("$")?, json!(9))?;
        assert_eq!(d, json!(9));
        Ok(())
    }
}
