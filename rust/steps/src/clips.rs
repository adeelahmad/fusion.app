//! Video as atomic nodes (ADR-087): the pieces `video.keyframes` bundles, and what the owner's video-analysis
//! scripts did, each a node of its own. No model: ffmpeg and plain arithmetic.
//!
//! - `video.frames` (derive): a frame every so often (or so many a second), nothing dropped: `keyframe`
//!   derivatives, so every frame node (OCR, objects, faces, captions) reads them.
//! - `video.cuts` (derive): shot boundaries from every frame (ffmpeg's scene score), as shots `[{start, end}]`.
//! - `frames.dedupe` (derive): near-repeat frames left out of a frame list (the rule `video.keyframes` uses).
//! - `video.motion` (extract): how much the picture moves over time (frame differencing, or brightness histograms),
//!   the moments it jumps (events) and the still stretches.
//! - `video.clip` (derive): a stretch of the video as a file of its own.
//! - `video.summary` (make): a short reel of each scene's first seconds.
//! - `frames.video` (make): frames back into a video (a timelapse).
//! - `frames.pdf` (make): frames as a PDF, a page each with its time.
//! - `objects.track` (extract): objects found on keyframes followed from frame to frame (boxes overlapping), each
//!   track with its label, when it was seen and its boxes.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::meta::{blocking, file_of};
use crate::video::{Sampling, clock, extract, ffmpeg_setting, frame_key, keep_mask};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Frames::new()),
        Arc::new(Cuts::new()),
        Arc::new(Dedupe::new()),
        Arc::new(Motion::new()),
        Arc::new(Clip::new()),
        Arc::new(Summary::new()),
        Arc::new(FramesVideo::new()),
        Arc::new(FramesPdf::new()),
        Arc::new(Track::new()),
    ]
}

const GROUP: &str = "take-in/video";

pub(crate) fn videos() -> Predicate {
    Predicate::Kind {
        any: vec!["video".into()],
    }
}

pub(crate) fn frames_in() -> Port {
    Port::new("frames", PortType::FrameSet)
        .doc("a video's frames (from Keyframes or Frames): `[{t, key}]`")
}

pub(crate) fn ffmpeg_ready(env: &StepEnv) -> Readiness {
    if fusion_reads::tools::find("ffmpeg", &ffmpeg_setting(env)).is_some()
        || fusion_reads::fetch_ffmpeg::allowed(&fusion_config::Env::process())
    {
        Readiness::Ready
    } else {
        Readiness::Blocked("ffmpeg".into())
    }
}

/// ffmpeg, found or fetched (ADR-032).
pub(crate) fn ffmpeg_exe(setting: &str) -> Result<String, StepError> {
    fusion_reads::tools::need_ffmpeg(setting).map_err(|e| StepError::blocked("ffmpeg", e.message))
}

pub(crate) fn the_video(ctx: &StepCtx<'_>) -> Result<PathBuf, StepError> {
    file_of(ctx).ok_or_else(|| {
        StepError::permanent("this resource has no file to read").with_kind("no file")
    })
}

pub(crate) fn num(p: &Value, k: &str, or: f64) -> f64 {
    p.get(k)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .unwrap_or(or)
}

pub(crate) fn bad_param(m: &str) -> StepError {
    StepError::permanent(m.to_string()).with_kind("params")
}

/// The longest one ffmpeg run may take.
const FF_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

/// Runs ffmpeg with `args`, stopping when cancelled: its stdout and stderr, or why it failed.
pub fn run_ffmpeg(
    exe: &str,
    args: &[String],
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String), StepError> {
    run_ffmpeg_in(exe, args, None, cancel)
}

/// [`run_ffmpeg`] from the folder `dir` (a filter that names a file reads it there, with no path to escape).
pub fn run_ffmpeg_in(
    exe: &str,
    args: &[String],
    dir: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, String), StepError> {
    let mut cmd = Command::new(exe);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StepError::blocked("ffmpeg", format!("ffmpeg can't be started: {e}")))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut b);
        }
        b
    });
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut b);
        }
        b
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if cancel.is_cancelled() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StepError::cancelled());
            }
            Ok(None) if started.elapsed() > FF_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StepError::transient("ffmpeg took over 6 hours").with_kind("timeout"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(e) => return Err(StepError::transient(format!("ffmpeg: {e}"))),
        }
    };
    let stdout = reader.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    if !status.success() {
        return Err(why_failed(&said, &status.to_string()));
    }
    Ok((stdout, said))
}

/// Why ffmpeg failed, from what it said.
pub(crate) fn why_failed(said: &str, status: &str) -> StepError {
    if said.contains("matches no streams")
        || said.contains("Stream specifier ':v:0'")
        || said.contains("does not contain any stream")
    {
        return StepError::permanent("this file has no picture").with_kind("no video");
    }
    let last = said
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(status)
        .trim();
    StepError::permanent(format!("ffmpeg couldn't do it: {last}")).with_kind("unreadable")
}

pub(crate) fn base_args() -> Vec<String> {
    ["-nostdin", "-hide_banner", "-loglevel", "info", "-y"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

pub(crate) fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The video's length, from what ffmpeg says about its input (`Duration: 00:01:02.50`).
pub fn duration_said(stderr: &str) -> Option<f64> {
    let at = stderr.find("Duration: ")? + "Duration: ".len();
    let hms = stderr[at..].split(',').next()?.trim();
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// The encoder for videos Fusion writes: H.264 when this ffmpeg has it, else MPEG-4 part 2 (every build has it).
pub(crate) fn video_codec(exe: &str) -> &'static str {
    let has_x264 = Command::new(exe)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"))
        .unwrap_or(false);
    if has_x264 { "libx264" } else { "mpeg4" }
}

pub(crate) fn codec_args(codec: &str) -> Vec<String> {
    let q: &[&str] = if codec == "libx264" {
        &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"]
    } else {
        &["-c:v", "mpeg4", "-q:v", "4"]
    };
    q.iter().map(|s| s.to_string()).collect()
}

pub(crate) fn video_ref(kind: &str, key: &str) -> Value {
    json!({"derivative": {"kind": kind, "key": key}})
}

// ------------------------------------------------------------------------------------------------ video.frames

/// `video.frames`: a frame every so often, nothing dropped.
pub struct Frames {
    spec: StepSpec,
}

/// What `video.frames` is asked for: a frame every `every_s` (or `fps` a second), at most `max_frames`, `max_px`.
pub fn frames_sampling(p: &Value) -> Result<Sampling, StepError> {
    let fps = num(p, "fps", 0.0);
    let every_s = if fps > 0.0 {
        1.0 / fps
    } else {
        num(p, "every_s", 1.0)
    };
    if !(0.04..=86_400.0).contains(&every_s) {
        return Err(bad_param(
            "every_s: from 0.04 seconds (25 a second) to a day",
        ));
    }
    let max_px = p.get("max_px").and_then(Value::as_u64).unwrap_or(1280);
    if !(64..=8192).contains(&max_px) {
        return Err(bad_param("max_px: 64 to 8192 pixels"));
    }
    Ok(Sampling {
        every_s,
        scene: 0.0,
        dedupe: 0,
        max_frames: usize::try_from(p.get("max_frames").and_then(Value::as_u64).unwrap_or(2000))
            .unwrap_or(usize::MAX),
        max_px: u32::try_from(max_px).unwrap_or(1280),
    })
}

impl Frames {
    pub fn new() -> Frames {
        Frames {
            spec: StepSpec::new("video.frames", 1, Class::Cpu)
                .title("Frames")
                .doc(
                    "Takes a frame from the video every so often (every 1 s by default, or so many a second), and \
                     keeps every one: no scene detection and no near repeats dropped (Keyframes does those; Shot \
                     cuts and Drop repeats are their own nodes). Every frame node (Read text, Objects, Faces, \
                     Describe) reads these frames.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("frames", PortType::FrameSet).doc("[{t, key}]"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "every_s": {"type": "number", "minimum": 0.04, "default": 1, "title": "Every (s)",
                                    "description": "A frame this often, in seconds."},
                        "fps": {"type": "number", "minimum": 0, "maximum": 25, "default": 0, "title": "Or a second",
                                "description": "Frames a second instead (0: use Every)."},
                        "max_frames": {"type": "integer", "minimum": 0, "default": 2000, "title": "At most",
                                       "description": "Frames from one video (0: no limit)."},
                        "max_px": {"type": "integer", "minimum": 64, "maximum": 8192, "default": 1280,
                                   "title": "Size", "description": "The longer side of a frame, at most (pixels)."}
                    }
                })),
        }
    }
}

impl Default for Frames {
    fn default() -> Frames {
        Frames::new()
    }
}

#[async_trait::async_trait]
impl Step for Frames {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let sampling = frames_sampling(ctx.params)?;
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.join("frames");
        let cancel = ctx.cancel.clone();
        let frames = blocking(&ctx, move || {
            extract(&ffmpeg_exe(&setting)?, &path, &dir, &sampling, &cancel)
        })
        .await?;
        (ctx.progress)(1.0);
        let mut out = StepOutputs::default();
        let mut listed = Vec::new();
        for f in &frames {
            let key = frame_key(f.t);
            listed.push(json!({"t": f.t, "key": key}));
            out.derivatives.push(NewDerivative {
                kind: "keyframe".into(),
                key,
                t0: Some(f.t),
                mime: Some("image/jpeg".into()),
                file: Some(f.file.clone()),
                data: Some(json!({"dhash": format!("{:016x}", f.hash), "luma": f.luma})),
                ..NewDerivative::default()
            });
        }
        Ok(out.value("frames", Value::Array(listed)))
    }
}

// ------------------------------------------------------------------------------------------------ video.cuts

/// The times ffmpeg's `select` let through, from showinfo.
fn shown(stderr: &str) -> Vec<f64> {
    crate::video::shown_times(stderr)
}

/// Shots from cut times and the video's length: `[start, end)` each, a shot shorter than `min_s` joined to the one
/// before it.
pub fn shots_of(cuts: &[f64], duration: Option<f64>, min_s: f64) -> Vec<(f64, Option<f64>)> {
    let mut starts = vec![0.0];
    let mut sorted: Vec<f64> = cuts
        .iter()
        .copied()
        .filter(|t| t.is_finite() && *t > 0.0)
        .collect();
    sorted.sort_by(f64::total_cmp);
    for t in sorted {
        let last = starts.last().copied().unwrap_or(0.0);
        if t - last >= min_s {
            starts.push(t);
        }
    }
    if let Some(d) = duration
        && starts.len() > 1
        && starts.last().is_some_and(|s| d - s < min_s)
    {
        starts.pop();
    }
    let mut out = Vec::new();
    for (i, s) in starts.iter().enumerate() {
        out.push((*s, starts.get(i + 1).copied().or(duration)));
    }
    out
}

/// `video.cuts`: shot boundaries from every frame.
pub struct Cuts {
    spec: StepSpec,
}

impl Cuts {
    pub fn new() -> Cuts {
        Cuts {
            spec: StepSpec::new("video.cuts", 1, Class::Cpu)
                .title("Shot cuts")
                .doc(
                    "Finds where the video cuts from one shot to the next, looking at every frame (ffmpeg's scene \
                     score; no model), and cuts it into shots. Scenes does the same from keyframes only; this one \
                     needs no frames first and catches short shots. A shot shorter than the shortest is joined to \
                     the one before it.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("scenes", PortType::Scenes).doc("the shots: [{start, end, keys: []}]"))
                .output(Port::new("spans", PortType::Spans).doc("the shots as spans"))
                .output(Port::new("facts", PortType::Facts).doc("shots: how many"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "threshold": {"type": "number", "minimum": 0.01, "maximum": 1, "default": 0.3,
                                      "title": "How different", "description": "ffmpeg's scene score a cut needs (0..1)."},
                        "min_s": {"type": "number", "minimum": 0, "default": 1, "title": "Shortest shot (s)"}
                    }
                })),
        }
    }
}

impl Default for Cuts {
    fn default() -> Cuts {
        Cuts::new()
    }
}

/// ffmpeg's arguments for cuts: every frame scored, those over `threshold` shown, nothing written.
pub fn cuts_args(input: &Path, threshold: f64) -> Vec<String> {
    let mut a = base_args();
    a.extend([
        "-i".into(),
        path_arg(input),
        "-map".into(),
        "0:v:0".into(),
        "-vf".into(),
    ]);
    a.push(format!(
        "scale=160:-2,select='gt(scene\\,{threshold:.3})',showinfo"
    ));
    a.extend([
        "-fps_mode".into(),
        "passthrough".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);
    a
}

/// The outputs for shots: a `shot` derivative each, `scenes`, `spans` and the fact `shots`.
fn shot_outputs(shots: &[(f64, Option<f64>)]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut scenes = Vec::new();
    let mut spans = Vec::new();
    for (i, (a, b)) in shots.iter().enumerate() {
        let v = json!({"start": a, "end": b, "keys": []});
        out.derivatives.push(NewDerivative {
            kind: "shot".into(),
            key: format!("shot={:03}", i + 1),
            t0: Some(*a),
            t1: *b,
            data: Some(v.clone()),
            ..NewDerivative::default()
        });
        scenes.push(v);
        spans.push(json!([a, b]));
    }
    let facts = json!({"shots": shots.len()});
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    out.value("scenes", Value::Array(scenes))
        .value("spans", json!({"spans": spans}))
        .value("facts", facts)
}

#[async_trait::async_trait]
impl Step for Cuts {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let threshold = num(ctx.params, "threshold", 0.3);
        if !(0.01..=1.0).contains(&threshold) {
            return Err(bad_param("threshold: 0.01 to 1"));
        }
        let min_s = num(ctx.params, "min_s", 1.0).max(0.0);
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let shots = blocking(&ctx, move || {
            let (_, said) = run_ffmpeg(
                &ffmpeg_exe(&setting)?,
                &cuts_args(&path, threshold),
                &cancel,
            )?;
            Ok(shots_of(&shown(&said), duration_said(&said), min_s))
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(shot_outputs(&shots))
    }
}

// ------------------------------------------------------------------------------------------------ frames.dedupe

/// `frames.dedupe`: near repeats left out of a frame list.
pub struct Dedupe {
    spec: StepSpec,
}

impl Dedupe {
    pub fn new() -> Dedupe {
        Dedupe {
            spec: StepSpec::new("frames.dedupe", 1, Class::Cpu)
                .title("Drop repeats")
                .doc(
                    "Leaves out frames that look like one just before them (their difference hashes this close and \
                     the brightness alike), so a still slide or a paused screen is looked at once. The rule Keyframes \
                     uses, as a node of its own; the frames stay in the store.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(frames_in())
                .output(Port::new("frames", PortType::FrameSet).doc("the frames kept: [{t, key}]"))
                .output(Port::new("facts", PortType::Facts).doc("frames_kept, frames_dropped"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "distance": {"type": "integer", "minimum": 0, "maximum": 64, "default": 6,
                                     "title": "Near repeats", "description": "Frames this close (bits of 64) to a recent one are dropped."}
                    }
                })),
        }
    }
}

impl Default for Dedupe {
    fn default() -> Dedupe {
        Dedupe::new()
    }
}

/// A picture's difference hash and mean brightness.
fn look_of(file: &Path) -> Option<(u64, u8)> {
    let img = fusion_images::decode::first(file, None).ok()?;
    let grey = img
        .resize_exact(9, 8, fusion_images::image::imageops::FilterType::Triangle)
        .to_luma8();
    Some((
        fusion_images::phash::dhash(&img),
        crate::video::mean(grey.as_raw()),
    ))
}

#[async_trait::async_trait]
impl Step for Dedupe {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let distance = u32::try_from(
            ctx.params
                .get("distance")
                .and_then(Value::as_u64)
                .unwrap_or(6),
        )
        .unwrap_or(64)
        .min(64);
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut pictures = crate::vision::keyframes(&ctx, &frames)?;
        pictures.sort_by(|a, b| a.t.unwrap_or(0.0).total_cmp(&b.t.unwrap_or(0.0)));
        let cancel = ctx.cancel.clone();
        let kept = blocking(&ctx, move || {
            let mut looks = Vec::new();
            let mut seen = Vec::new();
            for p in pictures {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                if let Some(l) = look_of(&p.file) {
                    looks.push(l);
                    seen.push(json!({"t": p.t, "key": p.key}));
                }
            }
            let keep = keep_mask(&looks, distance);
            Ok(seen
                .into_iter()
                .zip(keep)
                .filter_map(|(f, k)| k.then_some(f))
                .collect::<Vec<Value>>())
        })
        .await?;
        let facts = json!({"frames_kept": kept.len(), "frames_dropped": frames.len().saturating_sub(kept.len())});
        Ok(StepOutputs::default()
            .value("frames", Value::Array(kept))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ video.motion

/// The side of the small grey picture motion is measured on.
const MOTION_PX: usize = 64;

/// How a picture changes from one sample to the next: `diff` (mean absolute difference of the grey pictures) or
/// `histogram` (chi-square distance of their 32-bin brightness histograms, the scripts' event detection).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionMethod {
    Diff,
    Histogram,
}

fn histogram(grey: &[u8]) -> [f64; 32] {
    let mut h = [0.0f64; 32];
    for &b in grey {
        h[usize::from(b / 8)] += 1.0;
    }
    let n = grey.len().max(1) as f64;
    for v in &mut h {
        *v /= n;
    }
    h
}

/// The change between two grey pictures of the same size, 0 (the same) up.
pub fn change(a: &[u8], b: &[u8], method: MotionMethod) -> f64 {
    match method {
        MotionMethod::Diff => {
            if a.is_empty() {
                return 0.0;
            }
            let sum: u64 = a
                .iter()
                .zip(b)
                .map(|(x, y)| u64::from(x.abs_diff(*y)))
                .sum();
            sum as f64 / (a.len() as f64 * 255.0)
        }
        MotionMethod::Histogram => {
            let (ha, hb) = (histogram(a), histogram(b));
            ha.iter()
                .zip(hb.iter())
                .map(|(x, y)| {
                    if x + y > 0.0 {
                        (x - y) * (x - y) / (x + y)
                    } else {
                        0.0
                    }
                })
                .sum::<f64>()
                / 2.0
        }
    }
}

/// What motion found: a score per sample (`(t, score)`), the events (spans where it jumps over `k` times the mean,
/// and over `floor`) and the still spans (under `still` for `min_still_s` or longer).
#[derive(Clone, Debug, PartialEq)]
pub struct MotionFound {
    pub scores: Vec<(f64, f64)>,
    pub mean: f64,
    pub peak: f64,
    pub events: Vec<(f64, f64)>,
    pub still: Vec<(f64, f64)>,
}

/// Scores, events and still spans from grey pictures `px * px` a sample, `step_s` apart.
#[expect(
    clippy::too_many_arguments,
    reason = "the node's params, each named at the call"
)]
pub fn motion_of(
    grey: &[u8],
    px: usize,
    step_s: f64,
    method: MotionMethod,
    k: f64,
    floor: f64,
    still_at: f64,
    min_still_s: f64,
) -> MotionFound {
    let size = px * px;
    let n = grey.len().checked_div(size).unwrap_or(0);
    let mut scores = Vec::new();
    for i in 1..n {
        let (a, b) = (
            &grey[(i - 1) * size..i * size],
            &grey[i * size..(i + 1) * size],
        );
        scores.push((i as f64 * step_s, change(a, b, method)));
    }
    let mean = if scores.is_empty() {
        0.0
    } else {
        scores.iter().map(|s| s.1).sum::<f64>() / scores.len() as f64
    };
    let peak = scores.iter().map(|s| s.1).fold(0.0, f64::max);
    let over = (mean * k).max(floor);
    let spans = |test: &dyn Fn(f64) -> bool| -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for &(t, s) in &scores {
            if test(s) {
                match out.last_mut() {
                    Some(last) if t - last.1 <= step_s * 1.5 => last.1 = t,
                    _ => out.push((t - step_s, t)),
                }
            }
        }
        out
    };
    let events = spans(&|s| s > over);
    let still = spans(&|s| s < still_at)
        .into_iter()
        .filter(|(a, b)| b - a >= min_still_s)
        .collect();
    let r = |x: f64| (x * 10_000.0).round() / 10_000.0;
    MotionFound {
        scores: scores.into_iter().map(|(t, s)| (r(t), r(s))).collect(),
        mean: r(mean),
        peak: r(peak),
        events,
        still,
    }
}

/// `video.motion`: how much the picture moves, when it jumps, when it is still.
pub struct Motion {
    spec: StepSpec,
}

impl Motion {
    pub fn new() -> Motion {
        Motion {
            spec: StepSpec::new("video.motion", 1, Class::Cpu)
                .title("Motion")
                .doc(
                    "How much the picture moves over time, from small grey frames a few times a second (the mean \
                     difference from one to the next, or how much their brightness histograms differ): the score at \
                     each moment, the events where it jumps well above the usual (someone walks in, a screen \
                     changes) and the stretches where nothing moves. Frame differencing, not optical flow; no model.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("motion", PortType::Json).doc("[{t, score}]"))
                .output(Port::new("events", PortType::Spans).doc("when it jumps"))
                .output(Port::new("still", PortType::Spans).doc("when nothing moves"))
                .output(Port::new("facts", PortType::Facts).doc("motion: {mean, peak, events, still_s}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "fps": {"type": "number", "minimum": 0.1, "maximum": 30, "default": 2, "title": "Looks a second"},
                        "method": {"type": "string", "enum": ["diff", "histogram"], "default": "diff", "title": "Measure"},
                        "k": {"type": "number", "minimum": 1, "default": 1.5, "title": "Event at (× usual)",
                              "description": "An event is a change this many times the video's mean."},
                        "floor": {"type": "number", "minimum": 0, "default": 0.02, "title": "Smallest event",
                                  "description": "A change under this is never an event (0..1)."},
                        "still_at": {"type": "number", "minimum": 0, "default": 0.004, "title": "Still under"},
                        "min_still_s": {"type": "number", "minimum": 0, "default": 5, "title": "Still for (s)"}
                    }
                })),
        }
    }
}

impl Default for Motion {
    fn default() -> Motion {
        Motion::new()
    }
}

/// ffmpeg's arguments: `fps` small grey pictures a second, raw, on stdout.
pub fn motion_args(input: &Path, fps: f64) -> Vec<String> {
    let mut a = base_args();
    a.extend([
        "-i".into(),
        path_arg(input),
        "-map".into(),
        "0:v:0".into(),
        "-vf".into(),
    ]);
    a.push(format!(
        "fps={fps:.3},scale={MOTION_PX}:{MOTION_PX}:flags=area,format=gray"
    ));
    a.extend(["-f".into(), "rawvideo".into(), "pipe:1".into()]);
    a
}

fn spans_json(s: &[(f64, f64)]) -> Value {
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    json!({"spans": s.iter().map(|(a, b)| json!([r(*a), r(*b)])).collect::<Vec<_>>()})
}

#[async_trait::async_trait]
impl Step for Motion {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let fps = num(p, "fps", 2.0);
        if !(0.1..=30.0).contains(&fps) {
            return Err(bad_param("fps: 0.1 to 30 looks a second"));
        }
        let method = match p.get("method").and_then(Value::as_str).unwrap_or("diff") {
            "histogram" => MotionMethod::Histogram,
            _ => MotionMethod::Diff,
        };
        let (k, floor) = (num(p, "k", 1.5).max(1.0), num(p, "floor", 0.02).max(0.0));
        let (still_at, min_still_s) = (num(p, "still_at", 0.004), num(p, "min_still_s", 5.0));
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let found = blocking(&ctx, move || {
            let (grey, _) = run_ffmpeg(&ffmpeg_exe(&setting)?, &motion_args(&path, fps), &cancel)?;
            Ok(motion_of(
                &grey,
                MOTION_PX,
                1.0 / fps,
                method,
                k,
                floor,
                still_at,
                min_still_s,
            ))
        })
        .await?;
        (ctx.progress)(1.0);
        let series: Vec<Value> = found
            .scores
            .iter()
            .map(|(t, s)| json!({"t": t, "score": s}))
            .collect();
        let still_s: f64 = found.still.iter().map(|(a, b)| b - a).sum();
        let facts = json!({"motion": {"mean": found.mean, "peak": found.peak, "events": found.events.len(),
                                       "still_s": (still_s * 10.0).round() / 10.0}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "motion".into(),
            data: Some(
                json!({"scores": series, "events": spans_json(&found.events)["spans"],
                              "still": spans_json(&found.still)["spans"]}),
            ),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("motion", Value::Array(series))
            .value("events", spans_json(&found.events))
            .value("still", spans_json(&found.still))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ video.clip

/// A span from an input: `{"spans": [[a, b], ...]}` (the first), `[a, b]`, or `{start, end}`.
pub fn span_of(v: Option<&Value>) -> Option<(f64, Option<f64>)> {
    let v = v?;
    let pair = |a: &Value| -> Option<(f64, Option<f64>)> {
        let l = a.as_array()?;
        Some((l.first()?.as_f64()?, l.get(1).and_then(Value::as_f64)))
    };
    if let Some(s) = v
        .get("spans")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
    {
        return pair(s);
    }
    if v.is_array() {
        return pair(v);
    }
    Some((
        v.get("start")?.as_f64()?,
        v.get("end").and_then(Value::as_f64),
    ))
}

/// `video.clip`: a stretch of the video as a file of its own.
pub struct Clip {
    spec: StepSpec,
}

impl Clip {
    pub fn new() -> Clip {
        Clip {
            spec: StepSpec::new("video.clip", 1, Class::Cpu)
                .title("Clip")
                .doc(
                    "Cuts a stretch of the video (from start to end, or the first span that comes in) into a file \
                     of its own, kept with the video. Copying is instant but starts at the keyframe before; \
                     re-encoding is exact.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .input(Port::new("span", PortType::Any).optional().doc("a span: [start, end], {start, end} or spans"))
                .output(Port::new("clip", PortType::Video).doc("the clip"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "start": {"type": "number", "minimum": 0, "default": 0, "title": "From (s)"},
                        "end": {"type": "number", "minimum": 0, "default": 10, "title": "To (s)"},
                        "exact": {"type": "boolean", "default": false, "title": "Exact (re-encode)"}
                    }
                })),
        }
    }
}

impl Default for Clip {
    fn default() -> Clip {
        Clip::new()
    }
}

pub(crate) fn clip_args(
    exe: &str,
    input: &Path,
    a: f64,
    b: Option<f64>,
    exact: bool,
    out: &Path,
) -> Vec<String> {
    let mut args = base_args();
    args.extend([
        "-ss".into(),
        format!("{a:.3}"),
        "-i".into(),
        path_arg(input),
    ]);
    if let Some(b) = b {
        args.extend(["-t".into(), format!("{:.3}", (b - a).max(0.04))]);
    }
    args.extend([
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a:0?".into(),
    ]);
    if exact {
        args.extend(codec_args(video_codec(exe)));
        args.extend([
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
        ]);
    } else {
        args.extend(["-c".into(), "copy".into()]);
    }
    args.extend(["-movflags".into(), "+faststart".into(), path_arg(out)]);
    args
}

#[async_trait::async_trait]
impl Step for Clip {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (a, b) = span_of(inputs.get("span")).unwrap_or((
            num(ctx.params, "start", 0.0),
            Some(num(ctx.params, "end", 10.0)),
        ));
        if a < 0.0 || b.is_some_and(|b| b <= a) {
            return Err(bad_param("the clip's end must come after its start"));
        }
        let exact = ctx
            .params
            .get("exact")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let key = format!(
            "s={a:.3}-{}",
            b.map_or("end".to_string(), |b| format!("{b:.3}"))
        );
        let file = blocking(&ctx, move || {
            std::fs::create_dir_all(&dir)
                .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let out = dir.join("clip.mp4");
            let exe = ffmpeg_exe(&setting)?;
            run_ffmpeg(&exe, &clip_args(&exe, &path, a, b, exact, &out), &cancel)?;
            Ok(out)
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "clip".into(),
            key: key.clone(),
            t0: Some(a),
            t1: b,
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(json!({"start": a, "end": b, "exact": exact})),
            ..NewDerivative::default()
        });
        Ok(out.value("clip", video_ref("clip", &key)))
    }
}

// ------------------------------------------------------------------------------------------------ video.summary

/// The parts of a summary: each scene's first `each_s` seconds (or all of a shorter scene), at most `max_parts`
/// spread over the video.
pub fn summary_parts(
    scenes: &[(f64, Option<f64>)],
    each_s: f64,
    max_parts: usize,
) -> Vec<(f64, f64)> {
    let mut parts: Vec<(f64, f64)> = scenes
        .iter()
        .map(|(a, b)| (*a, b.map_or(a + each_s, |b| (a + each_s).min(b))))
        .filter(|(a, b)| b > a)
        .collect();
    if max_parts > 0 && parts.len() > max_parts {
        let n = parts.len();
        parts = (0..max_parts).map(|i| parts[i * n / max_parts]).collect();
    }
    parts
}

/// `video.summary`: a short reel of each scene's start.
pub struct Summary {
    spec: StepSpec,
}

impl Summary {
    pub fn new() -> Summary {
        Summary {
            spec: StepSpec::new("video.summary", 1, Class::Cpu)
                .title("Summary reel")
                .doc(
                    "A short video of each scene's first seconds back to back (from Scenes or Shot cuts), kept with \
                     the video: skim an hour in a minute.",
                )
                .group(GROUP)
                .role(Role::Make)
                .input(Port::new("scenes", PortType::Scenes).doc("[{start, end}] from Scenes or Shot cuts"))
                .output(Port::new("summary", PortType::Video).doc("the reel"))
                .output(Port::new("facts", PortType::Facts).doc("summary: {parts, seconds}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "each_s": {"type": "number", "minimum": 0.5, "default": 3, "title": "Seconds of each"},
                        "max_parts": {"type": "integer", "minimum": 1, "default": 40, "title": "At most"}
                    }
                })),
        }
    }
}

impl Default for Summary {
    fn default() -> Summary {
        Summary::new()
    }
}

pub(crate) fn scenes_of(v: Option<&Value>) -> Vec<(f64, Option<f64>)> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s.get("start")?.as_f64()?,
                s.get("end").and_then(Value::as_f64),
            ))
        })
        .collect()
}

#[async_trait::async_trait]
impl Step for Summary {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let each_s = num(ctx.params, "each_s", 3.0).max(0.5);
        let max_parts = usize::try_from(
            ctx.params
                .get("max_parts")
                .and_then(Value::as_u64)
                .unwrap_or(40),
        )
        .unwrap_or(40)
        .max(1);
        let parts = summary_parts(&scenes_of(inputs.get("scenes")), each_s, max_parts);
        if parts.is_empty() {
            return Err(
                StepError::permanent("no scenes came in (connect Scenes or Shot cuts)")
                    .with_kind("no input"),
            );
        }
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let todo = parts.clone();
        let file = blocking(&ctx, move || {
            std::fs::create_dir_all(&dir).map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let exe = ffmpeg_exe(&setting)?;
            let codec = video_codec(&exe);
            let mut list = String::new();
            for (i, (a, b)) in todo.iter().enumerate() {
                let part = dir.join(format!("part-{i:04}.mp4"));
                let mut args = base_args();
                args.extend(["-ss".into(), format!("{a:.3}"), "-i".into(), path_arg(&path)]);
                args.extend(["-t".into(), format!("{:.3}", b - a), "-map".into(), "0:v:0".into()]);
                args.extend(["-vf".into(), "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=25".into()]);
                args.extend(codec_args(codec));
                args.extend(["-pix_fmt".into(), "yuv420p".into(), "-an".into(), path_arg(&part)]);
                run_ffmpeg(&exe, &args, &cancel)?;
                list.push_str(&format!("file '{}'\n", path_arg(&part).replace('\'', "'\\''")));
            }
            let list_file = dir.join("parts.txt");
            std::fs::write(&list_file, list).map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let out = dir.join("summary.mp4");
            let mut args = base_args();
            args.extend(["-f".into(), "concat".into(), "-safe".into(), "0".into(), "-i".into(), path_arg(&list_file)]);
            args.extend(["-c".into(), "copy".into(), "-movflags".into(), "+faststart".into(), path_arg(&out)]);
            run_ffmpeg(&exe, &args, &cancel)?;
            Ok(out)
        })
        .await?;
        let seconds: f64 = parts.iter().map(|(a, b)| b - a).sum();
        let facts =
            json!({"summary": {"parts": parts.len(), "seconds": (seconds * 10.0).round() / 10.0}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "summary".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(
                json!({"parts": parts.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>()}),
            ),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("summary", video_ref("summary", ""))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ frames.video

/// `frames.video`: frames back into a video.
pub struct FramesVideo {
    spec: StepSpec,
}

impl FramesVideo {
    pub fn new() -> FramesVideo {
        FramesVideo {
            spec: StepSpec::new("frames.video", 1, Class::Cpu)
                .title("Frames to video")
                .doc(
                    "Puts frames back together as a video (a timelapse of a long recording, or the frames another \
                     node marked up), so many a second, kept with the resource.",
                )
                .group(GROUP)
                .role(Role::Make)
                .input(frames_in())
                .output(Port::new("video", PortType::Video).doc("the timelapse"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "fps": {"type": "number", "minimum": 0.1, "maximum": 60, "default": 2, "title": "Frames a second"}
                    }
                })),
        }
    }
}

impl Default for FramesVideo {
    fn default() -> FramesVideo {
        FramesVideo::new()
    }
}

/// An even number at least 2 (H.264 and yuv420p need even sides).
pub(crate) fn even(x: u32) -> u32 {
    (x.max(2) / 2) * 2
}

/// Frames into a video at `fps`, the first frame's size: ffmpeg's concat list.
pub fn concat_list(files: &[PathBuf], fps: f64) -> String {
    let mut s = String::new();
    let d = 1.0 / fps;
    for f in files {
        s.push_str(&format!(
            "file '{}'\nduration {d:.4}\n",
            path_arg(f).replace('\'', "'\\''")
        ));
    }
    if let Some(last) = files.last() {
        // the concat demuxer drops the last duration unless the file is named again
        s.push_str(&format!(
            "file '{}'\n",
            path_arg(last).replace('\'', "'\\''")
        ));
    }
    s
}

#[async_trait::async_trait]
impl Step for FramesVideo {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let fps = num(ctx.params, "fps", 2.0).clamp(0.1, 60.0);
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut pictures = crate::vision::keyframes(&ctx, &frames)?;
        pictures.sort_by(|a, b| a.t.unwrap_or(0.0).total_cmp(&b.t.unwrap_or(0.0)));
        if pictures.is_empty() {
            return Err(
                StepError::permanent("no frames came in (connect Keyframes or Frames)")
                    .with_kind("no input"),
            );
        }
        let files: Vec<PathBuf> = pictures.iter().map(|p| p.file.clone()).collect();
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let n = files.len();
        let file = blocking(&ctx, move || {
            std::fs::create_dir_all(&dir).map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let (w, h) = fusion_images::image::image_dimensions(&files[0])
                .map_err(|e| StepError::permanent(format!("the first frame: {e}")))?;
            let (w, h) = (even(w), even(h));
            let list = dir.join("frames.txt");
            std::fs::write(&list, concat_list(&files, fps))
                .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let out = dir.join("frames.mp4");
            let exe = ffmpeg_exe(&setting)?;
            let mut args = base_args();
            args.extend(["-f".into(), "concat".into(), "-safe".into(), "0".into(), "-i".into(), path_arg(&list)]);
            args.extend(["-vf".into(), format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=25"
            )]);
            args.extend(codec_args(video_codec(&exe)));
            args.extend(["-pix_fmt".into(), "yuv420p".into(), "-movflags".into(), "+faststart".into(), path_arg(&out)]);
            run_ffmpeg(&exe, &args, &cancel)?;
            Ok(out)
        })
        .await?;
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "timelapse".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(json!({"frames": n, "fps": fps})),
            ..NewDerivative::default()
        });
        Ok(out.value("video", video_ref("timelapse", "")))
    }
}

// ------------------------------------------------------------------------------------------------ frames.pdf

/// One page of a frames PDF: a JPEG (its bytes, size and colour components) and a caption.
pub struct PdfPage {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub caption: String,
}

/// Text safe inside a PDF string (ASCII; brackets and backslashes escaped, anything else a `?`).
fn pdf_text(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '(' | ')' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            ' '..='~' => o.push(c),
            _ => o.push('?'),
        }
    }
    o
}

/// A PDF of A4 landscape pages, each picture fitted inside the margins with its caption under it. Written by hand:
/// JPEGs go in as they are (DCTDecode), the caption in Helvetica (built into every reader).
pub fn frames_pdf(pages: &[PdfPage], title: &str) -> Vec<u8> {
    let (pw, ph, margin, cap) = (842.0f64, 595.0f64, 28.0f64, 22.0f64);
    let mut objs: Vec<Vec<u8>> = Vec::new(); // object n is objs[n - 1]
    // 1 catalog, 2 pages, 3 font; then per page: page, contents, image
    objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 4 + i * 3))
        .collect();
    objs.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
    );
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    for (i, p) in pages.iter().enumerate() {
        let (content_n, image_n) = (5 + i * 3, 6 + i * 3);
        let (iw, ih) = (f64::from(p.width.max(1)), f64::from(p.height.max(1)));
        let (bw, bh) = (pw - 2.0 * margin, ph - 2.0 * margin - cap);
        let scale = (bw / iw).min(bh / ih);
        let (dw, dh) = (iw * scale, ih * scale);
        let (x, y) = ((pw - dw) / 2.0, margin + cap + (bh - dh) / 2.0);
        let stream = format!(
            "q {dw:.2} 0 0 {dh:.2} {x:.2} {y:.2} cm /Im0 Do Q BT /F1 11 Tf {margin:.2} {:.2} Td ({}) Tj ET",
            margin + 6.0,
            pdf_text(&p.caption)
        );
        objs.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /Font << /F1 3 0 R >> \
                 /XObject << /Im0 {image_n} 0 R >> >> /Contents {content_n} 0 R >>"
            )
            .into_bytes(),
        );
        let mut c = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
        c.extend_from_slice(stream.as_bytes());
        c.extend_from_slice(b"\nendstream");
        objs.push(c);
        let space = if p.components == 1 {
            "/DeviceGray"
        } else {
            "/DeviceRGB"
        };
        let mut im = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {space} /BitsPerComponent 8 \
             /Filter /DCTDecode /Length {} >>\nstream\n",
            p.width,
            p.height,
            p.jpeg.len()
        )
        .into_bytes();
        im.extend_from_slice(&p.jpeg);
        im.extend_from_slice(b"\nendstream");
        objs.push(im);
    }
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let info_n = objs.len() + 1;
    offsets.push(out.len());
    out.extend_from_slice(
        format!(
            "{info_n} 0 obj\n<< /Title ({}) /Producer (Fusion) >>\nendobj\n",
            pdf_text(title)
        )
        .as_bytes(),
    );
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", info_n + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info {info_n} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            info_n + 1
        )
        .as_bytes(),
    );
    out
}

/// A picture as a PDF page: the JPEG as it is when it is one, else encoded as one.
fn pdf_page(file: &Path, caption: String) -> Result<PdfPage, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let img = fusion_images::image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let (width, height) = (img.width(), img.height());
    let is_jpeg = bytes.starts_with(&[0xff, 0xd8]);
    let grey = matches!(
        img.color(),
        fusion_images::image::ColorType::L8 | fusion_images::image::ColorType::L16
    );
    if is_jpeg {
        return Ok(PdfPage {
            jpeg: bytes,
            width,
            height,
            components: if grey { 1 } else { 3 },
            caption,
        });
    }
    let mut jpeg = Vec::new();
    img.to_rgb8()
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            fusion_images::image::ImageFormat::Jpeg,
        )
        .map_err(|e| e.to_string())?;
    Ok(PdfPage {
        jpeg,
        width,
        height,
        components: 3,
        caption,
    })
}

/// `frames.pdf`: frames as a PDF.
pub struct FramesPdf {
    spec: StepSpec,
}

impl FramesPdf {
    pub fn new() -> FramesPdf {
        FramesPdf {
            spec: StepSpec::new("frames.pdf", 1, Class::Cpu)
                .title("Frames to PDF")
                .doc(
                    "A PDF of the frames, one a page with its time in the video under it: slides from a recorded \
                     talk, or a screen recording's steps, to read or print. Kept with the resource.",
                )
                .group(GROUP)
                .role(Role::Make)
                .input(frames_in())
                .output(Port::new("pdf", PortType::Document).doc("the PDF"))
                .output(Port::new("facts", PortType::Facts).doc("pdf_pages"))
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for FramesPdf {
    fn default() -> FramesPdf {
        FramesPdf::new()
    }
}

#[async_trait::async_trait]
impl Step for FramesPdf {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut pictures = crate::vision::keyframes(&ctx, &frames)?;
        pictures.sort_by(|a, b| a.t.unwrap_or(0.0).total_cmp(&b.t.unwrap_or(0.0)));
        if pictures.is_empty() {
            return Err(
                StepError::permanent("no frames came in (connect Keyframes or Frames)")
                    .with_kind("no input"),
            );
        }
        let title = ctx
            .resource
            .path
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("resource {}", ctx.resource.id));
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let (file, n) = blocking(&ctx, move || {
            let mut pages = Vec::new();
            for p in &pictures {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let caption = format!("{}  {}", clock(p.t.unwrap_or(0.0)), title);
                match pdf_page(&p.file, caption) {
                    Ok(pg) => pages.push(pg),
                    Err(e) => log::warn!("frames.pdf: {}: {e}", p.file.display()),
                }
            }
            std::fs::create_dir_all(&dir)
                .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            let out = dir.join("frames.pdf");
            let mut f = std::fs::File::create(&out)
                .map_err(|e| StepError::transient(format!("the PDF: {e}")))?;
            f.write_all(&frames_pdf(&pages, &title))
                .map_err(|e| StepError::transient(format!("the PDF: {e}")))?;
            Ok((out, pages.len()))
        })
        .await?;
        let facts = json!({"pdf_pages": n});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "frames-pdf".into(),
            mime: Some("application/pdf".into()),
            file: Some(file),
            data: Some(json!({"pages": n})),
            ..NewDerivative::default()
        });
        Ok(out
            .value(
                "pdf",
                json!({"derivative": {"kind": "frames-pdf", "key": ""}}),
            )
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ objects.track

/// A box `[x, y, w, h]` (fractions of the picture).
pub type Bbox = [f64; 4];

/// How much two boxes overlap: intersection over union, 0..1.
pub fn iou(a: &Bbox, b: &Bbox) -> f64 {
    let (x1, y1) = (a[0].max(b[0]), a[1].max(b[1]));
    let (x2, y2) = (
        (a[0] + a[2]).min(b[0] + b[2]),
        (a[1] + a[3]).min(b[1] + b[3]),
    );
    let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// A detection on a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub t: f64,
    pub label: String,
    pub bbox: Bbox,
}

/// One object followed over frames.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackOf {
    pub id: usize,
    pub label: String,
    pub boxes: Vec<(f64, Bbox)>,
}

/// Follows detections over frames: on each frame (in time order) every detection joins the open track of its label
/// whose last box overlaps it most (at least `min_iou`), else starts one; a track not seen for `max_gap` frames is
/// closed. Greedy, most overlap first.
pub fn track(seen: &[Seen], min_iou: f64, max_gap: usize) -> Vec<TrackOf> {
    let mut times: Vec<f64> = seen.iter().map(|s| s.t).collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let mut tracks: Vec<TrackOf> = Vec::new();
    let mut last_frame: Vec<usize> = Vec::new();
    for (fi, t) in times.iter().enumerate() {
        let here: Vec<&Seen> = seen.iter().filter(|s| (s.t - t).abs() < 1e-6).collect();
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (di, d) in here.iter().enumerate() {
            for (ti, tr) in tracks.iter().enumerate() {
                if tr.label != d.label || fi - last_frame[ti] > max_gap + 1 || last_frame[ti] == fi
                {
                    continue;
                }
                if let Some((_, b)) = tr.boxes.last() {
                    let o = iou(b, &d.bbox);
                    if o >= min_iou {
                        pairs.push((o, di, ti));
                    }
                }
            }
        }
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut used_d = vec![false; here.len()];
        let mut used_t = vec![false; tracks.len()];
        for (_, di, ti) in pairs {
            if used_d[di] || used_t[ti] {
                continue;
            }
            used_d[di] = true;
            used_t[ti] = true;
            tracks[ti].boxes.push((*t, here[di].bbox));
            last_frame[ti] = fi;
        }
        for (di, d) in here.iter().enumerate() {
            if !used_d[di] {
                tracks.push(TrackOf {
                    id: tracks.len() + 1,
                    label: d.label.clone(),
                    boxes: vec![(*t, d.bbox)],
                });
                last_frame.push(fi);
            }
        }
    }
    tracks
}

/// Detections from an input: `[{label, box, t}]` (image.detect's on keyframes).
pub fn seen_of(v: Option<&Value>) -> Vec<Seen> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let b = d.get("box")?.as_array()?;
            if b.len() != 4 {
                return None;
            }
            let mut bbox = [0.0; 4];
            for (i, x) in b.iter().enumerate() {
                bbox[i] = x.as_f64()?;
            }
            Some(Seen {
                t: d.get("t").and_then(Value::as_f64).unwrap_or(0.0),
                label: d.get("label")?.as_str()?.to_string(),
                bbox,
            })
        })
        .collect()
}

/// `objects.track`: objects followed from frame to frame.
pub struct Track {
    spec: StepSpec,
}

impl Track {
    pub fn new() -> Track {
        Track {
            spec: StepSpec::new("objects.track", 1, Class::Cpu)
                .title("Track objects")
                .doc(
                    "Follows the objects found on a video's frames (from Objects or Find in picture given the \
                     frames) from one frame to the next: a box overlapping the last box of the same kind is the same \
                     object. Each track keeps its label, when it was first and last seen and its boxes, so \"the red \
                     car was in view from 0:12 to 0:40\" can be asked. No model; it never tells people apart.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(Port::new("detections", PortType::Detections).doc("[{label, box, t}] across frames"))
                .output(Port::new("tracks", PortType::Json).doc("[{id, label, start, end, frames, boxes}]"))
                .output(Port::new("facts", PortType::Facts).doc("tracks: {label: how many}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_iou": {"type": "number", "minimum": 0.01, "maximum": 1, "default": 0.3, "title": "Overlap"},
                        "max_gap": {"type": "integer", "minimum": 0, "default": 2, "title": "Frames missed",
                                    "description": "A track goes on after it is missed on this many frames."},
                        "min_frames": {"type": "integer", "minimum": 1, "default": 1, "title": "Seen on at least"}
                    }
                })),
        }
    }
}

impl Default for Track {
    fn default() -> Track {
        Track::new()
    }
}

#[async_trait::async_trait]
impl Step for Track {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let min_iou = num(ctx.params, "min_iou", 0.3).clamp(0.01, 1.0);
        let max_gap = usize::try_from(
            ctx.params
                .get("max_gap")
                .and_then(Value::as_u64)
                .unwrap_or(2),
        )
        .unwrap_or(2);
        let min_frames = usize::try_from(
            ctx.params
                .get("min_frames")
                .and_then(Value::as_u64)
                .unwrap_or(1),
        )
        .unwrap_or(1);
        let found: Vec<TrackOf> = track(&seen_of(inputs.get("detections")), min_iou, max_gap)
            .into_iter()
            .filter(|t| t.boxes.len() >= min_frames)
            .collect();
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let mut listed = Vec::new();
        for (i, t) in found.iter().enumerate() {
            *counts.entry(t.label.clone()).or_insert(0) += 1;
            listed.push(json!({
                "id": i + 1,
                "label": t.label,
                "start": t.boxes.first().map(|b| b.0),
                "end": t.boxes.last().map(|b| b.0),
                "frames": t.boxes.len(),
                "boxes": t.boxes.iter().map(|(t, b)| json!({"t": t, "box": b})).collect::<Vec<_>>(),
            }));
        }
        let facts = json!({"tracks": counts});
        let mut out = StepOutputs::default();
        if !listed.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "tracks".into(),
                data: Some(json!({"items": listed})),
                ..NewDerivative::default()
            });
        }
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("tracks", Value::Array(listed))
            .value("facts", facts))
    }
}
