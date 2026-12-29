//! Where Fusion's home folder is (ADR-188): the look before anything is opened ([`gate`]), `fusion home`, and
//! `/api/home…` for Settings › Storage. The move itself is `fusion_stores::home_move`.
//!
//! A home on a drive that isn't connected is waited for: a server says so on its port and goes on when the drive is back,
//! any other command stops. No new home is ever made in its place.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fusion_config::homeplace::{self as H, State};
use fusion_config::{Env, ports};
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_stores::home_move as M;
use serde_json::{Value, json};

pub const ROUTES: [&str; 6] = [
    "GET /api/home",
    "POST /api/home/check",
    "POST /api/home/move",
    "POST /api/home/finish",
    "POST /api/home/stop",
    "POST /api/home/forget-old",
];

const USAGE: &str = "usage: fusion home [status | move FOLDER | back | go-on | stop | use FOLDER | forget-old [FOLDER]]

Where Fusion keeps everything of its own: databases, settings, models, the files it makes.

  status             where it is, what it takes, and how far a move is
  move FOLDER        move it there: every file is copied and checked, then Fusion switches; the old folder is kept
  back               move it back to its usual place
  go-on              go on with a move that stopped
  stop               stop a move, and take away what it copied
  use FOLDER         use a Fusion folder that's there already (its drive has another name now, or an old copy)
  forget-old FOLDER  delete a folder a move left behind; without FOLDER, list them";

/// Headers of a request that came through a tunnel or another server.
pub const PASSED_ON: [&str; 3] = ["forwarded", "x-forwarded-for", "cf-connecting-ip"];

/// What a program does while the home can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    /// `missing` (its drive isn't connected) or `moving` (the last of a move is being done).
    pub why: &'static str,
    pub said: String,
    pub done: u64,
    pub total: u64,
}

impl Away {
    pub fn to_json(&self) -> Value {
        json!({"error": self.said, "home": self.why, "done": self.done, "total": self.total})
    }

    /// What someone gets who asks over the network, before any sign-in: that it waits, not for which folder.
    /// `headers` are the request's, their names in small letters.
    pub fn for_asker<'a>(mut self, headers: impl IntoIterator<Item = (&'a str, &'a str)>) -> Away {
        let (mut here, mut away) = (false, false);
        for (name, value) in headers {
            match name {
                // (the web app's server says which name it was asked by)
                "host" | "x-forwarded-host" => {
                    let name = match value.strip_prefix('[') {
                        Some(v6) => v6.split(']').next().unwrap_or(""),
                        None => value.split(':').next().unwrap_or(""),
                    };
                    here = true;
                    away |= !matches!(name, "localhost" | "127.0.0.1" | "::1");
                }
                _ if PASSED_ON.contains(&name) => away = true,
                _ => {}
            }
        }
        if self.why == "missing" && (!here || away) {
            self.said = "Fusion's folder is on a drive that isn't connected. Connect it to the computer Fusion runs on, \
                         and Fusion goes on by itself."
                .into();
        }
        self
    }

    /// A page that says so, and looks again every few seconds.
    pub fn page(&self) -> String {
        let (title, more) = if self.why == "moving" {
            let share = (self.done * 100)
                .checked_div(self.total)
                .unwrap_or(0)
                .min(100);
            (
                "Moving Fusion’s folder",
                format!(
                    "<p><progress max=\"100\" value=\"{share}\" aria-label=\"Moved\"></progress></p>"
                ),
            )
        } else {
            ("Fusion is waiting for its drive", String::new())
        };
        format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"3\">\
             <meta name=\"viewport\" content=\"width=device-width\"><meta name=\"color-scheme\" content=\"light dark\">\
             <title>{title}</title><style>body{{font:16px/1.5 system-ui,sans-serif;max-width:36em;margin:18vh auto;\
             padding:0 1.5em}}h1{{font-size:1.5em}}progress{{width:100%}}</style><main><h1>{title}</h1><p>{}</p>{more}</main>",
            escaped(&self.said)
        )
    }
}

fn escaped(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Whether the home can't be used now, and why.
pub fn away(home: &Path) -> Option<Away> {
    let at = H::address(home);
    // (held only while the last of a move is done; one left by a crash can be locked)
    if let Ok(f) = std::fs::File::open(H::lock_file(&at))
        && matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock))
    {
        let (done, total) = M::Moving::load(home).map_or((0, 0), |m| (m.done, m.total));
        return Some(Away {
            why: "moving",
            said: "The last of the move is being done. Fusion goes on by itself when every file is checked.".into(),
            done,
            total,
        });
    }
    match H::look(home) {
        Ok(State::Missing { to }) => Some(Away {
            why: "missing",
            said: H::missing(&to),
            done: 0,
            total: 0,
        }),
        Ok(_) => None,
        Err(e) => Some(Away {
            why: "missing",
            said: e.to_string(),
            done: 0,
            total: 0,
        }),
    }
}

/// Commands that say nothing about the home.
fn apart(words: &[String]) -> bool {
    words
        .iter()
        .any(|w| matches!(w.as_str(), "-h" | "--help" | "--version" | "-V"))
        || words.first().is_some_and(|w| w == "help")
}

/// Before anything of the home is read: a switch that was cut short is finished, a home that isn't there is waited for (or
/// the command stops), and the last of a move is done when the API starts. Some(status): the program mustn't go on.
pub fn gate(words: &[String]) -> Option<ExitCode> {
    if apart(words) {
        return None;
    }
    let home = H::home(&Env::process());
    if !home.is_absolute() {
        return None;
    }
    let first = words.first().map_or("serve", String::as_str);
    let own = first == "home";
    let serves = matches!(first, "serve" | "api" | "ui" | "watch");
    let mut door: Option<Door> = None;
    let mut told = String::new();
    loop {
        let moving = matches!(away(&home), Some(a) if a.why == "moving");
        if !moving && let Err(e) = H::settle(&home) {
            eprintln!("fusion: {}: {e}", H::address(&home).display());
        }
        let Some(a) = away(&home) else {
            break;
        };
        if own && a.why == "missing" {
            return Some(command(&home, &words[1..]));
        }
        if !serves {
            eprintln!("fusion: {}", a.said);
            return Some(ExitCode::FAILURE);
        }
        if told != a.said {
            eprintln!("fusion: {}", a.said);
            told.clone_from(&a.said);
        }
        if door.is_none() && first != "watch" {
            door = Door::open(words, first);
        }
        match &door {
            Some(d) => d.answer(&a, Duration::from_secs(1)),
            None => std::thread::sleep(Duration::from_secs(1)),
        }
    }
    drop(door);
    if !told.is_empty() {
        eprintln!("fusion: Fusion's folder is there again");
    }
    if first == "api" || words.iter().any(|w| w == "--api-only") {
        match M::finish(&home) {
            Ok(Some(said)) => eprintln!("fusion: {said}"),
            Ok(None) => {}
            Err(e) => eprintln!("fusion: moving Fusion's folder: {e}. It stays where it was"),
        }
    }
    M::tidy(&home);
    if let Err(e) = H::remember(&home) {
        eprintln!("fusion: {e}");
        return Some(ExitCode::FAILURE);
    }
    own.then(|| command(&home, &words[1..]))
}

/// The port of a server that waits, answered with why.
struct Door(std::net::TcpListener);

impl Door {
    fn open(words: &[String], first: &str) -> Option<Door> {
        let option = |n: &str| crate::copies::option(words, n);
        let port = option("port")
            .and_then(|p| p.parse().ok())
            .unwrap_or(if first == "api" { 8767u16 } else { 8765 });
        let host = option("host").unwrap_or_else(|| "127.0.0.1".into());
        let l = std::net::TcpListener::bind((host.as_str(), port)).ok()?;
        l.set_nonblocking(true).ok()?;
        Some(Door(l))
    }

    fn answer(&self, a: &Away, during: Duration) {
        let until = std::time::Instant::now() + during;
        while std::time::Instant::now() < until {
            let Ok((mut s, _)) = self.0.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
            let mut asked = [0u8; 4096];
            let n = s.read(&mut asked).unwrap_or(0);
            let text = String::from_utf8_lossy(&asked[..n]).into_owned();
            let headers: Vec<(String, &str)> = text
                .lines()
                .skip(1)
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim()))
                .collect();
            let a = a
                .clone()
                .for_asker(headers.iter().map(|(k, v)| (k.as_str(), *v)));
            let path = text.split(' ').nth(1).unwrap_or("/");
            let (kind, body) = if ["/api", "/media"].iter().any(|p| path.starts_with(p)) {
                ("application/json; charset=utf-8", a.to_json().to_string())
            } else {
                ("text/html; charset=utf-8", a.page())
            };
            let _ = write!(
                s,
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: \
                 no-store\r\nRetry-After: 3\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    }
}

/// The program that serves stops when the drive goes, and starts again waiting for it: nothing is written into a folder
/// that only looks like the home.
pub fn keep_watch() {
    let home = H::home(&Env::process());
    let Ok(State::Moved(_)) = H::look(&home) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("home-watch".into())
        .spawn(move || {
            let mut gone = 0;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                gone = if away(&home).is_some() { gone + 1 } else { 0 };
                if gone < 2 {
                    continue;
                }
                eprintln!(
                    "fusion: the drive Fusion's folder is on went away: stopping until it's back"
                );
                fusion_server::ask_restart();
                // (what's still open on that drive may never answer)
                std::thread::sleep(Duration::from_secs(15));
                std::process::exit(ports::RESTART);
            }
        });
}

/// The copying that's going, in this process.
struct Going {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

static GOING: Mutex<Option<Going>> = Mutex::new(None);
static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

fn progress(done: u64, total: u64) {
    DONE.store(done, Ordering::Relaxed);
    TOTAL.store(total, Ordering::Relaxed);
}

/// Copy in the background, then start again to finish, once nothing is being transcribed and no job is going.
fn copy_in_background(api: Arc<Api>, home: PathBuf) {
    let mut going = GOING.lock().unwrap_or_else(PoisonError::into_inner);
    if going.as_ref().is_some_and(|g| !g.thread.is_finished()) {
        return;
    }
    progress(0, 0);
    let stop = Arc::new(AtomicBool::new(false));
    let asked = stop.clone();
    let thread = std::thread::Builder::new()
        .name("home-move".into())
        .spawn(move || match M::copy(&home, &asked, &progress) {
            Ok(true) => {
                eprintln!(
                    "fusion: Fusion's folder is copied; the databases go when Fusion starts again"
                );
                while !asked.load(Ordering::Relaxed) {
                    let resting = fusion_reads::jobs::going().is_empty()
                        && api
                            .store()
                            .is_ok_and(|st| fusion_server::triage::inspect::busy(&st).is_empty());
                    if resting {
                        fusion_server::ask_restart();
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
            Ok(false) => {}
            Err(e) => eprintln!("fusion: moving Fusion's folder: {e}"),
        });
    if let Ok(thread) = thread {
        *going = Some(Going { stop, thread });
    }
}

fn stop_copying() {
    let going = GOING.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(g) = going {
        g.stop.store(true, Ordering::Relaxed);
        let _ = g.thread.join();
    }
}

/// A move that was going when Fusion stopped goes on.
pub fn start(api: Arc<Api>) {
    keep_watch();
    let home = H::home(&api.env);
    if M::Moving::load(&home).is_some_and(|m| m.stage == "copying") {
        copy_in_background(api, home);
    }
}

fn status(home: &Path) -> Result<Value, String> {
    let mut v = M::status(home)?;
    let copying = GOING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|g| !g.thread.is_finished());
    let total = TOTAL.load(Ordering::Relaxed);
    if copying && total > 0 && v["moving"]["stage"] == "copying" {
        v["moving"]["done"] = json!(DONE.load(Ordering::Relaxed));
        v["moving"]["total"] = json!(total);
    }
    v["drives"] = fusion_stores::places::drives(home)
        .iter()
        .filter(|d| !std::fs::metadata(d).is_ok_and(|m| m.permissions().readonly()))
        // (a network drive isn't offered: databases get damaged there)
        .filter(|d| {
            let db = d.join("x.db");
            matches!(fusion_catalogue::dbcare::risky_place(&db.to_string_lossy()), Ok(None))
        })
        .map(|d| {
            json!({
                "name": d.file_name().map_or_else(|| d.display().to_string(), |n| n.to_string_lossy().into()),
                "folder": d.join("Fusion").to_string_lossy(),
                "free": fusion_reads::storage::disk_free(d),
            })
        })
        .collect();
    Ok(v)
}

/// `/api/home…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    ROUTES.contains(&route).then(|| answer(api, route, req))
}

fn folder_in(env: &Env, req: &Request, key: &str) -> fusion_config::Result<PathBuf> {
    let body = pycompat::Py::Dict(req.json()?);
    let given = fusion_stores::backup::text_of(&body, key);
    Ok(PathBuf::from(fusion_config::path::expanduser(
        given.trim(),
        env,
    )))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let home = H::home(&api.env);
    let restart = || {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            fusion_server::ask_restart();
        });
    };
    let done: Result<(), String> = match route {
        "GET /api/home" => Ok(()),
        "POST /api/home/check" => {
            let folder = folder_in(&api.env, req, "folder")?;
            return Ok(match M::plan(&home, &folder) {
                Ok(p) => crate::dictionary::answer(&p.to_json()),
                Err(e) => fail(&e, 400),
            });
        }
        "POST /api/home/move" => {
            // (no folder: go on with the move that stopped)
            let folder = folder_in(&api.env, req, "folder")?;
            let begun = if folder.as_os_str().is_empty() {
                M::Moving::load(&home).ok_or_else(|| "say which folder to move it to".to_string())
            } else {
                M::begin(&home, &folder)
            };
            begun.map(|m| {
                if m.rename {
                    restart();
                } else {
                    copy_in_background(api.clone(), home.clone());
                }
            })
        }
        "POST /api/home/finish" => match M::Moving::load(&home) {
            Some(m) if m.stage == "ready" => {
                restart();
                Ok(())
            }
            _ => Err("the files aren't all copied yet".into()),
        },
        "POST /api/home/stop" => {
            stop_copying();
            M::cancel(&home)
        }
        _ => {
            let old = folder_in(&api.env, req, "path")?;
            M::forget_old(&home, &old.to_string_lossy())
        }
    };
    if let Err(e) = done {
        return Ok(fail(&e, 400));
    }
    Ok(match status(&home) {
        Ok(v) => crate::dictionary::answer(&v),
        Err(e) => fail(&e, 500),
    })
}

/// `fusion home …`
fn command(home: &Path, words: &[String]) -> ExitCode {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match act(home, &words) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("fusion home: {e}");
            ExitCode::FAILURE
        }
    }
}

fn full(folder: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(fusion_config::path::expanduser(folder, &Env::process()));
    std::path::absolute(&p).map_err(|e| format!("{folder}: {e}"))
}

fn act(home: &Path, words: &[&str]) -> Result<ExitCode, String> {
    match words {
        [] | ["status"] => show(home)?,
        ["move", folder] => begin(home, &full(folder)?)?,
        ["back"] => begin(home, &H::address(home))?,
        ["go-on"] => {
            let m = M::Moving::load(home).ok_or("no move has begun")?;
            go(home, &m)?;
        }
        ["stop"] => {
            if open(home) {
                ask("stop", &json!({}))?;
            } else {
                M::cancel(home)?;
            }
            println!("The move is stopped. Fusion's folder stays where it is.");
        }
        ["use", folder] => {
            // (with the drive away nothing can have it open)
            if matches!(H::look(home), Ok(State::Here | State::Moved(_))) && open(home) {
                return Err("Fusion is open. Quit it first".into());
            }
            println!("{}", M::use_folder(home, &full(folder)?)?);
        }
        ["forget-old"] => {
            let v = M::status(home)?;
            let olds = v["old"].as_array().cloned().unwrap_or_default();
            if olds.is_empty() {
                println!("No old folders.");
            }
            for o in olds {
                println!("{}", o["path"].as_str().unwrap_or_default());
            }
        }
        ["forget-old", folder] => {
            M::forget_old(home, &full(folder)?.to_string_lossy())?;
            println!("Deleted.");
        }
        ["-h" | "--help" | "help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn gb(v: &Value) -> String {
    fusion_stores::repository::size_text(v.as_u64().unwrap_or(0))
}

fn show(home: &Path) -> Result<(), String> {
    let v = M::status(home)?;
    let folder = v["folder"].as_str().unwrap_or_default();
    println!("Fusion's folder: {folder}");
    if v["moved"] == true {
        println!(
            "Its address:     {}",
            v["address"].as_str().unwrap_or_default()
        );
    }
    if v["missing"] == true {
        println!("{}", H::missing(Path::new(folder)));
        return Ok(());
    }
    println!(
        "It takes {}, with {} free on that disk.",
        fusion_stores::repository::size_text(M::weigh(Path::new(folder))),
        gb(&v["free"])
    );
    let m = &v["moving"];
    if !m.is_null() {
        println!(
            "Moving to {}: {} ({} of {}){}",
            m["to"].as_str().unwrap_or_default(),
            m["stage"].as_str().unwrap_or_default(),
            gb(&m["done"]),
            gb(&m["total"]),
            m["error"]
                .as_str()
                .filter(|e| !e.is_empty())
                .map(|e| format!("\n{e}"))
                .unwrap_or_default()
        );
    }
    for o in v["old"].as_array().into_iter().flatten() {
        println!(
            "Old folder, kept until you delete it: {} ({})",
            o["path"].as_str().unwrap_or_default(),
            gb(&o["bytes"])
        );
    }
    Ok(())
}

/// Whether a Fusion has this home's catalogue open.
fn open(home: &Path) -> bool {
    ["pytts.db", "fusion.db"].iter().any(|db| {
        let p = home.join(db);
        p.exists() && !fusion_catalogue::dbcare::in_use(&p.to_string_lossy()).is_empty()
    })
}

/// The running app does it.
fn ask(what: &str, body: &Value) -> Result<Value, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        crate::flowcli::app_api()?
            .post(&["api", "home", what], body)
            .await
            .map_err(|e| e.to_string())
    })
}

fn begin(home: &Path, folder: &Path) -> Result<(), String> {
    let p = M::plan(home, folder)?;
    if open(home) {
        ask("move", &json!({"folder": folder.to_string_lossy()}))?;
        println!(
            "Moving Fusion's folder to {}. Fusion goes on working while it copies, and starts again by itself to finish. How \
             far it is: fusion home",
            p.to.display()
        );
        return Ok(());
    }
    let m = M::begin(home, folder)?;
    go(home, &m)
}

fn go(home: &Path, m: &M::Moving) -> Result<(), String> {
    if open(home) {
        ask("move", &json!({}))?;
        println!("Fusion goes on with the move. How far it is: fusion home");
        return Ok(());
    }
    if !m.rename {
        println!("Copying to {}…", m.to.display());
        let shown = AtomicU64::new(0);
        M::copy(home, &AtomicBool::new(false), &|done, total| {
            let share = (done * 100).checked_div(total).unwrap_or(0);
            if shown.swap(share, Ordering::Relaxed) != share && share.is_multiple_of(10) {
                println!("{share}%");
            }
        })?;
    }
    if let Some(said) = M::finish(home)? {
        println!("{said}.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_waiting_server_says() {
        let a = Away {
            why: "missing",
            said: "in the drive “W<1>”".into(),
            done: 0,
            total: 0,
        };
        assert!(a.page().contains("W&lt;1&gt;") && a.page().contains("refresh"));
        assert_eq!(a.to_json()["home"], "missing");
        let m = Away {
            why: "moving",
            said: String::new(),
            done: 1,
            total: 4,
        };
        assert!(m.page().contains("value=\"25\""));
        assert!(apart(&["transcribe".into(), "--help".into()]) && !apart(&[]));
    }

    #[test]
    fn only_this_computer_hears_which_folder() {
        let a = Away {
            why: "missing",
            said: "/mnt/drive".into(),
            done: 0,
            total: 0,
        };
        let told = |h: &[(&str, &str)]| a.clone().for_asker(h.iter().copied()).said;
        for host in ["127.0.0.1:8765", "localhost", "[::1]:8767"] {
            assert_eq!(told(&[("host", host)]), "/mnt/drive");
            assert_eq!(
                told(&[("host", "127.0.0.1"), ("x-forwarded-host", host)]),
                "/mnt/drive"
            );
        }
        let from_away: [&[(&str, &str)]; 5] = [
            &[("host", "127.0.0.1"), ("x-forwarded-host", "home.example")],
            &[],
            &[("host", "home.example")],
            &[("host", "192.0.2.4:8765")],
            &[
                ("host", "127.0.0.1:8765"),
                ("cf-connecting-ip", "192.0.2.4"),
            ],
        ];
        for h in from_away {
            assert!(!told(h).contains("/mnt"), "{h:?}");
        }
    }
}
