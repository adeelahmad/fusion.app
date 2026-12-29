//! `make.clip` (plan P12, ADR-171): a short video from pictures, moments of videos and words, by ffmpeg on this
//! computer. The words are read aloud over it. With words and nothing picked, each part of the text gets the picture
//! of the person's own that fits it best (the picture search's index), so nothing is drawn that didn't happen.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_crypt::door::Readable;
use fusion_flow::step::{
    Class, Inputs, NewMade, Readiness, Step, StepCtx, StepEnv, StepOutputs, StepSpec,
};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_images::decode;
use fusion_ml::speech::{self, Voice};
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_resources::model::Ref;
use pycompat::Py;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::app_of;
use crate::clips::{
    base_args, codec_args, duration_said, ffmpeg_exe, ffmpeg_ready, path_arg, run_ffmpeg,
    video_codec,
};
use crate::llm::{self, as_text};
use crate::make::{ask_port, name_of, py_failure, settled, title_in, voice_names, voices, word};
use crate::meta::blocking;
use crate::tune;
use crate::video::ffmpeg_setting;

/// Pictures and moments one video is made of.
const MOST: usize = 120;
/// The most characters read aloud over it: about twenty minutes.
const MOST_WORDS: usize = 16_000;
/// A picture and a text further apart than this don't belong together (CLIP's cosine).
const FITS: f64 = 0.18;
/// How long a picture stays at least when the words share themselves out over them.
const SHORTEST: f64 = 1.5;
/// A video with no end given: its first seconds.
const MOMENT: f64 = 10.0;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Film::new())]
}

/// `make.clip`.
pub struct Film {
    spec: StepSpec,
}

impl Film {
    pub fn new() -> Film {
        Film {
            spec: StepSpec::new("make.clip", 1, Class::Cpu)
                .title("Make a video")
                .doc(
                    "Puts your pictures and moments of your videos one after another as a short video, with your \
                     words read aloud over it if you give any, and music under it if you say what it should sound \
                     like. With words only, it looks in your own pictures for \
                     the ones that fit each part of the text.",
                )
                .group("make")
                .role(Role::Make)
                .input(Port::new("text", PortType::Text).optional().doc("words to read aloud over it"))
                .input(ask_port())
                .output(Port::new("seconds", PortType::Json).doc("how long it is"))
                .memo(false)
                .params(json!({"type": "object", "properties": {
                    "items": {"type": "array", "items": {"type": "object"}, "default": [], "title": "Pictures and moments",
                              "description": "In order: {\"ref\": \"x12\"} for a picture, and for a video also \"start\" and \"end\" in seconds. \"seconds\" is how long a picture stays."},
                    "text": {"type": "string", "default": "", "title": "Words to read aloud", "x-multiline": true},
                    "voice": {"type": "string", "default": speech::FIRST, "title": "Voice", "enum": voices(), "x-names": voice_names()},
                    "pace": {"type": "number", "minimum": 0.5, "maximum": 2, "default": 1, "title": "Pace"},
                    "shape": {"type": "string", "enum": ["wide", "tall", "square"], "x-names": {"wide": "Wide, for a screen", "tall": "Tall, for a phone", "square": "Square"}, "default": "wide", "title": "Shape"},
                    "each_s": {"type": "number", "minimum": 0.5, "maximum": 60, "default": 4, "title": "Seconds for each picture", "description": "With words, the pictures share the time the words take instead."},
                    "sound": {"type": "boolean", "default": true, "title": "Keep the videos' own sound", "description": "Quieter while words are read."},
                    "music": crate::tune::under_param(),
                    "title": {"type": "string", "default": "", "title": "Title"}
                }})),
        }
    }
}

impl Default for Film {
    fn default() -> Film {
        Film::new()
    }
}

/// One thing in the video.
struct Shot {
    file: Readable,
    still: bool,
    /// The reference and title it's listed under.
    from: String,
    title: String,
    start: f64,
    end: Option<f64>,
    seconds: Option<f64>,
}

fn number(v: &Value, k: &str) -> Option<f64> {
    v.get(k)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
}

fn bad(m: String) -> StepError {
    StepError::permanent(m).with_kind("no such file")
}

/// The picture or video an item names.
fn shot(api: &Arc<Api>, item: &Value) -> Result<Shot, StepError> {
    let r = item
        .as_str()
        .or_else(|| item.get("ref").and_then(Value::as_str))
        .unwrap_or_default();
    let st = api.store().map_err(|e| py_failure(&e))?;
    let here = fusion_resources::schema::here(&st).map_err(|e| py_failure(&e))?;
    let found = Ref::parse(r)
        .and_then(|r| fusion_resources::read::resolve(&st, &here, r))
        .map_err(|e| bad(format!("{r}: {}", e.message)))?;
    let rid = found
        .resource_id
        .ok_or_else(|| bad(format!("{r} has no file of its own here")))?;
    let row = db::one(
        &st,
        "SELECT r.kind, COALESCE(NULLIF(r.title, ''), r.name, m.name) AS t FROM resources r \
         LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?",
        &[Py::Int(rid.into())],
    )
    .map_err(|e| py_failure(&e))?
    .ok_or_else(|| bad(format!("{r} isn't here any more")))?;
    let title = match db::at(&row, "t") {
        Py::Str(s) => s.to_string(),
        _ => r.to_string(),
    };
    let key = item.get("key").and_then(Value::as_str).unwrap_or_default();
    let still = match db::at(&row, "kind").to_str().as_ref() {
        "image" => true,
        "video" => !key.is_empty(),
        _ => {
            return Err(StepError::permanent(format!(
                "“{title}” is neither a picture nor a video."
            ))
            .with_kind("not a picture"));
        }
    };
    let file = crate::pictures::file_for(api, &st, rid, key)
        .ok_or_else(|| bad(format!("“{title}” isn't on this computer")))?;
    let (start, end) = (number(item, "start").unwrap_or(0.0), number(item, "end"));
    if end.is_some_and(|e| e <= start) {
        return Err(
            StepError::permanent(format!("“{title}”: the end must come after the start."))
                .with_kind("params"),
        );
    }
    Ok(Shot {
        file,
        still,
        from: r.to_string(),
        title,
        start,
        end,
        seconds: number(item, "seconds").filter(|s| *s >= 0.2),
    })
}

/// The text in the parts a picture is looked for: paragraphs, and long ones by their sentences.
pub fn parts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let mut now = String::new();
        for s in para.split_inclusive(['.', '!', '?', '\n']) {
            if !now.trim().is_empty() && now.chars().count() + s.chars().count() > 160 {
                out.push(std::mem::take(&mut now).trim().to_string());
            }
            now.push_str(s);
        }
        if !now.trim().is_empty() {
            out.push(now.trim().to_string());
        }
    }
    out.truncate(MOST);
    out
}

/// Whether this is in the vault: only the person puts one of those in a video, by picking it.
fn in_vault(st: &Store, r: &str) -> bool {
    let own = |rid: i64| {
        db::one(
            st,
            "SELECT COALESCE(r.path, m.path) AS p FROM resources r LEFT JOIN media m ON m.id = r.media_id WHERE r.id = ?",
            &[Py::Int(rid.into())],
        )
    };
    r.strip_prefix('x')
        .and_then(|n| n.parse().ok())
        .and_then(|rid| own(rid).ok().flatten())
        .is_some_and(|row| fusion_crypt::door::is_ours(Path::new(&*db::at(&row, "p").to_str())))
}

/// The person's own picture that fits each part of the text best, none twice.
fn fitting(api: &Arc<Api>, text: &str) -> Result<Vec<Value>, StepError> {
    let st = api.store().map_err(|e| py_failure(&e))?;
    let mut out: Vec<Value> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for part in parts(text) {
        let found =
            crate::pictures::search(&st, &part, 12).map_err(crate::pictures::model_error)?;
        let best = found["pictures"].as_array().and_then(|a| {
            a.iter().find(|h| {
                h["similarity"].as_f64().unwrap_or(0.0) >= FITS
                    && h["resource"]
                        .as_str()
                        .is_some_and(|r| !used.iter().any(|u| u == r) && !in_vault(&st, r))
            })
        });
        if let Some(h) = best {
            used.push(as_text(&h["resource"]));
            out.push(json!({"ref": h["resource"], "key": h["key"],
                            "weight": part.chars().count()}));
        }
    }
    if out.is_empty() {
        return Err(StepError::permanent(
            "None of your pictures fits these words. Pick some, or bring your pictures in first.",
        )
        .with_kind("no pictures"));
    }
    Ok(out)
}

/// How long each shot stays. `lens`: what a video or a picture with its own time takes, None for one that shares the
/// rest; `weights` their shares; `words` how long the reading takes (0: none), `each` a picture's time without it.
pub fn shares(lens: &[Option<f64>], weights: &[f64], words: f64, each: f64) -> Vec<f64> {
    let taken: f64 = lens.iter().flatten().sum();
    let all: f64 = lens
        .iter()
        .zip(weights)
        .filter(|(l, _)| l.is_none())
        .map(|(_, w)| w)
        .sum();
    let mut out: Vec<f64> = lens
        .iter()
        .zip(weights)
        .map(|(l, w)| match l {
            Some(s) => *s,
            None if words > 0.0 => ((words - taken).max(0.0) * w / all.max(1e-9)).max(SHORTEST),
            None => each,
        })
        .collect();
    // (words that go on after the last moment: it stays on its last picture)
    let short = words - out.iter().sum::<f64>();
    if short > 0.0
        && let Some(last) = out.last_mut()
    {
        *last += short;
    }
    out
}

fn secs(s: f64) -> String {
    format!("{s:.3}")
}

/// A picture as one frame of the video's size: whole, on itself blurred.
fn still(
    exe: &str,
    from: &Path,
    dir: &Path,
    i: usize,
    (w, h): (u32, u32),
    cancel: &CancellationToken,
) -> Result<PathBuf, StepError> {
    let img = decode::first(from, Some(Path::new(exe))).map_err(crate::pictures::model_error)?;
    let kept = dir.join(format!("picture-{i:04}"));
    let mime = decode::save_viewable(&img, &kept).map_err(crate::pictures::model_error)?;
    let plain = kept.with_extension(if mime == "image/png" { "png" } else { "jpg" });
    std::fs::rename(&kept, &plain)
        .map_err(|e| StepError::transient(format!("the work folder: {e}")))?;
    let out = dir.join(format!("frame-{i:04}.png"));
    let mut args = base_args();
    args.extend(["-i".into(), path_arg(&plain), "-filter_complex".into()]);
    args.push(format!(
        "[0:v]split[a][b];[a]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},gblur=sigma=28,\
         eq=brightness=-0.12[bg];[b]scale={w}:{h}:force_original_aspect_ratio=decrease[fg];\
         [bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1"
    ));
    args.extend(["-frames:v".into(), "1".into(), path_arg(&out)]);
    run_ffmpeg(exe, &args, cancel)?;
    Ok(out)
}

/// What the video is to be.
struct Plan {
    size: (u32, u32),
    each: f64,
    sound: bool,
    text: String,
    voice: Voice,
    pace: f32,
    /// What the music under it sounds like; empty: none.
    music: String,
    seed: u64,
    name: String,
    title: String,
}

fn film(
    exe: &str,
    dir: &Path,
    shots: &[Shot],
    weights: &[f64],
    plan: &Plan,
    cancel: &CancellationToken,
) -> Result<(PathBuf, f64), StepError> {
    let fail = |e: std::io::Error| StepError::transient(format!("the work folder: {e}"));
    std::fs::create_dir_all(dir).map_err(fail)?;
    let (w, h) = plan.size;
    let words = fusion_voice::speakable(&plan.text);
    let mut reading = None;
    let mut read_s = 0.0;
    let mut loud = None;
    if !words.trim().is_empty() {
        let cache = fusion_pipeline::work::cache_dir();
        let said = speech::speak(&cache, &words, plan.voice, plan.pace, &|| {
            cancel.is_cancelled()
        })
        .map_err(|e| StepError::permanent(e.to_string()))?;
        read_s = said.len() as f64 / f64::from(speech::RATE) + 0.6;
        loud = tune::loudness(&said);
        let wav = dir.join("words.wav");
        std::fs::write(
            &wav,
            fusion_voice::wav::encode_made(
                &said,
                speech::RATE,
                1,
                fusion_voice::wav::made_by(plan.voice.id == speech::OWN),
            ),
        )
        .map_err(fail)?;
        reading = Some(wav);
    }
    // (a video's length and whether it has sound)
    let mut lens = Vec::new();
    let mut heard = Vec::new();
    for s in shots {
        if s.still {
            lens.push(s.seconds);
            heard.push(false);
            continue;
        }
        let mut args = base_args();
        args.extend([
            "-i".into(),
            path_arg(s.file.path()),
            "-map".into(),
            "0:v:0".into(),
        ]);
        args.extend([
            "-frames:v".into(),
            "1".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
        let (_, said) = run_ffmpeg(exe, &args, cancel)?;
        let whole = duration_said(&said).unwrap_or(f64::MAX);
        if s.start >= whole {
            return Err(StepError::permanent(format!(
                "“{}” is only {whole:.0} seconds long.",
                s.title
            ))
            .with_kind("params"));
        }
        let end = s
            .end
            .unwrap_or(s.start + s.seconds.unwrap_or(MOMENT))
            .min(whole);
        lens.push(Some(end - s.start));
        heard.push(
            said.lines()
                .any(|l| l.contains("Stream #0:") && l.contains("Audio:")),
        );
    }
    let times = shares(&lens, weights, read_s, plan.each);
    let codec = video_codec(exe);
    let mut list = String::new();
    for (i, s) in shots.iter().enumerate() {
        let part = dir.join(format!("part-{i:04}.mp4"));
        let t = times[i];
        let fades = |t: f64| {
            let f = 0.3_f64.min(t / 4.0);
            format!(
                "fade=t=in:st=0:d={},fade=t=out:st={}:d={}",
                secs(f),
                secs(t - f),
                secs(f)
            )
        };
        let mut args = base_args();
        let look = if s.still {
            let frame = still(exe, s.file.path(), dir, i, plan.size, cancel)?;
            args.extend(["-loop".into(), "1".into(), "-framerate".into(), "25".into()]);
            args.extend(["-i".into(), path_arg(&frame)]);
            fades(t)
        } else {
            args.extend(["-ss".into(), secs(s.start)]);
            args.extend(["-t".into(), secs(lens[i].unwrap_or(t)), "-i".into()]);
            args.push(path_arg(s.file.path()));
            format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=25,\
                 tpad=stop_mode=clone:stop_duration={},{}",
                secs((t - lens[i].unwrap_or(t)).max(0.0) + 0.1),
                fades(t)
            )
        };
        args.extend(["-f".into(), "lavfi".into(), "-i".into()]);
        args.push("anullsrc=r=48000:cl=stereo".into());
        args.extend([
            "-vf".into(),
            look,
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
        ]);
        if heard[i] && plan.sound {
            args.extend(["0:a:0".into(), "-af".into(), "aresample=48000,apad".into()]);
        } else {
            args.push("1:a:0".into());
        }
        args.extend(codec_args(codec));
        args.extend([
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-r".into(),
            "25".into(),
        ]);
        args.extend(["-video_track_timescale".into(), "12800".into()]);
        args.extend(["-c:a".into(), "aac".into(), "-ar".into(), "48000".into()]);
        args.extend([
            "-ac".into(),
            "2".into(),
            "-t".into(),
            secs(t),
            path_arg(&part),
        ]);
        run_ffmpeg(exe, &args, cancel)?;
        list.push_str(&format!(
            "file '{}'\n",
            path_arg(&part).replace('\'', "'\\''")
        ));
    }
    let parts = dir.join("parts.txt");
    std::fs::write(&parts, list).map_err(fail)?;
    let out = dir.join(&plan.name);
    let total: f64 = times.iter().sum();
    let mut args = base_args();
    args.extend([
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
    ]);
    args.push(path_arg(&parts));
    let music = if plan.music.is_empty() {
        None
    } else {
        // (quiet under words, a little more under the videos' own sound, and heard on its own over pictures)
        let level = match loud {
            Some(words) => words * tune::UNDER_WORDS,
            None if plan.sound && heard.contains(&true) => tune::LOUD * 0.35,
            None => tune::LOUD * 0.8,
        };
        let bed = tune::bed(&plan.music, total, level, plan.seed, cancel)?;
        let wav = dir.join("music.wav");
        std::fs::write(
            &wav,
            fusion_voice::wav::encode_in(&bed, fusion_ml::music::RATE, 2),
        )
        .map_err(fail)?;
        Some(wav)
    };
    if reading.is_some() || music.is_some() {
        // the videos' own sound, the words and the music, each its own input, summed
        let mut how = format!(
            "[0:a]volume={}[own];",
            if reading.is_some() { "0.18" } else { "1" }
        );
        let mut all = String::from("[own]");
        let mut n = 1;
        if let Some(wav) = &reading {
            args.extend(["-i".into(), path_arg(wav)]);
            how.push_str("[1:a]aresample=48000,adelay=200:all=1,apad[words];");
            all.push_str("[words]");
            n += 1;
        }
        if let Some(wav) = &music {
            args.extend(["-i".into(), path_arg(wav)]);
            how.push_str(&format!("[{n}:a]apad[music];"));
            all.push_str("[music]");
            n += 1;
        }
        args.extend(["-filter_complex".into()]);
        args.push(format!(
            "{how}{all}amix=inputs={n}:duration=first:normalize=0[a]"
        ));
        args.extend(["-map".into(), "0:v".into(), "-map".into(), "[a]".into()]);
        args.extend(["-c:v".into(), "copy".into(), "-c:a".into(), "aac".into()]);
        args.extend(["-b:a".into(), "160k".into(), "-t".into(), secs(total)]);
    } else {
        args.extend(["-c".into(), "copy".into()]);
    }
    args.extend(["-metadata".into(), format!("title={}", plan.title)]);
    let mut by = Vec::new();
    if reading.is_some() {
        let voice = fusion_voice::wav::made_by(plan.voice.id == speech::OWN);
        by.push(format!("Read aloud: {voice}"));
    }
    if music.is_some() {
        by.push(tune::MADE.to_string());
    }
    if !by.is_empty() {
        args.extend(["-metadata".into(), format!("comment={}", by.join(". "))]);
    }
    args.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
    run_ffmpeg(exe, &args, cancel)?;
    Ok((out, total))
}

/// The name a video goes by when it's given none.
fn titled(p: &Map<String, Value>, text: &str, shots: &[Shot]) -> String {
    match word(p, "title") {
        "" => title_in(text)
            .or_else(|| {
                let first: String = text.trim().chars().take(60).collect();
                (!first.is_empty()).then_some(first)
            })
            .or_else(|| shots.first().map(|s| s.title.clone()))
            .unwrap_or_else(|| "Video".into()),
        t => t.to_string(),
    }
}

#[async_trait::async_trait]
impl Step for Film {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = settled(&ctx, &inputs);
        let text = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => as_text(v),
            None => word(&p, "text").to_string(),
        };
        if text.chars().count() > MOST_WORDS {
            return Err(StepError::permanent(format!(
                "That's more than {MOST_WORDS} characters, over twenty minutes aloud. Make it in parts."
            ))
            .with_kind("too long"));
        }
        let mut items: Vec<Value> = p
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if items.is_empty() && ctx.resource.id > 0 {
            items.push(json!({"ref": format!("x{}", ctx.resource.id)}));
        }
        if items.is_empty() && text.trim().is_empty() {
            return Err(StepError::permanent(
                "Pick pictures or moments of videos, or write the words it's about.",
            )
            .with_kind("no input"));
        }
        if items.len() > MOST {
            return Err(StepError::permanent(format!(
                "That's more than {MOST} pictures and moments. Make it in parts."
            ))
            .with_kind("too long"));
        }
        let voice = match word(&p, "voice") {
            "" => speech::FIRST.to_string(),
            v => v.to_string(),
        };
        let plan_of = |title: String| -> Result<Plan, StepError> {
            Ok(Plan {
                size: match word(&p, "shape") {
                    "tall" => (720, 1280),
                    "square" => (960, 960),
                    _ => (1280, 720),
                },
                each: p
                    .get("each_s")
                    .and_then(Value::as_f64)
                    .unwrap_or(4.0)
                    .clamp(0.5, 60.0),
                sound: p.get("sound").and_then(Value::as_bool).unwrap_or(true),
                text: text.clone(),
                voice: Voice::of(&voice).ok_or_else(|| {
                    StepError::permanent(format!("there's no voice called {voice}"))
                })?,
                pace: p.get("pace").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                music: tune::asked(word(&p, "music"))?,
                seed: tune::seed_of(&p),
                name: name_of(&title, "Video", "mp4"),
                title,
            })
        };
        let api = Arc::clone(&app_of(ctx.env).ok_or_else(llm::no_app)?.api);
        let looked = text.clone();
        let (shots, weights) = blocking(&ctx, move || {
            if items.is_empty() {
                items = fitting(&api, &looked)?;
            }
            let weights: Vec<f64> = items
                .iter()
                .map(|i| number(i, "weight").unwrap_or(1.0).max(1.0))
                .collect();
            let shots = items
                .iter()
                .map(|i| shot(&api, i))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((shots, weights))
        })
        .await?;
        let plan = plan_of(titled(&p, &text, &shots))?;
        let (title, spoken) = (plan.title.clone(), !text.trim().is_empty());
        let music = tune::note(&plan.music, plan.seed);
        let mut sources: Vec<Value> = Vec::new();
        for s in &shots {
            if !sources.iter().any(|x| x["ref"] == json!(s.from)) {
                sources.push(json!({"ref": s.from, "title": s.title}));
            }
        }
        let (setting, dir, cancel) = (
            ffmpeg_setting(ctx.env),
            ctx.work_dir.clone(),
            ctx.cancel.clone(),
        );
        let (file, seconds) = blocking(&ctx, move || {
            let exe = ffmpeg_exe(&setting)?;
            tune::ready(&plan.music)?;
            film(&exe, &dir, &shots, &weights, &plan, &cancel)
        })
        .await?;
        let seconds = (seconds * 10.0).round() / 10.0;
        let mut out = StepOutputs::default().value("seconds", json!(seconds));
        out.made.push(NewMade {
            kind: "video".into(),
            file,
            executor: "builtin:ffmpeg".into(),
            model: spoken
                .then(|| Voice::of(&voice).map(|v| v.model().to_string()))
                .flatten(),
            prompt: spoken.then(|| text.clone()),
            params: Some(
                json!({"title": title, "seconds": seconds, "sources": sources, "music": music}),
            ),
            ..NewMade::default()
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_share_the_time_the_words_take() {
        // a moment of 4 s, and two pictures over 10 s of words, the second with twice the text
        let t = shares(&[Some(4.0), None, None], &[1.0, 1.0, 2.0], 10.0, 4.0);
        assert_eq!(t, vec![4.0, 2.0, 4.0]);
        // no words: a picture's own time
        assert_eq!(
            shares(&[None, Some(2.5)], &[1.0, 1.0], 0.0, 4.0),
            vec![4.0, 2.5]
        );
        // more words than moments: the last one stays
        assert_eq!(shares(&[Some(2.0)], &[1.0], 5.0, 4.0), vec![5.0]);
        // so many pictures that each gets its shortest time
        assert_eq!(shares(&[None, None], &[1.0, 1.0], 1.0, 4.0), vec![1.5, 1.5]);
    }

    #[test]
    fn a_text_in_the_parts_a_picture_is_looked_for() {
        let t = "We went to the sea.\n\nThe dog ran. It rained.";
        assert_eq!(
            parts(t),
            vec!["We went to the sea.", "The dog ran. It rained."]
        );
        let long = "A sentence that is about forty characters. ".repeat(9);
        assert!(parts(&long).iter().all(|p| p.chars().count() <= 160));
        assert_eq!(parts("  \n\n ").len(), 0);
    }
}
