//! The adapter's training (ADR-034): a square matrix `W = I + D` applied to the embedding model's own unit vectors
//! (`y = W x`, then made unit length again), `D` starting at zero, so an untrained adapter is the model as it was.
//! Trained on the labelled pairs with candle on the CPU, full batch, AdamW:
//!
//! - **CoSENT** over the labelled pairs: every "similar" pair should score above every "not similar" one
//!   (`log(1 + Σ exp(λ (s_neg - s_pos)))`, λ = 20);
//! - **in-batch negatives** (InfoNCE) for the similar pairs: each anchor's own match should beat every other pair's
//!   second side, the "not similar" ones (hard negatives the owner confirmed) included, at temperature τ; a
//!   candidate that is the anchor's own match by another pair (the same topic, a second match) isn't counted against it;
//! - **a pull to the model as it was**: `μ ‖D‖²`, so a few hundred answers move the space a little, not a lot.
//!
//! With a validation set (a slice of the training answers, by anchor) the best step by its score is kept.

use candle_core::{D, DType, Device, Tensor, Var};
use candle_nn::{AdamW, Optimizer, ParamsAdamW};

use crate::eval;

/// One labelled pair, as unit vectors of the base model.
#[derive(Debug, Clone)]
pub struct Example {
    pub a: Vec<f32>,
    pub b: Vec<f32>,
    pub similar: bool,
    /// How much it counts in the in-batch loss: the owner's answers 1, the graph's free labels less.
    pub weight: f32,
    /// What each side is (`m3:10-14`, `e7`): two pairs with the same second side share it.
    pub a_key: String,
    pub b_key: String,
}

/// How the adapter is trained.
#[derive(Debug, Clone)]
pub struct Options {
    pub steps: usize,
    pub lr: f64,
    /// μ, the pull back to the model as it was.
    pub pull: f64,
    /// τ, the in-batch loss's temperature.
    pub temperature: f64,
    /// λ, CoSENT's scale.
    pub scale: f64,
    /// Validation checked every this many steps.
    pub every: usize,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            steps: 300,
            lr: 2e-3,
            pull: 1.0,
            temperature: 0.05,
            scale: 20.0,
            every: 10,
        }
    }
}

/// What training made: the matrix (row-major, `dim × dim`, `y = W x`), the step kept and the losses on the way.
#[derive(Debug, Clone)]
pub struct Trained {
    pub dim: usize,
    pub weight: Vec<f32>,
    pub steps: usize,
    pub best_step: usize,
    pub first_loss: f64,
    pub last_loss: f64,
    /// The validation score (AUC + MRR) at the kept step; None without a validation set.
    pub val_score: Option<f64>,
}

fn err(e: candle_core::Error) -> String {
    format!("training: {e}")
}

/// The identity matrix, row-major.
pub fn identity(dim: usize) -> Vec<f32> {
    let mut w = vec![0f32; dim * dim];
    for i in 0..dim {
        w[i * dim + i] = 1.0;
    }
    w
}

fn unit_rows(x: &Tensor) -> candle_core::Result<Tensor> {
    let n = x.sqr()?.sum_keepdim(1)?.affine(1.0, 1e-12)?.sqrt()?;
    x.broadcast_div(&n)
}

/// `log(Σ exp(x))` over every element, with 1 more term when `one` (the CoSENT `1 +`).
fn logsumexp_all(x: &Tensor, one: bool) -> candle_core::Result<Tensor> {
    let flat = x.flatten_all()?;
    let mut m = flat.max(0)?.to_scalar::<f32>()?;
    if one {
        m = m.max(0.0);
    }
    let shifted = flat.affine(1.0, -f64::from(m))?.exp()?.sum_all()?;
    let shifted = if one {
        shifted.affine(1.0, f64::from((-m).exp()))?
    } else {
        shifted
    };
    shifted.log()?.affine(1.0, f64::from(m))
}

/// The adapter trained on `train` (`val`: answers held aside to pick the best step; may be empty).
pub fn train(
    dim: usize,
    train: &[Example],
    val: &[Example],
    opts: &Options,
) -> Result<Trained, String> {
    if train.is_empty() {
        return Err("nothing to train on".into());
    }
    if train.iter().any(|e| e.a.len() != dim || e.b.len() != dim) {
        return Err(format!("every vector must have {dim} numbers"));
    }
    let dev = Device::Cpu;
    let n = train.len();
    let a = Tensor::from_vec(
        train.iter().flat_map(|e| e.a.iter().copied()).collect(),
        (n, dim),
        &dev,
    )
    .map_err(err)?;
    let b = Tensor::from_vec(
        train.iter().flat_map(|e| e.b.iter().copied()).collect(),
        (n, dim),
        &dev,
    )
    .map_err(err)?;
    let pos: Vec<u32> = (0..n as u32)
        .filter(|&i| train[i as usize].similar)
        .collect();
    let neg: Vec<u32> = (0..n as u32)
        .filter(|&i| !train[i as usize].similar)
        .collect();
    // the in-batch loss: for each similar pair, every pair's second side is a candidate; the anchor's own match by
    // another pair (the same second side, or another similar pair of the same anchor) is left out
    let mut mask = vec![0f32; pos.len() * n];
    for (r, &p) in pos.iter().enumerate() {
        let me = &train[p as usize];
        for (c, other) in train.iter().enumerate() {
            let same = c != p as usize
                && (other.b_key == me.b_key || (other.similar && other.a_key == me.a_key));
            if same {
                mask[r * n + c] = -1e4;
            }
        }
    }
    let wsum: f32 = pos
        .iter()
        .map(|&p| train[p as usize].weight)
        .sum::<f32>()
        .max(1e-6);
    let weights: Vec<f32> = pos
        .iter()
        .map(|&p| train[p as usize].weight / wsum)
        .collect();
    let pos_t = Tensor::from_vec(pos.clone(), pos.len(), &dev).map_err(err)?;
    let neg_t = Tensor::from_vec(neg.clone(), neg.len(), &dev).map_err(err)?;
    let mask_t = Tensor::from_vec(mask, (pos.len(), n), &dev).map_err(err)?;
    let w_t = Tensor::from_vec(weights, pos.len(), &dev).map_err(err)?;
    let target: Vec<u32> = pos.clone();
    let target_t = Tensor::from_vec(target, (pos.len(), 1), &dev).map_err(err)?;

    let delta = Var::zeros((dim, dim), DType::F32, &dev).map_err(err)?;
    let mut opt = AdamW::new(
        vec![delta.clone()],
        ParamsAdamW {
            lr: opts.lr,
            weight_decay: 0.0,
            ..ParamsAdamW::default()
        },
    )
    .map_err(err)?;

    let loss_of = |d: &Tensor| -> candle_core::Result<Tensor> {
        // y = x + x Dᵀ, made unit length
        let ya = unit_rows(&(a.matmul(&d.t()?)? + &a)?)?;
        let yb = unit_rows(&(b.matmul(&d.t()?)? + &b)?)?;
        let s = (&ya * &yb)?.sum(1)?;
        let mut loss = d.sqr()?.sum_all()?.affine(opts.pull, 0.0)?;
        if !pos.is_empty() && !neg.is_empty() {
            let sp = s.index_select(&pos_t, 0)?;
            let sn = s.index_select(&neg_t, 0)?;
            let diff = sn
                .unsqueeze(0)?
                .broadcast_sub(&sp.unsqueeze(1)?)?
                .affine(opts.scale, 0.0)?;
            loss = (loss + logsumexp_all(&diff, true)?)?;
        }
        if !pos.is_empty() {
            let anchors = ya.index_select(&pos_t, 0)?;
            let logits = (anchors
                .matmul(&yb.t()?)?
                .affine(1.0 / opts.temperature, 0.0)?
                + &mask_t)?;
            let m = logits.max_keepdim(D::Minus1)?;
            let lse = (logits
                .broadcast_sub(&m)?
                .exp()?
                .sum_keepdim(D::Minus1)?
                .log()?
                + &m)?;
            let own = logits.gather(&target_t, D::Minus1)?;
            let ce = (lse - own)?.squeeze(1)?;
            loss = (loss + (ce * &w_t)?.sum_all()?)?;
        }
        Ok(loss)
    };

    let score = |w: &[f32]| -> f64 {
        let m = eval::pairs(Some(w), dim, val);
        m.auc + eval::retrieval(Some(w), dim, val, &[]).mrr
    };
    let current = |d: &Var| -> Result<Vec<f32>, String> {
        let mut w: Vec<f32> = d
            .as_tensor()
            .flatten_all()
            .and_then(|t| t.to_vec1::<f32>())
            .map_err(err)?;
        for i in 0..dim {
            w[i * dim + i] += 1.0;
        }
        Ok(w)
    };

    let mut best: Option<(f64, usize, Vec<f32>)> = if val.is_empty() {
        None
    } else {
        let w = identity(dim);
        Some((score(&w), 0, w))
    };
    let (mut first, mut last) = (f64::NAN, f64::NAN);
    for step in 1..=opts.steps {
        let loss = loss_of(delta.as_tensor()).map_err(err)?;
        let l = f64::from(loss.to_scalar::<f32>().map_err(err)?);
        if step == 1 {
            first = l;
        }
        last = l;
        opt.backward_step(&loss).map_err(err)?;
        if !val.is_empty() && (step % opts.every.max(1) == 0 || step == opts.steps) {
            let w = current(&delta)?;
            let sc = score(&w);
            if best.as_ref().is_none_or(|(b, _, _)| sc > *b + 1e-9) {
                best = Some((sc, step, w));
            }
        }
    }
    Ok(match best {
        Some((sc, step, weight)) => Trained {
            dim,
            weight,
            steps: opts.steps,
            best_step: step,
            first_loss: first,
            last_loss: last,
            val_score: Some(sc),
        },
        None => Trained {
            dim,
            weight: current(&delta)?,
            steps: opts.steps,
            best_step: opts.steps,
            first_loss: first,
            last_loss: last,
            val_score: None,
        },
    })
}
