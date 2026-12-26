//! The Sandboxes page (`/api/sandboxes…`) and `fusion sandbox ls|logs|stop|start|restart|rm|images|pull|rmi|prune|df`:
//! the microVMs (ADR-031) that the chat's shell, `exec.cli`, `agent.run`'s shell, Label Studio, OpenRefine and speech
//! fine-tuning run in, and the images they run, read and managed through microsandbox's own SDK (no second
//! bookkeeping). Each VM says what started it through its labels (`fusion.by`: chat, flow, tool; `fusion.what`, and
//! `fusion.chat` / `fusion.run` / `fusion.node` / `fusion.resource` to link to); a VM from before the labels is told by
//! its name. VMs Fusion didn't start (the owner's own `msb` use) are listed as "other" and never cleaned up by
//! "Clean up".
//!
//! - `GET /api/sandboxes`: `{available, sandboxes, images, disk, pulls}` (one call for the page).
//! - `GET /api/sandboxes/{name}/logs?tail=N`: what its commands printed (last N entries, 200 by default).
//! - `POST /api/sandboxes/{name}/stop|start|restart`, `DELETE /api/sandboxes/{name}` (a running one is stopped first).
//! - `POST /api/sandboxes/images/pull` (`{image}`): fetched in the background; `pulls` on the list says how it went.
//! - `POST /api/sandboxes/images/remove` (`{image, force?}`).
//! - `POST /api/sandboxes/prune` (`{sandboxes?: true, images?: true}`): Fusion's stopped VMs removed and images no VM
//!   uses dropped; `{removed, images_removed, freed_bytes}`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

pub const ROUTES: [&str; 16] = [
    "GET /api/sandboxes",
    "GET /api/sandboxes/{name}/logs",
    "POST /api/sandboxes/{name}/stop",
    "POST /api/sandboxes/{name}/start",
    "POST /api/sandboxes/{name}/restart",
    "DELETE /api/sandboxes/{name}",
    "POST /api/sandboxes/images/pull",
    "POST /api/sandboxes/images/remove",
    "POST /api/sandboxes/prune",
    "GET /api/sandboxes/settings",
    "PUT /api/sandboxes/settings",
    "POST /api/sandboxes/check",
    "GET /api/sandboxes/pools",
    "PUT /api/sandboxes/pools",
    "POST /api/sandboxes/pools/{id}/stop",
    "POST /api/sandboxes/pools/{id}/check",
];

/// How long a stopped VM of Fusion's may sit idle before the automatic clean-up removes it (0: never).
pub const KEEP_DAYS: u64 = 3;

/// `<home>/sandboxes.json`: `{keep_days}`.
pub fn keep_days(home: &Path) -> u64 {
    std::fs::read(home.join("sandboxes.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("keep_days").and_then(Value::as_u64))
        .unwrap_or(KEEP_DAYS)
}

/// Changes `<home>/sandboxes.json`, keeping its other settings (the default place, ADR-100).
fn save_setting(home: &Path, key: &str, value: Value) -> Done<()> {
    let p = fusion_sandbox::settings_path(home);
    let mut v = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    v[key] = value;
    let body = serde_json::to_vec_pretty(&v).map_err(|e| Failure::new(500, e.to_string()))?;
    std::fs::write(&p, body)
        .map_err(|e| Failure::new(500, format!("couldn't save the setting: {e}")))
}

/// The stopped VMs the automatic clean-up removes: those "Clean up" would, idle for `days` or more.
#[cfg_attr(
    all(not(feature = "sandbox"), not(test)),
    expect(dead_code, reason = "only the sandbox build lists VMs")
)]
pub fn idle(sandboxes: &[Value], days: u64, now: i64) -> Vec<String> {
    if days == 0 {
        return Vec::new();
    }
    let before = now - (days as i64) * 86_400;
    let old: Vec<Value> = sandboxes
        .iter()
        .filter(|s| {
            s["updated"]
                .as_i64()
                .or(s["created"].as_i64())
                .is_some_and(|t| t < before)
        })
        .cloned()
        .collect();
    prunable(&old)
}

/// Where each of Fusion's own steps that can travel can run (ADR-134), by its kind.
fn step_machines() -> Value {
    let kinds = fusion_sandbox::native::worker().map_or_else(Vec::new, |w| w.offers());
    Value::Object(
        kinds
            .into_iter()
            .map(|(k, _)| {
                let list = json!(fusion_sandbox::native::machines(&k));
                (k, list)
            })
            .collect(),
    )
}

fn settings(home: &Path) -> Value {
    json!({"keep_days": keep_days(home), "default_keep_days": KEEP_DAYS, "last": vm::last_cleanup(),
           // where sandboxes run unless one says otherwise, the machines they can run on, and whether this machine
           // runs them, and Fusion's own steps, for other nodes (ADR-100, ADR-134)
           "place": fusion_sandbox::default_place(home).text(),
           "machines": fusion_sandbox::machines(),
           "serve_nodes": fusion_nodes::sandboxes::serves_others(home),
           "step_machines": step_machines()})
}

/// `POST /api/sandboxes/check` (`{place}`): boots the check VM where `place` says and runs `uname` in it (ADR-100).
fn check(home: &Path, place: &fusion_sandbox::Place) -> Done<Value> {
    let exec = fusion_sandbox::exec_for(place).map_err(|e| Failure::new(409, e))?;
    let bridge = home.join("sandbox-check");
    for d in ["bin", "rpc"] {
        std::fs::create_dir_all(bridge.join(d)).map_err(|e| Failure::new(500, e.to_string()))?;
    }
    let plan = crate::sandbox::check_plan(Some(bridge));
    let started = std::time::Instant::now();
    let out = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(exec.run(
            &plan,
            crate::sandbox::CHECK_SCRIPT,
            std::time::Duration::from_secs(600),
        ))
        .map(|o| (o, exec.about()))
    })
    .join()
    .map_err(|_| Failure::new(500, "the check stopped unexpectedly"))?
    .map_err(|e| Failure::new(502, format!("the sandbox didn't start: {e}")))?;
    let (out, about) = out;
    let ok = out.code == 0 && out.stdout.contains("sandbox-ok");
    Ok(
        json!({"ok": ok, "place": fusion_sandbox::resolve(place).text(), "about": about,
              "seconds": started.elapsed().as_secs_f64(), "code": out.code,
              "stdout": out.stdout, "stderr": out.stderr}),
    )
}

/// This machine's Sandboxes page for a node that asks (ADR-100).
pub struct Manager;

impl fusion_sandbox::Manager for Manager {
    fn act(&self, verb: &str, name: &str, tail: usize) -> Result<Value, String> {
        match verb {
            "overview" => Ok(overview()),
            _ => cli(verb, name, false, tail).map_err(|f| f.message),
        }
    }
}

/// The node a request is about (`?node=<id>`), when it isn't this machine.
fn node_of(req: &Request) -> Option<String> {
    req.query
        .iter()
        .find(|(k, _)| k == "node")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty() && v != "here")
        .map(|v| v.strip_prefix("node:").unwrap_or(&v).to_string())
}

/// The same request answered by a node's Fusion.
fn on_node(node: &str, route: &str, req: &Request) -> Done<Value> {
    let Some(remote) = fusion_sandbox::remote() else {
        return Err(Failure::new(409, "nodes aren't running in this Fusion"));
    };
    let b = body(req)?;
    let tail = req
        .query
        .iter()
        .find(|(k, _)| k == "tail")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .map_or(200, |n| n.clamp(1, 5000));
    let image = || {
        b.get("image")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let (verb, name) = match route {
        "GET /api/sandboxes" => ("overview", String::new()),
        "GET /api/sandboxes/{name}/logs" => ("logs", name_of(req)?),
        "POST /api/sandboxes/{name}/stop" => ("stop", name_of(req)?),
        "POST /api/sandboxes/{name}/start" => ("start", name_of(req)?),
        "POST /api/sandboxes/{name}/restart" => ("restart", name_of(req)?),
        "DELETE /api/sandboxes/{name}" => ("rm", name_of(req)?),
        "POST /api/sandboxes/images/pull" => ("pull", image()),
        "POST /api/sandboxes/images/remove" => ("rmi", image()),
        "POST /api/sandboxes/prune" => ("prune", String::new()),
        _ => return Err(Failure::new(404, "that isn't asked of a node")),
    };
    remote
        .manage(node, verb, &name, tail)
        .map_err(|e| Failure::new(502, e))
}

/// The automatic clean-up: an hour after Fusion starts and every hour after, Fusion's stopped VMs idle for
/// longer than Settings' days are removed (with the sandbox build; nothing otherwise).
pub fn start_cleanup(home: PathBuf) {
    if vm::AVAILABLE {
        vm::start_cleanup(home);
    }
}

/// What went wrong, with the status to answer.
#[derive(Debug)]
pub struct Failure {
    pub status: u16,
    pub message: String,
}

impl Failure {
    fn new(status: u16, message: impl Into<String>) -> Failure {
        Failure {
            status,
            message: message.into(),
        }
    }
}

type Done<T> = Result<T, Failure>;

const NO_SANDBOX: &str = "This build of Fusion has no sandbox, so there are no VMs to show. Build it with the \
                          sandbox: make (on an Apple silicon Mac it's on by default), or make FEATURES=sandbox.";

/// Who started a VM and what for: its labels when it has them, else its name.
#[cfg_attr(
    all(not(feature = "sandbox"), not(test)),
    expect(dead_code, reason = "only the sandbox build lists VMs")
)]
pub fn origin(name: &str, labels: &Map<String, Value>) -> (String, String) {
    let label = |k: &str| labels.get(k).and_then(Value::as_str).map(str::to_string);
    if let (Some(by), what) = (label("fusion.by"), label("fusion.what")) {
        return (by, what.unwrap_or_default());
    }
    let (by, what) = if let Some(rest) = name.strip_prefix("fusion-chat-") {
        let chat = rest.split('-').next().unwrap_or(rest);
        ("chat", format!("Ask chat {chat}'s shell"))
    } else if name.starts_with("fusion-agent-") {
        ("flow", "agent.run's shell".to_string())
    } else if name.starts_with("fusion-cli-") {
        ("flow", "exec.cli".to_string())
    } else if name == "fusion-label-studio" {
        ("tool", "Label Studio (embedding fine-tuning)".to_string())
    } else if name == "fusion-openrefine" {
        ("tool", "OpenRefine (dataset refining)".to_string())
    } else if name.starts_with("fusion-speech-") {
        ("tool", "Speech model fine-tuning".to_string())
    } else if name == "fusion-sandbox-check" {
        ("tool", "fusion sandbox check".to_string())
    } else {
        ("other", "Not started by Fusion".to_string())
    };
    (by.to_string(), what)
}

/// An image reference `msb pull` may be given: registry/name:tag or @digest, never an option.
pub fn image_ok(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 512
        && !r.starts_with('-')
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | ':' | '@' | '_' | '-'))
}

/// The stopped VMs "Clean up" removes: Fusion's own, not running.
#[cfg_attr(
    all(not(feature = "sandbox"), not(test)),
    expect(dead_code, reason = "only the sandbox build lists VMs")
)]
pub fn prunable(sandboxes: &[Value]) -> Vec<String> {
    sandboxes
        .iter()
        .filter(|s| s["by"].as_str().is_some_and(|b| b != "other"))
        .filter(|s| {
            matches!(
                s["status"].as_str(),
                Some("stopped" | "crashed" | "created")
            )
        })
        .filter_map(|s| s["name"].as_str().map(str::to_string))
        .collect()
}

fn reply(v: Value) -> Reply {
    Reply::Json {
        status: 200,
        body: fusion_resources::model::py_of_json(&v),
    }
}

fn body(req: &Request) -> Done<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(Failure::new(400, "the body must be a JSON object")),
        Err(e) => Err(Failure::new(400, format!("the body isn't JSON: {e}"))),
    }
}

fn name_of(req: &Request) -> Done<String> {
    req.params
        .get("name")
        .filter(|n| !n.is_empty())
        .cloned()
        .ok_or_else(|| Failure::new(400, "which sandbox? (its name)"))
}

/// `/api/sandboxes…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    Some(Ok(match answer(&home, route, req) {
        Ok(v) => reply(v),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
}

fn pool_id(req: &Request) -> Done<String> {
    req.params
        .get("id")
        .filter(|n| !n.is_empty())
        .cloned()
        .ok_or_else(|| Failure::new(400, "which pool? (its id)"))
}

/// Settings › Sandboxes › Rented machines (ADR-109): the pools, their machines and log.
fn pools(home: &Path, route: &str, req: &Request) -> Done<Value> {
    match route {
        "GET /api/sandboxes/pools" => Ok(match fusion_scale::running() {
            Some(s) => {
                let mut v = s.status();
                v["on"] = json!(true);
                v
            }
            None => {
                let pools =
                    fusion_scale::pool::load_pools(home).map_err(|e| Failure::new(500, e))?;
                let list: Vec<Value> = pools
                    .iter()
                    .map(|p| json!({"pool": p, "machines": [], "waiting": 0}))
                    .collect();
                json!({"on": false, "pools": list, "log": []})
            }
        }),
        "PUT /api/sandboxes/pools" => {
            let b = body(req)?;
            let list = b
                .get("pools")
                .cloned()
                .ok_or_else(|| Failure::new(400, "pools: the list of pools"))?;
            let pools: Vec<fusion_scale::Pool> = serde_json::from_value(list)
                .map_err(|e| Failure::new(400, format!("pools: {e}")))?;
            fusion_scale::pool::save_pools(home, &pools).map_err(|e| Failure::new(400, e))?;
            let started = fusion_scale::start_if_pools();
            Ok(json!({"ok": true, "on": started.is_some()}))
        }
        "POST /api/sandboxes/pools/{id}/stop" => {
            let id = pool_id(req)?;
            let s = fusion_scale::running()
                .ok_or_else(|| Failure::new(409, "no rented machines are running"))?;
            let n = fusion_scale::global::wait(async move { s.stop_all(&id).await }).unwrap_or(0);
            Ok(json!({"stopped": n}))
        }
        "POST /api/sandboxes/pools/{id}/check" => {
            let id = pool_id(req)?;
            let s = fusion_scale::start_if_pools()
                .ok_or_else(|| Failure::new(409, "make a pool first"))?;
            fusion_scale::global::wait(async move { s.check(&id).await })
                .unwrap_or_else(|| Err("the check couldn't run".into()))
                .map_err(|e| Failure::new(502, e))
        }
        _ => Err(Failure::new(404, "no such page")),
    }
}

fn answer(home: &Path, route: &str, req: &Request) -> Done<Value> {
    if route.contains("/api/sandboxes/pools") {
        return pools(home, route, req);
    }
    match route {
        "GET /api/sandboxes/settings" => return Ok(settings(home)),
        "PUT /api/sandboxes/settings" => {
            let b = body(req)?;
            if let Some(days) = b.get("keep_days") {
                let days = days
                    .as_u64()
                    .filter(|d| *d <= 365)
                    .ok_or_else(|| Failure::new(400, "keep_days: 0 (never) to 365"))?;
                save_setting(home, "keep_days", json!(days))?;
            }
            if let Some(place) = b.get("place") {
                let place = fusion_sandbox::Place::parse(place.as_str().unwrap_or(""));
                if let fusion_sandbox::Place::Node(id) | fusion_sandbox::Place::Pool(id) = &place {
                    let known = fusion_sandbox::machines()
                        .iter()
                        .any(|m| m.place == place.text());
                    if !known {
                        let what = if matches!(place, fusion_sandbox::Place::Pool(_)) {
                            "pool"
                        } else {
                            "node"
                        };
                        return Err(Failure::new(400, format!("place: there's no {what} {id}")));
                    }
                }
                fusion_sandbox::set_default_place(home, &place)
                    .map_err(|e| Failure::new(500, e))?;
            }
            if let Some(on) = b.get("serve_nodes") {
                let on = on
                    .as_bool()
                    .ok_or_else(|| Failure::new(400, "serve_nodes: true or false"))?;
                save_setting(home, "serve_nodes", json!(on))?;
            }
            return Ok(settings(home));
        }
        "POST /api/sandboxes/check" => {
            let place = body(req)?
                .get("place")
                .and_then(Value::as_str)
                .map(fusion_sandbox::Place::parse)
                .unwrap_or_default();
            return check(home, &place);
        }
        _ => {}
    }
    if let Some(node) = node_of(req) {
        let mut v = on_node(&node, route, req)?;
        if route == "GET /api/sandboxes" {
            v["node"] = json!(node);
            v["cleanup"] = settings(home);
        }
        return Ok(v);
    }
    if route == "GET /api/sandboxes" {
        let mut v = overview();
        v["cleanup"] = settings(home);
        return Ok(v);
    }
    if !vm::AVAILABLE {
        return Err(Failure::new(409, NO_SANDBOX));
    }
    let b = body(req)?;
    match route {
        "GET /api/sandboxes/{name}/logs" => {
            let tail = req
                .query
                .iter()
                .find(|(k, _)| k == "tail")
                .and_then(|(_, v)| v.parse::<usize>().ok())
                .map_or(200, |n| n.clamp(1, 5000));
            vm::logs(&name_of(req)?, tail)
        }
        "POST /api/sandboxes/{name}/stop" => vm::stop(&name_of(req)?),
        "POST /api/sandboxes/{name}/start" => vm::start(&name_of(req)?),
        "POST /api/sandboxes/{name}/restart" => vm::restart(&name_of(req)?),
        "DELETE /api/sandboxes/{name}" => vm::remove(&name_of(req)?),
        "POST /api/sandboxes/images/pull" => {
            let image = b
                .get("image")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if !image_ok(image) {
                return Err(Failure::new(
                    400,
                    "image: a reference such as alpine:3.22 or ghcr.io/owner/name:tag",
                ));
            }
            vm::pull(image)
        }
        "POST /api/sandboxes/images/remove" => {
            let image = b
                .get("image")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if image.is_empty() {
                return Err(Failure::new(400, "image: which one"));
            }
            let force = b.get("force").and_then(Value::as_bool).unwrap_or(false);
            vm::remove_image(image, force)
        }
        "POST /api/sandboxes/prune" => {
            let flag = |k: &str| b.get(k).and_then(Value::as_bool).unwrap_or(true);
            vm::prune(flag("sandboxes"), flag("images"))
        }
        _ => Err(Failure::new(404, "no such route")),
    }
}

/// `fusion sandbox <verb> <name>`: the same calls as the API.
pub fn cli(verb: &str, name: &str, force: bool, tail: usize) -> Done<Value> {
    if !vm::AVAILABLE {
        return Err(Failure::new(409, NO_SANDBOX));
    }
    match verb {
        "logs" => vm::logs(name, tail.clamp(1, 5000)),
        "stop" => vm::stop(name),
        "start" => vm::start(name),
        "restart" => vm::restart(name),
        "rm" => vm::remove(name),
        "pull" if image_ok(name) => vm::pull_wait(name),
        "pull" => Err(Failure::new(400, "an image reference such as alpine:3.22")),
        "rmi" => vm::remove_image(name, force),
        "prune" => vm::prune(true, true),
        _ => Err(Failure::new(400, format!("no such command: {verb}"))),
    }
}

fn size(b: Option<u64>) -> String {
    match b {
        None => "-".into(),
        Some(b) if b >= 1 << 30 => format!("{:.1} GB", b as f64 / f64::from(1u32 << 30)),
        Some(b) if b >= 1 << 20 => format!("{:.0} MB", b as f64 / f64::from(1u32 << 20)),
        Some(b) => format!("{:.0} KB", b as f64 / 1024.0),
    }
}

/// What `fusion sandbox <verb>` prints for people (`--json` prints the value).
pub fn text(verb: &str, v: &Value) -> String {
    let str_of = |v: &Value, k: &str| v[k].as_str().unwrap_or("-").to_string();
    match verb {
        "ls" => {
            let mut out = format!(
                "{:<34} {:<9} {:<6} {:>6} {:>9} {:>8}  {}\n",
                "NAME", "STATUS", "BY", "CPU", "MEMORY", "DISK", "WHAT"
            );
            for s in v.as_array().into_iter().flatten() {
                let cpu = s["cpu_percent"]
                    .as_f64()
                    .map_or("-".into(), |c| format!("{c:.0}%"));
                out.push_str(&format!(
                    "{:<34} {:<9} {:<6} {:>6} {:>9} {:>8}  {}\n",
                    str_of(s, "name"),
                    str_of(s, "status"),
                    str_of(s, "by"),
                    cpu,
                    size(s["memory_bytes"].as_u64()),
                    size(s["disk_bytes"].as_u64()),
                    str_of(s, "what"),
                ));
            }
            out
        }
        "images" => {
            let mut out = format!("{:<50} {:>9} {:<7}\n", "IMAGE", "SIZE", "IN USE");
            for i in v.as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "{:<50} {:>9} {:<7}\n",
                    str_of(i, "reference"),
                    size(i["size_bytes"].as_u64()),
                    if i["in_use"] == json!(true) {
                        "yes"
                    } else {
                        "no"
                    },
                ));
            }
            out
        }
        "df" => {
            let mut out = String::new();
            for k in ["images", "sandboxes", "snapshots", "volumes"] {
                out.push_str(&format!(
                    "{k:<10} {:>9}  ({} reclaimable)\n",
                    size(v[k]["bytes"].as_u64()),
                    size(v[k]["reclaimable_bytes"].as_u64())
                ));
            }
            out.push_str(&format!(
                "{:<10} {:>9}\n{:<10} {:>9}  ({})\n",
                "total",
                size(v["total_bytes"].as_u64()),
                "free",
                size(v["free_bytes"].as_u64()),
                str_of(v, "home")
            ));
            out
        }
        "logs" => v["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| e["text"].as_str().unwrap_or_default().to_string())
            .collect(),
        "prune" => format!(
            "Removed {} stopped sandbox(es) and {} image(s); freed {}.\n",
            v["removed"].as_array().map_or(0, Vec::len),
            v["images_removed"].as_u64().unwrap_or(0),
            size(v["freed_bytes"].as_u64())
        ),
        _ => format!("{}\n", serde_json::to_string(v).unwrap_or_default()),
    }
}

/// Everything the page shows.
pub fn overview() -> Value {
    if !vm::AVAILABLE {
        return json!({"available": false, "message": NO_SANDBOX, "sandboxes": [], "images": [],
                      "disk": Value::Null, "pulls": []});
    }
    vm::overview()
}

#[cfg(not(feature = "sandbox"))]
mod vm {
    use super::{Done, Failure, NO_SANDBOX};
    use serde_json::Value;

    pub const AVAILABLE: bool = false;

    fn none() -> Done<Value> {
        Err(Failure::new(409, NO_SANDBOX))
    }
    pub fn overview() -> Value {
        Value::Null
    }
    pub fn logs(_: &str, _: usize) -> Done<Value> {
        none()
    }
    pub fn stop(_: &str) -> Done<Value> {
        none()
    }
    pub fn start(_: &str) -> Done<Value> {
        none()
    }
    pub fn restart(_: &str) -> Done<Value> {
        none()
    }
    pub fn remove(_: &str) -> Done<Value> {
        none()
    }
    pub fn pull(_: &str) -> Done<Value> {
        none()
    }
    pub fn pull_wait(_: &str) -> Done<Value> {
        none()
    }
    pub fn last_cleanup() -> Value {
        Value::Null
    }
    pub fn start_cleanup(_: std::path::PathBuf) {}
    pub fn remove_image(_: &str, _: bool) -> Done<Value> {
        none()
    }
    pub fn prune(_: bool, _: bool) -> Done<Value> {
        none()
    }
}

#[cfg(feature = "sandbox")]
mod vm {
    use std::collections::{BTreeMap, HashSet};
    use std::future::Future;
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use microsandbox::image::Image;
    use microsandbox::logs::LogOptions;
    use microsandbox::sandbox::{Sandbox, SandboxStatus};
    use microsandbox::storage::{Storage, StorageCategoryUsage};
    use serde_json::{Map, Value, json};

    use super::{Done, Failure, origin, prunable};

    pub const AVAILABLE: bool = true;

    /// Image pulls going on or ended since Fusion started: reference → `{state, message, at}`.
    static PULLS: Mutex<BTreeMap<String, Value>> = Mutex::new(BTreeMap::new());

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// The SDK's async calls, run to the end on a thread of their own (the API's handlers are blocking).
    fn block<T: Send>(f: impl Future<Output = T> + Send) -> Done<T> {
        std::thread::scope(|s| {
            s.spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map(|rt| rt.block_on(f))
                    .map_err(|e| Failure::new(500, format!("couldn't start: {e}")))
            })
            .join()
            .unwrap_or_else(|_| Err(Failure::new(500, "the sandbox call crashed")))
        })
    }

    fn status_word(s: SandboxStatus) -> &'static str {
        match s {
            SandboxStatus::Created => "created",
            SandboxStatus::Starting => "starting",
            SandboxStatus::Running => "running",
            SandboxStatus::Draining => "stopping",
            SandboxStatus::Paused => "paused",
            SandboxStatus::Stopped => "stopped",
            SandboxStatus::Crashed => "crashed",
        }
    }

    fn sdk(e: impl std::fmt::Display) -> Failure {
        Failure::new(502, e.to_string())
    }

    /// The first string under `key` anywhere in `v` (the spec's shape differs by image source).
    fn find_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
        match v {
            Value::Object(m) => m
                .get(key)
                .and_then(Value::as_str)
                .or_else(|| m.values().find_map(|x| find_str(x, key))),
            Value::Array(a) => a.iter().find_map(|x| find_str(x, key)),
            _ => None,
        }
    }

    async fn one(sb: &Sandbox) -> Value {
        let name = sb.name().to_string();
        let info = sb.info().await.ok();
        let status = info.as_ref().map_or("unknown", |i| status_word(i.status));
        let spec = sb
            .config()
            .await
            .ok()
            .and_then(|c| serde_json::to_value(c).ok())
            .map(|v| v.get("spec").cloned().unwrap_or(v))
            .unwrap_or(Value::Null);
        let labels = spec
            .get("labels")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let (by, what) = origin(&name, &labels);
        let image = spec
            .get("image")
            .and_then(|i| {
                find_str(i, "reference")
                    .or_else(|| find_str(i, "image"))
                    .or_else(|| find_str(i, "path"))
                    .or_else(|| i.as_str())
            })
            .unwrap_or_default()
            .to_string();
        let metrics = if status == "running" {
            sb.metrics().await.ok()
        } else {
            None
        };
        let disk = sb
            .storage_usage()
            .await
            .ok()
            .and_then(|u| u.allocated_bytes.or(u.logical_bytes));
        let label = |k: &str| labels.get(k).cloned().unwrap_or(Value::Null);
        json!({
            "name": name,
            "status": status,
            "by": by,
            "what": what,
            "chat": label("fusion.chat"),
            "run": label("fusion.run"),
            "node": label("fusion.node"),
            "resource": label("fusion.resource"),
            "image": image,
            "cpus": spec.pointer("/resources/cpus"),
            "memory_mib": spec.pointer("/resources/memory_mib"),
            "created": info.as_ref().and_then(|i| i.created_at).map(|t| t.timestamp()),
            "updated": info.as_ref().and_then(|i| i.updated_at).map(|t| t.timestamp()),
            "error": info.as_ref().and_then(|i| i.last_failure_message.clone()),
            "uptime_s": metrics.as_ref().map(|m| m.uptime.as_secs()),
            "cpu_percent": metrics.as_ref().map(|m| m.cpu_percent),
            "memory_bytes": metrics.as_ref().map(|m| m.memory_bytes),
            "memory_limit_bytes": metrics.as_ref().map(|m| m.memory_limit_bytes),
            "disk_bytes": disk,
        })
    }

    async fn all_sandboxes() -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let c = cursor.clone();
            let page = Sandbox::list_with(move |l| {
                let l = l.limit(100);
                match c {
                    Some(c) => l.cursor(c),
                    None => l,
                }
            })
            .await
            .map_err(|e| e.to_string())?;
            for sb in &page.sandboxes {
                out.push(one(sb).await);
            }
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        Ok(out)
    }

    async fn all_images(used: &HashSet<String>) -> Result<Vec<Value>, String> {
        let images = Image::list().await.map_err(|e| e.to_string())?;
        Ok(images
            .iter()
            .map(|i| {
                let r = i.reference().to_string();
                json!({
                    "reference": r,
                    "size_bytes": i.size_bytes(),
                    "last_used": i.last_used_at().map(|t| t.timestamp()),
                    "created": i.created_at().map(|t| t.timestamp()),
                    "layers": i.layer_count(),
                    "digest": i.manifest_digest(),
                    "in_use": used.contains(&r),
                })
            })
            .collect())
    }

    fn category(c: &StorageCategoryUsage) -> Value {
        json!({
            "count": c.count,
            "bytes": c.allocated_bytes.or(c.logical_bytes),
            "reclaimable_bytes": c.reclaimable_logical_bytes,
        })
    }

    async fn disk() -> Value {
        let home = microsandbox::config::config().ok().map(|c| c.home());
        let free = home.as_deref().and_then(fusion_reads::storage::disk_free);
        match Storage::usage().await {
            Ok(u) => {
                let total: u64 = [&u.images, &u.sandboxes, &u.snapshots, &u.volumes]
                    .iter()
                    .filter_map(|c| c.allocated_bytes.or(c.logical_bytes))
                    .sum();
                json!({
                    "home": home.map(|h| h.to_string_lossy().into_owned()),
                    "free_bytes": free,
                    "total_bytes": total,
                    "images": category(&u.images),
                    "sandboxes": category(&u.sandboxes),
                    "snapshots": category(&u.snapshots),
                    "volumes": category(&u.volumes),
                })
            }
            Err(e) => json!({
                "home": home.map(|h| h.to_string_lossy().into_owned()),
                "free_bytes": free,
                "error": e.to_string(),
            }),
        }
    }

    fn pulls() -> Value {
        let p = PULLS.lock().unwrap_or_else(PoisonError::into_inner);
        Value::Array(
            p.iter()
                .map(|(r, v)| {
                    let mut v = v.clone();
                    v["image"] = json!(r);
                    v
                })
                .collect(),
        )
    }

    pub fn overview() -> Value {
        let got = block(async {
            let sandboxes = all_sandboxes().await;
            let used: HashSet<String> = sandboxes
                .as_ref()
                .map(|l| {
                    l.iter()
                        .filter_map(|s| s["image"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let images = all_images(&used).await;
            (sandboxes, images, disk().await)
        });
        match got {
            Ok((sandboxes, images, disk)) => {
                let mut errors = Vec::new();
                let sandboxes = sandboxes.unwrap_or_else(|e| {
                    errors.push(format!("the sandboxes couldn't be read: {e}"));
                    Vec::new()
                });
                let images = images.unwrap_or_else(|e| {
                    errors.push(format!("the images couldn't be read: {e}"));
                    Vec::new()
                });
                json!({"available": true, "sandboxes": sandboxes, "images": images, "disk": disk,
                       "pulls": pulls(), "errors": errors})
            }
            Err(f) => json!({"available": true, "sandboxes": [], "images": [], "disk": Value::Null,
                             "pulls": pulls(), "errors": [f.message]}),
        }
    }

    async fn ready() -> Result<(), Failure> {
        let config = microsandbox::config::config()
            .map_err(|e| Failure::new(500, format!("the sandbox's settings: {e}")))?;
        microsandbox::setup::ensure_runtime(&config, microsandbox::setup::InstallOptions::default())
            .await
            .map(|_| ())
            .map_err(|e| {
                Failure::new(
                    500,
                    format!("the sandbox's runtime couldn't be set up: {e}"),
                )
            })
    }

    async fn status_of(name: &str) -> Done<(Sandbox, &'static str)> {
        let sb = Sandbox::get(name)
            .await
            .map_err(|e| Failure::new(404, format!("no sandbox {name}: {e}")))?;
        let st = sb
            .info()
            .await
            .map(|i| status_word(i.status))
            .unwrap_or("unknown");
        Ok((sb, st))
    }

    /// Fusion's own long-running tools are stopped through their owners, so their pages say "stopped".
    fn stop_tool(name: &str) -> bool {
        if name == fusion_refine::host::NAME {
            fusion_refine::host::stop();
            true
        } else if name == fusion_tune::host::NAME {
            fusion_tune::host::stop();
            true
        } else {
            false
        }
    }

    async fn stop_vm(name: &str) -> Done<()> {
        let (sb, st) = status_of(name).await?;
        if !matches!(st, "running" | "starting" | "stopping" | "paused") {
            return Ok(());
        }
        if !stop_tool(name) {
            sb.stop_with_timeout(Duration::from_secs(20))
                .await
                .map_err(sdk)?;
        }
        for _ in 0..40 {
            if let Ok((_, st)) = status_of(name).await
                && !matches!(st, "running" | "starting" | "stopping")
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(Failure::new(
            504,
            format!("{name} didn't stop within 20 seconds"),
        ))
    }

    fn after(name: &str) -> Done<Value> {
        block(async {
            match Sandbox::get(name).await {
                Ok(sb) => Ok(one(&sb).await),
                Err(_) => Ok(json!({"name": name, "status": "removed"})),
            }
        })?
    }

    pub fn logs(name: &str, tail: usize) -> Done<Value> {
        block(async {
            let (sb, _) = status_of(name).await?;
            let opts = LogOptions {
                tail: Some(tail),
                ..LogOptions::default()
            };
            let entries = sb.logs(&opts).await.map_err(sdk)?;
            let lines: Vec<Value> = entries
                .iter()
                .map(|e| {
                    json!({
                        "at": e.timestamp.timestamp_millis(),
                        "source": format!("{:?}", e.source).to_lowercase(),
                        "text": String::from_utf8_lossy(&e.data),
                    })
                })
                .collect();
            Ok(json!({"name": name, "entries": lines}))
        })?
    }

    pub fn stop(name: &str) -> Done<Value> {
        block(stop_vm(name))??;
        after(name)
    }

    pub fn start(name: &str) -> Done<Value> {
        if name == fusion_refine::host::NAME || name == fusion_tune::host::NAME {
            return Err(Failure::new(
                409,
                "start this one from its own page (Datasets › Refine, or Datasets › Fine-tune)",
            ));
        }
        block(async {
            ready().await?;
            // detached: it keeps running after this call, as a container started from the app does
            let sb = Sandbox::start_detached(name).await.map_err(sdk)?;
            sb.detach().await.map_err(sdk)?;
            Ok::<(), Failure>(())
        })??;
        after(name)
    }

    pub fn restart(name: &str) -> Done<Value> {
        block(async {
            let (sb, st) = status_of(name).await?;
            if st != "running" {
                return Err(Failure::new(409, format!("{name} isn't running: start it")));
            }
            if name == fusion_refine::host::NAME || name == fusion_tune::host::NAME {
                return Err(Failure::new(
                    409,
                    "restart this one from its own page (stop it, then start it there)",
                ));
            }
            ready().await?;
            let again = sb
                .restart_with(microsandbox::sandbox::RestartOptions {
                    force: false,
                    timeout: Duration::from_secs(20),
                    detached: true,
                })
                .await
                .map_err(sdk)?;
            again.detach().await.map_err(sdk)?;
            Ok(())
        })??;
        after(name)
    }

    pub fn remove(name: &str) -> Done<Value> {
        block(async {
            stop_vm(name).await?;
            Sandbox::remove(name).await.map_err(sdk)
        })??;
        Ok(json!({"name": name, "status": "removed"}))
    }

    pub fn pull(image: &str) -> Done<Value> {
        {
            let mut p = PULLS.lock().unwrap_or_else(PoisonError::into_inner);
            if p.get(image).is_some_and(|v| v["state"] == json!("pulling")) {
                return Ok(json!({"image": image, "state": "pulling"}));
            }
            p.insert(
                image.to_string(),
                json!({"state": "pulling", "message": "", "at": now()}),
            );
        }
        let answer = json!({"image": image, "state": "pulling"});
        let image = image.to_string();
        let key = image.clone();
        let set = move |state: &str, message: String| {
            PULLS.lock().unwrap_or_else(PoisonError::into_inner).insert(
                key.clone(),
                json!({"state": state, "message": message, "at": now()}),
            );
        };
        std::thread::spawn(move || match pull_now(&image) {
            Ok(()) => set("done", String::new()),
            Err(f) => set("failed", f.message),
        });
        Ok(answer)
    }

    /// `msb pull` (the runtime's own command line), to the end.
    fn pull_now(image: &str) -> Done<()> {
        {
            let msb = block(async {
                ready().await?;
                microsandbox::config::resolve_msb_path()
                    .map_err(|e| Failure::new(500, format!("the sandbox's runtime: {e}")))
            })
            .and_then(|r| r)?;
            let o = std::process::Command::new(msb)
                .args(["pull", "--quiet", image])
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| Failure::new(500, format!("couldn't run msb: {e}")))?;
            if o.status.success() {
                return Ok(());
            }
            let err = String::from_utf8_lossy(&o.stderr);
            let mut tail: Vec<&str> = err.lines().rev().take(3).collect();
            tail.reverse();
            Err(Failure::new(
                502,
                format!("{image} couldn't be pulled: {}", tail.join(" ").trim()),
            ))
        }
    }

    pub fn pull_wait(image: &str) -> Done<Value> {
        pull_now(image)?;
        Ok(json!({"image": image, "state": "done"}))
    }

    pub fn remove_image(image: &str, force: bool) -> Done<Value> {
        block(Image::remove(image, force))?.map_err(|e| {
            let m = e.to_string();
            if m.to_lowercase().contains("in use") || m.to_lowercase().contains("referenced") {
                Failure::new(
                    409,
                    format!("{image} is used by a sandbox: remove that sandbox first ({m})"),
                )
            } else {
                sdk(m)
            }
        })?;
        PULLS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(image);
        Ok(json!({"image": image, "removed": true}))
    }

    static LAST_CLEANUP: Mutex<Option<Value>> = Mutex::new(None);

    pub fn last_cleanup() -> Value {
        LAST_CLEANUP
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or(Value::Null)
    }

    /// One pass: Fusion's stopped VMs idle longer than the setting, removed.
    fn cleanup_once(home: &std::path::Path) {
        let days = super::keep_days(home);
        if days == 0 {
            return;
        }
        let got = block(async {
            let list = all_sandboxes().await.map_err(sdk)?;
            let mut removed = Vec::new();
            for name in super::idle(&list, days, now() as i64) {
                if Sandbox::remove(&name).await.is_ok() {
                    removed.push(name);
                }
            }
            Ok::<_, Failure>(removed)
        })
        .and_then(|r| r);
        let v = match got {
            Ok(removed) => json!({"at": now(), "removed": removed}),
            Err(f) => json!({"at": now(), "removed": [], "error": f.message}),
        };
        *LAST_CLEANUP.lock().unwrap_or_else(PoisonError::into_inner) = Some(v);
    }

    pub fn start_cleanup(home: std::path::PathBuf) {
        let _ = std::thread::Builder::new()
            .name("sandbox-cleanup".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                    cleanup_once(&home);
                }
            });
    }

    pub fn prune(sandboxes: bool, images: bool) -> Done<Value> {
        block(async {
            let before = disk().await["total_bytes"].as_u64();
            let mut removed = Vec::new();
            let mut failed = Map::new();
            if sandboxes {
                let list = all_sandboxes().await.map_err(sdk)?;
                for name in prunable(&list) {
                    match Sandbox::remove(&name).await {
                        Ok(()) => removed.push(name),
                        Err(e) => {
                            failed.insert(name, json!(e.to_string()));
                        }
                    }
                }
            }
            let mut images_removed = 0u32;
            let mut image_bytes = None;
            if images {
                let r = Image::prune().await.map_err(sdk)?;
                images_removed = r.image_refs_removed;
                image_bytes = r.bytes_reclaimed;
            }
            let after = disk().await["total_bytes"].as_u64();
            let freed = match (before, after) {
                (Some(b), Some(a)) => Some(b.saturating_sub(a)),
                _ => image_bytes,
            };
            Ok(
                json!({"removed": removed, "failed": failed, "images_removed": images_removed,
                      "freed_bytes": freed}),
            )
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_say_who_started_a_vm() {
        let mut l = Map::new();
        l.insert("fusion.by".into(), json!("flow"));
        l.insert("fusion.what".into(), json!("exec.cli (n1)"));
        assert_eq!(
            origin("fusion-cli-00", &l),
            ("flow".into(), "exec.cli (n1)".into())
        );
    }

    #[test]
    fn names_say_it_for_older_vms() {
        let none = Map::new();
        assert_eq!(origin("fusion-chat-12-abcd", &none).0, "chat");
        assert!(origin("fusion-chat-12-abcd", &none).1.contains("12"));
        assert_eq!(origin("fusion-agent-3-ab", &none).0, "flow");
        assert_eq!(origin("fusion-cli-0123", &none).0, "flow");
        assert_eq!(origin("fusion-openrefine", &none).0, "tool");
        assert_eq!(origin("fusion-label-studio", &none).0, "tool");
        assert_eq!(origin("fusion-speech-x", &none).0, "tool");
        assert_eq!(origin("my-own", &none).0, "other");
    }

    #[test]
    fn clean_up_takes_only_fusions_stopped_vms() {
        let list = vec![
            json!({"name": "fusion-cli-1", "by": "flow", "status": "stopped"}),
            json!({"name": "fusion-chat-1-a", "by": "chat", "status": "running"}),
            json!({"name": "mine", "by": "other", "status": "stopped"}),
            json!({"name": "fusion-agent-2-b", "by": "flow", "status": "crashed"}),
        ];
        assert_eq!(prunable(&list), vec!["fusion-cli-1", "fusion-agent-2-b"]);
    }

    #[test]
    fn the_automatic_clean_up_takes_only_idle_ones() {
        let now = 10 * 86_400;
        let list = vec![
            json!({"name": "fusion-cli-old", "by": "flow", "status": "stopped", "updated": now - 4 * 86_400}),
            json!({"name": "fusion-cli-new", "by": "flow", "status": "stopped", "updated": now - 3_600}),
            json!({"name": "fusion-chat-1-a", "by": "chat", "status": "running", "updated": now - 9 * 86_400}),
            json!({"name": "mine", "by": "other", "status": "stopped", "updated": now - 9 * 86_400}),
        ];
        assert_eq!(idle(&list, 3, now), vec!["fusion-cli-old"]);
        assert!(idle(&list, 0, now).is_empty());
    }

    #[test]
    fn the_setting_has_a_default_and_is_kept() {
        let d = std::env::temp_dir().join(format!("fusion-sbx-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap_or_default();
        assert_eq!(keep_days(&d), KEEP_DAYS);
        assert!(fusion_sandbox::set_default_place(&d, &fusion_sandbox::Place::Here).is_ok());
        assert!(save_setting(&d, "keep_days", json!(7)).is_ok());
        assert_eq!(keep_days(&d), 7);
        // the other settings stay
        assert_eq!(
            fusion_sandbox::default_place(&d),
            fusion_sandbox::Place::Here
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn image_references_are_checked() {
        assert!(image_ok("alpine:3.22"));
        assert!(image_ok("ghcr.io/owner/name@sha256:abc"));
        assert!(!image_ok("--help"));
        assert!(!image_ok("a b"));
        assert!(!image_ok("a;rm"));
        assert!(!image_ok(""));
    }

    #[test]
    fn without_a_sandbox_the_page_says_why() {
        if !vm::AVAILABLE {
            let v = overview();
            assert_eq!(v["available"], json!(false));
            assert!(
                v["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("FEATURES=sandbox"))
            );
        }
    }
}
