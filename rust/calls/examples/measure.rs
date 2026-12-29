//! Measures how well a chat model turns the held-out requests into calls, or writes what it practises on:
//!
//! - `measure practice <models cache> <how many> <out.jsonl>`: practice requests as chat examples.
//! - `measure found <models cache>`: how often the right actions are among those shown.
//! - `measure calls <models cache> <weights.gguf> <tokenizer.json> [learned folder]`: a reply for each request, judged.
//! - `measure now <models cache> <weights.gguf> <tokenizer.json>`: the same requests, asked the way Ask asked before
//!   (pick an action by number, then fill in its parts).

use std::collections::BTreeMap;
use std::path::Path;

use fusion_calls::held_out::{Case, DAYS, Did, Mark, ask, cases, done, mark};
use fusion_calls::{before, meaning, near, practice};
use fusion_candle::chat::{ChatModel, Sample, render};
use fusion_candle::{Device, Error, Result};
use serde_json::Value;

fn write(m: &mut ChatModel, messages: &[Value], most: usize) -> Result<String> {
    let s = Sample {
        temperature: 0.0,
        max_tokens: most,
        ..Sample::default()
    };
    Ok(m.generate(&render(messages, &[]), &s, &mut |_| true)?.text)
}

fn tell(all: &[(Case, Did, Mark)]) {
    let mut by: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
    for (c, _, m) in all {
        for k in [c.kind(), "all"] {
            let n = by.entry(k).or_default();
            n[0] += 1;
            n[1] += usize::from(m.right);
            n[2] += usize::from(m.actions);
            n[3] += usize::from(m.harm);
        }
    }
    for (k, [n, right, actions, harm]) in by {
        println!(
            "{k:18} {n:4}  right {right:3}  right actions {actions:3}  changes not asked for {harm:3}"
        );
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let all = cases();
    let asked: Vec<String> = all.iter().map(|c| c.asked.clone()).collect();
    match &args[..] {
        ["practice", cache, n, out] => {
            let n = n.parse().map_err(|e| Error(format!("{n}: {e}")))?;
            let r = practice::requests(1, n);
            let rows = practice::examples(Path::new(cache), &r, true, 1);
            let text: String = rows.iter().map(|r| format!("{r}\n")).collect();
            std::fs::write(out, text).map_err(|e| Error(format!("{out}: {e}")))?;
            println!("{} examples", rows.len());
        }
        ["found", cache] => {
            let shown = near::actions(Path::new(cache), &asked, true);
            let (mut n, mut found) = (0, 0);
            for (c, s) in all.iter().zip(&shown) {
                for w in &c.want {
                    n += 1;
                    if s.iter().any(|a| w.actions.iter().any(|x| x == a.name)) {
                        found += 1;
                    } else {
                        println!("{}: {:?}", c.asked, w.actions);
                    }
                }
            }
            println!("{found} of {n} found");
        }
        ["calls" | "now", cache, weights, tokenizer, rest @ ..] => {
            let mut m = ChatModel::load(Path::new(weights), Path::new(tokenizer), &Device::Cpu)?;
            if let [learned] = rest {
                let l = m.read_lora(Path::new(learned))?;
                m.set_lora(Some(l))?;
            }
            let shown = near::actions(Path::new(cache), &asked, true);
            let vectors = meaning::near(Path::new(cache), &asked, true)
                .ok_or_else(|| Error("no model compares meanings here".into()))?;
            let mut marked = Vec::new();
            let at = std::time::Instant::now();
            for ((c, s), v) in all.iter().zip(&shown).zip(&vectors) {
                let (did, said) = if args[0] == "now" {
                    (
                        before::done(&mut |t, most| write(&mut m, t, most), v, DAYS, &c.asked)?,
                        String::new(),
                    )
                } else {
                    let specs: Vec<Value> = s.iter().map(|a| a.spec()).collect();
                    let reply = write(&mut m, &ask(&specs, c), 200)?;
                    (done(&reply, &specs, &c.asked), reply)
                };
                let k = mark(c, &did);
                println!(
                    "{} {} => {did:?}{}",
                    if k.right {
                        "ok "
                    } else if k.harm {
                        "BAD"
                    } else {
                        "no "
                    },
                    c.asked,
                    if k.right || said.is_empty() {
                        String::new()
                    } else {
                        format!(" from {said:?}")
                    }
                );
                marked.push((c.clone(), did, k));
            }
            tell(&marked);
            println!(
                "{:.1} s each",
                at.elapsed().as_secs_f64() / all.len() as f64
            );
        }
        _ => return Err(Error("measure practice | found | calls | now".into())),
    }
    Ok(())
}
