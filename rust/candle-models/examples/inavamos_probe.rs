//! inaVAMOS from the command line, for the parity check (tools/inavamos_parity.py):
//!
//!     inavamos_probe --cache DIR [--device cpu|mps|auto] [--batch-size 8] [--probs DIR] FILE.wav...
//!
//! Reads each 16 kHz WAV as soundfile does (integers scaled by their full range, channels averaged),
//! prints one line per file: {"path": .., "samples": .., "segments": [[label, start, stop], ..],
//! "seconds": ..}. With --probs, each detector's frame probabilities go to DIR/<file name>.<detector>.f32
//! (little-endian float32) and its decisions to DIR/<file name>.<detector>.u8. Loading (and the first
//! download of the models into the cache) is reported on stderr.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fusion_candle::inavamos::{SAMPLING_RATE, Segmenter};

fn main() {
    if let Err(e) = run() {
        eprintln!("inavamos_probe: {e}");
        std::process::exit(1);
    }
}

fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate as usize != SAMPLING_RATE {
        return Err(format!(
            "{}: {} Hz, the probe takes {SAMPLING_RATE} Hz",
            path.display(),
            spec.sample_rate
        ));
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let channels = usize::from(spec.channels.max(1));
    if channels == 1 {
        return Ok(samples);
    }
    Ok(samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect())
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (mut cache, mut device, mut batch, mut probs) = (None, "cpu".to_string(), 8usize, None);
    let mut files = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--cache" => cache = args.next().map(PathBuf::from),
            "--device" => device = args.next().ok_or("--device needs a value")?,
            "--batch-size" => {
                batch = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--batch-size needs a number")?
            }
            "--probs" => probs = args.next().map(PathBuf::from),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let cache = cache.ok_or("usage: inavamos_probe --cache DIR [--device ..] [--batch-size N] [--probs DIR] FILE.wav...")?;
    let device = fusion_candle::pick_device(&device, true);
    let started = Instant::now();
    let segmenter = Segmenter::new(&cache, &device, batch, &|line| eprintln!("{line}"))
        .map_err(|e| e.to_string())?;
    eprintln!(
        "loaded in {:.2} s on {}",
        started.elapsed().as_secs_f64(),
        fusion_candle::device_name(&device)
    );
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for path in files {
        let audio = read_wav(&path)?;
        let t = Instant::now();
        let outcome = segmenter.process(&audio).map_err(|e| e.to_string())?;
        let segments = outcome.timeline();
        let seconds = t.elapsed().as_secs_f64();
        if let Some(dir) = &probs {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            for (i, detector) in segmenter.detectors().iter().enumerate() {
                let bytes: Vec<u8> = outcome.probabilities[i]
                    .iter()
                    .flat_map(|p| p.to_le_bytes())
                    .collect();
                std::fs::write(dir.join(format!("{name}.{detector}.f32")), bytes)
                    .map_err(|e| e.to_string())?;
                let flags: Vec<u8> = outcome.decisions[i].iter().map(|&d| u8::from(d)).collect();
                std::fs::write(dir.join(format!("{name}.{detector}.u8")), flags)
                    .map_err(|e| e.to_string())?;
            }
        }
        let reply = serde_json::json!({
            "path": path.display().to_string(),
            "samples": audio.len(),
            "segments": segments.iter().map(|s| serde_json::json!([s.label, s.start, s.stop])).collect::<Vec<_>>(),
            "seconds": seconds,
        });
        writeln!(out, "{reply}").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
