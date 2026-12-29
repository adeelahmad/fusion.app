//! `make.music` (plan P12, ADR-182): music as words describe it, made on this computer ([`fusion_ml::music`]), and the
//! same music laid under a recording that's read aloud (`make.speech`) or a video (`make.clip`).
//!
//! It plays instruments. It can't sing words, and it isn't asked to sound like a named artist: a description that names
//! one is sent back with how to say it instead ([`asked`]).

use std::path::PathBuf;
use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, NewMade, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_ml::music::{self, RATE};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::llm::as_text;
use crate::make::{ask_port, name_of, settled, word, written};

/// The longest track made in one go, in seconds.
const LONGEST: f64 = 300.0;
/// Music made for under something longer than this is played again from the start, one end over the next beginning.
const BED: f64 = 60.0;
/// How long two plays of it lie over each other. (The music dies away over its last four seconds.)
const OVER: f64 = 4.0;
/// What a track's file says of itself.
pub(crate) const MADE: &str = "Music made by AI with Fusion (Google DeepMind's Magenta RealTime 2)";
/// How loud a track is (its root mean square: about -18 dB of full scale).
pub(crate) const LOUD: f32 = 0.12;
/// The highest a track's peaks go.
const PEAK: f32 = 0.89;
/// How loud music is under words, against the words.
pub(crate) const UNDER_WORDS: f32 = 0.16;
/// How loud it is before they start and after they end.
const ALONE: f32 = 0.7;
/// Seconds of it before the words, after them, and that it takes to go down and come up.
const BEFORE: f64 = 3.0;
const AFTER: f64 = 5.0;
const TURN: f64 = 1.2;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Music::new())]
}

/// `make.music`.
pub struct Music {
    spec: StepSpec,
}

impl Music {
    pub fn new() -> Music {
        Music {
            spec: StepSpec::new("make.music", 1, Class::Cpu)
                .title("Make music")
                .doc(
                    "Music as your words describe it: the instruments, the style, the mood and the pace. Google's \
                     Magenta RealTime 2 makes it on this computer; its files (about 1 GB) come once, the first time. \
                     It plays instruments and can't sing words. Describe the sound instead of naming an artist.",
                )
                .group("make")
                .role(Role::Make)
                .input(Port::new("text", PortType::Text).optional().doc("what it should sound like"))
                .input(ask_port())
                .output(Port::new("seconds", PortType::Json).doc("how long it is"))
                .memo(false)
                .params(json!({"type": "object", "properties": {
                    "prompt": {"type": "string", "default": "", "title": "What it should sound like",
                               "description": "Such as: calm piano with soft strings, slow and warm."},
                    "seconds": {"type": "integer", "minimum": 5, "maximum": LONGEST as i64, "default": 60, "title": "Seconds"},
                    "seed": {"type": "integer", "default": -1, "title": "Seed", "description": "-1: another track each time. The same number and words make the same track again."},
                    "title": {"type": "string", "default": "", "title": "Title"}
                }}))
                .memory_mb(1500),
        }
    }
}

impl Default for Music {
    fn default() -> Music {
        Music::new()
    }
}

/// The `music` param of what music can go under.
pub(crate) fn under_param() -> Value {
    json!({"type": "string", "default": "", "title": "Music under it",
           "description": "What it should sound like, such as: calm piano. Empty: none."})
}

/// Words that come before an artist's name.
const LIKE: [&str; 9] = [
    "in the style of",
    "style of",
    "sounds like",
    "sound like",
    "sounding like",
    "similar to",
    "inspired by",
    "like",
    "by",
];
/// Words that ask for a singer.
const SUNG: [&str; 6] = [
    "voice of",
    "sung by",
    "singing like",
    "vocals by",
    "vocals like",
    "sings like",
];

/// What the music should sound like, as it was asked. One that asks for somebody's own sound or voice is sent back.
pub(crate) fn asked(words: &str) -> Result<String, StepError> {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let no = |m: &str| Err(StepError::permanent(m).with_kind("params"));
    if words.chars().count() > 600 {
        return no("Describe the music in a sentence or two.");
    }
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let all: Vec<&str> = words.split(' ').collect();
    let small: Vec<String> = all.iter().map(|w| bare(w)).collect();
    // where a phrase is said: the word after it
    let after = |phrase: &str| {
        let p: Vec<&str> = phrase.split(' ').collect();
        let small = &small;
        (0..small.len())
            .filter(move |i| {
                small[*i..].len() >= p.len() && small[*i..].iter().zip(&p).all(|(a, b)| a == b)
            })
            .map(|i| i + phrase.split(' ').count())
            .collect::<Vec<_>>()
    };
    if SUNG.iter().any(|p| !after(p).is_empty()) {
        return no("This music has no singer. Say which instruments you’d like.");
    }
    let named = LIKE.iter().flat_map(|p| after(p)).any(|i| {
        all.get(i).is_some_and(|w| {
            w.trim_start_matches(|c: char| !c.is_alphanumeric())
                .starts_with(char::is_uppercase)
        })
    });
    if named {
        return no(
            "Fusion doesn’t copy an artist’s own sound. Say what you like about it instead: the instruments, the mood and the pace.",
        );
    }
    Ok(words)
}

/// The seed asked for, or one of the clock's.
pub(crate) fn seed_of(p: &Map<String, Value>) -> u64 {
    p.get("seed")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64)
        })
        // (whole in JSON everywhere, and short enough to type again)
        % 1_000_000_000
}

/// What a file's note says of the music under it.
pub(crate) fn note(words: &str, seed: u64) -> Value {
    if words.is_empty() {
        Value::Null
    } else {
        json!({"prompt": words, "seed": seed, "model": music::NAME})
    }
}

/// How loud these are, the silences left out; None for silence.
pub(crate) fn loudness(x: &[f32]) -> Option<f32> {
    let (sum, n) = x
        .iter()
        .filter(|v| v.abs() > 0.003)
        .fold((0.0f64, 0usize), |(s, n), v| (s + f64::from(v * v), n + 1));
    (n > 0).then(|| (sum / n as f64).sqrt() as f32)
}

/// To this loudness, its peaks kept under [`PEAK`].
fn level(x: &mut [f32], to: f32) {
    let Some(now) = loudness(x) else { return };
    let top = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let g = (to / now).min(PEAK / top.max(1e-6));
    for v in x {
        *v *= g;
    }
}

fn frames(seconds: f64) -> usize {
    (seconds * f64::from(RATE)).round() as usize
}

/// One track played as often as `long` needs, each play coming in while the last dies away, and softly out at the end.
fn again(one: &[f32], long: usize) -> Vec<f32> {
    let n = one.len() / 2;
    if n >= long {
        return one[..long * 2].to_vec();
    }
    let over = frames(OVER).min(n / 3).max(1);
    let mut out = vec![0.0f32; long * 2];
    let mut at = 0;
    while at < long {
        for i in 0..n.min(long - at) {
            // (all but the first come in slowly)
            let g = if at > 0 && i < over {
                i as f32 / over as f32
            } else {
                1.0
            };
            out[2 * (at + i)] += one[2 * i] * g;
            out[2 * (at + i) + 1] += one[2 * i + 1] * g;
        }
        at += (n - over).max(1);
    }
    let end = over.min(long);
    for i in 0..end {
        let g = i as f32 / end as f32;
        let at = long - 1 - i;
        out[2 * at] *= g;
        out[2 * at + 1] *= g;
    }
    out
}

fn made(
    words: &str,
    seconds: f64,
    seed: u64,
    told: &dyn Fn(f64) -> bool,
) -> Result<Vec<f32>, StepError> {
    music::make(words, seconds, seed, told).map_err(|e| StepError::permanent(e.to_string()))
}

/// Asked before the words are read or the pictures joined: files still on their way send the step back, and what it had
/// done by then would be done again.
pub(crate) fn ready(words: &str) -> Result<(), StepError> {
    if words.is_empty() {
        return Ok(());
    }
    music::ready().map_err(|e| StepError::permanent(e.to_string()))
}

/// Music for under something `seconds` long, this loud: left and right in turn.
pub(crate) fn bed(
    words: &str,
    seconds: f64,
    loud: f32,
    seed: u64,
    cancel: &CancellationToken,
) -> Result<Vec<f32>, StepError> {
    let mut one = made(words, seconds.min(BED), seed, &|_| !cancel.is_cancelled())?;
    if cancel.is_cancelled() {
        return Err(StepError::cancelled());
    }
    level(&mut one, loud);
    Ok(again(&one, frames(seconds)))
}

/// How loud the music is at a moment, against the words: up before and after them, down while they're read.
fn beside(t: f64, long: f64) -> f32 {
    let down = ((t - (BEFORE - TURN)) / TURN).clamp(0.0, 1.0);
    let up = ((t - (long - AFTER)) / TURN).clamp(0.0, 1.0);
    let quiet = (down * (1.0 - up)) as f32;
    ALONE + (UNDER_WORDS - ALONE) * quiet
}

/// Seconds before the first word, when `music` plays under them.
pub(crate) fn lead(music: &str) -> f64 {
    if music.is_empty() { 0.0 } else { BEFORE }
}

/// The words with music before, under and after them, in stereo at the music's own rate.
pub(crate) fn under_words(
    words: &[f32],
    rate: u32,
    music: &str,
    seed: u64,
    cancel: &CancellationToken,
) -> Result<Vec<f32>, StepError> {
    let said = fusion_audio::resample::resample(words, rate, RATE)
        .map_err(|e| StepError::permanent(e.to_string()))?;
    let long = BEFORE + AFTER + said.len() as f64 / f64::from(RATE);
    let loud = loudness(&said).unwrap_or(LOUD);
    let mut out = bed(music, long, loud, seed, cancel)?;
    for (i, lr) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let g = beside(i as f64 / f64::from(RATE), long);
        let word = i
            .checked_sub(frames(BEFORE))
            .and_then(|i| said.get(i))
            .copied()
            .unwrap_or(0.0);
        for v in lr {
            *v = (*v * g + word).clamp(-1.0, 1.0);
        }
    }
    Ok(out)
}

/// The WAV as M4A, which podcast apps take, and the WAV gone; without ffmpeg the WAV is kept.
pub(crate) fn as_m4a(
    exe: Option<&str>,
    wav: PathBuf,
    title: &str,
    by: &str,
    quality: &str,
    cancel: &CancellationToken,
) -> Result<PathBuf, StepError> {
    let Some(exe) = exe else {
        return Ok(wav);
    };
    let to = wav.with_extension("m4a");
    let args: Vec<String> = ["-nostdin", "-y", "-loglevel", "error", "-i"]
        .iter()
        .map(ToString::to_string)
        .chain([
            wav.to_string_lossy().into_owned(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            quality.into(),
            "-metadata".into(),
            format!("title={title}"),
            "-metadata".into(),
            format!("comment={by}"),
            "-movflags".into(),
            "+faststart".into(),
            to.to_string_lossy().into_owned(),
        ])
        .collect();
    match crate::clips::run_ffmpeg(exe, &args, cancel) {
        Ok(_) => {
            let _ = std::fs::remove_file(&wav);
            Ok(to)
        }
        Err(_) if !cancel.is_cancelled() => Ok(wav),
        Err(e) => Err(e),
    }
}

#[async_trait::async_trait]
impl Step for Music {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let p = settled(&ctx, &inputs);
        let words = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => as_text(v),
            None => word(&p, "prompt").to_string(),
        };
        let words = asked(&words)?;
        if words.is_empty() {
            return Err(
                StepError::permanent("Say what the music should sound like.").with_kind("no text"),
            );
        }
        let seconds = p
            .get("seconds")
            .and_then(Value::as_f64)
            .unwrap_or(60.0)
            .clamp(5.0, LONGEST);
        let seed = seed_of(&p);
        let title = match word(&p, "title") {
            "" => {
                // (a long description by its first part, whole words)
                let mut t = String::new();
                for w in words.split(' ') {
                    if !t.is_empty() && t.chars().count() + w.chars().count() > 50 {
                        break;
                    }
                    if !t.is_empty() {
                        t.push(' ');
                    }
                    t.push_str(w);
                }
                let mut t: String = t.trim_end_matches([',', ';', '.', ':']).to_string();
                if let Some(c) = t.chars().next() {
                    t = c.to_uppercase().chain(t.chars().skip(1)).collect();
                }
                t
            }
            t => t.to_string(),
        };
        let exe = crate::clips::ffmpeg_exe(&crate::video::ffmpeg_setting(ctx.env)).ok();
        let (dir, cancel, name) = (
            ctx.work_dir.clone(),
            ctx.cancel.clone(),
            name_of(&title, "Music", "wav"),
        );
        let (said, asked) = (title.clone(), words.clone());
        let (tx, rx) = tokio::sync::watch::channel(0.0);
        let work = tokio::task::spawn_blocking(move || {
            // (its files on their way: the step comes back for them)
            match fusion_ml::fetch::not_waiting(|| {
                let mut x = made(&asked, seconds, seed, &|at| {
                    tx.send_replace(at);
                    !cancel.is_cancelled()
                })?;
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                level(&mut x, LOUD);
                let wav = written(
                    &dir,
                    &name,
                    &fusion_voice::wav::encode_made(&x, RATE, 2, MADE),
                )?;
                as_m4a(exe.as_deref(), wav, &said, MADE, "192k", &cancel)
            }) {
                (_, Some(waits)) => Err(StepError::pending(10, waits)),
                (r, None) => r,
            }
        });
        let file = crate::blur::follow(&ctx, work, rx).await?;
        let mut out = StepOutputs::default().value("seconds", json!(seconds));
        out.made.push(NewMade {
            kind: "audio".into(),
            file,
            executor: "builtin:magenta-realtime-2-small".into(),
            model: Some(music::NAME.to_string()),
            prompt: Some(words),
            params: Some(json!({"title": title, "seconds": seconds, "seed": seed})),
            ..NewMade::default()
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobodys_own_sound_is_copied() {
        for ok in [
            "calm piano with soft strings",
            "a waltz, like rain on a window",
            "Upbeat lo-fi hip hop, 90 bpm",
            "Bossa Nova guitar by the sea",
            "",
        ] {
            assert_eq!(asked(ok).ok().as_deref(), Some(ok));
        }
        for no in [
            "a song in the style of Some Singer",
            "sounds like “Some Band”",
            "a ballad by Someone",
            "pop, sung by a famous woman",
        ] {
            assert!(asked(no).is_err(), "{no}");
        }
        assert_eq!(
            asked("  calm \n piano ").ok().as_deref(),
            Some("calm piano")
        );
    }

    #[test]
    fn a_short_track_is_played_again_without_a_gap() {
        let n = frames(12.0);
        let one = vec![0.5f32; n * 2];
        let long = frames(30.0);
        let x = again(&one, long);
        assert_eq!(x.len(), long * 2);
        // nowhere silent before its end, where it goes out
        assert!(x[..(long - frames(OVER)) * 2].iter().all(|v| *v >= 0.49));
        assert!(x[long * 2 - 1].abs() < 0.01);
        assert_eq!(again(&one, frames(3.0)).len(), frames(3.0) * 2);
    }

    #[test]
    fn quiet_under_the_words_and_up_beside_them() {
        let long = 60.0;
        assert!((beside(0.0, long) - ALONE).abs() < 1e-6);
        assert!((beside(BEFORE, long) - UNDER_WORDS).abs() < 1e-6);
        assert!((beside(30.0, long) - UNDER_WORDS).abs() < 1e-6);
        assert!((beside(59.0, long) - ALONE).abs() < 1e-6);
    }

    #[test]
    fn as_loud_as_asked_and_never_over() {
        let mut x: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.1).sin() * 0.02).collect();
        level(&mut x, LOUD);
        assert!((loudness(&x).unwrap_or(0.0) - LOUD).abs() < 0.01);
        x[100] = 0.9;
        level(&mut x, 0.9);
        assert!(x.iter().all(|v| v.abs() <= PEAK + 1e-4));
        level(&mut [0.0; 8], LOUD);
    }

    #[test]
    fn a_seed_can_be_asked_for_again() {
        let p = |v: Value| v.as_object().cloned().unwrap_or_default();
        assert_eq!(seed_of(&p(json!({"seed": 42}))), 42);
        assert!(seed_of(&p(json!({"seed": -1}))) < 1_000_000_000);
        assert_eq!(note("", 1), Value::Null);
    }
}
