//! `fusion send` and `fusion known` (ADR-152): anything sent to Fusion from a terminal, a script or a right-click menu,
//! and what Fusion knows about a file. `send` only writes into `<home>/sent` (`fusion_send`), so it works whether or
//! not Fusion is open, and never opens the databases; `known` asks the running app.

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use fusion_config::Env;
use fusion_send::{Outbox, Sent, State, With};
use serde_json::Value;

const SEND: &str = "usage: fusion send FILE|FOLDER|LINK... [what goes with it]
       fusion send --text WORDS [what goes with it]        (- reads them from standard input)

Puts a copy in Fusion. What you send stays where it is, and Fusion doesn't need to be open: it takes in what
you sent when it opens.

  --note WORDS         a note to keep with it
  --person NAME        who it's about (again for more people)
  --tag TAG            a tag (again for more)
  --collection NAME    the collection to put it in
  --title WORDS        what to call a link or words
  --ask                open Fusion's page to write these, and send it from there

People, tags and collections that are new are made.";

const KNOWN: &str = "usage: fusion known FILE... [--open]

What Fusion knows about files on this computer: whether it has them, who they're about and their tags. Fusion has
to be open.

  --open    show the file's page in Fusion; a file Fusion doesn't have can be sent from there";

/// The desktop app's name to the system (desktop/src-tauri/tauri.conf.json).
#[cfg(target_os = "macos")]
const APP: &str = "local.pytts.desktop";

#[derive(Debug, Default, PartialEq)]
struct Args {
    things: Vec<OsString>,
    text: Option<String>,
    title: String,
    with: With,
    by: String,
    ask: bool,
    tell: bool,
    open: bool,
    help: bool,
}

fn parse(words: &[OsString]) -> Result<Args, String> {
    let mut a = Args {
        by: "cli".into(),
        ..Args::default()
    };
    let mut only_things = false;
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let word = w.to_string_lossy();
        if only_things || !word.starts_with('-') || word == "-" {
            a.things.push(w.clone());
            continue;
        }
        let (name, given) = match word.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (word.to_string(), None),
        };
        let mut value = || {
            given
                .clone()
                .or_else(|| it.next().map(|v| v.to_string_lossy().into_owned()))
                .ok_or_else(|| format!("{name} needs something after it"))
        };
        match name.as_str() {
            "--" => only_things = true,
            "--note" => a.with.note = value()?,
            "--person" => a.with.people.push(value()?),
            "--tag" => a.with.tags.push(value()?),
            "--collection" => a.with.collection = value()?,
            "--title" => a.title = value()?,
            "--text" => a.text = Some(value()?),
            "--by" => a.by = value()?,
            "--ask" => a.ask = true,
            // a menu has no window to answer in: the system's notifications say what happened
            "--tell" => a.tell = true,
            "--open" => a.open = true,
            "-h" | "--help" => a.help = true,
            _ => return Err(format!("{name} isn't something this takes")),
        }
    }
    Ok(a)
}

fn is_link(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    w.starts_with("http://") || w.starts_with("https://")
}

fn home() -> PathBuf {
    PathBuf::from(fusion_config::brand::home(&Env::process()).to_string())
}

/// `fusion send …`
pub fn send(words: &[OsString]) -> ExitCode {
    let a = match parse(words) {
        Ok(a) if a.open => return usage(SEND, "--open isn't something send takes"),
        Ok(a) => a,
        Err(e) => return usage(SEND, &e),
    };
    if a.help {
        println!("{SEND}");
        return ExitCode::SUCCESS;
    }
    if a.things.is_empty() && a.text.is_none() {
        return usage(SEND, "what should be sent?");
    }
    match put(&a) {
        Ok(said) => {
            println!("{said}");
            if a.tell && !a.ask {
                notify(&said);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fusion send: {e}");
            if a.tell {
                notify(&e);
            }
            ExitCode::FAILURE
        }
    }
}

fn usage(text: &str, why: &str) -> ExitCode {
    eprintln!("fusion: {why}\n\n{text}");
    ExitCode::from(2)
}

/// Puts it all in: what to say about it.
fn put(a: &Args) -> Result<String, String> {
    let out = Outbox::of(&home());
    let mut ids = Vec::new();
    let hold = a.ask;
    let sent = || Sent {
        title: a.title.clone(),
        with: a.with.clone(),
        hold,
        ..Sent::from(&a.by)
    };
    let (links, files): (Vec<&OsString>, Vec<&OsString>) =
        a.things.iter().partition(|t| is_link(&t.to_string_lossy()));
    let mut text = a.text.clone();
    let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    let (dash, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.as_os_str() == "-");
    if !dash.is_empty() || text.as_deref() == Some("-") {
        let mut t = String::new();
        std::io::stdin()
            .read_to_string(&mut t)
            .map_err(|e| format!("standard input: {e}"))?;
        text = Some(t);
    }
    // one word that's a link, however it was given
    let mut links: Vec<String> = links
        .iter()
        .map(|l| l.to_string_lossy().into_owned())
        .collect();
    if let Some(t) = text.take_if(|t| is_link(t.trim()) && t.split_whitespace().count() == 1) {
        links.push(t.trim().to_string());
    }
    if !files.is_empty() {
        ids.push(out.send(sent(), &files)?);
    }
    for url in links {
        ids.push(out.send(Sent { url, ..sent() }, &[])?);
    }
    if let Some(text) = text {
        ids.push(out.send(Sent { text, ..sent() }, &[])?);
    }
    let what = match (ids.as_slice(), files.len()) {
        ([id], _) => out.get(id).map(|s| s.name()).unwrap_or_default(),
        (more, files) => format!("{} things", more.len() - 1 + files.max(1)),
    };
    if a.ask {
        let first = ids.first().cloned().unwrap_or_default();
        if show(&format!("send?id={first}")) {
            return Ok(format!(
                "{what}: write what goes with it in Fusion, then press Send there."
            ));
        }
        // nothing to write it in: it's sent as it is, and the note can be added later
        for id in &ids {
            if let Some(mut s) = out.get(id) {
                s.hold = false;
                out.put(&s).map_err(|e| format!("it wasn't kept: {e}"))?;
            }
        }
        return Ok(format!(
            "{what} was sent without a note, because Fusion isn't open. Fusion takes it in when it opens."
        ));
    }
    Ok(if web_address().is_some() {
        format!("{what}: sent to Fusion.")
    } else {
        format!("{what}: kept for Fusion, which takes it in when it opens.")
    })
}

/// `fusion known …`
pub fn known(words: &[OsString]) -> ExitCode {
    let a = match parse(words) {
        Ok(a) => a,
        Err(e) => return usage(KNOWN, &e),
    };
    if a.help {
        println!("{KNOWN}");
        return ExitCode::SUCCESS;
    }
    if a.things.is_empty() {
        return usage(KNOWN, "which file?");
    }
    let said = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
        .and_then(|rt| rt.block_on(ask_about(&a)));
    match said {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fusion known: {e}");
            if a.tell {
                notify(&e);
            }
            ExitCode::FAILURE
        }
    }
}

async fn ask_about(a: &Args) -> Result<String, String> {
    let mut paths = Vec::new();
    for f in &a.things {
        let p = PathBuf::from(f);
        let name = p.to_string_lossy().into_owned();
        if !p.is_file() {
            return Err(if p.is_dir() {
                format!("{name} is a folder. Ask about the files in it.")
            } else {
                format!("{name} isn't there.")
            });
        }
        paths.push(std::path::absolute(&p).map_err(|e| format!("{name}: {e}"))?);
    }
    let query: Vec<(String, String)> = paths
        .iter()
        .map(|p| ("path".to_string(), p.to_string_lossy().into_owned()))
        .collect();
    if web_address().is_none() {
        return Err("Fusion is closed. Open it, then try again.".into());
    }
    let got = crate::flowcli::app_api()?
        .get(&["api", "known"], &query)
        .await?;
    let mut lines = Vec::new();
    for f in got["files"].as_array().into_iter().flatten() {
        let name = PathBuf::from(f["path"].as_str().unwrap_or_default())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        lines.push(format!("{name}: {}", line(&f["known"])));
    }
    if a.open {
        match got["files"][0]["known"]["href"].as_str() {
            Some(h) => {
                show(h.trim_start_matches('/'));
            }
            None => {
                // not there yet: its page offers to send it
                let out = Outbox::of(&home());
                let id = out.send(
                    Sent {
                        hold: true,
                        ..Sent::from(&a.by)
                    },
                    &paths[..1],
                )?;
                if !show(&format!("send?id={id}&new=1")) {
                    let _ = out.remove(&id);
                }
            }
        }
    }
    Ok(lines.join("\n"))
}

/// What Fusion knows about a file, in a line.
fn line(known: &Value) -> String {
    if known.is_null() {
        return "not in Fusion".into();
    }
    let list = |k: &str| {
        known[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = "in Fusion".to_string();
    if known["same"] == true {
        out.push_str(", from another copy");
    }
    for (what, k) in [("about", "people"), ("tags", "tags")] {
        let l = list(k);
        if !l.is_empty() {
            out.push_str(&format!("; {what}: {l}"));
        }
    }
    out
}

/// The web app's address with a page and its sign-in, when it answers.
fn web_address() -> Option<String> {
    let env = Env::process();
    let cfg = fusion_reads::api::shared(env, None, None).cfg().ok()?;
    let port: u16 = cfg.get("web_port").to_str().trim().parse().unwrap_or(8765);
    let host = match cfg.get("web_host").to_str().as_str() {
        "" | "None" | "0.0.0.0" | "::" => "127.0.0.1".to_string(),
        h => h.to_string(),
    };
    use std::net::ToSocketAddrs;
    (host.as_str(), port)
        .to_socket_addrs()
        .ok()?
        .any(|a| {
            std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_millis(400)).is_ok()
        })
        .then(|| {
            if host.contains(':') {
                format!("http://[{host}]:{port}")
            } else {
                format!("http://{host}:{port}")
            }
        })
}

/// Shows a page: in the Mac app when it's there (which opens for it), else in the browser while Fusion runs.
/// `FUSION_NO_OPEN` keeps tests from opening anything.
fn show(page: &str) -> bool {
    if std::env::var_os("FUSION_NO_OPEN").is_some() {
        println!("(would open {page})");
        return true;
    }
    #[cfg(target_os = "macos")]
    if quiet(Command::new("open").args(["-b", APP, &format!("fusion://{page}")]))
        .is_ok_and(|s| s.success())
    {
        return true;
    }
    let Some(base) = web_address() else {
        return false;
    };
    // (the sign-in the same person's browser gets from `fusion serve --open`)
    let token = std::fs::read_to_string(home().join("web.token")).unwrap_or_default();
    let join = if page.contains('?') { '&' } else { '?' };
    let url = format!("{base}/{page}{join}token={}", token.trim());
    let opened = if cfg!(target_os = "macos") {
        quiet(Command::new("open").arg(&url))
    } else if cfg!(windows) {
        quiet(Command::new("rundll32").args(["url.dll,FileProtocolHandler", &url]))
    } else {
        quiet(Command::new("xdg-open").arg(&url))
    };
    opened.is_ok_and(|s| s.success())
}

fn quiet(c: &mut Command) -> std::io::Result<std::process::ExitStatus> {
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
}

/// Says it in the system's notifications, where the system can.
fn notify(said: &str) {
    if std::env::var_os("FUSION_NO_OPEN").is_some() {
        return;
    }
    // (while Fusion is open it says so itself, once it has it)
    let _ = if cfg!(target_os = "macos") {
        // the words go in as an argument, never as part of the script
        quiet(Command::new("osascript").args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"Fusion\"",
            "-e",
            "end run",
            said,
        ]))
    } else if cfg!(target_os = "linux") {
        quiet(Command::new("notify-send").args(["--app-name=Fusion", "Fusion", said]))
    } else {
        return;
    };
}

/// Whether anything sent still waits (for tests and `fusion menus`).
pub fn waiting() -> usize {
    Outbox::of(&home())
        .list()
        .iter()
        .filter(|s| s.state == State::Waiting)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(w: &[&str]) -> Vec<OsString> {
        w.iter().map(OsString::from).collect()
    }

    #[test]
    fn what_goes_with_it_is_read() {
        let a = parse(&words(&[
            "Lease.pdf",
            "--note",
            "Ask about the garden",
            "--person=Ayesha Khan",
            "--person",
            "Bilal",
            "--tag",
            "house",
            "--collection",
            "The move",
            "--",
            "--odd name.txt",
        ]))
        .unwrap();
        assert_eq!(a.things, words(&["Lease.pdf", "--odd name.txt"]));
        assert_eq!(a.with.people, ["Ayesha Khan", "Bilal"]);
        assert_eq!(
            (a.with.note.as_str(), a.with.collection.as_str()),
            ("Ask about the garden", "The move")
        );
        assert!(parse(&words(&["--note"])).is_err() && parse(&words(&["--colour", "x"])).is_err());
        assert!(is_link("HTTPS://example.org/a") && !is_link("https.txt"));
    }

    #[test]
    fn a_file_in_a_line() {
        assert_eq!(line(&Value::Null), "not in Fusion");
        assert_eq!(
            line(&json!({"ref": "x3", "people": ["Ayesha", "Bilal"], "tags": [], "same": true})),
            "in Fusion, from another copy; about: Ayesha, Bilal"
        );
    }
}
