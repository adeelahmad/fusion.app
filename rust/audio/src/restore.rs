//! restore.py: the restoration steps that work on the samples, run in order on a mono WAV, each keeping
//! the signal sample-aligned. GTCRN runs through fusion-ml (sherpa-onnx, the model the original runs);
//! the PyTorch-only models of the original are cathar's DSP here (the user's choice, 2026-12-02):
//!
//!   gtcrn      GTCRN denoiser (ONNX, streaming; 16 kHz), fusion_ml::gtcrn
//!   isolate    voice isolation (the original: Inworld's isolator)       cathar::voice_isolate
//!   vocals     voice isolation (the original: Demucs' vocal stem)       cathar::voice_isolate
//!   lavasr     bandwidth extension to 48 kHz (the original: LavaSR)    cathar::bandwidth_extend
//!   dereverb   de-reverb (new; only when named): `dereverb[:strength|wpe]`, cathar::dereverb / wpe
//!   declick:cathar, declip:cathar, dehum:cathar   cathar's versions of the ffmpeg repairs
//!   audiosep   AudioSep: no Rust or ONNX version yet, so not in this build
//!
//! Each cathar step runs with cathar-cli's defaults (declick: threshold 10, 64-sample window, AR fill;
//! declip: threshold 0.95, A-SPADE; dereverb: strength 2; dehum: cathar's adaptive notches on the
//! measured mains frequency, 4 harmonics as the ffmpeg step).

use std::path::{Path, PathBuf};

use fusion_config::{PyError, Result};
use fusion_reads::py::s;
use pycompat::{Dict, Py};

use crate::resample::{fit_length, resample};
use crate::sound::{SoundFile, f32_to_pcm16, write_pcm16};
use crate::steps::{DSP_STEPS, parse_steps, split_step, uses_cathar};

pub const GTCRN_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx";

/// Why AudioSep can't run in this build (preflight's one-line reason).
pub const AUDIOSEP_MISSING: &str = "not in this build: AudioSep runs only on PyTorch, and there's no Rust or ONNX version of it yet";

/// `gtcrn_path(cache)`: the GTCRN model, downloaded into `<cache>/models` the first time.
pub fn gtcrn_path(cache: &Path) -> Result<PathBuf> {
    let dest = cache.join("models").join("gtcrn_simple.onnx");
    if !dest.is_file() {
        fusion_reads::logs::warning(&format!("downloading {GTCRN_URL}"));
        // pinned: the release file's size and SHA-256 (fusion-ml `models`)
        fusion_ml::models::get("gtcrn", &dest, 1, &|m: &str| fusion_reads::logs::warning(m))
            .map_err(|e| PyError::new("SetupError", e.0))?;
    }
    Ok(dest)
}

/// What `run_steps` takes besides the files and the steps (the original's arguments, and the measured
/// mains frequency for `dehum:cathar`).
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The device setting (the steps here run on the CPU).
    pub device: String,
    /// Where models are kept (the original's CACHE_DIR).
    pub cache: PathBuf,
    /// A clone of AudioSep (for the error the original gives without one).
    pub audiosep_dir: String,
    /// The measured bandwidth (quality's `bandwidth_hz`), for `lavasr`.
    pub bandwidth_hz: Option<i64>,
    pub threads: usize,
    /// The measured mains frequency (quality's `hum_hz`), for `dehum:cathar`; None: cathar finds it.
    pub hum_hz: Option<f64>,
}

/// A cathar function run with its panics (if any) caught as RuntimeError, so a step can't take the run
/// down with it.
fn guarded(step: &str, f: impl FnOnce() -> Vec<f32> + std::panic::UnwindSafe) -> Result<Vec<f32>> {
    std::panic::catch_unwind(f).map_err(|_| {
        PyError::new(
            "RuntimeError",
            format!("enhance step {step} failed inside cathar"),
        )
    })
}

/// cathar's de-click over blocks: its AR fill copies the whole signal for every click, so a long
/// recording goes through in 64 Ki-sample blocks with 8 Ki of context on each side (far more than the
/// detector's 64-sample window and the fill's context), the middle of each kept.
fn declick_blocks(x: &[f32]) -> Result<Vec<f32>> {
    const BLOCK: usize = 1 << 16;
    const MARGIN: usize = 1 << 13;
    if x.len() <= BLOCK + 2 * MARGIN {
        return guarded("declick:cathar", || {
            cathar::declick_with_method(x, 10.0, 64, cathar::DeclickMethod::Ar)
        });
    }
    let mut out = Vec::with_capacity(x.len());
    let mut start = 0;
    while start < x.len() {
        let end = (start + BLOCK).min(x.len());
        let (a, b) = (start.saturating_sub(MARGIN), (end + MARGIN).min(x.len()));
        let piece = &x[a..b];
        let y = guarded("declick:cathar", || {
            cathar::declick_with_method(piece, 10.0, 64, cathar::DeclickMethod::Ar)
        })?;
        out.extend_from_slice(&y[start - a..end - a]);
        start = end;
    }
    Ok(out)
}

/// `isolate:<window seconds>`: checked as the original checks it (cathar's isolator has no window).
fn check_window(arg: &str) -> Result<()> {
    let a = pycompat::strip(arg);
    if a.is_empty() {
        return Ok(());
    }
    pycompat::float_from_str(a.trim_end_matches('s'))
        .map(|_| ())
        .map_err(|_| {
            PyError::new(
                "ValueError",
                format!("isolate:<window seconds>, got {}", pycompat::str_repr(arg)),
            )
        })
}

/// `run_steps(in_wav, out_wav, steps, ...)`: the steps applied in order to a WAV (made mono); out_wav
/// written as 16-bit PCM at the last step's rate. `{"sample_rate", "seconds", "steps": [applied]}`.
pub fn run_steps(in_wav: &Path, out_wav: &Path, steps: &[String], o: &Options) -> Result<Dict> {
    let mut f = SoundFile::open(in_wav)?;
    let mut sr = f.info.samplerate;
    let ch = usize::from(f.info.channels);
    let data = f.read_f32(-1)?;
    let mut x: Vec<f32> = if ch > 1 {
        data.chunks_exact(ch)
            .map(|frame| {
                let mut acc = 0.0f32;
                for &v in frame {
                    acc += v;
                }
                (f64::from(acc) / ch as f64) as f32
            })
            .collect()
    } else {
        data
    };
    let n_seconds = x.len() as f64 / f64::from(sr);
    let mut done = Vec::new();
    for step in steps {
        let (name, arg) = split_step(step);
        let cathar_dsp = uses_cathar(step);
        match name {
            "gtcrn" => {
                let x16 = resample(&x, sr, 16000)?;
                let model = gtcrn_path(&o.cache)?;
                let mut g = fusion_ml::gtcrn::Gtcrn::new(&model)
                    .map_err(|e| PyError::new("RuntimeError", e.0))?;
                x = g
                    .denoise(&x16)
                    .map_err(|e| PyError::new("RuntimeError", e.0))?;
                sr = 16000;
            }
            "lavasr" => {
                let half = sr / 2;
                let measured = o
                    .bandwidth_hz
                    .filter(|b| *b != 0)
                    .map_or(half, |b| b.clamp(0, i64::from(u32::MAX)) as u32);
                let cutoff = half.min(measured).clamp(2000, 8000);
                let x16 = resample(&x, sr, 16000)?;
                // cathar copies the top of the band it's given upward: give it the band that has sound
                let band = 2 * cutoff;
                let src = if band < 16000 {
                    resample(&x16, 16000, band)?
                } else {
                    x16
                };
                x = guarded(step, || cathar::bandwidth_extend(&src, band, 48000))?;
                sr = 48000;
            }
            "isolate" | "vocals" => {
                if name == "isolate" {
                    check_window(arg)?;
                }
                let rate = sr;
                let input = std::mem::take(&mut x);
                x = guarded(step, || cathar::voice_isolate(&input, rate, None))?;
            }
            "dereverb" => {
                let rate = sr;
                let a = pycompat::lower(pycompat::strip(arg));
                let input = std::mem::take(&mut x);
                x = if a == "wpe" {
                    guarded(step, || cathar::wpe(&input, rate, 15, 3, 3))?
                } else {
                    let strength = if a.is_empty() {
                        2.0
                    } else {
                        pycompat::float_from_str(&a).map_err(|_| {
                            PyError::new(
                                "ValueError",
                                format!(
                                    "dereverb:<strength> or dereverb:wpe, got {}",
                                    pycompat::str_repr(arg)
                                ),
                            )
                        })? as f32
                    };
                    guarded(step, || cathar::dereverb(&input, rate, strength))?
                };
            }
            "audiosep" => {
                if o.audiosep_dir.is_empty() {
                    return Err(PyError::new(
                        "RuntimeError",
                        "audiosep needs audiosep_dir (a clone of github.com/Audio-AGI/AudioSep)",
                    ));
                }
                return Err(PyError::new(
                    "RuntimeError",
                    format!("audiosep: {AUDIOSEP_MISSING}"),
                ));
            }
            "declick" if cathar_dsp => x = declick_blocks(&x)?,
            "declip" if cathar_dsp => {
                let input = std::mem::take(&mut x);
                x = guarded(step, || {
                    cathar::declip_with_method(&input, 0.95, cathar::DeclipMethod::Spade)
                })?;
            }
            "dehum" if cathar_dsp => {
                let (rate, f0) = (sr, o.hum_hz.unwrap_or(0.0) as f32);
                let input = std::mem::take(&mut x);
                x = guarded(step, || cathar::dehum_adaptive(&input, rate, f0, 4))?;
            }
            _ => continue,
        }
        done.push(s(step.as_str()));
    }
    let want = crate::numpy::py_round(n_seconds * f64::from(sr))?.max(0) as usize;
    let mut x = fit_length(&x, want);
    let peak = x.iter().fold(0.0f32, |m, v| {
        if v.abs() > m || v.is_nan() {
            v.abs()
        } else {
            m
        }
    });
    if f64::from(peak) > 0.999 {
        let scale = (0.98 / f64::from(peak)) as f32; // numpy 2: the Python float taken as float32
        for v in &mut x {
            *v *= scale;
        }
    }
    let pcm: Vec<i16> = x.iter().map(|&v| f32_to_pcm16(v)).collect();
    write_pcm16(out_wav, sr, 1, &pcm)?;
    let mut out = Dict::new();
    out.insert(s("sample_rate"), Py::Int(sr.into()));
    out.insert(
        s("seconds"),
        Py::Float(pycompat::round_float(x.len() as f64 / f64::from(sr), 3)),
    );
    out.insert(s("steps"), Py::List(done));
    Ok(out)
}

/// `available()`: which steps that work on the samples can run here (name -> "" when ready, else what's
/// missing), in the original's order, `dereverb` last.
pub fn available() -> Vec<(&'static str, String)> {
    vec![
        ("gtcrn", String::new()),
        ("lavasr", String::new()),
        ("vocals", String::new()),
        ("isolate", String::new()),
        ("audiosep", AUDIOSEP_MISSING.to_string()),
        ("dereverb", String::new()),
    ]
}

/// preflight.py's `explicit_steps(cfg)`: the step names an `enhance` setting names (none for off and
/// auto).
pub fn explicit_steps(enhance: &str) -> Result<Vec<String>> {
    let spec = pycompat::lower(pycompat::strip(if enhance.is_empty() {
        "off"
    } else {
        enhance
    }));
    if matches!(spec.as_str(), "" | "off" | "none" | "auto") {
        return Ok(Vec::new());
    }
    Ok(parse_steps(enhance)?
        .iter()
        .map(|s| split_step(s).0.to_string())
        .collect())
}

/// The restoration part of preflight.py's `check`: `features["restore"]` (each step: "" when it can
/// run here, else why not; `plan_steps` takes the ready ones as `available`), and SystemExit("enhance
/// step <s> can't run: <why>") for a step the `enhance` setting names that can't.
pub fn preflight(enhance: &str) -> Result<Dict> {
    let mut restore = Dict::new();
    for st in DSP_STEPS {
        restore.insert(s(st), s(""));
    }
    for (st, why) in available() {
        restore.insert(s(st), s(why));
    }
    for st in explicit_steps(enhance)? {
        let why = restore.get_str(&st).map(Py::to_str).unwrap_or_default();
        if !why.is_empty() {
            return Err(PyError::exit(format!("enhance step {st} can't run: {why}")));
        }
    }
    Ok(restore)
}

/// The ready steps of a preflight's `features["restore"]` (pipeline.py's `[s for s, why in ...items()
/// if not why]`), for `plan_steps`.
pub fn ready(restore: &Dict) -> Vec<String> {
    restore
        .iter()
        .filter(|(_, why)| !why.truthy())
        .map(|(k, _)| k.to_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_says_why_a_step_cant_run() {
        let r = preflight("auto").unwrap_or_default();
        assert_eq!(
            ready(&r),
            vec![
                "declick", "declip", "dehum", "gtcrn", "lavasr", "vocals", "isolate", "dereverb"
            ]
        );
        let e = preflight("declip, audiosep:speech")
            .err()
            .unwrap_or_else(|| PyError::new("", ""));
        assert_eq!(
            (e.kind, e.message.as_str()),
            (
                "SystemExit",
                format!("enhance step audiosep can't run: {AUDIOSEP_MISSING}").as_str()
            )
        );
        assert!(preflight("bogus").is_err());
        assert_eq!(
            explicit_steps("NR, dereverb:wpe").unwrap_or_default(),
            vec!["gtcrn", "dereverb"]
        );
    }

    #[test]
    fn isolate_windows_are_checked() {
        assert!(check_window("8s").is_ok());
        assert!(check_window(" 4 ").is_ok());
        assert_eq!(
            check_window("abc").err().map(|e| e.message),
            Some("isolate:<window seconds>, got 'abc'".into())
        );
    }
}
