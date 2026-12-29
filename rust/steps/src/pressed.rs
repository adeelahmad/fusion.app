//! `video.spotlight` (make, ADR-179): a copy of a video with the things pressed on in one of its pictures blurred, or kept
//! while everything else is dimmed, blurred or gone. Each is cut out of the picture it was shown in and followed from
//! there to both ends of the video, a few times a second; in between, its outline goes over from one to the next.

use std::path::Path;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use fusion_images::image::{DynamicImage, RgbImage};
use fusion_images::masks::Mask;
use fusion_images::mediapipe::track::{Followed, Frame, Shown, Size};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::blur::{Hide, Rewrite, follow, hide, look_from, rewrite};
use crate::clips::{bad_param, ffmpeg_exe, ffmpeg_ready, num, the_video, video_ref, videos};
use crate::making::{Shape, shape_of, work_dir};
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Spotlight::new())]
}

/// The most things followed in one copy, as in Live.
const MOST: usize = 5;
/// Pictures are held this many seconds at a time to be gone through backwards.
const BACK: f64 = 6.0;

/// What is done to the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Do {
    /// The things blurred.
    Blur,
    /// Everything else dimmed.
    Light,
    /// Everything else blurred.
    Behind,
    Black,
    /// Everything else in the green other apps can take out.
    Green,
}

/// Something pressed on: when, and the places on it (true) and off it, or a box round it, as fractions of the picture.
#[derive(Debug, Clone, PartialEq)]
struct Mark {
    t: f64,
    places: Vec<(f32, f32, bool)>,
    around: Option<[f32; 4]>,
}

impl Mark {
    fn of(v: &Value) -> Option<Mark> {
        let part = |v: &Value| {
            v.as_f64()
                .filter(|x| (0.0..=1.0).contains(x))
                .map(|x| x as f32)
        };
        let t = v["t"].as_f64().filter(|t| t.is_finite() && *t >= 0.0)?;
        let around = match v["box"].as_array() {
            Some(b) => {
                let b: Vec<f32> = b.iter().map(part).collect::<Option<_>>()?;
                Some(<[f32; 4]>::try_from(b).ok()?)
            }
            None => None,
        };
        let places = v["places"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| Some((part(&p[0])?, part(&p[1])?, p[2].as_bool().unwrap_or(true))))
            .collect::<Option<Vec<_>>>()?;
        (around.is_some() || places.iter().any(|p| p.2)).then_some(Mark { t, places, around })
    }

    fn shown(&self, (w, h): (u32, u32)) -> Shown {
        let (w, h) = (w as f32, h as f32);
        match self.around {
            Some([x, y, bw, bh]) => Shown::Box(x * w, y * h, bw * w, bh * h),
            None => Shown::Places(
                self.places
                    .iter()
                    .map(|p| (p.0 * w, p.1 * h, p.2))
                    .collect(),
            ),
        }
    }
}

/// One thing along the video: its cut-out at each look (None: out of sight), in time order.
type Along = Vec<(f64, Option<Mask>)>;

/// How visible the things are at a time, dot by dot at the cut-outs' size: `sure` errs on more of them, for hiding.
fn seen_at(all: &[Along], t: f64, every: f64, sure: bool) -> Option<(Vec<f32>, (usize, usize))> {
    let mut out: Option<(Vec<f32>, (usize, usize))> = None;
    let add = |m: &Mask, much: f32, dots: &mut Vec<f32>| {
        let on = m.decode();
        if dots.is_empty() {
            dots.resize(on.len(), 0.0);
        }
        for (d, on) in dots.iter_mut().zip(on) {
            if on {
                *d = if sure { 1.0 } else { (*d + much).min(1.0) };
            }
        }
        m.size
    };
    for thing in all {
        let next = thing.partition_point(|(at, _)| *at <= t);
        let mut dots = Vec::new();
        let mut size = (0, 0);
        if sure {
            // (what moves between two looks is hidden where it was and where it will be)
            let from = thing.partition_point(|(at, _)| *at < t - 1.5 * every);
            let to = thing.partition_point(|(at, _)| *at <= t + 1.5 * every);
            for m in thing[from..to].iter().filter_map(|(_, m)| m.as_ref()) {
                size = add(m, 1.0, &mut dots);
            }
        } else {
            let (before, after) = (next.checked_sub(1).map(|i| &thing[i]), thing.get(next));
            let share = match (before, after) {
                (Some(b), Some(a)) => ((t - b.0) / (a.0 - b.0).max(1e-6)).clamp(0.0, 1.0) as f32,
                (None, _) => 1.0,
                (_, None) => 0.0,
            };
            for (at, much) in [(before, 1.0 - share), (after, share)] {
                if let Some((_, Some(m))) = at {
                    size = add(m, much, &mut dots);
                }
            }
        }
        if dots.is_empty() {
            continue;
        }
        match &mut out {
            Some((all, s)) if *s == size => {
                all.iter_mut().zip(&dots).for_each(|(a, d)| *a = a.max(*d));
            }
            Some(_) => {}
            None => out = Some((dots, size)),
        }
    }
    let (dots, size) = out?;
    let (w, h) = size;
    let reach = if sure { w.max(h) / 80 + 1 } else { 1 };
    Some((spread(&dots, (w, h), reach, sure), size))
}

/// Each dot made the largest (`most`) or the mean of those up to `reach` away, along the rows and then the columns.
fn spread(dots: &[f32], (w, h): (usize, usize), reach: usize, most: bool) -> Vec<f32> {
    let along = |from: &[f32], n: usize, at: &dyn Fn(usize, usize) -> usize, lines: usize| {
        let mut to = vec![0.0; from.len()];
        for line in 0..lines {
            for i in 0..n {
                let near =
                    (i.saturating_sub(reach)..=(i + reach).min(n - 1)).map(|j| from[at(line, j)]);
                to[at(line, i)] = if most {
                    near.fold(0.0, f32::max)
                } else {
                    near.clone().sum::<f32>() / near.count() as f32
                };
            }
        }
        to
    };
    let rows = along(dots, w, &|y, x| y * w + x, h);
    along(&rows, h, &|x, y| y * w + x, w)
}

/// The dots stretched over a plane of this size, 0 to 255.
fn stretched(dots: &[f32], (w, h): (usize, usize), (ow, oh): (usize, usize)) -> Vec<u8> {
    let steps = |n: usize, of: usize| -> Vec<(usize, usize, f32)> {
        (0..of)
            .map(|i| {
                let f = ((i as f32 + 0.5) * n as f32 / of as f32 - 0.5).clamp(0.0, (n - 1) as f32);
                (f as usize, (f as usize + 1).min(n - 1), f.fract())
            })
            .collect()
    };
    let across = steps(w, ow);
    let mut out = Vec::with_capacity(ow * oh);
    for (a, b, fy) in steps(h, oh) {
        let (top, low) = (&dots[a * w..(a + 1) * w], &dots[b * w..(b + 1) * w]);
        out.extend(across.iter().map(|&(l, r, fx)| {
            let t = top[l] * (1.0 - fx) + top[r] * fx;
            let u = low[l] * (1.0 - fx) + low[r] * fx;
            ((t * (1.0 - fy) + u * fy) * 255.0) as u8
        }));
    }
    out
}

/// Changes one picture (yuv420p), given how visible the things are in it.
fn change(
    data: &mut [u8],
    (w, h): (usize, usize),
    seen: Option<&(Vec<f32>, (usize, usize))>,
    what: Do,
) {
    let on_them = what == Do::Blur;
    if seen.is_none() && on_them {
        return;
    }
    let (luma, colour) = data.split_at_mut(w * h);
    let half = (w / 2, h / 2);
    let cell = (w.max(h) / 36).max(8);
    let planes = std::iter::once((luma, (w, h), cell, 0)).chain(
        colour
            .chunks_exact_mut(half.0 * half.1)
            .zip(1..)
            .map(|(p, n)| (p, half, cell / 2, n)),
    );
    let mut colours: Option<Vec<u8>> = None;
    for (plane, size, cell, n) in planes {
        let much = seen.map(|(dots, from)| {
            if n == 0 {
                stretched(dots, *from, size)
            } else {
                colours
                    .get_or_insert_with(|| stretched(dots, *from, size))
                    .clone()
            }
        });
        let other: Vec<u8> = match what {
            Do::Blur | Do::Behind => {
                let mut p = plane.to_vec();
                hide(&mut p, size.0, (0, 0, size.0, size.1), cell, Hide::Blur, 0);
                p
            }
            Do::Light => {
                let (zero, keep) = if n == 0 { (16.0, 0.35) } else { (128.0, 0.3) };
                plane
                    .iter()
                    .map(|v| (zero + (f32::from(*v) - zero) * keep) as u8)
                    .collect()
            }
            Do::Black => vec![[16, 128, 128][n]; plane.len()],
            Do::Green => vec![[128, 96, 55][n]; plane.len()],
        };
        for (i, (v, o)) in plane.iter_mut().zip(other).enumerate() {
            let a = much.as_ref().map_or(0, |m| u32::from(m[i]));
            let a = if on_them { a } else { 255 - a };
            *v = ((u32::from(*v) * (255 - a) + u32::from(o) * a + 127) / 255) as u8;
        }
    }
}

struct Looking<'a> {
    exe: &'a str,
    path: &'a Path,
    shape: Shape,
    rate: f64,
    size: Size,
    cancel: &'a CancellationToken,
}

fn wrong(e: fusion_images::Error) -> StepError {
    match e.kind {
        fusion_images::ErrorKind::Needs => StepError::blocked("models", e.message),
        _ => StepError::permanent(e.message),
    }
}

impl Looking<'_> {
    fn most(&self) -> u32 {
        if self.size == Size::Fine { 1024 } else { 640 }
    }

    /// The things marked in one picture, along the whole video; those nothing was found for are None.
    fn along(
        &self,
        marks: &[Mark],
        t: f64,
        told: &dyn Fn(f64),
    ) -> Result<Vec<Option<Along>>, StepError> {
        let long = self.shape.duration.filter(|d| *d > 0.0).unwrap_or(t + 1.0);
        let looks = (self.rate, self.most());
        let mut ahead: Vec<Option<Followed>> = Vec::new();
        let mut behind: Vec<Option<Followed>> = Vec::new();
        let mut out: Vec<Option<Along>> = Vec::new();
        look_from(
            self.exe,
            self.path,
            &self.shape,
            looks,
            (t, None),
            self.cancel,
            &mut |at, img| {
                let frame = self.frame(img)?;
                if out.is_empty() {
                    for m in marks {
                        let shown = m.shown((frame.1, frame.2));
                        let first = Followed::start(&frame.0, &shown, "thing").map_err(wrong)?;
                        // (what it remembers going back is its own)
                        let again = Followed::start(&frame.0, &shown, "thing").map_err(wrong)?;
                        out.push(
                            first
                                .as_ref()
                                .map(|(_, mask)| vec![(at, Some(mask.clone()))]),
                        );
                        ahead.push(first.map(|f| f.0));
                        behind.push(again.map(|f| f.0));
                    }
                    return Ok(());
                }
                on(&mut ahead, &mut out, &frame.0, at)?;
                told(((at - t) / long).clamp(0.0, 1.0));
                Ok(())
            },
        )?;
        let done = ((long - t) / long).clamp(0.0, 1.0);
        let mut to = t;
        while to > 0.0 && behind.iter().any(Option::is_some) {
            let from = (to - BACK).max(0.0);
            let mut held: Vec<(f64, RgbImage)> = Vec::new();
            look_from(
                self.exe,
                self.path,
                &self.shape,
                looks,
                (from, Some(to - from)),
                self.cancel,
                &mut |at, img| {
                    if at < to - 0.25 / self.rate {
                        held.push((at, img));
                    }
                    Ok(())
                },
            )?;
            for (at, img) in held.into_iter().rev() {
                if self.cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                on(&mut behind, &mut out, &self.frame(img)?.0, at)?;
                told((done + (t - at) / long).clamp(0.0, 1.0));
            }
            to = from;
        }
        for along in out.iter_mut().flatten() {
            along.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        Ok(out)
    }

    fn frame(&self, img: RgbImage) -> Result<(Frame, u32, u32), StepError> {
        let (w, h) = img.dimensions();
        let frame = Frame::sized(&DynamicImage::ImageRgb8(img), self.size).map_err(wrong)?;
        Ok((frame, w, h))
    }
}

/// The next picture for each thing.
fn on(
    things: &mut [Option<Followed>],
    out: &mut [Option<Along>],
    frame: &Frame,
    at: f64,
) -> Result<(), StepError> {
    for (thing, along) in things.iter_mut().zip(out) {
        if let (Some(f), Some(along)) = (thing, along) {
            along.push((at, f.next(frame).map_err(wrong)?));
        }
    }
    Ok(())
}

pub struct Spotlight {
    spec: StepSpec,
}

impl Spotlight {
    pub fn new() -> Spotlight {
        Spotlight {
            spec: StepSpec::new("video.spotlight", 1, Class::Cpu)
                .title("Blur or keep what you press on")
                .doc(
                    "Makes a copy of a video with the things you press on in one of its pictures blurred, or kept \
                     while everything else is dimmed, blurred, black or green. Each is cut out and followed as it \
                     moves, forwards and backwards from where you pressed, and picked up again when it comes back \
                     into sight (Google's mask tracker, on this computer). It can lose a thing or take something \
                     else for it, so watch the copy through before you share it. Your original isn't changed.",
                )
                .group("make/video")
                .role(Role::Make)
                .memo(false)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("video", PortType::Video).doc("the copy"))
                .output(Port::new("facts", PortType::Facts).doc("spotlight: {things, how, seconds}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "marks": {"type": "array", "title": "What to follow", "items": {"type": "object"},
                                  "description": "Up to five things, each {t, places} or {t, box}: t is the second of the picture it's shown in, places are [x, y, true] on it and [x, y, false] off it, box is [x, y, width, height], all as parts of the picture from 0 to 1. Easiest from a video's own page: Make a copy."},
                        "how": {"type": "string", "enum": ["blur", "highlight", "blur_rest", "black", "green"], "default": "blur",
                                "title": "What to do", "description": "blur: them. highlight: the rest is dimmed. blur_rest, black, green: only they stay."},
                        "looks": {"type": "number", "minimum": 1, "maximum": 30, "default": 8, "title": "Looks a second",
                                  "description": "More follows quick things better, and takes longer."},
                        "size": {"type": "string", "enum": ["quick", "fine"], "default": "quick", "title": "Edges",
                                 "description": "fine: cleaner, about five times slower."}
                    }
                })),
        }
    }
}

impl Default for Spotlight {
    fn default() -> Spotlight {
        Spotlight::new()
    }
}

#[async_trait::async_trait]
impl Step for Spotlight {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let word = |k: &str, or: &str| p.get(k).and_then(Value::as_str).unwrap_or(or).to_string();
        let asked = p
            .get("marks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if asked.is_empty() {
            return Err(bad_param(
                "nothing to follow: open the video, choose Make a copy, and press on the thing",
            ));
        }
        if asked.len() > MOST {
            return Err(bad_param("at most five things are followed at once"));
        }
        let mut marks: Vec<Mark> = asked
            .iter()
            .map(Mark::of)
            .collect::<Option<_>>()
            .ok_or_else(|| {
                bad_param(
                    "marks: each needs t, and places on the thing or a box round it, from 0 to 1",
                )
            })?;
        marks.sort_by(|a, b| a.t.total_cmp(&b.t));
        let how = word("how", "blur");
        let what = match how.as_str() {
            "highlight" => Do::Light,
            "blur_rest" => Do::Behind,
            "black" => Do::Black,
            "green" => Do::Green,
            _ => Do::Blur,
        };
        let rate = num(p, "looks", 8.0).clamp(1.0, 30.0);
        let size = if word("size", "quick") == "fine" {
            Size::Fine
        } else {
            Size::Quick
        };
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let (tx, rx) = tokio::sync::watch::channel(0.0f64);
        let work = tokio::task::spawn_blocking(move || {
            let told = |x: f64| {
                let _ = tx.send(x);
            };
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let shape = shape_of(&exe, &path, &cancel)?;
            if shape
                .duration
                .is_some_and(|d| marks.iter().any(|m| m.t >= d))
            {
                return Err(bad_param("a mark is after the end of the video"));
            }
            let looking = Looking {
                exe: &exe,
                path: &path,
                shape,
                rate: rate.min(shape.fps),
                size,
                cancel: &cancel,
            };
            // things shown in the same picture are followed together: reading a picture is most of the work
            let groups: Vec<&[Mark]> = marks.chunk_by(|a, b| b.t - a.t < 0.02).collect();
            let mut all: Vec<Along> = Vec::new();
            for (n, group) in groups.iter().enumerate() {
                let told = |x: f64| told(0.8 * (n as f64 + x) / groups.len() as f64);
                all.extend(
                    looking
                        .along(group, group[0].t, &told)?
                        .into_iter()
                        .flatten(),
                );
            }
            if all.is_empty() {
                return Err(StepError::permanent(
                    "there was nothing to follow where you pressed: press on the middle of the thing, or draw a box round it",
                )
                .with_kind("nothing there"));
            }
            let out = dir.join("spotlight.mp4");
            let full = (shape.width as usize, shape.height as usize);
            let every = 1.0 / looking.rate;
            rewrite(
                &Rewrite {
                    exe: &exe,
                    path: &path,
                    out: &out,
                    shape,
                    sound: None,
                    rgb_to: None,
                    span: (0.0, None),
                },
                &cancel,
                &|x| told(0.8 + 0.2 * x),
                &mut |t, data| {
                    let seen = seen_at(&all, t, every, what == Do::Blur);
                    change(data, full, seen.as_ref(), what);
                    Ok(())
                },
            )?;
            Ok((out, all.len(), marks.len(), shape))
        });
        let (file, found, asked, shape) = follow(&ctx, work, rx).await?;
        (ctx.progress)(1.0);
        let facts = json!({"spotlight": {"things": found, "missed": asked - found, "how": how,
                                         "width": shape.width, "height": shape.height}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "spotlight".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(facts["spotlight"].clone()),
            ..NewDerivative::default()
        });
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("video", video_ref("spotlight", ""))
            .value("facts", facts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thing 10 dots wide in a picture of 40 by 20, `x` from the left.
    fn thing(x: usize) -> Option<Mask> {
        let rows: Vec<bool> = (0..20 * 40)
            .map(|i| (5..15).contains(&(i / 40)) && (x..x + 10).contains(&(i % 40)))
            .collect();
        Mask::of("thing", 1.0, &rows, (40, 20))
    }

    #[test]
    fn a_mark_is_places_or_a_box_inside_the_picture() {
        let m = Mark::of(&json!({"t": 1.5, "places": [[0.5, 0.25, true], [0.1, 0.1, false]]}));
        assert_eq!(
            m.map(|m| m.shown((200, 100))),
            Some(Shown::Places(vec![
                (100.0, 25.0, true),
                (20.0, 10.0, false)
            ]))
        );
        let m = Mark::of(&json!({"t": 0, "box": [0.5, 0.5, 0.25, 0.1]}));
        assert_eq!(
            m.map(|m| m.shown((200, 100))),
            Some(Shown::Box(100.0, 50.0, 50.0, 10.0))
        );
        for bad in [
            json!({"places": [[0.5, 0.5]]}),
            json!({"t": 1, "places": [[0.5, 0.5, false]]}),
            json!({"t": 1, "places": [[1.5, 0.5]]}),
            json!({"t": -1, "places": [[0.5, 0.5]]}),
            json!({"t": 1, "box": [0.1, 0.1, 0.5]}),
            json!({"t": 1}),
        ] {
            assert_eq!(Mark::of(&bad), None, "{bad}");
        }
    }

    #[test]
    fn between_two_looks_a_hidden_thing_is_hidden_at_both_places() {
        let all = [vec![
            (0.0, thing(0)),
            (1.0, thing(20)),
            (2.0, None),
            (9.0, None),
        ]];
        let at = |t: f64, x: usize, sure: bool| {
            seen_at(&all, t, 1.0, sure).map_or(0.0, |(d, _)| d[10 * 40 + x])
        };
        assert_eq!((at(0.5, 5, true), at(0.5, 25, true)), (1.0, 1.0));
        assert_eq!((at(0.5, 5, false), at(0.5, 25, false)), (0.5, 0.5));
        assert_eq!((at(0.0, 5, false), at(0.0, 25, false)), (1.0, 0.0));
        // gone for good
        assert!(seen_at(&all, 8.0, 1.0, true).is_none());
        assert!(seen_at(&all, 8.0, 1.0, false).is_none());
        assert!(seen_at(&[], 0.0, 1.0, false).is_none());
    }

    #[test]
    fn only_what_should_change_changes() {
        let (w, h) = (80, 40);
        let picture: Vec<u8> = (0..w * h * 3 / 2)
            .map(|i| (40 + i * 7 % 160) as u8)
            .collect();
        let all = [vec![(0.0, thing(0))]];
        let seen = seen_at(&all, 0.0, 1.0, false);
        let (on, off) = (20 * w + 10, 20 * w + 60);
        for (what, thing_same, rest_same) in [
            (Do::Blur, false, true),
            (Do::Light, true, false),
            (Do::Behind, true, false),
            (Do::Black, true, false),
            (Do::Green, true, false),
        ] {
            let mut p = picture.clone();
            change(&mut p, (w, h), seen.as_ref(), what);
            assert_eq!(p[on..on + 4] == picture[on..on + 4], thing_same, "{what:?}");
            assert_eq!(
                p[off..off + 4] == picture[off..off + 4],
                rest_same,
                "{what:?}"
            );
        }
        // nothing in sight: nothing to hide, or nothing to keep
        let mut p = picture.clone();
        change(&mut p, (w, h), None, Do::Blur);
        assert_eq!(p, picture);
        change(&mut p, (w, h), None, Do::Black);
        assert!(p[..w * h].iter().all(|v| *v == 16) && p[w * h..].iter().all(|v| *v == 128));
    }
}
