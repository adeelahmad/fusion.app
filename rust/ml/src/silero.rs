//! Silero VAD as pipeline.py runs it (`_silero_spans`): the model over 512-sample windows (32 ms at
//! 16 kHz), one stream for short audio and up to 32 side by side for long audio (each with a run-in
//! that's thrown away, `_silero_probs`), then silero's `get_speech_timestamps_from_probs` with the
//! run's minimum pause and padding. The model is silero-vad's own ONNX export (MIT), carried in the
//! binary; the original runs its TorchScript twin (the probabilities agree to under 1e-6).

use ndarray::{Array2, Array3, Axis, s};
use ort::session::Session;
use ort::value::Tensor;

use crate::{Model, Result, session};

/// silero-vad 6's model (`silero_vad/data/silero_vad.onnx`).
pub const MODEL: &[u8] = include_bytes!("../models/silero_vad.onnx");

pub const SR: i64 = 16000;
/// Silero's step at 16 kHz (32 ms).
pub const WINDOW: usize = 512;
const CONTEXT: usize = 64;
/// Batched VAD: each stream owns at least this much audio...
pub const STREAM_S: f64 = 50.0;
/// ...after a 51 s run-in that's thrown away (Silero's state remembers that far back).
pub const WARM_WINDOWS: usize = 1600;
pub const MAX_STREAMS: f64 = 32.0;

/// The model with its state for a batch of streams (silero's OnnxWrapper).
pub struct Vad {
    session: Session,
    state: Array3<f32>,
    context: Array2<f32>,
}

impl Vad {
    pub fn new() -> Result<Vad> {
        Ok(Vad {
            session: session(Model::Bytes(MODEL), 1)?,
            state: Array3::zeros((2, 1, 128)),
            context: Array2::zeros((1, 0)),
        })
    }

    pub fn reset(&mut self, batch: usize) {
        self.state = Array3::zeros((2, batch, 128));
        self.context = Array2::zeros((batch, CONTEXT));
    }

    /// One window per stream: `x` is [batch, 512]; the speech probability of each.
    pub fn step(&mut self, x: &Array2<f32>) -> Result<Vec<f32>> {
        let batch = x.nrows();
        if self.context.nrows() != batch || self.context.ncols() != CONTEXT {
            self.reset(batch);
        }
        let mut input = Array2::<f32>::zeros((batch, CONTEXT + WINDOW));
        input.slice_mut(s![.., ..CONTEXT]).assign(&self.context);
        input.slice_mut(s![.., CONTEXT..]).assign(x);
        let shape = [batch, CONTEXT + WINDOW];
        let data: Vec<f32> = input.iter().copied().collect();
        let x_t = Tensor::from_array((shape, data))?;
        let st = Tensor::from_array((
            [2usize, batch, 128usize],
            self.state.iter().copied().collect::<Vec<f32>>(),
        ))?;
        let sr = Tensor::from_array(((), vec![SR]))?;
        let out = self
            .session
            .run(ort::inputs!["input" => x_t, "state" => st, "sr" => sr])?;
        let (_, p) = out["output"].try_extract_tensor::<f32>()?;
        let probs = p.to_vec();
        let (_, n) = out["stateN"].try_extract_tensor::<f32>()?;
        self.state = Array3::from_shape_vec((2, batch, 128), n.to_vec())
            .map_err(|e| crate::MlError(e.to_string()))?;
        self.context = input.slice(s![.., WINDOW..]).to_owned();
        Ok(probs)
    }

    /// `get_speech_timestamps`' loop: one stream, the last window padded with zeros.
    pub fn probs_one_pass(&mut self, audio: &[f32]) -> Result<Vec<f32>> {
        self.reset(1);
        let mut out = Vec::with_capacity(audio.len().div_ceil(WINDOW));
        for start in (0..audio.len()).step_by(WINDOW) {
            let mut w = Array2::<f32>::zeros((1, WINDOW));
            let end = (start + WINDOW).min(audio.len());
            for (j, v) in audio[start..end].iter().enumerate() {
                w[[0, j]] = *v;
            }
            out.push(self.step(&w)?[0]);
        }
        self.reset(1);
        Ok(out)
    }

    /// `_silero_probs`: up to 32 streams side by side, each starting a run-in early.
    pub fn probs_batched(&mut self, audio: &[f32]) -> Result<Vec<f32>> {
        let nwin = audio.len().div_ceil(WINDOW);
        let streams = (MAX_STREAMS.min(((nwin * WINDOW) as f64 / SR as f64 / STREAM_S).floor()))
            .max(1.0) as usize;
        let per = nwin.div_ceil(streams);
        let rows: Vec<(usize, usize, usize)> = (0..streams)
            .map(|i| {
                (
                    if i > 0 {
                        (i * per).saturating_sub(WARM_WINDOWS)
                    } else {
                        0
                    },
                    i * per,
                    nwin.min((i + 1) * per),
                )
            })
            .filter(|r| r.2 > r.1)
            .collect();
        let length = rows.iter().map(|r| r.2 - r.0).max().unwrap_or(0);
        let mut buf = Array2::<f32>::zeros((rows.len(), length * WINDOW));
        for (i, &(first, _, own1)) in rows.iter().enumerate() {
            let a = (first * WINDOW).min(audio.len());
            let b = (own1 * WINDOW).min(audio.len());
            for (j, v) in audio[a..b].iter().enumerate() {
                buf[[i, j]] = *v;
            }
        }
        self.reset(rows.len());
        let mut out = Array2::<f32>::zeros((rows.len(), length));
        for k in 0..length {
            let x = buf.slice(s![.., k * WINDOW..(k + 1) * WINDOW]).to_owned();
            let p = self.step(&x)?;
            for (i, v) in p.iter().enumerate() {
                out[[i, k]] = *v;
            }
        }
        let mut probs = vec![0f32; nwin];
        for (i, &(first, own0, own1)) in rows.iter().enumerate() {
            let row = out.index_axis(Axis(0), i);
            probs[own0..own1]
                .copy_from_slice(&row.as_slice().unwrap_or(&[])[own0 - first..own1 - first]);
        }
        self.reset(1);
        Ok(probs)
    }

    /// `_silero_spans(audio, sr)` with the run's `vad_min_silence_ms`, `vad_speech_pad_ms` and
    /// `vad_threshold`: speech as (start, end) samples.
    pub fn spans(
        &mut self,
        audio: &[f32],
        sr: i64,
        min_silence_ms: f64,
        speech_pad_ms: f64,
        threshold: f64,
    ) -> Result<Vec<(i64, i64)>> {
        let opts = Options {
            min_silence_duration_ms: min_silence_ms,
            speech_pad_ms,
            threshold,
            ..Options::default()
        };
        if sr != SR || (audio.len() as f64) < 6.0 * STREAM_S * sr as f64 {
            let (audio, step, sr) = decimate(audio, sr)?;
            let probs = self.probs_one_pass(&audio)?;
            return Ok(timestamps(&probs, sr, &opts, audio.len() as i64, step));
        }
        let probs = self.probs_batched(audio)?;
        Ok(timestamps(&probs, SR, &opts, audio.len() as i64, 1))
    }
}

/// get_speech_timestamps' rates: 16 kHz, 8 kHz, or a multiple of 16 kHz taken down to it.
fn decimate(audio: &[f32], sr: i64) -> Result<(Vec<f32>, i64, i64)> {
    if sr > 16000 && sr % 16000 == 0 {
        let step = (sr / 16000) as usize;
        return Ok((
            audio.iter().step_by(step).copied().collect(),
            step as i64,
            16000,
        ));
    }
    if sr != 8000 && sr != 16000 {
        return Err(crate::MlError(
            "Currently silero VAD models support 8000 and 16000 (or multiply of 16000) sample rates".into(),
        ));
    }
    if sr == 8000 {
        return Err(crate::MlError(
            "8 kHz audio isn't what Fusion gives Silero".into(),
        ));
    }
    Ok((audio.to_vec(), 1, sr))
}

/// get_speech_timestamps_from_probs' settings.
#[derive(Debug, Clone)]
pub struct Options {
    pub threshold: f64,
    pub min_speech_duration_ms: f64,
    pub max_speech_duration_s: f64,
    pub min_silence_duration_ms: f64,
    pub speech_pad_ms: f64,
    pub neg_threshold: Option<f64>,
    pub min_silence_at_max_speech: f64,
    pub use_max_poss_sil_at_max_speech: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            threshold: 0.5,
            min_speech_duration_ms: 250.0,
            max_speech_duration_s: f64::INFINITY,
            min_silence_duration_ms: 100.0,
            speech_pad_ms: 30.0,
            neg_threshold: None,
            min_silence_at_max_speech: 98.0,
            use_max_poss_sil_at_max_speech: true,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Speech {
    start: Option<i64>,
    end: Option<i64>,
}

/// silero's `get_speech_timestamps_from_probs`, in samples.
pub fn timestamps(
    probs: &[f32],
    sr: i64,
    o: &Options,
    audio_length_samples: i64,
    step: i64,
) -> Vec<(i64, i64)> {
    let window = if sr == 16000 { 512i64 } else { 256 };
    let srf = sr as f64;
    let min_speech_samples = srf * o.min_speech_duration_ms / 1000.0;
    let speech_pad_samples = srf * o.speech_pad_ms / 1000.0;
    let max_speech_samples =
        srf * o.max_speech_duration_s - window as f64 - 2.0 * speech_pad_samples;
    let min_silence_samples = srf * o.min_silence_duration_ms / 1000.0;
    let min_silence_samples_at_max_speech = srf * o.min_silence_at_max_speech / 1000.0;
    let threshold = o.threshold;
    let neg_threshold = o.neg_threshold.unwrap_or((threshold - 0.15).max(0.01));
    let mut triggered = false;
    let mut speeches: Vec<Speech> = Vec::new();
    let mut cur = Speech::default();
    let (mut temp_end, mut prev_end, mut next_start) = (0i64, 0i64, 0i64);
    let mut possible_ends: Vec<(i64, i64)> = Vec::new();
    for (i, p) in probs.iter().enumerate() {
        let p = f64::from(*p);
        let cur_sample = window * i as i64;
        if p >= threshold && temp_end != 0 {
            let sil_dur = cur_sample - temp_end;
            if sil_dur as f64 > min_silence_samples_at_max_speech {
                possible_ends.push((temp_end, sil_dur));
            }
            temp_end = 0;
            if next_start < prev_end {
                next_start = cur_sample;
            }
        }
        if p >= threshold && !triggered {
            triggered = true;
            cur.start = Some(cur_sample);
            continue;
        }
        if triggered && ((cur_sample - cur.start.unwrap_or(0)) as f64) > max_speech_samples {
            if o.use_max_poss_sil_at_max_speech && !possible_ends.is_empty() {
                // the longest possible silence in the current speech (the first of equals: Python's max)
                let mut best = possible_ends[0];
                for pe in &possible_ends[1..] {
                    if pe.1 > best.1 {
                        best = *pe;
                    }
                }
                let (pe, dur) = best;
                prev_end = pe;
                cur.end = Some(prev_end);
                speeches.push(cur);
                cur = Speech::default();
                next_start = prev_end + dur;
                if next_start < prev_end + cur_sample {
                    cur.start = Some(next_start);
                } else {
                    triggered = false;
                }
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
                possible_ends.clear();
            } else if prev_end != 0 {
                cur.end = Some(prev_end);
                speeches.push(cur);
                cur = Speech::default();
                if next_start < prev_end {
                    triggered = false;
                } else {
                    cur.start = Some(next_start);
                }
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
                possible_ends.clear();
            } else {
                cur.end = Some(cur_sample);
                speeches.push(cur);
                cur = Speech::default();
                if temp_end != 0 || p < neg_threshold {
                    triggered = false;
                } else {
                    cur.start = Some(cur_sample);
                }
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
                possible_ends.clear();
                continue;
            }
        }
        if p < neg_threshold && triggered {
            if temp_end == 0 {
                temp_end = cur_sample;
            }
            let sil_dur_now = cur_sample - temp_end;
            if !o.use_max_poss_sil_at_max_speech
                && sil_dur_now as f64 > min_silence_samples_at_max_speech
            {
                prev_end = temp_end;
            }
            if (sil_dur_now as f64) < min_silence_samples {
                continue;
            }
            cur.end = Some(temp_end);
            if ((temp_end - cur.start.unwrap_or(0)) as f64) > min_speech_samples {
                speeches.push(cur);
            }
            cur = Speech::default();
            prev_end = 0;
            next_start = 0;
            temp_end = 0;
            triggered = false;
            possible_ends.clear();
            continue;
        }
    }
    if (cur.start.is_some() || cur.end.is_some())
        && ((audio_length_samples - cur.start.unwrap_or(0)) as f64) > min_speech_samples
    {
        cur.end = Some(audio_length_samples);
        speeches.push(cur);
    }
    let n = speeches.len();
    let pad = speech_pad_samples;
    for i in 0..n {
        let start = speeches[i].start.unwrap_or(0);
        if i == 0 {
            speeches[i].start = Some((start as f64 - pad).max(0.0).trunc() as i64);
        }
        let end = speeches[i].end.unwrap_or(0);
        if i != n - 1 {
            let next = speeches[i + 1].start.unwrap_or(0);
            let silence = next - end;
            if (silence as f64) < 2.0 * pad {
                speeches[i].end = Some(end + silence.div_euclid(2));
                speeches[i + 1].start = Some((next - silence.div_euclid(2)).max(0));
            } else {
                speeches[i].end =
                    Some(((end as f64 + pad).min(audio_length_samples as f64)).trunc() as i64);
                speeches[i + 1].start = Some(((next as f64 - pad).max(0.0)).trunc() as i64);
            }
        } else {
            speeches[i].end =
                Some(((end as f64 + pad).min(audio_length_samples as f64)).trunc() as i64);
        }
    }
    speeches
        .into_iter()
        .map(|sp| {
            let (a, b) = (sp.start.unwrap_or(0), sp.end.unwrap_or(0));
            if step > 1 {
                (a * step, b * step)
            } else {
                (a, b)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options {
            min_silence_duration_ms: 500.0,
            speech_pad_ms: 200.0,
            ..Options::default()
        }
    }

    #[test]
    fn silence_has_no_speech() {
        assert!(timestamps(&[0.01; 400], 16000, &opts(), 400 * 512, 1).is_empty());
    }

    #[test]
    fn one_stretch_padded_both_sides() {
        // windows 100..300 speech in 1000 windows
        let mut p = vec![0.0f32; 1000];
        for v in &mut p[100..300] {
            *v = 0.9;
        }
        let got = timestamps(&p, 16000, &opts(), 1000 * 512, 1);
        // speech from window 100; it ends at the first quiet window (300), padded by 3200 samples
        assert_eq!(got, vec![(100 * 512 - 3200, 300 * 512 + 3200)]);
    }

    #[test]
    fn a_short_pause_doesnt_split() {
        let mut p = vec![0.0f32; 1000];
        for v in &mut p[100..300] {
            *v = 0.9;
        }
        for v in &mut p[310..500] {
            *v = 0.9;
        }
        assert_eq!(timestamps(&p, 16000, &opts(), 1000 * 512, 1).len(), 1);
    }

    #[test]
    fn speech_to_the_end_ends_with_the_audio() {
        let mut p = vec![0.0f32; 100];
        for v in &mut p[50..] {
            *v = 0.9;
        }
        let got = timestamps(&p, 16000, &opts(), 100 * 512 - 100, 1);
        assert_eq!(got, vec![(50 * 512 - 3200, 100 * 512 - 100)]);
    }
}
