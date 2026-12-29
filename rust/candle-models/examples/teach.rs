//! Teaches the chat model from a JSON Lines file of `{"messages": [...]}` and asks it the questions of another, before
//! and after: `cargo run --release --example teach -- <folder with the model's two files> train.jsonl test.jsonl out/`.
//! LAYERS, RANK, ROUNDS and RATE change the plan.

use std::path::{Path, PathBuf};

use fusion_candle::chat::{self, ChatModel, Sample};
use fusion_candle::teach::{Example, Plan, Step, pace, teach};
use fusion_candle::{Device, Error, Result};

fn read(p: &str) -> Result<Vec<Example>> {
    let text = std::fs::read_to_string(p).map_err(|e| Error(format!("{p}: {e}")))?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| Example::of(v["messages"].as_array()?))
        .collect())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, train, test, out] = &args[..] else {
        return Err(Error(
            "teach <model folder> <train.jsonl> <test.jsonl> <out folder>".into(),
        ));
    };
    eprintln!("pace {:.0}", pace(&Device::Cpu)?);
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
    let d = Plan::default();
    let plan = Plan {
        layers: env("LAYERS").map_or(d.layers, |v| v as usize),
        rank: env("RANK").map_or(d.rank, |v| v as usize),
        alpha: env("RANK").map_or(d.alpha, |v| v * 2.0),
        rounds: env("ROUNDS").map_or(d.rounds, |v| v as usize),
        rate: env("RATE").unwrap_or(d.rate),
        pack: env("PACK").map_or(d.pack, |v| v as usize),
        light: env("LIGHT").is_some(),
        ..d
    };
    // (a folder with the two files, or the two files themselves with a comma between)
    let (w, t) = match dir.split_once(',') {
        Some((w, t)) => (PathBuf::from(w), PathBuf::from(t)),
        None => (
            PathBuf::from(dir).join(chat::WEIGHTS.path),
            PathBuf::from(dir).join(chat::TOKENIZER.path),
        ),
    };
    let (train, test) = (read(train)?, read(test)?);
    let ask = |m: &mut ChatModel, e: &Example| {
        let s = Sample {
            temperature: 0.0,
            max_tokens: 80,
            ..Sample::default()
        };
        m.generate(&e.prompt, &s, &mut |_| true).map(|r| r.text)
    };
    let asked = test
        .iter()
        .take(env("ASK").map_or(12, |v| v as usize))
        .collect::<Vec<_>>();
    let mut m = ChatModel::load(&w, &t, &Device::Cpu)?;
    let before = asked
        .iter()
        .map(|e| ask(&mut m, e))
        .collect::<Result<Vec<_>>>()?;
    drop(m);
    let at = std::time::Instant::now();
    let made = teach(&w, &t, &Device::Cpu, &train, &test, &plan, &mut |s| {
        if !matches!(&s, Step::Reading(i, _) if i % 20 != 0) {
            eprintln!("{:6.1}s {s:?}", at.elapsed().as_secs_f64());
        }
        true
    })?;
    eprintln!(
        "{:.0}s: round {} of {}, check {:?}, {} tokens",
        at.elapsed().as_secs_f64(),
        made.round,
        made.rounds,
        made.check,
        made.tokens
    );
    made.lora.save(Path::new(out))?;
    let mut m = ChatModel::load(&w, &t, &Device::Cpu)?;
    m.set_lora(Some(fusion_candle::qwen::Lora::load(
        Path::new(out),
        &Device::Cpu,
    )?))?;
    for (e, b) in asked.iter().zip(before) {
        let q = e
            .prompt
            .rsplit("<|im_start|>user\n")
            .next()
            .unwrap_or("")
            .replace("<|im_end|>\n<|im_start|>assistant\n", "");
        println!(
            "Q {q}\n  wanted {}\n  before {b}\n  after  {}",
            e.answer,
            ask(&mut m, e)?
        );
    }
    Ok(())
}
