//! fastembed's local text embeddings (Python fastembed 0.9's `TextEmbedding`, what rag.py runs) on ONNX
//! Runtime through `ort`, with Hugging Face's own `tokenizers`: the same model files in the same cache the
//! Python app keeps (`<home>/models/fastembed`, Hugging Face's layout, so either side reuses what the other
//! downloaded), the same tokenizer set-up (truncation at the stricter of tokenizer_config's limits, padding
//! to each batch's longest) and the same pooling (the mean of the real tokens, summed in float64, cast to the
//! model's float32). Vectors made here and vectors the original indexed are the same model's, made the same
//! way. Only the models below run here; for any other, rag.rs asks Python fastembed as before.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;
use serde_json::Value;
use tokenizers::{
    AddedToken, PaddingDirection, PaddingParams, PaddingStrategy, Tokenizer, TruncationDirection,
    TruncationParams, TruncationStrategy,
};

use crate::{MlError, Model, Result};

/// A fastembed model this runs: the name rag.py asks for, its Hugging Face repo and ONNX file. All are
/// fastembed's PooledEmbedding (mean pooling, not normalised: rag.py makes the unit vectors).
struct Spec {
    name: &'static str,
    repo: &'static str,
    file: &'static str,
}

const MODELS: &[Spec] = &[Spec {
    name: "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2",
    repo: "Qdrant/paraphrase-multilingual-MiniLM-L12-v2-onnx-Q",
    file: "model_optimized.onnx",
}];

/// The tokenizer's files fastembed downloads with the model: these two it needs, the others it reads
/// when they're there.
const NEEDED: [&str; 2] = ["tokenizer.json", "tokenizer_config.json"];
const OPTIONAL: [&str; 2] = ["special_tokens_map.json", "config.json"];

/// fastembed's `embed(documents, batch_size=256)`: padding is to the longest text of each batch.
const BATCH: usize = 256;

fn spec(model: &str) -> Option<&'static Spec> {
    // fastembed compares model names without case
    MODELS.iter().find(|m| m.name.eq_ignore_ascii_case(model))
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
        let tokenizer = tokenizer(&dir)?;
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
        })
    }

    /// One vector per text (the mean of its tokens' embeddings, not normalised).
    pub fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(BATCH) {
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
            let res = self.session.run(feed)?;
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

/// The model's snapshot in the cache: refs/main's when it has every file, else any snapshot that does;
/// downloaded into `snapshots/<commit>` (and refs/main) when none has.
fn files(spec: &Spec, cache: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    let repo_dir = cache.join(format!("models--{}", spec.repo.replace('/', "--")));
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

/// fastembed's `load_tokenizer`.
fn tokenizer(dir: &Path) -> Result<Tokenizer> {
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
/// before it's downloaded.
fn estimate(spec: &Spec, cache: &Path) -> u64 {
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

/// rag.py's local embedding for the app: `None` when `model` isn't run here (Python fastembed then is),
/// else its vectors (mean-pooled, not normalised) or why it failed. The model loads once per process.
pub fn fastembed(
    model: &str,
    cache: &Path,
    texts: &[String],
) -> Option<std::result::Result<Vec<Vec<f32>>, String>> {
    let spec = spec(model)?;
    let key = (model.to_ascii_lowercase(), cache.to_path_buf());
    let here = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(&key);
    let lease = if here {
        None
    } else {
        // room for it under the memory limit before it loads (waiting for other work to finish)
        match fusion_memory::admit(
            &format!("the embedding model {model}"),
            estimate(spec, cache),
            std::time::Duration::from_secs(15 * 60),
        ) {
            Ok(l) => Some(l),
            Err(e) => return Some(Err(e.to_string())),
        }
    };
    let mut map = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| !map.contains_key(&key)) {
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        match TextEmbedder::new(model, cache, threads, &|line| eprintln!("{line}")) {
            Ok(e) => {
                let k = key.clone();
                let kept = lease.keep(move || unload(&k));
                map.insert(key.clone(), (e, kept));
            }
            Err(e) => return Some(Err(e.0)),
        }
    }
    let (embedder, kept) = map.get_mut(&key)?;
    kept.touch();
    Some(embedder.embed(texts).map_err(|e| e.0))
}

#[cfg(test)]
mod tests {
    use super::*;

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
