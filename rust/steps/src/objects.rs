//! What is in a picture (P10 pass 2, ADR-057), three atomic nodes:
//!
//! - `image.detect` (extract): everyday objects of COCO's 80 kinds with YOLOX-S on this computer (36 MB, first
//!   use): an `objects` derivative of items with boxes, the `objects` fact (how many of each), and the labels as
//!   words.
//! - `image.find` (extract): what the words name ("a red umbrella", "the whiteboard"), found with OWLv2 on this
//!   computer (155 MB, first use): a `found` derivative of items with boxes, and the words found as words.
//!   `model: florence-2` finds with Florence-2's phrase grounding instead (ADR-071).
//! - `image.caption` (extract): a sentence or two on what the picture shows and what is going on, from the vision
//!   model Settings › AI names (local by default): a `caption` derivative and `caption` words.
//!
//! - `image.describe` (extract): a short sentence on what the picture shows with the built-in captioner (BLIP, on
//!   this computer, 271 MB on first use; ADR-070), no model server needed: the same `caption` derivative and words.
//!   `model: florence-2` writes with Florence-2 (275 MB) at the `detail` asked instead (ADR-071).
//!
//! - `image.moderate` (extract): how likely the picture shows nudity, violence or weapons (ADR-067), on this
//!   computer: the `moderation` fact (each likelihood and what is flagged), so a flow or a dataset can leave flagged
//!   pictures out.
//!
//! None says anything about a person but that one is there: no age, gender, emotion or other trait.

use std::io::Cursor;
use std::sync::Arc;

use base64::Engine as _;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
    Values,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, ResourceView, Role, StepError};
use fusion_images::ErrorKind;
use fusion_images::image::{DynamicImage, ImageFormat};
use fusion_images::moderate;
use fusion_images::objects::{self, Detector, Object};
use fusion_reads::py::{dict, s};
use serde_json::{Value, json};

use crate::app_of;
use crate::image::{GROUP, first_frame, image_in, images, picture};
use crate::llm::{self, Model, extra_for, json_answer, server_of, with_model};
use crate::meta::blocking;
use crate::vision::Picture;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Detect::new()),
        Arc::new(Find::new()),
        Arc::new(Caption::new()),
        Arc::new(Describe::new()),
        Arc::new(Moderate::new()),
    ]
}

pub(crate) fn model_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        ErrorKind::Io => StepError::transient(e.message),
        ErrorKind::Unreadable => StepError::permanent(e.message).with_kind("unreadable"),
    }
}

/// The key of the picture a node was given (a frame's), or "" for the resource's own file.
pub(crate) fn key_of(inputs: &Inputs) -> String {
    inputs
        .get("image")
        .and_then(|v| v.get("derivative"))
        .and_then(|d| d.get("key"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn certainty(params: &Value, default: f32) -> f32 {
    params
        .get("min_confidence")
        .and_then(Value::as_f64)
        .map_or(default, |v| v.clamp(0.01, 1.0) as f32)
}

/// Items, a derivative of them, and their labels as words (`kind` both).
fn results(
    kind: &str,
    key: &str,
    model: &str,
    found: &[Object],
    w: u32,
    h: u32,
) -> (Vec<Value>, StepOutputs) {
    let items: Vec<Value> = found.iter().map(|o| o.item(w, h)).collect();
    let mut out = StepOutputs::default();
    if !items.is_empty() {
        out.derivatives.push(NewDerivative {
            kind: kind.into(),
            key: key.to_string(),
            data: Some(json!({"items": items, "model": model})),
            ..NewDerivative::default()
        });
        let words: Vec<String> = objects::counts(found)
            .into_iter()
            .map(|(label, n)| {
                if n > 1 {
                    format!("{label} ×{n}")
                } else {
                    label
                }
            })
            .collect();
        out.texts.push(NewText {
            kind: kind.into(),
            text: words.join(", "),
            derivative: Some(format!("{kind}:{key}")),
            ..NewText::default()
        });
    }
    (items, out)
}

/// The keyframes a node was given on its `frames` input, if any.
pub(crate) fn frames_of(inputs: &Inputs) -> Option<Vec<Value>> {
    inputs
        .get("frames")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty())
        .cloned()
}

/// The optional `frames` input: a video's keyframes, each looked at in turn.
pub(crate) fn frames_in() -> Port {
    Port::new("frames", PortType::FrameSet)
        .optional()
        .doc("a video's keyframes (from Keyframes): each one looked at; without them, the picture")
}

/// Pictures and videos (a video through its keyframes).
pub(crate) fn pictures_and_videos() -> Predicate {
    Predicate::Kind {
        any: vec!["image".into(), "video".into()],
    }
}

/// Puts what was found on a keyframe at its time and under the keyframe, and adds it to `all`.
pub(crate) fn at_frame(all: &mut StepOutputs, mut one: StepOutputs, p: &Picture) {
    for d in &mut one.derivatives {
        d.t0 = p.t;
        if p.keyframe {
            d.parent = Some(format!("keyframe:{}", p.key));
        }
    }
    for t in &mut one.texts {
        t.t0 = p.t;
    }
    all.derivatives.extend(one.derivatives);
    all.texts.extend(one.texts);
}

/// Each keyframe decoded and handed to `look`, in turn (one that can't be read is skipped).
pub(crate) fn each_frame<T>(
    pictures: Vec<Picture>,
    cancel: &tokio_util::sync::CancellationToken,
    mut look: impl FnMut(&DynamicImage) -> Result<T, StepError>,
) -> Result<Vec<(Picture, T, u32, u32)>, StepError> {
    let mut out = Vec::new();
    for p in pictures {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let img = match fusion_images::decode::first(&p.file, None) {
            Ok(img) => img,
            Err(e) => {
                log::warn!("{}: {}", p.file.display(), e.message);
                continue;
            }
        };
        let (w, h) = (img.width(), img.height());
        let got = look(&img)?;
        out.push((p, got, w, h));
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ image.detect

/// `image.detect`: everyday objects.
pub struct Detect {
    spec: StepSpec,
}

impl Detect {
    fn new() -> Detect {
        Detect {
            spec: StepSpec::new("image.detect", 2, Class::Cpu)
                .title("Objects")
                .doc(
                    "Finds everyday objects in the picture (people, cars, cups, laptops, dogs...: 80 kinds) with \
                     YOLOX on this computer (its model, 36 MB, downloads once), each with its box. Kept as results, \
                     as the fact objects (how many of each) and as words, so \"laptop\" finds the picture. Given a \
                     video's keyframes, does the same on each, at its time. Two more models can be picked: RF-DETR, \
                     better on small, crowded and half-hidden things, and EfficientDet, small and quick. A person is \
                     only ever \"person\".",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(Port::new("detections", PortType::Detections).doc("[{label, confidence, box}]"))
                .output(Port::new("facts", PortType::Facts).doc("objects: {label: how many}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "model": {"type": "string", "enum": ["yolox", "rf-detr", "efficientdet"],
                                  "title": "Model", "description": "YOLOX unless another is picked",
                                  "x-names": {"yolox": "YOLOX (36 MB)",
                                              "rf-detr": "RF-DETR (small and crowded things, 56 MB)",
                                              "efficientdet": "EfficientDet (quickest, 14 MB)"}},
                        "min_confidence": {"type": "number", "minimum": 0.01, "maximum": 1,
                                           "default": objects::DETECT_AT, "title": "At least this sure"},
                        "max": {"type": "integer", "minimum": 1, "maximum": 300, "title": "At most this many things",
                                "description": "Empty: all of them"},
                        "only": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Only these things",
                                 "description": "Such as dog, car. Empty: all of them"},
                        "never": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Never these things"}
                    }
                }))
                .accepts(pictures_and_videos()),
        }
    }
}

/// What was found, held to the settings' lists of labels and to how many are wanted (the surest first).
pub(crate) fn picked(mut found: Vec<Object>, params: &Value) -> Vec<Object> {
    let of = |k| crate::mediapipe::names(params, k);
    let (only, never) = (of("only"), of("never"));
    found.retain(|o| crate::mediapipe::wanted(&o.label, &only, &never));
    if let Some(n) = params.get("max").and_then(Value::as_u64) {
        found.sort_by(|a, b| b.score.total_cmp(&a.score));
        found.truncate(usize::try_from(n).unwrap_or(usize::MAX));
    }
    found
}

#[async_trait::async_trait]
impl Step for Detect {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let key = key_of(&inputs);
        let at = certainty(ctx.params, objects::DETECT_AT);
        let model = Detector::named(
            ctx.params
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if let Some(frames) = frames_of(&inputs) {
            let pictures = crate::vision::keyframes(&ctx, &frames)?;
            let cancel = ctx.cancel.clone();
            let params = ctx.params.clone();
            let found = blocking(&ctx, move || {
                each_frame(pictures, &cancel, |img| {
                    model
                        .detect(img, at)
                        .map(|f| picked(f, &params))
                        .map_err(model_error)
                })
            })
            .await?;
            (ctx.progress)(1.0);
            return Ok(detect_frames(&found, model.model_name()));
        }
        if ctx.resource.kind == "video" {
            // a video is looked at on its keyframes: without them there's no picture
            return Ok(detect_frames(&[], model.model_name()));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let (w, h) = (img.width(), img.height());
        let found = blocking(&ctx, move || model.detect(&img, at).map_err(model_error)).await?;
        let found = picked(found, ctx.params);
        let (items, mut out) = results("objects", &key, model.model_name(), &found, w, h);
        let counts: serde_json::Map<String, Value> = objects::counts(&found)
            .into_iter()
            .map(|(l, n)| (l, json!(n)))
            .collect();
        let facts = json!({"objects": counts});
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("detections", Value::Array(items))
            .value("facts", facts))
    }
}

/// `image.detect`'s outputs for keyframes: each keyframe's objects at its time, every one in `detections` with its
/// key and time, and the fact objects as the most of each seen on one keyframe.
pub fn detect_frames(found: &[(Picture, Vec<Object>, u32, u32)], model: &str) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    let mut most: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (p, objs, w, h) in found {
        let (items, one) = results("objects", &p.key, model, objs, *w, *h);
        at_frame(&mut out, one, p);
        for (label, n) in objects::counts(objs) {
            let m = most.entry(label).or_insert(0);
            *m = (*m).max(n);
        }
        for mut i in items {
            if let Some(o) = i.as_object_mut() {
                o.insert("key".into(), json!(p.key));
                o.insert("t".into(), json!(p.t));
            }
            all.push(i);
        }
    }
    let facts = json!({"objects": most});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    out.value("detections", Value::Array(all))
        .value("facts", facts)
}

// ------------------------------------------------------------------------------------------------ image.find

/// `image.find`: what the words name.
pub struct Find {
    spec: StepSpec,
}

impl Find {
    fn new() -> Find {
        Find {
            spec: StepSpec::new("image.find", 1, Class::Cpu)
                .title("Find in picture")
                .doc(
                    "Finds what you name in the picture (\"a red umbrella\", \"a whiteboard\", \"a receipt\"), \
                     anything, not only a fixed list, with OWLv2 on this computer (its model, 155 MB, downloads \
                     once), each with its box. Name several things on separate lines or with commas. Kept as \
                     results and as words.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .input(
                    Port::new("q", PortType::Text)
                        .optional()
                        .doc("what to find (else the node's param)"),
                )
                .output(Port::new("detections", PortType::Detections).doc("[{label, confidence, box}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "find": {"type": "string", "default": "", "title": "Find",
                                 "description": "What to look for: one thing a line, or separated by commas"},
                        "min_confidence": {"type": "number", "minimum": 0.01, "maximum": 1,
                                           "default": objects::FIND_AT, "title": "At least this sure",
                                           "description": "OWLv2 only (Florence-2 gives no certainty)"},
                        "model": {"type": "string", "enum": ["owlv2", "florence-2"], "default": "owlv2",
                                  "title": "Finder",
                                  "description": "OWLv2 (155 MB, gives how sure), or Florence-2 (275 MB, the same \
                                                  model as Describe picture's, reads longer phrases)"}
                    }
                }))
                .accepts(images()),
        }
    }
}

/// The things to find: the `q` input's, else the param's; split on lines and commas, at most 16.
pub fn queries(inputs: &Inputs, params: &Value) -> Vec<String> {
    let given = inputs
        .get("q")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| params.get("find").and_then(Value::as_str))
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for q in given.split(['\n', ',']) {
        let q = q.trim();
        if !q.is_empty() && !out.iter().any(|o| o == q) {
            out.push(q.to_string());
        }
    }
    out.truncate(16);
    out
}

#[async_trait::async_trait]
impl Step for Find {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let qs = queries(&inputs, ctx.params);
        if qs.is_empty() {
            return Err(StepError::permanent(
                "say what to find: the q input or the node's Find param",
            )
            .with_kind("no words"));
        }
        let key = key_of(&inputs);
        let at = certainty(ctx.params, objects::FIND_AT);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let (w, h) = (img.width(), img.height());
        let florence = ctx.params.get("model").and_then(Value::as_str) == Some("florence-2");
        let found = blocking(&ctx, move || {
            if florence {
                fusion_images::florence::find(&img, &qs).map_err(model_error)
            } else {
                objects::find(&img, &qs, at).map_err(model_error)
            }
        })
        .await?;
        let model = if florence {
            fusion_images::florence::MODEL_NAME
        } else {
            objects::FIND_MODEL_NAME
        };
        let (items, out) = results("found", &key, model, &found, w, h);
        Ok(out.value("detections", Value::Array(items)))
    }
}

// ------------------------------------------------------------------------------------------------ image.moderate

/// `image.moderate`: nudity, violence and weapons, as likelihoods.
pub struct Moderate {
    spec: StepSpec,
}

impl Moderate {
    fn new() -> Moderate {
        Moderate {
            spec: StepSpec::new("image.moderate", 1, Class::Cpu)
                .title("Sensitive content")
                .doc(
                    "How likely the picture shows nudity, violence or weapons, each from 0 to 1, on this computer \
                     (a nudity model, 88 MB, downloads once; violence and weapons are read with CLIP, as \
                     \"What it shows\" does). Kept as the fact moderation with what is flagged, so a flow can skip \
                     flagged pictures and a dataset can leave them out. These are guesses about the picture, never \
                     about the person in it.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("tags", PortType::Tags).doc("what is flagged: [{label, confidence}]"))
                .output(Port::new("facts", PortType::Facts).doc("moderation: {nudity, violence, weapons, flagged}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "flag_at": {"type": "number", "minimum": 0.05, "maximum": 1,
                                    "default": moderate::FLAG_AT, "title": "Flag at",
                                    "description": "A picture is flagged for a category at this likelihood or more"}
                    }
                }))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Moderate {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let key = key_of(&inputs);
        let at = ctx
            .params
            .get("flag_at")
            .and_then(Value::as_f64)
            .map_or(moderate::FLAG_AT, |v| v.clamp(0.05, 1.0) as f32);
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let m = blocking(&ctx, move || moderate::moderate(&img).map_err(model_error)).await?;
        let items = m.items(at);
        let facts = json!({"moderation": m.fact(at)});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "moderation".into(),
            key,
            data: Some(
                json!({"items": items, "scores": m.fact(at), "model": moderate::MODEL_NAME}),
            ),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out.value("tags", Value::Array(items)).value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ image.caption

const SYSTEM: &str = "You describe pictures so a person can find them again by searching. Say plainly what the \
picture shows and what is going on in it: the place, the things in it, what people are doing, any text that matters. \
Never guess anything about a person beyond what they are doing: no age, gender, race, emotion, health or other trait, \
and no names. Write in English.";

/// What the answer must be.
pub fn caption_schema() -> Value {
    json!({
        "type": "object",
        "required": ["caption"],
        "properties": {
            "caption": {"type": "string"},
            "activities": {"type": "array", "items": {"type": "string"}}
        }
    })
}

/// The picture as the model is sent it: at most 1024 px a side, as a JPEG data URL.
pub fn data_url(img: &DynamicImage) -> Result<String, StepError> {
    let small = if img.width().max(img.height()) > 1024 {
        img.resize(
            1024,
            1024,
            fusion_images::image::imageops::FilterType::Triangle,
        )
    } else {
        img.clone()
    };
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(small.to_rgb8())
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .map_err(|e| StepError::permanent(format!("the picture couldn't be sent: {e}")))?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// The messages: the instructions, the picture, the ask (and the node's own words, if any).
pub fn caption_messages(url: String, activities: bool, extra: &str) -> Vec<pycompat::Py> {
    let mut ask = String::from(
        "Describe this picture in one or two sentences: what it shows and what is going on.",
    );
    if activities {
        ask.push_str(
            " Then list the activities in it (what people or animals are doing, like \"cooking\", \"presenting \
             slides\", \"playing football\"), or none.",
        );
    }
    if !extra.trim().is_empty() {
        ask.push_str(&format!("\n{}", extra.trim()));
    }
    ask.push_str(&format!(
        "\nReply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
        serde_json::to_string(&caption_schema()).unwrap_or_default()
    ));
    let user = pycompat::Py::List(vec![
        dict([
            ("type", s("image_url")),
            ("image_url", dict([("url", s(url))])),
        ]),
        dict([("type", s("text")), ("text", s(ask))]),
    ]);
    vec![
        dict([("role", s("system")), ("content", s(SYSTEM))]),
        dict([("role", s("user")), ("content", user)]),
    ]
}

/// The caption and activities from an answer (activities trimmed, empty and repeated ones dropped).
pub fn parse_caption(v: &Value) -> (String, Vec<String>) {
    let caption = v
        .get("caption")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let mut acts: Vec<String> = Vec::new();
    for a in v
        .get("activities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(a) = a.as_str().map(str::trim).filter(|a| !a.is_empty())
            && !acts.iter().any(|x| x.eq_ignore_ascii_case(a))
        {
            acts.push(a.to_string());
        }
    }
    (caption, acts)
}

fn ask(m: &mut Model, msgs: &mut Vec<pycompat::Py>, what: &str) -> Result<Value, StepError> {
    let schema = caption_schema();
    let answer = m.chat(msgs, what)?;
    match json_answer(&answer, &schema) {
        Ok(v) => Ok(v),
        Err(why) => {
            msgs.push(dict([("role", s("assistant")), ("content", s(answer))]));
            msgs.push(dict([
                ("role", s("user")),
                (
                    "content",
                    s(format!(
                        "That reply doesn't work: {why}. Reply again with only the JSON value, nothing else."
                    )),
                ),
            ]));
            let again = m.chat(msgs, what)?;
            json_answer(&again, &schema).map_err(|why| {
                StepError::transient(format!(
                    "the model's answer isn't the JSON asked for: {why}"
                ))
                .with_kind("bad answer")
            })
        }
    }
}

/// `image.caption`: what a picture shows, in words, from a vision model.
pub struct Caption {
    spec: StepSpec,
}

impl Caption {
    fn new() -> Caption {
        let mut props = llm::model_params();
        props.insert(
            "activities".into(),
            json!({"type": "boolean", "default": true, "title": "Activities",
                   "description": "Also list what people or animals in it are doing"}),
        );
        props.insert(
            "prompt".into(),
            json!({"type": "string", "default": "", "title": "Also ask",
                   "description": "Anything else to say about the picture (added to the request)"}),
        );
        Caption {
            spec: StepSpec::new("image.caption", 1, Class::Remote)
                .title("Describe picture (vision model)")
                .doc(
                    "Asks a vision language model what the picture shows and what is going on in it, and what \
                     people or animals are doing (cooking, presenting slides...). Kept as results and as words, so \
                     \"a birthday cake on a table\" finds it. Uses Settings › AI's model unless the node names \
                     another; it must read pictures. It never guesses anything about a person beyond what they \
                     are doing.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("caption", PortType::Text).doc("what the picture shows"))
                .output(Port::new("activities", PortType::Json).doc("[what is being done]"))
                .remote("llm:main")
                .params(json!({"type": "object", "properties": props}))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Caption {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, resource, false, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let key = key_of(&inputs);
        let activities = ctx
            .params
            .get("activities")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let extra = ctx
            .params
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let url = blocking(&ctx, move || data_url(&img)).await?;
        let mut msgs = caption_messages(url, activities, &extra);
        let what = format!("{} (image.caption)", ctx.node);
        let model = Model::for_node(app, ctx.params)?;
        let (v, model) = with_model(&ctx, model, move |m| ask(m, &mut msgs, &what)).await?;
        let (caption, acts) = parse_caption(&v);
        if caption.is_empty() {
            return Err(StepError::transient("the model gave no caption").with_kind("bad answer"));
        }
        let acts = if activities { acts } else { Vec::new() };
        let about = model.about();
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "caption".into(),
            key: key.clone(),
            data: Some(json!({"caption": caption, "activities": acts, "model": about})),
            ..NewDerivative::default()
        });
        let mut text = caption.clone();
        if !acts.is_empty() {
            text.push_str(&format!("\nActivities: {}", acts.join(", ")));
        }
        out.texts.push(NewText {
            kind: "caption".into(),
            text,
            derivative: Some(format!("caption:{key}")),
            ..NewText::default()
        });
        out.cost = model.cost();
        Ok(out
            .value("caption", Value::String(caption))
            .value("activities", json!(acts)))
    }
}

// ------------------------------------------------------------------------------------------------ image.describe

/// `image.describe`: what a picture shows, in a few words, with the built-in captioner.
pub struct Describe {
    spec: StepSpec,
}

impl Describe {
    fn new() -> Describe {
        Describe {
            spec: StepSpec::new("image.describe", 1, Class::Cpu)
                .title("Describe picture (built-in)")
                .doc(
                    "Writes what the picture shows (\"a man cooking in a kitchen\") with a captioner built into \
                     Fusion, on this computer, with no model server or set-up: BLIP (271 MB, a short sentence, about \
                     a second) or Florence-2 (275 MB, a sentence to a paragraph, a few seconds). Its model downloads \
                     once. Kept as results and as words, like Describe picture (vision model). Given a video's \
                     keyframes, describes each one at its time, so words find the moment.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(Port::new("caption", PortType::Text).doc("what the picture shows"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "model": {"type": "string", "enum": ["blip", "florence-2"], "default": "blip",
                                  "title": "Captioner",
                                  "description": "BLIP: short and quick. Florence-2: says more, takes longer."},
                        "detail": {"type": "string", "enum": ["short", "detailed", "paragraph"],
                                   "default": "detailed", "title": "How much to say",
                                   "description": "Florence-2 only: one line, a few sentences or a paragraph"}
                    }
                }))
                .accepts(pictures_and_videos()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Describe {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let key = key_of(&inputs);
        let florence = ctx.params.get("model").and_then(Value::as_str) == Some("florence-2");
        let detail = fusion_images::florence::Detail::named(
            ctx.params
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("detailed"),
        );
        let model = if florence {
            fusion_images::florence::MODEL_NAME
        } else {
            fusion_images::describe::MODEL_NAME
        };
        if let Some(frames) = frames_of(&inputs) {
            let pictures = crate::vision::keyframes(&ctx, &frames)?;
            let cancel = ctx.cancel.clone();
            let said = blocking(&ctx, move || {
                each_frame(pictures, &cancel, |img| {
                    if florence {
                        fusion_images::florence::caption(img, detail).map_err(model_error)
                    } else {
                        fusion_images::describe::describe(img).map_err(model_error)
                    }
                })
            })
            .await?;
            (ctx.progress)(1.0);
            return Ok(describe_frames(&said, model));
        }
        if ctx.resource.kind == "video" {
            return Ok(describe_frames(&[], model));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let caption = blocking(&ctx, move || {
            if florence {
                fusion_images::florence::caption(&img, detail).map_err(model_error)
            } else {
                fusion_images::describe::describe(&img).map_err(model_error)
            }
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "caption".into(),
            key: key.clone(),
            data: Some(json!({"caption": caption, "activities": [], "model": model})),
            ..NewDerivative::default()
        });
        out.texts.push(NewText {
            kind: "caption".into(),
            text: caption.clone(),
            derivative: Some(format!("caption:{key}")),
            ..NewText::default()
        });
        Ok(out.value("caption", Value::String(caption)))
    }
}

/// `image.describe`'s outputs for keyframes: a caption at each keyframe's time (one the same as the keyframe's
/// before it is kept once), and `caption` as each with its time.
pub fn describe_frames(said: &[(Picture, String, u32, u32)], model: &str) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut lines = Vec::new();
    let mut last = "";
    for (p, caption, _, _) in said {
        let caption = caption.trim();
        if caption.is_empty() || caption == last {
            continue;
        }
        last = caption;
        let mut one = StepOutputs::default();
        one.derivatives.push(NewDerivative {
            kind: "caption".into(),
            key: p.key.clone(),
            data: Some(json!({"caption": caption, "activities": [], "model": model})),
            ..NewDerivative::default()
        });
        one.texts.push(NewText {
            kind: "caption".into(),
            text: caption.to_string(),
            derivative: Some(format!("caption:{}", p.key)),
            ..NewText::default()
        });
        at_frame(&mut out, one, p);
        lines.push(match p.t {
            Some(t) => format!("[{}] {caption}", crate::video::clock(t)),
            None => caption.to_string(),
        });
    }
    out.value("caption", Value::String(lines.join("\n")))
}

impl Caption {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> Caption {
        Caption::new()
    }
}
