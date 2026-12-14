//! The people graph: who is heard in the same recordings, each person's rank in it (PageRank) and
//! the cluster they belong to (Leiden). `GET /api/graph/people`.
//!
//! People are the named voices. Two people are linked once for every recording both are heard in.
//! The graph is a petgraph `UnGraph`; islands (people who never share a recording, even through
//! others) come from petgraph. The rank is the map's own weighted PageRank (graph_ops::pagerank,
//! checked bit for bit against the Python app): petgraph's `page_rank` ignores how often two people
//! meet and takes n² steps a round. Clusters are the map's Leiden (graph_groups::leiden), the same
//! seed every time, so a person keeps their cluster until the recordings change.

use std::collections::HashMap;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use indexmap::IndexMap;
use petgraph::graph::{NodeIndex, UnGraph};
use pycompat::Py;

use crate::db::{self, at, i};
use crate::graph::pstr;
use crate::py::{dict, int, s};

/// Two people (indexes into the names) and how many recordings both are in.
pub type Pair = (usize, usize, i64);

/// One person in the graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub name: String,
    /// PageRank over the graph, scaled so the top person is 1.
    pub rank: f64,
    /// 1 for the top person; people with no links share the last place.
    pub place: usize,
    /// People they share a recording with.
    pub links: usize,
    /// Recordings shared with anyone (counted once per other person).
    pub together: i64,
    /// Index into `People::clusters`, or None for someone heard with nobody.
    pub cluster: Option<usize>,
}

/// A cluster: people heard together more than with the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub id: usize,
    pub name: String,
    /// Member names, highest rank first.
    pub members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct People {
    pub people: Vec<Person>,
    pub clusters: Vec<Cluster>,
    pub islands: usize,
    pub links: usize,
}

/// The rank and clusters for `names`, linked by `pairs` ((a, b) indexes into `names`, how many
/// recordings both are in). Pure: the store is read by `people_graph`.
pub fn rank_and_cluster(names: &[String], pairs: &[Pair]) -> People {
    let n = names.len();
    let mut g: UnGraph<usize, i64> = UnGraph::with_capacity(n, pairs.len());
    let ix: Vec<NodeIndex> = (0..n).map(|k| g.add_node(k)).collect();
    let mut weights: IndexMap<(usize, usize), f64> = IndexMap::new();
    for &(a, b, w) in pairs {
        if a == b || a >= n || b >= n || w <= 0 {
            continue;
        }
        g.add_edge(ix[a], ix[b], w);
        *weights.entry((a.min(b), a.max(b))).or_insert(0.0) += w as f64;
    }
    let islands = petgraph::algo::connected_components(&g);

    // Rank: weighted PageRank, over ids the map's function understands.
    let ids: Vec<String> = (0..n).map(|k| format!("p{k}")).collect();
    let edges: Vec<crate::graph::Edge> = weights
        .iter()
        .map(|(&(a, b), &w)| crate::graph::Edge {
            source: ids[a].clone(),
            target: ids[b].clone(),
            kind: "talk",
            label: String::new(),
            weight: w,
            relation_id: None,
            origin: None,
            extra: Vec::new(),
            both: true,
        })
        .collect();
    let pr: Vec<f64> = crate::graph_ops::pagerank(&ids, &edges, 0.85, 60)
        .into_iter()
        .map(|(_, r)| r)
        .collect();
    let top = pr.iter().copied().fold(0.0f64, f64::max);
    let links: Vec<usize> = ix.iter().map(|x| g.neighbors(*x).count()).collect();
    let together: Vec<i64> = ix
        .iter()
        .map(|x| g.edges(*x).map(|e| *e.weight()).sum())
        .collect();

    // Places: by rank, then by name; people with no links all come last, sharing one place.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        (links[b] > 0)
            .cmp(&(links[a] > 0))
            .then(pr[b].total_cmp(&pr[a]))
            .then_with(|| names[a].cmp(&names[b]))
    });
    let linked = order.iter().filter(|&&k| links[k] > 0).count();
    let mut place = vec![0usize; n];
    for (p, &k) in order.iter().enumerate() {
        place[k] = if links[k] > 0 { p + 1 } else { linked + 1 };
    }

    // Clusters: Leiden over the linked people only (someone heard with nobody has no cluster).
    let comm = crate::graph_groups::leiden(n, &weights, 1.0, 42, 30);
    let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for &k in &order {
        if links[k] > 0
            && let Some(&c) = comm.get(k)
        {
            groups.entry(c).or_default().push(k);
        }
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    // Largest first; ties by their top member's place.
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then(place[a[0]].cmp(&place[b[0]])));
    let mut cluster_of: Vec<Option<usize>> = vec![None; n];
    let clusters: Vec<Cluster> = groups
        .iter()
        .enumerate()
        .map(|(c, members)| {
            for &k in members {
                cluster_of[k] = Some(c);
            }
            Cluster {
                id: c + 1,
                name: cluster_name(
                    &members
                        .iter()
                        .map(|&k| names[k].as_str())
                        .collect::<Vec<_>>(),
                ),
                members: members.iter().map(|&k| names[k].clone()).collect(),
            }
        })
        .collect();

    let people = order
        .iter()
        .map(|&k| Person {
            name: names[k].clone(),
            rank: if top > 0.0 && links[k] > 0 {
                pr[k] / top
            } else {
                0.0
            },
            place: place[k],
            links: links[k],
            together: together[k],
            cluster: cluster_of[k],
        })
        .collect();
    People {
        people,
        clusters,
        islands,
        links: g.edge_count(),
    }
}

/// "Ali", "Ali and Sara", "Ali, Sara and 3 more": named after its top two members.
pub fn cluster_name(members: &[&str]) -> String {
    match members {
        [] => String::new(),
        [a] => (*a).to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// Every named person and how many recordings each pair shares, from the catalogue.
pub fn read(st: &Store) -> Result<(Vec<String>, Vec<Pair>)> {
    let voices = db::all(st, "SELECT id, name FROM voices ORDER BY name", &[])?;
    let mut names = Vec::with_capacity(voices.len());
    let mut at_id: HashMap<i64, usize> = HashMap::new();
    for v in &voices {
        let (Some(id), name) = (i(at(v, "id")), pstr(at(v, "name"))) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        at_id.insert(id, names.len());
        names.push(name);
    }
    let rows = db::all(
        st,
        "SELECT a.voice_id AS a, b.voice_id AS b, COUNT(DISTINCT a.media_id) AS n \
         FROM speakers a JOIN speakers b ON b.media_id = a.media_id AND b.voice_id > a.voice_id \
         WHERE a.voice_id IS NOT NULL GROUP BY a.voice_id, b.voice_id",
        &[],
    )?;
    let mut pairs = Vec::with_capacity(rows.len());
    for r in &rows {
        if let (Some(a), Some(b), Some(n)) = (i(at(r, "a")), i(at(r, "b")), i(at(r, "n")))
            && let (Some(&a), Some(&b)) = (at_id.get(&a), at_id.get(&b))
        {
            pairs.push((a, b, n));
        }
    }
    Ok((names, pairs))
}

/// `GET /api/graph/people[?name=]`: everyone's rank and cluster, or one person's.
pub fn people_graph(st: &Arc<Store>, name: Option<&str>) -> Result<Py> {
    let (names, pairs) = read(st)?;
    let g = rank_and_cluster(&names, &pairs);
    let total = g.people.len() as i64;
    let person = |p: &Person| {
        let cluster = p.cluster.map_or(Py::None, |c| {
            let cl = &g.clusters[c];
            dict([
                ("id", int(cl.id as i64)),
                ("name", s(cl.name.clone())),
                ("size", int(cl.members.len() as i64)),
            ])
        });
        dict([
            ("name", s(p.name.clone())),
            ("rank", Py::Float(pycompat::round_float(p.rank, 4))),
            ("place", int(p.place as i64)),
            ("of", int(total)),
            ("links", int(p.links as i64)),
            ("together", int(p.together)),
            ("cluster", cluster),
        ])
    };
    if let Some(want) = name {
        let Some(p) = g.people.iter().find(|p| p.name == want) else {
            return Err(db::lookup_error(format!("{want} isn't one of your people")));
        };
        let mut out = match person(p) {
            Py::Dict(d) => d,
            _ => pycompat::Dict::new(),
        };
        let with: Vec<Py> = p.cluster.map_or_else(Vec::new, |c| {
            g.clusters[c]
                .members
                .iter()
                .filter(|m| **m != p.name)
                .take(12)
                .map(|m| s(m.clone()))
                .collect()
        });
        db::set(&mut out, "cluster_members", Py::List(with));
        return Ok(Py::Dict(out));
    }
    Ok(dict([
        ("people", Py::List(g.people.iter().map(person).collect())),
        (
            "clusters",
            Py::List(
                g.clusters
                    .iter()
                    .map(|c| {
                        dict([
                            ("id", int(c.id as i64)),
                            ("name", s(c.name.clone())),
                            ("size", int(c.members.len() as i64)),
                            (
                                "members",
                                Py::List(c.members.iter().map(|m| s(m.clone())).collect()),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("islands", int(g.islands as i64)),
        ("links", int(g.links as i64)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn ranks_and_clusters_two_circles() {
        // Ali and Sara's circle (0-3), Omar's circle (4-6), Zed heard with nobody (7).
        let n = names(&[
            "Ali", "Sara", "Bilal", "Hina", "Omar", "Nadia", "Tariq", "Zed",
        ]);
        let pairs = vec![
            (0, 1, 9),
            (0, 2, 4),
            (0, 3, 4),
            (1, 2, 3),
            (1, 3, 2),
            (2, 3, 1),
            (4, 5, 5),
            (4, 6, 5),
            (5, 6, 2),
            (3, 4, 1),
        ];
        let g = rank_and_cluster(&n, &pairs);
        assert_eq!(g.people[0].name, "Ali");
        assert_eq!(g.people[0].place, 1);
        assert!((g.people[0].rank - 1.0).abs() < 1e-12);
        let zed = g.people.iter().find(|p| p.name == "Zed").unwrap();
        assert_eq!(
            (zed.place, zed.links, zed.cluster, zed.rank),
            (8, 0, None, 0.0)
        );
        assert_eq!(g.islands, 2);
        assert_eq!(g.links, 10);
        assert_eq!(g.clusters.len(), 2);
        assert_eq!(g.clusters[0].members.len(), 4);
        assert_eq!(g.clusters[0].name, "Ali, Sara and 2 more");
        let c = |who: &str| g.people.iter().find(|p| p.name == who).unwrap().cluster;
        assert_eq!(c("Ali"), c("Hina"));
        assert_eq!(c("Omar"), c("Tariq"));
        assert_ne!(c("Ali"), c("Omar"));
        // The same input gives the same answer.
        assert_eq!(rank_and_cluster(&n, &pairs), g);
    }

    #[test]
    fn empty_and_unlinked() {
        assert_eq!(rank_and_cluster(&[], &[]), People::default());
        let g = rank_and_cluster(&names(&["B", "A"]), &[(0, 0, 3), (0, 1, 0)]);
        assert_eq!(g.clusters.len(), 0);
        assert!(g.people.iter().all(|p| p.place == 1 && p.cluster.is_none()));
        assert_eq!(g.islands, 2);
    }

    #[test]
    fn names_clusters() {
        assert_eq!(cluster_name(&["A"]), "A");
        assert_eq!(cluster_name(&["A", "B"]), "A and B");
        assert_eq!(cluster_name(&["A", "B", "C"]), "A, B and 1 more");
    }
}
