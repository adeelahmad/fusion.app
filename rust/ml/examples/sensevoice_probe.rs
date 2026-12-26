//! For SenseVoice parity checks: `sensevoice_probe <model> <tokens> <audio.f32> <batch> <t0> <t1> ...` hears each span
//! of raw float32 16 kHz audio (cut as lines.py `listen` cuts them), `batch` at a time, one JSON line per span.
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let x: Vec<f32> = std::fs::read(&a[2])
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let batch: usize = a[3].parse().unwrap_or(16);
    let spans: Vec<(f64, f64)> = a[4..]
        .chunks(2)
        .map(|c| (c[0].parse().unwrap_or(0.0), c[1].parse().unwrap_or(0.0)))
        .collect();
    let mut sv = match fusion_ml::sensevoice::SenseVoice::new(a[0].as_ref(), a[1].as_ref(), 2) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for part in spans.chunks(batch.max(1)) {
        let clips: Vec<&[f32]> = part
            .iter()
            .map(|(t0, t1)| {
                let lo = (((t0 - 0.1) * 16000.0) as i64).max(0) as usize;
                let hi = (((t1 + 0.1) * 16000.0) as i64).max(0) as usize;
                let (lo, hi) = (lo.min(x.len()), hi.min(x.len()));
                if hi.saturating_sub(lo) >= 1600 {
                    &x[lo..hi]
                } else {
                    &x[lo..(lo + 1600).min(x.len())]
                }
            })
            .collect();
        match sv.listen(&clips) {
            Ok(h) => h
                .iter()
                .for_each(|h| println!("{} {} {}", h.emotion, h.event, h.lang)),
            Err(e) => eprintln!("{e}"),
        }
    }
}
