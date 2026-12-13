//! pytts/graph_groups.py: groups in the graph (communities) found with Leiden over who talks with
//! whom, who mentions what, relations and the recordings each is in, level by level (a group larger
//! than max_size is split again, up to max_levels deep); named after their most connected members.
//! What a group is about is written by AI (graph_ai.rs).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use indexmap::IndexMap;
use pycompat::random::Random;
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

use crate::db::{self, at, i, set};
use crate::graph::{self as G, ViewOpts, pstr, qs};
use crate::py::{dict, int, s, str_or_empty};

type Adj = Vec<IndexMap<usize, f64>>;

fn adjacency(n: usize, weights: &IndexMap<(usize, usize), f64>) -> Adj {
    let mut adj: Adj = vec![IndexMap::new(); n];
    for (&(a, b), &w) in weights {
        if w <= 0.0 {
            continue;
        }
        if a == b {
            *adj[a].entry(a).or_insert(0.0) += w;
            continue;
        }
        *adj[a].entry(b).or_insert(0.0) += w;
        *adj[b].entry(a).or_insert(0.0) += w;
    }
    adj
}

fn strength(adj: &Adj) -> Vec<f64> {
    adj.iter()
        .enumerate()
        .map(|(n, a)| {
            let mut sum = 0.0;
            for (&j, &w) in a {
                sum += w * if j == n { 2.0 } else { 1.0 };
            }
            sum
        })
        .collect()
}

fn total(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut sum = 0.0;
    for x in xs {
        sum += x;
    }
    sum
}

/// Leiden's fast local moving; whether anything moved.
fn move_fast(
    adj: &Adj,
    comm: &mut [usize],
    k: &[f64],
    m2: f64,
    gamma: f64,
    rng: &mut Random,
) -> bool {
    let n = adj.len();
    let mut tot = vec![0.0f64; n];
    let mut size = vec![0i64; n];
    for x in 0..n {
        tot[comm[x]] += k[x];
        size[comm[x]] += 1;
    }
    let mut free: Vec<usize> = (0..n).filter(|c| size[*c] == 0).collect();
    let mut queue: Vec<usize> = (0..n).collect();
    rng.shuffle(&mut queue);
    let mut queued: HashSet<usize> = queue.iter().copied().collect();
    let mut moved = false;
    let mut head = 0;
    while head < queue.len() {
        let x = queue[head];
        head += 1;
        queued.remove(&x);
        let ci = comm[x];
        let mut wto: IndexMap<usize, f64> = IndexMap::new();
        for (&j, &w) in &adj[x] {
            if j != x {
                *wto.entry(comm[j]).or_insert(0.0) += w;
            }
        }
        tot[ci] -= k[x];
        size[ci] -= 1;
        let mut best = ci;
        let mut gain = wto.get(&ci).copied().unwrap_or(0.0) - gamma * tot[ci] * k[x] / m2;
        let mut cs: Vec<usize> = wto.keys().copied().collect();
        cs.sort_unstable();
        for c in cs {
            let g = wto[&c] - gamma * tot[c] * k[x] / m2;
            if g > gain + 1e-12 {
                best = c;
                gain = g;
            }
        }
        if gain < -1e-12 {
            // alone is better than any neighbouring community
            if size[ci] == 0 {
                best = ci;
            } else if let Some(f) = free.pop() {
                best = f;
            }
        }
        tot[best] += k[x];
        size[best] += 1;
        if size[ci] == 0 && ci != best {
            free.push(ci);
        }
        if best != ci {
            comm[x] = best;
            moved = true;
            for &j in adj[x].keys() {
                if j != x && comm[j] != best && !queued.contains(&j) {
                    queue.push(j);
                    queued.insert(j);
                }
            }
        }
    }
    moved
}

type Save<'a> = dyn Fn(&mut Vec<Made>, i64, Option<i64>, &[String]) -> Result<i64> + 'a;
type Split<'a> = dyn Fn(&[String], i64) -> Vec<Vec<String>> + 'a;

/// Leiden's refinement: inside each community, well-connected sub-communities.
fn refine(
    adj: &Adj,
    comm: &[usize],
    k: &[f64],
    m2: f64,
    gamma: f64,
    rng: &mut Random,
    theta: f64,
) -> Vec<usize> {
    let n = adj.len();
    let mut rf: Vec<usize> = (0..n).collect();
    let mut members: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for (x, c) in comm.iter().enumerate().take(n) {
        members.entry(*c).or_default().push(x);
    }
    let mut tot = vec![0.0f64; n];
    let mut out_w = vec![0.0f64; n];
    for ms in members.values() {
        if ms.len() == 1 {
            continue;
        }
        let inside: HashSet<usize> = ms.iter().copied().collect();
        let kc = total(ms.iter().map(|x| k[*x]));
        for &x in ms {
            tot[x] = k[x];
            out_w[x] = total(
                adj[x]
                    .iter()
                    .filter(|(j, _)| inside.contains(j) && **j != x)
                    .map(|(_, w)| *w),
            );
        }
        let mut alone: HashSet<usize> = ms.iter().copied().collect();
        let mut order = ms.clone();
        rng.shuffle(&mut order);
        for v in order {
            if !alone.contains(&v) {
                continue;
            }
            if out_w[v] < gamma * k[v] * (kc - k[v]) / m2 {
                continue; // not well connected to its community: stays alone
            }
            let mut wto: IndexMap<usize, f64> = IndexMap::new();
            for (&j, &w) in &adj[v] {
                if inside.contains(&j) && j != v {
                    *wto.entry(rf[j]).or_insert(0.0) += w;
                }
            }
            let mut cands: Vec<(usize, f64)> = Vec::new();
            for (&t, &w) in &wto {
                if t == v || out_w[t] < gamma * tot[t] * (kc - tot[t]) / m2 {
                    continue; // that sub-community isn't well connected
                }
                let gain = w - gamma * k[v] * tot[t] / m2;
                if gain >= 0.0 {
                    cands.push((t, gain));
                }
            }
            let Some(top) = cands
                .iter()
                .map(|c| c.1)
                .reduce(|a, b| if b > a { b } else { a })
            else {
                continue;
            };
            let weights: Vec<f64> = cands
                .iter()
                .map(|(_, g)| {
                    let x = (g - top) / theta;
                    (if x > -50.0 { x } else { -50.0 }).exp()
                })
                .collect();
            let mut r = rng.random() * total(weights.iter().copied());
            let mut pick = cands[cands.len() - 1].0;
            for ((t, _), w) in cands.iter().zip(&weights) {
                r -= w;
                if r <= 0.0 {
                    pick = *t;
                    break;
                }
            }
            rf[v] = pick;
            alone.remove(&v);
            alone.remove(&pick);
            out_w[pick] += out_w[v] - 2.0 * wto[&pick];
            tot[pick] += k[v];
            tot[v] = 0.0;
            out_w[v] = 0.0;
        }
    }
    rf
}

fn renumber(xs: &[usize]) -> IndexMap<usize, usize> {
    let mut m = IndexMap::new();
    for &x in xs {
        let next = m.len();
        m.entry(x).or_insert(next);
    }
    m
}

/// `leiden(n, weights, resolution, seed)`: a community number for each node 0..n-1, numbered from
/// 0 by size; deterministic for a seed.
pub fn leiden(
    n: usize,
    weights: &IndexMap<(usize, usize), f64>,
    resolution: f64,
    seed: u64,
    max_rounds: usize,
) -> Vec<usize> {
    if n == 0 {
        return Vec::new();
    }
    let mut rng = Random::new(seed);
    let mut adj = adjacency(n, weights);
    let mut member: Vec<usize> = (0..n).collect();
    let mut comm: Vec<usize> = (0..n).collect();
    for rnd in 0..max_rounds {
        let k = strength(&adj);
        let m2 = total(k.iter().copied());
        if m2 <= 0.0 {
            break;
        }
        let moved = move_fast(&adj, &mut comm, &k, m2, resolution, &mut rng);
        if !moved && rnd > 0 {
            break;
        }
        let mut rf = refine(&adj, &comm, &k, m2, resolution, &mut rng, 0.01);
        let mut renum = renumber(&rf);
        if renum.len() == adj.len() {
            // refinement merged nothing: aggregate on the communities themselves
            rf = comm.clone();
            renum = renumber(&rf);
            if renum.len() == adj.len() {
                break;
            }
        }
        let mut new: Adj = vec![IndexMap::new(); renum.len()];
        let mut start = vec![0usize; renum.len()];
        for (x, a) in adj.iter().enumerate() {
            let ri = renum[&rf[x]];
            start[ri] = comm[x];
            for (&j, &w) in a {
                let rj = renum[&rf[j]];
                // an edge inside an aggregate node is seen from both ends: half each
                let add = if j == x {
                    w
                } else if ri == rj {
                    w / 2.0
                } else {
                    w
                };
                *new[ri].entry(rj).or_insert(0.0) += add;
            }
        }
        member = member.iter().map(|m| renum[&rf[*m]]).collect();
        let cmap = renumber(&start);
        comm = start.iter().map(|c| cmap[c]).collect();
        adj = new;
    }
    let fin: Vec<usize> = member.iter().map(|m| comm[*m]).collect();
    let mut sizes: IndexMap<usize, usize> = IndexMap::new();
    for &c in &fin {
        *sizes.entry(c).or_insert(0) += 1;
    }
    let mut ranked: Vec<usize> = sizes.keys().copied().collect();
    ranked.sort_by(|a, b| sizes[b].cmp(&sizes[a]).then(a.cmp(b)));
    let order: HashMap<usize, usize> = ranked
        .into_iter()
        .enumerate()
        .map(|(x, c)| (c, x))
        .collect();
    fin.iter().map(|c| order[c]).collect()
}

/// `modularity(n, weights, comm, resolution)`.
pub fn modularity(
    n: usize,
    weights: &IndexMap<(usize, usize), f64>,
    comm: &[usize],
    resolution: f64,
) -> f64 {
    let adj = adjacency(n, weights);
    let k = strength(&adj);
    let m2 = total(k.iter().copied());
    if m2 <= 0.0 {
        return 0.0;
    }
    let mut inner: HashMap<usize, f64> = HashMap::new();
    let mut tot: IndexMap<usize, f64> = IndexMap::new();
    for (x, a) in adj.iter().enumerate() {
        *tot.entry(comm[x]).or_insert(0.0) += k[x];
        for (&j, &w) in a {
            if comm[j] == comm[x] {
                *inner.entry(comm[x]).or_insert(0.0) += if j == x { w * 2.0 } else { w };
            }
        }
    }
    total(
        tot.iter().map(|(c, t)| {
            inner.get(c).copied().unwrap_or(0.0) / m2 - resolution * (t / m2).powf(2.0)
        }),
    )
}

/// A node as the groups see it: its kind, name and weight.
struct GNode {
    kind: String,
    name: Py,
    weight: f64,
}

fn title(
    members: &[String],
    nodes: &HashMap<String, GNode>,
    inner: &HashMap<String, f64>,
) -> String {
    let kind = |m: &String| nodes.get(m).map_or("", |n| n.kind.as_str());
    let people: Vec<&String> = members
        .iter()
        .filter(|m| matches!(kind(m), "voice" | "entity"))
        .collect();
    let mut ranked: Vec<&String> = if people.is_empty() {
        members.iter().collect()
    } else {
        people
    };
    ranked.sort_by(|a, b| {
        let ia = -inner.get(*a).copied().unwrap_or(0.0);
        let ib = -inner.get(*b).copied().unwrap_or(0.0);
        let wa = -nodes.get(*a).map_or(0.0, |n| n.weight);
        let wb = -nodes.get(*b).map_or(0.0, |n| n.weight);
        ia.total_cmp(&ib).then(wa.total_cmp(&wb)).then(a.cmp(b))
    });
    let names: Vec<String> = ranked
        .iter()
        .take(3)
        .filter_map(|x| nodes.get(*x))
        .filter(|n| n.name.truthy())
        .map(|n| pstr(&n.name))
        .collect();
    if names.is_empty() {
        "Unnamed".into()
    } else {
        names.join(" · ")
    }
}

fn quantile(xs: &[i64], p: f64) -> i64 {
    if xs.is_empty() {
        return 0;
    }
    let mut v = xs.to_vec();
    v.sort_unstable();
    v[(v.len() - 1).min((p * v.len() as f64) as usize)]
}

/// The options of a build (the original's DEFAULTS with what was sent).
#[derive(Debug, Clone)]
pub struct Options {
    pub max_size: i64,
    pub min_size: i64,
    pub max_levels: i64,
    pub seed: i64,
    pub recordings: bool,
    pub resolution: f64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            max_size: 40,
            min_size: 3,
            max_levels: 4,
            seed: 42,
            recordings: true,
            resolution: 1.0,
        }
    }
}

impl Options {
    fn to_py(&self) -> Py {
        dict([
            ("max_size", int(self.max_size)),
            ("min_size", int(self.min_size)),
            ("max_levels", int(self.max_levels)),
            ("seed", int(self.seed)),
            ("recordings", Py::Bool(self.recordings)),
            ("resolution", Py::Float(self.resolution)),
        ])
    }
}

struct Made {
    level: i64,
    size: i64,
    recs: i64,
    span: i64,
}

/// `build(store, **options)`: the groups found again over the whole graph (level 0), large ones
/// split (levels 1 and on); summaries already written stay with a group whose members didn't change.
pub fn build(st: &Arc<Store>, o: &Options) -> Result<Py> {
    let g = G::view(
        st,
        &ViewOpts {
            min_links: Some(1),
            limit: 1_000_000_000,
            recordings: Some(false),
            ..ViewOpts::default()
        },
    )?;
    let mut nodes: HashMap<String, GNode> = g
        .nodes
        .iter()
        .map(|n| {
            (
                n.id.clone(),
                GNode {
                    kind: n.kind.to_string(),
                    name: n.name.clone(),
                    weight: n.weight_f(),
                },
            )
        })
        .collect();
    let mut by_id: IndexMap<(String, String), f64> = IndexMap::new();
    let add = |by_id: &mut IndexMap<(String, String), f64>, a: &str, b: &str, w: f64| {
        if a == b || w <= 0.0 {
            return;
        }
        let k = if a < b {
            (a.to_string(), b.to_string())
        } else {
            (b.to_string(), a.to_string())
        };
        *by_id.entry(k).or_insert(0.0) += w;
    };
    for e in &g.edges {
        add(&mut by_id, &e.source, &e.target, e.weight);
    }
    let mut dated: HashMap<i64, Py> = HashMap::new();
    let node_of = |r: &Dict, ent: &str| -> String {
        if at(r, "voice_id").truthy() {
            format!("v{}", pstr(at(r, "voice_id")))
        } else if ent == "s" {
            format!("s{}:{}", pstr(at(r, "media_id")), pstr(at(r, "label")))
        } else {
            format!("e{}", pstr(at(r, "entity_id")))
        }
    };
    if o.recordings {
        // each recording is a member too, linked to who speaks in it and what's said in it
        for r in db::all(
            st,
            "SELECT media_id, voice_id, label, COUNT(*) AS n FROM speakers GROUP BY 1, 2, 3",
            &[],
        )? {
            let nid = node_of(&r, "s");
            if nodes.contains_key(&nid) {
                add(
                    &mut by_id,
                    &nid,
                    &format!("m{}", pstr(at(&r, "media_id"))),
                    1.0,
                );
            }
        }
        for r in db::all(
            st,
            "SELECT ev.entity_id, ev.media_id, e.voice_id, COUNT(*) AS n FROM kg_evidence ev JOIN \
             kg_entities e ON e.id = ev.entity_id WHERE e.hidden = 0 GROUP BY 1, 2",
            &[],
        )? {
            let nid = node_of(&r, "e");
            if nodes.contains_key(&nid) {
                let n = i(at(&r, "n")).unwrap_or(0).min(3) as f64;
                add(
                    &mut by_id,
                    &nid,
                    &format!("m{}", pstr(at(&r, "media_id"))),
                    n,
                );
            }
        }
        let mids: Vec<i64> = by_id
            .keys()
            .flat_map(|(a, b)| [a, b])
            .filter(|x| x.starts_with('m'))
            .filter_map(|x| x[1..].parse().ok())
            .collect::<BTreeSet<i64>>()
            .into_iter()
            .collect();
        for part in mids.chunks(900) {
            for r in db::all(
                st,
                &format!(
                    "SELECT id, COALESCE(title, name) AS title, dated FROM media WHERE id IN ({})",
                    qs(part.len())
                ),
                &db::ints(part),
            )? {
                let id = i(at(&r, "id")).unwrap_or(0);
                nodes.insert(
                    format!("m{id}"),
                    GNode {
                        kind: "recording".into(),
                        name: s(G::stem(&str_or_empty(at(&r, "title")))),
                        weight: 0.0,
                    },
                );
                dated.insert(id, at(&r, "dated").clone());
            }
        }
    }
    let present: BTreeSet<&String> = by_id.keys().flat_map(|(a, b)| [a, b]).collect();
    let ids: Vec<String> = present.into_iter().cloned().collect();
    let at_: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(k, n)| (n.as_str(), k))
        .collect();
    let weights: IndexMap<(usize, usize), f64> = by_id
        .iter()
        .map(|((a, b), w)| ((at_[a.as_str()], at_[b.as_str()]), *w))
        .collect();
    let mut adj_id: HashMap<String, IndexMap<String, f64>> = HashMap::new();
    for ((a, b), w) in &by_id {
        adj_id.entry(a.clone()).or_default().insert(b.clone(), *w);
        adj_id.entry(b.clone()).or_default().insert(a.clone(), *w);
    }
    let mut rec_of: HashMap<String, HashSet<i64>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT DISTINCT ev.entity_id, e.voice_id, ev.media_id FROM kg_evidence ev JOIN kg_entities e \
         ON e.id = ev.entity_id",
        &[],
    )? {
        rec_of
            .entry(node_of(&r, "e"))
            .or_default()
            .extend(i(at(&r, "media_id")));
    }
    for r in db::all(
        st,
        "SELECT DISTINCT voice_id, media_id FROM speakers WHERE voice_id IS NOT NULL",
        &[],
    )? {
        rec_of
            .entry(format!("v{}", pstr(at(&r, "voice_id"))))
            .or_default()
            .extend(i(at(&r, "media_id")));
    }
    let missing: Vec<i64> = rec_of
        .values()
        .flatten()
        .copied()
        .filter(|m| !dated.contains_key(m))
        .collect::<BTreeSet<i64>>()
        .into_iter()
        .collect();
    for part in missing.chunks(900) {
        for r in db::all(
            st,
            &format!(
                "SELECT id, dated FROM media WHERE id IN ({})",
                qs(part.len())
            ),
            &db::ints(part),
        )? {
            dated.insert(i(at(&r, "id")).unwrap_or(0), at(&r, "dated").clone());
        }
    }
    let split = |members: &[String], seed: i64| -> Vec<Vec<String>> {
        let local: HashMap<&str, usize> = members
            .iter()
            .enumerate()
            .map(|(k, m)| (m.as_str(), k))
            .collect();
        let mut sub_w: IndexMap<(usize, usize), f64> = IndexMap::new();
        for nid in members {
            for (other, w) in adj_id.get(nid).into_iter().flatten() {
                if let Some(&lo) = local.get(other.as_str())
                    && nid < other
                {
                    sub_w.insert((local[nid.as_str()], lo), *w);
                }
            }
        }
        let comm = leiden(members.len(), &sub_w, o.resolution, seed.unsigned_abs(), 30);
        let mut parts: IndexMap<usize, Vec<String>> = IndexMap::new();
        for (k, c) in comm.iter().enumerate() {
            parts.entry(*c).or_default().push(members[k].clone());
        }
        parts.into_values().collect()
    };
    let old: HashMap<String, Dict> = db::all(
        st,
        "SELECT digest, summary, summarized FROM kg_groups WHERE summary IS NOT NULL",
        &[],
    )?
    .into_iter()
    .map(|r| (pstr(at(&r, "digest")), r))
    .collect();
    db::exec(st, "DELETE FROM kg_group_members", &[])?;
    db::exec(st, "DELETE FROM kg_groups", &[])?;
    let t = G::now();
    let mut made: Vec<Made> = Vec::new();
    let save = |made: &mut Vec<Made>,
                level: i64,
                parent: Option<i64>,
                members: &[String]|
     -> Result<i64> {
        let mut sorted: Vec<&String> = members.iter().collect();
        sorted.sort();
        let joined: Vec<&str> = sorted.iter().map(|x| x.as_str()).collect();
        let digest: String = hex(&Sha1::digest(joined.join("\n").as_bytes()))[..20].to_string();
        let keep = old.get(&digest);
        let inside: HashSet<&str> = members.iter().map(String::as_str).collect();
        let inner: HashMap<String, f64> = members
            .iter()
            .map(|m| {
                let w = total(
                    adj_id
                        .get(m)
                        .into_iter()
                        .flatten()
                        .filter(|(o2, _)| inside.contains(o2.as_str()))
                        .map(|(_, w)| *w),
                );
                (m.clone(), w)
            })
            .collect();
        let recs: Vec<i64> = members
            .iter()
            .filter(|m| m.starts_with('m'))
            .filter_map(|m| m[1..].parse().ok())
            .collect();
        let span: HashSet<i64> = if recs.is_empty() {
            members
                .iter()
                .filter_map(|m| rec_of.get(m))
                .flatten()
                .copied()
                .collect()
        } else {
            recs.iter().copied().collect()
        };
        let mut ds: Vec<Py> = span
            .iter()
            .filter_map(|r| dated.get(r))
            .filter(|d| d.truthy())
            .cloned()
            .collect();
        ds.sort_by(|a, b| {
            crate::py::number(a)
                .unwrap_or(0.0)
                .total_cmp(&crate::py::number(b).unwrap_or(0.0))
        });
        let ents = members.iter().filter(|m| !m.starts_with('m')).count() as i64;
        let kg = |k: &str| keep.map_or(Py::None, |r| at(r, k).clone());
        let cur = db::exec(
            st,
            "INSERT INTO kg_groups(level, parent, title, size, digest, summary, summarized, built, recs, entities, \
             period_from, period_to) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                int(level),
                parent.map_or(Py::None, int),
                s(title(members, &nodes, &inner)),
                int(members.len() as i64),
                s(digest),
                kg("summary"),
                kg("summarized"),
                Py::Float(t),
                int(recs.len() as i64),
                int(ents),
                ds.first().cloned().unwrap_or(Py::None),
                ds.last().cloned().unwrap_or(Py::None),
            ],
        )?;
        let gid = cur.lastrowid;
        let rows: Vec<Vec<Py>> = members
            .iter()
            .map(|m| vec![int(gid), s(m.clone())])
            .collect();
        db::many(
            st,
            "INSERT INTO kg_group_members(group_id, node) VALUES (?, ?)",
            &rows,
        )?;
        made.push(Made {
            level,
            size: members.len() as i64,
            recs: recs.len() as i64,
            span: span.len() as i64,
        });
        Ok(gid)
    };
    fn recurse(
        groups: Vec<Vec<String>>,
        level: i64,
        parent: Option<i64>,
        o: &Options,
        made: &mut Vec<Made>,
        save: &Save<'_>,
        split: &Split<'_>,
    ) -> Result<()> {
        let mut groups = groups;
        groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
        for members in groups {
            if (members.len() as i64) < o.min_size {
                continue;
            }
            let gid = save(made, level, parent, &members)?;
            if members.len() as i64 > o.max_size && level + 1 < o.max_levels {
                let subs = split(&members, o.seed + level + 1);
                if subs.len() > 1 {
                    recurse(subs, level + 1, Some(gid), o, made, save, split)?;
                }
            }
        }
        Ok(())
    }
    let top = leiden(ids.len(), &weights, o.resolution, o.seed.unsigned_abs(), 30);
    let q = if ids.is_empty() {
        0.0
    } else {
        modularity(ids.len(), &weights, &top, o.resolution)
    };
    let mut first: IndexMap<usize, Vec<String>> = IndexMap::new();
    for (k, c) in top.iter().enumerate() {
        first.entry(*c).or_default().push(ids[k].clone());
    }
    recurse(
        first.into_values().collect(),
        0,
        None,
        o,
        &mut made,
        &save,
        &split,
    )?;
    let mut levels = Dict::new();
    let lvs: BTreeSet<i64> = made.iter().map(|m| m.level).collect();
    for lv in lvs {
        let at_lv: Vec<&Made> = made.iter().filter(|m| m.level == lv).collect();
        let sizes: Vec<i64> = at_lv.iter().map(|m| m.size).collect();
        set(
            &mut levels,
            &lv.to_string(),
            dict([
                ("count", int(at_lv.len() as i64)),
                (
                    "sizes",
                    dict([
                        ("min", int(sizes.iter().copied().min().unwrap_or(0))),
                        ("median", int(quantile(&sizes, 0.5))),
                        ("p90", int(quantile(&sizes, 0.9))),
                        ("max", int(sizes.iter().copied().max().unwrap_or(0))),
                    ]),
                ),
                (
                    "multi_source",
                    int(at_lv.iter().filter(|m| m.span >= 2).count() as i64),
                ),
                (
                    "with_recordings",
                    int(at_lv.iter().filter(|m| m.recs != 0).count() as i64),
                ),
            ]),
        );
    }
    let grouped: HashSet<String> = db::all(
        st,
        "SELECT m.node FROM kg_group_members m JOIN kg_groups g ON \
         g.id = m.group_id WHERE g.level = 0",
        &[],
    )?
    .iter()
    .map(|r| pstr(at(r, "node")))
    .collect();
    let loose = ids.iter().filter(|x| !grouped.contains(*x)).count() as i64;
    let q4 = pycompat::round_float(q, 4);
    let stats = dict([
        ("built", Py::Float(t)),
        ("nodes", int(ids.len() as i64)),
        ("links", int(weights.len() as i64)),
        ("modularity", Py::Float(q4)),
        ("groups", int(made.len() as i64)),
        ("levels", Py::Dict(levels.clone())),
        ("loose_ends", int(loose)),
        ("options", o.to_py()),
    ]);
    db::exec(
        st,
        "INSERT INTO kg_meta(key, value) VALUES ('groups_stats', ?) ON CONFLICT(key) DO UPDATE SET \
         value = excluded.value",
        &[s(db::dumps(&stats))],
    )?;
    db::commit(st)?;
    Ok(dict([
        ("groups", int(made.len() as i64)),
        ("nodes", int(ids.len() as i64)),
        ("modularity", Py::Float(q4)),
        ("levels", Py::Dict(levels)),
    ]))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `stats(store)`: what the last build found.
pub fn stats(st: &Store) -> Result<Py> {
    let row = db::one(
        st,
        "SELECT value FROM kg_meta WHERE key = 'groups_stats'",
        &[],
    )?;
    match row {
        Some(r) => db::loads_or(at(&r, "value"), Py::None),
        None => Ok(Py::None),
    }
}

/// `membership(store, level)`: node -> its group at this level (or the deepest above it).
pub fn membership(st: &Store, level: i64) -> Result<Py> {
    let mut out = Dict::new();
    for r in db::all(
        st,
        "SELECT m.node, g.id, g.level FROM kg_group_members m JOIN kg_groups g ON g.id = m.group_id \
         WHERE g.level <= ? ORDER BY g.level",
        &[int(level)],
    )? {
        out.insert(at(&r, "node").clone(), at(&r, "id").clone());
    }
    Ok(Py::Dict(out))
}

const COLS: &str = "id, level, parent, title, size, recs, entities, period_from, period_to, summary IS NOT NULL AS summarized, \
                    (SELECT COUNT(*) FROM kg_groups c WHERE c.parent = kg_groups.id) AS children";

/// `listing(store, level, parent)`.
pub fn listing(st: &Store, level: i64, parent: Option<i64>) -> Result<Py> {
    let rows = match parent {
        Some(p) => db::all(
            st,
            &format!("SELECT {COLS} FROM kg_groups WHERE parent = ? ORDER BY size DESC"),
            &[int(p)],
        )?,
        None => db::all(
            st,
            &format!("SELECT {COLS} FROM kg_groups WHERE level = ? ORDER BY size DESC"),
            &[int(level)],
        )?,
    };
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

/// `members(store, gid)`: a group, who and what is in it, and the groups it was split into.
pub fn members(st: &Store, gid: i64) -> Result<Dict> {
    let Some(g) = db::one(st, "SELECT * FROM kg_groups WHERE id = ?", &[int(gid)])? else {
        return Err(db::lookup_error("no such group"));
    };
    let ms: Vec<String> = db::all(
        st,
        "SELECT node FROM kg_group_members WHERE group_id = ?",
        &[int(gid)],
    )?
    .iter()
    .map(|r| pstr(at(r, "node")))
    .collect();
    let mut names: Vec<Py> = Vec::new();
    let num_of = |p: char| -> Result<Vec<i64>> {
        ms.iter()
            .filter(|m| m.starts_with(p))
            .map(|m| G::int_str(&m[1..]))
            .collect()
    };
    let vids = num_of('v')?;
    let eids = num_of('e')?;
    if !vids.is_empty() {
        for r in db::all(
            st,
            "SELECT id, name FROM voices WHERE id IN (SELECT value FROM json_each(?))",
            &[s(db::ids_json(&vids))],
        )? {
            names.push(dict([
                ("id", s(format!("v{}", pstr(at(&r, "id"))))),
                ("name", at(&r, "name").clone()),
                ("type", s("Person")),
                ("kind", s("voice")),
            ]));
        }
    }
    if !eids.is_empty() {
        for r in db::all(
            st,
            "SELECT id, name, type FROM kg_entities WHERE id IN (SELECT value FROM json_each(?))",
            &[s(db::ids_json(&eids))],
        )? {
            names.push(dict([
                ("id", s(format!("e{}", pstr(at(&r, "id"))))),
                ("name", at(&r, "name").clone()),
                ("type", at(&r, "type").clone()),
                ("kind", s("entity")),
            ]));
        }
    }
    for m in ms.iter().filter(|m| m.starts_with('s')) {
        names.push(dict([
            ("id", s(m.clone())),
            ("name", s(m.clone())),
            ("type", s("Person")),
            ("kind", s("speaker")),
        ]));
    }
    let subs = listing(st, 0, Some(gid))?;
    let mut out = Dict::new();
    set(&mut out, "group", Py::Dict(g));
    set(&mut out, "members", Py::List(names));
    set(&mut out, "groups", subs);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_cliques_are_two_groups() {
        let mut w: IndexMap<(usize, usize), f64> = IndexMap::new();
        for (a, b) in [(0, 1), (0, 2), (1, 2), (3, 4), (3, 5), (4, 5)] {
            w.insert((a, b), 1.0);
        }
        w.insert((2, 3), 0.1);
        let c = leiden(6, &w, 1.0, 42, 30);
        assert_eq!(c[0], c[1]);
        assert_eq!(c[1], c[2]);
        assert_eq!(c[3], c[4]);
        assert_ne!(c[0], c[3]);
        assert!(modularity(6, &w, &c, 1.0) > 0.3);
    }

    /// Leiden, modularity, PageRank and betweenness against the original's own results on random
    /// graphs (LEIDEN_CASES: a file rust/tools wrote with the Python); bit for bit.
    #[test]
    #[ignore = "needs LEIDEN_CASES"]
    fn same_as_the_original() {
        let Ok(path) = std::env::var("LEIDEN_CASES") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Ok(Py::List(cases)) = pycompat::json_loads(&text) else {
            panic!("cases")
        };
        for c in cases {
            let g = |k: &str| crate::py::get_or_none(&c, k).clone();
            let n = i(&g("n")).unwrap_or(0) as usize;
            let mut w: IndexMap<(usize, usize), f64> = IndexMap::new();
            let Py::List(ws) = g("w") else { panic!("w") };
            for x in ws {
                let Py::List(v) = x else { panic!("edge") };
                w.insert(
                    (
                        i(&v[0]).unwrap_or(0) as usize,
                        i(&v[1]).unwrap_or(0) as usize,
                    ),
                    crate::py::number(&v[2]).unwrap_or(0.0),
                );
            }
            let seed = i(&g("seed")).unwrap_or(0) as u64;
            let comm = leiden(n, &w, 1.0, seed, 30);
            let want: Vec<usize> = match g("comm") {
                Py::List(v) => v.iter().map(|x| i(x).unwrap_or(0) as usize).collect(),
                _ => vec![],
            };
            assert_eq!(comm, want, "leiden n={n} seed={seed}");
            let q = modularity(n, &w, &comm, 1.0);
            assert_eq!(
                q.to_bits(),
                crate::py::number(&g("q")).unwrap_or(0.0).to_bits(),
                "modularity n={n}"
            );
            let ids: Vec<String> = (0..n).map(|k| format!("n{k}")).collect();
            let edges: Vec<crate::graph::Edge> = w
                .iter()
                .map(|((a, b), x)| crate::graph::Edge {
                    source: format!("n{a}"),
                    target: format!("n{b}"),
                    kind: "talk",
                    label: String::new(),
                    weight: *x,
                    relation_id: None,
                    origin: None,
                    extra: Vec::new(),
                    both: false,
                })
                .collect();
            let pr = crate::graph_ops::pagerank(&ids, &edges, 0.85, 60);
            let bt = crate::graph_ops::betweenness(&ids, &edges, 200);
            let (Py::List(wpr), Py::List(wbt)) = (g("pr"), g("bt")) else {
                panic!("pr")
            };
            for k in 0..n {
                assert_eq!(
                    pr[k].1.to_bits(),
                    crate::py::number(&wpr[k]).unwrap_or(0.0).to_bits(),
                    "pagerank n={n} k={k}"
                );
                assert_eq!(
                    bt[k].1.to_bits(),
                    crate::py::number(&wbt[k]).unwrap_or(0.0).to_bits(),
                    "betweenness n={n} k={k}"
                );
            }
        }
    }
}
