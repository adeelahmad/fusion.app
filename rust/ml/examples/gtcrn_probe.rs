//! For rust/tools/gtcrn_parity.py: reads float32 mono 16 kHz audio files (raw little-endian) and writes
//! each one denoised beside it (<file>.out, raw float32).
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut g = match fusion_ml::gtcrn::Gtcrn::new(std::path::Path::new(&args[0])) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for f in &args[1..] {
        let x: Vec<f32> = std::fs::read(f)
            .unwrap_or_default()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        match g.denoise(&x) {
            Ok(y) => {
                let bytes: Vec<u8> = y.iter().flat_map(|v| v.to_le_bytes()).collect();
                let _ = std::fs::write(format!("{f}.out"), bytes);
            }
            Err(e) => eprintln!("{f}: {e}"),
        }
    }
}
