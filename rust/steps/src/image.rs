//! The picture nodes, plan P10's first pass (fusion-images does the work):
//!
//! - `image.decode` (derive): any picture as viewable frames: camera RAW previews, every TIFF page and GIF frame,
//!   HEIC through FFmpeg. A picture a browser shows as it is gets no copy; the others get JPEG/PNG frames.
//! - `image.flatten` (derive): a photographed page found, its perspective fixed and its lines straightened.
//! - `image.colors` (extract): dominant colours, as results (`label:blue`) and words ("red" finds it).
//! - `image.codes` (extract): barcodes and QR codes, their text indexed and their boxes kept.
//! - `image.faces` (extract): faces (YuNet), each with its box, landmarks, pose and shot quality, and an aligned
//!   crop; no traits are read off a face (ADR-048).
//! - `image.phash` (meta): a 64-bit perceptual hash for near-duplicates (`phash` fact).
//! - `image.meta` (meta): EXIF as the picture's own facts (camera, exposure, time taken, GPS fix).
//! - `meta.place` (meta): a GPS fix named offline, "City, Region, Country" (GeoNames, embedded).
//!
//! An `image` input bound to the resource reads its file; one fed by `image.decode` or `image.flatten` gets
//! `{"derivative": {"kind", "key"}}` and reads that derivative's file. Every node opens any picture itself (RAW,
//! HEIC), so `image.decode` is needed only for frames to show and for every page.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Step, StepCtx, StepOutputs, StepSpec, Values,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_images::image::DynamicImage;
use fusion_images::{ErrorKind, codes, colors, decode, exif, faces, flatten, phash, place};
use fusion_reads::db;
use fusion_resources::DerivedStore;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::app_of;
use crate::meta::{blocking, file_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Decode::new()),
        Arc::new(Flatten::new()),
        Arc::new(Colors::new()),
        Arc::new(Codes::new()),
        Arc::new(Faces::new()),
        Arc::new(Phash::new()),
        Arc::new(ImageMeta::new()),
        Arc::new(Place::new()),
    ]
}

pub(crate) const GROUP: &str = "take-in/image";

pub(crate) fn images() -> Predicate {
    Predicate::Kind {
        any: vec!["image".into()],
    }
}

pub(crate) fn image_in() -> Port {
    Port::new("image", PortType::Image)
        .doc("the picture: the resource's own file, or a frame image.decode or image.flatten made")
}

/// Whether an edge brought a picture made by another node. An `image` port nothing feeds holds the file itself,
/// whatever kind of file it is.
pub(crate) fn picture_made(inputs: &Values) -> bool {
    inputs
        .get("image")
        .is_some_and(|v| v.get("derivative").is_some_and(|d| !d.is_null()))
}

/// A fusion-images error as a step's: damaged pictures fail for good, a missing FFmpeg blocks, reading may work
/// later.
pub(crate) fn step_error(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Unreadable => StepError::permanent(e.message).with_kind("unreadable"),
        ErrorKind::Needs => StepError::blocked("ffmpeg", e.message),
        ErrorKind::Io => StepError::transient(e.message),
    }
}

/// The file of a derivative of this resource, by its kind and key (the newest).
fn derivative_file(ctx: &StepCtx<'_>, kind: &str, key: &str) -> Option<PathBuf> {
    let app = app_of(ctx.env)?;
    let st = app.api.store().ok()?;
    let row = db::one(
        &st,
        "SELECT file FROM derivatives WHERE resource_id = ? AND kind = ? AND key = ? AND file IS NOT NULL \
         ORDER BY id DESC LIMIT 1",
        &[
            Py::Int(ctx.resource.id.into()),
            Py::Str(kind.into()),
            Py::Str(key.into()),
        ],
    )
    .ok()??;
    let file = db::at(&row, "file").to_str();
    let home = fusion_reads::api::home(&app.api);
    DerivedStore::for_home(&home, &app.api.env)
        .readable(&file, &ctx.work_dir)
        .map_err(|e| log::warn!("{kind} {key}: {}", e.message))
        .ok()
}

/// The picture an `image` input names: a derivative (`{"derivative": {"kind", "key"}}`), else the resource's file.
pub(crate) fn picture(ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<PathBuf, StepError> {
    if let Some(d) = inputs.get("image").and_then(|v| v.get("derivative")) {
        let kind = d.get("kind").and_then(Value::as_str).unwrap_or("image");
        let key = d.get("key").and_then(Value::as_str).unwrap_or("");
        return derivative_file(ctx, kind, key).ok_or_else(|| {
            StepError::permanent(format!(
                "the picture this node was given ({kind} {key}) isn't in the derived store"
            ))
            .with_kind("no file")
        });
    }
    file_of(ctx).ok_or_else(|| {
        StepError::permanent("this resource has no file to read").with_kind("no file")
    })
}

/// FFmpeg, when this picture needs it (HEIC, HEIF, AVIF): found, or the pinned one fetched on first use.
pub(crate) fn ffmpeg_for(path: &Path) -> Result<Option<PathBuf>, StepError> {
    if !decode::needs_ffmpeg(path) {
        return Ok(None);
    }
    fusion_reads::tools::need_ffmpeg("")
        .map(|p| Some(PathBuf::from(p)))
        .map_err(|e| StepError::blocked("ffmpeg", e.to_string()))
}

/// The picture's first frame, off the async threads.
pub(crate) async fn first_frame(
    ctx: &StepCtx<'_>,
    path: PathBuf,
) -> Result<DynamicImage, StepError> {
    blocking(ctx, move || {
        let ffmpeg = ffmpeg_for(&path)?;
        decode::first(&path, ffmpeg.as_deref()).map_err(step_error)
    })
    .await
}

fn derivative_ref(kind: &str, key: &str) -> Value {
    json!({"derivative": {"kind": kind, "key": key}})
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

// ------------------------------------------------------------------------------------------------ image.decode

/// `image.decode`: viewable frames of any picture.
pub struct Decode {
    spec: StepSpec,
}

/// Pictures a browser shows as they are: no copy is made of these unless asked.
const SHOWN_AS_IS: &[&str] = &["jpeg", "png", "gif", "webp", "bmp"];

impl Decode {
    fn new() -> Decode {
        Decode {
            spec: StepSpec::new("image.decode", 1, Class::Cpu)
                .title("Open the picture")
                .doc(
                    "Opens any picture as frames a browser shows: a camera RAW's embedded preview (CR2, CR3, NEF, \
                     ARW, DNG, RAF, ORF, RW2 and more), every page of a TIFF and frame of a GIF, HEIC and AVIF \
                     through FFmpeg (downloaded on first use; HEIC needs FFmpeg 7.1 or newer). A JPEG, PNG, WebP \
                     or single-frame GIF is used as it is. Writes width, height, format and frames as facts.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in())
                .output(Port::new("image", PortType::Image).doc("the first frame"))
                .output(Port::new("pages", PortType::Pages).doc("every frame, for TIFF and GIF"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "max_frames": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100,
                                       "title": "Most frames", "description": "Pages of a TIFF or frames of a GIF kept."},
                        "copy": {"type": "string", "enum": ["when_needed", "always"], "default": "when_needed",
                                 "title": "Copy", "description": "when_needed: a picture a browser shows as it is isn't copied."}
                    }
                }))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Decode {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = picture(&ctx, &inputs)?;
        let max_frames = ctx
            .params
            .get("max_frames")
            .and_then(Value::as_u64)
            .unwrap_or(100)
            .clamp(1, 1000) as usize;
        let always = ctx.params.get("copy").and_then(Value::as_str) == Some("always");
        let work = work_dir(&ctx)?;
        let fed = inputs
            .get("image")
            .filter(|v| v.get("derivative").is_some())
            .cloned();
        blocking(&ctx, move || {
            let ffmpeg = ffmpeg_for(&path)?;
            let opts = decode::Options { max_frames, ffmpeg };
            let frames = decode::open(&path, &opts).map_err(step_error)?;
            let (w, h) = frames
                .frames
                .first()
                .map_or((0, 0), |f| (f.width(), f.height()));
            let facts =
                json!({"width": w, "height": h, "format": frames.format, "frames": frames.total});
            let mut out = StepOutputs {
                facts: vec![NewFacts {
                    source: FactSource::Derived,
                    data: facts,
                    confidence: None,
                }],
                ..StepOutputs::default()
            };
            let as_is = frames.how == decode::How::Image
                && frames.total == 1
                && SHOWN_AS_IS.contains(&frames.format);
            if as_is && !always {
                // (the picture itself, or the frame this node was given, goes on as it is)
                let same = fed.unwrap_or_else(|| json!({}));
                return Ok(out
                    .value("image", same.clone())
                    .value("pages", json!([same])));
            }
            let many = frames.frames.len() > 1;
            let mut pages = Vec::new();
            for (i, img) in frames.frames.iter().enumerate() {
                let tmp = work.join(format!("frame-{i:04}"));
                let mime = decode::save_viewable(img, &tmp).map_err(step_error)?;
                let file = work.join(decode::frame_name(i, mime));
                std::fs::rename(&tmp, &file)
                    .map_err(|e| StepError::transient(format!("can't name a frame: {e}")))?;
                let key = format!("frame={i:04}");
                out.derivatives.push(NewDerivative {
                    kind: "image".into(),
                    key: key.clone(),
                    page: many.then_some(i as i64 + 1),
                    mime: Some(mime.into()),
                    file: Some(file),
                    data: Some(json!({"width": img.width(), "height": img.height(),
                                      "from": frames.how.id(), "format": frames.format})),
                    ..NewDerivative::default()
                });
                pages.push(derivative_ref("image", &key));
            }
            let first = pages.first().cloned().unwrap_or_else(|| json!({}));
            Ok(out
                .value("image", first)
                .value("pages", Value::Array(pages)))
        })
        .await
    }
}

// ------------------------------------------------------------------------------------------------ image.flatten

/// `image.flatten`: a photographed page flattened and straightened.
pub struct Flatten {
    spec: StepSpec,
}

impl Flatten {
    fn new() -> Flatten {
        Flatten {
            spec: StepSpec::new("image.flatten", 1, Class::Cpu)
                .title("Flatten a photographed page")
                .doc(
                    "Finds the sheet of paper in a photo, fixes its perspective and straightens its text lines, so \
                     OCR reads an upright, flat page. In auto mode it changes only photos that clearly show a \
                     document; anything else goes on as it is.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(image_in())
                .output(Port::new("image", PortType::Image).doc("the flattened page, or the picture unchanged"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "mode": {"type": "string", "enum": ["auto", "on"], "default": "auto", "title": "When",
                                 "description": "auto: only photos that clearly show a page; on: crop to any sheet and straighten any text."}
                    }
                }))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Flatten {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = picture(&ctx, &inputs)?;
        let mode = match ctx.params.get("mode").and_then(Value::as_str) {
            Some("on") => flatten::ScanMode::On,
            _ => flatten::ScanMode::Auto,
        };
        let img = first_frame(&ctx, path).await?;
        let work = work_dir(&ctx)?;
        let same = inputs
            .get("image")
            .filter(|v| v.get("derivative").is_some())
            .cloned()
            .unwrap_or_else(|| json!({}));
        blocking(&ctx, move || {
            let Some(fix) = flatten::correct(&img.to_rgb8(), mode) else {
                return Ok(StepOutputs::default().value("image", same));
            };
            let file = work.join("flattened.jpg");
            let mime = decode::save_viewable(&DynamicImage::ImageRgb8(fix.image), &file)
                .map_err(step_error)?;
            let page = fix
                .page
                .map(|q| q.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>());
            Ok(StepOutputs {
                derivatives: vec![NewDerivative {
                    kind: "flattened".into(),
                    key: "page".into(),
                    mime: Some(mime.into()),
                    file: Some(file),
                    data: Some(json!({"page": page, "deskew_degrees": (fix.deskew_degrees * 10.0).round() / 10.0})),
                    ..NewDerivative::default()
                }],
                ..StepOutputs::default()
            }
            .value("image", derivative_ref("flattened", "page")))
        })
        .await
    }
}

// ------------------------------------------------------------------------------------------------ image.colors

/// `image.colors`: the dominant colours.
pub struct Colors {
    spec: StepSpec,
}

impl Colors {
    fn new() -> Colors {
        Colors {
            spec: StepSpec::new("image.colors", 1, Class::Cpu)
                .title("Dominant colours")
                .doc(
                    "Up to five colours that cover most of the picture, named the way people search (\"navy\" is \
                     also \"blue\"), with their share. Searching red finds red pictures; label:blue in Files \
                     finds them as results.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("tags", PortType::Tags))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Colors {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let found = blocking(&ctx, move || Ok(colors::dominant_colors(&img))).await?;
        let items: Vec<Value> = found.iter().map(colors::DominantColor::item).collect();
        let mut words: Vec<String> = Vec::new();
        for c in &found {
            for w in [c.name.to_string(), c.family.to_string()] {
                if !words.contains(&w) {
                    words.push(w);
                }
            }
        }
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "colors".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "label".into(),
                text: words.join(", "),
                derivative: Some("colors:".into()),
                ..NewText::default()
            });
        }
        Ok(out.value("tags", Value::Array(items)))
    }
}

// ------------------------------------------------------------------------------------------------ image.codes

/// `image.codes`: barcodes and QR codes.
pub struct Codes {
    spec: StepSpec,
}

impl Codes {
    fn new() -> Codes {
        Codes {
            spec: StepSpec::new("image.codes", 1, Class::Cpu)
                .title("Barcodes and QR codes")
                .doc(
                    "Reads every QR code, Data Matrix, Aztec, PDF417 and 1D barcode (EAN, UPC, Code 128, Code 39, \
                     ITF, Codabar) in the picture: what each says is searchable, and its box shows on the picture.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in())
                .output(Port::new("detections", PortType::Detections))
                .output(Port::new("text", PortType::Text).doc("what the codes say, a line each"))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for Codes {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let found = blocking(&ctx, move || Ok(codes::read(&img))).await?;
        let items: Vec<Value> = found.iter().map(codes::Code::item).collect();
        let text = found
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "codes".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "code".into(),
                text: text.clone(),
                derivative: Some("codes:".into()),
                ..NewText::default()
            });
        }
        Ok(out
            .value("detections", Value::Array(items))
            .value("text", Value::String(text)))
    }
}

// ------------------------------------------------------------------------------------------------ image.faces

/// `image.faces`: the faces in a picture.
pub struct Faces {
    spec: StepSpec,
}

impl Faces {
    fn new() -> Faces {
        Faces {
            spec: StepSpec::new("image.faces", 1, Class::Cpu)
                .title("Faces")
                .doc(
                    "Finds the faces in the picture, or on each of a video's keyframes (YuNet, built in, run on \
                     this computer): each one's box, eyes, nose and mouth, which way the head is turned and how \
                     sharp and frontal the shot is, and a small aligned crop of it. It doesn't recognise anyone, and \
                     reads nothing else off a face (no age, gender or mood).",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes): the faces on each; without them, the picture"),
                )
                .output(Port::new("detections", PortType::Detections))
                .output(Port::new("facts", PortType::Facts).doc("faces: how many"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_score": {"type": "number", "minimum": 0.3, "maximum": 1.0, "default": 0.8,
                                      "title": "Least certainty", "description": "Faces the model is less sure of are left out."},
                        "min_size": {"type": "integer", "minimum": 8, "maximum": 1000, "default": 20,
                                     "title": "Smallest face (pixels)", "description": "Smaller faces are left out."}
                    }
                }))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Faces {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let opts = faces::Options {
            min_score: ctx.params["min_score"].as_f64().unwrap_or(0.8) as f32,
            min_size: ctx.params["min_size"].as_f64().unwrap_or(20.0) as f32,
            ..faces::Options::default()
        };
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        if let Some(frames) = frames {
            let pictures = crate::vision::keyframes(&ctx, &frames)?;
            let work = work_dir(&ctx)?;
            let cancel = ctx.cancel.clone();
            let found = blocking(&ctx, move || {
                faces_on_frames(&pictures, &opts, &work, &cancel)
            })
            .await?;
            (ctx.progress)(1.0);
            return Ok(frame_faces_outputs(found));
        }
        if ctx.resource.kind == "video" {
            // a video's faces are on its keyframes: without them there's no picture to look at
            (ctx.progress)(1.0);
            return Ok(frame_faces_outputs(Vec::new()));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let work = work_dir(&ctx)?;
        let (found, crops, w, h) = blocking(&ctx, move || {
            let found = faces::detect(&img, &opts).map_err(|e| match e.kind {
                ErrorKind::Needs => StepError::blocked("models", e.message),
                _ => step_error(e),
            })?;
            let rgb = img.to_rgb8();
            let mut crops = Vec::new();
            for (i, f) in found.iter().enumerate() {
                let Some(crop) = faces::aligned_crop(&rgb, &f.landmarks) else {
                    crops.push(None);
                    continue;
                };
                let file = work.join(format!("face-{i:03}.jpg"));
                decode::save_viewable(&DynamicImage::ImageRgb8(crop), &file).map_err(step_error)?;
                crops.push(Some(file));
            }
            Ok((found, crops, rgb.width(), rgb.height()))
        })
        .await?;
        let items: Vec<Value> = found.iter().map(|f| f.item(w, h)).collect();
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "faces".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        for (i, (item, file)) in items.iter().zip(crops).enumerate() {
            let Some(file) = file else { continue };
            let b = &item["box"];
            let at = |n: usize| b[n].as_f64().unwrap_or(0.0);
            out.derivatives.push(NewDerivative {
                kind: "face".into(),
                key: format!("face={i:03}"),
                r#box: Some([at(0), at(1), at(2), at(3)]),
                mime: Some("image/jpeg".into()),
                file: Some(file),
                data: Some(item.clone()),
                ..NewDerivative::default()
            });
        }
        let facts = json!({"faces": items.len()});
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

/// The faces found on one keyframe: the keyframe, each face's item (with its `key`, `frame` and `t`) and its crop.
pub type FrameFaces = (crate::vision::Picture, Vec<(Value, Option<PathBuf>)>);

/// A face found on a keyframe: its derivative key, `t=000012.500/face=000` (the keyframe's key, then the face's).
pub fn frame_face_key(frame: &str, i: usize) -> String {
    format!("{frame}/face={i:03}")
}

/// The faces on each keyframe, found as on a picture, each cropped into `work`. A keyframe that can't be read is
/// skipped; cancelling stops.
pub fn faces_on_frames(
    pictures: &[crate::vision::Picture],
    opts: &faces::Options,
    work: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<FrameFaces>, StepError> {
    let mut out = Vec::new();
    for (n, p) in pictures.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let img = match decode::first(&p.file, None) {
            Ok(img) => img,
            Err(e) => {
                log::warn!("image.faces: {}: {}", p.file.display(), e.message);
                continue;
            }
        };
        let found = faces::detect(&img, opts).map_err(|e| match e.kind {
            ErrorKind::Needs => StepError::blocked("models", e.message),
            _ => step_error(e),
        })?;
        let rgb = img.to_rgb8();
        let (w, h) = (rgb.width(), rgb.height());
        let mut items = Vec::new();
        for (i, f) in found.iter().enumerate() {
            let mut item = f.item(w, h);
            if let Some(m) = item.as_object_mut() {
                m.insert("key".into(), json!(frame_face_key(&p.key, i)));
                m.insert("frame".into(), json!(p.key));
                m.insert("t".into(), json!(p.t));
            }
            let crop = match faces::aligned_crop(&rgb, &f.landmarks) {
                Some(crop) => {
                    let file = work.join(format!("face-{n:05}-{i:03}.jpg"));
                    decode::save_viewable(&DynamicImage::ImageRgb8(crop), &file)
                        .map_err(step_error)?;
                    Some(file)
                }
                None => None,
            };
            items.push((item, crop));
        }
        out.push((p.clone(), items));
    }
    Ok(out)
}

/// The step's outputs for the faces on keyframes: a `faces` derivative per keyframe with faces (at its time, under
/// the keyframe), a `face` crop per face, every face in `detections` (each with its `key`), and the fact `faces`.
pub fn frame_faces_outputs(found: Vec<FrameFaces>) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    for (p, items) in found {
        if items.is_empty() {
            continue;
        }
        let parent = p.keyframe.then(|| format!("keyframe:{}", p.key));
        out.derivatives.push(NewDerivative {
            kind: "faces".into(),
            key: p.key.clone(),
            t0: p.t,
            parent: parent.clone(),
            data: Some(json!({"items": items.iter().map(|(i, _)| i.clone()).collect::<Vec<_>>()})),
            ..NewDerivative::default()
        });
        for (item, crop) in items {
            if let Some(file) = crop {
                let b = &item["box"];
                let at = |n: usize| b[n].as_f64().unwrap_or(0.0);
                out.derivatives.push(NewDerivative {
                    kind: "face".into(),
                    key: item["key"].as_str().unwrap_or_default().to_string(),
                    t0: p.t,
                    parent: parent.clone(),
                    r#box: Some([at(0), at(1), at(2), at(3)]),
                    mime: Some("image/jpeg".into()),
                    file: Some(file),
                    data: Some(item.clone()),
                    ..NewDerivative::default()
                });
            }
            all.push(item);
        }
    }
    let facts = json!({"faces": all.len()});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    out.value("detections", Value::Array(all))
        .value("facts", facts)
}

// ------------------------------------------------------------------------------------------------ image.phash

/// `image.phash`: a perceptual hash.
pub struct Phash {
    spec: StepSpec,
}

impl Phash {
    fn new() -> Phash {
        Phash {
            spec: StepSpec::new("image.phash", 1, Class::Cpu)
                .title("Perceptual hash")
                .doc(
                    "A 64-bit fingerprint of how the picture looks (a difference hash), kept as the fact phash: \
                     copies resized, recompressed or lightly edited differ in at most about 10 of its bits. Given a \
                     video's keyframes, one for each. Kept for lookalike search and Find duplicates, so near-copies \
                     of a picture are found among pictures and video frames.",
                )
                .group(GROUP)
                .role(Role::Meta)
                .input(image_in().optional())
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes): one hash each; without them, the picture"),
                )
                .output(Port::new("facts", PortType::Facts))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                }),
        }
    }
}

#[async_trait::async_trait]
impl Step for Phash {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let api = crate::app_of(ctx.env).map(|a| a.api.clone());
        let rid = ctx.resource.id;
        let keep = move |key: &str, hash: u64| -> Result<(), StepError> {
            // outside the app (tests) there's no catalogue to keep it in
            let Some(api) = &api else { return Ok(()) };
            let st = api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            crate::pictures::keep_hash(&st, rid, key, hash)
                .map_err(|e| StepError::transient(format!("picture hashes: {e}")))
        };
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .filter(|f| !f.is_empty())
            .cloned();
        if frames.is_some() || ctx.resource.kind == "video" {
            let pictures = match frames {
                Some(f) => crate::vision::keyframes(&ctx, &f)?,
                None => Vec::new(),
            };
            let cancel = ctx.cancel.clone();
            let hashed = blocking(&ctx, move || {
                let mut out = Vec::new();
                for p in pictures {
                    if cancel.is_cancelled() {
                        return Err(StepError::cancelled());
                    }
                    match fusion_images::decode::first(&p.file, None) {
                        Ok(img) => out.push((p.key, phash::dhash(&img))),
                        Err(e) => log::warn!("image.phash: {}: {}", p.file.display(), e.message),
                    }
                }
                Ok(out)
            })
            .await?;
            for (key, h) in &hashed {
                keep(key, *h)?;
            }
            (ctx.progress)(1.0);
            let facts = json!({"phash_frames": hashed.len()});
            return Ok(StepOutputs::default().value("facts", facts));
        }
        let path = picture(&ctx, &inputs)?;
        let img = first_frame(&ctx, path).await?;
        let hash = blocking(&ctx, move || Ok(phash::dhash(&img))).await?;
        keep("", hash)?;
        let facts = json!({"phash": phash::hex(hash)});
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ image.meta

/// `image.meta`: the picture's EXIF as its own facts.
pub struct ImageMeta {
    spec: StepSpec,
}

impl ImageMeta {
    fn new() -> ImageMeta {
        ImageMeta {
            spec: StepSpec::new("image.meta", 1, Class::Io)
                .title("Picture metadata (EXIF)")
                .doc(
                    "What the camera wrote into the picture: make and model, lens, exposure, ISO, when it was \
                     taken, its orientation and its GPS fix (latitude, longitude, altitude), as the file's own \
                     facts. Reads JPEG, TIFF, camera RAW, HEIC, PNG and WebP.",
                )
                .group("take-in/metadata")
                .role(Role::Meta)
                .input(Port::new("file", PortType::File).doc("the resource's file"))
                .output(Port::new("facts", PortType::Facts))
                .accepts(images()),
        }
    }
}

#[async_trait::async_trait]
impl Step for ImageMeta {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this resource has no file to read").with_kind("no file")
        })?;
        let state = ctx.env.host.file_state(&path);
        if state != fusion_flow::FileState::Ok {
            return Err(StepError::from_file(state));
        }
        let facts = blocking(&ctx, move || {
            let mut facts = match exif::read(&path).map_err(step_error)? {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            if !facts.contains_key("width")
                && let Ok((w, h)) = fusion_images::image::image_dimensions(&path)
            {
                facts.insert("width".into(), json!(w));
                facts.insert("height".into(), json!(h));
            }
            Ok(Value::Object(facts))
        })
        .await?;
        let empty = facts.as_object().is_none_or(Map::is_empty);
        Ok(StepOutputs {
            facts: if empty {
                Vec::new()
            } else {
                vec![NewFacts {
                    source: FactSource::Embedded,
                    data: facts.clone(),
                    confidence: None,
                }]
            },
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ meta.place

/// `meta.place`: a GPS fix named offline.
pub struct Place {
    spec: StepSpec,
}

impl Place {
    fn new() -> Place {
        Place {
            spec: StepSpec::new("meta.place", 1, Class::Cpu)
                .title("Place from GPS")
                .doc(
                    "Names where a photo or video was taken, \"City, Region, Country\", from its GPS fix, with \
                     nothing sent anywhere: the nearest town in GeoNames' table of places over 1,000 people \
                     (built in; GeoNames, CC BY 4.0). Further than 50 km from a town, the place is the \
                     coordinates. The fix comes from image.meta's facts, or a video's QuickTime location tag.",
                )
                .group("take-in/metadata")
                .role(Role::Meta)
                .input(
                    Port::new("facts", PortType::Facts)
                        .optional()
                        .doc("facts with a GPS fix (image.meta's, meta.probe's); else the resource's own"),
                )
                .output(Port::new("facts", PortType::Facts))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                })
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Place {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let mut known: Map<String, Value> = ctx
            .resource
            .facts
            .iter()
            .map(|(k, f)| (k.clone(), f.value.clone()))
            .collect();
        if let Some(Value::Object(given)) = inputs.get("facts") {
            for (k, v) in given {
                known.insert(k.clone(), v.clone());
            }
        }
        let Some(fix) = place::fix_of(&Value::Object(known)) else {
            return Ok(StepOutputs::default().value("facts", json!({})));
        };
        let facts = blocking(&ctx, move || {
            let g = place::Gazetteer::embedded().map_err(StepError::crash)?;
            Ok(place::facts(g, fix))
        })
        .await?;
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}
