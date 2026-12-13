//! whisper.cpp's model file (the legacy `ggml` format whisper.cpp still loads): read, its weights handed to the
//! trainer as Hugging Face `safetensors`, and a LoRA adapter merged back into a copy of it, each changed weight in
//! the type it had (q5_0 stays q5_0), everything else copied byte for byte.
//!
//! The file: the magic `ggml`, eleven `i32` (n_vocab, n_audio_ctx, n_audio_state, n_audio_head, n_audio_layer,
//! n_text_ctx, n_text_state, n_text_head, n_text_layer, n_mels, ftype), the mel filters (`i32` n_mel, `i32` n_fft,
//! then `f32`s), the vocabulary (`i32` count, then each token as `u32` length and bytes), then the tensors to the
//! end: `i32` n_dims, `i32` name length, `i32` type, the dims innermost first, the name, the data (no padding).
//! Names are whisper.cpp's (`decoder.blocks.0.attn.query.weight`), mapped to and from Hugging Face's
//! (`model.decoder.layers.0.self_attn.q_proj.weight`) as whisper.cpp's `convert-h5-to-ggml.py` maps them.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use candle_core::quantized::{GgmlDType, QTensor, ggml_file::qtensor_from_ggml};
use candle_core::{DType, Device, Tensor};
use fusion_config::Result;
use serde::Serialize;
use serde_json::{Value, json};

use crate::store::value_error;

pub const MAGIC: u32 = 0x6767_6d6c;

/// The model's sizes, as the file has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Hparams {
    pub n_vocab: i32,
    pub n_audio_ctx: i32,
    pub n_audio_state: i32,
    pub n_audio_head: i32,
    pub n_audio_layer: i32,
    pub n_text_ctx: i32,
    pub n_text_state: i32,
    pub n_text_head: i32,
    pub n_text_layer: i32,
    pub n_mels: i32,
    pub ftype: i32,
}

impl Hparams {
    fn from(v: [i32; 11]) -> Hparams {
        Hparams {
            n_vocab: v[0],
            n_audio_ctx: v[1],
            n_audio_state: v[2],
            n_audio_head: v[3],
            n_audio_layer: v[4],
            n_text_ctx: v[5],
            n_text_state: v[6],
            n_text_head: v[7],
            n_text_layer: v[8],
            n_mels: v[9],
            ftype: v[10],
        }
    }

    pub fn to_array(self) -> [i32; 11] {
        [
            self.n_vocab,
            self.n_audio_ctx,
            self.n_audio_state,
            self.n_audio_head,
            self.n_audio_layer,
            self.n_text_ctx,
            self.n_text_state,
            self.n_text_head,
            self.n_text_layer,
            self.n_mels,
            self.ftype,
        ]
    }

    /// The Hugging Face repository whose tokenizer and settings match (the vocabulary and the special tokens are
    /// the same for every model of one family; the sizes come from the file).
    pub fn processor_repo(&self) -> &'static str {
        let english = self.n_vocab == 51864;
        match (self.n_mels, self.n_audio_layer, english) {
            (128, _, _) if self.n_text_layer <= 4 => "openai/whisper-large-v3-turbo",
            (128, _, _) => "openai/whisper-large-v3",
            (_, 4, true) => "openai/whisper-tiny.en",
            (_, 6, true) => "openai/whisper-base.en",
            (_, 12, true) => "openai/whisper-small.en",
            (_, 24, true) => "openai/whisper-medium.en",
            (_, 4, false) => "openai/whisper-tiny",
            (_, 6, false) => "openai/whisper-base",
            (_, 12, false) => "openai/whisper-small",
            (_, 24, false) => "openai/whisper-medium",
            _ => "openai/whisper-large-v2",
        }
    }
}

/// One tensor's record.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// whisper.cpp's name.
    pub name: String,
    /// The dims as the file has them: innermost first.
    pub ne: Vec<usize>,
    /// ggml's type number (0 f32, 1 f16, 2 q4_0, 3 q4_1, 6 q5_0, 7 q5_1, 8 q8_0, 10-14 k-quants).
    pub ttype: u32,
    /// Where its record starts, and where its data starts and how long it is.
    pub record: u64,
    pub offset: u64,
    pub len: u64,
}

impl Entry {
    /// The shape as PyTorch writes it: outermost first.
    pub fn shape(&self) -> Vec<usize> {
        self.ne.iter().rev().copied().collect()
    }

    pub fn elems(&self) -> usize {
        self.ne.iter().product()
    }
}

/// A model file, read (its tensors' places, not their data).
#[derive(Debug, Clone)]
pub struct Model {
    pub path: PathBuf,
    pub hparams: Hparams,
    /// Where the first tensor's record starts (everything before is copied as it is).
    pub header_len: u64,
    pub tensors: Vec<Entry>,
}

pub fn dtype(t: u32) -> Option<GgmlDType> {
    Some(match t {
        0 => GgmlDType::F32,
        1 => GgmlDType::F16,
        2 => GgmlDType::Q4_0,
        3 => GgmlDType::Q4_1,
        6 => GgmlDType::Q5_0,
        7 => GgmlDType::Q5_1,
        8 => GgmlDType::Q8_0,
        10 => GgmlDType::Q2K,
        11 => GgmlDType::Q3K,
        12 => GgmlDType::Q4K,
        13 => GgmlDType::Q5K,
        14 => GgmlDType::Q6K,
        30 => GgmlDType::BF16,
        _ => return None,
    })
}

fn bytes_of(t: u32, elems: usize) -> Option<u64> {
    let d = dtype(t)?;
    let bs = d.block_size();
    if bs == 0 || !elems.is_multiple_of(bs) {
        return None;
    }
    Some((elems / bs * d.type_size()) as u64)
}

fn io(e: std::io::Error, path: &Path) -> fusion_config::PyError {
    fusion_config::path::os_error(&e, &path.to_string_lossy())
}

fn bad(path: &Path, why: impl std::fmt::Display) -> fusion_config::PyError {
    value_error(format!(
        "{} isn't a whisper.cpp model Fusion can read: {why}",
        path.display()
    ))
}

fn read_i32(r: &mut impl Read) -> std::io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_le_bytes(b))
}

/// The file read: its sizes and where each tensor is. Reads only the records, not the weights.
pub fn open(path: &Path) -> Result<Model> {
    let f = File::open(path).map_err(|e| io(e, path))?;
    let total = f.metadata().map_err(|e| io(e, path))?.len();
    let mut r = BufReader::new(f);
    let magic = read_i32(&mut r).map_err(|e| bad(path, e))? as u32;
    if magic != MAGIC {
        return Err(bad(
            path,
            "it doesn't start with ggml (GGUF files and other formats aren't whisper.cpp's model files)",
        ));
    }
    let mut hp = [0i32; 11];
    for v in hp.iter_mut() {
        *v = read_i32(&mut r).map_err(|e| bad(path, e))?;
    }
    let hparams = Hparams::from(hp);
    let n_mel = read_i32(&mut r).map_err(|e| bad(path, e))?;
    let n_fft = read_i32(&mut r).map_err(|e| bad(path, e))?;
    if !(0..=1024).contains(&n_mel) || !(0..=4096).contains(&n_fft) {
        return Err(bad(path, "its mel filters' sizes are out of range"));
    }
    let mut pos: u64 = 4 + 44 + 8 + (n_mel as u64) * (n_fft as u64) * 4;
    r.seek(SeekFrom::Start(pos)).map_err(|e| io(e, path))?;
    let n_vocab = read_i32(&mut r).map_err(|e| bad(path, e))?;
    pos += 4;
    for _ in 0..n_vocab.max(0) {
        let len = read_i32(&mut r).map_err(|e| bad(path, e))? as u32 as u64;
        if len > 1024 {
            return Err(bad(path, "a token in its vocabulary is too long"));
        }
        pos += 4 + len;
        r.seek(SeekFrom::Start(pos)).map_err(|e| io(e, path))?;
    }
    let header_len = pos;
    let mut tensors = Vec::new();
    while pos < total {
        let record = pos;
        let n_dims = read_i32(&mut r).map_err(|e| bad(path, e))?;
        let name_len = read_i32(&mut r).map_err(|e| bad(path, e))?;
        let ttype = read_i32(&mut r).map_err(|e| bad(path, e))? as u32;
        if !(1..=4).contains(&n_dims) || !(1..=512).contains(&name_len) {
            return Err(bad(
                path,
                format!("a tensor's record at byte {record} is broken"),
            ));
        }
        let mut ne = Vec::with_capacity(n_dims as usize);
        for _ in 0..n_dims {
            ne.push(read_i32(&mut r).map_err(|e| bad(path, e))?.max(0) as usize);
        }
        let mut name = vec![0u8; name_len as usize];
        r.read_exact(&mut name).map_err(|e| bad(path, e))?;
        let name = String::from_utf8(name).map_err(|e| bad(path, e))?;
        let elems: usize = ne.iter().product();
        let len = bytes_of(ttype, elems).ok_or_else(|| {
            bad(
                path,
                format!("{name} has a type Fusion doesn't know ({ttype})"),
            )
        })?;
        let offset = record + 12 + 4 * n_dims as u64 + name_len as u64;
        pos = offset + len;
        if pos > total {
            return Err(bad(path, format!("{name} runs past the end of the file")));
        }
        tensors.push(Entry {
            name,
            ne,
            ttype,
            record,
            offset,
            len,
        });
        r.seek(SeekFrom::Start(pos)).map_err(|e| io(e, path))?;
    }
    if tensors.is_empty() {
        return Err(bad(path, "it has no weights"));
    }
    Ok(Model {
        path: path.to_path_buf(),
        hparams,
        header_len,
        tensors,
    })
}

impl Model {
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.tensors.iter().find(|t| t.name == name)
    }

    /// A tensor's raw bytes.
    pub fn raw(&self, e: &Entry) -> Result<Vec<u8>> {
        let mut f = File::open(&self.path).map_err(|x| io(x, &self.path))?;
        f.seek(SeekFrom::Start(e.offset))
            .map_err(|x| io(x, &self.path))?;
        let mut b = vec![0u8; e.len as usize];
        f.read_exact(&mut b).map_err(|x| io(x, &self.path))?;
        Ok(b)
    }

    /// A tensor as f32, in PyTorch's shape.
    pub fn tensor(&self, e: &Entry) -> Result<Tensor> {
        let d = dtype(e.ttype).ok_or_else(|| value_error(format!("{}: unknown type", e.name)))?;
        let raw = self.raw(e)?;
        let q = qtensor_from_ggml(d, &raw, e.shape(), &Device::Cpu).map_err(candle)?;
        q.dequantize(&Device::Cpu)
            .and_then(|t| t.to_dtype(DType::F32))
            .map_err(candle)
    }

    /// The sizes the trainer builds the model with (`fusion-base.json`): the file's, the feed-forward width read
    /// from its weights, and the repository whose tokenizer matches.
    pub fn about(&self) -> Value {
        let ffn = |side: &str| {
            self.get(&format!("{side}.blocks.0.mlp.0.weight"))
                .and_then(|e| e.ne.get(1).copied())
                .unwrap_or(4 * self.hparams.n_audio_state.max(0) as usize)
        };
        let h = self.hparams;
        json!({
            "format": "fusion-whisper-base/1",
            "file": self.path.to_string_lossy(),
            "hparams": h,
            "processor_repo": h.processor_repo(),
            "config": {
                "vocab_size": h.n_vocab,
                "num_mel_bins": h.n_mels,
                "d_model": h.n_audio_state,
                "encoder_layers": h.n_audio_layer,
                "encoder_attention_heads": h.n_audio_head,
                "decoder_layers": h.n_text_layer,
                "decoder_attention_heads": h.n_text_head,
                "encoder_ffn_dim": ffn("encoder"),
                "decoder_ffn_dim": ffn("decoder"),
                "max_source_positions": h.n_audio_ctx,
                "max_target_positions": h.n_text_ctx,
            },
        })
    }
}

pub fn candle(e: candle_core::Error) -> fusion_config::PyError {
    value_error(format!("the weights couldn't be worked on: {e}"))
}

/// whisper.cpp's name for a part of a block, from Hugging Face's.
const PARTS: [(&str, &str); 13] = [
    ("self_attn.k_proj", "attn.key"),
    ("self_attn.q_proj", "attn.query"),
    ("self_attn.v_proj", "attn.value"),
    ("self_attn.out_proj", "attn.out"),
    ("self_attn_layer_norm", "attn_ln"),
    ("encoder_attn.k_proj", "cross_attn.key"),
    ("encoder_attn.q_proj", "cross_attn.query"),
    ("encoder_attn.v_proj", "cross_attn.value"),
    ("encoder_attn.out_proj", "cross_attn.out"),
    ("encoder_attn_layer_norm", "cross_attn_ln"),
    ("fc1", "mlp.0"),
    ("fc2", "mlp.2"),
    ("final_layer_norm", "mlp_ln"),
];

/// whisper.cpp's name for a tensor outside the blocks, from Hugging Face's (without `model.`).
const TOP: [(&str, &str); 7] = [
    ("encoder.layer_norm.bias", "encoder.ln_post.bias"),
    ("encoder.layer_norm.weight", "encoder.ln_post.weight"),
    (
        "encoder.embed_positions.weight",
        "encoder.positional_embedding",
    ),
    ("decoder.layer_norm.bias", "decoder.ln.bias"),
    ("decoder.layer_norm.weight", "decoder.ln.weight"),
    (
        "decoder.embed_positions.weight",
        "decoder.positional_embedding",
    ),
    (
        "decoder.embed_tokens.weight",
        "decoder.token_embedding.weight",
    ),
];

/// Hugging Face's name (`model.decoder.layers.0.self_attn.q_proj.weight`) to whisper.cpp's.
pub fn to_ggml(hf: &str) -> Option<String> {
    let rest = hf.strip_prefix("model.")?;
    let p: Vec<&str> = rest.split('.').collect();
    if p.len() >= 5 && p[1] == "layers" && (p[0] == "encoder" || p[0] == "decoder") {
        let mid = p[3..p.len() - 1].join(".");
        let mapped = PARTS.iter().find(|(h, _)| *h == mid)?.1;
        return Some(format!(
            "{}.blocks.{}.{}.{}",
            p[0],
            p[2],
            mapped,
            p[p.len() - 1]
        ));
    }
    if let Some((_, g)) = TOP.iter().find(|(h, _)| *h == rest) {
        return Some((*g).to_string());
    }
    // conv1, conv2 keep their names
    rest.starts_with("encoder.conv").then(|| rest.to_string())
}

/// whisper.cpp's name to Hugging Face's.
pub fn to_hf(ggml: &str) -> Option<String> {
    let p: Vec<&str> = ggml.split('.').collect();
    if p.len() >= 4 && p[1] == "blocks" && (p[0] == "encoder" || p[0] == "decoder") {
        let mid = p[3..p.len() - 1].join(".");
        let mapped = PARTS.iter().find(|(_, g)| *g == mid)?.0;
        return Some(format!(
            "model.{}.layers.{}.{}.{}",
            p[0],
            p[2],
            mapped,
            p[p.len() - 1]
        ));
    }
    if let Some((h, _)) = TOP.iter().find(|(_, g)| *g == ggml) {
        return Some(format!("model.{h}"));
    }
    ggml.starts_with("encoder.conv")
        .then(|| format!("model.{ggml}"))
}

/// The shape Hugging Face gives a tensor: the conv biases are `[n]` there, `[n, 1]` in whisper.cpp's file.
fn hf_shape(e: &Entry) -> Vec<usize> {
    let s = e.shape();
    if e.name.starts_with("encoder.conv") && e.name.ends_with(".bias") {
        s.into_iter().filter(|d| *d != 1).collect()
    } else {
        s
    }
}

/// The weights as Hugging Face `safetensors` (2-d and up as f16, the rest f32), written as they're read so a
/// large model never sits in memory whole, with `fusion-base.json` (the sizes) beside it. Returns the bytes
/// written.
pub fn export_safetensors(m: &Model, out: &Path) -> Result<u64> {
    let mut plan: Vec<(&Entry, String, Vec<usize>, bool)> = Vec::new();
    for e in &m.tensors {
        let Some(hf) = to_hf(&e.name) else {
            return Err(value_error(format!(
                "{}: a weight Fusion doesn't know how to hand to the trainer ({})",
                m.path.display(),
                e.name
            )));
        };
        let shape = hf_shape(e);
        let half = shape.len() >= 2;
        plan.push((e, hf, shape, half));
    }
    let mut header = serde_json::Map::new();
    let mut at: u64 = 0;
    for (e, hf, shape, half) in &plan {
        let n = e.elems() as u64 * if *half { 2 } else { 4 };
        header.insert(
            hf.clone(),
            json!({"dtype": if *half { "F16" } else { "F32" }, "shape": shape, "data_offsets": [at, at + n]}),
        );
        at += n;
    }
    header.insert(
        "__metadata__".into(),
        json!({"format": "pt", "source": "fusion: whisper.cpp model"}),
    );
    let mut h = serde_json::to_vec(&Value::Object(header))
        .map_err(|e| value_error(format!("the header: {e}")))?;
    while h.len() % 8 != 0 {
        h.push(b' ');
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(e, dir))?;
    }
    let part = out.with_extension("safetensors.part");
    let f = File::create(&part).map_err(|e| io(e, &part))?;
    let mut w = BufWriter::with_capacity(1 << 20, f);
    w.write_all(&(h.len() as u64).to_le_bytes())
        .and_then(|_| w.write_all(&h))
        .map_err(|e| io(e, &part))?;
    for (e, _, _, half) in &plan {
        let t = m.tensor(e)?.flatten_all().map_err(candle)?;
        let bytes: Vec<u8> = if *half {
            t.to_dtype(DType::F16)
                .and_then(|t| t.to_vec1::<half::f16>())
                .map_err(candle)?
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect()
        } else {
            t.to_vec1::<f32>()
                .map_err(candle)?
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect()
        };
        w.write_all(&bytes).map_err(|x| io(x, &part))?;
    }
    w.flush().map_err(|e| io(e, &part))?;
    drop(w);
    std::fs::rename(&part, out).map_err(|e| io(e, out))?;
    let about = serde_json::to_vec_pretty(&m.about()).unwrap_or_default();
    crate::adapter::write_atomic(&out.with_file_name("fusion-base.json"), &about)?;
    Ok(8 + h.len() as u64 + at)
}

/// A LoRA adapter as PEFT saves it (`adapter_config.json`, `adapter_model.safetensors`): each changed weight's
/// change, `scale · B · A`, by whisper.cpp's name.
#[derive(Debug)]
pub struct Lora {
    pub rank: usize,
    pub scale: f64,
    pub deltas: Vec<(String, Tensor)>,
}

/// The adapter in `dir`, read. Anything in it that isn't a LoRA pair on a weight of the model is refused.
pub fn read_lora(dir: &Path) -> Result<Lora> {
    let cfg_path = dir.join("adapter_config.json");
    let cfg: Value = std::fs::read(&cfg_path)
        .map_err(|e| io(e, &cfg_path))
        .and_then(|b| {
            serde_json::from_slice(&b)
                .map_err(|e| value_error(format!("{}: {e}", cfg_path.display())))
        })?;
    let rank = cfg.get("r").and_then(Value::as_u64).unwrap_or(0) as usize;
    let alpha = cfg.get("lora_alpha").and_then(Value::as_f64).unwrap_or(0.0);
    if rank == 0 {
        return Err(value_error(format!("{}: no rank (r)", cfg_path.display())));
    }
    let rs = cfg.get("use_rslora").and_then(Value::as_bool) == Some(true);
    let scale = if rs {
        alpha / (rank as f64).sqrt()
    } else {
        alpha / rank as f64
    };
    if cfg.get("fan_in_fan_out").and_then(Value::as_bool) == Some(true) {
        return Err(value_error("adapters saved fan_in_fan_out aren't read"));
    }
    let file = dir.join("adapter_model.safetensors");
    let all = candle_core::safetensors::load(&file, &Device::Cpu).map_err(candle)?;
    let mut pairs: HashMap<String, (Option<Tensor>, Option<Tensor>)> = HashMap::new();
    for (k, t) in all {
        let (base, ab) = if let Some(b) = k.strip_suffix(".lora_A.weight") {
            (b, 0)
        } else if let Some(b) = k.strip_suffix(".lora_B.weight") {
            (b, 1)
        } else {
            return Err(value_error(format!(
                "the adapter has {k}, which isn't a LoRA pair (only LoRA on linear layers is merged)"
            )));
        };
        // base_model.model.model.decoder... -> model.decoder...
        let hf = base
            .strip_prefix("base_model.model.")
            .unwrap_or(base)
            .to_string();
        let t = t.to_dtype(DType::F32).map_err(candle)?;
        let slot = pairs.entry(hf).or_default();
        if ab == 0 {
            slot.0 = Some(t);
        } else {
            slot.1 = Some(t);
        }
    }
    let mut deltas = Vec::new();
    for (hf, (a, b)) in pairs {
        let (Some(a), Some(b)) = (a, b) else {
            return Err(value_error(format!("the adapter has half a pair for {hf}")));
        };
        let name = to_ggml(&format!("{hf}.weight")).ok_or_else(|| {
            value_error(format!("the adapter changes {hf}, which isn't whisper's"))
        })?;
        let d = b
            .matmul(&a)
            .and_then(|d| d.affine(scale, 0.0))
            .map_err(candle)?;
        deltas.push((name, d));
    }
    deltas.sort_by(|x, y| x.0.cmp(&y.0));
    Ok(Lora {
        rank,
        scale,
        deltas,
    })
}

/// What a merge did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Merged {
    pub changed: usize,
    pub copied: usize,
    pub bytes: u64,
}

/// A copy of the model at `out` with each change added to its weight, in the weight's own type.
pub fn merge(m: &Model, deltas: &[(String, Tensor)], out: &Path) -> Result<Merged> {
    let by: HashMap<&str, &Tensor> = deltas.iter().map(|(n, t)| (n.as_str(), t)).collect();
    for n in by.keys() {
        if m.get(n).is_none() {
            return Err(value_error(format!(
                "the adapter changes {n}, which {} doesn't have (was it trained on another model?)",
                m.path.display()
            )));
        }
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(e, dir))?;
    }
    let part = out.with_extension("bin.part");
    let mut src = BufReader::new(File::open(&m.path).map_err(|e| io(e, &m.path))?);
    let mut w = BufWriter::with_capacity(1 << 20, File::create(&part).map_err(|e| io(e, &part))?);
    let mut done = Merged::default();
    // the header (sizes, mel filters, vocabulary) as it is
    std::io::copy(&mut (&mut src).take(m.header_len), &mut w).map_err(|e| io(e, &part))?;
    for e in &m.tensors {
        // the record (dims, type, name) as it is
        src.seek(SeekFrom::Start(e.record))
            .map_err(|x| io(x, &m.path))?;
        std::io::copy(&mut (&mut src).take(e.offset - e.record), &mut w)
            .map_err(|x| io(x, &part))?;
        match by.get(e.name.as_str()) {
            None => {
                std::io::copy(&mut (&mut src).take(e.len), &mut w).map_err(|x| io(x, &part))?;
                done.copied += 1;
            }
            Some(delta) => {
                let bytes = merged_bytes(m, e, delta)?;
                w.write_all(&bytes).map_err(|x| io(x, &part))?;
                done.changed += 1;
            }
        }
    }
    w.flush().map_err(|e| io(e, &part))?;
    drop(w);
    std::fs::rename(&part, out).map_err(|e| io(e, out))?;
    done.bytes = std::fs::metadata(out).map(|x| x.len()).unwrap_or(0);
    Ok(done)
}

fn merged_bytes(m: &Model, e: &Entry, delta: &Tensor) -> Result<Vec<u8>> {
    let shape = e.shape();
    if delta.dims() != shape.as_slice() {
        return Err(value_error(format!(
            "the adapter's change to {} is {:?}, the weight is {:?}",
            e.name,
            delta.dims(),
            shape
        )));
    }
    let w = m.tensor(e)?.add(delta).map_err(candle)?;
    let d = dtype(e.ttype).ok_or_else(|| value_error(format!("{}: unknown type", e.name)))?;
    let bytes = match d {
        GgmlDType::F32 => w
            .flatten_all()
            .and_then(|t| t.to_vec1::<f32>())
            .map_err(candle)?
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
        GgmlDType::F16 => w
            .flatten_all()
            .and_then(|t| t.to_dtype(DType::F16))
            .and_then(|t| t.to_vec1::<half::f16>())
            .map_err(candle)?
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
        q => QTensor::quantize(&w, q)
            .and_then(|q| q.data().map(|d| d.into_owned()))
            .map_err(candle)?,
    };
    if bytes.len() as u64 != e.len {
        return Err(value_error(format!(
            "{} came out {} bytes, the file has {}",
            e.name,
            bytes.len(),
            e.len
        )));
    }
    Ok(bytes)
}

/// Writes a whisper.cpp model file from parts (tests: invented models).
pub fn write(
    out: &Path,
    h: &Hparams,
    mel: (i32, i32, &[f32]),
    vocab: &[Vec<u8>],
    tensors: &[(String, Vec<usize>, u32, Vec<u8>)],
) -> std::io::Result<()> {
    let mut w = BufWriter::new(File::create(out)?);
    w.write_all(&MAGIC.to_le_bytes())?;
    for v in h.to_array() {
        w.write_all(&v.to_le_bytes())?;
    }
    w.write_all(&mel.0.to_le_bytes())?;
    w.write_all(&mel.1.to_le_bytes())?;
    for v in mel.2 {
        w.write_all(&v.to_le_bytes())?;
    }
    w.write_all(&(vocab.len() as i32).to_le_bytes())?;
    for t in vocab {
        w.write_all(&(t.len() as u32).to_le_bytes())?;
        w.write_all(t)?;
    }
    for (name, ne, ttype, data) in tensors {
        w.write_all(&(ne.len() as i32).to_le_bytes())?;
        w.write_all(&(name.len() as i32).to_le_bytes())?;
        w.write_all(&ttype.to_le_bytes())?;
        for d in ne {
            w.write_all(&(*d as i32).to_le_bytes())?;
        }
        w.write_all(name.as_bytes())?;
        w.write_all(data)?;
    }
    w.flush()
}
