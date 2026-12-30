//! The phone's own code from a command line, for `rust/tools/phone_e2e.py`: what the iPhone app and its keyboard do
//! against a real Fusion, but for the screen.
//!
//! `try_phone <folder> <host:port> <do> [words]`. Every address is dialled at `host:port` (the mesh's own address
//! isn't there without a phone on the mesh). With `LOSE=1` each change arrives and its answer gets lost. Prints one JSON line; exit 1 with Fusion's or the phone's own words.

use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fusion_phone::changes;
use fusion_phone::client::{Account, Answer, Call, Client, Http, Problem, pair};
use fusion_phone::kept::{Kept, notice};
use fusion_phone::keyboard::Order;
use fusion_phone::links::{self, Link};
use fusion_phone::offline::Offline;
use fusion_phone::quick::{self, Quick, With};
use fusion_phone::screens::{self, For, Here};
use fusion_phone::store::{Folder, Secrets};
use fusion_phone::stream::Stream;
use fusion_phone::talk::{Fusion, RATE, Stage, Talk};
use fusion_phone::when::Clock;
use fusion_phone::{link, narrow, now_ms, outbox, outside, review, sent, sync, tape};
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
        if call.method != "GET" && std::env::var_os("LOSE").is_some() {
            return Err("the connection broke".into());
        }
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

/// A conversation's way to Fusion.
struct Paired(Dial, Account, String);

impl Fusion for Paired {
    fn with(
        &self,
        work: &mut dyn FnMut(&Client<'_>) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        work(&Client::new(&self.0, &self.1, &self.2))
    }
}

/// The device's voice and screen: what would be read aloud.
#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl Stage for Told {
    fn changed(&self) {}
    fn say(&self, words: &str) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(words.into());
    }
    fn hush(&self) {}
    fn speaking(&self) -> bool {
        false
    }
}

/// Say a WAV to Fusion as the microphone would, and wait for the answer.
fn talk(with: Paired, wav: &str) -> Result<Value, String> {
    let (x, rate) = fusion_voice::wav::decode(&std::fs::read(wav).map_err(|e| e.to_string())?)?;
    let mut sound = fusion_voice::wav::resample(&x, rate, 16_000);
    // (a pause ends it)
    sound.extend(vec![0.0; RATE * 3 / 2]);
    let told = Arc::new(Told::default());
    let t = Talk::new(Arc::new(with), told.clone(), "en-AU");
    t.microphone(true);
    let mut live = Vec::new();
    for piece in sound.chunks(RATE / 10) {
        t.sound(piece);
        std::thread::sleep(Duration::from_millis(100));
        let now = t.shown().now;
        if !now.is_empty() && live.last() != Some(&now) {
            live.push(now);
        }
    }
    for _ in 0..600 {
        let s = t.shown();
        if s.lines.len() >= 2 && s.doing.starts_with("Listening") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let lines: Vec<_> = t
        .shown()
        .lines
        .iter()
        .map(|l| json!([format!("{:?}", l.who), l.text]))
        .collect();
    let read = told.0.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(json!({"live": live, "lines": lines, "read": *read}))
}

fn client_of(folder: &Folder, secrets: &Token) -> Result<(Account, String), String> {
    Ok((
        folder.account().ok_or("not paired")?,
        secrets.token().ok_or("no token")?,
    ))
}

fn run(args: &[String]) -> Result<Value, String> {
    let [dir, at, what, rest @ ..] = args else {
        return Err("try_phone <folder> <host:port> <do> [words]".into());
    };
    let words = rest.join(" ");
    let dir = Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (folder, secrets, http) = (Folder::new(dir), Token(dir.join("token")), Dial(at.clone()));
    let kept = Kept::new(&dir.join("kept"), "test");
    let offline = Offline::new(&dir.join("offline"), "test");
    let client = || {
        let account = folder.account().ok_or("not paired")?;
        let token = secrets.token().ok_or("no token")?;
        Ok::<_, String>(Client::new(&http, &account, &token).keeping(&kept))
    };
    Ok(match what.as_str() {
        "pair" => {
            let (account, token) = pair(&http, &link::parse(&words)?, "Test phone", "iPhone")
                .map_err(|e| e.to_string())?;
            folder.joined(&account)?;
            secrets.set_token(Some(&token))?;
            json!({"name": account.name, "addresses": account.addresses})
        }
        // a part of a file, as the player fetches it: `<from> <bytes> <call>`
        "part" => {
            let [from, size, call] = rest else {
                return Err("part <from> <bytes> <call>".into());
            };
            let of = |n: &String| n.parse::<u64>().map_err(|e| e.to_string());
            let (from, size) = (of(from)?, of(size)?);
            let (a, t) = client_of(&folder, &secrets)?;
            let c = Client::new(&http, &a, &t);
            let p = c.part(call, from, size).map_err(|e| e.to_string())?;
            let sum: u64 = p.bytes.iter().map(|b| u64::from(*b)).sum();
            json!({"kind": p.kind, "of": p.of, "bytes": p.bytes.len(), "sum": sum, "locks": c.locks()})
        }
        // how the player gets a recording or video, and one in pieces for as long as this isn't told to stop (its
        // standard input closed): `<id> hear|watch|whole`
        "play" => {
            let [id, to] = rest else {
                return Err("play <id> hear|watch|whole".into());
            };
            let to = match to.as_str() {
                "hear" => For::Hearing,
                "watch" => For::Watching,
                _ => For::Whole,
            };
            let (a, t) = client_of(&folder, &secrets)?;
            let p =
                screens::plays(&Client::new(&http, &a, &t), id, to).map_err(|e| e.to_string())?;
            let mut said =
                json!({"call": p.call, "pieces": p.pieces, "film": p.film, "watch": p.watch});
            if p.pieces {
                let s = Stream::open(move |part| {
                    Client::new(&http, &a, &t).fresh(&format!("{}&part={part}", p.call))
                })?;
                said["at"] = json!(s.address());
                println!("{said}");
                let _ = std::io::stdin().read_to_end(&mut Vec::new());
                said = json!({"carries": s.carries()});
            }
            said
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
        // what the pencil does (ADR-174), as the keyboard finds it on the phone after a sync
        "templates" => json!(folder.templates()),
        // {"id": "fix", "text": "..."} or {"ask": "...", "text": "..."}
        "reword" => {
            let v: Value = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let word = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            let order = Order {
                id: word("id"),
                ask: word("ask"),
                text: word("text"),
                ..Order::default()
            };
            let (text, by) = client()?
                .reword(&order, &|| false)
                .map_err(|e| e.to_string())?;
            json!({"text": text, "by": by})
        }
        "clips" => json!(client()?.clips(&words, 5).map_err(|e| e.to_string())?),
        "clip" => json!(client()?.clip_text(&words).map_err(|e| e.to_string())?),
        // a screen as the app shows it: {"Library": {"tab": "all", "page": 1, "day": ""}}, "Home"
        "screen" => {
            let go = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let account = folder.account();
            let waiting = outbox::waiting(&folder);
            let files = offline.all();
            let here = Here {
                account: account.as_ref(),
                clock: Clock {
                    now: now_ms() / 1000,
                    offset: |_| 0,
                },
                waiting: &waiting,
                offline: &files,
            };
            json!(match client() {
                Ok(c) => {
                    let mut page = screens::load(&go, &c, &here).map_err(|e| e.to_string())?;
                    page.away = notice(
                        kept.is_away(),
                        c.old(),
                        changes::waiting(&folder),
                        &here.clock,
                    );
                    page
                }
                Err(_) => screens::at_once(&go, &here),
            })
        }
        // a file kept on the device, taken off it, and what's in the one kept
        "keep-file" => {
            let v: Value = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let of = |k: &str| v[k].as_str().unwrap_or_default();
            offline.keep(&client()?, of("call"), of("name"))?;
            json!({})
        }
        "let-go" => {
            offline.let_go(&words)?;
            json!({})
        }
        "kept-file" => {
            let at = offline.at(&words).ok_or("not kept")?;
            json!({"text": std::fs::read_to_string(at).map_err(|e| e.to_string())?})
        }
        // what a sheet to pick from lists
        "choices" => {
            let among = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            json!({"choices": review::choices(&client()?, &among).map_err(|e| e.to_string())?})
        }
        // what can be done with these files at once
        "several" => json!(narrow::several(rest)),
        "tell" => {
            let t = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            screens::tell(&client()?, &t).map_err(|e| e.to_string())?;
            json!({})
        }
        // a tap in the app: told now, or once the computer is back
        "change" => {
            let t = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let told = changes::tell(&folder, &client()?, &t).map_err(|e| e.to_string())?;
            json!({"waits": told == changes::Told::Waits, "waiting": changes::waiting(&folder)})
        }
        "changes" => {
            let sent = changes::send(&folder, &client()?).map_err(|e| e.to_string())?;
            json!({"sent": sent, "refused": changes::refused(&folder), "waiting": changes::waiting(&folder)})
        }
        // what Siri, a shortcut and the Watch ask: {"do": "ask", "words": "..."}
        "quick" => {
            let q: Quick = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let account = folder.account();
            let c = client();
            let with = With {
                folder: &folder,
                fusion: c.as_ref().ok().zip(account.as_ref()),
                id: format!("q{}", now_ms()),
            };
            json!(quick::run(&q, &with))
        }
        // what the widgets, a notice and the device's search get (ADR-187)
        "outside" => {
            outside::Outside::change(&folder, |o| o.notices = true)?;
            let (account, c) = (folder.account().ok_or("not paired")?, client()?);
            let said = |p: Problem| format!("{p:?}");
            let clock = Clock {
                now: now_ms() / 1000,
                offset: |_| 0,
            };
            let l = outside::look(&folder, &c, &account, &clock).map_err(said)?;
            let glance = std::fs::read(dir.join(outside::GLANCE)).map_err(|e| e.to_string())?;
            let all = outside::entries(&c).map_err(said)?;
            json!({
                "glance": serde_json::from_slice::<Value>(&glance).map_err(|e| e.to_string())?,
                "notice": l.notice.map(|n| json!([n.title, n.body, n.decide])),
                "due": l.due.iter().map(|d| json!([d.text, d.day])).collect::<Vec<_>>(),
                "search": all.iter().map(|e| json!([e.link, e.title, e.text])).collect::<Vec<_>>(),
            })
        }
        // a link another app opens, and where its answer would go once the owner says yes
        "link" => match links::parse(&words)? {
            Link::Pair(_) => json!({"pair": true}),
            Link::Dictate => json!({"dictate": true}),
            Link::Open(go) => json!({ "open": go }),
            Link::Add { what, .. } => json!({"add": what.shown()}),
            Link::Answer { what, back } => {
                let account = folder.account();
                let c = client();
                let with = With {
                    folder: &folder,
                    fusion: c.as_ref().ok().zip(account.as_ref()),
                    id: format!("q{}", now_ms()),
                };
                json!({"who": back.who(), "goes": back.told(&quick::run(&what, &with))})
            }
        },
        "keep" => {
            let from = Path::new(&words);
            let name = from.file_name().unwrap_or_default().to_string_lossy();
            outbox::copy(&folder, &format!("k{}", now_ms()), &name, from)?;
            json!(outbox::waiting(&folder).len())
        }
        // a file added from a folder's own screen: it goes to that folder
        "keep-in" => {
            let v: Value = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let from = Path::new(v["file"].as_str().unwrap_or_default());
            let go: fusion_phone::page::Go =
                serde_json::from_value(v["screen"].clone()).map_err(|e| e.to_string())?;
            let name = from.file_name().unwrap_or_default().to_string_lossy();
            let id = format!("k{}", now_ms());
            sent::put(&folder, std::slice::from_ref(&id), &[], &sent::on(&go))?;
            outbox::copy(&folder, &id, &name, from)?;
            json!(outbox::waiting(&folder).len())
        }
        // a recording as it's made: each part sent as soon as it's there. `left`: the app is closed before it's stopped
        "tape" => {
            let v: Value = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let about: tape::About =
                serde_json::from_value(v["about"].clone()).map_err(|e| e.to_string())?;
            let t = tape::Tape::begin(&folder, &format!("t{}", now_ms()), &about)?;
            for part in v["parts"].as_array().into_iter().flatten() {
                let part = Path::new(part.as_str().unwrap_or_default());
                std::fs::copy(part, t.next_part(about.how)).map_err(|e| e.to_string())?;
                let _ = outbox::send_live(&t, &client()?);
            }
            if v["left"] != true {
                t.end()?;
            }
            json!({"sent": t.sent()})
        }
        // the app opens again
        "recover" => json!(tape::recover(&folder)),
        // a note, people, tags and a collection (as JSON): with everything that waits, or written once it has left
        "with" | "send-then-with" => {
            let with: sent::With = serde_json::from_str(&words).map_err(|e| e.to_string())?;
            let ids: Vec<String> = outbox::waiting(&folder).into_iter().map(|w| w.id).collect();
            if what == "with" {
                sent::put(&folder, &ids, &[], &with)?;
            } else {
                let c = client()?;
                let gone = outbox::send(&folder, &c, &|_, _| {}).map_err(|e| e.to_string())?;
                sent::put(&folder, &ids, &gone, &with)?;
                outbox::send(&folder, &c, &|_, _| {}).map_err(|e| e.to_string())?;
            }
            json!(ids.len())
        }
        "to-pick" => {
            sent::refresh(&folder, &client()?).map_err(|e| e.to_string())?;
            let c = sent::choices(&folder);
            json!({"people": c.people, "tags": c.tags, "collections": c.collections})
        }
        // whether Fusion has this file of the device's
        "known" => {
            let m = sent::mine(Path::new(&words))?;
            json!(sent::known(&client()?, &m).map_err(|e| e.to_string())?)
        }
        "send" => json!(
            outbox::send(&folder, &client()?, &|_, _| {})
                .map_err(|e| e.to_string())?
                .len()
        ),
        // how big an answer is, and how it begins
        "talk" => {
            let account = folder.account().ok_or("not paired")?;
            let token = secrets.token().ok_or("no token")?;
            talk(Paired(Dial(at.clone()), account, token), &words)?
        }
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
