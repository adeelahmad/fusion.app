//! fastembed's local text embeddings (Python fastembed 0.9's `TextEmbedding`, what rag.py runs) on ONNX
//! Runtime through `ort`, with Hugging Face's own `tokenizers`: the same model files in the same cache the
//! Python app keeps (`<home>/models/fastembed`, Hugging Face's layout, so either side reuses what the other
//! downloaded), the same tokenizer set-up (truncation at the stricter of tokenizer_config's limits, padding
//! to each batch's longest) and the same pooling (the mean of the real tokens, summed in float64, cast to the
//! model's float32). Vectors made here and vectors the original indexed are the same model's, made the same
//! way. Only the models below run here; for any other, rag.rs asks Python fastembed as before.
//!
//! Google's EmbeddingGemma 2 (ADR-125) runs here too: its text model from onnx-community's ONNX export, 8-bit,
//! pinned to one commit with every file's size and SHA-256, giving its own `sentence_embedding` (mean-pooled and
//! projected to 768 numbers by the graph itself). It's the default local model; the MiniLM above stays selectable.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;
use serde_json::Value;
use tokenizers::{
    AddedToken, PaddingDirection, PaddingParams, PaddingStrategy, Tokenizer, TruncationDirection,
    TruncationParams, TruncationStrategy,
};

use crate::{MlError, Model, Result};

/// A local model this runs: the name rag.py asks for, its Hugging Face repo and ONNX file, and how its vector is
/// read. The fastembed ones are PooledEmbedding (mean pooling, not normalised: rag.py makes the unit vectors).
struct Spec {
    name: &'static str,
    repo: &'static str,
    file: &'static str,
    /// The repo's commit and every file it needs with its size and SHA-256 (a download that doesn't match is
    /// refused); None: the repo's main branch when first downloaded (fastembed's way).
    pinned: Option<Pinned>,
    /// The graph's own pooled output to read (None: the mean of the first output's tokens).
    output: Option<&'static str>,
    /// The longest input in tokens when tokenizer_config.json gives no usable limit.
    max_tokens: Option<usize>,
}

/// EmbeddingGemma's shorter vectors (Matryoshka representation learning): a name ending in one of these is the
/// same model with only the first numbers of each vector kept, an index of its own that takes less room.
const CUTS: [(&str, usize); 3] = [("-512d", 512), ("-256d", 256), ("-128d", 128)];

/// The model a name means, and how many numbers of its vectors to keep (None: all).
fn named(model: &str) -> Option<(&'static Spec, Option<usize>)> {
    let same = |m: &str| MODELS.iter().find(|s| s.name.eq_ignore_ascii_case(m));
    if let Some(s) = same(model) {
        return Some((s, None));
    }
    let lower = model.to_ascii_lowercase();
    CUTS.iter().find_map(|(end, n)| {
        let s = same(lower.strip_suffix(end)?)?;
        s.output.is_some().then_some((s, Some(*n)))
    })
}

pub(crate) struct Pinned {
    pub(crate) commit: &'static str,
    pub(crate) files: &'static [(&'static str, u64, &'static str)],
}

/// The Hugging Face name of Google's EmbeddingGemma 2, the default local embedding model (ADR-125).
pub const GEMMA: &str = "google/embeddinggemma-2";

/// Google's first EmbeddingGemma (300 million weights, text only): an extra index to pick, never the default.
pub const GEMMA_300M: &str = "google/embeddinggemma-300m";

/// The local model Fusion used before EmbeddingGemma 2 (its index is kept, and it can be picked again).
pub const MINILM: &str = "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2";

const MODELS: &[Spec] = &[
    Spec {
        name: GEMMA,
        repo: "onnx-community/embeddinggemma-2-ONNX",
        file: "onnx/model_quantized.onnx",
        pinned: Some(Pinned {
            commit: "daa72c51243991dfcaf9f9137d2c573d8f7790c0",
            files: &[
                (
                    "onnx/model_quantized.onnx",
                    495_165,
                    "d06edd601f851c633a2519304cbeb8dc6170d7ceb61b436625c17fb9b6e74953",
                ),
                (
                    "onnx/model_quantized.onnx_data",
                    313_724_928,
                    "278a7ff1248c3618e4bd11a607fc54f7bdc7778854230f3956d3f86bd9db4f3b",
                ),
                (
                    "tokenizer.json",
                    32_170_510,
                    "4d777ef5bdc1aa36227abdfb77c3e49e7b9c892d16e1b6bda41c393504828be4",
                ),
                (
                    "tokenizer_config.json",
                    1_599,
                    "17bd5d6e9364ca49a534e1502076593317c298d4a663623091ed45388f004874",
                ),
                (
                    "config.json",
                    5_031,
                    "8d011bfe08b5e345bbe0b81e5c6fd02c381920b345b986047bc2a33ce7b90d1d",
                ),
            ],
        }),
        output: Some("sentence_embedding"),
        // the model reads 8,192 tokens; passages are far shorter, and this bounds the memory a batch takes
        max_tokens: Some(2048),
    },
    Spec {
        name: GEMMA_300M,
        repo: "onnx-community/embeddinggemma-300m-ONNX",
        file: "onnx/model_quantized.onnx",
        pinned: Some(Pinned {
            commit: "5090578d9565bb06545b4552f76e6bc2c93e4a66",
            files: &[
                (
                    "onnx/model_quantized.onnx",
                    567_874,
                    "172efde319fe1542dc41f31be6154910b05b78f7a861c265c4600eec906bd6d8",
                ),
                (
                    "onnx/model_quantized.onnx_data",
                    308_890_624,
                    "705626e28e4c23c82ade34566b4197d97f534c12275fa406dfb71e9937d388c0",
                ),
                (
                    "tokenizer.json",
                    20_323_312,
                    "4dda02faaf32bc91031dc8c88457ac272b00c1016cc679757d1c441b248b9c47",
                ),
                (
                    "tokenizer_config.json",
                    1_156_830,
                    "3ca953eea6c3c9fcda9cf3df22949ff18b216f7c74bd6459230f3f1013953f3a",
                ),
                (
                    "config.json",
                    1_765,
                    "6e1f06404b7163e0325ed2ea3e6781cde50f4a50b31780a95ad0d30e8404d77b",
                ),
            ],
        }),
        output: Some("sentence_embedding"),
        max_tokens: Some(2048),
    },
    Spec {
        name: MINILM,
        repo: "Qdrant/paraphrase-multilingual-MiniLM-L12-v2-onnx-Q",
        file: "model_optimized.onnx",
        pinned: None,
        output: None,
        max_tokens: None,
    },
];

/// The local models run here, the default first.
pub fn models() -> Vec<&'static str> {
    MODELS.iter().map(|m| m.name).collect()
}

/// The tokenizer's files fastembed downloads with the model: these two it needs, the others it reads
/// when they're there.
const NEEDED: [&str; 2] = ["tokenizer.json", "tokenizer_config.json"];
const OPTIONAL: [&str; 2] = ["special_tokens_map.json", "config.json"];

/// fastembed's `embed(documents, batch_size=256)`: padding is to the longest text of each batch.
const BATCH: usize = 256;

/// EmbeddingGemma's batches: its passages are longer and its graph bigger, so fewer at once.
const GEMMA_BATCH: usize = 16;
/// How many texts EmbeddingGemma 2 reads before a question may go first.
const GEMMA_FEW: usize = 4;

fn spec(model: &str) -> Option<&'static Spec> {
    // fastembed compares model names without case
    named(model).map(|(s, _)| s)
}

/// Whether `model` (a fastembed model name) runs here.
pub fn supported(model: &str) -> bool {
    spec(model).is_some()
}

/// One loaded model: its session, its tokenizer and the inputs the graph takes.
pub struct TextEmbedder {
    session: Session,
    tokenizer: Tokenizer,
    inputs: Vec<String>,
    spec: &'static Spec,
}

impl TextEmbedder {
    /// `model` from `cache` (a Hugging Face cache: `<home>/models/fastembed`), downloaded there first when
    /// it isn't yet.
    pub fn new(
        model: &str,
        cache: &Path,
        threads: usize,
        log: &dyn Fn(&str),
    ) -> Result<TextEmbedder> {
        let spec = spec(model)
            .ok_or_else(|| MlError(format!("{model} isn't one of the local models run here")))?;
        let dir = files(spec, cache, log)?;
        let tokenizer = tokenizer(&dir, spec.max_tokens)?;
        let session = crate::session(Model::File(&dir.join(spec.file)), threads)?;
        let inputs = session
            .inputs()
            .iter()
            .map(|i| i.name().to_string())
            .collect();
        Ok(TextEmbedder {
            session,
            tokenizer,
            inputs,
            spec,
        })
    }

    /// One vector per text (the mean of its tokens' embeddings, not normalised).
    pub fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        let size = if self.spec.output.is_some() {
            GEMMA_BATCH
        } else {
            BATCH
        };
        for batch in texts.chunks(size) {
            let enc = self
                .tokenizer
                .encode_batch(batch.to_vec(), true)
                .map_err(|e| MlError(format!("tokenizer: {e}")))?;
            let len = enc.first().map_or(0, |e| e.get_ids().len());
            let ids: Vec<i64> = enc
                .iter()
                .flat_map(|e| e.get_ids().iter().map(|&x| i64::from(x)))
                .collect();
            let mask: Vec<i64> = enc
                .iter()
                .flat_map(|e| e.get_attention_mask().iter().map(|&x| i64::from(x)))
                .collect();
            let shape = [enc.len(), len];
            let mut feed: Vec<(String, Tensor<i64>)> =
                vec![("input_ids".into(), Tensor::from_array((shape, ids))?)];
            if self.inputs.iter().any(|i| i == "attention_mask") {
                feed.push((
                    "attention_mask".into(),
                    Tensor::from_array((shape, mask.clone()))?,
                ));
            }
            if self.inputs.iter().any(|i| i == "token_type_ids") {
                feed.push((
                    "token_type_ids".into(),
                    Tensor::from_array((shape, vec![0i64; enc.len() * len]))?,
                ));
            }
            // EmbeddingGemma's graph also takes pictures', videos' and sounds' features: none here
            let mut media: Vec<(String, Tensor<f32>)> = Vec::new();
            for name in ["image_features", "video_features", "audio_features"] {
                if self.inputs.iter().any(|i| i == name) {
                    media.push((
                        name.into(),
                        Tensor::from_array(([0usize, 512], Vec::new()))?,
                    ));
                }
            }
            let mut all: Vec<(String, ort::session::SessionInputValue<'_>)> =
                feed.into_iter().map(|(k, v)| (k, v.into())).collect();
            all.extend(media.into_iter().map(|(k, v)| (k, v.into())));
            let res = self.session.run(all)?;
            if let Some(name) = self.spec.output {
                let (dims, data) = res
                    .get(name)
                    .ok_or_else(|| MlError(format!("the embedding model gave no {name}")))?
                    .try_extract_tensor::<f32>()?;
                let dim = dims
                    .last()
                    .and_then(|d| usize::try_from(*d).ok())
                    .unwrap_or(0);
                if dim == 0 || data.len() != dim * enc.len() {
                    return Err(MlError(format!(
                        "the embedding model's {name} has the wrong shape ({dims:?})"
                    )));
                }
                out.extend(data.chunks_exact(dim).map(<[f32]>::to_vec));
                continue;
            }
            let (dims, data) = res[0].try_extract_tensor::<f32>()?;
            let (seq, dim) = match dims.len() {
                3 => (
                    usize::try_from(dims[1]).unwrap_or(0),
                    usize::try_from(dims[2]).unwrap_or(0),
                ),
                _ => {
                    return Err(MlError(format!(
                        "the embedding model gave a {}-d output, not tokens",
                        dims.len()
                    )));
                }
            };
            for k in 0..enc.len() {
                let m = &mask[k * len..(k + 1) * len];
                let mut sum = vec![0f64; dim];
                for (t, _) in m.iter().enumerate().take(seq).filter(|(_, on)| **on != 0) {
                    let row = &data[(k * seq + t) * dim..(k * seq + t + 1) * dim];
                    for (s, x) in sum.iter_mut().zip(row) {
                        *s += f64::from(*x);
                    }
                }
                let count = m.iter().sum::<i64>() as f64;
                out.push(sum.iter().map(|s| (s / count.max(1e-9)) as f32).collect());
            }
        }
        Ok(out)
    }
}

impl TextEmbedder {
    /// EmbeddingGemma 2's one vector for `parts` read together, in their order. A picture, a video or a sound is laid
    /// out as Google's processor does: a start mark, a place for each token, an end mark, for each block.
    pub(crate) fn embed_parts(&mut self, parts: Vec<Part>) -> Result<Vec<f32>> {
        let mut ids: Vec<i64> = vec![2];
        let mut features: [Vec<f32>; 3] = Default::default();
        for p in parts {
            let (kind, blocks) = match p {
                Part::Words(w) => {
                    let e = self
                        .tokenizer
                        .encode(w, false)
                        .map_err(|e| MlError(format!("the word list: {e}")))?;
                    ids.extend(e.get_ids().iter().map(|i| i64::from(*i)));
                    continue;
                }
                Part::Media(kind, blocks) => (kind, blocks),
            };
            let (n, start, place, end): (usize, i64, i64, i64) = match kind {
                "audio" => (2, 256_000, 258_881, 258_883),
                "video" => (1, 255_999, 258_884, 258_882),
                _ => (0, 255_999, 258_880, 258_882),
            };
            for b in blocks {
                ids.push(start);
                ids.extend(std::iter::repeat_n(place, b.len() / WIDTH));
                ids.push(end);
                features[n].extend(b);
            }
        }
        ids.push(1);
        let n = ids.len();
        let mut feed: Vec<(String, ort::session::SessionInputValue<'_>)> = vec![
            (
                "input_ids".into(),
                Tensor::from_array(([1, n], ids))?.into(),
            ),
            (
                "attention_mask".into(),
                Tensor::from_array(([1, n], vec![1i64; n]))?.into(),
            ),
        ];
        for (name, v) in ["image", "video", "audio"].into_iter().zip(features) {
            feed.push((
                format!("{name}_features"),
                Tensor::from_array(([v.len() / WIDTH, WIDTH], v))?.into(),
            ));
        }
        let res = self.session.run(feed)?;
        let (_, v) = res
            .get("sentence_embedding")
            .ok_or_else(|| MlError("the embedding model gave no vector".into()))?
            .try_extract_tensor::<f32>()?;
        Ok(v.to_vec())
    }
}

/// One of the things EmbeddingGemma 2 reads together.
pub(crate) enum Part {
    Words(String),
    /// `image`, `video` or `audio`, and what the model's encoder made of it, as blocks (a picture and a sound are one,
    /// a video is one a frame) of 512 numbers a token.
    Media(&'static str, Vec<Vec<f32>>),
}

/// The numbers a token of a picture or a sound is given to EmbeddingGemma 2 as.
pub(crate) const WIDTH: usize = 512;

/// The model's snapshot in the cache: refs/main's when it has every file, else any snapshot that does;
/// downloaded into `snapshots/<commit>` (and refs/main) when none has.
fn files(spec: &Spec, cache: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    let repo_dir = cache.join(format!("models--{}", spec.repo.replace('/', "--")));
    if let Some(p) = &spec.pinned {
        return pinned_files(spec.repo, p, &repo_dir, log);
    }
    let complete =
        |d: &Path| d.join(spec.file).is_file() && NEEDED.iter().all(|f| d.join(f).is_file());
    let snapshots = repo_dir.join("snapshots");
    if let Ok(main) = std::fs::read_to_string(repo_dir.join("refs").join("main")) {
        let d = snapshots.join(main.trim());
        if complete(&d) {
            return Ok(d);
        }
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(&snapshots)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|d| complete(d))
        .collect();
    found.sort();
    if let Some(d) = found.pop() {
        return Ok(d);
    }
    log(&format!(
        "downloading {} (the local embedding model, once)",
        spec.repo
    ));
    let commit = crate::fetch::hf_commit(spec.repo)?;
    let dir = snapshots.join(&commit);
    for f in [spec.file].iter().chain(NEEDED.iter()) {
        crate::fetch::hf_file_at(spec.repo, &commit, f, &dir.join(f), 1, log)?;
    }
    for f in OPTIONAL {
        // fastembed reads these when the repo has them
        let _ = crate::fetch::hf_file_at(spec.repo, &commit, f, &dir.join(f), 1, log);
    }
    std::fs::create_dir_all(repo_dir.join("refs"))
        .map_err(|e| MlError(format!("{}: {e}", repo_dir.display())))?;
    std::fs::write(repo_dir.join("refs").join("main"), &commit)
        .map_err(|e| MlError(format!("{}: {e}", repo_dir.display())))?;
    Ok(dir)
}

/// A pinned model's snapshot (`snapshots/<commit>`): each file kept once it's there at its size, else downloaded
/// and checked against its size and SHA-256 (a mismatch is refused and nothing is kept).
pub(crate) fn pinned_files(
    repo: &str,
    p: &Pinned,
    repo_dir: &Path,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    let dir = repo_dir.join("snapshots").join(p.commit);
    let mut said = false;
    for (name, size, sha256) in p.files {
        let dest = dir.join(name);
        if dest
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == *size)
        {
            continue;
        }
        if !said {
            log(&format!("downloading {repo} (once)"));
            said = true;
        }
        let url = format!("https://huggingface.co/{repo}/resolve/{}/{name}", p.commit);
        crate::fetch::fetch_checked(&url, &dest, Some((*size, sha256)), log)?;
    }
    std::fs::create_dir_all(repo_dir.join("refs"))
        .map_err(|e| MlError(format!("{}: {e}", repo_dir.display())))?;
    std::fs::write(repo_dir.join("refs").join("main"), p.commit)
        .map_err(|e| MlError(format!("{}: {e}", repo_dir.display())))?;
    Ok(dir)
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// fastembed's `_valid_context`: a positive int, not a bool or transformers' 1e30 "unknown".
fn context(v: Option<&Value>) -> Option<usize> {
    v.and_then(Value::as_u64)
        .filter(|&n| n > 0 && n <= i64::MAX as u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// A token as a string or as tokenizer_config's {"content": ...}.
fn token_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => o.get("content").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

/// fastembed's `load_tokenizer`; `fallback` is the limit when tokenizer_config.json gives none.
fn tokenizer(dir: &Path, fallback: Option<usize>) -> Result<Tokenizer> {
    let bad = |what: &str| MlError(format!("{what} in {}", dir.display()));
    let config = json(&dir.join("config.json")).unwrap_or(Value::Null);
    let tc = json(&dir.join("tokenizer_config.json"))
        .ok_or_else(|| bad("no readable tokenizer_config.json"))?;
    let max = [
        context(tc.get("model_max_length")),
        context(tc.get("max_length")),
    ]
    .into_iter()
    .flatten()
    .min()
    .or(fallback)
    .ok_or_else(|| bad("no maximum context length (model_max_length or max_length)"))?;
    let mut tok = Tokenizer::from_file(dir.join("tokenizer.json"))
        .map_err(|e| bad(&format!("tokenizer.json: {e}")))?;
    let direction = match tc.get("truncation_side").and_then(Value::as_str) {
        Some("left") => TruncationDirection::Left,
        Some(_) => TruncationDirection::Right,
        None => tok
            .get_truncation()
            .map_or(TruncationDirection::Right, |t| t.direction),
    };
    tok.with_truncation(Some(TruncationParams {
        max_length: max,
        strategy: TruncationStrategy::LongestFirst,
        stride: 0,
        direction,
    }))
    .map_err(|e| bad(&format!("truncation: {e}")))?;
    // special_tokens_map.json's tokens (a list under additional_special_tokens), registered before the padding
    let mut special = Vec::new();
    if let Some(Value::Object(map)) = json(&dir.join("special_tokens_map.json")) {
        for v in map.values() {
            let items = match v {
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            for t in items {
                let flag = |k: &str| t.get(k).and_then(Value::as_bool);
                if let Some(content) = token_text(&t) {
                    let mut a = AddedToken::from(content, true);
                    if let Some(b) = flag("single_word") {
                        a = a.single_word(b);
                    }
                    if let Some(b) = flag("lstrip") {
                        a = a.lstrip(b);
                    }
                    if let Some(b) = flag("rstrip") {
                        a = a.rstrip(b);
                    }
                    if let Some(b) = flag("normalized") {
                        a = a.normalized(b);
                    }
                    special.push(a);
                }
            }
        }
    }
    tok.add_special_tokens(special)
        .map_err(|e| bad(&format!("special tokens: {e}")))?;
    let padding = tok.get_padding().cloned();
    let pad_token = padding
        .as_ref()
        .map(|p| p.pad_token.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| tc.get("pad_token").and_then(token_text))
        .ok_or_else(|| bad("no pad token"))?;
    let pad_id = padding
        .as_ref()
        .map(|p| p.pad_id)
        .or_else(|| {
            config
                .get("pad_token_id")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        })
        .or_else(|| tok.token_to_id(&pad_token))
        .ok_or_else(|| bad(&format!("no id for the pad token {pad_token:?}")))?;
    let direction = match tc.get("padding_side").and_then(Value::as_str) {
        Some("left") => PaddingDirection::Left,
        Some(_) => PaddingDirection::Right,
        None => padding
            .as_ref()
            .map_or(PaddingDirection::Right, |p| p.direction),
    };
    tok.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        direction,
        pad_to_multiple_of: padding.as_ref().and_then(|p| p.pad_to_multiple_of),
        pad_id,
        pad_type_id: padding.as_ref().map_or(0, |p| p.pad_type_id),
        pad_token,
    }));
    Ok(tok)
}

type Key = (String, PathBuf);

/// The loaded models of this process, one per model and cache (rag.py's `_FAST`), each with its place in
/// Fusion's memory limit (ADR-053).
static LOADED: OnceLock<Mutex<HashMap<Key, (TextEmbedder, fusion_memory::Resident)>>> =
    OnceLock::new();

fn loaded() -> &'static Mutex<HashMap<Key, (TextEmbedder, fusion_memory::Resident)>> {
    LOADED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What a model takes loaded: its ONNX file and half as much again for ONNX Runtime's buffers, or 700 MB
/// before it's downloaded (a pinned model's files are known: its weights and half as much again).
fn estimate(spec: &Spec, cache: &Path) -> u64 {
    if let Some(p) = &spec.pinned {
        let n: u64 = p
            .files
            .iter()
            .filter(|(f, _, _)| f.contains(".onnx"))
            .map(|(_, s, _)| s)
            .sum();
        return n + n / 2 + 200 * fusion_memory::MIB;
    }
    let repo_dir = cache.join(format!("models--{}", spec.repo.replace('/', "--")));
    let file = std::fs::read_to_string(repo_dir.join("refs").join("main"))
        .ok()
        .and_then(|c| {
            std::fs::metadata(repo_dir.join("snapshots").join(c.trim()).join(spec.file)).ok()
        })
        .map(|m| m.len());
    match file {
        Some(n) => n + n / 2 + 100 * fusion_memory::MIB,
        None => 700 * fusion_memory::MIB,
    }
}

/// Let a model go when the memory limit needs the room: not while it's embedding (its lock is held then).
fn unload(key: &Key) -> bool {
    let Ok(mut map) = loaded().try_lock() else {
        return false;
    };
    map.remove(key).is_some()
}

/// Whether `model`'s files are all in `cache` already (at their full size), so using it won't wait for a download.
pub fn is_downloaded(model: &str, cache: &Path) -> bool {
    let Some((spec, _)) = named(model) else {
        return false;
    };
    spec.pinned.as_ref().is_some_and(|p| {
        let dir = cache
            .join(format!("models--{}", spec.repo.replace('/', "--")))
            .join("snapshots")
            .join(p.commit);
        p.files
            .iter()
            .all(|(f, size, _)| dir.join(f).metadata().is_ok_and(|m| m.len() == *size))
    })
}

/// rag.py's local embedding for the app: `None` when `model` isn't run here (Python fastembed then is),
/// else its vectors (mean-pooled, not normalised) or why it failed. The model loads once per process.
pub fn fastembed(
    model: &str,
    cache: &Path,
    texts: &[String],
) -> Option<std::result::Result<Vec<Vec<f32>>, String>> {
    let (spec, cut) = named(model)?;
    let part = if spec.name == GEMMA { GEMMA_FEW } else { BATCH };
    let first = (HURRIED.get() || texts.len() == 1 || texts.first().is_some_and(|t| is_query(t)))
        .then(Waiting::new);
    let mut all = Vec::with_capacity(texts.len());
    for some in texts.chunks(part) {
        match &first {
            Some(_) => let_others_in(),
            None => after_the_person(),
        }
        match some_of(spec, cut, cache, some) {
            Ok(v) => all.extend(v),
            Err(e) => return Some(Err(e)),
        }
    }
    Some(Ok(all))
}

/// Whether a text is what someone looks for: the models that tell the two apart are told it in front.
fn is_query(text: &str) -> bool {
    text.starts_with("task: ") || text.starts_with("query: ")
}

fn some_of(
    spec: &'static Spec,
    cut: Option<usize>,
    cache: &Path,
    texts: &[String],
) -> std::result::Result<Vec<Vec<f32>>, String> {
    with_model(spec, cache, |e| e.embed(texts))
        .map(|mut all| {
            for v in &mut all {
                shorten(v, cut);
            }
            all
        })
        .map_err(|e| e.0)
}

/// How many calls a person waits for want the model now.
static WAITING: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Whether what this thread embeds is waited for by a person.
    static HURRIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with its texts read before those of files being indexed: someone waits for them. (What's looked for goes
/// first by itself.)
pub fn hurried<T>(f: impl FnOnce() -> T) -> T {
    let before = HURRIED.replace(true);
    let got = f();
    HURRIED.set(before);
    got
}

struct Waiting;

impl Waiting {
    fn new() -> Waiting {
        WAITING.fetch_add(1, Ordering::SeqCst);
        Waiting
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Between two parts of a long list someone waits for: a moment for another person's question.
fn let_others_in() {
    if WAITING.load(Ordering::SeqCst) > 1 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Lets what a person waits for go first: the lock itself isn't fair, and whoever just had it takes it again. Not for ever, so
/// many of them can't keep a file from being indexed.
fn after_the_person() {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while WAITING.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Only the first numbers of a vector, when the index keeps short ones (whoever keeps them makes them unit length).
fn shorten(v: &mut Vec<f32>, cut: Option<usize>) {
    if let Some(n) = cut {
        v.truncate(n);
    }
}

/// The vector of things read together by EmbeddingGemma 2 (see [`crate::gemma`]), as long as `model`'s.
pub(crate) fn parts(model: &str, cache: &Path, parts: Vec<Part>) -> Result<Vec<f32>> {
    let (spec, cut) = named(model)
        .filter(|(s, _)| s.name == GEMMA)
        .ok_or_else(|| MlError(format!("{model} reads text only")))?;
    let mut v = with_model(spec, cache, |e| e.embed_parts(parts))?;
    shorten(&mut v, cut);
    Ok(v)
}

/// Whether `model` also takes pictures, videos and sounds.
pub fn sees_and_hears(model: &str) -> bool {
    named(model).is_some_and(|(s, _)| s.name == GEMMA)
}

/// Gives `f` the loaded model (it loads once per process, when there is room for it).
fn with_model<T>(
    spec: &'static Spec,
    cache: &Path,
    f: impl FnOnce(&mut TextEmbedder) -> Result<T>,
) -> Result<T> {
    let key = (spec.name.to_ascii_lowercase(), cache.to_path_buf());
    let here = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(&key);
    let lease = if here {
        None
    } else {
        // room for it under the memory limit before it loads (waiting for other work to finish)
        Some(
            fusion_memory::admit(
                &format!("the embedding model {}", spec.name),
                estimate(spec, cache),
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut map = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| !map.contains_key(&key)) {
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let e = TextEmbedder::new(spec.name, cache, threads, &|line| eprintln!("{line}"))?;
        let k = key.clone();
        let kept = lease.keep(move || unload(&k));
        map.insert(key.clone(), (e, kept));
    }
    // (let go of between the two locks: the next try loads it again)
    let (embedder, kept) = map
        .get_mut(&key)
        .ok_or_else(|| MlError("the embedding model was let go of: try again".into()))?;
    kept.touch();
    f(embedder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_goes_before_files_being_read() {
        assert!(is_query("task: search result | query: rent"));
        assert!(!is_query("title: none | text: task: rent"));
        let asked = Waiting::new();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let there = done.clone();
        let file = std::thread::spawn(move || {
            after_the_person();
            there.load(Ordering::SeqCst)
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        done.store(true, Ordering::SeqCst);
        drop(asked);
        assert!(file.join().unwrap());
        assert!(hurried(|| HURRIED.get()));
        assert!(!HURRIED.get());
    }

    #[test]
    fn gemma_is_the_default_and_pinned() {
        assert_eq!(models().first(), Some(&GEMMA));
        assert!(supported(GEMMA));
        let p = spec(GEMMA).and_then(|s| s.pinned.as_ref());
        assert!(p.is_some_and(|p| {
            p.commit.len() == 40
                && p.files
                    .iter()
                    .all(|(_, size, sha)| *size > 0 && sha.len() == 64)
                && p.files
                    .iter()
                    .any(|(f, _, _)| *f == "onnx/model_quantized.onnx")
        }));
    }

    /// EmbeddingGemma 2 run for real (downloads 350 MB once into $EMBEDDINGGEMMA_CACHE): the README's
    /// red-planet search ranks Mars first. `cargo test --release -- --ignored gemma_ranks`.
    #[test]
    #[ignore = "downloads the model"]
    fn gemma_ranks_the_red_planet_first() {
        let Some(cache) = std::env::var_os("EMBEDDINGGEMMA_CACHE") else {
            return;
        };
        let mut e = match TextEmbedder::new(GEMMA, Path::new(&cache), 4, &|l| eprintln!("{l}")) {
            Ok(e) => e,
            Err(err) => panic!("{}", err.0),
        };
        let texts: Vec<String> = [
            "task: search result | query: Which planet is known as the Red Planet?",
            "title: none | text: Venus is often called Earth's twin because of its similar size and proximity.",
            "title: none | text: Mars, known for its reddish appearance, is often referred to as the Red Planet.",
            "title: none | text: Jupiter, the largest planet in our solar system, has a prominent red spot.",
            "title: none | text: Saturn, famous for its rings, is sometimes mistaken for the Red Planet.",
        ]
        .map(str::to_string)
        .to_vec();
        let v = match e.embed(&texts) {
            Ok(v) => v,
            Err(err) => panic!("{}", err.0),
        };
        assert!(v.iter().all(|x| x.len() == 768));
        let unit = |a: &[f32]| {
            let n = a.iter().map(|x| x * x).sum::<f32>().sqrt();
            a.iter().map(|x| x / n).collect::<Vec<f32>>()
        };
        let q = unit(&v[0]);
        let scores: Vec<f32> = v[1..]
            .iter()
            .map(|d| unit(d).iter().zip(&q).map(|(a, b)| a * b).sum())
            .collect();
        eprintln!("{scores:?}");
        // the model card (q4): Venus 0.684, Mars 0.854, Jupiter 0.752, Saturn 0.783
        let best = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|x| x.0);
        assert_eq!(best, Some(1));
        assert!((scores[1] - 0.854).abs() < 0.03, "{scores:?}");
    }

    #[test]
    fn shorter_vectors_are_names_of_their_own() {
        let cut = |m: &str| named(m).map(|(s, n)| (s.name, n));
        assert_eq!(cut("google/embeddinggemma-2"), Some((GEMMA, None)));
        assert_eq!(
            cut("Google/EmbeddingGemma-2-256d"),
            Some((GEMMA, Some(256)))
        );
        assert_eq!(
            cut("google/embeddinggemma-300m-128d"),
            Some((GEMMA_300M, Some(128)))
        );
        assert_eq!(cut("google/embeddinggemma-2-300d"), None);
        assert_eq!(cut(&format!("{MINILM}-256d")), None);
        assert!(sees_and_hears("google/embeddinggemma-2-512d"));
        assert!(!sees_and_hears(GEMMA_300M));
    }

    #[test]
    fn only_the_listed_models_run_here() {
        assert!(supported(
            "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2"
        ));
        assert!(supported(
            "Sentence-Transformers/Paraphrase-Multilingual-MiniLM-L12-v2"
        ));
        assert!(!supported("BAAI/bge-small-en-v1.5"));
        assert!(fastembed("BAAI/bge-small-en-v1.5", Path::new("/nonexistent"), &[]).is_none());
    }

    #[test]
    fn context_limits_are_fastembeds() {
        assert_eq!(context(Some(&serde_json::json!(128))), Some(128));
        assert_eq!(context(Some(&serde_json::json!(0))), None);
        assert_eq!(context(Some(&serde_json::json!(true))), None);
        assert_eq!(context(Some(&serde_json::json!(1e30))), None);
        assert_eq!(context(None), None);
    }
}
