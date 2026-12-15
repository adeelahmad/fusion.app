//! The system's own speech synthesizer: text to a WAV file.
//!
//! macOS: AVSpeechSynthesizer (the engine `say` uses, with every voice installed in System Settings ›
//! Accessibility › Spoken Content), its audio written to buffers in-process. If it gives nothing back in time
//! (some voices or sandboxed processes don't), `/usr/bin/say` writes the file instead. Other systems have none
//! here: [`available`] is false and the web app uses the browser's voices.

use std::path::Path;

use serde::Serialize;

/// A system voice.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Voice {
    /// What to pass back to [`speak`].
    pub id: String,
    pub name: String,
    /// BCP-47, such as en-GB.
    pub language: String,
    /// "default", "enhanced" or "premium" (bigger downloads sound better).
    pub quality: String,
}

/// Whether this system speaks through Fusion (else the browser's voices are used).
pub fn available() -> bool {
    cfg!(target_os = "macos")
}

/// The voices installed, sorted by language then name.
pub fn voices() -> Vec<Voice> {
    let mut v = imp::voices();
    v.sort_by(|a, b| (&a.language, &a.name).cmp(&(&b.language, &b.name)));
    v
}

/// `text` spoken by `voice` (an id from [`voices`]; empty: the system's default) at `rate` (1 = the voice's
/// pace, 0.5 to 2), as a 16-bit mono WAV file. `scratch` is a folder of Fusion's own for `say`'s file.
pub fn speak(text: &str, voice: &str, rate: f32, scratch: &Path) -> Result<Vec<u8>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("There's nothing to say.".into());
    }
    let rate = if rate.is_finite() {
        rate.clamp(0.5, 2.0)
    } else {
        1.0
    };
    imp::speak(text, voice, rate, scratch)
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::Voice;
    use std::path::Path;

    pub fn voices() -> Vec<Voice> {
        Vec::new()
    }

    pub fn speak(_: &str, _: &str, _: f32, _: &Path) -> Result<Vec<u8>, String> {
        Err("This computer has no speech synthesizer Fusion can use: replies are spoken by the browser.".into())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Voice;
    use std::path::Path;
    use std::ptr::NonNull;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2_avf_audio::{
        AVAudioBuffer, AVAudioCommonFormat, AVAudioPCMBuffer, AVSpeechSynthesisVoice,
        AVSpeechSynthesisVoiceQuality, AVSpeechSynthesizer, AVSpeechUtterance,
        AVSpeechUtteranceDefaultSpeechRate, AVSpeechUtteranceMaximumSpeechRate,
        AVSpeechUtteranceMinimumSpeechRate,
    };
    use objc2_foundation::{NSDate, NSRunLoop, NSString};

    /// How long the first buffer may take before `say` is used instead.
    const FIRST: Duration = Duration::from_secs(3);
    /// The in-process synthesizer gave nothing once: this process goes straight to `say` from then on (on a Mac the
    /// buffers can be held for a main run loop the server doesn't turn; seen on macOS 26 from a command-line process).
    static NATIVE_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The longest a reply may take to synthesize.
    const ALL: Duration = Duration::from_secs(120);

    pub fn voices() -> Vec<Voice> {
        // SAFETY: class methods and getters with no preconditions; the array and its voices are retained.
        let list = unsafe { AVSpeechSynthesisVoice::speechVoices() };
        list.iter()
            .map(|v| {
                // SAFETY: plain getters on a live voice object.
                let (id, name, language, q) =
                    unsafe { (v.identifier(), v.name(), v.language(), v.quality()) };
                Voice {
                    id: id.to_string(),
                    name: name.to_string(),
                    language: language.to_string(),
                    quality: match q {
                        AVSpeechSynthesisVoiceQuality::Premium => "premium",
                        AVSpeechSynthesisVoiceQuality::Enhanced => "enhanced",
                        _ => "default",
                    }
                    .into(),
                }
            })
            .collect()
    }

    enum Got {
        Samples(Vec<f32>, f64),
        End,
    }

    /// One PCM buffer's first channel as floats.
    fn samples(buf: &AVAudioPCMBuffer) -> Option<(Vec<f32>, f64)> {
        // SAFETY: getters on a buffer the synthesizer handed us; it stays alive for this call.
        let (n, format) = unsafe { (buf.frameLength() as usize, buf.format()) };
        // SAFETY: getters on a live format object.
        let (common, rate, interleaved, channels) = unsafe {
            (
                format.commonFormat(),
                format.sampleRate(),
                format.isInterleaved(),
                format.channelCount() as usize,
            )
        };
        if n == 0 {
            return Some((Vec::new(), rate));
        }
        // an interleaved buffer holds every channel in channel 0, `channels` apart
        let step = if interleaved { channels.max(1) } else { 1 };
        let out = match common {
            AVAudioCommonFormat::PCMFormatFloat32 => {
                // SAFETY: for a Float32 buffer floatChannelData points at channelCount channel pointers, each
                // with frameLength frames (times channelCount when interleaved); we read channel 0 only.
                unsafe {
                    let chans = buf.floatChannelData();
                    if chans.is_null() {
                        return None;
                    }
                    let ch0 = (*chans).as_ptr();
                    (0..n).map(|i| *ch0.add(i * step)).collect()
                }
            }
            AVAudioCommonFormat::PCMFormatInt16 => {
                // SAFETY: as above, for an Int16 buffer's int16ChannelData.
                unsafe {
                    let chans = buf.int16ChannelData();
                    if chans.is_null() {
                        return None;
                    }
                    let ch0 = (*chans).as_ptr();
                    (0..n)
                        .map(|i| f32::from(*ch0.add(i * step)) / 32768.0)
                        .collect()
                }
            }
            AVAudioCommonFormat::PCMFormatInt32 => {
                // SAFETY: as above, for an Int32 buffer's int32ChannelData.
                unsafe {
                    let chans = buf.int32ChannelData();
                    if chans.is_null() {
                        return None;
                    }
                    let ch0 = (*chans).as_ptr();
                    (0..n)
                        .map(|i| *ch0.add(i * step) as f32 / 2_147_483_648.0)
                        .collect()
                }
            }
            _ => return None,
        };
        Some((out, rate))
    }

    pub(super) fn native(text: &str, voice: &str, rate: f32) -> Result<(Vec<f32>, u32), String> {
        let (tx, rx) = mpsc::channel::<Got>();
        // SAFETY: plain object creation and setters; the voice may be None (the system default).
        let (synth, utterance): (Retained<AVSpeechSynthesizer>, Retained<AVSpeechUtterance>) = unsafe {
            let synth = AVSpeechSynthesizer::new();
            let u = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
            if !voice.is_empty() {
                let v = AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(voice));
                u.setVoice(v.as_deref());
            }
            let (lo, hi, mid) = (
                AVSpeechUtteranceMinimumSpeechRate,
                AVSpeechUtteranceMaximumSpeechRate,
                AVSpeechUtteranceDefaultSpeechRate,
            );
            u.setRate((mid * rate).clamp(lo, hi));
            (synth, u)
        };
        let block = RcBlock::new(move |buffer: NonNull<AVAudioBuffer>| {
            // SAFETY: the synthesizer passes a live buffer for the length of the call.
            let buffer = unsafe { buffer.as_ref() };
            match buffer.downcast_ref::<AVAudioPCMBuffer>().and_then(samples) {
                Some((s, _)) if s.is_empty() => {
                    let _ = tx.send(Got::End);
                }
                Some((s, r)) => {
                    let _ = tx.send(Got::Samples(s, r));
                }
                None => {
                    let _ = tx.send(Got::End);
                }
            }
        });
        // SAFETY: the block is retained by the synthesizer for as long as it writes; `synth` and `utterance`
        // stay alive (owned here) until we stop waiting.
        unsafe {
            synth.writeUtterance_toBufferCallback(&utterance, RcBlock::as_ptr(&block));
        }
        let started = Instant::now();
        let mut out = Vec::new();
        let mut sr = 0.0f64;
        let run_loop = NSRunLoop::currentRunLoop();
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Got::Samples(s, r)) => {
                    out.extend(s);
                    sr = r;
                }
                Ok(Got::End) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // the callbacks may come through this thread's run loop: let it turn
                    run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
                }
            }
            let waited = started.elapsed();
            if (out.is_empty() && waited > FIRST) || waited > ALL {
                break;
            }
        }
        // SAFETY: stopping a synthesizer we own; harmless when it has finished.
        unsafe {
            synth.stopSpeakingAtBoundary(objc2_avf_audio::AVSpeechBoundary::Immediate);
        }
        if out.is_empty() || sr <= 0.0 {
            return Err("the system synthesizer gave back no audio".into());
        }
        Ok((out, sr.round() as u32))
    }

    /// `say` itself, writing a WAV file in `scratch` (the voice by its name, the rate in words a minute).
    fn say(text: &str, voice: &str, rate: f32, scratch: &Path) -> Result<Vec<u8>, String> {
        std::fs::create_dir_all(scratch)
            .map_err(|e| format!("Fusion couldn't make its voice folder: {e}"))?;
        let file = scratch.join(format!("say-{}-{}.wav", std::process::id(), nanos()));
        let mut cmd = std::process::Command::new("/usr/bin/say");
        if !voice.is_empty() {
            // SAFETY: looking a voice up by identifier; None when it isn't installed.
            let name =
                unsafe { AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(voice)) }
                    // SAFETY: a getter on a live voice.
                    .map(|v| unsafe { v.name() }.to_string());
            if let Some(name) = name {
                cmd.arg("-v").arg(name);
            }
        }
        cmd.arg("-r")
            .arg(format!("{}", (175.0 * rate).round()))
            .arg("--file-format=WAVE")
            .arg("--data-format=LEI16@22050")
            .arg("-o")
            .arg(&file)
            .arg("--")
            .arg(text);
        let out = cmd
            .output()
            .map_err(|e| format!("macOS's say couldn't start: {e}"))?;
        let bytes = std::fs::read(&file);
        let _ = std::fs::remove_file(&file);
        if !out.status.success() {
            return Err(format!(
                "macOS's say failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        bytes.map_err(|e| format!("macOS's say wrote nothing: {e}"))
    }

    fn nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    }

    pub fn speak(text: &str, voice: &str, rate: f32, scratch: &Path) -> Result<Vec<u8>, String> {
        use std::sync::atomic::Ordering;
        if NATIVE_FAILED.load(Ordering::Relaxed) {
            return say(text, voice, rate, scratch)
                .map_err(|e| format!("Replies couldn't be spoken: {e}"));
        }
        match native(text, voice, rate) {
            Ok((samples, sr)) => Ok(crate::wav::encode(&samples, sr)),
            Err(why) => {
                NATIVE_FAILED.store(true, Ordering::Relaxed);
                say(text, voice, rate, scratch)
                    .map_err(|e| format!("Replies couldn't be spoken: {why}, and {e}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_say_is_an_error() {
        assert!(speak("  ", "", 1.0, Path::new("target")).is_err());
    }

    /// On a Mac: `cargo test --release -- --ignored --nocapture` speaks a sentence with each way and keeps the files in
    /// target/voice-test/ to listen to.
    #[test]
    #[ignore = "speaks with the system's voices: run on a Mac"]
    fn a_mac_speaks_a_sentence() {
        let dir = std::env::current_dir()
            .unwrap_or_default()
            .join("target")
            .join("voice-test");
        let _ = std::fs::create_dir_all(&dir);
        let v = voices();
        println!("{} voices, first: {:?}", v.len(), v.first());
        #[cfg(target_os = "macos")]
        match imp::native("Testing the native synthesizer.", "", 1.0) {
            Ok((s, r)) => println!("native AVSpeechSynthesizer: {} samples at {r} Hz", s.len()),
            Err(e) => println!("native AVSpeechSynthesizer failed ({e}): say is the fallback"),
        }
        assert!(!v.is_empty());
        let wav = speak(
            "Hello from Fusion. This is the system voice.",
            "",
            1.0,
            &dir,
        );
        let wav = match wav {
            Ok(w) => w,
            Err(e) => panic!("no speech: {e}"),
        };
        let (samples, rate) = crate::wav::decode(&wav).unwrap_or_default();
        println!("{} samples at {rate} Hz", samples.len());
        assert!(rate >= 8000 && samples.len() as u32 > rate);
        let _ = std::fs::write(dir.join("native.wav"), &wav);
    }
}
