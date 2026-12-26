//! For rust/tools/silero_parity.py: reads float32 mono 16 kHz audio files (raw little-endian), prints
//! one JSON line each: the spans with the run's settings, and the probabilities of both passes.
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (min_silence, pad) = (
        args[0].parse::<f64>().unwrap_or(500.0),
        args[1].parse::<f64>().unwrap_or(200.0),
    );
    let mut vad = match fusion_ml::silero::Vad::new() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let out = std::io::stdout();
    let mut out = out.lock();
    for f in &args[2..] {
        let bytes = std::fs::read(f).unwrap_or_default();
        let audio: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let spans = vad
            .spans(&audio, 16000, min_silence, pad, 0.5)
            .unwrap_or_default();
        let one = vad.probs_one_pass(&audio).unwrap_or_default();
        let batched = if audio.len() >= 512 {
            vad.probs_batched(&audio).unwrap_or_default()
        } else {
            Vec::new()
        };
        let j = serde_json::json!({"file": f, "spans": spans, "one": one, "batched": batched});
        let _ = writeln!(out, "{j}");
    }
}
