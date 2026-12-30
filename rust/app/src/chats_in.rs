//! Chats brought in from ChatGPT, Claude, Gemini and others (ADR-220): `POST /api/ask/import`, `fusion chats import`,
//! and an export dropped anywhere else. `fusion_ask::bring` does it; here are the job that says how far it is, and how
//! the last one went, so it can be taken back.
//!
//! ```text
//! <home>/imports/chats.json     how the last one went
//! <home>/imports/in/<id>/       what's sent from a browser, until it's brought in (`imports`)
//! ```

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fusion_ask::Ask;
use fusion_ask::bring::Along;
use fusion_config::PyError;
use fusion_reads::jobs::{Job, new_job};
use fusion_reads::py::{dict, int, s};
use fusion_resources::model::py_of_json;
use serde_json::{Value, json};

use crate::imports::{drop_uploads, typed, uploaded};

/// The one at work: two at once would bring the same chat twice.
static WORK: LazyLock<Mutex<Option<Arc<Job>>>> = LazyLock::new(Mutex::default);

fn home() -> PathBuf {
    fusion_reads::api::home(&crate::added::api())
}

fn last_file(home: &Path) -> PathBuf {
    home.join("imports").join("chats.json")
}

fn last(home: &Path) -> Value {
    std::fs::read(last_file(home))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

fn keep(home: &Path, v: &Value) {
    let to = last_file(home);
    let part = to.with_extension("part");
    if let Some(d) = to.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&part, v.to_string()).and_then(|()| std::fs::rename(&part, &to))
    {
        eprintln!("fusion: how the import of chats went isn't kept: {e}");
    }
}

fn working() -> Option<String> {
    WORK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|j| j.status() == "running")
        .map(|j| j.id.clone())
}

pub fn state() -> Value {
    json!({"job": working(), "last": last(&home())})
}

/// Starts one from `{uploads}` or `{paths}`: `{job}`.
pub fn start(ask: Arc<Ask>, body: &Value) -> Result<Value, String> {
    let list = |k: &str| -> Vec<String> {
        body[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    };
    let uploads = list("uploads");
    let home = home();
    let mut paths: Vec<PathBuf> = list("paths").iter().map(|p| typed(p)).collect();
    if let Some(p) = paths.iter().find(|p| !p.exists()) {
        return Err(format!(
            "There's nothing at {} on the computer Fusion runs on.",
            p.display()
        ));
    }
    for id in &uploads {
        paths.push(uploaded(&home, id)?);
    }
    if paths.is_empty() {
        return Err("Choose the file ChatGPT, Claude or Google sent you.".into());
    }
    Ok(json!({"job": go(ask, home, paths, uploads)?}))
}

fn go(
    ask: Arc<Ask>,
    home: PathBuf,
    paths: Vec<PathBuf>,
    uploads: Vec<String>,
) -> Result<String, String> {
    let mut at = WORK.lock().unwrap_or_else(PoisonError::into_inner);
    if at.as_ref().is_some_and(|j| j.status() == "running") {
        return Err("Fusion is bringing chats in already. Wait for it, or stop it in Jobs.".into());
    }
    let job = new_job(
        &crate::added::api(),
        "chats",
        "Bringing chats in",
        Arc::new(move |job: &Arc<Job>| {
            let got = one(&ask, &home, &paths, job);
            drop_uploads(&home, &uploads);
            got.map(|v| py_of_json(&v))
                .map_err(|e| PyError::new("ValueError", e))
        }),
    );
    let id = job.id.clone();
    *at = Some(job);
    Ok(id)
}

fn work_dir(home: &Path) -> PathBuf {
    home.join("imports")
        .join(format!("chats-{}", std::process::id()))
}

fn one(ask: &Ask, home: &Path, paths: &[PathBuf], job: &Arc<Job>) -> Result<Value, String> {
    let work = work_dir(home);
    let mut said: Option<Instant> = None;
    let got = ask.bring(paths, &work, &mut |a: Along| {
        if said.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            said = Some(Instant::now());
            job.add(dict([
                ("type", s("progress")),
                ("done", int((a.done / 1024) as i64)),
                ("total", int((a.total / 1024).max(1) as i64)),
                ("text", s(format!("{} chats read", a.chats))),
            ]));
        }
        !job.is_cancelled()
    });
    let _ = std::fs::remove_dir_all(&work);
    let mut v = got.map_err(|e| e.0)?.json();
    // (a page doesn't show thousands)
    if let Some(l) = v["left"].as_array_mut() {
        l.truncate(50);
    }
    v["at"] = json!(crate::dictionary::now());
    keep(home, &v);
    Ok(v)
}

/// Takes an import back: `{batch}`, or the last one.
pub fn undo(ask: &Ask, body: &Value) -> Result<Value, String> {
    let home = home();
    let mut v = last(&home);
    let batch = body["batch"]
        .as_str()
        .or(v["batch"].as_str())
        .unwrap_or_default()
        .to_string();
    if batch.is_empty() {
        return Err("There's no import to undo.".into());
    }
    let (gone, stayed) = ask.unbring(&batch).map_err(|e| e.0)?;
    if v["batch"] == json!(batch) {
        v["undone"] = json!(true);
        keep(&home, &v);
    }
    Ok(json!({"deleted": gone, "stayed": stayed}))
}

/// Takes a zip that is an export of chats, however it came (dropped on Home, sent from a phone, in a watched folder).
pub fn take(path: &Path) -> Option<String> {
    let home = home();
    let work = work_dir(&home);
    let app = fusion_chats::Files::open(&[path.to_path_buf()], &work)
        .ok()
        .and_then(|f| fusion_chats::quick(&f));
    let _ = std::fs::remove_dir(&work);
    let app = app?;
    let ask = Ask::new(fusion_config::env::Env::process()).ok()?;
    match go(ask, home, vec![path.to_path_buf()], Vec::new()) {
        Ok(_) => Some(format!("{} chats", app.name())),
        Err(e) => {
            eprintln!(
                "fusion: the chats in {} aren't brought in: {e}",
                path.display()
            );
            None
        }
    }
}

/// `fusion chats import PATH…`
pub fn command(ask: &Ask, paths: &[String]) -> Result<bool, String> {
    let here = std::env::current_dir().unwrap_or_default();
    let paths: Vec<PathBuf> = paths.iter().map(|p| here.join(typed(p))).collect();
    let home = home();
    let work = work_dir(&home);
    let mut last = Instant::now();
    let got = ask.bring(&paths, &work, &mut |a| {
        if last.elapsed() > Duration::from_secs(2) {
            last = Instant::now();
            eprintln!("{} chats, {}%", a.chats, a.done * 100 / a.total.max(1));
        }
        true
    });
    let _ = std::fs::remove_dir_all(&work);
    let got = got.map_err(|e| e.0)?;
    println!("{}", got.says());
    for (name, why) in got.left.iter().take(20) {
        println!("Not read: {name}. {why}.");
    }
    let mut v = got.json();
    v["at"] = json!(crate::dictionary::now());
    keep(&home, &v);
    Ok(got.left.is_empty())
}
