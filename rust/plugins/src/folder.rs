//! A plugin folder, read and checked: `plugin.yml` (YAML, read as PyYAML reads it), its nodes' specs,
//! what each node runs, its settings, and the `fusion` range it asks for.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use fusion_flow::Problem;
use fusion_flow::manifest::NodeManifest;
use fusion_flow::step::{StepSpec, kind_ok};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::screens::Ui;

/// The setting types a manifest can declare.
pub const SETTING_TYPES: [&str; 5] = ["boolean", "number", "string", "choice", "secret"];

/// One of a plugin's settings, as its manifest declares it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    #[serde(rename = "type", default = "string")]
    pub ty: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Value>,
}

fn string() -> String {
    "string".into()
}

/// A hook: the node `run` on the events `on` (flow triggers: `resource.added`, `media.added`,
/// `media.transcribed`, `step.done:<kind>`, `schedule:every <n><s|m|h|d>`), for the resources `when` takes.
/// Each becomes a flow of one node, off until the owner turns the plugin's hooks on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hook {
    /// (YAML 1.1, as PyYAML reads it, takes a bare `on:` key for `true`: both spellings are read.)
    #[serde(alias = "True", alias = "true", alias = "events")]
    pub on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Value>,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// What a plugin may reach, shown before it is used.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Permissions {
    /// Hosts it may reach (shown; WebAssembly nodes have no network of their own in v1).
    #[serde(default)]
    pub network: Vec<String>,
    /// The calls of Fusion's own API it may make (`GET /api/resources/{id}`), once the owner allows them
    /// ([`crate::access`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api: Vec<String>,
}

/// A plugin, read and checked.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// The Fusion versions it asks for (`>=2.17`, `>=2.17, <3`).
    pub fusion: Option<String>,
    /// Its folder, as found (canonical).
    pub dir: PathBuf,
    pub settings: BTreeMap<String, Setting>,
    pub permissions: Permissions,
    pub nodes: Vec<NodeManifest>,
    pub hooks: Vec<Hook>,
    /// Its own pages, panels and theme.
    pub ui: Ui,
    /// Things worth knowing that don't stop it loading (a program not found on this computer).
    pub warnings: Vec<Problem>,
}

#[derive(Deserialize)]
struct Raw {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    fusion: Option<String>,
    #[serde(default)]
    settings: BTreeMap<String, Setting>,
    #[serde(default)]
    permissions: Permissions,
    #[serde(default)]
    nodes: Vec<NodeManifest>,
    #[serde(default)]
    hooks: Vec<Hook>,
    #[serde(default)]
    ui: Ui,
}

impl Plugin {
    /// Whether any node runs an outside program (those wait for the owner's allow).
    pub fn has_programs(&self) -> bool {
        self.nodes.iter().any(|n| n.runs_program())
    }

    /// Its nodes' specs, with the defaults filled in.
    pub fn specs(&self) -> Vec<StepSpec> {
        self.nodes.iter().map(|n| n.spec(&self.id)).collect()
    }

    /// The names of its secret settings.
    pub fn secrets(&self) -> Vec<&str> {
        self.settings
            .iter()
            .filter(|(_, s)| s.ty == "secret")
            .map(|(k, _)| k.as_str())
            .collect()
    }

    /// Its settings' defaults (secrets have none).
    pub fn defaults(&self) -> Map<String, Value> {
        self.settings
            .iter()
            .filter_map(|(k, s)| s.default.clone().map(|v| (k.clone(), v)))
            .collect()
    }

    /// Its hooks as flows (`plugin-<id>-<n>`), `enabled` or not.
    pub fn hook_flows(&self, enabled: bool) -> Vec<fusion_flow::Flow> {
        self.hooks
            .iter()
            .enumerate()
            .filter_map(|(i, h)| hook_flow(self, i, h, enabled).ok())
            .collect()
    }

    /// As `GET /api/plugins` and `fusion plugin list` show it.
    pub fn describe(&self) -> Value {
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .map(|n| {
                json!({
                    "id": n.id, "kind": n.kind(&self.id), "role": n.role.as_str(),
                    "title": if n.title.is_empty() { &n.id } else { &n.title },
                    "runs": n.runs().first().copied().unwrap_or("program"),
                    "program": n.program_line(),
                })
            })
            .collect();
        json!({
            "id": self.id, "name": if self.name.is_empty() { &self.id } else { &self.name },
            "version": self.version, "description": self.description, "fusion": self.fusion,
            "dir": self.dir.to_string_lossy(), "nodes": nodes,
            "settings": self.settings, "permissions": self.permissions,
            "programs": self.has_programs(),
            "hooks": self.hooks, "ui": self.ui,
            "warnings": self.warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })
    }
}

/// A plugin's hook `i` as a flow of one node.
fn hook_flow(p: &Plugin, i: usize, h: &Hook, enabled: bool) -> Result<fusion_flow::Flow, String> {
    let node = p
        .nodes
        .iter()
        .find(|n| n.id == h.run)
        .ok_or_else(|| format!("hooks[{i}] runs `{}`, which isn't one of its nodes", h.run))?;
    for t in &h.on {
        fusion_flow::Trigger::parse(t).map_err(|e| format!("hooks[{i}]: {e}"))?;
    }
    if h.on.is_empty() {
        return Err(format!("hooks[{i}] has no events (on)"));
    }
    let mut n = json!({"id": node.id, "step": node.kind(&p.id)});
    if let Some(w) = &h.when {
        n["when"] = w.clone();
    }
    if let Some(params) = &h.params {
        n["params"] = params.clone();
    }
    let name = if p.name.is_empty() { &p.id } else { &p.name };
    let flow = json!({
        "format": 1, "id": format!("plugin-{}-{}", p.id, i + 1),
        "title": format!("{name}: {} on {}", node.id, h.on.join(", ")),
        "enabled": enabled, "triggers": h.on, "nodes": [n],
    });
    serde_json::from_value(flow).map_err(|e| format!("hooks[{i}]: {e}"))
}

/// A path a manifest names, relative and inside the plugin's folder (no `..`, not absolute, no link
/// leading out).
pub fn inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.trim().is_empty()
        || p.components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("`{rel}` isn't a path inside the plugin's folder"));
    }
    let full = dir.join(p);
    let real = full
        .canonicalize()
        .map_err(|_| format!("`{rel}` isn't in the plugin's folder"))?;
    if !real.starts_with(dir) {
        return Err(format!("`{rel}` leads out of the plugin's folder"));
    }
    Ok(real)
}

/// The numbers of a version (`2.17.1` → [2, 17, 1]); none when it isn't one.
fn numbers(v: &str) -> Option<Vec<u64>> {
    v.trim()
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.trim().parse().ok())
        .collect()
}

fn cmp(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..n)
        .map(|i| at(a, i).cmp(&at(b, i)))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// Two versions in order (one that isn't a version comes first).
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (numbers(a), numbers(b)) {
        (Some(x), Some(y)) => cmp(&x, &y),
        (x, y) => x.is_some().cmp(&y.is_some()),
    }
}

/// Whether `version` is in `range` (comparisons joined by commas: `>=2.17, <3`; a bare version means
/// `>=`); Err when the range doesn't read.
pub fn in_range(version: &str, range: &str) -> Result<bool, String> {
    let have = numbers(version).ok_or_else(|| format!("`{version}` isn't a version"))?;
    for part in range.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (op, v) = ["<=", ">=", "==", "<", ">", "="]
            .iter()
            .find_map(|op| part.strip_prefix(op).map(|v| (*op, v)))
            .unwrap_or((">=", part));
        let want = numbers(v).ok_or_else(|| format!("`{part}` isn't a version range"))?;
        let o = cmp(&have, &want);
        let ok = match op {
            "<=" => o.is_le(),
            ">=" => o.is_ge(),
            "<" => o.is_lt(),
            ">" => o.is_gt(),
            _ => o.is_eq(),
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// YAML's mappings with keys that aren't strings (YAML 1.1 reads a bare `on:` as `true`), which the
/// JSON form keeps as `{"$dict": [[k, v], ...]}`, as objects with the keys written out.
pub fn plain_keys(v: Value) -> Value {
    match v {
        Value::Object(m) if m.len() == 1 && m.contains_key("$dict") => {
            let pairs = m
                .get("$dict")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Value::Object(
                pairs
                    .into_iter()
                    .filter_map(|p| {
                        let k = match p.get(0)? {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        Some((k, plain_keys(p.get(1)?.clone())))
                    })
                    .collect(),
            )
        }
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (k, plain_keys(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(plain_keys).collect()),
        other => other,
    }
}

/// Ports written as a map (`{image: Image}` or `{image: {type: Image, doc: ...}}`) as the list the
/// engine reads; a list is kept.
fn ports(v: &mut Value) {
    let Some(map) = v.as_object() else { return };
    let list: Vec<Value> = map
        .iter()
        .map(|(name, p)| match p {
            Value::String(ty) => json!({"name": name, "type": ty}),
            Value::Object(o) => {
                let mut o = o.clone();
                o.insert("name".into(), Value::String(name.clone()));
                Value::Object(o)
            }
            other => json!({"name": name, "type": other}),
        })
        .collect();
    *v = Value::Array(list);
}

/// A program on PATH, or where it's named.
pub fn find_program(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 || p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|d| {
            let exts: &[&str] = if cfg!(windows) {
                &["", ".exe", ".cmd", ".bat"]
            } else {
                &[""]
            };
            exts.iter()
                .map(move |e| d.join(format!("{program}{e}")))
                .collect::<Vec<_>>()
        })
        .find(|c| c.is_file())
}

/// A node's argv with `{dir}` filled in.
pub fn argv(exec: &[String], dir: &Path) -> Vec<String> {
    let d = dir.to_string_lossy();
    exec.iter().map(|a| a.replace("{dir}", &d)).collect()
}

/// The plugin in `dir`, read and checked against this Fusion's `version`; every problem when it can't be
/// used.
pub fn check(dir: &Path, version: &str) -> Result<Plugin, Vec<Problem>> {
    let fail = |at: &str, code: &str, m: String| vec![Problem::new(at, code, m)];
    let dir = dir.canonicalize().map_err(|e| {
        fail(
            "dir",
            "dir",
            format!("{} can't be opened: {e}", dir.display()),
        )
    })?;
    let file = dir.join("plugin.yml");
    let text = std::fs::read_to_string(&file).map_err(|e| {
        fail(
            "plugin.yml",
            "manifest",
            format!("{} can't be read: {e}", file.display()),
        )
    })?;
    let py = pycompat::safe_load(&text, "plugin.yml")
        .map_err(|e| fail("plugin.yml", "yaml", format!("plugin.yml isn't YAML: {e}")))?;
    let mut json = plain_keys(pycompat::to_json(&py));
    for n in json
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        for k in ["inputs", "outputs"] {
            if let Some(v) = n.get_mut(k) {
                ports(v);
            }
        }
    }
    let raw: Raw = serde_json::from_value(json)
        .map_err(|e| fail("plugin.yml", "manifest", format!("plugin.yml: {e}")))?;

    let mut problems = Vec::new();
    if !kind_ok(&raw.id) || raw.id.contains('.') {
        problems.push(Problem::new(
            "id",
            "id",
            format!(
                "`{}` isn't a plugin id (lower-case letters, digits, `_` and `-`)",
                raw.id
            ),
        ));
    }
    if raw.nodes.is_empty() && raw.ui.is_empty() {
        problems.push(Problem::new(
            "nodes",
            "nodes",
            "the plugin has no nodes, pages, panels or theme",
        ));
    }
    for (at, m) in raw.ui.check(&dir) {
        problems.push(Problem::new(at, "ui", m));
    }
    for a in &raw.permissions.api {
        if let Err(m) = crate::access::may_ask(a) {
            problems.push(Problem::new("permissions.api", "api", m));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut warnings = Vec::new();
    for n in &raw.nodes {
        let at = format!("nodes.{}", n.id);
        if !seen.insert(n.id.clone()) {
            problems.push(Problem::new(
                &at,
                "id",
                format!("two nodes are called `{}`", n.id),
            ));
        }
        problems.extend(n.check(&raw.id));
        if let Some(w) = &n.wasm {
            match inside(&dir, w) {
                Ok(p) => {
                    let magic = std::fs::read(&p)
                        .ok()
                        .map(|b| b.starts_with(b"\0asm"))
                        .unwrap_or(false);
                    if !magic {
                        problems.push(Problem::new(
                            &at,
                            "wasm",
                            format!("`{w}` isn't a WebAssembly module"),
                        ));
                    }
                }
                Err(m) => problems.push(Problem::new(&at, "wasm", m)),
            }
        }
        if let Some(program) = argv(&n.exec, &dir).first() {
            if n.exec[0].contains("{dir}") {
                let rel = n.exec[0].replace("{dir}", "");
                if let Err(m) = inside(&dir, rel.trim_start_matches(['/', '\\'])) {
                    problems.push(Problem::new(&at, "exec", m));
                }
            } else if find_program(program).is_none() {
                warnings.push(Problem::new(
                    &at,
                    "exec",
                    format!("`{program}` isn't on this computer; the node waits for it"),
                ));
            }
        }
        // a `cli` or `mcp` program that isn't here: a warning, as for `exec`
        let started = n
            .cli
            .as_ref()
            .and_then(|c| c.get("argv"))
            .or_else(|| n.mcp.as_ref().and_then(|m| m.get("command")))
            .and_then(|a| a.get(0))
            .and_then(Value::as_str);
        if let Some(program) = started
            && !program.contains("{{")
            && find_program(program).is_none()
        {
            warnings.push(Problem::new(
                &at,
                if n.cli.is_some() { "cli" } else { "mcp" },
                format!("`{program}` isn't on this computer; the node waits for it"),
            ));
        }
        // an API the node calls must be one of the hosts the plugin declares
        for spec in [&n.http, &n.mcp].into_iter().flatten() {
            for host in crate::wrap::hosts_named(spec) {
                let declared = raw
                    .permissions
                    .network
                    .iter()
                    .any(|h| h.starts_with("setting:"))
                    || crate::net::host_allowed(&raw.permissions.network, &host);
                if !declared {
                    problems.push(Problem::new(
                        &at,
                        "network",
                        format!(
                            "it calls `{host}`, which isn't in the plugin's permissions.network"
                        ),
                    ));
                }
            }
        }
    }
    for (k, s) in &raw.settings {
        let at = format!("settings.{k}");
        if !SETTING_TYPES.contains(&s.ty.as_str()) {
            problems.push(Problem::new(
                &at,
                "type",
                format!(
                    "`{}` isn't a setting type ({})",
                    s.ty,
                    SETTING_TYPES.join(", ")
                ),
            ));
        }
        if s.ty == "secret" && s.default.is_some() {
            problems.push(Problem::new(
                &at,
                "default",
                "a secret has no default in the manifest",
            ));
        }
        if s.ty == "choice" && s.choices.is_empty() {
            problems.push(Problem::new(&at, "choices", "a choice needs its choices"));
        }
    }
    for h in &raw.permissions.network {
        if let Some(k) = h.strip_prefix("setting:")
            && raw.settings.get(k).is_none_or(|s| s.ty != "string")
        {
            problems.push(Problem::new(
                "permissions.network",
                "network",
                format!("`{h}` names no string setting `{k}` (the host of the URL set there)"),
            ));
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut plugin = Plugin {
        id: raw.id,
        name: raw.name,
        version: raw.version,
        description: raw.description,
        fusion: raw.fusion,
        dir,
        settings: raw.settings,
        permissions: raw.permissions,
        nodes: raw.nodes,
        hooks: raw.hooks,
        ui: raw.ui,
        warnings,
    };
    for (i, h) in plugin.hooks.iter().enumerate() {
        if let Err(m) = hook_flow(&plugin, i, h, false) {
            problems.push(Problem::new(format!("hooks.{i}"), "hooks", m));
        }
    }
    if let Some(range) = &plugin.fusion {
        match in_range(version, range) {
            Ok(true) => {}
            Ok(false) => problems.push(Problem::new(
                "fusion",
                "fusion",
                format!("it needs Fusion {range}; this is {version}"),
            )),
            Err(m) => problems.push(Problem::new("fusion", "fusion", m)),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    plugin.warnings.sort_by(|a, b| a.at.cmp(&b.at));
    Ok(plugin)
}
