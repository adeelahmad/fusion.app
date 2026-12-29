//! Fine-tuning a chat model on a dataset version through a fine-tuning plugin (ADR-041 amended 2026-12-07): any
//! plugin with a node in the group `compute/finetune`, such as the OpenAI-compatible one (OpenAI, Azure OpenAI, or
//! a server the owner names).
//!
//! A run's folder is `<home>/tune/chat/<name>/`: `run.json` (what was asked, its state, the model it made, what it
//! cost) and `remote/` (the plugin's work folder: `train.jsonl` and `validation.jsonl`, the version's train and
//! validation rows as chat messages, and `checkpoint.json`, so a stop or a restart still reaches the job). The
//! version's test rows never leave: they are the held-out eval set (fusion-steps' `eval.set`).
//!
//! Before a run the plugin is asked its price (`quote`, with the tokens counted here: about one per four
//! characters) and the run starts only when it fits the AI budgets; what it cost is written to the AI spend ledger
//! when it ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::Result;
use serde_json::{Value, json};

use crate::speech::remote::{self, Call, in_work, usd};
use crate::store::{lookup_error, value_error};

/// The group a fine-tuning plugin's node is in.
pub const GROUP: &str = "compute/finetune";
/// The system message put before each example, unless the run gives its own ("" for none).
pub const SYSTEM: &str = "";

/// The fine-tuning plugins there are: `{"id", "node", "name"}` each (the app sets it).
pub type List = fn() -> Vec<Value>;
static LIST: RwLock<Option<List>> = RwLock::new(None);
static FOLLOWING: Mutex<Option<HashMap<String, Sender<()>>>> = Mutex::new(None);
/// The spend hooks: (check, record).
type Spend = (remote::Check, remote::Record);
static OWN: RwLock<(Option<Call>, Option<Spend>)> = RwLock::new((None, None));

pub fn set_list(list: List) {
    *LIST.write().unwrap_or_else(PoisonError::into_inner) = Some(list);
}

/// A plugin call and spend hooks of its own (else the speech runs' ones, [`remote::set_plugins`] and
/// [`remote::set_spend`], which the app sets for both).
pub fn set_hooks(call: Call, spend: Option<Spend>) {
    *OWN.write().unwrap_or_else(PoisonError::into_inner) = (Some(call), spend);
}

fn call_hook() -> Option<Call> {
    let own = OWN.read().unwrap_or_else(PoisonError::into_inner).0;
    own.or_else(|| remote::plugin_hooks().map(|h| h.0))
}

fn spend_hook() -> Option<Spend> {
    let own = *OWN.read().unwrap_or_else(PoisonError::into_inner);
    match own {
        (Some(_), spend) => spend,
        (None, _) => remote::spend_hooks(),
    }
}

/// The fine-tuning plugins (`[{"where": "plugin:openai", "id", "node", "name"}]`).
pub fn places() -> Vec<Value> {
    LIST.read()
        .unwrap_or_else(PoisonError::into_inner)
        .map(|l| l())
        .unwrap_or_default()
        .into_iter()
        .map(|mut p| {
            let id = p["id"].as_str().unwrap_or("").to_string();
            p["where"] = json!(format!("plugin:{id}"));
            p
        })
        .collect()
}

fn place(where_: &str) -> Result<(String, String)> {
    let id = where_.strip_prefix("plugin:").unwrap_or(where_);
    places()
        .iter()
        .find(|p| p["id"] == id)
        .map(|p| (id.to_string(), p["node"].as_str().unwrap_or("finetune").to_string()))
        .ok_or_else(|| {
            value_error(format!(
                "there's no fine-tuning plugin `{id}`: link one (OpenAI-compatible fine-tuning: make plugins) and set \
                 its key in Settings › Plugins"
            ))
        })
}

pub fn dir(home: &Path) -> PathBuf {
    crate::adapter::dir(home).join("chat")
}

fn run_dir(home: &Path, name: &str) -> PathBuf {
    dir(home).join(name)
}

fn work(home: &Path, name: &str) -> PathBuf {
    run_dir(home, name).join("remote")
}

/// A run as kept (`run.json`).
pub fn read(home: &Path, name: &str) -> Option<Value> {
    serde_json::from_slice(&fusion_crypt::door::read(run_dir(home, name).join("run.json")).ok()?)
        .ok()
}

fn write(home: &Path, name: &str, v: &Value) -> Result<()> {
    crate::adapter::write_atomic(
        &run_dir(home, name).join("run.json"),
        v.to_string().as_bytes(),
    )
}

fn update(home: &Path, name: &str, f: impl FnOnce(&mut Value)) -> Result<Value> {
    let mut v =
        read(home, name).ok_or_else(|| lookup_error(format!("there's no chat run {name}")))?;
    f(&mut v);
    write(home, name, &v)?;
    Ok(v)
}

/// Every run, newest first.
pub fn list(home: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read(home, &e.file_name().to_string_lossy()))
        .collect();
    out.sort_by(|a, b| {
        b["created"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["created"].as_f64().unwrap_or(0.0))
    });
    out
}

/// The newest fine-tuned model made from a dataset (any of its versions): `(model, run)`.
pub fn latest_model(home: &Path, dataset: &str) -> Option<(String, Value)> {
    list(home).into_iter().find_map(|r| {
        (r["dataset"] == dataset && r["state"] == "done")
            .then(|| r["model"].as_str().map(|m| (m.to_string(), r.clone())))
            .flatten()
    })
}

/// One export row as a chat example (`{"messages": [...]}`): the row's input as the user's turn, its output as the
/// assistant's; a conversation row (`data.messages`) as its whole chat.
pub fn chat_line(row: &Value, system: &str) -> Option<Value> {
    // a conversation (data.dialogue, ADR-090): its whole chat, as it was written
    if let Some(msgs) = row["data"]["messages"].as_array().filter(|m| m.len() >= 2) {
        let mut messages = Vec::new();
        if !system.trim().is_empty() {
            messages.push(json!({"role": "system", "content": system}));
        }
        for m in msgs {
            let role = m["role"]
                .as_str()
                .filter(|r| *r == "user" || *r == "assistant")?;
            let content = m["content"].as_str().filter(|c| !c.trim().is_empty())?;
            messages.push(json!({"role": role, "content": content}));
        }
        return Some(json!({"messages": messages}));
    }
    let input = row["input"].as_str().filter(|s| !s.trim().is_empty())?;
    let output = row["output"].as_str().filter(|s| !s.trim().is_empty())?;
    let mut messages = Vec::new();
    if !system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": system}));
    }
    messages.push(json!({"role": "user", "content": input}));
    messages.push(json!({"role": "assistant", "content": output}));
    Some(json!({"messages": messages}))
}

/// About how many tokens a text is (one per four characters: what a quote counts).
pub fn tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

/// The frozen version's train and validation rows written as chat JSON Lines into `to`: (train examples,
/// validation examples, train tokens). The version's export is made (or reused) first.
pub fn write_files(
    st: &Store,
    home: &Path,
    dataset: &str,
    version: i64,
    system: &str,
    to: &Path,
) -> Result<(usize, usize, u64, String)> {
    use fusion_datasets::{export, store};
    let d = store::find(st, dataset)?
        .ok_or_else(|| lookup_error(format!("there's no dataset '{dataset}'")))?;
    let v = store::version(st, d.id, version)?
        .ok_or_else(|| lookup_error(format!("'{dataset}' has no version {version}")))?;
    if !v.frozen() {
        return Err(value_error(format!(
            "version {version} of '{}' isn't frozen yet: freeze it on the Datasets page first",
            d.title
        )));
    }
    let e = export::export(st, home, &d, &v, "jsonl")?;
    let jsonl = export::exporter("jsonl").ok_or_else(|| value_error("no JSON Lines exporter"))?;
    std::fs::create_dir_all(to).map_err(|e| value_error(format!("{}: {e}", to.display())))?;
    let mut counts = [0usize; 2];
    let mut train_tokens = 0u64;
    for (i, split) in ["train", "validation"].iter().enumerate() {
        let mut text = String::new();
        if let Some(f) = e.files.iter().find(|f| f.split == *split) {
            let rows = jsonl.read(&e.dir.join(&f.name)).map_err(value_error)?;
            for r in rows {
                if let Some(line) = chat_line(&r, system) {
                    text.push_str(&line.to_string());
                    text.push('\n');
                    counts[i] += 1;
                }
            }
        }
        if i == 0 {
            train_tokens = tokens(&text);
        }
        crate::adapter::write_atomic(&to.join(format!("{split}.jsonl")), text.as_bytes())?;
    }
    Ok((
        counts[0],
        counts[1],
        train_tokens,
        v.digest.clone().unwrap_or_default(),
    ))
}

/// What the asked run is: its options, checked.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub dataset: String,
    pub version: i64,
    pub place: String,
    pub model: String,
    pub epochs: Option<u64>,
    pub suffix: String,
    pub system: String,
    pub name: String,
}

fn params(run: &Value, action: &str) -> Value {
    json!({"action": action, "name": run["name"], "train": "train.jsonl", "validation": "validation.jsonl",
           "model": run["base"], "suffix": run["suffix"], "epochs": run["epochs"], "tokens": run["tokens"]})
}

fn reply_error(r: &Value) -> Option<String> {
    r["error"]
        .as_str()
        .filter(|e| !e.is_empty())
        .map(str::to_string)
}

/// The run made (its files written) and its price asked; started unless `only_quote`. Fails, saying what to do, when
/// the most it may cost doesn't fit the AI budgets.
pub fn start(st: &Store, home: &Path, ask: &Ask, only_quote: bool) -> Result<Value> {
    let (plugin, node) = place(&ask.place)?;
    let call = call_hook().ok_or_else(|| value_error("this program can't call plugins"))?;
    let name = if ask.name.is_empty() {
        format!(
            "{}-v{}-{}",
            ask.dataset
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>(),
            ask.version,
            now() as u64
        )
    } else {
        ask.name.clone()
    };
    if name.contains(['/', '\\']) || name.starts_with('.') {
        return Err(value_error(format!("`{name}` isn't a run name")));
    }
    if read(home, &name).is_some() && !only_quote {
        return Err(fusion_config::PyError::new(
            "FileExistsError",
            format!("there's a chat run {name} already"),
        ));
    }
    let w = if only_quote {
        dir(home).join(".quote")
    } else {
        work(home, &name)
    };
    // (a plugin sends them, so they're readable until the run is over)
    fusion_crypt::door::leave_open(&w)
        .map_err(|e| fusion_config::path::os_error(&e, &w.to_string_lossy()))?;
    let (train, validation, tokens, digest) =
        write_files(st, home, &ask.dataset, ask.version, &ask.system, &w)?;
    if train < 10 {
        return Err(value_error(format!(
            "version {} of '{}' has {train} train rows with an input and an output; fine-tuning takes at least 10",
            ask.version, ask.dataset
        )));
    }
    let mut run = json!({"name": name, "dataset": ask.dataset, "version": ask.version, "digest": digest,
        "plugin": plugin, "node": node, "base": ask.model, "epochs": ask.epochs, "suffix": ask.suffix,
        "system": ask.system, "train": train, "validation": validation, "tokens": tokens,
        "created": now(), "state": "new", "message": "", "model": null, "spent": 0.0});
    let q =
        call(&plugin, &node, params(&run, "quote"), None, &w).and_then(|r| match reply_error(&r) {
            Some(e) => Err(e),
            None => Ok(r["outputs"].clone()),
        });
    let most = q.as_ref().ok().map(|q| {
        q["usd"].as_f64().unwrap_or_else(|| {
            q["usd_per_hour"].as_f64().unwrap_or(0.0) * q["max_hours"].as_f64().unwrap_or(0.0)
        })
    });
    if only_quote {
        let _ = std::fs::remove_dir_all(&w);
        return Ok(match q {
            Ok(q) => {
                json!({"quote": {"max_usd": most, "estimated": q["estimated"], "what": q["what"]},
                             "train": train, "validation": validation, "tokens": tokens})
            }
            Err(e) => {
                json!({"quote": null, "why": e, "train": train, "validation": validation, "tokens": tokens})
            }
        });
    }
    if let Some((check, _)) = spend_hook() {
        match &most {
            Some(usd_max) => check(&name, &plugin, *usd_max).map_err(|why| {
                let _ = std::fs::remove_dir_all(run_dir(home, &name));
                value_error(format!(
                    "Fine-tuning on {plugin} may cost up to {}{}, and {why}. Fewer epochs or rows, or a higher budget \
                     in Settings › AI spend.",
                    usd(*usd_max),
                    if q.as_ref().is_ok_and(|q| q["estimated"] == true) { " (estimated)" } else { "" }
                ))
            })?,
            None => {
                if check(&name, &plugin, f64::MAX).is_err() {
                    let _ = std::fs::remove_dir_all(run_dir(home, &name));
                    return Err(value_error(format!(
                        "Fusion couldn't get {plugin}'s price ({}), and an AI budget is set, so it won't start a run it \
                         can't price. Set the plugin's price in Settings › Plugins, or remove the budget.",
                        q.as_ref().err().map_or("", String::as_str)
                    )));
                }
            }
        }
    }
    run["quote"] = q.as_ref().map_or(
        Value::Null,
        |q| json!({"max_usd": most, "estimated": q["estimated"], "what": q["what"]}),
    );
    run["state"] = json!("running");
    run["message"] = json!(format!("uploading {train} examples to {plugin}"));
    write(home, &name, &run)?;
    follow(home, &name, call);
    Ok(run)
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn follow(home: &Path, name: &str, call: Call) {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    FOLLOWING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(name.to_string(), tx);
    let (h, n) = (home.to_path_buf(), name.to_string());
    let spawned = std::thread::Builder::new()
        .name(format!("chat-tune-{name}"))
        .spawn(move || {
            let outcome = run(&h, &n, call, &rx);
            FOLLOWING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .remove(&n);
            let _ = update(&h, &n, |r| match outcome {
                Ok(Some(model)) => {
                    r["state"] = json!("done");
                    r["model"] = json!(model);
                    r["message"] = json!("");
                }
                Ok(None) => {
                    r["state"] = json!("stopped");
                    r["message"] = json!("");
                }
                Err(e) => {
                    log::warn!("chat run {}: {e}", r["name"]);
                    r["state"] = json!("failed");
                    r["message"] = json!(e);
                }
            });
            close_up(&h, &n);
        });
    if let Err(e) = spawned {
        let _ = update(home, name, |r| {
            r["state"] = json!("failed");
            r["message"] = json!(format!("couldn't start: {e}"));
        });
    }
}

/// A run is over: what's left of its files is locked again, in a locked archive.
fn close_up(home: &Path, name: &str) {
    if let Err(e) = fusion_crypt::door::lock_up(&work(home, name)) {
        log::warn!("chat run {name}: its files couldn't be locked: {e}");
    }
}

/// What the run cost written to the ledger (once: what's been written is kept in the run).
fn settle(home: &Path, name: &str, facts: Option<&Value>) {
    let Some(total) = facts.and_then(|f| f["usd"].as_f64()) else {
        return;
    };
    let Some(r) = read(home, name) else { return };
    let more = total - r["spent"].as_f64().unwrap_or(0.0);
    if more > 0.0 {
        if let Some((_, record)) = spend_hook() {
            let plugin = r["plugin"].as_str().unwrap_or("");
            let what = format!(
                "fine-tuning {}",
                r["base"].as_str().unwrap_or("a chat model")
            );
            record(name, plugin, &what, more);
        }
        let _ = update(home, name, |r| {
            r["spent"] = json!(total);
            r["facts"] = facts.cloned().unwrap_or(Value::Null);
        });
    }
}

fn keep_checkpoint(home: &Path, name: &str, ck: &Value) {
    let _ = crate::adapter::write_atomic(
        &work(home, name).join("checkpoint.json"),
        ck.to_string().as_bytes(),
    );
}

fn checkpoint(home: &Path, name: &str) -> Option<Value> {
    serde_json::from_slice::<Value>(
        &fusion_crypt::door::read(work(home, name).join("checkpoint.json")).ok()?,
    )
    .ok()
    .filter(|v| !v.is_null())
}

/// Ok(Some(model)): made; Ok(None): stopped.
fn run(
    home: &Path,
    name: &str,
    call: Call,
    stop: &Receiver<()>,
) -> std::result::Result<Option<String>, String> {
    let r = read(home, name).ok_or("the run's run.json is missing")?;
    let plugin = r["plugin"].as_str().unwrap_or("").to_string();
    let node = r["node"].as_str().unwrap_or("finetune").to_string();
    let w = work(home, name);
    let mut ck = checkpoint(home, name);
    loop {
        let action = if ck.is_none() { "start" } else { "poll" };
        let reply = call(&plugin, &node, params(&r, action), ck.clone(), &w)?;
        if let Some(e) = reply_error(&reply) {
            settle(home, name, reply.get("facts"));
            keep_checkpoint(home, name, &Value::Null);
            return Err(format!("{plugin}: {e}"));
        }
        if reply["pending"] == true {
            let next = reply["checkpoint"].clone();
            keep_checkpoint(home, name, &next);
            let msg = next["message"]
                .as_str()
                .unwrap_or("fine-tuning")
                .to_string();
            let _ = update(home, name, |r| {
                r["message"] = json!(format!("{plugin}: {msg}"))
            });
            ck = Some(next);
            let wait = reply["retry_after_s"].as_u64().unwrap_or(60).clamp(1, 3600);
            match stop.recv_timeout(Duration::from_secs(wait)) {
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                    let s = call(&plugin, &node, params(&r, "stop"), ck.clone(), &w);
                    keep_checkpoint(home, name, &Value::Null);
                    return match s.map(|v| reply_error(&v)) {
                        Ok(None) => Ok(None),
                        Ok(Some(e)) | Err(e) => Err(format!("stopped, but {plugin} says: {e}")),
                    };
                }
            }
        }
        settle(home, name, reply.get("facts"));
        keep_checkpoint(home, name, &Value::Null);
        let result = reply["outputs"]["result"]
            .as_str()
            .ok_or_else(|| format!("{plugin} answered without a result"))?;
        let file = in_work(&w, result).ok_or("the result isn't in the run's folder")?;
        let made: Value = serde_json::from_slice(
            &fusion_crypt::door::read(&file).map_err(|e| format!("the result: {e}"))?,
        )
        .map_err(|e| format!("the result: {e}"))?;
        if let Some(warn) = reply["facts"]["warning"].as_str() {
            log::warn!("chat run {name}: {warn}");
        }
        // the uploaded copies are deleted by the plugin; the local ones aren't needed any more
        for f in ["train.jsonl", "validation.jsonl"] {
            let _ = std::fs::remove_file(w.join(f));
        }
        return made["model"]
            .as_str()
            .map(|m| Some(m.to_string()))
            .ok_or_else(|| format!("{plugin}'s result names no model"));
    }
}

/// Following again, after a restart, the runs that were running.
pub fn resume(home: &Path) {
    let Some(call) = call_hook() else {
        return;
    };
    for r in list(home) {
        let name = r["name"].as_str().unwrap_or("").to_string();
        let following = FOLLOWING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|m| m.contains_key(&name));
        if r["state"] == "running" && !following && checkpoint(home, &name).is_some() {
            follow(home, &name, call);
        }
    }
}

/// Stops a run: its thread told to, or the plugin itself when nothing follows it.
pub fn stop(home: &Path, name: &str) -> Result<Value> {
    let r = read(home, name).ok_or_else(|| lookup_error(format!("there's no chat run {name}")))?;
    let tx = FOLLOWING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .remove(name);
    if let Some(tx) = tx {
        let _ = tx.send(());
        return update(home, name, |r| r["message"] = json!("stopping"));
    }
    if r["state"] != "running" {
        return Ok(r);
    }
    let Some(ck) = checkpoint(home, name) else {
        return update(home, name, |r| r["state"] = json!("stopped"));
    };
    let call = call_hook().ok_or_else(|| value_error("this program can't call plugins"))?;
    let plugin = r["plugin"].as_str().unwrap_or("");
    let s = call(
        plugin,
        r["node"].as_str().unwrap_or("finetune"),
        params(&r, "stop"),
        Some(ck),
        &work(home, name),
    );
    keep_checkpoint(home, name, &Value::Null);
    close_up(home, name);
    update(home, name, |r| match s.map(|v| reply_error(&v)) {
        Ok(None) => {
            r["state"] = json!("stopped");
            r["message"] = json!("");
        }
        Ok(Some(e)) | Err(e) => {
            r["state"] = json!("failed");
            r["message"] = json!(format!("stopping on {plugin}: {e}"));
        }
    })
}

// ------------------------------------------------------------------------------------------------ the routes

/// `/api/tune/chat…`, answered through [`crate::api::route`]:
/// - `GET /api/tune/chat`: the fine-tuning plugins (`places`) and the runs;
/// - `POST /api/tune/chat/train` (`{dataset, version, where, model, epochs, suffix, system, name, quote}`):
///   the version's train and validation rows written as chat JSON Lines and fine-tuned on the plugin (`where:
///   plugin:openai`), when the most it may cost fits the AI budgets; `quote: true` makes nothing and answers the price
///   (`{quote: {max_usd, estimated, what}, train, validation, tokens}`); `confirmed: true` is the yes given in the
///   price box (the cost layer's grant, ADR-112);
/// - `GET /api/tune/chat/runs/{name}`; `POST /api/tune/chat/runs/{name}/stop`.
pub const ROUTES: [&str; 4] = [
    "GET /api/tune/chat",
    "POST /api/tune/chat/train",
    "GET /api/tune/chat/runs/{name}",
    "POST /api/tune/chat/runs/{name}/stop",
];

fn ok(v: Value) -> fusion_reads::api::Reply {
    fusion_reads::api::Reply::ok(fusion_resources::model::py_of_json(&v))
}

/// The ask a train body holds.
pub fn ask_of(b: &serde_json::Map<String, Value>) -> Result<Ask> {
    let text = |k: &str| {
        b.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let dataset = text("dataset");
    if dataset.is_empty() {
        return Err(value_error("dataset: the dataset's name"));
    }
    let version = b
        .get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| value_error("version: the frozen version's number"))?;
    let epochs = match b.get("epochs") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s == "auto" => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|e| (1..=50).contains(e))
                .ok_or_else(|| value_error("epochs: 1 to 50, or \"auto\""))?,
        ),
    };
    let place = match text("where") {
        w if w.is_empty() => places()
            .first()
            .and_then(|p| p["where"].as_str().map(str::to_string))
            .ok_or_else(|| {
                value_error(
                    "there's no fine-tuning plugin: link one (make plugins) and set its key",
                )
            })?,
        w => w,
    };
    Ok(Ask {
        dataset,
        version,
        place,
        model: text("model"),
        epochs,
        suffix: text("suffix"),
        system: b
            .get("system")
            .and_then(Value::as_str)
            .unwrap_or(SYSTEM)
            .to_string(),
        name: text("name"),
    })
}

pub fn answer(
    api: &std::sync::Arc<fusion_reads::api::Api>,
    route: &str,
    req: &fusion_reads::api::Request,
) -> Result<fusion_reads::api::Reply> {
    let h = fusion_reads::api::home(api);
    match route {
        "GET /api/tune/chat" => {
            resume(&h);
            Ok(ok(json!({"places": places(), "runs": list(&h)})))
        }
        "POST /api/tune/chat/train" => {
            let b: serde_json::Map<String, Value> = if req.body.iter().all(u8::is_ascii_whitespace)
            {
                serde_json::Map::new()
            } else {
                serde_json::from_slice(&req.body)
                    .map_err(|e| value_error(format!("the body isn't a JSON object: {e}")))?
            };
            let quote = b.get("quote").and_then(Value::as_bool) == Some(true);
            // pressed Start in the price box (or the API said so): the cost layer's grant for this job (ADR-112)
            if !quote && b.get("confirmed").and_then(Value::as_bool) == Some(true) {
                fusion_spend::cost::confirm(
                    fusion_spend::Kind::Training,
                    "training:*",
                    "price box",
                );
            }
            let ask = ask_of(&b)?;
            let st = api.store()?;
            Ok(ok(start(&st, &h, &ask, quote)?))
        }
        "GET /api/tune/chat/runs/{name}" => {
            let name = req.param("name");
            read(&h, name)
                .map(ok)
                .ok_or_else(|| lookup_error(format!("there's no chat run {name}")))
        }
        "POST /api/tune/chat/runs/{name}/stop" => Ok(ok(stop(&h, req.param("name"))?)),
        _ => Err(lookup_error(route)),
    }
}
