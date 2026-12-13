//! model.py's Transformer, layer for layer: scaled embeddings plus the stored sinusoidal table, pre-norm
//! residual blocks (model.py's own LayerNormalization: unbiased variance, eps added to the deviation),
//! bias-free attention projections, ReLU feed-forward, a final norm on each stack, and a projection with
//! its own weights (no tying). Decoding keeps each layer's keys and values, so a step runs the newest
//! position only: the same numbers the original's full re-run gives for it, since every position sees
//! only those before it.

use candle_core::{D, DType, IndexOp, Module, Result, Tensor};
use candle_nn::{Embedding, Linear, VarBuilder};

use crate::layers::{attend, merge_heads, split_heads};

/// The bundle's `config`: what build_transformer and the decoding read from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub seq_len: usize,
    pub d_model: usize,
    pub num_layers: usize,
    pub num_heads: usize,
    pub d_ff: usize,
    pub val_max_new_tokens: usize,
}

/// model.py's `LayerNormalization`: `alpha * (x - mean) / (std + eps) + bias`, the std unbiased.
struct Norm {
    alpha: Tensor,
    bias: Tensor,
}

const NORM_EPS: f64 = 1e-6;

impl Norm {
    fn load(d: usize, vb: VarBuilder) -> Result<Norm> {
        Ok(Norm {
            alpha: vb.get(d, "alpha")?,
            bias: vb.get(d, "bias")?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let mean = x.mean_keepdim(D::Minus1)?;
        let var = x.var_keepdim(D::Minus1)?;
        let scaled = x.broadcast_sub(&mean)?.broadcast_mul(&self.alpha)?;
        let std = (var.sqrt()? + NORM_EPS)?;
        scaled.broadcast_div(&std)?.broadcast_add(&self.bias)
    }
}

struct Attention {
    w_q: Linear,
    w_k: Linear,
    w_v: Linear,
    w_o: Linear,
    heads: usize,
    scale: f64,
}

impl Attention {
    fn load(cfg: &Config, vb: VarBuilder) -> Result<Attention> {
        let d = cfg.d_model;
        let lin = |name: &str| candle_nn::linear_no_bias(d, d, vb.pp(name));
        Ok(Attention {
            w_q: lin("w_q")?,
            w_k: lin("w_k")?,
            w_v: lin("w_v")?,
            w_o: lin("w_o")?,
            heads: cfg.num_heads,
            scale: 1.0 / ((d / cfg.num_heads) as f64).sqrt(),
        })
    }

    /// Keys and values of `x`, split into heads.
    fn keys_values(&self, x: &Tensor) -> Result<(Tensor, Tensor)> {
        Ok((
            split_heads(&self.w_k.forward(x)?, self.heads)?,
            split_heads(&self.w_v.forward(x)?, self.heads)?,
        ))
    }

    fn query(&self, x: &Tensor) -> Result<Tensor> {
        split_heads(&self.w_q.forward(x)?, self.heads)
    }

    fn out(&self, q: &Tensor, k: &Tensor, v: &Tensor) -> Result<Tensor> {
        self.w_o
            .forward(&merge_heads(&attend(q, k, v, self.scale)?)?)
    }
}

struct FeedForward {
    linear_1: Linear,
    linear_2: Linear,
}

impl FeedForward {
    fn load(cfg: &Config, vb: VarBuilder) -> Result<FeedForward> {
        Ok(FeedForward {
            linear_1: candle_nn::linear(cfg.d_model, cfg.d_ff, vb.pp("linear_1"))?,
            linear_2: candle_nn::linear(cfg.d_ff, cfg.d_model, vb.pp("linear_2"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        self.linear_2.forward(&self.linear_1.forward(x)?.relu()?)
    }
}

struct EncoderBlock {
    attention: Attention,
    feed_forward: FeedForward,
    norms: [Norm; 2],
}

impl EncoderBlock {
    fn load(cfg: &Config, vb: VarBuilder) -> Result<EncoderBlock> {
        let norm =
            |i: usize| Norm::load(cfg.d_model, vb.pp(format!("residual_connections.{i}.norm")));
        Ok(EncoderBlock {
            attention: Attention::load(cfg, vb.pp("self_attention_block"))?,
            feed_forward: FeedForward::load(cfg, vb.pp("feed_forward_block"))?,
            norms: [norm(0)?, norm(1)?],
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let h = self.norms[0].forward(x)?;
        let (k, v) = self.attention.keys_values(&h)?;
        let x = (x + self.attention.out(&self.attention.query(&h)?, &k, &v)?)?;
        let h = self.norms[1].forward(&x)?;
        &x + self.feed_forward.forward(&h)?
    }
}

struct DecoderBlock {
    self_attention: Attention,
    cross_attention: Attention,
    feed_forward: FeedForward,
    norms: [Norm; 3],
}

/// One decoder layer's memory for a sentence: the keys and values of the positions decoded so far,
/// and those of the encoder's output (fixed for the sentence).
struct LayerMemory {
    keys: Option<Tensor>,
    values: Option<Tensor>,
    cross_keys: Tensor,
    cross_values: Tensor,
}

impl DecoderBlock {
    fn load(cfg: &Config, vb: VarBuilder) -> Result<DecoderBlock> {
        let norm =
            |i: usize| Norm::load(cfg.d_model, vb.pp(format!("residual_connections.{i}.norm")));
        Ok(DecoderBlock {
            self_attention: Attention::load(cfg, vb.pp("self_attention_block"))?,
            cross_attention: Attention::load(cfg, vb.pp("cross_attention_block"))?,
            feed_forward: FeedForward::load(cfg, vb.pp("feed_forward_block"))?,
            norms: [norm(0)?, norm(1)?, norm(2)?],
        })
    }

    fn memory(&self, encoded: &Tensor) -> Result<LayerMemory> {
        let (cross_keys, cross_values) = self.cross_attention.keys_values(encoded)?;
        Ok(LayerMemory {
            keys: None,
            values: None,
            cross_keys,
            cross_values,
        })
    }

    /// The newest position, (1, 1, d_model), through the layer; its keys and values join `mem`.
    fn step(&self, x: &Tensor, mem: &mut LayerMemory) -> Result<Tensor> {
        let h = self.norms[0].forward(x)?;
        let (k, v) = self.self_attention.keys_values(&h)?;
        let keys = match mem.keys.take() {
            Some(old) => Tensor::cat(&[&old, &k], 2)?,
            None => k,
        };
        let values = match mem.values.take() {
            Some(old) => Tensor::cat(&[&old, &v], 2)?,
            None => v,
        };
        let q = self.self_attention.query(&h)?;
        let x = (x + self.self_attention.out(&q, &keys, &values)?)?;
        mem.keys = Some(keys);
        mem.values = Some(values);
        let h = self.norms[1].forward(&x)?;
        let q = self.cross_attention.query(&h)?;
        let x = (&x
            + self
                .cross_attention
                .out(&q, &mem.cross_keys, &mem.cross_values)?)?;
        let h = self.norms[2].forward(&x)?;
        &x + self.feed_forward.forward(&h)?
    }
}

pub(crate) struct Model {
    src_embed: Embedding,
    tgt_embed: Embedding,
    src_pe: Tensor,
    tgt_pe: Tensor,
    encoder: Vec<EncoderBlock>,
    encoder_norm: Norm,
    decoder: Vec<DecoderBlock>,
    decoder_norm: Norm,
    projection: Linear,
    embed_scale: f64,
    cfg: Config,
}

impl Model {
    pub(crate) fn load(cfg: &Config, vocab: usize, vb: VarBuilder) -> Result<Model> {
        let d = cfg.d_model;
        let stack = |name: &str| vb.pp(name).pp("layers");
        Ok(Model {
            src_embed: candle_nn::embedding(vocab, d, vb.pp("src_embed.embedding"))?,
            tgt_embed: candle_nn::embedding(vocab, d, vb.pp("tgt_embed.embedding"))?,
            // the tables the state dict carries (fp16 in the export), not recomputed: load_state_dict
            // puts these over the ones PositionalEncoding builds
            src_pe: vb.get((1, cfg.seq_len, d), "src_pos.pe")?,
            tgt_pe: vb.get((1, cfg.seq_len, d), "tgt_pos.pe")?,
            encoder: (0..cfg.num_layers)
                .map(|i| EncoderBlock::load(cfg, stack("encoder").pp(i)))
                .collect::<Result<_>>()?,
            encoder_norm: Norm::load(d, vb.pp("encoder.norm"))?,
            decoder: (0..cfg.num_layers)
                .map(|i| DecoderBlock::load(cfg, stack("decoder").pp(i)))
                .collect::<Result<_>>()?,
            decoder_norm: Norm::load(d, vb.pp("decoder.norm"))?,
            projection: candle_nn::linear(d, vocab, vb.pp("projection_layer.proj"))?,
            embed_scale: (d as f64).sqrt(),
            cfg: cfg.clone(),
        })
    }

    /// `model.encode(source, all-ones mask)`: (1, len, d_model).
    fn encode(&self, source: &[u32]) -> Result<Tensor> {
        let device = self.src_pe.device();
        let ids = Tensor::new(source, device)?.unsqueeze(0)?;
        let x = (self.src_embed.forward(&ids)? * self.embed_scale)?;
        let mut x = x.broadcast_add(&self.src_pe.narrow(1, 0, source.len())?)?;
        for block in &self.encoder {
            x = block.forward(&x)?;
        }
        self.encoder_norm.forward(&x)
    }

    /// translate.py's `greedy_decode` for one sentence: [SOS], then the arg-max token (the first of equal
    /// ones) until [EOS] or `max_len` tokens. The ids, [SOS] first.
    pub(crate) fn greedy(
        &self,
        source: &[u32],
        max_len: usize,
        sos: u32,
        eos: u32,
    ) -> Result<Vec<u32>> {
        let encoded = self.encode(source)?;
        let mut memory = self
            .decoder
            .iter()
            .map(|block| block.memory(&encoded))
            .collect::<Result<Vec<_>>>()?;
        let device = self.tgt_pe.device();
        let mut out = vec![sos];
        while out.len() < max_len {
            let pos = out.len() - 1;
            let ids = Tensor::new(&[out[pos]], device)?.unsqueeze(0)?;
            let x = (self.tgt_embed.forward(&ids)? * self.embed_scale)?;
            let mut x = x.broadcast_add(&self.tgt_pe.narrow(1, pos, 1)?)?;
            for (block, mem) in self.decoder.iter().zip(memory.iter_mut()) {
                x = block.step(&x, mem)?;
            }
            let logits = self.projection.forward(&self.decoder_norm.forward(&x)?)?;
            let next = logits
                .i((0, 0))?
                .argmax(D::Minus1)?
                .to_dtype(DType::U32)?
                .to_scalar::<u32>()?;
            out.push(next);
            if next == eos {
                break;
            }
        }
        Ok(out)
    }

    pub(crate) fn config(&self) -> &Config {
        &self.cfg
    }
}
