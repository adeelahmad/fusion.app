//! Ask's own settings (ask.json in pytts's home, its keys in ask-secrets.json, readable by the owner only)
//! and what it reads of pytts's AI settings (the main model endpoint, the gate, the retries).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_config::Env;
use fusion_config::settings::{Paths, Settings};
use pycompat::Py;
use serde::{Deserialize, Serialize};

use crate::llm::Endpoint;
use crate::retry::Policy;

pub const WEB_BACKENDS: [&str; 4] = ["searxng", "brave", "model", "duckduckgo"];
pub const PROVIDERS: [&str; 8] = [
    "fusion",
    "openai",
    "azure",
    "anthropic",
    "openrouter",
    "ollama",
    "lmstudio",
    "custom",
];
pub const BRAVE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
pub const DUCKDUCKGO_URL: &str = "https://html.duckduckgo.com/html/";

/// The most steps (tool calls) a question may take: deep research and building a collection.
pub const MAX_STEPS: u32 = 2000;
/// ... a quick answer's default.
pub const MAX_QUICK_STEPS: u32 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AskSettings {
    pub web: WebSettings,
    pub folders: Vec<FolderSetting>,
    pub files: FileCaps,
    pub models: ModelSettings,
    pub defaults: Defaults,
    pub search: SearchSettings,
}

/// What a search shows beside the files it finds (ADR-141).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SearchSettings {
    /// Web results from the SearXNG address, on their own tab. Off until turned on: the words typed go out.
    pub web: bool,
    /// An answer written above the results: for `questions`, `always` or `off`.
    pub answers: String,
    /// The model that writes it. None: the one questions use when that's on this computer or network, else Fusion's own.
    pub model: Option<ModelChoice>,
}

impl Default for SearchSettings {
    fn default() -> SearchSettings {
        SearchSettings {
            web: false,
            answers: "questions".into(),
            model: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WebSettings {
    /// The backends in the order they're tried.
    pub order: Vec<String>,
    pub searxng: Backend,
    pub brave: Backend,
    pub model: Backend,
    pub duckduckgo: Backend,
    /// Hosts on a private network that pages may still be read from (an intranet wiki).
    pub allow_hosts: Vec<String>,
    pub max_page_kb: u64,
    pub max_page_chars: usize,
    /// Results per search.
    pub results: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Backend {
    pub enabled: bool,
    pub url: String,
    /// The name to sign in with, for a server that asks (its password is in [`Secrets`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct FolderSetting {
    pub id: String,
    pub path: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FileCaps {
    pub max_file_kb: u64,
    pub max_results: usize,
    pub max_read_lines: usize,
    pub max_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ModelSettings {
    pub endpoints: Vec<EndpointSetting>,
    pub default: Option<ModelChoice>,
    pub fallback: Option<ModelChoice>,
    /// Fusion's own model does what's asked for without what it was taught (ADR-183): one action at a time.
    pub untaught: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EndpointSetting {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct ModelChoice {
    pub endpoint: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Defaults {
    pub depth: String,
    pub recordings: bool,
    pub web: bool,
    pub folders: Vec<String>,
    /// 0: the AI settings' ai_tool_calls / ai_deep_tool_calls (a collection: four times the deep ones).
    pub steps_quick: u32,
    pub steps_deep: u32,
    pub steps_collect: u32,
    pub minutes_quick: u32,
    pub minutes_deep: u32,
    pub minutes_collect: u32,
    pub pages: u32,
    pub report: bool,
    /// Earlier conversations (Ask's, the recordings' and the collections' chats) as a source: off unless
    /// allowed.
    pub conversations: bool,
    /// The ways the recordings may be searched (the model picks among them).
    pub search: SearchKinds,
}

/// The ways of searching the recordings a question may use: their words (the catalogue's full-text search),
/// their meaning (the index of passages) and the knowledge graph (names, relations, walks to the lines).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SearchKinds {
    pub words: bool,
    pub meaning: bool,
    pub graph: bool,
}

impl Default for SearchKinds {
    fn default() -> SearchKinds {
        SearchKinds {
            words: true,
            meaning: true,
            graph: true,
        }
    }
}

impl Default for WebSettings {
    fn default() -> WebSettings {
        WebSettings {
            order: WEB_BACKENDS.iter().map(|s| (*s).to_string()).collect(),
            searxng: Backend {
                enabled: true,
                url: String::new(),
                user: String::new(),
            },
            brave: Backend {
                enabled: true,
                url: BRAVE_URL.into(),
                user: String::new(),
            },
            model: Backend {
                enabled: true,
                url: String::new(),
                user: String::new(),
            },
            duckduckgo: Backend {
                enabled: true,
                url: DUCKDUCKGO_URL.into(),
                user: String::new(),
            },
            allow_hosts: Vec::new(),
            max_page_kb: 2048,
            max_page_chars: 20_000,
            results: 8,
        }
    }
}

impl Default for FileCaps {
    fn default() -> FileCaps {
        FileCaps {
            max_file_kb: 1024,
            max_results: 60,
            max_read_lines: 300,
            max_files: 20_000,
        }
    }
}

impl Default for Defaults {
    fn default() -> Defaults {
        Defaults {
            depth: "quick".into(),
            recordings: true,
            web: false,
            folders: Vec::new(),
            steps_quick: 0,
            steps_deep: 0,
            steps_collect: 0,
            minutes_quick: 5,
            minutes_deep: 20,
            minutes_collect: 30,
            pages: 8,
            report: false,
            conversations: false,
            search: SearchKinds::default(),
        }
    }
}

impl WebSettings {
    pub fn backend(&self, name: &str) -> Option<&Backend> {
        match name {
            "searxng" => Some(&self.searxng),
            "brave" => Some(&self.brave),
            "model" => Some(&self.model),
            "duckduckgo" => Some(&self.duckduckgo),
            _ => None,
        }
    }
}

/// The keys: Brave's, and each extra model endpoint's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Secrets {
    pub brave_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub searxng_password: String,
    pub endpoint_keys: BTreeMap<String, String>,
}

/// Where Ask keeps its files.
#[derive(Debug, Clone)]
pub struct Files {
    pub home: PathBuf,
}

/// The keys' file in the home (fusion_config::vault keeps it in the OS's secret store when the home uses one).
pub const SECRETS_FILE: &str = "ask-secrets.json";

impl Files {
    pub fn settings(&self) -> PathBuf {
        self.home.join("ask.json")
    }
    pub fn secrets(&self) -> PathBuf {
        self.home.join(SECRETS_FILE)
    }
    pub fn db(&self) -> PathBuf {
        self.home.join("ask.db")
    }

    /// The settings as saved (the defaults where nothing is), and why the file couldn't be read.
    pub fn load(&self) -> (AskSettings, Option<String>) {
        match std::fs::read_to_string(self.settings()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (AskSettings::default(), None),
            Err(e) => (
                AskSettings::default(),
                Some(format!("can't read {}: {e}", self.settings().display())),
            ),
            Ok(text) => match serde_json::from_str::<AskSettings>(&text) {
                Ok(s) => (s, None),
                Err(e) => (
                    AskSettings::default(),
                    Some(format!("{} isn't valid: {e}", self.settings().display())),
                ),
            },
        }
    }

    /// The keys: on disk, or in the OS's secret store when the home keeps them there.
    pub fn secrets_now(&self) -> Secrets {
        fusion_config::vault::read_to_string(&self.home, SECRETS_FILE)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, s: &AskSettings) -> Result<(), String> {
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        write_atomic(&self.settings(), &text, false)
    }

    pub fn save_secrets(&self, s: &Secrets) -> Result<(), String> {
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        match fusion_config::vault::write(&self.home, SECRETS_FILE, text.as_bytes()) {
            Ok(true) => Ok(()),
            Ok(false) => write_atomic(&self.secrets(), &text, true),
            Err(e) => Err(format!("can't keep the keys: {e}")),
        }
    }
}

/// Write a file whole or not at all (a temporary file renamed over it); `private`: owner-only.
pub fn write_atomic(path: &Path, text: &str, private: bool) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("can't save {}: {e}", path.display()))
}

/// Folders that are never allowed whole: the system's own.
const SYSTEM: [&str; 16] = [
    "/",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/lib",
    "/lib64",
    "/proc",
    "/sbin",
    "/sys",
    "/usr",
    "/var",
    "/System",
    "/Library",
    "/private",
    "/Applications",
];

impl AskSettings {
    /// The settings made sound: folders that exist (as their real paths, each once, with an id), known
    /// providers, URLs that are URLs, numbers in range. Errors say what can't be kept.
    pub fn checked(mut self, pytts_home: &Path) -> Result<AskSettings, String> {
        let mut problems = Vec::new();
        let home = std::fs::canonicalize(pytts_home).unwrap_or_else(|_| pytts_home.to_path_buf());
        let mut seen = Vec::new();
        let mut folders = Vec::new();
        for f in std::mem::take(&mut self.folders) {
            let raw = expand_home(f.path.trim());
            if raw.as_os_str().is_empty() {
                continue;
            }
            if !raw.is_absolute() {
                problems.push(format!("{}: give the folder's full path", f.path));
                continue;
            }
            let real = match std::fs::canonicalize(&raw) {
                Ok(p) if p.is_dir() => p,
                Ok(_) => {
                    problems.push(format!("{}: not a folder", f.path));
                    continue;
                }
                Err(e) => {
                    problems.push(format!("{}: {e}", f.path));
                    continue;
                }
            };
            let shown = real.to_string_lossy().to_string();
            if SYSTEM.iter().any(|s| Path::new(s) == real) || real.parent().is_none() {
                problems.push(format!("{shown}: a system folder can't be searched whole"));
                continue;
            }
            if real.starts_with(&home) {
                problems.push(format!(
                    "{shown}: Fusion's own folder (its keys) can't be searched"
                ));
                continue;
            }
            if seen.contains(&real) {
                continue;
            }
            seen.push(real.clone());
            let id =
                if f.id.trim().is_empty() || folders.iter().any(|x: &FolderSetting| x.id == f.id) {
                    new_id("f")
                } else {
                    f.id.trim().to_string()
                };
            let label = if f.label.trim().is_empty() {
                real.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| shown.clone())
            } else {
                f.label.trim().to_string()
            };
            folders.push(FolderSetting {
                id,
                path: shown,
                label,
            });
        }
        self.folders = folders;
        let mut order: Vec<String> = Vec::new();
        let all: Vec<String> = WEB_BACKENDS.iter().map(|s| (*s).to_string()).collect();
        for name in self.web.order.iter().chain(all.iter()) {
            if WEB_BACKENDS.contains(&name.as_str()) && !order.contains(name) {
                order.push(name.clone());
            }
        }
        self.web.order = order;
        for (name, b) in [
            ("SearXNG", &mut self.web.searxng),
            ("Brave", &mut self.web.brave),
            ("DuckDuckGo", &mut self.web.duckduckgo),
        ] {
            b.url = b.url.trim().trim_end_matches('/').to_string();
            b.user = b.user.trim().to_string();
            if !b.url.is_empty()
                && url::Url::parse(&b.url).map_or(true, |u| !matches!(u.scheme(), "http" | "https"))
            {
                problems.push(format!("{name}: {} isn't an http(s) address", b.url));
            }
        }
        if self.web.brave.url.is_empty() {
            self.web.brave.url = BRAVE_URL.into();
        }
        if self.web.duckduckgo.url.is_empty() {
            self.web.duckduckgo.url = DUCKDUCKGO_URL.into();
        }
        self.web.allow_hosts = self
            .web
            .allow_hosts
            .iter()
            .map(|h| h.trim().to_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        self.web.max_page_kb = self.web.max_page_kb.clamp(16, 20_480);
        self.web.max_page_chars = self.web.max_page_chars.clamp(1000, 200_000);
        self.web.results = self.web.results.clamp(1, 20);
        self.files.max_file_kb = self.files.max_file_kb.clamp(4, 51_200);
        self.files.max_results = self.files.max_results.clamp(1, 500);
        self.files.max_read_lines = self.files.max_read_lines.clamp(20, 5000);
        self.files.max_files = self.files.max_files.clamp(100, 1_000_000);
        let mut ids: Vec<String> = vec!["main".into()];
        for e in &mut self.models.endpoints {
            e.provider = e.provider.trim().to_lowercase();
            e.base_url = e.base_url.trim().trim_end_matches('/').to_string();
            if !PROVIDERS.contains(&e.provider.as_str()) {
                problems.push(format!(
                    "{}: unknown provider {:?} ({})",
                    e.label,
                    e.provider,
                    PROVIDERS.join(", ")
                ));
            }
            if !e.base_url.is_empty()
                && url::Url::parse(&e.base_url)
                    .map_or(true, |u| !matches!(u.scheme(), "http" | "https"))
            {
                problems.push(format!(
                    "{}: {} isn't an http(s) address",
                    e.label, e.base_url
                ));
            }
            if e.id.trim().is_empty() || ids.contains(&e.id) {
                e.id = new_id("e");
            }
            if e.label.trim().is_empty() {
                e.label = format!("{} {}", e.provider, e.model).trim().to_string();
            }
            ids.push(e.id.clone());
        }
        ids.extend(crate::service::own_models().into_iter().map(|m| m.0));
        let known = |c: &Option<ModelChoice>| c.as_ref().is_none_or(|c| ids.contains(&c.endpoint));
        if !known(&self.models.default) {
            self.models.default = None;
        }
        if !known(&self.models.fallback) {
            self.models.fallback = None;
        }
        if !known(&self.search.model) {
            self.search.model = None;
        }
        if !["questions", "always", "off"].contains(&self.search.answers.as_str()) {
            self.search.answers = "questions".into();
        }
        let d = &mut self.defaults;
        if d.depth != "deep" && d.depth != "collect" {
            d.depth = "quick".into();
        }
        d.steps_quick = d.steps_quick.min(MAX_QUICK_STEPS);
        d.steps_deep = d.steps_deep.min(MAX_STEPS);
        d.steps_collect = d.steps_collect.min(MAX_STEPS);
        d.minutes_quick = d.minutes_quick.clamp(1, 240);
        d.minutes_deep = d.minutes_deep.clamp(1, 240);
        d.minutes_collect = d.minutes_collect.clamp(1, 240);
        d.pages = d.pages.min(100);
        let folder_ids: Vec<String> = self.folders.iter().map(|f| f.id.clone()).collect();
        d.folders.retain(|f| folder_ids.contains(f));
        if problems.is_empty() {
            Ok(self)
        } else {
            Err(problems.join("; "))
        }
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| (p == "~").then_some(""))
        && let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(h).join(rest);
    }
    PathBuf::from(p)
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{:08x}", fastrand::u32(..))
}

/// What Ask needs of pytts's settings, read afresh for each question (the web UI may have changed them).
#[derive(Debug, Clone)]
pub struct Ai {
    pub main: Endpoint,
    pub policy: Policy,
    pub call_timeout: Option<Duration>,
    pub concurrent: usize,
    pub per_minute: usize,
    pub tool_calls: u32,
    pub deep_tool_calls: u32,
    pub output_language: String,
    pub db: String,
    pub home: PathBuf,
    /// Why the main endpoint can't be used ('' when it can).
    pub problem: String,
}

fn num(st: &Settings, name: &str, default: f64) -> f64 {
    match st.get(name) {
        Py::Int(i) => i.to_string().parse().unwrap_or(default),
        Py::Float(f) => *f,
        Py::Bool(b) => f64::from(u8::from(*b)),
        Py::Str(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

fn text(st: &Settings, name: &str) -> String {
    match st.get(name) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

/// The key for a provider: the configured one, else PYTTS_AI_API_KEY, else the provider's own variable.
pub fn api_key(provider: &str, configured: &str, env: &Env) -> String {
    if !configured.is_empty() {
        return configured.to_string();
    }
    let own: &[&str] = match provider {
        "openai" => &["OPENAI_API_KEY"],
        "azure" => &["AZURE_OPENAI_API_KEY"],
        "anthropic" => &["ANTHROPIC_API_KEY"],
        "openrouter" => &["OPENROUTER_API_KEY"],
        _ => &[],
    };
    std::iter::once("PYTTS_AI_API_KEY")
        .chain(own.iter().copied())
        .find_map(|k| env.non_empty(k).map(str::to_string))
        .unwrap_or_default()
}

/// pytts's settings themselves (what the index of meanings is embedded with: embed_provider, embed_model...).
pub fn pytts(env: &Env) -> Result<Settings, String> {
    let paths = Paths::from_env(env);
    fusion_config::settings::load(&Py::Dict(pycompat::Dict::new()), None, &paths, env)
        .map(|(st, _)| st)
        .map_err(|e| e.message)
}

/// pytts's settings as it starts would read them (config.yml, secrets.yml, PYTTS_ variables).
pub fn ai(env: &Env) -> Result<Ai, String> {
    let paths = Paths::from_env(env);
    let (st, _notes) =
        fusion_config::settings::load(&Py::Dict(pycompat::Dict::new()), None, &paths, env)
            .map_err(|e| e.message)?;
    let provider = text(&st, "ai_provider").to_lowercase();
    let provider = if provider.is_empty() {
        "openai".to_string()
    } else {
        provider
    };
    let key = api_key(&provider, &text(&st, "ai_api_key"), env);
    // nothing set up (or Fusion's own model picked): Fusion's own model
    let builtin = fusion_reads::llm::uses_builtin(&provider, &text(&st, "ai_base_url"), &key);
    let main = if builtin {
        let model = if provider == fusion_reads::llm::BUILTIN {
            text(&st, "ai_model")
        } else {
            String::new()
        };
        Endpoint::new(
            "main",
            "Settings › AI",
            fusion_reads::llm::BUILTIN,
            "",
            &model,
            "",
        )
    } else {
        Endpoint::new(
            "main",
            "Settings › AI",
            &provider,
            &text(&st, "ai_base_url"),
            &text(&st, "ai_model"),
            &key,
        )
    }
    .with_options(
        &text(&st, "ai_api_version"),
        &text(&st, "ai_reasoning"),
        num(&st, "ai_context_tokens", 32_000.0) as u64,
        num(&st, "ai_max_tokens", 2000.0) as u64,
        num(&st, "ai_temperature", 0.2),
        Duration::from_secs_f64(num(&st, "ai_timeout", 180.0).max(5.0)),
    );
    let call = num(&st, "ai_call_timeout", 900.0);
    let problem = main.problem();
    Ok(Ai {
        main,
        policy: Policy {
            retries: num(&st, "ai_retries", 5.0).max(0.0) as u32,
            forever: st.get("ai_retry_forever").truthy(),
            base: Duration::from_secs(2),
            cap: Duration::from_secs_f64(num(&st, "ai_backoff_max", 300.0).max(0.01)),
        },
        call_timeout: (call > 0.0).then(|| Duration::from_secs_f64(call)),
        concurrent: num(&st, "ai_concurrent", 2.0).max(0.0) as usize,
        per_minute: num(&st, "ai_per_minute", 0.0).max(0.0) as usize,
        tool_calls: num(&st, "ai_tool_calls", 8.0).max(1.0) as u32,
        deep_tool_calls: num(&st, "ai_deep_tool_calls", 30.0).max(1.0) as u32,
        output_language: {
            let l = text(&st, "ai_output_language");
            if l.is_empty() { "English".into() } else { l }
        },
        db: text(&st, "db"),
        home: PathBuf::from(paths.home.to_string()),
        problem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_made_sound() {
        let tmp = std::env::temp_dir().join(format!("fusion-ask-settings-{}", std::process::id()));
        let notes = tmp.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let mut s = AskSettings {
            folders: vec![
                FolderSetting {
                    id: String::new(),
                    path: notes.to_string_lossy().into(),
                    label: String::new(),
                },
                FolderSetting {
                    id: "x".into(),
                    path: format!("{}/", notes.display()),
                    label: "again".into(),
                },
            ],
            ..AskSettings::default()
        };
        s.web.order = vec!["duckduckgo".into(), "nope".into()];
        s.defaults.depth = "wild".into();
        let s = s.checked(&tmp.join("home")).unwrap();
        assert_eq!(s.folders.len(), 1);
        assert_eq!(s.folders[0].label, "notes");
        assert!(s.folders[0].id.starts_with('f'));
        assert_eq!(s.web.order, vec!["duckduckgo", "searxng", "brave", "model"]);
        assert_eq!(s.defaults.depth, "quick");
        let bad = AskSettings {
            folders: vec![FolderSetting {
                id: String::new(),
                path: "/".into(),
                label: String::new(),
            }],
            ..AskSettings::default()
        };
        assert!(bad.checked(&tmp).unwrap_err().contains("system folder"));
        let rel = AskSettings {
            folders: vec![FolderSetting {
                id: String::new(),
                path: "notes".into(),
                label: String::new(),
            }],
            ..AskSettings::default()
        };
        assert!(rel.checked(&tmp).unwrap_err().contains("full path"));
        let files = Files { home: tmp.clone() };
        let keys = Secrets {
            brave_key: "k".into(),
            ..Secrets::default()
        };
        files.save_secrets(&keys).unwrap();
        assert_eq!(files.secrets_now().brave_key, "k");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(files.secrets())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
