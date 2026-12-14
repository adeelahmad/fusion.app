//! `/api/refine…` (ADR-056), behind the API's guard as every route is: listed in rust/app's rust-anything.json and
//! answered by [`route`], which the app adds with `fusion_reads::api::add_handler`.
//!
//! - `GET /api/refine`: where OpenRefine is (Fusion's VM or the owner's address), whether it runs, the projects open.
//! - `PUT /api/refine`: `{url}` (an OpenRefine the owner runs) or `{mode: "sandbox", memory_mb?}` (Fusion's own).
//! - `POST /api/refine/start`, `POST /api/refine/stop`: Fusion's VM (the release downloads on the first start).
//! - `POST /api/refine/open` (`{dataset, version}`): a project of the version's rows; `{project, url}`.
//! - `POST /api/refine/projects/{project}/back` (`{keep?}`): its rows as the dataset's version, its history in the
//!   recipe; `DELETE /api/refine/projects/{project}`: closed, nothing brought back.
//! - `POST /api/refine/replay` (`{dataset, version, operations? | from?}`): OpenRefine operations (a list, as
//!   OpenRefine's Undo/Redo › Extract gives them) or those that made version `from`, replayed on `version`.
//! - `POST /api/refine/python` (`{dataset, version, code, timeout_s?, memory_mb?, cpu?}`): a script's rows as a version.
//! - `GET /api/refine/history?dataset=&version=`: what made a version (OpenRefine's operations, scripts).
//! - `GET /api/refine/projects/{project}`: an open project's operations so far (whether anything was done in it).
//! - Label Studio (ADR-092): `GET /api/refine/labelstudio` (the templates, whether it runs, the projects open),
//!   `POST /api/refine/labelstudio/open` (`{dataset, version, template, labels?, config?}`): a project of the
//!   version's rows, one task a row, with a template's screen (or the owner's own); `{project, url}`.
//!   `GET /api/refine/labelstudio/projects/{project}` (how many tasks are answered),
//!   `POST /api/refine/labelstudio/projects/{project}/back` (the labels as the dataset's version),
//!   `DELETE /api/refine/labelstudio/projects/{project}` (closed, nothing brought back).

use std::path::PathBuf;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_datasets::mask::Masker;
use fusion_datasets::{keys, source};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use crate::client::Client;
use crate::host::{self, Where};
use crate::labelstudio;
use crate::work::{self, Failure};

pub const ROUTES: [&str; 17] = [
    "GET /api/refine",
    "PUT /api/refine",
    "POST /api/refine/start",
    "POST /api/refine/stop",
    "POST /api/refine/open",
    "POST /api/refine/projects/{project}/back",
    "DELETE /api/refine/projects/{project}",
    "POST /api/refine/replay",
    "POST /api/refine/python",
    "GET /api/refine/history",
    "GET /api/refine/projects",
    "GET /api/refine/projects/{project}",
    "GET /api/refine/labelstudio",
    "POST /api/refine/labelstudio/open",
    "GET /api/refine/labelstudio/projects/{project}",
    "POST /api/refine/labelstudio/projects/{project}/back",
    "DELETE /api/refine/labelstudio/projects/{project}",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(Ok(match answer(api, route, req) {
        Ok(v) if route == "POST /api/refine/labelstudio/open" => signed_in(&home(api), req, v),
        Ok(v) => Reply::ok(fusion_resources::model::py_of_json(&v)),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
}

/// The host a request came to, without its port (`127.0.0.1`, `localhost`, a tunnel's name...).
fn request_host(req: &Request) -> String {
    let h = req.header("host").unwrap_or("").trim();
    let h = match h.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => h.rsplit_once(':').map_or(h, |(name, _)| name),
    };
    h.to_ascii_lowercase()
}

/// Label Studio's address as the owner's browser should open it: on the host name Fusion was opened on when both are
/// this computer (a browser keeps cookies by host name, not port, so the session Fusion hands over only reaches Label
/// Studio on the same name), else as it is.
fn browser_url(url: &str, req: &Request) -> String {
    let asked = request_host(req);
    let loopback = |h: &str| h == "127.0.0.1" || h == "localhost";
    if let Some(rest) = url.strip_prefix("http://127.0.0.1")
        && asked == "localhost"
    {
        return format!("http://localhost{rest}");
    }
    if let Some(rest) = url.strip_prefix("http://localhost")
        && loopback(&asked)
        && asked != "localhost"
    {
        return format!("http://{asked}{rest}");
    }
    url.to_string()
}

/// Opening a project in Fusion's own Label Studio: Fusion signs in to it on the owner's behalf and hands the session
/// to the browser as a cookie (cookies don't tell ports apart, so one set by Fusion on 127.0.0.1 reaches Label Studio
/// on its own port of 127.0.0.1), so the project opens without a login. When it can't (Label Studio at an address of
/// the owner's, Fusion reached from another computer, the login refused), the project opens as before and Label
/// Studio asks for the login, which Fusion shows.
fn signed_in(h: &std::path::Path, req: &Request, mut v: Value) -> Reply {
    use fusion_tune::labelstudio::{self as ls, Where as LsWhere};
    let s = ls::setup(h);
    let asked = request_host(req);
    let here = asked == "127.0.0.1" || asked == "localhost";
    let mut cookie = None;
    if s.mode == LsWhere::Sandbox && !s.email.is_empty() && here {
        match ls::Client::new(&s.url, &s.token).sign_in(&s.email, &s.password) {
            Ok(session) => cookie = Some(session),
            Err(e) => fusion_reads::logs::warning(&format!(
                "Label Studio: Fusion couldn't sign you in, so it asks for the login: {}",
                e.message
            )),
        }
    }
    if let Some(url) = v.get("url").and_then(Value::as_str).map(str::to_string) {
        v["url"] = json!(browser_url(&url, req));
    }
    v["signed_in"] = json!(cookie.is_some());
    let Some(session) = cookie else {
        return Reply::ok(fusion_resources::model::py_of_json(&v));
    };
    Reply::Raw {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            ),
            (
                "Set-Cookie".into(),
                format!("sessionid={session}; Path=/; HttpOnly; SameSite=Lax"),
            ),
        ],
        body: v.to_string().into_bytes(),
    }
}

fn home(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
}

fn body(req: &Request) -> work::Done<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(Failure::bad("the body is a JSON object")),
        Err(e) => Err(Failure::bad(format!("the body isn't JSON: {e}"))),
    }
}

fn dataset_and_version(b: &Map<String, Value>) -> work::Done<(String, i64)> {
    let d = b
        .get("dataset")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Failure::bad("dataset: the dataset's name"))?;
    let v = b
        .get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| Failure::bad("version: the version's number"))?;
    Ok((d.to_string(), v))
}

/// The masker for a dataset's edits: the graph's names, the owner's rules, the dataset's key.
pub fn masker(api: &Api, slug: &str) -> Result<Masker> {
    let st = api.store()?;
    let cfg = api.cfg()?;
    let owner = source::owner_names(&cfg);
    let (names, rules, problems) = source::names(&st, &owner)?;
    for p in problems {
        fusion_reads::logs::warning(&format!("refine: {p} (left out)"));
    }
    let key = keys::install_key(&home(api)).map_err(|e| PyError::new("RuntimeError", e))?;
    Ok(Masker::new(names, rules, key.dataset(slug)))
}

/// The OpenRefine to talk to, or why there's none.
fn client(api: &Api) -> work::Done<Client> {
    let h = home(api);
    let s = host::setup(&h);
    let url = host::url(&h).ok_or_else(|| {
        Failure::new(
            503,
            "OpenRefine isn't set up: start Fusion's own (POST /api/refine/start, or Open in OpenRefine on a dataset) \
             or give the address of one you run",
        )
    })?;
    if s.mode == Where::Sandbox && host::state().state != "running" {
        return Err(Failure::new(
            503,
            format!(
                "OpenRefine isn't running ({}): Open in OpenRefine on a dataset starts it, or `POST /api/refine/start`",
                host::state().state
            ),
        ));
    }
    Ok(Client::new(&url))
}

fn status(api: &Api) -> Value {
    let h = home(api);
    let s = host::setup(&h);
    let st = host::state();
    let running = match s.mode {
        Where::Sandbox => st.state == "running",
        Where::Address => host::url(&h).is_some_and(|u| Client::new(&u).alive()),
    };
    let projects: Vec<Value> = work::sessions(&h)
        .iter()
        .map(|p| {
            json!({"project": p.project, "dataset": p.dataset, "version": p.version, "rows": p.rows.len(),
                   "opened": p.opened, "url": Client::new(&p.url).project_url(p.project)})
        })
        .collect();
    json!({
        "mode": s.mode, "url": host::url(&h), "port": s.port, "memory_mb": s.memory(), "run_on": s.run_on,
        "state": st.state, "message": st.message, "running": running,
        "sandbox": host::available(), "openrefine": host::VERSION,
        "downloaded": host::release(&h).is_some(), "image": host::IMAGE,
        "projects": projects,
    })
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> work::Done<Value> {
    let h = home(api);
    match route {
        "GET /api/refine" => Ok(status(api)),
        "GET /api/refine/projects" => Ok(status(api)["projects"].clone()),
        "PUT /api/refine" => {
            let b = body(req)?;
            let mut s = host::setup(&h);
            if b.get("mode").and_then(Value::as_str) == Some("sandbox") || b.get("url").is_none() {
                s.mode = Where::Sandbox;
                s.url.clear();
                if let Some(m) = b.get("memory_mb").and_then(Value::as_u64) {
                    if !(1024..=65536).contains(&m) {
                        return Err(Failure::bad("memory_mb: 1024 to 65536"));
                    }
                    s.memory_mb = m as u32;
                }
                // where its VM runs (ADR-100); it moves there the next time it starts
                if let Some(on) = b.get("run_on").and_then(Value::as_str) {
                    s.run_on = fusion_sandbox::Place::parse(on).text();
                }
            } else {
                let url = b
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                    .ok_or_else(|| Failure::bad("url: OpenRefine's address, http://..."))?;
                s.mode = Where::Address;
                s.url = url.trim_end_matches('/').to_string();
            }
            host::save(&h, &s).map_err(|e| Failure::new(500, e))?;
            Ok(status(api))
        }
        "POST /api/refine/start" => {
            if host::setup(&h).mode == Where::Address {
                return Err(Failure::bad(
                    "OpenRefine is set to an address of yours: switch to Fusion's own first (PUT {mode: sandbox})",
                ));
            }
            host::start(&h).map_err(Failure::bad)?;
            Ok(status(api))
        }
        "POST /api/refine/stop" => {
            host::stop();
            Ok(status(api))
        }
        "POST /api/refine/open" => {
            let (d, n) = dataset_and_version(&body(req)?)?;
            let c = client(api)?;
            let st = api.store()?;
            work::open(&st, &h, &c, &d, n)
        }
        "POST /api/refine/projects/{project}/back" => {
            let project = project_of(req)?;
            let b = body(req)?;
            let keep = b.get("keep").and_then(Value::as_bool).unwrap_or(false);
            let s = work::session(&h, project)?;
            let c = Client::new(&s.url);
            let m = masker(api, &s.dataset)?;
            let st = api.store()?;
            let out = work::bring_back(&st, &h, &c, project, &|f, t| m.mask(f, t), keep)?;
            publish(api, &s.dataset, &out);
            Ok(out)
        }
        "GET /api/refine/projects/{project}" => {
            let project = project_of(req)?;
            let s = work::session(&h, project)?;
            let ops = Client::new(&s.url)
                .operations(project)
                .map_err(|e| Failure::new(503, e))?;
            Ok(
                json!({"project": project, "dataset": s.dataset, "version": s.version,
                      "operations": ops.len(), "opened": s.opened}),
            )
        }
        "GET /api/refine/labelstudio" => {
            let b: Vec<String> = req
                .q("labels")
                .unwrap_or_default()
                .split(',')
                .map(|x| x.trim().to_string())
                .collect();
            Ok(studio_status(&h, &b, req))
        }
        "POST /api/refine/labelstudio/open" => {
            let b = body(req)?;
            let (d, n) = dataset_and_version(&b)?;
            let template = b
                .get("template")
                .and_then(Value::as_str)
                .unwrap_or("review")
                .to_string();
            let labels: Vec<String> = match b.get("labels") {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                Some(Value::String(x)) => x.split(',').map(str::to_string).collect(),
                _ => Vec::new(),
            };
            let config = labelstudio::config_for(
                &template,
                &labels,
                b.get("config").and_then(Value::as_str),
            )?;
            let c = studio(&h)?;
            let st = api.store()?;
            labelstudio::open(&st, &h, &c, &d, n, &template, &config)
        }
        "GET /api/refine/labelstudio/projects/{project}" => {
            let project = project_of(req)?;
            let s = labelstudio::session(&h, project)?;
            let n = labelstudio::answered(&studio(&h)?, project)?;
            Ok(
                json!({"project": project, "dataset": s.dataset, "version": s.version, "rows": s.rows.len(),
                      "answered": n, "opened": s.opened}),
            )
        }
        "POST /api/refine/labelstudio/projects/{project}/back" => {
            let project = project_of(req)?;
            let s = labelstudio::session(&h, project)?;
            let m = masker(api, &s.dataset)?;
            let st = api.store()?;
            let out =
                labelstudio::bring_back(&st, &h, &studio(&h)?, project, &|f, t| m.mask(f, t))?;
            publish(api, &s.dataset, &out);
            Ok(out)
        }
        "DELETE /api/refine/labelstudio/projects/{project}" => {
            let project = project_of(req)?;
            labelstudio::discard(&h, project)
        }
        "DELETE /api/refine/projects/{project}" => {
            let project = project_of(req)?;
            let s = work::session(&h, project)?;
            work::discard(&h, &Client::new(&s.url), project)
        }
        "POST /api/refine/replay" => {
            let b = body(req)?;
            let (d, n) = dataset_and_version(&b)?;
            let st = api.store()?;
            let ops: Vec<Value> = match (b.get("operations"), b.get("from").and_then(Value::as_i64))
            {
                (Some(o), _) => crate::client::operations_in(o),
                (None, Some(from)) => work::saved_operations(&work::version_of(&st, &d, from)?.1),
                (None, None) => {
                    return Err(Failure::bad(
                        "operations (OpenRefine's Undo/Redo › Extract) or from (a version refined in OpenRefine)",
                    ));
                }
            };
            let c = client(api)?;
            let m = masker(api, &d)?;
            let out = work::replay(&st, &h, &c, &d, n, &ops, &|f, t| m.mask(f, t))?;
            publish(api, &d, &out);
            Ok(out)
        }
        "POST /api/refine/python" => {
            let b = body(req)?;
            let (d, n) = dataset_and_version(&b)?;
            let code = b
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mut params = Map::new();
            for k in ["timeout_s", "memory_mb", "cpu"] {
                if let Some(v) = b.get(k) {
                    params.insert(k.into(), v.clone());
                }
            }
            let st = api.store()?;
            let m = masker(api, &d)?;
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| Failure::new(500, e.to_string()))?;
            let out = rt.block_on(work::python(
                &st,
                &h,
                &d,
                n,
                &code,
                Value::Object(params),
                &|f, t| m.mask(f, t),
            ))?;
            publish(api, &d, &out);
            Ok(out)
        }
        "GET /api/refine/history" => {
            let d = req.q("dataset").unwrap_or_default().to_string();
            let n = req
                .q("version")
                .and_then(|v| v.trim().trim_start_matches('v').parse::<i64>().ok())
                .ok_or_else(|| Failure::bad("version: the version's number"))?;
            let st = api.store()?;
            let (_, v) = work::version_of(&st, &d, n)?;
            Ok(
                json!({"dataset": d, "version": n, "refine": work::history(&v),
                      "operations": work::saved_operations(&v).len()}),
            )
        }
        _ => Err(Failure::new(404, "no such route")),
    }
}

/// The Label Studio to talk to (the one Datasets › Fine-tune runs, or the owner's), or why there's none.
fn studio(h: &std::path::Path) -> work::Done<fusion_tune::labelstudio::Client> {
    use fusion_tune::labelstudio::{self as ls, Where as LsWhere};
    let s = ls::setup(h);
    if s.url.is_empty() || s.token.is_empty() {
        return Err(Failure::new(
            503,
            "Label Studio isn't set up: start Fusion's own (POST /api/tune/labelstudio/start) or give the address \
             and token of one you run (PUT /api/tune/labelstudio)",
        ));
    }
    if s.mode == LsWhere::Sandbox && fusion_tune::host::state().state != "running" {
        return Err(Failure::new(
            503,
            format!(
                "Label Studio isn't running ({}): start it first (POST /api/tune/labelstudio/start)",
                fusion_tune::host::state().state
            ),
        ));
    }
    Ok(ls::Client::new(&s.url, &s.token))
}

fn studio_status(h: &std::path::Path, labels: &[String], req: &Request) -> Value {
    use fusion_tune::labelstudio::{self as ls, Where as LsWhere};
    let s = ls::setup(h);
    let own = s.mode == LsWhere::Sandbox;
    let state = fusion_tune::host::state();
    let running = if own {
        state.state == "running"
    } else {
        !s.url.is_empty() && ls::Client::new(&s.url, &s.token).alive()
    };
    let projects: Vec<Value> = labelstudio::sessions(h)
        .iter()
        .map(|p| {
            json!({"project": p.project, "dataset": p.dataset, "version": p.version, "rows": p.rows.len(),
                   "template": p.template, "opened": p.opened,
                   "url": browser_url(&ls::Client::new(&s.url, &s.token).project_url(p.project), req)})
        })
        .collect();
    json!({
        "mode": if own { "sandbox" } else { "address" }, "url": s.url, "running": running,
        "state": if own { state.state } else { String::new() },
        "message": if own { state.message } else { String::new() },
        "can_run": fusion_tune::host::available(), "token_set": !s.token.is_empty(),
        "login": if own && !s.email.is_empty() { json!({"email": s.email, "password": s.password}) } else { Value::Null },
        "templates": labelstudio::templates(labels),
        "projects": projects,
    })
}

fn project_of(req: &Request) -> work::Done<i64> {
    req.param("project")
        .trim()
        .parse()
        .map_err(|_| Failure::bad("a project is OpenRefine's project number"))
}

fn publish(api: &Api, slug: &str, out: &Value) {
    let ev = json!({"type": "dataset", "dataset": slug, "what": "refined",
                    "version": out.pointer("/version/version")});
    api.publish(&fusion_resources::model::py_of_json(&ev));
}

#[cfg(test)]
mod browser_urls {
    use super::{Request, browser_url, request_host};

    fn to(host: &str) -> Request {
        Request {
            headers: vec![("host".into(), host.into())],
            ..Request::default()
        }
    }

    #[test]
    fn label_studio_opens_on_the_host_name_fusion_was_opened_on() {
        let ls = "http://127.0.0.1:8099/projects/3/data";
        assert_eq!(request_host(&to("127.0.0.1:8765")), "127.0.0.1");
        assert_eq!(request_host(&to("[::1]:8765")), "::1");
        assert_eq!(browser_url(ls, &to("127.0.0.1:8765")), ls);
        assert_eq!(
            browser_url(ls, &to("localhost:8765")),
            "http://localhost:8099/projects/3/data"
        );
        // another computer (a tunnel, the mesh) can't reach it either way: left as it is
        assert_eq!(browser_url(ls, &to("fusion.example.org")), ls);
    }
}
