//! `workflow.yml` (format 1, ADR-124): a flow shared through a registry, who made it, and its plugins.
//!
//! ```yaml
//! format: 1
//! id: meeting-notes
//! name: Meeting notes
//! version: 1.0.0
//! description: Notes and actions from every meeting recording.
//! author: {name: Sara, github: sara}
//! fusion: ">=0.4"
//! tags: [meetings, notes]
//! requires: {plugins: [{id: aws, version: ">=1.0"}]}
//! flow: {format: 1, id: meeting-notes, nodes: [...], edges: [...]}
//! ```
//!
//! Its folder holds `workflow.yml`, optionally `README.md`, and `plugins/<id>/` for each plugin it bundles.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fusion_plugins::Plugin;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Who made it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Author {
    #[serde(default)]
    pub name: String,
    /// Their GitHub login (who may publish updates).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub github: String,
}

/// A plugin it uses but doesn't bundle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Requires {
    #[serde(default)]
    pub plugins: Vec<Need>,
}

/// `workflow.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub format: u64,
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: Author,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fusion: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub requires: Requires,
    pub flow: Value,
}

/// The file's name in a workflow's folder.
pub const FILE: &str = "workflow.yml";

/// A version as registries take it: `1`, `1.2`, `1.2.3` (and a `-label`).
pub fn version_ok(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    !core.is_empty()
        && parts.len() <= 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// An id as registries take it: a plugin id's rules (lower-case letters, digits, `_`, `-`; no dots).
pub fn id_ok(id: &str) -> bool {
    fusion_flow::step::kind_ok(id) && !id.contains('.') && id.len() <= 64
}

/// The plugins a flow's nodes use (`plugin.<id>.<node>`).
pub fn plugins_used(flow: &Value) -> BTreeSet<String> {
    flow["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["step"].as_str())
        .filter_map(|s| s.strip_prefix("plugin."))
        .filter_map(|s| s.split('.').next())
        .map(str::to_string)
        .collect()
}

/// Other flows a flow's nodes run by id (a loop's body, a sub-flow): they don't travel with it.
pub fn flows_used(flow: &Value) -> BTreeSet<String> {
    flow["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["step"].as_str().is_some_and(|s| s.starts_with("flow.")))
        .filter_map(|n| n["params"]["flow"].as_str())
        .map(str::to_string)
        .collect()
}

/// A workflow read from its folder.
pub fn read(dir: &Path) -> Result<Workflow, String> {
    let path = dir.join(FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let py = pycompat::safe_load(&text, FILE).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_value(pycompat::to_json(&py)).map_err(|e| format!("{}: {e}", path.display()))
}

/// A workflow as `workflow.yml` text.
pub fn to_yaml(w: &Workflow) -> Result<String, String> {
    let v = serde_json::to_value(w).map_err(|e| e.to_string())?;
    let py = pycompat::from_json(&v);
    Ok(pycompat::safe_dump(
        &py,
        pycompat::DumpOptions {
            allow_unicode: true,
            sort_keys: false,
            ..Default::default()
        },
    ))
}

/// The plugin folders a workflow bundles (`plugins/<id>/`).
pub fn bundled_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir.join("plugins"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("plugin.yml").is_file())
        .collect();
    out.sort();
    out
}

/// A workflow checked: what's wrong with it, or it and the plugins it bundles. `fusion` is this Fusion's version.
pub fn check(dir: &Path, fusion: &str) -> Result<(Workflow, Vec<Plugin>), Vec<String>> {
    let w = read(dir).map_err(|e| vec![e])?;
    let mut problems = Vec::new();
    if w.format != crate::FORMAT {
        problems.push(format!(
            "format {} isn't one this Fusion reads (it reads {})",
            w.format,
            crate::FORMAT
        ));
    }
    if !id_ok(&w.id) {
        problems.push(format!(
            "`{}` isn't an id: lower-case letters, digits, `_` and `-`",
            w.id
        ));
    }
    if let Some(name) = dir.file_name().and_then(|n| n.to_str())
        && name != w.id
    {
        problems.push(format!("its folder is `{name}` but its id is `{}`", w.id));
    }
    if w.name.trim().is_empty() {
        problems.push("it has no name".into());
    }
    if !version_ok(&w.version) {
        problems.push(format!("`{}` isn't a version (1.0.0)", w.version));
    }
    if let Some(range) = &w.fusion {
        match fusion_plugins::folder::in_range(fusion, range) {
            Ok(true) => {}
            Ok(false) => problems.push(format!("it needs Fusion {range}; this is {fusion}")),
            Err(e) => problems.push(e),
        }
    }
    match serde_json::from_value::<fusion_flow::Flow>(w.flow.clone()) {
        Ok(f) if f.id != w.id => problems.push(format!(
            "its flow's id is `{}`; it must be the workflow's id `{}`",
            f.id, w.id
        )),
        Ok(_) => {}
        Err(e) => problems.push(format!("its flow doesn't read: {e}")),
    }
    let mut plugins = Vec::new();
    for d in bundled_dirs(dir) {
        match fusion_plugins::check(&d, fusion) {
            Ok(p) => {
                if d.file_name().and_then(|n| n.to_str()) != Some(p.id.as_str()) {
                    problems.push(format!(
                        "plugins/{} holds the plugin `{}`: the folder must be its id",
                        d.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                        p.id
                    ));
                }
                plugins.push(p);
            }
            Err(ps) => problems.push(format!(
                "plugins/{}: {}",
                d.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                fusion_plugins::home::problems_text(&ps)
            )),
        }
    }
    let bundled: BTreeSet<String> = plugins.iter().map(|p| p.id.clone()).collect();
    let needed: BTreeSet<String> = w.requires.plugins.iter().map(|n| n.id.clone()).collect();
    for used in plugins_used(&w.flow) {
        if !bundled.contains(&used) && !needed.contains(&used) {
            problems.push(format!(
                "its flow uses the plugin `{used}`, which it neither bundles (plugins/{used}/) nor requires"
            ));
        }
    }
    if problems.is_empty() {
        Ok((w, plugins))
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_and_ids() {
        for ok in ["1", "1.2", "1.2.3", "0.1.0-beta"] {
            assert!(version_ok(ok), "{ok}");
        }
        for bad in ["", "v1", "1..2", "1.2.3.4", "x"] {
            assert!(!version_ok(bad), "{bad}");
        }
        assert!(id_ok("meeting-notes"));
        assert!(!id_ok("Meeting"));
        assert!(!id_ok("a.b"));
    }

    #[test]
    fn plugins_and_flows_used() {
        let f = json!({"nodes": [
            {"id": "a", "step": "plugin.deepl.translate"},
            {"id": "b", "step": "text.summary"},
            {"id": "c", "step": "plugin.aws.s3_put"},
            {"id": "d", "step": "flow.for_each", "params": {"flow": "body"}},
        ]});
        assert_eq!(
            plugins_used(&f).into_iter().collect::<Vec<_>>(),
            vec!["aws", "deepl"]
        );
        assert_eq!(flows_used(&f).into_iter().collect::<Vec<_>>(), vec!["body"]);
    }
}
