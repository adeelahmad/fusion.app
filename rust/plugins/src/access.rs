//! What a plugin may ask of Fusion's own API (ADR-162): the calls its `permissions.api` names
//! (`GET /api/resources/{id}`), and only the ones the owner allowed.
//!
//! - A pattern is a method and a path; `{x}` stands for one part of it, a last `*` for the rest.
//! - Some calls no plugin may have, whatever it asks ([`may_ask`]): settings, secrets, sign-in, other plugins,
//!   running code, approving, spending, storage, backups and the clipboard's history. A manifest that names one is refused.
//! - The owner's OK is kept by pattern (`allow_api` in plugins.json), so a new version that asks for more waits
//!   for a new OK.
//! - Three callers: a screen, through the app around it; a program of the plugin, with a
//!   token made for Fusion's run and handed over in its job (`server`); and anything else you give a token to
//!   (`fusion plugin token <id>`), kept as a SHA-256 in `<home>/plugin-tokens.json` and shown once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};

use fusion_flow::contract::{Job, Server};
use serde::{Deserialize, Serialize};

use crate::home::Home;
use crate::python::sha256_hex;

/// What every plugin token starts with, so a sign-in token is never mistaken for one.
pub const PREFIX: &str = "fpl_";
pub const FILE: &str = "plugin-tokens.json";

/// The parts of the API a plugin may read, and change.
const READ: [&str; 33] = [
    "activity",
    "approvals",
    "catch-up",
    "collections",
    "dashboard",
    "datasets",
    "day",
    "dictionary",
    "exports",
    "facts",
    "field-defs",
    "field-values",
    "fields",
    "files",
    "find",
    "flows",
    "graph",
    "homes",
    "info",
    "jobs",
    "kinds",
    "languages",
    "library",
    "notes",
    "ontology",
    "people",
    "pictures",
    "resources",
    "scenes",
    "search",
    "speakers",
    "tags",
    "words",
];
const CHANGE: [&str; 14] = [
    "collections",
    "datasets",
    "dictionary",
    "facts",
    "field-values",
    "fields",
    "files",
    "find",
    "highlights",
    "homes",
    "notes",
    "resources",
    "scenes",
    "search",
];

fn parts(path: &str) -> Vec<&str> {
    path.trim_start_matches('/').split('/').collect()
}

/// A pattern as its method and path; Err when no plugin may have it.
pub fn may_ask(pattern: &str) -> Result<(&str, &str), String> {
    let bad = || {
        format!(
            "`{pattern}` isn't a call: write the method and the path (GET /api/resources/{{id}})"
        )
    };
    let (method, path) = pattern.trim().split_once(' ').ok_or_else(bad)?;
    let path = path.trim();
    if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method)
        || !path.starts_with("/api/")
        || path.contains(['?', '#', '%', ' '])
        || parts(path)
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err(bad());
    }
    let top = parts(path).get(1).copied().unwrap_or("");
    let starts_a_run = method == "POST" && path == "/api/flows/{id}/runs";
    let ok = if method == "GET" {
        READ.contains(&top)
    } else {
        CHANGE.contains(&top) || starts_a_run
    };
    if !ok {
        return Err(format!("no plugin may call `{method} {path}`"));
    }
    Ok((method, path))
}

fn matches(pattern: &str, method: &str, path: &str) -> bool {
    let Ok((m, p)) = may_ask(pattern) else {
        return false;
    };
    let method = if method == "HEAD" { "GET" } else { method };
    if m != method {
        return false;
    }
    let (want, got) = (parts(p), parts(path));
    for (i, w) in want.iter().enumerate() {
        if *w == "*" && i + 1 == want.len() {
            return got.len() > i;
        }
        match got.get(i) {
            Some(g) if w == g || (w.starts_with('{') && w.ends_with('}') && !g.is_empty()) => {}
            _ => return false,
        }
    }
    want.len() == got.len()
}

/// Whether a call to `path` is one of `patterns`. A path with a dot part or an escaped slash or dot never is: it
/// could name another route once it's read.
pub fn allows(patterns: &[String], method: &str, path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    if ["%2f", "%5c", "%2e", "%00", "\\", "//"]
        .iter()
        .any(|b| low.contains(b))
        || parts(path).iter().any(|p| *p == "." || *p == "..")
    {
        return false;
    }
    patterns.iter().any(|p| matches(p, method, path))
}

/// The calls each plugin may make now, as the app last loaded them; the tokens made for this run.
static NOW: RwLock<BTreeMap<String, Vec<String>>> = RwLock::new(BTreeMap::new());
static RUN: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Takes what each plugin may call: what it asks for and the owner allowed.
pub fn set(now: BTreeMap<String, Vec<String>>) {
    *NOW.write().unwrap_or_else(PoisonError::into_inner) = now;
}

/// Whether the plugin may make this call now.
pub fn plugin_may(id: &str, method: &str, path: &str) -> bool {
    NOW.read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .is_some_and(|p| allows(p, method, path))
}

fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("no random numbers: {e}"))?;
    use std::fmt::Write as _;
    Ok(b.iter().fold(PREFIX.to_string(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// The token a plugin's programs get in their job, good until Fusion ends; None when it may call nothing.
pub fn run_token(id: &str) -> Option<String> {
    let any = NOW
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .is_some_and(|p| !p.is_empty());
    if !any {
        return None;
    }
    let mut run = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(t) = run.get(id) {
        return Some(t.clone());
    }
    let t = random().ok()?;
    run.insert(id.to_string(), t.clone());
    Some(t)
}

/// Where Fusion's API answers on this computer, once it does.
static SERVER: RwLock<Option<String>> = RwLock::new(None);

pub fn set_server(url: &str) {
    *SERVER.write().unwrap_or_else(PoisonError::into_inner) = Some(url.to_string());
}

/// A program's job, with Fusion's address and its token when its plugin may call anything.
pub fn with_server(plugin: &str, job: &Job) -> Job {
    let mut job = job.clone();
    let url = SERVER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if job.server.is_none()
        && let Some(url) = url
        && let Some(token) = run_token(plugin)
    {
        job.server = Some(Server { url, token });
    }
    job
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Tokens {
    /// By plugin id: the SHA-256 of its token.
    #[serde(flatten)]
    by_id: BTreeMap<String, String>,
}

fn file(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn tokens(home: &Path) -> Result<Tokens, String> {
    match std::fs::read_to_string(file(home)) {
        Ok(t) => serde_json::from_str(&t)
            .map_err(|e| format!("{} doesn't read: {e}", file(home).display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Tokens::default()),
        Err(e) => Err(format!("{}: {e}", file(home).display())),
    }
}

/// A new token for a plugin, in place of the one before: shown once, kept as its SHA-256. `on` false takes it away.
pub fn new_token(home: &Home, id: &str, on: bool) -> Result<Option<String>, String> {
    let mut t = tokens(&home.root)?;
    let made = if on { Some(random()?) } else { None };
    match &made {
        Some(m) => t.by_id.insert(id.to_string(), sha256_hex(m.as_bytes())),
        None => t.by_id.remove(id),
    };
    let text = serde_json::to_string_pretty(&t).map_err(|e| e.to_string())? + "\n";
    let tmp = file(&home.root).with_extension("json.new");
    crate::home::write_private(&tmp, &text)?;
    std::fs::rename(&tmp, file(&home.root))
        .map_err(|e| format!("{}: {e}", file(&home.root).display()))?;
    Ok(made)
}

/// The plugins with a token of their own.
pub fn with_token(home: &Path) -> Vec<String> {
    tokens(home)
        .map(|t| t.by_id.into_keys().collect())
        .unwrap_or_default()
}

/// The plugin a token is for.
pub fn plugin_of(home: &Path, token: &str) -> Option<String> {
    if !token.starts_with(PREFIX) {
        return None;
    }
    // (compared as hashes: how long it takes says nothing about the token)
    let hash = sha256_hex(token.as_bytes());
    let run = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((id, _)) = run.iter().find(|(_, t)| sha256_hex(t.as_bytes()) == hash) {
        return Some(id.clone());
    }
    drop(run);
    tokens(home)
        .ok()?
        .by_id
        .into_iter()
        .find(|(_, h)| *h == hash)
        .map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_no_plugin_may_ask() {
        for ok in [
            "GET /api/resources/{id}",
            "GET /api/files/*",
            "POST /api/flows/{id}/runs",
            "PATCH /api/files/{id}",
        ] {
            assert!(may_ask(ok).is_ok(), "{ok}");
        }
        for bad in [
            "GET /api/settings",
            "PUT /api/plugins/{id}/settings",
            "POST /api/python/run",
            "GET /api/mcp/token",
            "PUT /api/flows/{id}",
            "POST /api/approvals/{id}",
            "GET /api/*",
            "GET /api/{x}/y",
            "DELETE /api/storage/x",
            "GET /media/1",
            "get /api/files",
            "/api/files",
            "GET /api/files/../settings",
            "GET /api/files?x=1",
            "POST /api/sql",
            "GET /api/backups",
            "GET /api/clips",
            "POST /api/flows/runs/{run}/items/{item}/approve",
        ] {
            assert!(may_ask(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_calls_it_names() {
        let p: Vec<String> = [
            "GET /api/resources/{id}",
            "GET /api/people/*",
            "POST /api/files/{id}/notes",
        ]
        .map(String::from)
        .to_vec();
        assert!(allows(&p, "GET", "/api/resources/x12"));
        assert!(allows(&p, "HEAD", "/api/resources/x12"));
        assert!(allows(&p, "GET", "/api/people/a/b"));
        assert!(allows(&p, "POST", "/api/files/3/notes"));
        for (m, path) in [
            ("GET", "/api/resources"),
            ("GET", "/api/resources/"),
            ("GET", "/api/resources/x12/file"),
            ("DELETE", "/api/resources/x12"),
            ("GET", "/api/people"),
            ("GET", "/api/resources/.."),
            ("GET", "/api/resources/..%2fsettings"),
            ("GET", "/api/people/../settings"),
            ("GET", "/api/people/%2e%2e/settings"),
            ("GET", "/api/settings"),
        ] {
            assert!(!allows(&p, m, path), "{m} {path}");
        }
    }

    #[test]
    fn tokens_are_kept_as_hashes() -> Result<(), String> {
        let root =
            std::env::temp_dir().join(format!("fusion-plugin-tokens-{}", std::process::id()));
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let home = Home::new(&root);
        let one = new_token(&home, "a", true)?.unwrap_or_default();
        let two = new_token(&home, "a", true)?.unwrap_or_default();
        assert_eq!(
            plugin_of(&root, &one),
            None,
            "a new token takes the old one's place"
        );
        assert_eq!(plugin_of(&root, &two).as_deref(), Some("a"));
        let kept = std::fs::read_to_string(root.join(FILE)).unwrap_or_default();
        assert!(!kept.contains(&two), "the token itself isn't kept");
        new_token(&home, "a", false)?;
        assert_eq!(plugin_of(&root, &two), None);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
