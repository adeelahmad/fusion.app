//! `fusion train-remote check|trial <plugin>`: a compute plugin (RunPod, AWS SageMaker; ADR-041) tried with the
//! owner's real keys before their own clips go there (2026-12-07). `check` spends (almost) nothing; `trial` trains
//! whisper tiny on invented clips for a few steps on the cheapest GPU, stops itself after 20 minutes, and cleans up.
//! The same check is on the API: `POST /api/tune/speech/train {"where": "plugin:<id>", "check": true}`.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use fusion_tune::speech::trial;
use serde_json::{Value, json};

static STOP: AtomicBool = AtomicBool::new(false);

const USAGE: &str = "\
fusion train-remote check <plugin>      try the plugin's keys and settings (spends nothing, or a tiny fraction of a cent)
fusion train-remote trial <plugin>      train whisper tiny on invented clips there, to see the whole loop work
    --minutes N        stop it after N minutes (20; never more than the plugin's own \"Stop after\")
    --gpu NAME         RunPod: the GPU (`cheapest`, the default for a trial: the lowest-priced one with stock)
    --cloud C          RunPod: SECURE or COMMUNITY (the plugin's setting when not given)
    --instance TYPE    AWS: the instance type (ml.g4dn.xlarge for a trial: the cheapest GPU on SageMaker)
    --model FILE       a whisper.cpp model to start from (whisper tiny, fetched once, when not given)
    --yes              don't ask before spending
<plugin> is runpod, aws, lambda or azure. Set their keys first: make plugins, restart Fusion, then Settings › Plugins.";

fn home() -> PathBuf {
    let env = fusion_config::Env::process();
    PathBuf::from(fusion_config::brand::home(&env).to_string())
}

/// The value after `--name`, taken out of `args`.
fn take(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 >= args.len() {
        return None;
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Some(v)
}

pub fn command(words: &[String]) -> ExitCode {
    let mut args: Vec<String> = words.to_vec();
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    // the owner's OK for its cost, given here (ADR-112)
    if yes {
        fusion_spend::cost::confirm(
            fusion_spend::Kind::Training,
            "training:*",
            "command line (--yes)",
        );
    }
    args.retain(|a| a != "--yes" && a != "-y");
    let minutes = take(&mut args, "--minutes");
    let gpu = take(&mut args, "--gpu");
    let cloud = take(&mut args, "--cloud");
    let instance = take(&mut args, "--instance");
    let model = take(&mut args, "--model");
    let (Some(what), Some(plugin)) = (args.first(), args.get(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let h = home();
    let _ = fusion_spend::install(&h);
    let known = trial::plugins();
    if !known.iter().any(|p| p == plugin) {
        eprintln!(
            "There's no compute plugin `{plugin}` in {} (there are: {}). From Fusion's folder run `make plugins`, \
             restart Fusion, and set its keys in Settings › Plugins.",
            h.display(),
            if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            }
        );
        return ExitCode::from(1);
    }
    match what.as_str() {
        "check" => check(&h, plugin, gpu, cloud, instance),
        "trial" => {
            let minutes = match minutes.map(|m| m.parse::<u32>()) {
                None => trial::MINUTES,
                Some(Ok(m)) if (5..=240).contains(&m) => m,
                Some(_) => {
                    eprintln!("--minutes: a whole number from 5 to 240");
                    return ExitCode::from(2);
                }
            };
            let mut params = json!({"max_hours": f64::from(minutes) / 60.0});
            if plugin == "runpod" {
                params["gpu"] = json!(gpu.unwrap_or_else(|| "cheapest".into()));
            } else if let Some(g) = gpu {
                params["gpu"] = json!(g);
            }
            if let Some(c) = cloud {
                params["cloud"] = json!(c.to_ascii_uppercase());
            }
            if plugin == "aws" {
                params["instance_type"] =
                    json!(instance.unwrap_or_else(|| "ml.g4dn.xlarge".into()));
            } else if let Some(i) = instance {
                params["instance_type"] = json!(i);
            }
            run_trial(&h, plugin, params, model, yes)
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn check(
    h: &std::path::Path,
    plugin: &str,
    gpu: Option<String>,
    cloud: Option<String>,
    instance: Option<String>,
) -> ExitCode {
    let Ok((id, node)) = fusion_tune::speech::remote::place(&format!("plugin:{plugin}")) else {
        return ExitCode::from(1);
    };
    let work = fusion_tune::speech::dir(h).join("check");
    let _ = std::fs::create_dir_all(&work);
    let mut params = json!({"action": "check", "name": "check"});
    for (k, v) in [("gpu", gpu), ("cloud", cloud), ("instance_type", instance)] {
        if let Some(v) = v {
            params[k] = json!(v);
        }
    }
    let r = match crate::plugin::compute_call(&id, &node, params, None, &work) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{plugin}: {e}");
            return ExitCode::from(1);
        }
    };
    if let Some(e) = r["error"].as_str() {
        eprintln!("{plugin}: {e}");
        return ExitCode::from(1);
    }
    let out = &r["outputs"];
    println!("{plugin}: checking its settings (nothing is trained)");
    for s in out["checks"].as_array().cloned().unwrap_or_default() {
        println!(
            "  {} {}: {}",
            if s["ok"] == true { "ok  " } else { "FAIL" },
            s["what"].as_str().unwrap_or(""),
            s["detail"].as_str().unwrap_or("")
        );
    }
    if let Some(c) = out.get("cheapest").filter(|c| !c.is_null()) {
        println!(
            "  The cheapest GPU with stock there now: {} at ${:.2} an hour (a trial takes it)",
            c["gpu"].as_str().unwrap_or("?"),
            c["usd_per_hour"].as_f64().unwrap_or(0.0)
        );
    }
    if out["ok"] == true {
        println!("All good. Next: fusion train-remote trial {plugin}");
        ExitCode::SUCCESS
    } else {
        println!("Fix what failed in Settings › Plugins › {plugin}, then check again.");
        ExitCode::from(1)
    }
}

fn ask(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim(), "y" | "Y" | "yes")
}

fn run_trial(
    h: &std::path::Path,
    plugin: &str,
    params: Value,
    model: Option<String>,
    yes: bool,
) -> ExitCode {
    // the price first, so the owner says yes to a figure
    let Ok((id, node)) = fusion_tune::speech::remote::place(&format!("plugin:{plugin}")) else {
        return ExitCode::from(1);
    };
    let work = fusion_tune::speech::dir(h).join("check");
    let _ = std::fs::create_dir_all(&work);
    let mut qp = params.clone();
    qp["action"] = json!("quote");
    qp["name"] = json!("quote");
    let q = match crate::plugin::compute_call(&id, &node, qp, None, &work) {
        Ok(r) if r["error"].is_null() => r["outputs"].clone(),
        Ok(r) => {
            eprintln!("{plugin}'s price: {}", r["error"].as_str().unwrap_or("?"));
            return ExitCode::from(1);
        }
        Err(e) => {
            eprintln!("{plugin}'s price: {e}");
            return ExitCode::from(1);
        }
    };
    let rate = q["usd_per_hour"].as_f64().unwrap_or(0.0);
    let hours = q["max_hours"].as_f64().unwrap_or(0.0);
    println!(
        "Trial on {}: {} an hour{}, stopped after {:.0} minutes at most, so it costs at most ${:.2}.",
        q["what"].as_str().unwrap_or(plugin),
        format_args!("${rate:.2}"),
        if q["estimated"] == true {
            " (estimated)"
        } else {
            ""
        },
        hours * 60.0,
        rate * hours
    );
    println!(
        "It uploads invented clips (tones with invented words) and whisper tiny: nothing of yours. Ctrl-C stops it \
         there too."
    );
    if !yes && !ask("Start it?") {
        println!("Nothing started.");
        return ExitCode::SUCCESS;
    }
    // a yes to the figure above is the owner's OK for its cost (ADR-112)
    if !yes {
        fusion_spend::cost::confirm(fusion_spend::Kind::Training, "training:*", "command line");
    }
    let model = match model {
        Some(m) => PathBuf::from(m),
        None => {
            println!("Fetching whisper tiny (75 MB, once)…");
            match trial::tiny_model(h) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
        }
    };
    // Ctrl-C asks the plugin to stop it there, once; a second one leaves at once
    let _ = std::thread::Builder::new()
        .name("trial-ctrl-c".into())
        .spawn(|| {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async {
                if tokio::signal::ctrl_c().await.is_ok() {
                    eprintln!(
                        "\nStopping the trial there (Ctrl-C again to leave without waiting)…"
                    );
                    STOP.store(true, Ordering::Relaxed);
                }
                if tokio::signal::ctrl_c().await.is_ok() {
                    std::process::exit(130);
                }
            });
        });
    let mut say = |m: &str| {
        let t = chrono_now();
        println!("[{t}] {m}");
    };
    let out = match trial::run(h, plugin, &model, params, &STOP, &mut say) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("The trial didn't start: {e}");
            return ExitCode::from(1);
        }
    };
    println!();
    if !out.log_tail.is_empty() {
        println!("The trainer's log (its end):");
        for l in &out.log_tail {
            println!("  {l}");
        }
    }
    println!(
        "Ran {:.0} minutes; cost about ${:.3} (written to Settings › AI spend under training).",
        out.minutes, out.usd
    );
    if !out.left.is_empty() {
        println!("LEFT THERE, remove it yourself: {}", out.left);
    }
    let report = trial::dir(h).join("last.json");
    let _ = std::fs::write(&report, serde_json::to_vec_pretty(&out).unwrap_or_default());
    if out.ok {
        println!(
            "The trial worked: uploaded, trained on {plugin}'s GPU, brought back and cleaned up. Your own runs \
             can go there now (Datasets › Fine-tune › Speech). Report: {}",
            report.display()
        );
        ExitCode::SUCCESS
    } else {
        println!(
            "The trial {}: {}. Report: {}",
            if out.stopped { "was stopped" } else { "failed" },
            if out.error.is_empty() {
                "see above"
            } else {
                &out.error
            },
            report.display()
        );
        ExitCode::from(1)
    }
}

/// The time of day, for the trial's lines (HH:MM:SS, local time when the system says, else UTC).
fn chrono_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s % 3600 / 60, s % 60)
}
