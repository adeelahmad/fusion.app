//! Restoring and upscaling (ADR-059): three optional nodes, each with a built-in flow, run on this computer.
//!
//! - `image.upscale` (derive): a picture, or each of a video's keyframes, made 2 or 4 times larger and sharper by
//!   Real-ESRGAN (BSD-3-Clause), tile by tile, so a large picture needs no more memory than one tile.
//! - `image.restore_faces` (derive): the faces in a picture (found by YuNet, as `image.faces` finds them) restored by
//!   GFPGAN v1.4 (Apache-2.0, the default) or CodeFormer (non-commercial use only, only when picked) and put back
//!   with soft edges; each restored face is also kept on its own at 512 × 512 (a face, upscaled).
//! - `audio.restore_file` (derive): a recording's sound repaired the way the transcription pipeline repairs it when
//!   `save_restored` is on (declip, declick, dehum, a denoiser, bandwidth extension; `auto` picks what the
//!   measurements call for), at 48 kHz, kept as a FLAC beside the recording. The atomic `audio.restore` works on
//!   16 kHz samples inside a transcription flow; this one is for listening.
//!
//! The picture models download on first use (pinned by SHA-256, fusion-ml `models.rs`) and load under Fusion's memory
//! limit (ADR-053); `FUSION_MODEL_DOWNLOAD=0` stops the download and the nodes wait for the files.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_images::image::{DynamicImage, RgbImage};
use fusion_images::{ErrorKind, decode, enhance, faces};
use pycompat::Py;
use serde_json::{Value, json};

use crate::app_of;
use crate::image::{GROUP, first_frame, image_in, picture, step_error};
use crate::meta::{blocking, file_of};
use crate::vision::{Picture, download_allowed, keyframes};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Upscale::new()),
        Arc::new(RestoreFaces::new()),
        Arc::new(RestoreFile::new()),
    ]
}

/// A picture model's error as a step's: a model that can't run here waits for it (blocked on `models`).
pub(crate) fn model_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        _ => step_error(e),
    }
}

/// Whether the picture models with these ids can run here: downloads are allowed, or every file is in
/// `<home>/models` already.
fn models_ready(env: &StepEnv, ids: &[&str]) -> Readiness {
    if download_allowed() {
        return Readiness::Ready;
    }
    let dir = app_of(env).map(|a| fusion_reads::api::home(&a.api).join("models"));
    let present = |id: &&str| {
        fusion_ml::models::model(id)
            .zip(dir.as_ref())
            .is_some_and(|(m, d)| d.join(m.file).is_file())
    };
    if ids.iter().all(present) {
        Readiness::Ready
    } else {
        Readiness::Blocked("models".into())
    }
}

fn work_dir(ctx: &StepCtx<'_>) -> Result<PathBuf, StepError> {
    std::fs::create_dir_all(&ctx.work_dir).map_err(|e| {
        StepError::transient(format!(
            "can't make the work folder {}: {e}",
            ctx.work_dir.display()
        ))
    })?;
    Ok(ctx.work_dir.clone())
}

fn derivative_ref(kind: &str, key: &str) -> Value {
    json!({"derivative": {"kind": kind, "key": key}})
}

fn save(img: RgbImage, to: &Path) -> Result<&'static str, StepError> {
    decode::save_viewable(&DynamicImage::ImageRgb8(img), to).map_err(step_error)
}

// ------------------------------------------------------------------------------------------------ image.upscale

/// `image.upscale`: a picture or keyframes made larger and sharper.
pub struct Upscale {
    spec: StepSpec,
}

/// `image.upscale`'s params, checked.
pub fn upscale_params(p: &Value) -> Result<enhance::Upscale, StepError> {
    let d = enhance::Upscale::default();
    let int = |k: &str, or: u32| {
        p.get(k)
            .and_then(Value::as_u64)
            .map_or(or, |v| u32::try_from(v).unwrap_or(u32::MAX))
    };
    let o = enhance::Upscale {
        scale: int("scale", d.scale),
        tile: int("tile", d.tile),
        max_side: int("max_side", d.max_side),
        ..d
    };
    let bad = |m: &str| Err(StepError::permanent(m.to_string()).with_kind("params"));
    if enhance::upscale_model(o.scale).is_none() {
        return bad("scale: 2 or 4");
    }
    if !(64..=1024).contains(&o.tile) {
        return bad("tile: 64 to 1024 pixels");
    }
    if !(256..=32768).contains(&o.max_side) {
        return bad("max_side: 256 to 32768 pixels");
    }
    Ok(o)
}

impl Upscale {
    fn new() -> Upscale {
        Upscale {
            spec: StepSpec::new("image.upscale", 1, Class::Cpu)
                .title("Upscale")
                .doc(
                    "Makes a picture, or each of a video's keyframes, 2 or 4 times larger and sharper with \
                     Real-ESRGAN (BSD-3-Clause), on this computer. The model (70 MB) downloads the first time. A \
                     large picture is worked on in tiles, so it needs no more memory than one tile; the result's \
                     longest side is capped. \"Only smaller than\" leaves keyframes that are already large alone.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes): each one upscaled; without them, the picture"),
                )
                .output(Port::new("image", PortType::Image).doc("the upscaled picture"))
                .output(Port::new("pages", PortType::Pages).doc("every upscaled keyframe"))
                .output(Port::new("facts", PortType::Facts).doc("upscaled: the scale and size"))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                })
                .memory_mb(600)
                .params(json!({
                    "type": "object",
                    "properties": {
                        "scale": {"type": "integer", "enum": [2, 4], "default": 4, "title": "Times larger",
                                  "description": "2 or 4 (Real-ESRGAN x2plus or x4plus)."},
                        "max_side": {"type": "integer", "minimum": 256, "maximum": 32768, "default": 8192,
                                     "title": "Largest side", "description": "A larger result is scaled down to this (pixels)."},
                        "tile": {"type": "integer", "minimum": 64, "maximum": 1024, "default": 192,
                                 "title": "Tile", "description": "Pixels the model sees at once: smaller uses less memory."},
                        "only_below": {"type": "integer", "minimum": 0, "maximum": 32768, "default": 0,
                                       "title": "Only smaller than",
                                       "description": "Keyframes whose longer side is this many pixels or more are left as they are (0: upscale every one)."}
                    }
                })),
        }
    }
}

#[async_trait::async_trait]
impl Step for Upscale {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        // (the scale is a param: either file is enough to say it can run)
        match models_ready(env, &[enhance::UPSCALE_X4]) {
            Readiness::Ready => Readiness::Ready,
            _ => models_ready(env, &[enhance::UPSCALE_X2]),
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let opts = upscale_params(ctx.params)?;
        let work = work_dir(&ctx)?;
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        let cancel = ctx.cancel.clone();
        let only_below = ctx
            .params
            .get("only_below")
            .and_then(Value::as_u64)
            .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
        if let Some(frames) = frames {
            let pictures = keyframes(&ctx, &frames)?;
            let done = blocking(&ctx, move || {
                let mut made = Vec::new();
                for (i, p) in pictures.into_iter().enumerate() {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    let img = decode::first(&p.file, None).map_err(step_error)?.to_rgb8();
                    if !needs_upscale(img.dimensions(), only_below) {
                        continue;
                    }
                    let big = enhance::upscale(&img, &opts, &|| cancel.is_cancelled(), &|_| {})
                        .map_err(model_error)?;
                    let size = big.dimensions();
                    let file = work.join(format!("upscaled-{i:06}.jpg"));
                    let mime = save(big, &file)?;
                    made.push((p, file, mime, size));
                }
                Ok(made)
            })
            .await?;
            (ctx.progress)(1.0);
            return Ok(upscaled_frames(done, opts.scale));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let (big, mime, file) = blocking(&ctx, move || {
            let big = enhance::upscale(&img.to_rgb8(), &opts, &|| cancel.is_cancelled(), &|_| {})
                .map_err(model_error)?;
            let size = big.dimensions();
            let file = work.join("upscaled.png");
            let mime = save(big, &file)?;
            Ok((size, mime, file))
        })
        .await?;
        (ctx.progress)(1.0);
        let facts = json!({"upscaled": {"scale": opts.scale, "width": big.0, "height": big.1}});
        let out = StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "upscaled".into(),
                key: "picture".into(),
                mime: Some(mime.into()),
                file: Some(file),
                data: Some(json!({"scale": opts.scale, "width": big.0, "height": big.1,
                                  "model": enhance::upscale_model(opts.scale)})),
                ..NewDerivative::default()
            }],
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        };
        let one = derivative_ref("upscaled", "picture");
        Ok(out
            .value("image", one.clone())
            .value("pages", json!([one]))
            .value("facts", facts))
    }
}

/// Whether a keyframe of this size is upscaled when only those under `only_below` pixels (longer side) are (0: all).
pub fn needs_upscale((w, h): (u32, u32), only_below: u32) -> bool {
    only_below == 0 || w.max(h) < only_below
}

/// The upscaled keyframes as derivatives at their times, each under its keyframe.
pub fn upscaled_frames(
    made: Vec<(Picture, PathBuf, &'static str, (u32, u32))>,
    scale: u32,
) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut pages = Vec::new();
    for (p, file, mime, (w, h)) in made {
        out.derivatives.push(NewDerivative {
            kind: "upscaled".into(),
            key: p.key.clone(),
            t0: p.t,
            mime: Some(mime.into()),
            file: Some(file),
            data: Some(json!({"scale": scale, "width": w, "height": h})),
            parent: p.keyframe.then(|| format!("keyframe:{}", p.key)),
            ..NewDerivative::default()
        });
        pages.push(derivative_ref("upscaled", &p.key));
    }
    let facts = json!({"upscaled": {"scale": scale, "frames": pages.len()}});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    let first = pages.first().cloned().unwrap_or_else(|| json!({}));
    out.value("image", first)
        .value("pages", Value::Array(pages))
        .value("facts", facts)
}

// ------------------------------------------------------------------------------------------------ image.restore_faces

/// `image.restore_faces`: the faces in a picture restored.
pub struct RestoreFaces {
    spec: StepSpec,
}

/// What `image.restore_faces` is asked for, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceParams {
    pub restore: enhance::Restore,
    pub min_score: f32,
    pub min_size: f32,
    pub max_faces: usize,
}

pub fn face_params(p: &Value) -> Result<FaceParams, StepError> {
    let num = |k: &str, or: f64| p.get(k).and_then(Value::as_f64).unwrap_or(or);
    let bad = |m: &str| Err(StepError::permanent(m.to_string()).with_kind("params"));
    let model = match p.get("model").and_then(Value::as_str).unwrap_or("gfpgan") {
        "gfpgan" => enhance::GFPGAN,
        "codeformer" => enhance::CODEFORMER,
        _ => return bad("model: gfpgan or codeformer"),
    };
    let (fidelity, strength) = (num("fidelity", 0.5), num("strength", 1.0));
    if !(0.0..=1.0).contains(&fidelity) || !(0.0..=1.0).contains(&strength) {
        return bad("fidelity and strength: 0 to 1");
    }
    let max_faces = p.get("max_faces").and_then(Value::as_u64).unwrap_or(20);
    if !(1..=200).contains(&max_faces) {
        return bad("max_faces: 1 to 200");
    }
    Ok(FaceParams {
        restore: enhance::Restore {
            model,
            fidelity: fidelity as f32,
            strength: strength as f32,
        },
        min_score: num("min_score", 0.8) as f32,
        min_size: num("min_size", 32.0) as f32,
        max_faces: max_faces as usize,
    })
}

impl RestoreFaces {
    fn new() -> RestoreFaces {
        RestoreFaces {
            spec: StepSpec::new("image.restore_faces", 1, Class::Cpu)
                .title("Restore faces")
                .doc(
                    "Restores blurred, small or damaged faces in a picture, on this computer: each face (found by \
                     YuNet) is sharpened and rebuilt by GFPGAN v1.4 (Apache-2.0, 340 MB, downloaded the first \
                     time) and put back with soft edges. Each restored face is also kept on its own at 512 × 512. \
                     CodeFormer can be picked instead: its licence allows non-commercial use only. Given a video's \
                     keyframes, restores the faces on each keyframe that has one and keeps only the faces (the \
                     keyframes stay as they are). It changes only how faces look, and reads nothing off them.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes): the faces on each, kept on their own at 512 × 512"),
                )
                .input(
                    Port::new("detections", PortType::Detections)
                        .optional()
                        .doc("the faces Faces found on those keyframes: only keyframes with a face are looked at"),
                )
                .output(Port::new("image", PortType::Image).doc("the picture with its faces restored"))
                .output(Port::new("pages", PortType::Pages).doc("each restored face, 512 × 512"))
                .output(Port::new("facts", PortType::Facts).doc("restored_faces: how many"))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                })
                .memory_mb(500)
                .params(json!({
                    "type": "object",
                    "properties": {
                        "model": {"type": "string", "enum": ["gfpgan", "codeformer"], "default": "gfpgan",
                                  "title": "Model",
                                  "description": "gfpgan: GFPGAN v1.4 (Apache-2.0). codeformer: CodeFormer (S-Lab License 1.0, non-commercial use only; 377 MB)."},
                        "strength": {"type": "number", "minimum": 0, "maximum": 1, "default": 1,
                                     "title": "Strength", "description": "How much of the restored face replaces the original."},
                        "fidelity": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.5,
                                     "title": "Fidelity (CodeFormer)", "description": "0 restores the most, 1 stays closest to the original."},
                        "min_score": {"type": "number", "minimum": 0.3, "maximum": 1.0, "default": 0.8,
                                      "title": "Least certainty", "description": "Faces the finder is less sure of are left alone."},
                        "min_size": {"type": "integer", "minimum": 8, "maximum": 2000, "default": 32,
                                     "title": "Smallest face (pixels)", "description": "Smaller faces are left alone."},
                        "max_faces": {"type": "integer", "minimum": 1, "maximum": 200, "default": 20,
                                      "title": "Most faces", "description": "The largest faces first."},
                        "max_frames": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 300,
                                       "title": "Most keyframes", "description": "For a video: at most this many keyframes with faces."}
                    }
                })),
        }
    }
}

#[async_trait::async_trait]
impl Step for RestoreFaces {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        models_ready(env, &[enhance::GFPGAN])
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = face_params(ctx.params)?;
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        if frames.is_some() || ctx.resource.kind == "video" {
            let with_faces = inputs.get("detections").map(frames_with_faces);
            let most = ctx
                .params
                .get("max_frames")
                .and_then(Value::as_u64)
                .map_or(300, |n| n.clamp(1, 5000) as usize);
            let mut pictures = match frames {
                Some(f) => keyframes(&ctx, &f)?,
                None => Vec::new(),
            };
            if let Some(keep) = &with_faces {
                pictures.retain(|pic| keep.contains(&pic.key));
            }
            pictures.truncate(most);
            let work = work_dir(&ctx)?;
            let cancel = ctx.cancel.clone();
            let p2 = p.clone();
            let made =
                blocking(&ctx, move || restore_frames(pictures, &p2, &work, &cancel)).await?;
            (ctx.progress)(1.0);
            return Ok(restored_frames(made, p.restore.model));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let work = work_dir(&ctx)?;
        let same = inputs
            .get("image")
            .filter(|v| v.get("derivative").is_some())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let cancel = ctx.cancel.clone();
        let p2 = p.clone();
        let made = blocking(&ctx, move || {
            let opts = faces::Options {
                min_score: p2.min_score,
                min_size: p2.min_size,
                ..faces::Options::default()
            };
            let mut found = faces::detect(&img, &opts).map_err(model_error)?;
            if found.is_empty() {
                return Ok(None);
            }
            found.sort_by(|a, b| (b.width * b.height).total_cmp(&(a.width * a.height)));
            found.truncate(p2.max_faces);
            let rgb = img.to_rgb8();
            let (w, h) = rgb.dimensions();
            let marks: Vec<[(f32, f32); 5]> = found.iter().map(|f| f.landmarks).collect();
            let r = enhance::restore_faces(
                &rgb,
                &marks,
                &p2.restore,
                &|| cancel.is_cancelled(),
                &|_| {},
            )
            .map_err(model_error)?;
            let file = work.join("restored.png");
            let mime = save(r.image, &file)?;
            let mut crops = Vec::new();
            for (i, (face, crop)) in found.iter().zip(r.faces).enumerate() {
                let Some(crop) = crop else { continue };
                let f = work.join(format!("face-{i:03}.png"));
                let m = save(crop, &f)?;
                crops.push((i, face.item(w, h), f, m));
            }
            Ok(Some((file, mime, crops)))
        })
        .await?;
        (ctx.progress)(1.0);
        let Some((file, mime, crops)) = made else {
            let facts = json!({"restored_faces": 0});
            return Ok(StepOutputs::default()
                .value("image", same)
                .value("pages", json!([]))
                .value("facts", facts));
        };
        let model = p.restore.model;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "restored".into(),
            key: "picture".into(),
            mime: Some(mime.into()),
            file: Some(file),
            data: Some(
                json!({"model": model, "faces": crops.len(), "strength": p.restore.strength}),
            ),
            ..NewDerivative::default()
        });
        let mut pages = Vec::new();
        for (i, item, f, m) in crops {
            let b = &item["box"];
            let at = |n: usize| b[n].as_f64().unwrap_or(0.0);
            let key = format!("face={i:03}");
            out.derivatives.push(NewDerivative {
                kind: "restored_face".into(),
                key: key.clone(),
                r#box: Some([at(0), at(1), at(2), at(3)]),
                mime: Some(m.into()),
                file: Some(f),
                data: Some(json!({"model": model, "box": item["box"], "label": "face"})),
                ..NewDerivative::default()
            });
            pages.push(derivative_ref("restored_face", &key));
        }
        let facts = json!({"restored_faces": pages.len()});
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("image", derivative_ref("restored", "picture"))
            .value("pages", Value::Array(pages))
            .value("facts", facts))
    }
}

/// The keyframes Faces found a face on (its items' keys are `t=…/face=NNN`).
pub fn frames_with_faces(detections: &Value) -> std::collections::HashSet<String> {
    detections
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i.get("key").and_then(Value::as_str))
        .map(|k| k.split("/face=").next().unwrap_or(k).to_string())
        .collect()
}

/// A keyframe's restored faces: (its keyframe, [(face index, its item, the file, its mime)]).
type FrameRestored = (Picture, Vec<(usize, Value, PathBuf, &'static str)>);

/// The faces on each keyframe restored, each kept on its own (the keyframe itself is left as it is).
fn restore_frames(
    pictures: Vec<Picture>,
    p: &FaceParams,
    work: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<FrameRestored>, StepError> {
    let opts = faces::Options {
        min_score: p.min_score,
        min_size: p.min_size,
        ..faces::Options::default()
    };
    let mut out = Vec::new();
    for (n, pic) in pictures.into_iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let img = match decode::first(&pic.file, None) {
            Ok(img) => img,
            Err(e) => {
                log::warn!("image.restore_faces: {}: {}", pic.file.display(), e.message);
                continue;
            }
        };
        let mut found = faces::detect(&img, &opts).map_err(model_error)?;
        if found.is_empty() {
            continue;
        }
        found.sort_by(|a, b| (b.width * b.height).total_cmp(&(a.width * a.height)));
        found.truncate(p.max_faces);
        let rgb = img.to_rgb8();
        let (w, h) = rgb.dimensions();
        let marks: Vec<[(f32, f32); 5]> = found.iter().map(|f| f.landmarks).collect();
        let r =
            enhance::restore_faces(&rgb, &marks, &p.restore, &|| cancel.is_cancelled(), &|_| {})
                .map_err(model_error)?;
        let mut crops = Vec::new();
        for (i, (face, crop)) in found.iter().zip(r.faces).enumerate() {
            let Some(crop) = crop else { continue };
            let f = work.join(format!("frame-{n:06}-face-{i:03}.jpg"));
            let m = save_jpeg(crop, &f)?;
            crops.push((i, face.item(w, h), f, m));
        }
        if !crops.is_empty() {
            out.push((pic, crops));
        }
    }
    Ok(out)
}

/// A restored face as a JPEG (small: one per face on every keyframe).
fn save_jpeg(img: RgbImage, to: &Path) -> Result<&'static str, StepError> {
    DynamicImage::ImageRgb8(img)
        .save_with_format(to, fusion_images::image::ImageFormat::Jpeg)
        .map_err(|e| StepError::transient(format!("{}: {e}", to.display())))?;
    Ok("image/jpeg")
}

/// The restored faces as `restored_face` derivatives keyed `t=…/face=NNN`, at their keyframe's time and under it.
pub fn restored_frames(made: Vec<FrameRestored>, model: &str) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut pages = Vec::new();
    for (pic, crops) in made {
        for (i, item, f, m) in crops {
            let b = &item["box"];
            let at = |n: usize| b[n].as_f64().unwrap_or(0.0);
            let key = format!("{}/face={i:03}", pic.key);
            out.derivatives.push(NewDerivative {
                kind: "restored_face".into(),
                key: key.clone(),
                t0: pic.t,
                parent: pic.keyframe.then(|| format!("keyframe:{}", pic.key)),
                r#box: Some([at(0), at(1), at(2), at(3)]),
                mime: Some(m.into()),
                file: Some(f),
                data: Some(json!({"model": model, "box": item["box"], "label": "face"})),
                ..NewDerivative::default()
            });
            pages.push(derivative_ref("restored_face", &key));
        }
    }
    let facts = json!({"restored_faces": pages.len()});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    let first = pages.first().cloned().unwrap_or_else(|| json!({}));
    out.value("image", first)
        .value("pages", Value::Array(pages))
        .value("facts", facts)
}

// ------------------------------------------------------------------------------------------------ audio.restore_file

/// `audio.restore_file`: a recording's sound repaired, kept as a FLAC.
pub struct RestoreFile {
    spec: StepSpec,
}

impl RestoreFile {
    fn new() -> RestoreFile {
        RestoreFile {
            spec: StepSpec::new("audio.restore_file", 1, Class::Cpu)
                .title("Restore the sound")
                .doc(
                    "Repairs a recording's sound for listening, the way transcription does when Save restored \
                     audio is on: clipping, clicks, mains hum and noise, and a narrow (phone) band widened; auto \
                     picks what the measurements call for, or name the steps (declip, declick, dehum, gtcrn, \
                     isolate, vocals, lavasr, dereverb). Kept as a 48 kHz FLAC beside the recording, its loudness \
                     evened out. Runs on this computer.",
                )
                .group("take-in/audio")
                .role(Role::Derive)
                .input(Port::new("audio", PortType::Audio).doc("the recording (a video's sound too)"))
                .output(Port::new("audio", PortType::Audio).doc("the restored FLAC"))
                .output(Port::new("facts", PortType::Facts).doc("restored: the steps run"))
                .accepts(Predicate::Kind {
                    any: vec!["audio".into(), "video".into()],
                })
                .memory_mb(1200)
                .params(json!({
                    "type": "object",
                    "properties": {
                        "steps": {"type": "string", "default": "auto", "title": "Steps",
                                  "description": "auto, or the steps in order, comma-separated (declip, declick, dehum, gtcrn, isolate, vocals, lavasr, dereverb; :cathar for cathar's version)."},
                        "denoiser": {"type": "string", "default": "gtcrn", "title": "Denoiser",
                                     "description": "What auto uses on noisy sound: gtcrn, isolate or vocals."},
                        "loudness": {"type": "boolean", "default": true, "title": "Even the loudness",
                                     "description": "To -18 LUFS, as the pipeline's restored copy."}
                    }
                })),
        }
    }
}

/// Where models the audio side downloads are kept (the pipeline's cache: `FUSION_CACHE`, else `<home>/cache`).
fn cache_dir() -> PathBuf {
    match fusion_config::brand::var_os("CACHE").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(fusion_config::settings::PATHS.home.to_string()).join("cache"),
    }
}

fn ffmpeg_setting(env: &StepEnv) -> String {
    app_of(env)
        .and_then(|a| a.api.cfg().ok())
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default()
}

/// Runs ffmpeg with these arguments (its last line of complaint as the error).
fn ffmpeg(exe: &str, args: &[&str]) -> Result<(), StepError> {
    let out = Command::new(exe)
        .args(["-nostdin", "-hide_banner", "-y"])
        .args(args)
        .output()
        .map_err(|e| StepError::transient(format!("ffmpeg: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let last = said
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if said.contains("matches no streams") || said.contains("does not contain any stream") {
        return Err(StepError::permanent("this file has no sound").with_kind("no audio"));
    }
    Err(
        StepError::permanent(format!("ffmpeg couldn't read the sound: {last}"))
            .with_kind("unreadable"),
    )
}

/// What restoring a file did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restoration {
    pub steps: Vec<String>,
    pub report: Value,
    pub rate: String,
}

/// The restoration chain on one file: decode at 48 kHz mono, measure, plan, ffmpeg's DSP steps, the model steps,
/// and a FLAC at `out` (loudness evened when asked).
pub fn restore_file(
    exe: &str,
    input: &Path,
    work: &Path,
    out: &Path,
    params: &Value,
) -> Result<Restoration, StepError> {
    use fusion_audio as A;
    let p = |x: &Path| x.to_string_lossy().into_owned();
    let py = |e: fusion_config::PyError| StepError::permanent(e.message).with_kind("restore");
    let rin = work.join("rin.wav");
    ffmpeg(
        exe,
        &[
            "-v",
            "error",
            "-i",
            &p(input),
            "-vn",
            "-ar",
            "48000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &p(&rin),
        ],
    )?;
    let q = A::quality(&rin).map_err(py)?;
    let spec = params
        .get("steps")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let denoiser = params
        .get("denoiser")
        .and_then(Value::as_str)
        .unwrap_or("gtcrn");
    let ready = A::restore::ready(&A::restore::preflight(spec).map_err(py)?);
    let steps = A::plan_steps(spec, &Py::Dict(q.clone()), &ready, denoiser).map_err(py)?;
    let mut src = rin.clone();
    if let Some(flt) = A::dsp_filter(&steps, &Py::Dict(q.clone())).map_err(py)? {
        let dsp = work.join("rdsp.wav");
        ffmpeg(
            exe,
            &[
                "-v",
                "error",
                "-i",
                &p(&src),
                "-af",
                &flt,
                "-c:a",
                "pcm_s16le",
                &p(&dsp),
            ],
        )?;
        src = dsp;
    }
    let mut report = pycompat::Dict::new();
    let model_steps = A::model_steps(&steps);
    if !model_steps.is_empty() {
        let num = |k: &str| q.get_str(k).cloned().unwrap_or(Py::None);
        let o = A::restore::Options {
            device: String::new(),
            cache: cache_dir(),
            audiosep_dir: String::new(),
            bandwidth_hz: fusion_reads::db::i(&num("bandwidth_hz")),
            threads: std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
            hum_hz: match num("hum_hz") {
                Py::None => None,
                v => fusion_reads::py::py_float(&v).ok(),
            },
        };
        let model_out = work.join("rmodel.wav");
        let got = A::restore::run_steps(&src, &model_out, &model_steps, &o).map_err(|e| {
            if e.kind == "SetupError" {
                StepError::blocked("models", e.message)
            } else {
                py(e)
            }
        })?;
        for (k, v) in got.iter() {
            report.insert(k.clone(), v.clone());
        }
        src = model_out;
    }
    let rate = report
        .get_str("sample_rate")
        .filter(|v| v.truthy())
        .map_or_else(|| "48000".to_string(), Py::to_str);
    let loud = params
        .get("loudness")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let src_s = p(&src);
    let out_s = p(out);
    let mut args = vec!["-v", "error", "-i", src_s.as_str()];
    if loud {
        args.extend(["-af", "loudnorm=I=-18:TP=-1.5:LRA=11"]);
    }
    args.extend([
        "-ar",
        rate.as_str(),
        "-c:a",
        "flac",
        "-f",
        "flac",
        out_s.as_str(),
    ]);
    ffmpeg(exe, &args)?;
    let mut report = pycompat::to_json(&Py::Dict(report));
    if let Some(r) = report.as_object_mut() {
        r.insert("steps".into(), json!(steps));
        r.insert("quality".into(), pycompat::to_json(&Py::Dict(q)));
    }
    Ok(Restoration {
        steps,
        report,
        rate,
    })
}

#[async_trait::async_trait]
impl Step for RestoreFile {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        // ffmpeg is downloaded on first use (ADR-032); only a computer with none and no download is blocked
        if fusion_reads::tools::find("ffmpeg", &ffmpeg_setting(env)).is_some()
            || fusion_reads::fetch_ffmpeg::allowed(&fusion_config::Env::process())
        {
            Readiness::Ready
        } else {
            Readiness::Blocked("ffmpeg".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this resource has no file to read").with_kind("no file")
        })?;
        let setting = ffmpeg_setting(ctx.env);
        let work = work_dir(&ctx)?;
        let params = ctx.params.clone();
        let (file, done) = blocking(&ctx, move || {
            let exe = fusion_reads::tools::need_ffmpeg(&setting)
                .map_err(|e| StepError::blocked("ffmpeg", e.message))?;
            let file = work.join("restored.flac");
            let done = restore_file(&exe, &path, &work, &file, &params)?;
            for tmp in ["rin.wav", "rdsp.wav", "rmodel.wav"] {
                let _ = std::fs::remove_file(work.join(tmp));
            }
            Ok((file, done))
        })
        .await?;
        (ctx.progress)(1.0);
        let facts = json!({"restored": {"steps": done.steps, "sample_rate": done.rate}});
        let out = StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "restored".into(),
                key: "flac".into(),
                mime: Some("audio/flac".into()),
                file: Some(file),
                data: Some(done.report),
                ..NewDerivative::default()
            }],
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        };
        Ok(out
            .value("audio", derivative_ref("restored", "flac"))
            .value("facts", facts))
    }
}
