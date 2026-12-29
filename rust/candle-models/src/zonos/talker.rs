//! Text and a voice in, rows of codes out: eleven layers, nine of which carry what they've read in a small memory
//! that fades ("gated delta") and two of which look back at everything, each fed a weighted mix of all the layers
//! before it.

use std::path::Path;

use candle_core::{DType, IndexOp, Tensor};
use tokenizers::Tokenizer;

use super::{CODES, EACH, File, Linear, VOICE, dot, odd, rms, sigmoid, silu, softmax};
use crate::{Error, Result};

const WIDTH: usize = 1024;
const LAYERS: usize = 11;
/// What a code can also be: the end, and nothing.
const END: u32 = EACH as u32;
const NOTHING: u32 = END + 1;
const SPAN: usize = EACH + 2;
const EPS: f32 = 1e-5;

// the layers that look back at everything
const HEADS: usize = 16;
const KEYS: usize = 4;
const HEAD: usize = 32;
const TURN: f32 = 10_000.0;

// the layers with a memory
const CELLS: usize = 4;
const CELL: usize = 128;
const INNER: usize = CELLS * CELL;
/// How many rows its short filter spans.
const TAPS: usize = 4;

// how a code is picked (Zyphra's own settings)
const WARMTH: f32 = 0.75;
const FROM_MOST: usize = 80;
const FROM_SHARE: f32 = 0.69;
const AGAIN: f32 = 2.4;
const AGAIN_ROWS: usize = 96;
const AGAIN_CODES: usize = 6;
/// Rows of silence it's given to start from: a voice that starts at once clips its first word.
const QUIET: usize = 3;
/// The longest it talks in one go (two minutes and some).
const MOST_ROWS: usize = 2000;
/// No text takes longer than this many rows and as many more for each of its letters (slow speech takes half that).
const LEAST_ROWS: usize = 60;
const ROWS_A_LETTER: usize = 3;
/// How often a text is tried until it ends by itself.
const TAKES: usize = 3;
type Row = [u32; CODES];

/// The word pieces its text is read as.
pub struct Pieces {
    by: Tokenizer,
}

impl Pieces {
    /// `text` as the numbers the model knows it by.
    pub fn encode(&self, text: &str) -> Result<Vec<u32>> {
        let read = self
            .by
            .encode(text, false)
            .map_err(|e| Error(format!("the text couldn't be split for the voice: {e}")))?;
        Ok(read.get_ids().iter().map(|id| id + 4).collect())
    }
}

enum Look {
    Memory {
        mix: Linear,
        filter: Vec<f32>,
        fade: Vec<f32>,
        fade_from: Vec<f32>,
        norm: Vec<f32>,
        out: Linear,
    },
    Back {
        q: Linear,
        k: Linear,
        v: Linear,
        gate: Linear,
        warmth: Vec<f32>,
        out: Linear,
    },
}

enum Think {
    One {
        up: Linear,
        gate: Linear,
        down: Linear,
    },
    /// Two of 64 small networks answer for each row.
    Two {
        norm: Vec<f32>,
        route: Linear,
        bias: Vec<f32>,
        narrow: Linear,
        widen: Linear,
        up: Vec<Linear>,
        gate: Vec<Linear>,
        down: Vec<Linear>,
    },
}

struct Layer {
    look_norm: Vec<f32>,
    look: Look,
    think_norm: Vec<f32>,
    think: Think,
}

/// What a layer remembers of the rows it has read.
enum Memory {
    Cells { recent: Vec<f32>, cells: Vec<f32> },
    Rows { keys: Vec<f32>, values: Vec<f32> },
}

/// The model that talks.
pub struct Talker {
    layers: Vec<Layer>,
    text: Tensor,
    codes: Vec<Tensor>,
    unknown: Vec<Vec<f32>>,
    voice: Vec<f32>,
    voice_bias: Vec<f32>,
    ask: Vec<f32>,
    norm: Vec<f32>,
    out: Linear,
    silence: Vec<u32>,
    pieces: Pieces,
}

impl Talker {
    pub fn load(path: &Path) -> Result<Talker> {
        let mut f = File::open(path)?;
        let by = f.words("zonos3.tokenizer.json")?;
        let by = Tokenizer::from_bytes(by.as_bytes()).map_err(|e| odd(&e.to_string()))?;
        let silence = f
            .content
            .metadata
            .get("zonos3.silence_frame")
            .ok_or_else(|| odd("silence_frame"))?
            .to_vec()?
            .iter()
            .map(|v| {
                v.to_u32()
                    .or_else(|_| v.to_i32().map(|v| v.unsigned_abs()))
                    .map_err(Error::from)
            })
            .collect::<Result<Vec<u32>>>()?;
        if silence.len() != CODES {
            return Err(odd("silence_frame"));
        }
        let half = |f: &mut File, name: &str| -> Result<Tensor> {
            Ok(f.quantized(name)?
                .dequantize_f16(&candle_core::Device::Cpu)?)
        };
        // (each condition's last row says it isn't known)
        let unknown = (0..3)
            .map(|i| {
                let t = f.tensor(&format!("cond_embd.{i}.weight"))?;
                Ok(t.i(t.dim(0)? - 1)?.to_vec1()?)
            })
            .collect::<Result<_>>()?;
        Ok(Talker {
            text: half(&mut f, "text_embd.weight")?,
            codes: (0..CODES)
                .map(|i| half(&mut f, &format!("audio_embd.{i}.weight")))
                .collect::<Result<_>>()?,
            unknown,
            voice: f.numbers("speaker_proj.weight")?,
            voice_bias: f.numbers("speaker_proj.bias")?,
            ask: f.numbers("attnres_q.weight")?,
            norm: f.numbers("output_norm.weight")?,
            out: f.linear("output.weight")?,
            layers: (0..LAYERS)
                .map(|i| Layer::load(&mut f, i))
                .collect::<Result<_>>()?,
            silence,
            pieces: Pieces { by },
        })
    }

    pub fn pieces(&self) -> &Pieces {
        &self.pieces
    }

    /// The rows of codes that say `text` in a voice: each as its ten codes. `chance` gives numbers from 0 up to 1;
    /// `stop` is asked before each row, and ends it with what there is.
    pub fn say(
        &self,
        text: &str,
        voice: &[f32],
        chance: &mut dyn FnMut() -> f32,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<[u32; CODES]>> {
        let mut rows = Vec::new();
        for _ in 0..TAKES {
            let ended;
            (rows, ended) = self.take(text, voice, chance, stop)?;
            if ended || stop() {
                break;
            }
        }
        Ok(straight(&rows))
    }

    /// One try at `text`, and whether it came to an end by itself: once in a while it loses its way and talks on.
    fn take(
        &self,
        text: &str,
        voice: &[f32],
        chance: &mut dyn FnMut() -> f32,
        stop: &dyn Fn() -> bool,
    ) -> Result<(Vec<Row>, bool)> {
        let mut memory = self.fresh();
        let mut next = self.read(&self.prompt(text, voice)?, &mut memory)?;
        let mut rows = self.quiet();
        let first = rows.len();
        let most = first + MOST_ROWS.min(LEAST_ROWS + ROWS_A_LETTER * text.chars().count());
        let mut ends = None;
        while rows.len() < most && !stop() {
            let made = rows.len() - first;
            let mut row = [NOTHING; CODES];
            for (i, code) in row.iter_mut().enumerate() {
                let odds = &mut next[i * SPAN..(i + 1) * SPAN];
                let recent = rows[first..]
                    .iter()
                    .rev()
                    .take(if i < AGAIN_CODES { AGAIN_ROWS } else { 0 })
                    .map(|r| r[i]);
                // (it can't end before every code of a first row is there)
                *code = pick(odds, recent, made > i, chance);
            }
            rows.push(row);
            if ends.is_none() && row.contains(&END) {
                ends = Some(rows.len());
            }
            // code number j of a row comes j rows later: the last ones are still to come when the first one ends
            if ends.is_some_and(|e| rows.len() >= e + CODES) {
                break;
            }
            let x = self.codes_as_numbers(&row)?;
            next = self.read(&x, &mut memory)?;
        }
        Ok((rows, ends.is_some()))
    }

    /// What may come after `rows` said of `text`.
    #[cfg(test)]
    pub(super) fn odds_after(
        &self,
        text: &str,
        voice: &[f32],
        rows: &[Vec<u32>],
    ) -> Result<Vec<f32>> {
        let mut memory = self.fresh();
        let mut next = self.read(&self.prompt(text, voice)?, &mut memory)?;
        for row in rows {
            let x = self.codes_as_numbers(&std::array::from_fn(|i| row[i]))?;
            next = self.read(&x, &mut memory)?;
        }
        Ok(next)
    }

    fn fresh(&self) -> Vec<Memory> {
        self.layers
            .iter()
            .map(|l| match l.look {
                Look::Memory { .. } => Memory::Cells {
                    recent: vec![0.0; (TAPS - 1) * 3 * INNER],
                    cells: vec![0.0; CELLS * CELL * CELL],
                },
                Look::Back { .. } => Memory::Rows {
                    keys: Vec::new(),
                    values: Vec::new(),
                },
            })
            .collect()
    }

    /// The rows of silence it starts from, each code later than the one before it.
    fn quiet(&self) -> Vec<[u32; CODES]> {
        (0..QUIET)
            .map(|t| std::array::from_fn(|i| if i <= t { self.silence[i] } else { NOTHING }))
            .collect()
    }

    fn row_of(table: &Tensor, i: u32) -> Result<Vec<f32>> {
        Ok(table.i(i as usize)?.to_dtype(DType::F32)?.to_vec1()?)
    }

    fn codes_as_numbers(&self, row: &[u32; CODES]) -> Result<Vec<f32>> {
        // (the text of a row of codes is "no text", the row past the last word piece)
        let mut x = Self::row_of(&self.text, self.text.dim(0)? as u32 - 1)?;
        for (table, code) in self.codes.iter().zip(row) {
            add(&mut x, &Self::row_of(table, *code)?);
        }
        Ok(x)
    }

    fn prompt(&self, text: &str, voice: &[f32]) -> Result<Vec<f32>> {
        if voice.len() != VOICE || voice.iter().any(|v| !v.is_finite()) {
            return Err(Error("that isn't a voice this model can speak in".into()));
        }
        let mut x: Vec<f32> = self
            .voice
            .as_chunks::<VOICE>()
            .0
            .iter()
            .zip(&self.voice_bias)
            .map(|(w, b)| dot(w, voice) + b)
            .collect();
        for u in &self.unknown {
            x.extend(u);
        }
        let nothing = (0..CODES).try_fold(vec![0.0; WIDTH], |mut sum, i| {
            add(&mut sum, &Self::row_of(&self.codes[i], NOTHING)?);
            Ok::<_, Error>(sum)
        })?;
        for id in [vec![2], self.pieces.encode(text)?, vec![3]].concat() {
            let mut row = Self::row_of(&self.text, id)?;
            add(&mut row, &nothing);
            x.extend(row);
        }
        for row in self.quiet() {
            x.extend(self.codes_as_numbers(&row)?);
        }
        Ok(x)
    }

    /// The rows `x` read after those in `memory`, and what may come next: a score for each value of each code.
    fn read(&self, x: &[f32], memory: &mut [Memory]) -> Result<Vec<f32>> {
        let n = x.len() / WIDTH;
        let mut x = x.to_vec();
        rms(&mut x, WIDTH, EPS, None);
        let mut mix = Mix::default();
        for (i, (l, m)) in self.layers.iter().zip(memory).enumerate() {
            let mut into = mix.with(x, &self.ask, 2 * i);
            rms(&mut into, WIDTH, EPS, Some(&l.look_norm));
            let seen = l.look.forward(&into, n, m)?;
            let mut into = mix.with(seen, &self.ask, 2 * i + 1);
            rms(&mut into, WIDTH, EPS, Some(&l.think_norm));
            x = l.think.forward(&into, n)?;
        }
        let all = mix.with(x, &self.ask, 2 * LAYERS);
        let mut last = all[(n - 1) * WIDTH..].to_vec();
        rms(&mut last, WIDTH, EPS, Some(&self.norm));
        let mut out = self.out.rows(&last)?;
        out.iter_mut().for_each(|v| *v = 15.0 * (*v / 15.0).tanh());
        Ok(out)
    }
}

fn add(to: &mut [f32], x: &[f32]) {
    to.iter_mut().zip(x).for_each(|(a, b)| *a += b);
}

/// What came out of every step so far, for the next step's own mix of it.
#[derive(Default)]
struct Mix {
    all: Vec<(Vec<f32>, Vec<f32>)>,
}

impl Mix {
    /// `x` added, and the mix the step number `step` asks for.
    fn with(&mut self, x: Vec<f32>, ask: &[f32], step: usize) -> Vec<f32> {
        let mut normed = x.clone();
        rms(&mut normed, WIDTH, EPS, None);
        self.all.push((x, normed));
        let ask = &ask[step * WIDTH..(step + 1) * WIDTH];
        let long = self.all[0].0.len();
        let mut out = vec![0.0; long];
        for (t, row) in out.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
            let at = t * WIDTH..(t + 1) * WIDTH;
            let mut share: Vec<f32> = self
                .all
                .iter()
                .map(|(_, n)| dot(&n[at.clone()], ask))
                .collect();
            softmax(&mut share);
            for ((x, _), s) in self.all.iter().zip(share) {
                row.iter_mut()
                    .zip(&x[at.clone()])
                    .for_each(|(o, x)| *o += s * x);
            }
        }
        out
    }
}

impl Layer {
    fn load(f: &mut File, i: usize) -> Result<Layer> {
        let name = |part: &str| format!("blk.{i}.{part}");
        let out = f.linear(&name("attn_output.weight"))?;
        let look = if f.has(&name("gdn_in.weight")) {
            Look::Memory {
                mix: f.linear(&name("gdn_in.weight"))?,
                filter: f.numbers(&name("gdn_conv.weight"))?,
                fade: f
                    .numbers(&name("gdn_A_log"))?
                    .iter()
                    .map(|v| v.exp())
                    .collect(),
                fade_from: f.numbers(&name("gdn_dt_bias"))?,
                norm: f.numbers(&name("gdn_norm.weight"))?,
                out,
            }
        } else {
            Look::Back {
                q: f.linear(&name("attn_q.weight"))?,
                k: f.linear(&name("attn_k.weight"))?,
                v: f.linear(&name("attn_v.weight"))?,
                gate: f.linear(&name("attn_gate.weight"))?,
                warmth: f.numbers(&name("attn_temp"))?,
                out,
            }
        };
        let think = if f.has(&name("router.weight")) {
            Think::Two {
                norm: f.numbers(&name("router_norm.weight"))?,
                route: f.linear(&name("router.weight"))?,
                bias: f.numbers(&name("router_bias"))?,
                narrow: f.linear(&name("ffn_latent_down.weight"))?,
                widen: f.linear(&name("ffn_latent_up.weight"))?,
                up: f.stacked(&name("ffn_up_exps.weight"))?,
                gate: f.stacked(&name("ffn_gate_exps.weight"))?,
                down: f.stacked(&name("ffn_down_exps.weight"))?,
            }
        } else {
            Think::One {
                up: f.linear(&name("ffn_up.weight"))?,
                gate: f.linear(&name("ffn_gate.weight"))?,
                down: f.linear(&name("ffn_down.weight"))?,
            }
        };
        Ok(Layer {
            look_norm: f.numbers(&name("attn_norm.weight"))?,
            look,
            think_norm: f.numbers(&name("ffn_norm.weight"))?,
            think,
        })
    }
}

/// A head's numbers turned by where its row is.
fn turn(x: &mut [f32], at: usize) {
    for (i, pair) in x.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let angle = at as f32 / TURN.powf(2.0 * i as f32 / HEAD as f32);
        let (s, c) = angle.sin_cos();
        *pair = [pair[0] * c - pair[1] * s, pair[0] * s + pair[1] * c];
    }
}

impl Look {
    fn forward(&self, x: &[f32], n: usize, memory: &mut Memory) -> Result<Vec<f32>> {
        match (self, memory) {
            (
                Look::Memory {
                    mix,
                    filter,
                    fade,
                    fade_from,
                    norm,
                    out,
                },
                Memory::Cells { recent, cells },
            ) => {
                let mixed = mix.rows(x)?;
                let mut said = vec![0.0; n * INNER];
                for (row, said) in mixed
                    .chunks_exact(mix.to)
                    .zip(said.as_chunks_mut::<INNER>().0)
                {
                    let (raw, rest) = row.split_at(3 * INNER);
                    let (pass, rest) = rest.split_at(INNER);
                    let (a, b) = rest.split_at(CELLS);
                    let mut now: Vec<f32> = (0..3 * INNER)
                        .map(|c| {
                            let w = &filter[c * TAPS..(c + 1) * TAPS];
                            let before: f32 = (0..TAPS - 1)
                                .map(|t| recent[t * 3 * INNER + c] * w[t])
                                .sum();
                            silu(before + raw[c] * w[TAPS - 1])
                        })
                        .collect();
                    recent.copy_within(3 * INNER.., 0);
                    recent[(TAPS - 2) * 3 * INNER..].copy_from_slice(raw);
                    let (qk, v) = now.split_at_mut(2 * INNER);
                    for one in qk.as_chunks_mut::<CELL>().0 {
                        let by = 1.0 / (dot(one, one) + 1e-6).sqrt();
                        one.iter_mut().for_each(|v| *v *= by);
                    }
                    let (q, k) = qk.split_at(INNER);
                    for h in 0..CELLS {
                        let at = h * CELL..(h + 1) * CELL;
                        let soft = (a[h] + fade_from[h]).exp().ln_1p();
                        let keep = (-soft * fade[h]).exp();
                        remember(
                            &mut cells[h * CELL * CELL..(h + 1) * CELL * CELL],
                            keep,
                            sigmoid(b[h]),
                            (&q[at.clone()], &k[at.clone()], &v[at.clone()]),
                            &mut said[at],
                        );
                    }
                    rms(said, CELL, EPS, Some(norm));
                    said.iter_mut().zip(pass).for_each(|(s, p)| *s *= silu(*p));
                }
                out.rows(&said)
            }
            (
                Look::Back {
                    q,
                    k,
                    v,
                    gate,
                    warmth,
                    out,
                },
                Memory::Rows { keys, values },
            ) => {
                let before = keys.len() / (KEYS * HEAD);
                let (mut q, mut k) = (q.rows(x)?, k.rows(x)?);
                rms(&mut q, HEAD, 1e-6, None);
                rms(&mut k, HEAD, 1e-6, None);
                for t in 0..n {
                    for h in 0..HEADS {
                        let q = &mut q[(t * HEADS + h) * HEAD..][..HEAD];
                        turn(q, before + t);
                        let by = warmth[h].abs() / (HEAD as f32).sqrt();
                        q.iter_mut().for_each(|v| *v *= by);
                    }
                    for h in 0..KEYS {
                        turn(&mut k[(t * KEYS + h) * HEAD..][..HEAD], before + t);
                    }
                }
                keys.extend(k);
                values.extend(v.rows(x)?);
                let open = gate.rows(x)?;
                let mut said = vec![0.0; n * HEADS * HEAD];
                for (i, (said, q)) in said
                    .as_chunks_mut::<HEAD>()
                    .0
                    .iter_mut()
                    .zip(q.as_chunks::<HEAD>().0)
                    .enumerate()
                {
                    let (t, h) = (i / HEADS, i % HEADS);
                    let group = h / (HEADS / KEYS);
                    let at = |row: usize| (row * KEYS + group) * HEAD;
                    let mut share: Vec<f32> = (0..=before + t)
                        .map(|r| dot(q, &keys[at(r)..][..HEAD]))
                        .collect();
                    softmax(&mut share);
                    let open = sigmoid(open[i]);
                    for (r, s) in share.iter().enumerate() {
                        said.iter_mut()
                            .zip(&values[at(r)..][..HEAD])
                            .for_each(|(o, v)| *o += open * s * v);
                    }
                }
                out.rows(&said)
            }
            _ => Err(odd("a layer without its memory")),
        }
    }
}

/// One row read into a cell's memory (`CELL` by `CELL`): it fades to `keep` of what it was, what `k` stands for in it
/// moves `rate` of the way to `v`, and `said` is what `q` then finds.
fn remember(
    cell: &mut [f32],
    keep: f32,
    rate: f32,
    (q, k, v): (&[f32], &[f32], &[f32]),
    said: &mut [f32],
) {
    let mut known = [0f32; CELL];
    for (row, k) in cell.as_chunks_mut::<CELL>().0.iter_mut().zip(k) {
        for (c, known) in row.iter_mut().zip(&mut known) {
            *c *= keep;
            *known += *c * k;
        }
    }
    for (known, v) in known.iter_mut().zip(v) {
        *known = (v - *known) * rate;
    }
    let by = 1.0 / (CELL as f32).sqrt();
    for ((row, k), q) in cell.as_chunks_mut::<CELL>().0.iter_mut().zip(k).zip(q) {
        for ((c, new), said) in row.iter_mut().zip(&known).zip(said.iter_mut()) {
            *c += k * new;
            *said += *c * q * by;
        }
    }
}

impl Think {
    fn forward(&self, x: &[f32], n: usize) -> Result<Vec<f32>> {
        let gated = |up: &Linear, gate: &Linear, down: &Linear, x: &[f32]| -> Result<Vec<f32>> {
            let (mut y, g) = (up.rows(x)?, gate.rows(x)?);
            y.iter_mut().zip(g).for_each(|(y, g)| *y *= silu(g));
            down.rows(&y)
        };
        match self {
            Think::One { up, gate, down } => gated(up, gate, down, x),
            Think::Two {
                norm,
                route,
                bias,
                narrow,
                widen,
                up,
                gate,
                down,
            } => {
                let mut asked = x.to_vec();
                rms(&mut asked, WIDTH, EPS, Some(norm));
                let scores = route.rows(&asked)?;
                let small = narrow.rows(x)?;
                let wide = narrow.to;
                // which rows each network answers for, and how much its answer counts
                let mut work: Vec<Vec<(usize, f32)>> = vec![Vec::new(); route.to];
                for (t, s) in scores.chunks_exact(route.to).enumerate() {
                    let best = |not: usize| {
                        (0..s.len())
                            .filter(|i| *i != not)
                            .max_by(|a, b| (s[*a] - bias[*a]).total_cmp(&(s[*b] - bias[*b])))
                            .unwrap_or(0)
                    };
                    let one = best(usize::MAX);
                    let two = best(one);
                    let first = sigmoid(s[one] - s[two]);
                    work[one].push((t, first));
                    work[two].push((t, 1.0 - first));
                }
                let mut sum = vec![0.0; n * wide];
                for (e, rows) in work.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
                    let into: Vec<f32> = rows
                        .iter()
                        .flat_map(|(t, _)| &small[t * wide..(t + 1) * wide])
                        .copied()
                        .collect();
                    let y = gated(&up[e], &gate[e], &down[e], &into)?;
                    for ((t, by), y) in rows.iter().zip(y.chunks_exact(wide)) {
                        sum[t * wide..(t + 1) * wide]
                            .iter_mut()
                            .zip(y)
                            .for_each(|(s, y)| *s += by * y);
                    }
                }
                widen.rows(&sum)
            }
        }
    }
}

/// A code picked by its odds, those of the `recent` rows less likely again.
fn pick(
    odds: &mut [f32],
    recent: impl Iterator<Item = u32>,
    may_end: bool,
    chance: &mut dyn FnMut() -> f32,
) -> u32 {
    odds[NOTHING as usize] = f32::NEG_INFINITY;
    if !may_end {
        odds[END as usize] = f32::NEG_INFINITY;
    }
    let mut seen: Vec<u32> = recent.filter(|c| *c < END).collect();
    seen.sort_unstable();
    seen.dedup();
    for c in seen {
        let o = &mut odds[c as usize];
        *o = if *o > 0.0 { *o / AGAIN } else { *o * AGAIN };
    }
    let mut best: Vec<(u32, f32)> = (0..).zip(odds.iter().map(|o| o / WARMTH)).collect();
    best.select_nth_unstable_by(FROM_MOST - 1, |a, b| b.1.total_cmp(&a.1));
    best.truncate(FROM_MOST);
    best.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    let mut share: Vec<f32> = best.iter().map(|b| b.1).collect();
    softmax(&mut share);
    let mut before = 0.0;
    let kept = share
        .iter()
        .take_while(|s| {
            let keep = before <= FROM_SHARE;
            before += **s;
            keep
        })
        .count()
        .max(1);
    let mut left = chance() * share[..kept].iter().sum::<f32>();
    for (b, s) in best.iter().zip(&share[..kept]) {
        left -= s;
        if left < 0.0 {
            return b.0;
        }
    }
    best[0].0
}

/// The rows with each code back in the row it's for, up to the first with an end in it.
pub(super) fn straight(rows: &[[u32; CODES]]) -> Vec<[u32; CODES]> {
    let mut out: Vec<[u32; CODES]> = Vec::new();
    for t in 0..(rows.len() + 1).saturating_sub(CODES) {
        let row: [u32; CODES] = std::array::from_fn(|i| rows[t + i][i]);
        if row.iter().any(|c| *c >= END) {
            break;
        }
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_code_goes_back_to_its_row() {
        // row t holds code i of row t - i
        let came: Vec<[u32; CODES]> = (0..13)
            .map(|t: u32| {
                std::array::from_fn(|i| {
                    let i = i as u32;
                    if t < i {
                        NOTHING
                    } else if t - i >= 3 {
                        END
                    } else {
                        (t - i) * 100 + i
                    }
                })
            })
            .collect();
        let rows = straight(&came);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2][0], 200);
        assert_eq!(rows[2][9], 209);
        assert!(straight(&came[..5]).is_empty());
    }

    #[test]
    fn a_code_said_lately_is_less_likely() {
        let odds = || {
            let mut o = vec![-9.0; SPAN];
            o[7] = 5.0;
            o[8] = 4.0;
            o[END as usize] = 9.0;
            o[NOTHING as usize] = 15.0;
            o
        };
        assert_eq!(pick(&mut odds(), [].into_iter(), true, &mut || 0.0), END);
        assert_eq!(pick(&mut odds(), [].into_iter(), false, &mut || 0.0), 7);
        assert_eq!(pick(&mut odds(), [7, 7].into_iter(), false, &mut || 0.0), 8);
    }

    #[test]
    fn a_memory_gives_back_what_it_was_told() {
        let mut cell = vec![0.0; CELL * CELL];
        let mut k = vec![0.0; CELL];
        k[3] = 1.0;
        let v: Vec<f32> = (0..CELL).map(|i| i as f32).collect();
        let mut said = vec![0.0; CELL];
        remember(&mut cell, 1.0, 1.0, (&k, &k, &v), &mut said);
        let by = (CELL as f32).sqrt();
        assert!((said[5] * by - 5.0).abs() < 1e-4);
        // told again, it isn't doubled
        let mut again = vec![0.0; CELL];
        remember(&mut cell, 1.0, 1.0, (&k, &k, &v), &mut again);
        assert!((again[5] * by - 5.0).abs() < 1e-4);
    }
}
