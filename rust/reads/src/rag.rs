//! pytts/rag.py: asking a collection from an index of its recordings' passages: which embedding model
//! it uses, how far the index is built (status), the passages and their digest, building and searching
//! the index, and the answer's messages.
//!
//! The vectors are kept here in SQLite (`lancedb/vectors.db` in pytts's home, so backups carry it as they
//! carried LanceDB's tables): one row per passage, searched exactly (a collection's passages are few). While
//! the original runs, its LanceDB index is the one asked. Embeddings come from the AI provider
//! (OpenAI-style /embeddings) or fastembed on this machine (fusion-ml's in this process for the models it
//! runs, the pipeline's Python's for any other).

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

use crate::db::{self, at};
use crate::py::{dict, int, s, str_or_empty};

pub const DEFAULT_MODELS: [(&str, &str); 5] = [
    ("openai", "text-embedding-3-small"),
    ("ollama", "nomic-embed-text"),
    ("lmstudio", "text-embedding-nomic-embed-text-v1.5"),
    ("openrouter", "openai/text-embedding-3-small"),
    ("fastembed", GEMMA),
];

/// Google's EmbeddingGemma 2, the built-in local embedding model (ADR-125), run in this process.
pub const GEMMA: &str = "google/embeddinggemma-2";

/// The built-in local model before EmbeddingGemma 2: its index is kept and it can be picked again.
pub const MINILM: &str = "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2";

/// The local models that run inside Fusion, the default first.
pub const BUILT_IN: [&str; 5] = [GEMMA, GEMMA_512, GEMMA_256, GEMMA_300M, MINILM];

/// EmbeddingGemma 2 with only the first numbers of each vector kept (it's trained so they carry the most): an index
/// half or a third as big, a little less sure.
pub const GEMMA_512: &str = "google/embeddinggemma-2-512d";
pub const GEMMA_256: &str = "google/embeddinggemma-2-256d";

/// The first EmbeddingGemma (300 million weights): text only, half the size and quicker.
pub const GEMMA_300M: &str = "google/embeddinggemma-300m";

/// Whether a model is EmbeddingGemma 2, whatever the length its vectors are kept at.
pub fn gemma_two(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m == GEMMA
        || m.strip_prefix(GEMMA)
            .is_some_and(|r| matches!(r, "-512d" | "-256d" | "-128d"))
}

/// How close a passage must be to the words asked for: under `any` it has nothing to do with them, and from
/// `sure` up it's about them. Between the two it may only be the closest of what there is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Close {
    pub any: f64,
    pub sure: f64,
}

/// How close is close, for a model. EmbeddingGemma 2 gives every pair of texts more than half: measured with 71
/// searches about one of 40 invented passages and 64 about none of them. At its full length every right passage scored
/// 0.65 or more, and nothing beside the point reached 0.70.
pub fn close_enough(model: &str) -> Close {
    let m = model.to_ascii_lowercase();
    // (an index is named by its embedder too: `fastembed:<model>`)
    let m = m.strip_prefix("fastembed:").unwrap_or(&m);
    if !gemma_two(m) {
        return Close {
            any: 0.2,
            sure: 0.2,
        };
    }
    let (any, sure) = if m.ends_with("-128d") {
        (0.74, 0.82)
    } else if m.ends_with("-256d") {
        (0.66, 0.73)
    } else {
        (0.65, 0.70)
    };
    Close { any, sure }
}

/// What a model is told a text is: EmbeddingGemma is trained with a task prefix on queries and a title on
/// documents (its model card); other models take the text as it is. Returns (query prefix, document prefix).
pub fn prefixes(model: &str) -> (&'static str, &'static str) {
    if gemma_two(model) || model.eq_ignore_ascii_case(GEMMA_300M) {
        ("task: search result | query: ", "title: none | text: ")
    } else {
        ("", "")
    }
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS rag_index (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, model TEXT NOT NULL, digest TEXT,
  chunks INTEGER, at REAL, PRIMARY KEY (media_id, model));";

pub fn ensure_schema(st: &Store) -> Result<()> {
    st.with(|d| d.executescript(SCHEMA))
}

/// `Embedder(cfg).id`: "kind:provider:model" (the index's table is one per model).
pub fn embedder_id(cfg: &Settings) -> Result<String> {
    let kind_set = str_or_empty(cfg.get("embed_provider"));
    let mut kind = pycompat::lower(if kind_set.is_empty() {
        "auto"
    } else {
        &kind_set
    });
    let provider = pycompat::lower(&str_or_empty(cfg.get("ai_provider")));
    let client = crate::llm::Client::from_settings(cfg)?;
    let embed_model = str_or_empty(cfg.get("embed_model"));
    if kind == "auto" {
        let usable = (matches!(provider.as_str(), "ollama" | "lmstudio")
            && !client.base_url.is_empty())
            || (matches!(provider.as_str(), "openai" | "openrouter")
                && !client.key.is_empty()
                // Fusion's own model (AI not set up) makes no embeddings: the built-in ones do
                && client.provider != crate::llm::BUILTIN)
            || (provider == "custom" && !client.base_url.is_empty() && !embed_model.is_empty());
        kind = if usable {
            "ai".into()
        } else {
            "fastembed".into()
        };
    }
    if kind != "ai" && kind != "fastembed" {
        return Err(db::value_error("embed_provider: auto, ai or fastembed"));
    }
    let key = if kind == "ai" {
        provider.as_str()
    } else {
        "fastembed"
    };
    let model = if embed_model.is_empty() {
        DEFAULT_MODELS
            .iter()
            .find(|(p, _)| *p == key)
            .map(|(_, m)| m.to_string())
            .unwrap_or_default()
    } else {
        embed_model
    };
    if model.is_empty() {
        return Err(db::value_error(format!(
            "set embed_model (the {provider} embedding model to use)"
        )));
    }
    Ok(format!(
        "{kind}:{}{model}",
        if kind == "ai" {
            format!("{provider}:")
        } else {
            String::new()
        }
    ))
}

/// A recording's lines with text, as the index reads them.
pub fn lines(st: &Store, media_id: i64) -> Result<Vec<Dict>> {
    db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, s.text, s.translation, COALESCE(v.name, s.speaker, '') AS speaker FROM segments s \
         LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON \
         v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx",
        &[int(media_id)],
    )
}

/// `_digest(lines, seconds)`: what the passages were made from (built again when it changes).
pub fn digest(lines: &[Dict], seconds: &Py) -> String {
    let mut h = Sha1::new();
    h.update(seconds.to_str().as_bytes());
    for l in lines {
        let tr = at(l, "translation");
        h.update(
            format!(
                "{}|{}|{}|{}\n",
                at(l, "idx").to_str(),
                at(l, "speaker").to_str(),
                at(l, "text").to_str(),
                if tr.truthy() {
                    tr.to_str()
                } else {
                    String::new()
                }
            )
            .as_bytes(),
        );
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex[..20].to_string()
}

/// `status(store, collection_id, cfg)`: how much of the collection is indexed, with which model.
pub fn status(
    st: &Arc<Store>,
    collection_id: &Py,
    cfg: &Settings,
    home: Option<&std::path::Path>,
) -> Result<Py> {
    ensure_schema(st)?;
    let cid = crate::collect::resolve(st, collection_id)?;
    let ids = crate::collect::member_ids(st, cid)?;
    let (model, problem) = match home.map_or_else(|| embedder_id(cfg), |h| current_id(cfg, h)) {
        Ok(m) => (m, String::new()),
        Err(e) if e.is(&["ValueError", "LLMError", "RuntimeError"]) => (String::new(), e.message),
        Err(e) => return Err(e),
    };
    let (mut done, mut stale, mut passages) = (0i64, 0i64, 0i64);
    let mut last: Option<Py> = None;
    if !ids.is_empty() && !model.is_empty() {
        let mut args = vec![s(model.clone())];
        args.extend(db::ints(&ids));
        let rows = db::all(
            st,
            &format!(
                "SELECT x.media_id, x.digest, x.chunks, x.at FROM rag_index x WHERE x.model = ? AND x.media_id IN ({})",
                db::marks(ids.len())
            ),
            &args,
        )?;
        let seconds = cfg.get("rag_chunk_seconds").clone();
        for mid in &ids {
            let Some(r) = rows.iter().find(|r| db::i(at(r, "media_id")) == Some(*mid)) else {
                continue;
            };
            // (with the vectors kept here: a recording indexed only into the original's LanceDB is built again)
            let here = home.is_none_or(|h| {
                db::i(at(r, "chunks")).unwrap_or(0) == 0 || has_vectors(h, &model, Some(*mid))
            });
            if *at(r, "digest") == s(digest(&lines(st, *mid)?, &seconds)) && here {
                done += 1;
            } else {
                stale += 1;
            }
            passages += db::i(at(r, "chunks")).unwrap_or(0);
            let have = last.take().filter(Py::truthy).unwrap_or_else(|| int(0));
            let when = if at(r, "at").truthy() {
                at(r, "at").clone()
            } else {
                int(0)
            };
            let more =
                crate::py::number(&when).unwrap_or(0.0) > crate::py::number(&have).unwrap_or(0.0);
            last = Some(if more { when } else { have });
        }
    }
    let n = ids.len() as i64;
    Ok(dict([
        ("collection", int(cid)),
        ("recordings", int(n)),
        ("indexed", int(done)),
        ("stale", int(stale)),
        ("missing", int(n - done - stale)),
        ("passages", int(passages)),
        ("model", s(model)),
        ("problem", s(problem)),
        ("built", last.unwrap_or(Py::None)),
        ("ready", Py::Bool(!ids.is_empty() && done == n)),
    ]))
}

fn stamp(t: f64) -> String {
    let s = t as i64;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// `chunks(lines, seconds, max_chars)`: passages of consecutive lines (the last line of one starts
/// the next, so nothing falls between).
pub fn chunks(lines: &[Dict], seconds: f64, max_chars: usize) -> Vec<Py> {
    let num = |l: &Dict, k: &str| crate::py::number(at(l, k)).filter(|x| *x != 0.0);
    let mut out: Vec<Py> = Vec::new();
    let close = |cur: &[Dict], out: &mut Vec<Py>| {
        if cur.is_empty() {
            return;
        }
        let text: Vec<String> = cur
            .iter()
            .map(|l| {
                let who = at(l, "speaker").to_str();
                let tr = at(l, "translation");
                format!(
                    "[{}] {}{}{}",
                    stamp(num(l, "t0").unwrap_or(0.0)),
                    if who.is_empty() {
                        String::new()
                    } else {
                        format!("{who}: ")
                    },
                    at(l, "text").to_str(),
                    if tr.truthy() {
                        format!(" ({})", tr.to_str())
                    } else {
                        String::new()
                    }
                )
            })
            .collect();
        let mut speakers: Vec<String> = Vec::new();
        for l in cur {
            let w = at(l, "speaker").to_str();
            if !w.is_empty() && !speakers.contains(&w) {
                speakers.push(w);
            }
        }
        let first = &cur[0];
        let last = &cur[cur.len() - 1];
        out.push(dict([
            ("t0", Py::Float(num(first, "t0").unwrap_or(0.0))),
            (
                "t1",
                Py::Float(num(last, "t1").or_else(|| num(last, "t0")).unwrap_or(0.0)),
            ),
            ("first", at(first, "idx").clone()),
            ("last", at(last, "idx").clone()),
            ("speakers", s(speakers.join(", "))),
            ("text", s(text.join("\n"))),
        ]));
    };
    let mut cur: Vec<Dict> = Vec::new();
    let mut size = 0usize;
    for l in lines {
        cur.push(l.clone());
        size += at(l, "text").to_str().chars().count()
            + str_or_empty(at(l, "translation")).chars().count();
        let span = num(l, "t1").or_else(|| num(l, "t0")).unwrap_or(0.0)
            - num(&cur[0], "t0").unwrap_or(0.0);
        if span >= seconds || size >= max_chars {
            close(&cur, &mut out);
            cur = vec![l.clone()];
            size = at(l, "text").to_str().chars().count();
        }
    }
    let ends_last = |out: &[Py], cur: &[Dict]| {
        out.last()
            .is_some_and(|p| *crate::py::get_or_none(p, "last") == *at(&cur[cur.len() - 1], "idx"))
    };
    if !cur.is_empty() && (out.is_empty() || !ends_last(&out, &cur)) {
        close(&cur, &mut out);
    }
    out
}

// --------------------------------------------------------------------------- embeddings

/// fastembed run in this process (fusion-ml's, registered by the app): the model, the cache folder and the
/// texts give `None` when it doesn't run that model (the embedder then says which one to pick), else the
/// vectors (not normalised, as fastembed gives them) or why it failed.
pub type LocalEmbed =
    fn(&str, &std::path::Path, &[String]) -> Option<std::result::Result<Vec<Vec<f32>>, String>>;

/// What a local embedding model that doesn't run inside Fusion gets: what happened and what to pick.
pub fn not_built_in(model: &str) -> String {
    format!(
        "The local embedding model \"{model}\" doesn't run inside Fusion. In Settings › Search and chats, pick a \
         built-in local model ({}) or an AI provider's embeddings, then build the index again.",
        BUILT_IN.join(" or ")
    )
}

static LOCAL_EMBED: std::sync::OnceLock<LocalEmbed> = std::sync::OnceLock::new();

/// Run local embeddings with `f` from now on (the first registration stays).
pub fn set_local_embed(f: LocalEmbed) {
    let _ = LOCAL_EMBED.set(f);
}

/// An adapter on the embedding model's unit vectors (fusion-tune, ADR-034): `y = W x` (`weight` row-major, `dim ×
/// dim`), made unit length again. Search by meaning uses it once the owner picks it: the index's vectors are kept
/// under its own model id (`<base>+<name>`, [`adapted_id`]), so the model as it was stays one switch away.
#[derive(Debug, Clone)]
pub struct Adapter {
    pub name: String,
    pub dim: usize,
    pub weight: Vec<f32>,
}

impl Adapter {
    /// A unit vector through the adapter, unit length again (None: it has another length than the adapter's).
    pub fn apply(&self, v: &[f32]) -> Option<Vec<f32>> {
        if v.len() != self.dim || self.weight.len() != self.dim * self.dim {
            return None;
        }
        let mut y: Vec<f32> = self
            .weight
            .chunks_exact(self.dim)
            .map(|row| row.iter().zip(v).map(|(a, b)| a * b).sum())
            .collect();
        let n = y.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        for x in &mut y {
            *x /= n;
        }
        Some(y)
    }
}

/// The adapter in use over pytts's home for a base model id (fusion-tune registers it), if any.
pub type AdapterFor = fn(&std::path::Path, &str) -> Option<Arc<Adapter>>;

static ADAPTER: std::sync::OnceLock<AdapterFor> = std::sync::OnceLock::new();

/// Look up the adapter in use with `f` from now on (the first registration stays).
pub fn set_adapter(f: AdapterFor) {
    let _ = ADAPTER.set(f);
}

/// The "same or not" adapters in use (fusion-tune's `same`, ADR-082), by the base model id of the prints they
/// adapt: face prints, voiceprints, picture vectors. Faces, voices and pictures compare their prints through
/// [`viewed`]; the stored prints are never changed, so the model as it was stays one switch away.
static VIEWS: std::sync::RwLock<std::collections::BTreeMap<String, Arc<Adapter>>> =
    std::sync::RwLock::new(std::collections::BTreeMap::new());

/// The adapter prints of `base` are compared through from now on (None: the model as it is).
pub fn set_view(base: &str, adapter: Option<Arc<Adapter>>) {
    let mut v = VIEWS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match adapter {
        Some(a) => {
            v.insert(base.to_string(), a);
        }
        None => {
            v.remove(base);
        }
    }
}

/// The adapter in use for prints of `base`, if any.
pub fn view(base: &str) -> Option<Arc<Adapter>> {
    VIEWS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(base)
        .cloned()
}

/// A print of `base` as it is compared now: through the adapter in use (unit length), else as it is.
pub fn viewed(base: &str, v: Vec<f32>) -> Vec<f32> {
    match view(base) {
        Some(a) => a.apply(&v).unwrap_or(v),
        None => v,
    }
}

/// The model id the index keeps an adapter's vectors under.
pub fn adapted_id(base: &str, adapter: &str) -> String {
    format!("{base}+{adapter}")
}

/// The adapter in use for `base` in this home (None without one, or before fusion-tune registered).
pub fn active_adapter(home: &std::path::Path, base: &str) -> Option<Arc<Adapter>> {
    ADAPTER.get().and_then(|f| f(home, base))
}

/// The model id search by meaning uses now: [`embedder_id`], or its adapted id while an adapter is in use.
pub fn current_id(cfg: &Settings, home: &std::path::Path) -> Result<String> {
    let base = embedder_id(cfg)?;
    Ok(match active_adapter(home, &base) {
        Some(a) => adapted_id(&base, &a.name),
        None => base,
    })
}

/// `Embedder(cfg)`: text to unit vectors, from the AI provider or fastembed (local).
pub struct Embedder {
    pub id: String,
    /// The model's own id (`id` without the adapter's name).
    pub base_id: String,
    /// The adapter in use (ADR-034): applied to every vector this gives.
    adapter: Option<Arc<Adapter>>,
    kind: String,
    model: String,
    client: Option<crate::llm::Client>,
    /// Fusion's home (the local models' cache is under it).
    pub home: std::path::PathBuf,
}

impl Embedder {
    /// The embedder the settings choose, through the adapter in use (if any).
    pub fn new(cfg: &Settings, home: &std::path::Path) -> Result<Embedder> {
        let mut e = Embedder::base(cfg, home)?;
        if let Some(a) = active_adapter(home, &e.base_id) {
            e.id = adapted_id(&e.base_id, &a.name);
            e.adapter = Some(a);
        }
        Ok(e)
    }

    /// The model as it is, with no adapter (what adapters are trained on).
    pub fn base(cfg: &Settings, home: &std::path::Path) -> Result<Embedder> {
        let id = embedder_id(cfg)?;
        Embedder::of_id(cfg, home, id)
    }

    /// The embedder of one index (its model id, "fastembed:<model>" or "ai:<provider>:<model>"; empty: the one
    /// the settings choose): search can use any index kept, not only the one in use (ADR-125). An AI provider's
    /// index is usable only with that provider set up in Settings › AI.
    pub fn for_index(cfg: &Settings, home: &std::path::Path, index: &str) -> Result<Embedder> {
        let index = index.trim();
        if index.is_empty() {
            return Embedder::new(cfg, home);
        }
        let current = current_id(cfg, home)?;
        if index == current {
            return Embedder::new(cfg, home);
        }
        let (base, adapter) = match index.split_once('+') {
            Some((b, a)) => (b, Some(a)),
            None => (index, None),
        };
        let mut p = base.splitn(3, ':');
        match (p.next(), p.next(), p.next()) {
            (Some("fastembed"), Some(m), None) if !m.is_empty() => {}
            (Some("ai"), Some(provider), Some(m)) if !m.is_empty() => {
                let set = pycompat::lower(&str_or_empty(cfg.get("ai_provider")));
                if set != provider {
                    return Err(db::value_error(format!(
                        "the index {index} is {provider}'s embeddings, and the AI provider set up now is \
                         {set}: pick another index, or set {provider} up in Settings › AI"
                    )));
                }
            }
            _ => {
                return Err(db::value_error(format!(
                    "there's no index {index}: pick one of those Settings › Search and chats › Search by meaning lists"
                )));
            }
        }
        let mut e = Embedder::of_id(cfg, home, base.to_string())?;
        if let Some(name) = adapter {
            match active_adapter(home, base).filter(|a| a.name == name) {
                Some(a) => {
                    e.id = index.to_string();
                    e.adapter = Some(a);
                }
                None => {
                    return Err(db::value_error(format!(
                        "the index {index} is made through the adapter {name}, which isn't in use: pick \
                         another index, or switch that adapter on again"
                    )));
                }
            }
        }
        Ok(e)
    }

    /// This one on another local index (`fastembed:<model>`), without an adapter.
    #[must_use]
    pub fn of_index(&self, id: &str) -> Embedder {
        Embedder {
            id: id.to_string(),
            base_id: id.to_string(),
            adapter: None,
            kind: "fastembed".into(),
            model: id.strip_prefix("fastembed:").unwrap_or(id).to_string(),
            client: None,
            home: self.home.clone(),
        }
    }

    fn of_id(cfg: &Settings, home: &std::path::Path, id: String) -> Result<Embedder> {
        let kind = id.split(':').next().unwrap_or_default().to_string();
        let model = if kind == "ai" {
            id.splitn(3, ':').nth(2).unwrap_or_default().to_string()
        } else {
            id.split_once(':')
                .map(|x| x.1.to_string())
                .unwrap_or_default()
        };
        let client = if kind == "ai" {
            Some(crate::llm::Client::from_settings(cfg)?)
        } else {
            None
        };
        Ok(Embedder {
            base_id: id.clone(),
            adapter: None,
            id,
            kind,
            model,
            client,
            home: home.to_path_buf(),
        })
    }

    fn fastembed(&self, texts: &[String]) -> Result<Vec<Vec<f64>>> {
        let cache = self.home.join("models").join("fastembed");
        // Fusion runs local embeddings only in its own process (the single binary, unit SB): a model it
        // doesn't run is refused with what to pick instead, never handed to an outside Python
        let Some(got) = LOCAL_EMBED
            .get()
            .and_then(|f| f(&self.model, &cache, texts))
        else {
            return Err(fusion_config::PyError::new(
                "ValueError",
                not_built_in(&self.model),
            ));
        };
        got.map(|vs| {
            vs.into_iter()
                .map(|v| v.into_iter().map(f64::from).collect())
                .collect()
        })
        .map_err(|e| fusion_config::PyError::new("RuntimeError", format!("local embeddings: {e}")))
    }

    /// `emb(texts)`: one unit vector each, of texts to be found (passages, documents).
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed_as(texts, false)
    }

    /// One unit vector each, of what's looked for (search queries): EmbeddingGemma is told it's a query.
    pub fn embed_query(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed_as(texts, true)
    }

    /// The model this embeds with (without the kind and provider).
    pub fn model(&self) -> &str {
        &self.model
    }

    fn embed_as(&self, texts: &[String], query: bool) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let (q, d) = prefixes(&self.model);
        let prefix = if query { q } else { d };
        let owned: Vec<String>;
        let texts = if prefix.is_empty() {
            texts
        } else {
            owned = texts.iter().map(|t| format!("{prefix}{t}")).collect();
            &owned
        };
        let raw: Vec<Vec<f64>> = if let Some(c) = self.client.as_ref().filter(|_| self.kind == "ai")
        {
            let mut v = Vec::new();
            for part in texts.chunks(32) {
                v.extend(c.embed(part, &self.model)?);
            }
            v
        } else {
            self.fastembed(texts)?
        };
        let unit: Vec<Vec<f32>> = raw
            .into_iter()
            .map(|v| {
                let n = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-9);
                v.iter().map(|x| (x / n) as f32).collect()
            })
            .collect();
        match &self.adapter {
            None => Ok(unit),
            Some(a) => unit
                .iter()
                .map(|v| {
                    a.apply(v).ok_or_else(|| {
                        fusion_config::PyError::new(
                            "ValueError",
                            format!(
                                "the adapter {} takes vectors of {} numbers and the model gives {}: pick another \
                                 adapter, or none, in Settings",
                                a.name,
                                a.dim,
                                v.len()
                            ),
                        )
                    })
                })
                .collect(),
        }
    }
}

// --------------------------------------------------------------------------- the vectors

/// Where the passages and their vectors are kept.
pub fn vectors_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("lancedb").join("vectors.db")
}

pub(crate) fn sql_error(e: &rusqlite::Error) -> fusion_config::PyError {
    fusion_config::PyError::new("sqlite3.OperationalError", e.to_string())
}

pub(crate) fn vectors(home: &std::path::Path) -> Result<rusqlite::Connection> {
    let p = vectors_path(home);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let con = fusion_db::open(&p).map_err(|e| sql_error(&e))?;
    con.busy_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| sql_error(&e))?;
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS chunks (model TEXT NOT NULL, media_id INTEGER NOT NULL, t0 REAL, t1 REAL, \
         first INTEGER, last INTEGER, speakers TEXT, text TEXT, vector BLOB NOT NULL); \
         CREATE INDEX IF NOT EXISTS chunks_by ON chunks(model, media_id);",
    )
    .map_err(|e| sql_error(&e))?;
    Ok(con)
}

/// Whether the vectors kept here have a recording's passages (or the model at all, with no recording).
pub fn has_vectors(home: &std::path::Path, model: &str, media_id: Option<i64>) -> bool {
    if !vectors_path(home).is_file() {
        return false;
    }
    let Ok(con) = vectors(home) else {
        return false;
    };
    let got = match media_id {
        Some(m) => con.query_row(
            "SELECT 1 FROM chunks WHERE model = ? AND media_id = ? LIMIT 1",
            rusqlite::params![model, m],
            |_| Ok(()),
        ),
        None => con.query_row(
            "SELECT 1 FROM chunks WHERE model = ? LIMIT 1",
            rusqlite::params![model],
            |_| Ok(()),
        ),
    };
    got.is_ok()
}

fn put_vectors(
    home: &std::path::Path,
    model: &str,
    media_id: i64,
    parts: &[Py],
    vecs: &[Vec<f32>],
) -> Result<()> {
    let mut con = vectors(home)?;
    let tx = con.transaction().map_err(|e| sql_error(&e))?;
    tx.execute(
        "DELETE FROM chunks WHERE model = ? AND media_id = ?",
        rusqlite::params![model, media_id],
    )
    .map_err(|e| sql_error(&e))?;
    for (p, v) in parts.iter().zip(vecs) {
        let g = |k: &str| crate::py::get_or_none(p, k).clone();
        let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        tx.execute(
            "INSERT INTO chunks(model, media_id, t0, t1, first, last, speakers, text, vector) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                model,
                media_id,
                crate::py::number(&g("t0")),
                crate::py::number(&g("t1")),
                db::i(&g("first")),
                db::i(&g("last")),
                g("speakers").to_str(),
                g("text").to_str(),
                blob
            ],
        )
        .map_err(|e| sql_error(&e))?;
    }
    tx.commit().map_err(|e| sql_error(&e))
}

/// `build(store, collection_id, cfg, progress, force)`: the collection's recordings that aren't indexed (or
/// changed since) cut into passages and embedded.
pub fn build(
    st: &Arc<Store>,
    collection_id: &Py,
    cfg: &Settings,
    emb: &Embedder,
    progress: Option<&dyn Fn(Py)>,
    force: bool,
) -> Result<Py> {
    ensure_schema(st)?;
    let cid = crate::collect::resolve(st, collection_id)?;
    let ids = crate::collect::member_ids(st, cid)?;
    build_ids(st, &ids, cfg, emb, progress, force)
}

/// These recordings' passages (the ones not indexed, or changed since) cut and embedded: a collection's index,
/// or the whole archive's for the chat's search by meaning - the same rows (one set per recording and model),
/// so a recording indexed for one is indexed for both.
pub fn build_ids(
    st: &Arc<Store>,
    ids: &[i64],
    cfg: &Settings,
    emb: &Embedder,
    progress: Option<&dyn Fn(Py)>,
    force: bool,
) -> Result<Py> {
    ensure_schema(st)?;
    let seconds = cfg.get("rag_chunk_seconds").clone();
    let secs = crate::py::number(&seconds).unwrap_or(45.0);
    let (mut added, mut skipped, mut passages) = (0i64, 0i64, 0i64);
    for (n, &mid) in ids.iter().enumerate() {
        let ls = lines(st, mid)?;
        let dg = digest(&ls, &seconds);
        let row = db::one(
            st,
            "SELECT digest, chunks FROM rag_index WHERE media_id = ? AND model = ?",
            &[int(mid), s(emb.id.as_str())],
        )?;
        let kept = row.as_ref().is_some_and(|r| {
            *at(r, "digest") == s(dg.as_str())
                && (db::i(at(r, "chunks")).unwrap_or(0) == 0
                    || has_vectors(&emb.home, &emb.id, Some(mid)))
        });
        if kept && !force {
            skipped += 1;
        } else {
            let parts = chunks(&ls, secs, 1400);
            let meta = db::one(
                st,
                "SELECT name, title, dated FROM media WHERE id = ?",
                &[int(mid)],
            )?;
            let head = match &meta {
                Some(m) if at(m, "title").truthy() => at(m, "title").to_str(),
                Some(m) => crate::graph::pstr(m.get_str("name").unwrap_or(&s(""))),
                None => String::new(),
            };
            let texts: Vec<String> = parts
                .iter()
                .map(|p| format!("{head}\n{}", crate::py::get_or_none(p, "text").to_str()))
                .collect();
            let vecs = emb.embed(&texts)?;
            put_vectors(&emb.home, &emb.id, mid, &parts, &vecs)?;
            db::exec(
                st,
                "INSERT INTO rag_index(media_id, model, digest, chunks, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id, \
                 model) DO UPDATE SET digest = excluded.digest, chunks = excluded.chunks, at = excluded.at",
                &[
                    int(mid),
                    s(emb.id.as_str()),
                    s(dg),
                    int(parts.len() as i64),
                    Py::Float(fusion_catalogue::clock::time()),
                ],
            )?;
            db::commit(st)?;
            added += 1;
            passages += parts.len() as i64;
        }
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("step", s("indexing")),
                ("done", int(n as i64 + 1)),
                ("total", int(ids.len() as i64)),
            ]));
        }
    }
    Ok(dict([
        ("recordings", int(ids.len() as i64)),
        ("indexed", int(added)),
        ("unchanged", int(skipped)),
        ("passages", int(passages)),
        ("model", s(emb.id.as_str())),
    ]))
}

/// `search(store, collection_id, cfg, query, k, per_recording)`: the passages closest to the query among the
/// collection's recordings, best first.
pub fn search(
    st: &Arc<Store>,
    collection_id: &Py,
    emb: &Embedder,
    query: &str,
    k: usize,
    per_recording: usize,
) -> Result<Py> {
    let cid = crate::collect::resolve(st, collection_id)?;
    let ids = crate::collect::member_ids(st, cid)?;
    search_ids(st, Some(&ids), emb, query, k, per_recording)
}

/// The recordings whose passages are kept here for a model (what's indexed).
pub fn indexed_media(
    home: &std::path::Path,
    model: &str,
) -> Result<std::collections::HashSet<i64>> {
    if !vectors_path(home).is_file() {
        return Ok(std::collections::HashSet::new());
    }
    let con = vectors(home)?;
    let mut stmt = con
        .prepare("SELECT DISTINCT media_id FROM chunks WHERE model = ?")
        .map_err(|e| sql_error(&e))?;
    let ids = stmt
        .query_map(rusqlite::params![model], |r| r.get::<_, i64>(0))
        .map_err(|e| sql_error(&e))?
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| sql_error(&e))?;
    Ok(ids)
}

/// The passages closest to the query among these recordings (None: every recording of the catalogue that
/// isn't music, for the chat's search by meaning over the whole archive), best first, at most `per_recording`
/// from one recording.
pub fn search_ids(
    st: &Arc<Store>,
    ids: Option<&[i64]>,
    emb: &Embedder,
    query: &str,
    k: usize,
    per_recording: usize,
) -> Result<Py> {
    if ids.is_some_and(<[i64]>::is_empty) || pycompat::strip(query).is_empty() {
        return Ok(Py::List(Vec::new()));
    }
    if !has_vectors(&emb.home, &emb.id, None) {
        return Err(db::lookup_error(if ids.is_some() {
            "this collection isn't indexed yet: build its index first"
        } else {
            "nothing is indexed by meaning yet: build the index first"
        }));
    }
    let qv = emb
        .embed_query(&[query.to_string()])?
        .into_iter()
        .next()
        .unwrap_or_default();
    search_vec(st, ids, &emb.home, &emb.id, &qv, k, per_recording)
}

/// [`search_ids`] with the query's vector already made (one search over recordings, files and media embeds it once).
pub fn search_vec(
    st: &Arc<Store>,
    ids: Option<&[i64]>,
    home: &std::path::Path,
    model: &str,
    qv: &[f32],
    k: usize,
    per_recording: usize,
) -> Result<Py> {
    if ids.is_some_and(<[i64]>::is_empty) || !vectors_path(home).is_file() {
        return Ok(Py::List(Vec::new()));
    }
    let con = vectors(home)?;
    let cols =
        "SELECT media_id, t0, t1, first, last, speakers, text, vector FROM chunks WHERE model = ?";
    let mut args: Vec<rusqlite::types::Value> =
        vec![rusqlite::types::Value::Text(model.to_string())];
    let live = || -> Result<std::collections::HashSet<i64>> {
        // (a deleted recording's passages may still be in the vectors: the catalogue's own only, not music)
        Ok(db::all(
            st,
            &format!(
                "SELECT id FROM media WHERE {}",
                crate::audioclass::not_music("id")
            ),
            &[],
        )?
        .iter()
        .filter_map(|r| db::i(at(r, "id")))
        .collect())
    };
    let path = vectors_path(home);
    let (sql, allowed) = if crate::rag_held::wanted(&path) {
        let take = match ids {
            Some(ids) => ids.iter().copied().collect(),
            None => live()?,
        };
        let rowids = crate::rag_held::likely(&path, model, qv, k.saturating_mul(4), &take)
            .map_err(|e| sql_error(&e))?;
        (
            format!("{cols} {} ORDER BY rowid", crate::rag_held::only(&rowids)),
            None,
        )
    } else if let Some(ids) = ids {
        args.extend(ids.iter().map(|i| rusqlite::types::Value::Integer(*i)));
        (
            format!(
                "{cols} AND media_id IN ({}) ORDER BY rowid",
                vec!["?"; ids.len()].join(", ")
            ),
            None,
        )
    } else {
        (format!("{cols} ORDER BY rowid"), Some(live()?))
    };
    // (many passages: the nearest by a first look only)
    let near = crate::coarse::rows(
        &con,
        home,
        &crate::coarse::Which {
            table: "chunks",
            owner: "media_id",
            model,
            kind: None,
        },
        qv,
        |m| match (&allowed, ids) {
            (Some(live), _) => live.contains(&m),
            (None, Some(ids)) => ids.contains(&m),
            (None, None) => true,
        },
        k,
        per_recording,
    )?;
    let sql = match near {
        Some(rows) => {
            args = vec![
                rusqlite::types::Value::Text(rows),
                rusqlite::types::Value::Text(model.to_string()),
            ];
            format!(
                "{} ORDER BY rowid",
                cols.replace(
                    "WHERE model = ?",
                    "WHERE rowid IN (SELECT value FROM json_each(?)) AND +model = ?"
                )
            )
        }
        None => sql,
    };
    struct Hit {
        media_id: i64,
        t0: Option<f64>,
        t1: Option<f64>,
        first: Option<i64>,
        last: Option<i64>,
        speakers: Option<String>,
        text: Option<String>,
        score: f64,
    }
    // the best k * 4 passages, in the order a stable sort of all of them by score keeps (the first of equals first)
    let cap = k.saturating_mul(4);
    let mut hits: Vec<Hit> = Vec::new();
    let mut stmt = con.prepare(&sql).map_err(|e| sql_error(&e))?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(args))
        .map_err(|e| sql_error(&e))?;
    while let Some(r) = rows.next().map_err(|e| sql_error(&e))? {
        let media_id: i64 = r.get(0).map_err(|e| sql_error(&e))?;
        if cap == 0 || allowed.as_ref().is_some_and(|a| !a.contains(&media_id)) {
            continue;
        }
        let blob: Vec<u8> = r.get(7).map_err(|e| sql_error(&e))?;
        let v: Vec<f32> = blob
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let dot: f64 = v
            .iter()
            .zip(qv)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum();
        if hits.len() >= cap
            && hits
                .last()
                .is_some_and(|w| w.score.total_cmp(&dot) != std::cmp::Ordering::Less)
        {
            continue;
        }
        let at_ = hits.partition_point(|h| h.score.total_cmp(&dot) != std::cmp::Ordering::Less);
        hits.insert(
            at_,
            Hit {
                media_id,
                t0: r.get(1).map_err(|e| sql_error(&e))?,
                t1: r.get(2).map_err(|e| sql_error(&e))?,
                first: r.get(3).map_err(|e| sql_error(&e))?,
                last: r.get(4).map_err(|e| sql_error(&e))?,
                speakers: r.get(5).map_err(|e| sql_error(&e))?,
                text: r.get(6).map_err(|e| sql_error(&e))?,
                score: dot,
            },
        );
        hits.truncate(cap);
    }
    let found: Vec<i64> = hits.iter().map(|h| h.media_id).collect();
    let names = db::all(
        st,
        "SELECT id, name, title, dated, duration FROM media WHERE id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(&found))],
    )?;
    let (mut out, mut per) = (Vec::new(), std::collections::HashMap::<i64, usize>::new());
    for h in hits {
        let seen = per.entry(h.media_id).or_insert(0);
        if *seen >= per_recording {
            continue;
        }
        *seen += 1;
        let m = names
            .iter()
            .find(|r| db::i(at(r, "id")) == Some(h.media_id));
        let g = |k: &str| m.map_or(Py::None, |r| at(r, k).clone());
        let opt_f = |x: Option<f64>| x.map_or(Py::None, Py::Float);
        let opt_i = |x: Option<i64>| x.map_or(Py::None, int);
        let opt_s = |x: Option<String>| x.map_or(Py::None, s);
        out.push(dict([
            ("media_id", int(h.media_id)),
            ("name", g("name")),
            ("title", g("title")),
            ("dated", g("dated")),
            ("t0", opt_f(h.t0)),
            ("t1", opt_f(h.t1)),
            ("first", opt_i(h.first)),
            ("last", opt_i(h.last)),
            ("speakers", opt_s(h.speakers)),
            ("text", opt_s(h.text)),
            ("score", Py::Float(pycompat::round_float(h.score, 4))),
        ]));
        if out.len() >= k {
            break;
        }
    }
    Ok(Py::List(out))
}

const ANSWER: &str = "Answer the question from these passages of recordings in the collection \"{name}\". Each passage starts \
with its recording as [#id]. Cite every claim as [#id @ hh:mm:ss] using the timestamps in the passages. \
If the passages don't hold the answer, say so plainly.";

/// `answer_messages(name, passages, history, question, system)`.
pub fn answer_messages(
    name: &str,
    passages: &[Py],
    history: &[Py],
    question: &str,
    system: &str,
) -> Vec<Py> {
    let g = crate::py::get_or_none;
    let ctx: Vec<String> = passages
        .iter()
        .map(|p| {
            let dated = g(p, "dated");
            let when = if dated.truthy() {
                pycompat::datetime::local_strftime(
                    "%Y-%m-%d",
                    crate::py::number(dated).unwrap_or(0.0),
                )
            } else {
                String::new()
            };
            let title = g(p, "title");
            let name = g(p, "name");
            let head = if title.truthy() {
                title.to_str()
            } else if name.truthy() {
                name.to_str()
            } else {
                String::new()
            };
            format!(
                "=== [#{}] {head} {when} ===\n{}",
                g(p, "media_id").to_str(),
                g(p, "text").to_str()
            )
        })
        .collect();
    let mut out = vec![dict([
        ("role", s("system")),
        (
            "content",
            s(format!("{system}\n\n{}", ANSWER.replace("{name}", name))),
        ),
    ])];
    let kept: Vec<&Py> = history
        .iter()
        .filter(|m| g(m, "content").truthy())
        .collect();
    out.extend(
        kept[kept.len().saturating_sub(6)..]
            .iter()
            .map(|m| (*m).clone()),
    );
    out.push(dict([
        ("role", s("user")),
        (
            "content",
            s(format!(
                "Passages:\n\n{}\n\nQuestion: {question}",
                ctx.join("\n\n")
            )),
        ),
    ]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_goes_by_the_model() {
        assert_eq!(close_enough("intfloat/multilingual-e5-small").any, 0.2);
        for m in [GEMMA, GEMMA_512, GEMMA_256, "google/embeddinggemma-2-128d"] {
            let c = close_enough(m);
            assert!(0.6 < c.any && c.any < c.sure && c.sure < 0.9, "{m}: {c:?}");
            assert_eq!(
                close_enough(&format!("fastembed:{m}")),
                c,
                "by its index's name"
            );
        }
    }

    #[test]
    fn passages_overlap_by_a_line() {
        let line = |idx: i64, t0: f64, text: &str| {
            let mut d = Dict::new();
            for (k, v) in [
                ("idx", int(idx)),
                ("t0", Py::Float(t0)),
                ("t1", Py::Float(t0 + 10.0)),
                ("text", s(text)),
                ("translation", Py::None),
                ("speaker", s("Ali")),
            ] {
                d.insert(s(k), v);
            }
            d
        };
        let ls: Vec<Dict> = (0..6)
            .map(|i| line(i, i as f64 * 20.0, "theek hai"))
            .collect();
        let got = chunks(&ls, 45.0, 1400);
        let firsts: Vec<String> = got
            .iter()
            .map(|p| crate::py::get_or_none(p, "first").to_str())
            .collect();
        assert_eq!(firsts, ["0", "2", "4"]);
    }

    #[test]
    fn local_embeddings_run_in_process_and_come_back_unit_length() {
        fn fake(
            model: &str,
            cache: &std::path::Path,
            texts: &[String],
        ) -> Option<std::result::Result<Vec<Vec<f32>>, String>> {
            (BUILT_IN.contains(&model) && cache.ends_with("models/fastembed")).then(|| {
                Ok(texts
                    .iter()
                    .map(|t| {
                        // EmbeddingGemma is told what each text is; MiniLM gets it as it is
                        let told = t.starts_with("title: none | text: ")
                            || t.starts_with("task: search result | query: ");
                        if told == (model == GEMMA) {
                            vec![3.0, 4.0]
                        } else {
                            vec![1.0, 0.0]
                        }
                    })
                    .collect())
            })
        }
        set_local_embed(fake);
        let mut cfg = Settings::defaults(&fusion_config::settings::PATHS);
        cfg.set("embed_provider", s("fastembed"));
        cfg.set("embed_model", s(""));
        let e = Embedder::new(&cfg, std::path::Path::new("/nonexistent/home")).ok();
        assert_eq!(
            e.as_ref().map(|e| e.id.clone()),
            Some(format!("fastembed:{GEMMA}"))
        );
        let got = e
            .as_ref()
            .and_then(|e| e.embed(&["a".into(), "b".into()]).ok());
        assert_eq!(got, Some(vec![vec![0.6, 0.8], vec![0.6, 0.8]]));
        let got = e.and_then(|e| e.embed_query(&["a".into()]).ok());
        assert_eq!(got, Some(vec![vec![0.6, 0.8]]));
        // the index of the model before it stays usable
        let old = Embedder::for_index(
            &cfg,
            std::path::Path::new("/nonexistent/home"),
            &format!("fastembed:{MINILM}"),
        )
        .ok();
        assert_eq!(
            old.as_ref().map(|e| e.model().to_string()),
            Some(MINILM.to_string())
        );
        let got = old.and_then(|e| e.embed_query(&["a".into()]).ok());
        assert_eq!(got, Some(vec![vec![0.6, 0.8]]));
        assert!(Embedder::for_index(&cfg, std::path::Path::new("/x"), "nope").is_err());
        // a model Fusion doesn't run is refused (no outside Python), saying what to pick instead
        cfg.set("embed_model", s("BAAI/bge-small-en-v1.5"));
        let refused = Embedder::new(&cfg, std::path::Path::new("/nonexistent/home"))
            .ok()
            .and_then(|e| e.embed(&["a".into()]).err())
            .map(|e| e.message);
        assert_eq!(refused, Some(not_built_in("BAAI/bge-small-en-v1.5")));
        assert!(not_built_in("x").contains("paraphrase-multilingual-MiniLM-L12-v2"));
    }
}
