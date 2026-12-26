//! The people graph: who is heard in the same recordings, each person's rank in it (PageRank) and
//! the cluster they belong to (Leiden). `GET /api/graph/people`.
//!
//! People are the named people (`voices` rows, the one person record). Two people are linked once for every occasion
//! they share: a recording both are heard in, a picture or video both are seen or tagged in, an email both are on, a
//! document about both (a recording's faces and voices are one occasion).
//! The graph is a petgraph `UnGraph`; islands (people who never share a recording, even through
//! others) come from petgraph. The rank is the map's own weighted PageRank (graph_ops::pagerank,
//! checked bit for bit against the Python app): petgraph's `page_rank` ignores how often two people
//! meet and takes n² steps a round. Clusters are the map's Leiden (graph_groups::leiden), the same
//! seed every time, so a person keeps their cluster until what they share changes.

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

/// How `from` knows `to`: the chain of people between them with the fewest steps, and among those the one whose links
/// are shared most often (each step goes to the neighbour, one step nearer, they share most with; ties by name).
/// Each item is a person's index and how many occasions they share with the next one (0 for the last). Empty when
/// nothing links them, or either is unknown.
pub fn path_between(names: &[String], pairs: &[Pair], from: usize, to: usize) -> Vec<(usize, i64)> {
    let n = names.len();
    if from >= n || to >= n {
        return Vec::new();
    }
    if from == to {
        return vec![(from, 0)];
    }
    let mut w: HashMap<(usize, usize), i64> = HashMap::new();
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b, c) in pairs {
        if a == b || a >= n || b >= n || c <= 0 {
            continue;
        }
        let e = w.entry((a.min(b), a.max(b))).or_insert(0);
        if *e == 0 {
            next[a].push(b);
            next[b].push(a);
        }
        *e += c;
    }
    // Steps from `to` to everyone (breadth first).
    let mut dist = vec![usize::MAX; n];
    dist[to] = 0;
    let mut queue = std::collections::VecDeque::from([to]);
    while let Some(k) = queue.pop_front() {
        for &j in &next[k] {
            if dist[j] == usize::MAX {
                dist[j] = dist[k] + 1;
                queue.push_back(j);
            }
        }
    }
    if dist[from] == usize::MAX {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(dist[from] + 1);
    let mut at = from;
    while at != to {
        let Some((best, c)) = next[at]
            .iter()
            .filter(|&&j| dist[j] + 1 == dist[at])
            .map(|&j| (j, w.get(&(at.min(j), at.max(j))).copied().unwrap_or(0)))
            .max_by(|x, y| x.1.cmp(&y.1).then_with(|| names[y.0].cmp(&names[x.0])))
        else {
            return Vec::new();
        };
        out.push((at, c));
        at = best;
    }
    out.push((to, 0));
    out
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

/// Where two people are together, as `(key, voice_id)` rows: a key names one occasion (a recording, a picture, an
/// email, a document), so a pair counts each occasion once however many ways it shows them together. A resource that
/// is a recording's (`resources.media_id`) shares the recording's key, so a face in a video and a voice in its sound
/// are one occasion. Only the parts whose tables this catalogue has are used.
fn together_sql(has: &dyn Fn(&str) -> bool) -> String {
    let occasion = "CASE WHEN r.media_id IS NOT NULL THEN 'm' || r.media_id ELSE 'r' || r.id END";
    let mut parts = vec![
        "SELECT 'm' || media_id AS k, voice_id AS v FROM speakers WHERE voice_id IS NOT NULL"
            .to_string(),
    ];
    if has("resources") {
        // Faces named or matched to a person (not the ones the user said aren't them: those have no voice).
        // Voices workflows found (`voice_prints`), the same way.
        for table in [
            "face_prints",
            "tagged_people",
            "resource_people",
            "voice_prints",
        ] {
            if has(table) {
                parts.push(format!(
                    "SELECT {occasion} AS k, t.voice_id AS v FROM {table} t \
                     JOIN resources r ON r.id = t.resource_id WHERE t.voice_id IS NOT NULL"
                ));
            }
        }
    }
    // An email's senders and recipients, through the addresses that are a person (not one the user unlinked).
    if has("mail_people") && has("mail_addresses") {
        parts.push(
            "SELECT 'r' || p.resource_id AS k, a.voice_id AS v FROM mail_people p \
             JOIN mail_addresses a ON a.address = p.address \
             WHERE a.voice_id IS NOT NULL AND COALESCE(a.how, '') <> 'unlinked'"
                .to_string(),
        );
    }
    format!(
        "WITH t AS ({}) \
         SELECT a.v AS a, b.v AS b, COUNT(DISTINCT a.k) AS n \
         FROM t a JOIN t b ON b.k = a.k AND b.v > a.v GROUP BY a.v, b.v",
        parts.join(" UNION ")
    )
}

/// Every named person and how many occasions each pair shares, from the catalogue: recordings both are heard in,
/// pictures and videos both are seen or tagged in, emails both are on and documents about both.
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
    let tables: Vec<String> = db::all(
        st,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
        &[],
    )?
    .iter()
    .map(|r| pstr(at(r, "name")))
    .collect();
    let has = |t: &str| tables.iter().any(|x| x == t);
    let rows = db::all(st, &together_sql(&has), &[])?;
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

/// `GET /api/graph/people[?name=]`: everyone's rank and cluster, or one person's (`&to=` for how they know someone:
/// `people_graph_to`).
pub fn people_graph(st: &Arc<Store>, name: Option<&str>) -> Result<Py> {
    people_graph_to(st, name, None)
}

/// `GET /api/graph/people?name=A&to=B`: how A knows B, as `{from, to, steps, path: [{name, together}]}` (`together`:
/// occasions shared with the next person). `path` is empty when nothing links them.
pub fn people_path(st: &Arc<Store>, from: &str, to: &str) -> Result<Py> {
    let (names, pairs) = read(st)?;
    let find = |want: &str| {
        names
            .iter()
            .position(|x| x == want)
            .ok_or_else(|| db::lookup_error(format!("{want} isn't one of your people")))
    };
    let (a, b) = (find(from)?, find(to)?);
    let path = path_between(&names, &pairs, a, b);
    Ok(dict([
        ("from", s(from.to_string())),
        ("to", s(to.to_string())),
        ("steps", int(path.len().saturating_sub(1) as i64)),
        (
            "path",
            Py::List(
                path.iter()
                    .map(|&(k, c)| dict([("name", s(names[k].clone())), ("together", int(c))]))
                    .collect(),
            ),
        ),
    ]))
}

/// `people_graph`, or with `to` the path from `name` to `to`.
pub fn people_graph_to(st: &Arc<Store>, name: Option<&str>, to: Option<&str>) -> Result<Py> {
    if let (Some(from), Some(to)) = (name, to) {
        return people_path(st, from, to);
    }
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

    fn store(name: &str) -> Arc<Store> {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| {
            format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default())
        });
        let dir =
            std::path::Path::new(&base).join(format!("people-graph-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let path = dir.join("pytts.db").to_string_lossy().into_owned();
        Arc::new(
            Store::new(&path)
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{e}")),
        )
    }

    fn run(st: &Store, sql: &str) {
        st.with(|db| db.executescript(sql))
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn pair(st: &Store, a: &str, b: &str) -> i64 {
        let (names, pairs) = read(st).unwrap_or_else(|e| panic!("{e}"));
        let k = |n: &str| names.iter().position(|x| x == n).unwrap_or(usize::MAX);
        let (a, b) = (k(a), k(b));
        pairs
            .iter()
            .find(|p| (p.0.min(p.1), p.0.max(p.1)) == (a.min(b), a.max(b)))
            .map_or(0, |p| p.2)
    }

    #[test]
    fn voices_only_on_an_old_catalogue() {
        let st = store("voices");
        run(
            &st,
            "INSERT INTO voices(id, name) VALUES (1, 'Ali'), (2, 'Sara');
             INSERT INTO media(id, path) VALUES (10, 'a.m4a'), (11, 'b.m4a');
             INSERT INTO speakers(media_id, label, voice_id) VALUES
               (10, 'S0', 1), (10, 'S1', 2), (11, 'S0', 1), (11, 'S1', 2);",
        );
        assert_eq!(pair(&st, "Ali", "Sara"), 2);
    }

    #[test]
    fn faces_tags_emails_and_documents_link_people_too() {
        let st = store("all");
        run(
            &st,
            "CREATE TABLE resources (id INTEGER PRIMARY KEY, kind TEXT, media_id INTEGER, parent_id INTEGER);
             CREATE TABLE face_prints (id INTEGER PRIMARY KEY, resource_id INTEGER, voice_id INTEGER, how TEXT);
             CREATE TABLE tagged_people (resource_id INTEGER, voice_id INTEGER, source TEXT);
             CREATE TABLE resource_people (resource_id INTEGER, voice_id INTEGER, relation TEXT);
             CREATE TABLE mail_addresses (address TEXT PRIMARY KEY, voice_id INTEGER, how TEXT);
             CREATE TABLE mail_people (resource_id INTEGER, address TEXT, role TEXT);
             INSERT INTO voices(id, name) VALUES (1, 'Ali'), (2, 'Sara'), (3, 'Omar'), (4, 'Nadia'), (5, 'Zed');
             INSERT INTO media(id, path) VALUES (10, 'v.mp4');
             -- A video: Ali heard, Sara seen in it. One occasion, however many ways.
             INSERT INTO speakers(media_id, label, voice_id) VALUES (10, 'S0', 1);
             INSERT INTO resources VALUES (20, 'video', 10, NULL);
             INSERT INTO face_prints(resource_id, voice_id, how) VALUES (20, 2, 'named'), (20, 2, 'matched');
             INSERT INTO tagged_people VALUES (20, 1, 'sidecar');
             -- A photo with Ali and Omar; a face nobody named.
             INSERT INTO resources VALUES (21, 'picture', NULL, NULL);
             INSERT INTO face_prints(resource_id, voice_id, how) VALUES (21, 1, 'named'), (21, 3, 'matched'), (21, NULL, NULL);
             -- An email from Omar to Nadia and Zed; Zed's address was unlinked by the user.
             INSERT INTO resources VALUES (22, 'email', NULL, NULL);
             INSERT INTO mail_addresses VALUES ('o@x', 3, 'named'), ('n@x', 4, 'matched'), ('z@x', 5, 'unlinked');
             INSERT INTO mail_people VALUES (22, 'o@x', 'from'), (22, 'n@x', 'to'), (22, 'z@x', 'cc');
             -- A document about Sara and Nadia.
             INSERT INTO resources VALUES (23, 'document', NULL, NULL);
             INSERT INTO resource_people VALUES (23, 2, 'about'), (23, 4, 'about');",
        );
        assert_eq!(pair(&st, "Ali", "Sara"), 1);
        assert_eq!(pair(&st, "Ali", "Omar"), 1);
        assert_eq!(pair(&st, "Omar", "Nadia"), 1);
        assert_eq!(pair(&st, "Sara", "Nadia"), 1);
        assert_eq!(pair(&st, "Omar", "Zed"), 0);
        assert_eq!(pair(&st, "Ali", "Nadia"), 0);
        let (names, pairs) = read(&st).unwrap_or_else(|e| panic!("{e}"));
        let g = rank_and_cluster(&names, &pairs);
        assert_eq!(g.links, 4);
        let zed = g.people.iter().find(|p| p.name == "Zed").map(|p| p.links);
        assert_eq!(zed, Some(0));
    }

    #[test]
    fn how_one_person_knows_another() {
        // Ali-Sara-Omar-Zed in a line; Ali-Bilal-Omar is the same length but Bilal is seen with Ali less.
        let n = names(&["Ali", "Sara", "Omar", "Zed", "Bilal", "Nadia"]);
        let pairs = vec![(0, 1, 5), (1, 2, 2), (2, 3, 1), (0, 4, 1), (4, 2, 9)];
        let names_of = |p: Vec<(usize, i64)>| {
            p.iter()
                .map(|&(k, c)| (n[k].clone(), c))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names_of(path_between(&n, &pairs, 0, 3)),
            vec![
                ("Ali".to_string(), 5),
                ("Sara".to_string(), 2),
                ("Omar".to_string(), 1),
                ("Zed".to_string(), 0)
            ]
        );
        assert_eq!(path_between(&n, &pairs, 0, 5), Vec::new());
        assert_eq!(path_between(&n, &pairs, 2, 2), vec![(2, 0)]);
        assert_eq!(path_between(&n, &pairs, 0, 99), Vec::new());
        assert_eq!(path_between(&n, &pairs, 3, 2), vec![(3, 1), (2, 0)]);
    }

    #[test]
    fn names_clusters() {
        assert_eq!(cluster_name(&["A"]), "A");
        assert_eq!(cluster_name(&["A", "B"]), "A and B");
        assert_eq!(cluster_name(&["A", "B", "C"]), "A, B and 1 more");
    }
}
