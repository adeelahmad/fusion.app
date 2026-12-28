//! `fusion plugin ...`: the plugin commands (ADR-027, ADR-036), and `/api/plugins` (P6).
//!
//! - `new <id> --role <role> [--dir <folder>]` (unit RL): a starter plugin with one node of a role.
//! - `check <folder>`: the plugin read and checked, or every problem.
//! - `run <folder|id> <node> [--file <path>] [--kind <kind>] [--params <json>] [--settings <json>]`: one
//!   call of a node outside any flow; its reply printed.
//! - `list`; `link <folder>` / `unlink <id|folder>`; `allow <id> [--off]` (its outside programs);
//!   `secret <id> <key>` (the value read from stdin; `--clear` takes it away); `hooks <id> [--off]`;
//!   `available`, `install <id|file.zip> [--yes]` (what it asks for is shown first), `uninstall <id>`.
//!
//! The API: `GET /api/plugins`, `POST /api/plugins/{id}/allow` (`{"programs": true|false}`), `PUT
//! /api/plugins/{id}/settings` (`{key: value}`; secrets go to plugin-secrets.json, the rest to
//! plugins.json; null takes one away), `POST /api/plugins/{id}/hooks` (`{"on": bool}`), `GET
//! /api/plugins/available`, `POST /api/plugins/install` (`{"id", "approve"}`: 409 with what it asks for
//! until approved), `DELETE /api/plugins/{id}`. A plugin added, changed or taken away takes effect at once
//! ([`reload`], ADR-162): after a change here, and within a few seconds of one on disk ([`keep_watch`]).
//!
//! Its own screens (ADR-162): `GET /api/plugins/screens`, `GET /api/plugins/{id}/ui/{screen}` (one document, put in
//! a frame), `GET`/`PUT /api/plugins/theme`; `allow` also takes `{"api"}` (the calls it asks for) and `{"confined"}`
//! (its programs in the system's sandbox); `POST /api/plugins/{id}/token`. Its calls: plugin_calls.rs.
//!
//! The compute plugins come built into the program (build.rs, when they were built as WebAssembly first, as
//! release builds do): every read of the plugins first unpacks them into `<home>/plugins/.bundled/`, once per
//! version, so they show in Settings › Plugins with no `make plugins`. Your own copy of one wins.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use fusion_config::VERSION;
use fusion_flow::Role;
use fusion_flow::manifest::template;
use fusion_plugins::home::problems_text;
use fusion_plugins::{Home, Plugin, Plugins, check};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Value, json};

const USAGE: &str = "usage: fusion plugin new <id> --role <role> [--dir <folder>]\n\
       fusion plugin check <folder>\n\
       fusion plugin run <folder|id> <node> [--file <path>] [--kind <kind>] [--params <json>] [--settings <json>]\n\
       fusion plugin list | link <folder> | unlink <id|folder> | allow <id> [--off] | secret <id> <key> [--clear]\n\
       fusion plugin sandbox <id> [--off] | api <id> [--off] | token <id> [--off] | reload\n\
       fusion plugin hooks <id> [--off] | available | install <id|file.zip> [--yes] | uninstall <id>\n\
roles: source, meta, derive, extract, make, dataset, output, control, query";

/// What `fusion plugin new` was asked for.
#[derive(Debug, PartialEq)]
pub struct New {
    pub id: String,
    pub role: Role,
    pub dir: PathBuf,
}

/// Reads `new <id> --role <role> [--dir <folder>]`.
pub fn parse(args: &[String]) -> Result<New, String> {
    let mut it = args.iter();
    match it.next().map(String::as_str) {
        Some("new") => {}
        Some(other) => return Err(format!("`fusion plugin {other}` isn't a plugin command")),
        None => {
            return Err(
                "which plugin command? (new, check, run, list, link, unlink, allow, secret)".into(),
            );
        }
    }
    let mut id = None;
    let mut role = None;
    let mut dir = None;
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--role" => role = Some(value("--role")?),
            "--dir" => dir = Some(value("--dir")?),
            s if s.starts_with("--role=") => role = Some(s["--role=".len()..].to_string()),
            s if s.starts_with("--dir=") => dir = Some(s["--dir=".len()..].to_string()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if id.is_none() => id = Some(s.to_string()),
            s => return Err(format!("one id only (got `{s}` too)")),
        }
    }
    let id = id.ok_or("the plugin needs an id: fusion plugin new <id> --role <role>")?;
    if !fusion_flow::step::kind_ok(&id) || id.contains('.') {
        return Err(format!(
            "`{id}` isn't a plugin id: use lower-case letters, digits, `_` and `-`"
        ));
    }
    let role = role
        .ok_or("which role? --role source|meta|derive|extract|make|dataset|output|control|query")?;
    let role = Role::parse(&role).ok_or_else(|| format!("`{role}` isn't a role"))?;
    let dir = dir.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    Ok(New { id, role, dir })
}

/// Writes the starter plugin into `<dir>/<id>/`; refuses a folder that's already there and not empty.
pub fn write(n: &New) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let folder = n.dir.join(&n.id);
    if folder
        .read_dir()
        .map(|mut d| d.next().is_some())
        .unwrap_or(false)
    {
        return Err(format!(
            "{} is already there and not empty; pick another id or folder",
            folder.display()
        ));
    }
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("couldn't make {}: {e}", folder.display()))?;
    let mut wrote = Vec::new();
    for (name, text) in template(&n.id, n.role) {
        let p = folder.join(&name);
        std::fs::write(&p, text).map_err(|e| format!("couldn't write {}: {e}", p.display()))?;
        wrote.push(p);
    }
    Ok((folder, wrote))
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// This home's plugins.
fn home() -> Home {
    let env = fusion_config::Env::process();
    Home::new(PathBuf::from(fusion_config::brand::home(&env).to_string()))
}

/// The value after `--name` (or `--name=value`) in `args`, taken out.
fn take(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    if let Some(i) = args.iter().position(|a| a == name) {
        if i + 1 >= args.len() {
            return Err(format!("{name} needs a value"));
        }
        let v = args.remove(i + 1);
        args.remove(i);
        return Ok(Some(v));
    }
    let lead = format!("{name}=");
    if let Some(i) = args.iter().position(|a| a.starts_with(&lead)) {
        return Ok(Some(args.remove(i)[lead.len()..].to_string()));
    }
    Ok(None)
}

fn flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    args.len() != before
}

fn json_arg(v: Option<String>, name: &str) -> Result<Value, String> {
    match v {
        None => Ok(json!({})),
        Some(t) => serde_json::from_str(&t).map_err(|e| format!("{name} isn't JSON: {e}")),
    }
}

mod built_in {
    include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));
}

/// The plugins of `home`, the built-in ones unpacked there first (once per version of them).
fn with_bundled(home: Home) -> Plugins {
    for plugin in built_in::BUNDLED {
        if let Err(e) = fusion_plugins::unpack_bundled(&home, *plugin) {
            fusion_reads::logs::warning(&format!(
                "plugins: the built-in plugin `{}` couldn't be unpacked: {e}",
                plugin.0
            ));
        }
    }
    Plugins::load(home, VERSION)
}

/// The plugins in use: those the runner took at its start, else the home's read now.
pub fn current(home: &Path) -> Arc<Plugins> {
    loaded().unwrap_or_else(|| Arc::new(with_bundled(Home::new(home))))
}

/// A plugin by its folder (when it is one) or its id in this home.
fn find(what: &str) -> Result<Plugin, String> {
    let dir = Path::new(what);
    if dir.join("plugin.yml").is_file() {
        return check(dir, VERSION).map_err(|p| problems_text(&p));
    }
    let ps = with_bundled(home());
    ps.get(what)
        .cloned()
        .ok_or_else(|| format!("`{what}` is neither a plugin folder nor a plugin of this home"))
}

fn print_plugin(p: &Plugin) {
    println!(
        "{} {} ({}): {} node(s)",
        p.id,
        p.version,
        p.dir.display(),
        p.nodes.len()
    );
    for n in &p.nodes {
        let runs = match (&n.wasm, n.runs().first().copied()) {
            (Some(w), _) => format!("WebAssembly {w}"),
            (None, Some("http")) => format!(
                "API call {}",
                n.http
                    .as_ref()
                    .map(|h| fusion_plugins::wrap::text_of(&h["url"]))
                    .unwrap_or_default()
            ),
            (None, Some("mcp")) => format!(
                "MCP tool {}",
                n.mcp
                    .as_ref()
                    .map(|m| fusion_plugins::wrap::text_of(&m["tool"]))
                    .unwrap_or_default()
            ),
            _ => format!("program {}", n.program_line().unwrap_or_default()),
        };
        println!("  {} [{}] {}", n.kind(&p.id), n.role, runs);
    }
    for w in &p.warnings {
        println!("  note: {w}");
    }
}

/// `fusion plugin run`: one call, its reply printed (exit 1 when it failed).
fn try_run(mut args: Vec<String>) -> Result<ExitCode, String> {
    let file = take(&mut args, "--file")?;
    let kind = take(&mut args, "--kind")?.unwrap_or_else(|| "document".into());
    let params = json_arg(take(&mut args, "--params")?, "--params")?;
    let given = json_arg(take(&mut args, "--settings")?, "--settings")?;
    let [what, node] = args.as_slice() else {
        return Err("run needs a plugin and a node: fusion plugin run <folder|id> <node>".into());
    };
    let p = find(what)?;
    let ps = with_bundled(home());
    let (mut settings, _) = if ps.get(&p.id).is_some_and(|q| q.dir == p.dir) {
        ps.settings_of(&p)
    } else {
        (Value::Object(p.defaults()), Vec::new())
    };
    if let (Some(s), Some(g)) = (settings.as_object_mut(), given.as_object()) {
        s.extend(g.clone());
    }
    let resource = fusion_flow::ResourceView {
        id: 0,
        kind,
        name: file.as_ref().and_then(|f| {
            Path::new(f)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        }),
        path: file
            .as_ref()
            .map(|f| std::fs::canonicalize(f).map(|p| p.to_string_lossy().into_owned()))
            .transpose()
            .map_err(|e| format!("--file: {e}"))?,
        ..Default::default()
    };
    let work = std::env::temp_dir().join(format!("fusion-plugin-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let r = rt.block_on(fusion_plugins::home::try_node(
        &p,
        node,
        resource,
        params,
        settings,
        &work,
        &|f| eprintln!("progress {f}"),
    ));
    match r {
        Ok(reply) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&reply).unwrap_or_default()
            );
            if !reply.files.is_empty() {
                eprintln!("(its files are in {})", work.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(f) => {
            let e = fusion_flow::contract::failure(f);
            eprintln!("it failed ({}): {}", e.class.name(), e.message);
            if !e.detail.is_empty() {
                eprintln!("{}", e.detail);
            }
            Ok(ExitCode::from(1))
        }
    }
}

fn list(v: &Value) -> String {
    let items: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            x.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| x.to_string())
        })
        .collect();
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}

/// Every command but `new`.
fn other(cmd: &str, rest: &[String]) -> Result<ExitCode, String> {
    let mut args = rest.to_vec();
    let h = home();
    match cmd {
        "check" => {
            let [dir] = args.as_slice() else {
                return Err("check needs a folder: fusion plugin check <folder>".into());
            };
            match check(Path::new(dir), VERSION) {
                Ok(p) => {
                    print_plugin(&p);
                    println!("It checks.");
                    Ok(ExitCode::SUCCESS)
                }
                Err(ps) => {
                    eprintln!("{dir} isn't a plugin Fusion can use:");
                    for p in ps {
                        eprintln!("  {p}");
                    }
                    Ok(ExitCode::from(2))
                }
            }
        }
        "run" => try_run(args),
        "list" => {
            let ps = with_bundled(h);
            if ps.loaded.is_empty() && ps.refused.is_empty() {
                println!(
                    "No plugins. Put one in {} or link a folder: fusion plugin link <folder>",
                    ps.home.plugins_dir().display()
                );
            }
            for p in &ps.loaded {
                print_plugin(p);
                if p.has_programs() {
                    println!(
                        "  its programs are {}",
                        if ps.is_allowed(&p.id) {
                            "allowed"
                        } else {
                            "not allowed (fusion plugin allow <id>)"
                        }
                    );
                }
            }
            for (d, why) in &ps.refused {
                println!("refused: {}: {why}", d.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        "link" => {
            let [dir] = args.as_slice() else {
                return Err("link needs a folder".into());
            };
            let p = h.link(Path::new(dir), VERSION)?;
            println!(
                "Linked `{}` ({}). A running Fusion takes it in a few seconds.",
                p.id,
                p.dir.display()
            );
            Ok(ExitCode::SUCCESS)
        }
        "unlink" => {
            let [what] = args.as_slice() else {
                return Err("unlink needs a plugin id or folder".into());
            };
            if h.unlink(what, VERSION)? {
                println!("Unlinked `{what}`.");
                Ok(ExitCode::SUCCESS)
            } else {
                Err(format!("no linked plugin `{what}`"))
            }
        }
        "allow" => {
            let off = flag(&mut args, "--off");
            let [id] = args.as_slice() else {
                return Err("allow needs a plugin id".into());
            };
            let ps = with_bundled(h);
            ps.allow(id, !off)?;
            println!(
                "`{id}`'s programs are {}.",
                if off {
                    "no longer allowed"
                } else if fusion_plugins::confine::is_on(&with_bundled(home()).confined, id) {
                    "allowed, in the system's sandbox (fusion plugin sandbox <id> --off lets them out)"
                } else {
                    "allowed (they run as you: this system has no sandbox for them, or it's off)"
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        "secret" => {
            let clear = flag(&mut args, "--clear");
            let [id, key] = args.as_slice() else {
                return Err("secret needs a plugin id and a key".into());
            };
            let ps = with_bundled(h.clone());
            let p = ps
                .get(id)
                .ok_or_else(|| format!("there's no plugin `{id}`"))?;
            if !p.secrets().contains(&key.as_str()) {
                return Err(format!("`{id}` has no secret setting `{key}`"));
            }
            if clear {
                h.set_secret(id, key, None)?;
                h.save(&h.config()?)?; // (its new time tells a running Fusion)
                println!("Took `{key}` away from `{id}`.");
            } else {
                eprintln!("Type or paste the value, then Enter:");
                let mut v = String::new();
                std::io::stdin()
                    .read_line(&mut v)
                    .map_err(|e| e.to_string())?;
                h.set_secret(id, key, Some(v.trim()))?;
                h.save(&h.config()?)?;
                println!("Kept `{key}` for `{id}` in {}.", h.secrets_file().display());
            }
            Ok(ExitCode::SUCCESS)
        }
        "hooks" => {
            let off = flag(&mut args, "--off");
            let [id] = args.as_slice() else {
                return Err("hooks needs a plugin id".into());
            };
            let ps = with_bundled(h);
            let n = set_hooks(&ps, id, !off)?;
            println!(
                "`{id}`'s {n} hook(s) are {} (a running Fusion takes it in a few seconds).",
                if off { "off" } else { "on" }
            );
            Ok(ExitCode::SUCCESS)
        }
        "sandbox" => {
            let off = flag(&mut args, "--off");
            let [id] = args.as_slice() else {
                return Err("sandbox needs a plugin id".into());
            };
            with_bundled(h).confine(id, !off)?;
            println!(
                "`{id}`'s programs run {}.",
                if off {
                    "as you, and can read what you can"
                } else {
                    "in the system's sandbox: they read the plugin's folder and the item, and write their work folder"
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        "api" => {
            let off = flag(&mut args, "--off");
            let [id] = args.as_slice() else {
                return Err("api needs a plugin id".into());
            };
            let ps = with_bundled(h);
            allow_api(&ps, id, !off)?;
            let calls = ps.api_calls().remove(id).unwrap_or_default();
            if calls.is_empty() {
                println!("`{id}` may call nothing of Fusion's API.");
            } else {
                println!("`{id}` may call:\n  {}", calls.join("\n  "));
            }
            Ok(ExitCode::SUCCESS)
        }
        "token" => {
            let off = flag(&mut args, "--off");
            let [id] = args.as_slice() else {
                return Err("token needs a plugin id".into());
            };
            if with_bundled(h.clone()).get(id).is_none() {
                return Err(format!("there's no plugin `{id}`"));
            }
            match fusion_plugins::access::new_token(&h, id, !off)? {
                Some(t) => println!(
                    "{t}\nIt's shown this once, and reaches only what `{id}` may call: send it as\n  \
                     Authorization: Bearer <token>\nto http://127.0.0.1:<Fusion's API port>/as-plugin/api/..."
                ),
                None => println!("`{id}` has no token now."),
            }
            Ok(ExitCode::SUCCESS)
        }
        "reload" => {
            // (a running Fusion looks every few seconds; this says what it will find)
            h.save(&h.config()?)?;
            let ps = with_bundled(h);
            println!("{} plugin(s) read again.", ps.loaded.len());
            for (d, why) in &ps.refused {
                println!("refused: {}: {why}", d.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        "available" => {
            let (entries, failed) = fusion_plugins::install::available(&h);
            if entries.is_empty() && failed.is_empty() {
                println!(
                    "No sources. Add an index's URL to \"sources\" in {}.",
                    h.config_file().display()
                );
            }
            for e in entries {
                println!("{} {} ({})", e.id, e.version, e.source);
            }
            for (s, why) in failed {
                println!("didn't answer: {s}: {why}");
            }
            Ok(ExitCode::SUCCESS)
        }
        "install" => {
            let yes = flag(&mut args, "--yes");
            let [what] = args.as_slice() else {
                return Err("install needs a plugin id (from a source) or a .zip".into());
            };
            let out = if what.ends_with(".zip") && Path::new(what).is_file() {
                let bytes = std::fs::read(what).map_err(|e| format!("{what}: {e}"))?;
                fusion_plugins::install::install_zip(&h, &bytes, None, yes, VERSION)?
            } else {
                fusion_plugins::install::install(&h, what, yes, VERSION)?
            };
            match out {
                fusion_plugins::install::Outcome::NeedsApproval { plugin, asks, .. } => {
                    println!(
                        "`{}` {} asks for:\n  hosts it calls: {}\n  programs it runs: {}\n  events it hooks: {}\n  calls of Fusion's API: {}\n\
                         Run the same command with --yes to install it.",
                        plugin.id,
                        plugin.version,
                        list(&asks["network"]),
                        list(&asks["programs"]),
                        list(&asks["hooks"]),
                        list(&asks["api"])
                    );
                    Ok(ExitCode::from(3))
                }
                fusion_plugins::install::Outcome::Installed {
                    plugin, replaced, ..
                } => {
                    println!(
                        "{} `{}` {}. A running Fusion takes it in a few seconds.",
                        if replaced { "Updated" } else { "Installed" },
                        plugin.id,
                        plugin.version
                    );
                    Ok(ExitCode::SUCCESS)
                }
            }
        }
        "uninstall" => {
            let [id] = args.as_slice() else {
                return Err("uninstall needs a plugin id".into());
            };
            let to = fusion_plugins::install::uninstall(&h, id)?;
            println!("Moved `{id}` to {}.", to.display());
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(format!("`fusion plugin {cmd}` isn't a plugin command")),
    }
}

/// The plugins the flow runner took at its start (what `/api/plugins` shows and allows).
static LOADED: std::sync::RwLock<Option<Arc<Plugins>>> = std::sync::RwLock::new(None);

/// The plugins of `home`, read for the flow runner and kept for the API.
pub fn load(home: &Path) -> Arc<Plugins> {
    let ps = Arc::new(with_bundled(Home::new(home)));
    for (d, why) in &ps.refused {
        fusion_reads::logs::warning(&format!("plugins: {} isn't taken: {why}", d.display()));
    }
    fusion_plugins::access::set(ps.api_calls());
    if let Ok(mut l) = LOADED.write() {
        *l = Some(ps.clone());
    }
    ps
}

pub const ROUTES: [&str; 13] = [
    "GET /api/plugins",
    "POST /api/plugins/{id}/allow",
    "PUT /api/plugins/{id}/settings",
    "POST /api/plugins/{id}/hooks",
    "GET /api/plugins/available",
    "POST /api/plugins/install",
    "DELETE /api/plugins/{id}",
    "GET /api/plugins/screens",
    "GET /api/plugins/{id}/ui/{screen}",
    "GET /api/plugins/theme",
    "PUT /api/plugins/theme",
    "POST /api/plugins/{id}/token",
    "POST /api/plugins/reload",
];

/// The plugins taken at the runner's start, if it started.
pub fn loaded() -> Option<Arc<Plugins>> {
    LOADED.read().ok().and_then(|l| l.clone())
}

/// A plugin's hooks on or off: saved, and its hook flows put in the running runner.
fn set_hooks(ps: &Plugins, id: &str, on: bool) -> Result<usize, String> {
    let p = ps
        .get(id)
        .ok_or_else(|| format!("there's no plugin `{id}`"))?;
    ps.home.set_hooks(id, on)?;
    let flows = p.hook_flows(on);
    if let Some(r) = fusion_flow::runner() {
        for f in &flows {
            r.put_flow(f.clone()).map_err(|p| problems_text(&p))?;
        }
    }
    Ok(flows.len())
}

fn reply(status: u16, v: Value) -> Reply {
    Reply::Json {
        status,
        body: fusion_resources::model::py_of_json(&v),
    }
}

/// The plugins read again and put in the running engine: their steps, their hooks' flows, your flows that use
/// them, and what each may call. Answers what wasn't taken, in words.
pub fn reload(home: &Path) -> Vec<String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = loaded();
    let ps = load(home);
    let mut bad: Vec<String> = ps
        .refused
        .iter()
        .map(|(d, why)| format!("{}: {why}", d.display()))
        .collect();
    let Some(r) = fusion_flow::runner() else {
        return bad;
    };
    let now = ps.flows();
    for old in before.iter().flat_map(|b| b.flows()) {
        if !now.iter().any(|f| f.id == old.id) {
            r.remove_flow(&old.id);
        }
    }
    let mut not_taken = |id: &str, p: &[fusion_flow::Problem]| {
        let line = format!("{id}: {}", problems_text(p));
        if !bad.contains(&line) {
            bad.push(line);
        }
    };
    for (id, p) in r.replace_steps("plugin.", ps.steps()) {
        not_taken(&id, &p);
    }
    // yours that use a plugin's node: one that was missing until now is taken
    let yours = fusion_steps::files::FlowFiles::for_home(home)
        .list()
        .into_iter()
        .filter_map(|l| l.flow.ok())
        .filter(|f| f.nodes.iter().any(|n| n.step.starts_with("plugin.")));
    for f in now.into_iter().chain(yours) {
        let id = f.id.clone();
        if let Err(p) = r.put_flow(f) {
            not_taken(&id, &p);
        }
    }
    bad
}

/// What the plugins' files look like now (names, sizes, times): a change means they're read again.
fn look(home: &Home) -> u64 {
    use std::hash::{Hash, Hasher};
    fn note(p: &Path, h: &mut impl Hasher) {
        if let Ok(m) = p.metadata() {
            p.hash(h);
            m.len().hash(h);
            m.modified().ok().hash(h);
        }
    }
    fn walk(dir: &Path, depth: usize, left: &mut usize, h: &mut impl Hasher) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let name = e.file_name();
            let name = name.to_string_lossy();
            // (a plugin's build folders change all the time and aren't the plugin)
            if name.starts_with('.') || name == "node_modules" || name == "target" || *left == 0 {
                continue;
            }
            *left -= 1;
            match e.file_type() {
                Ok(t) if t.is_dir() && depth > 0 => walk(&e.path(), depth - 1, left, h),
                Ok(t) if t.is_file() => note(&e.path(), h),
                _ => {}
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    note(&home.config_file(), &mut h);
    note(&home.secrets_file(), &mut h);
    let mut left = 2000;
    walk(&home.plugins_dir(), 4, &mut left, &mut h);
    for l in home.config().map(|c| c.links).unwrap_or_default() {
        walk(Path::new(&l), 3, &mut left, &mut h);
    }
    h.finish()
}

/// Takes a plugin's change on disk (`fusion plugin install`, an edit, a new folder) while Fusion runs.
pub fn keep_watch(home: PathBuf) {
    let watch = move || {
        let h = Home::new(&home);
        let mut taken = look(&h);
        let mut last = taken;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let now = look(&h);
            // (once it has stopped changing: a copy half made isn't a plugin yet)
            if now != taken && now == last {
                for b in reload(&home) {
                    fusion_reads::logs::warning(&format!("plugins: {b}"));
                }
                taken = now;
            }
            last = now;
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("fusion-plugins".into())
        .spawn(watch)
    {
        fusion_reads::logs::warning(&format!("plugins: changes on disk aren't watched: {e}"));
    }
}

/// `/api/plugins…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    let ps = LOADED
        .read()
        .ok()
        .and_then(|l| l.clone())
        .unwrap_or_else(|| Arc::new(with_bundled(Home::new(&home))));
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
    let id = req.params.get("id").cloned().unwrap_or_default();
    Some(Ok(match route {
        "GET /api/plugins" => {
            let mut v = ps.describe();
            if let Some(o) = v.as_object_mut() {
                o.insert("running".into(), json!(fusion_flow::runner().is_some()));
            }
            reply(200, v)
        }
        "POST /api/plugins/{id}/allow" => {
            let on = |k: &str| body.get(k).and_then(Value::as_bool);
            let done = (|| -> Result<(), String> {
                if let Some(ok) = on("api") {
                    allow_api(&ps, &id, ok)?;
                }
                if let Some(keep) = on("confined") {
                    ps.confine(&id, keep)?;
                }
                match on("programs") {
                    Some(ok) => ps.allow(&id, ok),
                    None if on("api").is_none() && on("confined").is_none() => ps.allow(&id, true),
                    None => Ok(()),
                }
            })();
            match done {
                Ok(()) => reply(
                    200,
                    json!({"id": id, "programs_allowed": ps.is_allowed(&id),
                           "confined": fusion_plugins::confine::is_on(&ps.confined, &id),
                           "api_allowed": ps.api_calls().remove(&id).unwrap_or_default()}),
                ),
                Err(e) if ps.get(&id).is_none() => fusion_reads::api::fail(&e, 404),
                Err(e) => fusion_reads::api::fail(&e, 500),
            }
        }
        "POST /api/plugins/{id}/hooks" => {
            let on = body.get("on").and_then(Value::as_bool).unwrap_or(true);
            match set_hooks(&ps, &id, on) {
                Ok(n) => reply(200, json!({"id": id, "hooks_on": on, "flows": n})),
                Err(e) if ps.get(&id).is_none() => fusion_reads::api::fail(&e, 404),
                Err(e) => fusion_reads::api::fail(&e, 400),
            }
        }
        "GET /api/plugins/available" => {
            let (entries, failed) = fusion_plugins::install::available(&ps.home);
            let failed: Vec<Value> = failed
                .iter()
                .map(|(s, why)| json!({"source": s, "why": why}))
                .collect();
            let list: Vec<Value> = entries
                .iter()
                .map(|e| {
                    let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
                    if let Some(o) = v.as_object_mut() {
                        let have = ps.get(&e.id).map(|p| p.version.clone());
                        o.insert("installed".into(), json!(have));
                    }
                    v
                })
                .collect();
            reply(200, json!({"plugins": list, "failed": failed}))
        }
        "POST /api/plugins/install" => {
            let Some(want) = body.get("id").and_then(Value::as_str) else {
                return Some(Ok(fusion_reads::api::fail(
                    "which plugin? {\"id\": ...}",
                    400,
                )));
            };
            let approve = body
                .get("approve")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match fusion_plugins::install::install(&ps.home, want, approve, VERSION) {
                Ok(o @ fusion_plugins::install::Outcome::NeedsApproval { .. }) => {
                    reply(409, o.describe())
                }
                Ok(o) => {
                    let mut v = o.describe();
                    v["applies"] = json!("now");
                    v["not_taken"] = json!(reload(&home));
                    reply(200, v)
                }
                Err(e) => fusion_reads::api::fail(&e, 400),
            }
        }
        "DELETE /api/plugins/{id}" => {
            if ps.get(&id).is_some() && ps.hooks_on(&id) {
                let _ = set_hooks(&ps, &id, false);
            }
            match fusion_plugins::install::uninstall(&ps.home, &id) {
                Ok(to) => {
                    reload(&home);
                    reply(
                        200,
                        json!({"id": id, "moved_to": to.to_string_lossy(), "applies": "now"}),
                    )
                }
                Err(e) => fusion_reads::api::fail(&e, 404),
            }
        }
        "GET /api/plugins/screens" => {
            let mut v = fusion_plugins::screens::listed(&ps.loaded);
            v["theme"] = json!(ps.home.config().ok().and_then(|c| c.theme));
            reply(200, v)
        }
        "GET /api/plugins/{id}/ui/{screen}" => {
            let screen = req.params.get("screen").cloned().unwrap_or_default();
            let html = ps
                .get(&id)
                .ok_or_else(|| format!("there's no plugin `{id}`"))
                .and_then(|p| fusion_plugins::screens::document(p, &screen));
            match html {
                Ok(html) => reply(200, json!({"html": html})),
                Err(e) => fusion_reads::api::fail(&e, 404),
            }
        }
        "GET /api/plugins/theme" => {
            let worn = ps.home.config().ok().and_then(|c| c.theme);
            // (a plugin that's gone, or whose theme no longer checks, leaves Fusion's own look)
            let css = worn
                .as_deref()
                .and_then(|id| ps.get(id))
                .and_then(|p| fusion_plugins::screens::theme(p).ok());
            reply(200, json!({"plugin": worn, "css": css}))
        }
        "PUT /api/plugins/theme" => {
            let want = body.get("plugin").and_then(Value::as_str);
            let ok = match want {
                None => Ok(String::new()),
                Some(id) => ps
                    .get(id)
                    .ok_or_else(|| format!("there's no plugin `{id}`"))
                    .and_then(fusion_plugins::screens::theme),
            };
            match ok.and_then(|css| ps.home.set_theme(want).map(|()| css)) {
                Ok(css) => reply(200, json!({"plugin": want, "css": css})),
                Err(e) => fusion_reads::api::fail(&e, 400),
            }
        }
        "POST /api/plugins/{id}/token" => {
            let on = body.get("on").and_then(Value::as_bool).unwrap_or(true);
            if ps.get(&id).is_none() {
                return Some(Ok(fusion_reads::api::fail(
                    &format!("there's no plugin `{id}`"),
                    404,
                )));
            }
            match fusion_plugins::access::new_token(&ps.home, &id, on) {
                Ok(t) => reply(200, json!({"id": id, "token": t})),
                Err(e) => fusion_reads::api::fail(&e, 500),
            }
        }
        "POST /api/plugins/reload" => reply(200, json!({"not_taken": reload(&home)})),
        _ => {
            let Some(p) = ps.get(&id) else {
                return Some(Ok(fusion_reads::api::fail(
                    &format!("there's no plugin `{id}`"),
                    404,
                )));
            };
            match put_settings(&ps, p, &body) {
                Ok(v) => {
                    reload(&home);
                    reply(200, v)
                }
                Err(e) => fusion_reads::api::fail(&e, 400),
            }
        }
    }))
}

/// The calls a plugin asks for allowed, or none.
fn allow_api(ps: &Plugins, id: &str, ok: bool) -> Result<(), String> {
    let p = ps
        .get(id)
        .ok_or_else(|| format!("there's no plugin `{id}`"))?;
    let calls: &[String] = if ok { &p.permissions.api } else { &[] };
    ps.home.allow_api(id, calls)?;
    fusion_plugins::access::set(ps.api_calls());
    Ok(())
}

/// `PUT /api/plugins/{id}/settings`: each key its manifest declares; secrets to plugin-secrets.json (never
/// answered back), the rest to plugins.json; null takes one away.
fn put_settings(ps: &Plugins, p: &Plugin, body: &Value) -> Result<Value, String> {
    let given = body.as_object().ok_or("the settings are a JSON object")?;
    let mut c = ps.home.config()?;
    let mine = c.settings.entry(p.id.clone()).or_default();
    for (k, v) in given {
        let s = p
            .settings
            .get(k)
            .ok_or_else(|| format!("`{}` has no setting `{k}`", p.id))?;
        let ok = match (s.ty.as_str(), v) {
            (_, Value::Null) => true,
            ("boolean", Value::Bool(_)) | ("number", Value::Number(_)) => true,
            ("string" | "secret", Value::String(_)) => true,
            ("choice", v) => s.choices.contains(v),
            _ => false,
        };
        if !ok {
            return Err(format!("`{k}` takes a {}", s.ty));
        }
        if s.ty == "secret" {
            ps.home.set_secret(&p.id, k, v.as_str())?;
        } else if v.is_null() {
            mine.remove(k);
        } else {
            mine.insert(k.clone(), v.clone());
        }
    }
    let shown = Value::Object(mine.clone());
    ps.home.save(&c)?;
    Ok(json!({"id": p.id, "settings": shown, "applies": "now"}))
}

/// `fusion plugin ...`.
pub fn run(args: &[String]) -> ExitCode {
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args[0] != "new" {
        return match other(&args[0], &args[1..]) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("fusion plugin: {e}\n{USAGE}");
                ExitCode::from(2)
            }
        };
    }
    let made = parse(args).and_then(|n| write(&n).map(|w| (n, w)));
    match made {
        Ok((n, (folder, files))) => {
            println!(
                "Made the plugin `{}` with one {} node in {}:",
                n.id,
                n.role,
                shown(&folder)
            );
            for f in files {
                println!("  {}", shown(&f));
            }
            println!(
                "Next: build the node as a WebAssembly module (README.md says how, what it gets and what it \
                 answers; reply.example.json is a reply of its role's shape), then `fusion plugin check`."
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fusion plugin: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Fusion's own call of a compute plugin's node (ADR-041: a speech run trained on RunPod or AWS), from a thread
/// of its own so it can wait on the node whatever runtime the caller is on.
pub fn compute_call(
    id: &str,
    node: &str,
    params: Value,
    checkpoint: Option<Value>,
    work: &Path,
) -> Result<Value, String> {
    std::thread::scope(|s| {
        s.spawn(|| {
            let ps = with_bundled(home());
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("couldn't start: {e}"))?;
            let r = rt.block_on(ps.call_node(id, node, params, checkpoint, work))?;
            serde_json::to_value(r).map_err(|e| e.to_string())
        })
        .join()
        .unwrap_or_else(|_| Err(format!("{id}.{node} stopped the thread it ran on")))
    })
}

/// Where a training run's cost is written in the AI spend ledger (source `training`, the run as its node).
fn training_scope(run: &str) -> fusion_spend::Scope {
    fusion_spend::Scope {
        source: "training".into(),
        node: run.to_string(),
        ..fusion_spend::Scope::default()
    }
}

fn training_use(plugin: &str, usd: f64) -> fusion_spend::Use {
    fusion_spend::Use::new(fusion_spend::Kind::Training, &format!("training:{plugin}"))
        .what(&format!("a training run on {plugin}"))
        .usd(usd)
}

/// Whether a training run that may cost `usd` may start (the cost layer, ADR-112): the AI budgets must hold, and the
/// owner's OK is asked for (Settings › Costs) unless a yes covers it. Ok, or why not in words. With no ledger (not
/// installed yet), Ok.
pub fn training_check(run: &str, plugin: &str, usd: f64) -> Result<(), String> {
    let Some(spend) = fusion_spend::get() else {
        return Ok(());
    };
    let scope = training_scope(run);
    // an unpriced run (f64::MAX) only asks whether any budget is set
    if !usd.is_finite() || usd >= f64::MAX / 2.0 {
        return match spend.would_cross(&scope, usd) {
            None => Ok(()),
            Some(over) => Err(over.message()),
        };
    }
    let u = training_use(plugin, usd);
    // a yes given where the price was shown (`fusion_spend::cost::confirm`: the command line, a price box) is the
    // grant; else it waits in Settings › Costs
    spend.ask(&scope, &u).map(|_| ()).map_err(|h| h.message())
}

/// Writes what a training run on a compute plugin cost to the ledger (kind `training`).
pub fn training_record(run: &str, plugin: &str, what: &str, usd: f64) {
    if let Some(spend) = fusion_spend::get() {
        let u = training_use(plugin, usd).what(what);
        spend.record_cost(&training_scope(run), &u, None);
    }
}

/// The cost layer in front of every plugin's call out through `fusion.http` (ADR-112): a priced host or AWS
/// operation is asked for first (budgets, and the owner's OK above the threshold) and written down after; free ones
/// pass unrecorded.
pub struct CallOutCost;

impl fusion_plugins::net::Meter for CallOutCost {
    fn before(&self, plugin: &str, service: &str) -> Result<Box<dyn FnOnce(u16) + Send>, String> {
        let kind = if service.starts_with("aws:") {
            fusion_spend::Kind::Aws
        } else {
            fusion_spend::Kind::Http
        };
        let u = fusion_spend::Use::new(kind, service)
            .what(&format!("{service} for {plugin}"))
            .quantity(1.0, "request");
        let scope = fusion_spend::current().unwrap_or_else(|| fusion_spend::Scope {
            source: "plugin".into(),
            node: plugin.to_string(),
            ..fusion_spend::Scope::default()
        });
        match fusion_spend::cost::ask(&scope, &u) {
            Ok(Some(go)) if go.estimate.usd > 0.0 => Ok(Box::new(move |status: u16| {
                // a call that never reached the host costs nothing
                if status != 0 {
                    fusion_spend::cost::record_cost(&scope, &u, Some(go));
                }
            })),
            Ok(_) => Ok(Box::new(|_| {})),
            Err(h) => Err(h.message()),
        }
    }
}

/// The kind of use a service name is (`aws:…` an AWS operation, `machine:…`, `training:…`, else a plugin's own).
fn kind_of(service: &str) -> fusion_spend::Kind {
    match fusion_spend::cost::provider_of(service) {
        "aws" => fusion_spend::Kind::Aws,
        "machine" => fusion_spend::Kind::Machine,
        "training" => fusion_spend::Kind::Training,
        "http" => fusion_spend::Kind::Http,
        _ => fusion_spend::Kind::Plugin,
    }
}

type Running = std::sync::Mutex<std::collections::HashMap<String, (i64, Option<fusion_spend::Go>)>>;

/// The meters of plugin jobs running now, and the OKs given to quotes not started yet, by run/item/node/key.
static PLUGIN_METERS: std::sync::LazyLock<Running> = std::sync::LazyLock::new(Default::default);

/// The cost layer behind plugin nodes' replies (ADR-112): a reply's `meter` is a job of its own that runs by the
/// hour (SageMaker, Batch, ECS): quoted (`running: false`) it is asked for (budgets, the owner's OK); running it is
/// metered, and told to stop at the OK's cap or a budget; its `cost` when done is written as its bill.
pub fn plugin_cost(n: &fusion_flow::contract::CostNote<'_>) -> fusion_flow::contract::CostVerdict {
    use fusion_flow::contract::CostVerdict;
    let Some(spend) = fusion_spend::get() else {
        return CostVerdict::Go;
    };
    let scope = fusion_spend::Scope {
        source: "plugin".into(),
        run: n.run.to_string(),
        node: n.node.to_string(),
        item: n.item,
        resource: n.resource,
        ..fusion_spend::Scope::default()
    };
    let m = n.meter.cloned().unwrap_or(Value::Null);
    let service = m["service"]
        .as_str()
        .map_or_else(|| format!("plugin:{}", n.kind), str::to_string);
    let key = format!(
        "{}/{}/{}/{}",
        n.run,
        n.item,
        n.node,
        m["key"].as_str().unwrap_or("")
    );
    let rate = m["usd_per_hour"].as_f64().unwrap_or(0.0).max(0.0);
    let what = m["what"]
        .as_str()
        .map_or_else(|| format!("{service} for {}", n.kind), str::to_string);
    let u = fusion_spend::Use::new(kind_of(&service), &service)
        .what(&what)
        .quantity(m["hours"].as_f64().unwrap_or(1.0).max(0.0), "hour")
        .at(rate);
    let mut running = PLUGIN_METERS.lock().unwrap_or_else(|e| e.into_inner());
    let mut verdict = CostVerdict::Go;
    if n.meter.is_some() {
        let started = running.get(&key).is_some_and(|(id, _)| *id > 0);
        if m["running"] == false && !started && !n.finished {
            // a quote: the budgets and the owner's OK before it starts
            if !running.contains_key(&key) {
                match spend.ask(&scope, &u) {
                    Ok(go) => {
                        running.insert(key.clone(), (0, Some(go)));
                    }
                    Err(h) if h.waits() => {
                        return CostVerdict::Wait {
                            needs: h.needs().into(),
                            why: h.message(),
                        };
                    }
                    Err(h) => return CostVerdict::Refuse(h.message()),
                }
            }
        } else if !started && !n.finished {
            // running with no quote first: metered all the same (its cost is real)
            let go = running.remove(&key).and_then(|(_, g)| g);
            let id = spend.meter_start(&scope, &u, rate, go);
            running.insert(key.clone(), (id, None));
        } else if started && !n.finished && m["running"] != false {
            let id = running.get(&key).map_or(0, |(id, _)| *id);
            if let Some(why) = spend.meter_tick(id).stop {
                verdict = CostVerdict::Stop(why);
            }
        }
    }
    let prefix = format!("{}/{}/{}/", n.run, n.item, n.node);
    if n.finished {
        // the job is over: every meter of this item stops
        let ids: Vec<i64> = running
            .iter()
            .filter(|(k, (id, _))| k.starts_with(&prefix) && *id > 0)
            .map(|(_, (id, _))| *id)
            .collect();
        let mut metered = 0.0;
        for id in ids {
            metered += spend.meter_stop(id).total_usd;
        }
        running.retain(|k, _| !k.starts_with(&prefix));
        // the meter already wrote its estimate: the bill adds only what it came to beyond that
        if let Some(c) = n.cost.filter(|c| *c > metered + 1e-9) {
            spend.record_cost(&scope, &u.clone().usd(c - metered), None);
        }
    } else if m["running"] == false {
        let id = running.get(&key).map_or(0, |(id, _)| *id);
        if id > 0 {
            spend.meter_stop(id);
            running.remove(&key);
        }
    }
    verdict
}

/// The cost layer's scope for a pool's machines (ADR-112): source `machines`, the pool as its node.
fn pool_scope(pool: &str) -> fusion_spend::Scope {
    fusion_spend::Scope {
        source: "machines".into(),
        node: pool.to_string(),
        ..fusion_spend::Scope::default()
    }
}

/// The service a pool's machines are, for the cost layer (`machine:aws:m8i.xlarge`).
fn pool_service(p: &fusion_scale::Pool) -> String {
    let what = if p.machine_type.is_empty() {
        "default"
    } else {
        p.machine_type.as_str()
    };
    format!("machine:{}:{what}", p.plugin)
}

/// The OKs the cost layer gave to starts not made yet, by pool: the next machine's meter runs on it (its cap).
static MACHINE_GOS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, fusion_spend::Go>>,
> = std::sync::LazyLock::new(Default::default);

fn machine_go(pool: &str) -> Option<fusion_spend::Go> {
    MACHINE_GOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pool)
}

fn keep_machine_go(pool: &str, go: fusion_spend::Go) {
    MACHINE_GOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pool.to_string(), go);
}

/// What rented machines (ADR-109) need from the app: a plugin's `compute/machine` node called off the async
/// runtime, and the cost layer (ADR-112): the budgets before a start, then a meter per machine (its grant's cap and
/// the budgets can stop it; its cost written by the hour).
pub fn machine_hooks() -> (fusion_scale::cloud::Call, fusion_scale::Spend) {
    let call: fusion_scale::cloud::Call =
        Arc::new(|plugin: String, node: String, params: Value| {
            Box::pin(async move {
                let work = home().root.join("pools").join("work");
                std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
                let what = format!("{plugin}.{node}");
                tokio::task::spawn_blocking(move || {
                    compute_call(&plugin, &node, params, None, &work)
                })
                .await
                .map_err(|e| format!("{what} stopped: {e}"))?
            })
        });
    let spend = fusion_scale::Spend {
        check: Arc::new(|pool: &str, usd: f64| {
            let Some(spend) = fusion_spend::get() else {
                return Ok(());
            };
            match spend.would_cross(&pool_scope(pool), usd) {
                None => Ok(()),
                Some(over) => Err(over.message()),
            }
        }),
        record: Arc::new(|pool: &str, what: &str, usd: f64| {
            if let Some(spend) = fusion_spend::get() {
                let u =
                    fusion_spend::Use::new(fusion_spend::Kind::Machine, &format!("machine:{pool}"))
                        .what(what)
                        .usd(usd);
                spend.record_cost(&pool_scope(pool), &u, None);
            }
        }),
        meter: Some(fusion_scale::Meters {
            start: Arc::new(|p: &fusion_scale::Pool, m: &fusion_scale::Machine| {
                let go = machine_go(&p.id);
                let Some(spend) = fusion_spend::get() else {
                    return 0;
                };
                let u = fusion_spend::Use::new(fusion_spend::Kind::Machine, &pool_service(p))
                    .what(&format!(
                        "rented machine {} ({}) for {}",
                        m.name,
                        m.id,
                        p.label()
                    ))
                    .quantity(p.max_hours, "hour")
                    .at(m.usd_per_hour);
                spend.meter_start(&pool_scope(&p.id), &u, m.usd_per_hour, go)
            }),
            tick: Arc::new(|id: i64| fusion_spend::get().and_then(|s| s.meter_tick(id).stop)),
            stop: Arc::new(|id: i64| {
                fusion_spend::get().map_or(0.0, |s| s.meter_stop(id).total_usd)
            }),
        }),
    };
    (call, spend)
}

/// How a pool that asks before each start asks the owner (ADR-109 on ADR-112): the cost layer's grant (Settings ›
/// Costs), read back by its id; a yes gives the OK the machine's meter runs on.
pub fn machine_grants() -> fusion_scale::Grants {
    fusion_scale::Grants {
        ask: Arc::new(|pool: &fusion_scale::Pool, what: &str, usd: f64| {
            let spend = fusion_spend::get().ok_or_else(|| {
                "the cost layer isn't running, so nothing can ask you".to_string()
            })?;
            let hours = if pool.max_hours > 0.0 {
                pool.max_hours
            } else {
                1.0
            };
            let u = fusion_spend::Use::new(fusion_spend::Kind::Machine, &pool_service(pool))
                .what(what)
                .quantity(hours, "hour")
                .at(usd / hours);
            match spend.ask(&pool_scope(&pool.id), &u) {
                // a yes already covers it
                Ok(go) => {
                    keep_machine_go(&pool.id, go);
                    Ok("yes".into())
                }
                Err(fusion_spend::Hold::Grant(g)) if g.state == "waiting" => Ok(g.id.to_string()),
                Err(h) => Err(h.message()),
            }
        }),
        answer: Arc::new(|id: &str| {
            if id == "yes" {
                return Some(true);
            }
            let id: i64 = id.parse().ok()?;
            let spend = fusion_spend::get()?;
            // gone from the book: treated as a no, so nothing starts unasked
            let Some(g) = spend.grant(id) else {
                return Some(false);
            };
            match g.state.as_str() {
                "waiting" => None,
                "yes" => {
                    // the OK this yes gives, for the machine's meter (its cap)
                    let u = fusion_spend::Use::new(g.kind, &g.service)
                        .what(&g.what)
                        .usd(g.usd);
                    if let Ok(go) = spend.ask(&g.scope, &u) {
                        keep_machine_go(&g.scope.node, go);
                    }
                    Some(true)
                }
                _ => Some(false),
            }
        }),
    }
}

/// The compute plugins installed: `{"id", "node", "name"}` each.
pub fn compute_list() -> Vec<Value> {
    let ps = with_bundled(home());
    listed(&ps, fusion_tune::speech::remote::GROUP)
}

/// The plugins with a node in `group`: `{"id", "node", "name", "needs"}` each, `needs` being what the Fine-tune
/// page asks for before it trains (see [`needs`]).
fn listed(ps: &Plugins, group: &str) -> Vec<Value> {
    ps.in_group(group)
        .into_iter()
        .map(|(id, node)| {
            let name = ps.get(&id).map(|p| p.name.clone()).unwrap_or_default();
            let needs = ps.get(&id).map(|p| needs(ps, p)).unwrap_or_default();
            json!({"id": id, "node": node, "name": name, "needs": needs})
        })
        .collect()
}

/// Whether a plugin setting must be set before its node can run: a secret or a text with no value, unless its
/// label calls it optional ("optional", "left empty: …", "only for …").
fn required(s: &fusion_plugins::Setting) -> bool {
    let label = s.label.to_lowercase();
    matches!(s.ty.as_str(), "secret" | "string")
        && !["optional", "left empty", "only for"]
            .iter()
            .any(|w| label.contains(w))
}

/// The required settings a plugin has no value for yet (`[{"key", "label", "secret"}]`, secrets first), so the
/// Fine-tune page can ask for them in place and save them when Train is pressed: no trip to Settings › Plugins.
pub fn needs(ps: &Plugins, p: &Plugin) -> Vec<Value> {
    let secrets = ps.home.secrets(&p.id);
    let saved = ps
        .home
        .config()
        .ok()
        .and_then(|c| c.settings.get(&p.id).cloned())
        .unwrap_or_default();
    let filled =
        |v: Option<&Value>| v.is_some_and(|v| !matches!(v, Value::Null) && v.as_str() != Some(""));
    let mut out: Vec<Value> = p
        .settings
        .iter()
        .filter(|(_, s)| required(s))
        .filter(|(k, s)| {
            if s.ty == "secret" {
                !filled(secrets.get(*k))
            } else {
                !filled(saved.get(*k)) && !filled(s.default.as_ref())
            }
        })
        .map(|(k, s)| json!({"key": k, "label": s.label, "secret": s.ty == "secret"}))
        .collect();
    out.sort_by_key(|v| v["secret"] != true);
    out
}

/// The fine-tuning plugins installed (a chat model fine-tuned on a dataset version): `{"id", "node", "name"}` each.
pub fn finetune_list() -> Vec<Value> {
    let ps = with_bundled(home());
    listed(&ps, fusion_tune::chat::GROUP)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn asks_only_for_the_settings_a_run_needs() {
        let s = |ty: &str, label: &str| fusion_plugins::Setting {
            ty: ty.into(),
            default: None,
            label: label.into(),
            choices: vec![],
        };
        assert!(required(&s("secret", "RunPod API key")));
        assert!(required(&s("string", "Resource group")));
        assert!(!required(&s(
            "secret",
            "S3 API key: access key (optional: only for jobs over 20 GB)"
        )));
        assert!(!required(&s(
            "string",
            "S3 address (left empty: the data center's)"
        )));
        assert!(!required(&s(
            "secret",
            "Session token (only for temporary keys)"
        )));
        assert!(!required(&s("number", "Stop after this many hours")));
        assert!(!required(&s("boolean", "Use spot capacity")));
    }

    #[test]
    fn reads_the_command_line() {
        assert_eq!(
            parse(&words("new hello --role extract --dir plugins")).unwrap(),
            New {
                id: "hello".into(),
                role: Role::Extract,
                dir: PathBuf::from("plugins")
            }
        );
        assert_eq!(
            parse(&words("new hello --role=sink")).unwrap().role,
            Role::Output
        );
        assert!(
            parse(&words("new hello"))
                .unwrap_err()
                .contains("which role")
        );
        assert!(parse(&words("new Hello --role make")).is_err());
        assert!(parse(&words("new a.b --role make")).is_err());
        assert!(
            parse(&words("new hello --role nope"))
                .unwrap_err()
                .contains("isn't a role")
        );
        assert!(parse(&words("bogus x")).is_err());
    }

    #[test]
    fn writes_a_starter_that_checks_and_refuses_to_overwrite() {
        // (temp_dir is TMPDIR: the gates set it to ~/scratch/tmp, never /tmp)
        // (pid and time: a folder left by an earlier run, maybe another user's on a shared runner, can't collide)
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let base =
            std::env::temp_dir().join(format!("fusion-plugin-new-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for role in Role::ALL {
            let n = New {
                id: format!("p-{role}"),
                role,
                dir: base.clone(),
            };
            let (folder, files) = write(&n).unwrap();
            assert_eq!(files.len(), 3);
            let yml = std::fs::read_to_string(folder.join("plugin.yml")).unwrap();
            let m: fusion_flow::manifest::PluginManifest =
                serde_json::from_value(fusion_flow::manifest::from_template_yaml(&yml).unwrap())
                    .unwrap();
            let specs = m.specs().unwrap();
            assert_eq!(specs[0].role, role);
            assert!(specs[0].kind.starts_with(&format!("plugin.p-{role}.")));
            assert!(write(&n).unwrap_err().contains("already there"));
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
