//! restore.py's GTCRN denoiser through sherpa-onnx (`OfflineSpeechDenoiser`), which runs the same
//! gtcrn_simple.onnx the original runs, streaming with its caches over a sqrt-Hann STFT (512/256).
//! Its output matches restore._gtcrn to float rounding (correlation 0.99999999 on noisy speech).

use std::path::Path;

use sherpa_onnx::{OfflineSpeechDenoiser, OfflineSpeechDenoiserConfig};

use crate::{MlError, Result};

/// Shorter than one STFT frame: the original gives such audio back as it is.
const N_FFT: usize = 512;
const SR: i32 = 16000;

/// GTCRN, loaded once.
pub struct Gtcrn {
    denoiser: OfflineSpeechDenoiser,
}

impl Gtcrn {
    pub fn new(model: &Path) -> Result<Gtcrn> {
        if !model.is_file() {
            return Err(MlError(format!(
                "the GTCRN model isn't at {}",
                model.display()
            )));
        }
        let mut cfg = OfflineSpeechDenoiserConfig::default();
        cfg.model.gtcrn.model = Some(model.to_string_lossy().into_owned());
        cfg.model.num_threads = 1;
        cfg.model.provider = Some("cpu".into());
        let denoiser = OfflineSpeechDenoiser::create(&cfg)
            .ok_or_else(|| MlError(format!("can't load the GTCRN model {}", model.display())))?;
        Ok(Gtcrn { denoiser })
    }

    /// `_gtcrn(x)`: 16 kHz float audio, denoised (as it is when shorter than one frame).
    pub fn denoise(&mut self, x: &[f32]) -> Result<Vec<f32>> {
        if x.len() < N_FFT {
            return Ok(x.to_vec());
        }
        let out = self.denoiser.run(x, SR);
        if out.sample_rate != SR {
            return Err(MlError(format!(
                "the GTCRN model gave {} Hz audio, not {SR} Hz",
                out.sample_rate
            )));
        }
        let mut y = out.samples;
        y.resize(x.len(), 0.0);
        Ok(y)
    }
}
