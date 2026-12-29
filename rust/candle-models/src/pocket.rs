//! Pocket TTS (Kyutai, CC BY 4.0), the small multilingual voice model, from the files Google's MediaPipe reads: text
//! read aloud in English, French, German, Spanish, Italian, Portuguese and Dutch (ADR-137).
//!
//! A transformer reads the voice (kept as what it leaves in the transformer's memory) and the text, and makes one
//! short row of numbers for each 80 ms of speech; a small network turns noise into each row; a decoder (Kyutai's Mimi)
//! turns the rows into sound.
//!
//! Phonon (Gradium, Apache-2.0) grew out of it, for English: a transformer half as wide that hears the voice as rows
//! of its own, and is told how many people speak. It is read here too, from the file Google's MediaPipe reads.

use std::collections::HashMap;

use candle_core::{D, DType, Device, Tensor};

use crate::layers::{LayerNorm, merge_heads, split_heads};
use crate::{Error, Result};

/// The samples of a second of its speech.
pub const RATE: usize = 24_000;
/// The most word pieces said in one go: it skips words in longer ones.
pub const MOST_PIECES: usize = 50;

/// Pocket TTS's width; Phonon's is half that. Both split it in heads of [`HEAD`].
const WIDTH: usize = 1024;
const HEAD: usize = 64;
const LAYERS: usize = 6;
/// The numbers in a row.
const ROW: usize = 32;
const FLOW: usize = 512;
const FLOW_BLOCKS: usize = 6;
const MIMI: usize = 512;
const MIMI_HEADS: usize = 8;
/// How far back the decoder's transformer looks, in its own steps (1.25 s).
const MIMI_BACK: usize = 250;
/// The decoder's steps in a row.
const STEPS: usize = 16;

/// Which of the two a file is, and what goes with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pocket,
    Phonon,
}

impl Kind {
    /// How much the voice varies from one reading to the next (each maker's own setting).
    fn warmth(self) -> f64 {
        match self {
            Kind::Pocket => 0.3,
            Kind::Phonon => 0.8,
        }
    }

    /// How sure of having ended is an ending.
    fn ended(self) -> f32 {
        match self {
            Kind::Pocket => -4.0,
            Kind::Phonon => 4.0,
        }
    }

    /// The first rows can look like an ending before anything is said.
    fn least_rows(self) -> usize {
        match self {
            Kind::Pocket => 6,
            Kind::Phonon => 1,
        }
    }
}

fn odd(what: &str) -> Error {
    Error(format!("the voice model's file can't be read ({what})"))
}

/// A file read from its start.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| odd("it ends early"))?;
        self.0 = b;
        Ok(a)
    }

    fn number(&mut self) -> Result<usize> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
}

/// Numbers kept as the upper half of a 32-bit float.
fn halves(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from_bits(u32::from(u16::from_le_bytes([b[0], b[1]])) << 16))
        .collect()
}

/// A part's weights by name, as one long row each (the file doesn't say their shapes).
struct Weights {
    by_name: HashMap<String, Vec<f32>>,
    kind: Kind,
    device: Device,
}

fn floats(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

impl Weights {
    /// The named weights of `file`: a whole part (`PKTW`, or `PHNW`: Phonon's), or only the weights at its end.
    fn read(file: &[u8], device: &Device) -> Result<Weights> {
        let mut r = Reader(file);
        let kind = if file.starts_with(b"PHNW") {
            Kind::Phonon
        } else {
            Kind::Pocket
        };
        if kind == Kind::Phonon || file.starts_with(b"PKTW") {
            r.take(8)?;
        }
        let mut by_name = HashMap::new();
        while !r.0.is_empty() {
            let n = r.number()?;
            let name = std::str::from_utf8(r.take(n)?)
                .map_err(|_| odd("a name"))?
                .to_string();
            let values = match (r.number()?, r.number()?) {
                (0, count) => floats(r.take(count * 4)?),
                (1, count) => halves(r.take(count * 2)?),
                (2, count) => {
                    let rows = r.number()?;
                    if rows == 0 || count % rows != 0 {
                        return Err(odd(&name));
                    }
                    let scales = floats(r.take(rows * 4)?);
                    r.take(count)?
                        .chunks_exact(count / rows)
                        .zip(scales)
                        .flat_map(|(row, s)| {
                            row.iter()
                                .map(move |v| f32::from(i8::from_le_bytes([*v])) * s)
                        })
                        .collect()
                }
                _ => return Err(odd(&name)),
            };
            by_name.insert(name, values);
        }
        Ok(Weights {
            by_name,
            kind,
            device: device.clone(),
        })
    }

    fn get<S: Into<candle_core::Shape>>(&mut self, name: &str, shape: S) -> Result<Tensor> {
        let v = self.by_name.remove(name).ok_or_else(|| odd(name))?;
        Ok(Tensor::from_vec(v, shape, &self.device)?)
    }

    fn linear(&mut self, name: &str, from: usize, to: usize, bias: bool) -> Result<Linear> {
        Ok(Linear {
            // (turned round once here, so that each use is one plain product)
            weight: self
                .get(&format!("{name}.weight"), (to, from))?
                .t()?
                .contiguous()?,
            bias: bias
                .then(|| self.get(&format!("{name}.bias"), to))
                .transpose()?,
        })
    }

    fn norm(&mut self, name: &str, size: usize, eps: f64) -> Result<LayerNorm> {
        let weight = self.get(&format!("{name}.weight"), size)?;
        let bias = self.get(&format!("{name}.bias"), size)?;
        Ok(LayerNorm::of(weight, bias, eps))
    }
}

struct Linear {
    weight: Tensor,
    bias: Option<Tensor>,
}

impl Linear {
    fn on(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        let y = x.broadcast_matmul(&self.weight)?;
        match &self.bias {
            Some(b) => y.broadcast_add(b),
            None => Ok(y),
        }
    }
}

/// Rotary positions, pairs of neighbours turned together, for (1, heads, time, size) from step `from`.
fn turned(x: &Tensor, from: usize) -> candle_core::Result<Tensor> {
    let (b, h, t, d) = x.dims4()?;
    let half = d / 2;
    let angle = |i: usize| {
        let f = (-(10_000f64.ln()) * 2.0 * (i % half) as f64 / d as f64).exp() as f32;
        f * (from + i / half) as f32
    };
    let all: Vec<f32> = (0..t * half).map(angle).collect();
    let angles = Tensor::from_vec(all, (1, 1, t, half), x.device())?;
    let (cos, sin) = (angles.cos()?, angles.sin()?);
    let pairs = x.reshape((b, h, t, half, 2))?;
    let (re, im) = (
        pairs.narrow(D::Minus1, 0, 1)?.squeeze(D::Minus1)?,
        pairs.narrow(D::Minus1, 1, 1)?.squeeze(D::Minus1)?,
    );
    let to_re = (re.broadcast_mul(&cos)? - im.broadcast_mul(&sin)?)?;
    let to_im = (re.broadcast_mul(&sin)? + im.broadcast_mul(&cos)?)?;
    Tensor::stack(&[to_re, to_im], D::Minus1)?.reshape((b, h, t, d))
}

/// Attention where the step at `first_q + i` sees the steps from `first_k` on, up to itself and no more than `back`.
fn attend(
    q: &Tensor,
    k: &Tensor,
    v: &Tensor,
    first_q: usize,
    first_k: usize,
    back: usize,
) -> candle_core::Result<Tensor> {
    let (_, _, tq, d) = q.dims4()?;
    let tk = k.dim(2)?;
    let mut scores = (q.matmul(&k.t()?)? / (d as f64).sqrt())?;
    if tq > 1 || tk > back {
        let hidden: Vec<f32> = (0..tq * tk)
            .map(|i| {
                let (q, k) = (first_q + i / tk, first_k + i % tk);
                if k <= q && q - k < back {
                    0.0
                } else {
                    f32::NEG_INFINITY
                }
            })
            .collect();
        scores = scores.broadcast_add(&Tensor::from_vec(hidden, (1, 1, tq, tk), q.device())?)?;
    }
    candle_nn::ops::softmax_last_dim(&scores)?.matmul(v)
}

/// A transformer's layer: attention, then two linear steps, each added to what came in.
struct Layer {
    norm1: LayerNorm,
    norm2: LayerNorm,
    look: Linear,
    looked: Linear,
    up: Linear,
    down: Linear,
    scales: Option<(Tensor, Tensor)>,
    heads: usize,
    /// The bend between the two linear steps worked out exactly, not nearly.
    exact: bool,
}

/// What a layer remembers: keys and values, (1, heads, time, size) each.
type Memory = (Tensor, Tensor);

impl Layer {
    fn load(w: &mut Weights, at: &str, width: usize, heads: usize, scaled: bool) -> Result<Layer> {
        Ok(Layer {
            norm1: w.norm(&format!("{at}.norm1"), width, 1e-5)?,
            norm2: w.norm(&format!("{at}.norm2"), width, 1e-5)?,
            look: w.linear(&format!("{at}.self_attn.in_proj"), width, width * 3, false)?,
            looked: w.linear(&format!("{at}.self_attn.out_proj"), width, width, false)?,
            up: w.linear(&format!("{at}.linear1"), width, width * 4, false)?,
            down: w.linear(&format!("{at}.linear2"), width * 4, width, false)?,
            scales: if scaled {
                Some((
                    w.get(&format!("{at}.layer_scale_1.scale"), width)?,
                    w.get(&format!("{at}.layer_scale_2.scale"), width)?,
                ))
            } else {
                None
            },
            heads,
            exact: w.kind == Kind::Phonon,
        })
    }

    /// The queries, keys and values of `x`, whose first step is `from`.
    fn parts(&self, x: &Tensor, from: usize) -> candle_core::Result<(Tensor, Tensor, Tensor)> {
        let width = x.dim(D::Minus1)?;
        let all = self.look.on(&self.norm1.forward(x)?)?;
        let part = |i: usize| split_heads(&all.narrow(D::Minus1, i * width, width)?, self.heads);
        Ok((turned(&part(0)?, from)?, turned(&part(1)?, from)?, part(2)?))
    }

    fn rest(&self, x: &Tensor, seen: &Tensor) -> candle_core::Result<Tensor> {
        let scale = |t: Tensor, first: bool| match &self.scales {
            Some((a, b)) => t.broadcast_mul(if first { a } else { b }),
            None => Ok(t),
        };
        let x = (x + scale(self.looked.on(&merge_heads(seen)?)?, true)?)?;
        let y = self.up.on(&self.norm2.forward(&x)?)?;
        let y = if self.exact { y.gelu_erf() } else { y.gelu() }?;
        &x + scale(self.down.on(&y)?, false)?
    }

    /// The next steps, after all that's in `memory`, which they're added to.
    fn next(&self, x: &Tensor, memory: &mut Memory) -> candle_core::Result<Tensor> {
        let from = memory.0.dim(2)?;
        let (q, k, v) = self.parts(x, from)?;
        memory.0 = Tensor::cat(&[&memory.0, &k], 2)?;
        memory.1 = Tensor::cat(&[&memory.1, &v], 2)?;
        let seen = attend(&q, &memory.0, &memory.1, from, 0, usize::MAX)?;
        self.rest(x, &seen)
    }

    /// All the steps at once, each seeing no more than `back` of them: a piece at a time, so that a long text doesn't
    /// need room for every step against every other.
    fn whole(&self, x: &Tensor, back: usize) -> candle_core::Result<Tensor> {
        let (q, k, v) = self.parts(x, 0)?;
        let t = q.dim(2)?;
        let mut seen = Vec::new();
        for from in (0..t).step_by(back) {
            let n = back.min(t - from);
            let first = (from + 1).saturating_sub(back);
            let keys = from + n - first;
            seen.push(attend(
                &q.narrow(2, from, n)?.contiguous()?,
                &k.narrow(2, first, keys)?.contiguous()?,
                &v.narrow(2, first, keys)?.contiguous()?,
                from,
                first,
                back,
            )?);
        }
        self.rest(x, &Tensor::cat(&seen, 2)?)
    }
}

/// The small network that turns noise into a row, told what to say by the transformer.
struct Flow {
    said: Linear,
    noise: Linear,
    /// What the two times it always runs between (0 and 1) add.
    times: Tensor,
    blocks: Vec<FlowBlock>,
    last: Linear,
    last_shift: Linear,
}

struct FlowBlock {
    norm: LayerNorm,
    first: Linear,
    second: Linear,
    shift: Linear,
}

impl Flow {
    fn load(w: &mut Weights, width: usize) -> Result<Flow> {
        let at = "flow_lm.flow_net";
        let mut times = Tensor::zeros(FLOW, DType::F32, &w.device)?;
        for (i, time) in [0f64, 1.0].into_iter().enumerate() {
            let at = format!("{at}.time_embed.{i}.mlp");
            let freqs = (w.get(&format!("flow_lm.flow_net.time_embed.{i}.freqs"), 128)? * time)?;
            let x = Tensor::cat(&[freqs.cos()?, freqs.sin()?], 0)?.unsqueeze(0)?;
            let x = w
                .linear(&format!("{at}.0"), 256, FLOW, true)?
                .on(&x)?
                .silu()?;
            let x = w
                .linear(&format!("{at}.2"), FLOW, FLOW, true)?
                .on(&x)?
                .squeeze(0)?;
            let alpha = w.get(&format!("{at}.3.alpha"), FLOW)?;
            let spread = match w.kind {
                Kind::Pocket => x.var(0)?,
                Kind::Phonon => x.sqr()?.mean(0)?,
            };
            let spread = f64::from(spread.to_scalar::<f32>()?) + 1e-5;
            times = (times + ((x * alpha)? * (0.5 / spread.sqrt()))?)?;
        }
        let blocks = (0..FLOW_BLOCKS)
            .map(|i| {
                let at = format!("{at}.res_blocks.{i}");
                Ok(FlowBlock {
                    norm: w.norm(&format!("{at}.in_ln"), FLOW, 1e-6)?,
                    first: w.linear(&format!("{at}.mlp.0"), FLOW, FLOW, true)?,
                    second: w.linear(&format!("{at}.mlp.2"), FLOW, FLOW, true)?,
                    shift: w.linear(&format!("{at}.adaLN_modulation.1"), FLOW, FLOW * 3, true)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Flow {
            said: w.linear(&format!("{at}.cond_embed"), width, FLOW, true)?,
            noise: w.linear(&format!("{at}.input_proj"), ROW, FLOW, true)?,
            times,
            blocks,
            last: w.linear(&format!("{at}.final_layer.linear"), FLOW, ROW, true)?,
            last_shift: w.linear(
                &format!("{at}.final_layer.adaLN_modulation.1"),
                FLOW,
                FLOW * 2,
                true,
            )?,
        })
    }

    fn row(&self, said: &Tensor, noise: &Tensor) -> candle_core::Result<Tensor> {
        let moved = |x: Tensor, by: &Tensor| {
            let shift = by.narrow(D::Minus1, 0, FLOW)?;
            let scale = by.narrow(D::Minus1, FLOW, FLOW)?;
            (&x + (&x * scale)?)? + shift
        };
        let y = self.said.on(said)?.broadcast_add(&self.times)?.silu()?;
        let mut x = self.noise.on(noise)?;
        for b in &self.blocks {
            let by = b.shift.on(&y)?;
            let h = moved(b.norm.forward(&x)?, &by)?;
            let h = b.second.on(&b.first.on(&h)?.silu()?)?;
            x = (x + (h * by.narrow(D::Minus1, FLOW * 2, FLOW)?)?)?;
        }
        let x = moved(
            LayerNorm::plain(1e-6).forward(&x)?,
            &self.last_shift.on(&y)?,
        )?;
        noise + self.last.on(&x)?
    }
}

/// A convolution that sees only what came before.
struct Conv {
    weight: Tensor,
    bias: Tensor,
}

impl Conv {
    fn load(w: &mut Weights, at: &str, from: usize, to: usize, size: usize) -> Result<Conv> {
        Ok(Conv {
            weight: w.get(&format!("{at}.weight"), (to, from, size))?,
            bias: w.get(&format!("{at}.bias"), (1, to, 1))?,
        })
    }

    fn on(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        let before = self.weight.dim(2)? - 1;
        x.pad_with_zeros(2, before, 0)?
            .conv1d(&self.weight, 0, 1, 1, 1)?
            .broadcast_add(&self.bias)
    }
}

/// A step up in rate (`times`), then a small block that adds to it.
struct Up {
    weight: Tensor,
    bias: Tensor,
    times: usize,
    first: Conv,
    second: Conv,
}

impl Up {
    fn load(w: &mut Weights, at: usize, from: usize, times: usize) -> Result<Up> {
        let to = from / 2;
        let m = "mimi.decoder.model";
        let block = format!("{m}.{}.block", at + 1);
        Ok(Up {
            weight: w.get(&format!("{m}.{at}.convtr.weight"), (from, to, times * 2))?,
            bias: w.get(&format!("{m}.{at}.convtr.bias"), (1, to, 1))?,
            times,
            first: Conv::load(w, &format!("{block}.1.conv"), to, to / 2, 3)?,
            second: Conv::load(w, &format!("{block}.3.conv"), to / 2, to, 1)?,
        })
    }

    fn on(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        let long = x.dim(2)? * self.times;
        let x = x
            .elu(1.0)?
            .conv_transpose1d(&self.weight, 0, 0, self.times, 1, 1)?
            .narrow(2, 0, long)?
            .contiguous()?
            .broadcast_add(&self.bias)?;
        &x + self.second.on(&self.first.on(&x.elu(1.0)?)?.elu(1.0)?)?
    }
}

/// Kyutai's Mimi, only the half that makes sound: the same for every language.
pub struct Decoder {
    widen: Tensor,
    /// How each of the 512 numbers of a row is spread over the decoder's steps.
    spread: Vec<f32>,
    layers: Vec<Layer>,
    first: Conv,
    ups: Vec<Up>,
    last: Conv,
}

impl Decoder {
    pub fn load(file: &[u8], device: &Device) -> Result<Decoder> {
        let mut w = Weights::read(file, device)?;
        let w = &mut w;
        Ok(Decoder {
            widen: w
                .get("mimi.quantizer.output_proj.weight", (MIMI, ROW))?
                .t()?
                .contiguous()?,
            spread: w
                .by_name
                .remove("mimi.upsample.convtr.convtr.weight")
                .filter(|v| v.len() == MIMI * STEPS * 2)
                .ok_or_else(|| odd("mimi.upsample"))?,
            layers: (0..2)
                .map(|i| {
                    let at = format!("mimi.decoder_transformer.transformer.layers.{i}");
                    Layer::load(w, &at, MIMI, MIMI_HEADS, true)
                })
                .collect::<Result<_>>()?,
            first: Conv::load(w, "mimi.decoder.model.0.conv", MIMI, 512, 7)?,
            ups: vec![
                Up::load(w, 2, 512, 6)?,
                Up::load(w, 5, 256, 5)?,
                Up::load(w, 8, 128, 4)?,
            ],
            last: Conv::load(w, "mimi.decoder.model.11.conv", 64, 1, 3)?,
        })
    }

    /// Rows (time, 32) as samples.
    fn sound(&self, rows: &Tensor) -> Result<Vec<f32>> {
        let x = rows.matmul(&self.widen)?;
        let t = x.dim(0)?;
        let x = x.flatten_all()?.to_vec1::<f32>()?;
        // each number spread over two rows' worth of steps, by its own weights
        let long = t * STEPS;
        let mut up = vec![0f32; long * MIMI];
        for (at, row) in x.as_chunks::<MIMI>().0.iter().enumerate() {
            for step in 0..(STEPS * 2).min(long - at * STEPS) {
                let out = &mut up[(at * STEPS + step) * MIMI..][..MIMI];
                for (c, (o, v)) in out.iter_mut().zip(row).enumerate() {
                    *o += v * self.spread[c * STEPS * 2 + step];
                }
            }
        }
        let mut x = Tensor::from_vec(up, (1, long, MIMI), rows.device())?;
        for l in &self.layers {
            x = l.whole(&x, MIMI_BACK)?;
        }
        let mut x = self.first.on(&x.transpose(1, 2)?.contiguous()?)?;
        for u in &self.ups {
            x = u.on(&x)?;
        }
        let mut out = self
            .last
            .on(&x.elu(1.0)?)?
            .flatten_all()?
            .to_vec1::<f32>()?;
        // (its first samples are a small step, heard as a click)
        let soft = RATE / 200;
        for (i, s) in out.iter_mut().take(soft).enumerate() {
            *s *= i as f32 / (soft - 1) as f32;
        }
        Ok(out)
    }
}

/// A voice: what the transformer remembers after hearing it. It goes with one language's model.
pub struct Voice(Vec<Memory>);

impl Voice {
    pub fn read(file: &[u8], device: &Device) -> Result<Voice> {
        let mut r = Reader(file);
        if r.take(4)? != b"PKTV" {
            return Err(odd("a voice"));
        }
        let t = r.number()?;
        let mut part = || -> Result<Tensor> {
            let all = halves(r.take(t * WIDTH * 2)?);
            Ok(Tensor::from_vec(all, (1, t, WIDTH), device)?)
        };
        (0..LAYERS)
            .map(|_| {
                Ok((
                    split_heads(&part()?, WIDTH / HEAD)?,
                    split_heads(&part()?, WIDTH / HEAD)?,
                ))
            })
            .collect::<Result<_>>()
            .map(Voice)
    }
}

/// One language's model.
pub struct Pocket {
    kind: Kind,
    width: usize,
    /// What Phonon adds to every row: one person speaks, at the usual length.
    told: Option<Tensor>,
    words: Tensor,
    layers: Vec<Layer>,
    norm: LayerNorm,
    ended: Linear,
    row_in: Linear,
    start: Tensor,
    mean: Tensor,
    spread: Tensor,
    flow: Flow,
}

impl Pocket {
    pub fn load(file: &[u8], device: &Device) -> Result<Pocket> {
        let mut w = Weights::read(file, device)?;
        let words = w
            .by_name
            .remove("flow_lm.conditioner.embed.weight")
            .ok_or_else(|| odd("the words"))?;
        Pocket::of(w, words, WIDTH, None)
    }

    /// Phonon, whose table of words is a part of its own: rows of plain numbers.
    pub fn phonon(file: &[u8], words: &[u8], device: &Device) -> Result<Pocket> {
        let mut w = Weights::read(file, device)?;
        if w.kind != Kind::Phonon {
            return Err(odd("it isn't Phonon"));
        }
        let width = WIDTH / 2;
        let at = "flow_lm.condition_provider.conditioners";
        // one speaker is the second of its rows
        let people = w
            .get(&format!("{at}.num_speakers.embed.weight"), (32, 16))?
            .narrow(0, 1, 1)?;
        let people = w
            .linear(&format!("{at}.num_speakers.output_proj"), 16, width, false)?
            .on(&people)?;
        // (no longer or shorter than usual: the cosines of nothing are one, its sines nothing)
        let usual: Vec<f32> = (0..128).map(|i| f32::from(i < 64)).collect();
        let length = w
            .linear(
                &format!("{at}.duration_delta.output_proj"),
                128,
                width,
                false,
            )?
            .on(&Tensor::from_vec(usual, (1, 128), device)?)?;
        Pocket::of(w, floats(words), width, Some((people + length)?))
    }

    fn of(mut w: Weights, words: Vec<f32>, width: usize, told: Option<Tensor>) -> Result<Pocket> {
        let w = &mut w;
        let long = words.len() / width;
        Ok(Pocket {
            kind: w.kind,
            width,
            told,
            words: Tensor::from_vec(words, (long, width), &w.device)?,
            layers: (0..LAYERS)
                .map(|i| {
                    let at = format!("flow_lm.transformer.layers.{i}");
                    Layer::load(w, &at, width, width / HEAD, false)
                })
                .collect::<Result<_>>()?,
            norm: w.norm("flow_lm.out_norm", width, 1e-5)?,
            ended: w.linear("flow_lm.out_eos", width, 1, true)?,
            row_in: w.linear("flow_lm.input_linear", ROW, width, false)?,
            start: w.get("flow_lm.bos_emb", (1, ROW))?,
            mean: w.get("flow_lm.emb_mean", (1, ROW))?,
            spread: w.get("flow_lm.emb_std", (1, ROW))?,
            flow: Flow::load(w, width)?,
        })
    }

    /// Phonon's voice: rows as wide as the model, which it hears before the text.
    pub fn hear(&self, rows: &[u8]) -> Result<Voice> {
        let rows = floats(rows);
        if rows.is_empty() || !rows.len().is_multiple_of(self.width) {
            return Err(odd("a voice"));
        }
        let device = self.words.device();
        let shape = (rows.len() / self.width, self.width);
        let rows = Tensor::from_vec(rows, shape, device)?;
        let heads = self.width / HEAD;
        let none = Tensor::zeros((1, heads, 0, HEAD), DType::F32, device)?;
        let mut memory = vec![(none.clone(), none); self.layers.len()];
        self.think(&rows, &mut memory)?;
        Ok(Voice(memory))
    }

    fn think(&self, x: &Tensor, memory: &mut [Memory]) -> Result<Tensor> {
        let mut x = x.unsqueeze(0)?;
        for (l, m) in self.layers.iter().zip(memory) {
            x = l.next(&x, m)?;
        }
        let last = x.dim(1)? - 1;
        Ok(self.norm.forward(&x.narrow(1, last, 1)?.squeeze(0)?)?)
    }

    /// A sentence's word pieces read aloud by `voice`: samples at [`RATE`]. `after`: how many rows to go on for once
    /// it has ended. The same pieces always sound the same. `stop` is asked at every row.
    pub fn say(
        &self,
        decoder: &Decoder,
        voice: &Voice,
        pieces: &[u32],
        after: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<f32>> {
        let device = self.words.device();
        if pieces.is_empty() {
            return Ok(Vec::new());
        }
        let mut memory = voice.0.clone();
        let words = self.words.index_select(&Tensor::new(pieces, device)?, 0)?;
        self.think(&words, &mut memory)?;
        let most = ((pieces.len() as f64 / 3.0 + 2.0) * 12.5).ceil() as usize;
        let mut noise = Noise::of(pieces);
        let warmth = self.kind.warmth().sqrt();
        let mut row = self.start.clone();
        let mut rows = Vec::new();
        let mut end = None;
        for at in 0..most {
            if stop() {
                break;
            }
            let mut next = self.row_in.on(&row)?;
            if let Some(t) = &self.told {
                next = (next + t)?;
            }
            let said = self.think(&next, &mut memory)?;
            let ended = self.ended.on(&said)?.flatten_all()?.to_vec1::<f32>()?;
            if end.is_none()
                && at >= self.kind.least_rows()
                && ended.first().is_some_and(|e| *e > self.kind.ended())
            {
                end = Some(at);
            }
            if end.is_some_and(|e| at >= e + after) {
                break;
            }
            let n: Vec<f32> = (0..ROW).map(|_| (noise.next() * warmth) as f32).collect();
            row = self
                .flow
                .row(&said, &Tensor::from_vec(n, (1, ROW), device)?)?;
            rows.push(row.clone());
        }
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let rows = Tensor::cat(&rows, 0)?
            .broadcast_mul(&self.spread)?
            .broadcast_add(&self.mean)?;
        decoder.sound(&rows)
    }
}

/// Normally spread numbers, the same ones for the same text.
struct Noise {
    state: u64,
    spare: Option<f64>,
}

impl Noise {
    fn of(pieces: &[u32]) -> Noise {
        let state = pieces.iter().fold(0x9E37_79B9_7F4A_7C15, |h: u64, p| {
            (h ^ u64::from(*p)).wrapping_mul(0x0100_0000_01B3)
        });
        Noise { state, spare: None }
    }

    /// Between 0 (never) and 1.
    fn even(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 + f64::MIN_POSITIVE
    }

    fn next(&mut self) -> f64 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let far = (-2.0 * self.even().ln()).sqrt();
        let turn = std::f64::consts::TAU * self.even();
        self.spare = Some(far * turn.sin());
        far * turn.cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_read_both_ways_they_are_kept() {
        let mut f = b"PKTW\x02\0\0\0".to_vec();
        f.extend(b"\x01\0\0\0a\x01\0\0\0\x02\0\0\0\x80\x3f\0\x40"); // 1.0, 2.0
        f.extend(b"\x01\0\0\0b\x02\0\0\0\x04\0\0\0\x02\0\0\0");
        f.extend(0.5f32.to_le_bytes());
        f.extend(2f32.to_le_bytes());
        f.extend([1u8, 255, 3, 4]);
        let w = Weights::read(&f, &Device::Cpu).map(|w| w.by_name);
        let w = w.unwrap_or_default();
        assert_eq!(w.get("a"), Some(&vec![1.0, 2.0]));
        assert_eq!(w.get("b"), Some(&vec![0.5, -0.5, 6.0, 8.0]));
        assert!(Weights::read(&f[..f.len() - 1], &Device::Cpu).is_err());
    }

    #[test]
    fn looking_back_in_pieces_is_the_same_as_all_at_once() -> Result<()> {
        let d = Device::Cpu;
        let make = |seed: u32| {
            let mut n = Noise::of(&[seed]);
            let v: Vec<f32> = (0..2 * 23 * 4).map(|_| n.next() as f32).collect();
            Tensor::from_vec(v, (1, 2, 23, 4), &d)
        };
        let (q, k, v) = (make(1)?, make(2)?, make(3)?);
        let all = attend(&q, &k, &v, 0, 0, 5)?;
        let part = attend(
            &q.narrow(2, 10, 5)?.contiguous()?,
            &k.narrow(2, 6, 9)?.contiguous()?,
            &v.narrow(2, 6, 9)?.contiguous()?,
            10,
            6,
            5,
        )?;
        let far = (all.narrow(2, 10, 5)? - part)?
            .abs()?
            .max_all()?
            .to_scalar::<f32>()?;
        assert!(far < 1e-6, "{far}");
        Ok(())
    }

    #[test]
    fn noise_is_normal_and_the_same_each_time() {
        let mut a = Noise::of(&[5, 6]);
        let v: Vec<f64> = (0..20_000).map(|_| a.next()).collect();
        let mean = v.iter().sum::<f64>() / 20_000.0;
        let var = v.iter().map(|x| x * x).sum::<f64>() / 20_000.0;
        assert!(
            mean.abs() < 0.03 && (var - 1.0).abs() < 0.05,
            "{mean} {var}"
        );
        assert_eq!(Noise::of(&[5, 6]).next(), v[0]);
    }
}
