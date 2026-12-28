//! Namespaces' routes (ADR-076): `/api/namespaces`, the switcher's list, and making, renaming, ordering,
//! switching to, deleting and bringing back a namespace. Switching writes the list's `active` and restarts the
//! API on the other namespace's home (the page reloads); nothing else in this process changes its home.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use fusion_config::Env;
use fusion_config::namespaces::{self as ns, Registry};
use serde_json::{Value, json};

use crate::guard::{Guard, fail};
use crate::original::Original;

#[derive(Clone)]
pub struct NsState {
    env: Env,
    guard: Guard,
}

/// One change to the list at a time (load, change, save).
static EDIT: Mutex<()> = Mutex::new(());

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

fn ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

fn answer(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => ok(v),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

/// The install's top home, for `env`.
pub fn root(env: &Env) -> PathBuf {
    PathBuf::from(fusion_config::brand::root_home(env).to_string())
}

/// The namespace this process works in.
pub fn open_now(env: &Env) -> String {
    ns::current(env, &root(env))
}

/// How many recordings and files a namespace's catalogue holds (0 when it has none yet: nothing is made).
pub fn count(home: &Path) -> i64 {
    let db = home.join("pytts.db");
    if !db.is_file() {
        return 0;
    }
    fusion_ask::recordings::Recordings::open(&db.to_string_lossy())
        .and_then(|r| r.count())
        .unwrap_or(0)
}

/// The list as the switcher, the CLI and MCP show it: each namespace with whether it's open in this process, the
/// one the next start opens, its place (1-9 are its keys) and, with `counts`, how much its catalogue holds.
pub fn listing(env: &Env, counts: bool) -> Result<Value, String> {
    let root = root(env);
    let reg = Registry::load(&root)?;
    let open = ns::current(env, &root);
    let spaces: Vec<Value> = reg
        .spaces()
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut v = s.to_json();
            v["index"] = json!(i + 1);
            v["open"] = json!(s.id == open);
            v["active"] = json!(s.id == reg.active);
            if counts {
                v["recordings"] = json!(count(&reg.home_of(&s.id)));
            }
            v
        })
        .collect();
    let trash: Vec<Value> = reg.trash().iter().map(|t| t.space.to_json()).collect();
    Ok(json!({"open": open, "active": reg.active, "spaces": spaces, "trash": trash}))
}

fn edit<T>(env: &Env, f: impl FnOnce(&mut Registry) -> Result<T, String>) -> Result<T, String> {
    let _one = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let mut reg = Registry::load(&root(env))?;
    let out = f(&mut reg)?;
    reg.save()?;
    Ok(out)
}

/// The API starts again (on the namespace the list now says), after this answer has gone.
pub fn restart_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(400));
        fusion_server::ask_restart();
    });
}

/// The settings that belong to the install rather than a namespace: where the API and the web app listen, and
/// the mesh node's port, and the speech models that suit this computer and how they're used (ADR-145). A new namespace
/// starts with the main namespace's.
pub const INSTALL_SETTINGS: &[&str] = &[
    "web_host",
    "web_port",
    "api_host",
    "api_port",
    "api_socket",
    "node_enabled",
    "node_host",
    "node_port",
    "model",
    "language",
    "language_probe_seconds",
    "workers",
];

/// Write `home`'s config.yml with the main namespace's [`INSTALL_SETTINGS`] that aren't their defaults (nothing
/// when there's a config.yml already, or nothing differs).
fn carry_settings(env: &Env, top: &Path, home: &Path) -> Result<(), String> {
    let file = home.join("config.yml");
    if file.exists() {
        return Ok(());
    }
    let main = ns::env_for(env, top, ns::DEFAULT);
    let paths = fusion_config::settings::Paths::from_env(&main);
    let (cfg, _) = fusion_config::settings::load(
        &pycompat::Py::Dict(pycompat::Dict::new()),
        None,
        &paths,
        &main,
    )
    .map_err(|e| format!("the main namespace's settings: {}", e.message))?;
    let defaults = fusion_config::Settings::defaults(&paths);
    let mut picked = pycompat::Dict::new();
    for k in INSTALL_SETTINGS {
        let v = cfg.get(k);
        if v != defaults.get(k) {
            picked.insert(pycompat::Py::Str((*k).into()), v.clone());
        }
    }
    // Fusion's own free AI stays the one shown; a paid provider isn't carried, since its key isn't either
    if cfg.get("ai_provider").str_value() == Some("fusion") {
        picked.insert(
            pycompat::Py::Str("ai_provider".into()),
            cfg.get("ai_provider").clone(),
        );
    }
    let limit = fusion_config::memory::load(&paths);
    if limit.limit_mb > 0 {
        let own = fusion_config::settings::Paths {
            home: fusion_config::path::PurePath::new(&home.to_string_lossy()),
            root: paths.root.clone(),
        };
        fusion_config::memory::save(&own, limit)
            .map_err(|e| format!("the memory limit: {}", e.message))?;
    }
    if picked.0.is_empty() {
        return Ok(());
    }
    let text = pycompat::safe_dump(&pycompat::Py::Dict(picked), Default::default());
    std::fs::write(&file, text).map_err(|e| format!("could not write {}: {e}", file.display()))
}

/// Make a namespace; with `switch`, open it too.
pub fn create(env: &Env, name: &str, color: &str, switch: bool) -> Result<Value, String> {
    let top = root(env);
    let s = edit(env, |r| {
        let s = r.create(name, color)?;
        if let Err(e) = carry_settings(env, &top, &r.home_of(&s.id)) {
            fusion_reads::logs::info(&format!("namespaces: {e}"));
        }
        if switch {
            r.set_active(&s.id)?;
        }
        Ok(s)
    })?;
    Ok(json!({"space": s.to_json(), "restarting": switch}))
}

/// Make `id` the namespace the next start opens (said by id or name).
pub fn choose(env: &Env, want: &str) -> Result<String, String> {
    edit(env, |r| {
        let id = r
            .find(want)
            .map(|s| s.id.clone())
            .ok_or_else(|| format!("there's no namespace {want}"))?;
        r.set_active(&id)?;
        Ok(id)
    })
}

pub fn router(env: &Env, host: &str) -> Router<Original> {
    let state = NsState {
        env: env.clone(),
        guard: Guard::new(
            host,
            Path::new(
                &fusion_config::settings::Paths::from_env(env)
                    .home
                    .to_string(),
            ),
        ),
    };
    Router::new()
        .route("/api/namespaces", get(list).post(make).fallback(other))
        .route("/api/namespaces/order", put(order).fallback(other))
        .route(
            "/api/namespaces/{id}",
            axum::routing::patch(change).delete(remove).fallback(other),
        )
        .route("/api/namespaces/{id}/use", post(switch_to).fallback(other))
        .route(
            "/api/namespaces/{id}/restore",
            post(restore).fallback(other),
        )
        .with_state(state)
}

async fn other(req: axum::extract::Request) -> Response {
    crate::original::missing(&req)
}

fn body(b: &Bytes) -> Option<Value> {
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => Some(v),
        _ => None,
    }
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

async fn list(State(s): State<NsState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    let env = s.env.clone();
    answer(
        tokio::task::spawn_blocking(move || listing(&env, true))
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
    )
}

async fn make(State(s): State<NsState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let Some(v) = body(&b) else {
        return fail(StatusCode::BAD_REQUEST, "expected a JSON object");
    };
    let switch = v.get("switch").and_then(Value::as_bool).unwrap_or(false);
    let made = create(&s.env, text(&v, "name"), text(&v, "color"), switch);
    if switch && made.is_ok() {
        restart_soon();
    }
    answer(made)
}

async fn order(State(s): State<NsState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let Some(v) = body(&b) else {
        return fail(StatusCode::BAD_REQUEST, "expected a JSON object");
    };
    let ids: Vec<String> = v
        .get("order")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    answer(edit(&s.env, |r| r.reorder(&ids)).and_then(|()| listing(&s.env, true)))
}

async fn change(
    State(s): State<NsState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    let Some(v) = body(&b) else {
        return fail(StatusCode::BAD_REQUEST, "expected a JSON object");
    };
    answer(
        edit(&s.env, |r| {
            if let Some(name) = v.get("name").and_then(Value::as_str) {
                r.rename(&id, name)?;
            }
            if let Some(color) = v.get("color").and_then(Value::as_str) {
                r.set_color(&id, color)?;
            }
            r.get(&id)
                .map(ns::Space::to_json)
                .ok_or_else(|| format!("there's no namespace {id}"))
        })
        .map(|space| json!({"space": space})),
    )
}

async fn switch_to(
    State(s): State<NsState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    let open = open_now(&s.env);
    match choose(&s.env, &id) {
        Ok(id) if id == open => ok(json!({"open": id, "restarting": false})),
        Ok(id) => {
            restart_soon();
            ok(json!({"open": open, "next": id, "restarting": true}))
        }
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn remove(
    State(s): State<NsState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    let open = open_now(&s.env);
    answer(edit(&s.env, |r| r.delete(&id, &open)).map(
        |t| json!({"trashed": t.space.to_json(), "undo": format!("/api/namespaces/{id}/restore")}),
    ))
}

async fn restore(
    State(s): State<NsState>,
    UrlPath(id): UrlPath<String>,
    m: Method,
    h: HeaderMap,
) -> Response {
    guarded!(s, m, h);
    answer(edit(&s.env, |r| r.restore(&id)).map(|sp| json!({"space": sp.to_json()})))
}

/// Each other namespace's API (its catalogue, opened when first searched), kept for this process.
static OTHERS: Mutex<Vec<(String, std::sync::Arc<fusion_reads::api::Api>)>> =
    Mutex::new(Vec::new());

/// The API of namespace `id`: this process's own for the open one.
fn api_of(env: &Env, id: &str, open: &str) -> std::sync::Arc<fusion_reads::api::Api> {
    if id == open {
        let place = crate::place::get();
        return fusion_reads::api::shared(
            place.env.clone(),
            place.config.clone(),
            place.db.clone(),
        );
    }
    let mut others = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, a)) = others.iter().find(|(k, _)| k == id) {
        return a.clone();
    }
    let a = std::sync::Arc::new(fusion_reads::api::Api::new(
        ns::env_for(env, &root(env), id),
        None,
        None,
    ));
    others.push((id.to_string(), a.clone()));
    a
}

/// The search's parameters as the catalogue's search takes them (every value of a name, in a list).
fn params_of(query: &[(String, String)]) -> pycompat::Dict {
    let mut params = pycompat::Dict::new();
    for (k, _) in query {
        if params.get_str(k).is_some() {
            continue;
        }
        let all: Vec<pycompat::Py> = query
            .iter()
            .filter(|(n, _)| n == k)
            .map(|(_, v)| pycompat::Py::Str(v.clone()))
            .collect();
        params.insert(pycompat::Py::Str(k.clone()), pycompat::Py::List(all));
    }
    params
}

/// One namespace's search (the catalogue's own, as `GET /api/search` runs it).
fn search_in(env: &Env, id: &str, open: &str, query: &[(String, String)]) -> Result<Value, String> {
    let api = api_of(env, id, open);
    let st = api.store().map_err(|e| e.message)?;
    let mut q =
        fusion_reads::catalog::Query::from_params(&params_of(query)).map_err(|e| e.message)?;
    let res = fusion_reads::catalog::search(&st, &mut q, true, 3).map_err(|e| e.message)?;
    Ok(pycompat::to_json(&res))
}

fn with(query: &[(String, String)], k: &str, v: &str) -> Vec<(String, String)> {
    let mut q: Vec<(String, String)> = query.iter().filter(|(n, _)| n != k).cloned().collect();
    q.push((k.into(), v.into()));
    q
}

/// The search parameter that picks namespaces (`f.ns=work&f.ns=default`); none: the open one.
pub const NS_FILTER: &str = "f.ns";

/// `GET /api/search` across namespaces: None when there's one namespace (the search as it always was). Else the
/// search in the namespaces `f.ns` names (the open one when none), their results one after another in the
/// switcher's order (a row from a namespace other than the open one with its `namespace` and `namespace_name`), their totals and facet counts added up,
/// and a `ns` facet first: every namespace with how many match there.
pub fn search_across(env: &Env, query: &[(String, String)]) -> Result<Option<Value>, String> {
    let top = root(env);
    let reg = Registry::load(&top)?;
    if reg.spaces().len() < 2 {
        return Ok(None);
    }
    let open = ns::current(env, &top);
    let rest: Vec<(String, String)> = query
        .iter()
        .filter(|(k, _)| k != NS_FILTER)
        .cloned()
        .collect();
    let mut picked: Vec<String> = query
        .iter()
        .filter(|(k, _)| k == NS_FILTER)
        .filter_map(|(_, v)| reg.find(v).map(|s| s.id.clone()))
        .collect();
    let explicit = !picked.is_empty();
    if !explicit {
        picked.push(open.clone());
    }
    let num = |k: &str, d: usize| {
        query
            .iter()
            .find(|(n, _)| n == k)
            .and_then(|(_, v)| v.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(d)
    };
    let (page, per) = (num("page", 1), num("per", 20).min(500));
    let only_open = picked.len() == 1 && picked[0] == open;
    // the picked namespaces' first pages*per, to put one after another
    let deep = if only_open {
        rest.clone()
    } else {
        with(
            &with(&rest, "page", "1"),
            "per",
            &(page * per).min(1000).to_string(),
        )
    };
    let mut out: Option<Value> = None;
    let mut rows: Vec<Value> = Vec::new();
    let mut counts: Vec<(String, i64)> = Vec::new();
    for s in reg.spaces() {
        let chosen = picked.contains(&s.id);
        let res = if chosen {
            search_in(env, &s.id, &open, &deep)
        } else {
            // only its count, for the facet
            search_in(
                env,
                &s.id,
                &open,
                &with(&with(&rest, "page", "1"), "per", "1"),
            )
        };
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                fusion_reads::logs::info(&format!("namespaces: searching {}: {e}", s.id));
                continue;
            }
        };
        counts.push((s.id.clone(), res["total"].as_i64().unwrap_or(0)));
        if !chosen {
            continue;
        }
        for mut r in res["results"].as_array().cloned().unwrap_or_default() {
            // a row from another namespace says which: its id is that namespace's, not this one's
            if s.id != open {
                r["namespace"] = json!(s.id);
                r["namespace_name"] = json!(s.name);
            }
            rows.push(r);
        }
        out = Some(match out.take() {
            None => res,
            Some(mut acc) => {
                acc["total"] =
                    json!(acc["total"].as_i64().unwrap_or(0) + res["total"].as_i64().unwrap_or(0));
                merge_facets(&mut acc["facets"], &res["facets"]);
                acc
            }
        });
    }
    let Some(mut out) = out else {
        return Err("no namespace could be searched".into());
    };
    if !only_open {
        let start = (page - 1) * per;
        rows = rows.into_iter().skip(start).take(per).collect();
        out["page"] = json!(page);
        out["per_page"] = json!(per);
    }
    out["results"] = Value::Array(rows);
    let values: Vec<Value> = reg
        .spaces()
        .iter()
        .map(|s| {
            json!({
                "value": s.id,
                "label": s.name,
                "count": counts.iter().find(|(k, _)| k == &s.id).map_or(0, |(_, n)| *n),
                "selected": picked.contains(&s.id),
            })
        })
        .collect();
    let mut facets = serde_json::Map::new();
    facets.insert(
        "ns".into(),
        json!({"label": "Namespace", "multi": false, "values": values}),
    );
    if let Some(old) = out["facets"].as_object() {
        for (k, v) in old {
            facets.insert(k.clone(), v.clone());
        }
    }
    out["facets"] = Value::Object(facets);
    if explicit && let Some(f) = out["filters"].as_object_mut() {
        f.insert("ns".into(), json!(picked));
    }
    out["namespace"] = json!(open);
    Ok(Some(out))
}

/// Add `more`'s facet counts to `acc`'s, value by value.
fn merge_facets(acc: &mut Value, more: &Value) {
    let (Some(acc), Some(more)) = (acc.as_object_mut(), more.as_object()) else {
        return;
    };
    for (k, f) in more {
        let Some(target) = acc.get_mut(k) else {
            acc.insert(k.clone(), f.clone());
            continue;
        };
        let Some(list) = target["values"].as_array_mut() else {
            continue;
        };
        for v in f["values"].as_array().into_iter().flatten() {
            match list.iter_mut().find(|x| x["value"] == v["value"]) {
                Some(x) => {
                    x["count"] =
                        json!(x["count"].as_i64().unwrap_or(0) + v["count"].as_i64().unwrap_or(0));
                    if v["selected"] == true {
                        x["selected"] = json!(true);
                    }
                }
                None => list.push(v.clone()),
            }
        }
        list.sort_by(|a, b| b["count"].as_i64().cmp(&a["count"].as_i64()));
    }
}

/// `GET /api/search`, signed in: across namespaces when there are several, else as it always was.
pub async fn search_route(req: axum::extract::Request) -> Option<Response> {
    let place = crate::place::get();
    let env = place.env.clone();
    let several = Registry::load(&root(&env)).is_ok_and(|r| r.spaces().len() > 1);
    if !several {
        return None;
    }
    let home = fusion_config::settings::Paths::from_env(&env)
        .home
        .to_string();
    let guard = Guard::new(&place.host, Path::new(&home));
    if let Err(r) = guard.check_at(req.method(), req.headers(), req.uri().path()) {
        return Some(r.into_response());
    }
    let query: Vec<(String, String)> = req
        .uri()
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default();
    let done = tokio::task::spawn_blocking(move || search_across(&env, &query))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    Some(match done {
        Ok(Some(v)) => ok(v),
        Ok(None) => return None,
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    })
}

const USAGE: &str = "fusion ns: namespaces, separate spaces such as Work and Home (ADR-076)
  fusion ns                     list them (* open now, > opens at the next start)
  fusion ns new <name> [--color #rrggbb] [--use]   make one (--use: switch to it)
  fusion ns use <id or name>    switch (the running app restarts on it)
  fusion ns rename <id> <name>  rename one
  fusion ns order <id>...       put them in this order (the switcher's, Ctrl/Cmd+1..9)
  fusion ns delete <id>         move one to the trash (fusion ns restore <id> brings it back)
  FUSION_NAMESPACE=<id> fusion ...   run any command in another namespace";

fn print_list(env: &Env) -> Result<(), String> {
    let l = listing(env, true)?;
    for s in l["spaces"].as_array().into_iter().flatten() {
        let mark = if s["open"] == true {
            "*"
        } else if s["active"] == true {
            ">"
        } else {
            " "
        };
        println!(
            "{mark} {}. {} ({}){}  {} recordings",
            s["index"],
            s["name"].as_str().unwrap_or_default(),
            s["id"].as_str().unwrap_or_default(),
            s["color"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(|c| format!(" {c}"))
                .unwrap_or_default(),
            s["recordings"]
        );
    }
    for t in l["trash"].as_array().into_iter().flatten() {
        println!(
            "  (deleted) {} ({})",
            t["name"].as_str().unwrap_or_default(),
            t["id"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

/// Switch through the running app when there is one (it restarts on the namespace), else just write the list.
pub fn use_one(env: &Env, want: &str) -> Result<String, String> {
    let id = {
        let reg = Registry::load(&root(env))?;
        reg.find(want)
            .map(|s| s.id.clone())
            .ok_or_else(|| format!("there's no namespace {want}"))?
    };
    let through_app = crate::flowcli::app_api().ok().and_then(|api| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        rt.block_on(api.post(&["api", "namespaces", &id, "use"], &json!({})))
            .ok()
    });
    match through_app {
        Some(v) if v["restarting"] == true => {
            Ok(format!("Switched to {id}: the app is restarting on it."))
        }
        Some(_) => Ok(format!("{id} is open already.")),
        None => {
            choose(env, &id)?;
            Ok(format!("{id} opens the next time Fusion starts."))
        }
    }
}

fn command_result(env: &Env, words: &[String]) -> Result<(), String> {
    let arg = |i: usize| words.get(i).map(String::as_str).unwrap_or_default();
    let flag = |name: &str| words.iter().any(|w| w == name);
    let value = |name: &str| {
        words
            .iter()
            .position(|w| w == name)
            .and_then(|i| words.get(i + 1))
            .map(String::as_str)
            .unwrap_or_default()
    };
    match arg(0) {
        "" | "list" | "ls" => print_list(env),
        "new" | "add" => {
            let name: Vec<&str> = words[1..]
                .iter()
                .map(String::as_str)
                .take_while(|w| !w.starts_with("--"))
                .collect();
            let v = create(env, &name.join(" "), value("--color"), false)?;
            let id = v["space"]["id"].as_str().unwrap_or_default().to_string();
            println!(
                "Made {} ({id}).",
                v["space"]["name"].as_str().unwrap_or_default()
            );
            if flag("--use") {
                println!("{}", use_one(env, &id)?);
            }
            Ok(())
        }
        "use" | "switch" => {
            println!("{}", use_one(env, &words[1..].join(" "))?);
            Ok(())
        }
        "rename" => {
            let id = arg(1).to_string();
            let name = words.get(2..).map(|w| w.join(" ")).unwrap_or_default();
            edit(env, |r| {
                let id = r.find(&id).map(|s| s.id.clone()).unwrap_or(id.clone());
                r.rename(&id, &name)
            })?;
            println!("Renamed.");
            Ok(())
        }
        "order" => {
            let ids = words[1..].to_vec();
            edit(env, |r| r.reorder(&ids))?;
            print_list(env)
        }
        "delete" | "rm" => {
            let open = open_now(env);
            let t = edit(env, |r| r.delete(arg(1), &open))?;
            println!(
                "Moved {} to the trash: fusion ns restore {} brings it back.",
                t.space.name, t.space.id
            );
            Ok(())
        }
        "restore" | "undelete" => {
            let s = edit(env, |r| r.restore(arg(1)))?;
            println!("Brought back {} ({}).", s.name, s.id);
            Ok(())
        }
        other => Err(format!("{other}: not a namespace command")),
    }
}

/// `fusion ns ...`.
pub fn command(words: &[String]) -> std::process::ExitCode {
    if words
        .first()
        .is_some_and(|w| matches!(w.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    let env = Env::process();
    match command_result(&env, words) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fusion ns: {e}\n{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_making_and_choosing() -> Result<(), String> {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let top = base.join(format!("app-ns-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&top).map_err(|e| e.to_string())?;
        let mut env = Env::default();
        env.set("FUSION_HOME", &top.to_string_lossy());
        env.set("FUSION_NAMESPACE", ns::DEFAULT);
        let l = listing(&env, true)?;
        assert_eq!(l["open"], "default");
        assert_eq!(l["spaces"].as_array().map(Vec::len), Some(1));
        assert_eq!(l["spaces"][0]["recordings"], 0);
        let made = create(&env, "Work", "#112233", false)?;
        assert_eq!(made["space"]["id"], "work");
        assert_eq!(choose(&env, "WORK")?, "work");
        let l = listing(&env, false)?;
        assert_eq!(l["active"], "work");
        // this process stays where FUSION_NAMESPACE put it until it restarts
        assert_eq!(l["open"], "default");
        assert_eq!(l["spaces"][1]["index"], 2);
        assert!(choose(&env, "nowhere").is_err());
        let _ = std::fs::remove_dir_all(&top);
        Ok(())
    }
}
