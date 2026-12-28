//! `fusion backup`: encrypted backups from the command line - the status, adding a place (the first makes the key and
//! shows the recovery key, once), the passphrase, a backup now, the backups at a place (this computer's or another's),
//! checking them, and putting one back. The work is fusion-stores' (backup.rs, repository.rs), as the API's.

use std::io::{BufRead as _, IsTerminal as _, Write as _};

use fusion_config::PyError;
use fusion_stores::backup::{self as BK};
use fusion_stores::offsite::{self as O, Here};
use pycompat::argparse::{Kind, Namespace, Nargs, Opts, Type};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// A BackupError: said as `pytts backup: <it>`, status 1.
fn bk(m: impl Into<String>) -> Fail {
    Fail::Error(BK::err(m))
}

/// `x.get(k)` of a dict held in a Py (None for anything else).
fn at(v: &Py, k: &str) -> Py {
    match v {
        Py::Dict(x) => get(x, k).clone(),
        _ => Py::None,
    }
}

/// A number as Python divides it (`x / 1e6`).
fn number(v: &Py) -> f64 {
    fusion_reads::py::number(v).unwrap_or(0.0)
}

fn mb(v: &Py) -> String {
    format!("{:.1}", number(v) / 1e6)
}

/// `time.strftime("%Y-%m-%d %H:%M", time.localtime(t))`.
fn local(t: &Py) -> String {
    pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", number(t))
}

/// `getpass.getpass(prompt)`: on the terminal itself (/dev/tty) with its echo off; else on stdin when that's
/// a terminal; else stdin's next line after Python's warning (end of input: EOFError). The newline after
/// the line goes where the prompt went.
fn getpass(prompt: &str) -> Result<String, Fail> {
    let eof = || Fail::Error(PyError::new("EOFError", ""));
    let echo = |on: bool, tty: Option<&std::fs::File>| {
        let mut c = std::process::Command::new("stty");
        c.arg(if on { "echo" } else { "-echo" })
            .stderr(std::process::Stdio::null());
        if let Some(t) = tty.and_then(|t| t.try_clone().ok()) {
            c.stdin(t);
        }
        let _ = c.status();
    };
    let chomp = |mut line: String| {
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        line
    };
    #[cfg(unix)]
    if let Ok(tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    {
        let mut out = &tty;
        let _ = write!(out, "{prompt}");
        let _ = out.flush();
        echo(false, Some(&tty));
        let mut line = String::new();
        let got = std::io::BufReader::new(&tty).read_line(&mut line);
        echo(true, Some(&tty));
        if !matches!(got, Ok(n) if n > 0) {
            return Err(eof());
        }
        let _ = writeln!(out);
        return Ok(chomp(line));
    }
    let mut line = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        echo(false, None);
        let got = std::io::stdin().lock().read_line(&mut line);
        echo(true, None);
        if !matches!(got, Ok(n) if n > 0) {
            return Err(eof());
        }
    } else {
        eprint!("Warning: Password input may be echoed.\n{prompt}");
        let _ = std::io::stderr().flush();
        if !matches!(std::io::stdin().lock().read_line(&mut line), Ok(n) if n > 0) {
            return Err(eof());
        }
    }
    eprintln!();
    Ok(chomp(line))
}

/// `secret(what)`: the passphrase, or with --recovery-key the recovery key.
pub fn secret(ns: &Namespace, what: &str) -> Result<(String, String), Fail> {
    if arg(ns, "recovery_key").truthy() {
        return Ok((String::new(), getpass("Recovery key: ")?));
    }
    Ok((getpass(&format!("{what}: "))?, String::new()))
}

/// Something typed that the screen doesn't show.
pub fn hidden(prompt: &str) -> Result<String, String> {
    getpass(prompt).map_err(said)
}

/// What a failure says, for a caller with its own kind of error.
pub fn said(e: Fail) -> String {
    match e {
        Fail::System(text) => text,
        Fail::Error(e) => e.message,
        Fail::Parse(_) | Fail::Run(_) => "no passphrase given".to_string(),
    }
}

/// `pick()`: the places set up here, or the one named.
fn pick(ns: &Namespace, h: &Here) -> Result<Vec<Py>, Fail> {
    let ds = BK::destinations(h);
    let place = text(ns, "place");
    if place.is_empty() {
        return Ok(ds);
    }
    let chosen: Vec<Py> = ds
        .into_iter()
        .filter(|d| at(d, "id").to_str() == place || at(d, "name").to_str() == place)
        .collect();
    if chosen.is_empty() {
        return Err(bk(format!(
            "no backup place {} (fusion backup lists them)",
            pycompat::str_repr(&place)
        )));
    }
    Ok(chosen)
}

fn list_of(v: &Py) -> Vec<Py> {
    match v {
        Py::List(x) => x.clone(),
        _ => Vec::new(),
    }
}

pub fn backup(ctx: &Ctx, argv: &[String]) -> Done {
    let contents = BK::CONTENTS.join(", ");
    let mut p = C::parser(
        "backup",
        "Encrypted backups: the catalogue and its indexes, your settings, the transcript files and the recordings, \
         to an rclone remote or a folder here, each place on its own schedule (Fusion makes them while it's open; \
         Backups in the app). The recovery key, shown once, opens them on any computer; a passphrase does too, if \
         you set one. They're in restic's format: fusion backup password shows what opens them in restic itself.",
    );
    p.add(
        &["action"],
        Opts::new()
            .nargs(Nargs::Optional)
            .default_value(s("status"))
            .str_choices(&[
                "status",
                "passphrase",
                "recovery",
                "password",
                "add",
                "now",
                "list",
                "check",
                "restore",
            ]),
    );
    p.add(
        &["place"],
        Opts::new()
            .nargs(Nargs::Optional)
            .default_value(s(""))
            .help(
                "add: where (a folder, or remote:path); now / list / check / restore: a place's name or id \
                 (default: every place / the first)",
            ),
    );
    p.add(
        &["--name"],
        Opts::new()
            .default_value(s(""))
            .help("add: what to call the place"),
    );
    p.add(
        &["--contents"],
        Opts::new()
            .default_value(s(BK::CONTENTS.join(",")))
            .help(&format!("add: what goes in, of {contents} (default: all)")),
    );
    p.add(
        &["--every-hours"],
        Opts::new()
            .typ(Type::Int)
            .default_value(int(0))
            .help("add: a backup every N hours"),
    );
    p.add(
        &["--daily"],
        Opts::new()
            .default_value(s(""))
            .metavar("HH:MM")
            .help("add: a backup each day at this time (default 02:30)"),
    );
    p.add(
        &["--weekly"],
        Opts::new()
            .default_value(s(""))
            .metavar("DAY@HH:MM")
            .help("add: once a week, e.g. sun@03:00"),
    );
    p.add(
        &["--manual"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("add: only when you say (fusion backup now)"),
    );
    p.add(
        &["--keep"],
        Opts::new()
            .default_value(s(""))
            .metavar("last=7,daily=7,weekly=4,monthly=12")
            .help("add: how many backups are kept"),
    );
    p.add(
        &["--target"],
        Opts::new().default_value(s("")).help(
            "list / restore: a place that isn't set up here (another computer's backups, or this one's after its \
             disk died)",
        ),
    );
    p.add(
        &["--machine"],
        Opts::new().default_value(s("")).help(
            "list / restore: whose backups at the place (default: this computer's; list --target shows them)",
        ),
    );
    p.add(
        &["--backup"],
        Opts::new()
            .default_value(s(""))
            .help("restore: which one (default: the newest)"),
    );
    p.add(
        &["--what"],
        Opts::new()
            .default_value(s(""))
            .help(&format!("restore: of {contents} (default: all it holds)")),
    );
    p.add(
        &["--to"],
        Opts::new().default_value(s("")).help(
            "restore: recordings and transcript files into this folder (their folders as they were) instead of \
             where they were",
        ),
    );
    p.add(
        &["--overwrite"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("restore: over files that are there"),
    );
    p.add(
        &["--recovery-key"],
        Opts::new().kind(Kind::StoreTrue).help(
            "list / restore / passphrase: ask for the recovery key instead of the passphrase",
        ),
    );
    p.add(
        &["--full"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("check: read everything there (else the next part of it)"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let h = Here::new(cfg, ctx.env.clone(), ctx.home());
    match act(&ns, &h) {
        Err(Fail::Error(e)) if e.kind == "BackupError" => {
            eprintln!("fusion backup: {}", e.message);
            Ok(1)
        }
        done => done,
    }
}

fn act(ns: &Namespace, h: &Here) -> Done {
    let note = |m: &str| C::say(m);
    let action = text(ns, "action");
    match action.as_str() {
        "status" => status(ns, h),
        "passphrase" => {
            let (old, rec) = match BK::local(h) {
                Some(have) if at(&at(&have, "doc"), "passphrase").truthy() => {
                    secret(ns, "Current passphrase")?
                }
                _ => (String::new(), String::new()),
            };
            let new = getpass("New passphrase: ")?;
            if new != getpass("Again: ")? {
                return Err(bk("the two passphrases differ"));
            }
            let r = BK::set_passphrase(h, &new, &old, &rec)?;
            let key = at(&r, "recovery_key");
            if key.truthy() {
                show_recovery(&key.to_str());
            } else {
                println!("the passphrase is set (each place gets it with its next backup)");
            }
            Ok(0)
        }
        "recovery" => {
            show_recovery(&BK::renew_recovery(h)?);
            println!(
                "The recovery key before it stops working at each place with its next backup."
            );
            Ok(0)
        }
        "password" => {
            let Some((key, _)) = BK::local_place_key(h) else {
                return Err(bk("no backups yet: fusion backup add"));
            };
            println!("{}", key.restic_password());
            for dest in pick(ns, h)? {
                eprintln!(
                    "{}: restic -r {}/{}/{} snapshots",
                    at(&dest, "name").to_str(),
                    at(&dest, "target").to_str().trim_end_matches('/'),
                    O::machine(h),
                    fusion_stores::repository::DIR
                );
            }
            Ok(0)
        }
        "add" => add(ns, h),
        "now" => {
            let mut n = 0;
            for dest in pick(ns, h)? {
                let r =
                    fusion_stores::repository::take(h, &dest, &note, None, &Default::default())?;
                n += 1;
                let pruned = at(&r, "pruned");
                println!(
                    "{}: backup {}: {} files, {} MB, {} MB sent ({} s){}",
                    at(&dest, "name").to_str(),
                    at(&r, "name").to_str(),
                    at(&r, "files").to_str(),
                    mb(&at(&r, "bytes")),
                    mb(&at(&r, "sent")),
                    at(&r, "seconds").to_str(),
                    if pruned.truthy() {
                        format!("; {} old ones removed", pruned.to_str())
                    } else {
                        String::new()
                    }
                );
            }
            if n == 0 {
                return Err(bk("no backup places yet: fusion backup add"));
            }
            Ok(0)
        }
        "check" => {
            let full = arg(ns, "full").truthy();
            for dest in pick(ns, h)? {
                let r =
                    fusion_stores::repository::verify(h, &dest, full, &note, &Default::default())?;
                println!(
                    "{}: backup {}: {} files there, {} read, {} put back to try them: fine",
                    at(&dest, "name").to_str(),
                    at(&r, "backup").to_str(),
                    at(&r, "pieces").to_str(),
                    at(&r, "checked").to_str(),
                    at(&r, "restored").to_str()
                );
            }
            Ok(0)
        }
        _ => list_or_restore(ns, h, &action),
    }
}

fn show_recovery(key: &str) {
    println!(
        "Your recovery key (shown this once; keep it somewhere safe, away from this computer):"
    );
    println!("\n    {key}\n");
    println!(
        "It opens these backups on any computer. Without it, or a passphrase you set, nobody can."
    );
}

fn status(ns: &Namespace, h: &Here) -> Done {
    let st = BK::status(h)?;
    let ready = at(&st, "ready");
    let mut lines = vec![format!(
        "{}{}",
        if at(&at(&st, "key"), "set").truthy() {
            "the key is on this computer"
        } else {
            "no backups yet: fusion backup add, and where"
        },
        if ready.truthy() {
            format!("; {}", ready.to_str())
        } else {
            String::new()
        }
    )];
    for dest in list_of(&at(&st, "destinations")) {
        let last = match at(&dest, "last") {
            v if v.truthy() => v,
            _ => Py::Dict(Dict::new()),
        };
        let when = match at(&last, "at") {
            t if t.truthy() => local(&t),
            _ => "never".into(),
        };
        let next = match at(&dest, "next") {
            t if t.truthy() => local(&t),
            _ => "when you say".into(),
        };
        let sent = if last.truthy() {
            let or0 = |k: &str| match &last {
                Py::Dict(l) => l.get_str(k).cloned().unwrap_or_else(|| int(0)),
                _ => int(0),
            };
            format!(" ({} MB, {} MB sent)", mb(&or0("bytes")), mb(&or0("sent")))
        } else {
            String::new()
        };
        let failed = match at(&dest, "error") {
            e if e.truthy() => format!("; failed: {}", at(&e, "error").to_str()),
            _ => format!("; {}", at(&dest, "say").to_str()),
        };
        let what: Vec<String> = list_of(&at(&dest, "contents"))
            .iter()
            .map(Py::to_str)
            .collect();
        lines.push(format!(
            "{} ({}): {}; {}; last {when}{sent}; next {next}{failed}",
            at(&dest, "name").to_str(),
            at(&dest, "id").to_str(),
            at(&dest, "target").to_str(),
            what.join(", ")
        ));
    }
    if at(&st, "pending").truthy() {
        lines.push(
            "a restored catalogue is waiting: it goes in place when fusion api starts next".into(),
        );
    }
    C::out(ns, &st, &lines.join("\n"));
    Ok(0)
}

fn add(ns: &Namespace, h: &Here) -> Done {
    let place = text(ns, "place");
    if place.is_empty() {
        return Err(bk(
            "where: fusion backup add /Volumes/Backup/pytts (or remote:path)",
        ));
    }
    let weekly = text(ns, "weekly");
    let daily = text(ns, "daily");
    let schedule = if arg(ns, "manual").truthy() {
        d(vec![("kind", s("manual"))])
    } else if arg(ns, "every_hours").truthy() {
        d(vec![
            ("kind", s("hours")),
            ("hours", arg(ns, "every_hours").clone()),
        ])
    } else if !weekly.is_empty() {
        let (day, when) = weekly.split_once('@').unwrap_or((weekly.as_str(), ""));
        let short = pycompat::lower(&day.chars().take(3).collect::<String>());
        let Some(n) = DAYS.iter().position(|x| *x == short) else {
            return Err(bk("--weekly: a day and a time, like sun@03:00"));
        };
        d(vec![
            ("kind", s("weekly")),
            ("day", int(n as i64)),
            ("at", s(if when.is_empty() { "03:00" } else { when })),
        ])
    } else if !daily.is_empty() {
        d(vec![("kind", s("daily")), ("at", s(&daily))])
    } else {
        d(vec![("kind", s("daily"))])
    };
    let mut keep = Dict::new();
    for part in text(ns, "keep").split(',').filter(|x| !x.is_empty()) {
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let n =
            pycompat::int_from_str(v).map_err(|m| Fail::Error(PyError::new("ValueError", m)))?;
        keep.insert(s(pycompat::strip(k)), Py::Int(n));
    }
    let given = Py::Dict(d(vec![
        ("name", arg(ns, "name").clone()),
        ("target", s(&place)),
        ("schedule", Py::Dict(schedule)),
        ("keep", Py::Dict(keep)),
        (
            "contents",
            Py::List(
                text(ns, "contents")
                    .split(',')
                    .map(|c| s(pycompat::strip(c)))
                    .collect(),
            ),
        ),
    ]));
    let (dest, key) = fusion_stores::places::add(h, &given)?;
    if let Some(key) = key {
        show_recovery(&key);
    }
    let id = at(&dest, "id").to_str();
    C::out(
        ns,
        &dest,
        &format!(
            "backups go to {} ({}, {id}); fusion backup now {id} makes the first",
            at(&dest, "target").to_str(),
            at(&dest, "name").to_str()
        ),
    );
    Ok(0)
}

fn list_or_restore(ns: &Namespace, h: &Here, action: &str) -> Done {
    let note = |m: &str| C::say(m);
    let mut target = text(ns, "target");
    if target.is_empty() && !BK::destinations(h).is_empty() {
        target = pick(ns, h)?
            .first()
            .map(|d| at(d, "target").to_str())
            .unwrap_or_default();
    }
    if target.is_empty() {
        return Err(bk("where: a backup place's name, or --target"));
    }
    let machine = text(ns, "machine");
    if action == "list" && !text(ns, "target").is_empty() && machine.is_empty() {
        for m in BK::machines(h, &target)? {
            println!(
                "{} ({}): {} backups, newest {}",
                at(&m, "machine").to_str(),
                at(&m, "host").to_str(),
                at(&m, "count").to_str(),
                at(&m, "newest").to_str()
            );
        }
        return Ok(0);
    }
    let folder = if machine.is_empty() {
        O::machine(h)
    } else {
        machine
    };
    let keys = match BK::open_place(h, &target, &folder, "", "") {
        Ok(k) => k,
        Err(e) if e.kind == "BackupError" => {
            let (pw, rec) = secret(ns, "Passphrase")?;
            BK::open_place(h, &target, &folder, &pw, &rec)?
        }
        Err(e) => return Err(e.into()),
    };
    if action == "list" {
        for m in BK::listed(h, &target, &folder, &keys)? {
            let name = at(&m, "name").to_str();
            let bytes = match &m {
                Py::Dict(x) => x.get_str("bytes").cloned().unwrap_or_else(|| int(0)),
                _ => int(0),
            };
            let counts: Vec<String> = match at(&m, "counts") {
                Py::Dict(c) => c
                    .iter()
                    .filter(|(_, n)| n.truthy())
                    .map(|(k, n)| format!("{} {}", n.to_str(), k.to_str()))
                    .collect(),
                _ => Vec::new(),
            };
            let part = if at(&m, "partial").truthy() {
                " (what was sent so far)"
            } else {
                ""
            };
            println!("{name}: {} MB, {}{part}", mb(&bytes), counts.join(", "));
        }
        return Ok(0);
    }
    let mut what: Vec<String> = text(ns, "what")
        .split(',')
        .map(|w| pycompat::strip(w).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if what.is_empty() {
        what = BK::CONTENTS.iter().map(|c| (*c).to_string()).collect();
    }
    let (name, to) = (text(ns, "backup"), text(ns, "to"));
    // (a new computer goes on with the key the backups have)
    keys.adopt(h)?;
    let r = BK::restore(
        h,
        &target,
        &keys,
        &BK::Restore {
            name: &name,
            folder: &folder,
            what: &what,
            to: &to,
            overwrite: arg(ns, "overwrite").truthy(),
        },
        &note,
        None,
        None,
    )?;
    println!(
        "backup {} of {}: {} files put back, {} there already",
        at(&r, "restored").to_str(),
        at(&r, "machine").to_str(),
        at(&r, "files").to_str(),
        at(&r, "skipped").to_str()
    );
    if at(&r, "failed").truthy() {
        println!(
            "{} couldn't be put back (said above): run it again, or pick an older backup",
            at(&r, "failed").to_str()
        );
    }
    if at(&r, "pending").truthy() {
        let users = O::catalogue(h).map(|db| O::in_use(&db)).unwrap_or_default();
        if let Some(who) = users.first() {
            println!(
                "the catalogue and settings go in place when fusion api starts next ({who} has the catalogue open: \
                 restart it)"
            );
        } else {
            let put = BK::apply_pending(h, &note)?;
            let aside: Vec<String> = put
                .as_ref()
                .map(|p| {
                    list_of(&at(p, "moved_aside"))
                        .iter()
                        .map(Py::to_str)
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "the catalogue and settings are in place{}",
                if aside.is_empty() {
                    String::new()
                } else {
                    format!("; moved aside: {}", aside.join(", "))
                }
            );
        }
    }
    Ok(0)
}
