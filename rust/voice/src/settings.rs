//! The owner's voice settings, kept as `voice.json` in Fusion's home.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE: &str = "voice.json";

/// How the microphone is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Hold the button (or Space) while speaking; let go to send.
    #[default]
    PushToTalk,
    /// Fusion listens; a pause ends what you said and sends it; speaking over a reply stops it.
    HandsFree,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    /// The system voice replies are spoken in (its identifier); empty: the system's default for the language.
    pub voice: String,
    /// How fast replies are spoken: 1 is the voice's own pace, 0.5 to 2.
    pub rate: f32,
    pub mode: Mode,
    /// Speak each answer aloud when the question was asked by voice.
    pub speak_replies: bool,
    /// The language you speak (whisper's code, such as en or ur); empty or "auto": the transcription setting.
    pub language: String,
    /// Where replies are spoken: "fusion" (this computer's system voices, through Fusion) or "browser" (the
    /// browser's own voices, for when Fusion runs elsewhere) or "kokoro" (Fusion's own voices, made on
    /// the computer Fusion runs on).
    pub engine: String,
    /// Who hears you: "auto" (Apple's on-device recognition for the languages it knows, on a Mac that has it, else
    /// Fusion's own speech model) or "fusion" (always Fusion's own).
    pub hearing: String,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        VoiceSettings {
            voice: String::new(),
            rate: 1.0,
            mode: Mode::PushToTalk,
            speak_replies: true,
            language: String::new(),
            engine: "fusion".into(),
            hearing: "auto".into(),
        }
    }
}

impl VoiceSettings {
    /// Values brought into range (a hand-edited file can't make speech silent or absurdly fast).
    pub fn clean(mut self) -> Self {
        if !self.rate.is_finite() {
            self.rate = 1.0;
        }
        self.rate = self.rate.clamp(0.5, 2.0);
        self.voice = self.voice.trim().chars().take(300).collect();
        self.language = self.language.trim().chars().take(20).collect();
        if self.engine != "browser" && self.engine != "kokoro" {
            self.engine = "fusion".into();
        }
        if self.hearing != "fusion" {
            self.hearing = "auto".into();
        }
        self
    }
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The saved settings, else the defaults.
pub fn load(home: &Path) -> VoiceSettings {
    std::fs::read(path(home))
        .ok()
        .and_then(|b| serde_json::from_slice::<VoiceSettings>(&b).ok())
        .unwrap_or_default()
        .clean()
}

pub fn save(home: &Path, s: &VoiceSettings) -> std::io::Result<()> {
    let text = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    let tmp = home.join(format!("{FILE}.part"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path(home))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_bad_values_are_brought_into_range() {
        let home = std::env::current_dir()
            .unwrap_or_default()
            .join("target")
            .join("voice-test-home");
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::remove_file(path(&home));
        assert_eq!(load(&home), VoiceSettings::default());
        let s = VoiceSettings {
            voice: "com.apple.voice.compact.en-GB.Daniel".into(),
            rate: 7.0,
            mode: Mode::HandsFree,
            ..VoiceSettings::default()
        }
        .clean();
        assert_eq!(s.rate, 2.0);
        assert!(save(&home, &s).is_ok());
        assert_eq!(load(&home), s);
        let raw = std::fs::read_to_string(path(&home)).unwrap_or_default();
        assert!(raw.contains("\"hands-free\""));
        let _ = std::fs::write(path(&home), "{not json");
        assert_eq!(load(&home), VoiceSettings::default());
    }
}
