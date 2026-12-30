//! Qwen2's and Qwen3's layers over a GGUF file's quantized weights, with a small set of extra weights (a LoRA) on top: what
//! Fusion's own chat model runs on ([`crate::chat`]), and what [`crate::teach`] trains.
//!
//! The base weights never change. A [`Lora`] holds two thin matrices for some of the layers' projections
//! (`y = W x + s · B (A x)`), a few dozen megabytes in the open PEFT layout (`adapter_model.safetensors` and
//! `adapter_config.json`), so a taught model is a file its owner can carry to other tools.
//!
//! It keeps to a little more memory than its file, so it fits a computer with 8 GB (ADR-145): a word's row is read
//! from the file when it's needed (the whole table as plain numbers is 0.9 GB), a prompt is read [`CHUNK`] tokens at a
//! time (the attention grows with the square of what's read at once), and keys and values go into buffers that grow,
//! neither copied for every token nor repeated for the heads that share them. candle-transformers' own Qwen2 took
//! over 5 GB for a prompt of 3,400 tokens; this takes 2.5.

use std::collections::HashMap;
use std::path::Path;

use candle_core::quantized::{GgmlDType, QMatMul, QStorage, QTensor, gguf_file};
use candle_core::{D, DType, Device, IndexOp, Module, Tensor};
use candle_nn::kv_cache::KvCache;
use serde_json::{Value, json};

use crate::{Error, Result};

/// A layer's projections a LoRA can sit on: (its name in PEFT files, its name in GGUF files).
pub const PARTS: [(&str, &str); 7] = [
    ("self_attn.q_proj", "attn_q"),
    ("self_attn.k_proj", "attn_k"),
    ("self_attn.v_proj", "attn_v"),
    ("self_attn.o_proj", "attn_output"),
    ("mlp.gate_proj", "ffn_gate"),
    ("mlp.up_proj", "ffn_up"),
    ("mlp.down_proj", "ffn_down"),
];
/// The small base's name on the Hugging Face Hub, as `adapter_config.json` gives it.
pub const BASE_REPO: &str = "Qwen/Qwen2.5-1.5B-Instruct";
/// The larger base's (ADR-183).
pub const BASE_REPO_4B: &str = "Qwen/Qwen3-4B-Instruct-2507";
const WEIGHTS: &str = "adapter_model.safetensors";
const CONFIG: &str = "adapter_config.json";

/// Tokens of a prompt read at once.
const CHUNK: usize = 256;
/// The buffers of keys and values grow by this many tokens.
const GROW: usize = 1024;

/// The table of words, left in the model's file.
pub(crate) struct Words {
    file: std::fs::File,
    /// Where its first row starts, a row's bytes, its numbers, and how they're written.
    start: u64,
    bytes: usize,
    width: usize,
    dtype: GgmlDType,
}

impl Words {
    pub(crate) fn of(
        ct: &gguf_file::Content,
        file: std::fs::File,
        name: &str,
        width: usize,
    ) -> Result<Words> {
        let t = ct
            .tensor_infos
            .get(name)
            .ok_or_else(|| Error(format!("the chat model's file has no {name}")))?;
        let dtype = t.ggml_dtype;
        Ok(Words {
            file,
            start: ct.tensor_data_offset + t.offset,
            bytes: width / dtype.block_size() * dtype.type_size(),
            width,
            dtype,
        })
    }

    pub(crate) fn rows(&mut self, ids: &[u32], device: &Device) -> Result<Tensor> {
        use std::io::{Read, Seek, SeekFrom};
        let mut raw = vec![0u8; self.bytes * ids.len()];
        for (id, row) in ids.iter().zip(raw.chunks_exact_mut(self.bytes)) {
            let at = self.start + u64::from(*id) * self.bytes as u64;
            self.file
                .seek(SeekFrom::Start(at))
                .and_then(|_| self.file.read_exact(row))
                .map_err(|e| Error(format!("the chat model's file didn't read: {e}")))?;
        }
        let held = QStorage::from_data(raw.into(), &Device::Cpu, self.dtype)?;
        Ok(QTensor::new(held, (ids.len(), self.width))?
            .dequantize(&Device::Cpu)?
            .to_device(device)?)
    }
}

/// What `n` tokens after `before` others may look at: everything up to themselves.
fn mask(n: usize, before: usize, device: &Device) -> candle_core::Result<Tensor> {
    let cells: Vec<f32> = (0..n)
        .flat_map(|i| {
            (0..before + n).map(move |j| {
                if j > before + i {
                    f32::NEG_INFINITY
                } else {
                    0.0
                }
            })
        })
        .collect();
    Tensor::from_vec(cells, (n, before + n), device)
}

/// The model's sizes, read from its file.
#[derive(Debug, Clone, PartialEq)]
pub struct Sizes {
    pub layers: usize,
    pub hidden: usize,
    pub heads: usize,
    pub kv_heads: usize,
    /// How wide one head is: Qwen3 says so itself, Qwen2 shares its width out.
    pub head: usize,
    pub context: usize,
    pub rms_eps: f64,
    pub rope_base: f32,
}

impl Sizes {
    pub fn of(ct: &gguf_file::Content) -> Result<Sizes> {
        let get = |k: &str| {
            ct.metadata
                .get(k)
                .ok_or_else(|| Error(format!("the chat model's file has no {k}")))
        };
        let family = get("general.architecture")?.to_string()?.clone();
        if !matches!(family.as_str(), "qwen2" | "qwen3") {
            return Err(Error(format!("Fusion can't run a {family} chat model")));
        }
        let get = |k: &str| get(&format!("{family}.{k}"));
        let n = |k: &str| -> Result<usize> { Ok(get(k)?.to_u32()? as usize) };
        let (hidden, heads) = (n("embedding_length")?, n("attention.head_count")?);
        Ok(Sizes {
            layers: n("block_count")?,
            hidden,
            heads,
            kv_heads: n("attention.head_count_kv")?,
            head: n("attention.key_length").unwrap_or(hidden / heads.max(1)),
            context: n("context_length")?,
            rms_eps: f64::from(get("attention.layer_norm_rms_epsilon")?.to_f32()?),
            rope_base: get("rope.freq_base")
                .and_then(|v| Ok(v.to_f32()?))
                .unwrap_or(10_000.0),
        })
    }

    pub fn head_dim(&self) -> usize {
        self.head
    }
}

/// The name on the Hugging Face Hub of the base these sizes are of.
pub fn base_of(sizes: &Sizes) -> &'static str {
    if sizes.layers == 36 {
        BASE_REPO_4B
    } else {
        BASE_REPO
    }
}

/// `(cos, sin)` of the rotary positions 0 to `n`.
pub fn rotary(sizes: &Sizes, n: usize, device: &Device) -> Result<(Tensor, Tensor)> {
    let dim = sizes.head_dim();
    let theta: Vec<f32> = (0..dim)
        .step_by(2)
        .map(|i| 1f32 / sizes.rope_base.powf(i as f32 / dim as f32))
        .collect();
    let theta = Tensor::new(theta.as_slice(), device)?;
    let at = Tensor::arange(0, n as u32, device)?
        .to_dtype(DType::F32)?
        .reshape((n, 1))?
        .matmul(&theta.reshape((1, theta.elem_count()))?)?;
    Ok((at.cos()?, at.sin()?))
}

/// The thin matrices of one projection: `a` is `rank × in`, `b` is `out × rank`.
#[derive(Debug, Clone)]
pub struct Pair {
    pub a: Tensor,
    pub b: Tensor,
}

impl Pair {
    /// `s · B (A x)` for `x` of `[batch, tokens, in]`.
    pub fn forward(&self, x: &Tensor, scale: f64) -> candle_core::Result<Tensor> {
        let (batch, tokens, width) = x.dims3()?;
        x.reshape((batch * tokens, width))?
            .matmul(&self.a.t()?)?
            .matmul(&self.b.t()?)?
            .affine(scale, 0.0)?
            .reshape((batch, tokens, ()))
    }
}

/// What a taught model adds to the base: pairs by (layer, part's place in [`PARTS`]).
#[derive(Debug, Clone)]
pub struct Lora {
    /// The model it was taught on, by its name on the Hugging Face Hub.
    pub base: String,
    pub rank: usize,
    pub alpha: f64,
    pub pairs: HashMap<(usize, usize), Pair>,
}

impl Lora {
    pub fn scale(&self) -> f64 {
        self.alpha / self.rank as f64
    }

    /// Written to `dir` in PEFT's layout, each file under another name first and renamed into place.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let io = |e: std::io::Error, p: &Path| Error(format!("{}: {e}", p.display()));
        std::fs::create_dir_all(dir).map_err(|e| io(e, dir))?;
        let mut tensors = HashMap::new();
        let mut layers = std::collections::BTreeSet::new();
        let mut parts = std::collections::BTreeSet::new();
        for ((layer, part), p) in &self.pairs {
            let (name, _) = PARTS
                .get(*part)
                .ok_or_else(|| Error("a part no layer has".into()))?;
            let at = format!("base_model.model.model.layers.{layer}.{name}");
            tensors.insert(format!("{at}.lora_A.weight"), p.a.contiguous()?);
            tensors.insert(format!("{at}.lora_B.weight"), p.b.contiguous()?);
            layers.insert(*layer);
            parts.insert(name.rsplit('.').next().unwrap_or(name));
        }
        let config = json!({
            "peft_type": "LORA", "task_type": "CAUSAL_LM", "base_model_name_or_path": self.base,
            "r": self.rank, "lora_alpha": self.alpha, "lora_dropout": 0.0, "bias": "none", "fan_in_fan_out": false,
            "inference_mode": true, "target_modules": parts, "layers_to_transform": layers, "layers_pattern": "layers",
        });
        let tmp = dir.join(format!("{WEIGHTS}.part-{}", std::process::id()));
        candle_core::safetensors::save(&tensors, &tmp)?;
        fusion_crypt::door::keep(&tmp).map_err(|e| io(e, &tmp))?;
        let to = dir.join(WEIGHTS);
        std::fs::rename(&tmp, &to).map_err(|e| io(e, &to))?;
        let tmp = dir.join(format!("{CONFIG}.part-{}", std::process::id()));
        fusion_crypt::door::put(&tmp, format!("{config:#}\n")).map_err(|e| io(e, &tmp))?;
        let to = dir.join(CONFIG);
        std::fs::rename(&tmp, &to).map_err(|e| io(e, &to))
    }

    /// Read from a folder in PEFT's layout.
    pub fn load(dir: &Path, device: &Device) -> Result<Lora> {
        let read = |name: &str| {
            let at = dir.join(name);
            fusion_crypt::door::read(&at).map_err(|e| Error(format!("{}: {e}", at.display())))
        };
        Lora::read(&read(CONFIG)?, &read(WEIGHTS)?, device)
            .map_err(|e| Error(format!("{}: {}", dir.display(), e.0)))
    }

    /// The same from its two files, already read.
    pub fn read(config: &[u8], weights: &[u8], device: &Device) -> Result<Lora> {
        let config: Value =
            serde_json::from_slice(config).map_err(|e| Error(format!("{CONFIG}: {e}")))?;
        let rank = config["r"]
            .as_u64()
            .filter(|r| *r > 0)
            .ok_or_else(|| Error(format!("{CONFIG}: no rank")))? as usize;
        let base = config["base_model_name_or_path"]
            .as_str()
            .unwrap_or(BASE_REPO)
            .to_string();
        let alpha = config["lora_alpha"].as_f64().unwrap_or(rank as f64);
        let mut tensors = candle_core::safetensors::load_buffer(weights, device)?;
        let mut pairs = HashMap::new();
        let names: Vec<String> = tensors
            .keys()
            .filter_map(|k| k.strip_suffix(".lora_A.weight").map(str::to_string))
            .collect();
        for name in names {
            let place = name.split_once(".layers.").and_then(|(_, rest)| {
                let (layer, part) = rest.split_once('.')?;
                let part = PARTS.iter().position(|(p, _)| *p == part)?;
                Some((layer.parse::<usize>().ok()?, part))
            });
            let (Some(place), Some(a), Some(b)) = (
                place,
                tensors.remove(&format!("{name}.lora_A.weight")),
                tensors.remove(&format!("{name}.lora_B.weight")),
            ) else {
                return Err(Error(format!(
                    "the taught model has a part Fusion can't read: {name}"
                )));
            };
            let (a, b) = (a.to_dtype(DType::F32)?, b.to_dtype(DType::F32)?);
            if a.dim(0)? != rank || b.dim(1)? != rank {
                return Err(Error(format!("{name} isn't of rank {rank}")));
            }
            pairs.insert(place, Pair { a, b });
        }
        Ok(Lora {
            base,
            rank,
            alpha,
            pairs,
        })
    }
}

/// A layer as the file has it.
pub(crate) struct Layer {
    /// In [`PARTS`]' order.
    pub parts: Vec<QMatMul>,
    /// The biases of q, k and v (Qwen2).
    pub bias: Option<[Tensor; 3]>,
    /// The norms of each head's q and k (Qwen3).
    pub head_norms: Option<[Tensor; 2]>,
    pub attn_norm: Tensor,
    pub ffn_norm: Tensor,
}

impl Layer {
    fn read<R: std::io::Read + std::io::Seek>(
        ct: &gguf_file::Content,
        file: &mut R,
        i: usize,
        device: &Device,
    ) -> Result<Layer> {
        let mut plain = |name: &str| -> Result<Tensor> {
            Ok(ct
                .tensor(file, &format!("blk.{i}.{name}"), device)?
                .dequantize(device)?)
        };
        let has = |name: &str| ct.tensor_infos.contains_key(&format!("blk.{i}.{name}"));
        let bias = if has("attn_q.bias") {
            Some([
                plain("attn_q.bias")?,
                plain("attn_k.bias")?,
                plain("attn_v.bias")?,
            ])
        } else {
            None
        };
        let head_norms = if has("attn_q_norm.weight") {
            Some([plain("attn_q_norm.weight")?, plain("attn_k_norm.weight")?])
        } else {
            None
        };
        let attn_norm = plain("attn_norm.weight")?;
        let ffn_norm = plain("ffn_norm.weight")?;
        let parts = PARTS
            .iter()
            .map(|(_, name)| {
                let t = ct.tensor(file, &format!("blk.{i}.{name}.weight"), device)?;
                Ok(QMatMul::from_qtensor(t)?)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Layer {
            parts,
            bias,
            head_norms,
            attn_norm,
            ffn_norm,
        })
    }
}

/// The whole model, and the taught weights in use on it (none: the base as it is).
pub struct Qwen {
    pub(crate) sizes: Sizes,
    words: Words,
    pub(crate) layers: Vec<Layer>,
    pub(crate) norm: Tensor,
    pub(crate) output: QMatMul,
    cos: Tensor,
    sin: Tensor,
    kept: Vec<KvCache>,
    lora: Option<Lora>,
}

impl Qwen {
    /// The model from its GGUF file, reading at most `context` tokens at once.
    pub fn load(path: &Path, context: usize, device: &Device) -> Result<Qwen> {
        let mut file =
            std::fs::File::open(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        let ct = gguf_file::Content::read(&mut file)
            .map_err(|e| Error(format!("the chat model's file didn't read: {e}")))?;
        let sizes = Sizes::of(&ct)?;
        let norm = ct
            .tensor(&mut file, "output_norm.weight", device)?
            .dequantize(device)?;
        let output = match ct.tensor(&mut file, "output.weight", device) {
            Ok(t) => QMatMul::from_qtensor(t)?,
            // the words' own weights are used both ways
            Err(_) => QMatMul::from_qtensor(ct.tensor(&mut file, "token_embd.weight", device)?)?,
        };
        let layers = (0..sizes.layers)
            .map(|i| Layer::read(&ct, &mut file, i, device))
            .collect::<Result<Vec<_>>>()?;
        let (cos, sin) = rotary(&sizes, context.min(sizes.context), device)?;
        Ok(Qwen {
            kept: vec![KvCache::new(2, GROW); layers.len()],
            words: Words::of(&ct, file, "token_embd.weight", sizes.hidden)?,
            sizes,
            layers,
            norm,
            output,
            cos,
            sin,
            lora: None,
        })
    }

    /// The taught weights to answer with from now on (None: the base as it is).
    pub fn set_lora(&mut self, lora: Option<Lora>) -> Result<()> {
        if let Some(l) = &lora
            && let Some((layer, _)) = l.pairs.keys().find(|(l, _)| *l >= self.layers.len())
        {
            return Err(Error(format!(
                "the taught model is for a larger one (it has a layer {layer})"
            )));
        }
        self.lora = lora;
        self.clear();
        Ok(())
    }

    /// Forgets the conversation read so far, and gives its memory back.
    pub fn clear(&mut self) {
        self.kept.fill(KvCache::new(2, GROW));
    }

    /// Forgets all but the first `tokens` read.
    pub(crate) fn back_to(&mut self, tokens: usize) -> Result<()> {
        back_to(&mut self.kept, tokens)
    }

    fn part(&self, layer: usize, part: usize, x: &Tensor) -> candle_core::Result<Tensor> {
        let y = self.layers[layer].parts[part].forward(x)?;
        match &self.lora {
            Some(l) => match l.pairs.get(&(layer, part)) {
                Some(p) => y + p.forward(x, l.scale())?,
                None => Ok(y),
            },
            None => Ok(y),
        }
    }

    fn attention(
        &mut self,
        i: usize,
        x: &Tensor,
        mask: Option<&Tensor>,
        pos: usize,
    ) -> candle_core::Result<Tensor> {
        let (batch, tokens, _) = x.dims3()?;
        let s = &self.sizes;
        let (heads, kv_heads, head_dim) = (s.heads, s.kv_heads, s.head_dim());
        let l = &self.layers[i];
        let eps = s.rms_eps as f32;
        let split = |part: usize, n: usize| {
            let mut y = self.part(i, part, x)?;
            if let Some(b) = &l.bias {
                y = y.broadcast_add(&b[part])?;
            }
            let mut y = y.reshape((batch, tokens, n, head_dim))?;
            if let Some(norm) = l.head_norms.as_ref().and_then(|n| n.get(part)) {
                y = candle_nn::ops::rms_norm(&y, norm, eps)?;
            }
            y.transpose(1, 2)?.contiguous()
        };
        let (q, k, v) = (split(0, heads)?, split(1, kv_heads)?, split(2, kv_heads)?);
        let cos = self.cos.narrow(0, pos, tokens)?;
        let sin = self.sin.narrow(0, pos, tokens)?;
        let q = candle_nn::rotary_emb::rope(&q, &cos, &sin)?;
        let k = candle_nn::rotary_emb::rope(&k, &cos, &sin)?;
        if pos == 0 {
            self.kept[i] = KvCache::new(2, GROW);
        }
        let (k, v) = self.kept[i].append(&k, &v)?;
        // the heads that share keys and values ask them together
        let each = heads / kv_heads;
        let q =
            (q.reshape((batch, kv_heads, each * tokens, head_dim))? / (head_dim as f64).sqrt())?;
        let mut att = q.matmul(&k.transpose(2, 3)?)?;
        if let Some(m) = mask {
            let all = k.dim(2)?;
            att = att
                .reshape((batch, kv_heads, each, tokens, all))?
                .broadcast_add(m)?
                .reshape((batch, kv_heads, each * tokens, all))?;
        }
        let y = candle_nn::ops::softmax_last_dim(&att)?
            .matmul(&v)?
            .reshape((batch, heads, tokens, head_dim))?;
        let y = y
            .transpose(1, 2)?
            .reshape((batch, tokens, heads * head_dim))?;
        self.part(i, 3, &y)
    }

    fn layer(
        &mut self,
        i: usize,
        x: &Tensor,
        mask: Option<&Tensor>,
        pos: usize,
    ) -> candle_core::Result<Tensor> {
        let eps = self.sizes.rms_eps as f32;
        let h = candle_nn::ops::rms_norm(x, &self.layers[i].attn_norm, eps)?;
        let x = (self.attention(i, &h, mask, pos)? + x)?;
        let h = candle_nn::ops::rms_norm(&x, &self.layers[i].ffn_norm, eps)?;
        let gated = (candle_nn::ops::silu(&self.part(i, 4, &h)?)? * self.part(i, 5, &h)?)?;
        self.part(i, 6, &gated)? + x
    }

    /// The scores of the token after `ids` (`[1, tokens]`), which come at `pos` in the conversation.
    pub fn forward(&mut self, ids: &Tensor, pos: usize) -> Result<Tensor> {
        let (_, mut tokens) = ids.dims2()?;
        let mut at = 0;
        while tokens - at > CHUNK {
            self.below(&ids.narrow(1, at, CHUNK)?, pos + at, self.layers.len())?;
            at += CHUNK;
        }
        tokens -= at;
        let x = self.below(&ids.narrow(1, at, tokens)?, pos + at, self.layers.len())?;
        let x = candle_nn::ops::rms_norm(&x, &self.norm, self.sizes.rms_eps as f32)?;
        Ok(self.output.forward(&x.i((.., tokens - 1, ..))?)?)
    }

    /// `ids` read by the first `upto` layers only: what the layer after them is given.
    pub(crate) fn below(&mut self, ids: &Tensor, pos: usize, upto: usize) -> Result<Tensor> {
        let (batch, tokens) = ids.dims2()?;
        let mask = (tokens > 1)
            .then(|| mask(tokens, pos, ids.device()))
            .transpose()?;
        let mut x = self
            .words
            .rows(&ids.flatten_all()?.to_vec1::<u32>()?, ids.device())?
            .reshape((batch, tokens, self.sizes.hidden))?;
        for i in 0..upto.min(self.layers.len()) {
            x = self.layer(i, &x, mask.as_ref(), pos)?;
        }
        Ok(x)
    }
}

/// What was kept of a conversation, cut to its first `tokens`.
pub(crate) fn back_to(kept: &mut [KvCache], tokens: usize) -> Result<()> {
    for k in kept {
        if k.current_seq_len() == tokens {
            continue;
        }
        let mut fresh = KvCache::new(2, GROW);
        if let (Some(keys), Some(values)) = (k.k()?, k.v()?)
            && tokens > 0
        {
            fresh.append(
                &keys.narrow(2, 0, tokens)?.contiguous()?,
                &values.narrow(2, 0, tokens)?.contiguous()?,
            )?;
        }
        *k = fresh;
    }
    Ok(())
}

/// The last dimension made to sum to one. As `softmax_last_dim`, but one that training can go back through.
pub(crate) fn softmax(x: &Tensor) -> candle_core::Result<Tensor> {
    let top = x.max_keepdim(D::Minus1)?.detach();
    let e = x.broadcast_sub(&top)?.exp()?;
    e.broadcast_div(&e.sum_keepdim(D::Minus1)?)
}

#[cfg(test)]
pub(crate) mod tiny {
    //! A model small enough to make up on the spot, in the same file format as the real one.
    use super::*;
    use candle_core::quantized::{GgmlDType, QTensor};
    use std::path::PathBuf;

    pub const WORDS: usize = 64;

    pub fn dir(name: &str) -> Result<PathBuf> {
        let d = std::env::current_dir()
            .map_err(|e| Error(e.to_string()))?
            .join("target/tiny")
            .join(name);
        std::fs::create_dir_all(&d).map_err(|e| Error(e.to_string()))?;
        Ok(d)
    }

    /// Two Qwen2 layers of 32, written to `dir`, with numbers that are the same on every run.
    pub fn weights(dir: &Path) -> Result<PathBuf> {
        weights_of(dir, "qwen2")
    }

    /// The same, of either family: Qwen3's heads are wider than their share, with norms and no biases.
    pub fn weights_of(dir: &Path, family: &str) -> Result<PathBuf> {
        let (hidden, ffn, heads, kv) = (32usize, 64usize, 4usize, 2usize);
        let third = family == "qwen3";
        let dim = if third { 16 } else { hidden / heads };
        let mut state = 11u64;
        let mut made: Vec<(String, QTensor)> = Vec::new();
        let mut add = |name: String, shape: &[usize], kind: GgmlDType, one: bool| -> Result<()> {
            let n: usize = shape.iter().product();
            let v: Vec<f32> = (0..n)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let x = (state % 2000) as f32 / 1000.0 - 1.0;
                    if one { 1.0 + x * 0.1 } else { x * 0.2 }
                })
                .collect();
            let t = Tensor::from_vec(v, shape, &Device::Cpu)?;
            made.push((name, QTensor::quantize(&t, kind)?));
            Ok(())
        };
        let (q, plain) = (GgmlDType::Q8_0, GgmlDType::F32);
        add("token_embd.weight".into(), &[WORDS, hidden], q, false)?;
        add("output.weight".into(), &[WORDS, hidden], q, false)?;
        add("output_norm.weight".into(), &[hidden], plain, true)?;
        for i in 0..2 {
            let mut at = |n: &str, s: &[usize], k, one| add(format!("blk.{i}.{n}"), s, k, one);
            at("attn_q.weight", &[heads * dim, hidden], q, false)?;
            at("attn_k.weight", &[kv * dim, hidden], q, false)?;
            at("attn_v.weight", &[kv * dim, hidden], q, false)?;
            at("attn_output.weight", &[hidden, heads * dim], q, false)?;
            if third {
                at("attn_q_norm.weight", &[dim], plain, true)?;
                at("attn_k_norm.weight", &[dim], plain, true)?;
            } else {
                at("attn_q.bias", &[heads * dim], plain, false)?;
                at("attn_k.bias", &[kv * dim], plain, false)?;
                at("attn_v.bias", &[kv * dim], plain, false)?;
            }
            at("ffn_gate.weight", &[ffn, hidden], q, false)?;
            at("ffn_up.weight", &[ffn, hidden], q, false)?;
            at("ffn_down.weight", &[hidden, ffn], q, false)?;
            at("attn_norm.weight", &[hidden], plain, true)?;
            at("ffn_norm.weight", &[hidden], plain, true)?;
        }
        let n = |v: usize| gguf_file::Value::U32(v as u32);
        let mut meta = vec![(
            "general.architecture".to_string(),
            gguf_file::Value::String(family.into()),
        )];
        // (candle-transformers' Qwen3 turns positions in half precision unless told not to)
        meta.push(("general.dtype".to_string(), n(0)));
        for (k, v) in [
            ("block_count", n(2)),
            ("embedding_length", n(hidden)),
            ("attention.head_count", n(heads)),
            ("attention.head_count_kv", n(kv)),
            ("attention.key_length", n(dim)),
            ("attention.value_length", n(dim)),
            ("context_length", n(2048)),
            (
                "attention.layer_norm_rms_epsilon",
                gguf_file::Value::F32(1e-6),
            ),
            ("rope.freq_base", gguf_file::Value::F32(10_000.0)),
        ] {
            meta.push((format!("{family}.{k}"), v));
        }
        let meta: Vec<(&str, &gguf_file::Value)> =
            meta.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let made: Vec<(&str, &QTensor)> = made.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let to = dir.join(format!("tiny-{family}.gguf"));
        let mut f = std::fs::File::create(&to).map_err(|e| Error(e.to_string()))?;
        gguf_file::write(&mut f, &meta, &made)?;
        Ok(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn far(a: &Tensor, b: &Tensor) -> Result<f32> {
        Ok((a.flatten_all()? - b.flatten_all()?)?
            .abs()?
            .max(0)?
            .to_scalar::<f32>()?)
    }

    /// Read whole and word by word it gives what candle-transformers' own Qwen2 gives.
    #[test]
    fn as_the_library_reads_it() -> Result<()> {
        let dev = Device::Cpu;
        let at = tiny::weights(&tiny::dir("same")?)?;
        let mut file = std::fs::File::open(&at).map_err(|e| Error(e.to_string()))?;
        let ct = gguf_file::Content::read(&mut file)?;
        let mut theirs = candle_transformers::models::quantized_qwen2::ModelWeights::from_gguf(
            ct, &mut file, &dev,
        )?;
        let mut ours = Qwen::load(&at, 1024, &dev)?;
        // (longer than two chunks)
        let long: Vec<u32> = (0..CHUNK as u32 * 2 + 9)
            .map(|i| i * 7 % tiny::WORDS as u32)
            .collect();
        let long = Tensor::new(long, &dev)?.unsqueeze(0)?;
        assert!(far(&ours.forward(&long, 0)?, &theirs.forward(&long, 0)?)? < 1e-3);
        // and another conversation after it
        let ids = Tensor::new(&[[3u32, 9, 27, 41, 5]], &dev)?;
        assert!(far(&ours.forward(&ids, 0)?, &theirs.forward(&ids, 0)?)? < 1e-4);
        for (i, w) in [8u32, 50, 2].into_iter().enumerate() {
            let w = Tensor::new(&[[w]], &dev)?;
            assert!(far(&ours.forward(&w, 5 + i)?, &theirs.forward(&w, 5 + i)?)? < 1e-4);
        }
        Ok(())
    }

    /// Going back to where two conversations part gives what reading the second whole gives.
    #[test]
    fn read_on_from_where_they_part() -> Result<()> {
        let dev = Device::Cpu;
        let at = tiny::weights(&tiny::dir("part")?)?;
        let mut held = Qwen::load(&at, 1024, &dev)?;
        let mut fresh = Qwen::load(&at, 1024, &dev)?;
        let ids = |v: &[u32]| Tensor::new(v, &dev)?.unsqueeze(0);
        held.forward(&ids(&[3, 9, 27, 41, 5, 11])?, 0)?;
        held.back_to(3)?;
        let on = held.forward(&ids(&[8, 50])?, 3)?;
        let whole = fresh.forward(&ids(&[3, 9, 27, 8, 50])?, 0)?;
        assert!(far(&on, &whole)? < 1e-4);
        Ok(())
    }

    /// Qwen3 too: norms on its heads, no biases, heads wider than their share.
    #[test]
    fn qwen3_as_the_library_reads_it() -> Result<()> {
        let dev = Device::Cpu;
        let at = tiny::weights_of(&tiny::dir("same3")?, "qwen3")?;
        let mut file = std::fs::File::open(&at).map_err(|e| Error(e.to_string()))?;
        let ct = gguf_file::Content::read(&mut file)?;
        let mut theirs = candle_transformers::models::quantized_qwen3::ModelWeights::from_gguf(
            ct, &mut file, &dev,
        )?;
        let mut ours = Qwen::load(&at, 1024, &dev)?;
        let ids = Tensor::new(&[[3u32, 9, 27, 41, 5]], &dev)?;
        assert!(far(&ours.forward(&ids, 0)?, &theirs.forward(&ids, 0)?)? < 1e-3);
        let w = Tensor::new(&[[8u32]], &dev)?;
        assert!(far(&ours.forward(&w, 5)?, &theirs.forward(&w, 5)?)? < 1e-3);
        Ok(())
    }

    /// Taught weights written to a folder and read back answer the same, and come off again.
    #[test]
    fn taught_weights_kept_and_taken_off() -> Result<()> {
        let dev = Device::Cpu;
        let dir = tiny::dir("kept")?;
        let mut m = Qwen::load(&tiny::weights(&dir)?, 256, &dev)?;
        let ids = Tensor::new(&[[3u32, 9, 27]], &dev)?;
        let plain = m.forward(&ids, 0)?;
        let mut pairs = HashMap::new();
        pairs.insert(
            (1, 5),
            Pair {
                a: Tensor::randn(0f32, 1.0, (4, 32), &dev)?,
                b: Tensor::randn(0f32, 1.0, (64, 4), &dev)?,
            },
        );
        let l = Lora {
            base: BASE_REPO.into(),
            rank: 4,
            alpha: 8.0,
            pairs,
        };
        l.save(&dir)?;
        m.set_lora(Some(l))?;
        let taught = m.forward(&ids, 0)?;
        assert!(far(&taught, &plain)? > 1e-3);
        m.set_lora(Some(Lora::load(&dir, &dev)?))?;
        assert!(far(&m.forward(&ids, 0)?, &taught)? < 1e-5);
        m.set_lora(None)?;
        assert!(far(&m.forward(&ids, 0)?, &plain)? < 1e-6);
        let mut pairs = HashMap::new();
        pairs.insert(
            (7, 0),
            Pair {
                a: Tensor::zeros((4, 32), DType::F32, &dev)?,
                b: Tensor::zeros((32, 4), DType::F32, &dev)?,
            },
        );
        assert!(
            m.set_lora(Some(Lora {
                base: BASE_REPO.into(),
                rank: 4,
                alpha: 8.0,
                pairs
            }))
            .is_err()
        );
        Ok(())
    }
}
