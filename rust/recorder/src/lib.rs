//! Fusion's recorder (ADR-158): several cameras, microphones, screens and windows, and the computer's own sound, all at
//! once, started and stopped together.
//!
//! - [`source`]: what can be recorded here, and one source running ([`source::Backend`]): a Mac's own way
//!   (`source/mac.rs`: AVFoundation and ScreenCaptureKit), ffmpeg's anywhere else (`source/ffmpeg.rs`).
//! - [`sound`]: sound as it comes, and each device's clock put right.
//! - [`take`]: one recording while it goes: a folder with a file for each track, saved as it goes.
//! - [`finish`]: the tracks put together as one ordinary MP4 (or M4A) once it stops, or after a crash.
//! - [`check`]: whether the disk and the computer can keep up, before it starts.
//! - [`tracks`]: a finished recording's tracks, for its page.
//! - [`recorder`]: all of it behind one door, for the app's routes.
//!
//! Nothing here starts by itself: only [`recorder::Recorder::start`] records, and only [`recorder::Recorder::look`]
//! turns a camera or a microphone on to show it.

pub mod check;
pub mod finish;
pub mod recorder;
pub mod sound;
pub mod source;
pub mod take;
pub mod tracks;

pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Seconds since 1970.
pub(crate) fn wall() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}
