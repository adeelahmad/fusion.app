//! Google's Gemma 4 E2B (Apache-2.0), which reads words, looks at pictures and hears speech: its layers over the
//! quantized weights Google gives (a GGUF file made with quantization in mind). What it sees and hears comes in as rows
//! already made by its two encoders (`fusion-ml`'s `gemma`), put among the words' own.
//!
//! What sets it apart from [`crate::qwen`]:
//! - Every layer is told each word again, by a small row of its own ("per-layer embeddings", 1.9 GB of the file).
//!   They stay in the file, as the words' table does: a word's row is read when it's needed. The rest takes 1.4 GB.
//! - Four layers of five look back 512 tokens only, each kind with its own turning of positions.
//! - The last 20 layers make no keys and values: they ask those of the last layer of their kind before them. A
//!   prompt therefore goes through the first 15 alone, but for its last token.
//!
//! [`GemmaChat`] is the conversation around it: Gemma's own way of writing turns, tools and calls.

use std::path::Path;

use candle_core::quantized::{QMatMul, gguf_file};
use candle_core::{DType, Device, Module, Tensor};
use candle_nn::kv_cache::KvCache;
use candle_transformers::generation::Sampling;
use serde_json::{Map, Value};
use tokenizers::Tokenizer;

use crate::chat::{Reply, Sample};
use crate::fetch::HubFile;
use crate::qwen::Words;
use crate::{Error, Result};

/// The name the model goes by in Fusion's settings and in `/v1/models`.
pub const MODEL: &str = "gemma-4-e2b-it";
/// The quantized weights.
pub const WEIGHTS: HubFile = HubFile {
    repo: "google/gemma-4-E2B-it-qat-q4_0-gguf",
    revision: "675cff42a74c774d6cb76f76d8eacb49b48c9b93",
    path: "gemma-4-E2B_q4_0-it.gguf",
    size: 3_349_516_256,
    sha256: "fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634",
};
/// Its tokenizer.
pub const TOKENIZER: HubFile = HubFile {
    repo: "onnx-community/gemma-4-E2B-it-ONNX",
    revision: "6f21c99d7e18237f8d2ce92aadfdbfeba877f63a",
    path: "tokenizer.json",
    size: 19_439_251,
    sha256: "47bd35616c7c782aaca6ccf48c75f3461d5877170984b8836b375107d0a9f566",
};
/// The most tokens a prompt and its reply may take together here (the model reads 128k; a CPU is slow past this).
pub const CONTEXT: usize = 8192;

/// Tokens of a prompt read at once.
const CHUNK: usize = 256;
/// The buffers of keys and values grow by this many tokens.
const GROW: usize = 1024;
/// The token read in place of a picture's or a sound's, where a layer is told the word again.
const PAD: u32 = 0;

/// The model's sizes, read from its file.
#[derive(Debug, Clone, PartialEq)]
struct Sizes {
    layers: usize,
    hidden: usize,
    /// Numbers each layer is told a word in.
    told: usize,
    heads: usize,
    kv_heads: usize,
    /// How far back the layers that look back a little do.
    window: usize,
    eps: f32,
    /// The scores are kept within this.
    cap: f64,
    /// For each layer, whether it looks back `window` tokens only.
    near: Vec<bool>,
    /// The layers that make keys and values of their own come first: how many.
    making: usize,
}

impl Sizes {
    fn of(ct: &gguf_file::Content) -> Result<Sizes> {
        let get = |k: &str| {
            let k = format!("gemma4.{k}");
            ct.metadata
                .get(&k)
                .ok_or_else(|| Error(format!("Gemma's file has no {k}")))
        };
        let n = |k: &str| -> Result<usize> { Ok(get(k)?.to_u32()? as usize) };
        let layers = n("block_count")?;
        let near = get("attention.sliding_window_pattern")?
            .to_vec()?
            .iter()
            .map(|v| Ok(v.to_bool()?))
            .collect::<Result<Vec<_>>>()?;
        let making = layers.saturating_sub(n("attention.shared_kv_layers")?);
        if near.len() != layers
            || !near[..making].contains(&true)
            || !near[..making].contains(&false)
        {
            return Err(Error("Gemma's file has layers Fusion can't read".into()));
        }
        Ok(Sizes {
            layers,
            hidden: n("embedding_length")?,
            told: n("embedding_length_per_layer_input")?,
            heads: n("attention.head_count")?,
            kv_heads: n("attention.head_count_kv")?,
            window: n("attention.sliding_window")?,
            eps: get("attention.layer_norm_rms_epsilon")?.to_f32()?,
            cap: f64::from(get("final_logit_softcapping")?.to_f32()?),
            near,
            making,
        })
    }

    /// The layer whose keys and values layer `i` asks.
    fn asks(&self, i: usize) -> usize {
        if i < self.making {
            return i;
        }
        (0..self.making)
            .rev()
            .find(|j| self.near[*j] == self.near[i])
            .unwrap_or(0)
    }
}

/// `(cos, sin)` of positions 0 to `n`, for heads of `dim` numbers of which the first `turned` turn.
fn rotary(
    dim: usize,
    turned: usize,
    base: f32,
    n: usize,
    device: &Device,
) -> Result<(Tensor, Tensor)> {
    let theta: Vec<f32> = (0..dim / 2)
        .map(|i| {
            if i * 2 < turned {
                1f32 / base.powf((2 * i) as f32 / dim as f32)
            } else {
                0.0
            }
        })
        .collect();
    let at = Tensor::arange(0, n as u32, device)?
        .to_dtype(DType::F32)?
        .reshape((n, 1))?
        .matmul(&Tensor::from_vec(theta, (1, dim / 2), device)?)?;
    Ok((at.cos()?, at.sin()?))
}

/// The keys and values a layer makes, and how it makes them.
struct Makes {
    k: QMatMul,
    v: QMatMul,
    k_norm: Tensor,
}

struct Layer {
    q: QMatMul,
    makes: Option<Makes>,
    out: QMatMul,
    q_norm: Tensor,
    gate: QMatMul,
    up: QMatMul,
    down: QMatMul,
    attn_norm: Tensor,
    attn_after: Tensor,
    ffn_norm: Tensor,
    ffn_after: Tensor,
    /// What it does with the word it's told: narrowed to it, multiplied, and widened back.
    told_in: QMatMul,
    told_out: QMatMul,
    told_after: Tensor,
    scale: f64,
}

impl Layer {
    fn read(
        ct: &gguf_file::Content,
        file: &mut std::fs::File,
        i: usize,
        makes: bool,
        device: &Device,
    ) -> Result<Layer> {
        let mut at = |name: &str| ct.tensor(file, &format!("blk.{i}.{name}.weight"), device);
        let mats = [
            "attn_q",
            "attn_output",
            "ffn_gate",
            "ffn_up",
            "ffn_down",
            "inp_gate",
            "proj",
        ]
        .iter()
        .map(|n| QMatMul::from_qtensor(at(n)?))
        .collect::<candle_core::Result<Vec<_>>>()?;
        let Ok([q, out, gate, up, down, told_in, told_out]) = <[QMatMul; 7]>::try_from(mats) else {
            return Err(Error("a layer of Gemma's file is short".into()));
        };
        let makes = if makes {
            Some(Makes {
                k: QMatMul::from_qtensor(at("attn_k")?)?,
                v: QMatMul::from_qtensor(at("attn_v")?)?,
                k_norm: at("attn_k_norm")?.dequantize(device)?,
            })
        } else {
            None
        };
        let mut plain = |name: &str| at(name)?.dequantize(device);
        Ok(Layer {
            q,
            makes,
            out,
            q_norm: plain("attn_q_norm")?,
            gate,
            up,
            down,
            attn_norm: plain("attn_norm")?,
            attn_after: plain("post_attention_norm")?,
            ffn_norm: plain("ffn_norm")?,
            ffn_after: plain("post_ffw_norm")?,
            told_in,
            told_out,
            told_after: plain("post_norm")?,
            scale: f64::from(
                plain("layer_output_scale")?
                    .flatten_all()?
                    .to_vec1::<f32>()?
                    .first()
                    .copied()
                    .unwrap_or(1.0),
            ),
        })
    }
}

/// What came from a picture or a sound: where its rows go among the tokens, and the rows (`[n, hidden]`).
pub type Rows = (usize, Tensor);

/// The model.
pub struct Gemma {
    sizes: Sizes,
    words: Words,
    /// Each layer's own rows of the words.
    told: Words,
    told_from: QMatMul,
    told_norm: Tensor,
    ones: Tensor,
    layers: Vec<Layer>,
    norm: Tensor,
    output: QMatMul,
    /// Of the layers that look near, and of the others.
    near: (Tensor, Tensor),
    far: (Tensor, Tensor),
    kept: Vec<KvCache>,
    device: Device,
}

impl Gemma {
    /// The model from its GGUF file, reading at most `context` tokens at once.
    pub fn load(path: &Path, context: usize, device: &Device) -> Result<Gemma> {
        let open =
            || std::fs::File::open(path).map_err(|e| Error(format!("{}: {e}", path.display())));
        let mut file = open()?;
        let ct = gguf_file::Content::read(&mut file)
            .map_err(|e| Error(format!("Gemma's file didn't read: {e}")))?;
        let sizes = Sizes::of(&ct)?;
        let num = |k: &str| -> Result<f32> {
            Ok(ct
                .metadata
                .get(k)
                .ok_or_else(|| Error(format!("Gemma's file has no {k}")))?
                .to_f32()?)
        };
        let dim = |k: &str| -> Result<usize> {
            Ok(ct
                .metadata
                .get(k)
                .ok_or_else(|| Error(format!("Gemma's file has no {k}")))?
                .to_u32()? as usize)
        };
        let far = dim("gemma4.attention.key_length")?;
        let near = dim("gemma4.attention.key_length_swa")?;
        let layers = (0..sizes.layers)
            .map(|i| Layer::read(&ct, &mut file, i, i < sizes.making, device))
            .collect::<Result<Vec<_>>>()?;
        let mut of = |name: &str| ct.tensor(&mut file, name, device);
        Ok(Gemma {
            told_from: QMatMul::from_qtensor(of("per_layer_model_proj.weight")?)?,
            told_norm: of("per_layer_proj_norm.weight")?.dequantize(device)?,
            norm: of("output_norm.weight")?.dequantize(device)?,
            // the words' own weights are used both ways
            output: QMatMul::from_qtensor(of("token_embd.weight")?)?,
            words: Words::of(&ct, open()?, "token_embd.weight", sizes.hidden)?,
            told: Words::of(
                &ct,
                open()?,
                "per_layer_token_embd.weight",
                sizes.told * sizes.layers,
            )?,
            ones: Tensor::ones(near, DType::F32, device)?,
            near: rotary(
                near,
                near,
                num("gemma4.rope.freq_base_swa")?,
                context,
                device,
            )?,
            // (a quarter of a far head's numbers turn)
            far: rotary(far, far / 4, num("gemma4.rope.freq_base")?, context, device)?,
            kept: vec![KvCache::new(2, GROW); sizes.making],
            layers,
            sizes,
            device: device.clone(),
        })
    }

    /// Forgets the conversation read so far, and gives its memory back.
    pub fn clear(&mut self) {
        self.kept.fill(KvCache::new(2, GROW));
    }

    /// Forgets all but the first `tokens` read.
    fn back_to(&mut self, tokens: usize) -> Result<()> {
        crate::qwen::back_to(&mut self.kept, tokens)
    }

    /// The numbers in a row it reads.
    pub fn width(&self) -> usize {
        self.sizes.hidden
    }

    /// What `n` tokens ending a stretch of `all` may look at, for the layers that look near (or not).
    fn mask(&self, n: usize, all: usize, near: bool) -> candle_core::Result<Option<Tensor>> {
        let window = if near { self.sizes.window } else { usize::MAX };
        if n == 1 && all <= window {
            return Ok(None);
        }
        let cells: Vec<f32> = (all - n..all)
            .flat_map(|i| {
                (0..all).map(move |j| {
                    if j > i || i - j >= window {
                        f32::NEG_INFINITY
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        Tensor::from_vec(cells, (n, all), &self.device).map(Some)
    }

    fn attention(&mut self, i: usize, x: &Tensor, pos: usize, last: usize) -> Result<Tensor> {
        let (batch, tokens, _) = x.dims3()?;
        let (heads, kv_heads, eps) = (self.sizes.heads, self.sizes.kv_heads, self.sizes.eps);
        let near = self.sizes.near[i];
        let (cos, sin) = if near { &self.near } else { &self.far };
        let turn = |y: &Tensor, from: usize, n: usize| {
            candle_nn::rotary_emb::rope(y, &cos.narrow(0, from, n)?, &sin.narrow(0, from, n)?)
        };
        let split = |y: Tensor, n: usize| {
            y.reshape((batch, tokens, n, ()))?
                .transpose(1, 2)?
                .contiguous()
        };
        let layer = &self.layers[i];
        let from = pos + last - tokens;
        let q = split(layer.q.forward(x)?, heads)?;
        let head_dim = q.dim(3)?;
        let q = turn(
            &candle_nn::ops::rms_norm(&q, &layer.q_norm, eps)?,
            from,
            tokens,
        )?;
        if let Some(m) = &layer.makes {
            let k = split(m.k.forward(x)?, kv_heads)?;
            let k = turn(&candle_nn::ops::rms_norm(&k, &m.k_norm, eps)?, from, tokens)?;
            let v = split(m.v.forward(x)?, kv_heads)?;
            let ones = if head_dim == self.ones.dim(0)? {
                self.ones.clone()
            } else {
                Tensor::ones(head_dim, DType::F32, &self.device)?
            };
            let v = candle_nn::ops::rms_norm(&v, &ones, eps)?;
            self.kept[i].append(&k, &v)?;
        }
        let of = &self.kept[self.sizes.asks(i)];
        let (Some(k), Some(v)) = (of.k()?, of.v()?) else {
            return Err(Error("Gemma has nothing kept to look back at".into()));
        };
        // the near layers never need more than the window and the tokens at hand
        let all = k.dim(2)?;
        let used = if near {
            all.min(self.sizes.window + tokens - 1)
        } else {
            all
        };
        let (k, v) = if used < all {
            (
                k.narrow(2, all - used, used)?.contiguous()?,
                v.narrow(2, all - used, used)?.contiguous()?,
            )
        } else {
            (k, v)
        };
        // the heads that share keys and values ask them together
        let each = heads / kv_heads;
        let q = q.reshape((batch, kv_heads, each * tokens, head_dim))?;
        let mut att = q.matmul(&k.transpose(2, 3)?)?;
        if let Some(m) = self.mask(tokens, used, near)? {
            att = att
                .reshape((batch, kv_heads, each, tokens, used))?
                .broadcast_add(&m)?
                .reshape((batch, kv_heads, each * tokens, used))?;
        }
        let y = candle_nn::ops::softmax_last_dim(&att)?
            .matmul(&v)?
            .reshape((batch, heads, tokens, head_dim))?
            .transpose(1, 2)?
            .reshape((batch, tokens, heads * head_dim))?;
        Ok(self.layers[i].out.forward(&y)?)
    }

    fn layer(
        &mut self,
        i: usize,
        x: &Tensor,
        told: &Tensor,
        pos: usize,
        last: usize,
    ) -> Result<Tensor> {
        let eps = self.sizes.eps;
        let norm = |x: &Tensor, w: &Tensor| candle_nn::ops::rms_norm(x, w, eps);
        let h = norm(x, &self.layers[i].attn_norm)?;
        let h = self.attention(i, &h, pos, last)?;
        let l = &self.layers[i];
        let x = (norm(&h, &l.attn_after)? + x)?;
        let h = norm(&x, &l.ffn_norm)?;
        let h = l
            .down
            .forward(&(l.gate.forward(&h)?.gelu()? * l.up.forward(&h)?)?)?;
        let x = (norm(&h, &l.ffn_after)? + x)?;
        let h = l
            .told_out
            .forward(&(l.told_in.forward(&x)?.gelu()? * told)?)?;
        Ok(((norm(&h, &l.told_after)? + x)? * l.scale)?)
    }

    /// The scores of the token after `ids`, which come at `pos` in the conversation. `rows` go in the place of
    /// tokens that stand for a picture or a sound (their places count from the start of `ids`).
    pub fn forward(&mut self, ids: &[u32], rows: &[Rows], pos: usize) -> Result<Tensor> {
        let mut at = 0;
        loop {
            let n = (ids.len() - at).min(CHUNK);
            let end = at + n == ids.len();
            let x = self.some(&ids[at..at + n], at, rows, pos + at, end)?;
            at += n;
            if end {
                let x = candle_nn::ops::rms_norm(&x, &self.norm, self.sizes.eps)?;
                let y = (self.output.forward(&x.squeeze(1)?)? / self.sizes.cap)?;
                return Ok((y.tanh()? * self.sizes.cap)?);
            }
        }
    }

    /// A few tokens, `at` being where they start among those asked about; whether they end them.
    fn some(
        &mut self,
        ids: &[u32],
        at: usize,
        rows: &[Rows],
        pos: usize,
        end: bool,
    ) -> Result<Tensor> {
        let n = ids.len();
        let (hidden, told_width) = (self.sizes.hidden, self.sizes.told);
        let mut plain = ids.to_vec();
        let mut x = (self.words.rows(ids, &self.device)? * (hidden as f64).sqrt())?;
        for (from, r) in rows {
            let (from, to) = (*from, from + r.dim(0)?);
            let (a, b) = (from.max(at), to.min(at + n));
            if a >= b {
                continue;
            }
            plain[a - at..b - at].fill(PAD);
            let r = r.narrow(0, a - from, b - a)?.to_device(&self.device)?;
            let parts = [x.narrow(0, 0, a - at)?, r, x.narrow(0, b - at, at + n - b)?];
            let parts: Vec<&Tensor> = parts.iter().filter(|p| p.elem_count() > 0).collect();
            x = Tensor::cat(&parts, 0)?;
        }
        let x0 = x.unsqueeze(0)?;
        // each layer's word: its own row of the word, and what the word's row in the model says
        let shape = (n, self.sizes.layers, told_width);
        let own =
            (self.told.rows(&plain, &self.device)?.reshape(shape)? * (told_width as f64).sqrt())?;
        let said = (self.told_from.forward(&x0)? / (hidden as f64).sqrt())?.reshape(shape)?;
        let said = candle_nn::ops::rms_norm(&said, &self.told_norm, self.sizes.eps)?;
        let told = ((own + said)? * std::f64::consts::FRAC_1_SQRT_2)?;
        let mut x = x0;
        for i in 0..self.sizes.layers {
            if i == self.sizes.making {
                if !end {
                    break;
                }
                x = x.narrow(1, n - 1, 1)?.contiguous()?;
            }
            let now = x.dim(1)?;
            let t = told
                .narrow(1, i, 1)?
                .narrow(0, n - now, now)?
                .reshape((1, now, told_width))?;
            x = self.layer(i, &x, &t, pos, n)?;
        }
        Ok(x)
    }
}

/// A picture or a sound in a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Picture,
    Sound,
}

impl Media {
    /// The token that stands for one of its rows, and those before and after them.
    fn tokens(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Media::Picture => ("<|image|>", "<|image>", "<image|>"),
            Media::Sound => ("<|audio|>", "<|audio>", "<audio|>"),
        }
    }
}

const QUOTE: &str = "<|\"|>";

/// A value as Gemma writes one in a tool's description, call or answer.
fn argument(v: &Value, quoted_names: bool) -> String {
    match v {
        Value::String(s) => format!("{QUOTE}{s}{QUOTE}"),
        Value::Object(m) => {
            let inside: Vec<String> = sorted(m)
                .into_iter()
                .map(|(k, v)| {
                    let k = if quoted_names {
                        format!("{QUOTE}{k}{QUOTE}")
                    } else {
                        k.clone()
                    };
                    format!("{k}:{}", argument(v, quoted_names))
                })
                .collect();
            format!("{{{}}}", inside.join(","))
        }
        Value::Array(a) => {
            let inside: Vec<String> = a.iter().map(|v| argument(v, quoted_names)).collect();
            format!("[{}]", inside.join(","))
        }
        v => v.to_string(),
    }
}

/// By name, small and capital letters together, as the template sorts them.
fn sorted(m: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut all: Vec<_> = m.iter().collect();
    all.sort_by_key(|(k, _)| k.to_lowercase());
    all
}

fn upper(v: &Value) -> String {
    match v {
        Value::String(s) => argument(&Value::String(s.to_uppercase()), true),
        Value::Array(a) => format!("[{}]", a.iter().map(upper).collect::<Vec<_>>().join(",")),
        v => argument(v, true),
    }
}

/// The fields of a tool's settings.
fn fields(m: &Map<String, Value>) -> String {
    let mut out = Vec::new();
    for (name, v) in sorted(m) {
        out.push(format!("{name}:{}", field(v)));
    }
    out.join(",")
}

/// One of them (or a tool's settings as a whole).
fn field(v: &Value) -> String {
    let kind = v.get("type").cloned().unwrap_or(Value::Null);
    let is = |k: &str| kind.as_str().is_some_and(|t| t.eq_ignore_ascii_case(k));
    let mut out = Vec::new();
    if let Some(d) = v.get("description").filter(|d| d.is_string()) {
        out.push(format!("description:{}", argument(d, true)));
    }
    if let Some(e) = v.get("enum").filter(|_| is("string")) {
        out.push(format!("enum:{}", argument(e, true)));
    }
    if let Some(Value::Object(items)) = v.get("items").filter(|_| is("array")) {
        let inside: Vec<String> = sorted(items)
            .into_iter()
            .map(|(k, v)| match (k.as_str(), v) {
                ("properties", Value::Object(m)) => format!("properties:{{{}}}", fields(m)),
                ("type", v) => format!("type:{}", upper(v)),
                (k, v) => format!("{k}:{}", argument(v, true)),
            })
            .collect();
        out.push(format!("items:{{{}}}", inside.join(",")));
    }
    if v.get("nullable") == Some(&Value::Bool(true)) {
        out.push("nullable:true".into());
    }
    if is("object") {
        if let Some(Value::Object(m)) = v.get("properties") {
            out.push(format!("properties:{{{}}}", fields(m)));
        }
        if let Some(r) = v
            .get("required")
            .and_then(Value::as_array)
            .filter(|r| !r.is_empty())
        {
            out.push(format!(
                "required:{}",
                argument(&Value::Array(r.clone()), true)
            ));
        }
    }
    if !kind.is_null() {
        out.push(format!("type:{}", upper(&kind)));
    }
    format!("{{{}}}", out.join(","))
}

/// A tool as Gemma is told of it.
fn tool(t: &Value) -> String {
    let f = t.get("function").unwrap_or(t);
    let text = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or_default();
    let mut out = format!(
        "<|tool>declaration:{}{{description:{QUOTE}{}{QUOTE}",
        text("name"),
        text("description")
    );
    if let Some(p) = f.get("parameters").filter(|p| p.is_object()) {
        out.push_str(",parameters:");
        out.push_str(&field(p));
    }
    out.push_str("}<tool|>");
    out
}

/// A model's words without what it thought first.
fn said(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("<|channel>") {
        out.push_str(&rest[..at]);
        match rest[at..].find("<channel|>") {
            Some(end) => rest = &rest[at + end + "<channel|>".len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// A message's words, with the mark of each picture and sound where it stands. The kinds found go to `media`.
fn words(content: &Value, media: &mut Vec<Media>) -> String {
    match content {
        Value::String(s) => s.trim().to_string(),
        Value::Array(parts) => {
            let mut out = String::new();
            for p in parts {
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("text");
                let m = match kind {
                    "image_url" | "image" => Some(Media::Picture),
                    "input_audio" | "audio" => Some(Media::Sound),
                    _ => None,
                };
                if let Some(m) = m {
                    media.push(m);
                    out.push_str(m.tokens().0);
                } else if let Some(t) = p.as_str().or_else(|| p.get("text").and_then(Value::as_str))
                {
                    if !out.is_empty() && !out.ends_with("|>") {
                        out.push('\n');
                    }
                    out.push_str(t.trim());
                }
            }
            out
        }
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// The conversation as the model reads it (Gemma 4's chat template), ending where its reply starts, and the pictures
/// and sounds in it, in order, each standing as one mark.
pub fn render(messages: &[Value], tools: &[Value]) -> (String, Vec<Media>) {
    let role = |m: &Value| {
        m.get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string()
    };
    let content = |m: &Value| m.get("content").cloned().unwrap_or(Value::Null);
    let mut media = Vec::new();
    let mut out = String::from("<bos>");
    let first = messages
        .first()
        .filter(|m| matches!(role(m).as_str(), "system" | "developer"));
    if first.is_some() || !tools.is_empty() {
        out.push_str("<|turn>system\n");
        if let Some(m) = first {
            out.push_str(&words(&content(m), &mut media));
        }
        for t in tools {
            out.push_str(&tool(t));
        }
        out.push_str("<turn|>\n");
    }
    let rest = &messages[usize::from(first.is_some())..];
    // the model's turn stays open while tools answer it
    let mut open = false;
    for (i, m) in rest.iter().enumerate() {
        let r = role(m);
        if matches!(r.as_str(), "tool" | "function") {
            continue; // (written with the call it answers)
        }
        let model = r == "assistant";
        if !(model && open) {
            let r = match r.as_str() {
                "assistant" => "model",
                "developer" => "system",
                r => r,
            };
            out.push_str(&format!("<|turn>{r}\n"));
        }
        let calls = m
            .get("tool_calls")
            .and_then(Value::as_array)
            .filter(|c| model && !c.is_empty());
        for c in calls.into_iter().flatten() {
            let f = c.get("function").unwrap_or(c);
            let name = f.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = match f.get("arguments") {
                Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
                Some(v) => v.clone(),
                None => Value::Null,
            };
            let inside: Vec<String> = args
                .as_object()
                .map(sorted)
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| format!("{k}:{}", argument(v, false)))
                .collect();
            out.push_str(&format!(
                "<|tool_call>call:{name}{{{}}}<tool_call|>",
                inside.join(",")
            ));
        }
        let mut answered = false;
        if let Some(calls) = calls {
            for a in rest[i + 1..]
                .iter()
                .take_while(|m| matches!(role(m).as_str(), "tool" | "function"))
            {
                let id = a.get("tool_call_id");
                let name = calls
                    .iter()
                    .find(|c| id.is_some() && c.get("id") == id)
                    .and_then(|c| c.pointer("/function/name"))
                    .or_else(|| a.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let mut none = Vec::new();
                let says = argument(&Value::String(words(&content(a), &mut none)), false);
                out.push_str(&format!(
                    "<|tool_response>response:{name}{{value:{says}}}<tool_response|>"
                ));
                answered = true;
            }
        }
        let text = words(&content(m), &mut media);
        let text = if model {
            said(&text).trim().to_string()
        } else {
            text
        };
        out.push_str(&text);
        open = answered && text.is_empty();
        if !open {
            out.push_str("<turn|>\n");
        }
    }
    if !open {
        out.push_str("<|turn>model\n");
    }
    (out, media)
}

/// A value written the way [`argument`] writes one, and what's left after it.
fn read_value(s: &str) -> Option<(Value, &str)> {
    if let Some(rest) = s.strip_prefix(QUOTE) {
        let end = rest.find(QUOTE)?;
        return Some((
            Value::String(rest[..end].into()),
            &rest[end + QUOTE.len()..],
        ));
    }
    if let Some(mut rest) = s.strip_prefix('[') {
        let mut out = Vec::new();
        loop {
            if let Some(after) = rest.strip_prefix(']') {
                return Some((Value::Array(out), after));
            }
            let (v, after) = read_value(rest)?;
            out.push(v);
            rest = after.strip_prefix(',').unwrap_or(after);
        }
    }
    if s.starts_with('{') {
        return read_fields(s).map(|(m, rest)| (Value::Object(m), rest));
    }
    let end = s.find([',', '}', ']']).unwrap_or(s.len());
    let word = s[..end].trim();
    if word.is_empty() {
        return None;
    }
    Some((
        serde_json::from_str(word).unwrap_or_else(|_| Value::String(word.trim_matches('"').into())),
        &s[end..],
    ))
}

fn read_fields(s: &str) -> Option<(Map<String, Value>, &str)> {
    let mut rest = s.strip_prefix('{')?;
    let mut out = Map::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('}') {
            return Some((out, after));
        }
        let (name, after) = rest.split_once(':')?;
        let (v, after) = read_value(after)?;
        out.insert(name.trim().replace(QUOTE, "").trim_matches('"').into(), v);
        rest = after.strip_prefix(',').unwrap_or(after);
    }
}

/// The calls a reply makes (name, arguments as a JSON object), and its words with the calls taken out. A call that
/// doesn't read is left in the words.
pub fn tool_calls(reply: &str) -> (String, Vec<(String, Value)>) {
    const START: &str = "<|tool_call>";
    const END: &str = "<tool_call|>";
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut rest = reply;
    while let Some(at) = rest.find(START) {
        text.push_str(&rest[..at]);
        let after = &rest[at + START.len()..];
        let (body, next) = after.split_once(END).unwrap_or((after, ""));
        let call = body.trim().strip_prefix("call:").and_then(|b| {
            let brace = b.find('{')?;
            let (args, _) = read_fields(&b[brace..])?;
            Some((b[..brace].trim().to_string(), Value::Object(args)))
        });
        match call {
            Some(c) => calls.push(c),
            None => text.push_str(body),
        }
        rest = next;
    }
    text.push_str(rest);
    (text.trim().to_string(), calls)
}

/// The model and its tokenizer.
pub struct GemmaChat {
    model: Gemma,
    tokenizer: Tokenizer,
    stops: Vec<u32>,
    held: crate::chat::Held,
}

impl GemmaChat {
    /// The model from its files.
    pub fn load(weights: &Path, tokenizer: &Path, device: &Device) -> Result<GemmaChat> {
        let tokenizer = Tokenizer::from_file(tokenizer)
            .map_err(|e| Error(format!("Gemma's tokenizer didn't load: {e}")))?;
        // (once it has called a tool it waits for the answer)
        let stops = ["<eos>", "<turn|>", "<|tool_response>"]
            .iter()
            .filter_map(|t| tokenizer.token_to_id(t))
            .collect::<Vec<_>>();
        if stops.len() < 3 {
            return Err(Error("Gemma's tokenizer has no end-of-turn token".into()));
        }
        Ok(GemmaChat {
            model: Gemma::load(weights, CONTEXT, device)?,
            tokenizer,
            stops,
            held: crate::chat::Held::default(),
        })
    }

    fn encode(&self, text: &str) -> Result<Vec<u32>> {
        Ok(self
            .tokenizer
            .encode(text, false)
            .map_err(|e| Error(format!("the prompt didn't tokenize: {e}")))?
            .get_ids()
            .to_vec())
    }

    /// The number of tokens `text` takes.
    pub fn count(&self, text: &str) -> Result<usize> {
        Ok(self.encode(text)?.len())
    }

    /// A [`render`]ed conversation's tokens, and where the rows of its pictures and sounds go among them.
    fn placed(&self, prompt: &str, media: &[(Media, Tensor)]) -> Result<(Vec<u32>, Vec<Rows>)> {
        let mut ids = Vec::new();
        let mut rows: Vec<Rows> = Vec::new();
        let mut rest = prompt;
        for (kind, r) in media {
            let (mark, before, after) = kind.tokens();
            let (text, next) = rest
                .split_once(mark)
                .ok_or_else(|| Error("a picture or a sound has no place in the prompt".into()))?;
            ids.extend(self.encode(&format!("{text}{before}"))?);
            let one = self
                .tokenizer
                .token_to_id(mark)
                .ok_or_else(|| Error(format!("Gemma's tokenizer has no {mark}")))?;
            rows.push((ids.len(), r.clone()));
            ids.extend(std::iter::repeat_n(one, r.dim(0)?));
            ids.extend(self.encode(after)?);
            rest = next;
        }
        ids.extend(self.encode(rest)?);
        if ids.len() + 16 > CONTEXT {
            return Err(Error(format!(
                "the conversation is too long for Gemma here: {} tokens, it reads at most {CONTEXT}. Shorten it, or \
                 pick a larger model in Settings › AI",
                ids.len()
            )));
        }
        Ok((ids, rows))
    }

    /// How likely the reply is to start with each of `starts` (one token each), adding up to 1.
    pub fn first(
        &mut self,
        prompt: &str,
        media: &[(Media, Tensor)],
        starts: &[String],
    ) -> Result<Vec<f64>> {
        let (ids, rows) = self.placed(prompt, media)?;
        self.model.clear();
        let scores = self.model.forward(&ids, &rows, 0);
        self.model.clear();
        let scores = scores?.flatten_all()?.to_vec1::<f32>()?;
        let z = starts
            .iter()
            .map(|s| {
                self.tokenizer
                    .token_to_id(s)
                    .and_then(|i| scores.get(i as usize))
                    .map(|z| f64::from(*z))
                    .ok_or_else(|| Error(format!("{s} isn't one of Gemma's tokens")))
            })
            .collect::<Result<Vec<f64>>>()?;
        let top = z.iter().copied().fold(f64::MIN, f64::max);
        let e: Vec<f64> = z.iter().map(|z| (z - top).exp()).collect();
        let sum: f64 = e.iter().sum();
        Ok(e.iter().map(|e| e / sum).collect())
    }

    /// The reply to a [`render`]ed conversation. `media` has the rows of each picture and sound, in order. Each new
    /// piece of text goes to `piece` as it's made; `piece` returns false to stop.
    pub fn generate(
        &mut self,
        prompt: &str,
        media: &[(Media, Tensor)],
        sample: &Sample,
        piece: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Reply> {
        let (ids, rows) = self.placed(prompt, media)?;
        let sampling = if sample.temperature <= 0.0 {
            Sampling::ArgMax
        } else {
            Sampling::TopKThenTopP {
                k: 64,
                p: sample.top_p.clamp(0.05, 1.0),
                temperature: sample.temperature,
            }
        };
        // (pictures and sounds look alike as tokens, so a prompt with one is read whole)
        let same = if rows.is_empty() {
            self.held.same(&ids)
        } else {
            0
        };
        self.model.back_to(same)?;
        let (model, tokenizer) = (&mut self.model, &self.tokenizer);
        let mut read = |ids: &[u32], pos: usize| {
            let from = if pos == 0 { same } else { 0 };
            model.forward(&ids[from..], if pos == 0 { &rows } else { &[] }, pos + from)
        };
        let decode = |out: &[u32]| {
            tokenizer
                .decode(out, false)
                .map(|t| said(&t))
                .map_err(|e| Error(format!("the reply didn't decode: {e}")))
        };
        let reply = crate::chat::write(
            &mut read,
            &decode,
            ids.clone(),
            CONTEXT,
            &self.stops,
            sampling,
            1.0,
            sample,
            piece,
        );
        if sample.hold && rows.is_empty() && reply.is_ok() {
            self.held.ids = ids;
        } else {
            self.held.ids.clear();
            self.model.clear();
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_conversation_in_its_template() {
        let (p, media) = render(
            &[
                json!({"role": "system", "content": "Be brief."}),
                json!({"role": "user", "content": [
                    {"type": "image_url", "image_url": {"url": "x"}}, {"type": "text", "text": "What is it?"}
                ]}),
                json!({"role": "assistant", "content": "<|channel>thought\nhm<channel|>A cat."}),
                json!({"role": "user", "content": " Sure? "}),
            ],
            &[],
        );
        assert_eq!(
            p,
            "<bos><|turn>system\nBe brief.<turn|>\n<|turn>user\n<|image|>What is it?<turn|>\n\
             <|turn>model\nA cat.<turn|>\n<|turn>user\nSure?<turn|>\n<|turn>model\n"
        );
        assert_eq!(media, [Media::Picture]);
    }

    #[test]
    fn tools_their_calls_and_answers() {
        let t = json!({"type": "function", "function": {"name": "find", "description": "Finds things.", "parameters": {
        "type": "object", "required": ["q"], "properties": {
            "q": {"type": "string", "description": "words"}, "n": {"type": "integer"}
        }}}});
        let (p, _) = render(
            &[
                json!({"role": "user", "content": "Find cats"}),
                json!({"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "find", "arguments": "{\"q\": \"cats\", \"n\": 3}"}}
                ]}),
                json!({"role": "tool", "tool_call_id": "c1", "content": "2 found"}),
            ],
            &[t],
        );
        assert_eq!(
            p,
            "<bos><|turn>system\n<|tool>declaration:find{description:<|\"|>Finds things.<|\"|>,parameters:{\
             properties:{n:{type:<|\"|>INTEGER<|\"|>},q:{description:<|\"|>words<|\"|>,type:<|\"|>STRING<|\"|>}},\
             required:[<|\"|>q<|\"|>],type:<|\"|>OBJECT<|\"|>}}<tool|><turn|>\n<|turn>user\nFind cats<turn|>\n\
             <|turn>model\n<|tool_call>call:find{n:3,q:<|\"|>cats<|\"|>}<tool_call|>\
             <|tool_response>response:find{value:<|\"|>2 found<|\"|>}<tool_response|>"
        );
    }

    #[test]
    fn calls_read_from_a_reply() {
        let (text, calls) = tool_calls(
            "Looking.<|tool_call>call:find{q:<|\"|>cats, {big}<|\"|>,n:3,all:true,of:{a:[1,<|\"|>b<|\"|>]}}<tool_call|>",
        );
        assert_eq!(text, "Looking.");
        assert_eq!(
            calls,
            vec![(
                "find".to_string(),
                json!({"q": "cats, {big}", "n": 3, "all": true, "of": {"a": [1, "b"]}})
            )]
        );
        assert_eq!(tool_calls("<|tool_call>nothing<tool_call|>").1, vec![]);
    }

    /// The real model, when FUSION_GEMMA_DIR has its two files.
    #[test]
    fn answers_with_the_real_model() -> Result<()> {
        let Some(dir) = std::env::var_os("FUSION_GEMMA_DIR").map(std::path::PathBuf::from) else {
            return Ok(());
        };
        let started = std::time::Instant::now();
        let mut m = GemmaChat::load(
            &dir.join(WEIGHTS.path),
            &dir.join(TOKENIZER.path),
            &Device::Cpu,
        )?;
        println!("loaded in {:?}", started.elapsed());
        let sample = Sample {
            temperature: 0.0,
            max_tokens: 60,
            ..Sample::default()
        };
        let mut ask = |q: &str| -> Result<Reply> {
            let started = std::time::Instant::now();
            let (p, _) = render(&[json!({"role": "user", "content": q})], &[]);
            let r = m.generate(&p, &[], &sample, &mut |_| true)?;
            println!("{:?} {r:?}", started.elapsed());
            Ok(r)
        };
        assert!(
            ask("What is the capital of France? One word.")?
                .text
                .contains("Paris")
        );
        // longer than what the near layers look back at, and than what's read at once
        let long = format!(
            "The key is under the blue pot.\n{}\nWhere is the key? One short sentence.",
            "The garden has roses, tulips and a small path of stones. ".repeat(80)
        );
        assert!(ask(&long)?.text.to_lowercase().contains("blue pot"));
        ask("Write two sentences about the sea.")?;
        Ok(())
    }
}
