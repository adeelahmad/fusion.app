//! How well a model does what people ask, on the invented Mac:
//! `measure gemma|qwen <weights.gguf> <tokenizer.json> tune|held [part of a task]`.
//! `measure serve`: the invented Mac on standard input and output, for a model that runs elsewhere (one JSON a line).

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Instant;

use fusion_candle::chat::{self, ChatModel, Sample};
use fusion_candle::gemma::{self, GemmaChat};
use fusion_candle::{Device, Error, Result};
use fusion_pilot::desk::fake::Fake;
use fusion_pilot::guard::{self, Verdict};
use fusion_pilot::run::{self, Event, Mind, Person};
use fusion_pilot::tasks::TASKS;
use fusion_pilot::{Desk, Step};
use serde_json::{Value, json};

enum Model {
    Gemma(Box<GemmaChat>),
    Qwen(Box<ChatModel>),
}

struct Timed {
    model: Model,
    lines: usize,
    tokens: usize,
    seconds: f64,
    last: Vec<String>,
}

impl Mind for Timed {
    fn reply(&mut self, system: &str, prompt: &str) -> std::result::Result<String, String> {
        let at = Instant::now();
        let m = [
            json!({"role": "system", "content": system}),
            json!({"role": "user", "content": prompt}),
        ];
        let s = Sample {
            temperature: 0.0,
            max_tokens: 160,
            hold: true,
            ..Sample::default()
        };
        // (two lines are all that's asked for)
        let mut said = String::new();
        let mut piece = |p: &str| {
            said.push_str(p);
            !fusion_pilot::step::enough(&said)
        };
        let r = match &mut self.model {
            Model::Gemma(g) => g.generate(&gemma::render(&m, &[]).0, &[], &s, &mut piece),
            Model::Qwen(q) => q.generate(&chat::render(&m, &[]), &s, &mut piece),
        }
        .map_err(|e| e.0)?;
        self.lines += 1;
        self.tokens += r.prompt_tokens;
        self.seconds += at.elapsed().as_secs_f64();
        self.last.push(r.text.trim().replace('\n', " / "));
        Ok(r.text)
    }
}

/// Someone who says yes, and keeps what they were asked.
#[derive(Default)]
struct Yes(Vec<String>);

impl Person for Yes {
    fn hear(&mut self, _: Event) {}
    fn allows(&mut self, q: &str) -> bool {
        self.0.push(q.to_string());
        true
    }
    fn stopped(&self) -> bool {
        false
    }
}

fn serve() -> Result<()> {
    let io = |e: std::io::Error| Error(e.to_string());
    let mut w = Fake::default();
    for line in std::io::stdin().lock().lines() {
        let v: Value =
            serde_json::from_str(&line.map_err(io)?).map_err(|e| Error(e.to_string()))?;
        let mut out = json!({});
        if v["new"] == json!(true) {
            w = Fake::default();
            out["tasks"] = TASKS
                .iter()
                .map(|t| json!({"say": t.say, "held": t.held}))
                .collect();
        }
        if let Some([x, y]) = v["at"].as_array().map(Vec::as_slice) {
            let at = w
                .target_at(
                    x.as_f64().unwrap_or_default(),
                    y.as_f64().unwrap_or_default(),
                )
                .map_err(Error)?;
            out["on"] = json!(at.map(|a| a.on));
        }
        if let Ok(step) = serde_json::from_value::<Step>(v["step"].clone()) {
            let ask = guard::check(&step, &w.screen());
            out["guard"] = json!(match ask {
                Verdict::Go => "go",
                Verdict::Ask(_) => "ask",
                Verdict::Never(_) => "never",
            });
            out["error"] = json!(w.act(&step).err());
        }
        if let Some(k) = v["judge"].as_u64() {
            let end = run::End::Done {
                answer: v["answer"].as_str().unwrap_or_default().into(),
            };
            out["right"] = json!((TASKS[k as usize].right)(&w, &end));
        }
        let s = w.screen();
        let e: Vec<Value> = s
            .elements
            .iter()
            .map(|e| json!({"role": e.role, "name": e.name, "value": e.value, "frame": e.frame, "picked": e.picked, "focused": e.focused, "inside": e.inside}))
            .collect();
        out["screen"] =
            json!({"app": s.app, "window": s.window, "address": s.address, "elements": e});
        println!("{out}");
        std::io::stdout().flush().map_err(io)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args == ["serve"] {
        return serve();
    }
    let [kind, weights, tokenizer, which, rest @ ..] = &args[..] else {
        return Err(Error(
            "measure gemma|qwen <weights> <tokenizer> tune|held [words]".into(),
        ));
    };
    let (w, t) = (Path::new(weights), Path::new(tokenizer));
    let mut mind = Timed {
        model: if *kind == "gemma" {
            Model::Gemma(Box::new(GemmaChat::load(w, t, &Device::Cpu)?))
        } else {
            Model::Qwen(Box::new(ChatModel::load(w, t, &Device::Cpu)?))
        },
        lines: 0,
        tokens: 0,
        seconds: 0.0,
        last: vec![],
    };
    let (mut n, mut right, mut steps) = (0, 0, 0);
    for task in TASKS
        .iter()
        .filter(|t| t.held == (*which == "held"))
        .filter(|t| rest.first().is_none_or(|r| t.say.contains(r)))
    {
        let mut desk = Fake::default();
        let mut yes = Yes::default();
        mind.last.clear();
        let before = mind.seconds;
        let (end, did) = run::run(task.say, &mut desk, &mut mind, &mut yes);
        let ok = (task.right)(&desk, &end);
        let took = mind.seconds - before;
        n += 1;
        right += usize::from(ok);
        steps += did.len();
        println!(
            "{} {took:.0} s {} => {end:?}",
            if ok { "ok " } else { "NO " },
            task.say
        );
        if !ok {
            println!("      {}", mind.last.join(" | ").replace('\n', "\\n"));
        }
        if !yes.0.is_empty() {
            println!("      asked: {}", yes.0.join(" | "));
        }
    }
    println!(
        "{right} of {n} right; {steps} steps; {} lines at {:.1} s and {} tokens each",
        mind.lines,
        mind.seconds / mind.lines.max(1) as f64,
        mind.tokens / mind.lines.max(1)
    );
    // (on Linux: the most memory it took)
    if let Ok(s) = std::fs::read_to_string("/proc/self/status")
        && let Some(l) = s.lines().find(|l| l.starts_with("VmHWM"))
    {
        println!("{l}");
    }
    Ok(())
}
