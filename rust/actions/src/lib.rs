//! Fusion's actions for AI agents (ADR-129): one registry of what the app can do, how risky each thing is, and what
//! a permission mode lets an agent do without asking.
//!
//! - [`registry::ACTIONS`]: named actions, one line each (a name, the route it calls, its parameters, its risk and
//!   how to undo it). A new feature gets a tool by adding its line there.
//! - [`routes()`]: every route of the API (rust/actions/routes.json, written by rust/tools/actions_routes.py from the
//!   web app's calls and the app's route lists), offered through the generic `fusion_api` and `fusion_routes` tools,
//!   so a route with no line of its own is still in reach.
//! - [`never`]: routes no agent may call, whatever the mode: the ones that give permission (approvals, cost grants,
//!   budgets, plugins' and Python's approvals, the assistant's own settings), sign-in, secrets and tokens.
//! - [`Mode`] and [`decide`]: Ask for everything, Autopilot, Allow everything, as Claude Code's permission modes.
//!
//! Nothing here does I/O: the app runs the calls (rust/app/src/assistant.rs).

pub mod registry;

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
    }
}

impl Action {
    /// The same action, undone by `action` (with `rename`'s `to=from` pairs).
    pub const fn undo(mut self, action: &'static str, rename: &'static str) -> Action {
        self.undo = Some(Undo { action, rename });
        self
    }

    /// The parts of the path taken from the arguments, in order.
    pub fn path_params(&self) -> Vec<&'static str> {
        path_params(self.path)
    }

    /// The tool, in OpenAI's function shape.
    pub fn spec(&self) -> Value {
        let mut props = Map::new();
        let mut required: Vec<String> = Vec::new();
        for p in self.path_params() {
            props.insert(
                p.to_string(),
                json!({"type": "string", "description": "part of the address"}),
            );
            required.push(p.to_string());
        }
        for (name, kind, needed) in parse_params(self.params) {
            let schema = match kind {
                "array" => json!({"type": "array", "items": {}}),
                "object" => json!({"type": "object"}),
                k => json!({"type": k}),
            };
            props.insert(name.to_string(), schema);
            if needed {
                required.push(name.to_string());
            }
        }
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
        Call::build(self.method, self.path, args, &self.path_params())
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
#[derive(Debug, Clone, PartialEq)]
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
fn encode(s: &str) -> String {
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
    if p.starts_with("/api/assistant") {
        return Some(
            "the assistant's own settings and permissions are for you to change, not the AI",
        );
    }
    if p.starts_with("/api/approvals/") && m != "GET" {
        return Some("answering an approval is yours to do");
    }
    if p.starts_with("/api/spend/grants")
        || (p.starts_with("/api/spend/budgets") && m != "GET")
        || (p.starts_with("/api/spend/prices") && m != "GET")
    {
        return Some("cost approvals, budgets and prices are yours to set");
    }
    if (p.starts_with("/api/plugins/") && (p.ends_with("/allow") || p.ends_with("/install")))
        || p == "/api/python/approve"
        || p == "/api/python/settings"
    {
        return Some("letting code run is yours to allow");
    }
    if p.starts_with("/api/login")
        || p.starts_with("/api/logout")
        || p.starts_with("/api/mcp/oauth")
        || has("token")
        || has("secret")
        || has("secrets")
        || has("secret-store")
        || has("password")
        || has("keys")
    {
        return Some("sign-in, tokens and secrets stay out of the AI's reach");
    }
    if p.starts_with("/api/phones") {
        // (the list carries the pairing code while one waits)
        return Some("which phones may reach Fusion is yours to set");
    }
    if p.starts_with("/api/usage-stats") && m != "GET" {
        return Some("sharing usage statistics is your choice");
    }
    if p.starts_with("/api/ask/settings") && m != "GET" {
        return Some("which models and sources the AI may use is yours to set");
    }
    if p.starts_with("/api/clips") {
        return Some("what you copy is yours alone: no AI reads the clipboard history");
    }
    if p.starts_with("/api/sync") {
        return Some("what your devices share, and its passphrase, are yours to set");
    }
    if p.starts_with("/api/remote-app") {
        return Some("who may sign in to Fusion is yours to set");
    }
    if p.starts_with("/api/mcp") && m != "GET" {
        return Some("who may reach Fusion from outside is yours to set");
    }
    None
}

/// Words in a path that mean money.
const PAID: [&str; 6] = ["train", "rent", "pools", "machines", "remote", "gpu"];
/// Words in a path that mean something hard to take back.
const HARD: [&str; 12] = [
    "delete", "remove", "forget", "reset", "prune", "publish", "restore", "send", "revert", "wipe",
    "purge", "rollback",
];
/// Words in a path that reach this computer's files.
const LOCAL: [&str; 6] = ["browse", "folders", "watch", "storage", "backups", "open"];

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
    registry::ACTIONS
        .iter()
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

/// The action of this name.
pub fn action(name: &str) -> Option<&'static Action> {
    registry::ACTIONS.iter().find(|a| a.name == name)
}

/// The generic tools over every route: `fusion_routes` finds routes, `fusion_api` calls one.
pub fn generic_specs() -> Vec<Value> {
    vec![
        json!({"type": "function", "function": {"name": "fusion_routes",
            "description": "Find routes of Fusion's API for what no named tool does: words in the path (like 'datasets versions', 'graph merge', 'mesh'), or an area. Returns each route's method, path, the names it takes and its risk. Call one with fusion_api.",
            "parameters": {"type": "object", "properties": {
                "find": {"type": "string", "description": "words in the route's path"},
                "method": {"type": "string", "description": "GET, POST, PUT, PATCH or DELETE"}},
                "required": ["find"]}}}),
        json!({"type": "function", "function": {"name": "fusion_api",
            "description": "Call any route of Fusion's API (find them with fusion_routes): GET reads; the others change things and may ask the person first. Read a list (GET) before changing something in it, to learn the names and ids.",
            "parameters": {"type": "object", "properties": {
                "method": {"type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"]},
                "path": {"type": "string", "description": "like /api/collections/12"},
                "query": {"type": "object", "description": "the query's names and values"},
                "body": {"type": "object", "description": "the JSON body (POST, PUT, PATCH)"}},
                "required": ["method", "path"]}}}),
    ]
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
    if let Some(a) = registry::ACTIONS
        .iter()
        .find(|a| a.method == r.method && shape(a.path) == shape(&r.path))
    {
        s.push_str(&format!(" (tool {})", a.name));
    }
    s
}

/// The arguments an undo is called with: the action's, the answer's top-level fields over them, then `rename`.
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
        if let Some((to, from)) = pair.split_once('=')
            && let Some(v) = out.get(from).cloned()
        {
            out.insert(to.to_string(), v);
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests;
