//! Unit 12: pytts's command line. Every command parses its arguments as argparse does
//! (pycompat::argparse) and runs here; `pytts api` and `pytts ui` are served by the binary itself.

pub mod ai;
pub mod backup;
pub mod catalogue;
pub mod commands;
pub mod common;
pub mod dbpedia_import;
pub mod doctor;
pub mod extract;
pub mod graph;
pub mod listen;
pub mod rag;
pub mod repair;
pub mod restore;
pub mod run;
pub mod services;
pub mod setup;
pub mod voice;
pub mod voices_tui;

use common::{Ctx, Fail};

/// The commands this crate runs.
pub const OWN: [&str; 28] = [
    "config", "node", "store", "logs", "watch", "service", "update", "search", "speakers", "name",
    "show", "stats", "db", "serve", "graph", "ai", "run", "rag", "backup", "extract", "voice",
    "doctor", "setup", "install", "listen", "voices", "restore", "repair",
];

/// What the binary does with a command line.
pub enum Outcome {
    /// It ran here: exit with this status.
    Exit(i32),
    /// The binary runs this command line instead (`api ...`, `ui ...`).
    Run(Vec<String>),
}

/// `pytts api ...` and `pytts ui ...` as argparse reads them, written out again in one spelling for
/// the binary that serves them; Err: argparse said what ends the command (help, a usage error), with
/// the status to exit with.
pub fn spelled(cmd: &str, argv: &[String]) -> Result<Vec<String>, i32> {
    services::spelled(&Ctx::from_process(), cmd, argv)
}

/// Runs `pytts CMD ARGV...` (`root`: the folder the Python package is in, for the services it
/// starts).
pub fn run(cmd: &str, argv: &[String], debug: bool, root: &str) -> Outcome {
    if !OWN.contains(&cmd) {
        eprintln!("fusion: {cmd}: not a command (fusion --help lists them)");
        return Outcome::Exit(2);
    }
    let mut ctx = Ctx::from_process();
    if cmd == "watch" || cmd == "serve" || cmd == "run" {
        ctx.role = cmd.into();
    }
    if debug {
        ctx.env.set("PYTTS_DEBUG", "1");
    }
    let done = match cmd {
        "config" => commands::config(&ctx, argv),
        "node" => commands::node(&ctx, argv),
        "store" => commands::store(&ctx, argv),
        "logs" => commands::logs(&ctx, argv),
        "watch" => commands::watch(&ctx, argv),
        "service" => commands::service(&ctx, argv),
        "update" => commands::update(&ctx, argv),
        "search" => catalogue::search(&ctx, argv),
        "speakers" => catalogue::speakers(&ctx, argv),
        "name" => catalogue::name(&ctx, argv),
        "show" => catalogue::show(&ctx, argv),
        "stats" => catalogue::stats(&ctx, argv),
        "db" => catalogue::db(&ctx, argv),
        "graph" => graph::graph(&ctx, argv),
        "ai" => ai::ai(&ctx, argv),
        "run" => run::run(&ctx, argv),
        "rag" => rag::rag(&ctx, argv),
        "backup" => backup::backup(&ctx, argv),
        "extract" => extract::extract(&ctx, argv),
        "voice" => voice::voice(&ctx, argv),
        "restore" => restore::restore(&ctx, argv),
        "repair" => repair::repair(&ctx, argv),
        "doctor" => doctor::doctor(&ctx, argv),
        "setup" => setup::setup(&ctx, argv),
        "install" => setup::install(&ctx, argv),
        "listen" => listen::listen(&ctx, argv),
        "voices" => voices_tui::voices(&ctx, argv),
        _ => services::serve(&ctx, argv, root),
    };
    match done {
        Ok(code) => Outcome::Exit(code),
        Err(Fail::Run(argv)) => Outcome::Run(argv),
        Err(Fail::Parse(x)) => {
            print!("{}", x.stdout);
            eprint!("{}", x.stderr);
            Outcome::Exit(x.status)
        }
        Err(Fail::System(text)) => {
            if !text.is_empty() {
                eprintln!("{text}");
            }
            Outcome::Exit(1)
        }
        Err(Fail::Error(e)) => {
            // (an exception with no message is its name alone: `EOFError`)
            if e.message.is_empty() {
                eprintln!("Traceback (most recent call last):\n{}", e.kind);
            } else {
                eprintln!(
                    "Traceback (most recent call last):\n{}: {}",
                    e.kind, e.message
                );
            }
            Outcome::Exit(1)
        }
    }
}
