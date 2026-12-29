//! Cypher's words into clauses. What's here is openCypher's reading half; a clause that writes is refused by name.

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    /// A word, and whether it was in backticks (then it's never a keyword).
    Name(String, bool),
    Text(String),
    Int(i64),
    Float(f64),
    Param(String),
    /// Punctuation, longest first.
    Sign(&'static str),
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Op {
    Or,
    Xor,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Matches,
    Starts,
    Ends,
    Contains,
    In,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Lit {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Lit(Lit),
    Var(String),
    Param(String),
    Prop(Box<Expr>, String),
    At(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    Labels(Box<Expr>, Vec<Vec<String>>),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Not(Box<Expr>),
    Minus(Box<Expr>),
    IsNull(Box<Expr>, bool),
    Two(Op, Box<Expr>, Box<Expr>),
    /// `CASE x WHEN …`, or without `x`.
    Case(Option<Box<Expr>>, Vec<(Expr, Expr)>, Option<Box<Expr>>),
    Call {
        name: String,
        distinct: bool,
        star: bool,
        args: Vec<Expr>,
    },
    /// `[x IN list WHERE … | …]`
    Each {
        var: String,
        list: Box<Expr>,
        keep: Option<Box<Expr>>,
        give: Option<Box<Expr>>,
    },
    /// `all`, `any`, `none` or `single` `(x IN list WHERE …)`
    Of {
        how: Quantity,
        var: String,
        list: Box<Expr>,
        test: Box<Expr>,
    },
    /// A pattern that's there or not, or (`count`) how many times.
    There {
        patterns: Vec<Pattern>,
        keep: Option<Box<Expr>>,
        count: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Quantity {
    All,
    Any,
    None,
    Single,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NodePat {
    pub var: Option<String>,
    /// One of each group.
    pub labels: Vec<Vec<String>>,
    pub props: Vec<(String, Expr)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Way {
    Out,
    Into,
    Both,
}

#[derive(Debug, Clone)]
pub(crate) struct RelPat {
    pub var: Option<String>,
    pub kinds: Vec<String>,
    pub props: Vec<(String, Expr)>,
    pub way: Way,
    /// `*a..b`
    pub hops: Option<(usize, Option<usize>)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Short {
    No,
    One,
    All,
}

#[derive(Debug, Clone)]
pub(crate) struct Pattern {
    pub path: Option<String>,
    pub short: Short,
    pub nodes: Vec<NodePat>,
    pub rels: Vec<RelPat>,
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub expr: Expr,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Give {
    pub distinct: bool,
    /// Everything there is, before `items`.
    pub star: bool,
    pub items: Vec<Item>,
    pub order: Vec<(Expr, bool)>,
    pub skip: Option<Expr>,
    pub limit: Option<Expr>,
    pub keep: Option<Expr>,
}

#[derive(Debug, Clone)]
pub(crate) enum Clause {
    Match {
        optional: bool,
        patterns: Vec<Pattern>,
        keep: Option<Expr>,
    },
    Unwind(Expr, String),
    With(Give),
    Return(Give),
    /// `CALL name(…) YIELD a AS b`: the name, and what's taken from it. Empty: everything.
    Call(String, Vec<(String, String)>, Option<Expr>),
}

#[derive(Debug, Clone)]
pub(crate) struct Query {
    pub clauses: Vec<Clause>,
    /// `UNION` the next, and whether rows the same are kept (`ALL`).
    pub then: Option<(bool, Box<Query>)>,
}

const SIGNS: [&str; 33] = [
    "<-", "->", "<=", ">=", "<>", "=~", "..", "!=", "(", ")", "[", "]", "{", "}", ",", ":", ";",
    ".", "|", "=", "<", ">", "+", "-", "*", "/", "%", "^", "&", "!", "~", "?", "@",
];

/// Words a clause that changes something starts with.
const WRITES: [&str; 11] = [
    "CREATE", "MERGE", "SET", "DELETE", "DETACH", "REMOVE", "FOREACH", "LOAD", "DROP", "ALTER",
    "INSERT",
];

fn split(q: &str) -> Result<Vec<(Tok, usize, usize)>> {
    let b = q.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(c) = q[i..].chars().next() {
        let from = i;
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if q[i..].starts_with("//") {
            i += q[i..].find('\n').unwrap_or(q.len() - i);
            continue;
        }
        if q[i..].starts_with("/*") {
            i += q[i..].find("*/").map_or(q.len() - i, |n| n + 2);
            continue;
        }
        let tok = if c == '\'' || c == '"' {
            let mut t = String::new();
            let mut it = q[i + 1..].char_indices();
            let end = loop {
                match it.next() {
                    None => return Err(Error("A text isn't closed: a quote is missing.".into())),
                    Some((n, x)) if x == c => break i + 1 + n + 1,
                    Some((_, '\\')) => match it.next() {
                        Some((_, 'n')) => t.push('\n'),
                        Some((_, 't')) => t.push('\t'),
                        Some((_, x)) => t.push(x),
                        None => {
                            return Err(Error("A text isn't closed: a quote is missing.".into()));
                        }
                    },
                    Some((_, x)) => t.push(x),
                }
            };
            i = end;
            Tok::Text(t)
        } else if c == '`' {
            let n = q[i + 1..]
                .find('`')
                .ok_or_else(|| Error("A name in backticks isn't closed.".into()))?;
            let t = q[i + 1..i + 1 + n].to_string();
            i += n + 2;
            Tok::Name(t, true)
        } else if c == '$' {
            let n = word(&q[i + 1..]);
            if n == 0 {
                return Err(Error("A name is missing after $.".into()));
            }
            let t = q[i + 1..i + 1 + n].to_string();
            i += n + 1;
            Tok::Param(t)
        } else if c.is_ascii_digit() || (c == '.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let digits = |mut k: usize| {
                while b.get(k).is_some_and(u8::is_ascii_digit) {
                    k += 1;
                }
                k
            };
            let mut k = digits(i);
            let mut float = false;
            // (`1..3` is a range, not 1. and .3)
            if b.get(k) == Some(&b'.') && b.get(k + 1).is_some_and(u8::is_ascii_digit) {
                float = true;
                k = digits(k + 1);
            }
            if matches!(b.get(k), Some(b'e' | b'E')) {
                let s = k + 1 + usize::from(matches!(b.get(k + 1), Some(b'+' | b'-')));
                if b.get(s).is_some_and(u8::is_ascii_digit) {
                    float = true;
                    k = digits(s);
                }
            }
            let t = &q[i..k];
            i = k;
            let bad = |_| Error(format!("{t} is too large a number."));
            if float {
                Tok::Float(
                    t.parse()
                        .map_err(|_| Error(format!("{t} isn't a number.")))?,
                )
            } else {
                Tok::Int(t.parse().map_err(bad)?)
            }
        } else if c.is_alphabetic() || c == '_' {
            let n = word(&q[i..]);
            let t = q[i..i + n].to_string();
            i += n;
            Tok::Name(t, false)
        } else if let Some(s) = SIGNS.iter().find(|s| q[i..].starts_with(**s)) {
            i += s.len();
            Tok::Sign(s)
        } else {
            return Err(Error(format!("Cypher has no {c}.")));
        };
        out.push((tok, from, i));
    }
    out.push((Tok::End, q.len(), q.len()));
    Ok(out)
}

fn word(t: &str) -> usize {
    t.find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(t.len())
}

struct Reader<'a> {
    q: &'a str,
    toks: Vec<(Tok, usize, usize)>,
    at: usize,
    /// How deep in brackets.
    deep: usize,
}

/// The deepest one thing may be in another.
const DEEPEST: usize = 100;

/// The `$names` a query leaves to be filled in.
pub(crate) fn blanks(q: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for (t, _, _) in split(q)? {
        if let Tok::Param(p) = t
            && !out.contains(&p)
        {
            out.push(p);
        }
    }
    Ok(out)
}

/// The longest a query may be.
const LONGEST: usize = 20_000;

pub(crate) fn read(q: &str) -> Result<Query> {
    if q.len() > LONGEST {
        return Err(Error("The query is too long.".into()));
    }
    let mut r = Reader {
        q,
        toks: split(q)?,
        at: 0,
        deep: 0,
    };
    if r.toks.len() == 1 {
        return Err(Error(
            "Write a query, such as MATCH (n) RETURN n LIMIT 10.".into(),
        ));
    }
    let query = r.query()?;
    r.sign(";");
    if *r.tok() != Tok::End {
        return Err(r.wrong("the end of the query"));
    }
    Ok(query)
}

impl Reader<'_> {
    fn tok(&self) -> &Tok {
        &self.toks[self.at.min(self.toks.len() - 1)].0
    }

    fn ahead(&self, n: usize) -> &Tok {
        &self.toks[(self.at + n).min(self.toks.len() - 1)].0
    }

    fn wrong(&self, wanted: &str) -> Error {
        let (_, a, b) = self.toks[self.at.min(self.toks.len() - 1)];
        let line = self.q[..a].matches('\n').count() + 1;
        let on = if self.q.trim_end().contains('\n') {
            format!(" on line {line}")
        } else {
            String::new()
        };
        if a == b {
            Error(format!("The query stops where {wanted} should be."))
        } else {
            Error(format!(
                "“{}”{on} is where {wanted} should be.",
                &self.q[a..b]
            ))
        }
    }

    /// Whether this is a keyword.
    fn key(&self, k: &str) -> bool {
        matches!(self.tok(), Tok::Name(n, false) if n.eq_ignore_ascii_case(k))
    }

    /// Takes the keyword when it's here.
    fn take(&mut self, k: &str) -> bool {
        let is = self.key(k);
        self.at += usize::from(is);
        is
    }

    fn must(&mut self, k: &str) -> Result<()> {
        if self.take(k) {
            Ok(())
        } else {
            Err(self.wrong(k))
        }
    }

    fn is(&self, s: &str) -> bool {
        matches!(self.tok(), Tok::Sign(t) if *t == s)
    }

    fn sign(&mut self, s: &str) -> bool {
        let is = self.is(s);
        self.at += usize::from(is);
        is
    }

    fn need(&mut self, s: &str) -> Result<()> {
        if self.sign(s) {
            Ok(())
        } else {
            Err(self.wrong(s))
        }
    }

    fn name(&mut self, what: &str) -> Result<String> {
        match self.tok().clone() {
            Tok::Name(n, _) => {
                self.at += 1;
                Ok(n)
            }
            _ => Err(self.wrong(what)),
        }
    }

    fn query(&mut self) -> Result<Query> {
        let mut clauses = Vec::new();
        loop {
            if let Tok::Name(n, false) = self.tok()
                && let Some(w) = WRITES.iter().find(|w| n.eq_ignore_ascii_case(w))
            {
                return Err(Error(format!(
                    "{w} would change something, and Cypher here only reads. Use MATCH and RETURN; change people and topics on their own pages."
                )));
            }
            if self.take("OPTIONAL") {
                self.must("MATCH")?;
                clauses.push(self.matching(true)?);
            } else if self.take("MATCH") {
                clauses.push(self.matching(false)?);
            } else if self.take("UNWIND") {
                let e = self.expr()?;
                self.must("AS")?;
                clauses.push(Clause::Unwind(e, self.name("a name")?));
            } else if self.take("CALL") {
                clauses.push(self.call()?);
            } else if self.take("WITH") {
                let mut g = self.give(true)?;
                if self.take("WHERE") {
                    g.keep = Some(self.expr()?);
                }
                clauses.push(Clause::With(g));
            } else if self.take("RETURN") {
                clauses.push(Clause::Return(self.give(false)?));
                break;
            } else {
                return Err(self.wrong(if clauses.is_empty() {
                    "MATCH, UNWIND, CALL, WITH or RETURN"
                } else {
                    "WHERE, RETURN or another part of the query"
                }));
            }
        }
        let then = if self.take("UNION") {
            let all = self.take("ALL");
            Some((all, Box::new(self.query()?)))
        } else {
            None
        };
        Ok(Query { clauses, then })
    }

    fn matching(&mut self, optional: bool) -> Result<Clause> {
        let patterns = self.patterns()?;
        let keep = if self.take("WHERE") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Clause::Match {
            optional,
            patterns,
            keep,
        })
    }

    fn call(&mut self) -> Result<Clause> {
        let mut name = self.name("the name of what to call")?;
        while self.sign(".") {
            name = self.name("the rest of the name")?;
        }
        if self.sign("(") {
            self.need(")")?;
        }
        let mut take = Vec::new();
        let mut keep = None;
        if self.take("YIELD") {
            loop {
                let from = self.name("a name")?;
                let to = if self.take("AS") {
                    self.name("a name")?
                } else {
                    from.clone()
                };
                take.push((from, to));
                if !self.sign(",") {
                    break;
                }
            }
            if self.take("WHERE") {
                keep = Some(self.expr()?);
            }
        }
        Ok(Clause::Call(name, take, keep))
    }

    fn give(&mut self, with: bool) -> Result<Give> {
        let mut g = Give {
            distinct: self.take("DISTINCT"),
            ..Give::default()
        };
        if self.sign("*") {
            g.star = true;
        }
        if !g.star || self.sign(",") {
            loop {
                let from = self.at;
                let expr = self.expr()?;
                let (a, b) = (self.toks[from].1, self.toks[self.at - 1].2);
                let name = if self.take("AS") {
                    self.name("a name")?
                } else if let Expr::Var(v) = &expr {
                    v.clone()
                } else if with {
                    return Err(self.wrong("AS and a name"));
                } else {
                    self.q[a..b]
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                g.items.push(Item { expr, name });
                if !self.sign(",") {
                    break;
                }
            }
        }
        if self.take("ORDER") {
            self.must("BY")?;
            loop {
                let e = self.expr()?;
                let down = self.take("DESC") || self.take("DESCENDING");
                if !down && !self.take("ASC") {
                    self.take("ASCENDING");
                }
                g.order.push((e, down));
                if !self.sign(",") {
                    break;
                }
            }
        }
        if self.take("SKIP") || self.take("OFFSET") {
            g.skip = Some(self.expr()?);
        }
        if self.take("LIMIT") {
            g.limit = Some(self.expr()?);
        }
        Ok(g)
    }

    fn patterns(&mut self) -> Result<Vec<Pattern>> {
        let mut out = vec![self.pattern()?];
        while self.sign(",") {
            out.push(self.pattern()?);
        }
        Ok(out)
    }

    fn pattern(&mut self) -> Result<Pattern> {
        let path = if matches!(self.ahead(1), Tok::Sign("=")) {
            let n = self.name("a name")?;
            self.at += 1;
            Some(n)
        } else {
            None
        };
        let short = if self.key("shortestPath") {
            Short::One
        } else if self.key("allShortestPaths") {
            Short::All
        } else {
            Short::No
        };
        if short != Short::No {
            self.at += 1;
            self.need("(")?;
        }
        let mut p = self.chain()?;
        if short != Short::No {
            self.need(")")?;
            if p.rels.len() != 1 {
                return Err(Error(
                    "shortestPath needs one link between two things, such as shortestPath((a)-[*..6]-(b)).".into(),
                ));
            }
        }
        p.path = path;
        p.short = short;
        Ok(p)
    }

    fn chain(&mut self) -> Result<Pattern> {
        let mut p = Pattern {
            path: None,
            short: Short::No,
            nodes: vec![self.node()?],
            rels: Vec::new(),
        };
        while self.is("-") || self.is("<-") {
            p.rels.push(self.rel()?);
            p.nodes.push(self.node()?);
        }
        Ok(p)
    }

    /// `:A:B`, `:A|B` or `:A&B`
    fn labels(&mut self) -> Result<Vec<Vec<String>>> {
        let mut out = Vec::new();
        while self.sign(":") || (!out.is_empty() && self.sign("&")) {
            let mut any = vec![self.name("a kind of thing")?];
            while self.sign("|") {
                self.sign(":");
                any.push(self.name("a kind of thing")?);
            }
            out.push(any);
        }
        Ok(out)
    }

    fn node(&mut self) -> Result<NodePat> {
        self.need("(")?;
        let var = match self.tok() {
            Tok::Name(..) => Some(self.name("a name")?),
            _ => None,
        };
        let labels = self.labels()?;
        let props = if self.is("{") {
            self.map()?
        } else {
            Vec::new()
        };
        self.need(")")?;
        Ok(NodePat { var, labels, props })
    }

    fn rel(&mut self) -> Result<RelPat> {
        let into = self.sign("<-");
        if !into {
            self.need("-")?;
        }
        let mut r = RelPat {
            var: None,
            kinds: Vec::new(),
            props: Vec::new(),
            way: Way::Both,
            hops: None,
        };
        if self.sign("[") {
            if matches!(self.tok(), Tok::Name(..)) {
                r.var = Some(self.name("a name")?);
            }
            if self.sign(":") {
                loop {
                    r.kinds.push(self.name("a kind of link")?);
                    if !self.sign("|") {
                        break;
                    }
                    self.sign(":");
                }
            }
            if self.sign("*") {
                let a = self.count();
                r.hops = Some(if self.sign("..") {
                    (a.unwrap_or(1), self.count())
                } else {
                    (a.unwrap_or(1), a)
                });
            }
            if self.is("{") {
                r.props = self.map()?;
            }
            self.need("]")?;
        }
        let out = self.sign("->");
        if !out {
            self.need("-")?;
        }
        r.way = match (into, out) {
            (true, false) => Way::Into,
            (false, true) => Way::Out,
            _ => Way::Both,
        };
        Ok(r)
    }

    fn count(&mut self) -> Option<usize> {
        if let Tok::Int(n) = self.tok() {
            let n = usize::try_from(*n).ok();
            self.at += 1;
            n
        } else {
            None
        }
    }

    fn map(&mut self) -> Result<Vec<(String, Expr)>> {
        self.need("{")?;
        let mut out = Vec::new();
        if self.sign("}") {
            return Ok(out);
        }
        loop {
            let k = match self.tok().clone() {
                Tok::Text(t) => {
                    self.at += 1;
                    t
                }
                _ => self.name("a name")?,
            };
            self.need(":")?;
            out.push((k, self.expr()?));
            if !self.sign(",") {
                break;
            }
        }
        self.need("}")?;
        Ok(out)
    }

    // --------------------------------------------------------------------------------- expressions, loosest first

    fn expr(&mut self) -> Result<Expr> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return Err(Error("The query is nested too deep.".into()));
        }
        let mut a = self.xor()?;
        while self.take("OR") {
            a = two(Op::Or, a, self.xor()?);
        }
        self.deep -= 1;
        Ok(a)
    }

    fn xor(&mut self) -> Result<Expr> {
        let mut a = self.and()?;
        while self.take("XOR") {
            a = two(Op::Xor, a, self.and()?);
        }
        Ok(a)
    }

    fn and(&mut self) -> Result<Expr> {
        let mut a = self.not()?;
        while self.take("AND") {
            a = two(Op::And, a, self.not()?);
        }
        Ok(a)
    }

    fn not(&mut self) -> Result<Expr> {
        let mut n = 0;
        while self.take("NOT") {
            n += 1;
        }
        let e = self.compare()?;
        // (twice is once each way, however often it's said)
        let n = if n > 2 { 2 - n % 2 } else { n };
        Ok((0..n).fold(e, |e, _| Expr::Not(Box::new(e))))
    }

    fn compare(&mut self) -> Result<Expr> {
        let mut a = self.add()?;
        // (`1 < x < 3` is both)
        let mut whole: Option<Expr> = None;
        loop {
            // (`a <-1` is less than minus one here)
            if self.is("<-") {
                let (_, a, b) = self.toks[self.at];
                self.toks[self.at] = (Tok::Sign("<"), a, a + 1);
                self.toks.insert(self.at + 1, (Tok::Sign("-"), a + 1, b));
            }
            let op = match self.tok() {
                Tok::Sign("=") => Op::Eq,
                Tok::Sign("<>" | "!=") => Op::Ne,
                Tok::Sign("<") => Op::Lt,
                Tok::Sign("<=") => Op::Le,
                Tok::Sign(">") => Op::Gt,
                Tok::Sign(">=") => Op::Ge,
                Tok::Sign("=~") => Op::Matches,
                Tok::Name(n, false) => match n.to_ascii_uppercase().as_str() {
                    "IN" => Op::In,
                    "CONTAINS" => Op::Contains,
                    "STARTS" => Op::Starts,
                    "ENDS" => Op::Ends,
                    "IS" => {
                        self.at += 1;
                        let not = self.take("NOT");
                        self.must("NULL")?;
                        a = Expr::IsNull(Box::new(a), not);
                        continue;
                    }
                    _ => break,
                },
                _ => break,
            };
            self.at += 1;
            if matches!(op, Op::Starts | Op::Ends) {
                self.must("WITH")?;
            }
            let b = self.add()?;
            let one = two(op, a, b.clone());
            whole = Some(match whole {
                None => one,
                Some(w) => two(Op::And, w, one),
            });
            a = b;
        }
        Ok(whole.unwrap_or(a))
    }

    fn add(&mut self) -> Result<Expr> {
        let mut a = self.times()?;
        loop {
            let op = if self.sign("+") {
                Op::Add
            } else if self.sign("-") {
                Op::Sub
            } else {
                return Ok(a);
            };
            a = two(op, a, self.times()?);
        }
    }

    fn times(&mut self) -> Result<Expr> {
        let mut a = self.power()?;
        loop {
            let op = if self.sign("*") {
                Op::Mul
            } else if self.sign("/") {
                Op::Div
            } else if self.sign("%") {
                Op::Rem
            } else {
                return Ok(a);
            };
            a = two(op, a, self.power()?);
        }
    }

    fn power(&mut self) -> Result<Expr> {
        let mut a = self.unary()?;
        while self.sign("^") {
            a = two(Op::Pow, a, self.unary()?);
        }
        Ok(a)
    }

    fn unary(&mut self) -> Result<Expr> {
        let mut minus = false;
        while self.is("-") || self.is("+") {
            minus ^= self.is("-");
            self.at += 1;
        }
        let e = self.after()?;
        Ok(if minus { Expr::Minus(Box::new(e)) } else { e })
    }

    fn after(&mut self) -> Result<Expr> {
        let mut e = self.atom()?;
        loop {
            if self.sign(".") {
                e = Expr::Prop(Box::new(e), self.name("the name of a property")?);
            } else if self.is(":") && matches!(self.ahead(1), Tok::Name(..)) {
                e = Expr::Labels(Box::new(e), self.labels()?);
            } else if self.sign("[") {
                if self.sign("..") {
                    let b = (!self.is("]")).then(|| self.expr()).transpose()?;
                    e = Expr::Slice(Box::new(e), None, b.map(Box::new));
                } else {
                    let a = self.expr()?;
                    if self.sign("..") {
                        let b = (!self.is("]")).then(|| self.expr()).transpose()?;
                        e = Expr::Slice(Box::new(e), Some(Box::new(a)), b.map(Box::new));
                    } else {
                        e = Expr::At(Box::new(e), Box::new(a));
                    }
                }
                self.need("]")?;
            } else {
                return Ok(e);
            }
        }
    }

    /// Whether a `(` here opens a pattern, `(a)-[…]-(b)`, and not brackets round a sum.
    fn is_pattern(&self) -> bool {
        let mut deep = 0;
        let mut n = 0;
        loop {
            match self.ahead(n) {
                Tok::Sign("(" | "[" | "{") => deep += 1,
                Tok::Sign(")" | "]" | "}") => deep -= 1,
                Tok::End => return false,
                _ => {}
            }
            n += 1;
            if deep == 0 {
                break;
            }
        }
        match self.ahead(n) {
            Tok::Sign("<-" | "-") => matches!(self.ahead(n + 1), Tok::Sign("[" | "-" | "->")),
            _ => false,
        }
    }

    fn there(&mut self, count: bool) -> Result<Expr> {
        self.need("{")?;
        self.take("MATCH");
        let patterns = self.patterns()?;
        let keep = if self.take("WHERE") {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        self.need("}")?;
        Ok(Expr::There {
            patterns,
            keep,
            count,
        })
    }

    fn atom(&mut self) -> Result<Expr> {
        let lit = |l| Ok(Expr::Lit(l));
        match self.tok().clone() {
            Tok::Int(n) => {
                self.at += 1;
                lit(Lit::Int(n))
            }
            Tok::Float(n) => {
                self.at += 1;
                lit(Lit::Float(n))
            }
            Tok::Text(t) => {
                self.at += 1;
                lit(Lit::Text(t))
            }
            Tok::Param(p) => {
                self.at += 1;
                Ok(Expr::Param(p))
            }
            Tok::Sign("(") => {
                if self.is_pattern() {
                    return Ok(Expr::There {
                        patterns: vec![self.chain()?],
                        keep: None,
                        count: false,
                    });
                }
                self.at += 1;
                let e = self.expr()?;
                self.need(")")?;
                Ok(e)
            }
            Tok::Sign("{") => Ok(Expr::Map(self.map()?)),
            Tok::Sign("[") => self.list(),
            Tok::Name(n, quoted) => {
                let k = n.to_ascii_lowercase();
                let next = self.ahead(1).clone();
                if !quoted {
                    match k.as_str() {
                        "null" | "true" | "false" => {
                            self.at += 1;
                            return lit(match k.as_str() {
                                "null" => Lit::Null,
                                k => Lit::Bool(k == "true"),
                            });
                        }
                        "case" => return self.case(),
                        "exists" | "count" if next == Tok::Sign("{") => {
                            self.at += 1;
                            return self.there(k == "count");
                        }
                        _ => {}
                    }
                }
                self.at += 1;
                if next == Tok::Sign("(") {
                    return self.function(k);
                }
                Ok(Expr::Var(n))
            }
            _ => Err(self.wrong("a value")),
        }
    }

    fn list(&mut self) -> Result<Expr> {
        self.need("[")?;
        if matches!(self.tok(), Tok::Name(..))
            && matches!(self.ahead(1), Tok::Name(n, false) if n.eq_ignore_ascii_case("IN"))
        {
            let (var, list, keep) = self.each()?;
            let give = if self.sign("|") {
                Some(Box::new(self.expr()?))
            } else {
                None
            };
            self.need("]")?;
            return Ok(Expr::Each {
                var,
                list,
                keep,
                give,
            });
        }
        let mut out = Vec::new();
        if !self.is("]") {
            loop {
                out.push(self.expr()?);
                if !self.sign(",") {
                    break;
                }
            }
        }
        self.need("]")?;
        Ok(Expr::List(out))
    }

    /// `x IN list WHERE …`
    fn each(&mut self) -> Result<(String, Box<Expr>, Option<Box<Expr>>)> {
        let var = self.name("a name")?;
        self.must("IN")?;
        let list = Box::new(self.expr()?);
        let keep = if self.take("WHERE") {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        Ok((var, list, keep))
    }

    fn case(&mut self) -> Result<Expr> {
        self.must("CASE")?;
        let of = if self.key("WHEN") {
            None
        } else {
            Some(Box::new(self.expr()?))
        };
        let mut when = Vec::new();
        while self.take("WHEN") {
            let a = self.expr()?;
            self.must("THEN")?;
            when.push((a, self.expr()?));
        }
        if when.is_empty() {
            return Err(self.wrong("WHEN"));
        }
        let other = if self.take("ELSE") {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        self.must("END")?;
        Ok(Expr::Case(of, when, other))
    }

    /// After its name.
    fn function(&mut self, name: String) -> Result<Expr> {
        self.need("(")?;
        let how = match name.as_str() {
            "all" => Some(Quantity::All),
            "any" => Some(Quantity::Any),
            "none" => Some(Quantity::None),
            "single" => Some(Quantity::Single),
            _ => None,
        };
        if let Some(how) = how {
            let (var, list, test) = self.each()?;
            self.need(")")?;
            let test = test.ok_or_else(|| Error(format!("{name}(x IN list …) needs a WHERE.")))?;
            return Ok(Expr::Of {
                how,
                var,
                list,
                test,
            });
        }
        if name == "exists" && self.is("(") && self.is_pattern() {
            let patterns = vec![self.chain()?];
            self.need(")")?;
            return Ok(Expr::There {
                patterns,
                keep: None,
                count: false,
            });
        }
        let distinct = self.take("DISTINCT");
        let star = self.sign("*");
        let mut args = Vec::new();
        if !star && !self.is(")") {
            loop {
                args.push(self.expr()?);
                if !self.sign(",") {
                    break;
                }
            }
        }
        self.need(")")?;
        Ok(Expr::Call {
            name,
            distinct,
            star,
            args,
        })
    }
}

fn two(op: Op, a: Expr, b: Expr) -> Expr {
    Expr::Two(op, Box::new(a), Box::new(b))
}
