//! A video's shots as atomic nodes (ADR-089): the shot-based and video-embedding workflows, and the steps of a
//! video training set (scene split, frames, scores, filters, captions, packaging). Every node here takes and gives
//! `scenes`, `[{start, end, keys, shot, ...}]`, adding its own field to each shot, so they chain in any order:
//!
//! - `video.segments` (derive): the video in even stretches (every 10 s), shaped like Shot cuts' shots.
//! - `shots.frames` (derive): the frames that stand for each shot (its middle; or first, middle and last; or all),
//!   picked from a frame list (Frames), so no video is read twice.
//! - `shots.clips` (derive): each shot cut into a file of its own (`clip` derivatives keyed `shot=001`).
//! - `shots.embed` (extract): each shot's vector, the mean of its frames' CLIP vectors, kept in the scene index so
//!   words and pictures find the shot (Scene search, `/api/scenes/search`, MCP `search_scenes`).
//! - `shots.describe` (extract): what happens in each shot in words: Florence-2 or BLIP on its middle frame (built
//!   in), or its frames sent together to a vision model (Settings › AI, local by default; its spend is counted).
//! - `shots.classify` (extract): labels from lists (shot size, light, colour, place, or the person's own), CLIP
//!   zero-shot on the shot's vector.
//! - `shots.motion` (derive): how much each shot moves (frame differences, 0..1).
//! - `image.aesthetic` (extract): how good a picture or frame looks, 1..10 (LAION's aesthetic predictor, a linear
//!   head on CLIP, MIT); per shot when shots come in.
//! - `image.watermark` (extract): how likely a picture or frame carries a watermark or a logo over it (CLIP
//!   zero-shot); per shot when shots come in.
//! - `frames.like` (derive): the frames or shots that look like a picture (or words), above a threshold.
//! - `shots.filter` (derive): the shots that pass limits on any field (duration, aesthetic, motion, watermark...).
//! - `export.video_dataset` (dataset): the shots' clips and captions as a video training set (finetrainers' and
//!   Hugging Face's video-folder layouts).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Readiness, Step, StepCtx, StepEnv,
    StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_images::{ErrorKind, clip, decode, faces};
use fusion_reads::db;
use fusion_resources::DerivedStore;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::app_of;
use crate::clips::{
    bad_param, clip_args, ffmpeg_exe, ffmpeg_ready, num, run_ffmpeg, the_video, videos,
};
use crate::meta::blocking;
use crate::video::ffmpeg_setting;
use crate::vision::Picture;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Segments::new()),
        Arc::new(ShotFrames::new()),
        Arc::new(ShotClips::new()),
        Arc::new(ShotEmbed::new()),
        Arc::new(ShotDescribe::new()),
        Arc::new(ShotClassify::new()),
        Arc::new(ShotMotion::new()),
        Arc::new(Score::aesthetic()),
        Arc::new(Score::watermark()),
        Arc::new(FramesLike::new()),
        Arc::new(ShotFilter::new()),
        Arc::new(ExportVideoDataset::new()),
    ]
}

const GROUP: &str = "take-in/video";

/// A shot's derivative key: `shot=001`.
pub fn shot_key(n: i64) -> String {
    format!("shot={n:03}")
}

fn scenes_in() -> Port {
    Port::new("scenes", PortType::Scenes)
        .doc("the shots: [{start, end, keys, ...}] (Shot cuts, Even stretches)")
}

fn scenes_out(what: &str) -> Port {
    Port::new("scenes", PortType::Scenes).doc(&format!("the same shots, each with {what}"))
}

fn frames_port(doc: &str) -> Port {
    Port::new("frames", PortType::FrameSet).optional().doc(doc)
}

fn model_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        ErrorKind::Io => StepError::transient(e.message),
        ErrorKind::Unreadable => StepError::permanent(e.message).with_kind("unreadable"),
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

// ------------------------------------------------------------------------------------------------ shots as values

/// The shots that came in, each an object with `shot` (1, 2... when it had none), `start`, `end` and `keys`.
pub fn shots_of(v: Option<&Value>) -> Vec<Map<String, Value>> {
    let list = match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => o
            .get("scenes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for (i, s) in list.into_iter().enumerate() {
        let mut m = match s {
            Value::Object(m) => m,
            Value::Array(a) if !a.is_empty() => {
                let mut m = Map::new();
                m.insert("start".into(), a[0].clone());
                m.insert("end".into(), a.get(1).cloned().unwrap_or(Value::Null));
                m
            }
            _ => continue,
        };
        if m.get("start").and_then(Value::as_f64).is_none() {
            continue;
        }
        if m.get("shot").and_then(Value::as_i64).is_none() {
            m.insert("shot".into(), json!(i + 1));
        }
        if !m.get("keys").is_some_and(Value::is_array) {
            m.insert("keys".into(), json!([]));
        }
        out.push(m);
    }
    out
}

fn start_of(s: &Map<String, Value>) -> f64 {
    s.get("start").and_then(Value::as_f64).unwrap_or(0.0)
}

fn end_of(s: &Map<String, Value>) -> Option<f64> {
    s.get("end").and_then(Value::as_f64)
}

fn number_of(s: &Map<String, Value>) -> i64 {
    s.get("shot").and_then(Value::as_i64).unwrap_or(0)
}

fn keys_of(s: &Map<String, Value>) -> Vec<String> {
    s.get("keys")
        .and_then(Value::as_array)
        .map(|k| {
            k.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// A frame list as (key, t), in time order.
pub fn frame_list(v: Option<&Value>) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = v
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| Some((f.get("key")?.as_str()?.to_string(), f.get("t")?.as_f64()?)))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

fn shots_value(shots: Vec<Map<String, Value>>) -> Value {
    Value::Array(shots.into_iter().map(Value::Object).collect())
}

/// Each shot's frames: its `keys` when it has them, else the frames in its time (`frames`).
fn frames_by_shot(shots: &[Map<String, Value>], frames: &[(String, f64)]) -> Vec<Vec<String>> {
    shots
        .iter()
        .map(|s| {
            let k = keys_of(s);
            if !k.is_empty() {
                return k;
            }
            let (a, b) = (start_of(s), end_of(s).unwrap_or(f64::INFINITY));
            frames
                .iter()
                .filter(|(_, t)| *t >= a && *t < b)
                .map(|(k, _)| k.clone())
                .collect()
        })
        .collect()
}

/// The frames' files, by key (the newest keyframe derivative of each).
fn pictures_of(
    ctx: &StepCtx<'_>,
    keys: &[String],
    frames: &[(String, f64)],
) -> Result<HashMap<String, Picture>, StepError> {
    let times: HashMap<&str, f64> = frames.iter().map(|(k, t)| (k.as_str(), *t)).collect();
    let listed: Vec<Value> = keys
        .iter()
        .map(|k| json!({"key": k, "t": times.get(k.as_str())}))
        .collect();
    Ok(crate::vision::keyframes(ctx, &listed)?
        .into_iter()
        .map(|p| (p.key.clone(), p))
        .collect())
}

/// Every key named once, in order.
fn unique(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .filter(|k| seen.insert(k.clone()))
        .collect()
}

// ------------------------------------------------------------------------------------------------ CLIP vectors

/// The frames' CLIP vectors: those `image.embed` kept already, the rest read now (and kept, so picture search finds
/// them too).
pub(crate) async fn vectors(
    ctx: &StepCtx<'_>,
    pictures: Vec<Picture>,
) -> Result<HashMap<String, Vec<f32>>, StepError> {
    let app =
        app_of(ctx.env).ok_or_else(|| StepError::permanent("this node runs only in the app"))?;
    let st = app
        .api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))?;
    crate::pictures::ensure(&st).map_err(|e| StepError::transient(e.to_string()))?;
    let mut have = HashMap::new();
    let mut todo = Vec::new();
    for p in pictures {
        let row = db::one(
            &st,
            "SELECT emb FROM picture_vectors WHERE resource_id = ? AND key = ? AND model = ?",
            &[
                Py::Int(ctx.resource.id.into()),
                Py::Str(p.key.clone()),
                Py::Str(clip::MODEL_NAME.into()),
            ],
        )
        .map_err(|e| StepError::transient(e.to_string()))?;
        match row.map(|r| crate::scenes::floats(db::at(&r, "emb"))) {
            Some(v) if !v.is_empty() => {
                have.insert(p.key, v);
            }
            _ => todo.push(p),
        }
    }
    if todo.is_empty() {
        return Ok(have);
    }
    let cancel = ctx.cancel.clone();
    let read = blocking(ctx, move || {
        let mut out = Vec::new();
        for p in todo {
            if cancel.is_cancelled() {
                return Err(StepError::cancelled());
            }
            match decode::first(&p.file, None) {
                Ok(img) => out.push((p.key, clip::embed_image(&img).map_err(model_error)?)),
                Err(e) => log::warn!("{}: {}", p.file.display(), e.message),
            }
        }
        Ok(out)
    })
    .await?;
    for (k, v) in read {
        crate::pictures::keep(&st, ctx.resource.id, &k, &v)
            .map_err(|e| StepError::transient(e.to_string()))?;
        have.insert(k, v);
    }
    Ok(have)
}

/// The mean of vectors, unit length (None: none).
pub fn mean_unit(vs: &[&Vec<f32>]) -> Option<Vec<f32>> {
    let first = vs.first()?;
    let mut m = vec![0.0f32; first.len()];
    for v in vs {
        for (a, x) in m.iter_mut().zip(v.iter()) {
            *a += x;
        }
    }
    let n = m.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n <= f32::EPSILON {
        return None;
    }
    Some(m.into_iter().map(|x| x / n).collect())
}

/// CLIP's zero-shot probabilities: a softmax over the prompts' similarities at CLIP's logit scale (100).
pub fn zero_shot(v: &[f32], prompts: &[Vec<f32>]) -> Vec<f32> {
    let logits: Vec<f32> = prompts
        .iter()
        .map(|p| 100.0 * faces::cosine(v, p))
        .collect();
    let top = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = logits.iter().map(|l| (l - top).exp()).collect();
    let sum: f32 = e.iter().sum();
    e.into_iter().map(|x| x / sum.max(f32::EPSILON)).collect()
}

/// Text prompts' vectors, worked out once for each list.
pub(crate) fn text_vectors(prompts: &[String]) -> Result<Vec<Vec<f32>>, StepError> {
    static CACHE: Mutex<BTreeMap<String, Vec<f32>>> = Mutex::new(BTreeMap::new());
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let missing: Vec<String> = prompts
        .iter()
        .filter(|p| !cache.contains_key(*p))
        .cloned()
        .collect();
    if !missing.is_empty() {
        let vs = clip::embed_texts(&missing).map_err(model_error)?;
        for (p, v) in missing.into_iter().zip(vs) {
            cache.insert(p, v);
        }
    }
    Ok(prompts
        .iter()
        .filter_map(|p| cache.get(p).cloned())
        .collect())
}

// ------------------------------------------------------------------------------------------------ video.segments

/// Even stretches of `every` seconds over `duration`; a last stretch shorter than `min_s` joins the one before.
pub fn segments_of(duration: f64, every: f64, min_s: f64) -> Vec<(f64, f64)> {
    if duration.is_nan() || every.is_nan() || duration <= 0.0 || every <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut a = 0.0;
    while a < duration - 1e-6 {
        let b = (a + every).min(duration);
        out.push((a, b));
        a = b;
    }
    if out.len() > 1
        && let Some(&(la, lb)) = out.last()
        && lb - la < min_s
    {
        out.pop();
        if let Some(prev) = out.last_mut() {
            prev.1 = lb;
        }
    }
    out
}

/// `video.segments`: the video in even stretches.
pub struct Segments {
    spec: StepSpec,
}

impl Segments {
    pub fn new() -> Segments {
        Segments {
            spec: StepSpec::new("video.segments", 1, Class::Cpu)
                .title("Even stretches")
                .doc(
                    "Cuts the video into stretches of the same length (10 s by default) instead of at its shot \
                     cuts, for videos with long shots or none (a screen recording, a talk). They come out shaped \
                     like Shot cuts' shots, so every shot node takes them.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("scenes", PortType::Scenes).doc("the stretches: [{start, end, keys: [], shot}]"))
                .output(Port::new("spans", PortType::Spans).doc("the stretches as spans"))
                .output(Port::new("facts", PortType::Facts).doc("segments: how many"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "every_s": {"type": "number", "minimum": 0.5, "default": 10, "title": "Each (s)"},
                        "min_s": {"type": "number", "minimum": 0, "default": 2, "title": "Shortest last stretch (s)",
                                  "description": "A last stretch shorter than this joins the one before."}
                    }
                })),
        }
    }
}

impl Default for Segments {
    fn default() -> Segments {
        Segments::new()
    }
}

#[async_trait::async_trait]
impl Step for Segments {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let every = num(ctx.params, "every_s", 10.0);
        if every < 0.5 {
            return Err(bad_param("every_s: at least half a second"));
        }
        let min_s = num(ctx.params, "min_s", 2.0).max(0.0);
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let duration = blocking(&ctx, move || {
            let p = path.to_string_lossy().into_owned();
            let args: Vec<String> = [
                "-nostdin",
                "-hide_banner",
                "-i",
                &p,
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-f",
                "null",
                "-",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            let (_, said) = run_ffmpeg(&ffmpeg_exe(&setting)?, &args, &cancel)?;
            crate::clips::duration_said(&said).ok_or_else(|| {
                StepError::permanent("ffmpeg didn't say how long the video is")
                    .with_kind("unreadable")
            })
        })
        .await?;
        let segs = segments_of(duration, every, min_s);
        let scenes: Vec<Value> = segs
            .iter()
            .enumerate()
            .map(|(i, (a, b))| json!({"start": round3(*a), "end": round3(*b), "keys": [], "shot": i + 1}))
            .collect();
        let spans: Vec<Value> = segs
            .iter()
            .map(|(a, b)| json!([round3(*a), round3(*b)]))
            .collect();
        let facts = json!({"segments": segs.len()});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        (ctx.progress)(1.0);
        Ok(out
            .value("scenes", Value::Array(scenes))
            .value("spans", json!({"spans": spans}))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ shots.frames

/// Which frames stand for a shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Middle,
    FirstMiddleLast,
    All,
}

impl Pick {
    pub fn named(s: &str) -> Pick {
        match s {
            "first-middle-last" => Pick::FirstMiddleLast,
            "all" => Pick::All,
            _ => Pick::Middle,
        }
    }
}

/// The frames of each shot (`frames` in time order): those inside it as `pick` says; a shot with none inside gets
/// the frame nearest its middle.
pub fn pick_frames(
    shots: &[Map<String, Value>],
    frames: &[(String, f64)],
    pick: Pick,
) -> Vec<Vec<(String, f64)>> {
    shots
        .iter()
        .map(|s| {
            let a = start_of(s);
            let b = end_of(s);
            let inside: Vec<(String, f64)> = frames
                .iter()
                .filter(|(_, t)| *t >= a && b.is_none_or(|b| *t < b))
                .cloned()
                .collect();
            let mid = match b {
                Some(b) => (a + b) / 2.0,
                None => inside.last().map_or(a, |l| (a + l.1) / 2.0),
            };
            let nearest = |list: &[(String, f64)]| {
                list.iter()
                    .min_by(|x, y| (x.1 - mid).abs().total_cmp(&(y.1 - mid).abs()))
                    .cloned()
            };
            if inside.is_empty() {
                return nearest(frames).into_iter().collect();
            }
            match pick {
                Pick::All => inside,
                Pick::Middle => nearest(&inside).into_iter().collect(),
                Pick::FirstMiddleLast => {
                    let mut v = vec![inside[0].clone()];
                    if let Some(m) = nearest(&inside) {
                        v.push(m);
                    }
                    if let Some(l) = inside.last() {
                        v.push(l.clone());
                    }
                    let mut seen = std::collections::HashSet::new();
                    v.retain(|(k, _)| seen.insert(k.clone()));
                    v
                }
            }
        })
        .collect()
}

/// `shots.frames`: the frames that stand for each shot.
pub struct ShotFrames {
    spec: StepSpec,
}

impl ShotFrames {
    pub fn new() -> ShotFrames {
        ShotFrames {
            spec: StepSpec::new("shots.frames", 1, Class::Cpu)
                .title("Frames of each shot")
                .doc(
                    "Picks the frames that stand for each shot from a frame list (Frames or Keyframes): its middle \
                     frame, its first, middle and last, or all of them. Nothing is read again: the frames are the \
                     ones already taken. A shot shorter than the frames' spacing gets the frame nearest its middle.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(scenes_in())
                .input(Port::new("frames", PortType::FrameSet).doc("the video's frames: [{t, key}]"))
                .output(scenes_out("its frames' keys (keys)"))
                .output(Port::new("frames", PortType::FrameSet).doc("the frames picked: [{t, key, shot}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "pick": {"type": "string", "enum": ["middle", "first-middle-last", "all"],
                                 "default": "middle", "title": "Which frames"}
                    }
                })),
        }
    }
}

impl Default for ShotFrames {
    fn default() -> ShotFrames {
        ShotFrames::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotFrames {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let pick = Pick::named(
            ctx.params
                .get("pick")
                .and_then(Value::as_str)
                .unwrap_or("middle"),
        );
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let picked = pick_frames(&shots, &frames, pick);
        let mut listed = Vec::new();
        for (s, p) in shots.iter_mut().zip(picked) {
            let n = number_of(s);
            s.insert(
                "keys".into(),
                json!(p.iter().map(|(k, _)| k).collect::<Vec<_>>()),
            );
            for (k, t) in p {
                listed.push(json!({"t": t, "key": k, "shot": n}));
            }
        }
        Ok(StepOutputs::default()
            .value("scenes", shots_value(shots))
            .value("frames", Value::Array(listed)))
    }
}

// ------------------------------------------------------------------------------------------------ shots.clips

/// `shots.clips`: each shot as a file of its own.
pub struct ShotClips {
    spec: StepSpec,
}

impl ShotClips {
    pub fn new() -> ShotClips {
        ShotClips {
            spec: StepSpec::new("shots.clips", 1, Class::Cpu)
                .title("Clip each shot")
                .doc(
                    "Cuts every shot into a file of its own, kept with the video (a clip a shot, keyed shot=001), so \
                     Scene search can play it and a video training set can copy it. Copying is instant but starts \
                     at the keyframe before; re-encoding is exact.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .input(scenes_in())
                .output(scenes_out("its clip (clip: the derivative's key)"))
                .output(Port::new("facts", PortType::Facts).doc("clips: how many"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "exact": {"type": "boolean", "default": false, "title": "Exact (re-encode)"},
                        "max_shots": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 500, "title": "At most"}
                    }
                })),
        }
    }
}

impl Default for ShotClips {
    fn default() -> ShotClips {
        ShotClips::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotClips {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let exact = ctx
            .params
            .get("exact")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let max = ctx
            .params
            .get("max_shots")
            .and_then(Value::as_u64)
            .unwrap_or(500) as usize;
        let mut shots = shots_of(inputs.get("scenes"));
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.join("clips");
        let cancel = ctx.cancel.clone();
        let todo: Vec<(i64, f64, Option<f64>)> = shots
            .iter()
            .take(max)
            .map(|s| (number_of(s), start_of(s), end_of(s)))
            .collect();
        let total = todo.len().max(1);
        let made = blocking(&ctx, move || {
            std::fs::create_dir_all(&dir)
                .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let exe = ffmpeg_exe(&setting)?;
            let mut out = Vec::new();
            for (n, a, b) in todo {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                if b.is_some_and(|b| b <= a) {
                    continue;
                }
                let file = dir.join(format!("shot-{n:03}.mp4"));
                run_ffmpeg(&exe, &clip_args(&exe, &path, a, b, exact, &file), &cancel)?;
                out.push((n, a, b, file));
            }
            Ok(out)
        })
        .await?;
        (ctx.progress)(made.len() as f64 / total as f64);
        let mut out = StepOutputs::default();
        let mut done = std::collections::HashSet::new();
        for (n, a, b, file) in made {
            let key = shot_key(n);
            out.derivatives.push(NewDerivative {
                kind: "clip".into(),
                key: key.clone(),
                t0: Some(a),
                t1: b,
                mime: Some("video/mp4".into()),
                file: Some(file),
                data: Some(json!({"start": a, "end": b, "exact": exact, "shot": n})),
                ..NewDerivative::default()
            });
            done.insert(n);
        }
        for s in &mut shots {
            if done.contains(&number_of(s)) {
                let k = shot_key(number_of(s));
                s.insert("clip".into(), json!(k));
            }
        }
        let facts = json!({"clips": done.len()});
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("scenes", shots_value(shots))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ shots.embed

/// `shots.embed`: each shot's vector, kept in the scene index.
pub struct ShotEmbed {
    spec: StepSpec,
}

impl ShotEmbed {
    pub fn new() -> ShotEmbed {
        ShotEmbed {
            spec: StepSpec::new("shots.embed", 1, Class::Cpu)
                .title("Shot vectors (scene search)")
                .doc(
                    "Gives each shot one vector: the mean of its frames' CLIP vectors (on this computer; the model, \
                     154 MB, downloads once), and keeps them in the scene index, so words (\"a goal celebration\") \
                     and pictures find the shot on the Scene search page, in Search's API and in MCP's \
                     search_scenes. A video's shots replace those it had. Frames What it shows already read aren't \
                     read again.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(scenes_in())
                .input(frames_port("the video's frames, for shots without keys: [{t, key}]"))
                .output(scenes_out("nothing new (passed on)"))
                .output(Port::new("embedding", PortType::Embedding).doc("the whole video's vector (the shots' mean)"))
                .output(Port::new("facts", PortType::Facts).doc("shots_indexed: how many"))
                .accepts(videos()),
        }
    }
}

impl Default for ShotEmbed {
    fn default() -> ShotEmbed {
        ShotEmbed::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotEmbed {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("shots.embed runs only in the app"))?;
        let shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let by_shot = frames_by_shot(&shots, &frames);
        let keys = unique(by_shot.iter().flatten().cloned());
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        let vs = vectors(&ctx, pictures.into_values().collect()).await?;
        let mut kept = Vec::new();
        for (s, ks) in shots.iter().zip(&by_shot) {
            let mine: Vec<&Vec<f32>> = ks.iter().filter_map(|k| vs.get(k)).collect();
            let Some(emb) = mean_unit(&mine) else {
                continue;
            };
            let middle = ks.get(ks.len() / 2).cloned().unwrap_or_default();
            kept.push(crate::scenes::ShotVector {
                shot: number_of(s),
                t0: start_of(s),
                t1: end_of(s),
                key: middle,
                emb,
            });
        }
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        crate::scenes::keep_shots(&st, ctx.resource.id, &kept)
            .map_err(|e| StepError::transient(format!("the scene index: {e}")))?;
        let all: Vec<&Vec<f32>> = kept.iter().map(|k| &k.emb).collect();
        let video = mean_unit(&all).unwrap_or_default();
        let facts = json!({"shots_indexed": kept.len()});
        (ctx.progress)(1.0);
        Ok(StepOutputs::default()
            .value("scenes", shots_value(shots))
            .value("embedding", json!(video))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ shots.describe

const SHOT_PROMPT: &str = "These are frames from one shot of a video, in order. Say in one or two plain sentences what \
happens in the shot: who or what is in it, what they do, and where. Don't guess anyone's name, age, mood or other \
traits. Reply with the sentences only.";

/// `shots.describe`: each shot in words.
pub struct ShotDescribe {
    spec: StepSpec,
}

impl ShotDescribe {
    pub fn new() -> ShotDescribe {
        let mut props = crate::llm::model_params();
        props.insert(
            "model".into(),
            json!({"type": "string", "enum": ["florence-2", "blip", "vision-model"], "default": "florence-2",
                   "title": "Describer",
                   "description": "Florence-2 or BLIP: built in, on the shot's middle frame. Vision model: the shot's frames together, to Settings › AI (or the endpoint below)."}),
        );
        props.insert(
            "detail".into(),
            json!({"type": "string", "enum": ["short", "detailed", "paragraph"], "default": "detailed",
                   "title": "How much to say", "description": "Florence-2 only"}),
        );
        props.insert(
            "max_frames".into(),
            json!({"type": "integer", "minimum": 1, "maximum": 8, "default": 3, "title": "Frames a shot",
                   "description": "Vision model only: the frames sent for each shot."}),
        );
        props.insert(
            "prompt".into(),
            json!({"type": "string", "default": SHOT_PROMPT, "title": "What to ask", "description": "Vision model only"}),
        );
        ShotDescribe {
            spec: StepSpec::new("shots.describe", 1, Class::Cpu)
                .title("Describe each shot")
                .doc(
                    "Writes what happens in each shot, kept as results and as words at the shot's time (so Search \
                     finds the moment and Scene search shows it). Built in, on this computer: Florence-2 or BLIP on \
                     the shot's middle frame. Or a vision model (Settings › AI, local by default; any endpoint you \
                     add) shown the shot's frames together, which reads what moves; its calls count against your AI \
                     budgets. It never says who someone is or guesses their traits.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(scenes_in())
                .input(frames_port("the video's frames, for shots without keys: [{t, key}]"))
                .output(scenes_out("its caption"))
                .output(Port::new("captions", PortType::TextBlocks).doc("[{shot, start, end, text}]"))
                .accepts(videos())
                .params(json!({"type": "object", "properties": props})),
        }
    }
}

impl Default for ShotDescribe {
    fn default() -> ShotDescribe {
        ShotDescribe::new()
    }
}

/// The messages that ask a vision model about one shot.
pub fn shot_messages(prompt: &str, urls: &[String]) -> Vec<Py> {
    use fusion_reads::py::{dict, s};
    let mut parts = vec![dict([("type", s("text")), ("text", s(prompt))])];
    for u in urls {
        parts.push(dict([
            ("type", s("image_url")),
            ("image_url", dict([("url", s(u.as_str()))])),
        ]));
    }
    vec![dict([("role", s("user")), ("content", Py::List(parts))])]
}

#[async_trait::async_trait]
impl Step for ShotDescribe {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let which = ctx
            .params
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("florence-2")
            .to_string();
        let detail = fusion_images::florence::Detail::named(
            ctx.params
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("detailed"),
        );
        let max_frames = ctx
            .params
            .get("max_frames")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .clamp(1, 8) as usize;
        let prompt = ctx
            .params
            .get("prompt")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
            .unwrap_or(SHOT_PROMPT)
            .to_string();
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let by_shot = frames_by_shot(&shots, &frames);
        let keys = unique(by_shot.iter().flatten().cloned());
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        // each shot's files: the middle one for a built-in model, up to max_frames spread over it for a vision model
        let files: Vec<Vec<PathBuf>> = by_shot
            .iter()
            .map(|ks| {
                let have: Vec<&Picture> = ks.iter().filter_map(|k| pictures.get(k)).collect();
                if have.is_empty() {
                    return Vec::new();
                }
                if which != "vision-model" {
                    return vec![have[have.len() / 2].file.clone()];
                }
                let n = have.len().min(max_frames);
                (0..n)
                    .map(|i| have[i * have.len() / n].file.clone())
                    .collect()
            })
            .collect();
        let (said, model_name, about) = if which == "vision-model" {
            let app = app_of(ctx.env)
                .ok_or_else(|| StepError::permanent("shots.describe runs only in the app"))?;
            let mut model = crate::llm::Model::for_node(app, ctx.params)?;
            let mut said = Vec::new();
            let total = files.len().max(1);
            for (i, f) in files.iter().enumerate() {
                if ctx.cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                if f.is_empty() {
                    said.push(None);
                    continue;
                }
                let urls: Vec<String> = f
                    .iter()
                    .map(|p| crate::actions::data_url(p))
                    .collect::<Result<_, _>>()?;
                let msgs = shot_messages(&prompt, &urls);
                let what = format!("{} (shots.describe {}/{total})", ctx.node, i + 1);
                let (got, m) =
                    crate::llm::with_model(&ctx, model, move |m| m.chat(&msgs, &what)).await?;
                model = m;
                said.push(Some(got.trim().to_string()).filter(|t| !t.is_empty()));
                (ctx.progress)((i + 1) as f64 / total as f64);
            }
            let about = model.about();
            let name = about["model"]
                .as_str()
                .unwrap_or("vision-model")
                .to_string();
            (said, name, about)
        } else {
            let florence = which == "florence-2";
            let cancel = ctx.cancel.clone();
            let said = blocking(&ctx, move || {
                let mut out = Vec::new();
                for f in files {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    let Some(file) = f.first() else {
                        out.push(None);
                        continue;
                    };
                    let img = match decode::first(file, None) {
                        Ok(i) => i,
                        Err(e) => {
                            log::warn!("shots.describe: {}: {}", file.display(), e.message);
                            out.push(None);
                            continue;
                        }
                    };
                    let t = if florence {
                        fusion_images::florence::caption(&img, detail)
                    } else {
                        fusion_images::describe::describe(&img)
                    }
                    .map_err(model_error)?;
                    out.push(Some(t.trim().to_string()).filter(|t| !t.is_empty()));
                }
                Ok(out)
            })
            .await?;
            let name = if florence {
                fusion_images::florence::MODEL_NAME
            } else {
                fusion_images::describe::MODEL_NAME
            };
            (said, name.to_string(), json!({"model": name}))
        };
        let mut out = StepOutputs::default();
        let mut blocks = Vec::new();
        for (s, text) in shots.iter_mut().zip(said) {
            let Some(text) = text else { continue };
            let n = number_of(s);
            let key = shot_key(n);
            out.derivatives.push(NewDerivative {
                kind: "shot-caption".into(),
                key: key.clone(),
                t0: Some(start_of(s)),
                t1: end_of(s),
                data: Some(
                    json!({"caption": text, "model": model_name, "made_by": about, "shot": n}),
                ),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "caption".into(),
                text: text.clone(),
                t0: Some(start_of(s)),
                derivative: Some(format!("shot-caption:{key}")),
                ..NewText::default()
            });
            blocks.push(json!({"shot": n, "start": start_of(s), "end": end_of(s), "text": text}));
            s.insert("caption".into(), json!(text));
        }
        (ctx.progress)(1.0);
        Ok(out
            .value("scenes", shots_value(shots))
            .value("captions", Value::Array(blocks)))
    }
}

// ------------------------------------------------------------------------------------------------ shots.classify

/// The lists `shots.classify` uses when given none: how a shot is filmed (after Hugging Face's shot categories),
/// never anything about a person in it.
pub fn default_groups() -> Value {
    json!({
        "shot size": ["extreme close-up", "close-up", "medium shot", "wide shot", "aerial shot"],
        "light": ["daylight", "night", "low light", "studio lighting", "sunset light"],
        "colour": ["warm colours", "cool colours", "black and white", "vivid colours", "muted colours"],
        "place": ["indoors", "outdoors in a city", "outdoors in nature", "on a screen or computer"]
    })
}

/// `shots.classify`: labels from lists, zero-shot.
pub struct ShotClassify {
    spec: StepSpec,
}

impl ShotClassify {
    pub fn new() -> ShotClassify {
        ShotClassify {
            spec: StepSpec::new("shots.classify", 1, Class::Cpu)
                .title("Label each shot")
                .doc(
                    "Gives each shot a label from each list, the one CLIP finds closest to its frames (zero-shot: no \
                     training): by default how it's filmed (shot size, light, colour, indoors or out). Write your own \
                     lists (\"sport\": [\"football\", \"tennis\"]). Kept as results and as words at the shot's time. \
                     Labels describe the picture, never a person's traits.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(scenes_in())
                .input(frames_port("the video's frames, for shots without keys: [{t, key}]"))
                .output(scenes_out("its labels: [{group, label, p}]"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "groups": {"type": "object", "default": default_groups(), "title": "Lists",
                                   "description": "A name for each list, and its labels."},
                        "min_p": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.3, "title": "At least this sure"}
                    }
                })),
        }
    }
}

impl Default for ShotClassify {
    fn default() -> ShotClassify {
        ShotClassify::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotClassify {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let groups: Vec<(String, Vec<String>)> = ctx
            .params
            .get("groups")
            .and_then(Value::as_object)
            .filter(|g| !g.is_empty())
            .cloned()
            .unwrap_or_else(|| default_groups().as_object().cloned().unwrap_or_default())
            .into_iter()
            .filter_map(|(g, l)| {
                let labels: Vec<String> = l
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect();
                (labels.len() >= 2).then_some((g, labels))
            })
            .collect();
        if groups.is_empty() {
            return Err(bad_param("groups: each list needs two labels or more"));
        }
        let min_p = num(ctx.params, "min_p", 0.3) as f32;
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let by_shot = frames_by_shot(&shots, &frames);
        let keys = unique(by_shot.iter().flatten().cloned());
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        let vs = vectors(&ctx, pictures.into_values().collect()).await?;
        let g2 = groups.clone();
        let prompts = blocking(&ctx, move || {
            g2.iter()
                .map(|(_, l)| {
                    text_vectors(
                        &l.iter()
                            .map(|x| format!("a video frame: {x}"))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .await?;
        let mut out = StepOutputs::default();
        for (s, ks) in shots.iter_mut().zip(&by_shot) {
            let mine: Vec<&Vec<f32>> = ks.iter().filter_map(|k| vs.get(k)).collect();
            let Some(v) = mean_unit(&mine) else { continue };
            let mut labels = Vec::new();
            for ((g, l), pv) in groups.iter().zip(&prompts) {
                let p = zero_shot(&v, pv);
                if let Some((i, best)) = p.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))
                    && *best >= min_p
                {
                    labels.push(json!({"group": g, "label": l[i], "p": round3(f64::from(*best))}));
                }
            }
            if labels.is_empty() {
                continue;
            }
            let key = shot_key(number_of(s));
            out.derivatives.push(NewDerivative {
                kind: "shot-labels".into(),
                key: key.clone(),
                t0: Some(start_of(s)),
                t1: end_of(s),
                data: Some(json!({"labels": labels, "model": clip::MODEL_NAME})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "tag".into(),
                text: labels
                    .iter()
                    .filter_map(|l| l["label"].as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                t0: Some(start_of(s)),
                derivative: Some(format!("shot-labels:{key}")),
                ..NewText::default()
            });
            s.insert("labels".into(), Value::Array(labels));
        }
        (ctx.progress)(1.0);
        Ok(out.value("scenes", shots_value(shots)))
    }
}

// ------------------------------------------------------------------------------------------------ shots.motion

/// How different two grey pictures of the same size are: the mean absolute difference, 0..1.
pub fn grey_change(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / (a.len() as f64 * 255.0)
}

/// `shots.motion`: how much each shot moves.
pub struct ShotMotion {
    spec: StepSpec,
}

impl ShotMotion {
    pub fn new() -> ShotMotion {
        ShotMotion {
            spec: StepSpec::new("shots.motion", 1, Class::Cpu)
                .title("Motion in each shot")
                .doc(
                    "Scores how much each shot moves, 0 (still) to 1, from how much its frames differ one to the \
                     next (small grey copies; no model). Use it to drop still shots from a training set, or to find \
                     the busy ones. A shot with one frame scores nothing.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(scenes_in())
                .input(Port::new("frames", PortType::FrameSet).doc("the video's frames (Frames, every second or so)"))
                .output(scenes_out("its motion, 0..1"))
                .accepts(videos()),
        }
    }
}

impl Default for ShotMotion {
    fn default() -> ShotMotion {
        ShotMotion::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotMotion {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        // every frame inside each shot, not only those that stand for it
        let inside = pick_frames(&shots, &frames, Pick::All);
        let keys = unique(inside.iter().flatten().map(|(k, _)| k.clone()));
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        let files: Vec<Vec<PathBuf>> = inside
            .iter()
            .map(|f| {
                f.iter()
                    .filter_map(|(k, _)| pictures.get(k).map(|p| p.file.clone()))
                    .collect()
            })
            .collect();
        let cancel = ctx.cancel.clone();
        let scores = blocking(&ctx, move || {
            let mut out = Vec::new();
            for f in files {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let greys: Vec<Vec<u8>> = f
                    .iter()
                    .filter_map(|p| decode::first(p, None).ok())
                    .map(|i| {
                        i.resize_exact(64, 64, fusion_images::image::imageops::FilterType::Triangle)
                            .to_luma8()
                            .into_raw()
                    })
                    .collect();
                if greys.len() < 2 {
                    out.push(None);
                    continue;
                }
                let d: Vec<f64> = greys
                    .windows(2)
                    .map(|w| grey_change(&w[0], &w[1]))
                    .collect();
                out.push(Some(round3(d.iter().sum::<f64>() / d.len() as f64)));
            }
            Ok(out)
        })
        .await?;
        for (s, m) in shots.iter_mut().zip(scores) {
            s.insert("motion".into(), m.map_or(Value::Null, |m| json!(m)));
        }
        (ctx.progress)(1.0);
        Ok(StepOutputs::default().value("scenes", shots_value(shots)))
    }
}

// ------------------------------------------------------------------------------------------------ image.aesthetic / image.watermark

/// LAION's aesthetic predictor for CLIP ViT-B/32 (`sa_0_4_vit_b_32_linear`, MIT): the bias, then 512 weights, as
/// little-endian f32 (sha256 feaf3067…eafba85), applied to a unit-length CLIP vector. See assets/AESTHETIC-LICENSE.txt.
const AESTHETIC_HEAD: &[u8] = include_bytes!("../assets/aesthetic-vit-b32.bin");

/// A picture's aesthetic score from its CLIP vector (about 1..10; 5 is ordinary).
pub fn aesthetic(v: &[f32]) -> Option<f32> {
    let head: Vec<f32> = AESTHETIC_HEAD
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    let (bias, w) = head.split_first()?;
    if w.len() != v.len() {
        return None;
    }
    Some(bias + w.iter().zip(v).map(|(a, b)| a * b).sum::<f32>())
}

const WATERMARKED: [&str; 3] = [
    "a picture with a watermark over it",
    "a stock photo with a semi-transparent logo and text watermark",
    "a video frame with a channel logo or text overlay in the corner",
];
const CLEAN: [&str; 3] = [
    "a clean photo",
    "a picture with nothing written over it",
    "a plain video frame",
];

/// How likely a CLIP vector shows a watermark: the watermark prompts' share of a zero-shot softmax.
pub fn watermark_p(v: &[f32], prompts: &[Vec<f32>]) -> f32 {
    zero_shot(v, prompts).iter().take(WATERMARKED.len()).sum()
}

/// `image.aesthetic` and `image.watermark`: a score for a picture, each frame, and each shot.
pub struct Score {
    spec: StepSpec,
    aesthetic: bool,
}

impl Score {
    fn build(id: &str, title: &str, doc: &str, field: &str, aesthetic: bool) -> Score {
        Score {
            spec: StepSpec::new(id, 1, Class::Cpu)
                .title(title)
                .doc(doc)
                .group("look-at/pictures")
                .role(Role::Extract)
                .input(crate::image::image_in().optional())
                .input(frames_port("a video's frames: each scored"))
                .input(
                    Port::new("scenes", PortType::Scenes)
                        .optional()
                        .doc("shots: each scored as the mean of its frames"),
                )
                .output(Port::new("scores", PortType::Json).doc(&format!("[{{key, t, {field}}}]")))
                .output(
                    Port::new("scenes", PortType::Scenes)
                        .doc(&format!("the shots, each with its {field}")),
                )
                .output(
                    Port::new("facts", PortType::Facts)
                        .doc(&format!("{field}: the picture's, or the frames' mean")),
                )
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
            aesthetic,
        }
    }

    pub fn aesthetic() -> Score {
        Score::build(
            "image.aesthetic",
            "How good it looks",
            "Scores how good a picture looks, about 1 to 10 (5 is ordinary), with LAION's aesthetic predictor (a \
             small layer over CLIP, MIT; nothing else to download). Given a video's frames, scores each; given shots \
             too, each shot (its frames' mean), to keep only the good-looking ones in a training set.",
            "aesthetic",
            true,
        )
    }

    pub fn watermark() -> Score {
        Score::build(
            "image.watermark",
            "Watermark or logo",
            "How likely a picture carries a watermark, a logo or text laid over it, 0 to 1 (CLIP zero-shot: no \
             model of its own, so a guess to filter by, not a detector). Given a video's frames, scores each; given \
             shots too, each shot.",
            "watermark",
            false,
        )
    }

    fn field(&self) -> &'static str {
        if self.aesthetic {
            "aesthetic"
        } else {
            "watermark"
        }
    }
}

#[async_trait::async_trait]
impl Step for Score {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let field = self.field();
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let prompts = if self.aesthetic {
            Vec::new()
        } else {
            let all: Vec<String> = WATERMARKED
                .iter()
                .chain(CLEAN.iter())
                .map(|s| (*s).to_string())
                .collect();
            blocking(&ctx, move || text_vectors(&all)).await?
        };
        let score = |v: &[f32]| -> Option<f64> {
            if self.aesthetic {
                aesthetic(v).map(f64::from)
            } else {
                Some(f64::from(watermark_p(v, &prompts)))
            }
        };
        let mut out = StepOutputs::default();
        if frames.is_empty() && shots.iter().all(|s| keys_of(s).is_empty()) {
            if ctx.resource.kind == "video" {
                return Ok(out
                    .value("scores", json!([]))
                    .value("scenes", shots_value(shots))
                    .value("facts", json!({})));
            }
            // one picture
            let path = crate::image::picture(&ctx, &inputs)?;
            let img = crate::image::first_frame(&ctx, path).await?;
            let v = blocking(&ctx, move || clip::embed_image(&img).map_err(model_error)).await?;
            let s = score(&v).map(round3);
            let facts = json!({field: s});
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            });
            return Ok(out
                .value("scores", json!([{"key": "", field: s}]))
                .value("scenes", json!([]))
                .value("facts", facts));
        }
        let by_shot = frames_by_shot(&shots, &frames);
        let mut keys: Vec<String> = frames.iter().map(|(k, _)| k.clone()).collect();
        keys.extend(by_shot.iter().flatten().cloned());
        let keys = unique(keys);
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        let vs = vectors(&ctx, pictures.into_values().collect()).await?;
        let times: HashMap<&str, f64> = frames.iter().map(|(k, t)| (k.as_str(), *t)).collect();
        let mut by_key: HashMap<String, f64> = HashMap::new();
        let mut list = Vec::new();
        for k in &keys {
            if let Some(s) = vs.get(k).and_then(|v| score(v)) {
                by_key.insert(k.clone(), s);
                list.push(json!({"key": k, "t": times.get(k.as_str()), field: round3(s)}));
            }
        }
        for (s, ks) in shots.iter_mut().zip(&by_shot) {
            let got: Vec<f64> = ks.iter().filter_map(|k| by_key.get(k)).copied().collect();
            let v = (!got.is_empty()).then(|| round3(got.iter().sum::<f64>() / got.len() as f64));
            s.insert(field.into(), v.map_or(Value::Null, |v| json!(v)));
        }
        let mean = (!by_key.is_empty())
            .then(|| round3(by_key.values().sum::<f64>() / by_key.len() as f64));
        let facts = json!({field: mean});
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        (ctx.progress)(1.0);
        Ok(out
            .value("scores", Value::Array(list))
            .value("scenes", shots_value(shots))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ frames.like

/// `frames.like`: the frames or shots like a picture (or words).
pub struct FramesLike {
    spec: StepSpec,
}

impl FramesLike {
    pub fn new() -> FramesLike {
        FramesLike {
            spec: StepSpec::new("frames.like", 1, Class::Cpu)
                .title("Keep frames like this")
                .doc(
                    "Keeps the frames, or the shots, that look like a picture you name (a file's x-id, and a \
                     keyframe's key for a moment in a video) or like words (\"a birthday cake\"), CLIP similarity at \
                     least so close. For picking the shots of one subject out of many videos, as a training set \
                     needs.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(frames_port("the frames to look through: [{t, key}]"))
                .input(Port::new("scenes", PortType::Scenes).optional().doc("shots: each kept when its frames' mean is close"))
                .output(Port::new("frames", PortType::FrameSet).doc("the frames kept, each with its similarity"))
                .output(Port::new("scenes", PortType::Scenes).doc("the shots kept, each with its similarity (like)"))
                .output(Port::new("facts", PortType::Facts).doc("kept, dropped"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "picture": {"type": "string", "default": "", "title": "Like this picture", "description": "x12, or x12 t=000012.345 for a video's frame"},
                        "words": {"type": "string", "default": "", "title": "Or like these words"},
                        "min": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.25, "title": "At least this close"}
                    }
                })),
        }
    }
}

impl Default for FramesLike {
    fn default() -> FramesLike {
        FramesLike::new()
    }
}

#[async_trait::async_trait]
impl Step for FramesLike {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("frames.like runs only in the app"))?;
        let min = num(ctx.params, "min", 0.25) as f32;
        let picture = ctx
            .params
            .get("picture")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let words = ctx
            .params
            .get("words")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let reference: Vec<f32> = if !picture.is_empty() {
            let (r, key) = picture
                .split_once(char::is_whitespace)
                .unwrap_or((picture.as_str(), ""));
            let fusion_resources::Ref::Resource(rid) = fusion_resources::Ref::parse(r)
                .map_err(|e| bad_param(&format!("picture: {}", e.message)))?
            else {
                return Err(bad_param("picture: a file's x-id, like x12"));
            };
            let st = app
                .api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            crate::pictures::ensure(&st).map_err(|e| StepError::transient(e.to_string()))?;
            let key = key.trim().to_string();
            let row = db::one(
                &st,
                "SELECT emb FROM picture_vectors WHERE resource_id = ? AND model = ? AND (? = '' OR key = ?) ORDER BY key LIMIT 1",
                &[Py::Int(rid.into()), Py::Str(clip::MODEL_NAME.into()), Py::Str(key.clone()), Py::Str(key)],
            )
            .map_err(|e| StepError::transient(e.to_string()))?;
            row.map(|r| crate::scenes::floats(db::at(&r, "emb")))
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    StepError::permanent(format!(
                        "x{rid} has no picture vector yet: run What it shows over it first"
                    ))
                    .with_kind("params")
                })?
        } else if !words.is_empty() {
            blocking(&ctx, move || text_vectors(&[words]))
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| StepError::transient("the text model gave nothing back"))?
        } else {
            return Err(bad_param("name a picture (x12) or some words to look for"));
        };
        let mut shots = shots_of(inputs.get("scenes"));
        let frames = frame_list(inputs.get("frames"));
        let by_shot = frames_by_shot(&shots, &frames);
        let mut keys: Vec<String> = frames.iter().map(|(k, _)| k.clone()).collect();
        keys.extend(by_shot.iter().flatten().cloned());
        let keys = unique(keys);
        let pictures = pictures_of(&ctx, &keys, &frames)?;
        let vs = vectors(&ctx, pictures.into_values().collect()).await?;
        let kept_frames: Vec<Value> = frames
            .iter()
            .filter_map(|(k, t)| {
                let s = faces::cosine(&reference, vs.get(k)?);
                (s >= min).then(|| json!({"key": k, "t": t, "like": round3(f64::from(s))}))
            })
            .collect();
        let before = shots.len();
        let mut kept_shots = Vec::new();
        for (mut s, ks) in shots.drain(..).zip(&by_shot) {
            let mine: Vec<&Vec<f32>> = ks.iter().filter_map(|k| vs.get(k)).collect();
            let Some(v) = mean_unit(&mine) else { continue };
            let sim = faces::cosine(&reference, &v);
            if sim >= min {
                s.insert("like".into(), json!(round3(f64::from(sim))));
                kept_shots.push(s);
            }
        }
        let facts = json!({"kept": {"frames": kept_frames.len(), "shots": kept_shots.len()},
                           "dropped": {"frames": frames.len() - kept_frames.len(), "shots": before - kept_shots.len()}});
        Ok(StepOutputs::default()
            .value("frames", Value::Array(kept_frames))
            .value("scenes", shots_value(kept_shots))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ shots.filter

/// Whether a shot passes: its duration within `min_s..=max_s`, and each field in `at_least` / `at_most` within its
/// limit (a shot without the field passes, unless `strict`).
pub fn passes(
    s: &Map<String, Value>,
    min_s: f64,
    max_s: f64,
    at_least: &Map<String, Value>,
    at_most: &Map<String, Value>,
    strict: bool,
) -> bool {
    if let Some(b) = end_of(s) {
        let d = b - start_of(s);
        if d < min_s || (max_s > 0.0 && d > max_s) {
            return false;
        }
    }
    let field = |k: &str| s.get(k).and_then(Value::as_f64);
    for (k, lim) in at_least {
        match (field(k), lim.as_f64()) {
            (Some(v), Some(l)) if v < l => return false,
            (None, Some(_)) if strict => return false,
            _ => {}
        }
    }
    for (k, lim) in at_most {
        match (field(k), lim.as_f64()) {
            (Some(v), Some(l)) if v > l => return false,
            (None, Some(_)) if strict => return false,
            _ => {}
        }
    }
    true
}

/// `shots.filter`: the shots that pass.
pub struct ShotFilter {
    spec: StepSpec,
}

impl ShotFilter {
    pub fn new() -> ShotFilter {
        ShotFilter {
            spec: StepSpec::new("shots.filter", 1, Class::Cpu)
                .title("Keep good shots")
                .doc(
                    "Keeps the shots that pass your limits: long enough and not too long, and any score the shot \
                     nodes added at least (aesthetic 5, motion 0.02, like 0.25) or at most (watermark 0.5). A shot a \
                     score is missing for passes, unless Strict is on.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(scenes_in())
                .output(Port::new("scenes", PortType::Scenes).doc("the shots kept"))
                .output(Port::new("facts", PortType::Facts).doc("kept, dropped"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_s": {"type": "number", "minimum": 0, "default": 1, "title": "Shortest (s)"},
                        "max_s": {"type": "number", "minimum": 0, "default": 0, "title": "Longest (s)", "description": "0: no limit"},
                        "at_least": {"type": "object", "default": {}, "title": "At least", "description": "{\"aesthetic\": 5, \"motion\": 0.02}"},
                        "at_most": {"type": "object", "default": {}, "title": "At most", "description": "{\"watermark\": 0.5}"},
                        "strict": {"type": "boolean", "default": false, "title": "Strict", "description": "Drop shots a score is missing for."}
                    }
                })),
        }
    }
}

impl Default for ShotFilter {
    fn default() -> ShotFilter {
        ShotFilter::new()
    }
}

#[async_trait::async_trait]
impl Step for ShotFilter {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let empty = Map::new();
        let at_least = ctx
            .params
            .get("at_least")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let at_most = ctx
            .params
            .get("at_most")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let strict = ctx
            .params
            .get("strict")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (min_s, max_s) = (num(ctx.params, "min_s", 1.0), num(ctx.params, "max_s", 0.0));
        let shots = shots_of(inputs.get("scenes"));
        let before = shots.len();
        let kept: Vec<Map<String, Value>> = shots
            .into_iter()
            .filter(|s| passes(s, min_s, max_s, at_least, at_most, strict))
            .collect();
        let facts = json!({"kept": kept.len(), "dropped": before - kept.len()});
        Ok(StepOutputs::default()
            .value("scenes", shots_value(kept))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ export.video_dataset

/// One shot of the training set: its clip's file, its caption.
#[derive(Debug, Clone)]
pub struct DatasetShot {
    pub file: PathBuf,
    pub name: String,
    pub caption: String,
    pub meta: Value,
}

/// Writes the training set into `dir`: `videos/<name>` (copies), `videos.txt` and `prompts.txt` (a line each, the
/// layout finetrainers and diffusers' video trainers read), `metadata.jsonl` and `metadata.csv` (`file_name`,
/// `text`: Hugging Face's video folder), and `shots.jsonl` with every score.
pub fn write_video_dataset(dir: &std::path::Path, shots: &[DatasetShot]) -> std::io::Result<()> {
    use std::io::Write;
    let videos = dir.join("videos");
    std::fs::create_dir_all(&videos)?;
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut vt = std::fs::File::create(dir.join("videos.txt"))?;
    let mut pt = std::fs::File::create(dir.join("prompts.txt"))?;
    let mut mj = std::fs::File::create(dir.join("metadata.jsonl"))?;
    let mut mc = std::fs::File::create(dir.join("metadata.csv"))?;
    let mut sj = std::fs::File::create(dir.join("shots.jsonl"))?;
    writeln!(mc, "file_name,text")?;
    for s in shots {
        std::fs::copy(&s.file, videos.join(&s.name))?;
        let cap = one_line(&s.caption);
        writeln!(vt, "videos/{}", s.name)?;
        writeln!(pt, "{cap}")?;
        writeln!(
            mj,
            "{}",
            json!({"file_name": format!("videos/{}", s.name), "text": cap})
        )?;
        writeln!(mc, "videos/{},\"{}\"", s.name, cap.replace('"', "\"\""))?;
        let mut m = s.meta.clone();
        m["file_name"] = json!(format!("videos/{}", s.name));
        writeln!(sj, "{m}")?;
    }
    Ok(())
}

/// `export.video_dataset`: the shots as a video training set.
pub struct ExportVideoDataset {
    spec: StepSpec,
}

impl ExportVideoDataset {
    pub fn new() -> ExportVideoDataset {
        ExportVideoDataset {
            spec: StepSpec::new("export.video_dataset", 1, Class::Io)
                .title("Export video training set")
                .doc(
                    "Writes the shots that come in (with their clips from Clip each shot, and captions from Describe \
                     each shot) as a training set for a video model, in Fusion's home (exports/<video>/<name>): the \
                     clips in videos/, videos.txt and prompts.txt (finetrainers and diffusers), metadata.jsonl and \
                     metadata.csv (Hugging Face's video folder), shots.jsonl with every score. Shots without a clip \
                     are left out; without a caption, their labels stand in.",
                )
                .group("datasets/export")
                .role(Role::Dataset)
                .input(scenes_in())
                .output(Port::new("folder", PortType::File).doc("the folder written"))
                .output(Port::new("facts", PortType::Facts).doc("exported: {clips, captioned}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "default": "video-dataset", "title": "Name"},
                        "prefix": {"type": "string", "default": "", "title": "Before each caption",
                                   "description": "A trigger word or style, put before every caption (\"in the style of SKS,\")."}
                    }
                })),
        }
    }
}

impl Default for ExportVideoDataset {
    fn default() -> ExportVideoDataset {
        ExportVideoDataset::new()
    }
}

#[async_trait::async_trait]
impl Step for ExportVideoDataset {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let name = crate::export::safe_name(
            ctx.params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("video-dataset"),
        );
        let prefix = ctx
            .params
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let shots = shots_of(inputs.get("scenes"));
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let home = fusion_reads::api::home(&app.api);
        let store = DerivedStore::for_home(&home, &app.api.env);
        let mut list = Vec::new();
        let mut captioned = 0;
        for s in &shots {
            let n = number_of(s);
            let row = db::one(
                &st,
                "SELECT file FROM derivatives WHERE resource_id = ? AND kind = 'clip' AND key = ? AND file IS NOT NULL \
                 ORDER BY id DESC LIMIT 1",
                &[Py::Int(ctx.resource.id.into()), Py::Str(shot_key(n))],
            )
            .map_err(|e| StepError::transient(e.to_string()))?;
            let Some(file) = row.and_then(|r| {
                store
                    .readable(&db::at(&r, "file").to_str(), &ctx.work_dir)
                    .ok()
            }) else {
                continue;
            };
            let mut caption = s
                .get("caption")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if caption.is_empty() {
                caption = s
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|l| {
                        l.iter()
                            .filter_map(|x| x["label"].as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
            } else {
                captioned += 1;
            }
            if !prefix.is_empty() {
                caption = format!("{prefix} {caption}").trim().to_string();
            }
            let mut meta = Value::Object(s.clone());
            meta["video"] = json!(format!("x{}", ctx.resource.id));
            list.push(DatasetShot {
                file,
                name: format!("x{}-shot-{n:03}.mp4", ctx.resource.id),
                caption,
                meta,
            });
        }
        let dir = fusion_reads::api::home(&app.api)
            .join("exports")
            .join(ctx.resource.id.to_string())
            .join(&name);
        let to = dir.clone();
        let n = list.len();
        blocking(&ctx, move || {
            write_video_dataset(&to, &list)
                .map_err(|e| StepError::transient(format!("the export: {e}")))
        })
        .await?;
        let facts =
            json!({"exported": {"clips": n, "captioned": captioned, "format": "video-dataset"}});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("folder", json!({"path": dir.to_string_lossy()}))
            .value("facts", facts))
    }
}
