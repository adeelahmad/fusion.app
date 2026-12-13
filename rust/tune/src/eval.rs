//! How good the space is on answers held out of training (ADR-034), the model as it was (`None`) against the
//! adapter (`Some(W)`):
//!
//! - **pairs:** the area under the ROC curve of the pairs' scores (the chance a similar pair scores above a not
//!   similar one; ties count half) and the best accuracy any one threshold gives;
//! - **retrieval:** for each similar pair, where its second side ranks among every held-out pair's second side and
//!   the distractors (passages from the index no answer names), by score from its first side: recall at 1, 5 and
//!   10, and the mean reciprocal rank. Ties rank against it.

use serde::Serialize;

use crate::train::Example;

/// `y = W x` made unit length (`None`: `x` as it is).
pub fn apply(w: Option<&[f32]>, dim: usize, x: &[f32]) -> Vec<f32> {
    let mut y: Vec<f32> = match w {
        None => x.to_vec(),
        Some(w) => (0..dim)
            .map(|i| {
                w[i * dim..(i + 1) * dim]
                    .iter()
                    .zip(x)
                    .map(|(a, b)| a * b)
                    .sum()
            })
            .collect(),
    };
    let n = y.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    for v in &mut y {
        *v /= n;
    }
    y
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A pair's score through the adapter.
pub fn score(w: Option<&[f32]>, dim: usize, a: &[f32], b: &[f32]) -> f32 {
    dot(&apply(w, dim, a), &apply(w, dim, b))
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Pairs {
    pub pairs: usize,
    pub similar: usize,
    pub auc: f64,
    pub accuracy: f64,
    pub threshold: f64,
}

/// The pairs' AUC and best accuracy.
pub fn pairs(w: Option<&[f32]>, dim: usize, held: &[Example]) -> Pairs {
    let scored: Vec<(f32, bool)> = held
        .iter()
        .map(|e| (score(w, dim, &e.a, &e.b), e.similar))
        .collect();
    let p: Vec<f32> = scored.iter().filter(|s| s.1).map(|s| s.0).collect();
    let n: Vec<f32> = scored.iter().filter(|s| !s.1).map(|s| s.0).collect();
    let auc = if p.is_empty() || n.is_empty() {
        0.5
    } else {
        let mut wins = 0f64;
        for x in &p {
            for y in &n {
                wins += if x > y {
                    1.0
                } else if x == y {
                    0.5
                } else {
                    0.0
                };
            }
        }
        wins / (p.len() * n.len()) as f64
    };
    // the best threshold: between two neighbouring scores
    let mut sorted: Vec<f32> = scored.iter().map(|s| s.0).collect();
    sorted.sort_by(f32::total_cmp);
    let (mut best, mut at) = (0usize, 0f32);
    let mut cuts: Vec<f32> = sorted.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect();
    cuts.push(sorted.first().map_or(0.0, |x| x - 1e-3));
    cuts.push(sorted.last().map_or(1.0, |x| x + 1e-3));
    for c in cuts {
        let right = scored.iter().filter(|(s, y)| (*s > c) == *y).count();
        if right > best {
            (best, at) = (right, c);
        }
    }
    Pairs {
        pairs: held.len(),
        similar: p.len(),
        auc,
        accuracy: if held.is_empty() {
            0.0
        } else {
            best as f64 / held.len() as f64
        },
        threshold: f64::from(at),
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Retrieval {
    pub queries: usize,
    pub candidates: usize,
    pub recall_at_1: f64,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
}

/// Each similar pair's second side found from its first, among the held-out second sides and the distractors.
pub fn retrieval(
    w: Option<&[f32]>,
    dim: usize,
    held: &[Example],
    distractors: &[Vec<f32>],
) -> Retrieval {
    // the candidates: each second side once (by key), then the distractors
    let mut keys: Vec<&str> = Vec::new();
    let mut pool: Vec<Vec<f32>> = Vec::new();
    for e in held {
        if !keys.contains(&e.b_key.as_str()) {
            keys.push(&e.b_key);
            pool.push(apply(w, dim, &e.b));
        }
    }
    pool.extend(distractors.iter().map(|d| apply(w, dim, d)));
    let mut out = Retrieval {
        candidates: pool.len(),
        ..Retrieval::default()
    };
    for e in held.iter().filter(|e| e.similar) {
        let Some(me) = keys.iter().position(|k| *k == e.b_key) else {
            continue;
        };
        let q = apply(w, dim, &e.a);
        let mine = dot(&q, &pool[me]);
        // the anchor's other matches (other similar pairs of the same first side) don't count against it
        let also: Vec<usize> = held
            .iter()
            .filter(|o| o.similar && o.a_key == e.a_key && o.b_key != e.b_key)
            .filter_map(|o| keys.iter().position(|k| *k == o.b_key))
            .collect();
        let above = pool
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != me && !also.contains(i) && dot(&q, c) >= mine)
            .count();
        let rank = above + 1;
        out.queries += 1;
        out.recall_at_1 += f64::from(u8::from(rank <= 1));
        out.recall_at_5 += f64::from(u8::from(rank <= 5));
        out.recall_at_10 += f64::from(u8::from(rank <= 10));
        out.mrr += 1.0 / rank as f64;
    }
    if out.queries > 0 {
        let q = out.queries as f64;
        out.recall_at_1 /= q;
        out.recall_at_5 /= q;
        out.recall_at_10 /= q;
        out.mrr /= q;
    }
    out
}

/// Both, before (the model as it was) and after (the adapter).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Report {
    pub before: Side,
    pub after: Side,
    /// Whether the adapter is better on the held-out answers: a higher MRR, the AUC no lower (a tie on MRR
    /// goes to the AUC).
    pub better: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Side {
    pub pairs: Pairs,
    pub retrieval: Retrieval,
}

/// One side: the model as it was (`None`) or through an adapter, on the held-out answers.
pub fn side(w: Option<&[f32]>, dim: usize, held: &[Example], distractors: &[Vec<f32>]) -> Side {
    Side {
        pairs: pairs(w, dim, held),
        retrieval: retrieval(w, dim, held, distractors),
    }
}

pub fn report(w: &[f32], dim: usize, held: &[Example], distractors: &[Vec<f32>]) -> Report {
    let side = |w: Option<&[f32]>| side(w, dim, held, distractors);
    let before = side(None);
    let after = side(Some(w));
    let better = (after.retrieval.mrr > before.retrieval.mrr + 1e-9
        && after.pairs.auc + 1e-9 >= before.pairs.auc)
        || ((after.retrieval.mrr - before.retrieval.mrr).abs() <= 1e-9
            && after.pairs.auc > before.pairs.auc + 1e-9);
    Report {
        before,
        after,
        better,
    }
}
