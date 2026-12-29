//! The copies of the databases and settings Fusion saves before an update (`fusion_stores::before_update`, ADR-147):
//! `fusion copies`, and `/api/before-updates…` for System › Backups.

use std::process::ExitCode;
use std::sync::Arc;

use fusion_config::Env;
use fusion_reads::api::{Api, Reply, Request};
use fusion_stores::before_update as B;
use serde_json::{Value, json};

pub const ROUTES: [&str; 2] = [
    "GET /api/before-updates",
    "POST /api/before-updates/{id}/restore",
];

const USAGE: &str = "usage: fusion copies [list | go-back ID | skip]

Before an update changes anything, Fusion saves a copy of its databases and settings, and keeps the last three.
Recordings, pictures, documents and other large files aren't in them, nor are passwords and keys.

  list         the copies there are, newest first
  go-back ID   put a copy back (what's here now is saved as a copy first); quit Fusion before
  skip         go on with this version without a copy, when there isn't room for one";

/// Commands that never open the databases, so they never wait for a copy. (`api` makes its own once it has the port,
/// and `ui` only passes calls on to it.)
const APART: [&str; 21] = [
    "grep",
    "api",
    "ui",
    "copies",
    "help",
    "hooks",
    "plugin",
    "market",
    "secrets",
    "prefs",
    "memory",
    "mesh",
    "sandbox",
    "python",
    "usage-stats",
    "train-remote",
    "send",
    "known",
    "menus",
    "photos",
    crate::photos::HELPER,
];

/// The value of `--name value` or `--name=value`.
pub fn option(words: &[String], name: &str) -> Option<String> {
    let flag = format!("--{name}");
    words.iter().enumerate().find_map(|(i, w)| {
        if *w == flag {
            words.get(i + 1).cloned()
        } else {
            w.strip_prefix(&format!("{flag}=")).map(str::to_string)
        }
    })
}

/// Before a command that may open the databases: a copy when this program is new here. Some(status): it mustn't run.
pub fn before(words: &[String]) -> Option<ExitCode> {
    if words
        .first()
        .is_some_and(|w| APART.contains(&w.as_str()) || w == "--version" || w == "-V")
        || words.iter().any(|w| w == "-h" || w == "--help")
    {
        return None;
    }
    match B::before_anything(
        &Env::process(),
        option(words, "config"),
        option(words, "db"),
    ) {
        // (only a server has a log to say it in)
        Ok(said) => {
            if let Some(m) = said.filter(|_| words.is_empty() || words[0] == "serve") {
                eprintln!("fusion: {m}");
            }
            None
        }
        Err(e) => {
            eprintln!("fusion: {e}");
            Some(ExitCode::FAILURE)
        }
    }
}

/// `fusion copies …`
pub fn command(words: &[String]) -> ExitCode {
    let done = B::Copies::of(&Env::process(), None, None)
        .map_err(|e| e.message)
        .and_then(|c| act(&c, words));
    match done {
        Ok(code) => code,
        Err(e) => {
            eprintln!("fusion copies: {e}");
            ExitCode::FAILURE
        }
    }
}

fn act(c: &B::Copies, words: &[String]) -> Result<ExitCode, String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] => {
            let all = c.list();
            if all.is_empty() {
                println!("No copies yet: Fusion saves one before each update.");
            }
            for v in &all {
                println!(
                    "{}  {:>8.1} MB  {}",
                    v["id"].as_str().unwrap_or_default(),
                    v["bytes"].as_f64().unwrap_or(0.0) / 1e6,
                    match v["why"].as_str() {
                        Some("update") => "before an update",
                        _ => "before going back to an older copy",
                    }
                );
            }
        }
        ["go-back", id] => {
            c.ask_to_go_back(id).map_err(|e| e.message)?;
            if B::in_use(c) {
                println!(
                    "Fusion is open. The copy goes in place when it starts next: quit it and open it again."
                );
            } else if let Some(said) = B::go_back_if_asked(&Env::process(), None, None)? {
                println!("{said}");
            }
        }
        ["skip"] => {
            c.skip(&B::this_program()).map_err(|e| e.message)?;
            println!("Fusion goes on without a copy this time.");
        }
        ["-h" | "--help" | "help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `/api/before-updates…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let place = crate::place::get();
    let copies = B::Copies::of(&api.env, place.config.clone(), place.db.clone())?;
    if route == "GET /api/before-updates" {
        let shown: Vec<Value> = copies
            .list()
            .iter()
            .map(|v| json!({"id": v["id"], "at": v["at"], "why": v["why"], "bytes": v["bytes"]}))
            .collect();
        return Ok(crate::dictionary::answer(
            &json!({"copies": shown, "keep": B::KEEP}),
        ));
    }
    let id = req.params.get("id").map(String::as_str).unwrap_or_default();
    if let Err(e) = copies.ask_to_go_back(id) {
        return Ok(fusion_reads::api::fail(&e.message, 404));
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(400));
        fusion_server::ask_restart();
    });
    Ok(crate::dictionary::answer(&json!({"restarting": true})))
}
