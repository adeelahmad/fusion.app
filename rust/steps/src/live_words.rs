//! What is being said, written as it is said (ADR-179): sound comes in as the microphone gives it, and out come the
//! words of what's finished (final) and of what's still being said (they can change with the next sound).
//!
//! A piece is finished when the speaker rests, or when it gets as long as a model takes at once. Two models can
//! listen: Parakeet (25 European languages, quick on any computer) and the speech model recordings are transcribed
//! with (every language it knows, Punjabi and Urdu among them; slower). Nothing is kept: neither sound nor words.

use std::sync::OnceLock;

use fusion_flow::StepError;
use fusion_ml::parakeet;
use fusion_ml::silero::Vad;
use serde_json::{Value, json};

const RATE: usize = parakeet::RATE as usize;
/// A rest this long finishes a piece.
const REST: usize = RATE * 7 / 10;
/// Sound kept before the first word, so its start isn't lost.
const BEFORE: usize = RATE * 3 / 10;
/// The longest piece; past it, it is finished at its longest rest.
const LONGEST: usize = 24 * RATE;

/// Hears 16 kHz sound in a language (empty: it tells which), with the speech model of the settings: the words and the
/// model's name.
pub type Hearer = fn(&[f32], &str) -> Result<(String, String), String>;
static OWN: OnceLock<Hearer> = OnceLock::new();

/// The app gives its speech model (`fusion`'s start).
pub fn set_hearer(f: Hearer) {
    let _ = OWN.set(f);
}

/// Whether `step` writes down what is said.
pub fn hears(step: &str) -> bool {
    matches!(step, "asr.parakeet" | "asr.whisper")
}

/// One microphone's words.
#[derive(Default)]
pub struct Words {
    /// The sound not finished yet, and where in the whole it starts.
    sound: Vec<f32>,
    from: usize,
    vad: Option<Vad>,
}

fn model(e: impl std::fmt::Display) -> StepError {
    StepError::transient(e.to_string()).with_kind("model")
}

fn at(samples: usize) -> f64 {
    (samples as f64 / RATE as f64 * 100.0).round() / 100.0
}

/// Where a piece that got too long is cut: in its longest rest past the middle, or at its end.
fn cut(speech: &[(usize, usize)], end: usize) -> usize {
    speech
        .windows(2)
        .filter(|w| w[0].1 * 3 > end)
        .max_by_key(|w| w[1].0 - w[0].1)
        .map_or(end, |w| usize::midpoint(w[0].1, w[1].0))
}

impl Words {
    /// The next of the sound (`end`: the last of it): `{final: [{start, end, text}], now: {start, text} or null}`.
    pub fn hear(
        &mut self,
        step: &str,
        params: &Value,
        sound: &[f32],
        end: bool,
    ) -> Result<Value, StepError> {
        self.sound.extend_from_slice(sound);
        // (a model that keeps failing, or is still downloading, isn't owed more than a minute)
        self.forget(self.sound.len().saturating_sub(60 * RATE));
        let mut done = Vec::new();
        let mut now = Value::Null;
        let mut name = String::new();
        let mut write = |x: &[f32]| -> Result<String, StepError> {
            let (text, by) = if step == "asr.parakeet" {
                let cache = fusion_pipeline::work::cache_dir();
                let heard = parakeet::hear(&cache, &[x]).map_err(model)?.pop();
                (
                    heard.unwrap_or_default().text,
                    parakeet::MODEL_NAME.to_string(),
                )
            } else {
                let own = OWN
                    .get()
                    .ok_or_else(|| model("the speech model can't run here"))?;
                own(x, params["language"].as_str().unwrap_or_default().trim()).map_err(model)?
            };
            name = by;
            Ok(text.trim().to_string())
        };
        loop {
            let speech = self.speech()?;
            let Some(&(first, _)) = speech.first() else {
                // (a word may be starting)
                self.forget(self.sound.len().saturating_sub(BEFORE));
                break;
            };
            let last = speech.last().map_or(first, |s| s.1);
            let len = self.sound.len();
            let (to, over) = if len - first > LONGEST {
                let near: Vec<(usize, usize)> = speech
                    .iter()
                    .copied()
                    .take_while(|s| s.1 <= first + LONGEST)
                    .collect();
                (cut(&near, (first + LONGEST).min(len)), true)
            } else {
                (last.min(len), end || len - last.min(len) >= REST)
            };
            let start = first.saturating_sub(BEFORE);
            if over {
                let stop = (to + BEFORE).min(len);
                let text = write(&self.sound[start..stop])?;
                if !text.is_empty() {
                    done.push(json!({"start": at(self.from + first), "end": at(self.from + to), "text": text}));
                }
                self.forget(to.max(1));
                if to < len && len - to > REST {
                    continue;
                }
            } else if params["interim"] != false && to - first > RATE / 4 {
                let text = write(&self.sound[start..])?;
                if !text.is_empty() {
                    now = json!({"start": at(self.from + first), "text": text});
                }
            }
            break;
        }
        Ok(json!({"items": [], "words": "", "final": done, "now": now, "model": name}))
    }

    fn forget(&mut self, samples: usize) {
        self.sound.drain(..samples.min(self.sound.len()));
        self.from += samples;
    }

    /// Where there is speech in what isn't finished.
    fn speech(&mut self) -> Result<Vec<(usize, usize)>, StepError> {
        if self.sound.len() < RATE / 10 {
            return Ok(Vec::new());
        }
        if self.vad.is_none() {
            self.vad = Some(Vad::new().map_err(model)?);
        }
        let Some(vad) = &mut self.vad else {
            return Ok(Vec::new());
        };
        let spans = vad
            .spans(&self.sound, RATE as i64, 200.0, 30.0, 0.5)
            .map_err(model)?;
        Ok(spans
            .into_iter()
            .map(|(a, b)| (a.max(0) as usize, b.max(0) as usize))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_piece_is_cut_where_the_speaker_rests() {
        let s = |a: usize, b: usize| (a * RATE, b * RATE);
        assert_eq!(
            cut(&[s(0, 5), s(8, 12), s(13, 22)], 24 * RATE),
            12 * RATE + RATE / 2
        );
        assert_eq!(cut(&[s(0, 24)], 24 * RATE), 24 * RATE);
    }

    /// With Parakeet in `FUSION_CACHE`, and `FUSION_MEDIAPIPE_DIR`: a recording given half a second at a time comes out as
    /// words that grow, then as a finished line.
    #[test]
    fn words_grow_and_finish() {
        let (Some(_), Some(dir)) = (
            std::env::var_os("FUSION_CACHE")
                .filter(|_| parakeet::here(&fusion_pipeline::work::cache_dir())),
            std::env::var_os("FUSION_MEDIAPIPE_DIR"),
        ) else {
            return;
        };
        let wav = std::fs::read(std::path::Path::new(&dir).join("pics/speech_16000_hz_mono.wav"))
            .unwrap();
        let mut x: Vec<f32> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        x.extend(vec![0.0; RATE]);
        let mut w = Words::default();
        let (mut finals, mut grew) = (Vec::new(), Vec::new());
        for part in x.chunks(RATE / 2) {
            let v = w.hear("asr.parakeet", &json!({}), part, false).unwrap();
            if let Some(t) = v["now"]["text"].as_str() {
                grew.push(t.to_string());
            }
            finals.extend(v["final"].as_array().unwrap().clone());
        }
        println!("{grew:#?}\n{finals:#?}");
        assert!(grew.len() > 2 && !finals.is_empty());
        assert!(w.sound.len() < RATE);
    }
}
