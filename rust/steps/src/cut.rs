//! `media.cut`: a recording cut by its words (ADR-192). The lines left out of its transcript are left out of the sound
//! and the picture, long silences can be shortened, and everything that stays keeps its sound and picture together.
//! ffmpeg and plain arithmetic, no model.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, Readiness, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Role, StepError};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::clips::{
    bad_param, base_args, codec_args, ffmpeg_exe, ffmpeg_ready, num, path_arg, run_ffmpeg,
    the_video, video_codec,
};
use crate::making::{
    EVEN, Said, duration_kept, recordings, shape_of, the_lines, transcript_in, work_dir,
};
use crate::meta::blocking;
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Cut::new())]
}

/// A stretch of the recording, in seconds.
pub type Span = (f64, f64);

/// A line that goes takes the quiet after it with it, when the next line starts this soon: what stays doesn't gain a
/// pause where the line was.
const NEAR: f64 = 1.5;
/// Lines that stay on their own keep this much round them, so a word's start or end isn't clipped.
const ROOM: f64 = 0.15;
/// The most places one copy can be cut at.
const MOST: usize = 2000;
/// A filter longer than this goes to ffmpeg in a file: Windows takes about 32,000 letters on a command line.
const INLINE: usize = 8000;

/// What to keep of a recording of `end` seconds: `picked` names lines by their times (a line is picked when its middle
/// is in one). They go, or with `only` they're what stays. Where nobody speaks for longer than `quiet` seconds, that
/// much is left (0: silences stay as they are).
pub fn kept(lines: &[Said], picked: &[Span], only: bool, quiet: f64, end: f64) -> Vec<Span> {
    let hit = |l: &Said| {
        let middle = f64::midpoint(l.t0, l.t1);
        picked.iter().any(|(a, b)| (*a..=*b).contains(&middle))
    };
    let stays: Vec<bool> = lines.iter().map(|l| hit(l) == only).collect();
    let mut gone: Vec<Span> = Vec::new();
    // (a stretch with no line in it is taken as it was given)
    if !only {
        gone.extend(picked.iter().filter(|(a, b)| {
            !lines
                .iter()
                .any(|l| (*a..=*b).contains(&f64::midpoint(l.t0, l.t1)))
        }));
    }
    let mut i = 0;
    while i < lines.len() {
        if stays[i] {
            i += 1;
            continue;
        }
        let first = i;
        while i < lines.len() && !stays[i] {
            i += 1;
        }
        let run = &lines[first..i];
        let said_until = lines[..first]
            .iter()
            .zip(&stays)
            .filter(|(_, s)| **s)
            .map(|(l, _)| l.t1)
            .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))));
        let next = lines.get(i).map(|l| l.t0);
        let last = run.iter().map(|l| l.t1).fold(0.0, f64::max);
        let (a, b) = if only {
            (
                said_until.map_or(0.0, |t| t + ROOM),
                next.map_or(end, |t| t - ROOM),
            )
        } else {
            (
                said_until.map_or(run[0].t0, |t| t.max(run[0].t0)),
                match next {
                    Some(n) if n - last <= NEAR => n,
                    _ => last,
                },
            )
        };
        gone.push((a, b));
    }
    if only && lines.first().is_some_and(hit) {
        gone.push((0.0, lines[0].t0 - ROOM));
    }
    if only && lines.last().is_some_and(hit) {
        gone.push((lines.iter().map(|l| l.t1).fold(0.0, f64::max) + ROOM, end));
    }
    if quiet > 0.0 {
        let mut until = None;
        for (l, _) in lines.iter().zip(&stays).filter(|(_, s)| **s) {
            match until {
                Some(u) if l.t0 - u > quiet => gone.push((u + quiet / 2.0, l.t0 - quiet / 2.0)),
                None if l.t0 > quiet => gone.push((0.0, l.t0 - quiet)),
                _ => {}
            }
            until = Some(until.map_or(l.t1, |u: f64| u.max(l.t1)));
        }
        if let Some(u) = until.filter(|u| end - u > quiet) {
            gone.push((u + quiet, end));
        }
    }
    gone.retain(|(a, b)| b - a > 0.02);
    gone.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out = Vec::new();
    let mut at = 0.0_f64;
    for (a, b) in gone {
        if a - at > 0.05 {
            out.push((at, a.min(end)));
        }
        at = at.max(b);
    }
    if end - at > 0.05 {
        out.push((at, end));
    }
    out
}

/// The two ffmpeg expressions for these stretches: which moments stay, and what time each has in the copy. The time is
/// worked out from the original's own, so sound and picture can't drift apart however many cuts there are.
fn expressions(keep: &[Span]) -> (String, String) {
    let which: Vec<String> = keep
        .iter()
        .map(|(a, b)| format!("gte(t,{a:.3})*lt(t,{b:.3})"))
        .collect();
    let mut before = 0.0;
    let mut back = String::new();
    for (a, b) in keep {
        if *a - before > 0.0 {
            back.push_str(&format!("-gte(T,{a:.3})*{:.3}", a - before));
        }
        before = *b;
    }
    (which.join("+"), format!("(T{back})/TB"))
}

pub struct Cut {
    spec: StepSpec,
}

impl Cut {
    pub fn new() -> Cut {
        Cut {
            spec: StepSpec::new("media.cut", 1, Class::Cpu)
                .title("Cut by its words")
                .doc(
                    "Makes a copy of a recording without the lines you leave out of its transcript, or with only the \
                     lines you pick. Long silences can be shortened too. Your original isn't changed.",
                )
                .group("take-in/audio")
                .role(Role::Derive)
                .input(Port::new("resource", PortType::Resource).doc("the recording"))
                .input(transcript_in())
                .output(Port::new("file", PortType::File).doc("the copy"))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "lines": {"type": "array", "default": [], "title": "Lines",
                                  "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                                  "description": "When each one starts and ends, in seconds: [[12.5, 15], [40, 42.2]]."},
                        "keep": {"type": "string", "enum": ["others", "these"], "default": "others", "title": "Keep",
                                 "description": "others: these lines are left out. these: only they stay."},
                        "quiet_s": {"type": "number", "minimum": 0, "maximum": 600, "default": 0,
                                    "title": "Longest silence (seconds)",
                                    "description": "Where nobody speaks for longer, this much is left. 0: silences stay as they are."}
                    }
                })),
        }
    }
}

impl Default for Cut {
    fn default() -> Cut {
        Cut::new()
    }
}

/// The lines asked for: pairs of times, each ending after it starts.
fn picked_of(p: &Value) -> Result<Vec<Span>, StepError> {
    p.get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|l| {
            let at = |i: usize| l.get(i).and_then(Value::as_f64).filter(|x| x.is_finite());
            match (at(0), at(1)) {
                (Some(a), Some(b)) if a >= 0.0 && b >= a => Ok((a, b)),
                _ => Err(bad_param(
                    "lines: each is when it starts and when it ends, in seconds, like [12.5, 15]",
                )),
            }
        })
        .collect()
}

/// ffmpeg run with a filter for its streams, from a file when it's long.
fn run_filter(
    exe: &str,
    before: &[String],
    filter: &str,
    after: &[String],
    dir: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<(), StepError> {
    let with = |how: &str, what: String| {
        let mut args = before.to_vec();
        args.extend([how.to_string(), what]);
        args.extend_from_slice(after);
        run_ffmpeg(exe, &args, cancel).map(|_| ())
    };
    if filter.len() <= INLINE {
        return with("-filter_complex", filter.to_string());
    }
    let file = dir.join("filter.txt");
    std::fs::write(&file, filter)
        .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
    // (a filter in a file is asked for in one way up to ffmpeg 6, and in another from 7)
    match with("-filter_complex_script", path_arg(&file)) {
        Err(e) if !cancel.is_cancelled() => {
            with("-/filter_complex", path_arg(&file)).map_err(|_| e)
        }
        other => other,
    }
}

#[async_trait::async_trait]
impl Step for Cut {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let picked = picked_of(ctx.params)?;
        let only = ctx.params.get("keep").and_then(Value::as_str) == Some("these");
        let quiet = num(ctx.params, "quiet_s", 0.0).max(0.0);
        if picked.is_empty() && (only || quiet <= 0.0) {
            return Err(bad_param(
                "nothing to cut: pick lines, or say how long a silence may be",
            ));
        }
        let (mut lines, _) = the_lines(&ctx, &inputs)?;
        if lines.is_empty() {
            return Err(StepError::permanent(
                "there are no words to cut by yet: transcribe the recording first",
            )
            .with_kind("no transcript"));
        }
        lines.sort_by(|a, b| a.t0.total_cmp(&b.t0));
        let long = duration_kept(&ctx)?;
        let video = ctx.resource.kind == "video";
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let (file, keep, end) = blocking(&ctx, move || {
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let shape = if video {
                Some(shape_of(&exe, &path, &cancel)?)
            } else {
                None
            };
            let said = lines.iter().map(|l| l.t1).fold(0.0, f64::max);
            let end = shape
                .as_ref()
                .and_then(|s| s.duration)
                .or(long)
                .unwrap_or(said)
                .max(said);
            let keep = kept(&lines, &picked, only, quiet, end);
            let left: f64 = keep.iter().map(|(a, b)| b - a).sum();
            if left < 0.2 {
                return Err(StepError::permanent("nothing would be left of it: leave out fewer lines")
                    .with_kind("nothing left"));
            }
            if end - left < 0.05 {
                return Err(StepError::permanent(
                    "nothing in it is cut: no line was at those times, and no silence is that long",
                )
                .with_kind("nothing to cut"));
            }
            if keep.len() > MOST {
                return Err(bad_param(&format!(
                    "{} cuts are more than the {MOST} one copy can have: allow longer silences",
                    keep.len()
                )));
            }
            let (which, when) = expressions(&keep);
            let mut filters = Vec::new();
            let mut maps = Vec::new();
            let sound = shape.as_ref().is_none_or(|s| s.sound);
            if let Some(s) = &shape {
                filters.push(format!(
                    "[0:v:0]select='{which}',setpts='{when}',{},{EVEN}[v]",
                    s.say_colours()
                ));
                maps.extend(["-map", "[v]"].map(String::from));
            }
            if sound {
                // (in small pieces, so a cut falls within a few thousandths of a second of where it was asked)
                filters.push(format!(
                    "[0:a:0]asetnsamples=n=128:p=0,aselect='{which}',asetpts='{when}',aresample=async=1:first_pts=0[a]"
                ));
                maps.extend(["-map", "[a]"].map(String::from));
            }
            let mut before = base_args();
            before.extend(["-i".into(), path_arg(&path)]);
            let mut after = maps;
            let out: PathBuf = if video {
                after.extend(codec_args(video_codec(&exe)));
                after.extend(["-pix_fmt", "yuv420p", "-fps_mode", "vfr"].map(String::from));
                dir.join("cut.mp4")
            } else {
                dir.join("cut.m4a")
            };
            if sound {
                after.extend(["-c:a", "aac", "-b:a", "192k"].map(String::from));
            }
            after.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
            run_filter(&exe, &before, &filters.join(";"), &after, &dir, &cancel)?;
            Ok((out, keep, end))
        })
        .await?;
        (ctx.progress)(1.0);
        let left: f64 = keep.iter().map(|(a, b)| b - a).sum();
        let round = |x: f64| (x * 1000.0).round() / 1000.0;
        let kept: Vec<Value> = keep
            .iter()
            .map(|(a, b)| json!([round(*a), round(*b)]))
            .collect();
        // each choice of lines is a copy of its own, beside the ones made before
        let key = format!(
            "cut={}",
            Sha256::digest(Value::Array(kept.clone()).to_string())
                .iter()
                .take(6)
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "cut".into(),
            key: key.clone(),
            mime: Some(if video { "video/mp4" } else { "audio/mp4" }.into()),
            file: Some(file),
            data: Some(json!({"kept": kept, "seconds": round(left), "of": round(end)})),
            ..NewDerivative::default()
        });
        Ok(out.value("file", crate::clips::video_ref("cut", &key)))
    }
}
