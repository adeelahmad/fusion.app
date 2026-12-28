//! Sound pieces for calls and scripts (ADR-166), with no model:
//!
//! - `audio.loudness` (extract): how loud it is as broadcasters measure it (EBU R 128: LUFS, range, true peak), and the
//!   stretches much louder than the rest. Loudness only: what anyone feels is never guessed from it.
//! - `audio.channels` (extract): a call recorded with each side on its own channel (or its own track): each side's
//!   sound by itself, when each side talks, and the recording's lines with their side.
//! - `audio.align` (extract): a text somebody has already (a script, a corrected transcript, lyrics) lined up with what
//!   is heard: when each of its lines is said.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::audio::{keep_pcm, key_for};
use crate::clips::{bad_param, base_args, ffmpeg_exe, ffmpeg_ready, num, path_arg, run_ffmpeg};
use crate::making::{Said, the_lines, work_dir};
use crate::meta::{blocking, file_of};
use crate::sound::{Turn, speaker_for};
use crate::video::ffmpeg_setting;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Loudness::new()),
        Arc::new(Channels::new()),
        Arc::new(Align::new()),
    ]
}

fn recordings() -> Predicate {
    Predicate::Kind {
        any: vec!["audio".into(), "video".into()],
    }
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn the_file(ctx: &StepCtx<'_>) -> Result<std::path::PathBuf, StepError> {
    file_of(ctx).ok_or_else(|| {
        StepError::permanent("this recording has no file to read").with_kind("no file")
    })
}

fn fact(out: &mut StepOutputs, facts: &Value) {
    out.facts.push(NewFacts {
        source: FactSource::Derived,
        data: facts.clone(),
        confidence: None,
    });
}

// ------------------------------------------------------------------------------------------------ audio.loudness

/// `audio.loudness`.
pub struct Loudness {
    spec: StepSpec,
}

impl Loudness {
    pub fn new() -> Loudness {
        Loudness {
            spec: StepSpec::new("audio.loudness", 1, Class::Cpu)
                .title("How loud it is")
                .doc(
                    "Measures loudness as broadcasters do (EBU R 128, in LUFS): the whole recording, how much it \
                     varies, its highest peak, and the stretches much louder than the rest, such as a cheer, a door \
                     slamming or people talking over each other. No model. It measures sound, never how anyone feels.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .output(Port::new("loud", PortType::Spans).doc("the stretches louder than the rest"))
                .output(Port::new("facts", PortType::Facts).doc(
                    "loudness: {lufs, range_lu, peak_db, loud_s}",
                ))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "over": {"type": "number", "minimum": 1, "maximum": 40, "default": 8, "title": "Louder by (LU)",
                                 "description": "How much louder than the recording usually is a stretch must be."},
                        "at_least_s": {"type": "number", "minimum": 0.1, "default": 0.5, "title": "For at least (s)"}
                    }
                })),
        }
    }
}

impl Default for Loudness {
    fn default() -> Loudness {
        Loudness::new()
    }
}

/// What ffmpeg's `ebur128` said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measured {
    /// The whole recording, LUFS.
    pub lufs: Option<f64>,
    pub range: Option<f64>,
    pub peak: Option<f64>,
    /// `(second, momentary LUFS)`, ten a second: the 0.4 s before that second.
    pub moments: Vec<(f64, f64)>,
}

/// The number after `key` in `l` (`-inf` and `nan` are none).
fn after(l: &str, key: &str) -> Option<f64> {
    let rest = l[l.find(key)? + key.len()..].trim_start();
    rest.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
}

/// `ebur128`'s lines read: one ten times a second, then its summary.
pub fn measured(said: &str) -> Measured {
    let mut m = Measured::default();
    let (lines, summary) = said.rsplit_once("Summary:").unwrap_or((said, ""));
    for l in lines.lines().filter(|l| l.contains("Parsed_ebur128")) {
        if let (Some(t), Some(x)) = (after(l, " t:"), after(l, " M:")) {
            m.moments.push((t, x));
        }
    }
    for l in summary.lines().map(str::trim) {
        if l.starts_with("I:") {
            m.lufs = after(l, "I:").filter(|x| *x > -70.0);
        } else if l.starts_with("LRA:") {
            m.range = after(l, "LRA:");
        } else if l.starts_with("Peak:") {
            m.peak = after(l, "Peak:");
        }
    }
    m
}

/// How loud a recording usually is: the middle one of its moments, the quiet ones (20 LU under the whole, as for
/// EBU's range) left out. The whole's own loudness won't do: it's an average of power, so one shout moves it.
fn usual(m: &Measured) -> Option<f64> {
    let floor = m.lufs? - 20.0;
    let mut heard: Vec<f64> = m
        .moments
        .iter()
        .map(|(_, x)| *x)
        .filter(|x| *x >= floor)
        .collect();
    heard.sort_by(f64::total_cmp);
    heard.get(heard.len() / 2).copied()
}

/// The stretches at least `over` LU louder than usual, `at_least` seconds long; two less than a second apart are one.
pub fn loud_spans(m: &Measured, over: f64, at_least: f64) -> Vec<(f64, f64)> {
    let Some(whole) = usual(m) else {
        return Vec::new();
    };
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (t, x) in &m.moments {
        if *x < whole + over {
            continue;
        }
        // (a moment is the 0.4 s up to it: its middle says when)
        let (a, b) = ((t - 0.25).max(0.0), (t - 0.15).max(0.0));
        match out.last_mut() {
            Some(last) if a - last.1 < 1.0 => last.1 = b,
            _ => out.push((a, b)),
        }
    }
    out.retain(|(a, b)| b - a >= at_least);
    out
}

#[async_trait::async_trait]
impl Step for Loudness {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let over = num(ctx.params, "over", 8.0).clamp(1.0, 40.0);
        let at_least = num(ctx.params, "at_least_s", 0.5).max(0.1);
        let path = the_file(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let m = blocking(&ctx, move || {
            let exe = ffmpeg_exe(&setting)?;
            tracks(&exe, &path, &cancel)?;
            let mut a = base_args();
            a.extend(["-i".into(), path_arg(&path)]);
            a.extend(
                [
                    "-map",
                    "0:a:0",
                    "-af",
                    "ebur128=peak=true:framelog=info",
                    "-f",
                    "null",
                    "-",
                ]
                .map(String::from),
            );
            let (_, said) = run_ffmpeg(&exe, &a, &cancel)?;
            Ok(measured(&said))
        })
        .await?;
        (ctx.progress)(1.0);
        let loud = loud_spans(&m, over, at_least);
        // (an empty sum of f64 is -0.0)
        let total = loud.iter().map(|(a, b)| b - a).sum::<f64>() + 0.0;
        let facts = json!({"loudness": {"lufs": m.lufs, "range_lu": m.range, "peak_db": m.peak, "loud_s": r2(total)}});
        let mut out = StepOutputs::default();
        if !loud.is_empty() {
            let items: Vec<Value> = loud
                .iter()
                .map(|(a, b)| json!({"label": "louder than the rest", "t0": r2(*a), "t1": r2(*b)}))
                .collect();
            out.derivatives.push(NewDerivative {
                kind: "loudness".into(),
                data: Some(json!({"items": items})),
                ..NewDerivative::default()
            });
        }
        fact(&mut out, &facts);
        let spans =
            json!({"spans": loud.iter().map(|(a, b)| json!([r2(*a), r2(*b)])).collect::<Vec<_>>()});
        Ok(out.value("loud", spans).value("facts", facts))
    }
}

/// The sound tracks of a file and how many channels each has, as ffmpeg names them (an error when there are none).
fn tracks(exe: &str, path: &Path, cancel: &CancellationToken) -> Result<Vec<u32>, StepError> {
    let mut a = base_args();
    // (a moment of any track: enough for ffmpeg to say what is in the file)
    a.extend(["-i".into(), path_arg(path)]);
    a.extend(
        [
            "-map", "0:a?", "-map", "0:v?", "-t", "0.04", "-f", "null", "-",
        ]
        .map(String::from),
    );
    let (_, said) = run_ffmpeg(exe, &a, cancel)?;
    let found = tracks_said(&said);
    if found.is_empty() {
        return Err(StepError::permanent("it has no sound").with_kind("no audio"));
    }
    Ok(found)
}

/// How many channels each sound track of the input has, from what ffmpeg says of it.
pub fn tracks_said(said: &str) -> Vec<u32> {
    said.split("Output #0")
        .next()
        .unwrap_or(said)
        .lines()
        .filter(|l| l.contains("Stream #0:") && l.contains("Audio: "))
        .map(|l| {
            l.split(',')
                .map(str::trim)
                .find_map(|p| match p {
                    "mono" => Some(1),
                    "stereo" => Some(2),
                    _ if p.starts_with("5.1") => Some(6),
                    _ if p.starts_with("7.1") => Some(8),
                    _ => p.strip_suffix(" channels").and_then(|n| n.parse().ok()),
                })
                .unwrap_or(2)
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------ audio.channels

/// `audio.channels`.
pub struct Channels {
    spec: StepSpec,
}

impl Channels {
    pub fn new() -> Channels {
        Channels {
            spec: StepSpec::new("audio.channels", 1, Class::Cpu)
                .title("The two sides of a call")
                .doc(
                    "For a call recorded with each side by itself, on the left and right channels or on two sound \
                     tracks: gives each side's sound alone, when each side talks, and the recording's lines with the \
                     side that said them. Surer than telling voices apart, because the recording says who it was. \
                     When both talk at once, a line goes to the louder one. A recording with the same sound on both \
                     sides is refused. No model.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .memo(false)
                .input(
                    Port::new("transcript", PortType::Transcript)
                        .optional()
                        .doc("the lines (none: the recording's own transcript, with your corrections)"),
                )
                .output(Port::new("left", PortType::Pcm).doc("the first side's sound, for Whisper and the others"))
                .output(Port::new("right", PortType::Pcm).doc("the second side's"))
                .output(Port::new("speakers", PortType::Speakers).doc("{turns: [{t0, t1, speaker}]}"))
                .output(Port::new("transcript", PortType::Transcript).doc("the lines, each with its side"))
                .output(Port::new("facts", PortType::Facts).doc("call: {name: seconds spoken}"))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "left": {"type": "string", "default": "Side 1", "title": "First side",
                                 "description": "Who is on the left channel, or the first track."},
                        "right": {"type": "string", "default": "Side 2", "title": "Second side"}
                    }
                })),
        }
    }
}

impl Default for Channels {
    fn default() -> Channels {
        Channels::new()
    }
}

/// How loud each twentieth of a second is, in dB (full scale is 0, silence -100).
pub fn levels(x: &[f32], sr: u32) -> Vec<f64> {
    let n = (sr as usize / 20).max(1);
    x.chunks(n)
        .map(|c| {
            let p = c.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / c.len() as f64;
            (10.0 * p.max(1e-10).log10()).max(-100.0)
        })
        .collect()
}

/// When each side talks, from the levels of both ([`levels`]): over its own quiet, and not merely the other side
/// leaking into it. None: both sides carry the same sound, so it isn't a call with two sides.
pub fn sides(a: &[f64], b: &[f64]) -> Option<[Vec<(f64, f64)>; 2]> {
    let quiet = |x: &[f64]| {
        let mut s = x.to_vec();
        s.sort_by(f64::total_cmp);
        s.get(s.len() / 10).copied().unwrap_or(-100.0)
    };
    // (a side that never pauses has no quiet to compare with: 35 dB under its loudest is quiet enough)
    let gate = |x: &[f64]| {
        let top = x.iter().copied().fold(-100.0, f64::max);
        (quiet(x) + 12.0).min(top - 20.0).max(top - 45.0).max(-55.0)
    };
    let (ga, gb) = (gate(a), gate(b));
    let n = a.len().min(b.len());
    let mut on = [vec![false; n], vec![false; n]];
    let (mut heard, mut apart) = (0usize, 0usize);
    for i in 0..n {
        let (x, y) = (a[i], b[i]);
        if x < ga && y < gb {
            continue;
        }
        heard += 1;
        if (x - y).abs() > 6.0 {
            apart += 1;
        }
        on[0][i] = x >= ga && x > y - 10.0;
        on[1][i] = y >= gb && y > x - 10.0;
    }
    if heard == 0 || (apart as f64) < 0.2 * heard as f64 {
        return None;
    }
    Some(on.map(|on| turns(&on)))
}

/// Twentieths of a second as stretches: a pause under 0.6 s stays inside one, and one under 0.2 s isn't kept.
fn turns(on: &[bool]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (i, _) in on.iter().enumerate().filter(|(_, on)| **on) {
        let (a, b) = (i as f64 / 20.0, (i + 1) as f64 / 20.0);
        match out.last_mut() {
            Some(last) if a - last.1 < 0.6 => last.1 = b,
            _ => out.push((a, b)),
        }
    }
    out.retain(|(a, b)| b - a >= 0.2);
    out
}

/// The lines with the side that said each, as text people read: a side's name once for the lines it says in a row.
pub fn call_text(lines: &[(Said, Option<String>)]) -> String {
    let mut out = String::new();
    let mut last: Option<&str> = None;
    for (l, who) in lines {
        let who = who.as_deref().unwrap_or("Not known");
        if last != Some(who) {
            if last.is_some() {
                out.push('\n');
            }
            let t = l.t0.max(0.0) as u64;
            out.push_str(&format!(
                "[{}:{:02}:{:02}] {who}:\n",
                t / 3600,
                t / 60 % 60,
                t % 60
            ));
            last = Some(who);
        }
        out.push_str(&l.text);
        out.push('\n');
    }
    out
}

#[async_trait::async_trait]
impl Step for Channels {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        ffmpeg_ready(env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let name = |k: &str, or: &str| {
            ctx.params
                .get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(or)
                .to_string()
        };
        let names = [name("left", "Side 1"), name("right", "Side 2")];
        if names[0] == names[1] {
            return Err(bad_param("left and right: two different names"));
        }
        let (lines, language) = the_lines(&ctx, &inputs)?;
        let path = the_file(&ctx)?;
        let setting = ffmpeg_setting(ctx.env);
        let cancel = ctx.cancel.clone();
        let dir = ctx.work_dir.clone();
        let (files, talk) = blocking(&ctx, move || {
            work_dir(&dir)?;
            let exe = ffmpeg_exe(&setting)?;
            let found = tracks(&exe, &path, &cancel)?;
            // each side: which track, and which of its channels
            let from: [(usize, Option<u32>); 2] = match found.as_slice() {
                [n, ..] if *n >= 2 => [(0, Some(0)), (0, Some(1))],
                [_, _, ..] => [(0, None), (1, None)],
                _ => return Err(one_side()),
            };
            let files = [dir.join("left.wav"), dir.join("right.wav")];
            let mut a = base_args();
            a.extend(["-i".into(), path_arg(&path)]);
            for ((track, channel), file) in from.iter().zip(&files) {
                a.extend(["-map".into(), format!("0:a:{track}")]);
                if let Some(c) = channel {
                    a.extend(["-af".into(), format!("pan=mono|c0=c{c}")]);
                }
                a.extend(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"].map(String::from));
                a.push(path_arg(file));
            }
            run_ffmpeg(&exe, &a, &cancel)?;
            let level = |f: &Path| {
                fusion_pipeline::work::read_mono(f)
                    .map(|(x, sr)| levels(&x, sr))
                    .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))
            };
            let talk = sides(&level(&files[0])?, &level(&files[1])?).ok_or_else(one_side)?;
            Ok((files, talk))
        })
        .await?;
        (ctx.progress)(1.0);
        let mut all: Vec<Turn> = talk
            .iter()
            .zip(&names)
            .flat_map(|(t, n)| t.iter().map(move |(a, b)| (*a, *b, n.clone())))
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut spoken = serde_json::Map::new();
        for (t, n) in talk.iter().zip(&names) {
            spoken.insert(n.clone(), json!(r2(t.iter().map(|(a, b)| b - a).sum())));
        }
        let facts = json!({"call": spoken});
        let said: Vec<(Said, Option<String>)> = lines
            .into_iter()
            .map(|l| {
                let who = speaker_for(l.t0, l.t1, &all, 1.0);
                (l, who)
            })
            .collect();
        let mut out = StepOutputs::default();
        let at = json!(ctx.resource.content_digest());
        let [left, right] = files;
        let left = keep_pcm(&mut out, &key_for("left", &ctx, &at), left, &[])?;
        let right = keep_pcm(&mut out, &key_for("right", &ctx, &at), right, &[])?;
        if !said.is_empty() {
            let file = ctx.work_dir.join("call.txt");
            std::fs::write(&file, call_text(&said))
                .map_err(|e| StepError::transient(e.to_string()))?;
            out.derivatives.push(NewDerivative {
                kind: "call".into(),
                mime: Some("text/plain".into()),
                file: Some(file),
                data: Some(json!({"spoken": spoken, "lines": said.len()})),
                ..NewDerivative::default()
            });
        }
        fact(&mut out, &facts);
        let lines: Vec<Value> = said
            .iter()
            .map(|(l, who)| {
                json!({"t0": l.t0, "t1": l.t1, "text": l.text, "translation": l.translation, "speaker": who})
            })
            .collect();
        let turns: Vec<Value> = all
            .iter()
            .map(|(a, b, who)| json!({"t0": r2(*a), "t1": r2(*b), "speaker": who}))
            .collect();
        Ok(out
            .value("left", left)
            .value("right", right)
            .value("speakers", json!({"turns": turns}))
            .value("transcript", json!({"lines": lines, "language": language}))
            .value("facts", facts))
    }
}

fn one_side() -> StepError {
    StepError::permanent(
        "both sides have the same sound, so it doesn't say who is who: name the speakers on the recording's page instead",
    )
    .with_kind("one side")
}

// ------------------------------------------------------------------------------------------------ audio.align

/// `audio.align`.
pub struct Align {
    spec: StepSpec,
}

impl Align {
    pub fn new() -> Align {
        Align {
            spec: StepSpec::new("audio.align", 1, Class::Cpu)
                .title("Line up a text")
                .doc(
                    "Takes a text you have already (a script, a speech, a corrected transcript, lyrics) and finds when \
                     each of its lines is said in the recording, by comparing its words with the transcript's. The \
                     text comes out word for word, with times: join it to Subtitles on the video for exact subtitles. \
                     Lines nobody says are left out and counted. No model.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .memo(false)
                .input(Port::new("text", PortType::Text).optional().doc("the text (else the setting's)"))
                .input(
                    Port::new("transcript", PortType::Transcript)
                        .optional()
                        .doc("what was heard (none: the recording's own transcript, with your corrections)"),
                )
                .output(Port::new("transcript", PortType::Transcript).doc("the text's lines with their times"))
                .output(Port::new("facts", PortType::Facts).doc("aligned: {lines, left_out, heard}"))
                .accepts(recordings())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "default": "", "title": "The text", "format": "textarea",
                                 "description": "A line for each thing to time. A long paragraph is cut at its sentences."}
                    }
                })),
        }
    }
}

impl Default for Align {
    fn default() -> Align {
        Align::new()
    }
}

/// A text's words as they're compared: small letters and digits only (a letter of Chinese, Japanese or Thai by
/// itself, since those are written without spaces).
pub fn words_of(text: &str) -> Vec<String> {
    let alone = |c: char| matches!(c as u32, 0x0E00..=0x0E7F | 0x3040..=0x30FF | 0x3400..=0x9FFF | 0x20000..=0x2FFFF);
    let mut out = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        if alone(c) {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            if c.is_alphanumeric() {
                out.push(c.to_string());
            }
        } else if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        } else if !matches!(c, '\'' | '’' | '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{0652}' | '\u{0670}')
            && !word.is_empty()
        {
            out.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// A text as the lines to time: its own lines, and a paragraph longer than two subtitles cut at its sentences.
pub fn text_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if l.chars().count() <= 160 {
            out.push(l.to_string());
            continue;
        }
        let mut one = String::new();
        let mut chars = l.chars().peekable();
        while let Some(c) = chars.next() {
            one.push(c);
            let ends = matches!(c, '。' | '？' | '！' | '۔' | '؟' | '।')
                || (matches!(c, '.' | '?' | '!') && chars.peek().is_none_or(|n| n.is_whitespace()));
            if ends && one.trim().chars().count() >= 12 {
                out.push(one.trim().to_string());
                one.clear();
            }
        }
        if !one.trim().is_empty() {
            out.push(one.trim().to_string());
        }
    }
    out
}

/// Which words of `a` are which of `b`, in order: `(place in a, place in b)`. Three words in a row that both have
/// exactly once fix the shape; what lies between is compared word by word.
pub fn matches(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    fn once(x: &[String]) -> HashMap<&[String], Option<usize>> {
        let mut m: HashMap<&[String], Option<usize>> = HashMap::new();
        for (i, w) in x.windows(3).enumerate() {
            m.entry(w).and_modify(|e| *e = None).or_insert(Some(i));
        }
        m
    }
    let (ma, mb) = (once(a), once(b));
    let mut pairs: Vec<(usize, usize)> = ma
        .iter()
        .filter_map(|(w, i)| Some(((*i)?, (*mb.get(w)?)?)))
        .collect();
    pairs.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    let (mut i0, mut j0) = (0, 0);
    for (i, j) in rising(&pairs) {
        for (i, j) in [(i, j), (i + 1, j + 1), (i + 2, j + 2)] {
            if i < i0 || j < j0 {
                continue;
            }
            between(a, b, (i0, i), (j0, j), &mut out);
            out.push((i, j));
            (i0, j0) = (i + 1, j + 1);
        }
    }
    between(a, b, (i0, a.len()), (j0, b.len()), &mut out);
    out
}

/// The longest run of pairs (sorted by their first) whose second only rises.
fn rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; pairs.len()];
    for (k, (_, j)) in pairs.iter().enumerate() {
        let at = tails.partition_point(|t| pairs[*t].1 < *j);
        before[k] = at.checked_sub(1).map(|p| tails[p]);
        if at == tails.len() {
            tails.push(k);
        } else {
            tails[at] = k;
        }
    }
    let mut out = Vec::new();
    let mut k = tails.last().copied();
    while let Some(i) = k {
        out.push(pairs[i]);
        k = before[i];
    }
    out.reverse();
    out
}

/// The most pairs a stretch is compared over, word by word (more, and only its fixed points count).
const MOST: usize = 16_000_000;

/// The longest common words of two stretches, in order.
fn between(
    a: &[String],
    b: &[String],
    (i0, i1): (usize, usize),
    (j0, j1): (usize, usize),
    out: &mut Vec<(usize, usize)>,
) {
    let (n, m) = (i1.saturating_sub(i0), j1.saturating_sub(j0));
    if n == 0 || m == 0 || n.saturating_mul(m) > MOST {
        return;
    }
    // (long[i][j]: the longest from i, j to the end)
    let w = m + 1;
    let mut long = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            long[i * w + j] = if a[i0 + i] == b[j0 + j] {
                long[(i + 1) * w + j + 1].saturating_add(1)
            } else {
                long[(i + 1) * w + j].max(long[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i0 + i] == b[j0 + j] {
            out.push((i0 + i, j0 + j));
            i += 1;
            j += 1;
        } else if long[(i + 1) * w + j] >= long[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

/// A text's lines with their times, how many were left out because nobody says them, and the share of the text's
/// words that were heard.
pub fn aligned(text: &[String], heard: &[Said]) -> (Vec<Said>, usize, f64) {
    // every word heard, with when: a line's time shared out by its words' lengths
    let mut words = Vec::new();
    let mut times: Vec<(f64, f64)> = Vec::new();
    for l in heard {
        let ws = words_of(&l.text);
        let all: usize = ws.iter().map(|w| w.chars().count() + 1).sum();
        let long = (l.t1 - l.t0).max(0.0);
        let mut at = 0usize;
        for w in ws {
            let next = at + w.chars().count() + 1;
            let time = |x: usize| l.t0 + long * x as f64 / all.max(1) as f64;
            times.push((time(at), time(next)));
            words.push(w);
            at = next;
        }
    }
    let mut mine = Vec::new();
    let mut line_of = Vec::new();
    for (n, l) in text.iter().enumerate() {
        for w in words_of(l) {
            mine.push(w);
            line_of.push(n);
        }
    }
    let found = matches(&mine, &words);
    let share = if mine.is_empty() {
        0.0
    } else {
        found.len() as f64 / mine.len() as f64
    };
    let mut at: Vec<Vec<usize>> = vec![Vec::new(); text.len()];
    for (i, j) in &found {
        at[line_of[*i]].push(*j);
    }
    let mut size = vec![0usize; text.len()];
    for n in &line_of {
        size[*n] += 1;
    }
    let mut out: Vec<Said> = Vec::new();
    let mut left_out = 0;
    for (n, l) in text.iter().enumerate() {
        let (Some(first), Some(last)) = (at[n].first(), at[n].last()) else {
            left_out += 1;
            continue;
        };
        // (one small word in common with a long line says nothing)
        if at[n].len() * 4 < size[n] {
            left_out += 1;
            continue;
        }
        let from = times[*first].0.max(out.last().map_or(0.0, |p| p.t1));
        out.push(Said {
            t0: from,
            t1: times[*last].1.max(from + 0.2),
            who: String::new(),
            text: l.clone(),
            translation: String::new(),
        });
    }
    (out, left_out, share)
}

#[async_trait::async_trait]
impl Step for Align {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let text = inputs
            .get("text")
            .and_then(|v| v.as_str().or_else(|| v.get("text").and_then(Value::as_str)))
            .or_else(|| ctx.params.get("text").and_then(Value::as_str))
            .unwrap_or("");
        let text = text_lines(text);
        if text.is_empty() {
            return Err(bad_param("text: the words to line up with the recording"));
        }
        let (heard, language) = the_lines(&ctx, &inputs)?;
        if heard.is_empty() {
            return Err(StepError::permanent(
                "the recording has no transcript yet: transcribe it first",
            )
            .with_kind("no transcript"));
        }
        let (lines, left_out, share) = blocking(&ctx, move || Ok(aligned(&text, &heard))).await?;
        if lines.is_empty() || share < 0.2 {
            return Err(StepError::permanent(format!(
                "the text doesn't match what is said here: {} % of its words are heard",
                (share * 100.0).round()
            ))
            .with_kind("another text"));
        }
        let facts =
            json!({"aligned": {"lines": lines.len(), "left_out": left_out, "heard": r2(share)}});
        let mut out = StepOutputs::default();
        let items: Vec<Value> = lines
            .iter()
            .map(|l| json!({"t0": r2(l.t0), "t1": r2(l.t1), "text": l.text}))
            .collect();
        out.derivatives.push(NewDerivative {
            kind: "aligned".into(),
            data: Some(json!({"lines": items, "left_out": left_out, "heard": r2(share)})),
            ..NewDerivative::default()
        });
        fact(&mut out, &facts);
        Ok(out
            .value("transcript", json!({"lines": items, "language": language}))
            .value("facts", facts))
    }
}
