//! Audio pieces as atomic nodes (ADR-087), from the owner's audio scripts:
//!
//! - `audio.features` (meta): what the sound is like, measured (no model): loudness (RMS), zero-crossing rate, the
//!   spectrum's centre, spread, roll-off and flatness, the 12 pitch classes (chroma), the tempo, the length. For
//!   sorting music from speech, finding loud or quiet stretches, and as columns in a dataset.
//! - `transcript.speakers` (extract): the speakers (`voice.prints`) put on the transcript's lines (`asr.whisper`):
//!   each line gets the speaker who talks most during it. The diarization-and-ASR merge the scripts did.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, NewFacts, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use realfft::RealFftPlanner;
use serde_json::{Value, json};

use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Features::new()), Arc::new(Speakers::new())]
}

// ------------------------------------------------------------------------------------------------ audio.features

/// The pitch classes, C first.
pub const PITCHES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// What `audio.features` measures. Frequencies in Hz; `chroma` each pitch class's share of tonal energy, the
/// strongest 1.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundFeatures {
    pub seconds: f64,
    pub rms: f64,
    pub zcr: f64,
    pub centroid: f64,
    pub bandwidth: f64,
    pub rolloff: f64,
    pub flatness: f64,
    pub chroma: [f64; 12],
    pub tempo: Option<f64>,
}

const FRAME: usize = 2048;
const HOP: usize = 512;

/// The features of mono samples at `sr`.
pub fn sound_features(x: &[f32], sr: u32) -> SoundFeatures {
    let sr_f = f64::from(sr.max(1));
    let seconds = x.len() as f64 / sr_f;
    let mut planner = RealFftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(FRAME);
    let window: Vec<f64> = (0..FRAME)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FRAME as f64).cos())
        .collect();
    let bins = FRAME / 2 + 1;
    let freq = |k: usize| k as f64 * sr_f / FRAME as f64;
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let (mut rms_sum, mut zcr_sum, mut cen_sum, mut bw_sum, mut roll_sum, mut flat_sum) =
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut voiced = 0usize;
    let mut frames = 0usize;
    let mut chroma = [0.0f64; 12];
    let mut flux: Vec<f64> = Vec::new();
    let mut prev_log: Vec<f64> = vec![0.0; bins];
    let mut start = 0usize;
    while start < x.len() {
        let end = (start + FRAME).min(x.len());
        let chunk = &x[start..end];
        let rms = (chunk
            .iter()
            .map(|v| f64::from(*v) * f64::from(*v))
            .sum::<f64>()
            / chunk.len().max(1) as f64)
            .sqrt();
        let crossings = chunk
            .windows(2)
            .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
            .count();
        rms_sum += rms;
        zcr_sum += crossings as f64 / chunk.len().max(1) as f64;
        frames += 1;
        for (i, v) in input.iter_mut().enumerate() {
            *v = chunk.get(i).map_or(0.0, |s| f64::from(*s)) * window[i];
        }
        if fft.process(&mut input, &mut spectrum).is_err() {
            break;
        }
        let mag: Vec<f64> = spectrum.iter().map(|c| c.norm()).collect();
        let total: f64 = mag.iter().sum();
        let mut f_sum = 0.0;
        for (k, m) in mag.iter().enumerate().skip(1) {
            let log = (1.0 + m).ln();
            f_sum += (log - prev_log[k]).max(0.0);
            prev_log[k] = log;
        }
        flux.push(f_sum);
        if total > 1e-6 && rms > 1e-4 {
            voiced += 1;
            let c: f64 = mag
                .iter()
                .enumerate()
                .map(|(k, m)| freq(k) * m)
                .sum::<f64>()
                / total;
            let bw = (mag
                .iter()
                .enumerate()
                .map(|(k, m)| (freq(k) - c).powi(2) * m)
                .sum::<f64>()
                / total)
                .sqrt();
            let mut acc = 0.0;
            let mut roll = 0.0;
            for (k, m) in mag.iter().enumerate() {
                acc += m;
                if acc >= 0.85 * total {
                    roll = freq(k);
                    break;
                }
            }
            let power: Vec<f64> = mag.iter().map(|m| m * m + 1e-12).collect();
            let geo = (power.iter().map(|p| p.ln()).sum::<f64>() / power.len() as f64).exp();
            let arith = power.iter().sum::<f64>() / power.len() as f64;
            cen_sum += c;
            bw_sum += bw;
            roll_sum += roll;
            flat_sum += geo / arith;
            for (k, m) in mag.iter().enumerate() {
                let f = freq(k);
                if !(55.0..=4200.0).contains(&f) {
                    continue;
                }
                let semis = (12.0 * (f / 440.0).log2()).round() as i64 + 9;
                chroma[semis.rem_euclid(12) as usize] += m * m;
            }
        }
        start += HOP;
    }
    let top = chroma.iter().copied().fold(0.0, f64::max);
    if top > 0.0 {
        for c in &mut chroma {
            *c /= top;
        }
    }
    let v = voiced.max(1) as f64;
    SoundFeatures {
        seconds,
        rms: rms_sum / frames.max(1) as f64,
        zcr: zcr_sum / frames.max(1) as f64,
        centroid: cen_sum / v,
        bandwidth: bw_sum / v,
        rolloff: roll_sum / v,
        flatness: flat_sum / v,
        chroma,
        tempo: tempo_of(&flux, sr_f / HOP as f64),
    }
}

/// The tempo (beats a minute, 60..200) of an onset-strength envelope sampled `rate` times a second: the lag where
/// its autocorrelation peaks, when the peak is clear.
pub fn tempo_of(env: &[f64], rate: f64) -> Option<f64> {
    if env.len() < 8 {
        return None;
    }
    let mean = env.iter().sum::<f64>() / env.len() as f64;
    let e: Vec<f64> = env.iter().map(|v| v - mean).collect();
    let energy: f64 = e.iter().map(|v| v * v).sum();
    if energy <= 1e-12 {
        return None;
    }
    let lo = (rate * 60.0 / 200.0).floor().max(1.0) as usize;
    let hi = ((rate * 60.0 / 60.0).ceil() as usize).min(e.len() - 1);
    let mut best = (0usize, 0.0f64);
    for lag in lo..=hi {
        let r: f64 = e
            .iter()
            .zip(e.iter().skip(lag))
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / energy;
        if r > best.1 {
            best = (lag, r);
        }
    }
    if best.0 == 0 || best.1 < 0.1 {
        return None;
    }
    // a parabola through the peak and its neighbours places it between frames
    let r_at = |lag: usize| {
        e.iter()
            .zip(e.iter().skip(lag))
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / energy
    };
    let lag = best.0 as f64;
    let shift = if best.0 > lo && best.0 < hi {
        let (a, b, c) = (r_at(best.0 - 1), best.1, r_at(best.0 + 1));
        let d = a - 2.0 * b + c;
        if d.abs() > 1e-12 {
            0.5 * (a - c) / d
        } else {
            0.0
        }
    } else {
        0.0
    };
    Some(((60.0 * rate / (lag + shift)) * 10.0).round() / 10.0)
}

impl SoundFeatures {
    /// As a fact: rounded, chroma as `{C: share, ...}`, the strongest pitch class named.
    pub fn json(&self) -> Value {
        let r = |x: f64, d: f64| (x * d).round() / d;
        let chroma: serde_json::Map<String, Value> = PITCHES
            .iter()
            .zip(self.chroma.iter())
            .map(|(p, c)| (p.to_string(), json!(r(*c, 1000.0))))
            .collect();
        let key = PITCHES
            .iter()
            .zip(self.chroma.iter())
            .max_by(|a, b| a.1.total_cmp(b.1))
            .filter(|(_, c)| **c > 0.0)
            .map(|(p, _)| *p);
        json!({
            "seconds": r(self.seconds, 1000.0),
            "rms": r(self.rms, 10_000.0),
            "zcr": r(self.zcr, 10_000.0),
            "centroid_hz": r(self.centroid, 10.0),
            "bandwidth_hz": r(self.bandwidth, 10.0),
            "rolloff_hz": r(self.rolloff, 10.0),
            "flatness": r(self.flatness, 10_000.0),
            "chroma": chroma,
            "strongest_pitch": key,
            "tempo_bpm": self.tempo,
        })
    }
}

/// `audio.features`: the sound measured.
pub struct Features {
    spec: StepSpec,
}

impl Features {
    pub fn new() -> Features {
        Features {
            spec: StepSpec::new("audio.features", 1, Class::Cpu)
                .title("Sound features")
                .doc(
                    "Measures what the sound is like, with no model: loudness (RMS), how noisy or hissy (zero \
                     crossings, flatness), how bright (the spectrum's centre, spread and roll-off), the 12 pitch \
                     classes and the strongest, the tempo, and the length. Kept as the fact audio_features, for \
                     sorting music from speech or as columns in a dataset. It reads the sound only, never who is \
                     speaking or how they feel.",
                )
                .group("take-in/audio")
                .role(Role::Meta)
                .input(Port::new("audio", PortType::Pcm).doc("16 kHz mono audio (audio.decode's, or a stage after it)"))
                .output(Port::new("facts", PortType::Facts).doc("audio_features"))
                .accepts(fusion_flow::Predicate::Kind { any: vec!["audio".into(), "video".into()] })
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for Features {
    fn default() -> Features {
        Features::new()
    }
}

#[async_trait::async_trait]
impl Step for Features {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let pcm = crate::audio::read_pcm(&ctx, &inputs)?;
        let found = blocking(&ctx, move || {
            let (x, sr) = fusion_pipeline::work::read_mono(&pcm.file)
                .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))?;
            Ok(sound_features(&x, sr))
        })
        .await?;
        let facts = json!({"audio_features": found.json()});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out.value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ transcript.speakers

/// A speaker's turn `(t0, t1, speaker)`.
pub type Turn = (f64, f64, String);

/// The speaker of a line from `a` to `b`: the one whose turns overlap it most; with none overlapping, the nearest
/// turn within `near_s`; else none.
pub fn speaker_for(a: f64, b: f64, turns: &[Turn], near_s: f64) -> Option<String> {
    let mut by: Vec<(String, f64)> = Vec::new();
    for (t0, t1, who) in turns {
        let o = (b.min(*t1) - a.max(*t0)).max(0.0);
        if o > 0.0 {
            match by.iter_mut().find(|(w, _)| w == who) {
                Some(e) => e.1 += o,
                None => by.push((who.clone(), o)),
            }
        }
    }
    if let Some((who, _)) = by.into_iter().max_by(|x, y| x.1.total_cmp(&y.1)) {
        return Some(who);
    }
    turns
        .iter()
        .map(|(t0, t1, who)| {
            let gap = if b < *t0 {
                t0 - b
            } else if a > *t1 {
                a - t1
            } else {
                0.0
            };
            (gap, who)
        })
        .filter(|(gap, _)| *gap <= near_s)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, w)| w.clone())
}

/// Turns from a Speakers value (`{"turns": [{t0, t1, speaker}]}`).
pub fn turns_of(v: Option<&Value>) -> Vec<Turn> {
    v.and_then(|v| v.get("turns"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some((
                t.get("t0")?.as_f64()?,
                t.get("t1")?.as_f64()?,
                t.get("speaker")
                    .map(|s| s.as_str().map_or_else(|| s.to_string(), str::to_string))?,
            ))
        })
        .collect()
}

/// The transcript with a `speaker` on each line it could be given, and how many got one.
pub fn with_speakers(transcript: &Value, turns: &[Turn], near_s: f64) -> (Value, usize) {
    let mut t = transcript.clone();
    let mut n = 0;
    if let Some(lines) = t.get_mut("lines").and_then(Value::as_array_mut) {
        for l in lines {
            let (Some(a), b) = (
                l.get("t0").and_then(Value::as_f64),
                l.get("t1").and_then(Value::as_f64),
            ) else {
                continue;
            };
            let b = b.unwrap_or(a);
            if let (Some(who), Some(o)) = (speaker_for(a, b, turns, near_s), l.as_object_mut()) {
                o.insert("speaker".into(), json!(who));
                n += 1;
            }
        }
    }
    (t, n)
}

/// `transcript.speakers`: who said each line.
pub struct Speakers {
    spec: StepSpec,
}

impl Speakers {
    pub fn new() -> Speakers {
        Speakers {
            spec: StepSpec::new("transcript.speakers", 1, Class::Cpu)
                .title("Speakers on lines")
                .doc(
                    "Puts the speakers (from Speakers) on the transcript's lines (from Whisper): each line gets the \
                     speaker who talks most while it is said, or the nearest within a second. Name a speaker on \
                     their person page and every line follows.",
                )
                .group("take-in/audio")
                .role(Role::Extract)
                .input(Port::new("transcript", PortType::Transcript).doc("{lines: [{t0, t1, text}]}"))
                .input(Port::new("speakers", PortType::Speakers).doc("{turns: [{t0, t1, speaker}]}"))
                .output(Port::new("transcript", PortType::Transcript).doc("the lines, each with its speaker"))
                .output(Port::new("facts", PortType::Facts).doc("lines_with_speaker"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "near_s": {"type": "number", "minimum": 0, "default": 1, "title": "Nearest within (s)"}
                    }
                })),
        }
    }
}

impl Default for Speakers {
    fn default() -> Speakers {
        Speakers::new()
    }
}

#[async_trait::async_trait]
impl Step for Speakers {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let near_s = ctx
            .params
            .get("near_s")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .max(0.0);
        let transcript = inputs.get("transcript").cloned().ok_or_else(|| {
            StepError::permanent("no transcript came in (connect Whisper)").with_kind("no input")
        })?;
        let turns = turns_of(inputs.get("speakers"));
        let (t, n) = with_speakers(&transcript, &turns, near_s);
        let facts = json!({"lines_with_speaker": n});
        Ok(StepOutputs::default()
            .value("transcript", t)
            .value("facts", facts))
    }
}
