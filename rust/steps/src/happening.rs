//! What's going on, and who it might be, found by itself in pictures, videos and recordings (ADR-222). Everything here
//! is a guess with how sure it is; the person confirms it on Review (`fusion_confirm`).
//!
//! - `see.happening` (extract): what people are doing (dancing, cooking, riding a horse) and what kind of place it is
//!   (a kitchen, a beach, a street), CLIP zero-shot on a picture or a video's keyframes. "Nobody doing anything" and
//!   "no place to speak of" are answers too, so most pictures get none.
//! - `people.look` (extract): on each face large enough to see, whether it looks like a man's or a woman's, and
//!   whether it looks happy, sad, angry...: two linear heads over the CLIP vector of the face. Works without face
//!   recognition, and says nothing of who it is.
//! - `people.sound` (extract): the same of each speaker's voice, from the voiceprint it already has, and how each line
//!   sounds (SenseVoice, on this computer).
//!
//! Gender and feelings are the only traits guessed, because the owner asked for them; age, origin and the rest never
//! are. Both can be switched off (`fusion_confirm::settings`): then nothing is worked out.

use std::sync::{Arc, LazyLock};

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use fusion_images::{ErrorKind, clip, decode, faces};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::image::{GROUP, image_in, picture};
use crate::meta::blocking;
use crate::shots;
use crate::vision::Picture;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Happening::new()),
        Arc::new(Look::new()),
        Arc::new(Sound::new()),
    ]
}

fn model_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        _ => StepError::permanent(e.message),
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// The pictures a step looks at: a video's keyframes, or the picture itself (its key is '').
fn looked_at(ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<Vec<Picture>, StepError> {
    let frames = inputs
        .get("frames")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty());
    if let Some(f) = frames {
        return crate::vision::keyframes(ctx, f);
    }
    if ctx.resource.kind == "video" {
        return Ok(Vec::new());
    }
    Ok(vec![Picture {
        key: String::new(),
        t: None,
        file: picture(ctx, inputs)?,
        keyframe: false,
    }])
}

fn frames_in() -> Port {
    Port::new("frames", PortType::FrameSet)
        .optional()
        .doc("a video's keyframes (from Keyframes): each one looked at; without them, the picture")
}

fn seen() -> Predicate {
    Predicate::Kind {
        any: vec!["image".into(), "video".into()],
    }
}

// ------------------------------------------------------------------------------------------------ see.happening

/// What someone may be doing: said as "someone is ...".
pub const ACTIONS: [&str; 69] = [
    "talking on the phone",
    "clapping",
    "cycling",
    "dancing",
    "drinking",
    "eating",
    "fighting",
    "hugging",
    "laughing",
    "listening to music",
    "running",
    "sitting",
    "sleeping",
    "texting",
    "using a laptop",
    "walking",
    "cooking",
    "swimming",
    "climbing",
    "skiing",
    "surfing",
    "playing football",
    "playing basketball",
    "playing tennis",
    "playing cricket",
    "playing guitar",
    "playing the piano",
    "playing the drums",
    "singing",
    "giving a speech",
    "reading a book",
    "writing",
    "painting",
    "drawing",
    "driving a car",
    "riding a horse",
    "riding a motorbike",
    "fishing",
    "gardening",
    "cleaning",
    "washing dishes",
    "shopping",
    "praying",
    "doing yoga",
    "lifting weights",
    "brushing teeth",
    "cutting hair",
    "taking a photo",
    "playing a video game",
    "playing with a dog",
    "playing chess",
    "blowing out candles",
    "opening a present",
    "shaking hands",
    "kissing",
    "crying",
    "carrying a baby",
    "feeding a baby",
    "jumping",
    "hiking",
    "camping",
    "building something",
    "repairing something",
    "sewing",
    "teaching a class",
    "having a meeting",
    "watching television",
    "lying on a beach",
    "waiting in line",
];

/// Pictures where nobody is doing anything worth saying: the share of these isn't an action's.
const NO_ACTION: [&str; 16] = [
    "a photo with nobody in it",
    "a photo of an empty room",
    "a landscape",
    "a photo of an object",
    "a page of text",
    "a screenshot",
    "a photo of an animal",
    "a photo of food",
    "a portrait of a person",
    "a photo of a person",
    "a photo of a group of people",
    "a photo of a building",
    "a photo of a street",
    "a drawing",
    "a logo",
    "a photo of someone posing for a photo",
];

/// Kinds of place.
pub const PLACES: [&str; 46] = [
    "kitchen",
    "living room",
    "bedroom",
    "bathroom",
    "office",
    "classroom",
    "hospital",
    "shop",
    "supermarket",
    "market",
    "restaurant",
    "cafe",
    "street",
    "park",
    "garden",
    "beach",
    "forest",
    "desert",
    "field",
    "lake",
    "river",
    "swimming pool",
    "gym",
    "stadium",
    "playground",
    "car interior",
    "plane cabin",
    "airport",
    "train station",
    "church",
    "mosque",
    "temple",
    "library",
    "museum",
    "theatre",
    "concert hall",
    "workshop",
    "factory",
    "farm",
    "building site",
    "car park",
    "balcony",
    "mountains",
    "city",
    "warehouse",
    "bridge",
];

const NO_PLACE: [&str; 9] = [
    "a close-up of a face",
    "a close-up of an object",
    "a page of text",
    "a screenshot",
    "a drawing",
    "a logo",
    "a plain background",
    "a photo of food",
    "a photo of an animal",
];

/// The least share an action or a place has to be kept (on 2,400 photos of 15 actions: 78 in 100 right at 0.4).
const LEAST: f32 = 0.4;

fn action_prompts() -> Vec<String> {
    ACTIONS
        .iter()
        .map(|a| format!("a photo of someone {a}"))
        .chain(NO_ACTION.iter().map(|p| (*p).to_string()))
        .collect()
}

fn place_prompts() -> Vec<String> {
    PLACES
        .iter()
        .map(|p| format!("a photo taken in a {p}"))
        .chain(NO_PLACE.iter().map(|p| (*p).to_string()))
        .collect()
}

/// The best label of a list and its share, when it's one of `names` (the prompts go on after them) and sure enough.
fn best(
    v: &[f32],
    prompts: &[Vec<f32>],
    names: &[&'static str],
    least: f32,
) -> Option<(&'static str, f32)> {
    let p = shots::zero_shot(v, prompts);
    let (i, s) = p
        .into_iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    names.get(i).filter(|_| s >= least).map(|n| (*n, s))
}

/// The same label on keyframe after keyframe is one stretch, shown by its surest frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub label: &'static str,
    pub sure: f32,
    /// The picture it's surest on.
    pub at: usize,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
}

/// `found[i]`: the label on picture `i` (at `times[i]`).
pub fn stretches(found: &[Option<(&'static str, f32)>], times: &[Option<f64>]) -> Vec<Stretch> {
    let mut out: Vec<Stretch> = Vec::new();
    let mut last: Option<usize> = None;
    for (i, f) in found.iter().enumerate() {
        let Some((label, sure)) = *f else { continue };
        let t = times.get(i).copied().flatten();
        match out.last_mut() {
            Some(s) if s.label == label && last == i.checked_sub(1) => {
                s.t1 = t;
                if sure > s.sure {
                    s.sure = sure;
                    s.at = i;
                }
            }
            _ => out.push(Stretch {
                label,
                sure,
                at: i,
                t0: t,
                t1: t,
            }),
        }
        last = Some(i);
    }
    out
}

/// `see.happening`.
pub struct Happening {
    spec: StepSpec,
}

impl Happening {
    fn new() -> Happening {
        Happening {
            spec: StepSpec::new("see.happening", 1, Class::Cpu)
                .title("What's happening")
                .doc(
                    "Guesses what people are doing (dancing, cooking, riding a horse) and what kind of place it is (a \
                     kitchen, a beach, a street) in a picture or on a video's keyframes, with CLIP on this computer. \
                     Each guess waits on Review until you confirm it, the most common first. Most pictures get none: \
                     it says nothing when it isn't sure.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("[{label, confidence, topic: actions or places, key, t0, t1}]"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_confidence": {"type": "number", "minimum": 0.1, "maximum": 1, "default": 0.4,
                                           "title": "At least this sure"}
                    }
                }))
                .accepts(seen()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Happening {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let pictures = looked_at(&ctx, &inputs)?;
        if pictures.is_empty() {
            return Ok(StepOutputs::default().value("detections", json!([])));
        }
        let least = crate::objects::certainty(ctx.params, LEAST);
        let vs = shots::vectors(&ctx, pictures.clone()).await?;
        let (actions, places) = blocking(&ctx, move || {
            Ok((
                shots::text_vectors(&action_prompts())?,
                shots::text_vectors(&place_prompts())?,
            ))
        })
        .await?;
        let times: Vec<Option<f64>> = pictures.iter().map(|p| p.t).collect();
        let mut out = StepOutputs::default();
        let mut all = Vec::new();
        for (kind, topic, prompts, names) in [
            ("actions-seen", "actions", &actions, &ACTIONS[..]),
            ("places-seen", "places", &places, &PLACES[..]),
        ] {
            let found: Vec<_> = pictures
                .iter()
                .map(|p| vs.get(&p.key).and_then(|v| best(v, prompts, names, least)))
                .collect();
            for s in stretches(&found, &times) {
                let Some(p) = pictures.get(s.at) else {
                    continue;
                };
                let item = json!({"label": s.label, "confidence": round3(f64::from(s.sure)), "topic": topic,
                                  "key": p.key, "t": p.t, "t0": s.t0, "t1": s.t1});
                out.derivatives.push(NewDerivative {
                    kind: kind.into(),
                    key: p.key.clone(),
                    t0: s.t0,
                    t1: s.t1,
                    parent: p.keyframe.then(|| format!("keyframe:{}", p.key)),
                    data: Some(json!({"items": [item], "model": clip::MODEL_NAME})),
                    ..NewDerivative::default()
                });
                out.texts.push(NewText {
                    kind: "tag".into(),
                    text: s.label.into(),
                    t0: s.t0,
                    derivative: Some(format!("{kind}:{}", p.key)),
                    ..NewText::default()
                });
                all.push(item);
            }
        }
        (ctx.progress)(1.0);
        Ok(out.value("detections", Value::Array(all)))
    }
}

// ------------------------------------------------------------------------------------------------ the heads

/// A linear head: for each class a bias, then its weights, as little-endian f32, applied to a unit-length vector. They
/// were fitted for Fusion; what on, and how often each is right, is in docs/models.md.
struct Head(Vec<f32>);

impl Head {
    fn read(bytes: &[u8]) -> Head {
        Head(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect(),
        )
    }

    /// Each class's score; empty for a vector of another length.
    fn scores(&self, v: &[f32]) -> Vec<f32> {
        let row = v.len() + 1;
        if v.is_empty() || !self.0.len().is_multiple_of(row) {
            return Vec::new();
        }
        self.0
            .chunks_exact(row)
            .filter_map(|r| {
                let (bias, w) = r.split_first()?;
                Some(bias + w.iter().zip(v).map(|(a, b)| a * b).sum::<f32>())
            })
            .collect()
    }
}

static FACE_GENDER: LazyLock<Head> =
    LazyLock::new(|| Head::read(include_bytes!("../assets/face-gender.bin")));
static FACE_FEELING: LazyLock<Head> =
    LazyLock::new(|| Head::read(include_bytes!("../assets/face-feelings.bin")));
static VOICE_GENDER: LazyLock<Head> =
    LazyLock::new(|| Head::read(include_bytes!("../assets/voice-gender.bin")));

/// The feelings' classes, in the head's order. A calm face is one, and never said.
const FEELINGS: [&str; 6] = ["afraid", "angry", "disgusted", "happy", "calm", "sad"];

/// Woman or man from one score (a logit: over 0, a woman), and how sure.
fn gender(head: &Head, v: &[f32]) -> Option<(&'static str, f64)> {
    let s = f64::from(*head.scores(v).first()?);
    let woman = 1.0 / (1.0 + (-s).exp());
    Some(if woman >= 0.5 {
        ("woman", woman)
    } else {
        ("man", 1.0 - woman)
    })
}

/// How a face looks, and how sure; None for a calm one.
fn feeling(v: &[f32]) -> Option<(&'static str, f64)> {
    let s = FACE_FEELING.scores(v);
    let top = s.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f64> = s.iter().map(|x| f64::from(x - top).exp()).collect();
    let sum: f64 = e.iter().sum();
    let (i, p) = e.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    FEELINGS
        .get(i)
        .filter(|f| **f != "calm")
        .map(|f| (*f, p / sum))
}

/// Guesses less sure than these aren't kept: under them they're right too seldom to be worth asking about.
const FACE_GENDER_LEAST: f64 = 0.8;
const VOICE_GENDER_LEAST: f64 = 0.8;
const FEELING_LEAST: f64 = 0.6;
/// The smallest face worth guessing about, in the picture's pixels.
const FACE_LEAST: f32 = 40.0;

// ------------------------------------------------------------------------------------------------ people.look

/// `people.look`.
pub struct Look {
    spec: StepSpec,
}

impl Look {
    fn new() -> Look {
        Look {
            spec: StepSpec::new("people.look", 1, Class::Cpu)
                .title("How people look")
                .doc(
                    "Guesses, for each face in a picture or on a video's keyframes, whether it's a man's or a woman's \
                     and whether it looks happy, sad, angry, afraid or disgusted. Guesses by small models on this \
                     computer, often wrong: each waits on Review for you, stays on this computer, and can be switched \
                     off there. It works with face recognition off and never says who someone is, how old they are or \
                     where they're from.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("[{label, confidence, topic: gender or feelings, face, box, key, t}]"),
                )
                .accepts(seen())
                .memo(false),
        }
    }
}

/// What a face says, as result items.
fn face_items(
    v: &[f32],
    face: &str,
    r#box: &Value,
    on: fusion_confirm::settings::Settings,
) -> Vec<Value> {
    let mut out = Vec::new();
    let mut add = |topic: &str, g: Option<(&'static str, f64)>, least: f64| {
        if let Some((label, sure)) = g.filter(|g| g.1 >= least) {
            out.push(json!({"label": label, "confidence": round3(sure), "topic": topic, "face": face, "box": r#box}));
        }
    };
    if on.gender {
        add("gender", gender(&FACE_GENDER, v), FACE_GENDER_LEAST);
    }
    if on.feelings {
        add("feelings", feeling(v), FEELING_LEAST);
    }
    out
}

#[async_trait::async_trait]
impl Step for Look {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let nothing = || StepOutputs::default().value("detections", json!([]));
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("people.look runs only in the app"))?;
        let on = fusion_confirm::settings::read(&fusion_reads::api::home(&app.api));
        if !on.gender && !on.feelings {
            return Ok(nothing());
        }
        let pictures = looked_at(&ctx, &inputs)?;
        let cancel = ctx.cancel.clone();
        let found = blocking(&ctx, move || {
            let mut out = Vec::new();
            for p in pictures {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let img = match decode::first(&p.file, None) {
                    Ok(img) => img,
                    Err(e) => {
                        log::warn!("people.look: {}: {}", p.file.display(), e.message);
                        continue;
                    }
                };
                // (found as image.faces finds them, so a face has the same name here and there)
                let seen = faces::detect(&img, &faces::Options::default()).map_err(model_error)?;
                let rgb = img.to_rgb8();
                let mut items = Vec::new();
                for (i, f) in seen.iter().enumerate() {
                    if f.width.min(f.height) < FACE_LEAST {
                        continue;
                    }
                    let Some(crop) = faces::aligned_crop(&rgb, &f.landmarks) else {
                        continue;
                    };
                    let v = clip::embed_image(&fusion_images::image::DynamicImage::ImageRgb8(crop))
                        .map_err(model_error)?;
                    let name = if p.key.is_empty() {
                        format!("face={i:03}")
                    } else {
                        crate::image::frame_face_key(&p.key, i)
                    };
                    let place = f.item(rgb.width(), rgb.height())["box"].clone();
                    items.extend(face_items(&v, &name, &place, on));
                }
                out.push((p, items));
            }
            Ok(out)
        })
        .await?;
        let mut out = StepOutputs::default();
        let mut all = Vec::new();
        for (p, items) in found {
            if items.is_empty() {
                continue;
            }
            for i in &items {
                let mut i = i.clone();
                i["key"] = json!(p.key);
                i["t"] = json!(p.t);
                all.push(i);
            }
            out.derivatives.push(NewDerivative {
                kind: "looks".into(),
                key: p.key.clone(),
                t0: p.t,
                parent: p.keyframe.then(|| format!("keyframe:{}", p.key)),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        (ctx.progress)(1.0);
        Ok(out.value("detections", Value::Array(all)))
    }
}

// ------------------------------------------------------------------------------------------------ people.sound

/// `people.sound`.
pub struct Sound {
    spec: StepSpec,
}

impl Sound {
    fn new() -> Sound {
        Sound {
            spec: StepSpec::new("people.sound", 1, Class::Cpu)
                .title("How people sound")
                .doc(
                    "Guesses, for each speaker of a transcribed recording, whether the voice is a man's or a woman's \
                     (from the voiceprint it already has), and which lines sound happy, sad, angry, afraid, disgusted \
                     or surprised (SenseVoice, on this computer; its model, 240 MB, downloads once). Guesses, often \
                     wrong: each waits on Review for you, stays on this computer, and can be switched off there.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that write the transcript: this runs once they're done"),
                )
                .output(
                    Port::new("detections", PortType::Detections)
                        .doc("[{label, confidence, topic: gender or feelings, speaker, t0, t1}]"),
                )
                .accepts(Predicate::Kind {
                    any: vec!["audio".into(), "video".into()],
                })
                .memory_mb(700)
                .memo(false),
        }
    }
}

/// Where a speaker talks the longest: the clip to listen to.
fn longest(
    st: &fusion_catalogue::Store,
    media: i64,
    who: &str,
) -> fusion_config::Result<Option<(f64, f64)>> {
    let r = db::one(
        st,
        "SELECT t0, t1 FROM segments WHERE media_id = ? AND speaker = ? AND t0 IS NOT NULL ORDER BY t1 - t0 DESC LIMIT 1",
        &[Py::Int(media.into()), Py::Str(who.into())],
    )?;
    let at = |r: &pycompat::Dict, k: &str| fusion_reads::py::number(db::at(r, k));
    Ok(r.and_then(|r| at(&r, "t0").zip(at(&r, "t1"))))
}

/// SenseVoice's word for a feeling, as Review asks about it; None for a calm line.
fn sounds(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "happy" => "happy",
        "sad" => "sad",
        "angry" => "angry",
        "fearful" => "afraid",
        "disgusted" => "disgusted",
        "surprised" => "surprised",
        _ => return None,
    })
}

/// How a line sounded: its speaker, its times, and the word for it.
pub type Line = (String, f64, f64, String);

/// Lines one after another by the same speaker that sound the same way are one find.
pub fn told(lines: &[Line]) -> Vec<Value> {
    let mut out: Vec<(String, f64, f64, &'static str)> = Vec::new();
    let mut joined = false;
    for (who, t0, t1, tag) in lines {
        let Some(f) = sounds(tag) else {
            joined = false;
            continue;
        };
        match out.last_mut() {
            Some(l) if joined && l.0 == *who && l.3 == f => l.2 = *t1,
            _ => out.push((who.clone(), *t0, *t1, f)),
        }
        joined = true;
    }
    out.into_iter()
        .map(|(who, t0, t1, f)| {
            json!({"label": f, "topic": "feelings", "speaker": who, "t0": round3(t0), "t1": round3(t1)})
        })
        .collect()
}

#[async_trait::async_trait]
impl Step for Sound {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("people.sound runs only in the app"))?;
        let on = fusion_confirm::settings::read(&fusion_reads::api::home(&app.api));
        let Some(media) = ctx.resource.media_id.filter(|_| on.gender || on.feelings) else {
            return Ok(StepOutputs::default().value("detections", json!([])));
        };
        let api = Arc::clone(&app.api);
        let items = blocking(&ctx, move || {
            let failed = |e: fusion_config::PyError| StepError::transient(e.message);
            let st = api.store().map_err(failed)?;
            let mut items = Vec::new();
            if on.gender {
                let rows = db::all(
                    &st,
                    "SELECT id, label, centroid, model FROM speakers WHERE media_id = ? AND centroid IS NOT NULL ORDER BY id",
                    &[Py::Int(media.into())],
                )
                .map_err(failed)?;
                for r in &rows {
                    let Ok(v) = fusion_catalogue::vec::vec(db::at(r, "centroid")) else {
                        continue;
                    };
                    let Some((label, sure)) = gender(&VOICE_GENDER, &crate::voices::unit(&v))
                        .filter(|g| g.1 >= VOICE_GENDER_LEAST)
                    else {
                        continue;
                    };
                    let who = db::at(r, "label").to_str();
                    let at = longest(&st, media, &who).map_err(failed)?;
                    items.push(json!({"label": label, "confidence": round3(sure), "topic": "gender", "speaker": who,
                                      "t0": at.map(|a| round3(a.0)), "t1": at.map(|a| round3(a.1))}));
                }
            }
            if on.feelings {
                let lines = fusion_server::sensevoice::feelings(&api, &st, media).map_err(|e| {
                    match e.kind {
                        // (the recording's file isn't there: the voices are still guessed at)
                        "LookupError" => StepError::permanent(e.message),
                        _ => StepError::transient(e.message),
                    }
                });
                match lines {
                    Ok(l) => items.extend(told(&l)),
                    Err(e) if items.is_empty() => return Err(e),
                    Err(e) => log::warn!("people.sound: m{media}: {e:?}"),
                }
            }
            Ok(items)
        })
        .await?;
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "voices-told".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        (ctx.progress)(1.0);
        Ok(out.value("detections", Value::Array(items)))
    }
}

/// The heads and the vectors they go with, for the tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_thing_on_keyframe_after_keyframe_is_one_find() {
        let f = [
            Some(("dancing", 0.5)),
            Some(("dancing", 0.8)),
            None,
            Some(("dancing", 0.6)),
            Some(("eating", 0.7)),
        ];
        let t: Vec<Option<f64>> = (0..5).map(|i| Some(f64::from(i))).collect();
        let s = stretches(&f, &t);
        let got: Vec<_> = s.iter().map(|s| (s.label, s.at, s.t0, s.t1)).collect();
        assert_eq!(
            got,
            [
                ("dancing", 1, Some(0.0), Some(1.0)),
                ("dancing", 3, Some(3.0), Some(3.0)),
                ("eating", 4, Some(4.0), Some(4.0))
            ]
        );
    }

    #[test]
    fn the_heads_fit_their_vectors() {
        let v = vec![1.0 / 512f32.sqrt(); 512];
        assert_eq!(FACE_GENDER.scores(&v).len(), 1);
        assert_eq!(VOICE_GENDER.scores(&v).len(), 1);
        assert_eq!(FACE_FEELING.scores(&v).len(), FEELINGS.len());
        assert!(FACE_GENDER.scores(&v[..100]).is_empty());
        let (_, sure) = gender(&FACE_GENDER, &v).unwrap();
        assert!((0.5..=1.0).contains(&sure));
    }

    #[test]
    fn lines_that_sound_the_same_are_joined() {
        let l = |w: &str, a: f64, t: &str| (w.to_string(), a, a + 1.0, t.to_string());
        let got = told(&[
            l("S1", 0.0, "happy"),
            l("S1", 1.0, "happy"),
            l("S2", 2.0, "happy"),
            l("S2", 3.0, "neutral"),
            l("S2", 4.0, "fearful"),
        ]);
        assert_eq!(
            got,
            [
                json!({"label": "happy", "topic": "feelings", "speaker": "S1", "t0": 0.0, "t1": 2.0}),
                json!({"label": "happy", "topic": "feelings", "speaker": "S2", "t0": 2.0, "t1": 3.0}),
                json!({"label": "afraid", "topic": "feelings", "speaker": "S2", "t0": 4.0, "t1": 5.0}),
            ]
        );
    }
}
