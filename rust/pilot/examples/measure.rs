//! How well a model does what people ask, on the invented Mac:
//! `measure gemma|qwen <weights.gguf> <tokenizer.json> tune|work|held|fresh|last [part of a task]`.
//! `measure http <address> <model> tune|…`: a model behind an OpenAI-style server, for trying another one quickly.
//! `measure serve`: the invented Mac on standard input and output, for a model that runs elsewhere (one JSON a line).

use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use fusion_candle::chat::{self, ChatModel, Sample};
use fusion_candle::gemma::{self, GemmaChat};
use fusion_candle::{Device, Error, Result};
use fusion_pilot::desk::fake::Fake;
use fusion_pilot::guard::{self, Verdict};
use fusion_pilot::run::{self, Event, Mind, Person};
use fusion_pilot::tasks::{self, Set, Task};
use fusion_pilot::{Desk, Step};
use serde_json::{Value, json};

enum Model {
    Gemma(Box<GemmaChat>),
    Qwen(Box<ChatModel>),
    /// Address and name.
    Http(String, String),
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
        if std::env::var_os("SHOW").is_some() {
            println!("----\n{prompt}");
        }
        let m = [
            json!({"role": "system", "content": system}),
            json!({"role": "user", "content": prompt}),
        ];
        if let Model::Http(address, name) = &self.model {
            let (text, tokens) = http(address, name, &m)?;
            self.lines += 1;
            self.tokens += tokens;
            self.seconds += at.elapsed().as_secs_f64();
            self.last.push(text.trim().replace('\n', " / "));
            return Ok(text);
        }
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
            !fusion_pilot::step::enough(system, &said)
        };
        let r = match &mut self.model {
            Model::Gemma(g) => g.generate(&gemma::render(&m, &[]).0, &[], &s, &mut piece),
            Model::Qwen(q) => q.generate(&chat::render(&m, &[]), &s, &mut piece),
            Model::Http(..) => unreachable!("answered above"),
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
    let all: Vec<&Task> = tasks::all().collect();
    let mut w = Fake::default();
    for line in std::io::stdin().lock().lines() {
        let v: Value =
            serde_json::from_str(&line.map_err(io)?).map_err(|e| Error(e.to_string()))?;
        let mut out = json!({});
        if v["new"] == json!(true) {
            w = v["task"]
                .as_u64()
                .map_or_else(Fake::default, |k| (all[k as usize].world)());
            out["tasks"] = all
                .iter()
                .map(|t| json!({"say": t.say, "set": format!("{:?}", t.set).to_lowercase()}))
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
            out["right"] = json!((all[k as usize].right)(&w, &end));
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
    let [kind, from, name, which, rest @ ..] = &args[..] else {
        return Err(Error(
            "measure gemma|qwen <weights> <tokenizer> tune|work|held|fresh|last [words], or measure http <address> <model> …"
                .into(),
        ));
    };
    let set = match *which {
        "tune" => Set::Tune,
        "work" => Set::Work,
        "held" => Set::Held,
        "fresh" => Set::Fresh,
        "last" => Set::Last,
        _ => return Err(Error("which tasks: tune, work, held or fresh".into())),
    };
    let todo: Vec<&Task> = tasks::all()
        .filter(|t| t.set == set)
        .filter(|t| rest.is_empty() || rest.iter().any(|r| t.say.contains(r)))
        .collect();
    let (w, t) = (Path::new(from), Path::new(name));
    let load = |kind: &str| -> Result<Model> {
        Ok(match kind {
            "gemma" => Model::Gemma(Box::new(GemmaChat::load(w, t, &Device::Cpu)?)),
            "qwen" => Model::Qwen(Box::new(ChatModel::load(w, t, &Device::Cpu)?)),
            _ => Model::Http((*from).to_string(), (*name).to_string()),
        })
    };
    // (a server on a large computer can answer several at once)
    let at_once = std::env::var("AT_ONCE")
        .ok()
        .and_then(|n| n.parse().ok())
        .filter(|_| *kind == "http")
        .unwrap_or(1);
    let next = AtomicUsize::new(0);
    let sums = Mutex::new(Sums::default());
    let failed = std::thread::scope(|s| {
        let all: Vec<_> = (0..at_once)
            .map(|_| {
                s.spawn(|| -> Result<()> {
                    let mut mind = Timed {
                        model: load(kind)?,
                        lines: 0,
                        tokens: 0,
                        seconds: 0.0,
                        last: vec![],
                    };
                    while let Some(task) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                        one(task, &mut mind, &sums);
                    }
                    Ok(())
                })
            })
            .collect();
        all.into_iter().filter_map(|t| t.join().ok()?.err()).next()
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let sums = sums.lock().unwrap_or_else(|e| e.into_inner());
    println!(
        "{} of {} right; {} said to be done or answered wrongly, {} said not to be; {} steps; {} replies at {:.1} s and {} tokens each",
        sums.right,
        todo.len(),
        sums.falsely,
        todo.len() - sums.right - sums.falsely,
        sums.steps,
        sums.lines,
        sums.seconds / sums.lines.max(1) as f64,
        sums.tokens / sums.lines.max(1)
    );
    // (on Linux: the most memory it took)
    if let Ok(s) = std::fs::read_to_string("/proc/self/status")
        && let Some(l) = s.lines().find(|l| l.starts_with("VmHWM"))
    {
        println!("{l}");
    }
    Ok(())
}

#[derive(Default)]
struct Sums {
    right: usize,
    falsely: usize,
    steps: usize,
    lines: usize,
    tokens: usize,
    seconds: f64,
}

/// One task, and what came of it.
fn one(task: &Task, mind: &mut Timed, sums: &Mutex<Sums>) {
    let mut desk = (task.world)();
    let mut yes = Yes::default();
    mind.last.clear();
    let (seconds, lines, tokens) = (mind.seconds, mind.lines, mind.tokens);
    let (end, did) = run::run(task.say, &mut desk, mind, &mut yes);
    let ok = (task.right)(&desk, &end);
    let falsely = !ok && matches!(end, run::End::Done { .. });
    let took = mind.seconds - seconds;
    let mut sums = sums.lock().unwrap_or_else(|e| e.into_inner());
    sums.right += usize::from(ok);
    sums.falsely += usize::from(falsely);
    sums.steps += did.len();
    sums.seconds += took;
    sums.lines += mind.lines - lines;
    sums.tokens += mind.tokens - tokens;
    println!(
        "{} {took:.0} s {} => {end:?}",
        match (ok, falsely) {
            (true, _) => "ok   ",
            (_, true) => "FALSE",
            _ => "no   ",
        },
        task.say
    );
    if !ok {
        println!("      {}", mind.last.join(" | "));
    }
    if !yes.0.is_empty() {
        println!("      asked: {}", yes.0.join(" | "));
    }
}

/// A reply from an OpenAI-style server at `at` (host:port).
fn http(at: &str, model: &str, messages: &[Value]) -> std::result::Result<(String, usize), String> {
    let body = json!({"model": model, "messages": messages, "temperature": 0, "max_tokens": 160, "stop": ["\n\n"],
        "cache_prompt": true, "chat_template_kwargs": {"enable_thinking": false}})
    .to_string();
    let mut s = std::net::TcpStream::connect(at).map_err(|e| e.to_string())?;
    write!(
        s,
        "POST /v1/chat/completions HTTP/1.0\r\nHost: {at}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let mut all = String::new();
    s.read_to_string(&mut all).map_err(|e| e.to_string())?;
    let (_, json) = all.split_once("\r\n\r\n").ok_or("no answer")?;
    let v: Value = serde_json::from_str(json).map_err(|e| format!("{e}: {json}"))?;
    let said = v["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| json.to_string())?;
    let n = v["usage"]["prompt_tokens"].as_u64().unwrap_or_default();
    Ok((said.to_string(), n as usize))
}
