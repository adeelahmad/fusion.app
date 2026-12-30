//! `fusion chats`: chats from the command line (ADR-116). Lists them, brings them in from other apps (ADR-220), exports
//! them (JSON in the OpenAI messages shape, JSON Lines, Markdown, HTML, PDF, or as ChatGPT and ShareGPT have them; one,
//! several or all, a file each or together),
//! says what the AI read in them, and makes a collection of that. It reads the catalogue and Ask's own store
//! directly, so the app needn't be running.

use std::process::ExitCode;

use fusion_ask::export::{Format, Options};
use serde_json::{Value, json};

const USAGE: &str = "usage: fusion chats ls
       fusion chats import PATH...
       fusion chats export <ids|all> [--format md|json|jsonl|html|pdf|chatgpt|sharegpt] [--combine] [--no-system] [--no-steps] [-o FILE]
       fusion chats read <ids|all> [--cited]
       fusion chats collect <ids|all> [--name NAME] [--cited]

import brings in what ChatGPT, Claude or Google (Gemini, by Takeout) sent you: the zip as it is, a folder, or a file of
chats as JSON or JSON Lines. The same export again changes nothing.
<ids> are chat numbers (fusion chats ls), like 3 or 3,7,12; all is every chat, starred the ones with a star, and
from:chatgpt, from:claude, from:gemini or from:fusion one app's.
export writes one file (a zip when several are exported without --combine) into this folder, or to -o FILE.
json is the OpenAI chat messages shape (system, user, assistant with tool_calls, tool); jsonl is one
{\"messages\": [...]} row per conversation, ready as a dataset. chatgpt is ChatGPT's own conversations.json, which other
apps can bring in; sharegpt is the shape many trainers read.";

struct Args {
    chats: Option<String>,
    format: Option<String>,
    combine: bool,
    system: bool,
    steps: bool,
    out: Option<String>,
    cited: bool,
    name: Option<String>,
}

fn parse(words: &[String]) -> Result<Args, String> {
    let mut a = Args {
        chats: None,
        format: None,
        combine: false,
        system: true,
        steps: true,
        out: None,
        cited: false,
        name: None,
    };
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match w.as_str() {
            "--format" | "-f" => a.format = Some(value(w)?),
            "--combine" => a.combine = true,
            "--no-system" => a.system = false,
            "--no-steps" => a.steps = false,
            "-o" | "--out" => a.out = Some(value(w)?),
            "--cited" => a.cited = true,
            "--name" => a.name = Some(value(w)?),
            f if f.starts_with('-') => return Err(format!("{f} isn't an option here")),
            ids if a.chats.is_none() => a.chats = Some(ids.to_string()),
            more => {
                return Err(format!(
                    "one list of conversations, like 3,7,12 ({more:?} is extra)"
                ));
            }
        }
    }
    Ok(a)
}

fn fail(e: impl std::fmt::Display) -> ExitCode {
    eprintln!("fusion chats: {e}");
    ExitCode::FAILURE
}

pub fn command(words: &[String]) -> ExitCode {
    let Some(sub) = words.first().map(String::as_str) else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };
    if matches!(sub, "-h" | "--help" | "help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if sub == "import" {
        let (flags, paths): (Vec<_>, Vec<_>) =
            words[1..].iter().cloned().partition(|w| w.starts_with('-'));
        if paths.is_empty() || !flags.is_empty() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        let ask = match fusion_ask::Ask::new(fusion_config::env::Env::process()) {
            Ok(a) => a,
            Err(e) => return fail(e),
        };
        return match crate::chats_in::command(&ask, &paths) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => fail(e),
        };
    }
    let a = match parse(&words[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("fusion chats: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let ask = match fusion_ask::Ask::new(fusion_config::env::Env::process()) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    let chats = json!(a.chats.clone().unwrap_or_default());
    let need_chats = || {
        if a.chats.is_none() {
            eprintln!(
                "fusion chats: which conversations? Give their numbers (3,7,12) or all\n{USAGE}"
            );
            return Err(ExitCode::from(2));
        }
        Ok(())
    };
    match sub {
        "ls" | "list" => match ask.chat_list() {
            Ok(Value::Array(list)) if list.is_empty() => {
                println!("No chats yet.");
                ExitCode::SUCCESS
            }
            Ok(Value::Array(list)) => {
                for c in list {
                    println!(
                        "{:>6}  {}  {:>3} question{}  {:<8} {}{}",
                        c["id"],
                        fusion_ask::export::when(c["updated"].as_f64().unwrap_or(0.0)),
                        c["questions"],
                        if c["questions"] == 1 { " " } else { "s" },
                        c["source"].as_str().unwrap_or_default(),
                        if c["starred"] == true { "* " } else { "" },
                        c["title"].as_str().unwrap_or_default()
                    );
                }
                ExitCode::SUCCESS
            }
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => fail(e.0),
        },
        "export" => {
            if let Err(c) = need_chats() {
                return c;
            }
            let format = match a.format.as_deref().map(Format::parse) {
                None => Format::Markdown,
                Some(Some(f)) => f,
                Some(None) => {
                    eprintln!(
                        "fusion chats: formats are md, json, jsonl, html, pdf, chatgpt and sharegpt"
                    );
                    return ExitCode::from(2);
                }
            };
            let o = Options {
                format,
                combine: a.combine,
                system: a.system,
                steps: a.steps,
            };
            let file = match ask.export_chats(&chats, &o) {
                Ok(f) => f,
                Err(e) => return fail(e.0),
            };
            let path = a.out.clone().unwrap_or_else(|| file.name.clone());
            if path == "-" {
                use std::io::Write as _;
                return match std::io::stdout().write_all(&file.bytes) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => fail(e),
                };
            }
            match std::fs::write(&path, &file.bytes) {
                Ok(()) => {
                    println!("Saved {path} ({} bytes).", file.bytes.len());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("couldn't write {path}: {e}")),
            }
        }
        "read" => {
            if let Err(c) = need_chats() {
                return c;
            }
            match ask.chats_read(&chats, a.cited) {
                Ok(v) => {
                    let files = v["files"].as_array().cloned().unwrap_or_default();
                    if files.is_empty() {
                        println!("The AI didn't open any file in these conversations.");
                    }
                    for f in files {
                        println!("#{}  {}", f["id"], f["name"].as_str().unwrap_or_default());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e.0),
            }
        }
        "collect" | "collection" => {
            if let Err(c) = need_chats() {
                return c;
            }
            let body = json!({"chats": chats, "name": a.name, "cited": a.cited});
            match ask.collection_from_chats(&body) {
                Ok(v) => {
                    println!(
                        "Made the collection \"{}\" (#{}) with {} file{}.",
                        v["name"].as_str().unwrap_or_default(),
                        v["id"],
                        v["count"],
                        if v["count"] == 1 { "" } else { "s" }
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e.0),
            }
        }
        other => {
            eprintln!("fusion chats: {other:?} isn't a chats command\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
