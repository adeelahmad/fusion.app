//! For rust/tools/campplus_parity.py: reads float32 mono 16 kHz audio files (raw little-endian) and
//! prints one JSON line each with its fbank and its voiceprint, then one line with all of them embedded
//! together (clips of the same length batched, as the pipeline does).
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
    let clips: Vec<Vec<f32>> = args[1..]
        .iter()
        .map(|f| {
            std::fs::read(f)
                .unwrap_or_default()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        })
        .collect();
    let out = std::io::stdout();
    let mut out = out.lock();
    for (f, c) in args[1..].iter().zip(&clips) {
        let fb = fusion_ml::campplus::fbank(c);
        let rows: Vec<Vec<f32>> = fb.rows().into_iter().map(|r| r.to_vec()).collect();
        let one = emb.embed(&[c.as_slice()], 32).unwrap_or_default();
        let j = serde_json::json!({"file": f, "fbank": rows, "emb": one.first()});
        let _ = writeln!(out, "{j}");
    }
    let all: Vec<&[f32]> = clips.iter().map(Vec::as_slice).collect();
    let together = emb.embed(&all, 2).unwrap_or_default();
    let _ = writeln!(
        out,
        "{}",
        serde_json::json!({"together": together, "dim": emb.dim})
    );
}
