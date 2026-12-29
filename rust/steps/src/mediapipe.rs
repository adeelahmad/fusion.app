//! Google's MediaPipe models as nodes on pictures and on a video's keyframes (ADR-135), all on this computer, each
//! model downloaded once and pinned by checksum:
//!
//! - `image.hands` (extract): 21 points on each hand, left or right, and eight gestures (thumb up, open palm...).
//! - `image.face_boxes` (extract): faces with six points each (BlazeFace), near, far or both.
//! - `image.face_mesh` (extract): 478 points on each face, how the head is turned and, when asked, how far each part
//!   of the face is moved.
//! - `image.pose3d` (extract): 33 points on each body, in the picture and in metres, and a cut-out of each person.
//! - `image.whole_body` (extract): body, hands and face of each person together.
//! - `image.classify` (extract): what the picture shows, of 1,000 kinds.
//! - `image.look` (extract): a vector of how the picture looks, and how alike it is to another's.
//! - `image.cutout` (extract): people, hair, clothes or everyday things cut out.
//! - `image.touch` (extract): the thing under a stroke cut out.
//! - `image.background` (derive): what is behind cut-outs cleared, blurred or painted over.
//! - `objects.follow` (extract): things cut out in every frame of a video, from being shown them once.
//!
//! Points, shapes and outlines: never who someone is, nor their age, gender, mood or any other trait (Fusion's
//! rule 6). The movements of a face are named after what moves (`jawOpen`), are off unless asked for, and are never
//! turned into a mood.

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_images::image::{DynamicImage, ImageFormat};
use fusion_images::masks::Mask;
use fusion_images::mediapipe::behind::{self, Behind};
use fusion_images::mediapipe::body::{self, Size};
use fusion_images::mediapipe::classes::{self, Classifier, Embedder};
use fusion_images::mediapipe::cutouts::{self, Scene, Stroke};
use fusion_images::mediapipe::face::{self, Range};
use fusion_images::mediapipe::track::{self, Followed, Frame, Shown};
use fusion_images::mediapipe::{hands, whole};
use serde_json::{Value, json};

use crate::bodies::{Look, counted, most, on_pictures, outputs};
use crate::image::{GROUP, first_frame, image_in, images, picture};
use crate::meta::blocking;
use crate::objects::{
    at_frame, certainty, each_frame, frames_in, frames_of, key_of, model_error, pictures_and_videos,
};

fn readers() -> [Reader; 8] {
    [
        hands_node(),
        face_boxes(),
        face_mesh(),
        pose3d(),
        whole_body(),
        classify(),
        cutout(),
        touch(),
    ]
}

/// What the step `id` does to one picture with these settings, and its model's name; None when it isn't one of these.
pub(crate) fn look_of(id: &str, params: &Value) -> Option<Result<(&'static str, Look), StepError>> {
    readers()
        .into_iter()
        .find(|r| r.spec.kind == id)
        .map(|r| (r.look)(params))
}

pub fn steps() -> Vec<Arc<dyn Step>> {
    let mut out: Vec<Arc<dyn Step>> = readers()
        .into_iter()
        .map(|n| Arc::new(n) as Arc<dyn Step>)
        .collect();
    out.push(Arc::new(LookStep::new()));
    out.push(Arc::new(Background::new()));
    out.push(Arc::new(Follow::new()));
    out
}

/// A node that reads pictures: its spec, what it keeps results as, and what it does with its settings.
struct Reader {
    spec: StepSpec,
    kind: &'static str,
    look: fn(&Value) -> Result<(&'static str, Look), StepError>,
}

#[async_trait::async_trait]
impl Step for Reader {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (model, look) = (self.look)(ctx.params)?;
        on_pictures(&ctx, &inputs, self.kind, model, look).await
    }
}

fn spec(id: &str, title: &str, doc: &str, gives: &str, params: Value) -> StepSpec {
    StepSpec::new(id, 1, Class::Cpu)
        .title(title)
        .doc(doc)
        .group(GROUP)
        .role(Role::Extract)
        .input(image_in().optional())
        .input(frames_in())
        .output(Port::new("detections", PortType::Detections).doc(gives))
        .params(json!({"type": "object", "properties": params}))
        .accepts(pictures_and_videos())
}

fn sure(default: f32) -> Value {
    json!({"type": "number", "minimum": 0.01, "maximum": 1, "default": default, "title": "At least this sure"})
}

/// The part of the picture a node looks at.
fn region() -> Value {
    json!({"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "title": "Only this part",
           "description": "Left, top, width and height, each from 0 to 1. Empty: the whole picture"})
}

/// The picture, or the part of it the settings name.
fn part<'a>(
    img: &'a DynamicImage,
    params: &Value,
) -> Result<std::borrow::Cow<'a, DynamicImage>, StepError> {
    let v: Vec<f64> = params["region"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect();
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    match v[..] {
        [] => Ok(std::borrow::Cow::Borrowed(img)),
        [x, y, pw, ph] if x >= 0.0 && y >= 0.0 && x + pw <= 1.001 && y + ph <= 1.001 && pw * w >= 1.0 && ph * h >= 1.0 => {
            Ok(std::borrow::Cow::Owned(img.crop_imm(
                (x * w) as u32,
                (y * h) as u32,
                (pw * w).round() as u32,
                (ph * h).round() as u32,
            )))
        }
        _ => Err(StepError::permanent(
            "The part to look at is four numbers from 0 to 1 that fit in the picture: left, top, width, height.",
        )
        .with_kind("params")),
    }
}

fn at_most(default: u64, title: &str) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 100, "default": default, "title": title})
}

fn text<'a>(params: &'a Value, name: &str) -> &'a str {
    params.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn yes(params: &Value, name: &str, default: bool) -> bool {
    params.get(name).and_then(Value::as_bool).unwrap_or(default)
}

/// "3 hands", "1 hand".
fn how_many(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

// ------------------------------------------------------------------------------------------------ hands, faces

fn hands_node() -> Reader {
    Reader {
        spec: spec(
            "image.hands",
            "Hands and gestures",
            "Finds each hand and puts 21 points on it (the wrist and four on each finger), in the picture and in \
             metres, says whether it is a left or a right hand, and names its gesture: closed fist, open palm, \
             pointing up, thumb down, thumb up, victory or I love you. Google's MediaPipe on this computer (its \
             model, 9 MB, downloads once). Kept as results and words, so \"thumb up\" finds the picture. Given a \
             video's keyframes, does the same on each, at its time.",
            "[{label: hand, confidence, box, side, gesture, points: {name: [x, y, z]}, points_metres}]",
            json!({
                "gestures": {"type": "boolean", "default": true, "title": "Name the gestures"},
                "only": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Only these gestures",
                         "description": "Such as thumb up, victory. Empty: all of them"},
                "never": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Never these gestures"},
                "gesture_confidence": {"type": "number", "minimum": 0, "maximum": 1, "default": 0,
                                       "title": "At least this sure of a gesture"},
                "min_confidence": sure(0.5),
                "max": at_most(10, "At most this many hands")
            }),
        ),
        kind: "hands",
        look: |params| {
            let (at, n) = (certainty(params, 0.5), most(params, 10));
            let gestures = yes(params, "gestures", true);
            let (only, never) = (names(params, "only"), names(params, "never"));
            let sure = params["gesture_confidence"].as_f64().unwrap_or(0.0) as f32;
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let mut found = hands::detect(img, at, n, gestures).map_err(model_error)?;
                for h in &mut found {
                    h.gesture = h
                        .gesture
                        .filter(|g| g.1 >= sure && wanted(hands::GESTURES[g.0], &only, &never));
                }
                let items = found
                    .iter()
                    .map(|h| h.item(img.width(), img.height()))
                    .collect();
                let shown = counted(
                    found
                        .iter()
                        .filter_map(|h| h.gesture)
                        .filter(|g| g.0 > 0)
                        .map(|g| hands::GESTURES[g.0].to_string()),
                );
                let mut words = String::new();
                if !found.is_empty() {
                    words = how_many(found.len(), "hand", "hands");
                    if !shown.is_empty() {
                        words = format!("{words}: {shown}");
                    }
                }
                Ok((items, words))
            });
            Ok((hands::MODEL_NAME, look))
        },
    }
}

fn range() -> Value {
    json!({"type": "string", "enum": ["short", "full", "full-sparse"], "default": "full",
           "title": "How far away",
           "x-names": {"short": "Near: selfies and calls, within 2 metres",
                        "full": "Near and far, within 5 metres",
                        "full-sparse": "Near and far, quicker"}})
}

fn face_boxes() -> Reader {
    Reader {
        spec: spec(
            "image.face_boxes",
            "Find faces (quick)",
            "Finds where the faces are, each with its box and six points (eyes, nose, mouth, ears), with Google's \
             BlazeFace on this computer (its model, 1 MB, downloads once). Quicker than Faces, which is the one that \
             can also match a face to a person: this one only says where a face is, never whose. Given a video's \
             keyframes, does the same on each, at its time.",
            "[{label: face, confidence, box, points: {name: [x, y]}}]",
            json!({
                "range": range(),
                "min_confidence": sure(0.5),
                "max": at_most(50, "At most this many faces")
            }),
        ),
        kind: "face_boxes",
        look: |params| {
            let range = Range::named(text(params, "range"));
            let (at, n) = (certainty(params, 0.5), most(params, 50));
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found = face::find(img, range, at, n).map_err(model_error)?;
                let items = found
                    .iter()
                    .map(|f| f.item(img.width(), img.height()))
                    .collect();
                Ok((items, String::new()))
            });
            Ok((range.model_name(), look))
        },
    }
}

fn face_mesh() -> Reader {
    Reader {
        spec: spec(
            "image.face_mesh",
            "Face mesh",
            "Puts 478 points on each face, in three dimensions, and says how the head is turned (up and down, left \
             and right, tilted) as angles and as the matrix that lays Google's standard face over it, for effects, \
             masks and avatars. When asked, also gives how far each of 51 parts of the face is moved (jawOpen, \
             eyeBlinkLeft...), for moving an avatar: those are shapes, not feelings, and Fusion never reads a mood \
             from them. Google's MediaPipe on this computer (its model, 4 MB, downloads once). Never says whose \
             face it is. Given a video's keyframes, does the same on each, at its time.",
            "[{label: face, confidence, box, head: {pitch, yaw, roll}, head_matrix, mesh: [[x, y, z]], movements}]",
            json!({
                "range": range(),
                "mesh": {"type": "boolean", "default": true, "title": "Keep the 478 points"},
                "movements": {"type": "boolean", "default": false, "title": "How far each part is moved"},
                "min_confidence": sure(0.5),
                "max": at_most(10, "At most this many faces")
            }),
        ),
        kind: "face_mesh",
        look: |params| {
            let range = Range::named(text(params, "range"));
            let (at, n) = (certainty(params, 0.5), most(params, 10));
            let (mesh, movements) = (yes(params, "mesh", true), yes(params, "movements", false));
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found = face::meshes(img, range, at, n, movements).map_err(model_error)?;
                let items = found
                    .iter()
                    .map(|f| f.item(img.width(), img.height(), mesh))
                    .collect();
                Ok((items, String::new()))
            });
            Ok((face::MODEL_NAME, look))
        },
    }
}

// ------------------------------------------------------------------------------------------------ bodies

fn size() -> Value {
    json!({"type": "string", "enum": ["lite", "full", "heavy"], "default": "full", "title": "Model",
           "x-names": {"lite": "Lite (quickest, 6 MB)", "full": "Full (9 MB)", "heavy": "Heavy (surest, 31 MB)"}})
}

fn pose3d() -> Reader {
    Reader {
        spec: spec(
            "image.pose3d",
            "Body pose in 3D",
            "Finds each person and puts 33 points on their body, down to the fingers, heels and toes, each with how \
             likely it is to be in sight, and the same points in metres around the hips, so the angle of a knee or \
             the length of a step can be worked out. When asked, also cuts each person out. Google's MediaPipe on \
             this computer (its model downloads once). Body pose gives 17 points and copes better with a crowd. \
             Says where a body's parts are, never who it is or anything about them. Given a video's keyframes, does \
             the same on each, at its time.",
            "[{label: person, confidence, box, points: {name: [x, y, in sight]}, points_metres: {name: [x, y, z]}, \
             area, mask}]",
            json!({
                "size": size(),
                "masks": {"type": "boolean", "default": false, "title": "Cut each person out"},
                "min_confidence": sure(0.5),
                "max": at_most(5, "At most this many people")
            }),
        ),
        kind: "pose3d",
        look: |params| {
            let size = Size::named(text(params, "size"));
            let (at, n) = (certainty(params, 0.5), most(params, 5));
            let masks = yes(params, "masks", false);
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found = body::detect(img, size, at, n, masks).map_err(model_error)?;
                let items = found
                    .iter()
                    .map(|b| b.item(img.width(), img.height(), at))
                    .collect();
                Ok((items, String::new()))
            });
            Ok((size.model_name(), look))
        },
    }
}

fn whole_body() -> Reader {
    Reader {
        spec: spec(
            "image.whole_body",
            "Whole body",
            "Each person's body (33 points), both hands (21 points each and the gesture) and face (478 points and \
             how the head is turned) together, as one result per person, for reading sign language, exercise or how \
             a tool is held. Google's MediaPipe on this computer (its models, 22 MB, download once); it finds \
             everyone in the picture. Never says who anyone is or how they feel. Given a video's keyframes, does the \
             same on each, at its time.",
            "[{label: person, confidence, box, points, points_metres, left_hand, right_hand, face}]",
            json!({
                "size": size(),
                "mesh": {"type": "boolean", "default": false, "title": "Keep the face's 478 points"},
                "masks": {"type": "boolean", "default": false, "title": "Cut each person out"},
                "min_confidence": sure(0.5),
                "max": at_most(5, "At most this many people")
            }),
        ),
        kind: "whole_body",
        look: |params| {
            let what = whole::Look {
                size: Size::named(text(params, "size")),
                at: certainty(params, 0.5),
                most: most(params, 5),
                masks: yes(params, "masks", false),
                gestures: true,
            };
            let mesh = yes(params, "mesh", false);
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found = whole::detect(img, what).map_err(model_error)?;
                let items = found
                    .iter()
                    .map(|p| p.item(img.width(), img.height(), what.at, mesh))
                    .collect();
                Ok((items, String::new()))
            });
            Ok((whole::MODEL_NAME, look))
        },
    }
}

// ------------------------------------------------------------------------------------------------ classes

fn classify() -> Reader {
    Reader {
        spec: spec(
            "image.classify",
            "What kind of thing",
            "Says what the picture is of, from ImageNet's 1,000 kinds (cheeseburger, violin, golden retriever, \
             lighthouse...), each with how likely it is. For a picture of one thing; Objects finds several and where \
             they are. Google's EfficientNet-Lite on this computer (its model, 19 MB, downloads once). Kept as \
             results and words, so \"violin\" finds the picture. Given a video's keyframes, does the same on each, \
             at its time.",
            "[{label, confidence}]",
            json!({
                "model": {"type": "string", "enum": ["lite0", "lite2"], "default": "lite0", "title": "Model",
                          "x-names": {"lite0": "Lite0 (quickest, 19 MB)", "lite2": "Lite2 (surer, 24 MB)"}},
                "min_confidence": sure(0.2),
                "max": at_most(3, "At most this many kinds"),
                "only": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Only these kinds",
                         "description": "Empty: all of them"},
                "never": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Never these kinds"},
                "region": region()
            }),
        ),
        kind: "classes",
        look: |params| {
            let model = Classifier::named(text(params, "model"));
            let (at, n) = (certainty(params, 0.2), most(params, 3));
            let (only, never) = (names(params, "only"), names(params, "never"));
            let params = params.clone();
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let img = part(img, &params)?;
                let mut found = classes::classify(&img, model, at, 1000).map_err(model_error)?;
                found.retain(|(l, _)| wanted(l, &only, &never));
                found.truncate(n);
                let items = found
                    .iter()
                    .map(|(l, s)| json!({"label": l, "confidence": r4(*s)}))
                    .collect();
                let words: Vec<&str> = found.iter().map(|(l, _)| *l).collect();
                Ok((items, words.join(", ")))
            });
            Ok((model.model_name(), look))
        },
    }
}

/// A list of labels in the settings, lower case.
pub(crate) fn names(params: &Value, name: &str) -> Vec<String> {
    params
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether a label is among those asked for and not among those ruled out.
pub(crate) fn wanted(label: &str, only: &[String], never: &[String]) -> bool {
    let label = label.to_lowercase();
    (only.is_empty() || only.contains(&label)) && !never.contains(&label)
}

fn r4(v: f32) -> f64 {
    (f64::from(v) * 10_000.0).round() / 10_000.0
}

/// `image.look`: how a picture looks, as a vector.
struct LookStep {
    spec: StepSpec,
}

impl LookStep {
    fn new() -> LookStep {
        LookStep {
            spec: StepSpec::new("image.look", 1, Class::Cpu)
                .title("How alike two pictures look")
                .doc(
                    "Turns the picture into a vector of how it looks with Google's MobileNetV3 on this computer (its \
                     model, 4 MB, downloads once) and, given another picture's vector, says how alike the two look, \
                     from 0 to 1: the same thing photographed again is near 1. Wire one of these into the other's \
                     \"compare with\". What it shows (CLIP) is the one that finds pictures by words.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .input(
                    Port::new("with", PortType::Embedding)
                        .optional()
                        .doc("compare with: another picture's vector, from the same model"),
                )
                .output(Port::new("embedding", PortType::Embedding).doc("the vector, of length 1"))
                .output(
                    Port::new("alike", PortType::Json)
                        .doc("how alike the two look, 0 to 1 (nothing when there is nothing to compare with)"),
                )
                .params(json!({
                    "type": "object",
                    "properties": {
                        "model": {"type": "string", "enum": ["small", "large"], "default": "small", "title": "Model",
                                  "x-names": {"small": "Small (quickest, 4 MB)", "large": "Large (surer, 11 MB)"}},
                        "region": region()
                    }
                }))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for LookStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let model = Embedder::named(text(ctx.params, "model"));
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let params = ctx.params.clone();
        let v = blocking(&ctx, move || {
            classes::embed(part(&img, &params)?.as_ref(), model).map_err(model_error)
        })
        .await?;
        let with: Vec<f32> = inputs
            .get("with")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_f64().map(|x| x as f32))
            .collect();
        let alike = match with.len() {
            0 => Value::Null,
            n if n == v.len() => {
                let long = with.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
                let dot: f32 = with.iter().zip(&v).map(|(a, b)| a * b).sum();
                json!(r4((dot / long).clamp(0.0, 1.0)))
            }
            n => {
                return Err(StepError::permanent(format!(
                    "the vector to compare with has {n} numbers and this model's have {}: make both with the same \
                     model",
                    v.len()
                )));
            }
        };
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "look".into(),
            key: key_of(&inputs),
            data: Some(json!({"vector": v, "model": model.model_name()})),
            ..NewDerivative::default()
        });
        Ok(out.value("embedding", json!(v)).value("alike", alike))
    }
}

// ------------------------------------------------------------------------------------------------ cut-outs

fn cut_words(found: &[Mask]) -> String {
    if found.is_empty() {
        return String::new();
    }
    format!(
        "cut out: {}",
        counted(found.iter().map(|m| m.label.clone()))
    )
}

const MASKS: &str = "[{label, confidence, box, area, mask: {size: [h, w], counts}}]";

fn cutout() -> Reader {
    Reader {
        spec: spec(
            "image.cutout",
            "Cut out people and things",
            "Cuts out everyone from what is behind them; or hair, skin, clothes and accessories each on its own; or \
             hair alone; or twenty everyday things (cars, cats, chairs, sofas...). Quick: Google's MediaPipe and \
             DeepLab on this computer (each model, under 17 MB, downloads once). Wire it into Change the background \
             to clear, blur or paint what is behind. Says where things are, never who anyone is. Given a video's \
             keyframes, does the same on each, at its time.",
            MASKS,
            json!({
                "what": {"type": "string", "enum": ["people", "people-wide", "parts", "hair", "things"],
                         "default": "people", "title": "What",
                         "x-names": {"people": "People", "people-wide": "People, in a wide picture (quicker)",
                                      "parts": "Hair, skin, clothes and accessories", "hair": "Hair",
                                      "things": "Twenty everyday things"}},
                "min_area": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.001,
                             "title": "Leave out what is smaller than", "description": "A share of the picture"}
            }),
        ),
        kind: "cutouts",
        look: |params| {
            let what = Scene::named(text(params, "what"));
            let least = params
                .get("min_area")
                .and_then(Value::as_f64)
                .unwrap_or(0.001) as f32;
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found = cutouts::scene(img, what, least).map_err(model_error)?;
                Ok((found.iter().map(Mask::item).collect(), cut_words(&found)))
            });
            Ok((what.model_name(), look))
        },
    }
}

fn place(v: &Value) -> Option<(f32, f32)> {
    let one = |i: usize| Some(v.get(i)?.as_f64()?.clamp(0.0, 1.0) as f32);
    Some((one(0)?, one(1)?))
}

/// The strokes in a node's settings: `{on, places: [[x, y], ...]}` each.
pub fn strokes(v: Option<&Value>) -> Vec<Stroke> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let places: Vec<(f32, f32)> = s
                .get("places")?
                .as_array()?
                .iter()
                .filter_map(place)
                .collect();
            (!places.is_empty()).then(|| Stroke {
                on: s.get("on").and_then(Value::as_bool).unwrap_or(true),
                places,
            })
        })
        .collect()
}

fn touch() -> Reader {
    Reader {
        spec: spec(
            "image.touch",
            "Cut out what I mark",
            "Cuts out the thing under a stroke or a dot, whatever it is; a second stroke, on what isn't the thing, \
             takes that part away. Google's MagicTouch on this computer (its model, 31 MB, downloads once). The \
             strokes are places on the picture from 0 to 1, across and down. On a picture's page, Cut out does the \
             same by drawing. Given a video's keyframes, uses the same strokes on each; Follow things keeps to one \
             thing as it moves.",
            MASKS,
            json!({
                "strokes": {"type": "array", "title": "Strokes",
                            "default": [{"on": true, "places": [[0.5, 0.5]]}],
                            "description": "Each: on (true: on the thing, false: not part of it) and its places",
                            "items": {"type": "object", "properties": {
                                "on": {"type": "boolean", "default": true, "title": "On the thing"},
                                "places": {"type": "array", "title": "Places", "minItems": 1, "items": {
                                    "type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}}
                            }, "required": ["places"]}},
                "label": {"type": "string", "default": "thing", "title": "Call it"}
            }),
        ),
        kind: "cutouts",
        look: |params| {
            let strokes = strokes(params.get("strokes"));
            if !strokes.iter().any(|s| s.on) {
                return Err(StepError::permanent(
                    "Mark the thing to cut out: add a stroke with at least one place on it.",
                ));
            }
            let label = match text(params, "label").trim() {
                "" => "thing".to_string(),
                l => l.to_string(),
            };
            let look = Arc::new(move |img: &DynamicImage, _: &str| {
                let found: Vec<Mask> = cutouts::touched(img, &strokes, &label)
                    .map_err(model_error)?
                    .into_iter()
                    .collect();
                Ok((found.iter().map(Mask::item).collect(), cut_words(&found)))
            });
            Ok((cutouts::TOUCH_NAME, look))
        },
    }
}

/// `image.background`: what is behind the cut-outs changed.
struct Background {
    spec: StepSpec,
}

impl Background {
    fn new() -> Background {
        Background {
            spec: StepSpec::new("image.background", 1, Class::Cpu)
                .title("Change the background")
                .doc(
                    "Clears, blurs or paints over everything but the cut-outs it is given (from Cut out people and \
                     things, Cut out what I mark or Segment Anything), as a copy: the picture itself is never \
                     changed. Cleared, the copy is a PNG with nothing behind.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in())
                .input(
                    Port::new("cutouts", PortType::Detections)
                        .doc("what to keep: the detections of a node that cuts out"),
                )
                .output(Port::new("image", PortType::Image).doc("the picture with its background changed"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "to": {"type": "string", "enum": ["clear", "blur", "colour"], "default": "clear",
                               "title": "Background",
                               "x-names": {"clear": "Nothing (see-through)", "blur": "Blurred", "colour": "One colour"}},
                        "blur": {"type": "number", "minimum": 0.1, "maximum": 20, "default": 2,
                                 "title": "How blurred (% of the shorter side)"},
                        "colour": {"type": "string", "default": "#ffffff", "title": "Colour",
                                   "description": "As #rrggbb"}
                    }
                }))
                .accepts(images()),
        }
    }
}

fn colour(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let one = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([one(0)?, one(2)?, one(4)?])
}

#[async_trait::async_trait]
impl Step for Background {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let to = match text(ctx.params, "to") {
            "blur" => Behind::Blur(
                ctx.params
                    .get("blur")
                    .and_then(Value::as_f64)
                    .unwrap_or(2.0) as f32
                    / 100.0,
            ),
            "colour" => {
                let given = match text(ctx.params, "colour") {
                    "" => "#ffffff",
                    c => c,
                };
                Behind::Colour(colour(given).ok_or_else(|| {
                    StepError::permanent(format!("{given} isn't a colour: write it as #rrggbb"))
                })?)
            }
            _ => Behind::Clear,
        };
        let key = key_of(&inputs);
        let masks: Vec<Mask> = inputs
            .get("cutouts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Mask::read)
            .collect();
        if masks.is_empty() {
            // nothing was cut out: there's no telling what is background
            return Ok(StepOutputs::default().value("image", Value::Null));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let file = ctx.work_dir.join("background.png");
        let made = file.clone();
        blocking(&ctx, move || {
            if let Some(d) = made.parent() {
                std::fs::create_dir_all(d)
                    .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            }
            DynamicImage::ImageRgba8(behind::change(&img, &masks, to))
                .save_with_format(&made, ImageFormat::Png)
                .map_err(|e| StepError::transient(format!("the picture: {e}")))
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "background".into(),
            key: key.clone(),
            mime: Some("image/png".into()),
            file: Some(file),
            ..NewDerivative::default()
        });
        Ok(out.value(
            "image",
            json!({"derivative": {"kind": "background", "key": key}}),
        ))
    }
}

// ------------------------------------------------------------------------------------------------ objects.follow

/// `objects.follow`: things cut out in every frame, from being shown them once.
struct Follow {
    spec: StepSpec,
}

impl Follow {
    fn new() -> Follow {
        Follow {
            spec: StepSpec::new("objects.follow", 1, Class::Cpu)
                .title("Follow things")
                .doc(
                    "Follows things through a video's frames: shown a thing once, by its box or cut-out (from \
                     Objects, Find in picture or a cut-out node on the same frames) or by a place on the first \
                     frame, it cuts the same thing out of every frame after, and says when it goes out of sight and \
                     comes back. A thing found later is followed from there. EdgeTAM on this computer (its model, 37 \
                     MB, downloads once), about a second a frame. Works best on frames close together (Frames every \
                     second or less). It follows a shape and never says who a person is.",
                )
                .group("take-in/video")
                .role(Role::Extract)
                .input(Port::new("frames", PortType::FrameSet).doc("the video's frames, in order"))
                .input(
                    Port::new("objects", PortType::Detections)
                        .optional()
                        .doc("what to follow: boxes or cut-outs found on these frames (with their key)"),
                )
                .output(Port::new("detections", PortType::Detections).doc(
                    "[{id, label, confidence, box, area, mask, key, t}]: each thing in each frame it is in",
                ))
                .output(Port::new("tracks", PortType::Json).doc("[{id, label, start, end, frames, boxes}]"))
                .output(Port::new("facts", PortType::Facts).doc("tracks: {label: how many}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "places": {"type": "array", "default": [], "title": "Places on it, in the first frame",
                                   "description": "[[x, y], ...] from 0 to 1, when nothing is wired in",
                                   "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}},
                        "label": {"type": "string", "default": "thing", "title": "Call it"},
                        "only": {"type": "array", "items": {"type": "string"}, "default": [],
                                 "title": "Follow only these kinds", "description": "Empty: everything wired in"},
                        "max": {"type": "integer", "minimum": 1, "maximum": 20, "default": 5,
                                "title": "At most this many things"}
                    }
                }))
                .accepts(crate::clips::videos()),
        }
    }
}

/// A thing given to follow: the frame it was found on, its label and how it was shown.
struct Given {
    key: String,
    label: String,
    bbox: [f32; 4],
    mask: Option<Mask>,
}

fn given(v: Option<&Value>, only: &[String]) -> Vec<Given> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let b = i.get("box")?.as_array()?;
            let mut bbox = [0.0; 4];
            for (to, from) in bbox.iter_mut().zip(b) {
                *to = from.as_f64()? as f32;
            }
            let label = i.get("label").and_then(Value::as_str).unwrap_or("thing");
            wanted(label, only, &[]).then(|| Given {
                key: i
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                label: label.into(),
                bbox,
                mask: Mask::read(i),
            })
        })
        .collect()
}

fn overlap(a: [f32; 4], b: [f32; 4]) -> f32 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    let both = w.max(0.0) * h.max(0.0);
    both / (a[2] * a[3] + b[2] * b[3] - both).max(1e-9)
}

/// One thing followed: its label, and where it was in each frame it was in.
struct Trail {
    label: String,
    thing: Followed,
    seen: Vec<(Option<f64>, [f32; 4])>,
}

#[async_trait::async_trait]
impl Step for Follow {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let mut pictures = match frames_of(&inputs) {
            Some(frames) => crate::vision::keyframes(&ctx, &frames)?,
            None => Vec::new(),
        };
        pictures.sort_by(|a, b| a.t.unwrap_or_default().total_cmp(&b.t.unwrap_or_default()));
        let only = names(ctx.params, "only");
        let things = given(inputs.get("objects"), &only);
        let places: Vec<(f32, f32)> = ctx
            .params
            .get("places")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(place)
            .collect();
        if things.is_empty() && places.is_empty() && !inputs.contains_key("objects") {
            return Err(StepError::permanent(
                "Say what to follow: wire in the objects found on these frames, or set a place on the thing in the \
                 first frame.",
            ));
        }
        let label = match text(ctx.params, "label").trim() {
            "" => "thing".to_string(),
            l => l.to_string(),
        };
        let n = most(ctx.params, 5).min(20);
        let cancel = ctx.cancel.clone();
        let (frames, trails) = blocking(&ctx, move || {
            let mut trails: Vec<Trail> = Vec::new();
            let mut frames = Vec::new();
            let mut first = true;
            for p in pictures {
                let key = p.key.clone();
                let t = p.t;
                let read = each_frame(vec![p], &cancel, |img| {
                    look_at(
                        img,
                        &key,
                        t,
                        &things,
                        first.then_some((&places[..], &label)),
                        n,
                        &mut trails,
                    )
                })?;
                first = first && read.is_empty();
                frames.extend(read);
            }
            Ok((frames, trails))
        })
        .await?;
        (ctx.progress)(1.0);
        let mut out = StepOutputs::default();
        let mut all = Vec::new();
        for (p, found, _, _) in frames {
            let items: Vec<Value> = found
                .iter()
                .map(|(id, m): &(usize, Mask)| {
                    let mut i = m.item();
                    i["id"] = json!(id + 1);
                    i
                })
                .collect();
            at_frame(
                &mut out,
                outputs("followed", &p.key, track::MODEL_NAME, &items, ""),
                &p,
            );
            for mut i in items {
                i["key"] = json!(p.key);
                i["t"] = json!(p.t);
                all.push(i);
            }
        }
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let mut listed = Vec::new();
        for (i, t) in trails.iter().enumerate() {
            *counts.entry(t.label.clone()).or_default() += 1;
            let boxes: Vec<Value> = t
                .seen
                .iter()
                .map(|(t, b)| json!({"t": t, "box": b.map(r4)}))
                .collect();
            listed.push(json!({
                "id": i + 1,
                "label": t.label,
                "start": t.seen.first().and_then(|s| s.0),
                "end": t.seen.last().and_then(|s| s.0),
                "frames": t.seen.len(),
                "boxes": boxes,
            }));
        }
        if !listed.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "tracks".into(),
                key: "followed".into(),
                data: Some(json!({"items": listed, "model": track::MODEL_NAME})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "tracks".into(),
                text: format!(
                    "followed: {}",
                    counted(trails.iter().map(|t| t.label.clone()))
                ),
                derivative: Some("tracks:followed".into()),
                ..NewText::default()
            });
        }
        let facts = json!({"tracks": counts});
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("detections", Value::Array(all))
            .value("tracks", Value::Array(listed))
            .value("facts", facts))
    }
}

/// One frame: each thing already followed looked for, then those given on this frame that aren't one of them started.
fn look_at(
    img: &DynamicImage,
    key: &str,
    t: Option<f64>,
    things: &[Given],
    shown: Option<(&[(f32, f32)], &String)>,
    most: usize,
    trails: &mut Vec<Trail>,
) -> Result<Vec<(usize, Mask)>, StepError> {
    let here: Vec<&Given> = things.iter().filter(|g| g.key == key).collect();
    let places = shown.filter(|(p, _)| things.is_empty() && !p.is_empty());
    if trails.is_empty() && here.is_empty() && places.is_none() {
        return Ok(Vec::new());
    }
    let (w, h) = (img.width() as f32, img.height() as f32);
    let frame = Frame::see(img).map_err(model_error)?;
    let mut found: Vec<(usize, Mask)> = Vec::new();
    for (i, trail) in trails.iter_mut().enumerate() {
        if let Some(mut m) = trail.thing.next(&frame).map_err(model_error)? {
            m.label.clone_from(&trail.label);
            trail.seen.push((t, m.bbox));
            found.push((i, m));
        }
    }
    let mut new: Vec<(Shown, &str)> = here
        .iter()
        .filter(|g| !found.iter().any(|(_, m)| overlap(m.bbox, g.bbox) > 0.5))
        .map(|g| {
            let [x, y, bw, bh] = g.bbox;
            let shown = match &g.mask {
                Some(m) => Shown::Mask(m.clone()),
                None => Shown::Box(x * w, y * h, bw * w, bh * h),
            };
            (shown, g.label.as_str())
        })
        .collect();
    if let Some((places, label)) = places {
        let on = places.iter().map(|p| (p.0 * w, p.1 * h, true)).collect();
        new.push((Shown::Places(on), label));
    }
    for (shown, label) in new {
        if trails.len() >= most {
            break;
        }
        if let Some((thing, m)) = Followed::start(&frame, &shown, label).map_err(model_error)? {
            // (two boxes given for one thing: the cut-outs say so)
            if found.iter().any(|(_, o)| overlap(o.bbox, m.bbox) > 0.8) {
                continue;
            }
            trails.push(Trail {
                label: label.to_string(),
                thing,
                seen: vec![(t, m.bbox)],
            });
            found.push((trails.len() - 1, m));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_strokes_and_labels_are_read_from_the_settings() {
        assert_eq!(colour("#0a10ff"), Some([10, 16, 255]));
        assert_eq!(colour("red"), None);
        let s = strokes(Some(&json!([
            {"places": [[0.2, 1.5], [0.3, 0.4]]},
            {"on": false, "places": [[0.9, 0.9]]},
            {"on": true, "places": []}
        ])));
        assert_eq!(s.len(), 2);
        assert_eq!(
            (s[0].on, s[0].places[0], s[1].on),
            (true, (0.2, 1.0), false)
        );
        let only = names(&json!({"only": [" Dog ", ""]}), "only");
        assert!(wanted("dog", &only, &[]) && !wanted("cat", &only, &[]));
        assert!(!wanted("dog", &[], &only));
    }

    #[test]
    fn a_things_cut_out_comes_back_from_its_result() {
        let rows: Vec<bool> = (0..50).map(|i| i % 10 > 6).collect();
        let m = Mask::of("cup", 0.5, &rows, (10, 5)).unwrap();
        let back = Mask::read(&m.item()).unwrap();
        assert_eq!((back.decode(), back.label.as_str()), (rows, "cup"));
        let mut broken = m.item();
        broken["mask"]["counts"] = json!([3]);
        assert!(Mask::read(&broken).is_none());
        let g = given(
            Some(&json!([m.item(), {"label": "dog", "box": [0, 0, 0.5, 0.5], "key": "t=1"}])),
            &[],
        );
        assert!(g[0].mask.is_some() && g[1].mask.is_none() && g[1].key == "t=1");
        assert!((overlap([0.0, 0.0, 0.5, 1.0], [0.25, 0.0, 0.5, 1.0]) - 1.0 / 3.0).abs() < 1e-6);
    }
}
