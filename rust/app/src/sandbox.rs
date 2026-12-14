//! `fusion sandbox [check]`: says whether this build has the microVM (ADR-031) that the chat's shell,
//! `exec.cli`, `agent.run`'s shell, Label Studio and OpenRefine run in, and boots it once to prove it:
//! Alpine, no network, `uname -a`. The first check sets up the runtime and fetches the Alpine image.

use std::process::ExitCode;
use std::time::Duration;

use fusion_ask::sandbox::{Plan, default_exec};

/// The check's script and what it must print.
pub const CHECK_SCRIPT: &str = "uname -a && cat /etc/alpine-release && echo sandbox-ok";
use fusion_config::env::Env;
use fusion_config::settings::Paths;

fn usage() -> ExitCode {
    eprintln!(
        "usage: fusion sandbox [check | ls | logs <name> [N] | stop <name> | start <name> | restart <name> | rm <name>\n\
         \x20                     | images | pull <image> | rmi <image> [--force] | prune | df] [--json]\n\
         \x20 check    boot the sandbox's microVM once and run a command in it (the default)\n\
         \x20 ls       the VMs: running and stopped, what started each, CPU, memory, uptime\n\
         \x20 logs     what a VM's commands printed (the last N entries, 200 by default)\n\
         \x20 stop, start, restart, rm   one VM (rm stops it first)\n\
         \x20 images   the images pulled, their size and when last used; pull and rmi fetch or drop one\n\
         \x20 prune    remove Fusion's stopped VMs and the images no VM uses\n\
         \x20 df       the sandbox's disk use and what's free"
    );
    ExitCode::from(2)
}

pub fn command(words: &[String]) -> ExitCode {
    let json = words.iter().any(|w| w == "--json");
    let force = words.iter().any(|w| w == "--force");
    let words: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| !w.starts_with("--"))
        .collect();
    use crate::sandboxes as s;
    let out = match words.as_slice() {
        [] | ["check"] => return check(),
        ["ls"] => Ok(s::overview()["sandboxes"].clone()),
        ["images"] => Ok(s::overview()["images"].clone()),
        ["df"] => Ok(s::overview()["disk"].clone()),
        ["logs", name] => s::cli("logs", name, false, 200),
        ["logs", name, n] => match n.parse() {
            Ok(n) => s::cli("logs", name, false, n),
            Err(_) => return usage(),
        },
        [
            verb @ ("stop" | "start" | "restart" | "rm" | "pull" | "rmi"),
            name,
        ] => s::cli(verb, name, force, 0),
        ["prune"] => s::cli("prune", "", false, 0),
        _ => return usage(),
    };
    match out {
        Ok(v) if json => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Ok(v) => {
            print!("{}", s::text(words.first().copied().unwrap_or(""), &v));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e.message);
            ExitCode::from(1)
        }
    }
}

fn check() -> ExitCode {
    let Some(exec) = default_exec() else {
        eprintln!(
            "This build of Fusion has no sandbox, so the chat's shell, exec.cli, the agent's shell, Label Studio \
             and OpenRefine are off. Build it with the sandbox: make (on an Apple silicon Mac it's on by default), \
             or make FEATURES=sandbox elsewhere."
        );
        return ExitCode::from(1);
    };
    let paths = Paths::from_env(&Env::process());
    let bridge = std::path::PathBuf::from(paths.home.to_string()).join("sandbox-check");
    for d in ["bin", "rpc"] {
        if let Err(e) = std::fs::create_dir_all(bridge.join(d)) {
            eprintln!("Couldn't make {}: {e}", bridge.display());
            return ExitCode::from(1);
        }
    }
    let plan = check_plan(Some(bridge));
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Couldn't start: {e}");
            return ExitCode::from(1);
        }
    };
    println!(
        "Starting the sandbox (the first time sets up its runtime and fetches Alpine; give it a minute)…"
    );
    let started = std::time::Instant::now();
    let script = CHECK_SCRIPT;
    match rt.block_on(exec.run(&plan, script, Duration::from_secs(300))) {
        Ok(out) if out.code == 0 && out.stdout.contains("sandbox-ok") => {
            print!("{}", out.stdout);
            println!(
                "The sandbox works ({:.1} s): {}.",
                started.elapsed().as_secs_f64(),
                exec.about()
            );
            ExitCode::SUCCESS
        }
        Ok(out) => {
            eprintln!(
                "The sandbox started but the command failed (exit {}):\n{}{}",
                out.code, out.stdout, out.stderr
            );
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("The sandbox didn't start: {e}");
            ExitCode::from(1)
        }
    }
}

/// The check's VM (also the Sandboxes page's "Check" on a machine, ADR-100).
pub fn check_plan(bridge: Option<std::path::PathBuf>) -> Plan {
    Plan {
        name: "fusion-sandbox-check".into(),
        bridge,
        labels: vec![
            ("fusion.by".into(), "tool".into()),
            ("fusion.what".into(), "fusion sandbox check".into()),
        ],
        ..Plan::default()
    }
}
