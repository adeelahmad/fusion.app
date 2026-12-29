//! Examples nobody had to answer for (ADR-184): what the library itself says about which passage belongs to which
//! question, and whose face is whose.
//!
//! - **Search by meaning:** the questions Fusion wrote about each file (ADR-118), each with the passage it was written
//!   about. A search for the question should find that passage.
//! - **Faces:** the ones the person named.
//!
//! Part of them, by whole files, is never learned from and is what the new model is judged by. Voices have no such
//! examples: a voice's name is mostly put on a recording by the very model that would learn from it, and learning from
//! its own guesses would only make it surer of them. Pictures have none either.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use super::{Loop, at, int_of, str_of};
use crate::eval::{apply, dot};
use crate::same::{self, Item, Kind};
use crate::store::split_of;
use crate::train::Example;

/// The fewest made questions to learn from, and to judge by.
pub const TRAIN: usize = 40;
pub const HELD: usize = 20;
/// The most of them in one training (each is a passage to embed).
pub const MOST: i64 = 700;
/// The fewest pairs of named faces to learn from and to judge by, of the same person and of two people each.
pub const FACES_TRAIN: usize = 20;
pub const FACES_HELD: usize = 10;

const QUESTIONS: &str = "kind = 'question' AND state NOT IN ('removed', 'replaced') AND passage != 'owner' \
                         AND context != ''";

/// A question written about a passage.
#[derive(Debug, Clone)]
pub struct Asked {
    pub question: String,
    pub passage: String,
    pub text: String,
    /// The file it is about: all its questions are on the same side of the split.
    pub file: i64,
}

/// How many made examples a loop has.
pub fn count(st: &Store, lp: Loop) -> Result<i64> {
    let (table, sql) = match lp {
        Loop::Meaning => (
            "facts_items",
            format!("SELECT COUNT(*) AS n FROM facts_items WHERE {QUESTIONS}"),
        ),
        Loop::Same(Kind::Face) => (
            "face_prints",
            "SELECT COUNT(*) AS n FROM face_prints WHERE how = 'named' AND voice_id IS NOT NULL"
                .to_string(),
        ),
        _ => return Ok(0),
    };
    if !same::has_table(st, table)? {
        return Ok(0);
    }
    Ok(st
        .with(|db| db.first(&sql, &[]))?
        .and_then(|r| int_of(at(&r, "n")))
        .unwrap_or(0))
}

/// The newest questions, [`MOST`] at most.
pub fn questions(st: &Store) -> Result<Vec<Asked>> {
    if !same::has_table(st, "facts_items")? {
        return Ok(Vec::new());
    }
    let rows = st.with(|db| {
        db.all(
            &format!(
                "SELECT text, passage, context, resource_id FROM facts_items WHERE {QUESTIONS} ORDER BY id DESC LIMIT ?"
            ),
            &[Py::Int(MOST.into())],
        )
    })?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            Some(Asked {
                question: str_of(at(r, "text"))?,
                passage: str_of(at(r, "passage"))?,
                text: str_of(at(r, "context"))?,
                file: int_of(at(r, "resource_id"))?,
            })
        })
        .collect())
}

type EmbedRef<'a> = &'a dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>;

/// The questions and their passages as vectors: what to learn from, what to pick the best step by, and what to judge
/// by.
#[derive(Debug, Default)]
pub struct Made {
    pub train: Vec<Example>,
    pub val: Vec<Example>,
    /// Each held-out question's vector and its passage's place in `pool`.
    pub held: Vec<(Vec<f32>, usize)>,
    /// Every passage, once.
    pool: Vec<Vec<f32>>,
}

/// The questions embedded, split by file.
pub fn made(asked: &[Asked], query: EmbedRef, embed: EmbedRef) -> Result<Made> {
    let mut out = Made::default();
    if asked.is_empty() {
        return Ok(out);
    }
    let qs = query(&asked.iter().map(|a| a.question.clone()).collect::<Vec<_>>())?;
    let mut place: HashMap<&str, usize> = HashMap::new();
    let mut texts = Vec::new();
    for a in asked {
        place.entry(&a.passage).or_insert_with(|| {
            texts.push(a.text.clone());
            texts.len() - 1
        });
    }
    out.pool = embed(&texts)?;
    let mut rng = fastrand::Rng::with_seed(0x3ade);
    for (a, q) in asked.iter().zip(qs) {
        let Some(&k) = place.get(a.passage.as_str()) else {
            continue;
        };
        let Some(p) = out.pool.get(k) else { continue };
        if q.is_empty() || p.len() != q.len() {
            continue;
        }
        let side = match split_of(&format!("made:x{}", a.file)) {
            "test" => {
                out.held.push((q, k));
                continue;
            }
            "val" => &mut out.val,
            _ => &mut out.train,
        };
        let key = format!("q:{}", a.question.trim().to_lowercase());
        let other = &asked[rng.usize(..asked.len())];
        side.push(Example {
            a: q.clone(),
            b: p.clone(),
            similar: true,
            weight: 1.0,
            a_key: key.clone(),
            b_key: a.passage.clone(),
        });
        // a passage of another file, on the same side of the split, that doesn't answer it
        if other.file != a.file
            && split_of(&format!("made:x{}", other.file)) == split_of(&format!("made:x{}", a.file))
            && let Some(v) = place
                .get(other.passage.as_str())
                .and_then(|&k| out.pool.get(k))
        {
            side.push(Example {
                a: q,
                b: v.clone(),
                similar: false,
                weight: 1.0,
                a_key: key,
                b_key: other.passage.clone(),
            });
        }
    }
    Ok(out)
}

impl Made {
    /// Enough of them to learn from and to judge by, without any answers.
    pub fn enough(&self) -> bool {
        self.train.iter().filter(|e| e.similar).count() >= TRAIN && self.held.len() >= HELD
    }

    /// How well each held-out question finds its own passage among all of them, through `w`: 1 for first, a half for
    /// second, and so on.
    pub fn found(&self, w: Option<&[f32]>, dim: usize) -> Vec<f64> {
        let pool: Vec<Vec<f32>> = self.pool.iter().map(|p| apply(w, dim, p)).collect();
        self.held
            .iter()
            .map(|(q, k)| {
                let q = apply(w, dim, q);
                let mine = dot(&q, &pool[*k]);
                let above = pool
                    .iter()
                    .enumerate()
                    .filter(|(i, p)| i != k && dot(&q, p) >= mine)
                    .count();
                1.0 / (above + 1) as f64
            })
            .collect()
    }
}

/// The faces the person named, in pairs: to learn from, to pick the best step by, to judge by. A picture's faces are
/// all in one part, so no picture is judged by that was learned from. None when there are too few.
pub fn faces(items: &[Item]) -> Option<(Vec<Example>, Vec<Example>, Vec<Example>)> {
    let mut parts: [Vec<Example>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let named: Vec<(&Item, i64)> = items
        .iter()
        .filter(|x| x.named)
        .filter_map(|x| x.person.map(|p| (x, p)))
        .collect();
    for (part, name) in parts.iter_mut().zip(["train", "val", "test"]) {
        let here: Vec<&(&Item, i64)> = named
            .iter()
            .filter(|(x, _)| split_of(&format!("made:g{}", x.group)) == name)
            .collect();
        let mut seen: HashSet<(&str, &str)> = HashSet::new();
        for (a, pa) in here.iter().map(|x| (x.0, x.1)) {
            let mut same: Vec<(f32, &Item)> = Vec::new();
            let mut others: Vec<(f32, &Item)> = Vec::new();
            for (b, pb) in here.iter().map(|x| (x.0, x.1)) {
                if a.key == b.key || a.group == b.group {
                    continue;
                }
                let s = dot(&a.vec, &b.vec);
                if pa == pb { &mut same } else { &mut others }.push((s, b));
            }
            // the hardest of each: the same person least alike, other people most alike
            same.sort_by(|x, y| x.0.total_cmp(&y.0));
            others.sort_by(|x, y| y.0.total_cmp(&x.0));
            for (list, similar) in [(&same, true), (&others, false)] {
                for (_, b) in list.iter().take(3) {
                    let pair = if a.key < b.key {
                        (a.key.as_str(), b.key.as_str())
                    } else {
                        (b.key.as_str(), a.key.as_str())
                    };
                    if seen.insert(pair) {
                        part.push(Example {
                            a: a.vec.clone(),
                            b: b.vec.clone(),
                            similar,
                            weight: 1.0,
                            a_key: a.key.clone(),
                            b_key: b.key.clone(),
                        });
                    }
                }
            }
        }
    }
    let [train, val, held] = parts;
    let enough = |v: &[Example], n: usize| {
        let yes = v.iter().filter(|e| e.similar).count();
        yes >= n && v.len() - yes >= n
    };
    (enough(&train, FACES_TRAIN) && enough(&held, FACES_HELD)).then_some((train, val, held))
}
