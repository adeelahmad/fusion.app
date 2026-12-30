//! Everything out in open formats (fusion-export, ADR-219): the conversations, which are Ask's, handed to it, and
//! `fusion export-everything`. (`fusion export` is one recording's.)

use std::cell::RefCell;
use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use fusion_ask::export::{Format, Options};
use fusion_ask::{Ask, Refused};
use fusion_config::Env;
use fusion_export::{PARTS, Wanted, Watch, api as E};
use fusion_reads::api::Api;
use serde_json::{Value, json};

const USAGE: &str = "usage: fusion export-everything --to FOLDER [--without PART,...] [--with clipboard] [--no-own-files] [--yes]

Everything in your library, in a new folder in FOLDER, in formats other apps open: contacts, calendars, notes, email,
files, transcripts, tags, chats, datasets, models and the databases. Nothing in Fusion changes.

  --without PART,...  leave these out (fusion export-everything --parts lists them)
  --with clipboard    the clipboard history too: it may have passwords you copied
  --no-own-files      leave out the files in your own folders; Fusion's are still copied
  --yes               start without asking: anyone who gets the folder can read all of it, even if your library is locked
  --parts             what an export has

Stopped, it goes on in the same folder when you run it again.";

/// Ask's conversations, by its own export.
struct Ours(Arc<Ask>);

fn said(r: Refused) -> String {
    r.0
}

impl Ours {
    fn out(&self, which: &Value, format: Format) -> Result<Vec<u8>, String> {
        let o = Options {
            format,
            combine: true,
            steps: true,
            ..Options::default()
        };
        self.0
            .export_chats(which, &o)
            .map(|x| x.bytes)
            .map_err(said)
    }
}

impl fusion_export::Chats for Ours {
    fn list(&self) -> Result<Vec<(i64, String)>, String> {
        let all = self.0.chat_list().map_err(said)?;
        Ok(all
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some((
                    c["id"].as_i64()?,
                    c["title"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .collect())
    }

    fn markdown(&self, id: i64) -> Result<Vec<u8>, String> {
        self.out(&json!([id]), Format::Markdown)
    }

    fn jsonl(&self) -> Result<Vec<u8>, String> {
        self.out(&json!("all"), Format::Jsonl)
    }
}

/// The namespace's name, when there's more than one.
fn space(env: &Env) -> String {
    let root = crate::namespaces::root(env);
    let now = crate::namespaces::open_now(env);
    fusion_config::namespaces::Registry::load(&root)
        .ok()
        .filter(|r| r.spaces().len() > 1)
        .and_then(|r| r.get(&now).map(|s| s.name.clone()))
        .unwrap_or_default()
}

/// Once, when Ask is there.
pub fn set_up(ask: Arc<Ask>, env: &Env) {
    let env = env.clone();
    E::set_up(E::Host {
        chats: Arc::new(Ours(ask)),
        space: Box::new(move || space(&env)),
    });
}

struct Args {
    want: Wanted,
    yes: bool,
    parts: bool,
}

fn parse(words: &[String]) -> Result<Args, String> {
    let mut a = Args {
        want: Wanted::default(),
        yes: false,
        parts: false,
    };
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let (name, given) = match w.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (w.as_str(), None),
        };
        let mut value = || {
            given
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        let list = |v: String| {
            v.split(',')
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
        };
        match name {
            "--to" => {
                let to = PathBuf::from(value()?);
                a.want.to =
                    std::path::absolute(&to).map_err(|e| format!("{}: {e}", to.display()))?;
            }
            "--without" => a.want.without.extend(list(value()?)),
            "--with" => a.want.with.extend(list(value()?)),
            // (which Fusion: read by whoever opens the library)
            "--config" | "--db" => {
                value()?;
            }
            "--no-own-files" => a.want.own_files = false,
            "--yes" | "-y" => a.yes = true,
            "--parts" => a.parts = true,
            _ => return Err(format!("{w} isn't one of its words\n\n{USAGE}")),
        }
    }
    if !a.parts && a.want.to.as_os_str().is_empty() {
        return Err(format!("say where to: --to FOLDER\n\n{USAGE}"));
    }
    Ok(a)
}

/// A line that changes in a terminal; one for each part otherwise.
struct Line {
    live: bool,
    last: RefCell<(String, u64)>,
}

impl Watch for Line {
    fn go_on(&self) -> bool {
        true
    }

    fn says(&self, part: &str, done: u64, total: u64) {
        let step = done.saturating_mul(100).checked_div(total).unwrap_or(0);
        let mut last = self.last.borrow_mut();
        let new_part = last.0 != part;
        if !new_part && (!self.live || last.1 == step) {
            return;
        }
        *last = (part.to_string(), step);
        if self.live {
            eprint!("\r\x1b[K{step:3}%  {part}");
            let _ = std::io::stderr().flush();
        } else {
            eprintln!("{step:3}%  {part}");
        }
    }
}

fn sure(locked: bool) -> bool {
    let first = if locked {
        "Your library is locked. The export won't be: anyone"
    } else {
        "Anyone"
    };
    eprint!(
        "{first} who gets the folder can read all of it: your email, documents and their numbers, and what's in the \
         private vault. Type yes to start: "
    );
    let _ = std::io::stderr().flush();
    let mut said = String::new();
    std::io::stdin().read_line(&mut said).is_ok() && said.trim().eq_ignore_ascii_case("yes")
}

fn go(words: &[String]) -> Result<ExitCode, String> {
    if words.iter().any(|w| w == "--help" || w == "-h") {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let a = parse(words)?;
    if a.parts {
        for p in &PARTS {
            let off = p.off.map_or(String::new(), |o| {
                format!(" Left out unless you ask for it: {o}")
            });
            println!("{:<12} {}{off}", p.id, p.about);
        }
        return Ok(ExitCode::SUCCESS);
    }
    let env = Env::process();
    let api = Arc::new(Api::new(
        env.clone(),
        crate::copies::option(words, "config"),
        crate::copies::option(words, "db"),
    ));
    match Ask::new(env.clone()) {
        Ok(ask) => set_up(ask, &env),
        Err(e) => eprintln!(
            "fusion export-everything: your chats can't be read, so they're left out: {e}"
        ),
    }
    let yes = a.yes || sure(fusion_db::has_key());
    if !yes {
        eprintln!("Nothing was exported.");
        return Ok(ExitCode::FAILURE);
    }
    let folder = E::prepare(&api, &a.want, true).map_err(|e| e.message)?;
    eprintln!("Exporting to {}", folder.display());
    let line = Line {
        live: std::io::stderr().is_terminal(),
        last: RefCell::default(),
    };
    let done = E::export(&api, &a.want, &folder, &line);
    if line.live {
        eprintln!();
    }
    let v = done.map_err(|e| e.message)?.unwrap_or(Value::Null);
    println!("{}", folder.display());
    let missing = v["missing"].as_u64().unwrap_or(0);
    eprintln!(
        "{} files. Open \"Start here.html\" in it to see what's there.",
        v["files"]
    );
    if missing > 0 {
        eprintln!("{missing} couldn't be exported: \"What's missing.csv\" says which, and why.");
    }
    Ok(ExitCode::SUCCESS)
}

/// `fusion export-everything …`
pub fn command(words: &[String]) -> ExitCode {
    go(words).unwrap_or_else(|e| {
        eprintln!("fusion export-everything: {e}");
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(line: &str) -> Result<Args, String> {
        parse(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn what_was_typed() -> Result<(), String> {
        let a = of("--to /media/usb --without=email,graph --with clipboard --no-own-files")?;
        assert_eq!(
            a.want.to,
            std::path::absolute("/media/usb").map_err(|e| e.to_string())?
        );
        assert_eq!(a.want.without, ["email", "graph"]);
        assert_eq!(a.want.with, ["clipboard"]);
        assert!(!a.want.own_files && !a.yes);
        assert!(of("--yes").is_err_and(|e| e.starts_with("say where to")));
        assert!(of("--to").is_err_and(|e| e.contains("needs a value")));
        assert!(of("--to /a --fast").is_err_and(|e| e.contains("--fast isn't")));
        Ok(())
    }
}
