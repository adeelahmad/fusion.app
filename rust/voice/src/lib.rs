//! fusion-voice: what voice chat needs from the system (ADR-131).
//!
//! - [`wav`]: 16-bit PCM WAV in (what the web app records) and out (what it plays);
//! - [`speech`]: the system's own speech synthesizer. On macOS that is AVSpeechSynthesizer, the engine `say`
//!   speaks with, called in-process; when it gives nothing back, `/usr/bin/say` writes the file instead.
//!   Elsewhere there is none here, and the web app speaks with the browser's own voices;
//! - [`settings`]: the owner's voice settings (`voice.json` in Fusion's home);
//! - [`speakable`]: an answer's Markdown turned into what is worth saying aloud.
//!
//! Speech to text is the pipeline's built-in whisper.cpp; the app joins the two (`rust/app/src/voice.rs`).

pub mod settings;
pub mod speech;
pub mod wav;

mod text;

pub use settings::{Mode, VoiceSettings};
pub use speech::{Voice, available, speak, voices};
pub use text::speakable;
