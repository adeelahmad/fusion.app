//! `fusion flow run <flow> <file>...` (plan P16): runs a flow on files through the running app, as the run dialog
//! does. Each file is found in the catalogue by its path (a recording, or a resource), or catalogued as a resource
//! of its own; the run starts with the nodes `--off` names switched off, and is followed until it ends.
//!
//! `fusion flow engine [set <key>=<value>...]`: the workflow engine's status and limits (runs at once, tries again,
//! the waits between, steps a file may take in a run). Set goes through the running app, which takes the limits at
//! once, or into flows.json when the app isn't running.

use std::process::ExitCode;
use std::time::Duration;

use fusion_mcp::app_api::AppApi;
use serde_json::{Value, json};

const USAGE: &str = "usage: fusion flow run <flow> <file>... [--off <node>[,<node>...]] [--no-wait]
       fusion flow engine [set <key>=<value>...]
  run: runs the flow on these files through the running app (start it with `fusion`), each file found in the
  catalogue by its path or added to it. --off switches nodes off for this run only; --no-wait starts the run
  and returns.
  engine: the workflow engine's status and limits. set changes them (the running app takes them at once):
    max_parallel_runs=4     runs starting steps at once (0: no limit)
    max_retries=3           tries again after a failure, at most
    retry_waits_s=60,300,1800  seconds before each try again (the last repeats)
    max_steps=5000          steps one file may take in one run (0: no limit)
  `<key>=default` puts one back.";

/// The running app's API, as this computer's settings place it.
pub(crate) fn app_api() -> Result<AppApi, String> {
    let env = fusion_config::Env::process();
    let home = std::path::PathBuf::from(fusion_config::brand::home(&env).to_string());
    let api = fusion_reads::api::shared(env, None, None);
    let cfg = api
        .cfg()
        .map_err(|e| format!("the settings: {}", e.message))?;
    let host = cfg.get("api_host").to_str();
    let port = cfg
        .get("api_port")
        .to_str()
        .trim()
        .parse::<u16>()
        .unwrap_or(8767);
    AppApi::new(
        &fusion_mcp::app_api::base_for(if host == "None" { "" } else { &host }, port),
        home.join("web.token"),
    )
}

struct Args {
    flow: String,
    files: Vec<String>,
    off: Vec<String>,
    wait: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut it = args.iter();
    match it.next().map(String::as_str) {
        Some("run") => {}
        Some(other) => return Err(format!("`fusion flow {other}` isn't a flow command")),
        None => return Err("which command? (run)".into()),
    }
    let mut out = Args {
        flow: String::new(),
        files: Vec::new(),
        off: Vec::new(),
        wait: true,
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--off" => {
                let v = it.next().ok_or("--off needs the nodes' ids")?;
                out.off.extend(
                    v.split(',')
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_string),
                );
            }
            "--no-wait" => out.wait = false,
            f if f.starts_with("--") => return Err(format!("`{f}` isn't something run takes")),
            f if out.flow.is_empty() => out.flow = f.to_string(),
            f => out.files.push(f.to_string()),
        }
    }
    if out.flow.is_empty() {
        return Err("which flow? (its id, as `fusion` lists it on the Flows page)".into());
    }
    if out.files.is_empty() {
        return Err("which files?".into());
    }
    Ok(out)
}

/// A node's counts in a word: `done 3, failed 1`.
fn counts_line(c: &Value) -> String {
    c.as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

async fn run(a: Args) -> Result<ExitCode, String> {
    let api = app_api()?;
    let mut refs = Vec::new();
    for f in &a.files {
        let path = fusion_config::homeplace::real(std::path::Path::new(f))
            .map_err(|e| format!("{f}: {e}"))?;
        let found = api
            .post(
                &["api", "resources", "find"],
                &json!({"path": path.to_string_lossy(), "add": true}),
            )
            .await
            .map_err(|e| format!("{f}: {e} (is the app running? start it with `fusion`)"))?;
        let r = found["ref"].as_str().unwrap_or_default().to_string();
        println!(
            "{} is {r}{}",
            path.display(),
            if found["added"] == true {
                " (added to the catalogue)"
            } else {
                ""
            }
        );
        refs.push(r);
    }
    let mut body = json!({"scope": {"by": "ids", "ids": refs}});
    if !a.off.is_empty() {
        body["off"] = json!(a.off);
    }
    let started = api.post(&["api", "flows", &a.flow, "runs"], &body).await?;
    let Some(run) = started["run"].as_str().map(str::to_string) else {
        let why = started["problems"]
            .as_array()
            .map(|p| {
                p.iter()
                    .map(|x| x["message"].as_str().unwrap_or("").to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| started.to_string());
        return Err(format!("the run didn't start: {why}"));
    };
    println!(
        "Run {run} of {} started: {}/flows/runs/{run}",
        a.flow,
        api.base()
    );
    if !a.wait {
        return Ok(ExitCode::SUCCESS);
    }
    let mut last = String::new();
    loop {
        let v = api.get(&["api", "flows", "runs", &run], &[]).await?;
        let info = &v["run"];
        let mut lines: Vec<String> = info["counts"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(node, c)| format!("  {node}: {}", counts_line(c)))
                    .collect()
            })
            .unwrap_or_default();
        lines.sort();
        let now = lines.join("\n");
        if now != last {
            println!("{now}");
            last = now;
        }
        let state = info["state"].as_str().unwrap_or("");
        if matches!(state, "done" | "failed" | "cancelled") {
            let failed = info["counts"]
                .as_object()
                .is_some_and(|m| m.values().any(|c| c["failed"].as_i64().unwrap_or(0) > 0));
            println!(
                "The run {}{}.",
                if state == "done" { "finished" } else { state },
                if failed { ", with failures" } else { "" }
            );
            if let Some(e) = info["error"].as_str() {
                println!("{e}");
            }
            return Ok(if state == "done" && !failed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            });
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// `fusion flow engine set` words as flows.json changes (`default`: null, back to the default).
fn engine_changes(words: &[String]) -> Result<serde_json::Map<String, Value>, String> {
    let mut out = serde_json::Map::new();
    for w in words {
        let (k, v) = w
            .split_once('=')
            .ok_or_else(|| format!("`{w}`: write <key>=<value>, such as max_parallel_runs=2"))?;
        let (k, v) = (k.trim(), v.trim());
        if !fusion_steps::settings::LIVE.contains(&k) {
            return Err(format!(
                "`{k}` isn't an engine limit ({})",
                fusion_steps::settings::LIVE.join(", ")
            ));
        }
        let number = |s: &str| {
            s.trim()
                .parse::<u64>()
                .map_err(|_| format!("{k}: `{s}` isn't a whole number, 0 or more"))
        };
        let value = if v == "default" {
            Value::Null
        } else if k == "retry_waits_s" {
            json!(
                v.split(',')
                    .filter(|x| !x.trim().is_empty())
                    .map(number)
                    .collect::<Result<Vec<u64>, String>>()?
            )
        } else {
            json!(number(v)?)
        };
        out.insert(k.to_string(), value);
    }
    if out.is_empty() {
        return Err("set what? (max_parallel_runs=2, max_retries=5, ...)".into());
    }
    Ok(out)
}

/// The limits, a line each.
fn limits_lines(l: &Value) -> String {
    let n = |k: &str| {
        l[k].as_u64()
            .map_or("as each step says".to_string(), |v| v.to_string())
    };
    let off = |k: &str| match l[k].as_u64() {
        Some(0) | None => "no limit".to_string(),
        Some(v) => v.to_string(),
    };
    let waits = l["retry_waits_s"]
        .as_array()
        .map_or("as each step says".to_string(), |w| {
            w.iter()
                .map(|x| format!("{}s", x.as_u64().unwrap_or(0)))
                .collect::<Vec<_>>()
                .join(", ")
        });
    format!(
        "  runs at once: {}\n  tries again after a failure: {}\n  waits before each: {waits} (the last repeats)\n  \
         steps one file may take in a run: {}",
        off("max_parallel_runs"),
        n("max_retries"),
        off("max_steps")
    )
}

async fn engine(words: &[String]) -> Result<ExitCode, String> {
    let env = fusion_config::Env::process();
    let home = std::path::PathBuf::from(fusion_config::brand::home(&env).to_string());
    let api = app_api().ok();
    if words.first().map(String::as_str) == Some("set") {
        let changes = engine_changes(&words[1..])?;
        if let Some(api) = &api {
            match api
                .put(
                    &["api", "flows", "settings"],
                    &Value::Object(changes.clone()),
                )
                .await
            {
                Ok(v) => {
                    println!(
                        "Saved; the running engine took them at once:\n{}",
                        limits_lines(&v["settings"])
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                // the app answered no: say why, write nothing
                Err(e) if !e.starts_with("Fusion didn't answer") => return Err(e),
                Err(_) => {}
            }
        }
        let now = fusion_steps::settings::save(&home, &changes)?;
        println!(
            "Saved to {} (the app isn't running: it takes them when it starts):\n{}",
            home.join(fusion_steps::settings::FILE).display(),
            limits_lines(&serde_json::to_value(now.limits()).unwrap_or(Value::Null))
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(w) = words.first() {
        return Err(format!(
            "`fusion flow engine {w}` isn't something it does (set)"
        ));
    }
    let status = match &api {
        Some(api) => api.get(&["api", "flows", "engine"], &[]).await.ok(),
        None => None,
    };
    let Some(v) = status.filter(|v| v["running"] == true) else {
        let set = fusion_steps::settings::load(&home);
        println!(
            "The workflow engine isn't running ({}).\nIts limits:\n{}",
            if set.enabled {
                "the app isn't running: start it with `fusion`"
            } else {
                "it's off in flows.json"
            },
            limits_lines(&serde_json::to_value(set.limits()).unwrap_or(Value::Null))
        );
        return Ok(ExitCode::SUCCESS);
    };
    let now = &v["now"];
    let waiting = now["runs_waiting"].as_array().map_or(0, Vec::len);
    println!(
        "The workflow engine is running: {} runs not finished, {} working, {waiting} waiting for a place; {} steps \
         running, {} ready.{}",
        now["runs_active"],
        now["runs_working"],
        now["steps_running"],
        now["steps_ready"],
        match now["paused"].as_str() {
            Some(_) => " The app is paused.",
            None => "",
        }
    );
    for r in v["runs"].as_array().into_iter().flatten() {
        println!(
            "  {} {} ({}{})",
            r["id"].as_str().unwrap_or(""),
            r["flow"].as_str().unwrap_or(""),
            r["state"].as_str().unwrap_or(""),
            if r["waiting"] == true {
                ", waiting for a place"
            } else {
                ""
            }
        );
    }
    println!("Its limits:\n{}", limits_lines(&v["limits"]));
    Ok(ExitCode::SUCCESS)
}

/// `fusion flow ...`.
pub fn main(args: &[String]) -> ExitCode {
    if args.is_empty()
        || args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let is_engine = args.first().is_some_and(|a| a == "engine");
    let a = if is_engine {
        None
    } else {
        match parse(args) {
            Ok(a) => Some(a),
            Err(e) => {
                eprintln!("fusion flow: {e}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("fusion flow: {e}");
            return ExitCode::FAILURE;
        }
    };
    let done = match a {
        Some(a) => rt.block_on(run(a)),
        None => rt.block_on(engine(&args[1..])),
    };
    match done {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fusion flow: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_command_reads_flow_files_and_toggles() {
        let a = parse(&words(
            "run photos a.jpg b.pdf --off ocr,faces --off caption --no-wait",
        ))
        .unwrap();
        assert_eq!(a.flow, "photos");
        assert_eq!(a.files, ["a.jpg", "b.pdf"]);
        assert_eq!(a.off, ["ocr", "faces", "caption"]);
        assert!(!a.wait);
        assert!(parse(&words("run photos")).is_err());
        assert!(parse(&words("run")).is_err());
        assert!(parse(&words("go photos a.jpg")).is_err());
        assert!(parse(&words("run photos a.jpg --fast")).is_err());
        assert_eq!(
            counts_line(&json!({"done": 3, "failed": 1})),
            "done 3, failed 1"
        );
    }

    #[test]
    fn engine_limits_from_words() {
        let c = engine_changes(&words(
            "max_parallel_runs=2 max_retries=5 retry_waits_s=30,120 max_steps=default",
        ))
        .unwrap();
        assert_eq!(
            Value::Object(c),
            json!({"max_parallel_runs": 2, "max_retries": 5, "retry_waits_s": [30, 120], "max_steps": null})
        );
        assert!(engine_changes(&words("max_parallel_runs=-1")).is_err());
        assert!(engine_changes(&words("lanes=2")).is_err());
        assert!(engine_changes(&words("max_retries")).is_err());
        assert!(engine_changes(&[]).is_err());
        let lines = limits_lines(
            &json!({"max_parallel_runs": 0, "max_retries": 3, "retry_waits_s": [60, 300], "max_steps": 5000}),
        );
        assert!(
            lines.contains("runs at once: no limit") && lines.contains("60s, 300s"),
            "{lines}"
        );
    }
}
