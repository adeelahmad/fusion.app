//! Qwen2 with quantized weights, for a computer with little memory. candle-transformers has the same model; it took
//! 4.7 GB for a file of 1.1 GB, because it keeps the word table as full numbers (0.9 GB), keeps a mask of every
//! length a prompt ever had, and reads a prompt in one go (its attention grows with the square of the length). Here:
//! - a word's row is read from the file when it's needed;
//! - a prompt is read [`CHUNK`] tokens at a time, so what's in flight grows with the length only;
//! - the attention's keys and values are written into a buffer that grows, not copied for every token, and not
//!   repeated for the heads that share them.

use std::io::{Read, Seek, SeekFrom};

use candle_core::quantized::{GgmlDType, QMatMul, QStorage, QTensor, gguf_file};
use candle_core::{D, DType, Device, Module, Result, Tensor};
use candle_nn::kv_cache::KvCache;
use candle_transformers::quantized_nn::RmsNorm;

/// Tokens of a prompt read at once.
const CHUNK: usize = 256;
/// The attention's buffers grow by this many tokens.
const GROW: usize = 1024;

/// The table of words, left in the file.
struct Words<R> {
    file: R,
    /// Where its first row starts, a row's bytes, its numbers, and how they're written.
    start: u64,
    bytes: usize,
    width: usize,
    dtype: GgmlDType,
}

impl<R: Read + Seek> Words<R> {
    fn rows(&mut self, ids: &[u32], device: &Device) -> Result<Tensor> {
        let mut raw = vec![0u8; self.bytes * ids.len()];
        for (id, row) in ids.iter().zip(raw.chunks_exact_mut(self.bytes)) {
            self.file.seek(SeekFrom::Start(
                self.start + u64::from(*id) * self.bytes as u64,
            ))?;
            self.file.read_exact(row)?;
        }
        let held = QStorage::from_data(raw.into(), &Device::Cpu, self.dtype)?;
        QTensor::new(held, (ids.len(), self.width))?
            .dequantize(&Device::Cpu)?
            .to_device(device)?
            .unsqueeze(0)
    }
}

struct Layer {
    q: (QMatMul, Tensor),
    k: (QMatMul, Tensor),
    v: (QMatMul, Tensor),
    o: QMatMul,
    before: RmsNorm,
    gate: QMatMul,
    up: QMatMul,
    down: QMatMul,
    between: RmsNorm,
    kept: KvCache,
}

/// The model's shape.
#[derive(Clone, Copy)]
struct Shape {
    heads: usize,
    /// Heads of keys and values: each serves `heads / shared` of the others.
    shared: usize,
    head: usize,
}

impl Layer {
    fn attend(
        &mut self,
        x: &Tensor,
        s: Shape,
        turn: &(Tensor, Tensor),
        mask: Option<&Tensor>,
    ) -> Result<Tensor> {
        let (b, n, width) = x.dims3()?;
        let heads = |(w, bias): &(QMatMul, Tensor), count: usize| -> Result<Tensor> {
            w.forward(x)?
                .broadcast_add(bias)?
                .reshape((b, n, count, s.head))?
                .transpose(1, 2)?
                .contiguous()
        };
        let turned = |t: &Tensor| candle_nn::rotary_emb::rope(t, &turn.0, &turn.1);
        let q = turned(&heads(&self.q, s.heads)?)?;
        let k = turned(&heads(&self.k, s.shared)?)?;
        let v = heads(&self.v, s.shared)?;
        let (k, v) = self.kept.append(&k, &v)?;
        // the heads that share keys and values ask them together
        let each = s.heads / s.shared;
        let q = (q.reshape((b, s.shared, each * n, s.head))? / (s.head as f64).sqrt())?;
        let mut weights = q.matmul(&k.transpose(2, 3)?)?;
        let all = k.dim(2)?;
        if let Some(mask) = mask {
            weights = weights
                .reshape((b, s.shared, each, n, all))?
                .broadcast_add(mask)?
                .reshape((b, s.shared, each * n, all))?;
        }
        let y = candle_nn::ops::softmax(&weights, D::Minus1)?.matmul(&v)?;
        let y = y
            .reshape((b, s.heads, n, s.head))?
            .transpose(1, 2)?
            .reshape((b, n, width))?;
        self.o.forward(&y)
    }

    fn forward(
        &mut self,
        x: &Tensor,
        s: Shape,
        turn: &(Tensor, Tensor),
        mask: Option<&Tensor>,
    ) -> Result<Tensor> {
        let x = (self.attend(&self.before.forward(x)?, s, turn, mask)? + x)?;
        let y = self.between.forward(&x)?;
        let y = (candle_nn::ops::silu(&self.gate.forward(&y)?)? * self.up.forward(&y)?)?;
        self.down.forward(&y)? + x
    }
}

/// The model, its words read from `R`.
pub struct Qwen<R> {
    words: Words<R>,
    layers: Vec<Layer>,
    norm: RmsNorm,
    out: QMatMul,
    shape: Shape,
    /// The cosines and sines of each place in the text.
    turns: (Tensor, Tensor),
    device: Device,
}

fn turns(head: usize, base: f32, most: usize, device: &Device) -> Result<(Tensor, Tensor)> {
    let theta: Vec<f32> = (0..head)
        .step_by(2)
        .map(|i| 1.0 / base.powf(i as f32 / head as f32))
        .collect();
    let theta = Tensor::new(theta.as_slice(), device)?.unsqueeze(0)?;
    let at = Tensor::arange(0, u32::try_from(most).unwrap_or(u32::MAX), device)?
        .to_dtype(DType::F32)?
        .unsqueeze(1)?;
    let angles = at.matmul(&theta)?;
    Ok((angles.cos()?, angles.sin()?))
}

/// What a chunk of `n` tokens after `before` others may look at: everything up to itself.
fn mask(n: usize, before: usize, device: &Device) -> Result<Tensor> {
    let all = before + n;
    let cells: Vec<f32> = (0..n)
        .flat_map(|i| {
            (0..all).map(move |j| {
                if j > before + i {
                    f32::NEG_INFINITY
                } else {
                    0.0
                }
            })
        })
        .collect();
    Tensor::from_vec(cells, (n, all), device)
}

impl<R: Read + Seek> Qwen<R> {
    /// The model in a gguf file, for texts of at most `most` tokens.
    pub fn from_gguf(
        c: &gguf_file::Content,
        mut file: R,
        most: usize,
        device: &Device,
    ) -> Result<Self> {
        let said = |k: &str| {
            c.metadata
                .get(k)
                .ok_or_else(|| candle_core::Error::Msg(format!("the model's file has no {k}")))
        };
        let count = |k: &str| -> Result<usize> { Ok(said(k)?.to_u32()? as usize) };
        let heads = count("qwen2.attention.head_count")?.max(1);
        let width = count("qwen2.embedding_length")?;
        let shape = Shape {
            heads,
            shared: count("qwen2.attention.head_count_kv")?.max(1),
            head: width / heads,
        };
        let eps = f64::from(said("qwen2.attention.layer_norm_rms_epsilon")?.to_f32()?);
        let base = said("qwen2.rope.freq_base")
            .and_then(gguf_file::Value::to_f32)
            .unwrap_or(10_000.0);
        let table = c.tensor_infos.get("token_embd.weight").ok_or_else(|| {
            candle_core::Error::Msg("the model's file has no token_embd.weight".into())
        })?;
        let dtype = table.ggml_dtype;
        let (start, bytes) = (
            c.tensor_data_offset + table.offset,
            width / dtype.block_size() * dtype.type_size(),
        );
        let mut get = |name: &str| c.tensor(&mut file, name, device);
        let out = get("output.weight").or_else(|_| get("token_embd.weight"))?;
        let out = QMatMul::from_qtensor(out)?;
        let norm = RmsNorm::from_qtensor(get("output_norm.weight")?, eps)?;
        let mut layers = Vec::new();
        for n in 0..count("qwen2.block_count")? {
            let mut part = |what: &str| get(&format!("blk.{n}.{what}"));
            let mut biased = |what: &str| -> Result<(QMatMul, Tensor)> {
                Ok((
                    QMatMul::from_qtensor(part(&format!("{what}.weight"))?)?,
                    part(&format!("{what}.bias"))?.dequantize(device)?,
                ))
            };
            let (q, k, v) = (biased("attn_q")?, biased("attn_k")?, biased("attn_v")?);
            layers.push(Layer {
                q,
                k,
                v,
                o: QMatMul::from_qtensor(part("attn_output.weight")?)?,
                before: RmsNorm::from_qtensor(part("attn_norm.weight")?, eps)?,
                gate: QMatMul::from_qtensor(part("ffn_gate.weight")?)?,
                up: QMatMul::from_qtensor(part("ffn_up.weight")?)?,
                down: QMatMul::from_qtensor(part("ffn_down.weight")?)?,
                between: RmsNorm::from_qtensor(part("ffn_norm.weight")?, eps)?,
                kept: KvCache::new(2, GROW),
            });
        }
        Ok(Qwen {
            words: Words {
                file,
                start,
                bytes,
                width,
                dtype,
            },
            layers,
            norm,
            out,
            shape,
            turns: turns(shape.head, base, most, device)?,
            device: device.clone(),
        })
    }

    /// Forgets the text read so far, and gives its memory back.
    pub fn clear(&mut self) {
        for l in &mut self.layers {
            l.kept = KvCache::new(2, GROW);
        }
    }

    /// Reads `ids` on from the `before` tokens it has read: how likely each word is to come next.
    pub fn read(&mut self, ids: &[u32], before: usize) -> Result<Tensor> {
        let mut at = before;
        let mut last = None;
        for ids in ids.chunks(CHUNK) {
            let n = ids.len();
            let turn = (
                self.turns.0.narrow(0, at, n)?,
                self.turns.1.narrow(0, at, n)?,
            );
            let mask = (n > 1).then(|| mask(n, at, &self.device)).transpose()?;
            let mut x = self.words.rows(ids, &self.device)?;
            for l in &mut self.layers {
                x = l.forward(&x, self.shape, &turn, mask.as_ref())?;
            }
            at += n;
            last = Some(x.narrow(1, n - 1, 1)?);
        }
        let last = last.ok_or_else(|| candle_core::Error::Msg("nothing to read".into()))?;
        self.out.forward(&self.norm.forward(&last)?)?.flatten_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use candle_core::quantized::gguf_file::Value;
    use candle_transformers::models::quantized_qwen2::ModelWeights;

    const WIDTH: usize = 32;
    const WORDS: usize = 40;

    /// A tiny model's file, its numbers invented.
    fn file() -> Result<std::io::Cursor<Vec<u8>>> {
        let (heads, shared, wide) = (4usize, 2usize, 48usize);
        let few = WIDTH / heads * shared;
        let mut seed = 0u32;
        let mut made = |name: String, shape: Vec<usize>| -> Result<(String, QTensor)> {
            let count = shape.iter().product::<usize>();
            let x: Vec<f32> = (0..count)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 16) as f32 / 65_536.0 - 0.5
                })
                .collect();
            let t = Tensor::from_vec(x, shape, &Device::Cpu)?;
            Ok((name, QTensor::quantize(&t, GgmlDType::F32)?))
        };
        let mut tensors = vec![
            made("token_embd.weight".into(), vec![WORDS, WIDTH])?,
            made("output_norm.weight".into(), vec![WIDTH])?,
        ];
        for n in 0..2 {
            for (what, shape) in [
                ("attn_q.weight", vec![WIDTH, WIDTH]),
                ("attn_q.bias", vec![WIDTH]),
                ("attn_k.weight", vec![few, WIDTH]),
                ("attn_k.bias", vec![few]),
                ("attn_v.weight", vec![few, WIDTH]),
                ("attn_v.bias", vec![few]),
                ("attn_output.weight", vec![WIDTH, WIDTH]),
                ("attn_norm.weight", vec![WIDTH]),
                ("ffn_gate.weight", vec![wide, WIDTH]),
                ("ffn_up.weight", vec![wide, WIDTH]),
                ("ffn_down.weight", vec![WIDTH, wide]),
                ("ffn_norm.weight", vec![WIDTH]),
            ] {
                tensors.push(made(format!("blk.{n}.{what}"), shape)?);
            }
        }
        let u = |n: usize| Value::U32(u32::try_from(n).unwrap_or_default());
        let said = [
            ("qwen2.attention.head_count", u(heads)),
            ("qwen2.attention.head_count_kv", u(shared)),
            ("qwen2.embedding_length", u(WIDTH)),
            ("qwen2.context_length", u(1024)),
            ("qwen2.block_count", u(2)),
            ("qwen2.attention.layer_norm_rms_epsilon", Value::F32(1e-6)),
            ("qwen2.rope.freq_base", Value::F32(10_000.0)),
        ];
        let said: Vec<(&str, &Value)> = said.iter().map(|(k, v)| (*k, v)).collect();
        let tensors: Vec<(&str, &QTensor)> = tensors.iter().map(|(k, t)| (k.as_str(), t)).collect();
        let mut out = std::io::Cursor::new(Vec::new());
        gguf_file::write(&mut out, &said, &tensors)?;
        out.set_position(0);
        Ok(out)
    }

    #[test]
    fn it_reads_as_the_model_it_was_made_after() -> Result<()> {
        let mut f = file()?;
        let c = gguf_file::Content::read(&mut f)?;
        let mut ours = Qwen::from_gguf(&c, f.clone(), 1024, &Device::Cpu)?;
        let mut theirs = ModelWeights::from_gguf(c, &mut f, &Device::Cpu)?;
        // longer than two chunks, then word by word
        let ids: Vec<u32> = (0..CHUNK as u32 * 2 + 9)
            .map(|i| i * 7 % WORDS as u32)
            .collect();
        for turn in 0..2 {
            let mut at = 0;
            for part in [&ids[..], &[3], &[11]] {
                let a = ours.read(part, at)?.to_vec1::<f32>()?;
                let b = theirs
                    .forward(&Tensor::new(part, &Device::Cpu)?.unsqueeze(0)?, at)?
                    .flatten_all()?
                    .to_vec1::<f32>()?;
                let most = a
                    .iter()
                    .zip(&b)
                    .map(|(x, y)| (x - y).abs())
                    .fold(0.0, f32::max);
                assert!(a.len() == WORDS && most < 1e-3, "turn {turn}, {at}: {most}");
                at += part.len();
            }
            ours.clear();
            theirs.clear_kv_cache();
        }
        Ok(())
    }
}
