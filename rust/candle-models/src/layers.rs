//! What both models share: PyTorch's LayerNorm and the attention step, from candle's tensor ops.
//!
//! candle-nn's fused layer norm takes the variance as E[x²] - E[x]² in f32, which loses digits when the
//! mean is large next to the spread; torch's kernel doesn't, so the norm here takes two passes
//! (the mean, then the mean of the squared distances) as torch's result has it.

use candle_core::{D, Result, Tensor};
use candle_nn::VarBuilder;

/// `torch.nn.LayerNorm` over the last dimension: `(x - mean) / sqrt(var + eps)`, the variance biased,
/// then `* weight + bias` when it has them.
pub(crate) struct LayerNorm {
    affine: Option<(Tensor, Tensor)>,
    eps: f64,
}

impl LayerNorm {
    pub(crate) fn load(size: usize, eps: f64, vb: VarBuilder) -> Result<LayerNorm> {
        let weight = vb.get(size, "weight")?;
        let bias = vb.get(size, "bias")?;
        Ok(LayerNorm {
            affine: Some((weight, bias)),
            eps,
        })
    }

    pub(crate) fn of(weight: Tensor, bias: Tensor, eps: f64) -> LayerNorm {
        LayerNorm {
            affine: Some((weight, bias)),
            eps,
        }
    }

    /// `elementwise_affine=False`.
    pub(crate) fn plain(eps: f64) -> LayerNorm {
        LayerNorm { affine: None, eps }
    }

    pub(crate) fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let mean = x.mean_keepdim(D::Minus1)?;
        let centred = x.broadcast_sub(&mean)?;
        let var = centred.sqr()?.mean_keepdim(D::Minus1)?;
        let normed = centred.broadcast_div(&(var + self.eps)?.sqrt()?)?;
        match &self.affine {
            Some((w, b)) => normed.broadcast_mul(w)?.broadcast_add(b),
            None => Ok(normed),
        }
    }
}

/// `softmax(q kᵀ · scale) v` over (batch, heads, time, head size) tensors, no mask.
pub(crate) fn attend(q: &Tensor, k: &Tensor, v: &Tensor, scale: f64) -> Result<Tensor> {
    let scores = (q.matmul(&k.t()?)? * scale)?;
    candle_nn::ops::softmax_last_dim(&scores)?.matmul(v)
}

/// (batch, time, heads · size) to (batch, heads, time, size), laid out for matmul.
pub(crate) fn split_heads(x: &Tensor, heads: usize) -> Result<Tensor> {
    let (b, t, d) = x.dims3()?;
    x.reshape((b, t, heads, d / heads))?
        .transpose(1, 2)?
        .contiguous()
}

/// The inverse of [`split_heads`].
pub(crate) fn merge_heads(x: &Tensor) -> Result<Tensor> {
    let (b, h, t, s) = x.dims4()?;
    x.transpose(1, 2)?.contiguous()?.reshape((b, t, h * s))
}

/// [`attend`] with `hidden` (query time, key time) added to the scores: minus infinity for what mustn't be seen.
pub(crate) fn attend_to(
    q: &Tensor,
    k: &Tensor,
    v: &Tensor,
    scale: f64,
    hidden: &Tensor,
) -> Result<Tensor> {
    let scores = (q.matmul(&k.t()?)? * scale)?.broadcast_add(hidden)?;
    candle_nn::ops::softmax_last_dim(&scores)?.matmul(v)
}
