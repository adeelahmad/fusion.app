//! How fast and how right a Whisper model is on this computer:
//! `speech_bench MODEL LIST THREADS LANGUAGE [BEAM] [EXTRA...]`. LIST has a line per recording: a 16 kHz mono WAV's
//! path, a tab and what is said in it. The recordings are joined with a second's pause between them and cut into
//! pieces of at most 28 seconds, as the pipeline gives them to whisper. Prints the time, the share of words wrong and the memory.

use std::path::PathBuf;

use fusion_pipeline::whisper::{Opts, transcribe};

/// MODEL `parakeet`: NVIDIA's Parakeet, from this cache folder.
const PARAKEET: &str = "parakeet";
/// LANGUAGE `odds`: only how likely each recording is in a language Parakeet knows, by MODEL.
const ODDS: &str = "odds";

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .chars()
        // (combining marks are letters' parts in Hindi and Urdu: only punctuation goes)
        .map(|c| {
            if c.is_ascii_punctuation() || "،۔؟।“”‘’«»¿¡—–…".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Words changed, added or left out.
fn distance(a: &[String], b: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let here = (before + usize::from(x != y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            before = std::mem::replace(&mut row[j + 1], here);
        }
    }
    row[b.len()]
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, list, threads, language, rest @ ..] = args.as_slice() else {
        return Err("speech_bench MODEL LIST THREADS LANGUAGE [BEAM] [EXTRA...]".into());
    };
    let o = Opts {
        model: PathBuf::from(model),
        language: language.clone(),
        threads: threads.parse().map_err(|_| "THREADS: a number")?,
        beam_size: rest.first().and_then(|b| b.parse().ok()).unwrap_or(2),
        with_context: false,
        extra: rest.iter().skip(1).cloned().collect(),
    };
    if language == ODDS {
        for line in std::fs::read_to_string(list)
            .map_err(|e| e.to_string())?
            .lines()
        {
            let wav = line.split('\t').next().unwrap_or_default();
            let (x, _) = fusion_pipeline::work::read_mono(std::path::Path::new(wav))
                .map_err(|e| e.message)?;
            let t = std::time::Instant::now();
            let odds = fusion_pipeline::light::languages(&o, &[&x])?;
            println!(
                "{:.0} s: {:.3} in {:.1} s",
                x.len() as f64 / 16_000.0,
                odds.first()
                    .and_then(Option::as_deref)
                    .map_or(-1.0, fusion_pipeline::light::european),
                t.elapsed().as_secs_f64()
            );
        }
        return Ok(());
    }
    let (mut pieces, mut said) = (vec![Vec::<f32>::new()], String::new());
    for line in std::fs::read_to_string(list)
        .map_err(|e| e.to_string())?
        .lines()
    {
        let (wav, text) = line.split_once('\t').ok_or("a line without a tab")?;
        let (x, _) =
            fusion_pipeline::work::read_mono(std::path::Path::new(wav)).map_err(|e| e.message)?;
        let last = pieces.last_mut().ok_or("no pieces")?;
        if !last.is_empty() && last.len() + x.len() > 28 * 16_000 {
            pieces.push(x);
        } else {
            last.extend(x);
            last.extend(vec![0.0; 16_000]);
        }
        said.push_str(text);
        said.push(' ');
    }
    let seconds = pieces.iter().map(Vec::len).sum::<usize>() as f64 / 16_000.0;
    let hear = |x: &[f32]| -> Result<String, String> {
        if model == PARAKEET {
            let heard = fusion_ml::parakeet::hear(&fusion_pipeline::work::cache_dir(), &[x])
                .map_err(|e| e.0)?;
            return Ok(heard.into_iter().map(|h| h.text).collect());
        }
        let segs = transcribe(&o, x, |_| {}, || false)?;
        Ok(segs.into_iter().map(|s| s.2 + " ").collect())
    };
    let quiet = vec![0.0f32; 16_000];
    let _ = hear(&quiet)?; // (the model loads here, before the clock starts)
    let t = std::time::Instant::now();
    let mut heard = String::new();
    for p in &pieces {
        heard.push_str(&hear(p)?);
        heard.push(' ');
    }
    let took = t.elapsed().as_secs_f64();
    let (a, b) = (words(&said), words(&heard));
    let peak: Option<f64> = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            let kb: f64 = s
                .lines()
                .find(|l| l.starts_with("VmHWM"))?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()?;
            Some((kb / 1024.0).round())
        });
    println!(
        "{} {}: {:.0} s of sound in {took:.0} s ({:.2} times as long), {:.0}% of words wrong, {} MB at most\n  {}",
        o.model.display(),
        o.language,
        seconds,
        took / seconds,
        100.0 * distance(&a, &b) as f64 / a.len().max(1) as f64,
        peak.map_or("?".into(), |m| m.to_string()),
        heard.trim(),
    );
    Ok(())
}
