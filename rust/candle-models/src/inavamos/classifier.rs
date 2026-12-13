//! inaVAMOS's `FrameClassifier`: per frame, the two encoder layers side by side through
//! (Linear, BatchNorm1d in eval mode, ReLU) blocks and a Linear to one logit.

use candle_core::{D, Module, Result, Tensor};
use candle_nn::{Linear, VarBuilder};
use serde::Deserialize;

/// classifier/config.json.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Config {
    pub input_size: usize,
    pub hidden_sizes: Vec<usize>,
    #[serde(default = "default_eps")]
    pub batch_norm_eps: f64,
}

fn default_eps() -> f64 {
    1e-5
}

/// BatchNorm1d with its running statistics, as torch's inference kernel applies it:
/// `x * alpha + beta` with `alpha = weight / sqrt(var + eps)` and `beta = bias - mean * alpha`.
struct BatchNorm {
    alpha: Tensor,
    beta: Tensor,
}

impl BatchNorm {
    fn load(size: usize, eps: f64, vb: VarBuilder) -> Result<BatchNorm> {
        let weight = vb.get(size, "weight")?;
        let bias = vb.get(size, "bias")?;
        let mean = vb.get(size, "running_mean")?;
        let var = vb.get(size, "running_var")?;
        let alpha = (var + eps)?.sqrt()?.recip()?.mul(&weight)?;
        let beta = bias.sub(&mean.mul(&alpha)?)?;
        Ok(BatchNorm { alpha, beta })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        x.broadcast_mul(&self.alpha)?.broadcast_add(&self.beta)
    }
}

pub(crate) struct Classifier {
    hidden: Vec<(Linear, BatchNorm)>,
    out: Linear,
}

impl Classifier {
    pub(crate) fn load(cfg: &Config, vb: VarBuilder) -> Result<Classifier> {
        let mut hidden = Vec::with_capacity(cfg.hidden_sizes.len());
        let mut size = cfg.input_size;
        for (i, &next) in cfg.hidden_sizes.iter().enumerate() {
            // nn.Sequential numbering: Linear, BatchNorm1d, ReLU per block
            let linear = candle_nn::linear(size, next, vb.pp(format!("hidden.{}", 3 * i)))?;
            let norm = BatchNorm::load(
                next,
                cfg.batch_norm_eps,
                vb.pp(format!("hidden.{}", 3 * i + 1)),
            )?;
            hidden.push((linear, norm));
            size = next;
        }
        Ok(Classifier {
            hidden,
            out: candle_nn::linear(size, 1, vb.pp("out"))?,
        })
    }

    /// The two layers' features, each (batch, frames, dim), to one logit per frame: (batch, frames).
    pub(crate) fn forward(&self, first: &Tensor, last: &Tensor) -> Result<Tensor> {
        let mut x = Tensor::cat(&[first, last], D::Minus1)?;
        for (linear, norm) in &self.hidden {
            x = norm.forward(&linear.forward(&x)?)?.relu()?;
        }
        self.out.forward(&x)?.squeeze(D::Minus1)
    }
}
