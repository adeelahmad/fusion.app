//! A whole video made larger and sharper (ADR-166).
//!
//! - `video.upscale` (make): `quick`, ffmpeg's own scaler, cleaned and sharpened a little, at about the speed the
//!   video plays; or `detail`, Real-ESRGAN on every picture, which draws in fine detail and takes seconds a picture
//!   without a fast GPU, so it takes a stretch at a time.

use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_images::enhance;
use fusion_images::image::RgbImage;
use serde_json::{Value, json};

use crate::blur::{Rewrite, follow, rewrite};
use crate::clips::{
    bad_param, base_args, codec_args, ffmpeg_exe, ffmpeg_ready, num, path_arg, run_ffmpeg,
    the_video, video_codec, video_ref, videos,
};
use crate::making::{EVEN, shape_of, work_dir};
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Enlarge::new())]
}

/// `video.upscale`.
pub struct Enlarge {
    spec: StepSpec,
}

/// The longest stretch `detail` works on at once, in seconds, unless more is asked for.
const DETAIL_S: f64 = 10.0;

impl Enlarge {
    pub fn new() -> Enlarge {
        Enlarge {
            spec: StepSpec::new("video.upscale", 1, Class::Cpu)
                .title("Enlarge the video")
                .doc(
                    "Makes a copy of a video 2 or 4 times larger, for an old or small one. Quick cleans, enlarges \
                     and sharpens a little, at about the speed the video plays, with no model. Detail redraws every \
                     picture with Real-ESRGAN (BSD-3-Clause, 70 MB, downloaded the first time): sharper, but it takes \
                     seconds a picture on an ordinary computer, so it does the first 10 seconds unless you give it \
                     another stretch. What it draws in is a guess: don't use it as evidence of what was there.",
                )
                .group("make/video")
                .role(Role::Make)
                .memory_mb(600)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("video", PortType::Video).doc("the larger copy"))
                .output(Port::new("facts", PortType::Facts).doc("enlarged: {how, width, height, start, end}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "how": {"type": "string", "enum": ["quick", "detail"], "default": "quick", "title": "How"},
                        "scale": {"type": "integer", "enum": [2, 4], "default": 2, "title": "Times larger"},
                        "max_side": {"type": "integer", "minimum": 256, "maximum": 7680, "default": 3840,
                                     "title": "Largest side", "description": "A larger result is scaled down to this (pixels)."},
                        "start": {"type": "number", "minimum": 0, "default": 0, "title": "From (s)"},
                        "seconds": {"type": "number", "minimum": 0, "default": 0, "title": "For (s)",
                                    "description": "0: to the end with quick, 10 seconds with detail."}
                    }
                })),
        }
    }
}

impl Default for Enlarge {
    fn default() -> Enlarge {
        Enlarge::new()
    }
}

/// The size a picture of `w` by `h` becomes: `scale` times larger, its longer side at most `most`, both sides even,
/// and never smaller than it was.
pub fn size_to(w: u32, h: u32, scale: u32, most: u32) -> (u32, u32) {
    let long = f64::from(w.max(h).max(1));
    let k = f64::from(scale).min(f64::from(most) / long).max(1.0);
    let side = |x: u32| ((f64::from(x) * k / 2.0).round() as u32 * 2).max(2);
    (side(w), side(h))
}

#[async_trait::async_trait]
impl Step for Enlarge {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let detail = p.get("how").and_then(Value::as_str) == Some("detail");
        let scale = num(p, "scale", 2.0) as u32;
        if enhance::upscale_model(scale).is_none() {
            return Err(bad_param("scale: 2 or 4"));
        }
        let most = num(p, "max_side", 3840.0).clamp(256.0, 7680.0) as u32;
        let start = num(p, "start", 0.0).max(0.0);
        let seconds = match num(p, "seconds", 0.0) {
            s if s > 0.0 => Some(s),
            _ if detail => Some(DETAIL_S),
            _ => None,
        };
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let (tx, rx) = tokio::sync::watch::channel(0.0f64);
        let work = tokio::task::spawn_blocking(move || {
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let shape = shape_of(&exe, &path, &cancel)?;
            if shape.duration.is_some_and(|d| start >= d) {
                return Err(bad_param("start: it's past the end of the video"));
            }
            let (w, h) = size_to(shape.width, shape.height, scale, most);
            if (w, h) == (shape.width, shape.height) {
                return Err(StepError::permanent(format!(
                    "the video is already {w} by {h}: allow a larger side than {most}"
                ))
                .with_kind("already large"));
            }
            // the end as it is: a stretch asked for past it stops at it
            let end = match (seconds, shape.duration) {
                (Some(s), Some(d)) => Some((start + s).min(d)),
                (Some(s), None) => Some(start + s),
                (None, d) => d,
            };
            let out = dir.join("enlarged.mp4");
            if detail {
                let opts = enhance::Upscale {
                    scale,
                    max_side: 0,
                    ..enhance::Upscale::default()
                };
                rewrite(
                    &Rewrite {
                        exe: &exe,
                        path: &path,
                        out: &out,
                        shape,
                        sound: None,
                        rgb_to: Some((w, h)),
                        span: (start, end),
                    },
                    &cancel,
                    &|x| {
                        let _ = tx.send(x);
                    },
                    &mut |_, data| {
                        let img =
                            RgbImage::from_raw(shape.width, shape.height, std::mem::take(data))
                                .ok_or_else(|| StepError::crash("a picture of the wrong size"))?;
                        let big = enhance::upscale(&img, &opts, &|| cancel.is_cancelled(), &|_| {})
                            .map_err(crate::restore::model_error)?;
                        let big = if big.dimensions() == (w, h) {
                            big
                        } else {
                            fusion_images::image::imageops::resize(
                                &big,
                                w,
                                h,
                                fusion_images::image::imageops::FilterType::Lanczos3,
                            )
                        };
                        *data = big.into_raw();
                        Ok(())
                    },
                )?;
            } else {
                let mut a = base_args();
                if start > 0.0 {
                    a.extend(["-ss".into(), format!("{start:.3}")]);
                }
                if let (Some(_), Some(e)) = (seconds, end) {
                    a.extend(["-t".into(), format!("{:.3}", (e - start).max(0.1))]);
                }
                a.extend(["-i".into(), path_arg(&path)]);
                a.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from));
                a.extend([
                    "-vf".into(),
                    format!(
                        "{},{EVEN},hqdn3d=1.5:1.5:4:4,scale={w}:{h}:flags=lanczos+accurate_rnd,unsharp=5:5:0.7:5:5:0",
                        shape.say_colours()
                    ),
                ]);
                a.extend(codec_args(video_codec(&exe)));
                a.extend(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"].map(String::from));
                a.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
                run_ffmpeg(&exe, &a, &cancel)?;
            }
            Ok((out, (w, h), end))
        });
        let (file, (w, h), end) = follow(&ctx, work, rx).await?;
        (ctx.progress)(1.0);
        let facts = json!({"enlarged": {"how": if detail { "detail" } else { "quick" }, "width": w, "height": h,
                                         "start": start, "end": end}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "enlarged".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(facts["enlarged"].clone()),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("video", video_ref("enlarged", ""))
            .value("facts", facts))
    }
}
