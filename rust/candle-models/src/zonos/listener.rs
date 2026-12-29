//! A recording of one person in, the 192 numbers their voice is out: what [`super::Talker`] speaks in.
//!
//! The recording as a picture (80 pitches, a hundred columns a second) goes through fourteen blocks, each a few small
//! picture filters and a look along the time; what the four groups of blocks saw is mixed and averaged over the time.

use std::path::Path;

use candle_core::{D, Device, Tensor};
use realfft::RealFftPlanner;

use super::{File, VOICE, dot, odd};
use crate::layers::{LayerNorm, attend, merge_heads, split_heads};
use crate::{Error, Result};

/// The samples a second it hears.
pub const HEARS: usize = 16_000;
/// The most of a recording it listens to: a minute.
const MOST: usize = 60 * HEARS;
const FRAME: usize = 400;
const STEP: usize = 160;
const FFT: usize = 512;
const PITCHES: usize = 80;
const WIDE: usize = 2560;
const HIDDEN: usize = 64;
const HEADS: usize = 4;
const NETS: usize = 4;
const NEAR: usize = 113;
/// Each group of blocks: how many, the filters in each, and by how much its first block shrinks the pitches (the
/// others then shrink the time, and stretch it back).
const GROUPS: [(usize, usize, usize); 4] = [(2, 3, 1), (4, 3, 2), (5, 3, 2), (3, 2, 2)];

/// A weight and what's added after it.
struct Full {
    by: Tensor,
    add: Tensor,
}

impl Full {
    fn load(f: &mut File, name: &str) -> Result<Full> {
        let by = f.tensor(&format!("{name}.weight"))?;
        // (a filter one wide and one high is the same thing, kept with two sizes more)
        let (to, from) = (by.dim(0)?, by.dim(1)?);
        Ok(Full {
            by: by.reshape((to, from))?.t()?.contiguous()?,
            add: f.tensor(&format!("{name}.bias"))?,
        })
    }

    /// `x` as (rows, from).
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        Ok(x.matmul(&self.by)?.broadcast_add(&self.add)?)
    }
}

/// Numbers for each channel to be multiplied by and moved by.
struct Even {
    by: Tensor,
    add: Tensor,
}

impl Even {
    fn load(f: &mut File, name: &str) -> Result<Even> {
        Ok(Even {
            by: f.tensor(&format!("{name}.scale"))?,
            add: f.tensor(&format!("{name}.shift"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        Ok(x.broadcast_mul(&self.by)?.broadcast_add(&self.add)?)
    }
}

/// A step over a picture's channels alone: each that comes out is a mix of those that come in, moved, and stretched
/// and moved again.
struct Mix {
    by: Tensor,
    /// For each channel: what it's multiplied by, and what's added.
    even: Vec<(f32, f32)>,
}

impl Mix {
    /// The mix `name`, its own part to add if it has one, and the numbers `even` after it.
    fn load(f: &mut File, name: &str, even: &str) -> Result<Mix> {
        let by = f.tensor(&format!("{name}.weight"))?;
        let by = by.reshape((by.dim(0)?, by.dim(1)?))?;
        let add = format!("{name}.bias");
        let add = if f.has(&add) {
            f.numbers(&add)?
        } else {
            vec![0.0; by.dim(0)?]
        };
        let scale = f.numbers(&format!("{even}.scale"))?;
        let shift = f.numbers(&format!("{even}.shift"))?;
        Ok(Mix {
            by,
            even: scale
                .iter()
                .zip(&add)
                .zip(shift)
                .map(|((s, a), b)| (*s, a * s + b))
                .collect(),
        })
    }

    fn forward(&self, p: Picture) -> Result<Picture> {
        let x = Tensor::from_vec(p.x, (p.channels, p.high * p.long), &Device::Cpu)?;
        let x = self.by.matmul(&x)?.flatten_all()?.to_vec1()?;
        Ok(evened(
            Picture {
                x,
                channels: self.even.len(),
                high: p.high,
                long: p.long,
            },
            &self.even,
        ))
    }
}

fn evened(mut p: Picture, even: &[(f32, f32)]) -> Picture {
    for (c, (by, add)) in p.x.chunks_exact_mut(p.high * p.long).zip(even) {
        c.iter_mut().for_each(|v| *v = *v * by + add);
    }
    p
}

fn lit(mut p: Picture) -> Picture {
    p.x.iter_mut().for_each(|v| *v = v.max(0.0));
    p
}

/// A picture: channels, each `high` rows of `long` numbers.
struct Picture {
    x: Vec<f32>,
    channels: usize,
    high: usize,
    long: usize,
}

impl Picture {
    /// (time, pitch then channel).
    fn flat(&self) -> Result<Tensor> {
        let x = Tensor::from_slice(&self.x, (self.channels, self.high, self.long), &Device::Cpu)?;
        Ok(x.permute((2, 1, 0))?
            .contiguous()?
            .reshape((self.long, self.high * self.channels))?)
    }

    fn unflat(x: &Tensor, high: usize) -> Result<Picture> {
        let (long, wide) = x.dims2()?;
        let channels = wide / high;
        let x = x
            .reshape((long, high, channels))?
            .permute((2, 1, 0))?
            .contiguous()?;
        Ok(Picture {
            x: x.flatten_all()?.to_vec1()?,
            channels,
            high,
            long,
        })
    }

    /// Every `up`th row and every `along`th number.
    fn fewer(&self, up: usize, along: usize) -> Picture {
        if up * along == 1 {
            return Picture {
                x: self.x.clone(),
                ..*self
            };
        }
        let x = self
            .x
            .chunks_exact(self.high * self.long)
            .flat_map(|c| c.chunks_exact(self.long).step_by(up))
            .flat_map(|r| r.iter().step_by(along).copied())
            .collect();
        Picture {
            x,
            channels: self.channels,
            high: self.high.div_ceil(up),
            long: self.long.div_ceil(along),
        }
    }
}

/// A filter three by three. Each of its channels sees `see.len()` of the channels that come in.
struct Filter {
    see: Vec<Vec<f32>>,
}

impl Filter {
    fn load(f: &mut File, name: &str) -> Result<Filter> {
        let mut see = Vec::new();
        while f.has(&format!("{name}.w{}", see.len())) {
            see.push(f.numbers(&format!("{name}.w{}", see.len()))?);
        }
        if see.is_empty() {
            return Err(odd(name));
        }
        Ok(Filter { see })
    }

    fn forward(&self, p: &Picture, up: usize, along: usize) -> Result<Picture> {
        let sees = self.see.len();
        let channels = self.see[0].len() / 9;
        let groups = p.channels / sees;
        if groups == 0 || !channels.is_multiple_of(groups) {
            return Err(odd("a filter"));
        }
        let each = channels / groups;
        let (high, long) = (p.high.div_ceil(up), p.long.div_ceil(along));
        let mut x = vec![0.0; channels * high * long];
        // (the channels don't need each other, so the computer's cores share them)
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let share = channels.div_ceil(cores);
        std::thread::scope(|s| {
            for (i, some) in x.chunks_mut(share * high * long).enumerate() {
                s.spawn(move || {
                    // a row with a zero at both ends
                    let mut row = vec![0.0; p.long + 2];
                    for (c, out) in some.chunks_exact_mut(high * long).enumerate() {
                        self.channel(p, i * share + c, each, (up, along), &mut row, out);
                    }
                });
            }
        });
        Ok(Picture {
            x,
            channels,
            high,
            long,
        })
    }

    /// Channel `c` of what comes out, `each` of which see the same channels of `p`.
    fn channel(
        &self,
        p: &Picture,
        c: usize,
        each: usize,
        (up, along): (usize, usize),
        row: &mut [f32],
        out: &mut [f32],
    ) {
        let (sees, long) = (self.see.len(), p.long.div_ceil(along));
        for (s, by) in self.see.iter().enumerate() {
            let from = &p.x[(c / each * sees + s) * p.high * p.long..][..p.high * p.long];
            let by = &by[c * 9..(c + 1) * 9];
            for (h, out) in out.chunks_exact_mut(long).enumerate() {
                for (k, by) in by.as_chunks::<3>().0.iter().enumerate() {
                    let Some(at) = (h * up + k).checked_sub(1).filter(|at| *at < p.high) else {
                        continue;
                    };
                    row[1..=p.long].copy_from_slice(&from[at * p.long..(at + 1) * p.long]);
                    if along > 1 {
                        for (o, w) in out.iter_mut().zip(row.windows(3).step_by(along)) {
                            *o += w[0] * by[0] + w[1] * by[1] + w[2] * by[2];
                        }
                        continue;
                    }
                    let near = row.iter().zip(&row[1..]).zip(&row[2..]);
                    for (o, ((a, b), c)) in out.iter_mut().zip(near) {
                        *o += a * by[0] + b * by[1] + c * by[2];
                    }
                }
            }
        }
    }
}

/// Two filters over a picture, added to what came in.
struct Filters {
    one: Filter,
    one_mix: Mix,
    two: Filter,
    two_mix: Mix,
    past: Option<Mix>,
}

impl Filters {
    fn load(f: &mut File, name: &str) -> Result<Filters> {
        let part = |p: &str| format!("{name}.{p}");
        Ok(Filters {
            one: Filter::load(f, &part("conv1"))?,
            one_mix: Mix::load(f, &part("pw1"), &part("bn1"))?,
            two: Filter::load(f, &part("conv2"))?,
            two_mix: Mix::load(f, &part("pw2"), &part("bn2"))?,
            past: if f.has(&part("sc.weight")) {
                Some(Mix::load(f, &part("sc"), &part("sc.bn"))?)
            } else {
                None
            },
        })
    }

    fn forward(&self, p: &Picture, up: usize, along: usize) -> Result<Picture> {
        let y = lit(self.one_mix.forward(self.one.forward(p, up, along)?)?);
        let mut y = lit(self.two_mix.forward(self.two.forward(&y, 1, 1)?)?);
        let past = p.fewer(up, along);
        let past = match &self.past {
            Some(m) => m.forward(past)?,
            None => past,
        };
        if past.x.len() != y.x.len() {
            return Err(odd("a block's filters"));
        }
        y.x.iter_mut().zip(&past.x).for_each(|(y, p)| *y += p);
        Ok(y)
    }
}

struct Block {
    filters: Vec<Filters>,
    fewer: Option<Mix>,
    into: Full,
    into_norm: LayerNorm,
    near: Vec<f32>,
    near_bias: Tensor,
    near_even: Even,
    near_mix: Full,
    q: Full,
    k: Full,
    v: Full,
    o: Full,
    norm1: LayerNorm,
    route: Tensor,
    nets: Tensor,
    nets_out: Full,
    norm2: LayerNorm,
    out: Full,
    up: usize,
    along: usize,
}

impl Block {
    fn load(f: &mut File, name: &str, filters: usize, up: usize, along: usize) -> Result<Block> {
        let norm = |f: &mut File, part: &str| -> Result<LayerNorm> {
            Ok(LayerNorm::of(
                f.tensor(&format!("{name}.{part}.weight"))?,
                f.tensor(&format!("{name}.{part}.bias"))?,
                1e-6,
            ))
        };
        let full = |f: &mut File, part: &str| Full::load(f, &format!("{name}.{part}"));
        Ok(Block {
            filters: (0..filters)
                .map(|i| Filters::load(f, &format!("{name}.cnn.{i}")))
                .collect::<Result<_>>()?,
            fewer: if f.has(&format!("{name}.reduce.weight")) {
                Some(Mix::load(
                    f,
                    &format!("{name}.reduce"),
                    &format!("{name}.reduce.bn"),
                )?)
            } else {
                None
            },
            into: full(f, "rproj")?,
            into_norm: norm(f, "rproj.ln")?,
            near: f.numbers(&format!("{name}.pos.dw.weight"))?,
            near_bias: f.tensor(&format!("{name}.pos.dw.bias"))?,
            near_even: Even::load(f, &format!("{name}.pos.bn"))?,
            near_mix: full(f, "pos.pw")?,
            q: full(f, "attn.q")?,
            k: full(f, "attn.k")?,
            v: full(f, "attn.v")?,
            o: full(f, "attn.o")?,
            norm1: norm(f, "ln1")?,
            route: f.tensor(&format!("{name}.moe.gate.weight"))?.t()?,
            nets: f.tensor(&format!("{name}.moe.experts.weight"))?.t()?,
            nets_out: full(f, "ffn_out")?,
            norm2: norm(f, "ln2")?,
            out: full(f, "eproj")?,
            up,
            along,
        })
    }

    /// What's around each moment, a second or so.
    fn around(&self, h: &Tensor) -> Result<Tensor> {
        let n = h.dim(0)?;
        let x: Vec<f32> = h.t()?.contiguous()?.flatten_all()?.to_vec1()?;
        let mut out = Vec::with_capacity(x.len());
        for (x, by) in x.chunks_exact(n).zip(self.near.as_chunks::<NEAR>().0) {
            let mut row = vec![0.0; n + NEAR - 1];
            row[NEAR / 2..NEAR / 2 + n].copy_from_slice(x);
            out.extend(row.windows(NEAR).map(|w| dot(w, by)));
        }
        let y = Tensor::from_vec(out, (HIDDEN, n), &Device::Cpu)?
            .t()?
            .contiguous()?
            .broadcast_add(&self.near_bias)?;
        self.near_mix
            .forward(&self.near_even.forward(&y)?.gelu_erf()?)
    }

    fn look(&self, h: &Tensor) -> Result<Tensor> {
        let part = |by: &Full| -> Result<Tensor> {
            Ok(split_heads(&by.forward(h)?.unsqueeze(0)?, HEADS)?)
        };
        let scale = 1.0 / ((HIDDEN / HEADS) as f64).sqrt();
        let seen = attend(&part(&self.q)?, &part(&self.k)?, &part(&self.v)?, scale)?;
        self.o.forward(&merge_heads(&seen)?.squeeze(0)?)
    }

    fn think(&self, h: &Tensor) -> Result<Tensor> {
        let n = h.dim(0)?;
        let share = candle_nn::ops::softmax_last_dim(&h.matmul(&self.route)?)?;
        let each = h
            .matmul(&self.nets)?
            .gelu()?
            .reshape((n, NETS, HIDDEN))?
            .broadcast_mul(&share.unsqueeze(2)?)?;
        self.nets_out.forward(&each.sum(1)?.gelu()?)
    }

    fn forward(&self, p: &Picture, flat: &Tensor) -> Result<(Picture, Tensor)> {
        let mut y = None;
        for (i, f) in self.filters.iter().enumerate() {
            let (up, along) = if i == 0 {
                (self.up, self.along)
            } else {
                (1, 1)
            };
            y = Some(f.forward(y.as_ref().unwrap_or(p), up, along)?);
        }
        let mut y = y.ok_or_else(|| odd("a block"))?;
        if let Some(m) = &self.fewer {
            y = m.forward(y)?;
        }
        let x = y.flat()?;
        let h = self.into_norm.forward(&self.into.forward(&x)?)?;
        let h = (&h + self.around(&h)?)?;
        let h = self.norm1.forward(&(&h + self.look(&h)?)?)?;
        let h = self.norm2.forward(&(&h + self.think(&h)?)?)?;
        let mut e = (self.out.forward(&h)? + x)?;
        if self.along > 1 {
            // each moment again, until there are as many as came in
            let ids: Vec<u32> = (0..p.long).map(|t| (t / self.along) as u32).collect();
            e = e.index_select(&Tensor::new(ids, &Device::Cpu)?, 0)?;
        }
        let e = (e + flat)?;
        Ok((Picture::unflat(&e, y.high)?, e))
    }
}

/// What tells one voice from another.
pub struct Listener {
    window: Vec<f32>,
    pitches: Vec<f32>,
    first: Filter,
    first_even: Vec<(f32, f32)>,
    groups: Vec<Vec<Block>>,
    blend: Tensor,
    ask: Full,
    answer: Full,
    even: Even,
    out: Tensor,
}

impl Listener {
    pub fn load(path: &Path) -> Result<Listener> {
        let mut file = File::open(path)?;
        let f = &mut file;
        let l = Listener {
            window: f.numbers("frontend.window")?,
            pitches: f.numbers("frontend.mel_banks")?,
            first: Filter {
                see: vec![f.numbers("fe.head.conv.weight")?],
            },
            first_even: {
                let add = f.numbers("fe.head.conv.bias")?;
                let shift = f.numbers("fe.head.bn.shift")?;
                f.numbers("fe.head.bn.scale")?
                    .iter()
                    .zip(add.iter().zip(shift))
                    .map(|(s, (a, b))| (*s, a * s + b))
                    .collect()
            },
            groups: GROUPS
                .iter()
                .enumerate()
                .map(|(g, &(blocks, filters, up))| {
                    (0..blocks)
                        .map(|b| {
                            let name = format!("fe.b{}.{b}", g + 1);
                            let (up, along) = match (g, b) {
                                (0, _) => (1, 1),
                                (_, 0) => (up, 1),
                                _ => (1, 2),
                            };
                            let filters = if g == 3 && b == 0 { 3 } else { filters };
                            Block::load(f, &name, filters, up, along)
                        })
                        .collect()
                })
                .collect::<Result<_>>()?,
            blend: f.tensor("fe.dense_w")?,
            ask: Full::load(f, "pool.l1")?,
            answer: Full::load(f, "pool.l2")?,
            even: Even::load(f, "bn")?,
            out: f.tensor("linear.weight")?.t()?.contiguous()?,
        };
        if l.window.len() != FRAME
            || l.pitches.len() != PITCHES * (FFT / 2 + 1)
            || l.blend.dims() != [GROUPS.len(), WIDE]
            || l.out.dims() != [2 * WIDE, VOICE]
        {
            return Err(odd("the parts of the listener"));
        }
        Ok(l)
    }

    /// The voice in `samples`, 16,000 a second.
    pub fn voice(&self, samples: &[f32]) -> Result<Vec<f32>> {
        let picture = self.picture(&samples[..samples.len().min(MOST)])?;
        let mut p = evened(self.first.forward(&picture, 1, 1)?, &self.first_even);
        let mut flat = p.flat()?;
        let mut all = flat.zeros_like()?;
        for (g, blocks) in self.groups.iter().enumerate() {
            for b in blocks {
                (p, flat) = b.forward(&p, &flat)?;
            }
            all = (all + flat.broadcast_mul(&self.blend.get(g)?)?)?;
        }
        // the moments that say most about who it is count most
        let share = self.answer.forward(&self.ask.forward(&all)?.tanh()?)?;
        let share = candle_nn::ops::softmax(&share, 0)?;
        let mean = (&share * &all)?.sum(0)?;
        let spread = ((share * all.sqr()?)?.sum(0)? - mean.sqr()?)?
            .clamp(1e-7, f32::MAX)?
            .sqrt()?;
        let both = self
            .even
            .forward(&Tensor::cat(&[mean, spread], D::Minus1)?)?;
        let voice: Vec<f32> = both
            .unsqueeze(0)?
            .matmul(&self.out)?
            .flatten_all()?
            .to_vec1()?;
        if voice.iter().any(|v| !v.is_finite()) {
            return Err(Error("the recording has no voice that can be used".into()));
        }
        Ok(voice)
    }

    /// The recording as a picture: how loud each of 80 pitches is, a hundred times a second, less each one's average.
    fn picture(&self, samples: &[f32]) -> Result<Picture> {
        if samples.len() < FRAME {
            return Err(Error("the recording is too short to hear a voice".into()));
        }
        let long = 1 + (samples.len() - FRAME) / STEP;
        let mut fft = RealFftPlanner::<f32>::new();
        let plan = fft.plan_fft_forward(FFT);
        let mut bent = plan.make_output_vec();
        let mut x = vec![0.0; PITCHES * long];
        for t in 0..long {
            let mut frame: Vec<f32> = samples[t * STEP..t * STEP + FRAME]
                .iter()
                .map(|v| v * 32768.0)
                .collect();
            let mean = (frame.iter().map(|v| f64::from(*v)).sum::<f64>() / FRAME as f64) as f32;
            frame.iter_mut().for_each(|v| *v -= mean);
            for i in (0..FRAME).rev() {
                frame[i] = (frame[i] - 0.97 * frame[i.saturating_sub(1)]) * self.window[i];
            }
            frame.resize(FFT, 0.0);
            plan.process(&mut frame, &mut bent)
                .map_err(|e| Error(format!("the recording couldn't be read: {e}")))?;
            let power: Vec<f32> = bent.iter().map(|c| c.norm_sqr()).collect();
            for (p, by) in self.pitches.chunks_exact(power.len()).enumerate() {
                x[p * long + t] = dot(by, &power).max(f32::EPSILON).ln();
            }
        }
        for row in x.chunks_exact_mut(long) {
            let mean = (row.iter().map(|v| f64::from(*v)).sum::<f64>() / long as f64) as f32;
            row.iter_mut().for_each(|v| *v -= mean);
        }
        Ok(Picture {
            x,
            channels: 1,
            high: PITCHES,
            long,
        })
    }
}
