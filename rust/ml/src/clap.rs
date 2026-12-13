//! What a sound is, as CLAP hears it (ADR-088): LAION's CLAP (HTSAT, unfused; Apache-2.0), quantized, on ONNX
//! Runtime. One vector per 10 seconds of sound that words can be compared with ("a dog barking", "applause",
//! "rain on a window"), for search by words, sounds like this one, and zero-shot sound tags.
//!
//! - `clap-audio` (34 MB) and `clap-text` (127 MB) with `clap-tokenizer` (RoBERTa's word list) download into the
//!   models folder ([`crate::vision::set_models_dir`]) the first time they run, pinned by size and SHA-256
//!   (`models.rs`).
//! - [`features`] is transformers' `ClapFeatureExtractor` for this model (`truncation: rand_trunc`, `padding:
//!   repeatpad`), ported: 48 kHz mono, a periodic Hann window of 1024, hop 480, the power spectrum through 64 Slaney
//!   mel filters (50 Hz to 14 kHz), in dB. Ten seconds give 1001 frames. A longer sound is cut into windows by the
//!   caller ([`windows`]), never cut at random as the original does, so the same file always gives the same vectors.

use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;
use realfft::RealFftPlanner;

use crate::{MlError, Model, Result};

/// The audio model's id (`models.rs`).
pub const AUDIO: &str = "clap-audio";
/// The text model's id.
pub const TEXT: &str = "clap-text";
/// Its word list's id.
pub const TOKENIZER: &str = "clap-tokenizer";
/// The name vectors are stored under (another model's vectors are never compared with them).
pub const MODEL_NAME: &str = "clap-htsat-unfused-q";
/// The sample rate CLAP hears at.
pub const RATE: u32 = 48_000;
/// One window: 10 seconds.
pub const WINDOW_SECONDS: f64 = 10.0;
/// Samples in a window.
pub const WINDOW: usize = 480_000;
/// The vector's length.
pub const DIM: usize = 512;

const N_FFT: usize = 1024;
const HOP: usize = 480;
const BINS: usize = N_FFT / 2 + 1;
const MELS: usize = 64;
const F_MIN: f64 = 50.0;
const F_MAX: f64 = 14_000.0;

fn hz_to_mel(f: f64) -> f64 {
    // Slaney's scale: linear below 1 kHz, logarithmic above
    let step = 6.4f64.ln() / 27.0;
    if f >= 1000.0 {
        15.0 + (f.max(1e-10) / 1000.0).ln() / step
    } else {
        3.0 * f / 200.0
    }
}

fn mel_to_hz(m: f64) -> f64 {
    let step = 6.4f64.ln() / 27.0;
    if m >= 15.0 {
        1000.0 * (step * (m - 15.0)).exp()
    } else {
        200.0 * m / 3.0
    }
}

/// The mel filter bank, `BINS` rows of `MELS` (transformers' `mel_filter_bank`, Slaney's scale and norm).
pub fn mel_filters() -> &'static [f64] {
    static F: OnceLock<Vec<f64>> = OnceLock::new();
    F.get_or_init(|| {
        let (lo, hi) = (hz_to_mel(F_MIN), hz_to_mel(F_MAX));
        let edges: Vec<f64> = (0..MELS + 2)
            .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (MELS + 1) as f64))
            .collect();
        let nyquist = f64::from(RATE / 2);
        let mut out = vec![0.0; BINS * MELS];
        for k in 0..BINS {
            let f = nyquist * k as f64 / (BINS - 1) as f64;
            for m in 0..MELS {
                let down = (f - edges[m]) / (edges[m + 1] - edges[m]);
                let up = (edges[m + 2] - f) / (edges[m + 2] - edges[m + 1]);
                let enorm = 2.0 / (edges[m + 2] - edges[m]);
                out[k * MELS + m] = down.min(up).max(0.0) * enorm;
            }
        }
        out
    })
}

/// One window of 48 kHz mono sound as CLAP takes it: `[1001 × 64]` frames of log-mel (dB), row by row. Longer than
/// 10 seconds: the first 10. Shorter: repeated to fill them, then zeros (`repeatpad`). Empty: silence.
pub fn features(x: &[f32]) -> Vec<f32> {
    let mut w: Vec<f64> = Vec::with_capacity(WINDOW);
    if x.is_empty() {
        w.resize(WINDOW, 0.0);
    } else if x.len() >= WINDOW {
        w.extend(x[..WINDOW].iter().map(|v| f64::from(*v)));
    } else {
        for _ in 0..WINDOW / x.len() {
            w.extend(x.iter().map(|v| f64::from(*v)));
        }
        w.resize(WINDOW, 0.0);
    }
    // centred frames: the window reflected by half a frame at each end
    let half = N_FFT / 2;
    let mut padded = Vec::with_capacity(WINDOW + N_FFT);
    padded.extend((1..=half).rev().map(|i| w[i]));
    padded.extend_from_slice(&w);
    padded.extend((0..half).map(|i| w[WINDOW - 2 - i]));
    let frames = 1 + (padded.len() - N_FFT) / HOP;
    let hann: Vec<f64> = (0..N_FFT)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N_FFT as f64).cos())
        .collect();
    let filters = mel_filters();
    let mut planner = RealFftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(N_FFT);
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut power = vec![0.0f64; BINS];
    let mut out = Vec::with_capacity(frames * MELS);
    for f in 0..frames {
        let start = f * HOP;
        for (i, v) in input.iter_mut().enumerate() {
            *v = padded[start + i] * hann[i];
        }
        if fft.process(&mut input, &mut spectrum).is_err() {
            out.extend(std::iter::repeat_n(-100.0f32, MELS));
            continue;
        }
        for (p, c) in power.iter_mut().zip(&spectrum) {
            *p = c.norm_sqr();
        }
        for m in 0..MELS {
            let e: f64 = (0..BINS).map(|k| power[k] * filters[k * MELS + m]).sum();
            out.push((10.0 * e.max(1e-10).log10()) as f32);
        }
    }
    out
}

/// The starts (in samples) of the windows a sound of `len` samples at 48 kHz is cut into, one every `every` seconds
/// (10: back to back); a last window shorter than a second is left out unless it is the only one.
pub fn windows(len: usize, every: f64) -> Vec<usize> {
    let step = ((every.max(1.0)) * f64::from(RATE)) as usize;
    let mut out = vec![0];
    let mut s = step;
    while s + RATE as usize <= len {
        out.push(s);
        s += step;
    }
    out
}

/// The loaded sessions, by model id.
type Sessions = Mutex<std::collections::HashMap<&'static str, Arc<Mutex<Session>>>>;

fn sessions() -> &'static Sessions {
    static S: OnceLock<Sessions> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn load(id: &'static str) -> Result<Arc<Mutex<Session>>> {
    let mut all = sessions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = all.get(id) {
        return Ok(s.clone());
    }
    let path = crate::vision::downloaded(id)?;
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(4);
    let s = Arc::new(Mutex::new(crate::session(Model::File(&path), threads)?));
    all.insert(id, s.clone());
    Ok(s)
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in &mut v {
            *x /= n;
        }
    }
    v
}

/// The sound's CLAP vector, unit length, for one window of 48 kHz mono samples (see [`features`]).
pub fn embed_audio(x: &[f32]) -> Result<Vec<f32>> {
    let feats = features(x);
    let frames = feats.len() / MELS;
    let shared = load(AUDIO)?;
    let mut session = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let res = session.run(vec![(
        "input_features".to_string(),
        Tensor::from_array(([1usize, 1, frames, MELS], feats))?.into_dyn(),
    )])?;
    let v = match res.get("audio_embeds") {
        Some(v) => v,
        None => &res[0],
    };
    let (_, data) = v.try_extract_tensor::<f32>()?;
    if data.len() != DIM {
        return Err(MlError(format!(
            "CLAP gave {} numbers, not {DIM}",
            data.len()
        )));
    }
    Ok(unit(data.to_vec()))
}

/// Texts' CLAP vectors, unit length (one each).
pub fn embed_texts(texts: &[String]) -> Result<Vec<Vec<f32>>> {
    let tok = crate::vision::tokenizer(TOKENIZER, 77, false)?;
    let shared = load(TEXT)?;
    let mut session = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let enc = tok
            .encode(text.as_str(), true)
            .map_err(|e| MlError(format!("CLAP's word list: {e}")))?;
        let ids: Vec<i64> = enc.get_ids().iter().map(|&x| i64::from(x)).collect();
        let shape = [1usize, ids.len()];
        let res = session.run(vec![(
            "input_ids".to_string(),
            Tensor::from_array((shape, ids))?.into_dyn(),
        )])?;
        let v = match res.get("text_embeds") {
            Some(v) => v,
            None => &res[0],
        };
        let (_, data) = v.try_extract_tensor::<f32>()?;
        out.push(unit(data.to_vec()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_seconds_make_1001_frames_of_64() {
        let tone: Vec<f32> = (0..WINDOW)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin() * 0.5)
            .collect();
        let f = features(&tone);
        assert_eq!(f.len(), 1001 * 64);
        // a 1 kHz tone is loudest in the mel band holding 1 kHz, on a middle frame
        let mid = &f[500 * 64..501 * 64];
        let best = mid
            .iter()
            .enumerate()
            .fold((0, f32::MIN), |a, (i, &v)| if v > a.1 { (i, v) } else { a })
            .0;
        let band = |m: usize| {
            let (lo, hi) = (hz_to_mel(F_MIN), hz_to_mel(F_MAX));
            mel_to_hz(lo + (hi - lo) * m as f64 / (MELS + 1) as f64)
        };
        assert!(band(best) < 1000.0 && band(best + 2) > 1000.0, "{best}");
        // silence is the floor
        assert!(features(&[]).iter().all(|v| (*v + 100.0).abs() < 1e-3));
    }

    #[test]
    fn a_short_sound_is_repeated_and_the_slaney_scale_turns_at_1khz() {
        let one = vec![0.25f32; 100_000];
        let f = features(&one);
        assert_eq!(f.len(), 1001 * 64);
        assert!((hz_to_mel(1000.0) - 15.0).abs() < 1e-9);
        assert!((mel_to_hz(hz_to_mel(5000.0)) - 5000.0).abs() < 1e-6);
        assert_eq!(windows(WINDOW * 2 + 1000, 10.0), vec![0, WINDOW]);
        assert_eq!(windows(30_000, 10.0), vec![0]);
        assert_eq!(
            windows(WINDOW * 2 + RATE as usize, 10.0),
            vec![0, WINDOW, 2 * WINDOW]
        );
    }

    /// CLAP from a folder that already holds it (`FUSION_CLAP_DIR`), on a WAV there (`dog_barking.wav`, transformers.js'
    /// sample): "a dog barking" is the closest of a few sounds.
    #[test]
    fn clap_hears_a_dog() {
        let Some(dir) = std::env::var_os("FUSION_CLAP_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        crate::vision::set_models_dir(dir.clone());
        let Ok(bytes) = std::fs::read(dir.join("dog_barking.wav")) else {
            return;
        };
        // 16-bit PCM WAV, 44.1 kHz mono: its samples after the 44-byte header, nearest-resampled to 48 kHz
        let pcm: Vec<f32> = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
            .collect();
        let x: Vec<f32> = (0..pcm.len() * 48_000 / 44_100)
            .map(|i| pcm[(i * 44_100 / 48_000).min(pcm.len() - 1)])
            .collect();
        let v = embed_audio(&x).unwrap();
        let words = embed_texts(&[
            "a dog barking".into(),
            "music".into(),
            "people talking".into(),
            "rain".into(),
        ])
        .unwrap();
        let cos: Vec<f32> = words
            .iter()
            .map(|w| w.iter().zip(&v).map(|(a, b)| a * b).sum())
            .collect();
        assert!(cos[1..].iter().all(|c| *c < cos[0]), "{cos:?}");
    }
}
