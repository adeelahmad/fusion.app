//! inaVAMOS (Voice And Music Open Segmenter, INA), what pytts's music check runs:
//! `Segmenter(device=..., batch_size=...)(audio)` on 16 kHz mono float audio, giving `(label, start,
//! stop)` segments that cover the signal, labelled speech, music, speech+music or other.
//!
//! Two detectors share one encoder (music2vec's CNN and first transformer layer; both repositories
//! publish the same weights, so it runs once): ina-foss/ssl-vad-music2vec reads the feature projection
//! and the layer, ina-foss/ssl-music-detection-music2vec the transformer's input and the layer. The
//! signal goes through 30 s windows that overlap by 2.5 s on each side (each window normalised to zero
//! mean and unit variance; frames are kept from each window's core), every 20 ms frame gets a
//! probability per detector, librosa's binary Viterbi smooths them (self-transition 0.99 for speech,
//! 0.95 for music), and the runs of each combination become the segments.
//!
//! The weights are research-only: [`Segmenter::new`] downloads them into the cache folder it's given
//! the first time (about 62 MB), at the revisions pinned here.

mod classifier;
mod encoder;

use std::path::{Path, PathBuf};

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;

use crate::fetch::{HubFile, hub_file};
use crate::{Error, Result, pystr, viterbi};

/// The rate inaVAMOS works at; pytts gives it audio at this rate.
pub const SAMPLING_RATE: usize = 16000;

/// The label of a stretch where no detector is active.
pub const OTHER_LABEL: &str = "other";

/// A labelled stretch of the signal, in seconds (inaVAMOS's `Segment(label, start, stop)`).
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub label: &'static str,
    pub start: f64,
    pub stop: f64,
}

/// Which encoder output a classifier reads next to the transformer layer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstLayer {
    /// The CNN features' projection.
    Projection,
    /// The transformer's input (after the positional convolution and the layer norm).
    EncoderInput,
}

/// inaVAMOS's `DetectorSpec`, with the files pinned.
struct Spec {
    name: &'static str,
    transition: f64,
    /// The classifier gives the probability of the opposite (the VAD's is of non-speech).
    invert: bool,
    first_layer: FirstLayer,
    classifier_config: HubFile,
    classifier_weights: HubFile,
}

const VAD_REPO: &str = "ina-foss/ssl-vad-music2vec";
const VAD_REVISION: &str = "8460324df94d157fd5fb3124bdf81a1331d25eb3";
const MUSIC_REPO: &str = "ina-foss/ssl-music-detection-music2vec";
const MUSIC_REVISION: &str = "5e900136ce4d103f899228eae4c697a5238c4c7b";

/// One analysis window: its sample range and the frames it covers (as `windows` gives them).
type Window = (usize, usize, usize, usize);

/// The encoder, as the speech repository publishes it (the music one has the same weights, byte for
/// byte; inaVAMOS loads it once, from the first detector's repository).
const ENCODER_CONFIG: HubFile = HubFile {
    repo: VAD_REPO,
    revision: VAD_REVISION,
    path: "pretrained/config.json",
    size: 1648,
    sha256: "76dc639eebf4e13f4092d97a5989da4fd155da6876c2d6920a008099e349cec8",
};
const ENCODER_WEIGHTS: HubFile = HubFile {
    repo: VAD_REPO,
    revision: VAD_REVISION,
    path: "pretrained/model.safetensors",
    size: 60_796_816,
    sha256: "0f326b2c5cc9c8b24fd7a2c4ed1da4e1ba77eef59279ea0e12a1a6043b23a4df",
};
const CLASSIFIER_CONFIG_SHA: &str =
    "54fa848c5f68d9094f87aec274e8d67fc8ff61843d5d5529d3ff058ab778d38f";

/// The detectors in inaVAMOS's order (the timeline's labels join them in this order).
const SPECS: [Spec; 2] = [
    Spec {
        name: "speech",
        transition: 0.99,
        invert: true,
        first_layer: FirstLayer::Projection,
        classifier_config: HubFile {
            repo: VAD_REPO,
            revision: VAD_REVISION,
            path: "classifier/config.json",
            size: 131,
            sha256: CLASSIFIER_CONFIG_SHA,
        },
        classifier_weights: HubFile {
            repo: VAD_REPO,
            revision: VAD_REVISION,
            path: "classifier/model.safetensors",
            size: 858_932,
            sha256: "f298ed2fd26dfae105ae99b7b15a212fa9ff7cd9a1a1308680b67ee7abbef131",
        },
    },
    Spec {
        name: "music",
        transition: 0.95,
        invert: false,
        first_layer: FirstLayer::EncoderInput,
        classifier_config: HubFile {
            repo: MUSIC_REPO,
            revision: MUSIC_REVISION,
            path: "classifier/config.json",
            size: 131,
            sha256: CLASSIFIER_CONFIG_SHA,
        },
        classifier_weights: HubFile {
            repo: MUSIC_REPO,
            revision: MUSIC_REVISION,
            path: "classifier/model.safetensors",
            size: 858_932,
            sha256: "644fb0cc22ee57f520395357e85c9744b01c4c72bef62e12a21537ef892967ce",
        },
    },
];

/// The model files, downloaded into `cache` if they aren't there yet; their local paths in the order
/// encoder config, encoder weights, then each detector's classifier config and weights.
pub fn fetch(cache: &Path, log: &dyn Fn(&str)) -> Result<Vec<PathBuf>> {
    let mut files = vec![ENCODER_CONFIG, ENCODER_WEIGHTS];
    for spec in &SPECS {
        files.push(spec.classifier_config);
        files.push(spec.classifier_weights);
    }
    files.iter().map(|f| hub_file(cache, f, log)).collect()
}

/// Frame-level output for one signal (inaVAMOS's `Result`), detectors in [`Segmenter::detectors`]'
/// order.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// Seconds of audio.
    pub duration: f64,
    /// Seconds per frame (the encoder's stride).
    pub frame_duration: f64,
    /// Each detector's probability of activity per frame, before smoothing.
    pub probabilities: Vec<Vec<f32>>,
    /// Each detector's decision per frame, after smoothing.
    pub decisions: Vec<Vec<bool>>,
}

impl Outcome {
    /// `Result._runs`: (value, start, stop) per run of equal values, in seconds rounded to 6 places,
    /// the last run reaching the end of the audio.
    fn runs<T: Copy + PartialEq>(&self, values: &[T]) -> Vec<(T, f64, f64)> {
        let n = values.len();
        let mut out = Vec::new();
        if n == 0 {
            return out;
        }
        let end = self.duration;
        let mut a = 0;
        while a < n {
            let mut b = a + 1;
            while b < n && values[b] == values[a] {
                b += 1;
            }
            let start = a as f64 * self.frame_duration;
            let stop = if b == n {
                end
            } else {
                b as f64 * self.frame_duration
            };
            out.push((
                values[a],
                pystr::round_to(start, 6),
                pystr::round_to(stop.min(end), 6),
            ));
            a = b;
        }
        out
    }

    /// `Result.timeline()`: the whole signal in segments labelled by the active detectors joined with
    /// "+" (speech, music, speech+music), or "other".
    pub fn timeline(&self) -> Vec<Segment> {
        if self.decisions.is_empty() {
            return Vec::new();
        }
        let frames = self.decisions[0].len();
        let codes: Vec<u32> = (0..frames)
            .map(|f| {
                self.decisions
                    .iter()
                    .enumerate()
                    .map(|(i, d)| u32::from(d.get(f).copied().unwrap_or(false)) << i)
                    .sum()
            })
            .collect();
        let mut timeline: Vec<Segment> = self
            .runs(&codes)
            .into_iter()
            .map(|(code, start, stop)| Segment {
                label: label(code),
                start,
                stop,
            })
            .collect();
        if timeline.is_empty() && self.duration > 0.0 {
            timeline.push(Segment {
                label: OTHER_LABEL,
                start: 0.0,
                stop: self.duration,
            });
        }
        timeline
    }
}

/// The label for a combination of active detectors (bit i: detector i).
fn label(code: u32) -> &'static str {
    match code {
        0 => OTHER_LABEL,
        1 => "speech",
        2 => "music",
        _ => "speech+music",
    }
}

/// The two detectors, loaded and ready (inaVAMOS's `Segmenter`). Load once, call from any thread.
pub struct Segmenter {
    encoder: encoder::Encoder,
    encoder_config: encoder::Config,
    classifiers: Vec<classifier::Classifier>,
    device: Device,
    batch_size: usize,
    window_duration: f64,
    context_duration: f64,
}

impl Segmenter {
    /// The models from `cache` (downloaded there first if they aren't yet), on `device`. `batch_size`
    /// windows run together on Metal; on the CPU they run one at a time (batching buys nothing there and
    /// multiplies the memory a pass takes), with the same results.
    pub fn new(
        cache: &Path,
        device: &Device,
        batch_size: usize,
        log: &dyn Fn(&str),
    ) -> Result<Segmenter> {
        let files = fetch(cache, log)?;
        let read_json = |path: &Path| -> Result<String> {
            std::fs::read_to_string(path)
                .map_err(|e| Error(format!("can't read {}: {e}", path.display())))
        };
        let load = |path: &Path| -> Result<VarBuilder<'static>> {
            let tensors = candle_core::safetensors::load(path, device)
                .map_err(|e| Error(format!("can't read {}: {e}", path.display())))?;
            Ok(VarBuilder::from_tensors(tensors, DType::F32, device))
        };
        let encoder_config: encoder::Config = serde_json::from_str(&read_json(&files[0])?)
            .map_err(|e| {
                Error(format!(
                    "{} isn't an encoder config: {e}",
                    files[0].display()
                ))
            })?;
        encoder_config
            .check()
            .map_err(|e| Error(format!("{} can't be run: {e}", files[0].display())))?;
        let encoder = encoder::Encoder::load(&encoder_config, load(&files[1])?).map_err(|e| {
            Error(format!(
                "{} doesn't fit the encoder: {e}",
                files[1].display()
            ))
        })?;
        let mut classifiers = Vec::with_capacity(SPECS.len());
        for (i, _) in SPECS.iter().enumerate() {
            let (config_path, weights_path) = (&files[2 + 2 * i], &files[3 + 2 * i]);
            let cfg: classifier::Config =
                serde_json::from_str(&read_json(config_path)?).map_err(|e| {
                    Error(format!(
                        "{} isn't a classifier config: {e}",
                        config_path.display()
                    ))
                })?;
            let classifier =
                classifier::Classifier::load(&cfg, load(weights_path)?).map_err(|e| {
                    Error(format!(
                        "{} doesn't fit the classifier: {e}",
                        weights_path.display()
                    ))
                })?;
            classifiers.push(classifier);
        }
        Ok(Segmenter {
            encoder,
            encoder_config,
            classifiers,
            device: device.clone(),
            batch_size: batch_size.max(1),
            window_duration: 30.0,
            context_duration: 2.5,
        })
    }

    /// The detectors' names, in the order of [`Outcome`]'s lists.
    pub fn detectors(&self) -> Vec<&'static str> {
        SPECS.iter().map(|s| s.name).collect()
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// `segmenter(audio)`: 16 kHz mono samples to segments covering them.
    pub fn segment(&self, audio: &[f32]) -> Result<Vec<Segment>> {
        Ok(self.process(audio)?.timeline())
    }

    /// `process_audio(audio)`: the frame probabilities and the smoothed decisions.
    pub fn process(&self, audio: &[f32]) -> Result<Outcome> {
        let hop = self.encoder_config.hop();
        let probabilities = self.frame_probabilities(audio, hop)?;
        let decisions = probabilities
            .iter()
            .zip(&SPECS)
            .map(|(p, spec)| viterbi::viterbi_binary(p, spec.transition))
            .collect();
        Ok(Outcome {
            duration: audio.len() as f64 / SAMPLING_RATE as f64,
            frame_duration: hop as f64 / SAMPLING_RATE as f64,
            probabilities,
            decisions,
        })
    }

    /// `_windows`: (window start, window stop, core start, core stop) in samples, on the stride.
    fn windows(&self, n: usize, hop: usize) -> Vec<(usize, usize, usize, usize)> {
        let steps = |seconds: f64| {
            (seconds * SAMPLING_RATE as f64 / hop as f64).round_ties_even() as usize * hop
        };
        let window = steps(self.window_duration);
        if n <= window {
            return vec![(0, n, 0, n)];
        }
        let context = hop.max(steps(self.context_duration));
        let core = hop.max(window.saturating_sub(2 * context));
        let mut out = Vec::new();
        for a in (0..n).step_by(core) {
            let b = (a + core).min(n);
            let mut w0 = a.saturating_sub(context);
            let mut w1 = w0 + window;
            if w1 > n {
                // the last window keeps its full length by reaching back
                w1 = n;
                w0 = (n - window) / hop * hop;
            }
            out.push((w0, w1, a, b));
        }
        out
    }

    /// `_frame_probabilities`: each detector's probability per frame over the whole signal.
    fn frame_probabilities(&self, audio: &[f32], hop: usize) -> Result<Vec<Vec<f32>>> {
        let frames = if audio.is_empty() {
            0
        } else {
            self.encoder_config.frames(audio.len())
        };
        if frames < 2 {
            // "Audio too short to be processed": no frames, so no segments but "other"
            return Ok(vec![Vec::new(); SPECS.len()]);
        }
        let frames = frames as usize;
        let mut probs = vec![vec![0f32; frames]; SPECS.len()];
        // windows of the same length go together, in order of first appearance
        let mut groups: Vec<(usize, Vec<Window>)> = Vec::new();
        for w in self.windows(audio.len(), hop) {
            let len = w.1 - w.0;
            match groups.iter_mut().find(|(l, _)| *l == len) {
                Some((_, ws)) => ws.push(w),
                None => groups.push((len, vec![w])),
            }
        }
        let batch = if self.device.is_cpu() {
            1
        } else {
            self.batch_size
        };
        for (_, windows) in &groups {
            for chunk in windows.chunks(batch) {
                let rows = chunk
                    .iter()
                    .map(|&(w0, w1, _, _)| normalize(&audio[w0..w1]))
                    .collect::<Vec<_>>();
                let len = rows[0].len();
                let flat: Vec<f32> = rows.into_iter().flatten().collect();
                let input = Tensor::from_vec(flat, (chunk.len(), len), &self.device)?;
                let window_probs = self.classify(&input)?;
                for (d, p) in window_probs.iter().enumerate() {
                    for (row, &(w0, _, a, b)) in chunk.iter().enumerate() {
                        let (first, last) = (a / hop, (b / hop).min(frames));
                        let local = (a - w0) / hop;
                        let got = p
                            .get(row)
                            .and_then(|r| r.get(local..local + last.saturating_sub(first)));
                        let Some(got) = got else {
                            return Err(Error(
                                "a window gave fewer frames than its core needs".into(),
                            ));
                        };
                        probs[d][first..last].copy_from_slice(got);
                    }
                }
            }
        }
        Ok(probs)
    }

    /// A batch of normalised windows to each detector's (window, frame) probabilities.
    fn classify(&self, input: &Tensor) -> Result<Vec<Vec<Vec<f32>>>> {
        let features = self.encoder.forward(input)?;
        let Some(last) = features.hidden.last() else {
            return Err(Error("the encoder has no layers".into()));
        };
        let mut out = Vec::with_capacity(SPECS.len());
        for (spec, classifier) in SPECS.iter().zip(&self.classifiers) {
            let first = match spec.first_layer {
                FirstLayer::Projection => &features.projection,
                FirstLayer::EncoderInput => &features.hidden[0],
            };
            let logits = classifier.forward(first, last)?;
            let mut probs = candle_nn::ops::sigmoid(&logits)?;
            if spec.invert {
                probs = probs.affine(-1.0, 1.0)?;
            }
            out.push(probs.to_dtype(DType::F32)?.to_vec2::<f32>()?);
        }
        Ok(out)
    }
}

/// segmenter.py's `_normalize`: zero mean and unit variance (biased, 1e-7 under the root), as the
/// models' feature extractor does. The mean and variance are summed in f64 and kept as f32, as torch's
/// float32 reductions give them.
fn normalize(x: &[f32]) -> Vec<f32> {
    let n = x.len().max(1) as f64;
    let mean = x.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let mean32 = mean as f32;
    let var = x
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum::<f64>()
        / n;
    let denom = (var as f32 + 1e-7f32).sqrt();
    x.iter().map(|&v| (v - mean32) / denom).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(decisions: Vec<Vec<bool>>, samples: usize) -> Outcome {
        Outcome {
            duration: samples as f64 / SAMPLING_RATE as f64,
            frame_duration: 320.0 / SAMPLING_RATE as f64,
            probabilities: Vec::new(),
            decisions,
        }
    }

    #[test]
    fn the_timeline_joins_the_detectors() {
        let speech = vec![false, true, true, true, false, false];
        let music = vec![false, false, true, true, true, false];
        let got = outcome(vec![speech, music], 2001).timeline();
        let want = [
            ("other", 0.0, 0.02),
            ("speech", 0.02, 0.04),
            ("speech+music", 0.04, 0.08),
            ("music", 0.08, 0.1),
            // 2001 / 16000 = 0.1250625, which Python's round(x, 6) makes 0.125062 (the double is just under)
            ("other", 0.1, 0.125062),
        ];
        assert_eq!(got.len(), want.len());
        for (g, (l, a, b)) in got.iter().zip(want) {
            assert_eq!((g.label, g.start, g.stop), (l, a, b));
        }
        // no frames: one stretch of other, not rounded; nothing at all for no audio
        let short = outcome(vec![Vec::new(), Vec::new()], 1);
        assert_eq!(
            short.timeline(),
            vec![Segment {
                label: "other",
                start: 0.0,
                stop: 6.25e-5
            }]
        );
        assert!(
            outcome(vec![Vec::new(), Vec::new()], 0)
                .timeline()
                .is_empty()
        );
    }

    #[test]
    fn normalising_centres_and_scales() {
        let got = normalize(&[1.0, 3.0]);
        assert!((got[0] + 1.0).abs() < 1e-6 && (got[1] - 1.0).abs() < 1e-6);
        assert_eq!(normalize(&[0.0, 0.0]), vec![0.0, 0.0]);
    }
}
