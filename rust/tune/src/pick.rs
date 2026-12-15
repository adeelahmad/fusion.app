//! Which pairs to ask the owner about next (ADR-034): the answers that teach the most for the fewest clicks.
//!
//! From a sample of passages (anchors), each scored against passages of *other* recordings and against the topics:
//!
//! - **uncertain** (40%): the pairs scored nearest the line between similar and not (the threshold the answers so far
//!   give; 0.5 before there are any), where the space is least sure;
//! - **near** (30%): each anchor's closest passages: a "no" is a hard negative, the answer the space learns most from;
//! - **topic** (20%): each anchor and its closest topic (the graph's names and DBpedia's descriptions, the ontology's
//!   topics), the item-and-topic question;
//! - **random** (10%): any passage of another recording, so the threshold stays honest.
//!
//! A pair already asked (either way round) isn't asked again, and an anchor is in at most two pairs of one batch.
//! Scores are through the adapter in use, so the questions follow what the space believes now.

use std::collections::{HashMap, HashSet};

use crate::eval;

/// A passage or a topic, with its base model's unit vector.
#[derive(Debug, Clone)]
pub struct Item {
    /// `m<recording>:<first>-<last>` for a passage; `e<id>`, `t<id>`, `g<id>` for a topic.
    pub key: String,
    pub text: String,
    pub vec: Vec<f32>,
    /// Passages of one group (a recording) aren't paired with each other.
    pub group: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Why {
    Uncertain,
    Near,
    Topic,
    Random,
    /// A free label from the graph (not asked: the graph found the thing in the passage's lines).
    Graph,
    /// One of the passages nearest to a passage the owner chose (a similarity set, ADR-117).
    Seed,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Uncertain => "uncertain",
            Why::Near => "near",
            Why::Topic => "topic",
            Why::Random => "random",
            Why::Graph => "graph",
            Why::Seed => "seed",
        }
    }
}

/// A pair picked: the anchor passage, the other side (a passage or a topic), why, and its score now.
#[derive(Debug, Clone)]
pub struct Picked {
    pub a: Item,
    pub b: Item,
    pub topic: bool,
    pub why: Why,
    pub score: f32,
}

/// The key a pair is known by: passage pairs either way round are one pair.
pub fn pair_key(a: &str, b: &str, topic: bool) -> String {
    if topic || a <= b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}

pub struct Ask<'a> {
    pub n: usize,
    /// The line between similar and not, through the adapter in use.
    pub threshold: f32,
    pub seed: u64,
    /// The adapter in use (`None`: the model as it is).
    pub weight: Option<&'a [f32]>,
    pub dim: usize,
}

struct Cand {
    a: usize,
    b: usize,
    topic: bool,
    score: f32,
}

/// Up to `ask.n` pairs to ask about next, none of `seen` (pair keys).
pub fn pick(passages: &[Item], topics: &[Item], seen: &HashSet<String>, ask: &Ask) -> Vec<Picked> {
    if ask.n == 0 || passages.len() < 2 && topics.is_empty() || passages.is_empty() {
        return Vec::new();
    }
    let mut rng = fastrand::Rng::with_seed(ask.seed);
    let adapt = |v: &[f32]| eval::apply(ask.weight, ask.dim, v);
    let pv: Vec<Vec<f32>> = passages.iter().map(|p| adapt(&p.vec)).collect();
    let tv: Vec<Vec<f32>> = topics.iter().map(|t| adapt(&t.vec)).collect();
    let mut order: Vec<usize> = (0..passages.len()).collect();
    rng.shuffle(&mut order);
    let anchors: Vec<usize> = order
        .iter()
        .copied()
        .take(passages.len().min((ask.n * 4).max(50)))
        .collect();
    // the passages each anchor is compared with: a sample, at most 1000
    let mut others: Vec<usize> = order.clone();
    rng.shuffle(&mut others);
    others.truncate(1000);

    let key = |c: &Cand| {
        let b = if c.topic {
            &topics[c.b].key
        } else {
            &passages[c.b].key
        };
        pair_key(&passages[c.a].key, b, c.topic)
    };
    let mut lists: HashMap<Why, Vec<Cand>> = HashMap::new();
    for &a in &anchors {
        let mut scored: Vec<(usize, f32)> = others
            .iter()
            .copied()
            .filter(|&b| b != a && passages[b].group != passages[a].group)
            .map(|b| (b, eval::dot(&pv[a], &pv[b])))
            .collect();
        scored.sort_by(|x, y| y.1.total_cmp(&x.1));
        for &(b, s) in scored.iter().take(3) {
            lists.entry(Why::Near).or_default().push(Cand {
                a,
                b,
                topic: false,
                score: s,
            });
        }
        if let Some(&(b, s)) = scored.iter().min_by(|x, y| {
            (x.1 - ask.threshold)
                .abs()
                .total_cmp(&(y.1 - ask.threshold).abs())
        }) {
            lists.entry(Why::Uncertain).or_default().push(Cand {
                a,
                b,
                topic: false,
                score: s,
            });
        }
        if !scored.is_empty() {
            let (b, s) = scored[rng.usize(..scored.len())];
            lists.entry(Why::Random).or_default().push(Cand {
                a,
                b,
                topic: false,
                score: s,
            });
        }
        let mut ts: Vec<(usize, f32)> = tv
            .iter()
            .enumerate()
            .take(1000)
            .map(|(t, v)| (t, eval::dot(&pv[a], v)))
            .collect();
        ts.sort_by(|x, y| y.1.total_cmp(&x.1));
        if let Some(&(t, s)) = ts.first() {
            lists.entry(Why::Topic).or_default().push(Cand {
                a,
                b: t,
                topic: true,
                score: s,
            });
        }
        if let Some(&(t, s)) = ts.iter().min_by(|x, y| {
            (x.1 - ask.threshold)
                .abs()
                .total_cmp(&(y.1 - ask.threshold).abs())
        }) {
            lists.entry(Why::Uncertain).or_default().push(Cand {
                a,
                b: t,
                topic: true,
                score: s,
            });
        }
    }
    if let Some(l) = lists.get_mut(&Why::Uncertain) {
        l.sort_by(|x, y| {
            (x.score - ask.threshold)
                .abs()
                .total_cmp(&(y.score - ask.threshold).abs())
        });
    }
    for w in [Why::Near, Why::Topic] {
        if let Some(l) = lists.get_mut(&w) {
            l.sort_by(|x, y| y.score.total_cmp(&x.score));
        }
    }

    let shares = [
        (Why::Uncertain, 0.4),
        (Why::Near, 0.3),
        (Why::Topic, 0.2),
        (Why::Random, 0.1),
    ];
    let mut taken: HashSet<String> = HashSet::new();
    let mut per_anchor: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<Picked> = Vec::new();
    let mut take = |c: &Cand, why: Why, out: &mut Vec<Picked>| -> bool {
        let k = key(c);
        if seen.contains(&k)
            || taken.contains(&k)
            || per_anchor.get(&c.a).copied().unwrap_or(0) >= 2
        {
            return false;
        }
        taken.insert(k);
        *per_anchor.entry(c.a).or_default() += 1;
        out.push(Picked {
            a: passages[c.a].clone(),
            b: if c.topic {
                topics[c.b].clone()
            } else {
                passages[c.b].clone()
            },
            topic: c.topic,
            why,
            score: c.score,
        });
        true
    };
    // each kind its share first (rounded up), then whatever is left from any kind, in the same order
    let mut cursor: HashMap<Why, usize> = HashMap::new();
    for (why, share) in shares {
        let quota = ((ask.n as f64) * share).ceil() as usize;
        let mut got = 0;
        let list = lists.get(&why).map(Vec::as_slice).unwrap_or(&[]);
        let mut i = 0;
        while got < quota && i < list.len() && out.len() < ask.n {
            if take(&list[i], why, &mut out) {
                got += 1;
            }
            i += 1;
        }
        cursor.insert(why, i);
    }
    for (why, _) in shares {
        let list = lists.get(&why).map(Vec::as_slice).unwrap_or(&[]);
        let mut i = cursor.get(&why).copied().unwrap_or(0);
        while out.len() < ask.n && i < list.len() {
            take(&list[i], why, &mut out);
            i += 1;
        }
    }
    out
}
