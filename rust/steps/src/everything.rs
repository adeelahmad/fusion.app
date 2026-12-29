//! One search over everything (ADR-136): the words of recordings and files, pictures, moments of videos and stretches
//! of sound, all by meaning, with EmbeddingGemma 2.
//!
//! - `media.embed` (extract): a picture, a video's keyframes in stretches of a few, or a sound half a minute at a time,
//!   read by EmbeddingGemma 2 on this computer and kept beside the text's passages (`fusion_reads::rag_media`).
//! - `GET /api/search/everything?q=` (words), or `?like=x12` (a file kept; `t=`, `kind=`: which moment of it);
//!   `POST /api/search/everything {image: "<data URL or base64>", sound: "<a WAV file, the same>", text}` (a picture or
//!   a sound sent with the request, and words read together with it: this photo, "but at night"). `kinds=`, `from=`,
//!   `to=`, `tag=` and `collection=` narrow it; `limit=` is per group.
//! - `search.everything` (query): the same from a flow.
//!
//! The answer is in groups, one for each kind, best first in each. A picture's closeness to words and a passage's are
//! not the same measure, so they're never mixed in one list.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use fusion_images::decode;
use fusion_ml::gemma;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::rag::{self, Embedder};
use fusion_reads::rag_media::{self, Kind, Piece};
use fusion_reads::{db, rag_texts};
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app_of;
use crate::image::{first_frame, image_in, picture, picture_made};
use crate::meta::blocking;

/// The groups of an answer, in the order they're shown.
pub const GROUPS: [&str; 5] = ["recordings", "files", "pictures", "videos", "sounds"];

fn media_kind(group: &str) -> Option<Kind> {
    match group {
        "pictures" => Some(Kind::Picture),
        "videos" => Some(Kind::Video),
        "sounds" => Some(Kind::Sound),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------------ narrowing

/// What a search is narrowed to. Empty: everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Narrow {
    /// Seconds since 1970: dated at or after, and before.
    pub from: Option<f64>,
    pub to: Option<f64>,
    /// With every one of these tags.
    pub tags: Vec<String>,
    /// In this collection (its id or name).
    pub collection: String,
}

/// The files a search may find.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reach {
    pub resources: HashSet<i64>,
    pub recordings: Vec<i64>,
}

impl Narrow {
    fn any(&self) -> bool {
        self.from.is_some()
            || self.to.is_some()
            || !self.tags.is_empty()
            || !self.collection.trim().is_empty()
    }

    /// The files it leaves (None: all of them).
    pub fn reach(&self, st: &Arc<Store>) -> Result<Option<Reach>> {
        if !self.any() {
            return Ok(None);
        }
        let mut sql = String::from(
            "SELECT r.id, r.media_id FROM resources r LEFT JOIN media m ON m.id = r.media_id WHERE r.state = 'ok'",
        );
        let mut args = Vec::new();
        if let Some(t) = self.from {
            sql.push_str(" AND COALESCE(m.dated, r.dated) >= ?");
            args.push(Py::Float(t));
        }
        if let Some(t) = self.to {
            sql.push_str(" AND COALESCE(m.dated, r.dated) < ?");
            args.push(Py::Float(t));
        }
        let tags: Vec<&str> = self
            .tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .collect();
        for t in tags {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data \
                 ELSE '{}' END, '$.tags') x WHERE f.resource_id = r.id AND f.source = 'user' AND f.producer = 'user' \
                 AND x.type = 'text' AND lower(x.value) = ?)",
            );
            args.push(Py::Str(t.to_lowercase()));
        }
        if !self.collection.trim().is_empty() {
            let cid = fusion_reads::collect::resolve(st, &Py::Str(self.collection.trim().into()))?;
            let members = fusion_reads::collect::member_ids(st, cid)?;
            sql.push_str(
                " AND (r.media_id IN (SELECT value FROM json_each(?)) OR r.id IN (SELECT resource_id FROM \
                 collection_resources WHERE collection_id = ? AND how != 'excluded'))",
            );
            args.push(Py::Str(db::ids_json(&members)));
            args.push(Py::Int(cid.into()));
        }
        fusion_resources::schema::ensure(st)?;
        let mut out = Reach::default();
        for r in db::all(st, &sql, &args)? {
            let Some(id) = db::i(db::at(&r, "id")) else {
                continue;
            };
            out.resources.insert(id);
            out.recordings.extend(db::i(db::at(&r, "media_id")));
        }
        out.recordings.sort_unstable();
        Ok(Some(out))
    }
}

// ------------------------------------------------------------------------------------------------ the search

/// What is looked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    Words(String),
    /// A picture's bytes.
    Picture(Vec<u8>),
    /// A picture's bytes, a WAV file's, or both, and words, read together.
    Together {
        words: String,
        picture: Option<Vec<u8>>,
        sound: Option<Vec<u8>>,
    },
    /// A file kept: like this one, or like the stretch of it that `t` is in.
    Like {
        resource: i64,
        kind: Option<Kind>,
        t: Option<f64>,
    },
}

fn runtime(e: impl ToString) -> PyError {
    PyError::new("RuntimeError", e.to_string())
}

fn cache(home: &Path) -> std::path::PathBuf {
    home.join("models").join("fastembed")
}

/// The model's name in an index's id (`fastembed:<name>`).
fn name_in(index: &str) -> &str {
    index.strip_prefix("fastembed:").unwrap_or(index)
}

/// Everything close in meaning, in [`GROUPS`]; `kinds` picks some of them (none: all).
pub fn search(
    st: &Arc<Store>,
    emb: &Embedder,
    query: &Query,
    kinds: &[String],
    narrow: &Narrow,
    limit: usize,
) -> Result<Value> {
    if let Some(k) = kinds.iter().find(|k| !GROUPS.contains(&k.as_str())) {
        return Err(PyError::new(
            "ValueError",
            format!("there's no kind {k}: pick from {}", GROUPS.join(", ")),
        ));
    }
    let wanted = |g: &str| kinds.is_empty() || kinds.iter().any(|k| k == g);
    let home = emb.home.clone();
    let media = rag_media::model_for(&emb.id);
    let counts = rag_media::counts(&home, &media)?;
    let any_media = counts.values().any(|n| *n > 0);
    // the query as text passages are compared (the index in use), and as pictures, videos and sounds are
    let first = |v: Vec<Vec<f32>>| v.into_iter().next().unwrap_or_default();
    let mut problem = String::new();
    let (as_text, as_media, skip) = match query {
        Query::Words(q) => {
            let q = [q.trim().to_string()];
            if q[0].is_empty() {
                return Err(PyError::new("ValueError", "say what to look for"));
            }
            let look = any_media && GROUPS.iter().any(|g| media_kind(g).is_some() && wanted(g));
            let read = GROUPS.iter().any(|g| media_kind(g).is_none() && wanted(g));
            // only the index that is asked: words sent to a provider for pictures alone would cost for nothing
            let text = if !read && !(look && media == emb.id) {
                Vec::new()
            } else {
                match emb.embed_query(&q) {
                    Ok(v) => first(v),
                    // the text index can't be asked (its provider refused, say): pictures and sounds still can
                    Err(e) if look && media != emb.id => {
                        problem = format!("Words weren't searched: {}", e.message);
                        Vec::new()
                    }
                    Err(e) => return Err(e),
                }
            };
            let seen = if !look {
                Vec::new()
            } else if media == emb.id {
                text.clone()
            } else {
                first(emb.of_index(&media).embed_query(&q)?)
            };
            (text, seen, None)
        }
        Query::Picture(bytes) => {
            let img = fusion_images::image::load_from_memory(bytes).map_err(|e| {
                PyError::new("ValueError", format!("the picture can't be read: {e}"))
            })?;
            let v = crate::gemma::picture(name_in(&media), &cache(&home), &img).map_err(runtime)?;
            let v = unit(v);
            (
                if media == emb.id {
                    v.clone()
                } else {
                    Vec::new()
                },
                v,
                None,
            )
        }
        Query::Together {
            words,
            picture,
            sound,
        } => {
            let bad = |m: String| PyError::new("ValueError", m);
            let img = picture
                .as_ref()
                .map(|b| fusion_images::image::load_from_memory(b))
                .transpose()
                .map_err(|e| bad(format!("the picture can't be read: {e}")))?;
            let x = sound
                .as_ref()
                .map(|b| crate::gemma4::wav(b))
                .transpose()
                .map_err(|e| bad(format!("the sound can't be read: {e}")))?;
            let v = crate::gemma::together(
                name_in(&media),
                &cache(&home),
                words,
                img.as_ref(),
                x.as_deref(),
            )
            .map(unit)
            .map_err(runtime)?;
            (
                if media == emb.id {
                    v.clone()
                } else {
                    Vec::new()
                },
                v,
                None,
            )
        }
        Query::Like { resource, kind, t } => {
            let v = rag_media::vector_of(&home, &media, *resource, *kind, *t)?.ok_or_else(|| {
                PyError::new(
                    "LookupError",
                    format!(
                        "x{resource} hasn't been read by meaning yet: run \"Search everything by meaning\" over it"
                    ),
                )
            })?;
            (
                if media == emb.id {
                    v.clone()
                } else {
                    Vec::new()
                },
                v,
                Some(*resource),
            )
        }
    };
    let reach = narrow.reach(st)?;
    let only = reach.as_ref().map(|r| &r.resources);
    let mut groups = Vec::new();
    for g in GROUPS.into_iter().filter(|g| wanted(g)) {
        let hits = match media_kind(g) {
            Some(kind) => {
                rag_media::search(st, &home, &media, &as_media, kind, only, limit + 1, 2)?
                    .into_iter()
                    .filter(|h| Some(h.resource_id) != skip)
                    .take(limit)
                    .map(|h| media_hit(st, &h))
                    .collect::<Result<Vec<_>>>()?
            }
            None if as_text.is_empty() => Vec::new(),
            None if g == "files" => {
                rag_texts::search_vec(st, &home, &emb.id, &as_text, only, limit, 2)?
                    .iter()
                    .map(file_hit)
                    .collect()
            }
            None => recording_hits(&rag::search_vec(
                st,
                reach.as_ref().map(|r| r.recordings.as_slice()),
                &home,
                &emb.id,
                &as_text,
                limit,
                2,
            )?),
        };
        groups.push(json!({"kind": g, "hits": hits}));
    }
    Ok(json!({
        "groups": groups,
        "indexed": {
            "pictures": counts.get(&Kind::Picture), "videos": counts.get(&Kind::Video), "sounds": counts.get(&Kind::Sound),
        },
        "model": emb.id,
        "media_model": media,
        "problem": problem,
    }))
}

/// A vector at unit length.
fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    for x in &mut v {
        *x /= n;
    }
    v
}

fn media_hit(st: &Store, h: &rag_media::Hit) -> Result<Value> {
    let frame = if h.key.is_empty() {
        None
    } else {
        db::one(
            st,
            "SELECT id FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND key = ? ORDER BY id DESC LIMIT 1",
            &[Py::Int(h.resource_id.into()), Py::Str(h.key.clone())],
        )?
        .and_then(|r| db::i(db::at(&r, "id")))
    };
    Ok(json!({
        "resource": format!("x{}", h.resource_id), "media_id": h.media_id, "name": h.name, "title": h.title,
        "dated": h.dated, "t0": h.t0, "t1": h.t1, "key": h.key, "score": h.score,
        "image": frame.map(|d| format!("/api/resources/x{}/derivatives/{d}/file", h.resource_id)),
    }))
}

fn file_hit(h: &rag_texts::Hit) -> Value {
    json!({
        "resource": format!("x{}", h.resource_id), "media_id": h.media_id, "name": h.name, "title": h.title,
        "dated": h.dated, "t0": h.t0, "page": h.page, "text": h.text, "score": h.score,
    })
}

fn recording_hits(found: &Py) -> Vec<Value> {
    let Py::List(l) = found else {
        return Vec::new();
    };
    l.iter()
        .map(|h| {
            let g = |k: &str| fusion_reads::py::get_or_none(h, k);
            let text = |k: &str| match g(k) {
                Py::None => String::new(),
                v => v.to_str(),
            };
            json!({
                "media_id": db::i(g("media_id")), "name": text("name"), "title": text("title"),
                "dated": fusion_reads::py::number(g("dated")), "t0": fusion_reads::py::number(g("t0")),
                "t1": fusion_reads::py::number(g("t1")), "text": text("text"),
                "score": fusion_reads::py::number(g("score")),
            })
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------ the route

pub const ROUTES: [&str; 2] = ["GET /api/search/everything", "POST /api/search/everything"];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// A day (`2026-12-26`) or seconds since 1970; a day as an end takes the whole day.
fn moment(s: &str, end: bool) -> std::result::Result<Option<f64>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if let Ok(n) = s.parse::<f64>() {
        return Ok(Some(n));
    }
    let day = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| format!("{s} isn't a day: write it like 2026-12-26"))?;
    let day = if end {
        day.succ_opt().unwrap_or(day)
    } else {
        day
    };
    let at = day
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .ok_or_else(|| format!("{s} isn't a day here"))?;
    Ok(Some(at.timestamp() as f64))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let bad = |m: String| PyError::new("ValueError", m);
    let q = |k: &str| req.q(k).unwrap_or_default().trim().to_string();
    let limit = req.int_query("limit", 8)?.clamp(1, 100) as usize;
    let query = if route.starts_with("POST") {
        let body = req.json()?;
        let of = |k: &str| {
            body.get(&Py::Str(k.into()))
                .map(Py::to_str)
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let (image, sound, words) = (of("image"), of("sound"), of("text"));
        let bytes = |s: &str| {
            (!s.is_empty())
                .then(|| crate::scenes::image_bytes(s).map_err(bad))
                .transpose()
        };
        match (bytes(&image)?, bytes(&sound)?) {
            (None, None) => {
                return Err(bad(
                    "image: the picture to look for, or sound: a WAV file, as a data URL".into(),
                ));
            }
            (Some(p), None) if words.is_empty() => Query::Picture(p),
            (picture, sound) => Query::Together {
                words,
                picture,
                sound,
            },
        }
    } else if !q("like").is_empty() {
        let fusion_resources::Ref::Resource(resource) = fusion_resources::Ref::parse(&q("like"))?
        else {
            return Err(bad("like: a file's x<id>".into()));
        };
        Query::Like {
            resource,
            kind: Kind::of(&q("kind")),
            t: q("t").parse().ok(),
        }
    } else {
        Query::Words(q("q"))
    };
    let narrow = Narrow {
        from: moment(&q("from"), false).map_err(bad)?,
        to: moment(&q("to"), true).map_err(bad)?,
        tags: list(&q("tag")),
        collection: q("collection"),
    };
    let cfg = api.cfg()?;
    let emb = Embedder::new(&cfg, &fusion_reads::api::home(api))?;
    let found = search(&st, &emb, &query, &list(&q("kinds")), &narrow, limit)?;
    Ok(Reply::ok(py_of_json(&found)))
}

// ------------------------------------------------------------------------------------------------ the nodes

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Embed::new()), Arc::new(Everything::new())]
}

/// `media.embed`: pictures, videos and sounds kept for search by meaning.
pub struct Embed {
    spec: StepSpec,
}

impl Embed {
    fn new() -> Embed {
        Embed {
            spec: StepSpec::new("media.embed", 1, Class::Cpu)
                .title("Index media by meaning")
                .doc(
                    "Reads a picture, a video (its keyframes, a few at a time) or a sound (half a minute at a time) with \
                     Google's EmbeddingGemma 2 on this computer, and keeps what it means beside your text, so one search \
                     finds a photo, a moment of a video, a sound or a passage. Connect one of the three. A picture takes \
                     a few seconds. The parts of the model that see and hear download once (about 150 MB).",
                )
                .group("search")
                .role(Role::Extract)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes)"),
                )
                .input(
                    Port::new("audio", PortType::Pcm)
                        .optional()
                        .doc("16 kHz mono audio (from Decode)"),
                )
                .output(Port::new("kept", PortType::Json).doc("how many vectors this file has: one for a picture, one for each stretch"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "frames_together": {"type": "integer", "minimum": 1, "maximum": 32, "default": 8,
                            "title": "Video: keyframes read together",
                            "description": "Fewer find a moment more closely; more take less time"},
                        "seconds": {"type": "number", "minimum": 5, "maximum": 30, "default": 30,
                            "title": "Sound: seconds read together"},
                        "force": {"type": "boolean", "default": false, "title": "Read again even when unchanged"}
                    }
                }))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into(), "audio".into()],
                })
                .memo(false),
        }
    }
}

/// The longest stretch of a video read as one (seconds), however far apart its keyframes are.
const VIDEO_SPAN: f64 = 60.0;

/// Which keyframes are read together: at most `most`, and no more than [`VIDEO_SPAN`] from first to last.
pub fn spans(times: &[f64], most: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=times.len() {
        if i == times.len() || i - start >= most.max(1) || times[i] - times[start] > VIDEO_SPAN {
            out.push(start..i);
            start = i;
        }
    }
    out
}

fn model_error(e: &fusion_ml::MlError) -> StepError {
    StepError::blocked("models", format!("EmbeddingGemma 2 didn't run: {}", e.0))
}

fn store_error(e: PyError) -> StepError {
    StepError::transient(format!("search by meaning: {}", e.message))
}

fn hashed(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[async_trait::async_trait]
impl Step for Embed {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("media.embed runs only in the app"))?;
        let cfg = app
            .api
            .cfg()
            .map_err(|e| StepError::transient(e.message.clone()))?;
        let home = fusion_reads::api::home(&app.api);
        let force = ctx.params["force"].as_bool().unwrap_or(false);
        let rid = ctx.resource.id;
        let current = rag::current_id(&cfg, &home)
            .map_err(|e| StepError::permanent(e.message).with_kind("no model"))?;
        let index = rag_media::model_for(&current);
        let cancel = ctx.cancel.clone();
        let mut n = 0;
        if inputs.get("audio").is_some_and(|a| !a.is_null()) {
            let pcm = crate::audio::read_pcm(&ctx, &inputs)?;
            let seconds = ctx.params["seconds"]
                .as_f64()
                .unwrap_or(gemma::LONGEST)
                .clamp(5.0, gemma::LONGEST);
            let (home, index, cancel) = (home.clone(), index.clone(), cancel.clone());
            n += blocking(&ctx, move || {
                let (x, sr) = fusion_pipeline::work::read_mono(&pcm.file)
                    .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))?;
                let x = fusion_audio::resample::resample(&x, sr.max(1), gemma::RATE)
                    .map_err(|e| StepError::permanent(format!("resampling: {}", e.message)))?;
                let mut h = Sha256::new();
                h.update(format!("v1|{seconds}|"));
                for s in &x {
                    h.update(s.to_le_bytes());
                }
                let digest = hashed(h);
                if !force
                    && let Some(n) = rag_media::kept(&home, &index, rid, Kind::Sound, &digest)
                        .map_err(store_error)?
                {
                    return Ok(n);
                }
                let rate = f64::from(gemma::RATE);
                let mut pieces = Vec::new();
                for (i, w) in x.chunks((seconds * rate) as usize).enumerate() {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    // (nothing to hear, or a scrap at the end)
                    if crate::sounds::rms(w) < crate::sounds::QUIET_RMS
                        || (i > 0 && w.len() < gemma::RATE as usize)
                    {
                        continue;
                    }
                    let v = gemma::sound(name_in(&index), &cache(&home), w)
                        .map_err(|e| model_error(&e))?;
                    let from = i as f64 * seconds;
                    pieces.push(Piece {
                        t0: Some(crate::audio::to_original(&pcm.map, from)),
                        t1: Some(crate::audio::to_original(
                            &pcm.map,
                            from + w.len() as f64 / rate,
                        )),
                        key: String::new(),
                        vector: unit(v),
                    });
                }
                rag_media::keep(&home, &index, rid, Kind::Sound, &digest, &pieces)
                    .map_err(store_error)?;
                Ok(pieces.len())
            })
            .await?;
        }
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        if let Some(f) = frames {
            let frames = crate::vision::keyframes(&ctx, &f)?;
            let most = ctx.params["frames_together"]
                .as_u64()
                .unwrap_or(8)
                .clamp(1, 32) as usize;
            let (home, index, cancel) = (home.clone(), index.clone(), cancel.clone());
            n += blocking(&ctx, move || {
                let mut h = Sha256::new();
                h.update(format!("v1|{most}|"));
                for f in &frames {
                    let size = std::fs::metadata(&f.file).map_or(0, |m| m.len());
                    h.update(format!("{}|{:?}|{size}|", f.key, f.t.map(f64::to_bits)));
                }
                let digest = hashed(h);
                if !force
                    && let Some(n) = rag_media::kept(&home, &index, rid, Kind::Video, &digest)
                        .map_err(store_error)?
                {
                    return Ok(n);
                }
                let times: Vec<f64> = frames.iter().map(|f| f.t.unwrap_or(0.0)).collect();
                let mut pieces = Vec::new();
                for r in spans(&times, most) {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    let mut seen = Vec::new();
                    for f in &frames[r.clone()] {
                        match decode::first(&f.file, None) {
                            Ok(img) => seen.push(img),
                            Err(e) => {
                                log::warn!("media.embed: {}: {}", f.file.display(), e.message)
                            }
                        }
                    }
                    if seen.is_empty() {
                        continue;
                    }
                    let v = crate::gemma::video(name_in(&index), &cache(&home), &seen)
                        .map_err(|e| model_error(&e))?;
                    let last = r.end - 1;
                    pieces.push(Piece {
                        t0: Some(times[r.start]),
                        t1: Some(times.get(r.end).copied().unwrap_or(times[last])),
                        key: frames[r.start + r.len() / 2].key.clone(),
                        vector: unit(v),
                    });
                }
                rag_media::keep(&home, &index, rid, Kind::Video, &digest, &pieces)
                    .map_err(store_error)?;
                Ok(pieces.len())
            })
            .await?;
        }
        // (nothing connected to it: the file itself, when that is a picture)
        let itself = ctx.resource.kind == "image" && n == 0;
        if picture_made(&inputs) || itself {
            let path = picture(&ctx, &inputs)?;
            let img = first_frame(&ctx, path).await?;
            n += blocking(&ctx, move || {
                let mut h = Sha256::new();
                h.update(format!("v1|{}x{}|", img.width(), img.height()));
                h.update(img.as_bytes());
                let digest = hashed(h);
                if !force
                    && let Some(n) = rag_media::kept(&home, &index, rid, Kind::Picture, &digest)
                        .map_err(store_error)?
                {
                    return Ok(n);
                }
                let v = crate::gemma::picture(name_in(&index), &cache(&home), &img)
                    .map_err(|e| model_error(&e))?;
                let piece = Piece {
                    t0: None,
                    t1: None,
                    key: String::new(),
                    vector: unit(v),
                };
                rag_media::keep(&home, &index, rid, Kind::Picture, &digest, &[piece])
                    .map_err(store_error)?;
                Ok(1)
            })
            .await?;
        }
        (ctx.progress)(1.0);
        Ok(StepOutputs::default().value("kept", json!(n)))
    }
}

/// `search.everything`: one search over text, pictures, videos and sounds.
pub struct Everything {
    spec: StepSpec,
}

impl Everything {
    fn new() -> Everything {
        Everything {
            spec: StepSpec::new("search.everything", 1, Class::Cpu)
                .title("Search everything by meaning")
                .doc(
                    "Finds what is close in meaning to words, or to this file, among recordings' words, files' text, \
                     pictures, moments of videos and sounds. Each kind comes in its own group, the closest first. Dates, \
                     tags and a collection narrow it. Pictures, videos and sounds are found once Index media by meaning \
                     has read them.",
                )
                .group("search")
                .role(Role::Query)
                .input(Port::new("query", PortType::Text).optional().doc("the words; without them, the node's own"))
                .output(Port::new("groups", PortType::Json).doc("[{kind, hits: [{resource, media_id, title, t0, t1, text, score, ...}]}]"))
                .output(Port::new("count", PortType::Json).doc("how many were found"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "default": "", "title": "Words",
                                  "description": "Empty, with nothing connected: what is like this file"},
                        "kinds": {"type": "array", "items": {"type": "string", "enum": GROUPS}, "default": [],
                                  "title": "Only these kinds", "description": "None: all of them"},
                        "from": {"type": "string", "default": "", "title": "Dated from", "description": "Like 2026-01-31"},
                        "to": {"type": "string", "default": "", "title": "Dated to", "description": "Like 2026-12-31"},
                        "tags": {"type": "string", "default": "", "title": "With these tags", "description": "Separated by commas"},
                        "collection": {"type": "string", "default": "", "title": "In this collection"},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 8, "title": "At most, of each kind"}
                    }
                }))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Everything {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("search.everything runs only in the app"))?;
        let p = &ctx.params;
        let text = |k: &str| p[k].as_str().unwrap_or_default().trim().to_string();
        let words = inputs
            .get("query")
            .and_then(Value::as_str)
            .map(|q| q.trim().to_string())
            .filter(|q| !q.is_empty())
            .unwrap_or_else(|| text("query"));
        let query = if words.is_empty() {
            Query::Like {
                resource: ctx.resource.id,
                kind: None,
                t: None,
            }
        } else {
            Query::Words(words)
        };
        let bad = |m: String| StepError::permanent(m).with_kind("params");
        let narrow = Narrow {
            from: moment(&text("from"), false).map_err(bad)?,
            to: moment(&text("to"), true).map_err(bad)?,
            tags: list(&text("tags")),
            collection: text("collection"),
        };
        let kinds: Vec<String> = p["kinds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| k.as_str().map(String::from))
            .collect();
        let limit = p["limit"].as_u64().unwrap_or(8).clamp(1, 100) as usize;
        let api = app.api.clone();
        let found = blocking(&ctx, move || {
            let st = api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            let cfg = api.cfg().map_err(|e| StepError::transient(e.message))?;
            Embedder::new(&cfg, &fusion_reads::api::home(&api))
                .and_then(|emb| search(&st, &emb, &query, &kinds, &narrow, limit))
                .map_err(|e| {
                    if e.is(&["ValueError", "LookupError"]) {
                        StepError::permanent(e.message)
                    } else {
                        StepError::transient(e.message)
                    }
                })
        })
        .await?;
        let groups = found["groups"].clone();
        let count: usize = groups
            .as_array()
            .into_iter()
            .flatten()
            .map(|g| g["hits"].as_array().map_or(0, Vec::len))
            .sum();
        Ok(StepOutputs::default()
            .value("groups", groups)
            .value("count", json!(count)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframes_are_read_a_few_at_a_time_and_never_across_a_long_gap() {
        assert_eq!(spans(&[], 8), Vec::<std::ops::Range<usize>>::new());
        assert_eq!(spans(&[0.0, 5.0, 10.0], 2), vec![0..2, 2..3]);
        assert_eq!(
            spans(&[0.0, 50.0, 100.0, 101.0, 500.0], 8),
            vec![0..2, 2..4, 4..5]
        );
    }

    #[test]
    fn days_and_seconds_both_read() {
        assert_eq!(moment("", false), Ok(None));
        assert_eq!(moment("12.5", false), Ok(Some(12.5)));
        let (a, b) = (moment("2026-12-26", false), moment("2026-12-26", true));
        let (Ok(Some(a)), Ok(Some(b))) = (a, b) else {
            panic!("a day reads");
        };
        assert!((b - a - 86_400.0).abs() < 3_601.0);
        assert!(moment("yesterday", false).is_err());
    }
}
