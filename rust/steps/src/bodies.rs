//! Bodies, gaze and cut-outs (ADR-088), three atomic nodes on pictures and on a video's keyframes, every model on
//! this computer (downloaded once, pinned by checksum):
//!
//! - `image.pose` (extract): 17 points on each person (nose, eyes, shoulders, elbows, wrists, hips, knees, ankles)
//!   with ViTPose (87 MB) on YOLOX's people: a `pose` derivative of items with each person's box and points.
//! - `image.gaze` (extract): where each face looks (MobileGaze, 5 MB, on YuNet's faces): at the camera, left, right,
//!   up, down or away, the angles, and which other face it looks at: a `gaze` derivative and the words.
//! - `image.masks` (extract): the exact outline of each thing (Segment Anything as SlimSAM, 14 MB): of the objects
//!   it is given (Objects' or Find in picture's detections), of points named in its settings, or of the objects
//!   YOLOX finds when given neither: a `masks` derivative of items with COCO run-length masks.
//!
//! Where a body's parts are and where a face looks: never who someone is, nor their age, gender, mood or any other
//! trait (Fusion's rule 6).

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_images::image::DynamicImage;
use fusion_images::masks::{self, Prompt};
use fusion_images::{gaze, objects, pose};
use serde_json::{Value, json};

use crate::image::{GROUP, first_frame, image_in, picture};
use crate::meta::blocking;
use crate::objects::{
    at_frame, certainty, each_frame, frames_in, frames_of, key_of, model_error, pictures_and_videos,
};
use crate::vision::Picture;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(PoseStep::new()),
        Arc::new(GazeStep::new()),
        Arc::new(MasksStep::new()),
    ]
}

/// A derivative of `kind` holding the items, and the words, under the picture's key.
pub(crate) fn outputs(
    kind: &str,
    key: &str,
    model: &str,
    items: &[Value],
    words: &str,
) -> StepOutputs {
    let mut out = StepOutputs::default();
    if items.is_empty() {
        return out;
    }
    out.derivatives.push(NewDerivative {
        kind: kind.into(),
        key: key.to_string(),
        data: Some(json!({"items": items, "model": model})),
        ..NewDerivative::default()
    });
    if !words.is_empty() {
        out.texts.push(NewText {
            kind: kind.into(),
            text: words.to_string(),
            derivative: Some(format!("{kind}:{key}")),
            ..NewText::default()
        });
    }
    out
}

/// A keyframe, what a model found on it (items and searchable words), and its size.
type Read = (Picture, (Vec<Value>, String), u32, u32);

/// What a node does to one picture: its items and searchable words.
pub(crate) type Look =
    Arc<dyn Fn(&DynamicImage, &str) -> Result<(Vec<Value>, String), StepError> + Send + Sync>;

/// Each keyframe's results at its time and under it, and every item in `detections` with its key and time.
fn frames_outputs(kind: &str, model: &str, read: Vec<Read>) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    for (p, (items, words), _, _) in read {
        let one = outputs(kind, &p.key, model, &items, &words);
        at_frame(&mut out, one, &p);
        for mut i in items {
            if let Some(o) = i.as_object_mut() {
                o.insert("key".into(), json!(p.key));
                o.insert("t".into(), json!(p.t));
            }
            all.push(i);
        }
    }
    out.value("detections", Value::Array(all))
}

/// "label ×n" for each label, most first.
pub(crate) fn counted(labels: impl Iterator<Item = String>) -> String {
    let mut by: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for l in labels {
        *by.entry(l).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = by.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.into_iter()
        .map(|(l, n)| if n > 1 { format!("{l} ×{n}") } else { l })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn most(params: &Value, default: u64) -> usize {
    params
        .get("max")
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, 100) as usize
}

/// Runs `look` on a picture, or on each keyframe given on `frames` (a video given none has nothing to look at).
pub(crate) async fn on_pictures(
    ctx: &StepCtx<'_>,
    inputs: &Inputs,
    kind: &'static str,
    model: &'static str,
    look: Look,
) -> Result<StepOutputs, StepError> {
    if let Some(frames) = frames_of(inputs) {
        let pictures = crate::vision::keyframes(ctx, &frames)?;
        let cancel = ctx.cancel.clone();
        let read = blocking(ctx, move || {
            let mut out = Vec::new();
            for p in pictures {
                let key = p.key.clone();
                let mut one = each_frame(vec![p], &cancel, |img| look(img, &key))?;
                out.append(&mut one);
            }
            Ok(out)
        })
        .await?;
        (ctx.progress)(1.0);
        return Ok(frames_outputs(kind, model, read));
    }
    if ctx.resource.kind == "video" {
        return Ok(frames_outputs(kind, model, Vec::new()));
    }
    let key = key_of(inputs);
    let path = picture(ctx, inputs)?;
    let img = first_frame(ctx, path).await?;
    let k = key.clone();
    let (items, words) = blocking(ctx, move || look(&img, &k)).await?;
    Ok(outputs(kind, &key, model, &items, &words).value("detections", Value::Array(items)))
}

// ------------------------------------------------------------------------------------------------ image.pose

/// `image.pose`: each person's body pose.
pub struct PoseStep {
    spec: StepSpec,
}

impl PoseStep {
    fn new() -> PoseStep {
        PoseStep {
            spec: StepSpec::new("image.pose", 1, Class::Cpu)
                .title("Body pose")
                .doc(
                    "Finds each person in the picture (YOLOX) and puts 17 points on their body: nose, eyes, ears, \
                     shoulders, elbows, wrists, hips, knees and ankles (ViTPose on this computer; its model, 87 MB, \
                     downloads once). Left and right are the person's own. Kept as results, so a flow can tell \
                     raised hands or who is standing at the whiteboard. Given a video's keyframes, does the same on \
                     each, at its time. Says where a body's parts are, never who it is or anything about them.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(Port::new("detections", PortType::Detections).doc(
                    "[{label: person, confidence, box, points: {name: [x, y, confidence]}}]",
                ))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_confidence": {"type": "number", "minimum": 0.01, "maximum": 1,
                                           "default": pose::PERSON_AT, "title": "People at least this sure"},
                        "max": {"type": "integer", "minimum": 1, "maximum": 100, "default": 10,
                                "title": "At most this many people (the biggest)"}
                    }
                }))
                .accepts(pictures_and_videos()),
        }
    }
}

#[async_trait::async_trait]
impl Step for PoseStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let at = certainty(ctx.params, pose::PERSON_AT);
        let n = most(ctx.params, 10);
        let look = Arc::new(move |img: &DynamicImage, _: &str| {
            let (w, h) = (img.width(), img.height());
            let bodies = pose::detect(img, at, n).map_err(model_error)?;
            let items: Vec<Value> = bodies.iter().map(|b| b.item(w, h)).collect();
            let words = if bodies.is_empty() {
                String::new()
            } else {
                format!(
                    "body pose: {} {}",
                    bodies.len(),
                    if bodies.len() == 1 {
                        "person"
                    } else {
                        "people"
                    }
                )
            };
            Ok((items, words))
        });
        on_pictures(&ctx, &inputs, "pose", pose::MODEL_NAME, look).await
    }
}

// ------------------------------------------------------------------------------------------------ image.gaze

/// `image.gaze`: where each face looks.
pub struct GazeStep {
    spec: StepSpec,
}

impl GazeStep {
    fn new() -> GazeStep {
        GazeStep {
            spec: StepSpec::new("image.gaze", 1, Class::Cpu)
                .title("Where they look")
                .doc(
                    "Finds each face (YuNet) and where it is looking (MobileGaze on this computer; its model, 5 MB, \
                     downloads once): at the camera, left, right, up, down or away, as angles and words, and which \
                     other face in the picture it looks at, so a meeting's keyframes show who looks at whom. Left \
                     and right are the picture's. Kept as results and words (\"at the camera\"). Given a video's \
                     keyframes, does the same on each, at its time. Only the direction of a look: never who the \
                     person is, nor how they feel.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .output(Port::new("detections", PortType::Detections).doc(
                    "[{label (at the camera, left, up right...), confidence, box, yaw, pitch, direction, at_camera, \
                     looks_at}]",
                ))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "max": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20,
                                "title": "At most this many faces (the surest)"}
                    }
                }))
                .accepts(pictures_and_videos()),
        }
    }
}

#[async_trait::async_trait]
impl Step for GazeStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let n = most(ctx.params, 20);
        let look = Arc::new(move |img: &DynamicImage, _: &str| {
            let (w, h) = (img.width(), img.height());
            let looks = gaze::detect(img, n).map_err(model_error)?;
            let items: Vec<Value> = looks.iter().map(|l| l.item(w, h)).collect();
            let mut words = counted(looks.iter().map(|l| format!("looking {}", l.label())));
            let at_each_other = looks.iter().filter(|l| l.at.is_some()).count();
            if at_each_other > 0 {
                words.push_str(&format!(", {at_each_other} looking at someone"));
            }
            Ok((items, words))
        });
        on_pictures(&ctx, &inputs, "gaze", gaze::MODEL_NAME, look).await
    }
}

// ------------------------------------------------------------------------------------------------ image.masks

/// `image.masks`: cut-outs of what is in the picture.
pub struct MasksStep {
    spec: StepSpec,
}

impl MasksStep {
    fn new() -> MasksStep {
        MasksStep {
            spec: StepSpec::new("image.masks", 1, Class::Cpu)
                .title("Cut out (Segment Anything)")
                .doc(
                    "Draws the exact outline of each thing in the picture with Segment Anything (SlimSAM on this \
                     computer; its models, 14 MB, download once): of the objects wired in from Objects or Find in \
                     picture, of the points in its settings, or else of the everyday objects it finds itself \
                     (YOLOX). Each mask is kept as a result with its box, its share of the picture and the mask \
                     itself (COCO run lengths), ready for a dataset or Export boxes. Given a video's keyframes, \
                     does the same on each. Reading a picture takes a few seconds, so it is in no automatic \
                     workflow.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(frames_in())
                .input(
                    Port::new("objects", PortType::Detections)
                        .optional()
                        .doc("what to cut out: boxes from Objects or Find in picture (for keyframes: with their key)"),
                )
                .output(Port::new("detections", PortType::Detections).doc(
                    "[{label, confidence, box, area, mask: {size: [h, w], counts}}]",
                ))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "points": {"type": "array", "default": [], "title": "Points to cut out",
                                   "description": "[[x, y], ...] as shares of the picture's width and height (0 to 1)",
                                   "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}},
                        "min_confidence": {"type": "number", "minimum": 0.01, "maximum": 1,
                                           "default": objects::DETECT_AT,
                                           "title": "Objects it finds itself, at least this sure"},
                        "max": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20,
                                "title": "At most this many cut-outs a picture"}
                    }
                }))
                .accepts(pictures_and_videos()),
        }
    }
}

/// The prompts for one picture (`w` × `h`): the boxes given for it (`key`), else the points, else none (None: find
/// objects).
pub fn prompts_for(
    given: &[Value],
    points: &[(f32, f32)],
    key: &str,
    w: u32,
    h: u32,
) -> Option<Vec<Prompt>> {
    let (wf, hf) = (w as f32, h as f32);
    let boxes: Vec<Prompt> = given
        .iter()
        .filter(|i| {
            i.get("key")
                .and_then(Value::as_str)
                .is_none_or(|k| k == key)
        })
        .filter_map(|i| {
            let b = i.get("box")?.as_array()?;
            let v: Vec<f32> = b
                .iter()
                .filter_map(|x| x.as_f64().map(|x| x as f32))
                .collect();
            if v.len() != 4 {
                return None;
            }
            let label = i.get("label").and_then(Value::as_str).unwrap_or("thing");
            Some(Prompt::of_box(
                label,
                v[0] * wf,
                v[1] * hf,
                v[2] * wf,
                v[3] * hf,
            ))
        })
        .collect();
    if !boxes.is_empty() {
        return Some(boxes);
    }
    if !points.is_empty() {
        return Some(
            points
                .iter()
                .map(|(x, y)| Prompt {
                    label: "point".into(),
                    x: x * wf,
                    y: y * hf,
                    within: None,
                })
                .collect(),
        );
    }
    None
}

#[async_trait::async_trait]
impl Step for MasksStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let at = certainty(ctx.params, objects::DETECT_AT);
        let n = most(ctx.params, 20);
        let given: Vec<Value> = inputs
            .get("objects")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let points: Vec<(f32, f32)> = ctx.params["points"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        Some((
                            p.get(0)?.as_f64()?.clamp(0.0, 1.0) as f32,
                            p.get(1)?.as_f64()?.clamp(0.0, 1.0) as f32,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let look = Arc::new(move |img: &DynamicImage, key: &str| {
            let (w, h) = (img.width(), img.height());
            let mut prompts = match prompts_for(&given, &points, key, w, h) {
                Some(p) => p,
                None => objects::detect(img, at)
                    .map_err(model_error)?
                    .into_iter()
                    .map(|o| Prompt::of_box(&o.label, o.x, o.y, o.width, o.height))
                    .collect(),
            };
            prompts.truncate(n);
            let found = masks::segment(img, &prompts).map_err(model_error)?;
            let items: Vec<Value> = found.iter().map(masks::Mask::item).collect();
            let words = if found.is_empty() {
                String::new()
            } else {
                format!(
                    "cut out: {}",
                    counted(found.iter().map(|m| m.label.clone()))
                )
            };
            Ok((items, words))
        });
        on_pictures(&ctx, &inputs, "masks", masks::MODEL_NAME, look).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_given_for_this_picture_become_prompts_else_points() {
        let given = vec![
            json!({"label": "cup", "box": [0.5, 0.5, 0.25, 0.25], "key": "t=1"}),
            json!({"label": "dog", "box": [0.0, 0.0, 0.5, 0.5], "key": "t=2"}),
        ];
        let p = prompts_for(&given, &[], "t=1", 200, 100).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label, "cup");
        assert_eq!((p[0].x, p[0].y), (125.0, 62.5));
        let p = prompts_for(&[], &[(0.5, 0.5)], "", 200, 100).unwrap();
        assert_eq!((p[0].x, p[0].y, p[0].within), (100.0, 50.0, None));
        assert!(prompts_for(&[], &[], "", 10, 10).is_none());
        assert_eq!(
            counted(["b".to_string(), "a".into(), "b".into()].into_iter()),
            "b ×2, a"
        );
    }
}
