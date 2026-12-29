//! Cypher that reads (ADR-190): `MATCH`, `WHERE`, `WITH` and `RETURN` over a graph held in memory.
//!
//! What it knows is openCypher's reading half: patterns with links of any length, `OPTIONAL MATCH`, `shortestPath`,
//! `UNWIND`, `UNION`, counting and grouping, `EXISTS { … }`, lists and `CASE`. Kinds of things and links are matched
//! whatever their capitals, and a link's name as words or as `LIKE_THIS`. `CALL` runs what the app gives it, such as
//! its own PageRank. There is no clause that writes: the parser refuses each by name.

use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Map, Value};

mod parse;
mod run;
#[cfg(test)]
mod tests;

/// What to tell the person.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    /// What it is, the narrowest first: `Person`, `Topic`.
    pub labels: Vec<String>,
    pub props: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct Rel {
    pub from: u32,
    pub to: u32,
    /// `MENTIONED_IN`
    pub kind: String,
    pub props: Map<String, Value>,
}

#[derive(Debug, Default)]
pub struct Graph {
    nodes: Vec<Node>,
    rels: Vec<Rel>,
    out: Vec<Vec<u32>>,
    into: Vec<Vec<u32>>,
    by_label: HashMap<String, Vec<u32>>,
    by_id: HashMap<String, u32>,
}

/// A link's name as it's compared: `works with` and `WORKS_WITH` are one.
pub fn kind(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

impl Graph {
    pub fn new() -> Graph {
        Graph::default()
    }

    /// Adds a thing. One with an id that's here already is the one here, with the labels and properties it lacked.
    pub fn node(&mut self, n: Node) -> u32 {
        if let Some(&at) = self.by_id.get(&n.id) {
            for l in n.labels {
                let known = &mut self.nodes[at as usize].labels;
                if !known.iter().any(|k| k.eq_ignore_ascii_case(&l)) {
                    self.by_label.entry(l.to_lowercase()).or_default().push(at);
                    self.nodes[at as usize].labels.push(l);
                }
            }
            for (k, v) in n.props {
                let props = &mut self.nodes[at as usize].props;
                if props.get(&k).is_none_or(Value::is_null) {
                    props.insert(k, v);
                }
            }
            return at;
        }
        let at = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        for l in &n.labels {
            self.by_label.entry(l.to_lowercase()).or_default().push(at);
        }
        self.by_id.insert(n.id.clone(), at);
        self.nodes.push(n);
        self.out.push(Vec::new());
        self.into.push(Vec::new());
        at
    }

    /// Links two things, when both are here.
    pub fn link(&mut self, r: Rel) {
        let n = self.nodes.len() as u64;
        if u64::from(r.from) >= n || u64::from(r.to) >= n {
            return;
        }
        let at = u32::try_from(self.rels.len()).unwrap_or(u32::MAX);
        self.out[r.from as usize].push(at);
        self.into[r.to as usize].push(at);
        self.rels.push(r);
    }

    pub fn find(&self, id: &str) -> Option<u32> {
        self.by_id.get(id).copied()
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn rels(&self) -> &[Rel] {
        &self.rels
    }

    /// Each kind of thing and of link with how many there are, the most first: what a query can be about.
    pub fn kinds(&self) -> (Vec<Kind>, Vec<Kind>) {
        let mut things: HashMap<&str, Kind> = HashMap::new();
        for n in &self.nodes {
            for l in &n.labels {
                let k = things.entry(l).or_insert_with(|| Kind::new(l));
                k.add(&n.props);
            }
        }
        let mut links: HashMap<&str, Kind> = HashMap::new();
        for r in &self.rels {
            let k = links.entry(&r.kind).or_insert_with(|| Kind::new(&r.kind));
            k.add(&r.props);
            let of = |n: u32| {
                self.nodes[n as usize]
                    .labels
                    .first()
                    .cloned()
                    .unwrap_or_default()
            };
            let ends = (of(r.from), of(r.to));
            if k.between.len() < 12 && !k.between.contains(&ends) {
                k.between.push(ends);
            }
        }
        let sorted = |m: HashMap<&str, Kind>| {
            let mut v: Vec<Kind> = m.into_values().collect();
            v.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
            v
        };
        (sorted(things), sorted(links))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Kind {
    pub name: String,
    pub count: usize,
    pub properties: Vec<String>,
    /// For a link: what it goes from and to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub between: Vec<(String, String)>,
}

impl Kind {
    fn new(name: &str) -> Kind {
        Kind {
            name: name.into(),
            count: 0,
            properties: Vec::new(),
            between: Vec::new(),
        }
    }

    fn add(&mut self, props: &Map<String, Value>) {
        self.count += 1;
        for (k, v) in props {
            if !v.is_null() && !self.properties.contains(k) {
                self.properties.push(k.clone());
            }
        }
    }
}

/// What a `CALL` gives: its columns, and a row for each thing.
pub struct Called {
    /// The names after the first, which is always `node`.
    pub columns: Vec<&'static str>,
    pub rows: Vec<(u32, Vec<Value>)>,
}

/// How far a query may go.
pub struct Limits<'a> {
    pub patience: Duration,
    /// Rows in the answer.
    pub rows: usize,
    /// What `CALL name()` runs. `None` for a name it doesn't know.
    pub call: &'a (dyn Fn(&str, &Graph) -> Option<Called> + Sync),
    /// The names `call` knows, for when one is misspelt.
    pub known: &'a [&'a str],
}

/// A thing in an answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shown {
    pub id: String,
    pub name: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Linked {
    pub from: String,
    pub to: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// Rows. A thing is `{"node": id, "name": …, "label": …}`, a link `{"link": kind, "from": id, "to": id}`, and a path a list
/// of them in turn; everything else is itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Answer {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// There were more.
    pub cut: bool,
    /// The things and links in the rows, to draw.
    pub nodes: Vec<Shown>,
    pub links: Vec<Linked>,
}

/// The `$names` a query leaves to be filled in.
pub fn blanks(query: &str) -> Result<Vec<String>> {
    parse::blanks(query)
}

const STACK: usize = 256 << 20;

/// Runs a query. `params` are the values of its `$names`.
pub fn ask(g: &Graph, query: &str, params: &Map<String, Value>, l: &Limits<'_>) -> Result<Answer> {
    // (a sum of ten thousand parts is ten thousand deep: room for that is only taken when it's needed)
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("cypher".into())
            .stack_size(STACK)
            .spawn_scoped(s, || run::run(g, &parse::read(query)?, params, l))
            .map_err(|e| Error(e.to_string()))?
            .join()
            .unwrap_or_else(|_| Err(Error("The query couldn't be run.".into())))
    })
}
