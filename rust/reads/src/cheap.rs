//! The cheap model (ADR-123): a second, cheap chat model for bulk work, beside the main one in Settings › AI.
//!
//! Bulk work is many small, simple calls: cleaning up the graph's names (ADR-096), guessing labels, kinds and
//! homes, making questions and answers from passages, and ranking or judging at scale when nobody has time to.
//! A small model does these well enough and costs a fraction of the main one. It is either hosted (DeepSeek, or any
//! OpenAI-compatible server) or local through Ollama (the same requests; only the address changes), so it is one
//! setting, never a new kind of node.
//!
//! - **Where it is kept:** `<home>/cheap-model.json` (`on`, `provider`, `base_url`, `model`, `use_for`); the key in
//!   the secret store as `cheap-model-secrets.json` (`api_key`), never in the settings file.
//! - **What it is for:** `use_for` lists the tasks ([`TASKS`]): `names`, `labels`, `qa`, `rank`. A task that isn't
//!   listed, or a cheap model that is off or not ready, uses the main model as before.
//! - **What it costs (ADR-112):** its calls go through the same guard and ledger as every model call, as endpoint
//!   `cheap`. A hosted model's price is the user's own (`endpoints.cheap` in `prices.json`) or the default table's
//!   (DeepSeek is in it). A local model would count as free, so it gets a price too: [`LOCAL_USD_PER_100K`] per
//!   100,000 tokens unless the user sets theirs, written to `endpoints.cheap`, so local use is metered as well.
//! - **Nodes:** a node with `endpoint: "cheap"` uses it; the bulk nodes use it by themselves when it is on for
//!   their task and they name no model of their own.

use std::path::{Path, PathBuf};

use fusion_config::Settings;
use serde_json::{Map, Value, json};

use crate::llm::{Client, LlmError};

/// The endpoint's name in the spend ledger, in `prices.json` and in a node's `endpoint`.
pub const ENDPOINT: &str = "cheap";
/// The settings file in the home folder.
pub const FILE: &str = "cheap-model.json";
/// Its key, in the secret store.
pub const SECRETS: &str = "cheap-model-secrets.json";
/// The bulk tasks it can do, as `use_for` names them.
pub const TASKS: [&str; 4] = ["names", "labels", "qa", "rank"];
/// What a local model's use is counted at unless the user says otherwise: USD per 100,000 tokens (in or out). A
/// rough cost of the computer's power and wear; the user changes it in Settings › AI.
pub const LOCAL_USD_PER_100K: f64 = 0.01;

/// The providers it can be, with their default server and model: `deepseek` (hosted, OpenAI-compatible), `ollama`
/// (local), `fusion` (Fusion's own small model), `custom` (any OpenAI-compatible server).
pub const PROVIDERS: [(&str, &str, &str); 4] = [
    ("deepseek", "https://api.deepseek.com/v1", "deepseek-chat"),
    ("ollama", "http://localhost:11434/v1", "deepseek-r1:8b"),
    ("fusion", "", crate::llm::BUILTIN_MODEL),
    ("custom", "", ""),
];

/// The environment variables a provider's key may come from when none is saved.
fn key_env(provider: &str) -> &'static [&'static str] {
    match provider {
        "deepseek" => &["DEEPSEEK_API_KEY"],
        _ => &[],
    }
}

/// What the user set.
#[derive(Debug, Clone, PartialEq)]
pub struct Cheap {
    pub on: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub use_for: Vec<String>,
}

impl Default for Cheap {
    fn default() -> Cheap {
        Cheap {
            on: false,
            provider: "deepseek".into(),
            base_url: String::new(),
            model: String::new(),
            use_for: TASKS.iter().map(|t| t.to_string()).collect(),
        }
    }
}

fn text(v: &Map<String, Value>, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
}

impl Cheap {
    /// From the settings file's JSON (anything missing or wrong keeps its default).
    pub fn from_json(v: &Value) -> Cheap {
        let mut c = Cheap::default();
        let Some(m) = v.as_object() else {
            return c;
        };
        if let Some(on) = m.get("on").and_then(Value::as_bool) {
            c.on = on;
        }
        if let Some(p) = text(m, "provider").map(|p| p.to_lowercase())
            && PROVIDERS.iter().any(|(n, _, _)| *n == p)
        {
            c.provider = p;
        }
        if let Some(b) = text(m, "base_url") {
            c.base_url = b;
        }
        if let Some(md) = text(m, "model") {
            c.model = md;
        }
        if let Some(list) = m.get("use_for").and_then(Value::as_array) {
            c.use_for = TASKS
                .iter()
                .filter(|t| list.iter().any(|x| x.as_str() == Some(t)))
                .map(|t| t.to_string())
                .collect();
        }
        c
    }

    pub fn to_json(&self) -> Value {
        json!({"on": self.on, "provider": self.provider, "base_url": self.base_url, "model": self.model,
               "use_for": self.use_for})
    }

    fn preset(&self) -> (&'static str, &'static str, &'static str) {
        PROVIDERS
            .iter()
            .copied()
            .find(|(n, _, _)| *n == self.provider)
            .unwrap_or(PROVIDERS[3])
    }

    /// The server it calls (the provider's when none is set).
    pub fn base(&self) -> String {
        if self.base_url.is_empty() {
            self.preset().1.to_string()
        } else {
            self.base_url.clone()
        }
    }

    /// The model it asks for (the provider's default when none is set).
    pub fn model_name(&self) -> String {
        if self.model.is_empty() {
            self.preset().2.to_string()
        } else {
            self.model.clone()
        }
    }

    /// Whether its calls stay on this computer or the local network (then it gets a local price).
    pub fn local(&self) -> bool {
        self.provider == "fusion" || fusion_spend::prices::is_local(&self.provider, &self.base())
    }

    /// Whether it is used for this task (on, and the task listed).
    pub fn wanted_for(&self, task: &str) -> bool {
        self.on && self.use_for.iter().any(|t| t == task)
    }
}

/// The home folder the spend ledger was opened in (the app's home), when it was.
fn home() -> Option<PathBuf> {
    fusion_spend::get().map(|s| s.home().to_path_buf())
}

/// What is set in `home` (the defaults, off, when nothing is).
pub fn load(home: &Path) -> Cheap {
    std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| Cheap::from_json(&v))
        .unwrap_or_default()
}

/// Written to `home` (the whole file).
pub fn save(home: &Path, c: &Cheap) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&c.to_json()).map_err(|e| e.to_string())?;
    fusion_config::vault::write_disk(&home.join(FILE), text.as_bytes(), false)
        .map_err(|e| e.to_string())
}

/// The saved key ('' when there's none).
fn saved_key(home: &Path) -> String {
    fusion_config::vault::read_to_string(home, SECRETS)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("api_key").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// Whether a key is saved for it (the key itself is never shown).
pub fn has_key(home: &Path) -> bool {
    !saved_key(home).is_empty()
}

/// Keeps a new key ('' forgets it).
pub fn save_key(home: &Path, key: &str) -> Result<(), String> {
    let text = json!({"api_key": key.trim()}).to_string();
    fusion_config::vault::write_or_disk(home, SECRETS, text.as_bytes()).map_err(|e| e.to_string())
}

/// The key to send: the saved one, else the provider's environment variable.
fn key_for(home: &Path, c: &Cheap) -> String {
    let k = saved_key(home);
    if !k.is_empty() {
        return k;
    }
    key_env(&c.provider)
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

/// The spend ledger of `home`: the app's own when it is that home's, else opened for this.
fn ledger(home: &Path) -> Result<std::sync::Arc<fusion_spend::Spend>, String> {
    match fusion_spend::get() {
        Some(s) if s.home() == home => Ok(s),
        _ => fusion_spend::Spend::open(home),
    }
}

/// Its price per 100,000 tokens (in, out) as `prices.json` has it for endpoint `cheap`, if the user set one.
pub fn own_price(home: &Path) -> Option<(f64, f64)> {
    let p = ledger(home).ok()?.prices();
    let e = p.endpoints.get(ENDPOINT)?;
    if e.paid == Some(false) {
        return Some((0.0, 0.0));
    }
    match (e.input, e.output) {
        (None, None) => None,
        (i, o) => Some((i.unwrap_or(0.0) / 10.0, o.unwrap_or(0.0) / 10.0)),
    }
}

/// Sets its price per 100,000 tokens in `prices.json` (endpoint `cheap`); None takes the user's price away (a
/// hosted model then costs what the default table says).
pub fn set_price(home: &Path, per_100k: Option<(f64, f64)>) -> Result<(), String> {
    let sp = ledger(home)?;
    let mut p = sp.prices();
    match per_100k {
        Some((i, o)) => {
            if !(i.is_finite() && o.is_finite() && i >= 0.0 && o >= 0.0) {
                return Err("a price is a number of dollars, 0 or more".into());
            }
            p.endpoints.insert(
                ENDPOINT.into(),
                fusion_spend::prices::EndpointPrice {
                    paid: Some(true),
                    input: Some(i * 10.0),
                    output: Some(o * 10.0),
                },
            );
        }
        None => {
            p.endpoints.remove(ENDPOINT);
        }
    }
    sp.set_prices(&p)
}

/// A local model with no price of its own gets the default one (so its use is metered, ADR-112).
pub fn ensure_local_price(home: &Path) -> Result<(), String> {
    if load(home).local() && own_price(home).is_none() {
        set_price(home, Some((LOCAL_USD_PER_100K, LOCAL_USD_PER_100K)))?;
    }
    Ok(())
}

/// Its client (endpoint `cheap`), or why it can't be made. Its problem ('' when ready) is the client's own, or
/// that a hosted provider needs a key.
pub fn client_in(home: &Path, cfg: &Settings) -> Result<Client, LlmError> {
    let c = load(home);
    let base = Client::from_settings(cfg).ok();
    let provider = match c.provider.as_str() {
        "deepseek" => "custom",
        p => p,
    };
    let key = key_for(home, &c);
    let mut client = Client::new(
        provider,
        &c.base(),
        &c.model_name(),
        &key,
        "",
        base.as_ref().map_or(180.0, |b| b.timeout),
        0.2,
        base.as_ref().map_or(2000, |b| b.max_tokens),
        "",
    )?;
    if client.provider != crate::llm::BUILTIN {
        // never the main model's key (PYTTS_AI_API_KEY) to another provider
        client.key = key;
    }
    client.endpoint = ENDPOINT.into();
    Ok(client)
}

/// What a flow node's model choice needs of it: (provider, server, model, key), the provider as the clients name
/// it (`deepseek` is an OpenAI-compatible `custom` server).
pub fn for_node(home: &Path) -> (String, String, String, String) {
    let c = load(home);
    let provider = match c.provider.as_str() {
        "deepseek" => "custom".to_string(),
        p => p.to_string(),
    };
    (provider, c.base(), c.model_name(), key_for(home, &c))
}

/// Whether a node doing `task` should use it: on for that task and ready (its local price set when it is).
pub fn ready_for(home: &Path, cfg: &Settings, task: &str) -> bool {
    load(home).wanted_for(task)
        && client_in(home, cfg).is_ok_and(|c| problem(home, &c).is_empty())
        && ensure_local_price(home).is_ok()
}

/// Why the cheap model can't be used ('' when it can).
pub fn problem(home: &Path, client: &Client) -> String {
    let c = load(home);
    if c.provider == "deepseek" && client.key.is_empty() {
        return "no API key for DeepSeek: add one in Settings › AI › Cheap model, or set DEEPSEEK_API_KEY".into();
    }
    client.problem()
}

/// The client for a bulk task: the cheap model when it is on for `task` and ready, else the main model (Settings ›
/// AI), as before.
pub fn client_for(cfg: &Settings, task: &str) -> Result<Client, LlmError> {
    if let Some(c) = cheap_for(cfg, task) {
        return Ok(c);
    }
    Client::from_settings(cfg)
}

/// The cheap model's client when it is on for `task` and ready; None otherwise.
pub fn cheap_for(cfg: &Settings, task: &str) -> Option<Client> {
    let home = home()?;
    if !load(&home).wanted_for(task) {
        return None;
    }
    let c = client_in(&home, cfg).ok()?;
    if !problem(&home, &c).is_empty() {
        return None;
    }
    // a local model is metered too: its price is set before its first call
    ensure_local_price(&home).ok()?;
    Some(c)
}

/// The name a verdict keeps of who made it: the client's model, else the main model's.
pub fn by(client: &Client, cfg: &Settings) -> String {
    if client.endpoint == ENDPOINT && !client.model.is_empty() {
        client.model.clone()
    } else {
        crate::graph_review::model_of(cfg)
    }
}

/// What Settings › AI shows of it: what's set, whether a key is saved, its price per 100k tokens and where that
/// price comes from, whether it is local, and why it can't be used yet.
pub fn view(home: &Path, cfg: &Settings) -> Value {
    let c = load(home);
    let mut out = c.to_json();
    let client = client_in(home, cfg);
    let problem = match &client {
        Ok(cl) => problem(home, cl),
        Err(e) => e.message.clone(),
    };
    let (price, from) = match own_price(home) {
        Some((i, o)) => (json!({"input": i, "output": o}), "yours"),
        None => match fusion_spend::prices::default_price(&c.model_name()) {
            Some((i, o)) => (json!({"input": i / 10.0, "output": o / 10.0}), "table"),
            None if c.local() => (
                json!({"input": LOCAL_USD_PER_100K, "output": LOCAL_USD_PER_100K}),
                "local default",
            ),
            None => (Value::Null, "none"),
        },
    };
    if let Some(m) = out.as_object_mut() {
        m.insert("base".into(), json!(c.base()));
        m.insert("model_used".into(), json!(c.model_name()));
        m.insert("has_key".into(), json!(has_key(home)));
        m.insert("local".into(), json!(c.local()));
        m.insert("price_per_100k".into(), price);
        m.insert("price_from".into(), json!(from));
        m.insert("problem".into(), json!(problem));
        m.insert("ready".into(), json!(problem.is_empty()));
        m.insert(
            "providers".into(),
            json!(
                PROVIDERS
                    .iter()
                    .map(|(n, b, m)| json!({"id": n, "base_url": b, "model": m}))
                    .collect::<Vec<_>>()
            ),
        );
        m.insert("tasks".into(), json!(TASKS));
    }
    out
}

/// Saves what Settings › AI sent: the settings, a new key when one is given (`api_key`; '' forgets it), and the
/// price per 100k tokens (`price_per_100k: {input, output}`, or null for the default table's).
pub fn update(home: &Path, body: &Value) -> Result<(), String> {
    let mut c = load(home);
    let mut merged = c.to_json();
    if let (Some(m), Some(b)) = (merged.as_object_mut(), body.as_object()) {
        for k in ["on", "provider", "base_url", "model", "use_for"] {
            if let Some(v) = b.get(k) {
                m.insert(k.into(), v.clone());
            }
        }
    }
    if let Some(p) = body.get("provider").and_then(Value::as_str)
        && !PROVIDERS
            .iter()
            .any(|(n, _, _)| *n == p.trim().to_lowercase())
    {
        return Err(format!(
            "unknown provider {p}: pick deepseek, ollama, fusion or custom"
        ));
    }
    c = Cheap::from_json(&merged);
    save(home, &c)?;
    if let Some(k) = body.get("api_key").and_then(Value::as_str) {
        save_key(home, k)?;
    }
    if let Some(p) = body.get("price_per_100k") {
        let n = |k: &str| p.get(k).and_then(Value::as_f64);
        match (n("input"), n("output")) {
            (Some(i), Some(o)) => set_price(home, Some((i, o)))?,
            (Some(i), None) | (None, Some(i)) => set_price(home, Some((i, i)))?,
            (None, None) if p.is_null() => set_price(home, None)?,
            (None, None) => return Err("price_per_100k takes input and output in dollars".into()),
        }
    }
    ensure_local_price(home)
}

/// Its routes: `GET /api/ai/cheap` (what Settings › AI shows), `PUT /api/ai/cheap` (saves it), `POST
/// /api/ai/cheap/test` (one short call, counted like any other).
pub const ROUTES: [&str; 3] = [
    "GET /api/ai/cheap",
    "PUT /api/ai/cheap",
    "POST /api/ai/cheap/test",
];

pub fn handle(
    api: &std::sync::Arc<crate::api::Api>,
    route: &str,
    req: &crate::api::Request,
) -> Option<fusion_config::Result<crate::api::Reply>> {
    use crate::api::{Reply, fail};
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = crate::api::home(api);
    Some((|| {
        let cfg = api.cfg()?;
        Ok(match route {
            "GET /api/ai/cheap" => Reply::ok(pycompat::from_json(&view(&home, &cfg))),
            "PUT /api/ai/cheap" => {
                let body = pycompat::to_json(&pycompat::Py::Dict(req.json()?));
                match update(&home, &body) {
                    Ok(()) => Reply::ok(pycompat::from_json(&view(&home, &cfg))),
                    Err(e) => fail(&e, 400),
                }
            }
            _ => match test(&home, &cfg) {
                Ok(v) => Reply::ok(pycompat::from_json(&v)),
                Err(e) => fail(&e, 502),
            },
        })
    })())
}

/// One short call to it: what it said, the model that answered, how long it took.
fn test(home: &Path, cfg: &Settings) -> Result<Value, String> {
    let mut c = client_in(home, cfg).map_err(|e| e.message)?;
    let p = problem(home, &c);
    if !p.is_empty() {
        return Err(p);
    }
    ensure_local_price(home)?;
    c.spend = Some(fusion_spend::Scope::default().with_source("cheap-test"));
    let t = std::time::Instant::now();
    let ask = [crate::py::dict([
        ("role", crate::py::s("user")),
        ("content", crate::py::s("Reply with the single word: ready")),
    ])];
    let r = c
        .chat(
            &ask,
            None,
            None,
            Some(20),
            None,
            "a test of the cheap model",
        )
        .map_err(|e| e.message)?;
    let reply: String = crate::llm::strip_think(&r.content)
        .trim()
        .chars()
        .take(200)
        .collect();
    Ok(
        json!({"reply": reply, "model": r.model, "seconds": (t.elapsed().as_secs_f64() * 100.0).round() / 100.0}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_off_and_for_every_task() {
        let c = Cheap::from_json(&Value::Null);
        assert!(!c.on);
        assert_eq!(c.provider, "deepseek");
        assert_eq!(c.base(), "https://api.deepseek.com/v1");
        assert_eq!(c.model_name(), "deepseek-chat");
        assert!(!c.wanted_for("names"));
        assert_eq!(c.use_for.len(), TASKS.len());
    }

    #[test]
    fn reads_what_was_saved_and_drops_unknowns() {
        let c = Cheap::from_json(
            &json!({"on": true, "provider": "Ollama", "model": "gemma3:4b",
                                          "use_for": ["labels", "nope", "rank"]}),
        );
        assert!(c.on);
        assert_eq!(c.provider, "ollama");
        assert_eq!(c.base(), "http://localhost:11434/v1");
        assert_eq!(c.model_name(), "gemma3:4b");
        assert!(c.local());
        assert!(c.wanted_for("labels") && c.wanted_for("rank"));
        assert!(!c.wanted_for("names") && !c.wanted_for("qa"));
        let odd = Cheap::from_json(&json!({"provider": "somewhere"}));
        assert_eq!(odd.provider, "deepseek");
    }

    #[test]
    fn hosted_is_not_local_a_lan_server_is() {
        let mut c = Cheap {
            on: true,
            ..Cheap::default()
        };
        assert!(!c.local());
        c.provider = "custom".into();
        c.base_url = "http://192.168.1.20:11434/v1".into();
        assert!(c.local());
    }

    #[test]
    fn saved_settings_come_back() {
        let dir = std::env::temp_dir().join(format!("cheap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let c = Cheap {
            on: true,
            provider: "ollama".into(),
            base_url: String::new(),
            model: "gemma3:4b".into(),
            use_for: vec!["qa".into()],
        };
        assert!(save(&dir, &c).is_ok());
        assert_eq!(load(&dir), c);
        assert!(update(&dir, &json!({"provider": "elsewhere"})).is_err());
        assert!(update(&dir, &json!({"model": "deepseek-r1:8b"})).is_ok());
        assert_eq!(load(&dir).model, "deepseek-r1:8b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_use_is_metered_at_an_editable_price() {
        let dir = std::env::temp_dir().join(format!("cheap-price-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let local = fusion_spend::prices::Target::new(
            ENDPOINT,
            "ollama",
            "http://localhost:11434/v1",
            "gemma3:4b",
        );
        // before: a local server is free, so nothing would be counted
        let sp = fusion_spend::Spend::open(&dir);
        assert!(sp.as_ref().is_ok_and(|s| !s.price(&local).paid));
        assert!(update(&dir, &json!({"on": true, "provider": "ollama"})).is_ok());
        assert_eq!(
            own_price(&dir),
            Some((LOCAL_USD_PER_100K, LOCAL_USD_PER_100K))
        );
        let p = fusion_spend::Spend::open(&dir).map(|s| s.price(&local));
        assert!(
            p.as_ref()
                .is_ok_and(|p| p.paid && (p.input - 0.1).abs() < 1e-9)
        );
        // the owner's own price, per 100k tokens
        assert!(
            update(
                &dir,
                &json!({"price_per_100k": {"input": 0.02, "output": 0.05}})
            )
            .is_ok()
        );
        assert_eq!(own_price(&dir), Some((0.02, 0.05)));
        let usd = fusion_spend::Spend::open(&dir).map(|s| s.price(&local).usd(100_000, 100_000));
        assert!(usd.is_ok_and(|u| (u - 0.07).abs() < 1e-9));
        // a hosted model with no price of its own: the default table's (DeepSeek is in it)
        assert!(
            update(
                &dir,
                &json!({"provider": "deepseek", "price_per_100k": null})
            )
            .is_ok()
        );
        assert_eq!(own_price(&dir), None);
        assert!(fusion_spend::prices::default_price("deepseek-chat").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A stand-in OpenAI-compatible server on this computer: answers every request with one streamed word and
    /// 50,000 tokens in and out, and counts the requests.
    fn stand_in() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = vec![0u8; 65536];
                let mut got = Vec::new();
                // the headers, then as much body as Content-Length says
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    if let Some(k) = text.find("\r\n\r\n") {
                        let len = text
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if got.len() >= k + 4 + len {
                            break;
                        }
                    }
                }
                h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = "data: {\"model\":\"gemma3:4b\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ready\"}}]}\n\n\
                            data: {\"model\":\"gemma3:4b\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\
                            \"usage\":{\"prompt_tokens\":50000,\"completion_tokens\":50000}}\n\n\
                            data: [DONE]\n\n";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body.as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), hits)
    }

    #[test]
    fn bulk_work_goes_to_the_cheap_model_and_is_metered() {
        let dir = std::env::temp_dir().join(format!("cheap-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let (url, hits) = stand_in();
        let cfg = fusion_config::Settings::defaults(&fusion_config::settings::PATHS);
        assert!(fusion_spend::install(&dir).is_ok());
        // off: bulk work keeps the main model
        assert!(cheap_for(&cfg, "names").is_none());
        let on = json!({"on": true, "provider": "ollama", "base_url": url, "model": "gemma3:4b",
                        "use_for": ["names", "qa"]});
        assert!(update(&dir, &on).is_ok());
        // on for names and qa, not for labels
        assert!(cheap_for(&cfg, "labels").is_none());
        let c = cheap_for(&cfg, "names");
        assert!(
            c.as_ref()
                .is_some_and(|c| c.endpoint == ENDPOINT && c.model == "gemma3:4b")
        );
        assert!(client_for(&cfg, "qa").is_ok_and(|c| c.endpoint == ENDPOINT));
        // one call through the stand-in: answered, and written to the ledger at the local price
        let r = test(&dir, &cfg);
        assert!(r.as_ref().is_ok_and(|v| v["reply"] == "ready"), "{r:?}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let calls = fusion_spend::get().map(|s| s.calls(5)).unwrap_or_default();
        fusion_spend::uninstall();
        let call = calls.first().cloned().unwrap_or(Value::Null);
        assert_eq!(call["endpoint"], ENDPOINT, "{calls:?}");
        assert_eq!(call["tokens_in"], 50_000);
        // 50,000 in and 50,000 out at $0.01 per 100,000 each
        assert!(
            call["usd"]
                .as_f64()
                .is_some_and(|u| (u - 0.01).abs() < 1e-9),
            "{call}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
