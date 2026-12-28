//! fusion-voice: what voice chat needs from the system (ADR-131).
//!
//! - [`wav`]: 16-bit PCM WAV in (what the web app records) and out (what it plays);
//! - [`speech`]: the system's own speech synthesizer. On macOS that is AVSpeechSynthesizer, the engine `say`
//!   speaks with, called in-process; when it gives nothing back, `/usr/bin/say` writes the file instead.
//!   Elsewhere there is none here, and the web app speaks with the browser's own voices;
//! - [`settings`]: the owner's voice settings (`voice.json` in Fusion's home);
//! - [`apple`]: Apple's on-device speech recognition on macOS 26 and later (ADR-155);
//! - [`turn`]: one thing being said, heard while it's said, by Apple's or by Fusion's own model;
//! - [`pick`]: a voice that can read a text's alphabet;
//! - [`speakable`]: an answer's Markdown turned into what is worth saying aloud.
//!
//! Fusion's own speech to text is the pipeline's; the app joins them (`rust/app/src/voice.rs`).

pub mod apple;
pub mod pick;
pub mod settings;
pub mod speech;
pub mod turn;
pub mod wav;

mod text;

pub use settings::{Mode, VoiceSettings};
pub use speech::{Voice, available, speak, voices};
pub use text::speakable;
