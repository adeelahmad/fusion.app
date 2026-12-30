//! Teaching Fusion's own chat model from examples, on this computer (ADR-146): a LoRA ([`crate::qwen::Lora`]) on its
//! last layers, trained with candle over the same quantized weights that answer afterwards.
//!
//! Only the last layers learn, so the ones below never change and each example goes through them once: what comes
//! out is kept, and every round after that costs only the layers on top. That, and training on the answer's words
//! alone, is what makes it a coffee break on a laptop rather than a rented graphics card.
//!
//! - Examples are packed several to a pass, each seeing only itself, so no work goes on padding.
//! - Some examples are held aside (`check`): the round that does best on them is the one kept, and training ends
//!   early when they stop getting better.
//! - Nothing here writes to disk by itself: the caller keeps what [`teach`] hands back, and a [`Place`] when it stops.

use std::collections::HashMap;
use std::path::Path;

use candle_core::backend::BackendStorage;
use candle_core::quantized::{QMatMul, gguf_file};
use candle_core::{
    CpuStorage, CustomOp1, DType, Device, Layout, MetalStorage, Module, Shape, Storage, Tensor, Var,
};
use candle_nn::{AdamW, Optimizer, ParamsAdamW};
use serde_json::{Value, json};
use tokenizers::Tokenizer;

use crate::chat;
use crate::qwen::{Lora, PARTS, Pair, Qwen, Sizes, base_of, rotary, softmax};
use crate::{Error, Result};

/// The most tokens one example may have, its question and its answer together, unless the plan says more
/// ([`Plan::longest`]). A longer one is left out.
pub const LONGEST: usize = 1024;
/// The most tokens read for one training, so what's kept of them fits in memory (6 KB a token). A larger dataset is
/// thinned evenly.
pub const MOST_TOKENS: usize = 250_000;

/// One thing to learn: a conversation as the model reads it, and the answer it should give.
#[derive(Debug, Clone, PartialEq)]
pub struct Example {
    pub prompt: String,
    pub answer: String,
}

impl Example {
    /// From chat messages (`{"role", "content"}`), the last of them the answer.
    pub fn of(messages: &[Value]) -> Option<Example> {
        let (last, before) = messages.split_last()?;
        let answer = last["content"]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty())?;
        (last["role"] == "assistant" && before.iter().any(|m| m["role"] == "user")).then(|| {
            Example {
                prompt: chat::render(before, &[]),
                answer: answer.to_string(),
            }
        })
    }
}

/// How it's taught.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// How many of the last layers learn.
    pub layers: usize,
    pub rank: usize,
    pub alpha: f64,
    /// The most rounds over the examples.
    pub rounds: usize,
    pub rate: f64,
    /// The most tokens in one pass.
    pub pack: usize,
    /// The most tokens in one example. What a pass holds grows with its square: about 1.5 GB more at 2,048.
    pub longest: usize,
    pub seed: u64,
    /// For a computer with little memory: about 2 GB less held, and about a quarter slower.
    pub light: bool,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan {
            layers: 8,
            rank: 16,
            alpha: 32.0,
            rounds: 6,
            rate: 3e-4,
            pack: 128,
            longest: LONGEST,
            seed: 7,
            light: false,
        }
    }
}

impl Plan {
    /// The plan for so many examples: few of them are gone over more often.
    pub fn of(examples: usize) -> Plan {
        let rounds = match examples {
            0..=150 => 6,
            151..=400 => 5,
            401..=1500 => 4,
            _ => 3,
        };
        Plan {
            rounds,
            ..Plan::default()
        }
    }
}

/// Where the training is.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Examples read by the layers that don't change: this many of so many.
    Reading(usize, usize),
    /// A pass done: passes so far, passes at most, and the loss of the last few.
    Learning { done: usize, of: usize, loss: f64 },
    /// A round over: its number (0: before any training) and the loss on the examples held aside.
    Checked { round: usize, loss: f64 },
}

/// What came of it.
#[derive(Debug, Clone)]
pub struct Taught {
    pub lora: Lora,
    /// The round kept.
    pub round: usize,
    pub rounds: usize,
    /// The loss on the examples held aside, before and at the round kept (None: none were held aside).
    pub check: Option<(f64, f64)>,
    pub first_loss: f64,
    pub last_loss: f64,
    /// Examples used, and left out for being too long or beyond [`MOST_TOKENS`].
    pub used: usize,
    pub left_out: usize,
    pub tokens: usize,
}

/// A base weight in the way of what learns: computed as it will be when answering (quantized), gone back through with
/// its plain numbers. It gets no gradient of its own, which candle's `matmul` would compute and keep.
struct Frozen {
    weight: Weight,
    out: Tensor,
}

impl CustomOp1 for Frozen {
    fn name(&self) -> &'static str {
        "frozen-weight"
    }

    fn cpu_fwd(&self, _: &CpuStorage, _: &Layout) -> candle_core::Result<(CpuStorage, Shape)> {
        match &*self.out.storage_and_layout().0 {
            Storage::Cpu(s) => Ok((s.clone(), self.out.shape().clone())),
            _ => candle_core::bail!("the weight and its input are on different devices"),
        }
    }

    fn metal_fwd(
        &self,
        _: &MetalStorage,
        _: &Layout,
    ) -> candle_core::Result<(MetalStorage, Shape)> {
        match &*self.out.storage_and_layout().0 {
            Storage::Metal(s) => Ok((s.try_clone(self.out.layout())?, self.out.shape().clone())),
            _ => candle_core::bail!("the weight and its input are on different devices"),
        }
    }

    fn bwd(&self, arg: &Tensor, _: &Tensor, grad: &Tensor) -> candle_core::Result<Option<Tensor>> {
        let weight = self.weight.plain(arg.device())?;
        let width = weight.dim(0)?;
        Ok(Some(
            grad.reshape((grad.elem_count() / width, width))?
                .matmul(&weight)?
                .reshape(arg.shape())?,
        ))
    }
}

#[derive(Clone)]
struct Weight {
    quantized: QMatMul,
    /// Its plain numbers, eight times the size: kept where there's memory for them, else worked out each time.
    plain: Option<Tensor>,
}

/// How fast this computer does what training is made of, in billions of multiplications a second: one piece as large
/// as the training's, tried a few times. A tenth of a second on a processor.
pub fn pace(device: &Device) -> Result<f64> {
    let (a, b) = (
        Tensor::ones((128, 1536), DType::F32, device)?,
        Tensor::ones((1536, 8960), DType::F32, device)?,
    );
    let mut best = f64::MAX;
    for _ in 0..4 {
        let at = std::time::Instant::now();
        // (reading a number back is what makes a graphics chip finish)
        a.matmul(&b)?
            .narrow(1, 0, 1)?
            .sum_all()?
            .to_scalar::<f32>()?;
        best = best.min(at.elapsed().as_secs_f64());
    }
    Ok(128.0 * 1536.0 * 8960.0 / 1e9 / best.max(1e-6))
}

impl Weight {
    fn of(quantized: QMatMul, keep: bool, device: &Device) -> Result<Weight> {
        let mut w = Weight {
            quantized,
            plain: None,
        };
        if keep {
            w.plain = Some(w.plain(device)?);
        }
        Ok(w)
    }

    fn plain(&self, device: &Device) -> candle_core::Result<Tensor> {
        match (&self.plain, &self.quantized) {
            (Some(t), _) | (None, QMatMul::Tensor(t)) => Ok(t.clone()),
            (None, QMatMul::QTensor(t)) => t.dequantize(device),
            (None, QMatMul::TensorF16(t)) => t.to_dtype(DType::F32),
        }
    }

    /// (outputs, inputs)
    fn sizes(&self) -> candle_core::Result<(usize, usize)> {
        match &self.quantized {
            QMatMul::QTensor(t) => t.shape().dims2(),
            QMatMul::Tensor(t) | QMatMul::TensorF16(t) => t.dims2(),
        }
    }

    fn forward(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        let out = self.quantized.forward(&x.detach())?.contiguous()?;
        x.apply_op1(Frozen {
            weight: self.clone(),
            out,
        })
    }
}

/// A layer that learns.
struct Top {
    parts: Vec<Weight>,
    learned: Vec<Pair>,
    bias: Option<[Tensor; 3]>,
    head_norms: Option<[Tensor; 2]>,
    attn_norm: Tensor,
    ffn_norm: Tensor,
}

fn rms(x: &Tensor, scale: &Tensor, eps: f64) -> candle_core::Result<Tensor> {
    let width = x.dim(candle_core::D::Minus1)? as f64;
    let size = ((x.sqr()?.sum_keepdim(candle_core::D::Minus1)? / width)? + eps)?.sqrt()?;
    x.broadcast_div(&size)?.broadcast_mul(scale)
}

/// Turned by its position, as `candle_nn::rotary_emb::rope`, but one that training can go back through.
fn turn(x: &Tensor, cos: &Tensor, sin: &Tensor) -> candle_core::Result<Tensor> {
    let (batch, heads, tokens, dim) = x.dims4()?;
    let half = dim / 2;
    let x0 = x.narrow(3, 0, half)?;
    let x1 = x.narrow(3, half, half)?;
    let (cos, sin) = (
        cos.reshape((1, 1, tokens, half))?,
        sin.reshape((1, 1, tokens, half))?,
    );
    let y0 = (x0.broadcast_mul(&cos)? - x1.broadcast_mul(&sin)?)?;
    let y1 = (x0.broadcast_mul(&sin)? + x1.broadcast_mul(&cos)?)?;
    Tensor::cat(&[y0, y1], 3)?.reshape((batch, heads, tokens, dim))
}

/// The layers that learn, the norm and the words after them.
struct Head {
    sizes: Sizes,
    /// The model's name on the Hugging Face Hub.
    base: String,
    from: usize,
    top: Vec<Top>,
    /// What the layers below made of the opening: `[1, tokens, hidden]`.
    opening: Tensor,
    norm: Tensor,
    words: Weight,
    cos: Tensor,
    sin: Tensor,
    scale: f64,
    device: Device,
}

/// One example, read by the layers below.
struct Kept {
    /// `[1, tokens, hidden]`, after the opening every example has.
    below: Tensor,
    /// The token the answer starts at, and the tokens, after the opening.
    answer: usize,
    ids: Vec<u32>,
}

/// How many tokens every one of them opens with (the same instructions stand before each question): read once, and
/// once in each pass. It ends before any answer's first word is guessed from it.
fn opening(all: &[(Vec<u32>, usize)]) -> usize {
    let Some((first, _)) = all.first() else {
        return 0;
    };
    all.iter()
        .map(|(ids, answer)| {
            let same = ids.iter().zip(first).take_while(|(a, b)| a == b).count();
            same.min(answer.saturating_sub(1))
        })
        .min()
        .unwrap_or(0)
}

/// Several examples side by side, after the opening they share: their hidden states, positions, who may see whom, and what each answer token is.
struct Pack {
    x: Tensor,
    cos: Tensor,
    sin: Tensor,
    mask: Tensor,
    at: Tensor,
    want: Tensor,
}

impl Head {
    fn pack(&self, of: &[&Kept]) -> Result<Pack> {
        let open = self.opening.dim(1)?;
        let total: usize = open + of.iter().map(|k| k.ids.len()).sum::<usize>();
        let mut places: Vec<u32> = (0..open as u32).collect();
        let mut mask = vec![f32::MIN / 2.0; total * total];
        for i in 0..open {
            mask[i * total..=i * total + i].fill(0.0);
        }
        let (mut at, mut want) = (Vec::new(), Vec::new());
        let mut start = open;
        for k in of {
            let n = k.ids.len();
            for i in 0..n {
                places.push((open + i) as u32);
                let row = (start + i) * total;
                mask[row..row + open].fill(0.0);
                mask[row + start..=row + start + i].fill(0.0);
                // the word at i is guessed from the one before it
                if i >= k.answer {
                    at.push((start + i - 1) as u32);
                    want.push(k.ids[i]);
                }
            }
            start += n;
        }
        let dev = &self.device;
        let places = Tensor::new(places.as_slice(), dev)?;
        let mut xs = vec![&self.opening];
        xs.extend(of.iter().map(|k| &k.below));
        Ok(Pack {
            x: Tensor::cat(&xs, 1)?,
            cos: self.cos.index_select(&places, 0)?,
            sin: self.sin.index_select(&places, 0)?,
            mask: Tensor::from_vec(mask, (1, 1, total, total), dev)?,
            at: Tensor::new(at.as_slice(), dev)?,
            want: Tensor::new(want.as_slice(), dev)?,
        })
    }

    fn part(&self, l: &Top, part: usize, x: &Tensor, learned: bool) -> candle_core::Result<Tensor> {
        let y = l.parts[part].forward(x)?;
        match l.learned.get(part).filter(|_| learned) {
            Some(p) => y + p.forward(x, self.scale)?,
            None => Ok(y),
        }
    }

    fn layer(&self, l: &Top, x: &Tensor, p: &Pack, learned: bool) -> candle_core::Result<Tensor> {
        let (batch, tokens, _) = x.dims3()?;
        let s = &self.sizes;
        let (heads, kv_heads, dim) = (s.heads, s.kv_heads, s.head_dim());
        let h = rms(x, &l.attn_norm, s.rms_eps)?;
        let split = |part: usize, n: usize| {
            let mut y = self.part(l, part, &h, learned)?;
            if let Some(b) = &l.bias {
                y = y.broadcast_add(&b[part])?;
            }
            let mut y = y.reshape((batch, tokens, n, dim))?;
            if let Some(norm) = l.head_norms.as_ref().and_then(|n| n.get(part)) {
                y = rms(&y, norm, s.rms_eps)?;
            }
            y.transpose(1, 2)?.contiguous()
        };
        let q = turn(&split(0, heads)?, &p.cos, &p.sin)?;
        let k = turn(&split(1, kv_heads)?, &p.cos, &p.sin)?;
        let v = split(2, kv_heads)?;
        let again = |t: Tensor| -> candle_core::Result<Tensor> {
            let n = heads / kv_heads;
            t.unsqueeze(2)?
                .expand((batch, kv_heads, n, tokens, dim))?
                .contiguous()?
                .reshape((batch, heads, tokens, dim))
        };
        let (k, v) = (again(k)?, again(v)?);
        let att = (q.contiguous()?.matmul(&k.t()?.contiguous()?)? / (dim as f64).sqrt())?;
        let y = softmax(&att.broadcast_add(&p.mask)?)?
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((batch, tokens, heads * dim))?;
        let x = (self.part(l, 3, &y, learned)? + x)?;
        let h = rms(&x, &l.ffn_norm, s.rms_eps)?;
        let gated = (self.part(l, 4, &h, learned)?.silu()? * self.part(l, 5, &h, learned)?)?;
        self.part(l, 6, &gated, learned)? + x
    }

    /// The mean loss over the pack's answer tokens.
    fn loss(&self, p: &Pack, learned: bool) -> Result<Tensor> {
        let mut x = p.x.clone();
        for l in &self.top {
            x = self.layer(l, &x, p, learned)?;
        }
        let x = x.squeeze(0)?.index_select(&p.at, 0)?;
        let logits = self
            .words
            .forward(&rms(&x, &self.norm, self.sizes.rms_eps)?)?;
        Ok(candle_nn::loss::cross_entropy(&logits, &p.want)?)
    }

    /// What's been learned so far, apart from the variables that go on changing.
    fn lora(&self, plan: &Plan) -> Result<Lora> {
        let mut pairs = HashMap::new();
        for (i, l) in self.top.iter().enumerate() {
            for (part, p) in l.learned.iter().enumerate() {
                let copy = |t: &Tensor| t.detach().copy();
                pairs.insert(
                    (self.from + i, part),
                    Pair {
                        a: copy(&p.a)?,
                        b: copy(&p.b)?,
                    },
                );
            }
        }
        Ok(Lora {
            base: self.base.clone(),
            rank: plan.rank,
            alpha: plan.alpha,
            pairs,
        })
    }

    /// The loss per answer token over every one of `kept`.
    fn check(&self, kept: &[Kept], pack: usize, learned: bool) -> Result<f64> {
        let (mut sum, mut n) = (0.0, 0usize);
        for group in groups(kept, &(0..kept.len()).collect::<Vec<_>>(), pack) {
            let p = self.pack(&group)?;
            let tokens = p.want.elem_count();
            sum += f64::from(self.loss(&p, learned)?.detach().to_scalar::<f32>()?) * tokens as f64;
            n += tokens;
        }
        Ok(sum / n.max(1) as f64)
    }
}

/// `order`'s examples in passes of at most `most` tokens (a longer one goes alone).
fn groups<'a>(kept: &'a [Kept], order: &[usize], most: usize) -> Vec<Vec<&'a Kept>> {
    let mut out: Vec<Vec<&Kept>> = Vec::new();
    let mut room = 0;
    for &i in order {
        let k = &kept[i];
        match out.last_mut().filter(|_| k.ids.len() <= room) {
            Some(g) => {
                g.push(k);
                room -= k.ids.len();
            }
            None => {
                out.push(vec![k]);
                room = most.saturating_sub(k.ids.len());
            }
        }
    }
    out
}

/// The example's tokens, and where its answer starts. None when it's too long.
fn tokens(tokenizer: &Tokenizer, e: &Example, longest: usize) -> Result<Option<(Vec<u32>, usize)>> {
    let read = |s: &str| {
        tokenizer
            .encode(s, false)
            .map(|t| t.get_ids().to_vec())
            .map_err(|e| Error(format!("an example didn't tokenize: {e}")))
    };
    let mut ids = read(&e.prompt)?;
    let start = ids.len();
    ids.extend(read(&format!("{}{}", e.answer, chat::IM_END))?);
    Ok((ids.len() <= longest && start > 0).then_some((ids, start)))
}

/// `all`, or as many of them, evenly spread, as `most` tokens hold.
fn thinned(all: Vec<(Vec<u32>, usize)>, most: usize) -> Vec<(Vec<u32>, usize)> {
    let total: usize = all.iter().map(|(ids, _)| ids.len()).sum();
    if total <= most {
        return all;
    }
    let share = most as f64 / total as f64;
    let mut due = 0.0;
    all.into_iter()
        .filter(|_| {
            due += share;
            let take = due >= 1.0;
            if take {
                due -= 1.0;
            }
            take
        })
        .collect()
}

/// The memory teaching the model at `weights` takes at its busiest, in bytes, for examples of so many tokens in all.
/// Measured on Linux with [`Plan::default`] on Qwen2.5 1.5B (5.8 GB light, 8 GB otherwise, for few examples) and
/// Qwen3 4B (10.6 GB light for few, 13.3 GB for [`MOST_TOKENS`]): the file, five and a half times the table of
/// words (what one pass keeps to go back through grows with the model's width as that does), what's kept of the
/// examples, and unless it's light the learning layers' plain numbers.
pub fn room(weights: &Path, tokens: usize, light: bool) -> Result<u64> {
    let io = |e: std::io::Error| Error(format!("{}: {e}", weights.display()));
    let mut file = std::fs::File::open(weights).map_err(io)?;
    let size = file.metadata().map_err(io)?.len();
    let ct = gguf_file::Content::read(&mut file)?;
    let sizes = Sizes::of(&ct)?;
    let from = sizes.layers.saturating_sub(Plan::default().layers);
    let plain = |t: &gguf_file::TensorInfo| t.shape.elem_count() as u64 * 4;
    let words = ct.tensor_infos.get("token_embd.weight").map_or(0, plain);
    // (and an eighth more held aside to check with)
    let kept = (tokens.min(MOST_TOKENS) * 9 / 8 * sizes.hidden * 4) as u64;
    let layers: u64 = ct
        .tensor_infos
        .iter()
        .filter(|(name, _)| {
            name.strip_prefix("blk.")
                .and_then(|n| n.split('.').next()?.parse::<usize>().ok())
                .is_some_and(|n| n >= from)
        })
        .map(|(_, t)| plain(t))
        .sum();
    let faster = if light { 0 } else { layers + words };
    Ok(size + words * 11 / 2 + kept + faster)
}

/// The error a stopped training ends with.
pub const STOPPED: &str = "stopped";

/// Where a teaching stood when it was stopped: what it had learned and its place in the rounds, in the processor's
/// memory, so that the model itself can be let go meanwhile ([`teach_from`]), or put away on disk.
pub struct Place {
    vars: Vec<Tensor>,
    rng: u64,
    order: Vec<usize>,
    round: usize,
    /// The groups of the round it had done.
    group: usize,
    done: usize,
    before: Option<f64>,
    first_loss: Option<f64>,
    recent: Option<f64>,
    best: Option<(f64, usize, Lora)>,
}

impl Place {
    /// Put away in `dir`, to carry on after Fusion was closed ([`Place::load`]). What was there before is replaced.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let io = |e: std::io::Error| Error(format!("{}: {e}", dir.display()));
        std::fs::create_dir_all(dir).map_err(io)?;
        let told = dir.join(PLACE);
        // (without its description a half-written place isn't one)
        match std::fs::remove_file(&told) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
            _ => {}
        }
        let tensors: HashMap<String, Tensor> = self
            .vars
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect();
        let learned = dir.join(LEARNED);
        candle_core::safetensors::save(&tensors, &learned)?;
        // (locked when this computer's databases are)
        fusion_crypt::door::keep(&learned).map_err(io)?;
        if let Some((_, _, lora)) = &self.best {
            lora.save(&dir.join(BEST))?;
        }
        let best = self.best.as_ref().map(|(loss, round, _)| (loss, round));
        let told_as = json!({"vars": self.vars.len(), "rng": self.rng, "order": self.order, "round": self.round,
            "group": self.group, "done": self.done, "before": self.before, "first_loss": self.first_loss,
            "recent": self.recent, "best": best});
        let tmp = dir.join(format!("{PLACE}.part"));
        fusion_crypt::door::put(&tmp, told_as.to_string()).map_err(io)?;
        std::fs::rename(&tmp, &told).map_err(io)
    }

    /// The place put away in `dir`. None: there's none, or it can't be read, and the teaching starts over.
    pub fn load(dir: &Path) -> Option<Place> {
        let told: Value =
            serde_json::from_slice(&fusion_crypt::door::read(dir.join(PLACE)).ok()?).ok()?;
        let n = |k: &str| Some(told[k].as_u64()? as usize);
        let mut tensors = candle_core::safetensors::load_buffer(
            &fusion_crypt::door::read(dir.join(LEARNED)).ok()?,
            &Device::Cpu,
        )
        .ok()?;
        let vars = (0..n("vars")?)
            .map(|i| tensors.remove(&i.to_string()))
            .collect::<Option<Vec<_>>>()?;
        let order = told["order"]
            .as_array()?
            .iter()
            .map(|i| Some(i.as_u64()? as usize))
            .collect::<Option<Vec<_>>>()?;
        let best = match told["best"].as_array() {
            None => None,
            Some(b) => Some((
                b.first()?.as_f64()?,
                b.get(1)?.as_u64()? as usize,
                Lora::load(&dir.join(BEST), &Device::Cpu).ok()?,
            )),
        };
        Some(Place {
            vars,
            rng: told["rng"].as_u64()?,
            order,
            round: n("round")?,
            group: n("group")?,
            done: n("done")?,
            before: told["before"].as_f64(),
            first_loss: told["first_loss"].as_f64(),
            recent: told["recent"].as_f64(),
            best,
        })
    }

    /// Passes done so far.
    pub fn done(&self) -> usize {
        self.done
    }
}

const PLACE: &str = "place.json";
const LEARNED: &str = "learned.safetensors";
const BEST: &str = "best";

/// Teaches the model at `weights` the `examples`, holding `check` aside to know when it's best. `step` is told where
/// it is, and answers false to stop.
pub fn teach(
    weights: &Path,
    tokenizer: &Path,
    device: &Device,
    examples: &[Example],
    check: &[Example],
    plan: &Plan,
    step: &mut dyn FnMut(Step) -> bool,
) -> Result<Taught> {
    let mut place = None;
    teach_from(
        &mut place, weights, tokenizer, device, examples, check, plan, step,
    )
}

/// [`teach`], from the place it was stopped at when there is one. When `step` stops it once it's learning, its place
/// is left in `place`: the same call later carries on from there.
#[expect(
    clippy::too_many_arguments,
    reason = "teach's own, and the place it stopped at"
)]
pub fn teach_from(
    place: &mut Option<Place>,
    weights: &Path,
    tokenizer: &Path,
    device: &Device,
    examples: &[Example],
    check: &[Example],
    plan: &Plan,
    step: &mut dyn FnMut(Step) -> bool,
) -> Result<Taught> {
    let go = |ok: bool| {
        if ok {
            Ok(())
        } else {
            Err(Error(STOPPED.into()))
        }
    };
    let tok = Tokenizer::from_file(tokenizer)
        .map_err(|e| Error(format!("the chat model's tokenizer didn't load: {e}")))?;
    let read = |of: &[Example]| -> Result<Vec<(Vec<u32>, usize)>> {
        let mut out = Vec::new();
        for e in of {
            out.extend(tokens(&tok, e, plan.longest)?);
        }
        Ok(out)
    };
    let train = thinned(read(examples)?, MOST_TOKENS);
    let held = thinned(read(check)?, MOST_TOKENS / 8);
    if train.is_empty() {
        return Err(Error("there's nothing to learn from: no example has both a question and an answer short enough".into()));
    }
    let (used, all_tokens) = (train.len(), train.iter().map(|(i, _)| i.len()).sum());

    // once through the layers that stay as they are
    let mut model = Qwen::load(weights, plan.longest, device)?;
    let sizes = model.sizes.clone();
    let from = sizes.layers.saturating_sub(plan.layers.max(1));
    let whole: Vec<(Vec<u32>, usize)> = train.into_iter().chain(held).collect();
    let open = opening(&whole);
    let input = Tensor::new(&whole[0].0[..open], device)?.unsqueeze(0)?;
    let opening = if open == 0 {
        Tensor::zeros((1, 0, sizes.hidden), DType::F32, device)?
    } else {
        model.below(&input, 0, from)?
    };
    let mut kept = Vec::with_capacity(whole.len());
    for (i, (ids, answer)) in whole.iter().enumerate() {
        go(step(Step::Reading(i, whole.len())))?;
        model.back_to(open)?;
        let ids = ids[open..].to_vec();
        let input = Tensor::new(ids.as_slice(), device)?.unsqueeze(0)?;
        let below = model.below(&input, open, from)?;
        kept.push(Kept {
            below,
            answer: answer - open,
            ids,
        });
    }
    let held = kept.split_off(used);

    // the layers on top, with room to learn
    device.set_seed(plan.seed).ok();
    let mut vars = Vec::new();
    let mut top = Vec::new();
    let (layers, norm, output) = (
        std::mem::take(&mut model.layers),
        model.norm.clone(),
        model.output.clone(),
    );
    drop(model);
    for l in layers.into_iter().skip(from) {
        let mut parts = Vec::new();
        let mut learned = Vec::new();
        for q in l.parts {
            let w = Weight::of(q, !plan.light, device)?;
            let (out, width) = w.sizes()?;
            // B at zero: before any training it answers just as the base does
            let a = Var::randn(
                0f32,
                (1.0 / width as f32).sqrt(),
                (plan.rank, width),
                device,
            )?;
            let b = Var::zeros((out, plan.rank), DType::F32, device)?;
            learned.push(Pair {
                a: a.as_tensor().clone(),
                b: b.as_tensor().clone(),
            });
            vars.extend([a, b]);
            parts.push(w);
        }
        debug_assert_eq!(parts.len(), PARTS.len());
        top.push(Top {
            parts,
            learned,
            bias: l.bias,
            head_norms: l.head_norms,
            attn_norm: l.attn_norm,
            ffn_norm: l.ffn_norm,
        });
    }
    let (cos, sin) = rotary(&sizes, plan.longest, device)?;
    let head = Head {
        base: base_of(&sizes).to_string(),
        sizes,
        from,
        top,
        opening,
        norm,
        words: Weight::of(output, !plan.light, device)?,
        cos,
        sin,
        scale: plan.alpha / plan.rank as f64,
        device: device.clone(),
    };

    let mut from_place = place.take();
    if let Some(p) = &from_place {
        if p.vars.len() != vars.len() || p.order.len() != kept.len() {
            return Err(Error(
                "the teaching can't carry on: its model or its questions changed".into(),
            ));
        }
        for (v, kept) in vars.iter().zip(&p.vars) {
            v.set(&kept.to_device(device)?)?;
        }
    }
    let learned = vars.clone();
    let mut opt = AdamW::new(
        vars,
        ParamsAdamW {
            lr: plan.rate,
            weight_decay: 0.01,
            ..Default::default()
        },
    )?;
    let mut rng = Shuffle(plan.seed | 1);
    let mut order: Vec<usize> = (0..kept.len()).collect();
    let per_round = groups(&kept, &order, plan.pack).len();
    let of = per_round * plan.rounds.max(1);
    let warm = (of / 20).clamp(1, 20);
    let before = match &from_place {
        Some(p) => p.before,
        None if held.is_empty() => None,
        None => {
            let loss = head.check(&held, plan.pack, false)?;
            go(step(Step::Checked { round: 0, loss }))?;
            Some(loss)
        }
    };
    let mut best: Option<(f64, usize, Lora)> = None;
    let (mut done, mut first_loss, mut recent) = (0usize, None, None);
    let mut rounds = 0;
    let first_round = from_place.as_ref().map_or(1, |p| p.round);
    for round in first_round..=plan.rounds.max(1) {
        let mut skip = 0;
        if let Some(p) = from_place.take() {
            (rng, order, skip) = (Shuffle(p.rng), p.order, p.group);
            (done, first_loss, recent, best) = (p.done, p.first_loss, p.recent, p.best);
        } else {
            rng.shuffle(&mut order);
        }
        for (g, group) in groups(&kept, &order, plan.pack)
            .into_iter()
            .enumerate()
            .skip(skip)
        {
            let rate = if done < warm {
                (done + 1) as f64 / warm as f64
            } else {
                let far = (done - warm) as f64 / (of.max(warm + 1) - warm) as f64;
                0.05 + 0.95 * 0.5 * (1.0 + (std::f64::consts::PI * far.min(1.0)).cos())
            };
            opt.set_learning_rate(plan.rate * rate);
            let loss = head.loss(&head.pack(&group)?, true)?;
            opt.backward_step(&loss)?;
            let loss = f64::from(loss.detach().to_scalar::<f32>()?);
            if !loss.is_finite() {
                return Err(Error(
                    "the training went wrong (its loss isn't a number)".into(),
                ));
            }
            first_loss.get_or_insert(loss);
            recent = Some(recent.map_or(loss, |r: f64| r * 0.8 + loss * 0.2));
            done += 1;
            let on = step(Step::Learning {
                done,
                of,
                loss: recent.unwrap_or(loss),
            });
            if !on {
                *place = Some(Place {
                    vars: learned
                        .iter()
                        .map(|v| v.as_detached_tensor().to_device(&Device::Cpu)?.copy())
                        .collect::<candle_core::Result<_>>()?,
                    rng: rng.0,
                    order,
                    round,
                    group: g + 1,
                    done,
                    before,
                    first_loss,
                    recent,
                    best,
                });
                return Err(Error(STOPPED.into()));
            }
        }
        rounds = round;
        let score = if held.is_empty() {
            None
        } else {
            let loss = head.check(&held, plan.pack, true)?;
            go(step(Step::Checked { round, loss }))?;
            Some(loss)
        };
        match (score, &best) {
            (Some(s), Some((b, at, _))) if s >= *b => {
                if round - at >= 2 {
                    break;
                }
            }
            (s, _) => best = Some((s.unwrap_or(0.0), round, head.lora(plan)?)),
        }
    }
    let (score, round, lora) = best.ok_or_else(|| Error("nothing was learned".into()))?;
    Ok(Taught {
        lora,
        round,
        rounds,
        check: before.map(|b| (b, score)),
        first_loss: first_loss.unwrap_or(0.0),
        last_loss: recent.unwrap_or(0.0),
        used,
        left_out: examples.len() - used,
        tokens: all_tokens,
    })
}

/// The examples' order, mixed anew each round and the same on every run (xorshift).
struct Shuffle(u64);

impl Shuffle {
    fn shuffle(&mut self, v: &mut [usize]) {
        for i in (1..v.len()).rev() {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            v.swap(i, (self.0 % (i as u64 + 1)) as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qwen::tiny;

    /// A tokenizer of the few words the tiny model knows.
    fn tokenizer(dir: &Path) -> Result<std::path::PathBuf> {
        let words =
            "? where is the key kiln who has it on hook Priya opens at nine system user assistant";
        let mut vocab = serde_json::Map::new();
        vocab.insert(chat::IM_END.trim().into(), json!(0));
        for (i, w) in words.split(' ').enumerate() {
            vocab.insert(w.into(), json!(i + 2));
        }
        vocab.insert("other".into(), json!(1));
        let t = json!({
            "version": "1.0", "truncation": null, "padding": null, "normalizer": null, "post_processor": null,
            "decoder": null,
            "added_tokens": [{"id": 0, "content": chat::IM_END.trim(), "single_word": false, "lstrip": false,
                              "rstrip": false, "normalized": false, "special": true}],
            "pre_tokenizer": {"type": "Whitespace"},
            "model": {"type": "WordLevel", "vocab": vocab, "unk_token": "other"},
        });
        let to = dir.join("tokenizer.json");
        std::fs::write(&to, t.to_string()).map_err(|e| Error(e.to_string()))?;
        Ok(to)
    }

    fn example(q: &str, a: &str) -> Example {
        Example {
            prompt: format!("user {q} assistant "),
            answer: a.into(),
        }
    }

    /// It learns what it's shown, the round kept is the best one, and what it answers with afterwards is what was
    /// trained: the answering model's own loss on the example falls as much.
    #[test]
    fn learns_and_answers_with_it() -> Result<()> {
        let dir = tiny::dir("learns")?;
        let (w, t) = (tiny::weights(&dir)?, tokenizer(&dir)?);
        let all = [
            example("where is the key ?", "the key is on the hook"),
            example("who has the key ?", "the key is on the hook"),
            example("who opens the kiln ?", "Priya opens it at nine"),
        ];
        let check = [example("where is it ?", "the key is on the hook")];
        let plan = Plan {
            layers: 1,
            rank: 8,
            alpha: 16.0,
            rounds: 60,
            rate: 1e-2,
            pack: 20,
            seed: 3,
            light: true,
            longest: 512,
        };
        let mut heard = Vec::new();
        let made = teach(&w, &t, &Device::Cpu, &all, &check, &plan, &mut |s| {
            heard.push(s);
            true
        })?;
        let Some((before, after)) = made.check else {
            return Err(Error("nothing held aside".into()));
        };
        assert!(after < before * 0.7, "{before} {after}");
        assert!(
            made.last_loss < made.first_loss * 0.7,
            "{} {}",
            made.first_loss,
            made.last_loss
        );
        assert!(made.round >= 1 && made.used == 3 && made.left_out == 0);
        assert!(heard.contains(&Step::Reading(0, 4)));

        // the loss as the model that answers has it
        let tok = Tokenizer::from_file(&t).map_err(|e| Error(e.to_string()))?;
        let Some((ids, at)) = tokens(&tok, &check[0], 512)? else {
            return Err(Error("too long".into()));
        };
        let mut m = Qwen::load(&w, 256, &Device::Cpu)?;
        let loss = |m: &mut Qwen| -> Result<f64> {
            m.clear();
            let mut sum = 0.0;
            let mut n = 0.0;
            for end in at..ids.len() {
                m.clear();
                let x = Tensor::new(&ids[..end], &Device::Cpu)?.unsqueeze(0)?;
                let p = candle_nn::ops::log_softmax(&m.forward(&x, 0)?.flatten_all()?, 0)?;
                sum -= f64::from(p.get(ids[end] as usize)?.to_scalar::<f32>()?);
                n += 1.0;
            }
            Ok(sum / n)
        };
        assert!(
            (loss(&mut m)? - before).abs() < 0.02,
            "{} {before}",
            loss(&mut m)?
        );
        m.set_lora(Some(made.lora))?;
        assert!(
            (loss(&mut m)? - after).abs() < 0.02,
            "{} {after}",
            loss(&mut m)?
        );
        Ok(())
    }

    /// Stopped part way and taken up again, it ends as if it had never stopped being taught: every group counted
    /// once, and what it learned kept.
    #[test]
    fn carries_on_from_where_it_was_stopped() -> Result<()> {
        let dir = tiny::dir("place")?;
        let (w, t) = (tiny::weights(&dir)?, tokenizer(&dir)?);
        let all = [
            example("who has it ?", "Priya"),
            example("where is the key ?", "on the hook"),
            example("kiln opens ?", "at nine"),
        ];
        let plan = Plan {
            rounds: 12,
            rate: 0.02,
            ..Plan::default()
        };
        let (mut place, mut seen, mut rounds) = (None, Vec::new(), 0);
        let made = loop {
            let mut here = 0;
            let got = teach_from(
                &mut place,
                &w,
                &t,
                &Device::Cpu,
                &all,
                &[],
                &plan,
                &mut |s| {
                    if let Step::Learning { done, .. } = s {
                        seen.push(done);
                        here += 1;
                        return here < 5;
                    }
                    true
                },
            );
            match got {
                Ok(m) => break m,
                Err(e) if e.0 == STOPPED && place.is_some() => {
                    rounds += 1;
                    // (Fusion closed meanwhile)
                    if let Some(p) = &place {
                        p.save(&dir.join("place"))?;
                    }
                    place = Place::load(&dir.join("place"));
                    assert!(place.is_some());
                }
                Err(e) => return Err(e),
            }
        };
        assert!(rounds >= 2, "stopped {rounds} times");
        assert_eq!(seen, (1..=seen.len()).collect::<Vec<_>>());
        assert!(
            made.last_loss < made.first_loss * 0.7,
            "{} {}",
            made.first_loss,
            made.last_loss
        );
        Ok(())
    }

    /// Told to stop it does, and with nothing short enough to learn from it says so.
    #[test]
    fn stops_when_told_and_wants_something_to_learn() -> Result<()> {
        let dir = tiny::dir("stops")?;
        let (w, t) = (tiny::weights(&dir)?, tokenizer(&dir)?);
        let one = [example("who has it ?", "Priya")];
        let e = teach(
            &w,
            &t,
            &Device::Cpu,
            &one,
            &[],
            &Plan::default(),
            &mut |s| !matches!(s, Step::Learning { .. }),
        );
        assert_eq!(e.err().map(|e| e.0).as_deref(), Some(STOPPED));
        assert!(
            teach(
                &w,
                &t,
                &Device::Cpu,
                &[],
                &[],
                &Plan::default(),
                &mut |_| true
            )
            .is_err()
        );
        let long = [example(&"key ".repeat(LONGEST), "Priya")];
        assert!(
            teach(
                &w,
                &t,
                &Device::Cpu,
                &long,
                &[],
                &Plan::default(),
                &mut |_| true
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn says_what_memory_it_takes() -> Result<()> {
        let dir = tiny::dir("room")?;
        let w = tiny::weights(&dir)?;
        let few = room(&w, 100, true)?;
        assert!(few > std::fs::metadata(&w).map_or(0, |m| m.len()));
        assert!(room(&w, 100, false)? > few, "the faster way keeps more");
        assert!(room(&w, 10_000, true)? > few, "more examples keep more");
        assert_eq!(
            room(&w, MOST_TOKENS, true)?,
            room(&w, MOST_TOKENS * 3, true)?,
            "no more are read than that"
        );
        assert!(room(&dir.join("nothing"), 100, true).is_err());
        Ok(())
    }

    #[test]
    fn examples_from_messages() {
        let m = |r: &str, c: &str| json!({"role": r, "content": c});
        let e = Example::of(&[m("user", "Hi"), m("assistant", " Hello ")]);
        assert_eq!(e.as_ref().map(|e| e.answer.as_str()), Some("Hello"));
        assert!(e.is_some_and(|e| e.prompt.ends_with("<|im_start|>assistant\n")));
        assert!(Example::of(&[m("user", "Hi")]).is_none());
        assert!(Example::of(&[m("assistant", "Hello")]).is_none());
        assert_eq!(thinned(vec![(vec![1; 10], 1); 10], 50).len(), 5);
        assert!(Plan::of(20).rounds > Plan::of(2000).rounds);
    }
}
