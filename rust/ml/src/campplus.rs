//! voice.py's CAM++ voiceprints: the Kaldi-compatible 80-bin log fbank WeSpeaker trains CAM++ on
//! (Hamming, 25/10 ms frames, no dither, DC removed, pre-emphasis 0.97), from the kaldi-native-fbank
//! crate, then mean-normalised per clip (as WeSpeaker trains it, and as the original does: sherpa-onnx's
//! own extractor skips this step, so its voiceprints don't match the ones already in a catalogue), and
//! the model (wespeaker_en_voxceleb_CAM++.onnx): clips of the same length together, 32 at a time, each
//! voiceprint L2-normalised.

use std::collections::HashMap;
use std::path::Path;

use kaldi_native_fbank::fbank::{FbankComputer, FbankOptions};
use kaldi_native_fbank::online::{FeatureComputer, OnlineFeature};
use ndarray::Array2;
use ort::session::Session;
use ort::value::Tensor;

use crate::{MlError, Model, Result};

const SR: f32 = 16000.0;
const BINS: usize = 80;

fn options() -> FbankOptions {
    let mut o = FbankOptions::default();
    o.frame_opts.samp_freq = SR;
    o.frame_opts.dither = 0.0;
    o.frame_opts.window_type = "hamming".into();
    o.frame_opts.snip_edges = true;
    o.mel_opts.num_bins = BINS;
    o.mel_opts.low_freq = 20.0;
    o.use_energy = false;
    o
}

/// `voice.fbank(x)`: float [-1, 1] 16 kHz audio to [frames, 80] mean-normalised log mel energies
/// (no frames for less than 25 ms of audio).
pub fn fbank(x: &[f32]) -> Array2<f32> {
    let Ok(computer) = FbankComputer::new(options()) else {
        return Array2::zeros((0, BINS)); // INFALLIBLE: the options above are valid
    };
    let mut online = OnlineFeature::new(FeatureComputer::Fbank(computer));
    let scaled: Vec<f32> = x.iter().map(|v| v * 32768.0).collect();
    online.accept_waveform(SR, &scaled);
    online.input_finished();
    let n = online.num_frames_ready();
    let mut feats = Array2::zeros((n, BINS));
    for (i, mut row) in feats.rows_mut().into_iter().enumerate() {
        if let Some(frame) = online.get_frame(i) {
            row.iter_mut()
                .zip(frame)
                .for_each(|(o, v)| *o = f64::from(*v));
        }
    }
    if n > 0 {
        for mut col in feats.columns_mut() {
            let mean = col.sum() / n as f64;
            col.iter_mut().for_each(|v| *v -= mean);
        }
    }
    feats.mapv(|v| v as f32)
}

/// `voice.Embedder`: CAM++ on a session of its own.
pub struct Embedder {
    session: Session,
    input: String,
    pub dim: usize,
}

impl Embedder {
    pub fn new(model: &Path, threads: usize) -> Result<Embedder> {
        let session = crate::session(Model::File(model), threads)?;
        let input = session
            .inputs()
            .first()
            .map(|i| i.name().to_string())
            .ok_or_else(|| MlError("the voiceprint model has no input".into()))?;
        let dim = session
            .outputs()
            .first()
            .and_then(|o| o.dtype().tensor_shape())
            .and_then(|s| s.last().copied())
            .filter(|d| *d > 0)
            .map_or(192, |d| d as usize);
        Ok(Embedder {
            session,
            input,
            dim,
        })
    }

    /// float32 [-1, 1] 16 kHz clips to L2-normalised voiceprints ([N][dim]; a clip too short for one
    /// frame gets zeros).
    pub fn embed(&mut self, clips: &[&[f32]], batch: usize) -> Result<Vec<Vec<f32>>> {
        let feats: Vec<Array2<f32>> = clips.iter().map(|c| fbank(c)).collect();
        let mut out = vec![vec![0.0f32; self.dim]; feats.len()];
        let mut order: Vec<usize> = Vec::new();
        let mut by_len: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, f) in feats.iter().enumerate() {
            if f.nrows() > 0 {
                let len = f.nrows();
                if !by_len.contains_key(&len) {
                    order.push(len);
                }
                by_len.entry(len).or_default().push(i);
            }
        }
        for len in order {
            let idx = &by_len[&len];
            for part in idx.chunks(batch.max(1)) {
                let mut data = Vec::with_capacity(part.len() * len * BINS);
                for &i in part {
                    data.extend(feats[i].iter().copied());
                }
                let t = Tensor::from_array(([part.len(), len, BINS], data))?;
                let res = self.session.run(ort::inputs![self.input.as_str() => t])?;
                let (shape, e) = res[0].try_extract_tensor::<f32>()?;
                let dim = shape.last().copied().unwrap_or(0).max(0) as usize;
                for (k, &i) in part.iter().enumerate() {
                    let v = &e[k * dim..(k + 1) * dim];
                    let norm = v
                        .iter()
                        .map(|x| f64::from(*x) * f64::from(*x))
                        .sum::<f64>()
                        .sqrt()
                        .max(1e-9);
                    out[i] = v.iter().map(|x| (f64::from(*x) / norm) as f32).collect();
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_normalisation() {
        assert_eq!(fbank(&[0.0; 399]).nrows(), 0);
        let tone: Vec<f32> = (0..16000)
            .map(|i| {
                (0.3 * (2.0 * std::f64::consts::PI * 440.0 * f64::from(i) / 16000.0).sin()) as f32
            })
            .collect();
        let f = fbank(&tone);
        assert_eq!(f.dim(), (98, 80));
        let col0: f32 = f.column(0).sum();
        assert!(col0.abs() < 1e-3, "mean-normalised: {col0}");
    }
}
