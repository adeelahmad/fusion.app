//! The `/api/flows…` routes (research/fusion-plan-2026-12-02.md §10), behind the API's guard as every route is: listed
//! in rust/app's rust-anything.json (so wired, and known for 405s) and answered by [`route`], which the app adds with
//! `fusion_reads::api::add_handler`. They work over the process's runner (`fusion_flow::runner()`), the flow files
//! ([`crate::files`]) and flows.json ([`crate::settings`]). Errors are the API's: ValueError 400, PermissionError 403
//! (a built-in flow is read-only), LookupError 404; a flow with problems is 400 with `problems` (each `{at, code,
//! message}`); a run in the wrong state 409; no runner 503.
//!
//! - `GET /api/flows`: the built-in flow (with the watcher's numbers), then the user's files, each with its problems
//!   and its last run.
//! - `GET /api/flows/{id}` (`?version=N`: an earlier one), `PUT` (the whole flow: validated, the file before it kept in
//!   the history, numbered one past it, taken by the runner), `PATCH` (`enabled`, `title`), `DELETE` (into the
//!   history); `POST /api/flows/{id}/clone` (`{id?, title?}`: an editable copy, off); `POST /api/flows/{id}/runs`
//!   (`{scope: {by: all | collection (id) | search (q) | ids (ids: x<id>, m<id>)}, dry_run, priority, backfill, limit,
//!   params: {node: {setting: value}} for this run only}`).
//! - `GET /api/flows/steps`, `/types`, `POST /api/flows/validate`, `GET|PUT /api/flows/settings` (PUT: the engine's
//!   limits taken at once by a running engine).
//! - `GET /api/flows/engine`: the workflow engine's status (on, its limits, what it's doing now, the runs not
//!   finished, those waiting for a place), the System page's card.
//! - `GET /api/flows/runs` (`flow`, `limit`), `/runs/{run}` (with the flow as it started), `/runs/{run}/items`
//!   (`node`, `state`, `resource` (x<id>: one resource's path), `after`, `limit`: keyset by id), `/runs/{run}/items/{item}`
//!   (what it was given and put out), `/runs/{run}/events` (`after`, `limit`); `POST
//!   /api/flows/runs/{run}/pause|resume|cancel|retry` (retry: `{node?, states?, ids?}`), `POST
//!   /api/flows/runs/{run}/items/{item}/approve` (`{ok}`), `POST /api/flows/runs/{run}/items/{item}/replay` (that step
//!   and the ones after it run again for its resource, past the memo; 409 while the resource is still going through).

use std::path::Path;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_flow::{
    Flow, FlowError, ItemFilter, ItemState, PortType, Problem, RunId, RunOptions, Runner, Scope,
};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{self, Ref, py_of_json};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::builtin;
use crate::files::FlowFiles;
use crate::settings;

pub const ROUTES: [&str; 24] = [
    "GET /api/flows",
    "GET /api/flows/steps",
    "GET /api/flows/types",
    "POST /api/flows/validate",
    "GET /api/flows/settings",
    "PUT /api/flows/settings",
    "GET /api/flows/engine",
    "GET /api/flows/runs",
    "GET /api/flows/runs/{run}",
    "GET /api/flows/runs/{run}/items",
    "GET /api/flows/runs/{run}/events",
    "POST /api/flows/runs/{run}/pause",
    "POST /api/flows/runs/{run}/resume",
    "POST /api/flows/runs/{run}/cancel",
    "POST /api/flows/runs/{run}/retry",
    "POST /api/flows/runs/{run}/items/{item}/approve",
    "GET /api/flows/runs/{run}/items/{item}",
    "POST /api/flows/runs/{run}/items/{item}/replay",
    "GET /api/flows/{id}",
    "PUT /api/flows/{id}",
    "PATCH /api/flows/{id}",
    "DELETE /api/flows/{id}",
    "POST /api/flows/{id}/runs",
    "POST /api/flows/{id}/clone",
];

/// What the routes say when no runner runs in this process.
pub const NOT_RUNNING: &str = "the flow runner isn't running here (flows.json has \"enabled\": false, another Fusion \
                               uses this home's flows.db, or the app runs beside the Python original)";

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn value_error(message: impl Into<String>) -> PyError {
    PyError::new("ValueError", message)
}

fn lookup_error(message: impl Into<String>) -> PyError {
    PyError::new("LookupError", message)
}

fn ok(v: Value) -> Reply {
    Reply::ok(py_of_json(&v))
}

fn with_status(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: py_of_json(&v),
    }
}

/// A flow with problems: 400, its problems listed.
fn problems(message: &str, ps: &[Problem]) -> Reply {
    with_status(400, json!({"error": message, "problems": ps}))
}

fn flow_error(e: FlowError) -> Result<Reply> {
    match e {
        FlowError::NoSuchRun(_) | FlowError::NoSuchItem(_) | FlowError::NoSuchFlow(_) => {
            Err(lookup_error(e.to_string()))
        }
        FlowError::State(why) => Ok(fusion_reads::api::fail(&why, 409)),
        FlowError::Stopped => Ok(fusion_reads::api::fail(&e.to_string(), 503)),
        FlowError::Db(_) => Err(PyError::new("RuntimeError", e.to_string())),
    }
}

/// The request's JSON body (an empty body is `{}`).
fn body(req: &Request) -> Result<Value> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| value_error(format!("the body isn't JSON: {e}")))
}

fn object(req: &Request) -> Result<Map<String, Value>> {
    match body(req)? {
        Value::Object(m) => Ok(m),
        _ => Err(value_error("the body is a JSON object")),
    }
}

fn limit(req: &Request, default: i64, most: i64) -> Result<usize> {
    Ok(req.int_query("limit", default)?.clamp(1, most) as usize)
}

fn to_value<T: serde::Serialize>(x: &T) -> Value {
    serde_json::to_value(x).unwrap_or(Value::Null)
}

fn flow_value(f: &Flow) -> Value {
    serde_json::from_str(&f.to_json()).unwrap_or(Value::Null)
}

fn read_only(id: &str) -> PyError {
    PyError::new(
        "PermissionError",
        format!(
            "'{id}' is built in and read-only: clone it (POST /api/flows/{id}/clone) and change the copy"
        ),
    )
}

fn reserved(id: &str) -> Option<PyError> {
    if builtin::is_builtin(id) {
        return Some(read_only(id));
    }
    builtin::RESERVED.contains(&id).then(|| {
        value_error(format!(
            "'{id}' can't be a flow's id (the API uses the word)"
        ))
    })
}

/// The watcher's numbers through the runner's host (None: no app here).
fn watching(runner: &Runner) -> Option<Value> {
    crate::app_of(runner.env()).and_then(|a| (a.watching)())
}

/// A flow as listed: what it is, where it comes from, its problems, its last run.
fn summary(
    f: &Flow,
    source: &str,
    runner: Option<&Runner>,
    runs: &[fusion_flow::RunInfo],
) -> Value {
    let problems: Vec<Problem> = runner.map(|r| r.validate(f)).unwrap_or_default();
    let last = runs.iter().find(|r| r.flow == f.id).map(|r| {
        json!({"id": r.id, "state": r.state, "trigger": r.trigger, "created": r.created, "finished": r.finished})
    });
    let triggers: Vec<String> = f.triggers.iter().map(ToString::to_string).collect();
    json!({
        "id": f.id, "title": f.title, "version": f.version, "enabled": f.enabled, "triggers": triggers,
        "takes": to_value(&f.takes), "nodes": f.nodes.len(), "edges": f.edges.len(),
        "builtin": builtin::is_builtin(&f.id), "read_only": builtin::is_builtin(&f.id),
        "runs_by": builtin::runs_by(&f.id), "source": source,
        "loaded": runner.is_some_and(|r| r.flow(&f.id).is_some()),
        "problems": problems, "last_run": last,
    })
}

fn list(home: &Path, runner: Option<&Runner>) -> Result<Reply> {
    let runs = runner.and_then(|r| r.runs(500).ok()).unwrap_or_default();
    let mut out = Vec::new();
    for f in builtin::flows()
        .map_err(|ps| PyError::new("RuntimeError", format!("the built-in flow: {ps:?}")))?
    {
        let mut s = summary(&f, "builtin", runner, &runs);
        if let Some(o) = s.as_object_mut()
            && builtin::runs_by(&f.id).is_some()
        {
            o.insert(
                "live".into(),
                builtin::live(runner.and_then(watching).as_ref()),
            );
        }
        out.push(s);
    }
    for l in FlowFiles::for_home(home).list() {
        out.push(match &l.flow {
            Ok(f) => {
                let mut s = summary(f, "file", runner, &runs);
                if let Some(o) = s.as_object_mut() {
                    o.insert("path".into(), json!(l.path.to_string_lossy()));
                }
                s
            }
            Err(ps) => json!({"id": l.id, "source": "file", "path": l.path.to_string_lossy(), "broken": true,
                              "problems": ps, "loaded": false}),
        });
    }
    Ok(ok(json!({"flows": out, "runner": runner.is_some()})))
}

/// A flow by id: the built-in one, or the user's file (or an earlier version of it).
fn find(files: &FlowFiles, id: &str, version: Option<u32>) -> Result<Flow> {
    if builtin::is_builtin(id) {
        let flows = builtin::flows()
            .map_err(|ps| PyError::new("RuntimeError", format!("the built-in flow: {ps:?}")))?;
        return flows
            .into_iter()
            .find(|f| f.id == id)
            .ok_or_else(|| lookup_error(format!("no flow '{id}'")));
    }
    let got = match version {
        Some(v) => files.version(id, v).or_else(|| {
            files
                .read(id)
                .filter(|f| f.as_ref().is_ok_and(|f| f.version == v))
        }),
        None => files.read(id),
    };
    match got {
        Some(Ok(f)) => Ok(f),
        Some(Err(ps)) => Err(value_error(format!(
            "the flow '{id}' doesn't read: {}",
            ps.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ))),
        None => Err(lookup_error(match version {
            Some(v) => format!("no version {v} of the flow '{id}'"),
            None => format!("no flow '{id}'"),
        })),
    }
}

fn one(home: &Path, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    let files = FlowFiles::for_home(home);
    let version = match req.q_given("version") {
        Some(v) => Some(
            v.trim()
                .parse::<u32>()
                .map_err(|_| value_error("version: a whole number"))?,
        ),
        None => None,
    };
    let f = find(&files, id, version)?;
    let runs: Vec<Value> = runner
        .runs(500)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.flow == f.id)
        .take(20)
        .map(|r| to_value(&r))
        .collect();
    let builtin = builtin::is_builtin(id);
    let mut out = json!({
        "flow": flow_value(&f), "builtin": builtin, "read_only": builtin, "runs_by": builtin::runs_by(id),
        "source": if builtin { "builtin" } else { "file" },
        "history": if builtin { json!([]) } else { to_value(&files.history(id)) },
        "problems": runner.validate(&f), "runs": runs,
    });
    if let Some(o) = out.as_object_mut() {
        if builtin::runs_by(id).is_some() {
            o.insert("live".into(), builtin::live(watching(runner).as_ref()));
        } else if !builtin {
            o.insert("path".into(), json!(files.path(id).to_string_lossy()));
        }
    }
    Ok(ok(out))
}

/// The flow a PUT gives: its id the route's (given or not), format 1 when it doesn't say.
fn given_flow(id: &str, req: &Request) -> Result<std::result::Result<Flow, Vec<Problem>>> {
    let mut m = object(req)?;
    match m.get("id") {
        None | Some(Value::Null) => {
            m.insert("id".into(), json!(id));
        }
        Some(Value::String(s)) if s == id => {}
        Some(other) => {
            return Err(value_error(format!(
                "the flow's id is {other}, the address's '{id}': they must be the same"
            )));
        }
    }
    m.entry("format").or_insert(json!(fusion_flow::FORMAT));
    Ok(Flow::from_json(&Value::Object(m).to_string()))
}

/// A flow saved to its file and taken by the runner (refused, unsaved, when it has problems).
fn save(home: &Path, runner: &Runner, f: &Flow) -> Result<Reply> {
    let ps = runner.validate(f);
    if !ps.is_empty() {
        return Ok(problems("the flow has problems; it wasn't saved", &ps));
    }
    let saved = FlowFiles::for_home(home)
        .save(f)
        .map_err(|e| PyError::new("OSError", e))?;
    if let Err(ps) = runner.put_flow(saved.clone()) {
        return Ok(problems(
            "the flow was saved, but the runner didn't take it",
            &ps,
        ));
    }
    Ok(ok(json!({"flow": flow_value(&saved), "saved": true})))
}

fn put(home: &Path, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    if let Some(e) = reserved(id) {
        return Err(e);
    }
    match given_flow(id, req)? {
        Ok(f) => save(home, runner, &f),
        Err(ps) => Ok(problems("the flow doesn't read", &ps)),
    }
}

fn patch(home: &Path, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    if let Some(e) = reserved(id) {
        return Err(e);
    }
    let changes = object(req)?;
    let files = FlowFiles::for_home(home);
    let mut f = find(&files, id, None)?;
    for (k, v) in &changes {
        match (k.as_str(), v) {
            ("enabled", Value::Bool(b)) => f.enabled = *b,
            ("title", Value::String(t)) => f.title = t.clone(),
            ("enabled" | "title", _) => {
                return Err(value_error(format!(
                    "{k}: {}",
                    if k == "enabled" {
                        "true or false"
                    } else {
                        "text"
                    }
                )));
            }
            _ => {
                return Err(value_error(format!(
                    "PATCH changes enabled and title; PUT the whole flow to change {k}"
                )));
            }
        }
    }
    save(home, runner, &f)
}

fn delete(home: &Path, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    if let Some(e) = reserved(id) {
        return Err(e);
    }
    if !FlowFiles::for_home(home)
        .remove(id)
        .map_err(|e| PyError::new("OSError", e))?
    {
        return Err(lookup_error(format!("no flow '{id}'")));
    }
    let was_running = runner.remove_flow(id);
    Ok(ok(json!({"ok": true, "id": id, "unloaded": was_running})))
}

fn clone_flow(home: &Path, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    let files = FlowFiles::for_home(home);
    let src = find(&files, id, None)?;
    let given = object(req)?;
    let new_id = match given.get("id") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        Some(Value::Null) | None => {
            let base = format!("{id}-copy");
            let mut n = 1;
            let mut name = base.clone();
            while files.path(&name).exists() {
                n += 1;
                name = format!("{base}-{n}");
            }
            name
        }
        Some(_) => return Err(value_error("id: the copy's id, as text")),
    };
    if let Some(e) = reserved(&new_id) {
        return Err(e);
    }
    if files.path(&new_id).exists() {
        return Ok(fusion_reads::api::fail(
            &format!("there's a flow '{new_id}' already"),
            409,
        ));
    }
    let mut f = src.clone();
    f.id = new_id;
    f.version = 1;
    f.enabled = false;
    f.title = match given.get("title") {
        Some(Value::String(t)) if !t.trim().is_empty() => t.trim().to_string(),
        _ => format!(
            "{} (copy)",
            if src.title.is_empty() {
                &src.id
            } else {
                &src.title
            }
        ),
    };
    save(home, runner, &f)
}

/// A scope as the API takes it: `{by: all}`, `{by: collection, id}` (an id or a name), `{by: search, q}`, `{by: ids,
/// ids: [x<id>, m<id>, ...]}` (recordings get their link row now).
pub(crate) fn scope_of(api: &Arc<Api>, v: Option<&Value>) -> Result<Scope> {
    let usage = "scope: {\"by\": \"all\"}, {\"by\": \"collection\", \"id\": ...}, {\"by\": \"search\", \"q\": ...}, \
                 {\"by\": \"ids\", \"ids\": [\"m3\", \"x12\"]} or {\"by\": \"none\"} (no resource)";
    let Some(Value::Object(m)) = v else {
        return Err(value_error(usage));
    };
    match m.get("by").and_then(Value::as_str) {
        Some("all") => Ok(Scope::All),
        // no resource (ADR-113): one item, with what the run is handed as its input
        Some("none") => Ok(Scope::None),
        Some("collection") => {
            let which = match m.get("id") {
                Some(Value::Number(n)) => Py::Str(n.to_string()),
                Some(Value::String(s)) if !s.trim().is_empty() => Py::Str(s.clone()),
                _ => return Err(value_error("scope: a collection's id or name")),
            };
            let st = api.store()?;
            Ok(Scope::Collection {
                id: fusion_reads::collect::resolve(&st, &which)?,
            })
        }
        Some("search") => match m.get("q").and_then(Value::as_str).map(str::trim) {
            Some(q) if !q.is_empty() => Ok(Scope::Search { q: q.to_string() }),
            _ => Err(value_error("scope: the search's words (q)")),
        },
        Some("ids") => {
            let refs = m
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| value_error(usage))?;
            if refs.is_empty() {
                return Err(value_error("scope: no resources given (ids)"));
            }
            let st = api.store()?;
            let mut ids = Vec::with_capacity(refs.len());
            for r in refs {
                let id = match Ref::of_py(&py_of_json(r))? {
                    Ref::Media(m) => model::for_media(&st, m)?,
                    Ref::Resource(x) => {
                        let here = fusion_resources::schema::here(&st)?;
                        let found = here.present()
                            && fusion_reads::db::one(
                                &st,
                                "SELECT 1 FROM resources WHERE id = ?",
                                &[Py::Int(x.into())],
                            )?
                            .is_some();
                        if !found {
                            return Err(lookup_error(format!("no resource x{x}")));
                        }
                        x
                    }
                };
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok(Scope::Ids { ids })
        }
        _ => Err(value_error(usage)),
    }
}

fn start(api: &Arc<Api>, runner: &Runner, req: &Request) -> Result<Reply> {
    let id = req.param("id");
    let b = object(req)?;
    if runner.flow(id).is_none() {
        let known = FlowFiles::for_home(&fusion_reads::api::home(api))
            .read(id)
            .is_some()
            || builtin::is_builtin(id);
        return Err(if known {
            value_error(format!(
                "the flow '{id}' has problems: the runner hasn't taken it (GET /api/flows/{id})"
            ))
        } else {
            lookup_error(format!("no flow '{id}'"))
        });
    }
    let scope = scope_of(api, b.get("scope"))?;
    if b.get("dry_run").and_then(Value::as_bool) == Some(true) {
        let most = match b.get("limit") {
            None | Some(Value::Null) => 1000,
            Some(v) => v
                .as_u64()
                .ok_or_else(|| value_error("limit: a whole number"))?
                .clamp(1, 100_000) as usize,
        };
        return match runner.plan(id, &scope, most) {
            Ok(p) => Ok(ok(json!({"dry_run": true, "preview": to_value(&p)}))),
            Err(ps) => Ok(problems("the dry run couldn't be made", &ps)),
        };
    }
    if b.get("backfill").and_then(Value::as_bool) != Some(true) {
        fusion_reads::rest::asked();
    }
    let opts = RunOptions {
        priority: match b.get("priority") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_i64()
                    .ok_or_else(|| value_error("priority: a whole number"))?,
            ),
        },
        backfill: b.get("backfill").and_then(Value::as_bool).unwrap_or(false),
        // the run dialog's toggles (P16): nodes switched off for this run only
        off: match b.get("off") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| value_error("off: the ids of the nodes to switch off"))
                })
                .collect::<Result<Vec<String>>>()?,
            Some(_) => return Err(value_error("off: a list of node ids")),
        },
        nested: false,
        hook: None,
        // what the flow's Loop input nodes put out for this run (`{"value": ..., "index": n}`; a bare value is the
        // value), as a loop hands its body
        input: match b.get("input") {
            None | Some(Value::Null) => None,
            Some(Value::Object(m)) if m.contains_key("value") || m.contains_key("index") => {
                Some(Value::Object(m.clone()))
            }
            Some(v) => Some(json!({"value": v})),
        },
        // the choices made in a page's own dialog (Make on a recording's page): `{node id: {setting: value}}`
        params: match b.get("params") {
            None | Some(Value::Null) => Default::default(),
            Some(Value::Object(m)) => m.clone().into_iter().collect(),
            Some(_) => {
                return Err(value_error(
                    "params: an object of settings by node id, for this run only",
                ));
            }
        },
    };
    match runner.start_run(id, scope, opts) {
        Ok(run) => {
            let info = runner.run_info(&run).ok().map(|i| to_value(&i));
            Ok(ok(json!({"run": run.as_str(), "info": info})))
        }
        Err(ps) => Ok(problems("the run couldn't start", &ps)),
    }
}

fn runs(runner: &Runner, req: &Request) -> Result<Reply> {
    let most = limit(req, 50, 500)?;
    let flow = req.q_given("flow").map(str::to_string);
    let state = req.q_given("state").map(str::to_string);
    let list: Vec<Value> = runner
        .runs(if flow.is_some() || state.is_some() {
            2000
        } else {
            most
        })
        .map_err(|e| PyError::new("RuntimeError", e.to_string()))?
        .into_iter()
        .filter(|r| {
            flow.as_ref().is_none_or(|f| &r.flow == f)
                && state.as_ref().is_none_or(|s| &r.state == s)
        })
        .take(most)
        .map(|r| to_value(&r))
        .collect();
    Ok(ok(json!({"runs": list})))
}

fn states(text: Option<&str>) -> Result<Vec<ItemState>> {
    let mut out = Vec::new();
    for w in text
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
    {
        out.push(ItemState::parse(w).ok_or_else(|| {
            value_error(format!(
                "state: one of {}, not {w:?}",
                ItemState::ALL
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?);
    }
    Ok(out)
}

fn run_answer(runner: &Runner, route: &str, req: &Request) -> Result<Reply> {
    let run = RunId(req.param("run").to_string());
    match route {
        "GET /api/flows/runs/{run}" => {
            let info = match runner.run_info(&run) {
                Ok(i) => i,
                Err(e) => return flow_error(e),
            };
            let def = runner.run_definition(&run).unwrap_or(Value::Null);
            Ok(ok(json!({"run": to_value(&info), "flow": def})))
        }
        "GET /api/flows/runs/{run}/items" => {
            let resource = match req.q_given("resource") {
                Some(r) => Some(
                    r.trim()
                        .trim_start_matches('x')
                        .parse::<i64>()
                        .map_err(|_| value_error("resource: a resource's id (x<id>)"))?,
                ),
                None => None,
            };
            let f = ItemFilter {
                node: req.q_given("node").map(str::to_string),
                states: states(req.q_given("state"))?,
                ids: Vec::new(),
                resource,
            };
            let after = match req.q_given("after") {
                Some(a) => Some(
                    a.trim()
                        .parse::<i64>()
                        .map_err(|_| value_error("after: an item's id"))?,
                ),
                None => None,
            };
            let most = limit(req, 100, 1000)?;
            if let Err(e) = runner.run_info(&run) {
                return flow_error(e);
            }
            match runner.items(&run, &f, after, most) {
                Ok(items) => {
                    let next = (items.len() == most)
                        .then(|| items.last().map(|i| i.id))
                        .flatten();
                    Ok(ok(json!({"items": to_value(&items), "next": next})))
                }
                Err(e) => flow_error(e),
            }
        }
        "GET /api/flows/runs/{run}/events" => {
            let after = req.int_query("after", 0)?;
            let most = limit(req, 200, 1000)?;
            if let Err(e) = runner.run_info(&run) {
                return flow_error(e);
            }
            match runner.events(&run, after, most) {
                Ok(ev) => Ok(ok(json!({"events": to_value(&ev)}))),
                Err(e) => flow_error(e),
            }
        }
        "POST /api/flows/runs/{run}/pause"
        | "POST /api/flows/runs/{run}/resume"
        | "POST /api/flows/runs/{run}/cancel" => {
            let done = match route.rsplit('/').next() {
                Some("pause") => runner.pause(&run),
                Some("resume") => runner.resume(&run),
                _ => runner.cancel(&run),
            };
            if let Err(e) = done {
                return flow_error(e);
            }
            if route.ends_with("/pause") {
                fusion_reads::rest::settle(); // (its models don't stay in memory for it)
            }
            let info = runner.run_info(&run).ok().map(|i| to_value(&i));
            Ok(ok(json!({"ok": true, "run": info})))
        }
        "POST /api/flows/runs/{run}/retry" => {
            let b = object(req)?;
            let f = ItemFilter {
                node: b.get("node").and_then(Value::as_str).map(str::to_string),
                states: match b.get("states") {
                    Some(Value::Array(a)) => states(Some(
                        &a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","),
                    ))?,
                    Some(Value::String(s)) => states(Some(s))?,
                    _ => Vec::new(),
                },
                ids: b
                    .get("ids")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default(),
                resource: None,
            };
            match runner.retry(&run, f) {
                Ok(n) => {
                    let info = runner.run_info(&run).ok().map(|i| to_value(&i));
                    Ok(ok(json!({"retried": n, "run": info})))
                }
                Err(e) => flow_error(e),
            }
        }
        "POST /api/flows/runs/{run}/items/{item}/approve" => {
            let item = req.int_param("item")?;
            let b = object(req)?;
            let yes = match b.get("ok") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(v)) => *v,
                Some(_) => return Err(value_error("ok: true (run it) or false (cancel it)")),
            };
            let f = ItemFilter {
                ids: vec![item],
                ..ItemFilter::default()
            };
            match runner.items(&run, &f, None, 1) {
                Ok(found) if found.is_empty() => {
                    return Err(lookup_error(format!("no item {item} in run '{run}'")));
                }
                Ok(_) => {}
                Err(e) => return flow_error(e),
            }
            match runner.approve(item, yes) {
                Ok(()) => Ok(ok(json!({"ok": true, "item": item, "approved": yes}))),
                Err(e) => flow_error(e),
            }
        }
        "GET /api/flows/runs/{run}/items/{item}" => {
            let item = req.int_param("item")?;
            match runner.item_values(&run, item) {
                Ok(v) => Ok(ok(v)),
                Err(e) => flow_error(e),
            }
        }
        "POST /api/flows/runs/{run}/items/{item}/replay" => {
            let item = req.int_param("item")?;
            match runner.replay(&run, item) {
                Ok(new) => {
                    let info = runner.run_info(&run).ok().map(|i| to_value(&i));
                    Ok(ok(json!({"item": new, "run": info})))
                }
                Err(e) => flow_error(e),
            }
        }
        _ => Err(lookup_error(format!("no route {route}"))),
    }
}

/// The workflow engine's status: on or not (and why not), its limits, what it's doing now, the runs not finished.
fn engine(home: &Path, runner: Option<&Runner>) -> Result<Value> {
    let set = settings::load(home);
    let Some(r) = runner else {
        return Ok(json!({
            "running": false, "enabled": set.enabled, "limits": set.limits(),
            "note": if set.enabled { NOT_RUNNING } else { "the flow engine is off (Flows › Engine settings)" },
        }));
    };
    let view = r.view();
    let active: Vec<Value> = r
        .runs(200)
        .map_err(|e| value_error(e.to_string()))?
        .into_iter()
        .filter(|i| fusion_flow::RunPhase::parse(&i.state).is_some_and(fusion_flow::RunPhase::is_active))
        .map(|i| {
            let waiting = view.runs_waiting.contains(&i.id);
            json!({"id": i.id, "flow": i.flow, "state": i.state, "trigger": i.trigger, "priority": i.priority,
                   "counts": i.counts, "created": i.created, "waiting": waiting})
        })
        .collect();
    Ok(json!({
        "running": true, "enabled": set.enabled, "limits": r.limits(), "now": view, "runs": active,
    }))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    let runner = fusion_flow::runner();
    // what works without a runner: the settings, the port types, the list of flows
    match route {
        "GET /api/flows/settings" => {
            return Ok(ok(json!({
                "settings": to_value(&settings::load(&home)),
                "file": home.join(settings::FILE).to_string_lossy(),
                "running": runner.is_some(),
                "live": settings::LIVE,
                "note": "the engine's limits (live) apply at once; the rest when Fusion starts again",
            })));
        }
        "PUT /api/flows/settings" => {
            let changes = object(req)?;
            let now = settings::save(&home, &changes).map_err(value_error)?;
            // the limits apply at once; the rest when the engine starts again
            if let Some(r) = &runner {
                r.set_limits(now.limits())
                    .map_err(|bad| value_error(bad.join("; ")))?;
            }
            let restart = changes
                .keys()
                .any(|k| !settings::LIVE.contains(&k.as_str()));
            return Ok(ok(
                json!({"settings": to_value(&now), "running": runner.is_some(), "restart": restart}),
            ));
        }
        "GET /api/flows/engine" => return Ok(ok(engine(&home, runner.as_deref())?)),
        "GET /api/flows/types" => return Ok(ok(PortType::table())),
        "GET /api/flows" => return list(&home, runner.as_deref()),
        _ => {}
    }
    let Some(runner) = runner else {
        return Ok(fusion_reads::api::fail(NOT_RUNNING, 503));
    };
    match route {
        "GET /api/flows/steps" => Ok(ok(runner.describe_steps())),
        "POST /api/flows/validate" => {
            let v = body(req)?;
            let ps = match Flow::from_json(&v.to_string()) {
                Ok(f) => runner.validate(&f),
                Err(ps) => ps,
            };
            Ok(ok(json!({"ok": ps.is_empty(), "problems": ps})))
        }
        "GET /api/flows/{id}" => one(&home, &runner, req),
        "PUT /api/flows/{id}" => put(&home, &runner, req),
        "PATCH /api/flows/{id}" => patch(&home, &runner, req),
        "DELETE /api/flows/{id}" => delete(&home, &runner, req),
        "POST /api/flows/{id}/clone" => clone_flow(&home, &runner, req),
        "POST /api/flows/{id}/runs" => start(api, &runner, req),
        "GET /api/flows/runs" => runs(&runner, req),
        _ => run_answer(&runner, route, req),
    }
}
