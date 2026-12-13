//! The Rust side of rust/tools/watch_parity.py: a Watcher driven a step at a time.
//!
//! The first line on stdin sets it up: {"home", "flags", "dirs", "use_db", "runner"}. Each line
//! after is a step ({"do": ...}); each gets one line back: {"ok": result} or {"error": "Type: msg"}.

use std::io::BufRead;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_config::{Env, Paths, PyError, Result};
use fusion_nodes::nodes::{self, Ctx};
use fusion_nodes::peer;
use fusion_watch::Watcher;
use pycompat::{Dict, Py};

fn s(t: &str) -> Py {
    Py::Str(t.into())
}

fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
    d.get_str(k).unwrap_or(&Py::None)
}

fn strings(v: &Py) -> Vec<String> {
    match v {
        Py::List(x) => x.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    }
}

struct Probe {
    w: Arc<Watcher>,
    events: Arc<Mutex<Vec<Py>>>,
    logs: Arc<Mutex<Vec<Py>>>,
    background: Option<tokio::task::JoinHandle<()>>,
}

fn setup(conf: &Dict) -> Result<Probe> {
    let mut env = Env::process();
    env.set("PYTTS_HOME", &get(conf, "home").to_str());
    let paths = Paths::from_env(&env);
    let (cfg, _) = fusion_config::settings::load(get(conf, "flags"), None, &paths, &env)?;
    let ctx = Ctx { cfg, env, paths };
    let events: Arc<Mutex<Vec<Py>>> = Arc::default();
    let logs: Arc<Mutex<Vec<Py>>> = Arc::default();
    let (ev, lg) = (events.clone(), logs.clone());
    let w = Watcher::new(
        ctx,
        &strings(get(conf, "dirs")),
        Arc::new(move |m: &str| lg.lock().unwrap_or_else(|e| e.into_inner()).push(s(m))),
        Some(Arc::new(move |e: Dict| {
            ev.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Py::Dict(e))
        })),
        get(conf, "use_db").truthy(),
    );
    let runner = strings(get(conf, "runner"));
    if !runner.is_empty() {
        *w.command.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(
            move |_w: &Watcher, list: &str, known: bool, prep: &[String]| {
                let mut c = runner.clone();
                c.push(list.to_string());
                c.push(if known { "--known" } else { "--all" }.to_string());
                c.extend(prep.iter().cloned());
                c
            },
        );
    }
    Ok(Probe {
        w,
        events,
        logs,
        background: None,
    })
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| PyError::new("RuntimeError", e.to_string()))
}

async fn step(p: &mut Probe, st: &Dict) -> Result<Py> {
    let w = p.w.clone();
    let files = strings(get(st, "files"));
    Ok(match get(st, "do").to_str().as_str() {
        "scan" => {
            let ready = blocking(move || w.scan()).await??;
            Py::List(ready.iter().map(|r| s(r)).collect())
        }
        "status" => Py::Dict(w.status()),
        "folders" => Py::List(
            blocking(move || w.folders())
                .await??
                .into_iter()
                .map(Py::Dict)
                .collect(),
        ),
        "once" => {
            w.run_forever(true).await;
            Py::None
        }
        "start_once" => {
            p.background = Some(tokio::spawn(async move { w.run_forever(true).await }));
            Py::None
        }
        "join" => {
            if let Some(t) = p.background.take() {
                let _ = t.await;
            }
            Py::None
        }
        "wait_event" => {
            let (kind, n) = (
                get(st, "type").to_str(),
                fusion_reads::py::py_int(get(st, "n")).unwrap_or(1),
            );
            for _ in 0..400 {
                let seen = p
                    .events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .filter(|e| matches!(e, Py::Dict(d) if get(d, "type").to_str() == kind))
                    .count() as i64;
                if seen >= n {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Py::None
        }
        "sleep" => {
            let secs = fusion_reads::py::py_float(get(st, "s")).unwrap_or(0.0);
            tokio::time::sleep(Duration::from_secs_f64(secs)).await;
            Py::None
        }
        "events" => Py::List(std::mem::take(
            &mut *p.events.lock().unwrap_or_else(|e| e.into_inner()),
        )),
        "logs" => Py::List(std::mem::take(
            &mut *p.logs.lock().unwrap_or_else(|e| e.into_inner()),
        )),
        "stop_run" => {
            w.stop_run();
            Py::None
        }
        "drain_run" => {
            w.drain_run(get(st, "then_pause").truthy());
            Py::None
        }
        "suspend_run" => Py::Bool(w.suspend_run()),
        "resume_run" => Py::Bool(w.resume_run()),
        "kill_run" => {
            w.kill_run();
            Py::None
        }
        "pause" => {
            w.pause();
            Py::None
        }
        "resume" => {
            w.resume();
            Py::None
        }
        "stop" => {
            w.stop();
            Py::None
        }
        "queue_add" => {
            w.queue_add(&files);
            Py::None
        }
        "list_now" => {
            w.list_now();
            Py::None
        }
        "inline" => {
            w.set_inline_lists(get(st, "on").truthy());
            Py::None
        }
        "wait_listings" => {
            for _ in 0..400 {
                if !w.listings_going() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Py::None
        }
        "fail_next" => {
            w.set_fetch_next(&get(st, "file").to_str(), 0.0);
            Py::None
        }
        "retry" => Py::Int((w.retry(&files) as i64).into()),
        "skip" => Py::Int((w.skip(&files) as i64).into()),
        "reorder" => {
            w.reorder(&files);
            Py::None
        }
        "fetch" => {
            let (got, later) = w.fetch_remote(&files).await;
            Py::List(vec![
                Py::List(got.iter().map(|x| s(x)).collect()),
                Py::List(later.iter().map(|x| s(x)).collect()),
            ])
        }
        "runs" => {
            w.run_batches(files).await;
            Py::None
        }
        "run" => Py::Int(
            w.run_batch(&files, get(st, "known_only").truthy(), &[])
                .await?
                .into(),
        ),
        "command" => {
            let cmd = w.default_command(
                &get(st, "list").to_str(),
                get(st, "known").truthy(),
                &strings(get(st, "prep")),
            );
            Py::List(cmd.iter().map(|x| s(x)).collect())
        }
        "room" => Py::Int(
            w.room(fusion_reads::py::py_int(get(st, "pending")).unwrap_or(0) as usize)
                .into(),
        ),
        "load" => Py::Dict(
            nodes::LOAD
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        ),
        "me" => s(&w.me()),
        "done" => Py::Bool(w.done(std::path::Path::new(&get(st, "path").to_str()))),
        "file_log" => w
            .file_log(&get(st, "file").to_str())
            .map_or(Py::None, |l| s(&l)),
        "series" => {
            let (now, last) = w.series();
            Py::List(vec![Py::List(now), Py::List(last)])
        }
        other => return Err(PyError::new("ValueError", format!("unknown step {other}"))),
    })
}

#[tokio::main]
async fn main() {
    let mut lines = std::io::stdin().lock().lines();
    let first = lines.next().and_then(|l| l.ok()).unwrap_or_default();
    let conf = match pycompat::json_loads(&first) {
        Ok(Py::Dict(d)) => d,
        _ => {
            println!("{{\"error\": \"ValueError: no setup\"}}");
            return;
        }
    };
    let mut probe = match setup(&conf) {
        Ok(p) => p,
        Err(e) => {
            println!("{}", reply(Err(e)));
            return;
        }
    };
    for line in lines {
        let Ok(line) = line else { break };
        let answer = match pycompat::json_loads(&line) {
            Ok(Py::Dict(st)) => step(&mut probe, &st).await,
            _ => Err(PyError::new("ValueError", "not a step")),
        };
        println!("{}", reply(answer));
    }
}

fn reply(r: Result<Py>) -> String {
    let mut out = Dict::new();
    match r {
        Ok(v) => out.insert(s("ok"), v),
        Err(e) => out.insert(s("error"), s(&peer::described(&e))),
    };
    peer::wire_json(&Py::Dict(out)).unwrap_or_default()
}
