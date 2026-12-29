//! The marketplace in the app (ADR-124): `fusion market ...` and `/api/marketplace…`.
//!
//! - `GET /api/marketplace`: the registries and everything they offer (`?refresh=1` fetches them again), with what
//!   this Fusion already has.
//! - `GET /api/marketplace/registries`, `POST /api/marketplace/registries` (`{"name", "url"}`), `DELETE
//!   /api/marketplace/registries/{name}`.
//! - `POST /api/marketplace/install` (`{"registry", "kind", "id", "approve", "replace"}`): 409 with what it asks
//!   for until `approve: true`.
//! - `POST /api/marketplace/publish` (`{"kind": "workflow"|"plugin", "flow" | "plugin", "id", "name", "version",
//!   "description", "tags", "notes", "registry", "dry_run"}`): the bundle checked, then a pull request (or, with
//!   `dry_run`, the bundle written to `<home>/marketplace/outbox/`).
//! - `GET /api/marketplace/github`, `PUT /api/marketplace/github` (`{"token"}`, null takes it away): whether a
//!   GitHub sign-in is there (never the token), and the token saved (in the home's secret store).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use fusion_config::VERSION;
use fusion_marketplace::catalog::{self, Item};
use fusion_marketplace::install::Outcome;
use fusion_marketplace::publish::{self, Draft, HavePlugin};
use fusion_marketplace::registry::{self, Market, Registry, Source};
use fusion_marketplace::workflow::Author;
use fusion_plugins::Plugins;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

/// Where the marketplace's GitHub token is kept: the plugins' secret store, under a name no plugin can have.
const SECRET_OWNER: &str = ".marketplace";
const SECRET_KEY: &str = "github_token";

pub const ROUTES: [&str; 9] = [
    "GET /api/marketplace",
    "GET /api/marketplace/registries",
    "POST /api/marketplace/registries",
    "DELETE /api/marketplace/registries/{name}",
    "POST /api/marketplace/install",
    "POST /api/marketplace/publish",
    "POST /api/marketplace/check",
    "GET /api/marketplace/github",
    "PUT /api/marketplace/github",
];

pub(crate) fn saved_token(ps: &Plugins) -> Option<String> {
    ps.home
        .secrets(SECRET_OWNER)
        .get(SECRET_KEY)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Every plugin id this Fusion has (built in, installed, linked).
fn have_ids(ps: &Plugins) -> Vec<String> {
    ps.loaded.iter().map(|p| p.id.clone()).collect()
}

/// What a registry offers, fetched (again when `refresh`); its problems as words.
fn offered(m: &Market, r: &Registry, refresh: bool) -> Result<(catalog::Meta, Vec<Item>), String> {
    let f = m.fetch(r, refresh)?;
    catalog::read(r, &f, VERSION)
}

/// Every registry's items, and the registries that didn't answer.
pub fn everything(home: &Path, refresh: bool) -> Value {
    let m = Market::new(home);
    let ps = crate::plugin::current(home);
    let cfg = m.config().unwrap_or_default();
    let flows = fusion_steps::files::FlowFiles::for_home(home);
    let mut regs = Vec::new();
    let mut items = Vec::new();
    for r in m.registries() {
        match offered(&m, &r, refresh) {
            Ok((meta, list)) => {
                regs.push(json!({"name": r.name, "url": r.url, "title": meta.name,
                                 "description": meta.description, "ok": true, "count": list.len()}));
                for i in list {
                    let mut v = serde_json::to_value(&i).unwrap_or(Value::Null);
                    let have = match i.kind.as_str() {
                        "plugin" => ps.get(&i.id).map(|p| p.version.clone()),
                        _ => cfg
                            .installed
                            .get(&i.key())
                            .map(|x| x.version.clone())
                            .or_else(|| flows.read(&i.id).map(|_| String::new())),
                    };
                    if let Some(o) = v.as_object_mut() {
                        o.insert("installed".into(), json!(have));
                    }
                    items.push(v);
                }
            }
            Err(why) => regs.push(json!({"name": r.name, "url": r.url, "ok": false, "why": why})),
        }
    }
    json!({"registries": regs, "items": items})
}

fn find_item(
    m: &Market,
    registry: Option<&str>,
    kind: &str,
    id: &str,
) -> Result<(Item, Vec<Item>), String> {
    let regs: Vec<Registry> = match registry {
        Some(n) => vec![
            m.registry(n)
                .ok_or_else(|| format!("there's no registry `{n}`"))?,
        ],
        None => m.registries(),
    };
    let mut why = Vec::new();
    for r in regs {
        match offered(m, &r, false) {
            Ok((_, list)) => {
                if let Some(i) = list
                    .iter()
                    .find(|i| i.id == id && (kind.is_empty() || i.kind == kind))
                {
                    return Ok((i.clone(), list));
                }
            }
            Err(e) => why.push(format!("{}: {e}", r.name)),
        }
    }
    let what = if kind.is_empty() {
        "anything".to_string()
    } else {
        format!("a {kind}")
    };
    if why.is_empty() {
        Err(format!("no registry offers {what} called `{id}`"))
    } else {
        Err(format!(
            "no registry offers {what} called `{id}` ({})",
            why.join("; ")
        ))
    }
}

/// Installs `kind:id` (from `registry`, or the first that offers it). The answer as the API gives it, and its status.
pub fn install(
    home: &Path,
    registry: Option<&str>,
    kind: &str,
    id: &str,
    approve: bool,
    replace: bool,
) -> (u16, Value) {
    let m = Market::new(home);
    let (item, all) = match find_item(&m, registry, kind, id) {
        Ok(x) => x,
        Err(e) => return (404, json!({"error": e})),
    };
    let ps = crate::plugin::current(home);
    let flows = fusion_steps::files::FlowFiles::for_home(home);
    if item.kind == "workflow" && !replace {
        let ours = m
            .config()
            .unwrap_or_default()
            .installed
            .contains_key(&item.key());
        if !ours && flows.read(&item.id).is_some() {
            return (
                409,
                json!({"error": format!("you already have a flow called `{}`: rename it, or install with replace", item.id),
                       "exists": true}),
            );
        }
    }
    match fusion_marketplace::install::install(
        &ps.home,
        &item,
        &all,
        &have_ids(&ps),
        approve,
        VERSION,
    ) {
        Ok(o @ Outcome::NeedsApproval { .. }) => (409, o.describe(&item)),
        Ok(o) => {
            if let Outcome::Installed { flow: Some(f), .. } = &o {
                if let Err(e) = flows.save(f) {
                    return (
                        500,
                        json!({"error": format!("its plugins are in, but the flow couldn't be saved: {e}")}),
                    );
                }
                // (a flow that uses no plugin; one that does is taken with its plugins, just below)
                if let Some(r) = fusion_flow::runner() {
                    let _ = r.put_flow((**f).clone());
                }
            }
            for bad in crate::plugin::reload(home) {
                fusion_reads::logs::warning(&format!("plugins: {bad}"));
            }
            if let Err(e) = m.record(
                &item.kind,
                &item.id,
                &item.version,
                &item.registry,
                &item.commit,
            ) {
                fusion_reads::logs::warning(&format!("marketplace: {e}"));
            }
            (200, o.describe(&item))
        }
        Err(e) => (400, json!({"error": e})),
    }
}

/// The plugins this Fusion has, as publishing sees them.
fn have_plugins(ps: &Plugins) -> Vec<HavePlugin> {
    ps.loaded
        .iter()
        .map(|p| HavePlugin {
            plugin: p.clone(),
            built_in: p.dir.components().any(|c| c.as_os_str() == ".bundled"),
            secrets: ps.settings_of(p).1,
        })
        .collect()
}

fn the_flow(home: &Path, id: &str) -> Result<Value, String> {
    if let Some(Ok(f)) = fusion_steps::files::FlowFiles::for_home(home).read(id) {
        return serde_json::from_str(&f.to_json()).map_err(|e| e.to_string());
    }
    if let Some(f) = fusion_flow::runner().and_then(|r| r.flow(id)) {
        return serde_json::from_str(&f.to_json()).map_err(|e| e.to_string());
    }
    Err(format!("there's no flow `{id}`"))
}

fn github_of(url: &str) -> Result<(String, String), String> {
    match registry::source(url)? {
        Source::GitHub { owner, repo, .. } => Ok((owner, repo)),
        _ => Err(format!(
            "`{url}` isn't on GitHub: publishing opens a pull request on a GitHub registry"
        )),
    }
}

/// Publishes what `body` says. The answer as the API gives it, and its status.
pub fn publish(home: &Path, body: &Value) -> (u16, Value) {
    let s = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let kind = match s("kind").as_str() {
        "" | "workflow" => "workflow",
        "plugin" => "plugin",
        other => {
            return (
                400,
                json!({"error": format!("`{other}` isn't something to publish: workflow or plugin")}),
            );
        }
    };
    let ps = crate::plugin::current(home);
    let have = have_plugins(&ps);
    let m = Market::new(home);
    let token = publish::token(saved_token(&ps));
    let login = token.as_deref().and_then(|t| {
        let api = publish::Api::new(t);
        publish::GitHub::call(&api, "GET", "/user", None)
            .ok()
            .filter(|(st, _)| *st == 200)
            .and_then(|(_, v)| v["login"].as_str().map(str::to_string))
    });
    let draft = Draft {
        id: s("id"),
        name: s("name"),
        version: if s("version").is_empty() {
            "1.0.0".into()
        } else {
            s("version")
        },
        description: s("description"),
        author: Author {
            name: if s("author").is_empty() {
                login.clone().unwrap_or_default()
            } else {
                s("author")
            },
            github: login.clone().unwrap_or_default(),
        },
        tags: body
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        notes: s("notes"),
        fusion: None,
    };
    let bundle = if kind == "workflow" {
        let flow_id = if s("flow").is_empty() {
            draft.id.clone()
        } else {
            s("flow")
        };
        let mut draft = draft.clone();
        if draft.id.is_empty() {
            draft.id = flow_id.clone();
        }
        let flow = match the_flow(home, &flow_id) {
            Ok(f) => f,
            Err(e) => return (404, json!({"error": e})),
        };
        publish::workflow_bundle(&flow, &draft, &have, VERSION)
    } else {
        let id = if s("plugin").is_empty() {
            draft.id.clone()
        } else {
            s("plugin")
        };
        match have.iter().find(|h| h.plugin.id == id) {
            Some(h) => publish::plugin_bundle(h),
            None => Err(format!("there's no plugin `{id}`")),
        }
    };
    let bundle = match bundle {
        Ok(b) => b,
        Err(e) => return (400, json!({"error": e})),
    };
    let scratch = m.outbox_dir().join(".check");
    if let Err(e) = publish::check_bundle(&bundle, &scratch, VERSION) {
        return (400, json!({"error": e, "bundle": bundle.describe()}));
    }
    let asks = {
        let dir = m.outbox_dir().join(".asks");
        let _ = std::fs::remove_dir_all(&dir);
        let out = bundle
            .write(&dir)
            .map(|d| match bundle.kind.as_str() {
                "workflow" => catalog::workflow_item(&d, "", "", VERSION).asks,
                _ => catalog::plugin_item(&d, "", "", VERSION).asks,
            })
            .unwrap_or(json!({}));
        let _ = std::fs::remove_dir_all(&dir);
        out
    };
    let (title, text) = publish::pr_text(&bundle, &draft, &asks);
    if body
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let out = m
            .outbox_dir()
            .join(format!("{}-{}-{}", bundle.kind, bundle.id, bundle.version));
        let _ = std::fs::remove_dir_all(&out);
        return match bundle.write(&out) {
            Ok(d) => (
                200,
                json!({"dry_run": true, "written": d.to_string_lossy(), "bundle": bundle.describe(),
                       "title": title, "body": text}),
            ),
            Err(e) => (500, json!({"error": e})),
        };
    }
    let reg_name = if s("registry").is_empty() {
        fusion_marketplace::OFFICIAL_NAME.to_string()
    } else {
        s("registry")
    };
    let Some(reg) = m.registry(&reg_name) else {
        return (
            404,
            json!({"error": format!("there's no registry `{reg_name}`")}),
        );
    };
    let (owner, repo) = match github_of(&reg.url) {
        Ok(x) => x,
        Err(e) => return (400, json!({"error": e})),
    };
    let Some(token) = token else {
        return (
            401,
            json!({"error": "sign in to GitHub first: paste a token on the Marketplace page, or run `gh auth login`",
                   "needs": "github"}),
        );
    };
    let api = publish::Api::new(&token);
    match publish::open_pr(&api, &owner, &repo, &bundle, &title, &text) {
        Ok(o) => (
            200,
            json!({"pull_request": o.url, "number": o.number, "branch": o.branch, "repository": o.head_repo,
                   "bundle": bundle.describe()}),
        ),
        Err(e) => (502, json!({"error": e, "bundle": bundle.describe()})),
    }
}

fn reply(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: fusion_resources::model::py_of_json(&v),
    }
}

/// `/api/marketplace…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    let body: Value = if req.body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        match serde_json::from_slice(&req.body) {
            Ok(v) => v,
            Err(e) => {
                return Some(Ok(fusion_reads::api::fail(
                    &format!("the body isn't JSON: {e}"),
                    400,
                )));
            }
        }
    };
    let m = Market::new(&home);
    let b = |k: &str| body.get(k).and_then(Value::as_bool).unwrap_or(false);
    let s = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    let (status, v) = match route {
        "GET /api/marketplace" => {
            let refresh = req
                .query
                .iter()
                .any(|(k, v)| k == "refresh" && !v.is_empty() && v != "0");
            (200, everything(&home, refresh))
        }
        "GET /api/marketplace/registries" => (200, m.describe()),
        "POST /api/marketplace/registries" => {
            match m.add(
                &s("name").unwrap_or_default(),
                &s("url").unwrap_or_default(),
            ) {
                Ok(r) => (200, json!({"name": r.name, "url": r.url})),
                Err(e) => (400, json!({"error": e})),
            }
        }
        "DELETE /api/marketplace/registries/{name}" => {
            let name = req.params.get("name").cloned().unwrap_or_default();
            match m.remove(&name) {
                Ok(true) => (200, json!({"removed": name})),
                Ok(false) => (
                    404,
                    json!({"error": format!("there's no registry `{name}`")}),
                ),
                Err(e) => (500, json!({"error": e})),
            }
        }
        "POST /api/marketplace/install" => install(
            &home,
            s("registry").as_deref().filter(|r| !r.is_empty()),
            &s("kind").unwrap_or_default(),
            &s("id").unwrap_or_default(),
            b("approve"),
            b("replace"),
        ),
        "POST /api/marketplace/publish" => publish(&home, &body),
        "POST /api/marketplace/check" => {
            let dir = s("dir").unwrap_or_default();
            if dir.is_empty() || !Path::new(&dir).is_dir() {
                (
                    400,
                    json!({"error": "which folder? {\"dir\": \"/path/to/registry\"}"}),
                )
            } else {
                let problems = catalog::check(Path::new(&dir), VERSION);
                (
                    200,
                    json!({"ok": problems.is_empty(), "problems": problems}),
                )
            }
        }
        "GET /api/marketplace/github" => {
            let ps = crate::plugin::current(&home);
            let saved = saved_token(&ps).is_some();
            let gh = fusion_plugins::folder::find_program("gh").is_some();
            (
                200,
                json!({"saved": saved, "gh": gh, "signed_in": publish::token(saved_token(&ps)).is_some()}),
            )
        }
        _ => {
            // PUT /api/marketplace/github
            let ps = crate::plugin::current(&home);
            let t = body
                .get("token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty());
            match ps.home.set_secret(SECRET_OWNER, SECRET_KEY, t) {
                Ok(()) => (200, json!({"saved": t.is_some()})),
                Err(e) => (500, json!({"error": e})),
            }
        }
    };
    Some(Ok(match v.get("error").and_then(Value::as_str) {
        Some(e) if status >= 400 && v.as_object().is_some_and(|o| o.len() == 1) => {
            fusion_reads::api::fail(e, status)
        }
        _ => reply(status, v),
    }))
}

const USAGE: &str = "fusion market: workflows and plugins from registries (ADR-124)

  fusion market list [--registry <name>] [--refresh]   what the registries offer
  fusion market registries                             the registries in use
  fusion market registry add <name> <url>              github:<owner>/<repo>[#ref], an https .tar.gz, or a folder
  fusion market registry remove <name>
  fusion market install <id> [--registry <name>] [--kind workflow|plugin] [--yes] [--replace]
  fusion market publish <flow-id> [--id <id>] [--version 1.0.0] [--description <text>] [--notes <text>]
                        [--registry <name>] [--dry-run]
  fusion market publish --plugin <id> [--dry-run]
  fusion market check <registry-folder>                what a registry's CI checks";

fn take(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 >= args.len() {
        args.remove(i);
        return None;
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Some(v)
}

fn flag(args: &mut Vec<String>, name: &str) -> bool {
    let n = args.len();
    args.retain(|a| a != name);
    n != args.len()
}

fn home_dir() -> PathBuf {
    let env = fusion_config::Env::process();
    PathBuf::from(fusion_config::brand::home(&env).to_string())
}

fn print(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn done(status: u16, v: &Value) -> ExitCode {
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        eprintln!("fusion market: {e}");
        return ExitCode::FAILURE;
    }
    print(v);
    if status >= 400 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `fusion market ...`.
pub fn run(args: &[String]) -> ExitCode {
    let mut args = args.to_vec();
    let Some(cmd) = (!args.is_empty()).then(|| args.remove(0)) else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };
    let home = home_dir();
    let m = Market::new(&home);
    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        "list" => {
            let reg = take(&mut args, "--registry");
            let refresh = flag(&mut args, "--refresh");
            let all = everything(&home, refresh);
            for r in all["registries"].as_array().into_iter().flatten() {
                if reg.as_deref().is_some_and(|n| r["name"] != n) {
                    continue;
                }
                match r["ok"].as_bool() {
                    Some(true) => println!(
                        "{} ({}): {} item(s)",
                        r["name"].as_str().unwrap_or(""),
                        r["url"].as_str().unwrap_or(""),
                        r["count"]
                    ),
                    _ => println!(
                        "{} ({}): didn't answer: {}",
                        r["name"].as_str().unwrap_or(""),
                        r["url"].as_str().unwrap_or(""),
                        r["why"].as_str().unwrap_or("")
                    ),
                }
            }
            for i in all["items"].as_array().into_iter().flatten() {
                if reg.as_deref().is_some_and(|n| i["registry"] != n) {
                    continue;
                }
                let have = match &i["installed"] {
                    Value::String(v) if !v.is_empty() => format!(" [installed {v}]"),
                    Value::String(_) => " [installed]".into(),
                    _ => String::new(),
                };
                let problems = i["problems"].as_array().map_or(0, Vec::len);
                println!(
                    "  {:8} {} {}{}{}  {}",
                    i["kind"].as_str().unwrap_or(""),
                    i["id"].as_str().unwrap_or(""),
                    i["version"].as_str().unwrap_or(""),
                    have,
                    if problems > 0 {
                        " [can't install here]"
                    } else {
                        ""
                    },
                    i["description"].as_str().unwrap_or("")
                );
            }
            ExitCode::SUCCESS
        }
        "registries" => {
            print(&m.describe());
            ExitCode::SUCCESS
        }
        "registry" => match (args.first().map(String::as_str), args.get(1), args.get(2)) {
            (Some("add"), Some(name), Some(url)) => match m.add(name, url) {
                Ok(r) => {
                    println!("added {} ({})", r.name, r.url);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("fusion market: {e}");
                    ExitCode::FAILURE
                }
            },
            (Some("add"), Some(name), None) if name == fusion_marketplace::OFFICIAL_NAME => {
                let _ = m.add(name, "");
                println!("official is back");
                ExitCode::SUCCESS
            }
            (Some("remove"), Some(name), _) => match m.remove(name) {
                Ok(true) => {
                    println!("removed {name}; what came from it stays installed");
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    eprintln!("fusion market: there's no registry `{name}`");
                    ExitCode::FAILURE
                }
                Err(e) => {
                    eprintln!("fusion market: {e}");
                    ExitCode::FAILURE
                }
            },
            _ => {
                eprintln!("fusion market registry add <name> <url> | remove <name>");
                ExitCode::FAILURE
            }
        },
        "install" => {
            let reg = take(&mut args, "--registry");
            let kind = take(&mut args, "--kind").unwrap_or_default();
            let yes = flag(&mut args, "--yes");
            let replace = flag(&mut args, "--replace");
            let Some(id) = args.first().cloned() else {
                eprintln!("fusion market install <id>");
                return ExitCode::FAILURE;
            };
            let (status, v) = install(&home, reg.as_deref(), &kind, &id, yes, replace);
            if status == 409 && v["needs_approval"] == true {
                println!("{} {} asks for:", v["kind"].as_str().unwrap_or(""), id);
                for p in v["plugins"].as_array().into_iter().flatten() {
                    println!(
                        "  plugin {}: hosts {}, programs {}, hooks {}",
                        p["id"].as_str().unwrap_or(""),
                        p["asks"]["network"],
                        p["asks"]["programs"],
                        p["asks"]["hooks"]
                    );
                }
                println!("Run it again with --yes to install.");
                return ExitCode::FAILURE;
            }
            done(status, &v)
        }
        "publish" => {
            let mut body = json!({});
            if let Some(p) = take(&mut args, "--plugin") {
                body["kind"] = json!("plugin");
                body["plugin"] = json!(p);
            } else {
                let Some(flow) = args.first().cloned() else {
                    eprintln!("fusion market publish <flow-id> (or --plugin <id>)");
                    return ExitCode::FAILURE;
                };
                body["kind"] = json!("workflow");
                body["flow"] = json!(flow);
            }
            for k in [
                "id",
                "name",
                "version",
                "description",
                "notes",
                "registry",
                "author",
            ] {
                if let Some(v) = take(&mut args, &format!("--{k}")) {
                    body[k] = json!(v);
                }
            }
            body["dry_run"] = json!(flag(&mut args, "--dry-run"));
            let (status, v) = publish(&home, &body);
            done(status, &v)
        }
        "check" => {
            let Some(dir) = args.first() else {
                eprintln!("fusion market check <registry-folder>");
                return ExitCode::FAILURE;
            };
            let problems = catalog::check(Path::new(dir), VERSION);
            if problems.is_empty() {
                println!("{dir}: every plugin and workflow checks");
                ExitCode::SUCCESS
            } else {
                for p in &problems {
                    eprintln!("{p}");
                }
                ExitCode::FAILURE
            }
        }
        other => {
            eprintln!("fusion market: `{other}` isn't a command\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
