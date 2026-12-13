//! Video's picture (plan §11, unit P11; the screen and meeting capture unit SC): `video.keyframes` keeps the frames
//! worth looking at from a video (one every so often, one at each change of scene, near-repeats dropped), as
//! `keyframe` derivatives at their time in the video. A meeting's or a screen recording's frames then sit beside its
//! transcript: who was speaking when a frame was on screen is read from the transcript when asked
//! (`fusion_resources::read::frames`), so renaming a voice renames it on every frame.
//!
//! Ported from anytopdf's video importer (`crates/anytopdf-builtin/src/importers/video.rs`, MIT): the interval and
//! scene-change selection and the difference hash, done here in one ffmpeg pass (the 9x8 grey picture each hash
//! needs comes out of ffmpeg beside the JPEG, so no image decoder is needed in the binary).
//!
//! `video.scenes` cuts the video into scenes from its keyframes: a new scene starts where a keyframe looks unlike the
//! one before it (their perceptual hashes far apart, or the brightness jumps). Each scene is kept as a `scene`
//! derivative from its first keyframe's time to the next scene's, with its keyframes, and the fact `scenes`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_flow::step::{
    Class, Inputs, NewDerivative, Readiness, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Predicate, Role, StepError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app_of;
use crate::meta::file_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Keyframes::new()), Arc::new(Scenes::new())]
}

/// `video.keyframes`: the frames worth keeping from a video.
pub struct Keyframes {
    spec: StepSpec,
}

/// What `video.keyframes` is asked for (its params, checked).
#[derive(Clone, Debug, PartialEq)]
pub struct Sampling {
    /// A frame at least this often, in seconds.
    pub every_s: f64,
    /// A frame at each change of scene scoring over this (0..1; 0 turns it off).
    pub scene: f64,
    /// Frames whose difference hashes are this close (bits of 64) to one of the last kept are dropped (0: none).
    pub dedupe: u32,
    /// At most this many frames (0: no limit).
    pub max_frames: usize,
    /// The longer side of a kept frame, at most (pixels).
    pub max_px: u32,
}

impl Default for Sampling {
    fn default() -> Sampling {
        Sampling {
            every_s: 10.0,
            scene: 0.3,
            dedupe: 6,
            max_frames: 2000,
            max_px: 1280,
        }
    }
}

impl Sampling {
    /// From a node's params (defaults filled in), or what's wrong with them.
    pub fn of_params(p: &Value) -> Result<Sampling, StepError> {
        let d = Sampling::default();
        let num = |k: &str, or: f64| p.get(k).and_then(Value::as_f64).unwrap_or(or);
        let s = Sampling {
            every_s: num("every_s", d.every_s),
            scene: num("scene", d.scene),
            dedupe: u32::try_from(p.get("dedupe").and_then(Value::as_u64).unwrap_or(6))
                .unwrap_or(64),
            max_frames: usize::try_from(
                p.get("max_frames")
                    .and_then(Value::as_u64)
                    .unwrap_or(d.max_frames as u64),
            )
            .unwrap_or(usize::MAX),
            max_px: u32::try_from(
                p.get("max_px")
                    .and_then(Value::as_u64)
                    .unwrap_or(u64::from(d.max_px)),
            )
            .unwrap_or(d.max_px),
        };
        let bad = |m: &str| Err(StepError::permanent(m.to_string()).with_kind("params"));
        if !s.every_s.is_finite() || s.every_s < 0.5 {
            return bad("every_s: a frame at least every 0.5 seconds or more");
        }
        if !s.scene.is_finite() || !(0.0..=1.0).contains(&s.scene) {
            return bad("scene: a change of scene from 0 (off) to 1");
        }
        if s.dedupe > 64 {
            return bad("dedupe: 0 to 64 bits");
        }
        if !(64..=8192).contains(&s.max_px) {
            return bad("max_px: 64 to 8192 pixels");
        }
        Ok(s)
    }

    /// ffmpeg's `select` expression: the first frame, then one `every_s` after the last kept, and every change of
    /// scene over `scene`.
    pub fn select(&self) -> String {
        let mut e = format!(
            "isnan(prev_selected_t)+gte(t-prev_selected_t\\,{})",
            fmt_num(self.every_s)
        );
        if self.scene > 0.0 {
            e.push_str(&format!("+gt(scene\\,{})", fmt_num(self.scene)));
        }
        format!("select='{e}'")
    }

    /// ffmpeg's arguments: frames as JPEGs named `frame-%06d.jpg` in `dir`, and each frame's 9x8 grey picture on
    /// stdout (72 bytes a frame, in the same order).
    pub fn ffmpeg_args(&self, input: &Path, dir: &Path) -> Vec<String> {
        let px = self.max_px;
        let graph = format!(
            "[0:v:0]{},showinfo,split=2[big][small];\
             [big]scale='if(gte(iw,ih),min(iw,{px}),-2)':'if(gte(iw,ih),-2,min(ih,{px}))'[jpg];\
             [small]scale=9:8:flags=area,format=gray[hash]",
            self.select()
        );
        let mut a: Vec<String> = [
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "info",
            "-threads",
            "2",
            "-i",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        a.push(input.to_string_lossy().into_owned());
        a.extend(["-filter_complex".to_string(), graph]);
        let cap = (self.max_frames > 0).then(|| self.max_frames.to_string());
        a.extend(
            ["-map", "[jpg]", "-fps_mode", "passthrough", "-q:v", "3"]
                .iter()
                .map(|s| s.to_string()),
        );
        if let Some(n) = &cap {
            a.extend(["-frames:v".to_string(), n.clone()]);
        }
        a.push(dir.join("frame-%06d.jpg").to_string_lossy().into_owned());
        a.extend(
            [
                "-map",
                "[hash]",
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
            ]
            .iter()
            .map(|s| s.to_string()),
        );
        if let Some(n) = &cap {
            a.extend(["-frames:v".to_string(), n.clone()]);
        }
        a.push("pipe:1".into());
        a
    }
}

/// A number as ffmpeg reads it (no exponent, no trailing zeros).
fn fmt_num(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A frame kept: its time in the video, its file, its difference hash and mean brightness (0..255).
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub t: f64,
    pub file: PathBuf,
    pub hash: u64,
    pub luma: u8,
}

/// The mean of a grey picture.
pub fn mean(grey: &[u8]) -> u8 {
    if grey.is_empty() {
        return 0;
    }
    let sum: u64 = grey.iter().map(|b| u64::from(*b)).sum();
    u8::try_from(sum / grey.len() as u64).unwrap_or(u8::MAX)
}

/// Brightness apart by more than this is a different frame, whatever the hashes say (flat pictures hash alike).
const LUMA_APART: u8 = 24;

/// The difference hash of a 9x8 grey picture (row by row): bit `y*8+x` is set when a pixel is brighter than the
/// one to its right.
pub fn dhash(grey: &[u8]) -> u64 {
    let mut out = 0u64;
    if grey.len() < 72 {
        return out;
    }
    for y in 0..8 {
        for x in 0..8 {
            if grey[y * 9 + x] > grey[y * 9 + x + 1] {
                out |= 1 << (y * 8 + x);
            }
        }
    }
    out
}

/// The `pts_time` of each frame showinfo reported, in order.
pub fn shown_times(stderr: &str) -> Vec<f64> {
    stderr
        .lines()
        .filter(|l| l.contains("Parsed_showinfo"))
        .filter_map(|l| {
            let at = l.find("pts_time:")? + "pts_time:".len();
            let rest = &l[at..];
            let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
            rest[..end].parse::<f64>().ok()
        })
        .collect()
}

/// Drops frames too close to one of the last 12 kept (hashes within `distance` bits and brightness within
/// [`LUMA_APART`]), deleting their files; the rest, in time order.
pub fn dedupe(frames: Vec<Frame>, distance: u32) -> Vec<Frame> {
    let looks: Vec<(u64, u8)> = frames.iter().map(|f| (f.hash, f.luma)).collect();
    let keep = keep_mask(&looks, distance);
    let mut kept: Vec<Frame> = Vec::new();
    for (f, k) in frames.into_iter().zip(keep) {
        if k {
            kept.push(f);
        } else {
            let _ = std::fs::remove_file(&f.file);
        }
    }
    kept
}

/// Which frames (each its difference hash and mean brightness, in time order) to keep: a frame is a near repeat when
/// its hash is within `distance` bits of one of the last 12 kept and its brightness within [`LUMA_APART`]. The rule
/// `video.keyframes` and `frames.dedupe` share (0: keep them all).
pub fn keep_mask(looks: &[(u64, u8)], distance: u32) -> Vec<bool> {
    if distance == 0 {
        return vec![true; looks.len()];
    }
    let mut kept: Vec<(u64, u8)> = Vec::new();
    let mut out = Vec::with_capacity(looks.len());
    for &(hash, luma) in looks {
        let near =
            kept.iter().rev().take(12).any(|&(h, l)| {
                (h ^ hash).count_ones() <= distance && l.abs_diff(luma) <= LUMA_APART
            });
        if !near {
            kept.push((hash, luma));
        }
        out.push(!near);
    }
    out
}

/// The longest ffmpeg may take over one video.
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

/// Runs ffmpeg over `input`, frames into `dir`: the frames kept, in time order.
pub fn extract(
    ffmpeg: &str,
    input: &Path,
    dir: &Path,
    s: &Sampling,
    cancel: &CancellationToken,
) -> Result<Vec<Frame>, StepError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
    let mut child = Command::new(ffmpeg)
        .args(s.ffmpeg_args(input, dir))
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
            Ok(None) if started.elapsed() > EXTRACT_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    StepError::transient("ffmpeg took over 6 hours on this video")
                        .with_kind("timeout"),
                );
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(StepError::transient(format!("ffmpeg: {e}"))),
        }
    };
    let grey = reader.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    if !status.success() {
        let last = said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        let no_picture = said.contains("matches no streams")
            || said.contains("Stream specifier ':v:0'")
            || said.contains("does not contain any stream");
        if no_picture {
            return Err(StepError::permanent("this file has no picture").with_kind("no video"));
        }
        return Err(StepError::permanent(format!(
            "ffmpeg couldn't read the video: {}",
            if last.is_empty() {
                status.to_string()
            } else {
                last
            }
        ))
        .with_kind("unreadable"));
    }
    let times = shown_times(&said);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| StepError::transient(format!("the work folder: {e}")))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("frame-") && n.ends_with(".jpg"))
        })
        .collect();
    files.sort();
    let n = files.len().min(times.len()).min(grey.len() / 72);
    for extra in files.iter().skip(n) {
        let _ = std::fs::remove_file(extra);
    }
    let frames = files
        .into_iter()
        .take(n)
        .enumerate()
        .map(|(i, file)| Frame {
            t: times[i],
            file,
            hash: dhash(&grey[i * 72..i * 72 + 72]),
            luma: mean(&grey[i * 72..i * 72 + 72]),
        })
        .collect();
    Ok(dedupe(frames, s.dedupe))
}

/// A keyframe's derivative key: its time, to the millisecond (`t=000123.456`).
pub fn frame_key(t: f64) -> String {
    format!("t={:010.3}", t.max(0.0))
}

impl Keyframes {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> Keyframes {
        Keyframes::new()
    }

    fn new() -> Keyframes {
        Keyframes {
            spec: StepSpec::new("video.keyframes", 1, Class::Cpu)
                .title("Keyframes")
                .doc(
                    "The frames worth looking at from a video: one every so often, one at each change of scene, \
                     near-repeats dropped (a difference hash). Kept as keyframes at their time in the video, so a \
                     meeting's or a screen recording's frames sit beside its transcript and the people speaking.",
                )
                .group("take-in/video")
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(
                    Port::new("frames", PortType::FrameSet)
                        .doc("the frames kept: their times and keys"),
                )
                .accepts(Predicate::Kind {
                    any: vec!["video".into()],
                })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "every_s": {"type": "number", "minimum": 0.5, "default": 10, "title": "At least every",
                                    "description": "A frame at least this often, in seconds."},
                        "scene": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.3, "title": "Scene change",
                                  "description": "A frame at each change of scene over this (0 turns it off)."},
                        "dedupe": {"type": "integer", "minimum": 0, "maximum": 64, "default": 6, "title": "Near repeats",
                                   "description": "Frames this close (bits of 64) to a recent one are dropped (0 keeps them all)."},
                        "max_frames": {"type": "integer", "minimum": 0, "default": 2000, "title": "At most",
                                       "description": "Frames from one video (0: no limit)."},
                        "max_px": {"type": "integer", "minimum": 64, "maximum": 8192, "default": 1280,
                                   "title": "Size", "description": "The longer side of a frame, at most (pixels)."}
                    }
                })),
        }
    }
}

pub(crate) fn ffmpeg_setting(env: &StepEnv) -> String {
    app_of(env)
        .and_then(|a| a.api.cfg().ok())
        .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
        .unwrap_or_default()
}

#[async_trait::async_trait]
impl Step for Keyframes {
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
        let sampling = Sampling::of_params(ctx.params)?;
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this resource has no file to read").with_kind("no file")
        })?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.join("frames");
        let cancel = ctx.cancel.clone();
        let frames = tokio::task::spawn_blocking(move || {
            let exe = fusion_reads::tools::need_ffmpeg(&setting)
                .map_err(|e| StepError::blocked("ffmpeg", e.message))?;
            extract(&exe, &path, &dir, &sampling, &cancel)
        })
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))??;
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

// ------------------------------------------------------------------------------------------------ video.scenes

/// A keyframe as `video.scenes` sees it: its time, key, perceptual hash and mean brightness.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub t: f64,
    pub key: String,
    pub hash: u64,
    pub luma: u8,
}

/// One scene: from `start` to `end` (None: to the end of the video), with its keyframes' keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub start: f64,
    pub end: Option<f64>,
    pub keys: Vec<String>,
}

/// Brightness jumping by more than this starts a new scene, whatever the hashes say.
const SCENE_LUMA: u8 = 40;

/// Cuts keyframes (in any order) into scenes: a new one starts at a keyframe whose hash differs from the one before
/// it by more than `cut` bits, or whose brightness jumps; a scene shorter than `min_s` seconds joins the one before.
pub fn cut_scenes(shots: &[Shot], cut: u32, min_s: f64) -> Vec<Scene> {
    let mut shots: Vec<&Shot> = shots.iter().collect();
    shots.sort_by(|a, b| a.t.total_cmp(&b.t));
    let mut out: Vec<Scene> = Vec::new();
    let mut prev: Option<&Shot> = None;
    for s in shots {
        let new = match prev {
            None => true,
            Some(p) => (p.hash ^ s.hash).count_ones() > cut || p.luma.abs_diff(s.luma) > SCENE_LUMA,
        };
        let too_short = out.last().is_some_and(|last| s.t - last.start < min_s);
        match out.last_mut() {
            Some(last) if !new || too_short => last.keys.push(s.key.clone()),
            _ => out.push(Scene {
                start: s.t,
                end: None,
                keys: vec![s.key.clone()],
            }),
        }
        prev = Some(s);
    }
    let starts: Vec<f64> = out.iter().map(|s| s.start).collect();
    for (i, s) in out.iter_mut().enumerate() {
        s.end = starts.get(i + 1).copied();
    }
    out
}

/// A scene's derivative key (`scene=001`).
pub fn scene_key(i: usize) -> String {
    format!("scene={:03}", i + 1)
}

/// `video.scenes`: the video cut into scenes from its keyframes.
pub struct Scenes {
    spec: StepSpec,
}

impl Scenes {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> Scenes {
        Scenes::new()
    }

    fn new() -> Scenes {
        Scenes {
            spec: StepSpec::new("video.scenes", 1, Class::Cpu)
                .title("Scenes")
                .doc(
                    "Cuts a video into scenes from its keyframes: a new scene starts where a keyframe looks unlike \
                     the one before it (their perceptual hashes far apart, or the brightness jumps). Each scene is \
                     kept with its start and end and its keyframes, so a video can be read scene by scene. No model.",
                )
                .group("take-in/video")
                .role(Role::Derive)
                .input(Port::new("frames", PortType::FrameSet).doc("the video's keyframes (from Keyframes)"))
                .output(Port::new("scenes", PortType::Scenes).doc("[{start, end, keys}]"))
                .output(Port::new("facts", PortType::Facts).doc("scenes: how many"))
                .accepts(Predicate::Kind {
                    any: vec!["video".into()],
                })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "cut": {"type": "integer", "minimum": 1, "maximum": 64, "default": 20, "title": "How different",
                                "description": "A keyframe this many bits (of 64) unlike the one before starts a new scene."},
                        "min_s": {"type": "number", "minimum": 0, "default": 2, "title": "Shortest scene (s)",
                                  "description": "A shorter scene joins the one before it."}
                    }
                })),
        }
    }
}

/// The outputs for scenes: a `scene` derivative each, the `scenes` value and fact.
pub fn scene_outputs(scenes: &[Scene]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut listed = Vec::new();
    for (i, s) in scenes.iter().enumerate() {
        let v = json!({"start": s.start, "end": s.end, "keys": s.keys, "frames": s.keys.len()});
        out.derivatives.push(NewDerivative {
            kind: "scene".into(),
            key: scene_key(i),
            t0: Some(s.start),
            t1: s.end,
            data: Some(v.clone()),
            ..NewDerivative::default()
        });
        listed.push(v);
    }
    let facts = json!({"scenes": scenes.len()});
    out.facts.push(fusion_flow::step::NewFacts {
        source: fusion_flow::FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
    out.value("scenes", Value::Array(listed))
        .value("facts", facts)
}

#[async_trait::async_trait]
impl Step for Scenes {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let cut = ctx
            .params
            .get("cut")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 64) as u32;
        let min_s = ctx
            .params
            .get("min_s")
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite() && *x >= 0.0)
            .unwrap_or(2.0);
        let frames = inputs
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let pictures = crate::vision::keyframes(&ctx, &frames)?;
        let cancel = ctx.cancel.clone();
        let shots = crate::meta::blocking(&ctx, move || {
            let mut shots = Vec::new();
            for p in pictures {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let img = match fusion_images::decode::first(&p.file, None) {
                    Ok(img) => img,
                    Err(e) => {
                        log::warn!("video.scenes: {}: {}", p.file.display(), e.message);
                        continue;
                    }
                };
                let grey = img
                    .resize_exact(9, 8, fusion_images::image::imageops::FilterType::Triangle)
                    .to_luma8();
                shots.push(Shot {
                    t: p.t.unwrap_or(0.0),
                    key: p.key,
                    hash: fusion_images::phash::dhash(&img),
                    luma: mean(grey.as_raw()),
                });
            }
            Ok(shots)
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(scene_outputs(&cut_scenes(&shots, cut, min_s)))
    }
}

/// A time in a video as `h:mm:ss` (or `m:ss` under an hour).
pub fn clock(t: f64) -> String {
    let s = t.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
