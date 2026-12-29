//! A video changed picture by picture (ADR-166): ffmpeg decodes it, Fusion changes each picture's pixels, ffmpeg
//! writes them back.
//!
//! - `video.redact` (make): a copy for sharing, with every face and the private text on screen blurred along the
//!   video, and the private words silenced. Faces are looked for several times a second and followed in between;
//!   where it isn't sure, it blurs more. The copy carries none of the original's metadata.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_images::image::{DynamicImage, RgbImage};
use fusion_images::{ErrorKind, faces};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::clips::{
    Bbox, Seen, bad_param, base_args, codec_args, ffmpeg_exe, ffmpeg_ready, num, path_arg,
    the_video, track, video_codec, video_ref, videos, why_failed,
};
use crate::making::{EVEN, Said, Shape, shape_of, the_lines, work_dir};
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Redact::new())]
}

// ------------------------------------------------------------------------------------------------ pictures through ffmpeg

/// An ffmpeg of ours, stopped when it's dropped (an error or a cancel on the way must not leave it running).
struct Kid {
    child: Child,
    said: Option<JoinHandle<String>>,
}

impl Kid {
    fn start(exe: &str, args: &[String], stdin: bool, stdout: bool) -> Result<Kid, StepError> {
        let pipe = |on: bool| if on { Stdio::piped() } else { Stdio::null() };
        let mut child = Command::new(exe)
            .args(args)
            .stdin(pipe(stdin))
            .stdout(pipe(stdout))
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| StepError::blocked("ffmpeg", format!("ffmpeg can't be started: {e}")))?;
        let err = child.stderr.take();
        let said = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut e) = err {
                let _ = e.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        });
        Ok(Kid {
            child,
            said: Some(said),
        })
    }

    fn out(&mut self) -> Result<ChildStdout, StepError> {
        self.child
            .stdout
            .take()
            .ok_or_else(|| StepError::crash("ffmpeg gave no output to read"))
    }

    fn input(&mut self) -> Result<ChildStdin, StepError> {
        self.child
            .stdin
            .take()
            .ok_or_else(|| StepError::crash("ffmpeg takes no input"))
    }

    /// Waits for it to end; Err says why it failed.
    fn finish(mut self) -> Result<(), StepError> {
        let status = self
            .child
            .wait()
            .map_err(|e| StepError::transient(format!("ffmpeg: {e}")))?;
        let said = self
            .said
            .take()
            .and_then(|s| s.join().ok())
            .unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            Err(why_failed(&said, &status.to_string()))
        }
    }
}

impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Fills `buf` from `r`: false at the end (a last picture cut short is dropped).
fn whole(r: &mut impl Read, buf: &mut [u8]) -> Result<bool, StepError> {
    let mut at = 0;
    while at < buf.len() {
        match r.read(&mut buf[at..]) {
            Ok(0) => return Ok(false),
            Ok(n) => at += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(StepError::transient(format!("ffmpeg: {e}"))),
        }
    }
    Ok(true)
}

/// The size a picture of `w` by `h` is looked at: its longer side at most `most`, both sides even.
fn look_size(w: u32, h: u32, most: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    let k = f64::from(most.min(long)) / f64::from(long);
    let side = |x: u32| ((f64::from(x) * k / 2.0).round() as u32 * 2).max(2);
    (side(w), side(h))
}

/// Shows `each` the video's pictures, `rate` a second, as RGB of at most `most` pixels a side: the time and the picture.
fn look(
    exe: &str,
    path: &Path,
    shape: &Shape,
    looks: (f64, u32),
    cancel: &CancellationToken,
    each: &mut dyn FnMut(f64, RgbImage) -> Result<(), StepError>,
) -> Result<(), StepError> {
    look_from(exe, path, shape, looks, (0.0, None), cancel, each)
}

/// As [`look`], from a second on, for so many seconds (None: to the end).
pub(crate) fn look_from(
    exe: &str,
    path: &Path,
    shape: &Shape,
    (rate, most): (f64, u32),
    (from, long): (f64, Option<f64>),
    cancel: &CancellationToken,
    each: &mut dyn FnMut(f64, RgbImage) -> Result<(), StepError>,
) -> Result<(), StepError> {
    let (w, h) = look_size(shape.width, shape.height, most);
    let mut args = base_args();
    if from > 0.0 {
        args.extend(["-ss".into(), format!("{from:.3}")]);
    }
    if let Some(s) = long {
        args.extend(["-t".into(), format!("{s:.3}")]);
    }
    args.extend(["-i".into(), path_arg(path), "-map".into(), "0:v:0".into()]);
    args.extend([
        "-vf".into(),
        // round=down: the picture shown at a time, never one still to come
        format!("fps={rate:.4}:start_time=0:round=down,scale={w}:{h}:flags=area,setsar=1"),
    ]);
    args.extend(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"].map(String::from));
    let mut kid = Kid::start(exe, &args, false, true)?;
    let mut out = kid.out()?;
    let mut n = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let mut buf = vec![0u8; w as usize * h as usize * 3];
        if !whole(&mut out, &mut buf)? {
            break;
        }
        let img = RgbImage::from_raw(w, h, buf)
            .ok_or_else(|| StepError::crash("a picture of the wrong size"))?;
        each(from + n as f64 / rate, img)?;
        n += 1;
    }
    drop(out);
    kid.finish()
}

/// A picture as the encoder takes it: brightness at full size, then the two colours at half (yuv420p).
struct Planes<'a> {
    w: usize,
    h: usize,
    data: &'a mut [u8],
}

/// Writes the video again with `change` done to each picture, and the sound as `sound` says (an ffmpeg audio filter
/// in a file, or as it is); none of the original's metadata.
pub(crate) struct Rewrite<'a> {
    pub exe: &'a str,
    pub path: &'a Path,
    pub out: &'a Path,
    pub shape: Shape,
    /// A file with an audio filter.
    pub sound: Option<&'a Path>,
    /// `change` gets each picture as RGB and leaves one of this size in its place (None: yuv420p, the same size).
    pub rgb_to: Option<(u32, u32)>,
    /// Only this stretch, in seconds.
    pub span: (f64, Option<f64>),
}

/// What is done to each picture: its second and its bytes.
pub(crate) type Change<'a> = &'a mut dyn FnMut(f64, &mut Vec<u8>) -> Result<(), StepError>;

pub(crate) fn rewrite(
    r: &Rewrite<'_>,
    cancel: &CancellationToken,
    told: &dyn Fn(f64),
    change: Change<'_>,
) -> Result<u64, StepError> {
    let (w, h) = (r.shape.width, r.shape.height);
    let fps = r.shape.fps;
    let (from_s, to_s) = r.span;
    let stretch = |args: &mut Vec<String>| {
        if from_s > 0.0 {
            args.extend(["-ss".into(), format!("{from_s:.3}")]);
        }
        if let Some(b) = to_s {
            args.extend(["-t".into(), format!("{:.3}", (b - from_s).max(0.1))]);
        }
        args.extend(["-i".into(), path_arg(r.path)]);
    };
    let (pix, (ow, oh)) = match r.rgb_to {
        Some(size) => ("rgb24", size),
        None => ("yuv420p", (w, h)),
    };
    let mut args = base_args();
    stretch(&mut args);
    args.extend(["-map".into(), "0:v:0".into()]);
    let say = r.shape.say_colours();
    args.extend([
        "-vf".into(),
        format!("{say},fps={fps:.5}:start_time=0,{EVEN}"),
    ]);
    args.extend(["-pix_fmt", pix, "-f", "rawvideo", "pipe:1"].map(String::from));
    let mut reader = Kid::start(r.exe, &args, false, true)?;
    let mut from = reader.out()?;

    let mut args = base_args();
    args.extend(["-f", "rawvideo", "-pix_fmt", pix].map(String::from));
    args.extend([
        "-s".into(),
        format!("{ow}x{oh}"),
        "-r".into(),
        format!("{fps:.5}"),
    ]);
    args.extend(["-i".into(), "pipe:0".into()]);
    stretch(&mut args);
    args.extend(["-map", "0:v:0", "-map", "1:a:0?"].map(String::from));
    args.extend(["-map_metadata", "-1", "-map_chapters", "-1"].map(String::from));
    let back = match r.rgb_to {
        Some(_) => format!(
            "scale=out_color_matrix={}:out_range=tv,format=yuv420p,{say}",
            r.shape.colours[0]
        ),
        None => say,
    };
    args.extend(["-vf".into(), back]);
    args.extend(codec_args(video_codec(r.exe)));
    args.extend(["-pix_fmt", "yuv420p"].map(String::from));
    if let Some(f) = r.sound {
        args.extend(["-filter_script:a".into(), path_arg(f)]);
    }
    args.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
    args.push(path_arg(r.out));
    let mut writer = Kid::start(r.exe, &args, true, false)?;
    let mut to = writer.input()?;

    let (w, h) = (w as usize, h as usize);
    let size = w * h * 3 / if r.rgb_to.is_some() { 1 } else { 2 };
    let long = to_s
        .or(r.shape.duration)
        .map(|b| b - from_s)
        .filter(|d| *d > 0.0);
    let mut n = 0u64;
    let mut cut = false;
    let mut data = vec![0u8; size];
    while whole(&mut from, &mut data)? {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let t = n as f64 / fps;
        change(t, &mut data)?;
        if to.write_all(&data).is_err() {
            // the writer ended early: its own words say why
            cut = true;
            break;
        }
        data.resize(size, 0);
        n += 1;
        if (n.is_multiple_of(20) || r.rgb_to.is_some())
            && let Some(d) = long
        {
            told((t / d).min(1.0));
        }
    }
    drop(to);
    writer.finish()?;
    if cut {
        return Err(StepError::transient("ffmpeg stopped before the end"));
    }
    drop(from);
    reader.finish()?;
    if n == 0 {
        return Err(StepError::permanent("this file has no picture").with_kind("no video"));
    }
    Ok(n)
}

// ------------------------------------------------------------------------------------------------ hiding an area

/// How an area is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hide {
    Blur,
    Blocks,
    Solid,
}

/// Hides a part of one plane (`stride` wide): averaged into cells of `cell` pixels, shown smooth or as blocks, or one
/// flat value. What's left is a handful of averages, so it can't be sharpened back into what was there.
pub fn hide(
    plane: &mut [u8],
    stride: usize,
    (x, y, w, h): (usize, usize, usize, usize),
    cell: usize,
    how: Hide,
    flat: u8,
) {
    let rows = plane.len().checked_div(stride).unwrap_or(0);
    let (x1, y1) = ((x + w).min(stride), (y + h).min(rows));
    if x >= x1 || y >= y1 {
        return;
    }
    let (w, h) = (x1 - x, y1 - y);
    if how == Hide::Solid {
        for row in plane.chunks_exact_mut(stride).skip(y).take(h) {
            row[x..x1].fill(flat);
        }
        return;
    }
    let cell = cell.max(2);
    let (cols, lines) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut mean = vec![0f32; cols * lines];
    for cy in 0..lines {
        for cx in 0..cols {
            let (ax, ay) = (x + cx * cell, y + cy * cell);
            let (bx, by) = ((ax + cell).min(x1), (ay + cell).min(y1));
            let sum: u64 = (ay..by)
                .flat_map(|r| plane[r * stride + ax..r * stride + bx].iter())
                .map(|v| u64::from(*v))
                .sum();
            mean[cy * cols + cx] = sum as f32 / ((bx - ax) * (by - ay)) as f32;
        }
    }
    let side = |i: usize, n: usize| -> (usize, usize, f32) {
        let f = ((i as f32 + 0.5) / cell as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let a = f as usize;
        (a, (a + 1).min(n - 1), f - a as f32)
    };
    for r in 0..h {
        let (a, b, fy) = side(r, lines);
        let row = &mut plane[(y + r) * stride + x..(y + r) * stride + x1];
        for (c, px) in row.iter_mut().enumerate() {
            *px = if how == Hide::Blocks {
                mean[(r / cell) * cols + c / cell]
            } else {
                let (l, m, fx) = side(c, cols);
                let top = mean[a * cols + l] * (1.0 - fx) + mean[a * cols + m] * fx;
                let low = mean[b * cols + l] * (1.0 - fx) + mean[b * cols + m] * fx;
                top * (1.0 - fy) + low * fy
            }
            .round() as u8;
        }
    }
}

impl Planes<'_> {
    /// Hides a box (fractions of the picture); `cell` in pixels of the full picture.
    fn hide(&mut self, b: &Bbox, cell: usize, how: Hide) {
        let (w, h) = (self.w, self.h);
        let at = |v: f64, n: usize| (v.clamp(0.0, 1.0) * n as f64) as usize;
        // on whole colour pixels, so no edge of the old colour stays
        let (x, y) = (at(b[0], w) / 2 * 2, at(b[1], h) / 2 * 2);
        let (x1, y1) = (
            (at(b[0] + b[2], w) + 1).div_ceil(2) * 2,
            (at(b[1] + b[3], h) + 1).div_ceil(2) * 2,
        );
        if x1 <= x || y1 <= y {
            return;
        }
        let (luma, colour) = self.data.split_at_mut(w * h);
        hide(luma, w, (x, y, x1 - x, y1 - y), cell, how, 16);
        let half = (x / 2, y / 2, (x1 - x) / 2, (y1 - y) / 2);
        for plane in colour.chunks_exact_mut((w / 2) * (h / 2)) {
            hide(plane, w / 2, half, cell / 2, how, 128);
        }
    }
}

// ------------------------------------------------------------------------------------------------ what to hide, when

/// Something hidden over a stretch of the video: its boxes in time order, and from when to when.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub from: f64,
    pub to: f64,
    pub boxes: Vec<(f64, Bbox)>,
    pub text: bool,
}

impl Area {
    /// Its box at a time: between two looks, both boxes and all between them.
    pub fn at(&self, t: f64) -> Option<Bbox> {
        if t < self.from || t > self.to {
            return None;
        }
        let next = self.boxes.partition_point(|(bt, _)| *bt < t);
        let after = self.boxes.get(next).or(self.boxes.last())?;
        let before = match next {
            0 => after,
            n => self.boxes.get(n - 1)?,
        };
        Some(both(&before.1, &after.1))
    }
}

/// The smallest box around two.
fn both(a: &Bbox, b: &Bbox) -> Bbox {
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    [
        x,
        y,
        (a[0] + a[2]).max(b[0] + b[2]) - x,
        (a[1] + a[3]).max(b[1] + b[3]) - y,
    ]
}

/// A box made larger by a share of itself on every side.
fn wider(b: &Bbox, by: f64) -> Bbox {
    [
        b[0] - b[2] * by,
        b[1] - b[3] * by,
        b[2] * (1.0 + 2.0 * by),
        b[3] * (1.0 + 2.0 * by),
    ]
}

/// The faces seen, followed from look to look, as areas: wider than the face by `margin`, from `hold` seconds before
/// it is first seen to `hold` after it is last seen (it comes into and leaves the picture between looks).
pub fn face_areas(seen: &[Seen], every: f64, hold: f64, margin: f64) -> Vec<Area> {
    // missed for up to 1.5 seconds (a head turned, a hand passing) it's the same face, and stays hidden
    let gap = (1.5 / every.max(0.01)).round() as usize;
    // boxes barely touching still follow each other: a face walking fast between two looks
    track(seen, 0.05, gap)
        .into_iter()
        .filter_map(|t| {
            let (first, last) = (t.boxes.first()?.0, t.boxes.last()?.0);
            Some(Area {
                from: first - hold,
                to: last + hold,
                boxes: t
                    .boxes
                    .iter()
                    .map(|(at, b)| (*at, wider(b, margin)))
                    .collect(),
                text: false,
            })
        })
        .collect()
}

/// The private stretches of a line: by its letters' places in it, and a little either side (a transcript says when
/// a line is said, not each word).
pub fn private_times(l: &Said, spans: &[(usize, usize)], pad: f64) -> Vec<(f64, f64)> {
    let n = l.text.chars().count().max(1) as f64;
    let long = (l.t1 - l.t0).max(0.0);
    spans
        .iter()
        .map(|(a, b)| {
            (
                (l.t0 + long * *a as f64 / n - pad).max(0.0),
                l.t0 + long * *b as f64 / n + pad,
            )
        })
        .collect()
}

/// Stretches joined where they touch, in order.
pub fn joined(mut s: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    s.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in s {
        match out.last_mut() {
            Some(l) if a <= l.1 + 0.05 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The audio filter that silences these stretches, a filter for each.
fn silence(s: &[(f64, f64)]) -> String {
    s.iter()
        .map(|(a, b)| format!("volume=enable='between(t,{a:.3},{b:.3})':volume=0"))
        .collect::<Vec<_>>()
        .join(",\n")
}

/// Whether any part of a small grey picture changed enough to read its text again.
fn changed(a: &[u8], b: &[u8]) -> bool {
    a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.abs_diff(*y) > 5)
}

/// A small grey picture to compare (64 by 64 averages).
fn small(img: &RgbImage) -> Vec<u8> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let raw = img.as_raw();
    let mut sum = vec![(0u32, 0u32); 64 * 64];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            let s = &mut sum[(y * 64 / h) * 64 + x * 64 / w];
            s.0 += u32::from(raw[i]) + u32::from(raw[i + 1]) + u32::from(raw[i + 2]);
            s.1 += 3;
        }
    }
    sum.iter().map(|(s, n)| (s / (*n).max(1)) as u8).collect()
}

// ------------------------------------------------------------------------------------------------ video.redact

/// `video.redact`: a copy for sharing.
pub struct Redact {
    spec: StepSpec,
}

impl Redact {
    pub fn new() -> Redact {
        Redact {
            spec: StepSpec::new("video.redact", 1, Class::Cpu)
                .title("Blur faces and private text")
                .doc(
                    "Makes a copy of a video to share: every face blurred as it moves, private text on the screen \
                     blurred (emails, phone, card and ID numbers, addresses, passwords and keys, and the names in \
                     your graph) and private words silenced in the sound. Faces are looked for several times a \
                     second and stay hidden in between; the copy carries no location, date or other metadata. It \
                     never says whose face it is. It can miss one (turned away, far off, very quick), so watch the \
                     copy through before you share it. Your original isn't changed.",
                )
                .group("make/video")
                .role(Role::Make)
                .memo(false)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .input(
                    Port::new("transcript", PortType::Transcript)
                        .optional()
                        .doc("the lines (none: the recording's own transcript, with your corrections)"),
                )
                .output(Port::new("video", PortType::Video).doc("the copy to share"))
                .output(Port::new("facts", PortType::Facts).doc("redacted: {faces, text, silenced}, how many of each"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "faces": {"type": "boolean", "default": true, "title": "Blur faces"},
                        "text": {"type": "string", "enum": ["private", "all", "none"], "default": "private",
                                 "title": "Blur text on screen",
                                 "description": "private: only lines with personal details or secrets. all: every line found."},
                        "sound": {"type": "string", "enum": ["private", "all", "none"], "default": "private",
                                  "title": "Silence", "description": "private: the private words in the transcript. all: no sound at all."},
                        "how": {"type": "string", "enum": ["blur", "blocks", "solid"], "default": "blur", "title": "Hide with"},
                        "looks": {"type": "number", "minimum": 1, "maximum": 30, "default": 6, "title": "Looks for faces a second",
                                  "description": "More misses fewer quick faces, and takes longer."},
                        "margin": {"type": "number", "minimum": 0, "maximum": 2, "default": 0.3, "title": "Wider than the face by",
                                   "description": "A share of the face on every side."}
                    }
                })),
        }
    }
}

impl Default for Redact {
    fn default() -> Redact {
        Redact::new()
    }
}

/// Looking for faces: at 960 pixels, down to small and uncertain ones (a face missed is worse than a blurred lamp).
const FACE_LOOK: u32 = 960;
const FACE_SCORE: f32 = 0.45;
const FACE_PX: f32 = 7.0;
/// Text is read once a second, at most this many pixels a side.
const TEXT_LOOK: u32 = 1600;
const TEXT_EVERY: f64 = 1.0;

fn finder(e: fusion_images::Error) -> StepError {
    match e.kind {
        ErrorKind::Needs => StepError::blocked("models", e.message),
        _ => StepError::permanent(e.message).with_kind("unreadable"),
    }
}

/// What the parts of the work are worth on the progress bar.
struct Parts<'a> {
    told: &'a dyn Fn(f64),
    from: f64,
    to: f64,
}

impl Parts<'_> {
    fn at(&self, share: f64) {
        (self.told)(self.from + (self.to - self.from) * share.clamp(0.0, 1.0));
    }
}

#[async_trait::async_trait]
impl Step for Redact {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let word = |k: &str, or: &str| p.get(k).and_then(Value::as_str).unwrap_or(or).to_string();
        let want_faces = p.get("faces").and_then(Value::as_bool).unwrap_or(true);
        let (want_text, want_sound) = (word("text", "private"), word("sound", "private"));
        let how = match word("how", "blur").as_str() {
            "blocks" => Hide::Blocks,
            "solid" => Hide::Solid,
            _ => Hide::Blur,
        };
        let looks = num(p, "looks", 6.0).clamp(1.0, 30.0);
        let margin = num(p, "margin", 0.3).clamp(0.0, 2.0);
        if !want_faces && want_text == "none" && want_sound == "none" {
            return Err(bad_param("nothing to hide: choose faces, text or sound"));
        }
        let private = |t: &str, m: &fusion_datasets::mask::Masker| -> Vec<(usize, usize)> {
            crate::pii::find_pii(t, m)
                .0
                .iter()
                .filter_map(|s| {
                    let n = |k: &str| s.get(k).and_then(Value::as_u64).map(|v| v as usize);
                    Some((n("start")?, n("end")?))
                })
                .collect()
        };
        let masker = if want_text == "private" || want_sound == "private" {
            Some(crate::pii::masker(&ctx)?)
        } else {
            None
        };
        // the private words, from the transcript
        let mut quiet = Vec::new();
        if want_sound == "private"
            && let Some(m) = &masker
        {
            for l in &the_lines(&ctx, &inputs)?.0 {
                quiet.extend(private_times(l, &private(&l.text, m), 0.4));
            }
        }
        let quiet = joined(quiet);
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let models = crate::vision::models_dir(ctx.env);
        let scripts_at = crate::vision::scripts_dir(ctx.env);
        let scripts = crate::vision::wanted_scripts(&ctx);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let silenced = quiet.len();
        let (tx, rx) = tokio::sync::watch::channel(0.0f64);
        let work = tokio::task::spawn_blocking(move || {
            let told = |x: f64| {
                let _ = tx.send(x);
            };
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let shape = shape_of(&exe, &path, &cancel)?;
            let long = shape.duration.filter(|d| *d > 0.0).unwrap_or(1.0);
            let mut areas: Vec<Area> = Vec::new();
            if want_faces {
                let bar = Parts {
                    told: &told,
                    from: 0.0,
                    to: 0.35,
                };
                let opts = faces::Options {
                    min_score: FACE_SCORE,
                    min_size: FACE_PX,
                    input_size: FACE_LOOK,
                };
                let mut seen = Vec::new();
                look(
                    &exe,
                    &path,
                    &shape,
                    (looks, FACE_LOOK),
                    &cancel,
                    &mut |t, img| {
                        let (w, h) = (f64::from(img.width()), f64::from(img.height()));
                        for f in
                            faces::detect(&DynamicImage::ImageRgb8(img), &opts).map_err(finder)?
                        {
                            seen.push(Seen {
                                t,
                                label: "face".into(),
                                bbox: [
                                    f64::from(f.x) / w,
                                    f64::from(f.y) / h,
                                    f64::from(f.width) / w,
                                    f64::from(f.height) / h,
                                ],
                            });
                        }
                        bar.at(t / long);
                        Ok(())
                    },
                )?;
                areas.extend(face_areas(&seen, 1.0 / looks, 0.5, margin));
            }
            let mut lines_hidden = std::collections::HashSet::new();
            if want_text != "none" {
                let bar = Parts {
                    told: &told,
                    from: 0.35,
                    to: 0.7,
                };
                let at = models.ok_or_else(|| StepError::crash("the step has no app"))?;
                let on = crate::vision::download_allowed();
                let ocr = fusion_vision::ocr::Ocr::shared(&at, on)
                    .map_err(|e| StepError::blocked("ocr models", e.0))?;
                let recs = scripts_at
                    .map(|d| fusion_vision::scripts::shared(&d, &scripts, on))
                    .unwrap_or_default();
                let mut last: (Vec<u8>, Vec<Bbox>) = (Vec::new(), Vec::new());
                look(
                    &exe,
                    &path,
                    &shape,
                    (1.0 / TEXT_EVERY, TEXT_LOOK),
                    &cancel,
                    &mut |t, img| {
                        let now = small(&img);
                        if changed(&last.0, &now) {
                            let lines = ocr
                                .read_rgb_in(img.as_raw(), img.dimensions(), &recs)
                                .map_err(|e| StepError::permanent(e.0).with_kind("unreadable"))?;
                            let boxes: Vec<Bbox> = lines
                                .iter()
                                .filter(|l| {
                                    want_text == "all"
                                        || masker
                                            .as_ref()
                                            .is_some_and(|m| !private(&l.text, m).is_empty())
                                })
                                .map(|l| {
                                    lines_hidden.insert(l.text.trim().to_lowercase());
                                    let b = &l.bbox;
                                    // half a line's height all round
                                    let by = b[3] * 0.5;
                                    let ratio =
                                        f64::from(shape.height) / f64::from(shape.width.max(1));
                                    [
                                        b[0] - by * ratio,
                                        b[1] - by,
                                        b[2] + 2.0 * by * ratio,
                                        b[3] + 2.0 * by,
                                    ]
                                })
                                .collect();
                            last = (now, boxes);
                        }
                        // hidden from the look before (it may have come up just after it) to the look after
                        areas.extend(last.1.iter().map(|b| Area {
                            from: t - TEXT_EVERY,
                            to: t + TEXT_EVERY,
                            boxes: vec![(t, *b)],
                            text: true,
                        }));
                        bar.at(t / long);
                        Ok(())
                    },
                )?;
            }
            let script = dir.join("sound.txt");
            let sound = match want_sound.as_str() {
                "all" => Some("volume=0".to_string()),
                _ if quiet.is_empty() => None,
                _ => Some(silence(&quiet)),
            };
            if let Some(s) = &sound {
                std::fs::write(&script, s)
                    .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
            }
            let out = dir.join("to-share.mp4");
            let bar = Parts {
                told: &told,
                from: 0.7,
                to: 1.0,
            };
            areas.sort_by(|a, b| a.from.total_cmp(&b.from));
            let faces_hidden = areas.iter().filter(|a| !a.text).count();
            let longest = areas.iter().map(|a| a.to - a.from).fold(0.0, f64::max);
            let (w, h) = (f64::from(shape.width), f64::from(shape.height));
            rewrite(
                &Rewrite {
                    exe: &exe,
                    path: &path,
                    out: &out,
                    shape,
                    sound: sound.is_some().then_some(script.as_path()),
                    rgb_to: None,
                    span: (0.0, None),
                },
                &cancel,
                &|x| bar.at(x),
                &mut |t, data| {
                    let mut planes = Planes {
                        w: shape.width as usize,
                        h: shape.height as usize,
                        data,
                    };
                    let to = areas.partition_point(|a| a.from <= t);
                    let since = areas.partition_point(|a| a.from < t - longest - 0.01);
                    for a in &areas[since..to] {
                        let Some(b) = a.at(t) else { continue };
                        // a face in about five cells across; a line of text in cells as tall as itself
                        let cell = if a.text {
                            (b[3] * h * 0.6).max(8.0)
                        } else {
                            ((b[2] * w).max(b[3] * h) / 6.0).max(8.0)
                        };
                        planes.hide(&b, cell as usize, how);
                    }
                    Ok(())
                },
            )?;
            Ok((out, faces_hidden, lines_hidden.len(), long))
        });
        let (file, faces_hidden, lines_hidden, long) = follow(&ctx, work, rx).await?;
        (ctx.progress)(1.0);
        let facts = json!({"redacted": {"faces": faces_hidden, "text": lines_hidden, "silenced": silenced,
                                         "seconds": (long * 10.0).round() / 10.0}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "redacted".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(facts["redacted"].clone()),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("video", video_ref("redacted", ""))
            .value("facts", facts))
    }
}

/// Waits for blocking work, passing on how far it is.
pub(crate) async fn follow<T>(
    ctx: &StepCtx<'_>,
    work: tokio::task::JoinHandle<Result<T, StepError>>,
    mut rx: tokio::sync::watch::Receiver<f64>,
) -> Result<T, StepError> {
    let ended =
        |e: tokio::task::JoinError| StepError::crash(format!("the step's work stopped: {e}"));
    tokio::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return done.map_err(ended)?,
            changed = rx.changed() => {
                if changed.is_err() {
                    return (&mut work).await.map_err(ended)?;
                }
                (ctx.progress)(*rx.borrow());
            }
        }
    }
}
