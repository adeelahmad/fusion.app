//! transformers' Data2VecAudioModel as inaVAMOS runs it (eval mode, no attention mask): the CNN
//! feature encoder (conv, LayerNorm over channels, GELU per layer), the feature projection (LayerNorm,
//! Linear), the convolutional positional embedding (grouped convs with LayerNorm and GELU), the encoder's
//! LayerNorm, and its post-norm transformer layers. It returns what the classifiers read: the
//! projection, the transformer's input and each layer's output.

use candle_core::{Module, Result, Tensor};
use candle_nn::{Conv1d, Conv1dConfig, Linear, VarBuilder};
use serde::Deserialize;

use crate::layers::{LayerNorm, attend, merge_heads, split_heads};

/// pretrained/config.json, the fields the encoder is built from.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Config {
    pub conv_dim: Vec<usize>,
    pub conv_kernel: Vec<usize>,
    pub conv_stride: Vec<usize>,
    #[serde(default)]
    pub conv_bias: bool,
    pub hidden_size: usize,
    pub num_attention_heads: usize,
    pub intermediate_size: usize,
    pub layer_norm_eps: f64,
    pub num_hidden_layers: usize,
    pub num_conv_pos_embeddings: usize,
    pub num_conv_pos_embedding_groups: usize,
    pub conv_pos_kernel_size: usize,
    pub feat_extract_activation: String,
    pub hidden_act: String,
}

impl Config {
    /// Samples per frame: the product of the conv strides.
    pub(crate) fn hop(&self) -> usize {
        self.conv_stride.iter().product()
    }

    /// `_get_feat_extract_output_lengths`: frames from `n` samples (negative when too short).
    pub(crate) fn frames(&self, n: usize) -> i64 {
        let mut len = n as i64;
        for (&k, &s) in self.conv_kernel.iter().zip(&self.conv_stride) {
            len = (len - k as i64).div_euclid(s as i64) + 1;
        }
        len
    }

    pub(crate) fn check(&self) -> std::result::Result<(), String> {
        let layers = self.conv_dim.len();
        if layers == 0 || self.conv_kernel.len() != layers || self.conv_stride.len() != layers {
            return Err("its conv layers don't line up".into());
        }
        if self.feat_extract_activation != "gelu" || self.hidden_act != "gelu" {
            return Err(format!(
                "its activations are {} and {}, only gelu is supported",
                self.feat_extract_activation, self.hidden_act
            ));
        }
        if self.num_attention_heads == 0
            || !self.hidden_size.is_multiple_of(self.num_attention_heads)
        {
            return Err("its attention heads don't divide its hidden size".into());
        }
        if self.num_conv_pos_embedding_groups == 0
            || !self
                .hidden_size
                .is_multiple_of(self.num_conv_pos_embedding_groups)
        {
            return Err("its positional conv groups don't divide its hidden size".into());
        }
        Ok(())
    }
}

/// Data2VecAudioConvLayer.
struct ConvLayer {
    conv: Conv1d,
    norm: LayerNorm,
}

/// Data2VecAudioPositionalConvLayer.
struct PosConv {
    conv: Conv1d,
    trim: usize,
}

/// Data2VecAudioEncoderLayer (post-norm).
struct TransformerLayer {
    q: Linear,
    k: Linear,
    v: Linear,
    out: Linear,
    norm: LayerNorm,
    ff_in: Linear,
    ff_out: Linear,
    final_norm: LayerNorm,
    heads: usize,
    scale: f64,
}

impl TransformerLayer {
    fn load(cfg: &Config, vb: VarBuilder) -> Result<TransformerLayer> {
        let h = cfg.hidden_size;
        let att = vb.pp("attention");
        let ff = vb.pp("feed_forward");
        Ok(TransformerLayer {
            q: candle_nn::linear(h, h, att.pp("q_proj"))?,
            k: candle_nn::linear(h, h, att.pp("k_proj"))?,
            v: candle_nn::linear(h, h, att.pp("v_proj"))?,
            out: candle_nn::linear(h, h, att.pp("out_proj"))?,
            norm: LayerNorm::load(h, cfg.layer_norm_eps, vb.pp("layer_norm"))?,
            ff_in: candle_nn::linear(h, cfg.intermediate_size, ff.pp("intermediate_dense"))?,
            ff_out: candle_nn::linear(cfg.intermediate_size, h, ff.pp("output_dense"))?,
            final_norm: LayerNorm::load(h, cfg.layer_norm_eps, vb.pp("final_layer_norm"))?,
            heads: cfg.num_attention_heads,
            // head_dim ** -0.5
            scale: ((h / cfg.num_attention_heads) as f64).powf(-0.5),
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let q = split_heads(&self.q.forward(x)?, self.heads)?;
        let k = split_heads(&self.k.forward(x)?, self.heads)?;
        let v = split_heads(&self.v.forward(x)?, self.heads)?;
        let attended = self
            .out
            .forward(&merge_heads(&attend(&q, &k, &v, self.scale)?)?)?;
        let x = self.norm.forward(&(x + attended)?)?;
        let fed = self.ff_out.forward(&self.ff_in.forward(&x)?.gelu_erf()?)?;
        self.final_norm.forward(&(&x + fed)?)
    }
}

pub(crate) struct Encoder {
    convs: Vec<ConvLayer>,
    projection_norm: LayerNorm,
    projection: Linear,
    pos_convs: Vec<PosConv>,
    pos_norm: LayerNorm,
    norm: LayerNorm,
    layers: Vec<TransformerLayer>,
}

/// What the classifiers read for a batch of windows, each (batch, frames, hidden size).
pub(crate) struct Features {
    /// The feature projection's output (the "projection" first layer).
    pub projection: Tensor,
    /// The transformer's input (the "encoder_input" first layer), then each layer's output.
    pub hidden: Vec<Tensor>,
}

impl Encoder {
    pub(crate) fn load(cfg: &Config, vb: VarBuilder) -> Result<Encoder> {
        let mut convs = Vec::with_capacity(cfg.conv_dim.len());
        let fe = vb.pp("feature_extractor.conv_layers");
        for i in 0..cfg.conv_dim.len() {
            let c_in = if i == 0 { 1 } else { cfg.conv_dim[i - 1] };
            let conv_cfg = Conv1dConfig {
                stride: cfg.conv_stride[i],
                ..Default::default()
            };
            let layer = fe.pp(i);
            let conv = if cfg.conv_bias {
                candle_nn::conv1d(
                    c_in,
                    cfg.conv_dim[i],
                    cfg.conv_kernel[i],
                    conv_cfg,
                    layer.pp("conv"),
                )?
            } else {
                candle_nn::conv1d_no_bias(
                    c_in,
                    cfg.conv_dim[i],
                    cfg.conv_kernel[i],
                    conv_cfg,
                    layer.pp("conv"),
                )?
            };
            // nn.LayerNorm's own eps here, not the config's
            convs.push(ConvLayer {
                conv,
                norm: LayerNorm::load(cfg.conv_dim[i], 1e-5, layer.pp("layer_norm"))?,
            });
        }
        let last = cfg.conv_dim[cfg.conv_dim.len() - 1];
        let h = cfg.hidden_size;
        let pos_cfg = Conv1dConfig {
            padding: cfg.conv_pos_kernel_size / 2,
            groups: cfg.num_conv_pos_embedding_groups,
            ..Default::default()
        };
        let pos = vb.pp("encoder.pos_conv_embed.layers");
        let pos_convs = (0..cfg.num_conv_pos_embeddings)
            .map(|i| {
                Ok(PosConv {
                    conv: candle_nn::conv1d(
                        h,
                        h,
                        cfg.conv_pos_kernel_size,
                        pos_cfg,
                        pos.pp(i).pp("conv"),
                    )?,
                    trim: usize::from(cfg.conv_pos_kernel_size.is_multiple_of(2)),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Encoder {
            convs,
            projection_norm: LayerNorm::load(
                last,
                cfg.layer_norm_eps,
                vb.pp("feature_projection.layer_norm"),
            )?,
            projection: candle_nn::linear(last, h, vb.pp("feature_projection.projection"))?,
            pos_convs,
            pos_norm: LayerNorm::plain(1e-5),
            norm: LayerNorm::load(h, cfg.layer_norm_eps, vb.pp("encoder.layer_norm"))?,
            layers: (0..cfg.num_hidden_layers)
                .map(|i| TransformerLayer::load(cfg, vb.pp("encoder.layers").pp(i)))
                .collect::<Result<_>>()?,
        })
    }

    /// Normalised windows, (batch, samples), through the model.
    pub(crate) fn forward(&self, input: &Tensor) -> Result<Features> {
        // the CNN, (batch, channels, time) for each conv, its norm over channels in (batch, time, channels)
        let timing = std::env::var_os("PYTTS_CANDLE_TIMING").is_some();
        let mut clock = std::time::Instant::now();
        let mut lap = |what: &str| {
            if timing {
                eprintln!("  {what}: {:.3} s", clock.elapsed().as_secs_f64());
            }
            clock = std::time::Instant::now();
        };
        let mut x = input.unsqueeze(1)?;
        for (i, layer) in self.convs.iter().enumerate() {
            let y = layer.conv.forward(&x)?;
            lap(&format!("conv{i}"));
            let y = y.transpose(1, 2)?.contiguous()?;
            lap(&format!("conv{i} transpose"));
            let y = layer.norm.forward(&y)?;
            lap(&format!("conv{i} norm"));
            let y = y.gelu_erf()?;
            lap(&format!("conv{i} gelu"));
            x = y.transpose(1, 2)?;
        }
        let extracted = x.transpose(1, 2)?.contiguous()?;
        let projection = self
            .projection
            .forward(&self.projection_norm.forward(&extracted)?)?;

        let mut pos = projection.transpose(1, 2)?.contiguous()?;
        for layer in &self.pos_convs {
            let mut y = layer.conv.forward(&pos)?;
            if layer.trim > 0 {
                let t = y.dim(2)?;
                y = y.narrow(2, 0, t - layer.trim)?;
            }
            let y = self
                .pos_norm
                .forward(&y.transpose(1, 2)?.contiguous()?)?
                .gelu_erf()?;
            pos = y.transpose(1, 2)?.contiguous()?;
        }
        let pos = pos.transpose(1, 2)?;
        lap("projection + pos convs");
        let mut hidden = vec![self.norm.forward(&(&projection + pos)?)?];
        for layer in &self.layers {
            let next = layer.forward(&hidden[hidden.len() - 1])?;
            hidden.push(next);
        }
        lap("transformer");
        Ok(Features { projection, hidden })
    }
}
