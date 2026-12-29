//! A video made ready to share or to work with (ADR-166): ffmpeg and plain arithmetic, no model.
//!
//! - `video.subtitles` (extract): the subtitles that come with a video: the tracks inside it, and the `.srt` and
//!   `.vtt` files beside it that somebody else wrote.
//! - `video.add_subtitles` (make): the transcript put on the video as subtitles, drawn into the picture (they show in
//!   every player) or as a track to switch on, with the subtitle file beside it.
//! - `media.parts` (extract): where to split a long recording: at long breaks, then near even times at the longest
//!   pause, each part named by the words that set it apart.
//! - `media.split` (derive): the recording cut into those parts, a file each.
//! - `video.transcode` (derive): a copy that plays everywhere (H.264 and AAC in an MP4), smaller if asked, or to fit
//!   under a size; or only its sound.
//! - `video.cues` (extract): black pictures, frozen pictures and silence, with their times.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Readiness, Step, StepCtx, StepEnv,
    StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_reads::db;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::app_of;
use crate::clips::{
    bad_param, base_args, codec_args, duration_said, ffmpeg_exe, ffmpeg_ready, num, path_arg,
    run_ffmpeg, run_ffmpeg_in, scenes_of, the_video, video_codec, video_ref, videos,
};
use crate::meta::blocking;
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Subtitles::new()),
        Arc::new(AddSubtitles::new()),
        Arc::new(Parts::new()),
        Arc::new(Split::new()),
        Arc::new(Transcode::new()),
        Arc::new(Cues::new()),
    ]
}

const GROUP: &str = "take-in/video";

fn text<'a>(p: &'a Value, k: &str, or: &'a str) -> &'a str {
    p.get(k).and_then(Value::as_str).unwrap_or(or)
}

fn io(what: &str, e: &std::io::Error) -> StepError {
    StepError::transient(format!("{what}: {e}"))
}

/// The step's work folder, made.
pub(crate) fn work_dir(dir: &Path) -> Result<(), StepError> {
    std::fs::create_dir_all(dir).map_err(|e| io("the work folder", &e))
}

pub(crate) fn recordings() -> Predicate {
    Predicate::Kind {
        any: vec!["audio".into(), "video".into()],
    }
}

// ------------------------------------------------------------------------------------------------ the transcript

/// A line of a transcript.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    pub t0: f64,
    pub t1: f64,
    pub who: String,
    pub text: String,
    pub translation: String,
}

/// A recording's lines as the catalogue has them (the owner's corrections in them), and its language.
pub(crate) fn lines_kept(ctx: &StepCtx<'_>) -> Result<(Vec<Said>, Option<String>), StepError> {
    let (Some(app), Some(media)) = (app_of(ctx.env), ctx.resource.media_id) else {
        return Ok((Vec::new(), None));
    };
    let failed = |e: fusion_config::PyError| StepError::transient(e.message);
    let st = app.api.store().map_err(failed)?;
    let rows = db::all(
        &st,
        "SELECT s.t0, s.t1, s.text, s.translation, s.language, COALESCE(v.name, s.speaker) AS who FROM segments s \
         LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx",
        &[Py::Int(media.into())],
    )
    .map_err(failed)?;
    let word = |r: &Dict, k: &str| match db::at(r, k) {
        Py::Str(s) => s.trim().to_string(),
        _ => String::new(),
    };
    let language = rows
        .iter()
        .map(|r| word(r, "language"))
        .find(|l| !l.is_empty());
    let lines = rows
        .iter()
        .filter_map(|r| {
            let t0 = fusion_reads::py::number(db::at(r, "t0"))?;
            Some(Said {
                t0,
                t1: fusion_reads::py::number(db::at(r, "t1")).unwrap_or(t0),
                who: word(r, "who"),
                text: word(r, "text"),
                translation: word(r, "translation"),
            })
        })
        .collect();
    Ok((lines, language))
}

/// Lines from a Transcript value (`{"lines": [{t0, t1, text, speaker?, translation?}]}`).
pub fn lines_of(v: &Value) -> Vec<Said> {
    let word = |l: &Value, k: &str| {
        l.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    v.get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let t0 = l.get("t0")?.as_f64()?;
            Some(Said {
                t0,
                t1: l.get("t1").and_then(Value::as_f64).unwrap_or(t0),
                who: word(l, "speaker"),
                text: word(l, "text"),
                translation: word(l, "translation"),
            })
        })
        .collect()
}

/// The lines that came in on `transcript`, else the catalogue's.
pub(crate) fn the_lines(
    ctx: &StepCtx<'_>,
    inputs: &Inputs,
) -> Result<(Vec<Said>, Option<String>), StepError> {
    match inputs.get("transcript").filter(|v| v.is_object()) {
        Some(t) => Ok((
            lines_of(t),
            t.get("language").and_then(Value::as_str).map(String::from),
        )),
        None => lines_kept(ctx),
    }
}

pub(crate) fn transcript_in() -> Port {
    Port::new("transcript", PortType::Transcript)
        .optional()
        .doc("the lines (none: the recording's own transcript, with your corrections)")
}

// ------------------------------------------------------------------------------------------------ subtitle text

/// A subtitle: when it shows and what it says (a line, or the words and their translation).
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub t0: f64,
    pub t1: f64,
    pub text: String,
}

/// Text in pieces of at most `max` characters, cut between words (a word longer than that, and text written
/// without spaces, is cut where it must be).
pub fn pieces(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    let len = |s: &str| s.chars().count();
    for word in text.split_whitespace() {
        let chars: Vec<char> = word.chars().collect();
        for (i, part) in chars.chunks(max).enumerate() {
            let part: String = part.iter().collect();
            let space = usize::from(i == 0 && !now.is_empty());
            if !now.is_empty() && len(&now) + space + len(&part) > max {
                out.push(std::mem::take(&mut now));
            } else if space == 1 {
                now.push(' ');
            }
            now.push_str(&part);
        }
    }
    if !now.is_empty() {
        out.push(now);
    }
    out
}

/// Which words subtitles show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    Said,
    Translation,
    Both,
}

/// The transcript as subtitles people can read in time: long lines cut into pieces of at most `max` characters, each
/// shown for its share of the line; the speaker's name first when asked, and only when it changes.
pub fn cues_of(lines: &[Said], words: Words, names: bool, max: usize) -> Vec<Cue> {
    let mut out = Vec::new();
    let mut last_who = "";
    for l in lines {
        let shown = match words {
            Words::Translation if !l.translation.is_empty() => &l.translation,
            _ => &l.text,
        };
        if shown.is_empty() {
            continue;
        }
        let mut first = String::new();
        if names && !l.who.is_empty() && l.who != last_who {
            first = format!("{}: ", l.who);
            last_who = &l.who;
        }
        let parts = pieces(&format!("{first}{shown}"), max);
        let under = if words == Words::Both && l.translation != l.text {
            // as many pieces as the words have, so both change together
            let want = l.translation.chars().count().div_ceil(parts.len().max(1));
            let mut p = pieces(&l.translation, want.max(12) + 8);
            while p.len() > parts.len() && p.len() > 1 {
                let tail = p.pop().unwrap_or_default();
                if let Some(e) = p.last_mut() {
                    e.push(' ');
                    e.push_str(&tail);
                }
            }
            p
        } else {
            Vec::new()
        };
        let total: usize = parts.iter().map(|p| p.chars().count()).sum();
        let span = (l.t1 - l.t0).max(0.5);
        let mut t = l.t0;
        for (i, p) in parts.iter().enumerate() {
            let share = p.chars().count() as f64 / total.max(1) as f64 * span;
            let mut text = p.clone();
            if let Some(u) = under.get(i) {
                text.push('\n');
                text.push_str(u);
            }
            out.push(Cue {
                t0: t,
                t1: t + share,
                text,
            });
            t += share;
        }
    }
    // a line starting before the one before it ends takes the screen from it
    for i in 1..out.len() {
        if out[i].t0 < out[i - 1].t1 && out[i].t0 > out[i - 1].t0 {
            out[i - 1].t1 = out[i].t0;
        }
    }
    out
}

fn stamp(t: f64, point: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}{point}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Subtitles as an `.srt` file.
pub fn srt(cues: &[Cue]) -> String {
    let mut o = String::new();
    for (i, c) in cues.iter().enumerate() {
        o.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            stamp(c.t0, ','),
            stamp(c.t1, ','),
            c.text
        ));
    }
    o
}

/// How subtitles drawn into the picture look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The letters' height as a share of the picture's.
    pub size: f64,
    pub top: bool,
    /// A dark box behind the words (else a dark edge around the letters).
    pub boxed: bool,
}

/// Subtitles as an ASS script for a picture of `w` by `h`: sized to the picture, wrapped inside its edges.
pub fn ass(cues: &[Cue], look: Look, w: u32, h: u32) -> String {
    let (w, h) = (w.max(2), h.max(2));
    // a tall phone video is read at the size of its width
    let size = (f64::from(h.min(w * 9 / 10)) * look.size).max(8.0).round();
    let edge = (size / if look.boxed { 5.0 } else { 14.0 }).max(1.0);
    let margin = (f64::from(h) * 0.045).round();
    let side = (f64::from(w) * 0.06).round();
    let mut o = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, \
         Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, \
         MarginL, MarginR, MarginV, Encoding\n\
         Style: Said,Arial,{size},&H00FFFFFF,&H00FFFFFF,{back},&H64000000,0,0,0,0,100,100,0,0,{border},{edge:.1},0,\
         {align},{side},{side},{margin},-1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        back = if look.boxed {
            "&H50000000"
        } else {
            "&H10000000"
        },
        border = if look.boxed { 3 } else { 1 },
        align = if look.top { 8 } else { 2 },
    );
    let at = |t: f64| {
        let cs = (t.max(0.0) * 100.0).round() as u64;
        format!(
            "{}:{:02}:{:02}.{:02}",
            cs / 360_000,
            cs / 6000 % 60,
            cs / 100 % 60,
            cs % 100
        )
    };
    for c in cues {
        // braces and backslashes are ASS's own marks: nothing said can turn into one
        let said = c
            .text
            .replace('\\', "/")
            .replace('{', "(")
            .replace('}', ")")
            .replace('\r', "")
            .replace('\n', "\\N");
        o.push_str(&format!(
            "Dialogue: 0,{},{},Said,,0,0,0,,{said}\n",
            at(c.t0),
            at(c.t1)
        ));
    }
    o
}

/// Lines from an `.srt` or `.vtt` file: its numbers, headers, notes and styling left out.
pub fn read_subtitles(body: &str) -> Vec<Cue> {
    fn secs(s: &str) -> Option<f64> {
        let s = s.trim().replace(',', ".");
        let mut t = 0.0;
        for p in s.split(':') {
            let v: f64 = p.parse().ok()?;
            if !(0.0..1e6).contains(&v) {
                return None;
            }
            t = t * 60.0 + v;
        }
        Some(t)
    }
    let plain = |l: &str| {
        let mut o = String::new();
        let mut tag = false;
        for c in l.chars() {
            match c {
                '<' | '{' => tag = true,
                '>' | '}' if tag => tag = false,
                c if !tag => o.push(c),
                _ => {}
            }
        }
        o.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&nbsp;", " ")
            .trim()
            .to_string()
    };
    let mut out: Vec<Cue> = Vec::new();
    let body = body.trim_start_matches('\u{feff}').replace('\r', "");
    for block in body.split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some(when) = lines.next() else { continue };
        let mut ends = when.split("-->");
        let (Some(a), Some(b)) = (
            ends.next().and_then(secs),
            ends.next()
                .and_then(|e| secs(e.split_whitespace().next().unwrap_or(""))),
        ) else {
            continue;
        };
        let said: Vec<String> = lines.map(plain).filter(|l| !l.is_empty()).collect();
        if b >= a && !said.is_empty() {
            out.push(Cue {
                t0: a,
                t1: b,
                text: said.join("\n"),
            });
        }
    }
    out
}

/// The three-letter code an MP4 names a language by, for the languages Fusion hears most (`und`: any other).
fn three_letters(tag: &str) -> &'static str {
    match tag.split(['-', '_']).next().unwrap_or("") {
        "en" => "eng",
        "ur" => "urd",
        "pa" => "pan",
        "hi" => "hin",
        "ar" => "ara",
        "fa" => "fas",
        "fr" => "fra",
        "de" => "deu",
        "es" => "spa",
        "it" => "ita",
        "pt" => "por",
        "zh" => "zho",
        "ja" => "jpn",
        "ko" => "kor",
        "ru" => "rus",
        "tr" => "tur",
        "id" => "ind",
        _ => "und",
    }
}

// ------------------------------------------------------------------------------------------------ looking at a file

/// What a pass over the file's first picture said of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// As it is shown (turned the right way up).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: Option<f64>,
    pub sound: bool,
    /// What its colours mean: matrix, primaries, curve.
    pub colours: [&'static str; 3],
}

impl Shape {
    /// An ffmpeg filter that says what the picture's colours mean. A file that doesn't say is guessed by players from
    /// its size, so a copy of another size would have its colours shift.
    pub(crate) fn say_colours(&self) -> String {
        let [m, p, c] = self.colours;
        format!("setparams=colorspace={m}:color_primaries={p}:color_trc={c}")
    }
}

/// The names ffmpeg has for what colours mean, as far as videos use them.
const COLOURS: [&str; 12] = [
    "bt709",
    "smpte170m",
    "bt470bg",
    "bt470m",
    "smpte240m",
    "bt2020nc",
    "bt2020",
    "bt2020-10",
    "bt2020-12",
    "smpte2084",
    "arib-std-b67",
    "iec61966-2-1",
];

/// What the input's `Video:` line says of its colours (`bt709`, or `bt2020nc/bt2020/smpte2084`); what it doesn't say
/// is what players take for its size.
fn colours_said(input: &str, short_side: u32) -> [&'static str; 3] {
    let guess = if short_side >= 720 {
        "bt709"
    } else {
        "smpte170m"
    };
    let mut out = [guess; 3];
    let line = input.lines().find(|l| l.contains("Video: ")).unwrap_or("");
    for token in line.split([',', '(', ')']).map(str::trim) {
        let found: Vec<Option<&'static str>> = token
            .split('/')
            .map(|t| COLOURS.iter().copied().find(|c| *c == t))
            .collect();
        match found.as_slice() {
            [Some(one)] => return [one; 3],
            [m, p, c] if found.iter().any(Option::is_some) => {
                out = [m.unwrap_or(guess), p.unwrap_or(guess), c.unwrap_or(guess)];
                return out;
            }
            _ => {}
        }
    }
    out
}

/// The shape from ffmpeg's own words: the output's raw picture gives the size as shown and the rate.
pub fn shape_said(said: &str) -> Option<Shape> {
    let (input, output) = said.split_once("Output #0")?;
    let line = output
        .lines()
        .find(|l| l.contains("Video: rawvideo") || l.contains("Video: wrapped_avframe"))?;
    let (mut size, mut fps) = (None, None);
    for part in line.split(',').map(str::trim) {
        let first = part.split_whitespace().next().unwrap_or("");
        if size.is_none()
            && let Some((w, h)) = first.split_once('x')
            && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
        {
            size = Some((w, h));
        }
        if let Some(r) = part.strip_suffix(" fps") {
            fps = r.trim().parse::<f64>().ok();
        }
    }
    let (width, height) = size?;
    Some(Shape {
        width,
        height,
        fps: fps
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(25.0)
            .clamp(1.0, 60.0),
        duration: duration_said(input),
        sound: input.lines().any(|l| l.contains("Audio: ")),
        colours: colours_said(input, width.min(height)),
    })
}

/// Square pixels and even sides, which H.264 needs.
pub(crate) const EVEN: &str = "scale=trunc(iw*sar/2)*2:trunc(ih/2)*2,setsar=1";

/// The video's shape (its first picture decoded).
pub(crate) fn shape_of(
    exe: &str,
    path: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Shape, StepError> {
    let mut args = base_args();
    args.extend(["-i".into(), path_arg(path)]);
    args.extend(
        [
            "-map",
            "0:v:0",
            "-vf",
            EVEN,
            "-frames:v",
            "1",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "pipe:1",
        ]
        .map(String::from),
    );
    let (_, said) = run_ffmpeg(exe, &args, cancel)?;
    shape_said(&said).ok_or_else(|| {
        StepError::permanent("the video's size couldn't be read").with_kind("unreadable")
    })
}

/// An ffmpeg that can draw subtitles: the one in use if it was built with libass, else the one Fusion fetches
/// (Homebrew's, for one, comes without).
fn ffmpeg_that_draws(setting: &str) -> Result<String, StepError> {
    let draws = |exe: &str| {
        std::process::Command::new(exe)
            .args(["-hide_banner", "-filters"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.split_whitespace().nth(1) == Some("ass"))
            })
    };
    let exe = ffmpeg_exe(setting)?;
    if draws(&exe) {
        return Ok(exe);
    }
    if let Some(f) = fusion_reads::fetch_ffmpeg::fetched().filter(|f| draws(f)) {
        return Ok(f);
    }
    if fusion_reads::fetch_ffmpeg::allowed(&fusion_config::Env::process())
        && let Ok(f) = fusion_reads::fetch_ffmpeg::fetch()
        && draws(&f)
    {
        return Ok(f);
    }
    Err(StepError::blocked(
        "ffmpeg",
        "this ffmpeg can't draw subtitles into the picture (it was built without libass). Pick the track instead, or \
         let Fusion fetch its own ffmpeg",
    ))
}

/// Why the memo isn't used: the transcript is read from the catalogue, and it changes as it is corrected.
const READS_TRANSCRIPT: bool = false;

fn fact(out: &mut StepOutputs, v: &Value) {
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: v.clone(),
        confidence: None,
    });
}

// ------------------------------------------------------------------------------------------------ video.subtitles

/// `video.subtitles`: the subtitles that come with a video.
pub struct Subtitles {
    spec: StepSpec,
}

impl Subtitles {
    pub fn new() -> Subtitles {
        Subtitles {
            spec: StepSpec::new("video.subtitles", 1, Class::Cpu)
                .title("Subtitles it came with")
                .doc(
                    "Reads the subtitles a video came with: the tracks inside the file, and .srt or .vtt files \
                     beside it with the same name that somebody else wrote (never the ones Fusion writes). Their \
                     words can then be searched, and Subtitles on the video can put them back on. Picture subtitles \
                     (from a DVD or Blu-ray) aren't read.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .memo(false)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("transcript", PortType::Transcript).doc("the first one's lines"))
                .output(Port::new("facts", PortType::Facts).doc("subtitles: [{from, language, lines}]"))
                .accepts(videos()),
        }
    }
}

impl Default for Subtitles {
    fn default() -> Subtitles {
        Subtitles::new()
    }
}

/// The subtitle tracks inside a file, from what ffmpeg says of it: `(its place among the subtitle tracks, language,
/// whether they are words)`.
pub fn tracks_said(said: &str) -> Vec<(usize, String, bool)> {
    let input = said.split("Output #0").next().unwrap_or(said);
    input
        .lines()
        .filter(|l| l.contains("Stream #0:") && l.contains("Subtitle: "))
        .enumerate()
        .map(|(i, l)| {
            let language = l
                .split_once('(')
                .filter(|(before, _)| !before.contains("Subtitle"))
                .and_then(|(_, a)| a.split_once(')'))
                .map(|(l, _)| l.to_string())
                .filter(|l| l.len() <= 3 && l != "und")
                .unwrap_or_default();
            let words = !["pgs", "dvd_sub", "dvb_sub", "xsub"]
                .iter()
                .any(|p| l.contains(p));
            (i, language, words)
        })
        .collect()
}

/// The subtitle files beside a video that Fusion didn't write: `film.srt`, `film.en.vtt`.
pub fn beside(video: &Path) -> Vec<(PathBuf, String)> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().and_then(|s| s.to_str()))
    else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let rest = name.strip_prefix(stem)?;
            let lower = rest.to_ascii_lowercase();
            let mid = lower
                .strip_suffix(".srt")
                .or_else(|| lower.strip_suffix(".vtt"))?;
            // a link could point anywhere: only real files are read
            let real = e.file_type().is_ok_and(|t| t.is_file())
                && e.metadata().is_ok_and(|m| m.len() < 20_000_000);
            if !real || mid.contains("transcription") || !(mid.is_empty() || mid.starts_with('.')) {
                return None;
            }
            Some((e.path(), mid.trim_start_matches('.').to_string()))
        })
        .collect();
    out.sort();
    out
}

#[async_trait::async_trait]
impl Step for Subtitles {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let found = blocking(&ctx, move || {
            let exe = ffmpeg_exe(&setting)?;
            let mut found: Vec<(String, String, Vec<Cue>)> = Vec::new();
            for (file, language) in beside(&path) {
                let bytes = std::fs::read(&file).map_err(|e| io("the subtitle file", &e))?;
                let cues = read_subtitles(&String::from_utf8_lossy(&bytes));
                let name = file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                found.push((name, language, cues));
            }
            // -t 0: the streams are named without reading the film
            let mut args = base_args();
            args.extend(["-i".into(), path_arg(&path)]);
            args.extend(["-t", "0", "-map", "0:v:0", "-f", "null", "-"].map(String::from));
            let (_, said) = run_ffmpeg(&exe, &args, &cancel)?;
            for (n, language, words) in tracks_said(&said) {
                if !words {
                    continue;
                }
                let mut args = base_args();
                args.extend(["-i".into(), path_arg(&path), "-map".into()]);
                args.push(format!("0:s:{n}"));
                args.extend(["-f", "srt", "pipe:1"].map(String::from));
                let (body, _) = run_ffmpeg(&exe, &args, &cancel)?;
                found.push((
                    format!("track {}", n + 1),
                    language,
                    read_subtitles(&String::from_utf8_lossy(&body)),
                ));
            }
            found.retain(|f| !f.2.is_empty());
            Ok(found)
        })
        .await?;
        (ctx.progress)(1.0);
        let mut out = StepOutputs::default();
        let mut listed = Vec::new();
        for (from, language, cues) in &found {
            listed.push(json!({"from": from, "language": language, "lines": cues.len()}));
            out.derivatives.push(NewDerivative {
                kind: "subtitles-found".into(),
                key: from.clone(),
                data: Some(json!({"language": language, "items": cues.iter()
                    .map(|c| json!({"t0": c.t0, "t1": c.t1, "text": c.text})).collect::<Vec<_>>()})),
                ..NewDerivative::default()
            });
            out.texts.push(NewText {
                kind: "subtitles".into(),
                text: cues
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                derivative: Some(format!("subtitles-found:{from}")),
                ..NewText::default()
            });
        }
        let facts = json!({"subtitles": listed});
        fact(&mut out, &facts);
        let first = found.first();
        Ok(out
            .value(
                "transcript",
                json!({"language": first.map(|f| f.1.clone()).filter(|l| !l.is_empty()),
                    "lines": first.map(|f| f.2.iter()
                        .map(|c| json!({"t0": c.t0, "t1": c.t1, "text": c.text})).collect::<Vec<_>>())
                        .unwrap_or_default()}),
            )
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ video.add_subtitles

/// `video.add_subtitles`: the transcript on the video.
pub struct AddSubtitles {
    spec: StepSpec,
}

impl AddSubtitles {
    pub fn new() -> AddSubtitles {
        AddSubtitles {
            spec: StepSpec::new("video.add_subtitles", 1, Class::Cpu)
                .title("Subtitles on the video")
                .doc(
                    "Puts the transcript on a copy of the video as subtitles: drawn into the picture, so they show \
                     in every player and on every phone, or as a track the viewer switches on (quick, and the \
                     picture stays as it is). In the words said, their translation, or both; long lines are cut into \
                     pieces that can be read in time. The subtitle file (.srt) is kept too. Your original isn't \
                     changed.",
                )
                .group("make/video")
                .role(Role::Make)
                .memo(READS_TRANSCRIPT)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .input(transcript_in())
                .output(Port::new("video", PortType::Video).doc("the copy with subtitles"))
                .output(Port::new("facts", PortType::Facts).doc("subtitled: {how, words, lines}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "how": {"type": "string", "enum": ["picture", "track"], "default": "picture", "title": "Put them",
                                "description": "picture: drawn in, always seen. track: switched on by the viewer."},
                        "words": {"type": "string", "enum": ["said", "translation", "both"], "default": "said",
                                  "title": "Words", "description": "translation: lines without one show the words said."},
                        "names": {"type": "boolean", "default": false, "title": "Say who speaks"},
                        "size": {"type": "string", "enum": ["small", "medium", "large"], "default": "medium", "title": "Letters"},
                        "place": {"type": "string", "enum": ["bottom", "top"], "default": "bottom", "title": "Where"},
                        "boxed": {"type": "boolean", "default": true, "title": "Dark box behind the words"}
                    }
                })),
        }
    }
}

impl Default for AddSubtitles {
    fn default() -> AddSubtitles {
        AddSubtitles::new()
    }
}

/// The most letters a subtitle shows at once (two lines a viewer reads in time).
const CUE_CHARS: usize = 84;

#[async_trait::async_trait]
impl Step for AddSubtitles {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let (lines, language) = the_lines(&ctx, &inputs)?;
        let words = match text(p, "words", "said") {
            "translation" => Words::Translation,
            "both" => Words::Both,
            _ => Words::Said,
        };
        if words != Words::Said && !lines.iter().any(|l| !l.translation.is_empty()) {
            return Err(StepError::permanent(
                "this recording has no translation yet: translate it first, or show the words said",
            )
            .with_kind("no translation"));
        }
        let names = p.get("names").and_then(Value::as_bool).unwrap_or(false);
        let cues = cues_of(&lines, words, names, CUE_CHARS);
        if cues.is_empty() {
            return Err(StepError::permanent(
                "there are no words to show: transcribe the video first",
            )
            .with_kind("no transcript"));
        }
        let track = text(p, "how", "picture") == "track";
        let look = Look {
            size: match text(p, "size", "medium") {
                "small" => 0.038,
                "large" => 0.068,
                _ => 0.05,
            },
            top: text(p, "place", "bottom") == "top",
            boxed: p.get("boxed").and_then(Value::as_bool).unwrap_or(true),
        };
        let language = match words {
            Words::Translation => "eng",
            _ => language.as_deref().map_or("und", three_letters),
        };
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let n = cues.len();
        let (file, sub) = blocking(&ctx, move || {
            work_dir(&dir)?;
            let path = std::path::absolute(&path).map_err(|e| io("the video's path", &e))?;
            let dir = std::path::absolute(&dir).map_err(|e| io("the work folder", &e))?;
            let sub = dir.join("subtitles.srt");
            std::fs::write(&sub, srt(&cues)).map_err(|e| io("the subtitle file", &e))?;
            let out = dir.join("subtitled.mp4");
            if track {
                let exe = ffmpeg_exe(&setting)?;
                let args = |copy: bool| {
                    let mut a = base_args();
                    a.extend(["-i".into(), path_arg(&path), "-i".into(), path_arg(&sub)]);
                    a.extend(["-map", "0:v:0", "-map", "0:a:0?", "-map", "1:0"].map(String::from));
                    if copy {
                        a.extend(["-c", "copy"].map(String::from));
                    } else {
                        a.extend(["-vf".into(), EVEN.into()]);
                        a.extend(codec_args(video_codec(&exe)));
                        a.extend(["-pix_fmt", "yuv420p", "-c:a", "aac"].map(String::from));
                    }
                    a.extend(["-c:s".into(), "mov_text".into()]);
                    a.extend(["-metadata:s:s:0".into(), format!("language={language}")]);
                    a.extend(
                        ["-disposition:s:0", "default", "-movflags", "+faststart"]
                            .map(String::from),
                    );
                    a.push(path_arg(&out));
                    a
                };
                // a codec an MP4 can't hold is made again
                match run_ffmpeg(&exe, &args(true), &cancel) {
                    Err(e) if e.kind == "unreadable" => {
                        run_ffmpeg(&exe, &args(false), &cancel)?;
                    }
                    other => {
                        other?;
                    }
                }
            } else {
                let exe = ffmpeg_that_draws(&setting)?;
                let shape = shape_of(&exe, &path, &cancel)?;
                std::fs::write(
                    dir.join("subtitles.ass"),
                    ass(&cues, look, shape.width, shape.height),
                )
                .map_err(|e| io("the subtitle file", &e))?;
                let mut a = base_args();
                a.extend(["-i".into(), path_arg(&path)]);
                a.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from));
                a.extend(["-vf".into(), format!("{EVEN},ass=subtitles.ass")]);
                a.extend(codec_args(video_codec(&exe)));
                a.extend(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"].map(String::from));
                a.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
                run_ffmpeg_in(&exe, &a, Some(&dir), &cancel)?;
            }
            Ok((out, sub))
        })
        .await?;
        (ctx.progress)(1.0);
        let how = if track { "track" } else { "picture" };
        let facts =
            json!({"subtitled": {"how": how, "words": text(p, "words", "said"), "lines": n}});
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: "subtitled".into(),
            mime: Some("video/mp4".into()),
            file: Some(file),
            data: Some(facts["subtitled"].clone()),
            ..NewDerivative::default()
        });
        out.derivatives.push(NewDerivative {
            kind: "subtitles".into(),
            mime: Some("application/x-subrip".into()),
            file: Some(sub),
            data: Some(facts["subtitled"].clone()),
            ..NewDerivative::default()
        });
        fact(&mut out, &facts);
        Ok(out
            .value("video", video_ref("subtitled", ""))
            .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ media.parts

/// A part of a long recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// Where to split a recording: first at every break in the talk of `break_s` or longer (0: none; the break itself
/// belongs to no part), then each stretch near even times of about `every_s`, at the longest pause. With no lines,
/// even times.
pub fn parts_of(lines: &[Said], duration: Option<f64>, every_s: f64, break_s: f64) -> Vec<Part> {
    let mut lines: Vec<&Said> = lines.iter().filter(|l| !l.text.is_empty()).collect();
    lines.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    let Some(last) = lines.iter().map(|l| l.t1).reduce(f64::max) else {
        let Some(d) = duration.filter(|d| *d > 0.0) else {
            return Vec::new();
        };
        let n = (d / every_s).round().clamp(1.0, 200.0);
        return (0..n as usize)
            .map(|i| Part {
                start: i as f64 * d / n,
                end: (i + 1) as f64 * d / n,
                title: format!("Part {}", i + 1),
            })
            .collect();
    };
    let whole = duration.unwrap_or(last).max(last);
    let mut stretches: Vec<Vec<&Said>> = Vec::new();
    let mut heard_to = f64::MIN;
    for l in lines {
        match stretches.last_mut() {
            Some(s) if break_s <= 0.0 || l.t0 - heard_to < break_s => s.push(l),
            _ => stretches.push(vec![l]),
        }
        heard_to = heard_to.max(l.t1);
    }
    let many = stretches.len();
    let mut out: Vec<Part> = Vec::new();
    for (si, s) in stretches.iter().enumerate() {
        // a recording with no long break keeps its first and last seconds
        let from = if si == 0 && s[0].t0 < break_s.max(30.0) {
            0.0
        } else {
            (s[0].t0 - 1.0).max(0.0)
        };
        let said_to = s.iter().map(|l| l.t1).fold(from, f64::max);
        let to = if si + 1 == many && whole - said_to < break_s.max(30.0) {
            whole
        } else {
            (said_to + 1.0).min(whole)
        };
        let rows: Vec<Dict> = s
            .iter()
            .map(|l| {
                let mut d = Dict::new();
                db::set(&mut d, "t0", Py::Float(l.t0 - from));
                db::set(&mut d, "t1", Py::Float(l.t1 - from));
                db::set(&mut d, "speaker", Py::Str(l.who.clone()));
                db::set(&mut d, "text", Py::Str(l.text.clone()));
                d
            })
            .collect();
        let cuts: Vec<(f64, String)> =
            fusion_reads::detail::chapters_every(&rows, Some(to - from), Some(every_s))
                .iter()
                .filter_map(|c| match c {
                    Py::Dict(d) => Some((
                        fusion_reads::py::number(db::at(d, "t"))? + from,
                        db::at(d, "title").to_str(),
                    )),
                    _ => None,
                })
                .collect();
        for (i, (t, title)) in cuts.iter().enumerate() {
            out.push(Part {
                start: if i == 0 { from } else { (t - 0.2).max(from) },
                end: cuts.get(i + 1).map_or(to, |n| n.0 - 0.2),
                title: title.clone(),
            });
        }
    }
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    for p in &mut out {
        (p.start, p.end) = (r(p.start), r(p.end));
    }
    out.retain(|p| p.end - p.start > 0.5);
    out
}

/// `media.parts`: where to split a long recording.
pub struct Parts {
    spec: StepSpec,
}

impl Parts {
    pub fn new() -> Parts {
        Parts {
            spec: StepSpec::new("media.parts", 1, Class::Cpu)
                .title("Where to split")
                .doc(
                    "Finds where to split a long meeting or recording, from its transcript: at every long break in \
                     the talk (two meetings in one recording), then into parts of about the length you ask, cut at \
                     the longest pause near each even time so nobody is cut off. Each part is named by the words \
                     that set it apart. Nothing is cut yet: Split into files does that.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .memo(READS_TRANSCRIPT)
                .input(Port::new("resource", PortType::Resource).doc("the recording"))
                .input(transcript_in())
                .output(Port::new("scenes", PortType::Scenes).doc("[{start, end, title}]"))
                .output(Port::new("facts", PortType::Facts).doc("parts: how many"))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "minutes": {"type": "number", "minimum": 1, "maximum": 600, "default": 20, "title": "Parts of about (minutes)"},
                        "break_minutes": {"type": "number", "minimum": 0, "maximum": 600, "default": 3,
                                          "title": "Always split at a break of (minutes)",
                                          "description": "Nobody speaking for this long starts a new part, and the break is left out. 0: never."}
                    }
                })),
        }
    }
}

impl Default for Parts {
    fn default() -> Parts {
        Parts::new()
    }
}

#[async_trait::async_trait]
impl Step for Parts {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let every_s = num(ctx.params, "minutes", 20.0) * 60.0;
        let break_s = num(ctx.params, "break_minutes", 3.0).max(0.0) * 60.0;
        if every_s < 1.0 {
            return Err(bad_param("minutes: at least 1"));
        }
        let (lines, _) = the_lines(&ctx, &inputs)?;
        let found = parts_of(&lines, duration_kept(&ctx)?, every_s, break_s);
        if found.is_empty() {
            return Err(StepError::permanent(
                "there is nothing to split yet: transcribe the recording first",
            )
            .with_kind("no transcript"));
        }
        let listed: Vec<Value> = found
            .iter()
            .map(|p| json!({"start": p.start, "end": p.end, "title": p.title}))
            .collect();
        let facts = json!({"parts": found.len()});
        let mut out = StepOutputs::default();
        fact(&mut out, &facts);
        Ok(out
            .value("scenes", Value::Array(listed))
            .value("facts", facts))
    }
}

/// The recording's length as the catalogue has it.
pub(crate) fn duration_kept(ctx: &StepCtx<'_>) -> Result<Option<f64>, StepError> {
    let (Some(app), Some(media)) = (app_of(ctx.env), ctx.resource.media_id) else {
        return Ok(None);
    };
    let failed = |e: fusion_config::PyError| StepError::transient(e.message);
    let st = app.api.store().map_err(failed)?;
    let row = db::one(
        &st,
        "SELECT duration FROM media WHERE id = ?",
        &[Py::Int(media.into())],
    )
    .map_err(failed)?;
    Ok(row.and_then(|r| fusion_reads::py::number(db::at(&r, "duration"))))
}

// ------------------------------------------------------------------------------------------------ media.split

/// `media.split`: a recording cut into files.
pub struct Split {
    spec: StepSpec,
}

impl Split {
    pub fn new() -> Split {
        Split {
            spec: StepSpec::new("media.split", 1, Class::Cpu)
                .title("Split into files")
                .doc(
                    "Cuts a recording into a file for each part that comes in (from Where to split, Scenes or Shot \
                     cuts). Copying takes seconds and loses nothing, and a video's part may start a moment early; \
                     exact makes each part again. Your original isn't changed.",
                )
                .group("take-in/audio")
                .role(Role::Derive)
                .input(Port::new("resource", PortType::Resource).doc("the recording"))
                .input(Port::new("scenes", PortType::Scenes).doc("[{start, end, title?}]"))
                .output(Port::new("parts", PortType::Json).doc("[{start, end, title, key}]"))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "exact": {"type": "boolean", "default": false, "title": "Exact (slower)"},
                        "max_parts": {"type": "integer", "minimum": 1, "maximum": 500, "default": 200, "title": "At most"}
                    }
                })),
        }
    }
}

impl Default for Split {
    fn default() -> Split {
        Split::new()
    }
}

/// The file a part is copied into: the recording's own kind of file when it can be cut without being made again.
fn part_ext(path: &Path, video: bool) -> (&'static str, &'static str) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match (ext.as_str(), video) {
        ("webm", true) => ("webm", "video/webm"),
        ("mkv", true) => ("mkv", "video/x-matroska"),
        ("mov", true) => ("mov", "video/quicktime"),
        (_, true) => ("mp4", "video/mp4"),
        ("mp3", _) => ("mp3", "audio/mpeg"),
        ("wav", _) => ("wav", "audio/wav"),
        ("flac", _) => ("flac", "audio/flac"),
        ("ogg" | "opus" | "oga", _) => ("ogg", "audio/ogg"),
        _ => ("m4a", "audio/mp4"),
    }
}

#[async_trait::async_trait]
impl Step for Split {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let most = usize::try_from(
            ctx.params
                .get("max_parts")
                .and_then(Value::as_u64)
                .unwrap_or(200),
        )
        .unwrap_or(200);
        let titles: Vec<String> = inputs
            .get("scenes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|s| s.get("start").and_then(Value::as_f64).is_some())
            .map(|s| text(s, "title", "").to_string())
            .collect();
        let parts: Vec<(f64, Option<f64>)> = scenes_of(inputs.get("scenes"));
        if parts.is_empty() {
            return Err(
                StepError::permanent("no parts came in (connect Where to split)")
                    .with_kind("no input"),
            );
        }
        if parts.len() > most {
            return Err(bad_param(&format!(
                "{} parts are more than the {most} allowed: ask for longer parts",
                parts.len()
            )));
        }
        let exact = ctx
            .params
            .get("exact")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let video = ctx.resource.kind == "video";
        let path = the_video(&ctx)?;
        let (ext, mime) = part_ext(&path, video);
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let todo = parts.clone();
        let made = blocking(&ctx, move || {
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let mut made = Vec::new();
            for (i, (a, b)) in todo.iter().enumerate() {
                let to = |ext: &str| dir.join(format!("part-{:03}.{ext}", i + 1));
                let args = |copy: bool, out: &Path| {
                    let mut args = base_args();
                    args.extend([
                        "-ss".into(),
                        format!("{a:.3}"),
                        "-i".into(),
                        path_arg(&path),
                    ]);
                    if let Some(b) = b {
                        args.extend(["-t".into(), format!("{:.3}", (b - a).max(0.1))]);
                    }
                    if video {
                        args.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from));
                    } else {
                        args.extend(["-map", "0:a:0"].map(String::from));
                    }
                    if copy {
                        args.extend(["-c", "copy"].map(String::from));
                    } else {
                        if video {
                            args.extend(["-vf".into(), EVEN.into()]);
                            args.extend(codec_args(video_codec(&exe)));
                            args.extend(["-pix_fmt", "yuv420p"].map(String::from));
                        }
                        args.extend(["-c:a", "aac", "-b:a", "192k"].map(String::from));
                    }
                    args.push(path_arg(out));
                    args
                };
                let mut done = None;
                if !exact {
                    let out = to(ext);
                    match run_ffmpeg(&exe, &args(true, &out), &cancel) {
                        Ok(_) => done = Some((out, mime)),
                        // (a kind of sound or picture that file can't hold: made again below)
                        Err(e) if e.kind == "unreadable" => {}
                        Err(e) => return Err(e),
                    }
                }
                made.push(match done {
                    Some(d) => d,
                    None => {
                        let (ext, mime) = if video {
                            ("mp4", "video/mp4")
                        } else {
                            ("m4a", "audio/mp4")
                        };
                        let out = to(ext);
                        run_ffmpeg(&exe, &args(false, &out), &cancel)?;
                        (out, mime)
                    }
                });
            }
            Ok(made)
        })
        .await?;
        (ctx.progress)(1.0);
        let n = made.len();
        let mut out = StepOutputs::default();
        let mut listed = Vec::new();
        for (i, ((file, mime), (a, b))) in made.into_iter().zip(&parts).enumerate() {
            let key = format!("part={:03}-of-{n:03}", i + 1);
            let title = titles
                .get(i)
                .filter(|t| !t.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("Part {}", i + 1));
            let v =
                json!({"start": a, "end": b, "title": title, "part": i + 1, "of": n, "key": key});
            out.derivatives.push(NewDerivative {
                kind: "part".into(),
                key,
                t0: Some(*a),
                t1: *b,
                mime: Some(mime.into()),
                file: Some(file),
                data: Some(v.clone()),
                ..NewDerivative::default()
            });
            listed.push(v);
        }
        Ok(out.value("parts", Value::Array(listed)))
    }
}

// ------------------------------------------------------------------------------------------------ video.transcode

/// `video.transcode`: a copy that plays everywhere.
pub struct Transcode {
    spec: StepSpec,
}

impl Transcode {
    pub fn new() -> Transcode {
        Transcode {
            spec: StepSpec::new("video.transcode", 1, Class::Cpu)
                .title("Convert")
                .doc(
                    "Makes a copy of the video that plays everywhere (H.264 and AAC in an MP4): at its own size or \
                     smaller, at the quality you pick, or made to fit under a size in megabytes (for an email). Or \
                     only its sound, as an M4A. Your original isn't changed.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("video", PortType::File).doc("the copy"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "keep": {"type": "string", "enum": ["video", "sound"], "default": "video", "title": "Keep"},
                        "size": {"type": "string", "enum": ["original", "1080", "720", "480"], "default": "original",
                                 "title": "Picture", "description": "Its shorter side, at most (never made larger)."},
                        "quality": {"type": "string", "enum": ["small", "good", "best"], "default": "good", "title": "Quality"},
                        "max_mb": {"type": "number", "minimum": 0, "default": 0, "title": "Fit under (MB)",
                                   "description": "0: no limit. Quality is then what fits."}
                    }
                })),
        }
    }
}

impl Default for Transcode {
    fn default() -> Transcode {
        Transcode::new()
    }
}

/// The picture's bits a second for a video of `seconds` to fit under `mb` megabytes beside 96 kbit/s of sound.
/// None: it can't, at any quality worth watching.
pub fn bits_to_fit(mb: f64, seconds: f64) -> Option<u32> {
    let bits = mb * 8_000_000.0 * 0.93 / seconds.max(0.1) - 96_000.0;
    (bits >= 60_000.0).then_some(bits.min(50_000_000.0) as u32)
}

/// The scale filter for a shorter side of at most `side` pixels (None: as it is), both sides even.
fn scale_to(side: Option<u32>) -> String {
    side.map_or_else(
        || EVEN.to_string(),
        |s| format!("{EVEN},scale='if(gt(iw,ih),-2,min({s},iw))':'if(gt(iw,ih),min({s},ih),-2)'"),
    )
}

#[async_trait::async_trait]
impl Step for Transcode {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let sound = text(p, "keep", "video") == "sound";
        let size = text(p, "size", "original").to_string();
        let quality = text(p, "quality", "good").to_string();
        let max_mb = num(p, "max_mb", 0.0).max(0.0);
        let mut side: Option<u32> = size.parse().ok();
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let dir = ctx.work_dir.clone();
        let cancel = ctx.cancel.clone();
        let q = quality.clone();
        let file = blocking(&ctx, move || {
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let mut args = base_args();
            args.extend(["-i".into(), path_arg(&path)]);
            if sound {
                let out = dir.join("sound.m4a");
                args.extend(["-map", "0:a:0", "-vn", "-c:a", "aac", "-b:a", "192k"].map(String::from));
                args.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
                return match run_ffmpeg(&exe, &args, &cancel) {
                    Err(e) if e.kind == "no video" => {
                        Err(StepError::permanent("this video has no sound").with_kind("no sound"))
                    }
                    other => other.map(|_| out),
                };
            }
            let out = dir.join("converted.mp4");
            let codec = video_codec(&exe);
            let mut rate: Vec<String> = Vec::new();
            let mut audio = "160k";
            let shape = shape_of(&exe, &path, &cancel)?;
            if max_mb > 0.0 {
                let seconds = shape.duration.ok_or_else(|| {
                    StepError::permanent("the video's length couldn't be read").with_kind("unreadable")
                })?;
                let bits = bits_to_fit(max_mb, seconds).ok_or_else(|| {
                    StepError::permanent(format!(
                        "{:.0} minutes of video can't fit under {max_mb} MB: allow more, or split it first",
                        (seconds / 60.0).ceil()
                    ))
                    .with_kind("too long")
                })?;
                // fewer bits, a smaller picture: soft beats blocky
                let fits = match bits {
                    0..250_000 => 360,
                    250_000..700_000 => 480,
                    700_000..2_000_000 => 720,
                    _ => 1080,
                };
                side = Some(side.map_or(fits, |s| s.min(fits)));
                audio = "96k";
                rate = vec![
                    "-c:v".into(),
                    codec.into(),
                    "-b:v".into(),
                    bits.to_string(),
                    "-maxrate".into(),
                    bits.to_string(),
                    "-bufsize".into(),
                    (bits.saturating_mul(2)).to_string(),
                ];
                if codec == "libx264" {
                    rate.extend(["-preset", "medium"].map(String::from));
                }
            }
            args.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from));
            args.extend([
                "-vf".into(),
                format!("{},{}", shape.say_colours(), scale_to(side)),
            ]);
            if rate.is_empty() {
                args.extend(codec_args(codec));
                // the last of a setting given twice counts
                match (codec, q.as_str()) {
                    ("libx264", "small") => args.extend(["-crf", "29"].map(String::from)),
                    ("libx264", "best") => args.extend(["-crf", "18"].map(String::from)),
                    (_, "small") => args.extend(["-q:v", "8"].map(String::from)),
                    (_, "best") => args.extend(["-q:v", "2"].map(String::from)),
                    _ => {}
                }
            } else {
                args.extend(rate);
            }
            args.extend(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", audio].map(String::from));
            args.extend(["-movflags".into(), "+faststart".into(), path_arg(&out)]);
            run_ffmpeg(&exe, &args, &cancel)?;
            Ok(out)
        })
        .await?;
        (ctx.progress)(1.0);
        let kind = if sound { "sound" } else { "converted" };
        let mut out = StepOutputs::default();
        out.derivatives.push(NewDerivative {
            kind: kind.into(),
            mime: Some(if sound { "audio/mp4" } else { "video/mp4" }.into()),
            file: Some(file),
            data: Some(json!({"size": size, "quality": quality, "max_mb": max_mb})),
            ..NewDerivative::default()
        });
        Ok(out.value("video", video_ref(kind, "")))
    }
}

// ------------------------------------------------------------------------------------------------ video.cues

/// `video.cues`: black, frozen and silent stretches.
pub struct Cues {
    spec: StepSpec,
}

impl Cues {
    pub fn new() -> Cues {
        Cues {
            spec: StepSpec::new("video.cues", 1, Class::Cpu)
                .title("Black, frozen and silent parts")
                .doc(
                    "Finds the stretches where nothing is there to see or hear: a black picture, a frozen picture \
                     (a stuck camera, a paused share) and silence, each with its times, on the video's timeline. No \
                     model.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(Port::new("video", PortType::Video).doc("the video"))
                .output(Port::new("black", PortType::Spans).doc("a black picture"))
                .output(Port::new("frozen", PortType::Spans).doc("a picture that doesn't move (black ones left out)"))
                .output(Port::new("silent", PortType::Spans).doc("no sound"))
                .output(Port::new("facts", PortType::Facts).doc("cues: {black_s, frozen_s, silent_s}"))
                .accepts(videos())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "black_s": {"type": "number", "minimum": 0.1, "default": 0.5, "title": "Black for (s)"},
                        "frozen_s": {"type": "number", "minimum": 0.5, "default": 5, "title": "Frozen for (s)"},
                        "silent_s": {"type": "number", "minimum": 0.1, "default": 3, "title": "Silent for (s)"},
                        "silent_db": {"type": "number", "minimum": -90, "maximum": 0, "default": -45, "title": "Silent under (dB)"}
                    }
                })),
        }
    }
}

impl Default for Cues {
    fn default() -> Cues {
        Cues::new()
    }
}

/// The number after `key` on a line.
fn after(line: &str, key: &str) -> Option<f64> {
    let rest = line[line.find(key)? + key.len()..].trim_start();
    rest.split(|c: char| c.is_whitespace() || c == '|')
        .next()?
        .parse()
        .ok()
}

/// Spans from what ffmpeg's detectors said: a start and an end on lines of their own (one still open at the end runs
/// to `end`).
pub fn spans_said(said: &str, start: &str, stop: &str, end: Option<f64>) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    for l in said.lines() {
        if let Some(a) = after(l, start) {
            open = Some(a.max(0.0));
        }
        if let Some(b) = after(l, stop)
            && let Some(a) = open.take()
        {
            out.push((a, b));
        }
    }
    if let (Some(a), Some(b)) = (open, end)
        && b > a
    {
        out.push((a, b));
    }
    out
}

#[async_trait::async_trait]
impl Step for Cues {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = ctx.params;
        let (black_s, frozen_s) = (num(p, "black_s", 0.5), num(p, "frozen_s", 5.0));
        let (silent_s, db) = (num(p, "silent_s", 3.0), num(p, "silent_db", -45.0));
        let path = the_video(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let (black, frozen, silent) = blocking(&ctx, move || {
            let exe = ffmpeg_exe(&setting)?;
            let sound = shape_of(&exe, &path, &cancel)?.sound;
            let mut args = base_args();
            args.extend(["-i".into(), path_arg(&path), "-map".into(), "0:v:0".into(), "-vf".into()]);
            args.push(format!(
                "scale=320:-2,blackdetect=d={black_s:.2}:pix_th=0.10,freezedetect=n=0.002:d={frozen_s:.2}"
            ));
            if sound {
                args.extend(["-map".into(), "0:a:0".into(), "-af".into()]);
                args.push(format!("silencedetect=noise={db:.1}dB:d={silent_s:.2}"));
            }
            args.extend(["-f".into(), "null".into(), "-".into()]);
            let (_, said) = run_ffmpeg(&exe, &args, &cancel)?;
            let end = duration_said(&said);
            let black = spans_said(&said, "black_start:", "black_end:", end);
            let frozen = spans_said(&said, "freeze_start:", "freeze_end:", end)
                .into_iter()
                .filter(|(a, b)| !black.iter().any(|(x, y)| *a >= x - 0.5 && *b <= y + 0.5))
                .collect::<Vec<_>>();
            let silent = spans_said(&said, "silence_start:", "silence_end:", end);
            Ok((black, frozen, silent))
        })
        .await?;
        (ctx.progress)(1.0);
        let r = |x: f64| (x * 100.0).round() / 100.0;
        // (an empty sum of f64 is -0.0)
        let total = |s: &[(f64, f64)]| r(s.iter().map(|(a, b)| b - a).sum::<f64>() + 0.0);
        let spans = |s: &[(f64, f64)]| json!({"spans": s.iter().map(|(a, b)| json!([r(*a), r(*b)])).collect::<Vec<_>>()});
        let mut items = Vec::new();
        for (label, s) in [("black", &black), ("frozen", &frozen), ("silent", &silent)] {
            for (a, b) in s {
                items.push(json!({"label": label, "t0": r(*a), "t1": r(*b)}));
            }
        }
        items.sort_by(|a, b| {
            let t = |v: &Value| v["t0"].as_f64().unwrap_or(0.0);
            t(a).total_cmp(&t(b))
        });
        let facts = json!({"cues": {"black_s": total(&black), "frozen_s": total(&frozen), "silent_s": total(&silent)}});
        let mut out = StepOutputs::default();
        if !items.is_empty() {
            out.derivatives.push(NewDerivative {
                kind: "cues".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        fact(&mut out, &facts);
        Ok(out
            .value("black", spans(&black))
            .value("frozen", spans(&frozen))
            .value("silent", spans(&silent))
            .value("facts", facts))
    }
}
