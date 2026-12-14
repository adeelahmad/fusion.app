//! DBpedia through one of the owner's nodes (ADR-101): the knowledge graph's name lookups, Spotlight and SPARQL
//! sent over the node link to another machine of theirs, which answers from its own services only, so nothing
//! about the owner's data goes to DBpedia's public servers.
//!
//! - On the node: DBpedia Spotlight (`dbpedia/dbpedia-spotlight`, pinned by digest, Apache-2.0) in a microsandbox
//!   VM, published on 127.0.0.1 only. Its first start downloads the English model (about 2 GB) from DBpedia's
//!   Databus, the one time its VM may reach out (to `*.dbpedia.org`, HTTPS only); every later start has no way out.
//!   The model stays in `<home>/graph/spotlight`. English needs about 16 GB of memory and an x86-64 node.
//! - Names are answered from the node's label copy (`fusion graph dbpedia-import`) first, then a Lookup on its
//!   network if one is set, then Spotlight (`fusion_reads::dbpedia::serve`).
//! - Here: `GET|PUT /api/graph/dbpedia/node` (`{node}`: a node's id or name, "" for none),
//!   `POST /api/graph/dbpedia/node/service` (`{action: start|stop|state, on?: node}`: the VM on that node, or on
//!   this machine without `on`), `POST /api/graph/dbpedia/node/test` (`{name}`: one lookup as the graph would do it).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_reads::api::{Api, Reply, Request};
use pycompat::{Dict, Py};
use serde_json::{Map, Value, json};

pub const ROUTES: [&str; 4] = [
    "GET /api/graph/dbpedia/node",
    "PUT /api/graph/dbpedia/node",
    "POST /api/graph/dbpedia/node/service",
    "POST /api/graph/dbpedia/node/test",
];

/// The image, pinned (its manifest digest; `latest` of 31 October 2023, the one published).
pub const IMAGE: &str = "dbpedia/dbpedia-spotlight@sha256:6b3b63783651ef3199159557c2765d5cb0e7d5a409b5151951b991ff4f111d4d";

/// The model's language (English: the graph's types and links are English DBpedia's).
pub const LANGUAGE: &str = "en";

/// Where the model is kept (outlives the VM).
pub fn models(home: &Path) -> PathBuf {
    home.join("graph").join("spotlight")
}

/// This machine's Spotlight VM answers `start`, `stop` and `state` for the node link and this API.
pub fn install(home: PathBuf) {
    fusion_reads::dbpedia::set_service(Arc::new(move |action: &str| {
        let v = match action {
            "start" => vm::start(&home)?,
            "stop" => vm::stop(),
            _ => vm::state(&home),
        };
        Ok(dict_of(&v))
    }));
}

fn dict_of(v: &Value) -> Dict {
    match fusion_resources::model::py_of_json(v) {
        Py::Dict(d) => d,
        _ => Dict::new(),
    }
}

fn json_of(d: &Dict) -> Value {
    pycompat::json_dumps(&Py::Dict(d.clone()), false)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

fn fail(status: u16, m: impl Into<String>) -> Reply {
    fusion_reads::api::fail(&m.into(), status)
}

fn reply(v: Value) -> Reply {
    Reply::Json {
        status: 200,
        body: fusion_resources::model::py_of_json(&v),
    }
}

fn body(req: &Request) -> Result<Map<String, Value>, Reply> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(fail(400, "the body must be a JSON object")),
    }
}

fn text(m: &Map<String, Value>, k: &str) -> String {
    m.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// `/api/graph/dbpedia/node…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(Ok(answer(api, route, req).unwrap_or_else(|r| r)))
}

fn nodes(api: &Arc<Api>) -> Vec<Value> {
    let Ok(st) = api.store() else {
        return Vec::new();
    };
    fusion_nodes::nodes::peers(&st)
        .unwrap_or_default()
        .iter()
        .map(|p| {
            let g = |k: &str| p.get_str(k).map(Py::to_str).unwrap_or_default();
            json!({"id": g("id"), "name": g("name"), "status": g("status")})
        })
        .collect()
}

fn with_dbpedia<T>(
    api: &Arc<Api>,
    f: impl FnOnce(&mut fusion_reads::dbpedia::DBpedia) -> fusion_config::Result<T>,
) -> Result<T, Reply> {
    let cfg = api.cfg().map_err(|e| fail(500, e.message))?;
    match fusion_reads::dbpedia::with(&cfg, f) {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(fail(
            500,
            "DBpedia's cache beside the catalogue couldn't be opened",
        )),
        Err(e) => Err(fail(
            if e.kind == "LinkDown" { 502 } else { 400 },
            e.message,
        )),
    }
}

fn overview(api: &Arc<Api>) -> Result<Value, Reply> {
    let node = with_dbpedia(api, |d| d.node())?;
    let mode = api
        .cfg()
        .map(|c| fusion_reads::py::str_or_empty(c.get("graph_dbpedia")))
        .unwrap_or_default();
    let here = fusion_reads::dbpedia::service("state")
        .map(|d| json_of(&d))
        .unwrap_or_else(|e| json!({"state": "unavailable", "message": e.message}));
    Ok(json!({
        "node": node,
        "mode": if mode.is_empty() { "off".to_string() } else { mode },
        "nodes": nodes(api),
        "here": here,
        "image": IMAGE,
    }))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply, Reply> {
    match route {
        "GET /api/graph/dbpedia/node" => Ok(reply(overview(api)?)),
        "PUT /api/graph/dbpedia/node" => {
            let b = body(req)?;
            let node = text(&b, "node");
            if !node.is_empty()
                && !nodes(api)
                    .iter()
                    .any(|n| n["id"].as_str() == Some(&node) || n["name"].as_str() == Some(&node))
            {
                return Err(fail(
                    404,
                    format!("there's no node called {node}: add it on the Nodes page first"),
                ));
            }
            with_dbpedia(api, |d| d.set_node(&node))?;
            Ok(reply(overview(api)?))
        }
        "POST /api/graph/dbpedia/node/service" => {
            let b = body(req)?;
            let action = match text(&b, "action").as_str() {
                "" => "state".to_string(),
                a @ ("start" | "stop" | "state") => a.to_string(),
                _ => return Err(fail(400, "action: start, stop or state")),
            };
            let on = text(&b, "on");
            let got = if on.is_empty() {
                fusion_reads::dbpedia::service(&action)
            } else {
                let mut msg = Dict::new();
                msg.insert(Py::Str("t".into()), Py::Str("dbpedia.service".into()));
                msg.insert(Py::Str("action".into()), Py::Str(action));
                fusion_reads::dbpedia::ask_node(&on, msg)
            };
            got.map(|d| reply(json_of(&d)))
                .map_err(|e| fail(if e.kind == "LinkDown" { 502 } else { 409 }, e.message))
        }
        "POST /api/graph/dbpedia/node/test" => {
            let b = body(req)?;
            let name = text(&b, "name");
            if name.is_empty() {
                return Err(fail(400, "name: a name to look up, like Lahore"));
            }
            let found = with_dbpedia(api, |d| d.lookup(&name, 5))?;
            let node = with_dbpedia(api, |d| d.node())?;
            Ok(reply(json!({
                "name": name,
                "through": if node.is_empty() { Value::Null } else { Value::String(node) },
                "results": found.iter().map(json_of).collect::<Vec<_>>(),
            })))
        }
        _ => Err(fail(404, "no such route")),
    }
}

/// Spotlight in a VM through the one placement abstraction (`fusion_sandbox`, ADR-100): this machine's microVM, as
/// a service (the image's own command until stopped). A build without the sandbox says so.
mod vm {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use fusion_sandbox::{Mount, Net, Plan, Publish};
    use serde_json::{Value, json};

    /// The VM's name.
    const NAME: &str = "fusion-dbpedia-spotlight";

    const NONE: &str = "this build of Fusion can't run DBpedia Spotlight itself (it's built without the sandbox): \
                        give the address of a Spotlight on this machine's network in Settings instead";

    /// stopped | starting | running | failed, what to say, the address while it runs.
    static STATE: Mutex<(String, String, String)> =
        Mutex::new((String::new(), String::new(), String::new()));
    static STOP: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

    fn set(state: &str, message: impl Into<String>, url: &str) {
        *STATE.lock().unwrap_or_else(PoisonError::into_inner) =
            (state.into(), message.into(), url.into());
        fusion_reads::dbpedia::set_local_spotlight((state == "running").then(|| url.to_string()));
    }

    fn available() -> bool {
        fusion_sandbox::local().is_some()
    }

    pub fn state(home: &Path) -> Value {
        let on_disk = super::models(home).join(super::LANGUAGE).is_dir();
        if !available() {
            return json!({"state": "unavailable", "message": NONE, "available": false, "model_on_disk": on_disk});
        }
        let (s, m, u) = STATE.lock().unwrap_or_else(PoisonError::into_inner).clone();
        json!({
            "state": if s.is_empty() { "stopped".to_string() } else { s },
            "message": m,
            "url": u,
            "available": true,
            "model_on_disk": on_disk,
        })
    }

    /// The VM: the pinned image, 2 CPUs and 16 GiB (English Spotlight runs Java with 15 GB of heap), the model folder
    /// kept in the home, its port 80 published on 127.0.0.1 only. The first start fetches the model from DBpedia's
    /// Databus (HTTPS to dbpedia.org only); after that the VM has no way out.
    pub fn plan(models: &Path, port: u16, first: bool) -> Plan {
        Plan {
            name: NAME.into(),
            image: Some(super::IMAGE.into()),
            cpus: 2,
            memory_mb: 16 * 1024,
            user: Some("root".into()),
            labels: vec![
                ("fusion.by".into(), "tool".into()),
                (
                    "fusion.what".into(),
                    "DBpedia Spotlight (the knowledge graph's names)".into(),
                ),
            ],
            mounts: vec![Mount {
                host: models.to_path_buf(),
                guest: "/opt/spotlight/models".into(),
                write: true,
                stays: true,
                only: Vec::new(),
            }],
            net: if first {
                Net::Https(vec!["dbpedia.org".into()])
            } else {
                Net::Ingress
            },
            ports: vec![Publish {
                guest: 80,
                host: port,
            }],
            workdir: Some("/".into()),
            replace: true,
            ..Plan::default()
        }
    }

    fn script() -> String {
        format!(
            "sh \"$(command -v spotlight.sh || echo /bin/spotlight.sh)\" {} > /opt/spotlight/models/spotlight.log 2>&1",
            super::LANGUAGE
        )
    }

    pub fn start(home: &Path) -> fusion_config::Result<Value> {
        if !available() {
            return Err(fusion_config::PyError::new("ValueError", NONE));
        }
        let now = state(home);
        if now["state"] == "starting" || now["state"] == "running" {
            return Ok(now);
        }
        let models = super::models(home);
        std::fs::create_dir_all(&models)
            .map_err(|e| fusion_config::path::os_error(&e, &models.to_string_lossy()))?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| fusion_config::PyError::new("OSError", format!("no free port: {e}")))?;
        let first = !models.join(super::LANGUAGE).is_dir();
        set(
            "starting",
            if first {
                "starting DBpedia Spotlight (the first time it downloads its image and the English model, about 2.3 GB)"
            } else {
                "starting DBpedia Spotlight (loading its model takes a few minutes)"
            },
            "",
        );
        let spawned = std::thread::Builder::new()
            .name("dbpedia-spotlight".into())
            .spawn(move || run(models, port, first));
        if let Err(e) = spawned {
            set("failed", format!("couldn't start: {e}"), "");
        }
        Ok(state(home))
    }

    pub fn stop() -> Value {
        if !available() {
            return json!({"state": "unavailable", "message": NONE, "available": false});
        }
        if let Some(tx) = STOP.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = tx.send(());
        }
        let (s, _, _) = STATE.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if s != "failed" {
            set("stopped", "", "");
        }
        json!({"state": "stopped"})
    }

    /// Whether Spotlight annotates yet (a plain HTTP/1.0 request to its port on this machine).
    fn alive(port: u16) -> bool {
        use std::io::{Read as _, Write as _};
        let Ok(mut c) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
            return false;
        };
        let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
        let body = "text=Berlin&confidence=0.5";
        let req = format!(
            "POST /rest/annotate HTTP/1.0\r\nHost: 127.0.0.1\r\nAccept: application/json\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut head = [0u8; 12];
        c.write_all(req.as_bytes()).is_ok()
            && c.read_exact(&mut head).is_ok()
            && head.ends_with(b"200")
    }

    fn run(models: PathBuf, port: u16, first: bool) {
        let Some(exec) = fusion_sandbox::local() else {
            set("failed", NONE, "");
            return;
        };
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                set("failed", format!("couldn't start: {e}"), "");
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        *STOP.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        let url = format!("http://127.0.0.1:{port}/rest/annotate");
        let plan = plan(&models, port, first);
        let script = script();
        let outcome = rt.block_on(async {
            // the service runs until this future is dropped (which stops the VM)
            let mut serve = exec.run(&plan, &script, Duration::from_secs(365 * 86_400));
            // up once it annotates (the model download and load take minutes; an hour at most)
            let mut up = false;
            for _ in 0..1800 {
                if rx.try_recv().is_ok() {
                    return Ok(false);
                }
                tokio::select! {
                    ended = &mut serve => {
                        return Err(format!(
                            "Spotlight stopped before it answered ({}); its log is in graph/spotlight/spotlight.log",
                            match ended { Ok(_) => "it ended".to_string(), Err(e) => e }
                        ));
                    }
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                if tokio::task::spawn_blocking(move || alive(port)).await.unwrap_or(false) {
                    up = true;
                    break;
                }
            }
            if !up {
                return Err("Spotlight started but didn't answer within an hour".to_string());
            }
            set("running", "DBpedia Spotlight is running", &url);
            loop {
                if rx.try_recv().is_ok() {
                    break;
                }
                tokio::select! {
                    _ = &mut serve => break,
                    () = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
            drop(serve);
            let _ = exec.stop(NAME).await;
            Ok(true)
        });
        match outcome {
            Ok(_) => set("stopped", "", ""),
            Err(e) => {
                eprintln!("fusion: DBpedia Spotlight: {e}");
                set("failed", e, "");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_is_pinned_and_the_model_kept_in_the_home() {
        assert!(IMAGE.contains("@sha256:"));
        assert_eq!(
            models(Path::new("/h")),
            Path::new("/h").join("graph").join("spotlight")
        );
        let v = vm::state(Path::new("/nowhere"));
        assert_eq!(v["model_on_disk"], false);
    }

    #[test]
    fn the_vm_keeps_its_size_folder_and_network() {
        use fusion_sandbox::{Net, Publish};
        let p = vm::plan(Path::new("/h/graph/spotlight"), 4321, true);
        assert_eq!(p.image.as_deref(), Some(IMAGE));
        assert_eq!((p.cpus, p.memory_mb), (2, 16 * 1024));
        assert_eq!(p.mounts[0].guest, "/opt/spotlight/models");
        assert!(p.mounts[0].write && p.mounts[0].stays);
        assert_eq!(p.net, Net::Https(vec!["dbpedia.org".into()]));
        assert_eq!(
            p.ports,
            vec![Publish {
                guest: 80,
                host: 4321
            }]
        );
        // after the first start it has no way out
        assert_eq!(vm::plan(Path::new("/h"), 4321, false).net, Net::Ingress);
    }
}
