//! The adapter learns what the answers say on invented vectors: items about one of 8 topics, each also carrying a
//! strong "style" (a speaker's way of talking) that the base space mistakes for meaning. Pairs are labelled by topic;
//! the adapter must rank same-topic items higher on answers it never saw.

use crate::eval;
use crate::train::{self, Example, Options};

struct World {
    topics: Vec<Vec<f32>>,
    styles: Vec<Vec<f32>>,
    rng: fastrand::Rng,
    dim: usize,
}

fn unit(v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.into_iter().map(|x| x / n).collect()
}

impl World {
    fn new(dim: usize, seed: u64) -> World {
        let mut rng = fastrand::Rng::with_seed(seed);
        let rand_unit =
            |rng: &mut fastrand::Rng| unit((0..dim).map(|_| rng.f32() * 2.0 - 1.0).collect());
        let topics = (0..8).map(|_| rand_unit(&mut rng)).collect();
        let styles = (0..4).map(|_| rand_unit(&mut rng)).collect();
        World {
            topics,
            styles,
            rng,
            dim,
        }
    }

    /// An item about topic `t` in style `s`.
    fn item(&mut self, t: usize, s: usize) -> Vec<f32> {
        let dim = self.dim;
        let noise: Vec<f32> = (0..dim).map(|_| self.rng.f32() * 2.0 - 1.0).collect();
        unit(
            (0..dim)
                .map(|i| 0.55 * self.topics[t][i] + 1.0 * self.styles[s][i] + 0.12 * noise[i])
                .collect(),
        )
    }

    /// `n` labelled pairs (half similar), keys prefixed by `tag` so sets don't share items.
    fn pairs(&mut self, n: usize, tag: &str) -> Vec<Example> {
        let mut out = Vec::new();
        for k in 0..n {
            let ta = self.rng.usize(..8);
            let similar = k % 2 == 0;
            let tb = if similar {
                ta
            } else {
                (ta + 1 + self.rng.usize(..7)) % 8
            };
            // the hard part: not-similar pairs share a style, similar ones usually don't
            let sa = self.rng.usize(..4);
            let sb = if similar {
                (sa + 1 + self.rng.usize(..3)) % 4
            } else {
                sa
            };
            out.push(Example {
                a: self.item(ta, sa),
                b: self.item(tb, sb),
                similar,
                weight: 1.0,
                a_key: format!("{tag}a{k}"),
                b_key: format!("{tag}b{k}"),
            });
        }
        out
    }
}

#[test]
fn an_untrained_adapter_is_the_model_as_it_was() {
    let mut w = World::new(16, 1);
    let held = w.pairs(40, "h");
    let id = train::identity(16);
    let r = eval::report(&id, 16, &held, &[]);
    assert_eq!(r.before, r.after);
    assert!(!r.better);
}

#[test]
fn the_adapter_learns_the_answers_and_does_better_on_answers_it_never_saw() {
    let dim = 32;
    let mut w = World::new(dim, 7);
    let train_set = w.pairs(240, "t");
    let val = w.pairs(40, "v");
    let held = w.pairs(80, "h");
    let distractors: Vec<Vec<f32>> = (0..100)
        .map(|k| {
            let t = k % 8;
            let s = (k / 8) % 4;
            w.item(t, s)
        })
        .collect();
    let trained = train::train(dim, &train_set, &val, &Options::default()).unwrap();
    assert!(trained.last_loss < trained.first_loss, "{trained:?}");
    let r = eval::report(&trained.weight, dim, &held, &distractors);
    eprintln!("{r:#?}");
    assert!(r.better, "{r:#?}");
    assert!(
        r.after.pairs.auc > r.before.pairs.auc + 0.2,
        "AUC {} -> {}",
        r.before.pairs.auc,
        r.after.pairs.auc
    );
    assert!(r.after.retrieval.mrr > r.before.retrieval.mrr + 0.1);
}

#[test]
fn scores_ties_and_the_threshold() {
    let e = |a: Vec<f32>, b: Vec<f32>, similar: bool, k: &str| Example {
        a,
        b,
        similar,
        weight: 1.0,
        a_key: format!("a{k}"),
        b_key: format!("b{k}"),
    };
    let held = vec![
        e(vec![1.0, 0.0], vec![1.0, 0.0], true, "1"),
        e(vec![1.0, 0.0], vec![0.0, 1.0], false, "2"),
    ];
    let p = eval::pairs(None, 2, &held);
    assert!((p.auc - 1.0).abs() < 1e-9);
    assert!((p.accuracy - 1.0).abs() < 1e-9);
    assert!(p.threshold > 0.0 && p.threshold < 1.0);
    let r = eval::retrieval(None, 2, &held, &[vec![0.0, 1.0]]);
    assert_eq!(r.queries, 1);
    assert_eq!(r.candidates, 3);
    assert!((r.mrr - 1.0).abs() < 1e-9);
    // a distractor as close as the match ranks against it
    let r = eval::retrieval(None, 2, &held, &[vec![1.0, 0.0]]);
    assert!((r.mrr - 0.5).abs() < 1e-9);
}

#[test]
fn bad_input_is_refused_not_a_panic() {
    assert!(train::train(4, &[], &[], &Options::default()).is_err());
    let e = Example {
        a: vec![1.0; 3],
        b: vec![1.0; 4],
        similar: true,
        weight: 1.0,
        a_key: "a".into(),
        b_key: "b".into(),
    };
    assert!(train::train(4, &[e], &[], &Options::default()).is_err());
}
