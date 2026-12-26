//! For rust/tools/voice_parity.py: for each float32 mono 16 kHz file (raw little-endian) and its speech
//! spans (a JSON file of [start, end] sample pairs, or "-" for none), prints one JSON line: the windows
//! kept, their speakers, the turns, and the voiceprints' centroids.
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut emb = match fusion_ml::campplus::Embedder::new(std::path::Path::new(&args[0]), 1) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let out = std::io::stdout();
    let mut out = out.lock();
    for pair in args[1..].chunks(2) {
        let audio: Vec<f32> = std::fs::read(&pair[0])
            .unwrap_or_default()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let spans: Option<Vec<(usize, usize)>> = (pair[1] != "-")
            .then(|| std::fs::read_to_string(&pair[1]).ok())
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok());
        match fusion_ml::voice::voiceprint(&audio, spans.as_deref(), &mut emb) {
            Ok(v) => {
                let cents = fusion_ml::voice::centroids(&v.embs, &v.labels);
                let j = serde_json::json!({"windows": v.windows, "labels": v.labels, "turns": v.turns,
                                           "centroids": cents});
                let _ = writeln!(out, "{j}");
            }
            Err(e) => {
                let _ = writeln!(out, "{}", serde_json::json!({"error": e.to_string()}));
            }
        }
    }
}
