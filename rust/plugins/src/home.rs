//! The plugins of a Fusion home.
//!
//! - Found in `<home>/plugins/<id>/` (folders starting with `.` are skipped: `.staging`, `.prev`,
//!   `.trash`) and in the folders `plugins.json` links (`fusion plugin link <dir>`); a second plugin with
//!   an id already taken is refused.
//! - Then the plugins that come built into Fusion (the compute plugins), which Fusion unpacks into
//!   `<home>/plugins/.bundled/<id>/` ([`unpack_bundled`]): one of them is skipped, without a complaint,
//!   when a plugin of the same id is installed or linked, so your own copy wins.
//! - `<home>/plugins.json`: `{"links": [dir...], "allow_programs": [id...], "settings": {id: {...}}}`;
//!   none of it by default.
//! - `<home>/plugin-secrets.json` (owner-only): `{id: {key: value}}` for settings of type `secret`, kept in the
//!   system's own store (Keychain, Credential Manager, Secret Service) when the home keeps its secrets there
//!   (ADR-042's vault). They go to the plugin in its job's `settings` and nowhere else: not in a flow, its params, a run's
//!   snapshot, events or logs; a secret's value is blanked out of anything the plugin says back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use fusion_flow::Problem;
use fusion_flow::Readiness;
use fusion_flow::ResourceView;
use fusion_flow::Step;
use fusion_flow::contract::{Exec, ExecFailure, ExecStep, Job, Reply};
use fusion_flow::manifest::NodeManifest;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::confine::{self, Confined};
use crate::folder::{Plugin, argv, check};
use crate::program::{Allowed, ProgramExec};
use crate::wasm::WasmExec;

/// `<home>/plugins.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub links: Vec<String>,
    #[serde(default)]
    pub allow_programs: Vec<String>,
    /// Plugins whose hooks run (off until turned on).
    #[serde(default)]
    pub hooks_on: Vec<String>,
    /// Plugin indexes to install from (none by default).
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, Map<String, Value>>,
    /// Plugins whose programs run in the system's sandbox ([`crate::confine`]); one allowed from ADR-162 on does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confined: Vec<String>,
    /// The calls of Fusion's API each plugin may make, as the owner allowed them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub allow_api: BTreeMap<String, Vec<String>>,
    /// The plugin whose theme the app wears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Anything else in the file is kept as it is (a later version's keys).
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// The plugins' secrets file, under the home (one of the vault's files, ADR-042).
pub const SECRETS: &str = "plugin-secrets.json";

/// The folder in `plugins/` that holds the plugins built into Fusion.
pub const BUNDLED: &str = ".bundled";

/// One plugin built into Fusion: its folder's id and its files (name, bytes), plugin.yml among them.
pub type BundledPlugin<'a> = (&'a str, &'a [(&'a str, &'a [u8])]);

/// A plugin built into Fusion written to `<home>/plugins/.bundled/<id>/`, unless the copy there already
/// holds these very files (`<id>.sha256` beside it says which). Ok(true) when it was (re)written. The new
/// copy is written aside and renamed into place, so a run cut short never leaves half a plugin.
pub fn unpack_bundled(home: &Home, plugin: BundledPlugin<'_>) -> Result<bool, String> {
    use sha2::{Digest, Sha256};
    let (id, files) = plugin;
    let plain = |n: &str| {
        !n.is_empty()
            && !n.starts_with('.')
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    };
    if !plain(id) {
        return Err(format!(
            "a built-in plugin's name `{id}` isn't a plain folder name"
        ));
    }
    if let Some((bad, _)) = files.iter().find(|(n, _)| !plain(n)) {
        return Err(format!(
            "the built-in plugin `{id}` has a file `{bad}` with a path in its name"
        ));
    }
    let mut h = Sha256::new();
    for (name, bytes) in files {
        h.update(name.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    let sum = format!("{:x}", h.finalize());
    let root = home.bundled_dir();
    let dir = root.join(id);
    let sum_file = root.join(format!("{id}.sha256"));
    if dir.is_dir() && std::fs::read_to_string(&sum_file).is_ok_and(|s| s.trim() == sum) {
        return Ok(false);
    }
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let new = root.join(format!(".{id}.new"));
    if new.exists() {
        std::fs::remove_dir_all(&new).map_err(|e| err(&new, e))?;
    }
    std::fs::create_dir_all(&new).map_err(|e| err(&new, e))?;
    for (name, bytes) in files {
        let f = new.join(name);
        std::fs::write(&f, bytes).map_err(|e| err(&f, e))?;
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| err(&dir, e))?;
    }
    std::fs::rename(&new, &dir).map_err(|e| err(&dir, e))?;
    std::fs::write(&sum_file, format!("{sum}\n")).map_err(|e| err(&sum_file, e))?;
    Ok(true)
}

/// Where a home keeps its plugins.
#[derive(Clone, Debug)]
pub struct Home {
    pub root: PathBuf,
}

impl Home {
    pub fn new(root: impl Into<PathBuf>) -> Home {
        Home { root: root.into() }
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Where the plugins built into Fusion are unpacked.
    pub fn bundled_dir(&self) -> PathBuf {
        self.plugins_dir().join(BUNDLED)
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("plugins.json")
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.root.join(SECRETS)
    }

    /// plugins.json (empty when it isn't there; Err when it doesn't read, so it's never overwritten).
    pub fn config(&self) -> Result<Config, String> {
        match std::fs::read_to_string(self.config_file()) {
            Ok(t) => serde_json::from_str(&t)
                .map_err(|e| format!("{} doesn't read: {e}", self.config_file().display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", self.config_file().display())),
        }
    }

    /// plugins.json written (to a new file, then renamed over the old).
    pub fn save(&self, c: &Config) -> Result<(), String> {
        let file = self.config_file();
        let tmp = file.with_extension("json.new");
        let text = serde_json::to_string_pretty(c).map_err(|e| e.to_string())? + "\n";
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &file).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The folder `dir` linked (kept by its full path); Err when it isn't a plugin.
    pub fn link(&self, dir: &Path, version: &str) -> Result<Plugin, String> {
        let p = check(dir, version).map_err(|ps| problems_text(&ps))?;
        let mut c = self.config()?;
        let shown = p.dir.to_string_lossy().into_owned();
        if !c.links.contains(&shown) {
            c.links.push(shown);
        }
        self.save(&c)?;
        Ok(p)
    }

    /// A linked plugin's link taken away (by its id or its folder); whether there was one.
    pub fn unlink(&self, what: &str, version: &str) -> Result<bool, String> {
        let mut c = self.config()?;
        let before = c.links.len();
        c.links.retain(|l| {
            l != what
                && check(Path::new(l), version)
                    .map(|p| p.id != what)
                    .unwrap_or(true)
        });
        let gone = c.links.len() != before;
        self.save(&c)?;
        Ok(gone)
    }

    /// A plugin's programs allowed, or not. Newly allowed ones run in the system's sandbox, where there is one.
    pub fn allow(&self, id: &str, allow: bool) -> Result<(), String> {
        let mut c = self.config()?;
        let had = c.allow_programs.iter().any(|a| a == id);
        c.allow_programs.retain(|a| a != id);
        if allow {
            c.allow_programs.push(id.to_string());
        }
        if had != allow {
            c.confined.retain(|a| a != id);
            if allow && confine::available().is_some() {
                c.confined.push(id.to_string());
            }
        }
        self.save(&c)
    }

    /// A plugin's programs kept in the system's sandbox, or let out of it.
    pub fn confine(&self, id: &str, on: bool) -> Result<(), String> {
        let mut c = self.config()?;
        c.confined.retain(|a| a != id);
        if on {
            if confine::available().is_none() {
                return Err("this system has no sandbox for programs that Fusion can use".into());
            }
            c.confined.push(id.to_string());
        }
        self.save(&c)
    }

    /// The calls of Fusion's API a plugin may make (none: none).
    pub fn allow_api(&self, id: &str, calls: &[String]) -> Result<(), String> {
        let mut c = self.config()?;
        if calls.is_empty() {
            c.allow_api.remove(id);
        } else {
            c.allow_api.insert(id.to_string(), calls.to_vec());
        }
        self.save(&c)
    }

    /// The plugin whose theme the app wears; None: Fusion's own look.
    pub fn set_theme(&self, id: Option<&str>) -> Result<(), String> {
        let mut c = self.config()?;
        c.theme = id.map(str::to_string);
        self.save(&c)
    }

    /// Everything allowed to a plugin taken back (it was removed); its settings stay.
    pub fn forget(&self, id: &str) -> Result<(), String> {
        let mut c = self.config()?;
        c.allow_programs.retain(|a| a != id);
        c.confined.retain(|a| a != id);
        c.allow_api.remove(id);
        if c.theme.as_deref() == Some(id) {
            c.theme = None;
        }
        self.save(&c)?;
        crate::access::new_token(self, id, false).map(|_| ())
    }

    /// A plugin's hooks turned on, or off.
    pub fn set_hooks(&self, id: &str, on: bool) -> Result<(), String> {
        let mut c = self.config()?;
        c.hooks_on.retain(|a| a != id);
        if on {
            c.hooks_on.push(id.to_string());
        }
        self.save(&c)
    }

    /// A plugin's secrets (`plugin-secrets.json`, on disk or in the system's store).
    pub fn secrets(&self, id: &str) -> Map<String, Value> {
        fusion_config::vault::read(&self.root, SECRETS)
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok())
            .and_then(|m| m.get(id).and_then(Value::as_object).cloned())
            .unwrap_or_default()
    }

    /// A plugin's secret set (or taken away with None): in the system's store when the home keeps its secrets
    /// there, else in a file only the owner can read.
    pub fn set_secret(&self, id: &str, key: &str, value: Option<&str>) -> Result<(), String> {
        let file = self.secrets_file();
        let mut all: Map<String, Value> = fusion_config::vault::read(&self.root, SECRETS)
            .map_err(|e| format!("{} can't be read: {e}", file.display()))?
            .map(|b| serde_json::from_slice(&b))
            .transpose()
            .map_err(|e| format!("{} doesn't read: {e}", file.display()))?
            .unwrap_or_default();
        let mine = all
            .entry(id.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(m) = mine.as_object_mut() {
            match value {
                Some(v) => {
                    m.insert(key.to_string(), Value::String(v.to_string()));
                }
                None => {
                    m.remove(key);
                }
            }
        }
        let text = serde_json::to_string_pretty(&all).unwrap_or_default() + "\n";
        if fusion_config::vault::write(&self.root, SECRETS, text.as_bytes())
            .map_err(|e| format!("the system's secret store: {e}"))?
        {
            return Ok(());
        }
        let tmp = file.with_extension("json.new");
        write_private(&tmp, &text)?;
        std::fs::rename(&tmp, &file).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The folders to look in: each in `plugins/`, then each link, then each built-in one (marked true).
    fn folders(&self, c: &Config) -> Vec<(PathBuf, bool)> {
        let sub = |dir: PathBuf| {
            let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            out.sort();
            out
        };
        let mut out: Vec<(PathBuf, bool)> = sub(self.plugins_dir())
            .into_iter()
            .map(|p| (p, false))
            .collect();
        out.extend(c.links.iter().map(|l| (PathBuf::from(l), false)));
        out.extend(sub(self.bundled_dir()).into_iter().map(|p| (p, true)));
        out
    }
}

#[cfg(unix)]
pub(crate) fn write_private(file: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(not(unix))]
pub(crate) fn write_private(file: &Path, text: &str) -> Result<(), String> {
    std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
}

pub fn problems_text(ps: &[Problem]) -> String {
    ps.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// An executor whose words back have the plugin's secrets blanked out.
pub struct Redacted<E: Exec> {
    inner: E,
    secrets: Vec<String>,
}

impl<E: Exec> Redacted<E> {
    pub fn new(inner: E, secrets: Vec<String>) -> Redacted<E> {
        let secrets = secrets.into_iter().filter(|s| s.len() >= 4).collect();
        Redacted { inner, secrets }
    }

    fn clean(&self, s: &mut String) {
        for secret in &self.secrets {
            if s.contains(secret.as_str()) {
                *s = s.replace(secret.as_str(), "•••");
            }
        }
    }

    fn clean_reply(&self, r: &mut Reply) {
        if let Some(e) = r.error.as_mut() {
            self.clean(e);
        }
    }
}

#[async_trait::async_trait]
impl<E: Exec> Exec for Redacted<E> {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        match self.inner.call(job, cancel, progress).await {
            Ok(mut r) => {
                self.clean_reply(&mut r);
                Ok(r)
            }
            Err(ExecFailure::Exit {
                code,
                mut stderr,
                mut reply,
            }) => {
                self.clean(&mut stderr);
                if let Some(r) = reply.as_mut() {
                    self.clean_reply(r);
                }
                Err(ExecFailure::Exit {
                    code,
                    stderr,
                    reply,
                })
            }
            Err(ExecFailure::BadReply(mut s)) => {
                self.clean(&mut s);
                Err(ExecFailure::BadReply(s))
            }
            Err(other) => Err(other),
        }
    }

    fn ready(&self) -> Readiness {
        self.inner.ready()
    }
}

/// A node's executor: its module, or its program.
pub enum NodeExec {
    Wasm(WasmExec),
    Program(ProgramExec),
    Http(crate::wrap::HttpExec),
    Cli(crate::wrap::CliExec),
    Mcp(crate::wrap::McpExec),
}

#[async_trait::async_trait]
impl Exec for NodeExec {
    async fn call(
        &self,
        job: &Job,
        cancel: &CancellationToken,
        progress: &(dyn Fn(f64) + Send + Sync),
    ) -> Result<Reply, ExecFailure> {
        match self {
            NodeExec::Wasm(w) => w.call(job, cancel, progress).await,
            NodeExec::Program(p) => p.call(job, cancel, progress).await,
            NodeExec::Http(h) => h.call(job, cancel, progress).await,
            NodeExec::Cli(c) => c.call(job, cancel, progress).await,
            NodeExec::Mcp(m) => m.call(job, cancel, progress).await,
        }
    }

    fn ready(&self) -> Readiness {
        match self {
            NodeExec::Wasm(w) => w.ready(),
            NodeExec::Program(p) => p.ready(),
            NodeExec::Http(h) => h.ready(),
            NodeExec::Cli(c) => c.ready(),
            NodeExec::Mcp(m) => m.ready(),
        }
    }
}

/// The hosts a plugin's WebAssembly nodes may call with these settings: its `permissions.network`, where
/// `setting:<key>` stands for the host of the URL the owner put in that setting (ADR-041 amended 2026-12-07: an
/// OpenAI-compatible server the owner names). Unset, or not a URL: nothing.
pub fn network_of(p: &Plugin, settings: &Value) -> Vec<String> {
    p.permissions
        .network
        .iter()
        .filter_map(|h| match h.strip_prefix("setting:") {
            None => Some(h.clone()),
            Some(k) => settings
                .get(k)
                .and_then(Value::as_str)
                .and_then(|u| u.trim().parse::<ureq::http::Uri>().ok())
                .and_then(|u| u.host().map(str::to_ascii_lowercase)),
        })
        .collect()
}

/// A node's executor: its module, or its program (run when `allowed` holds the plugin). `settings` are the
/// plugin's as its jobs get them (for `setting:<key>` hosts); a program runs in the system's sandbox when `confined`
/// holds the plugin.
pub fn node_exec(
    p: &Plugin,
    n: &NodeManifest,
    allowed: Allowed,
    confined: Confined,
    settings: &Value,
) -> NodeExec {
    let kept = confine::Kept::new(p, confined);
    let ports: Vec<String> = n.outputs.iter().map(|o| o.name.clone()).collect();
    if let Some(h) = &n.http {
        return NodeExec::Http(crate::wrap::HttpExec::new(
            &p.id,
            h.clone(),
            network_of(p, settings),
            ports,
        ));
    }
    if let Some(c) = &n.cli {
        return NodeExec::Cli(crate::wrap::CliExec::new(
            &p.id,
            c.clone(),
            p.dir.clone(),
            n.timeout_s,
            allowed,
            kept,
            ports,
        ));
    }
    if let Some(m) = &n.mcp {
        return NodeExec::Mcp(
            crate::wrap::McpExec::new(
                &p.id,
                m.clone(),
                p.dir.clone(),
                n.timeout_s,
                allowed,
                kept,
                ports,
            )
            .network(network_of(p, settings)),
        );
    }
    match &n.wasm {
        Some(w) => NodeExec::Wasm(
            WasmExec::new(p.dir.join(w), n.timeout_s, n.memory_mb).network(network_of(p, settings)),
        ),
        None => NodeExec::Program(
            ProgramExec::new(
                &p.id,
                argv(&n.exec, &p.dir),
                p.dir.clone(),
                n.timeout_s,
                allowed,
            )
            .memory_mb(n.memory_mb)
            .kept(kept),
        ),
    }
}

/// One call of a node outside any flow (`fusion plugin run`): asked for by the owner, so a program node
/// runs too. `work` is its work folder; the reply as the node gave it.
pub async fn try_node(
    p: &Plugin,
    node: &str,
    resource: ResourceView,
    params: Value,
    settings: Value,
    work: &Path,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<Reply, ExecFailure> {
    let n = p
        .nodes
        .iter()
        .find(|n| n.id == node)
        .ok_or_else(|| ExecFailure::Missing(format!("the node `{node}` of `{}`", p.id)))?;
    let allowed: Allowed = Arc::new(RwLock::new(BTreeSet::from([p.id.clone()])));
    let job = Job {
        node: n.id.clone(),
        kind: n.kind(&p.id),
        run: "try".into(),
        item: 0,
        attempt: 1,
        resource,
        inputs: Default::default(),
        params,
        settings,
        dir: p.dir.to_string_lossy().into_owned(),
        work: work.to_string_lossy().into_owned(),
        shard: String::new(),
        checkpoint: None,
        server: None,
        role: Some(n.role),
        idempotency_key: (n.role == fusion_flow::Role::Output).then(|| "try".to_string()),
    };
    let exec = node_exec(p, n, allowed, Confined::default(), &job.settings);
    exec.call(&job, &CancellationToken::new(), progress).await
}

/// The plugins found in a home.
pub struct Plugins {
    pub home: Home,
    pub version: String,
    pub loaded: Vec<Plugin>,
    /// Folders that hold no usable plugin, and why.
    pub refused: Vec<(PathBuf, String)>,
    pub allowed: Allowed,
    pub confined: Confined,
}

impl Plugins {
    /// Every plugin of `home`, checked against this Fusion's `version`.
    pub fn load(home: Home, version: &str) -> Plugins {
        let config = home.config().unwrap_or_else(|e| {
            log::warn!("plugins: {e}");
            Config::default()
        });
        let mut loaded: Vec<Plugin> = Vec::new();
        let mut refused = Vec::new();
        for (dir, bundled) in home.folders(&config) {
            match check(&dir, version) {
                // a built-in plugin gives way to your own copy of it
                Ok(p) if bundled && loaded.iter().any(|q| q.id == p.id) => {}
                Ok(p) if loaded.iter().any(|q| q.id == p.id) => {
                    refused.push((dir, format!("the id `{}` is taken by another plugin", p.id)))
                }
                Ok(p) => loaded.push(p),
                Err(ps) => refused.push((dir, problems_text(&ps))),
            }
        }
        let allowed: BTreeSet<String> = config.allow_programs.iter().cloned().collect();
        Plugins {
            home,
            version: version.to_string(),
            loaded,
            refused,
            allowed: Arc::new(RwLock::new(allowed)),
            confined: Arc::new(RwLock::new(config.confined.iter().cloned().collect())),
        }
    }

    pub fn get(&self, id: &str) -> Option<&Plugin> {
        self.loaded.iter().find(|p| p.id == id)
    }

    /// A plugin's settings as its jobs get them: the defaults, then plugins.json, then its secrets.
    pub fn settings_of(&self, p: &Plugin) -> (Value, Vec<String>) {
        let mut s = p.defaults();
        if let Ok(c) = self.home.config()
            && let Some(mine) = c.settings.get(&p.id)
        {
            for (k, v) in mine {
                if p.settings.get(k).is_some_and(|d| d.ty != "secret") {
                    s.insert(k.clone(), v.clone());
                }
            }
        }
        let secrets = self.home.secrets(&p.id);
        let mut values = Vec::new();
        for k in p.secrets() {
            if let Some(v) = secrets.get(k) {
                if let Some(t) = v.as_str() {
                    values.push(t.to_string());
                }
                s.insert(k.to_string(), v.clone());
            }
        }
        (Value::Object(s), values)
    }

    /// One node of a plugin as an engine step.
    pub fn step(&self, p: &Plugin, node: &str) -> Option<Arc<dyn Step>> {
        let n = p.nodes.iter().find(|n| n.id == node)?;
        let (settings, secrets) = self.settings_of(p);
        let exec = node_exec(p, n, self.allowed.clone(), self.confined.clone(), &settings);
        let mut step = ExecStep::new(
            n.spec(&p.id),
            Redacted::new(exec, secrets),
            settings,
            p.dir.clone(),
        );
        if let Some(w) = n.max_wait_s {
            step = step.max_wait(w);
        }
        Some(Arc::new(step))
    }

    /// The plugins with a node in `group` (`compute/train`: they train a job folder on another computer,
    /// ADR-041), as (plugin id, node id).
    pub fn in_group(&self, group: &str) -> Vec<(String, String)> {
        self.loaded
            .iter()
            .flat_map(|p| {
                p.nodes
                    .iter()
                    .filter(|n| n.group.as_deref() == Some(group))
                    .map(|n| (p.id.clone(), n.id.clone()))
            })
            .collect()
    }

    /// One call of a plugin's node for Fusion itself, outside any flow (a training job on a compute plugin):
    /// its settings and secrets as a flow's job gets them, `checkpoint` from its last `pending` reply, `work`
    /// its work folder. The reply as it gave it (secrets blanked out), or what went wrong in words.
    pub async fn call_node(
        &self,
        id: &str,
        node: &str,
        params: Value,
        checkpoint: Option<Value>,
        work: &Path,
    ) -> Result<Reply, String> {
        let p = self
            .get(id)
            .ok_or_else(|| format!("there's no plugin `{id}` (Settings › Plugins)"))?;
        let n = p
            .nodes
            .iter()
            .find(|n| n.id == node)
            .ok_or_else(|| format!("the plugin `{id}` has no node `{node}`"))?;
        let (settings, secrets) = self.settings_of(p);
        let job = Job {
            node: n.id.clone(),
            kind: n.kind(&p.id),
            run: "fusion".into(),
            item: 0,
            attempt: 1,
            resource: ResourceView::default(),
            inputs: Default::default(),
            params,
            settings,
            dir: p.dir.to_string_lossy().into_owned(),
            work: work.to_string_lossy().into_owned(),
            shard: String::new(),
            checkpoint,
            server: None,
            role: Some(n.role),
            idempotency_key: None,
        };
        let exec = Redacted::new(
            node_exec(
                p,
                n,
                self.allowed.clone(),
                self.confined.clone(),
                &job.settings,
            ),
            secrets,
        );
        match exec.call(&job, &CancellationToken::new(), &|_| {}).await {
            Ok(r) => Ok(r),
            Err(ExecFailure::Exit { reply: Some(r), .. }) if r.error.is_some() => Ok(*r),
            Err(f) => Err(failure_text(id, node, f)),
        }
    }

    /// Every node of every plugin, as engine steps.
    pub fn steps(&self) -> Vec<Arc<dyn Step>> {
        self.loaded
            .iter()
            .flat_map(|p| p.nodes.iter().filter_map(move |n| self.step(p, &n.id)))
            .collect()
    }

    /// Whether a plugin's programs are allowed now.
    pub fn is_allowed(&self, id: &str) -> bool {
        self.allowed.read().map(|a| a.contains(id)).unwrap_or(false)
    }

    /// A plugin's programs allowed or not, now and from the next start.
    pub fn allow(&self, id: &str, allow: bool) -> Result<(), String> {
        if self.get(id).is_none() {
            return Err(format!("there's no plugin `{id}`"));
        }
        self.home.allow(id, allow)?;
        self.take_programs()
    }

    /// A plugin's programs kept in the system's sandbox or not, now and from the next start.
    pub fn confine(&self, id: &str, on: bool) -> Result<(), String> {
        if self.get(id).is_none() {
            return Err(format!("there's no plugin `{id}`"));
        }
        self.home.confine(id, on)?;
        self.take_programs()
    }

    /// Which programs may run, and which run in the sandbox, as plugins.json says now.
    fn take_programs(&self) -> Result<(), String> {
        let c = self.home.config()?;
        for (set, now) in [
            (&self.allowed, c.allow_programs),
            (&self.confined, c.confined),
        ] {
            *set.write().unwrap_or_else(PoisonError::into_inner) = now.into_iter().collect();
        }
        Ok(())
    }

    /// The calls of Fusion's API each plugin may make: what it asks for, and the owner allowed.
    pub fn api_calls(&self) -> BTreeMap<String, Vec<String>> {
        let ok = self.home.config().map(|c| c.allow_api).unwrap_or_default();
        self.loaded
            .iter()
            .filter_map(|p| {
                let mine = ok.get(&p.id)?;
                let now: Vec<String> = p
                    .permissions
                    .api
                    .iter()
                    .filter(|a| mine.contains(a))
                    .cloned()
                    .collect();
                (!now.is_empty()).then(|| (p.id.clone(), now))
            })
            .collect()
    }

    /// Every plugin's hooks as flows, on when the owner turned them on.
    pub fn flows(&self) -> Vec<fusion_flow::Flow> {
        let on = self.home.config().map(|c| c.hooks_on).unwrap_or_default();
        self.loaded
            .iter()
            .flat_map(|p| p.hook_flows(on.contains(&p.id)))
            .collect()
    }

    /// Whether a plugin's hooks are on.
    pub fn hooks_on(&self, id: &str) -> bool {
        self.home
            .config()
            .map(|c| c.hooks_on.iter().any(|h| h == id))
            .unwrap_or(false)
    }

    /// As `GET /api/plugins` answers: each plugin (and whether its programs are allowed), and the folders
    /// refused.
    pub fn describe(&self) -> Value {
        let api = self.api_calls();
        let tokens = crate::access::with_token(&self.home.root);
        let plugins: Vec<Value> = self
            .loaded
            .iter()
            .map(|p| {
                let mut v = p.describe();
                let set: Vec<String> = self.home.secrets(&p.id).keys().cloned().collect();
                if let Some(o) = v.as_object_mut() {
                    o.insert("programs_allowed".into(), json!(self.is_allowed(&p.id)));
                    o.insert("hooks_on".into(), json!(self.hooks_on(&p.id)));
                    o.insert(
                        "confined".into(),
                        json!(confine::is_on(&self.confined, &p.id)),
                    );
                    o.insert(
                        "api_allowed".into(),
                        json!(api.get(&p.id).cloned().unwrap_or_default()),
                    );
                    o.insert("has_token".into(), json!(tokens.contains(&p.id)));
                    o.insert("secrets_set".into(), json!(set));
                }
                v
            })
            .collect();
        let refused: Vec<Value> = self
            .refused
            .iter()
            .map(|(d, why)| json!({"dir": d.to_string_lossy(), "why": why}))
            .collect();
        json!({"plugins": plugins, "refused": refused, "sandbox": confine::available(),
               "theme": self.home.config().ok().and_then(|c| c.theme),
               "dir": self.home.plugins_dir().to_string_lossy()})
    }
}

/// A node's failure in words.
pub fn failure_text(id: &str, node: &str, f: ExecFailure) -> String {
    match f {
        ExecFailure::Missing(m) => {
            format!("{id}.{node}: {m} is missing (build or reinstall the plugin)")
        }
        ExecFailure::Timeout(s) => format!("{id}.{node} ran past its time ({s:.0} s)"),
        ExecFailure::Exit { code, stderr, .. } => format!(
            "{id}.{node} failed{}: {}",
            code.map(|c| format!(" (exit {c})")).unwrap_or_default(),
            stderr.lines().last().unwrap_or("no message")
        ),
        ExecFailure::BadReply(m) => {
            format!("{id}.{node} answered something that isn't a reply: {m}")
        }
        ExecFailure::Io(m) => format!("{id}.{node}: {m}"),
        ExecFailure::Cancelled => format!("{id}.{node} was stopped"),
    }
}
