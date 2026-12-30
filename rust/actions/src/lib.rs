//! Fusion's actions for AI agents (ADR-129): one registry of what the app can do, how risky each thing is, and what
//! a permission mode lets an agent do without asking.
//!
//! - [`registry::ACTIONS`]: named actions, one line each (a name, the route it calls, its parameters, its risk and
//!   how to undo it). A new feature gets a tool by adding its line there.
//! - [`routes()`]: every route of the API (rust/actions/routes.json, written by rust/tools/actions_routes.py from the
//!   web app's calls and the app's route lists), offered through the generic `fusion_api` tool (`find_actions` finds them),
//!   so a route with no line of its own is still in reach.
//! - [`never`]: routes no agent may call, whatever the mode: the ones that give permission (approvals, cost grants,
//!   budgets, plugins' and Python's approvals, the assistant's own settings), sign-in, secrets and tokens.
//! - [`Mode`] and [`decide`]: Ask for everything, Autopilot, Allow everything, as Claude Code's permission modes.
//!
//! Nothing here does I/O: the app runs the calls (rust/app/src/assistant.rs).

pub mod apps;
pub mod back;
mod find;
mod more;
pub mod registry;

pub use find::{Found, Meant, asks, closest, closest_pages, meant, page_asked, texts};

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// How much an action can do, which decides when an agent must ask first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Only reads Fusion's own data.
    Read,
    /// Reaches files, folders or a shell on this computer, outside Fusion's own data.
    Local,
    /// Changes something in Fusion that can be changed back.
    Change,
    /// Deletes, overwrites, sends or publishes: hard or impossible to take back.
    Destructive,
    /// Costs money (rented machines, paid training, paid services).
    Paid,
}

impl Risk {
    pub fn word(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Local => "local",
            Risk::Change => "change",
            Risk::Destructive => "destructive",
            Risk::Paid => "paid",
        }
    }

    /// What it means, for a person deciding.
    pub fn says(self) -> &'static str {
        match self {
            Risk::Read => "Reads your data in Fusion",
            Risk::Local => "Reaches files or runs commands on this computer",
            Risk::Change => "Changes something in Fusion",
            Risk::Destructive => "Deletes, overwrites, sends or publishes something",
            Risk::Paid => "Costs money",
        }
    }
}

/// How an action is undone: another action, called with the first one's arguments and the top-level fields of its
/// answer (so a new thing's `id` reaches the action that removes it); `rename` maps `to=from` pairs first.
#[derive(Debug, Clone, Copy)]
pub struct Undo {
    pub action: &'static str,
    /// `to=from` pairs, space separated: the undo's argument `to` takes the value of `from`.
    pub rename: &'static str,
}

/// A named action: a route of the API with a name, a description for the model, its parameters and its risk.
#[derive(Debug, Clone, Copy)]
pub struct Action {
    /// The tool's name (letters, digits and `_`).
    pub name: &'static str,
    /// Where it belongs (Search, People, Datasets...), for lists.
    pub area: &'static str,
    /// What it does, for the model (and the person, in Settings › Assistant).
    pub summary: &'static str,
    pub method: &'static str,
    /// The path, with `{x}` for the parts taken from the arguments.
    pub path: &'static str,
    /// The parameters besides the path's: `name` (a string), `name:integer`, `name:boolean`, `name:number`,
    /// `name:array`, `name:object`; a `!` at the end of one makes it required. Space separated.
    pub params: &'static str,
    pub risk: Risk,
    pub undo: Option<Undo>,
    /// What people say when they want it, `|` between ways: what finds it when no tool list can hold every action.
    pub say: &'static str,
    /// Arguments it has unless they're given (a JSON object), or "".
    pub with: &'static str,
    /// `id=collections`: the argument may be a name, looked up in that action's answer. `id=backups?`: it may also be
    /// left out when there's only one. Space separated.
    pub named: &'static str,
    /// `argument=what it is`, `;` between: said in the tool where the argument's name doesn't say it.
    pub parts: &'static str,
}

/// A registry line: `act(name, area, method, path, params, risk, summary)`.
pub const fn act(
    name: &'static str,
    area: &'static str,
    method: &'static str,
    path: &'static str,
    params: &'static str,
    risk: Risk,
    summary: &'static str,
) -> Action {
    Action {
        name,
        area,
        summary,
        method,
        path,
        params,
        risk,
        undo: None,
        say: "",
        with: "",
        named: "",
        parts: "",
    }
}

impl Action {
    /// What it does in a few words: its summary's first sentence, without what's in brackets.
    pub fn short(&self) -> String {
        let mut out = String::new();
        let mut deep = 0u32;
        for c in self.summary.chars() {
            match c {
                '(' => deep += 1,
                ')' => deep = deep.saturating_sub(1),
                ':' | '.' | ';' if deep == 0 => break,
                c if deep == 0 => out.push(c),
                _ => {}
            }
        }
        out.trim().replace("  ", " ")
    }

    /// It takes names or a body that must be read somewhere first: more than a small model gets right in one go.
    pub fn takes_reading(&self) -> bool {
        self.name == "settings_set"
            || self.summary.contains("(read ")
            || self.summary.contains(" body as ")
            || self.summary.contains("as the body")
    }

    /// The same action, undone by `action` (with `rename`'s `to=from` pairs).
    pub const fn undo(mut self, action: &'static str, rename: &'static str) -> Action {
        self.undo = Some(Undo { action, rename });
        self
    }

    /// What people say when they want this, `|` between ways.
    pub const fn say(mut self, phrases: &'static str) -> Action {
        self.say = phrases;
        self
    }

    /// Arguments it has unless they're given: a JSON object.
    pub const fn with(mut self, json: &'static str) -> Action {
        self.with = json;
        self
    }

    /// `argument=list action` pairs: the argument may be a name, looked up in that action's answer.
    pub const fn named(mut self, pairs: &'static str) -> Action {
        self.named = pairs;
        self
    }

    /// `argument=what it is` pairs, `;` between.
    pub const fn parts(mut self, pairs: &'static str) -> Action {
        self.parts = pairs;
        self
    }

    /// The arguments that may be names, each with the action whose answer lists them, and whether it may be left out
    /// when there's only one.
    pub fn names(&self) -> Vec<(&'static str, &'static str, bool)> {
        self.named
            .split_whitespace()
            .filter_map(|p| p.split_once('='))
            .map(|(a, l)| (a, l.trim_end_matches('?'), l.ends_with('?')))
            .collect()
    }

    /// The parts of the path taken from the arguments, in order.
    pub fn path_params(&self) -> Vec<&'static str> {
        path_params(self.path)
    }

    /// The tool, in OpenAI's function shape.
    pub fn spec(&self) -> Value {
        let mut props = Map::new();
        let mut required: Vec<String> = Vec::new();
        let names = self.names();
        for p in self.path_params() {
            let what = if names.iter().any(|(n, ..)| *n == p) {
                "its name or id"
            } else if p == "name" {
                "its name"
            } else {
                "its id, from the list"
            };
            props.insert(
                p.to_string(),
                json!({"type": "string", "description": what}),
            );
            required.push(p.to_string());
        }
        for (name, kind, needed) in parse_params(self.params) {
            let schema = match kind {
                "array" => json!({"type": "array", "items": {}}),
                "object" => json!({"type": "object"}),
                k if k.contains('|') => {
                    json!({"type": "string", "enum": k.split('|').collect::<Vec<_>>()})
                }
                k => json!({"type": k}),
            };
            props.insert(name.to_string(), schema);
            if needed && !required.iter().any(|r| r == name) {
                required.push(name.to_string());
            }
        }
        for (name, what) in self.parts.split(';').filter_map(|p| p.split_once('=')) {
            if let Some(p) = props.get_mut(name.trim()) {
                p["description"] = json!(what.trim());
            }
        }
        for (name, ..) in &names {
            if let Some(p) = props.get_mut(*name)
                && p.get("description").is_none()
            {
                p["description"] = json!("its name or id");
            }
        }
        // what it has already, and what's plain when there's only one, needn't be said
        let given = serde_json::from_str::<Value>(self.with).unwrap_or_default();
        required
            .retain(|r| given.get(r).is_none() && !names.iter().any(|(n, _, one)| n == r && *one));
        let mut about = self.summary.to_string();
        if let Some(u) = self.undo {
            about.push_str(&format!(" (can be undone: {})", u.action));
        }
        if self.risk != Risk::Read {
            about.push_str(&format!(" [{}]", self.risk.says()));
        }
        json!({"type": "function", "function": {"name": self.name, "description": about,
            "parameters": {"type": "object", "properties": props, "required": required,
                           "additionalProperties": true}}})
    }

    /// The request this action makes with these arguments.
    pub fn request(&self, args: &Value) -> Result<Call, String> {
        let mut all = serde_json::from_str::<Value>(self.with)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if let Some(given) = args.as_object() {
            all.extend(given.clone());
        }
        // ("{about}" inside a fixed argument is the argument of that name, which isn't sent itself; one that isn't
        // given is left out)
        for (name, ..) in parse_params(self.params) {
            let mark = format!("{{{name}}}");
            if self.with.contains(&format!("\"{mark}\"")) {
                let given = all.remove(name);
                all.values_mut()
                    .for_each(|v| put_in(v, &mark, given.as_ref()));
            }
        }
        Call::build(
            self.method,
            self.path,
            &Value::Object(all),
            &self.path_params(),
        )
    }
}

/// `{a}` parts of a path.
pub fn path_params(path: &'static str) -> Vec<&'static str> {
    path.split('/')
        .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
        .collect()
}

/// `name:type!` items: (name, JSON type, required).
pub fn parse_params(params: &str) -> Vec<(&str, &str, bool)> {
    params
        .split_whitespace()
        .map(|p| {
            let (p, needed) = match p.strip_suffix('!') {
                Some(p) => (p, true),
                None => (p, false),
            };
            let (name, kind) = p.split_once(':').unwrap_or((p, "string"));
            let kind = match kind {
                "int" => "integer",
                "bool" => "boolean",
                "str" => "string",
                k => k,
            };
            (name, kind, needed)
        })
        .collect()
}

/// A request to the API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub method: String,
    /// The path, its parts filled in and percent-encoded.
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
}

impl Call {
    /// The request for `method path` with `args`: the path's `{x}` parts from the arguments of those names; the rest go
    /// in the query (GET, DELETE) or the JSON body (the others).
    pub fn build(method: &str, path: &str, args: &Value, params: &[&str]) -> Result<Call, String> {
        let empty = Map::new();
        let args = args.as_object().unwrap_or(&empty);
        let mut filled = Vec::new();
        for seg in path.split('/') {
            match seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                Some(name) => {
                    let v = args
                        .get(name)
                        .map(scalar)
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| format!("{name} is needed: it's part of the address"))?;
                    if v == "." || v == ".." {
                        return Err(format!("{name} can't be {v}"));
                    }
                    filled.push(encode(&v));
                }
                None => filled.push(seg.to_string()),
            }
        }
        let rest: Map<String, Value> = args
            .iter()
            .filter(|(k, _)| !params.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let method = method.to_ascii_uppercase();
        let (query, body) = if method == "GET" || method == "DELETE" {
            let mut q = Vec::new();
            for (k, v) in &rest {
                match v {
                    Value::Null => {}
                    Value::Array(items) => q.extend(items.iter().map(|i| (k.clone(), scalar(i)))),
                    v => q.push((k.clone(), scalar(v))),
                }
            }
            (q, None)
        } else {
            (Vec::new(), Some(Value::Object(rest)))
        };
        Ok(Call {
            method,
            path: filled.join("/"),
            query,
            body,
        })
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// `a=1&b=x%20y`: a query, each name and value percent-encoded.
pub fn query_string(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

impl Call {
    /// The path and its query, as a request's address.
    pub fn uri(&self) -> String {
        if self.query.is_empty() {
            self.path.clone()
        } else {
            format!("{}?{}", self.path, query_string(&self.query))
        }
    }
}

/// Percent-encoding for one path segment.
pub(crate) fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A route of the API, as rust/actions/routes.json lists it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Route {
    pub method: String,
    pub path: String,
    /// Names the web app sends it in the query.
    pub query: Vec<String>,
    /// Names the web app sends it in the body.
    pub body: Vec<String>,
}

#[derive(Deserialize, Default)]
struct RoutesFile {
    routes: Vec<Route>,
}

static ROUTES: LazyLock<Vec<Route>> = LazyLock::new(|| {
    serde_json::from_str::<RoutesFile>(include_str!("../routes.json"))
        .map(|f| f.routes)
        .unwrap_or_default()
});

/// Every route of the API (the generated list).
pub fn routes() -> &'static [Route] {
    &ROUTES
}

/// A page of the app, as rust/actions/pages.json lists it (from the web app's own lists).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Page {
    pub href: String,
    pub label: String,
    /// Its other name: a place and its first page are one address.
    #[serde(default)]
    pub also: String,
    pub about: String,
    /// What can be done there, and other names for it.
    pub words: String,
}

#[derive(Deserialize, Default)]
struct PagesFile {
    pages: Vec<Page>,
}

static PAGES: LazyLock<Vec<Page>> = LazyLock::new(|| {
    serde_json::from_str::<PagesFile>(include_str!("../pages.json"))
        .map(|f| f.pages)
        .unwrap_or_default()
});

/// Every page of the app (the generated list).
pub fn pages() -> &'static [Page] {
    &PAGES
}

/// The path with each `{x}` part as `{}` (two routes are the same when their shapes are).
pub fn shape(path: &str) -> String {
    path.split('/')
        .map(|s| if s.starts_with('{') { "{}" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether a concrete path (`/api/collections/12`) fits a route's path (`/api/collections/{id}`).
pub fn fits(route: &str, path: &str) -> bool {
    let a: Vec<&str> = route.split('/').collect();
    let b: Vec<&str> = path.split('/').collect();
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(r, p)| r.starts_with('{') || r.eq_ignore_ascii_case(p))
}

/// The listed route a concrete call fits, if any.
pub fn route_of(method: &str, path: &str) -> Option<&'static Route> {
    let path = path.split('?').next().unwrap_or(path);
    routes()
        .iter()
        .find(|r| r.method.eq_ignore_ascii_case(method) && fits(&r.path, path))
}

/// Why no agent may call this route, whatever the mode; None: it may (with the mode's permission).
pub fn never(method: &str, path: &str) -> Option<&'static str> {
    let p = path.split('?').next().unwrap_or(path).to_ascii_lowercase();
    let m = method.to_ascii_uppercase();
    if !p.starts_with("/api/") || p.contains("/../") || p.ends_with("/..") {
        return Some("only Fusion's own /api routes can be called");
    }
    let seg: Vec<&str> = p.split('/').collect();
    let has = |w: &str| seg.contains(&w);
    if p.starts_with("/api/mail/drafts") && has("send") {
        return Some("only you send email to other people: an AI may write the draft");
    }
    if p.starts_with("/api/assistant") {
        return Some(
            "the assistant's own settings and permissions are for you to change, not the AI",
        );
    }
    if p.starts_with("/api/approvals/") && m != "GET" {
        return Some("answering an approval is yours to do");
    }
    if p == "/api/routines/record" && m == "POST" {
        return Some("recording what's pressed and typed is started by a person, on the page");
    }
    if p == "/api/routines/run/answer" {
        return Some("what a task asks before a step is yours to answer");
    }
    if p == "/api/browsers" && m == "POST" {
        // (its code has to be compared with the one in the browser)
        return Some("a browser is let in only by you, on Fusion's own page");
    }
    if p.starts_with("/api/storage/asks") {
        return Some("what an AI app asks to remove from Storage is yours to answer");
    }
    if p == "/api/push/devices" {
        // (whoever adds one is sent what the notices say)
        return Some("a phone or browser is told of notices only once you turn it on there");
    }
    if p.starts_with("/api/spend/grants")
        || (p.starts_with("/api/spend/budgets") && m != "GET")
        || (p.starts_with("/api/spend/prices") && m != "GET")
    {
        return Some("cost approvals, budgets and prices are yours to set");
    }
    if (p.starts_with("/api/plugins/")
        && (p.ends_with("/allow") || p.ends_with("/install") || has("as")))
        || p == "/api/python/approve"
        || p == "/api/python/settings"
        || (p.starts_with("/api/python/packages") && m != "GET")
    {
        return Some("letting code run is yours to allow");
    }
    if (p.starts_with("/api/login") && !p.starts_with("/api/logins"))
        || p.starts_with("/api/logout")
        || p.starts_with("/api/mcp/oauth")
        || has("token")
        || has("secret")
        || has("secrets")
        || has("secret-store")
        || has("password")
        || has("passphrase")
        || has("keys")
        || has("function-keys")
    {
        return Some("sign-in, tokens and secrets stay out of the AI's reach");
    }
    if m != "GET" && (p == "/api/backups/places" || p == "/api/backups/recovery") {
        // (the answers show the recovery key)
        return Some("the recovery key of your backups is shown to you, never to an AI");
    }
    if p == "/api/backups/gpg" || p == "/api/backups/passphrase" {
        return Some("what opens your backups is yours alone to choose");
    }
    if p.starts_with("/api/mesh/phone") {
        return Some("a device's private key stays out of the AI's reach");
    }
    if p == "/api/files/empty" || (m == "DELETE" && p.starts_with("/api/files/versions/")) {
        return Some(
            "deleting files and earlier versions for good is yours to do, on the Files page",
        );
    }
    if p == "/api/triage/delete/confirm" {
        return Some("deleting files for good needs the words typed by you");
    }
    if p.starts_with("/api/encryption") && m != "GET" {
        return Some("locking the archive, and its recovery key, are yours alone");
    }
    if p.starts_with("/api/phones") {
        // (the list carries the pairing code while one waits)
        return Some("which phones may reach Fusion is yours to set");
    }
    if p.starts_with("/api/usage-stats") && m != "GET" {
        return Some("sharing usage statistics is your choice");
    }
    if p.starts_with("/api/feature-use") && m != "GET" {
        return Some("what you say worked for you, and whether use is counted, are yours to say");
    }
    if p.starts_with("/api/ask/settings") && m != "GET" {
        return Some("which models and sources the AI may use is yours to set");
    }
    if p.starts_with("/api/papers") && has("show") {
        return Some("the numbers you hide on a document are shown to you, never to an AI");
    }
    if p.starts_with("/api/clips")
        && !matches!(p.as_str(), "/api/clips/pause" | "/api/clips/resume")
    {
        // (pausing and resuming say only whether it's paused)
        return Some("what you copy is yours alone: no AI reads the clipboard history");
    }
    if p.starts_with("/api/spotlight") {
        // (its answers have what you copied)
        return Some("the box that finds everything is yours; the AI has its own search");
    }
    if p.starts_with("/api/logins")
        && !matches!(
            (m.as_str(), p.as_str()),
            ("GET", "/api/logins/point") | ("POST", "/api/logins/lock")
        )
    {
        // (pointing to a login gives its name and site, never what's in it)
        return Some("your password manager, and what may sign in with it, are yours alone");
    }
    if p.starts_with("/api/recorder") {
        return Some("cameras, microphones and screens are turned on by you, never by an AI");
    }
    if matches!(p.as_str(), "/api/pilot/settings" | "/api/pilot/allow") {
        return Some("whether Fusion may use your apps is yours to set, at the computer");
    }
    if p.starts_with("/api/sync") {
        return Some("what your devices share, and its passphrase, are yours to set");
    }
    if p.starts_with("/api/remote-app") {
        return Some("who may sign in to Fusion is yours to set");
    }
    if p == "/api/app-keys" && m == "POST" {
        // (the answer is the key)
        return Some("a key for another app is shown to you, never to an AI");
    }
    if p.starts_with("/api/mcp") && m != "GET" {
        return Some("who may reach Fusion from outside is yours to set");
    }
    None
}

/// Names in a body that hold a secret.
const SECRET: [&str; 9] = [
    "secret",
    "token",
    "password",
    "passphrase",
    "pass",
    "api_key",
    "apikey",
    "private_key",
    "recovery_key",
];

/// Whether a body carries a secret (a password, a token, a key): the person types those in Fusion, never in a chat,
/// where a model, its provider and the conversation's history would keep them.
pub fn holds_secret(body: &Value) -> bool {
    match body {
        Value::Object(m) => m.iter().any(|(k, v)| {
            let k = k.to_ascii_lowercase();
            let named = SECRET.iter().any(|s| {
                k == *s || k.ends_with(&format!("_{s}")) || k.starts_with(&format!("{s}_"))
            }) || k.contains("access_key")
                || k.contains("secret");
            (named && v.as_str().is_some_and(|t| !t.trim().is_empty())) || holds_secret(v)
        }),
        Value::Array(a) => a.iter().any(holds_secret),
        _ => false,
    }
}

/// Settings that decide where data goes, which programs run and who can reach Fusion.
fn far_reaching(setting: &str) -> bool {
    const ENDS: [&str; 7] = ["_url", "_bin", "_path", "_host", "_port", "_dir", "_args"];
    const NAMES: [&str; 14] = [
        "ai_provider",
        "embed_provider",
        "embed_model",
        "db",
        "root",
        "auto_install",
        "api_socket",
        "rclone_config",
        "node_enabled",
        "node_inbox",
        "peer_remotes",
        "sql_console",
        "repair_tools",
        "archive_store",
    ];
    ENDS.iter().any(|e| setting.ends_with(e)) || NAMES.contains(&setting)
}

/// The risk of a call with what it carries: changing where data goes, which programs run or who can reach Fusion
/// always asks first, though it's one more setting. So does an event whose guests are told.
pub fn call_risk(method: &str, path: &str, body: &Value) -> Risk {
    let risk = route_risk(method, path);
    let p = path.split('?').next().unwrap_or(path);
    if risk == Risk::Change
        && p.eq_ignore_ascii_case("/api/settings")
        && body
            .as_object()
            .is_some_and(|m| m.keys().any(|k| far_reaching(k)))
    {
        return Risk::Destructive;
    }
    // (its guests are emailed, and an email isn't taken back)
    let says = |k: &str| match &body[k] {
        Value::Null | Value::Bool(false) => false,
        Value::Array(all) => !all.is_empty(),
        _ => true,
    };
    if risk == Risk::Change
        && (p.starts_with("/api/calendar/events") || p == "/api/calendar/undo")
        && (says("tell") || says("guests"))
    {
        return Risk::Destructive;
    }
    risk
}

/// Words in a path that mean money.
const PAID: [&str; 6] = ["train", "rent", "pools", "machines", "remote", "gpu"];
/// Words in a path that mean something hard to take back.
const HARD: [&str; 14] = [
    "delete", "remove", "forget", "reset", "prune", "publish", "restore", "send", "revert", "wipe",
    "purge", "rollback", "share", "confirm",
];
/// Words in a path that reach this computer's files.
const LOCAL: [&str; 9] = [
    "browse", "folders", "watch", "storage", "backups", "open", "python", "install", "trust",
];

/// How risky a route is, from its method and the words in its path.
pub fn risk_of(method: &str, path: &str) -> Risk {
    let m = method.to_ascii_uppercase();
    let p = path.to_ascii_lowercase();
    let words: Vec<&str> = p
        .split(['/', '-', '_', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    let any = |list: &[&str]| words.iter().any(|w| list.contains(w));
    if m != "GET" && any(&PAID) {
        return Risk::Paid;
    }
    if m == "DELETE" || (m != "GET" && any(&HARD)) {
        return Risk::Destructive;
    }
    if any(&LOCAL) {
        return Risk::Local;
    }
    if m == "GET" { Risk::Read } else { Risk::Change }
}

/// The risk of a call to a route: a named action's own, when one calls the same route; otherwise [`risk_of`].
pub fn route_risk(method: &str, path: &str) -> Risk {
    let path = path.split('?').next().unwrap_or(path);
    all()
        .find(|a| a.method.eq_ignore_ascii_case(method) && fits(a.path, path))
        .map_or_else(|| risk_of(method, path), |a| a.risk)
}

/// The risk of one of Ask's own tools (the chat's: search, read, the shell, fixes).
pub fn builtin_risk(tool: &str) -> Risk {
    match tool {
        "bash" | "read_file" | "search_files" | "list_folder" | "run_command" => Risk::Local,
        "fix_line"
        | "fix_words"
        | "graph_fix"
        | "graph_merge"
        | "graph_link"
        | "undo_fix"
        | "add_to_collection"
        | "remove_from_collection"
        | "name_collection" => Risk::Change,
        "graph_forget" => Risk::Destructive,
        _ => Risk::Read,
    }
}

/// How much an agent may do without asking (Settings › Assistant, and in the chat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Asks before every step (a step allowed for the conversation isn't asked again).
    Ask,
    /// Reads and changes that can be undone go ahead; files and commands on this computer (the first time in a
    /// conversation), deletes and paid steps ask.
    #[default]
    Autopilot,
    /// Nothing asks. Budgets still stop what goes over them.
    Everything,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Autopilot => "autopilot",
            Mode::Everything => "everything",
        }
    }

    pub fn from_word(w: &str) -> Option<Mode> {
        match w.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Mode::Ask),
            "autopilot" | "auto" => Some(Mode::Autopilot),
            "everything" | "all" | "dangerous" => Some(Mode::Everything),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Ask => "Ask for everything",
            Mode::Autopilot => "Autopilot",
            Mode::Everything => "Allow everything",
        }
    }
}

/// What to do with a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Run,
    Ask,
}

/// Whether a step of this risk runs now or asks first. `allowed`: the person already allowed it for this
/// conversation (see [`grant_key`]). A paid step asks each time, unless everything is allowed.
pub fn decide(mode: Mode, risk: Risk, allowed: bool) -> Need {
    match mode {
        Mode::Everything => Need::Run,
        _ if risk == Risk::Paid => Need::Ask,
        _ if allowed => Need::Run,
        Mode::Autopilot if matches!(risk, Risk::Read | Risk::Change) => Need::Run,
        _ => Need::Ask,
    }
}

/// The same once the model read something that gives orders to an AI: whatever isn't only a look asks, though it was
/// allowed before. Someone who said that nothing asks still isn't asked.
pub fn decide_wary(mode: Mode, risk: Risk) -> Need {
    match mode {
        Mode::Autopilot if risk != Risk::Read => Need::Ask,
        m => decide(m, risk, false),
    }
}

/// What "allow for this conversation" covers: every reach to this computer's files and commands at once (the
/// first time is what asks), otherwise this one tool (for `fusion_api`, this one route).
pub fn grant_key(tool: &str, risk: Risk, route: Option<(&str, &str)>) -> String {
    if risk == Risk::Local {
        return "local".into();
    }
    match route {
        Some((m, p)) => format!("{tool} {} {}", m.to_ascii_uppercase(), shape(p)),
        None => tool.to_string(),
    }
}

/// What a person says yes to every time, in every mode, by its [`grant_key`]: the export has everything there is, readable
/// by anyone, so words hidden in an email must never start one (ADR-219).
pub fn every_time(key: &str) -> bool {
    ["export_everything", "fusion_api POST /api/everything"].contains(&key)
}

/// Every named action.
pub fn all() -> impl Iterator<Item = &'static Action> {
    registry::ACTIONS.iter().chain(more::MORE)
}

/// The action of this name.
pub fn action(name: &str) -> Option<&'static Action> {
    all().find(|a| a.name == name)
}

/// The generic tools: `find_actions` finds what the tools at hand don't do (named actions, then routes), `do_action`
/// does a named action, `fusion_api` calls a route.
pub fn generic_specs() -> Vec<Value> {
    vec![
        json!({"type": "function", "function": {"name": "find_actions",
            "description": "Find what else Fusion can do, when no tool here does it: say what you want done in a few words. Returns named actions (do one with do_action) and routes of Fusion's API (call one with fusion_api), with what each takes and its risk.",
            "parameters": {"type": "object", "properties": {
                "find": {"type": "string", "description": "what to do, in a few words, like 'rename a workflow' or 'mesh devices'"}},
                "required": ["find"]}}}),
        json!({"type": "function", "function": {"name": "do_action",
            "description": "Do an action that find_actions found, by its name.",
            "parameters": {"type": "object", "properties": {
                "action": {"type": "string", "description": "the action's name"},
                "args": {"type": "object", "description": "what it takes"}},
                "required": ["action"]}}}),
        json!({"type": "function", "function": {"name": "fusion_api",
            "description": "Call any route of Fusion's API (find them with find_actions): GET reads; the others change things and may ask the person first. Read a list (GET) before changing something in it, to learn the names and ids.",
            "parameters": {"type": "object", "properties": {
                "method": {"type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"]},
                "path": {"type": "string", "description": "like /api/collections/12"},
                "query": {"type": "object", "description": "the query's names and values"},
                "body": {"type": "object", "description": "the JSON body (POST, PUT, PATCH)"}},
                "required": ["method", "path"]}}}),
    ]
}

/// An action as one line for the model: its name, what it takes, what it does.
pub fn action_line(a: &Action) -> String {
    let mut takes: Vec<String> = a.path_params().iter().map(|p| format!("{p}!")).collect();
    takes.extend(a.params.split_whitespace().map(str::to_string));
    format!(
        "{}({}) [{}]: {}",
        a.name,
        takes.join(", "),
        a.risk.word(),
        a.summary
    )
}

/// The routes whose path holds all these words (and the method, when given), best first, at most `limit`.
pub fn find_routes(words: &str, method: &str, limit: usize) -> Vec<&'static Route> {
    let words: Vec<String> = words
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let mut hits: Vec<(usize, &Route)> = routes()
        .iter()
        .filter(|r| method.is_empty() || r.method.eq_ignore_ascii_case(method))
        .filter(|r| never(&r.method, &r.path).is_none())
        .filter_map(|r| {
            let hay = format!("{} {}", r.path, r.body.join(" ")).to_ascii_lowercase();
            let n = words.iter().filter(|w| hay.contains(w.as_str())).count();
            (n == words.len() || (n > 0 && words.len() > 2)).then_some((n, r))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.path.len().cmp(&b.1.path.len())));
    hits.into_iter().take(limit).map(|(_, r)| r).collect()
}

/// A route as one line for the model.
pub fn route_line(r: &Route) -> String {
    let mut s = format!(
        "{} {} [{}]",
        r.method,
        r.path,
        risk_of(&r.method, &r.path).word()
    );
    if !r.query.is_empty() {
        s.push_str(&format!(" query: {}", r.query.join(", ")));
    }
    if !r.body.is_empty() {
        s.push_str(&format!(" body: {}", r.body.join(", ")));
    }
    if let Some(a) = all().find(|a| a.method == r.method && shape(a.path) == shape(&r.path)) {
        s.push_str(&format!(" (tool {})", a.name));
    }
    s
}

/// `given` wherever a value says `mark`; with nothing given, an object's key that says it is left out.
fn put_in(v: &mut Value, mark: &str, given: Option<&Value>) {
    match v {
        Value::String(s) if s == mark => *v = given.cloned().unwrap_or_default(),
        Value::Array(a) => a.iter_mut().for_each(|v| put_in(v, mark, given)),
        Value::Object(m) => {
            if given.is_none() {
                m.retain(|_, v| v.as_str() != Some(mark));
            }
            m.values_mut().for_each(|v| put_in(v, mark, given));
        }
        _ => {}
    }
}

/// The arguments an undo is called with: the action's, the answer's top-level fields over them, then `rename`
/// (moved, not copied: putting a tag back mustn't also take it off).
pub fn undo_args(undo: &Undo, args: &Value, answer: &Value) -> Value {
    let mut out = args.as_object().cloned().unwrap_or_default();
    if let Some(a) = answer.as_object() {
        for (k, v) in a {
            if !v.is_object() && !v.is_array() {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    for pair in undo.rename.split_whitespace() {
        // (a list of the answer's goes only where it's named: the entries that putting in the trash made)
        if let Some((to, from)) = pair.split_once('=')
            && let Some(v) = answer
                .get(from)
                .filter(|v| v.is_array())
                .cloned()
                .or_else(|| out.remove(from))
        {
            out.insert(to.to_string(), v);
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests;
