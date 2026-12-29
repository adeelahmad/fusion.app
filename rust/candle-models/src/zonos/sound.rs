//! Rows of codes in, sound out (Zyphra's ZAC-1): what the codes stand for is added up, five small transformers make
//! sixteen steps of each row, and two readings of the result as a spectrum (one sharp in time, one in pitch) are mixed
//! into sound.

use std::path::Path;
use std::sync::Arc;

use candle_core::{Device, IndexOp, Tensor};
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner};

use super::{CODES, EACH, File, Linear, RATE, dot, odd};
use crate::layers::{LayerNorm, attend_to, merge_heads, split_heads};
use crate::{Error, Result};

/// The samples a row of codes becomes.
pub(crate) const ROW: usize = RATE / 15;
const LATENT: usize = 1024;
const MEANING: usize = 768;
const HEAD: usize = 64;
/// How far back each transformer looks, in its own steps.
const BACK: [usize; 5] = [150, 300, 480, 480, 480];
/// The steps it works out at once: with more, what they look at takes gigabytes for a long text.
const AT_ONCE: usize = 256;
/// The samples between two spectra, and how long a stretch each reading of them covers.
const HOP: usize = 184;
const LONG: [usize; 2] = [736, 2208];
const LOUDEST: f32 = 4.605_170_2;
const MIX: usize = 127;
/// Its own rate is 44,160 a second: 736 samples of it are 735 of ours.
const FROM: usize = 736;
const TO: usize = 735;
const AROUND: usize = 17;
/// What keeps loud speech from clipping: 3 dB less, and a soft bend above -1 dB.
const QUIETER: f32 = 0.707_945_8;
const KNEE: f32 = 0.891_250_9;

/// A network over each step and the six before it.
struct Blend {
    near: Tensor,
    near_bias: Tensor,
    norm: LayerNorm,
    up: Linear,
    up_bias: Tensor,
    down: Linear,
    down_bias: Tensor,
}

impl Blend {
    fn load(f: &mut File, name: &str) -> Result<Blend> {
        Ok(Blend {
            near: f.tensor(&format!("{name}.dw.weight"))?.unsqueeze(1)?,
            near_bias: f.tensor(&format!("{name}.dw.bias"))?,
            norm: norm(f, &format!("{name}.norm"), 1e-6)?,
            up: f.linear(&format!("{name}.pw1.weight"))?,
            up_bias: f.tensor(&format!("{name}.pw1.bias"))?,
            down: f.linear(&format!("{name}.pw2.weight"))?,
            down_bias: f.tensor(&format!("{name}.pw2.bias"))?,
        })
    }

    /// `x` as (steps, width).
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let wide = x.dim(1)?;
        let y = x
            .t()?
            .contiguous()?
            .unsqueeze(0)?
            .pad_with_zeros(2, 6, 0)?
            .conv1d(&self.near, 0, 1, 1, wide)?
            .squeeze(0)?
            .t()?
            .contiguous()?
            .broadcast_add(&self.near_bias)?;
        let y = self.up.forward(&self.norm.forward(&y)?)?;
        let y = y.broadcast_add(&self.up_bias)?.gelu_erf()?;
        let y = self.down.forward(&y)?.broadcast_add(&self.down_bias)?;
        Ok((x + y)?)
    }
}

fn norm(f: &mut File, name: &str, eps: f64) -> Result<LayerNorm> {
    Ok(LayerNorm::of(
        f.tensor(&format!("{name}.weight"))?,
        f.tensor(&format!("{name}.bias"))?,
        eps,
    ))
}

struct Layer {
    norm1: LayerNorm,
    all: Linear,
    out: Linear,
    scale1: Tensor,
    norm2: LayerNorm,
    up: Linear,
    down: Linear,
    scale2: Tensor,
}

impl Layer {
    fn load(f: &mut File, name: &str) -> Result<Layer> {
        Ok(Layer {
            norm1: norm(f, &format!("{name}.norm1"), 1e-5)?,
            all: f.linear(&format!("{name}.qkv.weight"))?,
            out: f.linear(&format!("{name}.wo.weight"))?,
            scale1: f.tensor(&format!("{name}.attn_scale"))?,
            norm2: norm(f, &format!("{name}.norm2"), 1e-5)?,
            up: f.linear(&format!("{name}.ffn1.weight"))?,
            down: f.linear(&format!("{name}.ffn2.weight"))?,
            scale2: f.tensor(&format!("{name}.ffn_scale"))?,
        })
    }

    fn forward(&self, x: &Tensor, turns: &(Tensor, Tensor), back: usize) -> Result<Tensor> {
        let (n, wide) = x.dims2()?;
        let heads = wide / HEAD;
        let all = self
            .all
            .forward(&self.norm1.forward(x)?)?
            .reshape((1, n, 3 * wide))?;
        let part = |i: usize| -> Result<Tensor> {
            Ok(split_heads(
                &all.narrow(2, i * wide, wide)?.contiguous()?,
                heads,
            )?)
        };
        let (q, k, v) = (turn(&part(0)?, turns)?, turn(&part(1)?, turns)?, part(2)?);
        let mut seen = Vec::new();
        for from in (0..n).step_by(AT_ONCE) {
            let to = (from + AT_ONCE).min(n);
            let first = (from + 1).saturating_sub(back);
            let hidden: Vec<f32> = (from..to)
                .flat_map(|q| {
                    (first..to).map(move |k| {
                        if k <= q && k + back > q {
                            0.0
                        } else {
                            f32::NEG_INFINITY
                        }
                    })
                })
                .collect();
            let hidden = Tensor::from_vec(hidden, (to - from, to - first), &Device::Cpu)?;
            seen.push(attend_to(
                &q.narrow(2, from, to - from)?.contiguous()?,
                &k.narrow(2, first, to - first)?.contiguous()?,
                &v.narrow(2, first, to - first)?.contiguous()?,
                1.0 / (HEAD as f64).sqrt(),
                &hidden,
            )?);
        }
        let seen = merge_heads(&Tensor::cat(&seen, 2)?)?.squeeze(0)?;
        let x = (x + self.out.forward(&seen)?.broadcast_mul(&self.scale1)?)?;
        let y = self.up.forward(&self.norm2.forward(&x)?)?.gelu_erf()?;
        Ok((&x + self.down.forward(&y)?.broadcast_mul(&self.scale2)?)?)
    }
}

/// How each step's numbers are turned: (steps, half a head) of cosines and of sines.
fn turns(steps: usize) -> Result<(Tensor, Tensor)> {
    let half = HEAD / 2;
    let angles: Vec<f32> = (0..steps)
        .flat_map(|t| {
            (0..half).map(move |i| t as f32 / 10_000f32.powf(2.0 * i as f32 / HEAD as f32))
        })
        .collect();
    let a = Tensor::from_vec(angles, (steps, half), &Device::Cpu)?;
    Ok((a.cos()?, a.sin()?))
}

/// (1, heads, steps, head) turned, neighbours in pairs.
fn turn(x: &Tensor, (cos, sin): &(Tensor, Tensor)) -> Result<Tensor> {
    let (b, h, n, d) = x.dims4()?;
    let pairs = x.reshape((b, h, n, d / 2, 2))?;
    let (one, two) = (pairs.i((.., .., .., .., 0))?, pairs.i((.., .., .., .., 1))?);
    let (cos, sin) = (cos.narrow(0, 0, n)?, sin.narrow(0, 0, n)?);
    let a = (one.broadcast_mul(&cos)? - two.broadcast_mul(&sin)?)?;
    let b2 = (one.broadcast_mul(&sin)? + two.broadcast_mul(&cos)?)?;
    Ok(Tensor::stack(&[a, b2], 4)?.reshape((b, h, n, d))?)
}

struct Stage {
    into: Linear,
    layers: [Layer; 2],
    out: Option<Linear>,
}

/// One reading of the steps as spectra.
struct Reading {
    out: Linear,
    bias: Tensor,
    window: Vec<f32>,
    back: Arc<dyn ComplexToReal<f32>>,
}

/// What turns codes into sound.
pub struct Sound {
    meaning: Tensor,
    meaning_bias: Tensor,
    blends: Vec<Blend>,
    blend_out: Linear,
    blend_bias: Tensor,
    rest: Vec<Tensor>,
    rest_bias: Tensor,
    stages: Vec<Stage>,
    head: Vec<Blend>,
    norm: LayerNorm,
    readings: Vec<Reading>,
    mix: Vec<f32>,
    rate: Vec<f32>,
}

impl Sound {
    pub fn load(path: &Path) -> Result<Sound> {
        let mut file = File::open(path)?;
        let f = &mut file;
        let mut fft = RealFftPlanner::<f32>::new();
        let sound = Sound {
            meaning: f.tensor("sem.table")?,
            meaning_bias: f.tensor("sem.bias")?,
            blends: (0..4)
                .map(|i| Blend::load(f, &format!("sem_head.{i}")))
                .collect::<Result<_>>()?,
            blend_out: f.linear("sem_head.out.weight")?,
            blend_bias: f.tensor("sem_head.out.bias")?,
            rest: (0..CODES - 1)
                .map(|i| f.tensor(&format!("res.{i}.table")))
                .collect::<Result<_>>()?,
            rest_bias: f.tensor("res.bias")?,
            stages: (0..BACK.len())
                .map(|i| {
                    let out = format!("stage.{i}.out.weight");
                    Ok(Stage {
                        into: f.linear(&format!("stage.{i}.in.weight"))?,
                        layers: [
                            Layer::load(f, &format!("stage.{i}.l0"))?,
                            Layer::load(f, &format!("stage.{i}.l1"))?,
                        ],
                        out: if f.has(&out) {
                            Some(f.linear(&out)?)
                        } else {
                            None
                        },
                    })
                })
                .collect::<Result<_>>()?,
            head: (0..8)
                .map(|i| Blend::load(f, &format!("head.{i}")))
                .collect::<Result<_>>()?,
            norm: norm(f, "head.norm", 1e-6)?,
            readings: (0..LONG.len())
                .map(|i| {
                    Ok(Reading {
                        out: f.linear(&format!("head.out.{i}.weight"))?,
                        bias: f.tensor(&format!("head.out.{i}.bias"))?,
                        window: f.numbers(&format!("head.window.{i}"))?,
                        back: fft.plan_fft_inverse(LONG[i]),
                    })
                })
                .collect::<Result<_>>()?,
            mix: f.numbers("head.mixer.weight")?,
            rate: f.numbers("resample.kernel")?,
        };
        let long = |(r, n): (&Reading, usize)| r.window.len() == n && r.out.to == n + 2;
        if sound.meaning.dims() != [EACH, MEANING]
            || sound.rest.iter().any(|t| t.dims() != [EACH, LATENT])
            || !sound.readings.iter().zip(LONG).all(long)
            || sound.mix.len() != LONG.len() * MIX
            || sound.rate.len() != TO * (FROM + 2 * AROUND)
        {
            return Err(odd("the parts of the decoder"));
        }
        Ok(sound)
    }

    /// The sound of `rows`, at [`RATE`] samples a second.
    pub fn play(&self, rows: &[[u32; CODES]]) -> Result<Vec<f32>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if rows.iter().flatten().any(|c| *c as usize >= EACH) {
            return Err(Error("the voice made a code that has no sound".into()));
        }
        let looked = |table: &Tensor, i: usize| -> Result<Tensor> {
            let ids: Vec<u32> = rows.iter().map(|r| r[i]).collect();
            Ok(table.index_select(&Tensor::new(ids, &Device::Cpu)?, 0)?)
        };
        let mut x = looked(&self.meaning, 0)?.broadcast_add(&self.meaning_bias)?;
        for b in &self.blends {
            x = b.forward(&x)?;
        }
        x = self
            .blend_out
            .forward(&x)?
            .broadcast_add(&self.blend_bias)?;
        for (i, table) in self.rest.iter().enumerate() {
            x = (x + looked(table, i + 1)?)?;
        }
        x = x.broadcast_add(&self.rest_bias)?;
        let turns = turns(rows.len() * 16)?;
        for (stage, back) in self.stages.iter().zip(BACK) {
            x = stage.into.forward(&x)?;
            for l in &stage.layers {
                x = l.forward(&x, &turns, back)?;
            }
            if let Some(out) = &stage.out {
                // each step becomes two
                let (n, wide) = x.dims2()?;
                x = out
                    .forward(&x)?
                    .reshape((n, wide / 2, 2))?
                    .transpose(1, 2)?
                    .contiguous()?
                    .reshape((2 * n, wide / 2))?;
            }
        }
        for b in &self.head {
            x = b.forward(&x)?;
        }
        x = self.norm.forward(&x)?;
        let read: Vec<Vec<f32>> = self
            .readings
            .iter()
            .map(|r| r.sound(&x))
            .collect::<Result<_>>()?;
        let mut out = self.at_our_rate(&self.mixed(&read));
        out.truncate(rows.len() * ROW);
        for v in &mut out {
            *v *= QUIETER;
            let loud = v.abs();
            if loud > KNEE {
                let room = 1.0 - KNEE;
                *v = v.signum() * (KNEE + room * ((loud - KNEE) / room).tanh());
            }
        }
        Ok(out)
    }

    /// The readings through one filter each, added up.
    fn mixed(&self, read: &[Vec<f32>]) -> Vec<f32> {
        let long = read.first().map_or(0, Vec::len);
        let mut out = vec![0.0; long];
        for (x, by) in read.iter().zip(self.mix.as_chunks::<MIX>().0) {
            let half = MIX / 2;
            let mut padded = vec![0.0; long + 2 * half];
            padded[half..half + long].copy_from_slice(x);
            for (o, w) in out.iter_mut().zip(padded.windows(MIX)) {
                *o += dot(w, by);
            }
        }
        out
    }

    fn at_our_rate(&self, x: &[f32]) -> Vec<f32> {
        let long = (x.len() * TO).div_ceil(FROM);
        let mut padded = vec![0.0; x.len() + 2 * AROUND + 2 * FROM];
        padded[AROUND..AROUND + x.len()].copy_from_slice(x);
        let span = FROM + 2 * AROUND;
        (0..long)
            .map(|i| {
                let at = i / TO * FROM;
                let by = &self.rate[i % TO * span..(i % TO + 1) * span];
                dot(&padded[at..at + span], by)
            })
            .collect()
    }
}

impl Reading {
    /// The steps as spectra, each turned back into its stretch of sound, and the stretches laid over each other.
    fn sound(&self, x: &Tensor) -> Result<Vec<f32>> {
        let n = x.dim(0)?;
        let long = self.window.len();
        let bins = long / 2 + 1;
        let read: Vec<f32> = self
            .out
            .forward(x)?
            .broadcast_add(&self.bias)?
            .flatten_all()?
            .to_vec1()?;
        let mut sum = vec![0.0; n * HOP + long];
        let mut under = vec![0.0; n * HOP + long];
        let mut bent = self.back.make_input_vec();
        let mut flat = self.back.make_output_vec();
        for (t, row) in read.chunks_exact(2 * bins).enumerate() {
            let (loud, phase) = row.split_at(bins);
            for ((b, l), p) in bent.iter_mut().zip(loud).zip(phase) {
                *b = Complex::from_polar(l.min(LOUDEST).exp(), *p);
            }
            // (the lowest and highest have no phase)
            bent[0].im = 0.0;
            bent[bins - 1].im = 0.0;
            self.back
                .process(&mut bent, &mut flat)
                .map_err(|e| Error(format!("the voice's sound couldn't be made: {e}")))?;
            for (i, (v, w)) in flat.iter().zip(&self.window).enumerate() {
                sum[t * HOP + i] += v * w / long as f32;
                under[t * HOP + i] += w * w;
            }
        }
        Ok(sum[long / 2..]
            .iter()
            .zip(&under[long / 2..])
            .take(n * HOP)
            .map(|(s, u)| s / u.max(1e-11))
            .collect())
    }
}
