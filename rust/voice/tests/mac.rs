//! Apple's hearing on a real Mac (macOS 26 or later), on sentences its own voices say: nothing opens the microphone.
//!
//!     cargo test --release --test mac -- --ignored --nocapture
#![cfg(target_os = "macos")]

use std::process::Command;
use std::time::{Duration, Instant};

use fusion_voice::apple::{self, Ear};

/// `text` as `say` speaks it, 16 kHz mono.
fn spoken(text: &str, voice: &str) -> Result<Vec<f32>, String> {
    let at = std::env::temp_dir().join(format!("fusion-ear-{}-{voice}.wav", std::process::id()));
    let done = Command::new("/usr/bin/say")
        .args([
            "-v",
            voice,
            "--file-format=WAVE",
            "--data-format=LEI16@16000",
            "-o",
        ])
        .arg(&at)
        .arg(text)
        .status()
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&at).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&at);
    if !done.success() {
        return Err(format!("say has no voice {voice}"));
    }
    let (x, rate) = fusion_voice::wav::decode(&bytes?)?;
    Ok(fusion_voice::wav::resample(&x, rate, 16000))
}

/// Heard as it's said, at the speed it's said: (the words, when the first came, how long the last took after the end).
fn heard(language: &str, sound: &[f32]) -> Result<(String, Option<Duration>, Duration), String> {
    let ear = Ear::open(language).ok_or("no ear")?;
    let began = Instant::now();
    let mut first = None;
    for piece in sound.chunks(4000) {
        ear.add(piece);
        std::thread::sleep(Duration::from_millis(250));
        if first.is_none() && !ear.words().all().is_empty() {
            first = Some(began.elapsed());
        }
    }
    let ended = Instant::now();
    ear.end();
    loop {
        let w = ear.words();
        if w.over {
            return if w.wrong.is_empty() {
                Ok((w.all(), first, ended.elapsed()))
            } else {
                Err(w.wrong)
            };
        }
        if ended.elapsed() > Duration::from_secs(20) {
            return Err(format!("never finished; so far: {}", w.all()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs a Mac with macOS 26"]
fn apple_hears_as_you_speak() -> Result<(), String> {
    let l = apple::languages();
    println!("can: {:?}\nhas: {:?}", l.can, l.has);
    assert!(
        !l.can.is_empty(),
        "Apple's recognition is in this build and on this Mac"
    );
    let text = "Good morning. Please find the letter from Lahore, and tell me what it says about the wedding.";
    apple::fetch("en-US")?;
    let sound = spoken(text, "Samantha")?;
    let (words, first, last) = heard("en-US", &sound)?;
    println!("en-US: {words:?}, first words after {first:?}, the last {last:?} after the end");
    let low = words.to_lowercase();
    for w in ["morning", "letter", "lahore", "wedding"] {
        assert!(low.contains(w), "{w:?} is in {words:?}");
    }
    assert!(first.is_some(), "words came while it was still being said");
    // one after another in one process, and one given up
    drop(Ear::open("en-US"));
    let (again, ..) = heard("en-US", &sound)?;
    assert_eq!(again.to_lowercase(), low);
    // a language Apple has no model for says so
    let no = heard("pa-IN", &sound[..16000.min(sound.len())]);
    println!("pa-IN: {no:?}");
    assert!(no.is_err());
    Ok(())
}
