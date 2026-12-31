//! Pictures (plan §11, units P10 and P11; ADR-046): `image.ocr` reads the text on a video's keyframes or on a picture
//! with fusion-vision (pure Rust; its models downloaded on first use, pinned by checksum). Each picture's
//! lines are kept as an `ocr` derivative in ADR-044's results shape (`{"items": [{"text", "label", "box"}]}`, a box
//! as fractions of the picture) whose parent is the keyframe it was read from, and as `ocr` text at the frame's time,
//! so what was on screen is searchable beside what was said. The `engine` param picks Florence-2 instead (ADR-071),
//! which also reads handwriting.

use std::path::PathBuf;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewText, Readiness, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use fusion_reads::db;
use fusion_resources::DerivedStore;
use fusion_vision::ocr::{Line, Ocr};
use fusion_vision::{models, scripts};
use pycompat::Py;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app_of;
use crate::meta::file_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(ReadText::new())]
}

/// `image.ocr`: the text on a video's keyframes, or on a picture.
pub struct ReadText {
    spec: StepSpec,
}

/// One picture to read: a keyframe (its key and time) or the resource's own picture (no time).
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub key: String,
    pub t: Option<f64>,
    pub file: PathBuf,
    /// The keyframe it is, when it is one (the OCR's parent).
    pub keyframe: bool,
}

impl ReadText {
    fn new() -> ReadText {
        ReadText {
            spec: StepSpec::new("image.ocr", 2, Class::Cpu)
                .title("Read text (OCR)")
                .doc(
                    "The text on a video's keyframes (slides, documents and apps on a screen recording or a meeting) \
                     or on a picture, read on this computer. Each line is kept with where it is on the picture, and \
                     the text is searchable at the frame's time, beside what was said.",
                )
                .group("take-in/video")
                .role(Role::Extract)
                .input(
                    Port::new("frames", PortType::FrameSet)
                        .optional()
                        .doc("a video's keyframes (from Keyframes); without them, the picture itself"),
                )
                .output(Port::new("text", PortType::Text).doc("every line read, picture by picture"))
                .accepts(Predicate::Kind {
                    any: vec!["video".into(), "image".into()],
                })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_chars": {"type": "integer", "minimum": 1, "maximum": 20, "default": 2,
                                      "title": "Shortest line",
                                      "description": "Lines with fewer letters or digits than this are dropped (stray marks)."},
                        "engine": {"type": "string", "enum": ["ocrs", "florence-2", "apple"], "default": "ocrs",
                                   "title": "Reader",
                                   "x-names": {"ocrs": "Fusion's own", "florence-2": "Florence-2", "apple": "Apple's"},
                                   "description": "Fusion's own (31 MB, printed text, on photos \
                                                   too), Florence-2 (275 MB, slower; also reads \
                                                   handwriting), or Apple's (on a Mac: \
                                                   nothing to download, quick, handwriting too; another computer reads \
                                                   with Fusion's own)"},
                        "scripts": {"type": "string", "default": "auto", "title": "Scripts",
                                    "description": "Besides Latin letters, the scripts lines are also read in (Fusion's own reader only): \
                                                    auto (Arabic script, such as Urdu, the script of the file's \
                                                    language, and Gurmukhi Punjabi where a few lines tried have \
                                                    it), latin (Latin only), all, or names separated by commas: \
                                                    arabic, gurmukhi, devanagari, cyrillic, greek, korean, thai, \
                                                    tamil, telugu, chinese. Each is a model of 8 to 22 MB, downloaded once."}
                    }
                })),
        }
    }
}

/// Whether Fusion may download the OCR models: yes unless `FUSION_MODEL_DOWNLOAD` (or the `PYTTS_` name) says 0,
/// false, no or off.
pub fn download_allowed() -> bool {
    let env = fusion_config::Env::process();
    let off = ["0", "false", "no", "off"];
    fusion_config::brand::var_names("MODEL_DOWNLOAD")
        .iter()
        .filter_map(|name| env.non_empty(name))
        .all(|v| !off.contains(&v.trim().to_ascii_lowercase().as_str()))
}

/// The text readers let go when nobody has used them for this long; true when there were any.
pub fn let_go(unused: std::time::Duration) -> bool {
    fusion_vision::ocr::let_go(unused)
}

/// The words in one picture, a line each, outside any flow (a copied picture in the clipboard history). The
/// text-reading models in `home` are downloaded at the first use, unless downloads are off.
pub fn words_in(home: &std::path::Path, picture: &std::path::Path) -> Result<String, String> {
    let ocr = Ocr::shared(&models::dir_in(home), download_allowed()).map_err(|e| e.to_string())?;
    let lines = ocr.read_file(picture).map_err(|e| e.to_string())?;
    Ok(kept(lines, 2)
        .into_iter()
        .map(|l| l.text)
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(crate) fn models_dir(env: &StepEnv) -> Option<PathBuf> {
    app_of(env).map(|a| models::dir_in(&fusion_reads::api::home(&a.api)))
}

/// Where the other scripts' recognisers live (`<home>/models/ocr-scripts`, ADR-132).
pub fn scripts_dir(env: &StepEnv) -> Option<PathBuf> {
    app_of(env).map(|a| scripts::dir_in(&fusion_reads::api::home(&a.api).join("models")))
}

/// The scripts a step's `scripts` parameter asks for, with the resource's language (its `language` fact, a
/// BCP-47 tag) for `auto`.
pub fn wanted_scripts(ctx: &StepCtx<'_>) -> Vec<scripts::Wanted> {
    let param = ctx
        .params
        .get("scripts")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let language = ctx
        .resource
        .facts
        .get("language")
        .and_then(|f| f.value.as_str());
    scripts::wanted(param, language)
}

/// The lines worth keeping: at least `min_chars` letters or digits.
pub fn kept(lines: Vec<Line>, min_chars: usize) -> Vec<Line> {
    lines
        .into_iter()
        .filter(|l| l.text.chars().filter(|c| c.is_alphanumeric()).count() >= min_chars)
        .collect()
}

/// A picture's lines as ADR-044 results items.
pub fn items(lines: &[Line]) -> Value {
    Value::Array(
        lines
            .iter()
            .map(|l| json!({"text": l.text, "label": l.text, "box": l.bbox}))
            .collect(),
    )
}

/// The keyframes named by a `frames` input (`[{t, key}]`), with their files.
pub(crate) fn keyframes(ctx: &StepCtx<'_>, frames: &[Value]) -> Result<Vec<Picture>, StepError> {
    let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
    let st = app
        .api
        .store()
        .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))?;
    let store = DerivedStore::for_home(&fusion_reads::api::home(&app.api), &app.api.env);
    let mut out = Vec::new();
    for f in frames {
        let Some(key) = f.get("key").and_then(Value::as_str) else {
            continue;
        };
        let row = db::one(
            &st,
            "SELECT file FROM derivatives WHERE resource_id = ? AND kind = 'keyframe' AND key = ? AND file IS NOT NULL \
             ORDER BY id DESC LIMIT 1",
            &[Py::Int(ctx.resource.id.into()), Py::Str(key.into())],
        )
        .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))?;
        let Some(row) = row else { continue };
        let Ok(file) = store.readable(&db::at(&row, "file").to_str(), &ctx.work_dir) else {
            continue;
        };
        out.push(Picture {
            key: key.to_string(),
            t: f.get("t").and_then(Value::as_f64),
            file,
            keyframe: true,
        });
    }
    Ok(out)
}

/// Reads each picture with `read`, stopping when cancelled; `done(i)` after each. A picture that can't be read is
/// skipped.
pub fn read_all(
    read: &dyn Fn(&std::path::Path) -> Result<Vec<Line>, String>,
    pictures: &[Picture],
    min_chars: usize,
    cancel: &CancellationToken,
    done: &dyn Fn(usize),
) -> Result<Vec<(Picture, Vec<Line>)>, StepError> {
    let mut out = Vec::new();
    for (i, p) in pictures.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        match read(&p.file) {
            Ok(lines) => out.push((p.clone(), kept(lines, min_chars))),
            Err(e) => log::warn!("image.ocr: {}: {e}", p.file.display()),
        }
        done(i + 1);
    }
    Ok(out)
}

/// The step's outputs for what was read.
pub fn outputs(read: &[(Picture, Vec<Line>)]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    for (p, lines) in read {
        if lines.is_empty() {
            continue;
        }
        let text = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        out.derivatives.push(NewDerivative {
            kind: "ocr".into(),
            key: p.key.clone(),
            t0: p.t,
            parent: p.keyframe.then(|| format!("keyframe:{}", p.key)),
            data: Some(json!({"items": items(lines)})),
            ..NewDerivative::default()
        });
        out.texts.push(NewText {
            kind: "ocr".into(),
            text: text.clone(),
            t0: p.t,
            derivative: Some(format!("ocr:{}", p.key)),
            ..NewText::default()
        });
        all.push(text);
    }
    out.value("text", Value::String(all.join("\n\n")))
}

/// A picture's lines read by Florence-2 (ADR-071), top to bottom.
fn florence_lines(path: &std::path::Path) -> Result<Vec<Line>, String> {
    let ffmpeg = crate::image::ffmpeg_for(path).map_err(|e| e.message)?;
    let img = fusion_images::decode::first(path, ffmpeg.as_deref()).map_err(|e| e.message)?;
    let mut lines: Vec<Line> = fusion_images::florence::read_text(&img)
        .map_err(|e| e.message)?
        .into_iter()
        .map(|(text, b)| Line {
            text,
            bbox: b.map(|v| (f64::from(v) * 10_000.0).round() / 10_000.0),
        })
        .collect();
    lines.sort_by(|a, b| a.bbox[1].total_cmp(&b.bbox[1]));
    Ok(lines)
}

fn blocked(e: &str) -> StepError {
    StepError::blocked("ocr models", e)
}

#[async_trait::async_trait]
impl Step for ReadText {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        if download_allowed() || models_dir(env).is_some_and(|d| models::present(&d)) {
            Readiness::Ready
        } else {
            Readiness::Blocked("ocr models".into())
        }
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let min_chars = ctx
            .params
            .get("min_chars")
            .and_then(Value::as_u64)
            .map_or(2, |n| n.clamp(1, 20) as usize);
        let pictures = match inputs.get("frames").and_then(Value::as_array) {
            Some(frames) => keyframes(&ctx, frames)?,
            None if ctx.resource.kind == "image" => {
                let file = file_of(&ctx).ok_or_else(|| {
                    StepError::permanent("this resource has no file to read").with_kind("no file")
                })?;
                vec![Picture {
                    key: "image".into(),
                    t: None,
                    file,
                    keyframe: false,
                }]
            }
            None => Vec::new(),
        };
        if pictures.is_empty() {
            (ctx.progress)(1.0);
            return Ok(StepOutputs::default().value("text", Value::String(String::new())));
        }
        let engine = ctx.params.get("engine").and_then(Value::as_str);
        let florence = engine == Some("florence-2");
        let apple = engine == Some("apple") && fusion_vision::apple::here();
        let dir = models_dir(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let scripts_at =
            scripts_dir(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let wanted = wanted_scripts(&ctx);
        let cancel = ctx.cancel.clone();
        let total = pictures.len();
        let (tx, mut rx) = tokio::sync::watch::channel(0usize);
        let work = tokio::task::spawn_blocking(move || {
            let done = |i| {
                let _ = tx.send(i);
            };
            if florence {
                return read_all(&florence_lines, &pictures, min_chars, &cancel, &done);
            }
            if apple {
                let read = |p: &std::path::Path| {
                    fusion_vision::apple::read_file(p).map_err(|e| e.to_string())
                };
                return read_all(&read, &pictures, min_chars, &cancel, &done);
            }
            let ocr = Ocr::shared(&dir, download_allowed()).map_err(|e| blocked(&e.0))?;
            let recs = scripts::shared(&scripts_at, &wanted, download_allowed());
            read_all(
                &|p| ocr.read_file_in(p, &recs).map_err(|e| e.to_string()),
                &pictures,
                min_chars,
                &cancel,
                &done,
            )
        });
        tokio::pin!(work);
        let read = loop {
            tokio::select! {
                done = &mut work => break done.map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))??,
                changed = rx.changed() => {
                    if changed.is_err() {
                        break (&mut work).await.map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))??;
                    }
                    (ctx.progress)(*rx.borrow() as f64 / total as f64);
                }
            }
        };
        (ctx.progress)(1.0);
        Ok(outputs(&read))
    }
}

impl ReadText {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> ReadText {
        ReadText::new()
    }
}
