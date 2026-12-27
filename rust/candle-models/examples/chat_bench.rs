//! Fusion's own chat model on this computer: how long it takes to read a prompt and to write, and the memory it takes.
//! `chat_bench <model.gguf> <tokenizer.json> <words in the prompt>...`

use fusion_candle::chat::{ChatModel, Sample, render};
use serde_json::json;

/// This process's memory now, and the most so far (MB; Linux only).
fn memory() -> String {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mb = |k: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    format!("{} MB now, {} MB at most", mb("VmRSS:"), mb("VmHWM:"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [gguf, tokenizer, lengths @ ..] = args.as_slice() else {
        return Err("chat_bench <model.gguf> <tokenizer.json> <words in the prompt>...".into());
    };
    let t = std::time::Instant::now();
    let mut m = ChatModel::load(gguf.as_ref(), tokenizer.as_ref(), &candle_core::Device::Cpu)?;
    println!("loaded in {:.1} s: {}", t.elapsed().as_secs_f64(), memory());
    for n in lengths {
        let n: usize = n.parse()?;
        let line = "Plants give us food, and we make our houses and our clothes from them too. ";
        let mut text: String = line.split_inclusive(' ').cycle().take(n).collect();
        text.push_str(
            "\nThe bakery opens at seven. When does the bakery open, and what do plants give us?",
        );
        let prompt = render(&[json!({"role": "user", "content": text})], &[]);
        let sample = Sample {
            temperature: 0.0,
            max_tokens: 60,
            ..Sample::default()
        };
        let (t, mut first) = (std::time::Instant::now(), None);
        let r = m.generate(&prompt, &sample, &mut |_| {
            first.get_or_insert_with(|| t.elapsed().as_secs_f64());
            true
        })?;
        let (all, first) = (t.elapsed().as_secs_f64(), first.unwrap_or_default());
        println!(
            "{} tokens read at {:.0} a second, {} written at {:.1} a second: {}\n  {}",
            r.prompt_tokens,
            r.prompt_tokens as f64 / first,
            r.completion_tokens,
            r.completion_tokens as f64 / (all - first).max(0.001),
            memory(),
            r.text
        );
    }
    Ok(())
}
