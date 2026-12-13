//! The translator from the command line, for the parity check (tools/translator_parity.py):
//!
//!     translate_probe EXPORT_DIR [--device cpu|mps|auto] < inputs.jsonl > outputs.jsonl
//!
//! Each input line is {"id": .., "text": "..", "to": "en" | "ur" | "auto"}; each output line is
//! {"id": .., "out": "..", "detect": "en" | "ur", "ms": ..}, `detect` being
//! detect_target_language(text). The load time goes to stderr.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use fusion_candle::translator::{Lang, Translator, detect_target_language};

fn main() {
    if let Err(e) = run() {
        eprintln!("translate_probe: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut dir = None;
    let mut device = "cpu".to_string();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--device" => device = args.next().ok_or("--device needs a value")?,
            _ => dir = Some(PathBuf::from(a)),
        }
    }
    let dir =
        dir.ok_or("usage: translate_probe EXPORT_DIR [--device cpu|mps|auto] < inputs.jsonl")?;
    let device = fusion_candle::pick_device(&device, true);
    let started = Instant::now();
    let translator = Translator::load(&dir, &device).map_err(|e| e.to_string())?;
    eprintln!(
        "loaded in {:.2} s on {}",
        started.elapsed().as_secs_f64(),
        fusion_candle::device_name(&device)
    );
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let input: serde_json::Value =
            serde_json::from_str(&line).map_err(|e| format!("bad input line: {e}"))?;
        let text = input["text"].as_str().ok_or("an input line has no text")?;
        let to = match input["to"].as_str().unwrap_or("auto") {
            "auto" => None,
            code => Some(
                Lang::parse(code)
                    .ok_or_else(|| format!("to must be en, ur or auto, not {code}"))?,
            ),
        };
        let t = Instant::now();
        let translated = translator.translate(text, to).map_err(|e| e.to_string())?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let reply = serde_json::json!({
            "id": input["id"],
            "out": translated,
            "detect": detect_target_language(text).code(),
            "ms": ms,
        });
        writeln!(out, "{reply}").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
