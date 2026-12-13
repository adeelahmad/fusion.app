//! pytts/web/server.py's own routes: what the server is (info), the settings and the API key, signing in and
//! out; and backup_api.py's two that need the server (installing what backups need, putting a restored
//! catalogue in place).

use std::sync::Arc;
use std::time::Duration;

use fusion_config::{PyError, Result, settings as S};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::llm;
use fusion_reads::py::{dict, list, s};
use pycompat::{Dict, Py};

pub const COOKIE: &str = "pytts_token";

pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/info" => info(api, req),
        "GET /api/settings" => get_settings(api),
        "POST /api/settings" => post_settings(api, req),
        "POST /api/settings/secret" => post_secret(api, req),
        "GET /api/settings/secret-store" => Ok(secret_store(api)),
        "PUT /api/settings/secret-store" => put_secret_store(api, req),
        "GET /api/settings/store" => Ok(json(
            200,
            pycompat::from_json(&fusion_config::prefs::status(&api.paths)),
        )),
        "PUT /api/settings/store" => put_settings_store(api, req),
        "POST /api/login" => Ok(login(api, req)),
        "POST /api/logout" => Ok(logout()),
        "POST /api/backups/install" => Ok(install_backups(api)),
        "POST /api/backups/apply" => Ok(apply_backups(api)),
        _ => return None,
    })
}

fn json(status: u16, body: Py) -> Reply {
    Reply::Json { status, body }
}

fn fail(message: &str, status: u16) -> Reply {
    json(status, dict([("error", s(message))]))
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// A cookie the request carries (the last one so named, as aiohttp reads them).
pub fn cookie(req: &Request, name: &str) -> Option<String> {
    let mut found = None;
    for (k, v) in &req.headers {
        if k != "cookie" {
            continue;
        }
        for part in v.split(';') {
            if let Some((n, val)) = part.split_once('=')
                && n.trim() == name
            {
                found = Some(val.trim().trim_matches('"').to_string());
            }
        }
    }
    found
}

/// Whether the request has a sign-in cookie, by its name now or before (fusion_token, pytts_token):
/// a browser's; the desktop app's window signs its requests with the token instead.
pub fn has_sign_in_cookie(req: &Request) -> bool {
    std::iter::once(fusion_config::brand::COOKIE)
        .chain(fusion_config::brand::LEGACY_COOKIES.iter().copied())
        .any(|name| cookie(req, name).is_some())
}

/// `sys.platform`.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn cpus() -> i64 {
    std::thread::available_parallelism().map_or(1, |n| i64::try_from(n.get()).unwrap_or(1))
}

fn info(api: &Api, req: &Request) -> Result<Reply> {
    let cfg = api.cfg()?;
    let problem = llm::Client::from_settings(&cfg)?.problem();
    // the desktop app's window signs every request with the token (its own proxy); a browser has the cookie
    let bearer = req
        .header("authorization")
        .is_some_and(|a| a.starts_with("Bearer "));
    let desktop = (req.header("x-fusion-desktop") == Some("1")
        || req.header("x-pytts-desktop") == Some("1"))
        || (bearer && !has_sign_in_cookie(req));
    Ok(Reply::ok(dict([
        ("version", s(fusion_config::VERSION)),
        ("db", cfg.get("db").clone()),
        (
            "ai",
            dict([
                ("ready", Py::Bool(problem.is_empty())),
                ("problem", s(problem)),
                ("provider", cfg.get("ai_provider").clone()),
                ("model", cfg.get("ai_model").clone()),
            ]),
        ),
        ("watch", Py::Bool(false)),
        ("host", cfg.get("web_host").clone()),
        ("desktop", Py::Bool(desktop)),
        ("cpus", Py::Int(cpus().into())),
        ("platform", s(platform())),
    ])))
}

fn sorted_json(v: &Py) -> String {
    let o = pycompat::JsonOpts {
        sort_keys: true,
        ..pycompat::JsonOpts::default()
    };
    pycompat::json_dumps_opts(v, &o).unwrap_or_default()
}

/// Every setting as it's set (auto stays auto), where it's set, what pytts made of it when that differs
/// (auto -> mps), and the page's description of each (label, section, help, type, choices, limits).
fn get_settings(api: &Api) -> Result<Reply> {
    let mut cfg = (*api.cfg()?).clone();
    if let Some(me) = crate::runtime::get() {
        // as the original runs: the host and port it was started with
        cfg.set("api_port", Py::Int(me.port.into()));
    }
    let (raw, source) = S::raw_values(api.config_path(), &api.paths, &api.env)?;
    let settable = S::editable();
    let mut d = Dict::new();
    let mut now = Dict::new();
    for k in &settable {
        let v = raw.get_str(k).cloned().unwrap_or(Py::None);
        if sorted_json(cfg.get(k)) != sorted_json(&v) {
            now.insert(s(k.as_str()), cfg.get(k).clone());
        }
        d.insert(s(k.as_str()), v);
    }
    let key = fusion_reads::py::str_or_empty(cfg.get("ai_api_key"));
    let provider = fusion_reads::py::str_or_empty(cfg.get("ai_provider"));
    d.insert(s("ai_api_key"), s(if key.is_empty() { "" } else { "set" }));
    d.insert(
        s("ai_key_from_env"),
        Py::Bool(!llm::api_key(&provider, "").is_empty() && key.is_empty()),
    );
    let mut from = Dict::new();
    for (k, v) in source {
        if v != "default" {
            from.insert(s(k), s(v));
        }
    }
    let providers: Vec<String> = llm::PRESETS.iter().map(|p| p.0.to_string()).collect();
    let schema: Vec<Py> = S::describe(Some(&providers), &api.paths)
        .into_iter()
        .map(|m| pycompat::from_json(&serde_json::Value::Object(m)))
        .collect();
    Ok(Reply::ok(dict([
        ("settings", Py::Dict(d)),
        ("now", Py::Dict(now)),
        ("source", Py::Dict(from)),
        ("schema", list(schema)),
        (
            "groups",
            list(S::group_order().into_iter().map(s).collect()),
        ),
        ("providers", list(providers.into_iter().map(s).collect())),
        ("config_file", s(api.paths.config_file().to_string())),
        ("secrets_file", s(api.paths.secrets_file().to_string())),
    ])))
}

/// The settings loaded again (as the original's `reload`): a config that doesn't load is said, not taken.
pub(crate) fn reload(api: &Api) -> Result<()> {
    let cfg = api
        .cfg()
        .map_err(|e| value_error(format!("the settings don't load: {}", e.message)))?;
    fusion_reads::llmgate::GATE.configure(&cfg);
    Ok(())
}

fn post_settings(api: &Api, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let settable = S::editable();
    let mut values = Dict::new();
    let mut ignored: Vec<Py> = Vec::new();
    for (k, v) in data.iter() {
        if matches!(k, Py::Str(t) if settable.contains(t)) {
            values.insert(k.clone(), v.clone());
        } else {
            ignored.push(k.clone());
        }
    }
    if values.iter().next().is_none() {
        let not: Vec<String> = ignored.iter().map(Py::to_str).collect();
        let why = if not.is_empty() {
            String::new()
        } else {
            format!(" (not settings: {})", not.join(", "))
        };
        return Err(value_error(format!("nothing to change{why}")));
    }
    if let Some(url) = values
        .get_str("ai_base_url")
        .filter(|u| u.truthy())
        .cloned()
    {
        let cfg = api.cfg()?;
        let provider = match values.get_str("ai_provider") {
            Some(p) if p.truthy() => p.to_str(),
            _ => cfg.get("ai_provider").to_str(),
        };
        values.insert(
            s("ai_base_url"),
            s(llm::normalize_url(&provider, &url.to_str())),
        );
    }
    let values = Py::Dict(values);
    S::check(&values, api.config_path(), &api.paths, &api.env)?; // nothing is written when it wouldn't load
    let file = S::set_config_values(&values, &api.paths)?;
    reload(api)?;
    let saved: Vec<Py> = match &values {
        Py::Dict(v) => v.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    };
    let restart: Vec<Py> = saved
        .iter()
        .filter(|k| S::RESTART.contains(&k.to_str().as_str()))
        .cloned()
        .collect();
    Ok(Reply::ok(dict([
        ("saved", list(saved)),
        ("ignored", list(ignored)),
        ("config_file", s(file.to_string())),
        ("restart", list(restart)),
    ])))
}

fn post_secret(api: &Api, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let key = data.get_str("ai_api_key").map_or(String::new(), Py::to_str);
    S::write_secret("ai_api_key", pycompat::strip(&key), &api.paths)?;
    reload(api)?;
    Ok(Reply::done())
}

/// Where the secrets are (fusion_config::vault): `{store: "os"|"file", os_store, in_store, on_disk, error}`.
fn secret_store(api: &Api) -> Reply {
    let home = fusion_reads::api::home(api);
    json(
        200,
        pycompat::from_json(&fusion_config::vault::status(&home)),
    )
}

/// `{"store": "os"}` moves the secrets into the system's own store, `{"store": "file"}` back to files
/// (owner-only); the answer is where they are now.
fn put_secret_store(api: &Api, req: &Request) -> Result<Reply> {
    let data = req.json()?;
    let home = fusion_reads::api::home(api);
    let moved = match data.get_str("store").map(Py::to_str).as_deref() {
        Some("os") => fusion_config::vault::enable(&home),
        Some("file") => fusion_config::vault::disable(&home),
        _ => {
            return Ok(fail(
                "store: \"os\" (the system's secret store) or \"file\"",
                400,
            ));
        }
    };
    match moved {
        Ok(_) => {
            reload(api)?;
            Ok(secret_store(api))
        }
        Err(e) => Ok(fail(&format!("the secrets stay where they are: {e}"), 409)),
    }
}

/// `{"store": "native"}` moves the settings into the plist (macOS) or the registry (Windows), `{"store":
/// "file"}` back to config.yml; the answer is where they are now.
fn put_settings_store(api: &Api, req: &Request) -> Result<Reply> {
    use fusion_config::prefs;
    let data = req.json()?;
    let moved = match data.get_str("store").map(Py::to_str).as_deref() {
        Some("native") if prefs::location().is_empty() => {
            return Ok(fail(
                "this system keeps preferences in files: config.yml stays",
                409,
            ));
        }
        Some("native") => prefs::enable(&api.paths),
        Some("file") => prefs::disable(&api.paths),
        _ => {
            return Ok(fail(
                "store: \"native\" (the plist or the registry) or \"file\"",
                400,
            ));
        }
    };
    match moved {
        Ok(_) => {
            reload(api)?;
            Ok(json(200, pycompat::from_json(&prefs::status(&api.paths))))
        }
        Err(e) => Ok(fail(
            &format!("the settings stay where they are: {}", e.message),
            409,
        )),
    }
}

/// The token in pytts's home (`web.token`), as the guard checks it.
fn token(api: &Api) -> String {
    let file = fusion_reads::api::home(api).join("web.token");
    std::fs::read_to_string(file)
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

/// `secrets.compare_digest`.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn with_cookie(body: Py, cookie: String) -> Reply {
    let text = pycompat::json_dumps(&body, false).unwrap_or_default();
    Reply::Raw {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            ),
            ("Set-Cookie".into(), cookie),
        ],
        body: text.into_bytes(),
    }
}

/// The web app signs in with the token (from the link pytts serve prints, or typed); a cookie keeps it.
fn login(api: &Api, req: &Request) -> Reply {
    let given = match req.json() {
        Ok(d) => pycompat::strip(&d.get_str("token").map_or(String::new(), Py::to_str)).to_string(),
        Err(_) => String::new(),
    };
    let tok = token(api);
    if given.is_empty() || !same(&given, &tok) {
        std::thread::sleep(Duration::from_millis(500)); // no quick guessing
        return fail("that token isn't right", 401);
    }
    let body = dict([
        ("ok", Py::Bool(true)),
        ("version", s(fusion_config::VERSION)),
    ]);
    with_cookie(
        body,
        format!("{COOKIE}={tok}; HttpOnly; Max-Age=34560000; Path=/; SameSite=Strict"),
    )
}

fn logout() -> Reply {
    let gone = format!("{COOKIE}=\"\"; expires=Thu, 01 Jan 1970 00:00:00 GMT; Max-Age=0; Path=/");
    with_cookie(dict([("ok", Py::Bool(true))]), gone)
}

/// What backups need is in this program: the job only says so.
fn install_backups(api: &Arc<Api>) -> Reply {
    let work: fusion_reads::jobs::Work = Arc::new(|_job| Ok(dict([("ready", Py::Bool(true))])));
    let job = fusion_reads::jobs::new_job(api, "install", "Installing what backups need", work);
    json(202, dict([("job", s(job.id.as_str()))]))
}

/// The restored catalogue and settings in place: pytts api starts again (and puts them in place as it starts).
fn apply_backups(api: &Api) -> Reply {
    let here = fusion_stores::offsite::Here::new(
        api.cfg()
            .map(|c| (*c).clone())
            .unwrap_or_else(|_| fusion_config::Settings::defaults(&api.paths)),
        api.env.clone(),
        fusion_reads::api::home(api),
    );
    if fusion_stores::backup::pending(&here).is_none() {
        return fail("nothing restored is waiting", 409);
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(400));
        crate::ask_restart();
    });
    json(202, dict([("restarting", Py::Bool(true))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_and_tokens() {
        let req = Request {
            method: "GET".into(),
            params: std::collections::HashMap::new(),
            query: Vec::new(),
            headers: vec![(
                "cookie".into(),
                "a=1; pytts_token=abc; pytts_token=\"def\"".into(),
            )],
            body: Vec::new(),
            scheme: "http".into(),
        };
        assert_eq!(cookie(&req, COOKIE).as_deref(), Some("def"));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
        // a browser's sign-in, by the cookie's name now or before (ADR-026)
        assert!(has_sign_in_cookie(&req));
        let with = |c: &str| Request {
            headers: vec![("cookie".into(), c.into())],
            ..req.clone()
        };
        assert!(has_sign_in_cookie(&with("fusion_token=abc")));
        assert!(!has_sign_in_cookie(&with("theme=dark")));
    }
}
