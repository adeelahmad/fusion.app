//! pytts/graph_ops.py: the evidence behind one link of the map, shortest paths, neighbourhoods and
//! centrality, a selection exported as a zip, and snapshots of the whole graph to go back to.
//!
//! Node ids are the map's: v<voice id>, s<recording id>:<label>, e<entity id>, m<recording id>.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::graph::{self as G, Edge, View, ViewOpts, int_str, pstr, qs};
use crate::py::{dict, int, s};

pub const SNAPSHOT_TABLES: [&str; 12] = [
    "kg_entities",
    "kg_aliases",
    "kg_relations",
    "kg_evidence",
    "kg_files",
    "kg_merges",
    "kg_pairs",
    "kg_bans",
    "kg_meta",
    "kg_groups",
    "kg_group_members",
    "kg_claims",
];
/// Restored children-first in reverse (deleting) and parents-first (inserting).
const RESTORE_ORDER: [&str; 12] = [
    "kg_entities",
    "kg_aliases",
    "kg_relations",
    "kg_evidence",
    "kg_claims",
    "kg_files",
    "kg_merges",
    "kg_pairs",
    "kg_bans",
    "kg_meta",
    "kg_groups",
    "kg_group_members",
];

/// A node id, read: its kind and what it points at.
#[derive(Debug, Clone, PartialEq)]
pub enum Ref {
    Speaker(i64, String),
    Id(char, i64),
}

/// `_parse(nid)`.
pub fn parse(nid: &str) -> Result<Ref> {
    let mut chars = nid.chars();
    let kind = chars.next();
    let rest: &str = chars.as_str();
    if kind == Some('s') && nid.contains(':') {
        let (mid, label) = rest.split_once(':').unwrap_or((rest, ""));
        return Ok(Ref::Speaker(int_str(mid)?, label.to_string()));
    }
    if let Some(k @ ('v' | 'e' | 'm')) = kind
        && pycompat::str_is_digit(rest)
    {
        return Ok(Ref::Id(k, int_str(rest)?));
    }
    Err(db::value_error(format!(
        "not a node of the map: {}",
        pycompat::str_repr(nid)
    )))
}

fn entities_of(st: &Store, nid: &str) -> Result<Vec<i64>> {
    Ok(match parse(nid)? {
        Ref::Id('e', x) => vec![x],
        Ref::Id('v', x) => db::all(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ?",
            &[int(x)],
        )?
        .iter()
        .filter_map(|r| i(at(r, "id")))
        .collect(),
        _ => Vec::new(),
    })
}

fn speaker_clause(nid: &str, alias: &str) -> Result<(String, Vec<Py>)> {
    Ok(match parse(nid)? {
        Ref::Id('v', x) => (
            format!(
                "EXISTS (SELECT 1 FROM speakers sp WHERE sp.media_id = {alias}.media_id AND sp.label = {alias}.speaker \
                 AND sp.voice_id = ?)"
            ),
            vec![int(x)],
        ),
        Ref::Speaker(m, l) => (
            format!("{alias}.media_id = ? AND {alias}.speaker = ?"),
            vec![int(m), s(l)],
        ),
        Ref::Id('m', x) => (format!("{alias}.media_id = ?"), vec![int(x)]),
        _ => ("0".into(), Vec::new()),
    })
}

const ITEM: &str = "SELECT ev.media_id, ev.idx, ev.t, ev.quote, ev.how, ev.origin, COALESCE(vo.name, ev.speaker) AS said_by, \
                    sg.text AS line, sg.t0, COALESCE(m.title, m.name) AS title, m.dated FROM kg_evidence ev \
                    JOIN media m ON m.id = ev.media_id LEFT JOIN speakers sp ON sp.media_id = ev.media_id AND sp.label = ev.speaker \
                    LEFT JOIN voices vo ON vo.id = sp.voice_id LEFT JOIN segments sg ON sg.media_id = ev.media_id AND sg.idx = ev.idx ";

/// A title that ends in a file's extension, without it.
fn title_of(v: &Py) -> Py {
    match v {
        Py::Str(t) if !t.is_empty() => {
            let tail: String = {
                let chars: Vec<char> = t.chars().collect();
                chars[chars.len().saturating_sub(6)..].iter().collect()
            };
            if tail.contains('.') {
                s(G::stem(t))
            } else {
                v.clone()
            }
        }
        other => other.clone(),
    }
}

fn tidy(rows: Vec<Dict>) -> Py {
    Py::List(
        rows.into_iter()
            .map(|mut r| {
                if matches!(at(&r, "t"), Py::None) && !matches!(at(&r, "t0"), Py::None) {
                    let t0 = at(&r, "t0").clone();
                    set(&mut r, "t", t0);
                }
                r.remove_str("t0");
                if at(&r, "title").truthy() {
                    let t = title_of(at(&r, "title"));
                    set(&mut r, "title", t);
                }
                Py::Dict(r)
            })
            .collect(),
    )
}

fn n_of(st: &Store, sql: &str, args: &[Py]) -> Result<Py> {
    Ok(db::one(st, sql, args)?.map_or(Py::None, |r| at(&r, "n").clone()))
}

/// `link_evidence(store, source, target, kind, label, relation_id, limit)`: what a link of the map
/// rests on: the lines that say it, or the recordings two people were both in.
pub fn link_evidence(
    st: &Store,
    source: &str,
    target: &str,
    kind: &str,
    relation_id: Option<i64>,
    limit: i64,
) -> Result<Dict> {
    G::ensure(st)?;
    let limit = limit.clamp(1, 200);
    if let (Some(rid), "relation") = (relation_id.filter(|r| *r != 0), kind) {
        let total = n_of(
            st,
            "SELECT COUNT(*) AS n FROM kg_evidence WHERE relation_id = ?",
            &[int(rid)],
        )?;
        let rows = db::all(
            st,
            &format!(
                "{ITEM}WHERE ev.relation_id = ? ORDER BY m.dated, ev.media_id, ev.idx LIMIT ?"
            ),
            &[int(rid), int(limit)],
        )?;
        let rel = db::one(
            st,
            "SELECT r.type, r.description, r.origin, a.name AS a, b.name AS b FROM kg_relations r \
             JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE r.id = ?",
            &[int(rid)],
        )?;
        let mut out = Dict::new();
        set(&mut out, "items", tidy(rows));
        set(&mut out, "total", total);
        set(&mut out, "about", rel.map_or(Py::None, Py::Dict));
        return Ok(out);
    }
    if matches!(kind, "mention" | "meta") {
        let mut ents = entities_of(st, target)?;
        if ents.is_empty() {
            ents = entities_of(st, source)?;
        }
        let other = if entities_of(st, target)?.is_empty() {
            target
        } else {
            source
        };
        if ents.is_empty() {
            let mut out = Dict::new();
            set(&mut out, "items", Py::List(Vec::new()));
            set(&mut out, "total", int(0));
            return Ok(out);
        }
        let (mut who, args) = speaker_clause(other, "ev")?;
        let wh = format!(
            "ev.entity_id IN ({}) AND {}",
            qs(ents.len()),
            if kind == "meta" {
                "ev.idx < 0 AND "
            } else {
                "ev.idx >= 0 AND "
            }
        );
        if kind == "meta" && matches!(parse(other)?, Ref::Id('v', _)) {
            // a person's recordings' metadata: the recordings they spoke in
            who = "ev.media_id IN (SELECT media_id FROM speakers WHERE voice_id = ?)".into();
        }
        let mut all: Vec<Py> = db::ints(&ents);
        all.extend(args);
        let total = n_of(
            st,
            &format!("SELECT COUNT(*) AS n FROM kg_evidence ev WHERE {wh}{who}"),
            &all,
        )?;
        all.push(int(limit));
        let rows = db::all(
            st,
            &format!("{ITEM}WHERE {wh}{who} ORDER BY m.dated, ev.media_id, ev.idx LIMIT ?"),
            &all,
        )?;
        let mut out = Dict::new();
        set(&mut out, "items", tidy(rows));
        set(&mut out, "total", total);
        return Ok(out);
    }
    if matches!(kind, "talk" | "spoke") {
        let media_of = |nid: &str| -> Result<(&'static str, Vec<Py>)> {
            Ok(match parse(nid)? {
                Ref::Id('v', x) => (
                    "SELECT media_id FROM speakers WHERE voice_id = ?",
                    vec![int(x)],
                ),
                Ref::Speaker(m, _) => ("SELECT ?", vec![int(m)]),
                Ref::Id('m', x) => ("SELECT ?", vec![int(x)]),
                Ref::Id(_, x) => (
                    "SELECT media_id FROM kg_evidence WHERE entity_id = ?",
                    vec![int(x)],
                ),
            })
        };
        let (qa, aa) = media_of(source)?;
        let (qb, ab) = media_of(target)?;
        let mut args = aa;
        args.extend(ab);
        let mut largs = args.clone();
        largs.push(int(limit));
        let rows = db::all(
            st,
            &format!(
                "SELECT m.id AS media_id, COALESCE(m.title, m.name) AS title, m.dated, m.duration FROM media m \
                 WHERE m.id IN ({qa}) AND m.id IN ({qb}) ORDER BY m.dated DESC LIMIT ?"
            ),
            &largs,
        )?;
        let total = n_of(
            st,
            &format!("SELECT COUNT(*) AS n FROM media m WHERE m.id IN ({qa}) AND m.id IN ({qb})"),
            &args,
        )?;
        let mut items = Vec::new();
        for mut r in rows {
            let first = db::one(
                st,
                "SELECT idx, t0 AS t, text AS line, speaker FROM segments WHERE media_id = ? \
                 ORDER BY idx LIMIT 1",
                &[at(&r, "media_id").clone()],
            )?;
            for (k, v) in first.unwrap_or_default().iter() {
                r.insert(k.clone(), v.clone());
            }
            let t = title_of(at(&r, "title"));
            set(&mut r, "title", t);
            items.push(Py::Dict(r));
        }
        let mut out = Dict::new();
        set(&mut out, "items", Py::List(items));
        set(&mut out, "total", total);
        return Ok(out);
    }
    Err(db::value_error(
        "kind: relation, mention, meta, talk or spoke",
    ))
}

// --------------------------------------------------------------------------- paths, centrality

pub type Adj<'a> = HashMap<&'a str, Vec<(&'a str, &'a Edge)>>;

/// `adjacency(edges, direction)`.
pub fn adjacency<'a>(edges: &'a [Edge], direction: &str) -> Adj<'a> {
    let mut adj: Adj<'a> = HashMap::new();
    for e in edges {
        let (a, b) = (e.source.as_str(), e.target.as_str());
        if a == b {
            continue;
        }
        if direction != "in" {
            adj.entry(a).or_default().push((b, e));
        }
        if direction != "out" {
            adj.entry(b).or_default().push((a, e));
        }
    }
    adj
}

/// `shortest_path(edges, start, goal, direction)`: fewest hops, breadth-first, the heavier links
/// tried first: (nodes, links) or None.
///
/// Walked with petgraph's breadth-first search. Each node's links are added heaviest last, and a
/// petgraph graph lists a node's links newest first, so the walk tries the heavier links first
/// (ties by name), as pytts did.
pub fn shortest_path<'a>(
    edges: &'a [Edge],
    start: &'a str,
    goal: &'a str,
    direction: &str,
    avoid: &HashSet<String>,
) -> Option<(Vec<&'a str>, Vec<&'a Edge>)> {
    use petgraph::graph::{DiGraph, NodeIndex};
    use petgraph::visit::{Bfs, EdgeRef, NodeFiltered};
    if start == goal {
        return Some((vec![start], Vec::new()));
    }
    // Each node's links in the order pytts tried them: heaviest first, then by name.
    let adj = adjacency(edges, direction);
    let mut g: DiGraph<&'a str, &'a Edge> = DiGraph::new();
    let mut ix: HashMap<&'a str, NodeIndex> = HashMap::new();
    let mut node = |g: &mut DiGraph<&'a str, &'a Edge>, n: &'a str| {
        *ix.entry(n).or_insert_with(|| g.add_node(n))
    };
    let mut froms: Vec<&'a str> = adj.keys().copied().collect();
    froms.sort_unstable();
    for from in froms {
        let mut next = adj.get(from).cloned().unwrap_or_default();
        next.sort_by(|x, y| y.1.weight.total_cmp(&x.1.weight).then_with(|| x.0.cmp(y.0)));
        let a = node(&mut g, from);
        for (to, e) in next.into_iter().rev() {
            let b = node(&mut g, to);
            g.add_edge(a, b, e);
        }
    }
    let (&s, &t) = (ix.get(start)?, ix.get(goal)?);
    let allowed = |n: NodeIndex| {
        let id = g[n];
        id == start || id == goal || !avoid.contains(id)
    };
    let walk = NodeFiltered::from_fn(&g, allowed);
    // The order the walk reached each node; a node's link back is its earliest-reached neighbour.
    let mut order: HashMap<NodeIndex, usize> = HashMap::new();
    let mut bfs = Bfs::new(&walk, s);
    while let Some(n) = bfs.next(&walk) {
        order.insert(n, order.len());
        if n == t {
            break;
        }
    }
    if !order.contains_key(&t) {
        return None;
    }
    let (mut nodes, mut path) = (vec![goal], Vec::new());
    let mut cur = t;
    while cur != s {
        let from = g
            .neighbors_directed(cur, petgraph::Direction::Incoming)
            .filter(|p| allowed(*p))
            .filter_map(|p| order.get(&p).map(|k| (*k, p)))
            .min()?
            .1;
        let link = g
            .edges(from)
            .find(|e| e.target() == cur)
            .map(|e| *e.weight())?;
        path.push(link);
        nodes.push(g[from]);
        cur = from;
    }
    nodes.reverse();
    path.reverse();
    Some((nodes, path))
}

/// `neighbourhood(edges, start, depth, direction)`: every node within `depth` hops.
pub fn neighbourhood(
    edges: &[Edge],
    start: &str,
    depth: i64,
    direction: &str,
) -> IndexMap<String, i64> {
    let adj = adjacency(edges, direction);
    let mut hops: IndexMap<String, i64> = IndexMap::from([(start.to_string(), 0)]);
    let mut queue = VecDeque::from([start.to_string()]);
    while let Some(cur) = queue.pop_front() {
        let h = hops[&cur];
        if h >= depth {
            continue;
        }
        for (nxt, _) in adj.get(cur.as_str()).cloned().unwrap_or_default() {
            if !hops.contains_key(nxt) {
                hops.insert(nxt.to_string(), h + 1);
                queue.push_back(nxt.to_string());
            }
        }
    }
    hops
}

fn unique(nodes: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    nodes
        .iter()
        .map(String::as_str)
        .filter(|n| seen.insert(*n))
        .collect()
}

/// `pagerank(nodes, edges)`: over the undirected, weighted graph, normalised to sum 1.
pub fn pagerank(
    nodes: &[String],
    edges: &[Edge],
    damping: f64,
    rounds: usize,
) -> Vec<(String, f64)> {
    let ids = unique(nodes);
    if ids.is_empty() {
        return Vec::new();
    }
    let at: HashMap<&str, usize> = ids.iter().enumerate().map(|(k, n)| (*n, k)).collect();
    let n = ids.len();
    let mut out_w = vec![0.0f64; n];
    let mut links: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for e in edges {
        let (Some(&a), Some(&b)) = (at.get(e.source.as_str()), at.get(e.target.as_str())) else {
            continue;
        };
        if a == b {
            continue;
        }
        let w = if e.weight != 0.0 { e.weight } else { 1.0 };
        links[b].push((a, w));
        links[a].push((b, w));
        out_w[a] += w;
        out_w[b] += w;
    }
    let nf = n as f64;
    let mut rank = vec![1.0 / nf; n];
    for _ in 0..rounds {
        let mut dangling = 0.0;
        for k in 0..n {
            if out_w[k] == 0.0 {
                dangling += rank[k];
            }
        }
        let mut new = vec![(1.0 - damping) / nf + damping * dangling / nf; n];
        for k in 0..n {
            let mut sum = 0.0;
            for &(j, w) in &links[k] {
                sum += rank[j] * w / out_w[j];
            }
            new[k] += damping * sum;
        }
        let mut diff = 0.0;
        for (a, b) in new.iter().zip(&rank) {
            diff += (a - b).abs();
        }
        rank = new;
        if diff < 1e-9 {
            break;
        }
    }
    let mut total = 0.0;
    for r in &rank {
        total += r;
    }
    let total = if total == 0.0 { 1.0 } else { total };
    ids.iter()
        .zip(rank)
        .map(|(n, r)| ((*n).to_string(), r / total))
        .collect()
}

/// `betweenness(nodes, edges, sample)`: Brandes', unweighted and undirected, from up to `sample`
/// sources spread over the nodes, scaled to 0-1.
pub fn betweenness(nodes: &[String], edges: &[Edge], sample: usize) -> Vec<(String, f64)> {
    let ids = unique(nodes);
    let adj: HashMap<&str, Vec<&str>> = adjacency(edges, "any")
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().map(|(m, _)| m).collect()))
        .collect();
    let mut score: IndexMap<&str, f64> = ids.iter().map(|n| (*n, 0.0)).collect();
    let sources: Vec<&str> = if ids.len() <= sample {
        ids.clone()
    } else {
        (0..sample)
            .map(|k| ids[((k * ids.len()) as f64 / sample as f64) as usize])
            .collect()
    };
    for src in sources {
        let mut stack: Vec<&str> = Vec::new();
        let mut pred: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut sigma: HashMap<&str, f64> = HashMap::from([(src, 1.0)]);
        let mut dist: HashMap<&str, i64> = HashMap::from([(src, 0)]);
        let mut queue = VecDeque::from([src]);
        while let Some(v) = queue.pop_front() {
            stack.push(v);
            let dv = dist[v];
            for &w in adj.get(v).map(Vec::as_slice).unwrap_or(&[]) {
                if !dist.contains_key(w) {
                    dist.insert(w, dv + 1);
                    queue.push_back(w);
                }
                if dist[w] == dv + 1 {
                    let sv = sigma[v];
                    *sigma.entry(w).or_insert(0.0) += sv;
                    pred.entry(w).or_default().push(v);
                }
            }
        }
        let mut delta: HashMap<&str, f64> = HashMap::new();
        while let Some(w) = stack.pop() {
            let dw = delta.get(w).copied().unwrap_or(0.0);
            for &v in pred.get(w).map(Vec::as_slice).unwrap_or(&[]) {
                let add = sigma[v] / sigma[w] * (1.0 + dw);
                *delta.entry(v).or_insert(0.0) += add;
            }
            if w != src
                && let Some(sc) = score.get_mut(w)
            {
                *sc += delta.get(w).copied().unwrap_or(0.0);
            }
        }
    }
    let top = score.values().copied().fold(None, |m: Option<f64>, x| {
        Some(m.map_or(x, |m| if x > m { x } else { m }))
    });
    let top = match top {
        Some(t) if t != 0.0 => t,
        _ => 1.0,
    };
    score
        .into_iter()
        .map(|(n, v)| (n.to_string(), v / top))
        .collect()
}

/// `components(nodes, edges)`: connected components, largest first.
pub fn components(nodes: &[String], edges: &[Edge]) -> Vec<Vec<String>> {
    let adj = adjacency(edges, "any");
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<Vec<String>> = Vec::new();
    for n in nodes {
        if seen.contains(n.as_str()) {
            continue;
        }
        let mut comp = Vec::new();
        let mut queue = VecDeque::from([n.as_str()]);
        seen.insert(n.as_str());
        while let Some(cur) = queue.pop_front() {
            comp.push(cur.to_string());
            for (nxt, _) in adj.get(cur).map(Vec::as_slice).unwrap_or(&[]) {
                if seen.insert(nxt) {
                    queue.push_back(nxt);
                }
            }
        }
        out.push(comp);
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.len()));
    out
}

fn map_view(st: &Arc<Store>, scope: &str, ref_: &Py, limit: i64) -> Result<View> {
    G::view(
        st,
        &ViewOpts {
            scope: scope.into(),
            ref_: ref_.clone(),
            min_links: Some(1),
            limit,
            recordings: Some(false),
            ..ViewOpts::default()
        },
    )
}

/// `path_between(store, start, goal, scope, ref, direction)`: the shortest chain of links between
/// two nodes of the map, each link with its first evidence.
pub fn path_between(
    st: &Arc<Store>,
    start: &str,
    goal: &str,
    scope: &str,
    ref_: &Py,
    direction: &str,
) -> Result<Py> {
    let g = map_view(st, scope, ref_, 5000)?;
    let names: HashMap<&str, &G::Node> = g.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    for nid in [start, goal] {
        if !names.contains_key(nid) {
            return Err(db::lookup_error(format!("{nid} isn't on the map here")));
        }
    }
    let Some((nodes, path)) = shortest_path(&g.edges, start, goal, direction, &HashSet::new())
    else {
        return Ok(dict([
            ("found", Py::Bool(false)),
            (
                "nodes",
                Py::List(vec![names[start].to_py(), names[goal].to_py()]),
            ),
            ("edges", Py::List(Vec::new())),
        ]));
    };
    let mut hops = Vec::new();
    for e in path {
        let rid = e.relation_id.as_ref().and_then(i);
        let ev = link_evidence(st, &e.source, &e.target, e.kind, rid, 1)?;
        let first = match at(&ev, "items") {
            Py::List(items) => items.iter().take(1).cloned().collect(),
            _ => Vec::new(),
        };
        let Py::Dict(mut d) = e.to_py() else { continue };
        set(&mut d, "evidence", Py::List(first));
        hops.push(Py::Dict(d));
    }
    Ok(dict([
        ("found", Py::Bool(true)),
        (
            "nodes",
            Py::List(nodes.iter().map(|n| names[n].to_py()).collect()),
        ),
        ("edges", Py::List(hops)),
    ]))
}

/// `centrality(store, scope, ref)`: most connected, PageRank, betweenness, and the components.
pub fn centrality(st: &Arc<Store>, scope: &str, ref_: &Py, limit: i64, top: usize) -> Result<Py> {
    let g = map_view(st, scope, ref_, limit)?;
    let ids: Vec<String> = g.nodes.iter().map(|n| n.id.clone()).collect();
    let byid: HashMap<&str, &G::Node> = g.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let pr = pagerank(&ids, &g.edges, 0.85, 60);
    let bt = betweenness(&ids, &g.edges, 200);
    let comps = components(&ids, &g.edges);
    let ranked = |scores: &[(String, f64)]| -> Py {
        let mut v: Vec<&(String, f64)> = scores.iter().collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        Py::List(
            v.into_iter()
                .take(top)
                .map(|(n, x)| {
                    let node = byid[n.as_str()];
                    dict([
                        ("id", s(n.clone())),
                        ("name", node.name.clone()),
                        ("type", node.typ.clone()),
                        ("score", Py::Float(pycompat::round_float(*x, 6))),
                    ])
                })
                .collect(),
        )
    };
    let degree: Vec<(String, f64)> = g
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.links as f64))
        .collect();
    let (m, n) = (g.edges.len() as i64, ids.len() as i64);
    Ok(dict([
        ("nodes", int(n)),
        ("edges", int(m)),
        (
            "density",
            if n > 1 {
                Py::Float(pycompat::round_float(
                    (2 * m) as f64 / (n * (n - 1)) as f64,
                    6,
                ))
            } else {
                int(0)
            },
        ),
        ("components", int(comps.len() as i64)),
        ("largest", int(comps.first().map_or(0, |c| c.len() as i64))),
        (
            "average_links",
            if n > 0 {
                Py::Float(pycompat::round_float((2 * m) as f64 / n as f64, 2))
            } else {
                int(0)
            },
        ),
        ("most_connected", ranked(&degree)),
        ("pagerank", ranked(&pr)),
        ("betweenness", ranked(&bt)),
    ]))
}

// --------------------------------------------------------------------------- a selection, as a zip

fn local_day(t: &Py) -> String {
    crate::py::number(t).map_or_else(String::new, |x| {
        pycompat::datetime::local_strftime("%Y-%m-%d", x)
    })
}

/// `export_selection(store, ids)`: the picked people and things (details, names, notes,
/// connections, every line that says them) as JSON, CSV and Markdown in a zip: (name, bytes).
pub fn export_selection(
    st: &Store,
    ids: &[String],
    evidence_limit: i64,
) -> Result<(String, Vec<u8>)> {
    G::ensure(st)?;
    let picked: Vec<String> = unique(ids)
        .into_iter()
        .take(500)
        .map(str::to_string)
        .collect();
    if picked.is_empty() {
        return Err(db::value_error("pick something first"));
    }
    let mut out_entities: Vec<Py> = Vec::new();
    let mut rows: Vec<Dict> = Vec::new();
    let mut md: Vec<String> = vec!["# Selection from the fusion graph".into(), String::new()];
    for nid in &picked {
        let r = parse(nid)?;
        let (eid, mut info): (Option<i64>, Dict) = match &r {
            Ref::Id('m', x) => {
                if let Some(m) = db::one(
                    st,
                    "SELECT id, COALESCE(title, name) AS title, dated, duration FROM media WHERE id = ?",
                    &[int(*x)],
                )? {
                    let mut d = Dict::new();
                    set(&mut d, "id", s(nid.clone()));
                    set(&mut d, "kind", s("recording"));
                    for (k, v) in m.iter() {
                        d.insert(k.clone(), v.clone());
                    }
                    md.extend([
                        format!("## {} (recording)", pstr(at(&m, "title"))),
                        String::new(),
                    ]);
                    out_entities.push(Py::Dict(d));
                }
                continue;
            }
            Ref::Speaker(mid, label) => {
                out_entities.push(dict([
                    ("id", s(nid.clone())),
                    ("kind", s("speaker")),
                    ("recording", int(*mid)),
                    ("label", s(label.clone())),
                ]));
                continue;
            }
            Ref::Id('v', x) => {
                let v = db::one(
                    st,
                    "SELECT id, name, COALESCE(auto, 0) AS auto FROM voices WHERE id = ?",
                    &[int(*x)],
                )?;
                let ents = entities_of(st, nid)?;
                let Some(v) = v else { continue };
                let recs: Vec<Py> = db::all(
                    st,
                    "SELECT DISTINCT media_id FROM speakers WHERE voice_id = ?",
                    &[int(*x)],
                )?
                .iter()
                .map(|r| at(r, "media_id").clone())
                .collect();
                let mut d = Dict::new();
                set(&mut d, "id", s(nid.clone()));
                set(
                    &mut d,
                    "kind",
                    s(if at(&v, "auto").truthy() {
                        "voice"
                    } else {
                        "person"
                    }),
                );
                set(&mut d, "name", at(&v, "name").clone());
                set(&mut d, "recordings", Py::List(recs));
                (ents.first().copied(), d)
            }
            Ref::Id(_, x) => {
                let mut d = Dict::new();
                set(&mut d, "id", s(nid.clone()));
                set(&mut d, "kind", s("entity"));
                (Some(*x), d)
            }
        };
        if let Some(eid) = eid {
            let d = G::entity(st, eid, evidence_limit)?;
            let e = match d.get_str("entity") {
                Some(Py::Dict(e)) => e.clone(),
                _ => Dict::new(),
            };
            let name = if at(&info, "name").truthy() {
                at(&info, "name").clone()
            } else {
                at(&e, "name").clone()
            };
            set(&mut info, "name", name.clone());
            set(&mut info, "type", at(&e, "type").clone());
            set(&mut info, "description", at(&e, "description").clone());
            set(&mut info, "notes", at(&e, "notes").clone());
            set(&mut info, "dbpedia", at(&e, "uri").clone());
            set(&mut info, "wikidata", at(&e, "wikidata").clone());
            let aliases: Vec<Py> = match d.get_str("aliases") {
                Some(Py::List(a)) => a
                    .iter()
                    .map(|x| crate::py::get_or_none(x, "alias").clone())
                    .collect(),
                _ => Vec::new(),
            };
            set(&mut info, "aliases", Py::List(aliases.clone()));
            set(&mut info, "mentions", at(&d, "mentions").clone());
            let conns: Vec<Py> = match d.get_str("relations") {
                Some(Py::List(rs)) => rs
                    .iter()
                    .map(|r| {
                        let g = |k: &str| crate::py::get_or_none(r, k).clone();
                        let out = i(&g("src")) == Some(eid);
                        dict([
                            ("type", g("type")),
                            ("to", g("other_name")),
                            ("to_type", g("other_type")),
                            ("direction", s(if out { "out" } else { "in" })),
                            ("lines", g("n")),
                        ])
                    })
                    .collect(),
                _ => Vec::new(),
            };
            set(&mut info, "connections", Py::List(conns.clone()));
            if let Some(Py::List(files)) = d.get_str("files") {
                for f in files {
                    let fg = |k: &str| crate::py::get_or_none(f, k).clone();
                    if let Py::List(items) = fg("items") {
                        for it in &items {
                            let ig = |k: &str| crate::py::get_or_none(it, k).clone();
                            let or_e = |v: Py| if v.truthy() { v } else { s("") };
                            let mut row = Dict::new();
                            set(&mut row, "node", s(nid.clone()));
                            set(&mut row, "name", name.clone());
                            set(&mut row, "recording_id", fg("media_id"));
                            set(&mut row, "recording", fg("name"));
                            let dated = fg("dated");
                            set(
                                &mut row,
                                "dated",
                                s(if dated.truthy() {
                                    local_day(&dated)
                                } else {
                                    String::new()
                                }),
                            );
                            set(&mut row, "line", ig("idx"));
                            let t = ig("t");
                            set(
                                &mut row,
                                "seconds",
                                match crate::py::number(&t) {
                                    Some(x) if !matches!(t, Py::None) => {
                                        Py::Float(pycompat::round_float(x, 2))
                                    }
                                    _ => s(""),
                                },
                            );
                            set(&mut row, "said_by", or_e(ig("said_by")));
                            set(&mut row, "quote", or_e(ig("quote")));
                            set(&mut row, "text", or_e(ig("line")));
                            set(&mut row, "how", or_e(ig("how")));
                            rows.push(row);
                        }
                    }
                }
            }
            md.extend([
                format!("## {} ({})", pstr(&name), pstr(at(&info, "type"))),
                String::new(),
            ]);
            if !aliases.is_empty() {
                md.push(format!(
                    "Also called: {}",
                    aliases.iter().map(pstr).collect::<Vec<_>>().join(", ")
                ));
            }
            if at(&info, "dbpedia").truthy() {
                md.push(format!("DBpedia: {}", pstr(at(&info, "dbpedia"))));
            }
            if at(&info, "notes").truthy() {
                md.extend([String::new(), pstr(at(&info, "notes"))]);
            }
            if !conns.is_empty() {
                md.extend([String::new(), "Connections:".into()]);
                for c in conns.iter().take(60) {
                    let cg = |k: &str| pstr(crate::py::get_or_none(c, k));
                    let arrow = if cg("direction") == "out" {
                        "→"
                    } else {
                        "←"
                    };
                    md.push(format!("- {arrow} {} {}", cg("type"), cg("to")));
                }
            }
            let said: Vec<&Dict> = rows
                .iter()
                .filter(|r| at(r, "node").str_value() == Some(nid))
                .take(20)
                .collect();
            if !said.is_empty() {
                md.extend([String::new(), "Said:".into()]);
                for r in said {
                    let text = if at(r, "text").truthy() {
                        pstr(at(r, "text"))
                    } else {
                        pstr(at(r, "quote"))
                    };
                    let who = if at(r, "said_by").truthy() {
                        pstr(at(r, "said_by"))
                    } else {
                        "someone".into()
                    };
                    md.push(format!(
                        "- {} @ {}s, {who}: “{}”",
                        pstr(at(r, "recording")),
                        pstr(at(r, "seconds")),
                        text.chars().take(200).collect::<String>()
                    ));
                }
            }
            md.push(String::new());
        }
        out_entities.push(Py::Dict(info));
    }
    let cols = [
        "node",
        "name",
        "recording_id",
        "recording",
        "dated",
        "line",
        "seconds",
        "said_by",
        "quote",
        "text",
        "how",
    ];
    let mut csv = G::csv_row(&cols.iter().map(|c| (*c).to_string()).collect::<Vec<_>>());
    for r in &rows {
        csv.push_str(&G::csv_row(
            &cols
                .iter()
                .map(|c| G::csv_value(at(r, c)))
                .collect::<Vec<_>>(),
        ));
    }
    let json_opts = |ascii: bool| pycompat::JsonOpts {
        ensure_ascii: ascii,
        indent: Some(2),
        ..pycompat::JsonOpts::default()
    };
    let manifest = dict([
        ("made", Py::Float(G::now())),
        ("by", s("pytts")),
        ("nodes", crate::py::strs(&picked)),
        ("entities", int(out_entities.len() as i64)),
        ("evidence_rows", int(rows.len() as i64)),
        (
            "files",
            crate::py::strs(&["entities.json", "evidence.csv", "selection.md"]),
        ),
    ]);
    let files: Vec<(&str, String)> = vec![
        (
            "entities.json",
            pycompat::json_dumps_opts(&Py::List(out_entities), &json_opts(false))
                .unwrap_or_default(),
        ),
        ("evidence.csv", csv),
        ("selection.md", md.join("\n")),
        (
            "manifest.json",
            pycompat::json_dumps_opts(&manifest, &json_opts(true)).unwrap_or_default(),
        ),
    ];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in files {
            z.start_file(name, opts)
                .map_err(|e| PyError::new("OSError", e.to_string()))?;
            z.write_all(body.as_bytes())
                .map_err(|e| PyError::new("OSError", e.to_string()))?;
        }
        z.finish()
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
    }
    let name = format!(
        "pytts-graph-selection-{}.zip",
        fusion_catalogue::clock::strftime("%Y%m%d-%H%M%S")
    );
    Ok((name, buf.into_inner()))
}

// --------------------------------------------------------------------------- snapshots

fn table(st: &Store, t: &str) -> Result<(Vec<String>, Vec<Vec<Py>>)> {
    st.with(|d| {
        let rows = d.all(&format!("SELECT * FROM {t}"), &[])?;
        let cols = match rows.first() {
            Some(r) => r.names.iter().cloned().collect(),
            None => columns(d, t)?,
        };
        Ok((cols, rows.into_iter().map(|r| r.values).collect()))
    })
}

fn columns(d: &fusion_catalogue::store::Db, t: &str) -> Result<Vec<String>> {
    Ok(d.all(&format!("PRAGMA table_info({t})"), &[])?
        .into_iter()
        .map(|r| pstr(&r.values[1]))
        .collect())
}

/// `snapshot(store, name, description)`: the whole graph as it is now, kept to go back to.
pub fn snapshot(st: &Store, name: &str, description: &str) -> Result<Py> {
    G::ensure(st)?;
    let name = pycompat::strip(name).to_string();
    if name.is_empty() {
        return Err(db::value_error("give the snapshot a name"));
    }
    let mut data = Dict::new();
    let mut counts: Vec<(&str, i64)> = Vec::new();
    for t in SNAPSHOT_TABLES {
        let (cols, rows) = table(st, t)?;
        if matches!(t, "kg_entities" | "kg_relations" | "kg_evidence") {
            counts.push((t, rows.len() as i64));
        }
        let rows: Vec<Py> = rows
            .into_iter()
            .map(|r| {
                Py::List(
                    r.into_iter()
                        .map(|v| match v {
                            Py::Bytes(b) => s(b.iter().map(|x| char::from(*x)).collect::<String>()),
                            other => other,
                        })
                        .collect(),
                )
            })
            .collect();
        data.insert(
            s(t),
            dict([
                ("columns", crate::py::strs(&cols)),
                ("rows", Py::List(rows)),
            ]),
        );
    }
    let text = db::dumps(&Py::Dict(data));
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    z.write_all(text.as_bytes())
        .map_err(|e| PyError::new("OSError", e.to_string()))?;
    let blob = z
        .finish()
        .map_err(|e| PyError::new("OSError", e.to_string()))?;
    let c = |k: &str| counts.iter().find(|(n, _)| *n == k).map_or(0, |(_, v)| *v);
    let cur = db::exec(
        st,
        "INSERT INTO kg_snapshots(name, description, created, entities, relations, evidence, data) VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            s(name.clone()),
            s(description),
            Py::Float(G::now()),
            int(c("kg_entities")),
            int(c("kg_relations")),
            int(c("kg_evidence")),
            Py::Bytes(blob.clone()),
        ],
    )?;
    db::commit(st)?;
    Ok(dict([
        ("id", int(cur.lastrowid)),
        ("name", s(name)),
        ("kg_entities", int(c("kg_entities"))),
        ("kg_relations", int(c("kg_relations"))),
        ("kg_evidence", int(c("kg_evidence"))),
        ("bytes", int(blob.len() as i64)),
    ]))
}

pub fn snapshots(st: &Store) -> Result<Py> {
    G::ensure(st)?;
    let rows = db::all(
        st,
        "SELECT id, name, description, created, entities, relations, evidence, LENGTH(data) AS bytes \
         FROM kg_snapshots ORDER BY created DESC",
        &[],
    )?;
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

pub fn delete_snapshot(st: &Store, sid: i64) -> Result<()> {
    db::exec(st, "DELETE FROM kg_snapshots WHERE id = ?", &[int(sid)])?;
    db::commit(st)
}

/// `revert(store, sid, keep_current)`: the graph as the snapshot has it (the current one kept
/// first, unless told not to); rows about recordings or voices gone since are left out. One
/// transaction on a connection of its own.
pub fn revert(st: &Store, sid: i64, keep_current: bool) -> Result<Py> {
    let Some(row) = db::one(
        st,
        "SELECT name, data FROM kg_snapshots WHERE id = ?",
        &[int(sid)],
    )?
    else {
        return Err(db::lookup_error("no such snapshot"));
    };
    let blob = match at(&row, "data") {
        Py::Bytes(b) => b.clone(),
        Py::Str(t) => t.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    let mut text = String::new();
    std::io::Read::read_to_string(
        &mut flate2::read::ZlibDecoder::new(blob.as_slice()),
        &mut text,
    )
    .map_err(|e| {
        PyError::new(
            "zlib.error",
            format!("Error -3 while decompressing data: {e}"),
        )
    })?;
    let data =
        pycompat::json_loads(&text).map_err(|e| PyError::new("json.decoder.JSONDecodeError", e))?;
    let saved = if keep_current {
        snapshot(
            st,
            &format!("Before going back to “{}”", pstr(at(&row, "name"))),
            "kept automatically",
        )?
    } else {
        Py::None
    };
    let restored = restore(&st.path, &data)?;
    Ok(dict([("restored", restored), ("kept", saved)]))
}

fn restore(path: &str, data: &Py) -> Result<Py> {
    let wait = fusion_catalogue::store::busy_ms();
    let con = fusion_catalogue::sql::Conn::open(path, wait as f64 / 1000.0, false)?;
    let e = fusion_catalogue::sql::error;
    con.raw
        .execute_batch(&format!(
            "PRAGMA foreign_keys=ON; PRAGMA busy_timeout={wait}; BEGIN IMMEDIATE"
        ))
        .map_err(e)?;
    let work = || -> Result<Py> {
        let ids = |sql: &str| -> Result<HashSet<i64>> {
            Ok(con
                .all(sql, &[])?
                .iter()
                .filter_map(|r| r.values.first().and_then(i))
                .collect())
        };
        let media = ids("SELECT id FROM media")?;
        let voices = ids("SELECT id FROM voices")?;
        for t in RESTORE_ORDER.iter().rev() {
            con.execute(&format!("DELETE FROM {t}"), &[])?;
        }
        let mut restored = Dict::new();
        for t in RESTORE_ORDER {
            let part = crate::py::get_or_none(data, t);
            let rows = match crate::py::get_or_none(part, "rows") {
                Py::List(r) => r.clone(),
                _ => Vec::new(),
            };
            if !part.truthy() || rows.is_empty() {
                set(&mut restored, t, int(0));
                continue;
            }
            let cols: Vec<String> = match crate::py::get_or_none(part, "columns") {
                Py::List(c) => c.iter().map(pstr).collect(),
                _ => Vec::new(),
            };
            let have: HashSet<String> = con
                .all(&format!("PRAGMA table_info({t})"), &[])?
                .iter()
                .filter_map(|r| r.values.get(1).map(pstr))
                .collect();
            let use_: Vec<usize> = (0..cols.len())
                .filter(|k| have.contains(&cols[*k]))
                .collect();
            let mut rows: Vec<Vec<Py>> = rows
                .into_iter()
                .map(|r| match r {
                    Py::List(v) | Py::Tuple(v) => v,
                    _ => Vec::new(),
                })
                .collect();
            if let Some(mi) = cols.iter().position(|c| c == "media_id")
                && matches!(t, "kg_evidence" | "kg_files" | "kg_claims")
            {
                rows.retain(|r| r.get(mi).and_then(i).is_some_and(|m| media.contains(&m)));
            }
            if t == "kg_entities"
                && let Some(vi) = cols.iter().position(|c| c == "voice_id")
            {
                for r in &mut rows {
                    if let Some(v) = r.get_mut(vi)
                        && !i(v).is_some_and(|x| voices.contains(&x))
                    {
                        *v = Py::None;
                    }
                }
            }
            let names: Vec<&str> = use_.iter().map(|k| cols[*k].as_str()).collect();
            let vals: Vec<Vec<Py>> = rows
                .iter()
                .map(|r| {
                    use_.iter()
                        .map(|k| r.get(*k).cloned().unwrap_or(Py::None))
                        .collect()
                })
                .collect();
            con.executemany(
                &format!(
                    "INSERT OR IGNORE INTO {t}({}) VALUES ({})",
                    names.join(", "),
                    vec!["?"; use_.len()].join(", ")
                ),
                &vals,
            )?;
            set(&mut restored, t, int(rows.len() as i64));
        }
        Ok(Py::Dict(restored))
    };
    match work() {
        Ok(v) => {
            con.raw.execute_batch("COMMIT").map_err(e)?;
            Ok(v)
        }
        Err(err) => {
            let _ = con.raw.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(a: &str, b: &str, w: f64) -> Edge {
        Edge {
            source: a.into(),
            target: b.into(),
            kind: "talk",
            label: "talked with".into(),
            weight: w,
            relation_id: None,
            origin: None,
            extra: Vec::new(),
            both: true,
        }
    }

    /// The hand-written walk this replaced, kept to check petgraph's walk finds the same path.
    fn old_shortest_path<'a>(
        edges: &'a [Edge],
        start: &'a str,
        goal: &'a str,
        direction: &str,
        avoid: &HashSet<String>,
    ) -> Option<(Vec<&'a str>, Vec<&'a Edge>)> {
        if start == goal {
            return Some((vec![start], Vec::new()));
        }
        let adj = adjacency(edges, direction);
        let mut prev: HashMap<&str, (&str, &Edge)> = HashMap::new();
        let mut seen: HashSet<&str> = HashSet::from([start]);
        let mut queue = VecDeque::from([start]);
        while let Some(cur) = queue.pop_front() {
            let mut next: Vec<(&str, &Edge)> = adj.get(cur).cloned().unwrap_or_default();
            next.sort_by(|x, y| y.1.weight.total_cmp(&x.1.weight).then_with(|| x.0.cmp(y.0)));
            for (nxt, e) in next {
                if seen.contains(nxt) || (avoid.contains(nxt) && nxt != start && nxt != goal) {
                    continue;
                }
                seen.insert(nxt);
                prev.insert(nxt, (cur, e));
                if nxt == goal {
                    let (mut nodes, mut path) = (vec![goal], Vec::new());
                    while *nodes.last().unwrap() != start {
                        let (p, pe) = prev[nodes[nodes.len() - 1]];
                        path.push(pe);
                        nodes.push(p);
                    }
                    nodes.reverse();
                    path.reverse();
                    return Some((nodes, path));
                }
                queue.push_back(nxt);
            }
        }
        None
    }

    #[test]
    fn petgraph_walk_matches_the_old_one() {
        let mut rng = fastrand::Rng::with_seed(7);
        for round in 0..400 {
            let n = rng.usize(2..14);
            let names: Vec<String> = (0..n).map(|k| format!("n{k}")).collect();
            let edges: Vec<Edge> = (0..rng.usize(0..n * 3))
                .map(|_| {
                    let w = [1.0, 1.0, 2.0, 3.0][rng.usize(0..4)];
                    edge(&names[rng.usize(0..n)], &names[rng.usize(0..n)], w)
                })
                .collect();
            let avoid: HashSet<String> = names
                .iter()
                .filter(|_| rng.u8(0..5) == 0)
                .cloned()
                .collect();
            for dir in ["any", "out", "in"] {
                for a in &names {
                    for b in &names {
                        let want = old_shortest_path(&edges, a, b, dir, &avoid);
                        let got = shortest_path(&edges, a, b, dir, &avoid);
                        let key = |r: &Option<(Vec<&str>, Vec<&Edge>)>| {
                            r.as_ref().map(|(ns, es)| {
                                (
                                    ns.iter().map(|x| (*x).to_string()).collect::<Vec<_>>(),
                                    es.iter().map(|e| *e as *const Edge).collect::<Vec<_>>(),
                                )
                            })
                        };
                        assert_eq!(key(&got), key(&want), "round {round} {dir} {a}->{b}");
                    }
                }
            }
        }
    }

    #[test]
    fn walks_and_ranks() {
        let edges = vec![
            edge("a", "b", 1.0),
            edge("b", "c", 2.0),
            edge("a", "c", 1.0),
            edge("c", "d", 1.0),
        ];
        let ids: Vec<String> = ["a", "b", "c", "d", "x"]
            .iter()
            .map(|x| (*x).to_string())
            .collect();
        let (nodes, path) = shortest_path(&edges, "a", "d", "any", &HashSet::new()).unwrap();
        assert_eq!(nodes, vec!["a", "c", "d"]);
        assert_eq!(path.len(), 2);
        let pr = pagerank(&ids, &edges, 0.85, 60);
        let total: f64 = pr.iter().map(|x| x.1).sum();
        assert!((total - 1.0).abs() < 1e-12);
        let bt = betweenness(&ids, &edges, 200);
        assert_eq!(bt.iter().find(|x| x.0 == "c").unwrap().1, 1.0);
        let comps = components(&ids, &edges);
        assert_eq!(comps.len(), 2);
        assert_eq!(
            parse("s3:SPEAKER_0").unwrap(),
            Ref::Speaker(3, "SPEAKER_0".into())
        );
        assert!(parse("x9").is_err());
    }
}
