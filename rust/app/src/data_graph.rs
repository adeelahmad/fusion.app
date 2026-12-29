//! The library as a graph to ask in Cypher (ADR-190): people, topics, recordings, files, collections, projects, to-dos,
//! tags and claims, and what links them.
//!
//! It's read from the Data page's own tables ([`fusion_tables::library`]), so nothing is in it that isn't in them, and it's
//! kept in memory until the library changes. The kinds of things and links are names saved queries carry: add, never
//! rename. The ids are the map's (`v3` a person, `e12` a topic, `m5` a recording), and `x8` for a file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use fusion_cypher::{Answer, Called, Graph, Limits, Node, Rel, kind};
use fusion_reads::api::Api;
use fusion_reads::graph::Edge;
use fusion_reads::{graph_groups, graph_ops};
use fusion_tables::{PATIENCE, Sheet, Source};
use serde_json::{Map, Value, json};

/// How long a graph is good for when the library keeps changing.
const FRESH: Duration = Duration::from_secs(30);
/// Rows taken of each table.
const MOST: usize = 2_000_000;
/// Where the walks for `betweenness` start from.
const SAMPLE: usize = 200;
/// The name of an answer's sheet.
pub const SHEET: &str = "answer";
const CALLS: [&str; 5] = [
    "pagerank",
    "betweenness",
    "communities",
    "components",
    "degree",
];

type Stamp = Vec<Option<(SystemTime, u64)>>;

struct Kept {
    path: PathBuf,
    stamp: Stamp,
    at: Instant,
    graph: Arc<Graph>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn stamp(p: &Path) -> Stamp {
    ["", "-wal"]
        .iter()
        .map(|end| {
            let mut n = p.as_os_str().to_owned();
            n.push(end);
            let m = std::fs::metadata(n).ok()?;
            Some((m.modified().ok()?, m.len()))
        })
        .collect()
}

/// The graph, read now when the library has changed since it was.
pub fn read(
    api: &Arc<Api>,
    open: impl FnOnce() -> Result<Arc<Mutex<Source>>, String>,
) -> Result<Arc<Graph>, String> {
    let path = PathBuf::from(api.db_path());
    // (one at a time: a second question waits for the first one's graph instead of reading it again)
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let now = stamp(&path);
    if let Some(k) = &*kept
        && k.path == path
        && (k.stamp == now || k.at.elapsed() < FRESH)
    {
        return Ok(k.graph.clone());
    }
    let s = open()?;
    let graph = Arc::new(build(&s.lock().unwrap_or_else(PoisonError::into_inner))?);
    *kept = Some(Kept {
        path,
        stamp: now,
        at: Instant::now(),
        graph: graph.clone(),
    });
    Ok(graph)
}

/// Rows of the library's tables, as objects.
struct Tables<'a> {
    s: &'a Source,
    here: HashSet<String>,
}

impl Tables<'_> {
    fn each(
        &self,
        table: &str,
        columns: &str,
        f: &mut dyn FnMut(Map<String, Value>),
    ) -> Result<(), String> {
        if !self.here.contains(table) {
            return Ok(());
        }
        let p = self
            .s
            .query(&format!("SELECT {columns} FROM {table}"), &Map::new(), MOST)
            .map_err(|e| e.0)?;
        for r in p.rows {
            f(p.columns
                .iter()
                .cloned()
                .zip(r)
                .filter(|(_, v)| !v.is_null())
                .collect());
        }
        Ok(())
    }
}

/// `web page` as `WebPage`.
fn label(t: &str) -> String {
    t.split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| {
            let mut c = w.chars();
            Some(c.next()?.to_uppercase().chain(c).collect::<String>())
        })
        .collect()
}

fn build(s: &Source) -> Result<Graph, String> {
    let t = Tables {
        s,
        here: s
            .tables()
            .map_err(|e| e.0)?
            .into_iter()
            .map(|t| t.name)
            .collect(),
    };
    let mut g = Graph::new();
    let id = |r: &Map<String, Value>, k: &str| r.get(k).and_then(Value::as_i64);
    let word = |r: &Map<String, Value>, k: &str| {
        r.get(k).and_then(Value::as_str).unwrap_or("").to_string()
    };

    // ---- things
    t.each("people", "*", &mut |r| {
        if let Some(n) = id(&r, "id") {
            g.node(Node {
                id: format!("v{n}"),
                labels: vec!["Person".into()],
                props: r,
            });
        }
    })?;
    // (a topic that is a person is that person)
    let mut topics: HashMap<i64, u32> = HashMap::new();
    t.each("topics", "*", &mut |mut r| {
        let Some(n) = id(&r, "id") else { return };
        let mut labels = vec![label(&word(&r, "type"))];
        labels.retain(|l| !l.is_empty());
        labels.push("Topic".into());
        let node = match id(&r, "person_id") {
            Some(p) => {
                r.remove("id");
                format!("v{p}")
            }
            None => format!("e{n}"),
        };
        r.remove("person_id");
        topics.insert(
            n,
            g.node(Node {
                id: node,
                labels,
                props: r,
            }),
        );
    })?;
    t.each("recordings", "*", &mut |r| {
        if let Some(n) = id(&r, "id") {
            g.node(Node {
                id: format!("m{n}"),
                labels: vec!["Recording".into()],
                props: r,
            });
        }
    })?;
    let mut inside = Vec::new();
    t.each("files", "*", &mut |mut r| {
        let Some(n) = id(&r, "id") else { return };
        let mut labels = vec![label(&word(&r, "kind"))];
        labels.retain(|l| !l.is_empty());
        labels.push("File".into());
        if let Some(p) = id(&r, "part_of") {
            inside.push((format!("x{n}"), format!("x{p}")));
        }
        r.remove("part_of");
        g.node(Node {
            id: format!("x{n}"),
            labels,
            props: r,
        });
    })?;
    t.each("collections", "*", &mut |r| {
        if let Some(n) = id(&r, "id") {
            g.node(Node {
                id: format!("c{n}"),
                labels: vec!["Collection".into()],
                props: r,
            });
        }
    })?;
    t.each("projects", "*", &mut |mut r| {
        let Some(n) = id(&r, "id") else { return };
        if let Some(p) = id(&r, "part_of") {
            inside.push((format!("h{n}"), format!("h{p}")));
        }
        r.remove("part_of");
        let l = label(&word(&r, "kind"));
        g.node(Node {
            id: format!("h{n}"),
            labels: vec![if l.is_empty() { "Project".into() } else { l }],
            props: r,
        });
    })?;
    let mut links: Vec<(String, String, String, Map<String, Value>)> = inside
        .into_iter()
        .map(|(a, b)| (a, b, "PART_OF".into(), Map::new()))
        .collect();
    let mut link = |a: String, b: String, k: &str, p: Value| {
        links.push((a, b, kind(k), p.as_object().cloned().unwrap_or_default()));
    };
    t.each("todos", "*", &mut |mut r| {
        let Some(n) = id(&r, "id") else { return };
        if let Some(p) = id(&r, "project_id") {
            link(format!("t{n}"), format!("h{p}"), "FOR", json!({}));
        }
        r.remove("project_id");
        g.node(Node {
            id: format!("t{n}"),
            labels: vec!["Todo".into()],
            props: r,
        });
    })?;
    t.each("claims", "*", &mut |mut r| {
        let Some(n) = id(&r, "id") else { return };
        if let Some(m) = id(&r, "recording_id") {
            link(
                format!("k{n}"),
                format!("m{m}"),
                "SAID_IN",
                json!({"seconds": r.get("seconds")}),
            );
        }
        r.remove("recording_id");
        // (what it says is its name)
        let name = r.get("claim").cloned().unwrap_or_default();
        r.insert("name".into(), name);
        let mut labels = vec![label(&word(&r, "type"))];
        labels.retain(|l| !l.is_empty());
        labels.push("Claim".into());
        g.node(Node {
            id: format!("k{n}"),
            labels,
            props: r,
        });
    })?;
    t.each("tags", "file_id, tag", &mut |r| {
        let Some(n) = id(&r, "file_id") else { return };
        let tag = word(&r, "tag");
        g.node(Node {
            id: format!("tag:{tag}"),
            labels: vec!["Tag".into()],
            props: json!({"name": tag})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        });
        link(format!("x{n}"), format!("tag:{tag}"), "TAGGED", json!({}));
    })?;

    // ---- what links them
    let place = |r: &Map<String, Value>| {
        id(r, "recording_id")
            .map(|n| format!("m{n}"))
            .or_else(|| id(r, "file_id").map(|n| format!("x{n}")))
    };
    let topic = |n: Option<i64>| n.and_then(|n| topics.get(&n)).copied();
    t.each("speakers", "*", &mut |r| {
        if let (Some(p), Some(m)) = (id(&r, "person_id"), id(&r, "recording_id")) {
            link(
                format!("v{p}"),
                format!("m{m}"),
                "SPOKE_IN",
                json!({"minutes": r.get("minutes"), "lines": r.get("lines")}),
            );
        }
    })?;
    let mut by_node: Vec<Rel> = Vec::new();
    t.each("mentions", "*", &mut |r| {
        if let (Some(a), Some(b)) = (
            topic(id(&r, "topic_id")),
            place(&r).and_then(|b| g.find(&b)),
        ) {
            by_node.push(Rel {
                from: a,
                to: b,
                kind: "MENTIONED_IN".into(),
                props: json!({"times": r.get("times")})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            });
        }
    })?;
    t.each("links", "*", &mut |r| {
        if let (Some(a), Some(b)) = (topic(id(&r, "from_id")), topic(id(&r, "to_id"))) {
            by_node.push(Rel {
                from: a,
                to: b,
                kind: kind(&word(&r, "type")),
                props: json!({"description": r.get("description")})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            });
        }
    })?;
    t.each("collection_files", "*", &mut |r| {
        if let (Some(a), Some(c)) = (place(&r), id(&r, "collection_id")) {
            link(a, format!("c{c}"), "IN", json!({}));
        }
    })?;
    t.each("file_people", "*", &mut |r| {
        if let (Some(f), Some(p)) = (id(&r, "file_id"), id(&r, "person_id")) {
            let how = word(&r, "how");
            link(
                format!("x{f}"),
                format!("v{p}"),
                if how.is_empty() { "ABOUT" } else { &how },
                json!({}),
            );
        }
    })?;
    t.each("email_people", "email_id, role, person_id", &mut |r| {
        if let (Some(e), Some(p)) = (id(&r, "email_id"), id(&r, "person_id")) {
            let role = word(&r, "role");
            let k = if role == "from" { "SENT" } else { "RECEIVED" };
            link(format!("v{p}"), format!("x{e}"), k, json!({"role": role}));
        }
    })?;
    for r in by_node {
        g.link(r);
    }
    for (a, b, kind, mut props) in links {
        props.retain(|_, v| !v.is_null());
        if let (Some(from), Some(to)) = (g.find(&a), g.find(&b)) {
            g.link(Rel {
                from,
                to,
                kind,
                props,
            });
        }
    }
    Ok(g)
}

/// What there is to ask about, as tables are listed: a kind of thing, then a kind of link.
pub fn kinds(g: &Graph) -> Result<Value, String> {
    let (things, links) = g.kinds();
    let row = |k: &fusion_cypher::Kind, link: bool| {
        let about: Vec<String> = k
            .between
            .iter()
            .map(|(a, b)| format!("{a} to {b}"))
            .collect();
        let columns: Vec<Value> = k
            .properties
            .iter()
            .map(|p| json!({"name": p, "type": "", "key": false}))
            .collect();
        json!({"name": k.name, "about": about.join(", "), "columns": columns, "rows": k.count, "link": link})
    };
    let all: Vec<Value> = things
        .iter()
        .map(|k| row(k, false))
        .chain(links.iter().map(|k| row(k, true)))
        .collect();
    Ok(json!({"tables": all, "calls": CALLS}))
}

fn edges(g: &Graph) -> (Vec<String>, Vec<Edge>) {
    let ids: Vec<String> = g.nodes().iter().map(|n| n.id.clone()).collect();
    let edges = g
        .rels()
        .iter()
        .filter(|r| r.from != r.to)
        .map(|r| Edge {
            source: ids[r.from as usize].clone(),
            target: ids[r.to as usize].clone(),
            kind: "relation",
            label: String::new(),
            weight: 1.0,
            relation_id: None,
            origin: None,
            extra: Vec::new(),
            both: false,
        })
        .collect();
    (ids, edges)
}

/// The map's own sums, by the name `CALL` has for each.
fn call(name: &str, g: &Graph) -> Option<Called> {
    let one = |column, all: Vec<(String, Value)>| {
        let mut rows: Vec<(u32, Vec<Value>)> = all
            .into_iter()
            .filter_map(|(n, v)| Some((g.find(&n)?, vec![v])))
            .collect();
        rows.sort_by_key(|r| r.0);
        Some(Called {
            columns: vec![column],
            rows,
        })
    };
    let scores = |v: Vec<(String, f64)>| v.into_iter().map(|(n, s)| (n, json!(s))).collect();
    match name {
        "pagerank" => {
            let (ids, e) = edges(g);
            one("score", scores(graph_ops::pagerank(&ids, &e, 0.85, 60)))
        }
        "betweenness" => {
            let (ids, e) = edges(g);
            one("score", scores(graph_ops::betweenness(&ids, &e, SAMPLE)))
        }
        "components" => {
            let (ids, e) = edges(g);
            let all = graph_ops::components(&ids, &e);
            let all = all
                .into_iter()
                .enumerate()
                .flat_map(|(i, c)| c.into_iter().map(move |n| (n, json!(i + 1))))
                .collect();
            one("component", all)
        }
        "communities" => {
            let mut w = indexmap::IndexMap::new();
            for r in g.rels().iter().filter(|r| r.from != r.to) {
                let (a, b) = (r.from.min(r.to) as usize, r.from.max(r.to) as usize);
                *w.entry((a, b)).or_insert(0.0) += 1.0;
            }
            let c = graph_groups::leiden(g.nodes().len(), &w, 1.0, 42, 30);
            Some(Called {
                columns: vec!["community"],
                rows: (0u32..)
                    .zip(c)
                    .map(|(n, c)| (n, vec![json!(c + 1)]))
                    .collect(),
            })
        }
        "degree" => {
            let mut n = vec![0u64; g.nodes().len()];
            for r in g.rels() {
                n[r.from as usize] += 1;
                n[r.to as usize] += 1;
            }
            Some(Called {
                columns: vec!["links"],
                rows: (0u32..).zip(n).map(|(i, n)| (i, vec![json!(n)])).collect(),
            })
        }
        _ => None,
    }
}

pub fn ask(
    g: &Graph,
    query: &str,
    params: &Map<String, Value>,
    most: usize,
) -> Result<Answer, String> {
    fusion_cypher::ask(
        g,
        query,
        params,
        &Limits {
            patience: PATIENCE,
            rows: most,
            call: &call,
            known: &CALLS,
        },
    )
    .map_err(|e| e.0)
}

/// A cell in words: a thing by its name, a link by its kind.
fn plain(v: &Value) -> Value {
    match v {
        Value::Object(o) if o.contains_key("node") => o.get("name").cloned().unwrap_or_default(),
        Value::Object(o) if o.contains_key("link") => o.get("link").cloned().unwrap_or_default(),
        Value::Array(a) => {
            let words: Vec<String> = a
                .iter()
                .map(|v| match plain(v) {
                    Value::String(t) => t,
                    v => v.to_string(),
                })
                .collect();
            json!(words.join(", "))
        }
        Value::Object(_) => json!(v.to_string()),
        v => v.clone(),
    }
}

/// An answer as a sheet, to save as a file.
pub fn sheet(a: Answer) -> Sheet {
    let rows = a
        .rows
        .iter()
        .map(|r| Value::Object(a.columns.iter().cloned().zip(r.iter().map(plain)).collect()))
        .collect();
    Sheet {
        name: SHEET.into(),
        columns: a.columns,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet_of(name: &str, columns: &[&str], rows: Value) -> Sheet {
        Sheet {
            name: name.into(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            rows: rows
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    let r = r.as_array().cloned().unwrap_or_default();
                    Value::Object(columns.iter().map(|c| c.to_string()).zip(r).collect())
                })
                .collect(),
        }
    }

    #[test]
    fn a_library_is_a_graph() {
        let s = Source::sheets(&[
            sheet_of(
                "people",
                &["id", "name"],
                json!([[1, "Wren"], [2, "Finch"]]),
            ),
            sheet_of(
                "topics",
                &["id", "name", "type", "person_id"],
                json!([[7, "Wren B", "Person", 1], [8, "Whitby", "Location", null]]),
            ),
            sheet_of("recordings", &["id", "name"], json!([[5, "Tide talk"]])),
            sheet_of(
                "files",
                &["id", "kind", "name", "part_of"],
                json!([[9, "web page", "Tides", null], [10, "picture", "Chart", 9]]),
            ),
            sheet_of(
                "speakers",
                &["recording_id", "person_id", "minutes"],
                json!([[5, 1, 30], [5, 2, 10], [5, null, 1]]),
            ),
            sheet_of(
                "mentions",
                &["topic_id", "recording_id", "file_id", "times"],
                json!([[8, 5, null, 4], [7, null, 9, 1]]),
            ),
            sheet_of(
                "links",
                &["from_id", "type", "to_id"],
                json!([[7, "lives in", 8]]),
            ),
            sheet_of(
                "email_people",
                &["email_id", "role", "person_id"],
                json!([[9, "from", 2]]),
            ),
        ])
        .expect("sheets");
        let g = build(&s).expect("graph");
        let q = |q: &str| ask(&g, q, &Map::new(), 50).unwrap_or_else(|e| panic!("{q}: {e}"));
        let names = |t: &str| {
            q(t).rows
                .iter()
                .map(|r| r.iter().map(plain).collect::<Value>())
                .collect::<Value>()
        };
        // the topic that is a person is one with them
        assert_eq!(
            names("MATCH (p:Person) RETURN p ORDER BY p.name"),
            json!([["Finch"], ["Wren"]])
        );
        assert_eq!(
            names("MATCH (p:Person)-[:LIVES_IN]->(w:Location) RETURN p, w"),
            json!([["Wren", "Whitby"]])
        );
        assert_eq!(
            names("MATCH (p)-[:MENTIONED_IN]->(f:WebPage) RETURN p"),
            json!([["Wren"]])
        );
        assert_eq!(
            names("MATCH (:Picture)-[:PART_OF]->(f:File)<-[:SENT]-(p) RETURN p.name"),
            json!([["Finch"]])
        );
        assert_eq!(
            names("MATCH (a:Person {name: 'Finch'})-[:SPOKE_IN]->()<-[:SPOKE_IN]-(b) RETURN b"),
            json!([["Wren"]])
        );
        for c in CALLS {
            let a = q(&format!("CALL {c}() RETURN *"));
            assert_eq!(a.rows.len(), g.nodes().len(), "{c}");
        }
        // (worked out apart from this code: the page 0.218, Wren 0.205, the recording 0.204)
        assert_eq!(
            names("CALL pagerank() YIELD node, score RETURN node ORDER BY score DESC LIMIT 2"),
            json!([["Tides"], ["Wren"]])
        );
        let k = kinds(&g).expect("kinds");
        assert!(
            k["tables"]
                .as_array()
                .expect("list")
                .iter()
                .any(|t| t["name"] == "SPOKE_IN" && t["about"] == "Person to Recording")
        );
        let saved = sheet(q(
            "MATCH p = (a:Person)-[:LIVES_IN]->(b) RETURN p, a, 1.5 AS n",
        ));
        assert_eq!(
            saved.rows,
            [json!({"p": "Wren, LIVES_IN, Whitby", "a": "Wren", "n": 1.5})]
        );
    }
}
