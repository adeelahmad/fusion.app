//! The phone's own code from a command line, for `rust/tools/phone_e2e.py`: what the iPhone app and its keyboard do
//! against a real Fusion, but for the screen.
//!
//! `try_phone <folder> <host:port> <do> [words]`. Every address is dialled at `host:port` (the mesh's own address
//! isn't there without a phone on the mesh). Prints one JSON line; exit 1 with Fusion's or the phone's own words.

use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_phone::client::{Answer, Call, Client, Http, pair};
use fusion_phone::screens::{self, Here};
use fusion_phone::store::{Folder, Secrets};
use fusion_phone::when::Clock;
use fusion_phone::{link, now_ms, outbox, sync};
use serde_json::{Value, json};

struct Dial(String);

impl Http for Dial {
    fn send(&self, call: &Call) -> Result<Answer, String> {
        let rest = call.url.split_once("://").ok_or("no address")?.1;
        let (host, path) = rest.split_once('/').ok_or("no path")?;
        let body = call.body.as_deref().unwrap_or_default();
        let mut head = format!(
            "{} /{path} HTTP/1.0\r\nHost: {host}\r\nContent-Type: {}\r\nContent-Length: {}\r\n",
            call.method,
            call.kind,
            body.len()
        );
        if let Some(t) = &call.token {
            let _ = write!(head, "Authorization: Bearer {t}\r\n");
        }
        let said = |e: std::io::Error| e.to_string();
        let mut s = TcpStream::connect(&self.0).map_err(said)?;
        s.set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(said)?;
        s.write_all(format!("{head}\r\n").as_bytes())
            .and_then(|()| s.write_all(body))
            .map_err(said)?;
        let mut all = Vec::new();
        s.read_to_end(&mut all).map_err(said)?;
        let cut = all
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or("no answer")?;
        let status = std::str::from_utf8(&all[..cut])
            .ok()
            .and_then(|h| h.split(' ').nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or("no status")?;
        Ok(Answer {
            status,
            body: all[cut + 4..].to_vec(),
        })
    }
}

/// The keychain's stand-in: a file.
struct Token(PathBuf);

impl Secrets for Token {
    fn token(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }
    fn set_token(&self, token: Option<&str>) -> Result<(), String> {
        match token {
            Some(t) => std::fs::write(&self.0, t),
            None => std::fs::remove_file(&self.0),
        }
        .map_err(|e| e.to_string())
    }
}

fn run(args: &[String]) -> Result<Value, String> {
    let [dir, at, what, rest @ ..] = args else {
        return Err("try_phone <folder> <host:port> <do> [words]".into());
    };
    let words = rest.join(" ");
    let dir = Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (folder, secrets, http) = (Folder::new(dir), Token(dir.join("token")), Dial(at.clone()));
    let client = || {
        let account = folder.account().ok_or("not paired")?;
        let token = secrets.token().ok_or("no token")?;
        Ok::<_, String>(Client::new(&http, &account, &token))
    };
    Ok(match what.as_str() {
        "pair" => {
            let (account, token) = pair(&http, &link::parse(&words)?, "Test phone", "iPhone")
                .map_err(|e| e.to_string())?;
            folder.joined(&account)?;
            secrets.set_token(Some(&token))?;
            json!({"name": account.name, "addresses": account.addresses})
        }
        "sync" => {
            let done = sync::sync(&folder, &secrets, &http).map_err(|e| e.to_string())?;
            json!({"came": done.came, "refused": done.refused, "clips": folder.clips()})
        }
        "add" => {
            let mut e = serde_json::from_str::<Value>(&words).map_err(|e| e.to_string())?;
            e["made"] = json!(now_ms());
            e["updated"] = json!(now_ms());
            let e = serde_json::from_value(e).map_err(|e| e.to_string())?;
            json!(
                folder
                    .dictionary(|s| s.add(e).map_err(|e| e.to_string()))?
                    .0
            )
        }
        "delete" => {
            folder.dictionary(|s| s.delete(&words, now_ms()).map_err(|e| e.to_string()))?;
            json!({})
        }
        "words" => json!(folder.look()?.entries().collect::<Vec<_>>()),
        "archive" => {
            let found = client()?.archive(&words, 5).map_err(|e| e.to_string())?;
            json!(found.iter().map(|f| &f.text).collect::<Vec<_>>())
        }
        "clips" => json!(client()?.clips(&words, 5).map_err(|e| e.to_string())?),
        "clip" => json!(client()?.clip_text(&words).map_err(|e| e.to_string())?),
        // a screen as the app shows it: {"Library": {"tab": "all", "page": 1, "day": ""}}, "Home"
        "screen" => {
            let go = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let account = folder.account();
            let waiting = outbox::waiting(&folder);
            let here = Here {
                account: account.as_ref(),
                clock: Clock {
                    now: now_ms() / 1000,
                    offset: |_| 0,
                },
                waiting: &waiting,
            };
            json!(match client() {
                Ok(c) => screens::load(&go, &c, &here).map_err(|e| e.to_string())?,
                Err(_) => screens::at_once(&go, &here),
            })
        }
        "tell" => {
            let t = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            screens::tell(&client()?, &t).map_err(|e| e.to_string())?;
            json!({})
        }
        "keep" => {
            let from = Path::new(&words);
            let name = from.file_name().unwrap_or_default().to_string_lossy();
            outbox::copy(&folder, &format!("k{}", now_ms()), &name, from)?;
            json!(outbox::waiting(&folder).len())
        }
        "send" => json!(outbox::send(&folder, &client()?, &|_, _| {}).map_err(|e| e.to_string())?),
        // how big an answer is, and how it begins
        "bytes" => {
            let b = client()?.bytes(&words).map_err(|e| e.to_string())?;
            json!({"size": b.len(), "starts": b.iter().take(4).collect::<Vec<_>>()})
        }
        "account" => {
            let had = folder.account().ok_or("not paired")?;
            json!(client()?.hello(&had).map_err(|e| e.to_string())?)
        }
        "leave" => {
            client()?.leave().map_err(|e| e.to_string())?;
            json!({})
        }
        other => return Err(format!("{other}?")),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            println!("{}", json!({ "error": e }));
            std::process::exit(1);
        }
    }
}
