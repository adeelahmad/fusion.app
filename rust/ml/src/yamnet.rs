//! What is heard in a second of sound, of 521 kinds (Google's YAMNet through [`litert`](crate::litert), ADR-135).
//!
//! The kinds name sounds. YAMNet tells a man's voice from a child's, and laughing from crying; those are never passed
//! on: every way of speaking is `Speech`, every way of singing `Singing`, and what a voice gives away of how someone
//! feels is left out (Fusion's rule 6).

use crate::Result;
use crate::vision;

/// The samples a second it hears.
pub const RATE: u32 = 16_000;
/// The samples of one hearing (0.975 seconds).
pub const WINDOW: usize = 15_600;
/// The name its results are stored under.
pub const MODEL_NAME: &str = "yamnet";

/// The kinds, one a line, in the model's order.
const LABELS: &str = include_str!("../data/yamnet-labels.txt");

/// What a kind is passed on as: itself, `Speech` or `Singing` for what says whose voice it is, None for what says how
/// someone feels.
fn told(label: &'static str) -> Option<&'static str> {
    match label {
        "Child speech, kid speaking" | "Babbling" | "Children playing" => Some("Speech"),
        "Child singing" => Some("Singing"),
        "Children shouting" => Some("Shout"),
        "Laughter"
        | "Baby laughter"
        | "Giggle"
        | "Snicker"
        | "Belly laugh"
        | "Chuckle, chortle"
        | "Crying, sobbing"
        | "Baby cry, infant cry"
        | "Whimper"
        | "Wail, moan"
        | "Sigh"
        | "Groan"
        | "Screaming" => None,
        _ => Some(label),
    }
}

/// The sounds in up to [`WINDOW`] samples (the rest silence) at least `at` sure, the surest first, at most `most`.
pub fn classify(x: &[f32], at: f32, most: usize) -> Result<Vec<(&'static str, f32)>> {
    let mut heard = x[..x.len().min(WINDOW)].to_vec();
    heard.resize(WINDOW, 0.0);
    let out = vision::run("mp-yamnet", vec![(String::new(), vec![WINDOW], heard)])?;
    let scores = out
        .first()
        .map(|(_, _, v)| v.as_slice())
        .unwrap_or_default();
    Ok(pick(scores, at, most))
}

fn pick(scores: &[f32], at: f32, most: usize) -> Vec<(&'static str, f32)> {
    let mut all: Vec<(&'static str, f32)> = Vec::new();
    for (label, s) in LABELS.lines().zip(scores).filter(|(_, s)| **s >= at) {
        let Some(label) = told(label) else { continue };
        match all.iter_mut().find(|(l, _)| *l == label) {
            Some((_, best)) => *best = best.max(*s),
            None => all.push((label, *s)),
        }
    }
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.truncate(most);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_is_a_voice_and_nothing_more() {
        let of = |names: &[(&str, f32)]| {
            let scores: Vec<f32> = LABELS
                .lines()
                .map(|l| names.iter().find(|n| n.0 == l).map_or(0.0, |n| n.1))
                .collect();
            assert_eq!(scores.len(), 521);
            pick(&scores, 0.2, 3)
        };
        let heard = of(&[
            ("Child speech, kid speaking", 0.9),
            ("Speech", 0.7),
            ("Laughter", 0.8),
            ("Dog", 0.5),
        ]);
        assert_eq!(heard, [("Speech", 0.9), ("Dog", 0.5)]);
        assert!(of(&[("Baby cry, infant cry", 1.0)]).is_empty());
    }

    /// With `FUSION_MEDIAPIPE_DIR` holding the model: a second of someone speaking, from
    /// `FUSION_SPEECH_WAV` (16 kHz, 16 bits), is heard as speech.
    #[test]
    fn someone_speaking_is_speech() {
        let (Some(dir), Some(wav)) = (
            std::env::var_os("FUSION_MEDIAPIPE_DIR"),
            std::env::var_os("FUSION_SPEECH_WAV"),
        ) else {
            return;
        };
        crate::vision::set_models_dir(dir.into());
        let x: Vec<f32> = std::fs::read(wav).unwrap()[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        let heard = classify(&x[..WINDOW], 0.3, 3).unwrap();
        assert_eq!(heard[0].0, "Speech", "{heard:?}");
    }
}
